//! The map of Sarina's notes: the tree (`tree.rs`) as light, seen from any side: the notes are its stars, and their fibres and links are
//! all that its trunk, its boughs and its roots are made of. One texture made here and one mesh for all of it,
//! built anew only in a frame that egui draws anyway: nothing here asks for one but the short flight to a note.

use std::collections::HashSet;

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, ColorImage, EventFilter, FontId, Key, Mesh, PointerButton, Pos2, Rect, Sense, Shape, TextureHandle,
    TextureOptions, Vec2,
};
use yggdrasil_sarina::tree::{add, less, soft, times, Point, Tree, P};
use yggdrasil_ui::theme::{self, Palette};

/// How far away the eye is from the middle: the nearer, the stronger what is in front stands out.
const AWAY: f32 = 3.6;
/// The seconds of a flight to a note.
const FLIGHT: f64 = 0.35;
/// The most names drawn beside stars.
const NAMES: usize = 40;
/// The most fibres drawn: of more notes, every second, third and so on.
const FIBRES: usize = 420;

/// A note's place in the tree and its fibre.
type Fibre = (u32, Vec<Point>);

/// From where the tree is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    pub turn: f32,
    pub rise: f32,
    /// 1: the whole tree
    pub zoom: f32,
    /// what is in the middle; None: the tree's own
    pub middle: Option<P>,
}

impl Default for Eye {
    fn default() -> Eye {
        Eye { turn: 0.5, rise: 0.12, zoom: 1.0, middle: None }
    }
}

/// The space's directions as the eye has them: to the right, up, and towards it.
struct View {
    right: P,
    up: P,
    near: P,
    middle: P,
    centre: Pos2,
    /// points on the screen for a length of 1 in the middle
    scale: f32,
}

impl View {
    fn new(eye: &Eye, whole: &Whole, rect: Rect) -> View {
        // (room at the top for the folders' names)
        let room = Rect::from_min_max(rect.min + vec2(4.0, 26.0), rect.max - vec2(4.0, 4.0));
        let ((st, ct), (sr, cr)) = (eye.turn.sin_cos(), eye.rise.sin_cos());
        View {
            right: [ct, 0.0, -st],
            up: [-st * sr, cr, -ct * sr],
            near: [st * cr, sr, ct * cr],
            middle: eye.middle.unwrap_or(whole.middle),
            centre: room.center(),
            scale: (room.size() / (2.0 * whole.half)).min_elem().max(1.0) * eye.zoom,
        }
    }

    /// Where P is on the screen and how large things are there; None behind the eye.
    fn see(&self, p: P) -> Option<(Pos2, f32)> {
        let q = less(p, self.middle);
        let dot = |d: P| q[0] * d[0] + q[1] * d[1] + q[2] * d[2];
        let away = AWAY - dot(self.near);
        (away > 0.3).then(|| {
            let size = AWAY / away;
            (self.centre + vec2(dot(self.right), -dot(self.up)) * self.scale * size, size)
        })
    }

    /// The length in the space, in the plane of the middle, that D on the screen is.
    fn length(&self, d: Vec2) -> P {
        add(times(self.right, d.x / self.scale), times(self.up, -d.y / self.scale))
    }
}

/// What the whole tree takes, from its crowns down to its roots, whichever side of it is in front.
struct Whole {
    /// what is in the middle of the picture then
    middle: P,
    /// how far it goes from there to the sides, and up and down, as it is seen
    half: Vec2,
}

impl Whole {
    fn of(tree: &Tree, fibres: &[Fibre]) -> Whole {
        // (the very ends of the roots are dark)
        let roots = fibres.iter().flat_map(|(_, f)| f.iter().filter(|p| p.up > -0.9).map(|p| p.at));
        let all = roots.chain(tree.stars.iter().map(|s| s.at)).chain(tree.topics.iter().map(|t| t.top));
        // how far from the trunk each is, and how high
        let all: Vec<(f32, f32)> = all.map(|p| (p[0].hypot(p[2]), p[1])).collect();
        let (sr, cr) = Eye::default().rise.sin_cos();
        let mut whole = Whole { middle: [0.0, (tree.top - 1.0) / 2.0, 0.0], half: vec2(tree.side, 0.5) };
        // what is near looks larger, so where the middle is changes how far it goes up and down: a few steps find it
        for _ in 0..6 {
            let (mut side, mut low, mut high) = (0.0f32, 0.0f32, 0.0f32);
            for (out, up) in &all {
                let up = up - whole.middle[1];
                // as the tree turns, each is highest and lowest when it is in front or behind
                for near in [*out, -out] {
                    let at = (up * cr - near * sr) * AWAY / (AWAY - up * sr - near * cr).max(0.3);
                    (low, high) = (low.min(at), high.max(at));
                }
                side = side.max(out * AWAY / ((AWAY - up * sr).powi(2) - (out * cr).powi(2)).max(0.1).sqrt());
            }
            if side == 0.0 {
                break;
            }
            whole.middle[1] += (low + high) / 2.0;
            whole.half = vec2(side, (high - low) / 2.0);
        }
        whole
    }
}

/// What is said about the notes in a frame.
pub struct Shown<'a> {
    pub tree: &'a Tree,
    pub titles: &'a [String],
    /// 0 to 1 for each note: how new it is
    pub fresh: &'a [f32],
    /// the notes that the search finds; None: nothing is searched
    pub found: Option<&'a HashSet<u32>>,
    /// the notes of Sarina's last answer
    pub used: &'a HashSet<u32>,
    pub open: Option<u32>,
    /// another number for each tree
    pub version: u64,
}

#[derive(Default)]
pub struct Map {
    pub eye: Eye,
    /// where from, where to, and when it began
    flight: Option<(Eye, Eye, f64)>,
    pub pointed: Option<u32>,
    sprites: Option<TextureHandle>,
    /// the fibres that are always drawn and the room for all of the tree, of the tree with this number (`Shown::version`)
    fibres: Option<(u64, Vec<Fibre>, Whole)>,
    /// where each star was drawn, for the tests
    #[cfg(test)]
    pub drawn: Vec<Option<Pos2>>,
}

impl Map {
    /// Turns to the note at AT: there at once with reduced motion.
    pub fn go(&mut self, ctx: &egui::Context, at: P, still: bool) {
        self.fly(ctx, Eye { zoom: self.eye.zoom.max(2.2), middle: Some(at), ..self.eye }, still);
    }

    /// Back to the whole tree.
    pub fn whole(&mut self, ctx: &egui::Context, still: bool) {
        self.fly(ctx, Eye::default(), still);
    }

    fn fly(&mut self, ctx: &egui::Context, to: Eye, still: bool) {
        self.flight = (!still).then(|| (self.eye, to, ctx.input(|i| i.time)));
        if still {
            self.eye = to;
        }
        ctx.request_repaint();
    }

    fn on_the_way(&mut self, ctx: &egui::Context, home: P) {
        let Some((from, to, began)) = self.flight else { return };
        let t = ((ctx.input(|i| i.time) - began) / FLIGHT).clamp(0.0, 1.0) as f32;
        let s = t * t * (3.0 - 2.0 * t);
        let mix = |a: f32, b: f32| a + (b - a) * s;
        let (a, b) = (from.middle.unwrap_or(home), to.middle.unwrap_or(home));
        self.eye = Eye {
            turn: mix(from.turn, to.turn),
            rise: mix(from.rise, to.rise),
            zoom: (mix(from.zoom.ln(), to.zoom.ln())).exp(),
            middle: Some(add(times(a, 1.0 - s), times(b, s))),
        };
        if t >= 1.0 {
            (self.eye, self.flight) = (to, None);
        } else {
            ctx.request_repaint();
        }
    }

    /// Larger by F with what is at AT on the screen staying there.
    fn zoom(&mut self, view: &View, f: f32, at: Pos2) {
        let zoom = (self.eye.zoom * f).clamp(0.6, 40.0);
        let f = zoom / self.eye.zoom;
        let to = view.length((at - view.centre) * (1.0 - 1.0 / f));
        (self.eye.zoom, self.eye.middle) = (zoom, Some(add(view.middle, to)));
        self.flight = None;
    }

    fn shift(&mut self, view: &View, d: Vec2) {
        self.eye.middle = Some(less(view.middle, view.length(d)));
        self.flight = None;
    }

    fn turn(&mut self, d: Vec2) {
        self.eye.turn = (self.eye.turn - d.x).rem_euclid(std::f32::consts::TAU);
        self.eye.rise = (self.eye.rise + d.y).clamp(-1.45, 1.45);
        self.flight = None;
    }

    /// Draws the tree into what is left of UI and takes the pointer, the fingers and the keys there. The note that was clicked.
    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, s: &Shown, says: &str, still: bool) -> Option<u32> {
        let (_, rect) = ui.allocate_space(ui.available_size());
        // (an id of its own: the one it would get changes when a note is opened beside it, and the map would lose the keyboard)
        let resp = ui.interact(rect, egui::Id::unique("map-of-notes"), Sense::click_and_drag());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, says));
        let ctx = ui.ctx().clone();
        let (version, fibres, whole) = self.fibres.take().filter(|f| f.0 == s.version).unwrap_or_else(|| {
            let step = s.tree.stars.len().div_ceil(FIBRES).max(1);
            let fibres: Vec<Fibre> = (0..s.tree.stars.len() as u32).step_by(step).map(|n| (n, s.tree.fibre(n))).collect();
            let whole = Whole::of(s.tree, &fibres);
            (s.version, fibres, whole)
        });
        self.on_the_way(&ctx, whole.middle);
        let view = View::new(&self.eye, &whole, rect);
        self.moved(ui, &resp, &view, still);
        let view = View::new(&self.eye, &whole, rect);
        self.fibres = Some((version, fibres, whole));
        let seen: Vec<Option<(Pos2, f32)>> = s.tree.stars.iter().map(|star| view.see(star.at)).collect();
        #[cfg(test)]
        {
            self.drawn = seen.iter().map(|s| s.map(|s| s.0)).collect();
        }
        let at = resp.hover_pos().filter(|_| !resp.dragged()).or(resp.interact_pointer_pos().filter(|_| resp.clicked()));
        self.pointed = at.and_then(|at| nearest(&seen, at, s.found, self.eye.zoom));
        // the tree is light and stands in the night, whatever the window's colours are
        let bright = pal.bg.intensity() >= 0.5;
        let night = bright.then(|| theme::palette_for(true, Some([pal.accent.r(), pal.accent.g(), pal.accent.b()])));
        if let Some(n) = &night {
            ui.painter().rect_filled(rect, 10.0, n.bg);
        }
        let pal = night.as_ref().unwrap_or(pal);
        self.draw(ui, pal, s, &view, &seen, rect);
        if resp.has_focus() {
            ui.painter().rect_stroke(rect, 8.0, egui::Stroke::new(1.5, pal.accent), egui::StrokeKind::Inside);
        }
        if self.pointed.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.double_clicked() && self.pointed.is_none() {
            self.whole(&ctx, still);
        }
        self.pointed.filter(|_| resp.clicked())
    }

    fn moved(&mut self, ui: &egui::Ui, resp: &egui::Response, view: &View, still: bool) {
        let (fingers, shift) = ui.input(|i| (i.multi_touch(), i.modifiers.shift));
        if let Some(m) = fingers.filter(|m| resp.rect.contains(m.center_pos)) {
            self.zoom(view, m.zoom_delta, m.center_pos);
            let view = View { middle: self.eye.middle.unwrap_or(view.middle), scale: view.scale * m.zoom_delta, ..*view };
            self.shift(&view, m.translation_delta);
            return;
        }
        let d = resp.drag_delta();
        if d != Vec2::ZERO {
            if resp.dragged_by(PointerButton::Primary) && !shift {
                self.turn(d * 0.006);
            } else {
                self.shift(view, d);
            }
        }
        if let Some(at) = resp.hover_pos() {
            let (wheel, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let f = pinch * (wheel * 0.004).exp();
            if f != 1.0 {
                self.zoom(view, f, at);
            }
        }
        if resp.clicked() {
            resp.request_focus();
        }
        if !resp.has_focus() {
            return;
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(resp.id, EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() })
        });
        let pressed = |k: Key| ui.input(|i| i.key_pressed(k));
        for (k, d) in [
            (Key::ArrowLeft, vec2(-1.0, 0.0)),
            (Key::ArrowRight, vec2(1.0, 0.0)),
            (Key::ArrowUp, vec2(0.0, -1.0)),
            (Key::ArrowDown, vec2(0.0, 1.0)),
        ] {
            if pressed(k) {
                match shift {
                    true => self.shift(view, -d * 60.0),
                    false => self.turn(d * -0.18),
                }
            }
        }
        if pressed(Key::Plus) || pressed(Key::Equals) {
            self.zoom(view, 1.25, view.centre);
        }
        if pressed(Key::Minus) {
            self.zoom(view, 0.8, view.centre);
        }
        if pressed(Key::Home) || pressed(Key::Num0) {
            self.whole(ui.ctx(), still);
        }
    }

    /// The buttons' zoom, around the middle.
    pub fn step(&mut self, f: f32) {
        self.eye.zoom = (self.eye.zoom * f).clamp(0.6, 40.0);
        self.flight = None;
    }

    fn draw(&mut self, ui: &egui::Ui, pal: &Palette, s: &Shown, view: &View, seen: &[Option<(Pos2, f32)>], rect: Rect) {
        let tree = s.tree;
        let texture = self.sprites.get_or_insert_with(|| ui.ctx().load_texture("sarina-stars", sprites(), TextureOptions::LINEAR)).id();
        let mut m = Mesh::with_texture(texture);
        let colours: Vec<Color32> = (0..tree.topics.len()).map(|t| colour(t, pal)).collect();
        let of = |topic: Option<u16>| topic.map_or(Color32::from_rgb(226, 240, 190), |t| colours[t as usize]);
        // what stands out: the note under the pointer, else the open one, with what it is linked with
        let lit = self.pointed.or(s.open);
        let near: HashSet<u32> = lit.map(|l| tree.stars[l as usize].with.iter().copied().chain([l]).collect()).unwrap_or_default();
        let quiet = if lit.is_some() || s.found.is_some() { 0.45 } else { 1.0 };

        // the fibres: the fewer there are, the brighter is each
        let fibres = &self.fibres.as_ref().expect("made in `show`").1;
        let each = (110.0 / fibres.len().max(1) as f32).powf(0.62).clamp(0.4, 1.6);
        // (thicker from near, but never a rope)
        let wide = self.eye.zoom.powf(0.4).clamp(0.9, 2.6);
        for (k, (n, f)) in fibres.iter().enumerate() {
            let c = of(tree.stars[*n as usize].topic);
            // (every fifth has a wide and faint one below it: the light that the bundle gives)
            if k % 5 == 0 {
                fibre(&mut m, view, f, c, 0.075 * quiet * each, 11.0 * wide, rect);
            }
            fibre(&mut m, view, f, c, 0.62 * quiet * each, wide, rect);
        }
        // notes without a fibre of their own in the picture hang on their twig
        if fibres.len() < tree.stars.len() {
            for (i, star) in tree.stars.iter().enumerate() {
                if let (Some((a, _)), Some((b, _))) = (seen[i], star.on.and_then(|on| seen[on as usize])) {
                    line(&mut m, a, b, [0.8; 2], glow(of(star.topic), 0.25 * quiet), rect);
                }
            }
        }

        // the more links there are, the fainter each is, so that they never cover the tree; of very many only the bright ones are drawn
        let faint = (26.0 / tree.threads.len() as f32).min(0.3) * quiet;
        for [a, b] in &tree.threads {
            let bright = lit.is_some_and(|l| l == *a || l == *b);
            if !bright && faint < 0.012 {
                continue;
            }
            let (from, to) = (of(tree.stars[*a as usize].topic), of(tree.stars[*b as usize].topic));
            let points = curve(tree.link(*a, *b)).map(|(at, t)| {
                let c = if bright { pal.accent.lerp_to_gamma(Color32::WHITE, 0.3) } else { glow(from.lerp_to_gamma(to, t), faint) };
                view.see(at).map(|(at, _)| (at, if bright { 1.6 } else { 0.9 } * wide, c))
            });
            ribbon(&mut m, &points.collect::<Vec<_>>(), rect);
        }
        // the light runs up the tree to the notes that Sarina looks at, and to the one pointed at
        let gold = pal.highlight;
        for (n, c) in s.used.iter().map(|n| (*n, gold)).chain(lit.filter(|l| !s.used.contains(l)).map(|l| (l, pal.accent))) {
            if (n as usize) < tree.stars.len() {
                let f = tree.fibre(n);
                let points = |thick: f32, strong: f32| -> Vec<_> {
                    let c = |p: &Point| glow(c.lerp_to_gamma(Color32::WHITE, 0.25), strong * soft(-0.7, 0.1, p.up));
                    f.iter().map(|p| view.see(p.at).map(|(at, _)| (at, thick * wide, c(p)))).collect()
                };
                ribbon(&mut m, &points(9.0, 0.16), rect);
                ribbon(&mut m, &points(1.8, 0.85), rect);
            }
        }

        let grown = view_size(tree.stars.len(), self.eye.zoom);
        for (i, at) in seen.iter().enumerate() {
            let (Some((at, size)), n) = (at, i as u32) else { continue };
            let star = &tree.stars[i];
            let r = radius(star.with.len()) * grown * size;
            if !rect.expand(r * 15.0).contains(*at) {
                continue;
            }
            let used = s.used.contains(&n);
            let told = near.contains(&n) || used || s.found.is_some_and(|f| f.contains(&n));
            let strong = if told || (lit.is_none() && s.found.is_none()) { 1.0 } else { 0.28 };
            let fresh = 0.45 + 0.55 * s.fresh[i];
            let c = if used { gold } else { of(star.topic) };
            // a wide light that fills the crown where many notes are, a halo, and the note itself
            if !pal.high_contrast {
                spot(&mut m, *at, r * 15.0, HALO, glow(c, 0.15 * fresh * strong * grown.powi(3).min(1.0)));
            }
            spot(&mut m, *at, r * if used { 7.0 } else { 4.5 }, HALO, glow(c, if used { 1.0 } else { 0.6 * fresh } * strong));
            let shown = fresh.max(if told { 0.95 } else { 0.0 }) * strong;
            spot(&mut m, *at, r * 1.15, DISC, c.lerp_to_gamma(Color32::WHITE, 0.45).gamma_multiply(shown));
            if s.open == Some(n) || self.pointed == Some(n) {
                ring(&mut m, *at, r + 4.0, pal.accent, rect);
            }
        }
        let p = ui.painter_at(rect);
        p.add(Shape::mesh(m));
        self.names(&p, pal, s, view, seen, &near);
    }

    /// The folders' names over their crowns, and the names of the notes that stand out or, near enough, of those in sight; none over
    /// another.
    fn names(&self, p: &egui::Painter, pal: &Palette, s: &Shown, view: &View, seen: &[Option<(Pos2, f32)>], near: &HashSet<u32>) {
        let rect = p.clip_rect();
        let mut taken: Vec<Rect> = Vec::new();
        let mut write = |at: Pos2, how: Align2, words: &str, font: FontId, ink: Color32| {
            let g = p.layout_no_wrap(words.to_owned(), font, ink);
            let r = how.anchor_size(at, g.size());
            if !rect.contains_rect(r) || taken.iter().any(|t| t.intersects(r.expand(2.0))) {
                return false;
            }
            taken.push(r);
            p.rect_filled(r.expand2(vec2(5.0, 1.0)), 6.0, pal.bg.gamma_multiply(0.55));
            p.galley(r.min, g, ink);
            true
        };
        let mut told: Vec<u32> = self.pointed.or(s.open).into_iter().collect();
        told.extend(s.used.iter().copied().filter(|n| !told.contains(n)).collect::<std::collections::BTreeSet<_>>());
        let mut rest: Vec<u32> = near.iter().copied().filter(|n| !told.contains(n)).collect();
        if let Some(f) = s.found.filter(|f| f.len() <= NAMES) {
            rest.extend(f.iter().copied().filter(|n| !told.contains(n) && !near.contains(n)));
        }
        rest.sort_unstable();
        told.extend(rest);
        // near enough that few are in sight: all of those
        if told.is_empty() || self.eye.zoom > 1.5 {
            let inner = rect.shrink(10.0);
            let sight: Vec<u32> =
                (0..seen.len() as u32).filter(|n| seen[*n as usize].is_some_and(|(at, _)| inner.contains(at))).take(NAMES + 1).collect();
            if sight.len() <= NAMES {
                told.extend(sight.into_iter().filter(|n| !near.contains(n) && !s.used.contains(n)));
            }
        }
        for (k, n) in told.into_iter().take(NAMES).enumerate() {
            let Some((at, size)) = seen[n as usize] else { continue };
            let r = radius(s.tree.stars[n as usize].with.len()) * view_size(seen.len(), self.eye.zoom) * size + 6.0;
            let short = shorter(&s.titles[n as usize], 44);
            let main = k == 0 && (self.pointed.is_some() || s.open.is_some());
            let (font, ink) = (FontId::proportional(if main { 14.0 } else { 12.0 }), pal.text);
            let _ = write(at + vec2(r, 0.0), Align2::LEFT_CENTER, &short, font.clone(), ink)
                || write(at - vec2(r, 0.0), Align2::RIGHT_CENTER, &short, font, ink);
        }
        let mut topics: Vec<&yggdrasil_sarina::tree::Topic> = s.tree.topics.iter().collect();
        topics.sort_by_key(|t| std::cmp::Reverse(t.notes));
        for t in topics {
            if let Some((at, _)) = view.see(t.top) {
                write(
                    at - vec2(0.0, 6.0),
                    Align2::CENTER_BOTTOM,
                    &shorter(&t.name, 28),
                    FontId::proportional(13.0),
                    pal.text.lerp_to_gamma(pal.dim, 0.35),
                );
            }
        }
    }
}

/// A host's text on one line, at most MOST characters of it, with nothing hidden.
fn shorter(text: &str, most: usize) -> String {
    let t = yggdrasil_sarina::visible::written_out(text).replace('\n', " ");
    match t.chars().count() > most {
        true => t.chars().take(most - 1).chain(['…']).collect(),
        false => t,
    }
}

/// A star's radius by the number of notes it is linked with.
fn radius(links: usize) -> f32 {
    1.7 + 0.95 * (1.0 + links as f32).ln()
}

/// How much larger than that all stars are drawn: smaller when there are very many, and larger from near.
fn view_size(stars: usize, zoom: f32) -> f32 {
    (260.0 / stars.max(1) as f32).powf(0.22).clamp(0.45, 1.25) * zoom.powf(0.55)
}

/// The star at AT or closest to it, no further than a fingertip's half.
fn nearest(seen: &[Option<(Pos2, f32)>], at: Pos2, found: Option<&HashSet<u32>>, zoom: f32) -> Option<u32> {
    let reach = 11.0 * zoom.clamp(1.0, 2.0);
    seen.iter()
        .enumerate()
        .filter(|(i, _)| found.is_none_or(|f| f.contains(&(*i as u32))))
        .filter_map(|(i, s)| Some((i as u32, s.as_ref()?.0.distance(at))))
        .filter(|(_, d)| *d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0)
}

/// The colour of the main folder N: hues around the circle, as light as reads on the page.
pub fn colour(n: usize, pal: &Palette) -> Color32 {
    let dark = pal.bg.intensity() < 0.5;
    // from green over blue to rose: gold is for what Sarina looks at. (The golden ratio: neighbours in the list are far from each other,
    // however many there are.)
    let hue = 2.75 + 3.4 * (0.35 + n as f32 * 0.618_034).fract();
    let (l, c) = match (dark, pal.high_contrast) {
        (true, false) => (0.80, 0.13),
        (true, true) => (0.88, 0.10),
        (false, false) => (0.56, 0.15),
        (false, true) => (0.42, 0.13),
    };
    oklch(l, c, hue)
}

/// Björn Ottosson's OKLab, whose lightness is the same for every hue.
fn oklch(l: f32, c: f32, hue: f32) -> Color32 {
    let (b, a) = hue.sin_cos();
    let (a, b) = (a * c, b * c);
    let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let byte = |v: f32| (egui::ecolor::gamma_from_linear(v.clamp(0.0, 1.0)) * 255.0).round() as u8;
    Color32::from_rgb(
        byte(4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z),
        byte(-1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z),
        byte(-0.004_196_086 * x - 0.703_418_6 * y + 1.707_614_7 * z),
    )
}

/// The colour C as light that is added to what is behind it, STRONG from 0 to 1.
fn glow(c: Color32, strong: f32) -> Color32 {
    let [r, g, b, _] = c.gamma_multiply(strong.clamp(0.0, 1.0)).to_array();
    Color32::from_rgba_premultiplied(r, g, b, 0)
}

/// Draws the fibre F of a note with the colour C: that colour among the notes, green below them, and gold where the trunk faces the eye.
fn fibre(m: &mut Mesh, view: &View, f: &[Point], c: Color32, strong: f32, wide: f32, rect: Rect) {
    let (root, bark, gold) = (Color32::from_rgb(22, 112, 84), Color32::from_rgb(48, 176, 62), Color32::from_rgb(238, 196, 74));
    let points = f.iter().map(|p| {
        let facing = p.out[0] * view.near[0] + p.out[1] * view.near[1] + p.out[2] * view.near[2];
        // (brightest half way up the trunk)
        let light = soft(-0.1, 0.4, p.up) * soft(1.3, 0.6, p.up);
        let wood = root.lerp_to_gamma(bark, soft(-0.5, 0.3, p.up)).lerp_to_gamma(gold, light * soft(0.1, 0.95, facing));
        let c = wood.lerp_to_gamma(c, soft(0.9, 1.9, p.up));
        // what is on the far side is darker, and a root ends in the dark
        let front = if p.up < 2.0 { 0.35 + 0.65 * soft(-0.6, 0.7, facing) } else { 1.0 };
        let (at, size) = view.see(p.at)?;
        Some((at, wide * size, glow(c, strong * front * soft(-1.0, -0.35, p.up) * (0.55 + 0.45 * soft(3.0, 1.6, p.up)))))
    });
    ribbon(m, &points.collect::<Vec<_>>(), rect);
}

/// Points on the soft curve that P pulls (a B-spline from its first to its last), with how far along each is.
fn curve(p: [P; 5]) -> impl Iterator<Item = (P, f32)> {
    const EACH: usize = 4;
    let at = move |i: isize| p[i.clamp(0, 4) as usize];
    (0..=6 * EACH).map(move |k| {
        let (i, t) = (k / EACH, (k % EACH) as f32 / EACH as f32);
        let i = i as isize;
        let (a, b, c) = ((1.0 - t).powi(3) / 6.0, (3.0 * t.powi(3) - 6.0 * t * t + 4.0) / 6.0, t.powi(3) / 6.0);
        let sum = add(add(times(at(i - 2), a), times(at(i - 1), b)), add(times(at(i), 1.0 - a - b - c), times(at(i + 1), c)));
        (sum, k as f32 / (6 * EACH) as f32)
    })
}

/// The three pictures of the texture, beside each other, 64 pixels each: a soft halo, a disc with a smooth edge, and a line's side.
const HALO: usize = 0;
const DISC: usize = 1;
const LINE: usize = 2;
const CELL: usize = 64;

fn sprites() -> ColorImage {
    let mut img = ColorImage::filled([3 * CELL, CELL], Color32::TRANSPARENT);
    let half = CELL as f32 / 2.0;
    for y in 0..CELL {
        for x in 0..CELL {
            let (dx, dy) = ((x as f32 + 0.5 - half) / (half - 2.0), (y as f32 + 0.5 - half) / (half - 2.0));
            let r = dx.hypot(dy);
            let halo = (1.0 - r).max(0.0).powf(2.2);
            let disc = ((1.0 - r) * 6.0).clamp(0.0, 1.0);
            let line = ((1.0 - dy.abs()) * 2.2).clamp(0.0, 1.0);
            for (cell, a) in [(HALO, halo), (DISC, disc), (LINE, line)] {
                img[(cell * CELL + x, y)] = Color32::from_white_alpha((a * 255.0).round() as u8);
            }
        }
    }
    img
}

/// The corners of a picture in the texture, half a pixel inside it.
fn uv(cell: usize) -> Rect {
    let u = |x: f32| (cell as f32 * CELL as f32 + x) / (3 * CELL) as f32;
    let e = 0.5 / CELL as f32;
    Rect::from_min_max(pos2(u(0.5), e), pos2(u(CELL as f32 - 0.5), 1.0 - e))
}

fn spot(m: &mut Mesh, at: Pos2, r: f32, cell: usize, c: Color32) {
    m.add_rect_with_uv(Rect::from_center_size(at, Vec2::splat(2.0 * r)), uv(cell), c);
}

/// A line from A to B, THICK at both ends in points (thinner than one: fainter instead); nothing when it is out of sight.
fn line(m: &mut Mesh, a: Pos2, b: Pos2, thick: [f32; 2], c: Color32, rect: Rect) {
    let d = b - a;
    if d.length_sq() < 0.01 || !rect.intersects(Rect::from_two_pos(a, b).expand(thick[0].max(thick[1]) + 1.0)) {
        return;
    }
    let side = d.normalized().rot90();
    let c = c.gamma_multiply(thick[0].max(thick[1]).clamp(0.25, 1.0));
    let half = thick.map(|t| t.max(1.0) * 0.62 + 0.35);
    let uv = uv(LINE);
    let n = m.vertices.len() as u32;
    for (at, v) in [
        (a - side * half[0], uv.top()),
        (a + side * half[0], uv.bottom()),
        (b + side * half[1], uv.bottom()),
        (b - side * half[1], uv.top()),
    ] {
        m.vertices.push(egui::epaint::Vertex { pos: at, uv: pos2(uv.center().x, v), color: c });
    }
    m.add_triangle(n, n + 1, n + 2);
    m.add_triangle(n, n + 2, n + 3);
}

/// A line through POINTS with a thickness and a colour at each, soft at its sides; broken where a point is behind the eye.
fn ribbon(m: &mut Mesh, points: &[Option<(Pos2, f32, Color32)>], rect: Rect) {
    let uv = uv(LINE);
    let mut before: Option<u32> = None;
    for (i, p) in points.iter().enumerate() {
        let Some((at, thick, c)) = p else {
            before = None;
            continue;
        };
        let next = points.get(i + 1).copied().flatten().map_or(*at, |n| n.0);
        let last = i.checked_sub(1).and_then(|i| points[i]).map_or(*at, |l| l.0);
        let side = (next - last).normalized().rot90() * (thick.max(1.0) * 0.62 + 0.35);
        let n = m.vertices.len() as u32;
        for (pos, v) in [(*at - side, uv.top()), (*at + side, uv.bottom())] {
            m.vertices.push(egui::epaint::Vertex { pos, uv: pos2(uv.center().x, v), color: *c });
        }
        if let Some(b) = before.filter(|_| rect.expand(*thick).intersects(Rect::from_two_pos(last, *at))) {
            m.add_triangle(b, b + 1, n + 1);
            m.add_triangle(b, n + 1, n);
        }
        before = Some(n);
    }
}

fn ring(m: &mut Mesh, at: Pos2, r: f32, c: Color32, rect: Rect) {
    let on = |i: usize| at + r * Vec2::angled(i as f32 / 24.0 * std::f32::consts::TAU);
    for i in 0..24 {
        line(m, on(i), on(i + 1), [1.6; 2], c, rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yggdrasil_sarina::proto::Note;

    /// The whole tree, with the folders' names over it and the roots under it, is in the picture at every size of the window, whichever
    /// side of it is turned to the front, as it is first seen and after "Show all".
    #[test]
    fn the_whole_tree_fits_with_its_roots() {
        for n in [1usize, 12, 80, 900] {
            let folders = ["Guides", "Lessons", "Projects/Desktop", "Talks", "Daily"];
            let notes = (0..n).map(|i| {
                let folder = folders[i * i % 7 % 5];
                (format!("{folder}/{i}.md"), Note { path: format!("{folder}/{i}.md"), folder: folder.into(), ..Note::default() })
            });
            let tree = yggdrasil_sarina::tree::grow(&notes.collect());
            let fibres: Vec<Fibre> = (0..n as u32).map(|i| (i, tree.fibre(i))).collect();
            let whole = Whole::of(&tree, &fibres);
            for size in [vec2(820.0, 560.0), vec2(300.0, 500.0), vec2(1600.0, 240.0)] {
                let rect = Rect::from_min_size(pos2(250.0, 130.0), size);
                for turn in [Eye::default().turn, 0.0, 1.3, 2.9, 4.4] {
                    let view = View::new(&Eye { turn, ..Eye::default() }, &whole, rect);
                    let at = |p: P| view.see(p).expect("in front of the eye").0;
                    for p in fibres.iter().flat_map(|f| &f.1).filter(|p| p.up > -0.9) {
                        assert!(rect.contains(at(p.at)), "{n} notes, {size:?}, turned {turn}: {p:?} at {:?} in {rect:?}", at(p.at));
                    }
                    for t in &tree.topics {
                        assert!(at(t.top).y - 22.0 >= rect.top(), "{n} notes, {size:?}, turned {turn}: no room over {}", t.name);
                    }
                }
            }
        }
    }
}
