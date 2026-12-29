//! start-picture: a picture of one's own on the start button (Settings > Appearance, the bar's page), run as the person:
//!
//!   start-picture set FILE     PNG, JPEG, WebP or SVG: checked, scaled down and written to yggdrasil_conf::start_picture::path()
//!   start-picture reset        the operating system's logo again
//!
//! The panel never opens the chosen file, only the small PNG written here. A picture can be made to use up the memory or to never
//! end, so this program of its own has little of both: it ends then, and Settings says that the picture could not be read. What an
//! SVG names (another file, an address) is not opened. Exit codes: 0 done, 1 it cannot be used (why on standard error, in words for
//! the person), 2 a wrong command.

use std::fs::{self, OpenOptions};
use std::io::{Cursor, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use yggdrasil_conf::start_picture::{self, SIDE};

use crate::bootscreen::shrink;

const FILE: u64 = 32 << 20;
/// So many pixels, at 4 bytes each while it is unpacked, some more for a picture of 16 bits.
const PIXELS: u64 = 50_000_000;
const MEMORY: u64 = 1 << 30;
const SECONDS: u64 = 20;

const NOT_ONE: &str = "This is not a picture that can be used here: PNG, JPEG, WebP or SVG.";
const BROKEN: &str = "This picture is damaged or not complete.";

pub fn main(argv: &[String]) -> i32 {
    // SAFETY: plain calls that only lower this process's own limits
    unsafe {
        let most = |n: u64| libc::rlimit { rlim_cur: n, rlim_max: n };
        libc::setrlimit(libc::RLIMIT_AS, &most(MEMORY));
        libc::setrlimit(libc::RLIMIT_CPU, &most(SECONDS));
        libc::setrlimit(libc::RLIMIT_CORE, &most(0));
    }
    run(argv, &start_picture::path())
}

fn run(argv: &[String], to: &Path) -> i32 {
    let done = match argv.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["set", file] => small(Path::new(file)).and_then(|p| write(&p, to).map_err(|e| format!("The picture could not be saved: {e}"))),
        ["reset"] => match fs::remove_file(to) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("The picture could not be removed: {e}")),
            _ => Ok(()),
        },
        _ => {
            eprintln!("usage: start-picture set FILE | reset");
            return 2;
        }
    };
    match done {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}

/// The file's picture whole in a small square, what is beside it see-through.
fn small(file: &Path) -> Result<RgbaImage, String> {
    let data = read(file)?;
    let picture = match image::guess_format(&data) {
        Ok(kind @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)) => pixels(&data, kind)?,
        Ok(_) => return Err(NOT_ONE.into()),
        Err(_) => drawing(&data)?,
    };
    if picture.pixels().all(|p| p.0[3] == 0) {
        return Err("There is nothing to see in this picture.".into());
    }
    Ok(picture)
}

/// All of a plain file. Opened without waiting: a pipe has no end, and nobody may ever write to it.
fn read(file: &Path) -> Result<Vec<u8>, String> {
    let shut = |e: std::io::Error| format!("The file cannot be opened: {e}");
    let open = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(file).map_err(shut)?;
    if !open.metadata().map_err(shut)?.is_file() {
        return Err(NOT_ONE.into());
    }
    let mut data = vec![];
    open.take(FILE + 1).read_to_end(&mut data).map_err(shut)?;
    if data.len() as u64 > FILE {
        return Err("This file is too large: 32 MB at most.".into());
    }
    Ok(data)
}

fn pixels(data: &[u8], kind: ImageFormat) -> Result<RgbaImage, String> {
    let broken = |_| BROKEN.to_string();
    let mut decoder = ImageReader::with_format(Cursor::new(data), kind).into_decoder().map_err(broken)?;
    let (w, h) = decoder.dimensions();
    // (looked at before anything is unpacked: a small file can hold a picture that fills the memory)
    if u64::from(w) * u64::from(h) > PIXELS {
        return Err(format!("This picture is too large: {w} x {h} pixels, and 50 million are the most."));
    }
    let turned = decoder.orientation().map_err(broken)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(broken)?;
    picture.apply_orientation(turned);
    let mut rgba = picture.into_rgba8();
    // what is see-through has a colour too, which is not to run into its neighbours'
    for p in rgba.pixels_mut() {
        let a = u16::from(p.0[3]);
        (0..3).for_each(|c| p.0[c] = ((u16::from(p.0[c]) * a + 127) / 255) as u8);
    }
    let (w, h) = (rgba.width(), rgba.height());
    let side = w.max(h).min(SIDE);
    let fit = |n: u32| ((u64::from(n) * u64::from(side) + u64::from(w.max(h)) / 2) / u64::from(w.max(h))).max(1) as u32;
    let (tw, th) = (fit(w), fit(h));
    let scaled = if (tw, th) == (w, h) { rgba } else { shrink(DynamicImage::ImageRgba8(rgba), tw, th) };
    let mut out = RgbaImage::new(side, side);
    for (x, y, p) in scaled.enumerate_pixels() {
        let a = u16::from(p.0[3]);
        let own = |c: u8| (u16::from(c) * 255 + a / 2).checked_div(a).unwrap_or(0).min(255) as u8;
        out.put_pixel(x + (side - tw) / 2, y + (side - th) / 2, image::Rgba([own(p.0[0]), own(p.0[1]), own(p.0[2]), p.0[3]]));
    }
    Ok(out)
}

fn drawing(data: &[u8]) -> Result<RgbaImage, String> {
    use resvg::{tiny_skia, usvg};
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_data(data, &options).map_err(|_| NOT_ONE.to_string())?;
    let (w, h, side) = (tree.size().width(), tree.size().height(), SIDE as f32);
    let scale = side / w.max(h);
    let middle = tiny_skia::Transform::from_scale(scale, scale).post_translate((side - w * scale) / 2.0, (side - h * scale) / 2.0);
    let mut pix = tiny_skia::Pixmap::new(SIDE, SIDE).ok_or(BROKEN)?;
    resvg::render(&tree, middle, &mut pix.as_mut());
    let plain = pix.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    RgbaImage::from_raw(SIDE, SIDE, plain.collect()).ok_or(BROKEN.into())
}

/// Written beside it and put in its place whole, so the panel never reads half of it.
fn write(picture: &RgbaImage, to: &Path) -> std::io::Result<()> {
    let mut png = vec![];
    picture.write_to(&mut Cursor::new(&mut png), ImageFormat::Png).map_err(std::io::Error::other)?;
    fs::create_dir_all(to.parent().ok_or(std::io::ErrorKind::NotFound)?)?;
    let part = to.with_extension(format!("part-{}", std::process::id()));
    let _ = fs::remove_file(&part);
    let written = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part).and_then(|mut f| f.write_all(&png));
    let done = written.and_then(|()| fs::rename(&part, to));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("start-picture-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Dir(d)
        }

        fn file(&self, name: &str, data: &[u8]) -> std::path::PathBuf {
            fs::write(self.0.join(name), data).unwrap();
            self.0.join(name)
        }

        fn set(&self, file: &Path) -> i32 {
            run(&["set".into(), file.to_string_lossy().into_owned()], &self.0.join("conf").join(start_picture::NAME))
        }

        fn made(&self) -> Option<RgbaImage> {
            let data = fs::read(self.0.join("conf").join(start_picture::NAME)).ok()?;
            assert!(start_picture::is_ours(&data), "the panel takes it");
            Some(image::load_from_memory(&data).unwrap().into_rgba8())
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn near(a: Rgba<u8>, b: [u8; 4]) -> bool {
        a.0.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6)
    }

    #[test]
    fn each_kind_becomes_a_small_square_with_the_picture_whole() {
        let d = Dir::new("kinds");
        // twice as wide as high, red on the left and blue on the right
        let wide = RgbaImage::from_fn(600, 300, |x, _| if x < 300 { Rgba([200, 0, 0, 255]) } else { Rgba([0, 0, 200, 255]) });
        for (kind, name) in [(ImageFormat::Png, "a.png"), (ImageFormat::Jpeg, "a.jpg"), (ImageFormat::WebP, "a.webp")] {
            let mut data = vec![];
            let picture = DynamicImage::ImageRgba8(wide.clone());
            let picture = if kind == ImageFormat::Jpeg { DynamicImage::ImageRgb8(picture.into_rgb8()) } else { picture };
            picture.write_to(&mut Cursor::new(&mut data), kind).unwrap();
            assert_eq!(d.set(&d.file(name, &data)), 0, "{name}");
            let made = d.made().unwrap();
            assert_eq!(made.dimensions(), (SIDE, SIDE));
            let at = |x, y| *made.get_pixel(x, y);
            assert!(
                near(at(20, 64), [200, 0, 0, 255]) && near(at(108, 64), [0, 0, 200, 255]),
                "{name}: {:?} {:?}",
                at(20, 64),
                at(108, 64)
            );
            assert!(at(20, 10).0[3] == 0 && at(20, 118).0[3] == 0, "{name}: see-through above and below");
        }
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='20'><rect width='10' height='20' fill='#00c800'/></svg>";
        assert_eq!(d.set(&d.file("a.svg", svg)), 0);
        let made = d.made().unwrap();
        assert!(near(*made.get_pixel(64, 5), [0, 200, 0, 255]) && made.get_pixel(10, 64).0[3] == 0);
        // the logo again, also when it is there already
        for _ in 0..2 {
            assert_eq!(run(&["reset".into()], &d.0.join("conf").join(start_picture::NAME)), 0);
            assert!(d.made().is_none());
        }
    }

    /// A small one is not blown up here, and the colour of what is see-through does not show at the edges.
    #[test]
    fn a_small_picture_keeps_its_size_and_edges_their_colour() {
        let d = Dir::new("small");
        let dot =
            |side: u32| RgbaImage::from_fn(side, side, |x, _| if x < side / 2 { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 0]) });
        for side in [16, 1000] {
            let file = d.0.join("a.png");
            dot(side).save(&file).unwrap();
            assert_eq!(d.set(&file), 0);
            let made = d.made().unwrap();
            assert_eq!(made.width(), side.min(SIDE));
            assert!(made.pixels().filter(|p| p.0[3] > 8).all(|p| p.0[..3].iter().all(|c| *c > 240)), "{side}: a dark edge");
        }
    }

    #[test]
    fn what_cannot_be_used_is_said_and_changes_nothing() {
        let d = Dir::new("bad");
        RgbaImage::from_pixel(8, 8, Rgba([1, 2, 3, 255])).save(d.0.join("good.png")).unwrap();
        assert_eq!(d.set(&d.0.join("good.png")), 0);
        let before = d.made();
        let good = fs::read(d.0.join("good.png")).unwrap();
        let mut huge = good.clone();
        huge[16..24].copy_from_slice(&[0, 0, 200, 0, 0, 0, 200, 0]); // it says it is 51200 x 51200
        let crc = png_crc(&huge[12..29]);
        huge[29..33].copy_from_slice(&crc.to_be_bytes());
        let empty = b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>";
        let names = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'><image width='8' height='8' href='{}'/></svg>",
            d.0.join("good.png").display()
        );
        let bad: [(&str, Vec<u8>, &str); 7] = [
            ("huge.png", huge, "too large"),
            ("half.png", good[..good.len() / 2].to_vec(), BROKEN),
            ("text.png", b"hello".to_vec(), NOT_ONE),
            ("none.png", vec![], NOT_ONE),
            ("film.gif", b"GIF89a\x01\0\x01\0".to_vec(), NOT_ONE),
            ("empty.svg", empty.to_vec(), "nothing to see"),
            // another file that an SVG names is not read, so nothing is left to see
            ("names.svg", names.into_bytes(), "nothing to see"),
        ];
        for (name, data, why) in bad {
            let file = d.file(name, &data);
            let said = small(&file).unwrap_err();
            assert!(said.contains(why), "{name}: {said}");
            assert_eq!(d.set(&file), 1, "{name}");
            assert_eq!(d.made(), before, "{name}: the one before stays");
        }
        let long = d.0.join("long.png");
        fs::File::create(&long).unwrap().set_len(FILE + 1).unwrap();
        assert!(small(&long).unwrap_err().contains("32 MB"));
        assert!(small(&d.0).is_err() && small(Path::new("/dev/zero")).is_err() && small(&d.0.join("gone")).is_err());
        assert_eq!(run(&["set".into()], &d.0.join("x")), 2);
        assert_eq!(fs::read_dir(d.0.join("conf")).unwrap().count(), 1, "nothing is left beside it");
    }

    fn png_crc(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }))
    }
}
