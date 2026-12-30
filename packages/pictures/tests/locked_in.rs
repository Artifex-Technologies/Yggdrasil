//! The process that reads a picture, as the viewer starts it: it reads what it is given, and can do nothing else.

use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use yggdrasil_pictures::reader;

const EXE: &str = env!("CARGO_BIN_EXE_yggdrasil-pictures");

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("yggdrasil-pictures-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn read(p: &Path) -> Result<reader::Picture, String> {
    reader::read(Path::new(EXE), p, &AtomicBool::new(false))
}

/// What a picture could try that has taken the process over: each ends it (SIGSYS), or is refused. A debug build alone has these.
#[test]
#[cfg(debug_assertions)]
fn nothing_but_reading_is_possible() {
    let png = folder("lock").join("a.png");
    image::RgbImage::new(4, 4).save(&png).unwrap();
    for what in ["open", "write"] {
        let out = Command::new(EXE).args([reader::READ, "1000000", what]).stdin(Stdio::null()).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stderr), format!("went on: {what} false\n"));
        assert_eq!(out.status.code(), Some(3));
    }
    for what in ["run", "net", "socket", "thread", "code", "signal"] {
        let out = Command::new(EXE)
            .args([reader::READ, "1000000", what])
            .stdin(std::fs::File::open(&png).unwrap())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(out.status.signal(), Some(libc::SIGSYS), "{what}: {:?} {}", out.status, String::from_utf8_lossy(&out.stderr));
    }
    // (the same way without anything forbidden comes to its end)
    let out = Command::new(EXE).args([reader::READ, "1000000", "nothing"]).stdin(Stdio::null()).output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(!Path::new("/tmp/yggdrasil-pictures-was-here").exists());
    std::fs::remove_dir_all(png.parent().unwrap()).unwrap();
}

/// Every kind of picture is read in there: a call that one of them needs and that is not allowed would end it.
#[test]
fn every_kind_is_read_locked_in() {
    let d = folder("kinds");
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(900, 600, |x, y| image::Rgb([x as u8, y as u8, (x * y) as u8])));
    for (ending, format) in [
        ("png", "PNG"),
        ("jpg", "JPEG"),
        ("gif", "GIF"),
        ("webp", "WebP"),
        ("bmp", "BMP"),
        ("tif", "TIFF"),
        ("qoi", "QOI"),
        ("tga", "TGA"),
        ("ppm", "PNM"),
    ] {
        let p = d.join(format!("a.{ending}"));
        img.save(&p).unwrap();
        let pic = read(&p).unwrap_or_else(|e| panic!("{ending}: {e}"));
        assert_eq!((pic.made.w, pic.made.h, pic.made.format.as_str()), (900, 600, format));
        assert_eq!(pic.pixels(&pic.made.levels[0]).len(), 900 * 600 * 4);
    }
    let ico = d.join("a.ico");
    img.thumbnail(64, 64).to_rgba8().save(&ico).unwrap();
    assert_eq!(read(&ico).unwrap().made.format, "ICO");
    // with letters: their fonts are opened before the lock
    let svg = d.join("a.svg");
    std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="30"><text x="5" y="20">Text</text></svg>"#).unwrap();
    assert_eq!(read(&svg).unwrap().made.format, "SVG");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn what_cannot_be_read_says_why() {
    let d = folder("bad");
    let at = |name: &str, data: &[u8]| {
        std::fs::write(d.join(name), data).unwrap();
        read(&d.join(name)).err().unwrap_or_else(|| panic!("{name}"))
    };
    assert_eq!(at("a.png", b"hello"), "this kind of picture is not known here");
    assert_eq!(at("empty.png", b""), "this kind of picture is not known here");
    let mut png = vec![];
    image::DynamicImage::new_rgb8(300, 300).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    assert!(!at("half.png", &png[..png.len() / 2]).is_empty());
    assert_eq!(read(&d.join("none.png")).err().unwrap(), "it is not there any more");
    assert_eq!(read(&d).err().unwrap(), "it is no file");
    let stopped = reader::read(Path::new(EXE), &d.join("half.png"), &AtomicBool::new(true));
    assert!(stopped.is_err());
    std::fs::remove_dir_all(&d).unwrap();
}

/// The pictures of phones, small ones made for this test: a red, a green, a blue, and a yellow quarter.
#[test]
fn heic_and_avif_are_read_locked_in() {
    let at = |name: &str| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures").join(name);
    let quarters = [[200, 40, 40], [40, 180, 60], [40, 60, 200], [230, 210, 60]];
    // the middle of each quarter, as it is read (a turned one says so in the file, and is upright then)
    let see = |name: &str, size: (u32, u32), format: &str, cover: u8, expected: [[u8; 3]; 4]| {
        let pic = read(&at(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((pic.made.w, pic.made.h, pic.made.format.as_str(), pic.made.clear), (size.0, size.1, format, cover != 255), "{name}");
        let px = pic.pixels(&pic.made.levels[0]);
        for (i, color) in expected.iter().enumerate() {
            let (x, y) = (size.0 / 4 + (i as u32 % 2) * size.0 / 2, size.1 / 4 + (i as u32 / 2) * size.1 / 2);
            let p = &px[(y * size.0 + x) as usize * 4..][..4];
            let near = |a: u8, b: u8| a.abs_diff((b as u32 * cover as u32 / 255) as u8) <= 6;
            assert!((0..3).all(|c| near(p[c], color[c])) && p[3].abs_diff(cover) <= 1, "{name}, quarter {i}: {p:?}, not {color:?}");
        }
    };
    see("plain.heic", (96, 64), "HEIC", 255, quarters);
    see("tiles.heic", (200, 150), "HEIC", 255, quarters);
    see("clear.heic", (96, 64), "HEIC", 128, quarters);
    see("ten.avif", (96, 64), "AVIF", 255, quarters);
    let [a, b, c, d] = quarters;
    see("turned.avif", (64, 96), "AVIF", 255, [b, d, a, c]);
    // a phone's colors (Display P3): the same numbers are a stronger red and green there
    let p3 = read(&at("p3.avif")).unwrap();
    let px = p3.pixels(&p3.made.levels[0]);
    let p = |x: usize, y: usize| &px[(y * 96 + x) * 4..][..3];
    assert!(p(24, 16)[0] > 210 && p(24, 16)[1] < 30 && p(72, 16)[1] > 180 && p(72, 16)[0] < 20, "{:?} {:?}", p(24, 16), p(72, 16));
    let moving = read(&at("moving.avif")).unwrap();
    assert_eq!(moving.made.frames.iter().map(|f| f.ms).collect::<Vec<_>>(), [250; 3]);
    let first = |i: usize| moving.pixels(&moving.made.frames[i].pixels)[..3].to_vec();
    assert!(first(0)[0] > 190 && first(1)[0] < 50 && first(2)[0] > 190);

    // cut short, or with a wrong part in it: words, and never the end of the window
    let d = folder("photos");
    for name in ["plain.heic", "tiles.heic", "ten.avif", "moving.avif"] {
        let whole = std::fs::read(at(name)).unwrap();
        for cut in [20, whole.len() / 3, whole.len() / 2, whole.len() - 9] {
            std::fs::write(d.join(name), &whole[..cut]).unwrap();
            if let Err(why) = read(&d.join(name)) {
                assert!(why.starts_with("it "), "{name} at {cut}: {why}");
            }
        }
        for i in (12..whole.len()).step_by(whole.len() / 40 + 1) {
            let mut wrong = whole.clone();
            wrong[i] ^= 0xff;
            std::fs::write(d.join(name), &wrong).unwrap();
            if let Err(why) = read(&d.join(name)) {
                assert!(why.starts_with("it "), "{name} with a wrong byte at {i}: {why}");
            }
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
}
