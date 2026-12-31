//! `yggdrasil-pictures --save-as NEW FILE`, which the file manager's "Convert to" runs.

use image::{metadata::Orientation, DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let d = std::env::temp_dir().join(format!("yggdrasil-pictures-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Folder(d)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn save(new: &Path, file: &Path) -> Result<(), String> {
    let out = Command::new(env!("CARGO_BIN_EXE_yggdrasil-pictures")).arg("--save-as").arg(new).arg(file).output().unwrap();
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8(out.stderr).unwrap().trim().into())
    }
}

/// The picture, how it says it is turned, and what it says of itself.
fn read(p: &Path) -> (DynamicImage, Orientation, Vec<u8>) {
    let mut d = ImageReader::open(p).unwrap().with_guessed_format().unwrap().into_decoder().unwrap();
    let (turned, about) = (d.orientation().unwrap(), d.exif_metadata().unwrap().unwrap_or_default());
    (DynamicImage::from_decoder(d).unwrap(), turned, about)
}

fn near(p: [u8; 4], q: [u8; 4]) -> bool {
    p.iter().zip(q).all(|(a, b)| a.abs_diff(b) <= 6)
}

/// A phone held upright: the file has the picture lying down and says so.
#[test]
fn a_photo_is_upright_and_keeps_its_day() {
    let d = Folder::new("save-photo");
    let photo = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures/photo.heic");
    let has = |all: &[u8], what: &str| all.windows(what.len()).any(|w| w == what.as_bytes());
    for name in ["new.jpg", "new.png"] {
        let new = d.0.join(name);
        save(&new, &photo).unwrap();
        let (img, turned, about) = read(&new);
        assert_eq!((img.width(), img.height(), turned), (64, 96, Orientation::NoTransforms), "{name}");
        assert!(has(&about, "Test camera") && has(&about, "2026:05:04 03:02:01"), "{name}");
        let img = img.to_rgba8();
        // (blue, red, yellow, green, from the upper left on)
        let quarters = [(16, 24, [40, 60, 200]), (48, 24, [200, 40, 40]), (16, 72, [230, 210, 60]), (48, 72, [40, 180, 60])];
        for (x, y, [r, g, b]) in quarters {
            assert!(near(img.get_pixel(x, y).0, [r, g, b, 255]), "{name} {x} {y}: {:?}", img.get_pixel(x, y));
        }
    }
}

#[test]
fn what_is_see_through_stays_so_or_gets_white() {
    let d = Folder::new("save-clear");
    let from = d.0.join("from.webp");
    let at = |x: u32, _| image::Rgba(if x < 32 { [200, 40, 40, 128] } else { [0, 0, 0, 0] });
    image::RgbaImage::from_fn(64, 64, at).save(&from).unwrap();
    let (png, jpg) = (d.0.join("a.png"), d.0.join("a.jpg"));
    save(&png, &from).unwrap();
    save(&jpg, &from).unwrap();
    let (png, jpg) = (read(&png).0.to_rgba8(), read(&jpg).0);
    assert!(near(png.get_pixel(9, 9).0, [200, 40, 40, 128]) && png.get_pixel(50, 9).0[3] == 0, "{:?}", png.get_pixel(9, 9));
    assert!(!jpg.color().has_alpha());
    let jpg = jpg.to_rgba8();
    assert!(near(jpg.get_pixel(9, 9).0, [227, 147, 147, 255]) && near(jpg.get_pixel(50, 9).0, [255; 4]), "{:?}", jpg.get_pixel(9, 9));
}

#[test]
fn nothing_is_replaced_and_a_reason_is_said() {
    let d = Folder::new("save-not");
    let (from, there, bad) = (d.0.join("from.bmp"), d.0.join("there.png"), d.0.join("bad.png"));
    image::RgbImage::new(4, 4).save_with_format(&from, ImageFormat::Bmp).unwrap();
    std::fs::write(&there, "mine").unwrap();
    std::fs::write(&bad, "no picture").unwrap();
    assert!(save(&there, &from).unwrap_err().contains("exists"));
    assert_eq!(std::fs::read(&there).unwrap(), b"mine");
    assert_eq!(save(&d.0.join("new.tiff"), &from).unwrap_err(), "only .jpg and .png can be written");
    assert_eq!(save(&d.0.join("new.png"), &bad).unwrap_err(), "this kind of picture is not known here");
    assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 3);
}
