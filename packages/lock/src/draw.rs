//! Just enough drawing for a lock screen: text and rounded shapes on a software pixmap. (Copied from the panel's paint.rs; to be shared
//! through a common crate later.)

use std::path::PathBuf;

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont, VariableFont};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Transform};

pub type Rgba = (u8, u8, u8, u8);

pub struct Fonts {
    pub regular: FontVec,
    pub bold: FontVec,
}

pub fn fc_match(pattern: &str) -> Option<PathBuf> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string());
    p.is_file().then_some(p)
}

impl Fonts {
    pub fn load() -> Option<Fonts> {
        Fonts::named("sans-serif")
    }

    /// The two weights of a family.
    pub fn named(family: &str) -> Option<Fonts> {
        // a variable font (one file for every weight) at the weight asked for; its file's own default need not be regular
        let load = |pat: &str, weight: f32| -> Option<FontVec> {
            let mut f = FontVec::try_from_vec(std::fs::read(fc_match(pat)?).ok()?).ok()?;
            f.set_variation(b"wght", weight);
            Some(f)
        };
        let regular = load(family, 400.0)?;
        let bold = load(&format!("{family}:bold"), 700.0).or_else(|| load(family, 400.0))?;
        Some(Fonts { regular, bold })
    }

    /// The fonts for a test that measures text; without any it can't tell, and says so. YGGDRASIL_TEST_FONTS_REQUIRED (CI): it fails.
    #[cfg(test)]
    pub fn for_tests() -> Option<Fonts> {
        let fonts = Fonts::load();
        if fonts.is_none() {
            assert!(std::env::var_os("YGGDRASIL_TEST_FONTS_REQUIRED").is_none(), "no fonts (fc-match)");
            eprintln!("skipped: no fonts (fc-match)");
        }
        fonts
    }

    /// `text` can be written: both weights have all its letters, and they are `simple`.
    pub fn can_write(&self, text: &str) -> bool {
        let has = |font: &FontVec, c: char| font.glyph_id(c).0 != 0;
        text.chars().all(|c| simple(c) && has(&self.regular, c) && has(&self.bold, c))
    }
}

/// A letter that `draw_text` can set: each stands beside the one before, from left to right. Hebrew, Arabic and the scripts of India and
/// its neighbours want more than that, and so do marks that turn the direction or join letters.
fn simple(c: char) -> bool {
    !matches!(u32::from(c), 0x590..=0x109F | 0x1780..=0x18AF | 0x1900..=0x1CFF | 0x200B..=0x200F | 0x2028..=0x202E
        | 0x2060..=0x206F | 0xA800..=0xABFF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x11FFF | 0x1E800..=0x1EFFF)
}

pub fn text_width(font: &FontVec, size: f32, s: &str) -> f32 {
    let f = font.as_scaled(PxScale::from(size));
    let mut w = 0.0;
    let mut prev = None;
    for ch in s.chars() {
        let g = f.scaled_glyph(ch);
        if let Some(p) = prev {
            w += f.kern(p, g.id);
        }
        w += f.h_advance(g.id);
        prev = Some(g.id);
    }
    w
}

/// How far the letters of a line reach above its middle, and below it. In a line with a figure as far as any figure does: in some fonts
/// they differ in height, and a clock must not reach further a minute later.
pub fn letters(font: &FontVec, size: f32, s: &str) -> (f32, f32) {
    let f = font.as_scaled(PxScale::from(size));
    let (middle, scale) = ((f.ascent() + f.descent()) / 2.0, f.v_scale_factor());
    let figures = if s.contains(|c: char| c.is_ascii_digit()) { "0123456789" } else { "" };
    let bounds = s.chars().chain(figures.chars()).filter_map(|c| font.outline(font.glyph_id(c))).map(|o| o.bounds);
    // (in the font's own units, upward from the line: the smaller y is the upper one)
    bounds.fold((0.0, 0.0), |r, b| (f32::max(r.0, b.min.y * scale - middle), f32::max(r.1, middle - b.max.y * scale)))
}

pub fn draw_text(pix: &mut Pixmap, font: &FontVec, size: f32, x: f32, cy: f32, c: Rgba, s: &str) {
    #[cfg(test)]
    let (mut under, mut place) = (Vec::new(), None::<(f32, f32, f32, f32)>);
    let f = font.as_scaled(PxScale::from(size));
    let baseline = cy + (f.ascent() + f.descent()) / 2.0;
    let mut cursor = x;
    let mut prev = None;
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    for ch in s.chars() {
        let mut g = f.scaled_glyph(ch);
        if let Some(p) = prev {
            cursor += f.kern(p, g.id);
        }
        g.position = point(cursor, baseline);
        let adv = f.h_advance(g.id);
        prev = Some(g.id);
        if let Some(o) = font.outline_glyph(g) {
            let b = o.px_bounds();
            #[cfg(test)]
            {
                let p = place.unwrap_or((b.min.x, b.min.y, b.max.x, b.max.y));
                place = Some((p.0.min(b.min.x), p.1.min(b.min.y), p.2.max(b.max.x), p.3.max(b.max.y)));
                if crate::readable::tests::PLACES.with_borrow(Option::is_some) {
                    cursor += adv;
                    continue;
                }
            }
            let pixels = pix.pixels_mut();
            o.draw(|gx, gy, cov| {
                let px = b.min.x as i32 + gx as i32;
                let py = b.min.y as i32 + gy as i32;
                if px < 0 || py < 0 || px >= pw || py >= ph || cov <= 0.0 {
                    return;
                }
                let a = cov * c.3 as f32 / 255.0;
                let idx = (py * pw + px) as usize;
                let d = pixels[idx];
                #[cfg(test)]
                under.push([d.red(), d.green(), d.blue()]);
                let blend = |src: u8, dst: u8| ((src as f32 * a) + dst as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                let na = ((a * 255.0) + d.alpha() as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                let r = blend(c.0, d.red()).min(na);
                let g2 = blend(c.1, d.green()).min(na);
                let bl = blend(c.2, d.blue()).min(na);
                pixels[idx] = PremultipliedColorU8::from_rgba(r, g2, bl, na).unwrap_or(d);
            });
        }
        cursor += adv;
    }
    #[cfg(test)]
    {
        crate::readable::tests::UNDER.with_borrow_mut(|all| all.push((s.into(), size, c, under)));
        if let Some((x0, y0, x1, y1)) = place {
            crate::readable::tests::placed(s, size, (x0, y0, x1 - x0, y1 - y0));
        }
    }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn fill_rounded(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
    if let Some(path) = rounded(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c.0, c.1, c.2, c.3));
        paint.anti_alias = true;
        pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// The outline of a rounded rectangle, `width` thick (a focus ring).
pub fn stroke_rounded(pix: &mut Pixmap, (x, y, w, h): (f32, f32, f32, f32), r: f32, width: f32, c: Rgba) {
    if let Some(path) = rounded(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c.0, c.1, c.2, c.3));
        paint.anti_alias = true;
        pix.stroke_path(&path, &paint, &tiny_skia::Stroke { width, ..Default::default() }, Transform::identity(), None);
    }
}

pub fn fill_circle(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Rgba) {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c.0, c.1, c.2, c.3));
        paint.anti_alias = true;
        pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::simple;

    #[test]
    fn scripts_that_draw_text_cannot_set() {
        for name in [
            "Example User",
            "Zo\u{eb} \u{141}ukasz",
            "Nguy\u{1ec5}n",
            "\u{391}\u{3b8}\u{3b7}\u{3bd}\u{3ac}",
            "\u{41e}\u{43b}\u{44c}\u{433}\u{430}",
            "\u{5c71}\u{7530}\u{3042}",
            "\u{ae40}",
        ] {
            assert!(name.chars().all(simple), "{name}");
        }
        // Hebrew, Arabic, Hindi, Thai, Khmer, and the marks for the direction
        for c in ['\u{5d0}', '\u{627}', '\u{915}', '\u{e01}', '\u{1780}', '\u{fe8e}', '\u{200f}', '\u{202e}', '\u{2067}'] {
            assert!(!simple(c), "{:x}", u32::from(c));
        }
    }
}
