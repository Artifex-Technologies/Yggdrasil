//! `yggdrasil-pictures --save-as NEW FILE`: the picture in FILE as a new file, a JPEG or a PNG by the ending of NEW. For the file manager's
//! "Convert to": the picture is read by the locked-in process (reader.rs), and what is written here comes from its pixels alone. The
//! new one is upright, its colors are the screen's (sRGB) with eight bits each, and it keeps when and where a photo was made. Of a
//! moving one it is the first picture. NEW must not be there yet.

use crate::reader::{self, Picture};
use image::codecs::{jpeg::JpegEncoder, png::PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// The argument that asks for this.
pub const SAVE: &str = "--save-as";
/// How good a JPEG is, out of 100: nobody sees a difference, and it is about as large as a phone's own.
const QUALITY: u8 = 92;

/// Err: why there is none, in words that go behind the file's name.
pub fn save(exe: &Path, new: &Path, file: &Path) -> Result<(), String> {
    let ending = new.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let write: fn(&Picture, BufWriter<&File>) -> Result<(), String> = match ending.as_str() {
        "jpg" | "jpeg" => jpeg,
        "png" => png,
        _ => return Err("only .jpg and .png can be written".into()),
    };
    let pic = reader::read(exe, file, &AtomicBool::new(false))?;
    let out = File::create_new(new).map_err(|e| e.to_string())?;
    write(&pic, BufWriter::new(&out)).inspect_err(|_| drop(std::fs::remove_file(new)))
}

fn first(pic: &Picture) -> (u32, u32, &[u8]) {
    let at = pic.made.levels.first().or_else(|| pic.made.frames.first().map(|f| &f.pixels)).expect("one with none is not read");
    (at.w, at.h, pic.pixels(at))
}

/// White where the picture is see-through: a JPEG has nothing for that.
fn jpeg(pic: &Picture, mut to: BufWriter<&File>) -> Result<(), String> {
    let (w, h, px) = first(pic);
    let rgb: Vec<u8> = px.as_chunks::<4>().0.iter().flat_map(|[r, g, b, a]| [r, g, b].map(|c| c.saturating_add(255 - a))).collect();
    let mut e = JpegEncoder::new_with_quality(&mut to, QUALITY);
    let _ = e.set_exif_metadata(pic.made.about.clone());
    e.write_image(&rgb, w, h, ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
    to.flush().map_err(|e| e.to_string())
}

fn png(pic: &Picture, mut to: BufWriter<&File>) -> Result<(), String> {
    let (w, h, px) = first(pic);
    let mut e = PngEncoder::new(&mut to);
    let _ = (!pic.made.about.is_empty()).then(|| e.set_exif_metadata(pic.made.about.clone()));
    let px = px.as_chunks::<4>().0;
    let done = if pic.made.clear {
        // (the pixels are multiplied by how much they cover, and a file has them plain)
        let plain = |c: u8, a: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
        let all: Vec<u8> = px.iter().flat_map(|&[r, g, b, a]| [plain(r, a), plain(g, a), plain(b, a), a]).collect();
        e.write_image(&all, w, h, ExtendedColorType::Rgba8)
    } else {
        let all: Vec<u8> = px.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]).collect();
        e.write_image(&all, w, h, ExtendedColorType::Rgb8)
    };
    done.map_err(|e| e.to_string())?;
    to.flush().map_err(|e| e.to_string())
}
