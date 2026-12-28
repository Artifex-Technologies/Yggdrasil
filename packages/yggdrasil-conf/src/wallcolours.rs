//! What a wallpaper gives the desktop's look (`accent_from` and `style_from` in appearance.conf): an accent, and whether the picture is
//! a light one. The panel applies it (packages/panel/src/follow.rs), Settings shows it; whoever has the decoded picture calls `of`.
//!
//! - The accent is the picture's `strong` or `accent` line (wallfacts.rs), else the hue that the picture has most of. Each point counts by
//!   how colourful it is beyond a grey, squared, so the pale blue of half a sky weighs less than a clear red on a fiftieth of the
//!   picture; a hue on less than a 250th of it does not count. The lightness of what comes out is then moved, and its hue kept, until
//!   the accent can be used on every ground (`fit`).
//! - A picture is light when its points' brightness, weighed as television does (0.2126 red, 0.7152 green, 0.0722 blue, of the numbers as
//!   they are in the file), is on average over the middle. Those numbers are what programs average when they make a picture smaller, so the
//!   same picture has the same brightness at every size.
//!
//! What was found is kept in the cache folder for the file as it is now (its path, size and time), so a picture is worked out once.

use crate::contrast::{ratio, text_on, LINES, STATUS};
use crate::scaler::{self, Picture};
use crate::scheme::{Rgb, Scheme, SCHEMES};
use crate::wallfacts::Facts;
use std::io::Result;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// None: a picture without colour.
    pub accent: Option<Rgb>,
    pub light: bool,
}

/// The picture is looked at no larger than this: one that is larger is made smaller, and with it the grain of a photo goes.
const SIDE: usize = 256;
/// Up to this chroma (Oklab) a point is a grey to the eye.
const GREY: f32 = 0.04;
/// A hue on fewer points than one in so many is a few stray ones.
const STRAY: usize = 250;
/// How far apart two hues are, in degrees, that are the same colour here.
const NEAR: f32 = 22.5;

/// What the picture gives.
pub fn of(picture: &Picture) -> Found {
    let points = small(picture);
    let sum: f64 = points.iter().map(|[r, g, b]| 0.2126 * f64::from(*r) + 0.7152 * f64::from(*g) + 0.0722 * f64::from(*b)).sum();
    Found { accent: strongest(&points).map(fit), light: sum >= 127.5 * points.len() as f64 }
}

fn small(picture: &Picture) -> Vec<Rgb> {
    let (w, h) = (picture.w.max(1), picture.h.max(1));
    let most = w.max(h).max(SIDE);
    let of = |side: usize| ((side * SIDE + most / 2) / most).clamp(1, side);
    let (sw, sh) = if most > SIDE { (of(w), of(h)) } else { (w, h) };
    let mut out = vec![0; sw * sh * 4];
    scaler::cover(picture, &Facts::default().place((w, h), (sw, sh)), &mut out, sw, sh, || false);
    out.as_chunks::<4>().0.iter().map(|[b, g, r, _]| [*r, *g, *b]).collect()
}

/// The colour that the picture has most of, as it is there; None when all of it is grey but for a few stray points.
fn strongest(points: &[Rgb]) -> Option<Rgb> {
    const BINS: usize = 72;
    const STEP: f32 = 360.0 / BINS as f32;
    let linear: [f32; 256] = std::array::from_fn(|c| linear(c as f32 / 255.0));
    // each point that has a colour: the colour, its hue, and what it counts
    let clear: Vec<([f32; 3], f32, f32)> = points
        .iter()
        .map(|c| oklab(c.map(|v| linear[v as usize])))
        .filter_map(|lab| {
            let over = lab[1].hypot(lab[2]) - GREY;
            (over > 0.0).then(|| (lab, hue(lab), over * over))
        })
        .collect();
    let mut bins = [(0usize, 0f32); BINS];
    for (_, hue, counts) in &clear {
        let bin = &mut bins[(hue / STEP) as usize % BINS];
        *bin = (bin.0 + 1, bin.1 + counts);
    }
    let reach = (NEAR / STEP) as usize;
    let around = |i: usize| {
        let near = (0..=2 * reach).map(|k| bins[(i + BINS + k - reach) % BINS]);
        near.fold((0, 0.0), |sum, bin| (sum.0 + bin.0, sum.1 + bin.1))
    };
    let best =
        (0..BINS).map(|i| (i, around(i))).filter(|(_, sum)| sum.0 * STRAY >= points.len()).max_by(|a, b| a.1 .1.total_cmp(&b.1 .1))?;
    // from the middle of those on to the middle of the colours around it, so that the bins' edges leave no trace
    let mut middle = (best.0 as f32 + 0.5) * STEP;
    let mut mean = [0f32; 3];
    for _ in 0..8 {
        let (mut sum, mut all) = ([0f64; 3], 0f64);
        for (lab, hue, counts) in &clear {
            if ((hue - middle + 540.0).rem_euclid(360.0) - 180.0).abs() <= NEAR {
                all += f64::from(*counts);
                sum.iter_mut().zip(lab).for_each(|(sum, v)| *sum += f64::from(v * counts));
            }
        }
        if all == 0.0 {
            break;
        }
        mean = sum.map(|v| (v / all) as f32);
        middle = hue(mean);
    }
    Some(rgb(mean))
}

/// Whether an accent can be used whatever the style and the scheme are: 3:1 on each scheme's page, dark and light, and 4.5:1 for the
/// text on it.
fn holds(c: Rgb) -> bool {
    let page = |s: &Scheme, dark| ratio(c, s.colours(dark).page) >= LINES;
    SCHEMES.iter().all(|s| page(s, true) && page(s, false)) && ratio(text_on(c), c) >= STATUS
}

/// The colour itself when it can be an accent; else the nearest lightness at which it can, in the same hue.
pub fn fit(c: Rgb) -> Rgb {
    if holds(c) {
        return c;
    }
    let [l, a, b] = oklab(c.map(|v| linear(f32::from(v) / 255.0)));
    let steps = (1..=500).map(|i| i as f32 * 0.002).flat_map(|d| [l - d, l + d]).filter(|l| (0.0..=1.0).contains(l));
    steps.map(|l| rgb([l, a, b])).find(|c| holds(*c)).unwrap_or(c)
}

/// The accent that a picture's text file names. (Without one it is what is found in the picture.)
pub fn said(facts: &Facts) -> Option<Rgb> {
    facts.strong.or(facts.accent).map(fit)
}

/// What a picture file gives; `read` decodes it, when it is not known yet. None: it cannot be read.
pub fn found(picture: &Path, read: impl FnOnce() -> Option<Picture>) -> Option<Found> {
    found_in(&crate::dirs::cache().join("wallpaper-colors"), picture, read)
}

/// As many pictures are kept as people have in the folders they show.
const KEPT: usize = 500;
/// The cache's first line. Its number goes up when other colours are found: what is there counts no more then.
const HEAD: &str = "# yggdrasil wallpaper colors 1";

fn found_in(cache: &Path, picture: &Path, read: impl FnOnce() -> Option<Picture>) -> Option<Found> {
    let about = std::fs::metadata(picture).ok()?;
    let name = picture.to_str().filter(|p| !p.contains(['\n', '\r']));
    let key = name.map(|p| (format!("{} {}.{:09} ", about.size(), about.mtime(), about.mtime_nsec()), p));
    let known = crate::conffile::text(cache);
    if let (Some((stamp, path)), true) = (&key, known.starts_with(HEAD)) {
        let line = known.lines().find_map(|l| l.strip_prefix(stamp.as_str())?.strip_suffix(path)?.strip_suffix(' '));
        if let Some(found) = line.and_then(parse) {
            return Some(found);
        }
    }
    let found = of(&read()?);
    if let Some((stamp, path)) = key {
        // (without a cache it is worked out again the next time)
        let _ = keep(cache, &stamp, path, found);
    }
    Some(found)
}

fn parse(words: &str) -> Option<Found> {
    let (light, accent) = words.split_once(' ')?;
    let light = ["dark", "light"].iter().position(|w| *w == light)? == 1;
    let accent = if accent == "none" { None } else { Some(crate::integrations::hex(accent)?) };
    Some(Found { accent, light })
}

/// Writes it on the first line, in the place of what was known of an earlier file of that name.
fn keep(cache: &Path, stamp: &str, path: &str, found: Found) -> Result<()> {
    let accent = found.accent.map_or("none".into(), crate::lighting::hex);
    let line = format!("{stamp}{} {accent} {path}", if found.light { "light" } else { "dark" });
    crate::conffile::change(cache, |old| {
        let old = String::from_utf8_lossy(old);
        let others = old.lines().filter(|_| old.starts_with(HEAD)).skip(1).filter(|l| l.splitn(5, ' ').nth(4) != Some(path));
        let lines = [HEAD, &line].into_iter().chain(others.take(KEPT - 1));
        lines.flat_map(|l| [l, "\n"]).collect::<String>().into_bytes()
    })
}

// ---------------------------------------------------------------- Oklab, where a step in lightness leaves the hue alone

fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn coded(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// From red, green and blue as amounts of light, 0 to 1.
fn oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_993 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// In degrees, 0 to 360.
fn hue(lab: [f32; 3]) -> f32 {
    lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0)
}

/// The colour a screen shows, as strong as it can be there: where Oklab has more than a screen, it is made paler and not another hue.
fn rgb([l, a, b]: [f32; 3]) -> Rgb {
    let light = |k: f32| {
        let (a, b) = (a * k, b * k);
        let [l, m, s] =
            [l + 0.396_337_78 * a + 0.215_803_76 * b, l - 0.105_561_346 * a - 0.063_854_17 * b, l - 0.089_484_18 * a - 1.291_485_5 * b]
                .map(|v| v * v * v);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    };
    let there = |k: f32| light(k).iter().all(|v| (-0.0005..=1.0005).contains(v));
    let mut k = 1.0;
    if !there(1.0) {
        let (mut most, mut step) = (0.0, 0.5);
        for _ in 0..12 {
            if there(most + step) {
                most += step;
            }
            step /= 2.0;
        }
        k = most;
    }
    light(k).map(|v| (coded(v.clamp(0.0, 1.0)) * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conffile::tests::Folder;
    use std::cell::Cell;

    /// A picture of `w` x `h` points, each said for its place in the picture, 0 to 1 each way.
    fn picture((w, h): (usize, usize), at: impl Fn(f32, f32) -> Rgb) -> Picture {
        let of = |i: usize| at((i % w) as f32 / w as f32 + 0.5 / w as f32, (i / w) as f32 / h as f32 + 0.5 / h as f32);
        Picture { w, h, alpha: false, data: (0..w * h).flat_map(of).collect() }
    }

    fn lab(c: Rgb) -> [f32; 3] {
        oklab(c.map(|v| linear(f32::from(v) / 255.0)))
    }

    /// How far apart two colours' hues are, in degrees.
    fn apart(a: Rgb, b: Rgb) -> f32 {
        ((hue(lab(a)) - hue(lab(b)) + 540.0).rem_euclid(360.0) - 180.0).abs()
    }

    fn usable(c: Rgb, what: &str) {
        for page in SCHEMES.iter().flat_map(|s| [true, false].map(|dark| s.colours(dark).page)) {
            assert!(ratio(c, page) >= 3.0, "{what}: {c:?} on {page:?} has {:.2}", ratio(c, page));
        }
        assert!(ratio(text_on(c), c) >= 4.5, "{what}: the text on {c:?} has {:.2}", ratio(text_on(c), c));
    }

    /// The colours there and back again are the same.
    #[test]
    fn oklab_goes_there_and_back() {
        for i in 0..4096 {
            let c = [i >> 8 & 15, i >> 4 & 15, i & 15].map(|v| (v * 17) as u8);
            let back = rgb(lab(c));
            assert!((0..3).all(|k| back[k].abs_diff(c[k]) <= 1), "{c:?} {back:?}");
        }
        // (Oklab's own table, for red)
        let red = lab([255, 0, 0]);
        assert!((red[0] - 0.628).abs() < 0.001 && (red[1] - 0.225).abs() < 0.001 && (red[2] - 0.126).abs() < 0.001, "{red:?}");
    }

    /// Whatever colour comes in, what goes out can be used, and it is the same colour, lighter or darker.
    #[test]
    fn every_colour_becomes_an_accent_of_its_own_hue() {
        for i in 0..4096 {
            let c = [i >> 8 & 15, i >> 4 & 15, i & 15].map(|v| (v * 17) as u8);
            let accent = fit(c);
            usable(accent, &format!("{c:?}"));
            assert_eq!(fit(accent), accent, "one that can be used stays as it is");
            let [_, a, b] = lab(accent);
            if a.hypot(b) > 0.05 {
                assert!(apart(accent, c) < 3.0, "{c:?} became {accent:?}, {} degrees off", apart(accent, c));
            }
            // (a colour that had one keeps it)
            assert!(a.hypot(b) > 0.03 || lab(c)[1].hypot(lab(c)[2]) < 0.05, "{c:?} became the grey {accent:?}");
        }
        assert_eq!(fit([124, 84, 214]), [124, 84, 214]);
    }

    const SKY: Rgb = [150, 172, 196];
    const RED: Rgb = [214, 48, 40];

    /// A photo's soft ground: a pale sky that gets lighter toward the horizon over grey-brown land, and in it, on a fiftieth, `clear`.
    fn landscape(clear: Rgb) -> impl Fn(f32, f32) -> Rgb {
        move |x, y| {
            if (0.6..0.74).contains(&x) && (0.7..0.843).contains(&y) {
                clear
            } else if y < 0.6 {
                SKY.map(|v| v + (y * 60.0) as u8)
            } else {
                [96, 90, 82].map(|v| v - (y * 40.0) as u8 + (x * 30.0) as u8)
            }
        }
    }

    #[test]
    fn a_clear_smaller_colour_wins_over_a_pale_sky() {
        for clear in [RED, [240, 170, 20], [30, 140, 60], [150, 60, 200]] {
            let at = |size| of(&picture(size, landscape(clear))).accent.unwrap();
            let accent = at((900, 600));
            usable(accent, "the clear colour");
            assert!(apart(accent, clear) < 8.0, "{accent:?} for {clear:?}");
            // the same at another size, and in another shape
            for size in [(4500, 3000), (450, 300), (300, 200), (900, 300)] {
                let other = at(size);
                assert!((0..3).all(|k| other[k].abs_diff(accent[k]) <= 4), "{size:?}: {other:?}, not {accent:?}");
            }
        }
        // without it the sky is all there is
        let sky = of(&picture((900, 600), landscape([90, 85, 78]))).accent.unwrap();
        assert!(apart(sky, SKY) < 10.0, "{sky:?}");
        // and half a picture of clear blue is more than a fiftieth of red
        let lake = |x: f32, y: f32| {
            if x < 0.02 {
                RED
            } else if y < 0.5 {
                [40, 110, 210]
            } else {
                [120; 3]
            }
        };
        assert!(apart(of(&picture((600, 400), lake)).accent.unwrap(), [40, 110, 210]) < 8.0);
    }

    #[test]
    fn a_few_stray_points_are_not_the_pictures_colour() {
        let strays = |n: usize| {
            let mut p = picture((256, 200), |x, _| [(80.0 + 90.0 * x) as u8; 3]);
            (0..n).for_each(|i| p.data[i * 3 * 199..][..3].copy_from_slice(&[255, 0, 0]));
            of(&p).accent
        };
        assert_eq!((strays(0), strays(150)), (None, None), "150 of 51200");
        assert!(apart(strays(230).unwrap(), [255, 0, 0]) < 3.0);
        // in a picture that has a colour they do not change it
        let mut lake = picture((256, 200), |_, y| [60, 120 + (y * 40.0) as u8, 190]);
        let before = of(&lake).accent.unwrap();
        (0..150).for_each(|i| lake.data[i * 3 * 199..][..3].copy_from_slice(&[255, 0, 0]));
        assert_eq!(of(&lake).accent, Some(before));
    }

    #[test]
    fn white_black_grey_and_stripes() {
        for (grey, light) in [([255; 3], true), ([0; 3], false), ([128; 3], true), ([127; 3], false), ([120, 124, 128], false)] {
            for size in [(1, 1), (640, 400), (3000, 20)] {
                assert_eq!(of(&picture(size, |_, _| grey)), Found { accent: None, light }, "{grey:?}, {size:?}");
            }
        }
        // stripes of two colours as clear as each other: the one there is more of, never what lies between the two
        let stripes = |x: f32, _: f32| if (x * 40.0).fract() < 0.6 { [0, 130, 60] } else { [125, 70, 130] };
        for size in [(1600, 900), (800, 450), (200, 100)] {
            let accent = of(&picture(size, stripes)).accent.unwrap();
            usable(accent, "stripes");
            assert!(apart(accent, [0, 130, 60]) < 5.0, "{size:?}: {accent:?}");
        }
        // black and white ones have no colour
        assert_eq!(of(&picture((900, 500), |x, _| if (x * 31.0).fract() < 0.5 { [0; 3] } else { [255; 3] })).accent, None);
    }

    /// Pictures that are just on one side of the middle, made smaller as programs do it: they stay on that side.
    #[test]
    fn how_light_a_picture_is_does_not_hang_on_its_size() {
        for middle in [124.0, 126.0, 129.0, 131.0] {
            let p = picture((1800, 1200), |x, y| {
                let v = middle + 110.0 * (x * 40.0).sin() * (y * 25.0).cos();
                [v.round() as u8; 3]
            });
            let sum: f64 = p.data.iter().map(|v| f64::from(*v)).sum::<f64>() / p.data.len() as f64;
            assert!((sum - 127.5).abs() < 6.0, "near the border: {sum}");
            for (w, h) in [(1800, 1200), (900, 600), (257, 171), (180, 120), (60, 40)] {
                let mut out = vec![0; w * h * 4];
                scaler::cover(&p, &Facts::default().place((1800, 1200), (w, h)), &mut out, w, h, || false);
                let data = out.as_chunks::<4>().0.iter().flat_map(|[b, g, r, _]| [*r, *g, *b]).collect();
                assert_eq!(of(&Picture { w, h, alpha: false, data }).light, sum >= 127.5, "{sum} at {w} x {h}");
            }
        }
    }

    #[test]
    fn a_text_files_colour_is_made_usable() {
        let of = |text: &str| said(&Facts::parse(text));
        assert_eq!(of("accent = #ffc6d6\nstrong = #f78fb0"), Some(fit([0xf7, 0x8f, 0xb0])));
        assert_eq!(of("accent = #ffc6d6"), Some(fit([0xff, 0xc6, 0xd6])));
        assert_eq!(of("strong = #b5483c"), Some([0xb5, 0x48, 0x3c]), "that one can be used as it is");
        assert_eq!(of("title = x\ntint = #101b42"), None);
    }

    #[test]
    fn a_picture_is_worked_out_once() {
        let dir = Folder::new("wallcolours");
        let (cache, file) = (dir.0.join("cache/colors"), dir.file("my walk = 1.png", "abc"));
        let read = Cell::new(0);
        let of = |file: &Path, c: Rgb| {
            let decode = || {
                read.set(read.get() + 1);
                Some(picture((8, 8), |_, _| c))
            };
            found_in(&cache, file, decode)
        };
        let red = of(&file, RED);
        assert_eq!((red, of(&file, [0, 0, 255]), read.get()), (Some(Found { accent: Some(fit(RED)), light: false }), red, 1));
        // another file has its own line, one without colour too, also when its name ends as the other's
        let other = dir.file("your my walk = 1.png", "abc");
        assert_eq!(of(&other, [200; 3]), Some(Found { accent: None, light: true }));
        assert_eq!((of(&other, RED).unwrap().accent, of(&file, SKY), read.get()), (None, red, 2));
        // the file is another one now: worked out again, and the old line goes
        std::fs::write(&file, "abcd").unwrap();
        let sky = of(&file, SKY);
        assert_ne!(sky, red);
        assert_eq!((of(&file, RED), read.get()), (sky, 3));
        let kept = || std::fs::read_to_string(&cache).unwrap().lines().count();
        assert_eq!(kept(), 3);
        // written again with as many bytes: its time says so
        let when = std::fs::metadata(&file).unwrap().modified().unwrap() + std::time::Duration::from_nanos(1);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(when).unwrap();
        of(&file, RED);
        assert_eq!((read.get(), kept()), (4, 3));
        // one that cannot be read is not kept, and one that is not there is not asked for
        let bad = dir.file("bad.png", "");
        assert_eq!(found_in(&cache, &bad, || None), None);
        assert_eq!(found_in(&cache, Path::new("/no/picture.png"), || panic!("it is read")), None);
        assert_eq!(kept(), 3);
        // a cache of another version, and one that is damaged, count as none
        for text in ["# yggdrasil wallpaper colors 0\n1 2.3 dark none /x\n", "\0\0", &format!("{HEAD}\n1 2 3\n\nlight\n")] {
            std::fs::write(&cache, text).unwrap();
            let before = read.get();
            assert_eq!((of(&file, RED), of(&file, RED), read.get()), (red, red, before + 1), "{text:?}");
        }
        // it does not grow without end
        std::fs::write(&cache, format!("{HEAD}\n{}", "1 2.3 dark none /x\n".repeat(2 * KEPT))).unwrap();
        of(&file, RED);
        assert_eq!(kept(), KEPT + 1);
    }

    /// Without a folder to write in it is worked out each time.
    #[test]
    fn it_goes_without_a_cache() {
        let dir = Folder::new("wallcolours-none");
        let file = dir.file("a.png", "x");
        for _ in 0..2 {
            assert!(found_in(&file.join("no/folder"), &file, || Some(picture((2, 2), |_, _| RED))).unwrap().accent.is_some());
        }
    }
}
