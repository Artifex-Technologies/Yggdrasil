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

/// What a picture could try that has taken the process over: each ends it (SIGSYS). A debug build alone has these.
#[test]
#[cfg(debug_assertions)]
fn nothing_but_reading_is_possible() {
    let png = folder("lock").join("a.png");
    image::RgbImage::new(4, 4).save(&png).unwrap();
    for what in ["open", "write", "run", "net", "socket", "thread", "code", "signal"] {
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
