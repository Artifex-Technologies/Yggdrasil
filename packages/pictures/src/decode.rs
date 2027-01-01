//! What the locked-in process does: a picture from the bytes of a file, as pixels that can be shown as they are. In them the picture is
//! upright, its colors are the screen's (sRGB), and see-through ones are multiplied by how much they cover.
//!
//! It writes the pixels one after another, then a description of them in JSON (`Made`), and that one's length as the last eight bytes.

use image::{metadata::Orientation, AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Write};

/// The longest side that a drawing without pixels of its own (SVG) is made with.
const DRAWN: f32 = 4096.0;
/// Copies of half the size are made until the longest side is this at most.
const SMALLEST: u32 = 512;
/// A picture in a moving one stays for this long at least, in milliseconds. (Many say 0 and mean "as usual".)
const QUICKEST: u32 = 20;
const USUAL: u32 = 100;

/// Pixels in what was written: where they begin, and how many there are. Four bytes each: red, green, blue, cover.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pixels {
    pub at: u64,
    pub w: u32,
    pub h: u32,
}

/// One picture of a moving one, with the milliseconds that it stays.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub pixels: Pixels,
    pub ms: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Made {
    /// How large the picture is, upright.
    pub w: u32,
    pub h: u32,
    pub format: String,
    /// The picture, then copies of it, each half as large as the one before. Empty for a moving one.
    pub levels: Vec<Pixels>,
    /// The pictures of a moving one.
    pub frames: Vec<Frame>,
    /// A moving one is longer than what there is room for.
    pub cut: bool,
    /// Some of it is see-through.
    pub clear: bool,
    /// What a photo says of itself (EXIF), as it is in the file, but that it is upright. Nothing here reads it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<u8>,
}

/// Where the pixels go, and how many bytes of them there may be.
struct Out<'a> {
    to: &'a mut dyn Write,
    at: u64,
    room: u64,
}

impl Out<'_> {
    fn fits(&self, w: u32, h: u32) -> bool {
        w as u64 * h as u64 * 4 <= self.room - self.at
    }

    fn put(&mut self, img: &RgbaImage) -> Result<Pixels, String> {
        if !self.fits(img.width(), img.height()) {
            return Err(TOO_LARGE.into());
        }
        let p = Pixels { at: self.at, w: img.width(), h: img.height() };
        self.to.write_all(img.as_raw()).map_err(|e| e.to_string())?;
        self.at += img.as_raw().len() as u64;
        Ok(p)
    }
}

pub const TOO_LARGE: &str = "there isn't enough memory for a picture this large";
pub const UNKNOWN: &str = "this picture format isn't supported";
/// More than this is not kept of what a photo says of itself: a JPEG has no room for it.
const ABOUT: usize = 65_000;
const DAMAGED: &str = "it's damaged";
const RARE: &str = "it's a rare kind of picture that isn't supported";

/// The reason in words for the person.
fn why(e: image::ImageError) -> String {
    match e {
        image::ImageError::Limits(_) => TOO_LARGE,
        image::ImageError::Unsupported(_) => RARE,
        _ => DAMAGED,
    }
    .into()
}

/// Reads the picture in DATA and writes it to TO; ROOM: how many bytes of pixels there may be. FONTS are for the text in a drawing.
pub fn decode(data: &[u8], fonts: Vec<Vec<u8>>, room: u64, to: &mut dyn Write) -> Result<(), String> {
    let mut out = Out { to, at: 0, room };
    let made = if is_jxl(data) {
        let d = jxl_oxide::integration::JxlDecoder::new(Cursor::new(data)).map_err(|_| DAMAGED)?;
        still(d, "JPEG XL", &mut out)?
    } else if let Some(format) = heif(data) {
        photo(data, format, &mut out)?
    } else if let Ok(format) = image::guess_format(data) {
        raster(data, format, &mut out)?
    } else if is_svg(data) {
        drawing(data, fonts, &mut out)?
    } else if tga(data) {
        raster(data, ImageFormat::Tga, &mut out)?
    } else {
        return Err(UNKNOWN.into());
    };
    let told = serde_json::to_vec(&made).map_err(|e| e.to_string())?;
    let mut end = |b: &[u8]| out.to.write_all(b).map_err(|e| e.to_string());
    end(&told)?;
    end(&(told.len() as u64).to_le_bytes())
}

fn is_jxl(data: &[u8]) -> bool {
    data.starts_with(&[0xff, 0x0a]) || data.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

/// "HEIC" or "AVIF", by the names of kinds at the beginning, or "HEIF" when they do not say which. A video can begin the same way and has
/// none of these.
fn heif(data: &[u8]) -> Option<&'static str> {
    let [a, b, c, d, b'f', b't', b'y', b'p', ..] = *data else { return None };
    let long = (u32::from_be_bytes([a, b, c, d]) as usize).min(data.len());
    let kinds = data.get(8..long)?.as_chunks::<4>().0;
    let one_of = |names: &[&[u8; 4]]| kinds.iter().any(|kind| names.contains(&kind));
    [
        (&[b"avif", b"avis"][..], "AVIF"),
        (&[b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx"], "HEIC"),
        (&[b"mif1", b"mif2", b"msf1"], "HEIF"),
    ]
    .iter()
    .find_map(|(names, says)| one_of(names).then_some(*says))
}

/// TGA has no mark at its beginning: its first bytes have to make sense.
fn tga(data: &[u8]) -> bool {
    matches!(data, [_, 0 | 1, 1..=3 | 9..=11, ..]) && data.len() > 18 && [8, 15, 16, 24, 32].contains(&data[16])
}

pub fn is_svg(data: &[u8]) -> bool {
    let start = &data[..data.len().min(4096)];
    let has = |what: &[u8]| start.windows(what.len()).any(|w| w == what);
    // (or packed: resvg unpacks it)
    has(b"<svg") || has(b":svg") || data.starts_with(&[0x1f, 0x8b])
}

/// Whether a drawing may have text in it, and so needs fonts. (Of a packed one that is not known.)
pub fn may_have_text(data: &[u8]) -> bool {
    is_svg(data) && (data.starts_with(&[0x1f, 0x8b]) || data.windows(5).any(|w| w == b"<text"))
}

fn raster(data: &[u8], format: ImageFormat, out: &mut Out) -> Result<Made, String> {
    let c = || Cursor::new(data);
    match format {
        ImageFormat::Gif => {
            let d = image::codecs::gif::GifDecoder::new(c()).map_err(why)?;
            moving(d.dimensions(), d, "GIF", out)
        }
        ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(c()).map_err(why)?;
            if d.has_animation() {
                moving(d.dimensions(), d, "WebP", out)
            } else {
                still(d, "WebP", out)
            }
        }
        ImageFormat::Png => {
            let d = image::codecs::png::PngDecoder::new(c()).map_err(why)?;
            if d.is_apng().map_err(why)? {
                moving(d.dimensions(), d.apng().map_err(why)?, "PNG", out)
            } else {
                still(d, "PNG", out)
            }
        }
        _ => {
            let name = match format {
                ImageFormat::Jpeg => "JPEG",
                ImageFormat::Bmp => "BMP",
                ImageFormat::Tiff => "TIFF",
                ImageFormat::Qoi => "QOI",
                ImageFormat::Ico => "ICO",
                ImageFormat::Tga => "TGA",
                ImageFormat::Pnm => "PNM",
                _ => return Err(UNKNOWN.into()),
            };
            still(image::ImageReader::with_format(c(), format).into_decoder().map_err(why)?, name, out)
        }
    }
}

fn still(mut d: impl ImageDecoder, format: &str, out: &mut Out) -> Result<Made, String> {
    let (w, h) = d.dimensions();
    // (one with 16 bits for each color takes twice as much while it is read)
    if !out.fits(w, h) || d.total_bytes() > out.room.saturating_mul(2) {
        return Err(TOO_LARGE.into());
    }
    let mut limits = image::Limits::no_limits();
    limits.max_alloc = Some(out.room.saturating_mul(2));
    d.set_limits(limits).map_err(why)?;
    // a phone held upright writes the picture lying down and says so
    let turned = d.orientation().unwrap_or(Orientation::NoTransforms);
    let colors = d.icc_profile().ok().flatten();
    let about = upright(d.exif_metadata().ok().flatten());
    let mut img = DynamicImage::from_decoder(d).map_err(why)?;
    img.apply_orientation(turned);
    let clear = img.color().has_alpha();
    let mut img = img.into_rgba8();
    if let Some(colors) = colors {
        to_screen(&mut img, &colors);
    }
    Ok(Made { about, ..levels(img, format, clear, (w, h), turned, out)? })
}

/// HEIC and AVIF. What reads them turns the picture upright and makes its colors the screen's.
fn photo(data: &[u8], format: &str, out: &mut Out) -> Result<Made, String> {
    use heifer::Error;
    let why = |e: Error| match e {
        Error::LimitExceeded(_) => TOO_LARGE.to_string(),
        Error::Unsupported(_) => RARE.into(),
        _ => DAMAGED.into(),
    };
    // (one thread: the process has no other)
    let options = heifer::Options::new()
        .with_max_threads(1)
        .with_max_pixels((out.room / 4).max(1))
        .with_max_memory_bytes(out.room.saturating_mul(2).max(1))
        .with_fallback_to_coded_color(true);
    if let Some(times) = heifer::read_sequence(data).ok().flatten().filter(|s| s.frames.len() > 1) {
        let all = heifer::decode_sequence_with_options(data, &options).map_err(why)?;
        let ms = times.frames.iter().map(|f| (f.duration * 1000.0).round() as u32);
        let size = (times.width, times.height);
        return play(size, all.zip(ms).map(|(f, ms)| Ok((rgba(f.map_err(why)?)?, ms))), format, out);
    }
    let img = heifer::decode_srgb_rgba8(data, &options).map_err(why)?;
    let (size, clear) = ((img.width, img.height), img.has_alpha);
    let about = upright(heifer::read_metadata(data).ok().and_then(|m| m.exif));
    let pixels = RgbaImage::from_raw(size.0, size.1, img.data).ok_or(DAMAGED)?;
    Ok(Made { about, ..levels(pixels, format, clear, size, Orientation::NoTransforms, out)? })
}

/// What a photo says of itself, for the picture as it is here: turned already.
fn upright(about: Option<Vec<u8>>) -> Vec<u8> {
    let mut about = about.filter(|a| a.len() <= ABOUT).unwrap_or_default();
    let _ = Orientation::remove_from_exif_chunk(&mut about);
    about
}

/// One picture of a moving HEIC or AVIF, with eight bits for each color.
fn rgba(img: heifer::Image) -> Result<RgbaImage, String> {
    RgbaImage::from_raw(img.width, img.height, img.to_rgba8()).ok_or(DAMAGED.into())
}

/// Writes the picture and its smaller copies.
fn levels(mut img: RgbaImage, format: &str, clear: bool, (w, h): (u32, u32), turned: Orientation, out: &mut Out) -> Result<Made, String> {
    let clear = clear && multiply(&mut img);
    let lying = matches!(turned, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH);
    let (w, h) = if lying { (h, w) } else { (w, h) };
    let mut made = Made { w, h, format: format.into(), clear, ..Default::default() };
    made.levels.push(out.put(&img)?);
    while img.width().max(img.height()) > SMALLEST {
        img = half(&img);
        if !out.fits(img.width(), img.height()) {
            break;
        }
        made.levels.push(out.put(&img)?);
    }
    Ok(made)
}

fn moving<'a>(size: (u32, u32), d: impl AnimationDecoder<'a>, format: &str, out: &mut Out) -> Result<Made, String> {
    let frames = d.into_frames().map(|f| {
        let f = f.map_err(why)?;
        let (n, d) = f.delay().numer_denom_ms();
        Ok((f.into_buffer(), n / d.max(1)))
    });
    play(size, frames, format, out)
}

/// The pictures of a moving one, each with its milliseconds.
fn play(
    (w, h): (u32, u32),
    frames: impl Iterator<Item = Result<(RgbaImage, u32), String>>,
    format: &str,
    out: &mut Out,
) -> Result<Made, String> {
    if !out.fits(w, h) {
        return Err(TOO_LARGE.into());
    }
    let mut made = Made { w, h, format: format.into(), ..Default::default() };
    for f in frames {
        let (mut img, ms) = match f {
            Ok(f) => f,
            // what is whole of a damaged one is shown
            Err(_) if !made.frames.is_empty() => break,
            Err(e) => return Err(e),
        };
        if !out.fits(img.width(), img.height()) {
            made.cut = true;
            break;
        }
        made.clear |= multiply(&mut img);
        made.frames.push(Frame { pixels: out.put(&img)?, ms: if ms < QUICKEST { USUAL } else { ms } });
    }
    match made.frames.len() {
        0 => Err("there's no picture in it".into()),
        // (a GIF as a rule: a picture as any other, with what is there of it already)
        1 => {
            made.levels = vec![made.frames.remove(0).pixels];
            Ok(made)
        }
        _ => Ok(made),
    }
}

fn drawing(data: &[u8], fonts: Vec<Vec<u8>>, out: &mut Out) -> Result<Made, String> {
    use resvg::{tiny_skia, usvg};
    let mut o = usvg::Options::default();
    // only pictures that are in the drawing itself (nothing else could be opened in here)
    o.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let db = o.fontdb_mut();
    fonts.into_iter().for_each(|f| db.load_font_data(f));
    let first = |db: &usvg::fontdb::Database, mono: bool| {
        let face = db.faces().find(|f| f.monospaced == mono).or_else(|| db.faces().next());
        face.and_then(|f| Some(f.families.first()?.0.clone()))
    };
    if let (Some(plain), Some(mono)) = (first(db, false), first(db, true)) {
        db.set_sans_serif_family(plain.clone());
        db.set_serif_family(plain.clone());
        db.set_monospace_family(mono);
        o.font_family = plain;
    }
    let tree = usvg::Tree::from_data(data, &o).map_err(|_| DAMAGED)?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    let k = DRAWN / w.max(h);
    let side = |v: f32| ((v * k).round() as u32).max(1);
    let mut map = tiny_skia::Pixmap::new(side(w), side(h)).ok_or(TOO_LARGE)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut map.as_mut());
    let (pw, ph) = (map.width(), map.height());
    // (its pixels are multiplied already)
    let mut img = RgbaImage::from_raw(pw, ph, map.take()).ok_or(TOO_LARGE)?;
    let mut made = Made { w: w.ceil() as u32, h: h.ceil() as u32, format: "SVG".into(), ..Default::default() };
    made.clear = img.pixels().any(|p| p[3] != 255);
    made.levels.push(out.put(&img)?);
    while img.width().max(img.height()) > SMALLEST {
        img = half(&img);
        made.levels.push(out.put(&img)?);
    }
    Ok(made)
}

/// Multiplies the colors by how much they cover; whether any of it is see-through.
fn multiply(img: &mut RgbaImage) -> bool {
    let mut clear = false;
    for p in img.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a != 255 {
            clear = true;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    clear
}

/// The colors as the screen has them (sRGB), when the picture says that its own are others: many phones and cameras do. One whose
/// description cannot be used stays as it is.
fn to_screen(img: &mut RgbaImage, icc: &[u8]) {
    use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
    let Ok(from) = ColorProfile::new_from_slice(icc) else { return };
    if from.color_space != DataColorSpace::Rgb {
        return;
    }
    let Ok(t) = from.create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgba, TransformOptions::default()) else {
        return;
    };
    let wide = img.width() as usize * 4;
    let mut line = vec![0; wide];
    for row in img.chunks_exact_mut(wide) {
        if t.transform(row, &mut line).is_err() {
            return;
        }
        row.copy_from_slice(&line);
    }
}

/// The picture at half its size: each pixel is what four were. The last line and column of an odd one count twice.
fn half(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
    let from = img.as_raw();
    let mut to = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        let a = &from[2 * y * w * 4..][..w * 4];
        let b = &from[(2 * y + 1).min(h - 1) * w * 4..][..w * 4];
        let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
        for x in 0..nw {
            let (l, r) = (2 * x, (2 * x + 1).min(w - 1));
            for c in 0..4 {
                to.push(((a[l][c] as u32 + a[r][c] as u32 + b[l][c] as u32 + b[r][c] as u32 + 2) / 4) as u8);
            }
        }
    }
    RgbaImage::from_raw(nw as u32, nh as u32, to).expect("as many as there are")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(data: &[u8], room: u64) -> Result<(Made, Vec<u8>), String> {
        let mut out = vec![];
        decode(data, vec![], room, &mut out)?;
        let n = u64::from_le_bytes(*out.last_chunk().unwrap()) as usize;
        let end = out.len() - 8;
        Ok((serde_json::from_slice(&out[end - n..end]).unwrap(), out[..end - n].to_vec()))
    }

    fn file(img: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut c = Cursor::new(vec![]);
        img.write_to(&mut c, format).unwrap();
        c.into_inner()
    }

    #[test]
    fn a_picture_and_its_smaller_copies() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(1500, 701, |x, _| image::Rgb([if x < 750 { 200 } else { 0 }, 0, 40])));
        for (format, name) in [(ImageFormat::Png, "PNG"), (ImageFormat::Bmp, "BMP"), (ImageFormat::Tiff, "TIFF"), (ImageFormat::Qoi, "QOI")]
        {
            let (m, px) = made(&file(&img, format), 1 << 30).unwrap();
            assert_eq!((m.w, m.h, m.format.as_str(), m.clear), (1500, 701, name, false));
            let sizes: Vec<_> = m.levels.iter().map(|l| (l.w, l.h)).collect();
            assert_eq!(sizes, [(1500, 701), (750, 351), (375, 176)]);
            let last = m.levels[2];
            let at = |x: u32| &px[(last.at + x as u64 * 4) as usize..][..4];
            assert_eq!((at(0), at(374)), (&[200, 0, 40, 255][..], &[0, 0, 40, 255][..]));
            assert_eq!(px.len() as u64, last.at + 375 * 176 * 4);
        }
    }

    #[test]
    fn see_through_ones_are_multiplied() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(3, 2, image::Rgba([200, 100, 0, 128])));
        let (m, px) = made(&file(&img, ImageFormat::Png), 1 << 20).unwrap();
        assert!(m.clear && px[..4] == [100, 50, 0, 128]);
    }

    #[test]
    fn one_that_is_too_large_is_not_read() {
        let png = file(&DynamicImage::new_rgb8(400, 400), ImageFormat::Png);
        assert_eq!(made(&png, 400 * 400 * 4 - 1).unwrap_err(), TOO_LARGE);
        assert!(made(&png, 400 * 400 * 4).is_ok());
        // a file that only says that it is large
        let mut bmp = file(&DynamicImage::new_rgb8(4, 4), ImageFormat::Bmp);
        bmp[18..26].copy_from_slice(&[0x60, 0xea, 0, 0, 0x60, 0xea, 0, 0]);
        assert_eq!(made(&bmp, 1 << 28).unwrap_err(), TOO_LARGE);
    }

    #[test]
    fn a_moving_one_has_its_pictures_and_times() {
        use image::codecs::gif::GifEncoder;
        let mut gif = vec![];
        {
            let mut e = GifEncoder::new(&mut gif);
            for (shade, ms) in [(0u8, 0u32), (255, 250)] {
                let img = RgbaImage::from_pixel(8, 6, image::Rgba([shade, shade, shade, 255]));
                e.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(ms, 1))).unwrap();
            }
        }
        let (m, px) = made(&gif, 1 << 20).unwrap();
        assert_eq!((m.w, m.h, m.levels.len(), m.cut), (8, 6, 0, false));
        assert_eq!(m.frames.iter().map(|f| f.ms).collect::<Vec<_>>(), [USUAL, 250]);
        assert_eq!((px[0], px[m.frames[1].pixels.at as usize]), (0, 255));
        // only the first has room
        let (m, _) = made(&gif, 8 * 6 * 4 + 10).unwrap();
        assert!(m.cut && m.levels.len() == 1);
    }

    #[test]
    fn a_drawing_is_made_large_and_opens_no_file() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="50" height="50" fill="#f00"/>
            <image href="/etc/hostname" width="10" height="10"/></svg>"##;
        let (m, px) = made(svg, 1 << 28).unwrap();
        assert_eq!((m.w, m.h, m.levels[0].w, m.levels[0].h, m.clear), (100, 50, 4096, 2048, true));
        assert_eq!((&px[..4], &px[4095 * 4..4096 * 4]), (&[255, 0, 0, 255][..], &[0, 0, 0, 0][..]));
        assert!(!may_have_text(svg) && may_have_text(b"<svg><text>a</text></svg>"));
    }

    #[test]
    fn what_is_no_picture_says_so() {
        for data in [&b""[..], b"hello", b"%PDF-1.7", &[0; 40]] {
            assert_eq!(made(data, 1 << 20).unwrap_err(), UNKNOWN);
        }
        let png = file(&DynamicImage::new_rgb8(40, 40), ImageFormat::Png);
        assert_eq!(made(&png[..60], 1 << 20).unwrap_err(), DAMAGED);
    }

    /// The colors of a phone's picture: its red is more red than the screen's.
    #[test]
    fn other_colors_become_the_screens() {
        let icc = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let mut img = RgbaImage::from_pixel(5, 5, image::Rgba([200, 100, 50, 77]));
        to_screen(&mut img, &icc);
        let p = img.get_pixel(4, 4);
        assert!(p[0] > 205 && p[1] < 100 && p[3] == 77, "{p:?}");
        let was = img.clone();
        to_screen(&mut img, b"no such thing");
        assert_eq!(img, was);
    }
}
