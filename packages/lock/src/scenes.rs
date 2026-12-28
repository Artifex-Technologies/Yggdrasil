//! The screensaver's scenes made of characters (yggdrasil-scenes), drawn into the compositor's buffers: only the characters that changed
//! since this buffer was last drawn into, and only the rows with a change are told to the compositor.

use std::time::Duration;

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont, VariableFont};
use yggdrasil_scenes::{Cell, Kind, Scene, RAMP};

use crate::draw;

/// Thirty pictures a second: nothing in a scene is faster than a drop of rain.
pub const FRAME: Duration = Duration::from_micros(33_200);
/// With Reduce motion a scene stands still for this long, then its next moment is shown: nothing stays to mark the screen.
pub const STILL: Duration = Duration::from_secs(60);

/// A part of the screen: left, top, width, height.
type Part = (i32, i32, i32, i32);

/// A scene on one screen.
pub struct Show {
    scene: Scene,
    cell: (usize, usize),
    cols: usize,
    /// How much of each point of a cell each character covers, one character after the other.
    masks: Vec<u8>,
    /// The cells as they are now, as they were on the screen last, and what each of the two buffers holds (none: nothing yet).
    now: Vec<Cell>,
    seen: Vec<Cell>,
    held: [Vec<Cell>; 2],
}

/// How large a character's place is on a screen of this size: some 130 of them on its shorter side, but none too small to be one.
fn cell_of((w, h): (u32, u32)) -> (usize, usize) {
    let high = (w.min(h) as f32 / 130.0).round().max(9.0);
    ((high * 0.62).round() as usize, high as usize)
}

impl Show {
    /// None without a font for the characters.
    pub fn new(kind: Kind, size: (u32, u32), seed: u64) -> Option<Show> {
        let mut font = FontVec::try_from_vec(std::fs::read(draw::fc_match("monospace")?).ok()?).ok()?;
        font.set_variation(b"wght", 500.0);
        let cell = cell_of(size);
        let (cols, rows) = ((size.0 as usize).div_ceil(cell.0), (size.1 as usize).div_ceil(cell.1));
        let scene = Scene::new(kind, (cols, rows), (cell.0 as f32, cell.1 as f32), seed);
        let now = vec![Cell::default(); cols * rows];
        Some(Show { scene, cell, cols, masks: masks(&font, cell), seen: vec![], held: [vec![], vec![]], now })
    }

    /// Draws the scene `t` after its beginning into the buffer `which` (B, G, R, A), and says what is new on the screen with it.
    pub fn draw(&mut self, which: usize, to: &mut [u8], (w, h): (u32, u32), t: Duration) -> Vec<Part> {
        self.scene.fill(t.as_secs_f64(), &mut self.now);
        let (cw, ch) = self.cell;
        let (row, held) = (w as usize * 4, &mut self.held[which]);
        let all = held.len() != self.now.len();
        for (n, cell) in self.now.iter().enumerate() {
            if !all && held[n] == *cell {
                continue;
            }
            let (x, y) = (n % self.cols * cw, n / self.cols * ch);
            let wide = cw.min(w as usize - x);
            let mask = &self.masks[cell.glyph as usize * cw * ch..][..cw * ch];
            for (k, line) in mask.chunks_exact(cw).enumerate().take(ch.min(h as usize - y)) {
                let at = (y + k) * row + x * 4;
                for (px, &m) in to[at..at + wide * 4].as_chunks_mut::<4>().0.iter_mut().zip(line) {
                    *px = lit(cell, m);
                }
            }
        }
        held.clone_from(&self.now);

        let whole = self.seen.len() != self.now.len();
        let mut parts = vec![];
        if whole {
            parts.push((0, 0, w as i32, h as i32));
        } else {
            for (y, (now, seen)) in self.now.chunks_exact(self.cols).zip(self.seen.chunks_exact(self.cols)).enumerate() {
                let differs = |(a, b): (&Cell, &Cell)| a != b;
                let Some(first) = now.iter().zip(seen).position(differs) else { continue };
                let last = now.iter().zip(seen).rposition(differs).unwrap_or(first);
                parts.push(((first * cw) as i32, (y * ch) as i32, ((last + 1 - first) * cw) as i32, ch as i32));
            }
        }
        self.seen.clone_from(&self.now);
        parts
    }
}

/// A point of a cell that its character covers `m` of 255, in the buffer's order.
fn lit(cell: &Cell, m: u8) -> [u8; 4] {
    let m = u32::from(m) + u32::from(m >> 7);
    let mix = |n: usize| ((u32::from(cell.ground[n]) * (256 - m) + u32::from(cell.ink[n]) * m) >> 8) as u8;
    [mix(2), mix(1), mix(0), 255]
}

/// Every character of the scenes, drawn as large as its cell lets it be.
fn masks(font: &FontVec, (cw, ch): (usize, usize)) -> Vec<u8> {
    let scaled = font.as_scaled(PxScale::from(ch as f32 * 1.12));
    let mut masks = vec![0u8; RAMP.len() * cw * ch];
    for (mask, &c) in masks.chunks_exact_mut(cw * ch).zip(RAMP) {
        let mut g = scaled.scaled_glyph(c as char);
        g.position = point((cw as f32 - scaled.h_advance(g.id)) / 2.0, ch as f32 * 0.82);
        let Some(o) = font.outline_glyph(g) else { continue };
        let b = o.px_bounds();
        o.draw(|x, y, cover| {
            let (x, y) = (b.min.x as i32 + x as i32, b.min.y as i32 + y as i32);
            if (0..cw as i32).contains(&x) && (0..ch as i32).contains(&y) {
                mask[y as usize * cw + x as usize] = (cover.clamp(0.0, 1.0) * 255.0) as u8;
            }
        });
    }
    masks
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only what changed is drawn, and the picture is the one that a buffer drawn anew has; the parts told hold every change.
    #[test]
    fn a_buffer_holds_the_whole_scene_though_only_changes_are_drawn() {
        for kind in Kind::ALL {
            for (w, h) in [(330u32, 190u32), (190, 333)] {
                let Some(mut show) = Show::new(kind, (w, h), 3) else { return };
                let size = (w * h * 4) as usize;
                let mut bufs = [vec![0u8; size], vec![0u8; size]];
                let mut screen = vec![0u8; size];
                for n in 0..9usize {
                    let t = Duration::from_millis(5000 + 700 * n as u64);
                    // (not always turn about: the compositor may keep one for longer)
                    let which = [0, 1, 0, 1, 1, 0, 0, 1, 0][n];
                    let parts = show.draw(which, &mut bufs[which], (w, h), t);
                    for (x, y, pw, ph) in parts {
                        for y in y..(y + ph).min(h as i32) {
                            let row = (y as u32 * w + x as u32) as usize * 4..(y as u32 * w + ((x + pw) as u32).min(w)) as usize * 4;
                            screen[row.clone()].copy_from_slice(&bufs[which][row]);
                        }
                    }
                    let mut new = vec![0u8; size];
                    Show::new(kind, (w, h), 3).unwrap().draw(0, &mut new, (w, h), t);
                    assert!(bufs[which] == new, "{kind:?} {w}x{h}: the buffer at picture {n}");
                    assert!(screen == new, "{kind:?} {w}x{h}: what the compositor was told at picture {n}");
                }
                assert!(screen.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "nothing shines through");
            }
        }
    }

    #[test]
    fn every_character_can_be_told_from_the_next() {
        let Some(show) = Show::new(Kind::Moon, (1920, 1080), 1) else { return };
        let ink: Vec<u32> = show.masks.chunks_exact(show.cell.0 * show.cell.1).map(|m| m.iter().map(|&v| u32::from(v)).sum()).collect();
        assert_eq!(ink[0], 0, "a blank");
        assert!(ink[1..].iter().all(|&i| i > 0), "the font has them all: {ink:?}");
        assert!(ink[1] * 4 < ink[RAMP.len() - 1], "and the last is far fuller than the first: {ink:?}");
    }
}
