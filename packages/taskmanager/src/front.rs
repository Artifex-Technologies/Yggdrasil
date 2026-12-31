//! The front page of the Task Manager (YGG-793): a tile for each part of the computer over the programs, with its last minute behind
//! the number, and beside them what the chosen program is and does, or what this computer has.

use super::*;
use egui::containers::scroll_area::{DragScroll, ScrollBarVisibility, ScrollSource};

/// The colours of the computer's parts, the same on the tiles, behind the busy cells of the tables and on Performance.
#[derive(Clone, Copy)]
pub struct Tones {
    pub cpu: Color32,
    pub mem: Color32,
    pub disk: Color32,
    pub net: Color32,
    pub gpu: Color32,
}

pub fn tones(pal: &Palette) -> Tones {
    Tones {
        cpu: pal.accent,
        mem: Color32::from_rgb(78, 142, 222),
        disk: Color32::from_rgb(64, 160, 116),
        net: Color32::from_rgb(204, 134, 58),
        gpu: Color32::from_rgb(204, 88, 132),
    }
}

/// What the graphics chips are called: "GPU" for the only one; beside a card the processor's own graphics are "iGPU"; two or more cards
/// are "GPU 0", "GPU 1" and so on.
pub fn gpu_names(devices: &[gpu::Device]) -> Vec<String> {
    let card = devices.iter().any(|d| d.integrated != Some(true));
    let kind = |d: &gpu::Device| if card && d.integrated == Some(true) { "iGPU" } else { "GPU" };
    let of = |name: &str| devices.iter().filter(|d| kind(d) == name).count();
    let numbered = |(i, d): (usize, &gpu::Device)| match kind(d) {
        name if of(name) == 1 => name.to_string(),
        name => format!("{name} {}", devices[..i].iter().filter(|d| kind(d) == name).count()),
    };
    devices.iter().enumerate().map(numbered).collect()
}

/// One part of the computer, as its tile shows it.
struct Tile {
    to: PerfItem,
    name: String,
    /// The number, with its unit after the last space.
    value: String,
    line: String,
    color: Color32,
    past: VecDeque<f32>,
    most: f32,
}

/// Several histories as one, the newest last in each.
fn added<'a>(all: impl Iterator<Item = &'a VecDeque<f32>>) -> VecDeque<f32> {
    let mut sum: VecDeque<f32> = VecDeque::new();
    for q in all {
        while sum.len() < q.len() {
            sum.push_front(0.0);
        }
        let skip = sum.len() - q.len();
        sum.iter_mut().skip(skip).zip(q).for_each(|(s, v)| *s += v);
    }
    sum
}

/// The one that is busiest, for the page that a tile opens.
fn busiest<T>(of: &[T], how: impl Fn(&T) -> f64) -> usize {
    of.iter().enumerate().max_by(|a, b| how(a.1).total_cmp(&how(b.1)).then(b.0.cmp(&a.0))).map_or(0, |(i, _)| i)
}

/// "171.2 in, 12.8 out", with the units where they differ.
fn in_and_out(recv: f64, send: f64) -> String {
    let (r, s) = (bits(recv), bits(send));
    match (r.split_once(' '), s.split_once(' ')) {
        (Some((r, a)), Some((s, b))) if a == b => format!("{r} in, {s} out"),
        _ => format!("{r} in, {s} out"),
    }
}

/// The processor's "4.12 GHz  51 °C", as far as they are known.
pub fn speed_and_heat(data: &Data) -> String {
    let ghz = data.sys.speed.map(|s| format!("{:.2} GHz", s as f32 / 1000.0));
    [ghz, data.cpu_temp.map(degrees)].into_iter().flatten().collect::<Vec<_>>().join("  ")
}

fn tiles(data: &Data, t: &Tones) -> Vec<Tile> {
    let (h, sys) = (&data.hist, &data.sys);
    let mut all = vec![
        Tile {
            to: PerfItem::Cpu,
            name: "CPU".into(),
            value: format!("{:.0} %", sys.cpu),
            line: speed_and_heat(data),
            color: t.cpu,
            past: h.cpu.clone(),
            most: 100.0,
        },
        Tile {
            to: PerfItem::Mem,
            name: "Memory".into(),
            value: format!("{:.0} %", sys.mem.used() as f64 / sys.mem.total.max(1) as f64 * 100.0),
            line: format!("{} of {}", gib(sys.mem.used()), gib(sys.mem.total)),
            color: t.mem,
            past: h.mem.clone(),
            most: 100.0,
        },
    ];
    if !sys.disks.is_empty() {
        let (read, write) = sys.disks.iter().fold((0.0, 0.0), |(r, w), d| (r + d.read_rate, w + d.write_rate));
        let past = added(sys.disks.iter().filter_map(|d| h.disks.get(&d.name)).flat_map(|d| [&d.1, &d.2]));
        all.push(Tile {
            to: PerfItem::Disk(busiest(&sys.disks, |d| d.active as f64)),
            name: "Disk".into(),
            value: rate(read + write),
            line: format!("{:.0} % busy", sys.disks.iter().map(|d| d.active).fold(0.0, f32::max)),
            color: t.disk,
            most: rate_scale(peak(&past)),
            past,
        });
    }
    if !sys.adapters.is_empty() {
        // (what goes through a VPN or a bridge goes through a card as well: only the cards count, where there are any)
        let cards = sys.adapters.iter().any(|a| a.card);
        let counted = |a: &sys::Adapter| a.card || !cards;
        let (recv, send) = sys.adapters.iter().filter(|a| counted(a)).fold((0.0, 0.0), |(r, s), a| (r + a.recv_rate, s + a.send_rate));
        let past = added(sys.adapters.iter().filter(|a| counted(a)).filter_map(|a| h.nets.get(&a.name)).flat_map(|n| [&n.0, &n.1]));
        all.push(Tile {
            to: PerfItem::Net(busiest(&sys.adapters, |a| if counted(a) { a.recv_rate + a.send_rate } else { -1.0 })),
            name: "Network".into(),
            value: bits(recv + send),
            line: in_and_out(recv, send),
            color: t.net,
            most: rate_scale(peak(&past)),
            past,
        });
    }
    for (i, (g, name)) in data.gpu.devices.iter().zip(gpu_names(&data.gpu.devices)).enumerate() {
        let more = [g.temp.map(|t| format!("{t:.0} °C")), g.power.map(|w| format!("{w:.0} W"))];
        all.push(Tile {
            to: PerfItem::Gpu(i),
            name,
            // (a card that does not say how busy it is says so, not 0)
            value: g.util.map_or("\u{2014}".into(), |u| format!("{u:.0} %")),
            line: more.into_iter().flatten().collect::<Vec<_>>().join("  "),
            color: t.gpu,
            past: h.gpus.get(&g.key).map(|q| q.util.clone()).unwrap_or_default(),
            most: 100.0,
        });
    }
    all
}

/// A minute as a line over a ground that fades out downwards, from the left to the right edge of `rect`.
fn minute(p: &egui::Painter, rect: Rect, past: &VecDeque<f32>, most: f32, color: Color32) {
    if past.len() < 2 || most <= 0.0 {
        return;
    }
    let step = rect.width() / (HISTORY - 1) as f32;
    let from = HISTORY.saturating_sub(past.len());
    let high = |v: f32| (v / most).clamp(0.0, 1.0) * rect.height();
    let line: Vec<egui::Pos2> =
        past.iter().enumerate().map(|(i, v)| pos2(rect.left() + (from + i) as f32 * step, rect.bottom() - high(*v))).collect();
    let mut ground = egui::Mesh::default();
    for (i, at) in line.iter().enumerate() {
        ground.colored_vertex(*at, color.gamma_multiply(0.30));
        ground.colored_vertex(pos2(at.x, rect.bottom()), color.gamma_multiply(0.02));
        if i > 0 {
            let b = (i as u32 - 1) * 2;
            ground.add_triangle(b, b + 1, b + 2);
            ground.add_triangle(b + 1, b + 2, b + 3);
        }
    }
    p.add(ground);
    p.add(egui::Shape::line(line, Stroke::new(1.5, color.gamma_multiply(0.85))));
}

/// How high the tiles are, and how wide at least.
const TILE: f32 = 102.0;
const TILE_LEAST: f32 = 150.0;
const GAP: f32 = 8.0;

/// How long the ends of such a row take to fade out.
pub const FADE: f32 = 28.0;

/// A row that is wider than its place: the wheel, two fingers, a drag and the keyboard move it sideways, and it fades out where there
/// is more of it.
pub fn sideways(ui: &mut egui::Ui, name: &str, ground: Color32, wide: f32, row: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.style_mut().always_scroll_the_only_direction = true;
        let how = ScrollSource { scroll_bar: false, drag: DragScroll::Always, mouse_wheel: true };
        let area = egui::ScrollArea::horizontal().id_salt(name).auto_shrink([false, true]).scroll_source(how);
        let hidden = ScrollBarVisibility::AlwaysHidden;
        let out = area.scroll_bar_visibility(hidden).show(ui, |ui| {
            ui.set_width(wide);
            row(ui);
            focus::beside(ui, FADE);
        });
        let (seen, at) = (out.inner_rect, out.state.clamped_offset().x);
        let fade = |edge: f32, inner: f32| {
            let mut m = egui::Mesh::default();
            for (x, c) in [(edge, ground), (inner, Color32::TRANSPARENT)] {
                m.colored_vertex(pos2(x, seen.top()), c);
                m.colored_vertex(pos2(x, seen.bottom()), c);
            }
            m.add_triangle(0, 1, 2);
            m.add_triangle(1, 2, 3);
            ui.painter().add(m);
        };
        if at > 1.0 {
            fade(seen.left(), seen.left() + FADE);
        }
        if at + seen.width() < wide - 1.0 {
            fade(seen.right(), seen.right() - FADE);
        }
    });
}

/// How wide each of `n` tiles is in `room`. Where they do not all fit, the last one in sight is cut off: there is more to the right.
fn tile_width(room: f32, n: usize) -> f32 {
    let each = (room + GAP) / n as f32 - GAP;
    if each >= TILE_LEAST {
        return each;
    }
    let whole = ((room + GAP) / (TILE_LEAST + GAP) - 0.4).floor().max(1.0);
    (room + GAP) / (whole + 0.4) - GAP
}

/// The tiles in a row; the page of the one that was clicked, and whether with the keyboard.
pub fn overview(ui: &mut egui::Ui, pal: &Palette, data: &Data) -> Option<(PerfItem, bool)> {
    let all = tiles(data, &tones(pal));
    let room = ui.available_width();
    let wide = tile_width(room, all.len());
    let row = (wide + GAP) * all.len() as f32 - GAP;
    let mut to = None;
    if row <= room + 0.5 {
        return row_of(ui, pal, &all, wide);
    }
    sideways(ui, "tiles", pal.bg, row, |ui| to = row_of(ui, pal, &all, wide));
    to
}

fn row_of(ui: &mut egui::Ui, pal: &Palette, all: &[Tile], wide: f32) -> Option<(PerfItem, bool)> {
    let (row, _) = ui.allocate_exact_size(vec2((wide + GAP) * all.len() as f32 - GAP, TILE), Sense::hover());
    let mut to = None;
    for (i, t) in all.iter().enumerate() {
        let rect = Rect::from_min_size(pos2(row.left() + (wide + GAP) * i as f32, row.top()), vec2(wide, TILE));
        let id = ui.scope_id().with(("tile", &t.name));
        let resp = ui.interact(rect, id, Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &t.name));
        ui.ctx().accesskit_node_builder(resp.id, |node| node.set_description(format!("{}, {}", t.value, t.line)));
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, CornerRadius::same(10), if resp.hovered() { pal.hover } else { pal.field });
        minute(&p, Rect::from_min_max(pos2(rect.left() + 1.0, rect.top() + 76.0), rect.max - vec2(1.0, 1.0)), &t.past, t.most, t.color);
        p.rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, pal.border), StrokeKind::Inside);
        let left = rect.left() + 12.0;
        p.circle_filled(pos2(left + 4.0, rect.top() + 17.0), 4.0, t.color);
        p.text(pos2(left + 14.0, rect.top() + 17.0), Align2::LEFT_CENTER, &t.name, FontId::proportional(13.0), pal.dim);
        let (number, unit) = t.value.rsplit_once(' ').unwrap_or((&t.value, ""));
        let big = p.layout_no_wrap(number.to_string(), FontId::proportional(24.0), pal.text);
        let end = left + big.size().x;
        p.galley(pos2(left, rect.top() + 42.0 - big.size().y / 2.0), big, pal.text);
        p.text(pos2(end + 4.0, rect.top() + 45.0), Align2::LEFT_CENTER, unit, FontId::proportional(13.0), pal.dim);
        p.text(pos2(left, rect.top() + 66.0), Align2::LEFT_CENTER, &t.line, FontId::proportional(11.5), pal.dim);
        if resp.on_hover_text("Open its page").clicked() {
            to = Some((t.to, ui.memory(|m| m.has_focus(id))));
        }
    }
    to
}

/// The part of `x` (0-1) in a busy cell's ground: its part's colour, faint for a little and strong for a lot.
pub fn heat(color: Color32, x: f32) -> Color32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.005 {
        Color32::TRANSPARENT
    } else {
        color.gamma_multiply(0.08 + 0.37 * x)
    }
}

/// A line of the pane: a part's colour at the edge, what it is, its name and what there is to know.
fn part(ui: &mut egui::Ui, pal: &Palette, color: Color32, what: &str, name: &str, line: &str) {
    let shown = ui.horizontal_top(|ui| {
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(what).size(11.5).color(pal.dim));
            ui.add(egui::Label::new(RichText::new(name).size(13.5).color(pal.text)).wrap());
            if !line.is_empty() {
                ui.add(egui::Label::new(RichText::new(line).size(12.0).color(pal.dim)).wrap());
            }
        });
    });
    let r = shown.response.rect;
    ui.painter().rect_filled(Rect::from_min_size(r.min + vec2(0.0, 2.0), vec2(3.0, r.height() - 4.0)), CornerRadius::same(2), color);
    ui.add_space(12.0);
}

/// What the chosen program uses of one part, with a bar.
fn share(ui: &mut egui::Ui, pal: &Palette, color: Color32, what: &str, value: &str, x: f32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(what).size(12.5).color(pal.dim));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(value).size(13.0)));
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::same(2), pal.hover);
    let full = Rect::from_min_size(r.min, vec2(r.width() * x.clamp(0.0, 1.0), r.height()));
    ui.painter().rect_filled(full, CornerRadius::same(2), color);
    ui.add_space(4.0);
}

/// "8 cores, 16 threads, 3.60 GHz".
fn cores(c: &sys::CpuInfo) -> String {
    let base = c.base_mhz.map(|m| format!(", {:.2} GHz", m as f32 / 1000.0)).unwrap_or_default();
    format!("{} cores, {} threads{base}", c.cores, c.logical)
}

/// From this width on there is room for the pane beside the programs.
const WITH_PANE: f32 = 900.0;

impl App {
    /// The front page: the tiles, the programs and the pane.
    pub fn front(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        if let Some((to, by_key)) = overview(ui, pal, data) {
            (self.perf, self.to_entry) = (to, by_key);
            self.open(Tab::Performance);
        }
        ui.add_space(6.0);
        let all = ui.available_rect_before_wrap();
        let side = Rect::from_min_max(pos2(all.right() - 262.0, all.top()), all.max);
        if all.width() < WITH_PANE {
            return self.over(ui, pal, data, (all, side), acts);
        }
        let list = Rect::from_min_max(all.min, pos2(side.left() - 10.0, all.bottom()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| self.processes(ui, pal, data, acts));
        ui.scope_builder(egui::UiBuilder::new().max_rect(side), |ui| {
            egui::Frame::new().fill(pal.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                self.pane(ui, pal, data, acts);
            });
        });
    }

    /// In a narrow window the programs have the whole width, and the pane slides over them when one is clicked.
    fn over(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, (all, side): (Rect, Rect), acts: &mut Vec<Act>) {
        let ctx = ui.ctx().clone();
        let asked = self.props.is_some() || self.confirm.is_some() || self.run.is_some() || egui::Popup::is_any_open(&ctx);
        let line = self.sel_pid.map(|pid| (pid, self.sel_child));
        if self.pane_over() && !asked && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.pane_open = false;
            line.inspect(|line| table::take(&ctx, "Processes", line));
        }
        let was = self.pane_over();
        let least = if data.gpu.per_process { 540.0 } else { 470.0 };
        ui.scope_builder(egui::UiBuilder::new().max_rect(all), |ui| {
            if all.width() >= least {
                return self.processes(ui, pal, data, acts);
            }
            egui::ScrollArea::horizontal().id_salt("programs").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(least);
                self.processes(ui, pal, data, acts);
                focus::show(ui);
            });
        });
        // (what a scroll area needs at least, and its frame: lower down it would lie over the foot)
        if all.height() < 100.0 {
            self.pane_open = false;
            return;
        }
        // a click in the list has just opened it. The second one of a double click is the list's as well, not for "End task", which
        // may have come under the pointer meanwhile
        let (now, wait) = (ctx.input(|i| i.time), ctx.options(|o| o.input_options.max_double_click_delay));
        if !was && self.pane_over() {
            self.pane_at = now;
        }
        let left = self.pane_at + wait - now;
        if left > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(left));
        }
        let x = ctx.animate_bool(egui::Id::unique("pane-over"), self.pane_over());
        if x <= 0.0 || self.sel_pid.is_none() {
            return;
        }
        let side = side.translate(vec2((1.0 - x) * (side.width() + 12.0), 0.0));
        // a layer of its own: neither a click nor the wheel gets through to the list
        let layer = egui::Area::new(egui::Id::unique("pane-layer")).order(egui::Order::Middle).interactable(left <= 0.0);
        layer.fixed_pos(side.min).constrain(false).show(&ctx, |ui| {
            ui.set_clip_rect(all.expand2(vec2(12.0, 0.0)));
            let shadow = egui::Shadow { offset: [-4, 0], blur: 18, spread: 0, color: Color32::from_black_alpha(90) };
            let frame = egui::Frame::new().fill(pal.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14));
            frame.stroke(Stroke::new(1.0, pal.border)).shadow(shadow).show(ui, |ui| {
                // (the line around it is part of its size)
                ui.set_min_size(side.size() - vec2(30.0, 30.0));
                ui.set_max_size(side.size() - vec2(30.0, 30.0));
                self.pane(ui, pal, data, acts);
            });
        });
    }

    /// Whether the pane is over the programs, where there is no room for it beside them.
    fn pane_over(&self) -> bool {
        self.pane_open && self.sel_pid.is_some() && self.sel_shown
    }

    /// The pane beside the programs.
    pub fn pane(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        egui::ScrollArea::vertical().id_salt("pane").auto_shrink([false, false]).show(ui, |ui| {
            self.about(ui, pal, data, acts);
            focus::show(ui);
        });
    }

    fn about(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        ui.spacing_mut().item_spacing.y = 4.0;
        let by_pid = |pid: u32| data.procs.iter().find(|p| p.pid == pid);
        let group = self.sel_pid.filter(|_| !self.sel_child).and_then(|pid| data.groups.iter().find(|g| g.root == pid));
        match (group, self.sel_pid.and_then(by_pid)) {
            (Some(g), Some(p)) => self.program(ui, pal, data, (g.clone(), p), acts),
            (None, Some(p)) => {
                let alone = Group {
                    name: p.name.clone(),
                    root: p.pid,
                    pids: vec![p.pid],
                    cpu: p.cpu,
                    mem: p.mem,
                    disk: p.disk,
                    net: p.net,
                    threads: p.threads,
                    suspended: matches!(p.state, 'T' | 't'),
                    gpu: gpu_util(p),
                    gpu_mem: p.gpu.as_ref().and_then(|g| g.dedicated),
                    ..Default::default()
                };
                self.program(ui, pal, data, (alone, p), acts)
            }
            _ => self.computer(ui, pal, data),
        }
    }

    fn computer(&self, ui: &mut egui::Ui, pal: &Palette, data: &Data) {
        let t = tones(pal);
        ui.label(RichText::new("This computer").size(17.0).strong());
        ui.add_space(10.0);
        part(ui, pal, t.cpu, "Processor", &self.cpu_info.model, &cores(&self.cpu_info));
        let m = &data.sys.mem;
        let swap = if m.swap_total > 0 { format!(", {} swap", gib(m.swap_total)) } else { String::new() };
        part(ui, pal, t.mem, "Memory", &gib(m.total), &format!("{} free{swap}", gib(m.available)));
        for (g, name) in data.gpu.devices.iter().zip(gpu_names(&data.gpu.devices)) {
            let what = match g.integrated {
                Some(true) => "Integrated graphics",
                Some(false) => "Graphics card",
                None => "Graphics",
            };
            // (its number, where there is more than one)
            let what = name.split_once(' ').map_or(what.to_string(), |(_, n)| format!("{what} {n}"));
            let own = g.dedicated_total.filter(|_| g.integrated != Some(true)).map(|m| format!("{} of its own memory", gib(m)));
            part(ui, pal, t.gpu, &what, &g.name, &own.unwrap_or_default());
        }
        for d in &data.sys.disks {
            let name = if d.model.is_empty() { &d.name } else { &d.model };
            part(ui, pal, t.disk, "Storage", name, &format!("{}, {}", human_size(d.size), d.kind));
            if data.health.get(&d.name).is_some_and(|h| !h.wrong.is_empty()) {
                ui.add(egui::Label::new(RichText::new("This disk reports a problem: see Performance.").size(12.0).color(pal.red)).wrap());
                ui.add_space(12.0);
            }
        }
        for a in &data.sys.adapters {
            let speed = a.speed.map(|s| if s >= 1000 { format!("{} Gbps", s as f32 / 1000.0) } else { format!("{s} Mbps") });
            part(ui, pal, t.net, &a.kind, &a.name, &speed.unwrap_or_default());
        }
    }

    fn program(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, (g, first): (Group, &Proc), acts: &mut Vec<Act>) {
        let t = tones(pal);
        // (over the list it can be closed)
        let over = ui.layer_id().order == egui::Order::Middle;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
            let info = self.apps.find_for(&g.class, &first.exe);
            let names: Vec<&str> = info.map(|i| i.icon.as_str()).into_iter().chain(["application-x-executable"]).collect();
            sysicon::paint_app(ui.painter(), r, &names);
            let buttons = if over { 2.0 } else { 1.0 };
            let room = ui.available_width() - buttons * (24.0 + ui.spacing().item_spacing.x);
            ui.vertical(|ui| {
                ui.set_width(room);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(egui::Label::new(RichText::new(&g.name).size(16.0).strong()).truncate());
                let many = if g.pids.len() > 1 { format!("{} processes, first ", g.pids.len()) } else { String::new() };
                ui.add(egui::Label::new(RichText::new(format!("{many}PID {}", g.root)).size(12.0).color(pal.dim)).truncate());
            });
            if widgets::icon_button(ui, pal, widgets::Glyph::Info, "Properties", "Properties").clicked() {
                self.props = Some(g.root);
            }
            if over {
                let close = widgets::icon_button(ui, pal, widgets::Glyph::Close, "Close the pane", "Close (Escape)");
                if close.clicked() {
                    self.pane_open = false;
                    if close.has_focus() {
                        table::take(ui.ctx(), "Processes", (g.root, self.sel_child));
                    }
                }
            }
        });
        ui.add_space(10.0);
        let of = |a: u64, b: u64| (a as f64 / b.max(1) as f64) as f32;
        share(ui, pal, t.cpu, "CPU", &format!("{:.1}%", g.cpu), g.cpu / 100.0);
        share(ui, pal, t.mem, "Memory", &mb(g.mem), of(g.mem, data.sys.mem.total));
        // (rates have no most: a bar that is full at 100 MB/s and at a gigabit)
        share(ui, pal, t.disk, "Disk", &rate(g.disk), (g.disk / 100e6) as f32);
        if let Some(n) = g.net {
            share(ui, pal, t.net, "Network", &net_text(Some(n)), (n * 8.0 / 1e9) as f32);
        }
        if let Some(u) = g.gpu {
            share(ui, pal, t.gpu, "GPU", &gpu_pct(Some(u)), u / 100.0);
        }
        if let Some(m) = g.gpu_mem {
            let all: u64 = data.gpu.devices.iter().filter_map(|d| d.dedicated_total).sum();
            share(ui, pal, t.gpu, "GPU memory", &mb(m), of(m, all));
        }
        ui.add_space(8.0);
        // (their ids do not depend on how many parts stand above: a program that takes up the graphics card would take the keyboard
        // from them)
        ui.scope_builder(egui::UiBuilder::new().scope_id(egui::Id::unique("pane-actions")), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let half = vec2((ui.available_width() - 8.0) / 2.0, 30.0);
            let button = |ui: &mut egui::Ui, label: &str, color: Color32| {
                let words = egui::Button::new(RichText::new(label).color(color));
                ui.add_sized(half, words.fill(pal.hover).corner_radius(CornerRadius::same(8)))
            };
            ui.horizontal(|ui| {
                let end = button(ui, "End task", pal.red);
                if end.clicked() {
                    acts.push(end_task(&g));
                    // the button goes with the program: the keyboard is in the table then
                    if end.has_focus() {
                        table::take(ui.ctx(), "Processes", (g.root, self.sel_child));
                    }
                }
                let (label, sig, what) = match g.suspended {
                    true => ("Resume", libc::SIGCONT, "Resume"),
                    false => ("Suspend", libc::SIGSTOP, "Suspend"),
                };
                if button(ui, label, pal.text).clicked() {
                    acts.push(Act::Signal { pids: g.pids.clone(), sig, what: format!("{what} {}", g.name) });
                }
            });
        });
        ui.add_space(12.0);
        let facts = [
            ("Account", first.user.clone()),
            ("Running for", duration(data.sys.uptime - first.started)),
            ("Threads", g.threads.to_string()),
            ("Program", first.exe.clone()),
        ];
        // two beside each other, as the buttons above them
        let half = (ui.available_width() - 8.0) / 2.0;
        for pair in facts.chunks(2) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (k, v) in pair {
                    ui.vertical(|ui| {
                        ui.set_width(half);
                        if v.is_empty() {
                            return;
                        }
                        ui.label(RichText::new(*k).size(11.5).color(pal.dim));
                        // (a long path takes a second line, and is whole under the pointer and in Properties)
                        let mut words = egui::text::LayoutJob::simple(v.clone(), FontId::proportional(12.5), pal.text, half);
                        words.wrap.max_rows = 2;
                        words.wrap.break_anywhere = true;
                        let words = ui.painter().layout_job(words);
                        let cut = words.elided;
                        let shown = ui.label(words);
                        if cut {
                            shown.on_hover_text(v).accessible_name(v);
                        }
                    });
                }
            });
            ui.add_space(4.0);
        }
    }

    /// The line at the window's foot: what can be done, how much runs, and how often it is read.
    pub fn foot(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        let pane = ui.available_width() >= WITH_PANE || self.pane_over();
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            let button = |label: &str| egui::Button::new(label.to_string()).fill(pal.field).corner_radius(CornerRadius::same(6));
            if ui.add(button("Run new task")).clicked() {
                self.run = Some(RunDialog { cmd: String::new(), admin: false, error: String::new(), focus: true });
            }
            // (beside the programs the pane has it; and not for a program that the search hides)
            let here = self.tab == Tab::Details || self.tab == Tab::Processes && !pane;
            if here && ui.add_enabled(self.sel_pid.is_some() && self.sel_shown, button("End task")).clicked() {
                let whole = self.tab == Tab::Processes && !self.sel_child;
                let group = self.sel_pid.filter(|_| whole).and_then(|pid| data.groups.iter().find(|g| g.root == pid));
                if let Some(g) = group {
                    acts.push(end_task(g));
                } else if let Some(p) = self.sel_pid.and_then(|pid| data.procs.iter().find(|p| p.pid == pid)) {
                    acts.push(Act::Signal { pids: vec![p.pid], sig: libc::SIGTERM, what: format!("End {}", p.name) });
                }
            }
            if self.tab == Tab::Connections && ui.add_enabled(self.sel_shown, button("Go to details")).clicked() {
                let link = data.links.iter().flatten().find(|l| Some(l.id()) == self.sel_link);
                if let Some(pid) = link.and_then(|l| l.pid) {
                    self.show_in_details(ui.ctx(), pid);
                }
            }
            if self.tab == Tab::Details {
                ui.add_space(4.0);
                let tree = widgets::switch(ui, pal, &mut self.tree).accessible_name("Tree");
                tree.on_hover_text("Each process under the one that started it");
                ui.label("Tree");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let before = self.speed;
                let speeds = egui::ComboBox::from_id_salt("speed").selected_text(self.speed.label()).truncate();
                let speeds = speeds.show_ui(ui, |ui| {
                    for s in [Speed::High, Speed::Normal, Speed::Low, Speed::Paused] {
                        ui.selectable_value(&mut self.speed, s, s.label());
                    }
                });
                speeds.response.accessible_name("Update speed");
                if self.speed != before {
                    self.shared.interval_ms.store(self.speed.ms(), Ordering::Relaxed);
                    self.refresh();
                }
                let n = data.procs.iter().filter(|p| !p.kernel).count();
                let threads = if data.threads == 1 { "thread" } else { "threads" };
                let all = format!(
                    "{n} {}   {} {threads}   up {}",
                    if n == 1 { "process" } else { "processes" },
                    data.threads,
                    duration(data.sys.uptime)
                );
                ui.add(egui::Label::new(RichText::new(all).size(12.0).color(pal.dim)).truncate());
            });
        });
    }
}

/// An app ended: its other processes first, so a parent cannot start them again.
fn end_task(g: &Group) -> Act {
    let mut pids = g.pids.clone();
    pids.reverse();
    Act::Signal { pids, sig: libc::SIGTERM, what: format!("End {}", g.name) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphics_chips_are_told_apart() {
        let d = |integrated| gpu::Device { integrated, ..Default::default() };
        let names = |of: &[Option<bool>]| gpu_names(&of.iter().map(|i| d(*i)).collect::<Vec<_>>());
        assert_eq!(names(&[Some(false)]), ["GPU"], "the only one, card or not");
        assert_eq!(names(&[Some(true)]), ["GPU"]);
        assert_eq!(names(&[Some(false), Some(true)]), ["GPU", "iGPU"]);
        assert_eq!(names(&[Some(true), Some(false), Some(false)]), ["iGPU", "GPU 0", "GPU 1"]);
        assert_eq!(names(&[Some(false), Some(false)]), ["GPU 0", "GPU 1"]);
        assert_eq!(names(&[Some(false), None]), ["GPU 0", "GPU 1"], "one that does not say what it is");
        assert_eq!(names(&[None, Some(true)]), ["GPU", "iGPU"]);
        assert!(names(&[]).is_empty());
    }

    #[test]
    fn histories_add_up_from_their_newest() {
        let q = |v: &[f32]| v.iter().copied().collect::<VecDeque<f32>>();
        assert_eq!(added([&q(&[1.0, 2.0, 3.0]), &q(&[10.0])].into_iter()), q(&[1.0, 2.0, 13.0]));
        assert_eq!(added([&q(&[10.0]), &q(&[1.0, 2.0])].into_iter()), q(&[1.0, 12.0]));
    }

    #[test]
    fn a_busy_cell_is_stronger() {
        let c = Color32::from_rgb(200, 100, 50);
        assert_eq!(heat(c, 0.0), Color32::TRANSPARENT);
        assert!(heat(c, 1.0).a() > heat(c, 0.2).a());
        assert_eq!(heat(c, 2.0), heat(c, 1.0));
    }
}
