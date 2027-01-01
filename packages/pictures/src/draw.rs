//! Drawing the picture and the buttons. The picture goes to the graphics card in tiles, and only those that are to be seen: a photo can
//! be larger than one texture may be. When it is shown small, one of its smaller copies is drawn, or fine lines would flicker.

use crate::decode::Pixels;
use crate::reader::Picture;
use crate::view::{self, View};
use eframe::egui::{
    self, pos2, vec2, Color32, ColorImage, CornerRadius, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions,
    Vec2,
};
use std::collections::HashMap;
use yggdrasil_ui::theme::Palette;

/// The side of a tile. Around it is a line of its neighbors' pixels, so that no seam shows.
const TILE: u32 = 1022;
/// From this size on the picture's own pixels are to be seen as squares.
const SQUARES: f32 = 4.0;

/// Which tile: of which pixels (the place where they begin), its column and row, and whether its pixels are squares.
type Key = (u64, u32, u32, bool);

#[derive(Default)]
pub struct Tiles {
    held: HashMap<Key, TextureHandle>,
}

/// The tiles of PIXELS that are in SEEN (0 to 1 each way), as columns and rows: from, and up to but without.
fn within(p: &Pixels, seen: Rect) -> ([u32; 2], [u32; 2]) {
    let at = |v: f32, side: u32| (v.clamp(0.0, 1.0) * side as f32 / TILE as f32) as u32;
    let last = |v: f32, side: u32| (at(v, side) + 1).min(side.div_ceil(TILE));
    ([at(seen.min.x, p.w), at(seen.min.y, p.h)], [last(seen.max.x, p.w), last(seen.max.y, p.h)])
}

/// One tile's pixels with the line around them, where there is one; and where in P they begin.
fn cut(all: &[u8], p: &Pixels, col: u32, row: u32) -> (ColorImage, [u32; 2]) {
    let from = [(col * TILE).saturating_sub(1), (row * TILE).saturating_sub(1)];
    let to = [((col + 1) * TILE + 1).min(p.w), ((row + 1) * TILE + 1).min(p.h)];
    let size = [(to[0] - from[0]) as usize, (to[1] - from[1]) as usize];
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    for y in from[1]..to[1] {
        let line = &all[(y as usize * p.w as usize + from[0] as usize) * 4..][..size[0] * 4];
        pixels.extend(line.as_chunks::<4>().0.iter().map(|c| Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])));
    }
    (ColorImage::new(size, pixels), from)
}

impl Tiles {
    /// Draws PIC (or picture FRAME of a moving one) as VIEW has it in ROOM, which is in pixels of the screen.
    pub fn paint(&mut self, ui: &egui::Ui, pic: &Picture, frame: usize, view: &View, room: Rect, pal: &Palette) {
        let px = ui.ctx().pixels_per_point();
        let points = |p: Pos2| (p.to_vec2() / px).to_pos2();
        let size = vec2(pic.made.w as f32, pic.made.h as f32);
        let scale = view.scale(size, room.size());
        let mut place = view.place(size, room);
        // (between two pixels of the screen every line would be blurred)
        place = place.translate(place.min.round() - place.min);
        let pixels = match pic.made.frames.get(frame) {
            Some(f) => f.pixels,
            None => pic.made.levels[view::level(pic.made.levels.iter().map(|l| l.w), pic.made.w, scale)],
        };
        let shown = place.intersect(room);
        if !shown.is_positive() {
            return;
        }
        let painter = ui.painter().with_clip_rect(Rect::from_min_max(points(room.min), points(room.max)));
        if pic.made.clear {
            checks(&painter, Rect::from_min_max(points(shown.min), points(shown.max)), points(place.min), pal);
        }
        let (a, b) = (view.in_picture(shown.min, place), view.in_picture(shown.max, place));
        let (from, to) = within(&pixels, Rect::from_two_pos(a.to_pos2(), b.to_pos2()));
        let squares = scale * size.x / pixels.w as f32 >= SQUARES;
        let mut kept = HashMap::new();
        for row in from[1]..to[1] {
            for col in from[0]..to[0] {
                let key = (pixels.at, col, row, squares);
                let begins = [(col * TILE).saturating_sub(1), (row * TILE).saturating_sub(1)];
                let tex = self.held.remove(&key).unwrap_or_else(|| {
                    let how = if squares { TextureOptions::NEAREST } else { TextureOptions::LINEAR };
                    ui.ctx().load_texture("picture", cut(pic.pixels(&pixels), &pixels, col, row).0, how)
                });
                let whole = vec2(pixels.w as f32, pixels.h as f32);
                let own =
                    [vec2((col * TILE) as f32, (row * TILE) as f32), vec2(((col + 1) * TILE) as f32, ((row + 1) * TILE) as f32).min(whole)];
                let (wide, high) = (tex.resolution()[0] as f32, tex.resolution()[1] as f32);
                let mut mesh = Mesh::with_texture(tex.id());
                for (x, y) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                    let p = vec2(own[x].x, own[y].y);
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: points(view.on_screen(p / whole, place)),
                        uv: pos2((p.x - begins[0] as f32) / wide, (p.y - begins[1] as f32) / high),
                        color: Color32::WHITE,
                    });
                }
                mesh.indices.extend([0, 1, 2, 0, 2, 3]);
                painter.add(Shape::mesh(mesh));
                kept.insert(key, tex);
            }
        }
        // the tiles that are not to be seen go, but for those of a moving one, which is soon back at them
        if pic.made.frames.is_empty() || pic.weight() > 256 << 20 {
            self.held = kept;
        } else {
            self.held.extend(kept);
        }
    }
}

/// The squares behind a picture that is see-through. They stay with the picture's corner, at ORIGIN.
fn checks(p: &egui::Painter, r: Rect, origin: Pos2, pal: &Palette) {
    const SIDE: f32 = 12.0;
    let bright = pal.bg.r() as u32 + pal.bg.g() as u32 + pal.bg.b() as u32 > 380;
    let (a, b) = if bright { (Color32::from_gray(255), Color32::from_gray(225)) } else { (Color32::from_gray(72), Color32::from_gray(52)) };
    p.rect_filled(r, 0.0, a);
    let mut mesh = Mesh::default();
    let first = |v: f32, o: f32| ((v - o) / SIDE).floor() as i32;
    for y in first(r.top(), origin.y)..=first(r.bottom(), origin.y) {
        for x in first(r.left(), origin.x)..=first(r.right(), origin.x) {
            if (x + y) % 2 != 0 {
                let square = Rect::from_min_size(origin + vec2(x as f32, y as f32) * SIDE, Vec2::splat(SIDE)).intersect(r);
                if square.is_positive() {
                    mesh.add_colored_rect(square, b);
                }
            }
        }
    }
    p.add(Shape::mesh(mesh));
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Before,
    After,
    TurnLeft,
    TurnRight,
    Larger,
    Smaller,
    Full,
    Window,
    Details,
    Trash,
    Open,
    Play,
    Stop,
    Text,
}

/// A button with a drawn picture; NAME is for screen readers, HINT for the pointer.
pub fn icon_button(ui: &mut egui::Ui, pal: &Palette, icon: Icon, name: &str, hint: &str, on: bool) -> egui::Response {
    let sense = if on { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, name));
    let p = ui.painter();
    if on && (resp.hovered() || resp.is_pointer_button_down_on()) {
        p.rect_filled(rect, CornerRadius::same(7), pal.hover);
    }
    if resp.has_focus() {
        p.rect_stroke(rect, CornerRadius::same(7), yggdrasil_ui::focus::stroke(pal), StrokeKind::Inside);
    }
    let ink = if on { pal.text } else { pal.dim.gamma_multiply(0.5) };
    let line = Stroke::new(1.6, ink);
    let c = rect.center();
    let path = |points: &[(f32, f32)]| {
        p.add(Shape::line(points.iter().map(|(x, y)| c + vec2(*x, *y)).collect(), line));
    };
    let filled = |points: &[(f32, f32)]| {
        p.add(Shape::convex_polygon(points.iter().map(|(x, y)| c + vec2(*x, *y)).collect(), ink, Stroke::NONE));
    };
    match icon {
        Icon::Before => path(&[(2.5, -6.0), (-3.5, 0.0), (2.5, 6.0)]),
        Icon::After => path(&[(-2.5, -6.0), (3.5, 0.0), (-2.5, 6.0)]),
        Icon::TurnLeft | Icon::TurnRight => {
            // three quarters of a circle, with an arrow's head where it ends
            let s = if icon == Icon::TurnRight { 1.0 } else { -1.0 };
            let at = |deg: f32| (s * 6.5 * deg.to_radians().cos(), 6.5 * deg.to_radians().sin());
            path(&(0..=18).map(|i| at(20.0 + i as f32 * 15.0)).collect::<Vec<_>>());
            let (x, y) = at(290.0);
            filled(&[(x - s * 1.0, y - 4.2), (x + s * 5.0, y + 0.4), (x - s * 1.0, y + 4.2)]);
        }
        Icon::Larger | Icon::Smaller => {
            path(&[(-6.0, 0.0), (6.0, 0.0)]);
            if icon == Icon::Larger {
                path(&[(0.0, -6.0), (0.0, 6.0)]);
            }
        }
        Icon::Full | Icon::Window => {
            let (k, arm) = if icon == Icon::Full { (6.5, -4.0) } else { (2.5, 4.0) };
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                path(&[(x * (k + arm), y * k), (x * k, y * k), (x * k, y * (k + arm))]);
            }
        }
        Icon::Details => {
            p.circle_stroke(c, 7.5, line);
            p.circle_filled(c - vec2(0.0, 3.4), 1.1, ink);
            path(&[(0.0, -0.6), (0.0, 4.0)]);
        }
        Icon::Trash => {
            path(&[(-6.5, -4.5), (6.5, -4.5)]);
            path(&[(-2.5, -4.5), (-2.5, -7.0), (2.5, -7.0), (2.5, -4.5)]);
            path(&[(-5.0, -4.5), (-4.2, 7.0), (4.2, 7.0), (5.0, -4.5)]);
        }
        Icon::Open => path(&[(-7.5, 5.5), (-7.5, -5.5), (-2.5, -5.5), (-0.5, -3.0), (7.5, -3.0), (7.5, 5.5), (-7.5, 5.5)]),
        Icon::Text => {
            // a letter in the corners of a frame
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                path(&[(x * 4.5, y * 7.5), (x * 7.5, y * 7.5), (x * 7.5, y * 4.5)]);
            }
            path(&[(-3.5, -3.5), (3.5, -3.5)]);
            path(&[(0.0, -3.5), (0.0, 4.0)]);
        }
        Icon::Play => filled(&[(-4.0, -6.0), (6.0, 0.0), (-4.0, 6.0)]),
        Icon::Stop => {
            for x in [-3.2, 3.2] {
                p.rect_filled(Rect::from_center_size(c + vec2(x, 0.0), vec2(3.2, 12.0)), 1.0, ink);
            }
        }
    }
    resp.on_hover_text(hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tiles_that_are_seen() {
        let p = Pixels { at: 0, w: TILE * 3 + 5, h: TILE };
        let seen = |x0, y0, x1, y1| within(&p, Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)));
        assert_eq!(seen(0.0, 0.0, 1.0, 1.0), ([0, 0], [4, 1]));
        assert_eq!(seen(0.5, 0.2, 0.6, 0.3), ([1, 0], [2, 1]));
        assert_eq!(seen(-1.0, 0.0, 0.1, 2.0), ([0, 0], [1, 1]));
    }

    #[test]
    fn a_tile_has_a_line_of_its_neighbors() {
        let p = Pixels { at: 0, w: TILE + 3, h: 2 };
        let all: Vec<u8> = (0..p.h).flat_map(|y| (0..p.w).flat_map(move |x| [(x % 251) as u8, y as u8, 0, 255])).collect();
        let (first, at) = cut(&all, &p, 0, 0);
        assert_eq!((first.resolution(), at), ([TILE as usize + 1, 2], [0, 0]));
        let (second, at) = cut(&all, &p, 1, 0);
        assert_eq!((second.resolution(), at), ([4, 2], [TILE - 1, 0]));
        assert_eq!(second.pixels()[0].r() as u32, (TILE - 1) % 251);
        assert_eq!(second.pixels()[4].g(), 1);
    }
}
