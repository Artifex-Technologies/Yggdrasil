//! The falling characters: the start screen and the screensaver (splash.rs), and the lock screen of that name (design.rs), each in the
//! accent colour. Drawn straight into the compositor's buffer, whose bytes are B, G, R, A.

use std::time::Duration;

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont, VariableFont};
use tiny_skia::Pixmap;

use crate::design;
use crate::draw::{self, Rgba};

pub const CELL_W: f32 = 18.0;
pub const CELL_H: f32 = 24.0;
/// At most this many frames a second (the compositor's own pace below it): smooth, and light enough on a big screen.
pub const FRAME: Duration = Duration::from_micros(16_600);
/// A refresh's time of slack: a 60 Hz cap on a 180 Hz screen is then every third refresh, exactly.
pub const SLACK: Duration = Duration::from_millis(3);
const GLYPHS: &str = "0123456789ABCDEFGHJKLMNPQRSTUVWXYZ<>=+*:.|ΞΣΛΠΦΨΩ";
/// Brightness steps a character can be drawn at (0 faint ... LEVELS-1 the bright head).
const LEVELS: usize = 10;
/// What they fall on, in the buffer's order: (5, 3, 10).
pub const GROUND: [u8; 4] = [10, 3, 5, 255];

/// The operating system's logo for these screens: its branding's splash_logo (a picture), if it has one.
pub fn logo() -> Option<Pixmap> {
    yggdrasil_conf::integrations::of_kind("branding").iter().find_map(|b| design::load_picture(&b.path("splash_logo")?))
}

/// One character drawn white on a transparent cell, at each brightness: tinted copies, so drawing is a plain copy.
pub struct Atlas {
    cells: Vec<[Pixmap; LEVELS]>,
}

/// The colour of brightness step `level`: the accent fading in, then lighter towards the head.
fn level_color(accent: Rgba, level: usize) -> Rgba {
    let k = level as f32 / (LEVELS - 1) as f32;
    if level == LEVELS - 1 {
        return (240, 234, 255, 255);
    }
    let light = |c: u8| (c as f32 + (255.0 - c as f32) * (k * k * 0.45)) as u8;
    (light(accent.0), light(accent.1), light(accent.2), (25.0 + 225.0 * k.powf(1.3)) as u8)
}

impl Atlas {
    pub fn new(accent: Rgba) -> Option<Atlas> {
        let mut font = FontVec::try_from_vec(std::fs::read(draw::fc_match("monospace")?).ok()?).ok()?;
        // a variable font at the regular weight (Atkinson Hyperlegible Mono's file starts at ExtraLight)
        font.set_variation(b"wght", 400.0);
        let scaled = font.as_scaled(PxScale::from(19.0));
        let mut cells = vec![];
        // only the characters the font has (Atkinson Hyperlegible Mono, the default, has no Greek): a missing one would be drawn
        // as the font's empty box
        for (i, ch) in GLYPHS.chars().filter(|&ch| font.glyph_id(ch).0 != 0).enumerate() {
            // the alpha of the character, mirrored for some like the film's
            let (w, h) = (CELL_W as usize, CELL_H as usize);
            let mut alpha = vec![0f32; w * h];
            let mut g = scaled.scaled_glyph(ch);
            let adv = scaled.h_advance(g.id);
            g.position = point((CELL_W - adv) / 2.0, 1.0 + scaled.ascent());
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|x, y, c| {
                    let (px, py) = (b.min.x as i32 + x as i32, b.min.y as i32 + y as i32);
                    if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                        let px = if i % 5 < 3 { w - 1 - px as usize } else { px as usize };
                        alpha[py as usize * w + px] = c.clamp(0.0, 1.0);
                    }
                });
            }
            let levels: [Pixmap; LEVELS] = std::array::from_fn(|l| {
                let (r, gg, bb, a) = level_color(accent, l);
                let mut p = Pixmap::new(w as u32, h as u32).expect("cell");
                for (px, &c) in p.pixels_mut().iter_mut().zip(alpha.iter()) {
                    let aa = c * a as f32 / 255.0;
                    let pm = |v: u8| (v as f32 * aa) as u8;
                    // blue and red swapped: the buffer is B, G, R, A in memory and this is drawn straight into it
                    *px = tiny_skia::PremultipliedColorU8::from_rgba(pm(bb), pm(gg), pm(r), (255.0 * aa) as u8).unwrap_or(*px);
                }
                p
            });
            cells.push(levels);
        }
        (!cells.is_empty()).then_some(Atlas { cells })
    }
}

/// A picture with red and blue swapped, for drawing straight into the compositor's B, G, R, A buffer.
pub fn bgra(mut p: Pixmap) -> Pixmap {
    for px in p.pixels_mut() {
        *px = tiny_skia::PremultipliedColorU8::from_rgba(px.blue(), px.green(), px.red(), px.alpha()).unwrap_or(*px);
    }
    p
}

/// What lies over the falling characters, for drawing it on each frame anew: only its pixels that are not clear, row by row.
pub struct Layer {
    /// Where in the buffer a piece of a row goes, how long it is (in bytes), and whether it hides all that is under it.
    pieces: Vec<(usize, usize, bool)>,
    pixels: Vec<u8>,
    /// The part around its middle that hides all that is under it (left, top, right, bottom): no character need be drawn there.
    hides: [i32; 4],
}

impl Layer {
    pub fn new(p: Pixmap) -> Layer {
        let (row, rows, p) = (p.width() as usize * 4, p.height() as usize, bgra(p));
        let (mut pieces, mut pixels) = (vec![], vec![]);
        for (y, line) in p.data().chunks(row).enumerate() {
            let mut x = 0;
            for piece in line.as_chunks::<4>().0.chunk_by(|a, b| (a[3] == 0, a[3] == 255) == (b[3] == 0, b[3] == 255)) {
                let len = piece.len() * 4;
                if piece[0][3] != 0 {
                    pieces.push((y * row + x, len, piece[0][3] == 255));
                    pixels.extend_from_slice(piece.as_flattened());
                }
                x += len;
            }
        }
        let hides = Layer::middle(&pieces, row, rows).unwrap_or_default();
        Layer { pieces, pixels, hides }
    }

    /// The rows around the middle one that hide as much as that does, but for a little at both ends (its corners are round).
    fn middle(pieces: &[(usize, usize, bool)], row: usize, rows: usize) -> Option<[i32; 4]> {
        const ENDS: usize = 12 * 4;
        let hiding = |from: usize, to: usize| {
            pieces.iter().filter(move |&&(at, len, hides)| hides && at % row <= from && at % row + len >= to).map(|p| (p.0, p.1))
        };
        let (at, len) = hiding(row / 8 * 4, row / 8 * 4 + 4).find(|p| p.0 / row == rows / 2)?;
        let (left, right) = (at % row + ENDS, (at % row + len).checked_sub(ENDS)?);
        let mut whole = vec![false; rows];
        hiding(left, right).for_each(|(at, _)| whole[at / row] = true);
        let up = whole[..rows / 2].iter().rev().take_while(|w| **w).count();
        let down = whole[rows / 2..].iter().take_while(|w| **w).count();
        (left < right).then_some([left / 4, rows / 2 - up, right / 4, rows / 2 + down].map(|v| v as i32))
    }

    /// Draws it into a buffer of the picture's size.
    pub fn draw(&self, to: &mut [u8]) {
        let mut from = self.pixels.as_slice();
        for &(at, len, hides) in &self.pieces {
            let (piece, rest) = from.split_at(len);
            from = rest;
            let to = &mut to[at..at + len];
            if hides {
                to.copy_from_slice(piece);
                continue;
            }
            for (d, s) in to.as_chunks_mut::<4>().0.iter_mut().zip(piece.as_chunks::<4>().0) {
                over(d, s);
            }
        }
    }
}

/// One premultiplied pixel over another, two channels at a time (of 256: a part that is wholly there leaves nothing of what is under it).
pub fn over(d: &mut [u8; 4], s: &[u8; 4]) {
    let a = u32::from(s[3]);
    let left = 256 - a - (a >> 7);
    let v = u32::from_ne_bytes(*d);
    let part = |two: u32| ((two * left + 0x0080_0080) >> 8) & 0x00ff_00ff;
    // (no channel runs over: a premultiplied one is no more than its alpha)
    let under = part(v & 0x00ff_00ff) | part((v >> 8) & 0x00ff_00ff) << 8;
    *d = (under + u32::from_ne_bytes(*s)).to_ne_bytes();
}

/// Draws a premultiplied picture (already in the buffer's byte order) onto the buffer at (x, y). A plain loop: for thousands
/// of small characters a frame it costs a fraction of a general drawing call each.
pub fn blit(dst: &mut [u8], dw: u32, dh: u32, src: &Pixmap, x: i32, y: i32) {
    blit_faded(dst, dw, dh, src, x, y, 256);
}

/// The same with the picture made fainter: `k` of 256 (256 = as it is).
pub fn blit_faded(dst: &mut [u8], dw: u32, dh: u32, src: &Pixmap, x: i32, y: i32, k: u32) {
    if k == 0 {
        return;
    }
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (x0, x1, y0, y1) = (x.max(0), (x + sw).min(dw as i32), y.max(0), (y + sh).min(dh as i32));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let data = src.data();
    for py in y0..y1 {
        let sy = (py - y) as usize;
        let s0 = (sy * sw as usize + (x0 - x) as usize) * 4;
        let d0 = (py as usize * dw as usize + x0 as usize) * 4;
        let n = (x1 - x0) as usize * 4;
        let pixels = dst[d0..d0 + n].as_chunks_mut::<4>().0.iter_mut().zip(data[s0..s0 + n].as_chunks::<4>().0);
        if k == 256 {
            // (no pixel is left out here, not the clear ones either: without a choice the processor takes several at a time)
            pixels.for_each(|(d, sp)| over(d, sp));
            continue;
        }
        for (d, sp) in pixels {
            let a = (sp[3] as u32 * k) >> 8;
            if a == 0 {
                continue;
            }
            let inv = 255 - a;
            for c in 0..4 {
                d[c] = (((sp[c] as u32 * k) >> 8) + (d[c] as u32 * inv + 127) / 255) as u8;
            }
        }
    }
}

/// The whole buffer more see-through: `k` of 256 of it is left. Two channels at a time.
pub fn fade(to: &mut [u8], k: u32) {
    if k == 256 {
        return;
    }
    for px in to.as_chunks_mut::<4>().0 {
        let v = u32::from_ne_bytes(*px);
        let (rb, ga) = (((v & 0x00ff_00ff) * k) >> 8, ((v >> 8) & 0x00ff_00ff) * k);
        *px = (rb & 0x00ff_00ff | ga & 0xff00_ff00).to_ne_bytes();
    }
}

/// The whole buffer one colour (bytes in the buffer's order), as fast as a memory fill.
pub fn clear(dst: &mut [u8], px: [u8; 4]) {
    // SAFETY: any 4 bytes are a valid u32; align_to_mut only hands out the aligned middle as u32
    let (pre, mid, post) = unsafe { dst.align_to_mut::<u32>() };
    if pre.is_empty() && post.is_empty() {
        mid.fill(u32::from_ne_bytes(px));
    } else {
        for c in dst.as_chunks_mut::<4>().0 {
            c.copy_from_slice(&px);
        }
    }
}

/// A small, fast random source (no crate needed for a screen of falling characters).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f32 {
        (self.next() % 1_000_000) as f32 / 1_000_000.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// One falling column: its characters (head last), where its head is, and how fast it falls (whole pixels a frame).
struct Column {
    chars: Vec<usize>,
    head: f32,
    speed: f32,
}

fn new_column(rng: &mut Rng, h: f32, glyphs: usize, start: bool) -> Column {
    let len = 10 + rng.below(25);
    let head = if start { rng.f() * h * 1.4 - h * 0.4 } else { -rng.f() * h * 0.5 };
    // a whole number of pixels each frame (2 to 7): every step the same size, so the fall looks even, not 4, 4, 3, 4 ...
    Column { chars: (0..len).map(|_| rng.below(glyphs)).collect(), head: head.round(), speed: (2 + rng.below(6)) as f32 }
}

/// Another one each time.
pub fn seed() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    now.as_nanos() as u64 ^ u64::from(std::process::id()) << 32
}

/// The columns of one screen.
pub struct Rain {
    cols: Vec<Column>,
    rng: Rng,
    h: f32,
    /// How many characters the columns pick from: those the font has (Atlas::new).
    glyphs: usize,
}

impl Rain {
    /// Columns for a screen of this size, on their way already. The same `seed` gives the same ones.
    pub fn new(atlas: &Atlas, (w, h): (u32, u32), seed: u64) -> Rain {
        let (mut rng, h, glyphs) = (Rng(seed.max(1)), h as f32, atlas.cells.len());
        // (seeds that differ in little: their first numbers do too)
        (0..8).for_each(|_| _ = rng.next());
        let n = (w as f32 / CELL_W) as usize + 1;
        Rain { cols: (0..n).map(|_| new_column(&mut rng, h, glyphs, true)).collect(), rng, h, glyphs }
    }

    /// `steps` frames later.
    pub fn fall(&mut self, steps: f32) {
        for col in &mut self.cols {
            col.head += col.speed * steps;
            let n = col.chars.len();
            if col.head - n as f32 * CELL_H > self.h {
                *col = new_column(&mut self.rng, self.h, self.glyphs, false);
            } else if self.rng.below(24) == 0 {
                // now and then a character changes, as in the film
                let k = self.rng.below(n);
                col.chars[k] = self.rng.below(self.glyphs);
            }
        }
    }

    /// Draws them into a buffer `w` x `h`, but for those that `over`, drawn next, hides.
    pub fn draw(&self, atlas: &Atlas, to: &mut [u8], (w, h): (u32, u32), over: Option<&Layer>) {
        let [left, top, right, bottom] = over.map(|o| o.hides).unwrap_or_default();
        for (c, col) in self.cols.iter().enumerate() {
            let n = col.chars.len();
            for (k, &g) in col.chars.iter().enumerate() {
                let y = col.head - (n - 1 - k) as f32 * CELL_H;
                if y < -CELL_H || y > h as f32 {
                    continue;
                }
                let (x, y) = ((c as f32 * CELL_W) as i32, y.round() as i32);
                if x >= left && x + CELL_W as i32 <= right && y >= top && y + CELL_H as i32 <= bottom {
                    continue;
                }
                let level = (k * (LEVELS - 1)) / (n - 1).max(1);
                blit(to, w, h, &atlas.cells[g][level], x, y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_copies_blends_and_clips() {
        let mut src = Pixmap::new(2, 2).unwrap();
        let px = |r, g, b, a| tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a).unwrap();
        src.pixels_mut().copy_from_slice(&[px(200, 100, 50, 255), px(0, 0, 0, 0), px(100, 50, 0, 128), px(10, 20, 30, 255)]);
        let mut dst = vec![0u8; 3 * 3 * 4];
        clear(&mut dst, [40, 40, 40, 255]);
        blit(&mut dst, 3, 3, &src, 1, 1);
        let at = |d: &Vec<u8>, x: usize, y: usize| d[(y * 3 + x) * 4..(y * 3 + x) * 4 + 4].to_vec();
        assert_eq!(at(&dst, 1, 1), vec![200, 100, 50, 255], "opaque: copied");
        assert_eq!(at(&dst, 2, 1), vec![40, 40, 40, 255], "transparent: untouched");
        assert_eq!(at(&dst, 1, 2), vec![120, 70, 20, 255], "half: blended over");
        assert_eq!(at(&dst, 0, 0), vec![40, 40, 40, 255], "outside: untouched");
        // partly off every edge: no panic, only the part on the buffer drawn
        blit(&mut dst, 3, 3, &src, -1, -1);
        blit(&mut dst, 3, 3, &src, 2, 2);
        assert_eq!(at(&dst, 0, 0), vec![10, 20, 30, 255]);
        assert_eq!(at(&dst, 2, 2), vec![200, 100, 50, 255]);
    }

    /// The characters that are left out are none that would be seen, and with a ground of this size there are such.
    #[test]
    fn what_lies_under_the_middle_is_left_out_unseen() {
        let Some(atlas) = Atlas::new((124, 84, 214, 255)) else {
            eprintln!("skipped: no font (fc-match)");
            return;
        };
        let size = (640, 480);
        let mut ground = Pixmap::new(size.0, size.1).unwrap();
        draw::fill_rounded(&mut ground, 170.5, 90.0, 300.0, 280.0, 24.0, (5, 3, 10, 255));
        draw::fill_rounded(&mut ground, 0.0, 400.0, 640.0, 80.0, 0.0, (5, 3, 10, 255));
        let over = Layer::new(ground);
        let [left, top, right, bottom] = over.hides;
        assert!(
            (171..190).contains(&left) && (450..470).contains(&right) && (90..100).contains(&top) && (360..371).contains(&bottom),
            "{:?}",
            over.hides
        );
        let rain = Rain::new(&atlas, size, 3);
        let [all, fewer, bare] = [Some(None), Some(Some(&over)), None].map(|how| {
            let mut to = vec![0u8; (size.0 * size.1 * 4) as usize];
            clear(&mut to, GROUND);
            if let Some(over) = how {
                rain.draw(&atlas, &mut to, size, over);
            }
            to
        });
        let middle = |b: &[u8]| b[(240 * 640 + 200) * 4..(240 * 640 + 440) * 4].to_vec();
        assert!(all != fewer && middle(&fewer) == middle(&bare));
        let [all, fewer] = [all, fewer].map(|mut b| {
            over.draw(&mut b);
            b
        });
        assert!(all == fewer, "a character that shows was left out");
        // wherever its edges are among the columns and the rows, and with a gap at its right: a character shows through that
        for step in 0..12 {
            let mut ground = Pixmap::new(size.0, size.1).unwrap();
            draw::fill_rounded(&mut ground, 160.0 + 1.5 * step as f32, 60.0 + 2.0 * step as f32, 300.0, 350.0, 0.0, (5, 3, 10, 255));
            if step % 2 == 0 {
                (0..30)
                    .flat_map(|y| (0..20).map(move |x| (130 + y) * 640 + 420 + x))
                    .for_each(|at| ground.pixels_mut()[at] = tiny_skia::PremultipliedColorU8::TRANSPARENT);
            }
            let over = Layer::new(ground);
            assert!(over.hides[3] > over.hides[1], "{:?}", over.hides);
            let rain = Rain::new(&atlas, size, step);
            let [all, fewer] = [None, Some(&over)].map(|how| {
                let mut to = vec![0u8; (size.0 * size.1 * 4) as usize];
                clear(&mut to, GROUND);
                rain.draw(&atlas, &mut to, size, how);
                over.draw(&mut to);
                to
            });
            assert!(all == fewer, "{step}: a character that shows was left out");
        }
        assert_eq!(Layer::new(Pixmap::new(64, 48).unwrap()).hides, [0; 4], "nothing hides");
    }

    /// Every alpha over every shade: within one of what it is exactly, and no channel runs over into the next.
    #[test]
    fn one_pixel_over_another_is_what_it_is_exactly() {
        for a in 0..=255u8 {
            for under in 0..=255u8 {
                let (mut d, s) = ([under, 255, 0, 255], [a, a / 2, a, a]);
                over(&mut d, &s);
                for (c, was) in [under, 255, 0, 255].into_iter().enumerate() {
                    let exact = f32::from(s[c]) + f32::from(was) * f32::from(255 - a) / 255.0;
                    assert!((f32::from(d[c]) - exact).abs() <= 1.0, "alpha {a} over {was}: {} for {exact}", d[c]);
                }
                assert_eq!(d[3], 255, "alpha {a}: it stays opaque");
            }
        }
    }

    #[test]
    fn a_fade_takes_the_same_share_of_every_channel() {
        let mut p = [255, 128, 3, 0, 10, 20, 30, 40, 200, 201, 202, 203];
        fade(&mut p, 256);
        assert_eq!(p[..4], [255, 128, 3, 0]);
        fade(&mut p, 128);
        assert_eq!(p, [127, 64, 1, 0, 5, 10, 15, 20, 100, 100, 101, 101]);
        fade(&mut p, 0);
        assert_eq!(p, [0; 12]);
    }

    #[test]
    fn brightness_rises_to_a_light_head() {
        let a = (124, 84, 214, 255);
        assert!(level_color(a, 0).3 < level_color(a, LEVELS / 2).3, "fainter at the top");
        assert_eq!(level_color(a, LEVELS - 1), (240, 234, 255, 255), "the head");
        let mid = level_color(a, LEVELS / 2);
        assert!(mid.2 >= a.2 && mid.0 >= a.0, "the accent, a little lighter");
    }

    #[test]
    fn a_layer_draws_what_its_picture_would() {
        let mut p = Pixmap::new(5, 3).unwrap();
        let px = |r, g, b, a| tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a).unwrap();
        // a clear row, one that begins and ends with something, and one with a hole
        for (at, c) in
            [(5, px(9, 8, 7, 255)), (6, px(1, 2, 3, 255)), (9, px(60, 50, 40, 100)), (10, px(5, 5, 5, 5)), (12, px(7, 7, 7, 255))]
        {
            p.pixels_mut()[at] = c;
        }
        let (mut by_layer, mut by_blit) = (vec![90u8; 60], vec![90u8; 60]);
        let layer = Layer::new(p.clone());
        assert_eq!(layer.pixels.len(), 5 * 4, "only what is there is kept");
        layer.draw(&mut by_layer);
        blit(&mut by_blit, 5, 3, &bgra(p), 0, 0);
        assert_eq!(by_layer, by_blit);
        assert_eq!(by_layer[20..24], [7, 8, 9, 255], "in the buffer's order");
    }

    #[test]
    fn the_columns_fall_and_begin_again() {
        let Some(atlas) = Atlas::new((124, 84, 214, 255)) else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let size = (180, 240);
        let picture = |r: &Rain| {
            let mut p = vec![0; 180 * 240 * 4];
            r.draw(&atlas, &mut p, size, None);
            p
        };
        let (mut a, b) = (Rain::new(&atlas, size, 7), Rain::new(&atlas, size, 7));
        assert_eq!(picture(&a), picture(&b), "the same seed, the same picture");
        assert_ne!(picture(&a), picture(&Rain::new(&atlas, size, 8)));
        // an hour of them: always some to be seen
        for _ in 0..3600 {
            a.fall(60.0);
            assert_eq!(a.cols.len(), 11);
        }
        assert_ne!(picture(&a), picture(&b));
        assert!((0..50).any(|_| {
            a.fall(1.0);
            picture(&a).iter().any(|&b| b > 100)
        }));
    }
}
