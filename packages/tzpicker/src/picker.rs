//! The picker: the map (click or tap a place, drag to move, pinch, Ctrl+wheel, double-click or the buttons to zoom) with the
//! UTC offsets along its foot, and the list beside it (below it when the room is narrow), with its search box.
//!
//! To screen readers: the search field "Search time zones", the list "Time zones" whose items are the rows (named after the
//! zone, its UTC offset, cities and time the description, the chosen one selected), and the zoom buttons "Zoom in" and "Zoom
//! out". The map is for the pointer only (no stop for Tab, nothing to a reader): the list and the search do what it does.
//!
//! With the keyboard: Enter in the search field picks the first zone it found and goes to it in the list, which is one stop for
//! Tab (the arrow keys go from row to row, Enter or Space picks).

use std::sync::Arc;

use eframe::egui::{
    self, text::LayoutJob, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions,
};
use yggdrasil_ui::focus;
use yggdrasil_ui::theme::Palette;

use crate::catalog::{utc_offset, Catalog};
use crate::draw::{self, Colors, View, LAT_BOTTOM, LAT_TOP};
use crate::world::World;

/// How the picker behaves where it is shown.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Off: everything shows, nothing can be changed (Settings, while the time zone is set automatically).
    pub enabled: bool,
    /// Local times as 14:05 (else 2:05 PM).
    pub clock_24h: bool,
    /// The list's height when it is below the map.
    pub list_height: f32,
}

impl Default for Options {
    fn default() -> Self {
        Options { enabled: true, clock_24h: true, list_height: 300.0 }
    }
}

#[derive(Clone, PartialEq)]
struct Drawn {
    view: View,
    size: [usize; 2],
    ppp: f32,
    colors: Colors,
    band: Option<i32>,
}

pub struct Picker {
    catalog: Arc<Catalog>,
    view: View,
    search: String,
    texture: Option<(Drawn, TextureHandle)>,
    /// The zone chosen when last shown: the list scrolls to it and the map follows it when it changes.
    shown: Option<String>,
    /// The search box has the keyboard once it is drawn (`take_keyboard`).
    keyboard: bool,
    /// What its controls' ids begin with: the same with the list beside the map and below it, so that a window made narrower
    /// does not take the keyboard away.
    id: egui::Id,
}

/// The least height of a row and of a heading: more in a font with high lines.
const ROW: f32 = 46.0;
const HEADER: f32 = 30.0;
const AXIS: f32 = 38.0;

impl Picker {
    pub fn new(catalog: Arc<Catalog>) -> Picker {
        Picker { catalog, view: View::default(), search: String::new(), texture: None, shown: None, keyboard: false, id: egui::Id::NULL }
    }

    /// The search box has the keyboard, for a page that just opened.
    pub fn take_keyboard(&mut self) {
        self.keyboard = true;
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Shows the picker with `current` chosen; returns the zone picked (a tz database name), if one was.
    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, current: &str, opts: Options) -> Option<String> {
        let changed = self.shown.as_deref() != Some(current);
        self.shown = Some(current.to_string());
        self.id = ui.scope_id();
        let w = ui.available_width();
        let beside = w >= 860.0;
        let list_w = if beside { (w * 0.30).clamp(300.0, 400.0) } else { w };
        let map_w = if beside { w - list_w - 18.0 } else { w };
        let map_h = (map_w * (LAT_TOP - LAT_BOTTOM) / 360.0).round();
        let mut picked = None;
        if beside {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| picked = picked.take().or(self.map(ui, pal, current, vec2(map_w, map_h), changed, &opts)));
                ui.add_space(18.0 - ui.spacing().item_spacing.x);
                ui.vertical(|ui| picked = picked.take().or(self.list(ui, pal, current, vec2(list_w, map_h + AXIS), changed, &opts)));
            });
        } else {
            picked = self.map(ui, pal, current, vec2(map_w, map_h), changed, &opts);
            ui.add_space(10.0);
            picked = picked.or(self.list(ui, pal, current, vec2(list_w, opts.list_height), changed, &opts));
        }
        picked.filter(|p| p != current)
    }

    fn colors(pal: &Palette) -> Colors {
        let light = pal.bg.r() > 128;
        let mix = |a: Color32, b: Color32, t: f32| {
            let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
            Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
        };
        Colors {
            dots: if light { pal.accent.gamma_multiply(0.16) } else { pal.accent.gamma_multiply(0.14) },
            land: if light { mix(pal.bg, pal.accent, 0.22) } else { mix(pal.strip, pal.accent, 0.30) },
            lines: if light { pal.accent.gamma_multiply(0.20) } else { pal.text.gamma_multiply(0.13) },
            highlight: pal.highlight,
            light,
        }
    }

    fn map(&mut self, ui: &mut egui::Ui, pal: &Palette, current: &str, size: egui::Vec2, changed: bool, opts: &Options) -> Option<String> {
        let world = World::get();
        let cat = self.catalog.clone();
        let cur = cat.index(current);
        // clicks and drags, but no keyboard focus: the map has nothing for the keyboard or a screen reader (the list has)
        let sense = if opts.enabled { Sense::CLICK | Sense::DRAG } else { Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(size, sense);
        let (w, h) = (rect.width(), rect.height());
        let local = |p: Pos2| (p.x - rect.left(), p.y - rect.top());
        let mut picked = None;
        if opts.enabled {
            if resp.dragged() {
                let d = resp.drag_delta();
                let s = self.view.scale(w);
                self.view.lon -= d.x / s;
                self.view.lat += d.y / s;
                self.view = self.view.clamp(w, h);
            }
            if let Some(p) = resp.hover_pos() {
                let (x, y) = local(p);
                // pinching and Ctrl+wheel (the plain wheel scrolls the page around the map)
                let mut z = ui.input(|i| i.zoom_delta());
                if resp.double_clicked() {
                    z *= 2.0;
                }
                if (z - 1.0).abs() > 1e-4 {
                    self.view = self.view.zoom_at(w, h, z, x, y);
                }
                if resp.clicked() && !resp.double_clicked() {
                    let (lon, lat) = self.view.to_deg(w, h, x, y);
                    picked = cat.nearest(lon, lat, world.offset_at(lon, lat)).map(|i| cat.zones[i].id.clone());
                }
            }
        }
        // a zone chosen in the list, off the zoomed-in map: the map moves to it
        if changed {
            if let Some((lon, lat)) = cur.and_then(|i| cat.zones[i].at) {
                let (x, y) = self.view.to_px(w, h, lon, lat);
                if !(0.0..=w).contains(&x) || !(0.0..=h).contains(&y) {
                    self.view = View { lon, lat, ..self.view }.clamp(w, h);
                }
            }
        }
        self.view = self.view.clamp(w, h);

        // the picture, drawn again only when what it shows changed
        let ppp = ui.ctx().pixels_per_point();
        let shown_zone = picked.as_deref().and_then(|p| cat.index(p)).or(cur);
        let want = Drawn {
            view: self.view,
            size: [(w * ppp).round() as usize, (h * ppp).round() as usize],
            ppp,
            colors: Self::colors(pal),
            band: shown_zone.map(|i| cat.zones[i].standard).filter(|_| shown_zone.is_some_and(|i| cat.zones[i].id != "UTC")),
        };
        if self.texture.as_ref().is_none_or(|(d, _)| *d != want) {
            let img = draw::render(world, &want.view, want.size[0], want.size[1], ppp, &want.colors, want.band);
            match &mut self.texture {
                Some((d, t)) => {
                    t.set(img, TextureOptions::LINEAR);
                    *d = want.clone();
                }
                None => self.texture = Some((want.clone(), ui.ctx().load_texture("tz-map", img, TextureOptions::LINEAR))),
            }
        }
        let light = want.colors.light;
        let painter = ui.painter_at(rect.expand(2.0));
        let radius = CornerRadius::same(12);
        painter.rect_filled(rect, radius, if light { Color32::WHITE } else { pal.strip });
        if let Some((_, t)) = &self.texture {
            painter.add(
                egui::epaint::RectShape::filled(rect, radius, Color32::WHITE)
                    .with_texture(t.id(), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))),
            );
        }
        painter.rect_stroke(rect, radius, Stroke::new(1.0, pal.border), StrokeKind::Inside);
        let to_screen = |lon: f32, lat: f32| {
            let (x, y) = self.view.to_px(w, h, lon, lat);
            Pos2::new(rect.left() + x, rect.top() + y)
        };
        let hi = pal.highlight;
        // the place chosen: a ring, as in the band's colour
        if let Some(at) = shown_zone.and_then(|i| cat.zones[i].at) {
            let p = to_screen(at.0, at.1);
            if rect.contains(p) {
                painter.circle_filled(p, 13.0, hi.gamma_multiply(0.16));
                painter.circle_stroke(p, 7.5, Stroke::new(2.0, hi));
                painter.circle_filled(p, 2.6, hi);
            }
        }
        // the place under the pointer (a mouse; a tap picks at once)
        let hovered = resp.hover_pos().filter(|_| opts.enabled && !resp.dragged()).and_then(|p| {
            let (x, y) = local(p);
            let (lon, lat) = self.view.to_deg(w, h, x, y);
            cat.nearest(lon, lat, world.offset_at(lon, lat))
        });
        if let Some(at) = hovered.filter(|&i| Some(i) != shown_zone).and_then(|i| cat.zones[i].at) {
            let p = to_screen(at.0, at.1);
            painter.circle_stroke(p, 6.0, Stroke::new(1.5, pal.text.gamma_multiply(0.7)));
        }
        if resp.hovered() && opts.enabled {
            ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Crosshair });
        }
        // the label: what is under the pointer, else what is chosen
        let label = |i: usize| {
            let z = &cat.zones[i];
            let g = &cat.groups[cat.group_of[i]];
            let title = if g.named || z.id == "UTC" { g.name.clone() } else { format!("{}, {}", z.city, z.country) };
            (title, format!("{}  {}  {}", z.id, utc_offset(z.now), local_time(&z.id, opts.clock_24h)))
        };
        let max = (w - 120.0).max(120.0);
        let long = ui.painter().layout_no_wrap("America/Argentina/Buenos_Aires  UTC-03:00  12:00 PM".into(), FontId::monospace(12.0), hi);
        // (under a map with no room for it: what is chosen)
        let below = max < long.size().x;
        if let Some(i) = hovered.or(shown_zone).filter(|_| !below) {
            let (title, mono) = label(i);
            let t1 = one_line(ui, &title, FontId::proportional(14.0), pal.text, max);
            let t2 = one_line(ui, &mono, FontId::monospace(12.0), if hovered.is_some() { pal.dim } else { hi }, max);
            let bw = t1.size().x.max(t2.size().x) + 30.0;
            // bottom left: the South Pacific, where nobody's place is hidden
            let second = (7.0 + t1.size().y).max(27.0);
            let bh = (second + t2.size().y + 5.0).max(48.0);
            let b = Rect::from_min_size(rect.left_bottom() + vec2(12.0, -12.0 - bh), vec2(bw, bh));
            let fill = if light { Color32::from_white_alpha(235) } else { pal.field.gamma_multiply(0.92) };
            painter.rect_filled(b, CornerRadius::same(8), fill);
            painter.rect_stroke(b, CornerRadius::same(8), Stroke::new(1.0, pal.border), StrokeKind::Inside);
            painter.rect_filled(Rect::from_min_size(b.min, vec2(3.0, b.height())), CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, pal.accent);
            painter.galley(b.min + vec2(16.0, 7.0), t1, pal.text);
            painter.galley(b.min + vec2(16.0, second), t2, pal.text);
        }
        // zoom buttons
        if opts.enabled {
            let mut z = 1.0;
            for (k, (label, factor)) in [("+", 2.0f32), ("\u{2212}", 0.5)].into_iter().enumerate() {
                let c = Pos2::new(rect.right() - 24.0, rect.bottom() - 58.0 + k as f32 * 34.0);
                let r = Rect::from_center_size(c, vec2(28.0, 28.0));
                let off = factor < 1.0 && self.view.zoom <= 1.0;
                let id = |k: usize| self.id.with(("tz-zoom", k));
                // Zoom out goes off with the last step out: the keyboard goes to Zoom in, not to nothing
                if off && ui.memory(|m| m.focused()) == Some(id(k)) {
                    ui.memory_mut(|m| m.request_focus(id(0)));
                }
                let b = ui.interact(r, id(k), if off { Sense::hover() } else { Sense::click() });
                let name = if factor > 1.0 { "Zoom in" } else { "Zoom out" };
                b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !off, name));
                let fill = if b.hovered() && !off {
                    pal.hover
                } else if light {
                    Color32::WHITE
                } else {
                    pal.field
                };
                painter.circle_filled(c, 14.0, fill);
                painter.circle_stroke(c, 14.0, Stroke::new(1.0, pal.border));
                painter.text(
                    c,
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(17.0),
                    if off { pal.dim.gamma_multiply(0.5) } else { pal.text },
                );
                if b.clicked() {
                    z = factor;
                }
            }
            if z != 1.0 {
                self.view = self.view.zoom_at(w, h, z, w / 2.0, h / 2.0);
            }
        } else {
            painter.rect_filled(rect, radius, if light { Color32::from_white_alpha(110) } else { Color32::from_black_alpha(110) });
        }
        self.axis(ui, pal, rect, shown_zone.map(|i| cat.zones[i].standard));
        if let Some(i) = shown_zone.filter(|_| below) {
            let (title, mono) = label(i);
            ui.add(egui::Label::new(egui::RichText::new(title).size(14.0).color(pal.text)).wrap());
            ui.add(egui::Label::new(egui::RichText::new(mono).font(FontId::monospace(12.0)).color(hi)).wrap());
        }
        picked
    }

    /// The UTC offsets under the map, -12 to +12 hours where the map shows them, the chosen one in the highlight colour.
    fn axis(&self, ui: &mut egui::Ui, pal: &Palette, map: Rect, chosen: Option<i32>) {
        let (rect, _) = ui.allocate_exact_size(vec2(map.width(), AXIS), Sense::hover());
        let painter = ui.painter_at(rect.expand(4.0));
        let (w, h) = (map.width(), map.height());
        let x_of = |hours: f32| map.left() + self.view.to_px(w, h, hours * 15.0, 0.0).0;
        let y = rect.top() + 12.0;
        let (x0, x1) = (x_of(-12.0).max(map.left()), x_of(12.0).min(map.right()));
        painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], Stroke::new(1.0, pal.border));
        // the chosen offset where the map shows it (+13 and +14 lie past the date line: at the end of the axis)
        let chosen_x = chosen.map(|s| x_of((s as f32 / 3600.0).min(12.0))).filter(|x| *x >= map.left() - 1.0 && *x <= map.right() + 1.0);
        let hour = x_of(1.0) - x_of(0.0);
        let every = if self.view.zoom >= 2.5 && hour >= 27.0 {
            1
        } else if hour >= 10.0 {
            3
        } else {
            6
        };
        // the words under `x`: at the map's edges they end with it
        let words = |x: f32, text: &str, size: f32, edge: f32, color: Color32| {
            let words = painter.layout_no_wrap(text.to_string(), FontId::monospace(size), color);
            let align = if x < map.left() + edge {
                Align2::LEFT_TOP
            } else if x > map.right() - edge {
                Align2::RIGHT_TOP
            } else {
                Align2::CENTER_TOP
            };
            (align.anchor_size(Pos2::new(x, y + 8.0), words.size()), words)
        };
        let label = chosen_x.zip(chosen).map(|(x, s)| words(x, utc_offset(s).trim_start_matches("UTC"), 12.0, 30.0, pal.highlight));
        for hrs in -12..=12 {
            let x = x_of(hrs as f32);
            if x < map.left() - 1.0 || x > map.right() + 1.0 {
                continue;
            }
            let p = Pos2::new(x, y);
            painter.circle_filled(p, 2.6, pal.bg);
            painter.circle_stroke(p, 2.6, Stroke::new(1.0, pal.dim.gamma_multiply(0.8)));
            let near = chosen_x.is_some_and(|c| (c - x).abs() < 34.0);
            if hrs % every == 0 && !near {
                let text = if hrs == 0 { "0".to_string() } else { format!("{hrs:+}") };
                let (r, words) = words(x, &text, 11.0, 10.0, pal.dim);
                if !label.as_ref().is_some_and(|(l, _)| l.expand(3.0).intersects(r)) {
                    painter.galley(r.min, words, pal.dim);
                }
            }
        }
        if let (Some(x), Some((r, words))) = (chosen_x, label) {
            let p = Pos2::new(x, y);
            painter.circle_filled(p, 7.0, pal.highlight.gamma_multiply(0.22));
            painter.circle_filled(p, 4.2, pal.highlight);
            painter.galley(r.min, words, pal.highlight);
        }
    }

    fn list(&mut self, ui: &mut egui::Ui, pal: &Palette, current: &str, size: egui::Vec2, changed: bool, opts: &Options) -> Option<String> {
        let cat = self.catalog.clone();
        let cur = cat.index(current);
        let cur_group = cur.map(|i| cat.group_of[i]);
        let mut picked = None;
        ui.set_width(size.x);
        let light = pal.bg.r() > 128;
        // (the frame is the field's own: the ring is around all of it, and a click on its edge writes in it, too)
        let frame = egui::Frame::new()
            .fill(if light { Color32::WHITE } else { pal.strip })
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(CornerRadius::same(10));
        let search = ui
            .add_enabled(
                opts.enabled,
                egui::TextEdit::singleline(&mut self.search)
                    .id(self.id.with("tz-search"))
                    .hint_text("City, country, or offset (UTC-07)")
                    .desired_width(size.x)
                    .frame(frame.inner_margin(egui::Margin::symmetric(10, 7))),
            )
            .accessible_name("Search time zones");
        let search_h = search.rect.height();
        if std::mem::take(&mut self.keyboard) {
            search.request_focus();
        }
        let rows = cat.search(&self.search);
        let id = self.id;
        let row_id = |g: usize| id.with(("tz-row", g));
        if search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let typed = !self.search.trim().is_empty();
            let to = rows.iter().find(|(g, _)| typed || Some(*g) == cur_group);
            ui.memory_mut(|m| m.request_focus(to.map_or(search.id, |(g, _)| row_id(*g))));
            picked = to.filter(|_| typed).map(|&(_, m)| cat.zones[m].id.clone());
        }
        ui.add_space(6.0);
        // the zone in use is what its row shows, unless a search found another city of it
        let all = self.search.trim().is_empty();
        let shows = |g: usize, m: usize| if all && cur_group == Some(g) { cur.unwrap_or(m) } else { m };
        // the rows, under a heading for each offset, as high as their lines are: more than one where the time leaves no room for
        // the words of a row
        let time_w = ui.painter().layout_no_wrap("12:00 PM".into(), FontId::monospace(12.0), pal.dim).size().x;
        let text_w = size.x - 12.0 - ui.spacing().scroll.allocated_width() - 30.0 - time_w;
        let words = |ui: &egui::Ui, g: usize, detail: &str| {
            let name = ui.painter().layout(cat.groups[g].name.clone(), FontId::proportional(14.0), pal.text, text_w);
            let second = (5.0 + name.size().y).max(24.0);
            (name, second, ui.painter().layout(detail.to_string(), FontId::proportional(12.0), pal.dim, text_w))
        };
        let header_h = (ui.fonts_mut(|f| f.row_height(&FontId::monospace(11.5))) + 14.0).max(HEADER);
        // (top, height, the row's group and member or None for a heading, the offset)
        type Item = (f32, f32, Option<(usize, usize)>, i32);
        let mut items: Vec<Item> = vec![];
        let mut y = 0.0;
        let mut last = None;
        for &(g, m) in &rows {
            let off = cat.groups[g].standard;
            if last != Some(off) {
                items.push((y, header_h, None, off));
                y += header_h;
                last = Some(off);
            }
            let detail = cat.row_detail(g, shows(g, m), 4);
            let (_, second, cities) = words(ui, g, &detail);
            let height = (second + if detail.is_empty() { 9.0 } else { cities.size().y + 7.0 }).max(ROW);
            items.push((y, height, Some((g, m)), off));
            y += height;
        }
        let total = y;
        let list_h = (size.y - search_h - 6.0 - ui.spacing().item_spacing.y).max(80.0);
        let (outer, _) = ui.allocate_exact_size(vec2(size.x, list_h), Sense::hover());
        ui.painter().rect_filled(outer, CornerRadius::same(12), if light { Color32::WHITE } else { pal.strip });
        ui.painter().rect_stroke(outer, CornerRadius::same(12), Stroke::new(1.0, pal.border), StrokeKind::Inside);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(outer.shrink2(vec2(6.0, 6.0))));
        let scroll_to = (changed || self.search.is_empty() && search.changed())
            .then(|| items.iter().find(|(_, _, r, _)| r.is_some_and(|(g, _)| Some(g) == cur_group)).map(|(y, h, ..)| (*y, *h)))
            .flatten()
            .map(|row| from_a_whole_row(items.iter().map(|(y, h, ..)| (*y, *h)), row, inner.max_rect().height()));
        if rows.is_empty() {
            inner.add_space(10.0);
            inner.label(egui::RichText::new("No matching time zones").color(pal.dim));
        }
        let mut area = egui::ScrollArea::vertical().id_salt("tz-list").auto_shrink([false, false]);
        // (`scroll_to_rect` goes by the part of the list that shows: with none, under the edge of a low window, by nothing)
        let in_sight = inner.clip_rect().intersect(outer).is_positive();
        if let Some(top) = scroll_to.filter(|_| !in_sight) {
            area = area.vertical_scroll_offset(top);
        }
        focus::list(&mut inner, area, |ui, viewport| {
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                node.set_role(egui::Role::ListBox);
                node.set_label("Time zones");
            });
            let width = ui.available_width();
            let (all, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
            let origin = all.min;
            // the stop for Tab: the row that has the keyboard, else the one chosen; it is there out of sight too
            let held = ui.memory(|m| m.focused());
            let at = rows.iter().position(|(g, _)| held == Some(row_id(*g)));
            let at = at.or_else(|| rows.iter().position(|(g, _)| Some(*g) == cur_group)).unwrap_or(0);
            let stop = rows.get(at).map(|(g, _)| *g);
            let mut stopped = None;
            let first = items.partition_point(|(y, h, ..)| *y + *h < viewport.min.y);
            let seen = first.saturating_sub(1)..items.partition_point(|(y, ..)| *y <= viewport.max.y);
            let stop_item = items.iter().position(|(_, _, row, _)| row.is_some_and(|(g, _)| Some(g) == stop));
            for i in seen.clone().chain(stop_item.filter(|i| !seen.contains(i))) {
                let (y, height, row, off) = items[i];
                let r = Rect::from_min_size(origin + vec2(0.0, y), vec2(width, height));
                let p = ui.painter();
                let Some((g, m)) = row else {
                    p.text(r.left_bottom() + vec2(8.0, -7.0), Align2::LEFT_BOTTOM, utc_offset(off), FontId::monospace(11.5), pal.dim);
                    continue;
                };
                let gr = &cat.groups[g];
                let chosen = cur_group == Some(g);
                let shows = shows(g, m);
                let sense = match (opts.enabled, Some(g) == stop) {
                    (true, true) => Sense::click(),
                    (true, false) => Sense::CLICK,
                    _ => Sense::hover(),
                };
                let resp = ui.interact(r, row_id(g), sense);
                let body = r.shrink2(vec2(0.0, 2.0));
                if chosen {
                    p.rect_filled(body, CornerRadius::same(8), pal.select);
                    p.rect_filled(
                        Rect::from_min_size(body.min + vec2(0.0, 8.0), vec2(3.0, body.height() - 16.0)),
                        CornerRadius::same(2),
                        pal.highlight,
                    );
                } else if resp.hovered() && opts.enabled {
                    p.rect_filled(body, CornerRadius::same(8), pal.hover);
                }
                let time = local_time(&cat.zones[shows].id, opts.clock_24h);
                let detail = cat.row_detail(g, shows, 4);
                // to screen readers an item of the list, named after the zone, the offset heading over it, the cities and the
                // time the description, the chosen one selected
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBoxOption, opts.enabled, &gr.name));
                resp.ctx.accesskit_node_builder(resp.id, |node| {
                    node.set_selected(chosen);
                    node.set_description(row_said(off, &detail, &time));
                });
                let tg = ui.painter().layout_no_wrap(time, FontId::monospace(12.0), pal.dim);
                let (t1, second, t2) = words(ui, g, &detail);
                // (a name alone stands beside the time)
                let top = if detail.is_empty() { (body.height() - t1.size().y) / 2.0 } else { 5.0 };
                p.galley(body.min + vec2(14.0, top), t1, pal.text);
                p.galley(body.min + vec2(14.0, second), t2, pal.dim);
                p.galley(Pos2::new(body.right() - 10.0 - tg.size().x, body.center().y - tg.size().y / 2.0), tg, pal.dim);
                if resp.clicked() && (!chosen || shows != cur.unwrap_or(m)) {
                    picked = Some(cat.zones[shows].id.clone());
                }
                if Some(g) == stop {
                    stopped = Some(resp);
                }
            }
            if let Some(to) = stopped.and_then(|r| focus::line(&r, at, rows.len())) {
                ui.memory_mut(|m| m.request_focus(row_id(rows[to].0)));
            }
            scroll_to.filter(|_| in_sight).map(|top| Rect::from_min_size(origin + vec2(0.0, top), viewport.size()))
        });
        picked
    }
}

/// How far down the list is scrolled to have `row` (its top and height, as `all` the rows) near the middle of `view`: to the top of a
/// row or heading, so that none is cut in two up there, unless `row` would then not be whole.
fn from_a_whole_row(all: impl Iterator<Item = (f32, f32)>, row: (f32, f32), view: f32) -> f32 {
    let middle = (row.0 + (row.1 - view) / 2.0).max(0.0);
    let cut = all.take_while(|(y, _)| *y <= middle).last().map_or(0.0, |(y, _)| y);
    if row.0 + row.1 <= cut + view {
        cut
    } else {
        middle
    }
}

/// What a screen reader says of a row after its name: "UTC-07:00 · Denver, Phoenix, Edmonton · 14:05" (its offset is the heading
/// above it on screen).
fn row_said(standard: i32, detail: &str, time: &str) -> String {
    [utc_offset(standard).as_str(), detail, time].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

/// One line of text, cut with "…" when it is wider than `max`.
fn one_line(ui: &egui::Ui, text: &str, font: FontId, color: Color32, max: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// The time now in a zone: "14:05" or "2:05 PM".
pub fn local_time(id: &str, h24: bool) -> String {
    let Ok(tz) = jiff::tz::TimeZone::get(id) else { return String::new() };
    let t = jiff::Timestamp::now().to_zoned(tz);
    if h24 {
        format!("{:02}:{:02}", t.hour(), t.minute())
    } else {
        let h = (t.hour() + 11) % 12 + 1;
        format!("{h}:{:02} {}", t.minute(), if t.hour() < 12 { "AM" } else { "PM" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, Role};

    /// The picker in a page that scrolls and follows the keyboard, as the installer's, with a reader listening.
    struct Page {
        ctx: egui::Context,
        picker: Picker,
        zone: String,
        size: egui::Vec2,
        time: f64,
        nodes: Vec<egui::accesskit::Node>,
    }

    impl Page {
        fn new(size: egui::Vec2) -> Page {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut picker = Picker::new(Arc::new(crate::catalog::tests::sample()));
            picker.take_keyboard();
            Page { ctx, picker, zone: "America/Denver".into(), size, time: 0.0, nodes: vec![] }
        }

        /// The events, the frames until everything has scrolled, and then what has the keyboard ("" when nothing has).
        fn after(&mut self, events: Vec<egui::Event>) -> String {
            let pal = yggdrasil_ui::theme::palette(true);
            let mut events = Some(events);
            let mut at = String::new();
            for _ in 0..8 {
                self.time += 0.2;
                let events = events.take().unwrap_or_default();
                let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.size));
                let input = egui::RawInput { screen_rect, events, time: Some(self.time), ..Default::default() };
                let (picker, zone) = (&mut self.picker, &mut self.zone);
                let mut out = self.ctx.run_ui(input, |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        if let Some(picked) = picker.show(ui, &pal, zone, Options { list_height: 250.0, ..Default::default() }) {
                            *zone = picked;
                        }
                        focus::follow(ui);
                    });
                    focus::ring(ui.ctx(), &pal);
                });
                out.textures_delta.clear();
                let update = out.platform_output.accesskit_update.expect("AccessKit is on");
                let node = update.nodes.iter().find(|(id, _)| *id == update.focus);
                at = node.and_then(|(_, n)| n.label()).unwrap_or_default().to_string();
                self.nodes = update.nodes.into_iter().map(|(_, n)| n).collect();
            }
            at
        }

        fn press(&mut self, key: egui::Key) -> String {
            self.after(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }])
        }

        fn click(&mut self, pos: Pos2) -> String {
            let click =
                |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.after(vec![egui::Event::PointerMoved(pos), click(true)]);
            self.after(vec![click(false)])
        }

        /// Where the rows in the list are, and the field and buttons (`role`).
        fn places(&self, role: Role) -> Vec<(&str, Rect)> {
            let place =
                |n: &egui::accesskit::Node| n.bounds().map(|b| Rect::from_x_y_ranges(b.x0 as f32..=b.x1 as f32, b.y0 as f32..=b.y1 as f32));
            self.nodes.iter().filter(|n| n.role() == role).filter_map(|n| Some((n.label()?, place(n)?))).collect()
        }

        /// Whether all of what has the keyboard is in sight.
        fn in_sight(&self) -> Result<(), String> {
            let r = self.ctx.memory(|m| m.focused()).and_then(|id| self.ctx.read_response(id)).ok_or("nothing has the keyboard")?;
            let seen = r.interact_rect.expand(1.0).contains_rect(r.rect);
            seen.then_some(()).ok_or(format!("{:?} of {:?}", r.interact_rect, r.rect))
        }
    }

    /// The hours under the map stand apart from each other and from the chosen one, also under a map in half a small screen.
    #[test]
    fn the_hours_under_a_small_map_do_not_touch() {
        let ctx = egui::Context::default();
        let mut picker = Picker::new(Arc::new(crate::catalog::tests::sample()));
        let pal = yggdrasil_ui::theme::palette(true);
        let mut touch = vec![];
        let sizes = [205.0, 250.0, 320.0, 420.0, 560.0, 700.0];
        for (width, zoom) in sizes.into_iter().flat_map(|w| [(w, 1.0), (w, 2.5)]) {
            picker.view.zoom = zoom;
            let map = Rect::from_min_size(Pos2::new(20.0, 20.0), vec2(width, width * 0.4));
            for quarters in -44..=56 {
                let out = ctx.run_ui(Default::default(), |ui| picker.axis(ui, &pal, map, Some(quarters * 900)));
                let texts = out.shapes.iter().filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.pos.x, t.pos.x + t.galley.size().x, t.galley.text().to_string())),
                    _ => None,
                });
                let mut texts: Vec<_> = texts.collect();
                texts.sort_by(|a, b| a.0.total_cmp(&b.0));
                let near = texts.windows(2).filter(|t| t[1].0 - t[0].1 < 3.0);
                touch.extend(near.map(|t| format!("{width} x{zoom}: {} {}", t[0].2, t[1].2)));
                out.drop_without_applying_deltas();
            }
        }
        touch.dedup();
        assert!(touch.is_empty(), "{touch:?}");
    }

    /// The search field is as wide as its frame and the list below it, and its words keep away from the edge of both (the
    /// field was the text alone once, and the ring around it cut through the letters).
    #[test]
    fn the_words_in_the_search_field_keep_away_from_its_edge() {
        let pal = yggdrasil_ui::theme::palette(true);
        for (size, typed) in [(vec2(1100.0, 700.0), ""), (vec2(1100.0, 700.0), "denver"), (vec2(620.0, 520.0), "")] {
            let ctx = egui::Context::default();
            let mut picker = Picker::new(Arc::new(crate::catalog::tests::sample()));
            picker.search = typed.into();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
            let out = ctx.run_ui(input, |ui| _ = picker.show(ui, &pal, "America/Denver", Options::default()));
            let field = ctx.read_response(picker.id.with("tz-search")).expect("the field").rect;
            let words = if typed.is_empty() { "City, country, or offset (UTC-07)" } else { typed };
            let text = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == words => Some(t.visual_bounding_rect()),
                _ => None,
            });
            let framed = out.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Rect(r) if r.rect.expand(1.5).contains_rect(field)
                && field.expand(1.5).contains_rect(r.rect) && r.stroke.width > 0.0)
            });
            out.drop_without_applying_deltas();
            let text = text.expect("the words");
            assert!(framed, "{size:?}: the frame is around {field:?}");
            assert!(field.shrink2(vec2(9.0, 5.0)).contains_rect(text), "{size:?}: {text:?} in {field:?}");
        }
    }

    /// A place with nothing below its name ("Pitcairn") had the name at the top of its row, above the middle where the time stands.
    #[test]
    fn a_name_alone_stands_in_line_with_its_time() {
        let ctx = egui::Context::default();
        let pal = yggdrasil_ui::theme::palette(true);
        let mut catalog = crate::catalog::tests::sample();
        // (as Pitcairn, whose city and country have the name of the zone)
        catalog.zones.iter_mut().filter(|z| z.city == "Kathmandu").for_each(|z| z.country = "Kathmandu".into());
        let mut picker = Picker::new(Arc::new(catalog));
        let mut words = vec![];
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))), ..Default::default() };
            let out = ctx.run_ui(input, |ui| _ = picker.show(ui, &pal, "Asia/Kathmandu", Options::default()));
            words = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.clone()) } else { None }).collect();
            out.drop_without_applying_deltas();
        }
        let place = |t: &egui::epaint::TextShape| Rect::from_min_size(t.pos, t.galley.size());
        let times: Vec<Rect> =
            words.iter().filter(|t| t.galley.text().contains(':') && !t.galley.text().starts_with("UTC")).map(place).collect();
        // (the name is on the map, too)
        let names = words.iter().filter(|t| t.galley.text() == "Kathmandu").map(place);
        let mut rows =
            names.filter_map(|n| times.iter().find(|t| t.y_range().intersects(n.y_range())).map(|t| t.center().y - n.center().y));
        let below = rows.next().expect("its row in the list");
        assert!(below.abs() < 1.0, "the time is {below} below the name");
    }

    /// The picker with the keyboard alone (YGG-283): the search field has it, Enter picks the first zone found and goes to its
    /// row, the arrow keys go from row to row and pick nothing, Enter picks, and for Tab the list is one stop.
    #[test]
    fn a_zone_is_found_and_picked_with_the_keyboard() {
        use egui::Key;
        let mut p = Page::new(vec2(1100.0, 700.0));
        let said = |at: &str, zone: &str| (at.to_string(), zone.to_string());
        assert_eq!((p.after(vec![]), p.zone.clone()), said("Search time zones", "America/Denver"));
        p.after(vec![egui::Event::Text("utc+05".into())]);
        assert_eq!((p.press(Key::Enter), p.zone.clone()), said("India, Sri Lanka", "Asia/Kolkata"));
        assert_eq!((p.press(Key::ArrowDown), p.zone.clone()), said("Kathmandu", "Asia/Kolkata"));
        assert_eq!((p.press(Key::ArrowDown), p.zone.clone()), said("Kathmandu", "Asia/Kolkata"), "the last row found");
        assert_eq!((p.press(Key::Enter), p.zone.clone()), said("Kathmandu", "Asia/Kathmandu"));
        assert_eq!((p.press(Key::Home), p.zone.clone()), said("India, Sri Lanka", "Asia/Kathmandu"));
        assert_eq!((p.press(Key::Tab), p.zone.clone()), said("Zoom in", "Asia/Kathmandu"), "round to the first control");
    }

    /// The list moves for its own rows only: a click into the search field, and Tab to a zoom button, leave it as it is. (It is
    /// longer than what is seen of it, so all of it reaches over both.)
    #[test]
    fn what_is_outside_the_list_does_not_move_it() {
        let mut p = Page::new(vec2(1100.0, 420.0));
        p.zone = "Asia/Kathmandu".into();
        p.after(vec![]);
        let rows = |p: &Page| {
            let mut rows: Vec<_> = p.places(Role::ListBoxOption).iter().map(|(n, r)| (r.top() as i32, n.to_string())).collect();
            rows.sort();
            rows
        };
        let before = rows(&p);
        let search = p.places(Role::TextInput)[0].1;
        assert!(before.len() > 2 && before[0].0 < search.bottom() as i32, "{before:?} {search:?}");
        p.ctx.memory_mut(|m| m.focused().into_iter().for_each(|id| m.surrender_focus(id)));
        assert_eq!(p.after(vec![]), "", "the keyboard is nowhere");
        assert_eq!(p.click(search.center()), "Search time zones");
        assert_eq!(rows(&p), before, "a click into the search field");
        p.press(egui::Key::Tab);
        assert_eq!(p.press(egui::Key::Tab), "Zoom in");
        assert_eq!(rows(&p), before, "Tab to a button of the map");
    }

    /// In a small window, where the page scrolls too and the list below the map is out of sight as the page opens: the first Tab
    /// from the search field goes to the zone chosen, in sight, and so does every key after it.
    #[test]
    fn a_row_the_keyboard_goes_to_is_in_sight_in_every_window() {
        use egui::Key;
        for (w, h) in [(1920.0, 1080.0), (1100.0, 420.0), (800.0, 600.0), (620.0, 520.0), (620.0, 330.0), (413.0, 250.0), (400.0, 120.0)] {
            for zone in ["America/Phoenix", "America/Chicago", "Asia/Kathmandu"] {
                let mut p = Page::new(vec2(w, h));
                p.zone = zone.into();
                assert_eq!(p.after(vec![]), "Search time zones");
                for key in [Key::Tab, Key::ArrowUp, Key::End, Key::ArrowUp, Key::Home, Key::PageDown, Key::Tab, Key::Tab] {
                    let at = p.press(key);
                    assert_eq!(p.in_sight(), Ok(()), "{w}x{h}, {zone}, {key:?}: {at}");
                }
            }
        }
    }

    /// The keyboard keeps a place: Zoom out switches itself off at the whole world and hands it to Zoom in, and a window made
    /// narrower (the list goes below the map) leaves it where it is.
    #[test]
    fn the_keyboard_is_not_lost_with_a_zoom_button_or_a_narrower_window() {
        use egui::Key;
        let mut p = Page::new(vec2(1100.0, 700.0));
        p.after(vec![]);
        p.press(Key::Tab);
        assert_eq!(p.press(Key::Tab), "Zoom in");
        assert_eq!((p.press(Key::Enter), p.picker.view.zoom), ("Zoom in".into(), 2.0));
        assert_eq!(p.press(Key::Tab), "Zoom out");
        assert_eq!((p.press(Key::Enter), p.picker.view.zoom), ("Zoom in".into(), 1.0));
        for at in ["Zoom in", "Search time zones", "Mountain Time (US & Canada)"] {
            for w in [700.0, 1100.0] {
                p.size.x = w;
                assert_eq!(p.after(vec![]), at, "in a window {w} wide");
            }
            p.press(Key::Tab);
        }
    }

    /// The picker to screen readers (YGG-269): the search field, the zoom buttons and the list "Time zones" by name, each row
    /// an item named after its zone, its offset, cities and time the description, the chosen one selected; the map is not in
    /// the tree (nothing a reader could do with it) and nothing is left without a name.
    #[test]
    fn the_list_search_and_zoom_are_named_and_the_map_is_left_out() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let pal = yggdrasil_ui::theme::palette(true);
        let mut picker = Picker::new(Arc::new(crate::catalog::tests::sample()));
        let mut nodes = vec![];
        // the list scrolls to the chosen zone in the first frame and shows it in the next
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                picker.show(ui, &pal, "America/Denver", Options::default());
            });
            out.textures_delta.clear();
            nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
        }
        let by = |role: Role| nodes.iter().filter(move |(_, n)| n.role() == role).map(|(_, n)| n);
        assert_eq!(by(Role::TextInput).map(|n| n.label()).collect::<Vec<_>>(), [Some("Search time zones")]);
        let mut zoom: Vec<_> = by(Role::Button).map(|n| (n.label(), n.is_disabled())).collect();
        zoom.sort();
        assert_eq!(zoom, [(Some("Zoom in"), false), (Some("Zoom out"), true)], "not zoomed in: nothing to zoom out of");
        assert_eq!(by(Role::ListBox).map(|n| n.label()).collect::<Vec<_>>(), [Some("Time zones")]);
        let chosen: Vec<_> = by(Role::ListBoxOption).filter(|n| n.is_selected() == Some(true)).collect();
        assert_eq!(chosen.len(), 1, "one zone chosen");
        assert_eq!(chosen[0].label(), Some("Mountain Time (US & Canada)"));
        let about = chosen[0].description().unwrap_or_default();
        assert!(about.starts_with("UTC-07:00 · Denver, Edmonton, Boise · "), "{about}");
        assert!(by(Role::ListBoxOption).count() > 1, "the other zones, not selected");
        for (_, n) in &nodes {
            assert_ne!(n.role(), Role::Unknown, "the map (or anything else) as a node of no kind: {n:?}");
            let named = n.label().is_some_and(|l| !l.is_empty());
            assert!(named || !n.supports_action(Action::Click) || n.role() == Role::ScrollBar, "a {:?} without a name", n.role());
        }
        assert_eq!(row_said(-7 * 3600, "", "14:05"), "UTC-07:00 · 14:05", "a zone of one city: nothing more to say of it");
    }

    /// The list opens at the top of a row or a heading, with the chosen zone in sight; where that would cut the zone off, the zone
    /// comes first.
    #[test]
    fn the_list_opens_at_a_whole_row() {
        let rows = || (0..40).map(|n| (n as f32 * 56.0, 56.0));
        assert_eq!(from_a_whole_row(rows(), (20.0 * 56.0, 56.0), 300.0), 17.0 * 56.0);
        assert_eq!(from_a_whole_row(rows(), (56.0, 56.0), 300.0), 0.0, "near the top there is nothing to scroll");
        let tall = from_a_whole_row(rows(), (20.0 * 56.0, 56.0), 60.0);
        assert!(tall <= 20.0 * 56.0 && tall + 60.0 >= 21.0 * 56.0, "a view hardly higher than a row has all of it: {tall}");
    }

    /// In a window so low that the list is under its edge (the text at 250 %, say) the list is at the chosen zone too.
    #[test]
    fn a_list_below_the_edge_is_at_the_chosen_zone() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let pal = yggdrasil_ui::theme::palette(true);
        let mut picker = Picker::new(Arc::new(crate::catalog::tests::sample()));
        for zone in ["America/Denver", "Asia/Kolkata"] {
            let (mut end, mut nodes) = (0.0, vec![]);
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(540.0, 200.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        picker.show(ui, &pal, zone, Options { list_height: 160.0, ..Options::default() });
                        end = ui.min_rect().bottom();
                    });
                });
                out.textures_delta.clear();
                nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
            }
            let row = nodes.iter().find(|(_, n)| n.is_selected() == Some(true)).and_then(|(_, n)| n.bounds());
            let row = row.unwrap_or_else(|| panic!("{zone} is not in the part of the list that shows"));
            assert!(row.y0 > (end - 120.0).into() && row.y1 < end.into(), "{zone}: {row:?}, and the list ends at {end}");
        }
    }
}
