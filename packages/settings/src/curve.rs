//! A fan curve to look at and drag: temperature across, speed up. Shared by Settings > Power > Graphics card (gpufan) and
//! Settings > Power > Cooling (casefan). The lowest speed and the "full speed" range are shaded and named, the part's temperature
//! and the fan's speed now are marked, and a point can be dragged within its neighbours, or moved with the arrow keys once Tab went
//! to it.

use eframe::egui::{self, pos2, vec2, Key, Modifiers, Rect, Sense, Shape, Stroke};
use yggdrasil_ui::theme::Palette;

/// The temperature axis, in degrees C.
pub const T_LO: f32 = 20.0;
pub const T_HI: f32 = 100.0;

/// What the editor draws besides the curve.
pub struct Marks<'a> {
    /// The lowest speed (shaded below) and what to call it.
    pub min: i64,
    pub min_label: &'a str,
    /// From this temperature on the fan runs at full speed whatever the curve says.
    pub hot: i64,
    /// The temperature and the speed now.
    pub now: Option<(f32, f32)>,
}

/// Moves point `i` to (t, p), kept 3 C from its neighbours, no slower than the one before and no faster than the one after,
/// and never below `min`.
pub fn move_point(pts: &mut [[i64; 2]], i: usize, t: i64, p: i64, min: i64) {
    let (t_lo, p_lo) = if i == 0 { (T_LO as i64, min) } else { (pts[i - 1][0] + 3, pts[i - 1][1].max(min)) };
    let (t_hi, p_hi) = if i + 1 == pts.len() { (T_HI as i64, 100) } else { (pts[i + 1][0] - 3, pts[i + 1][1]) };
    pts[i] = [t.clamp(t_lo, t_hi.max(t_lo)), p.clamp(p_lo, p_hi.max(p_lo))];
}

/// The keys on point `i` of the curve, which has the place `at`: a degree or a percent for each press, five with Shift. A screen
/// reader hears a slider of the speed, and its own up and down are the speed's. How far it is to go, and whether it has the keyboard.
fn keys(ui: &egui::Ui, chart: &egui::Response, at: egui::Pos2, i: usize, curve: &[[i64; 2]], min: i64) -> ([i64; 2], bool) {
    use egui::accesskit::Action::{Decrement, Increment};
    let resp = ui.interact(Rect::from_center_size(at, vec2(18.0, 18.0)), chart.id.with(("point", i)), Sense::focusable_noninteractive());
    let [t, p] = curve[i];
    let p = p.max(min);
    resp.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), p as f64, format!("Point {} of {}", i + 1, curve.len())));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_value(format!("{p}% at {t} °C"));
        node.set_min_numeric_value(min as f64);
        node.set_max_numeric_value(100.0);
        node.add_action(Increment);
        node.add_action(Decrement);
    });
    let asked = |i: &egui::InputState, what| i.num_accesskit_action_requests(resp.id, what) as i64;
    let mut by = ui.input(|i| [0, asked(i, Increment) - asked(i, Decrement)]);
    let on = resp.has_focus() && ui.is_enabled();
    if on {
        let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, arrows));
        ui.input_mut(|i| {
            // (Shift first: a key without modifiers is also found with it)
            for (step, with) in [(5, Modifiers::SHIFT), (1, Modifiers::NONE)] {
                let mut pressed = |key| i.count_and_consume_key(with, key) as i64;
                by[0] += step * (pressed(Key::ArrowRight) - pressed(Key::ArrowLeft));
                by[1] += step * (pressed(Key::ArrowUp) - pressed(Key::ArrowDown));
            }
        });
    }
    (by, on)
}

/// Draws the curve and handles dragging; `drag` is the point being dragged (kept by the caller between frames). Returns
/// whether a point moved.
pub fn editor(ui: &mut egui::Ui, pal: &Palette, curve: &mut [[i64; 2]], drag: &mut Option<usize>, m: &Marks) -> bool {
    if curve.len() < 2 {
        return false;
    }
    let mut edited = false;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 190.0), Sense::CLICK | Sense::DRAG);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::GraphicsObject, true, "Fan curve"));
    let small = egui::FontId::proportional(11.0);
    let label = ui.painter().layout_no_wrap("100%".into(), small.clone(), pal.dim).size();
    let plot = Rect::from_min_max(
        pos2(rect.left() + (label.x + 8.0).max(40.0), rect.top() + 8.0),
        pos2(rect.right() - 10.0, rect.bottom() - (label.y + 6.0).max(22.0)),
    );
    let x = |t: f32| plot.left() + (t - T_LO) / (T_HI - T_LO) * plot.width();
    let y = |p: f32| plot.bottom() - p / 100.0 * plot.height();
    let painter = ui.painter_at(rect);
    // the grid: quiet lines every 25% and every 20 C, labelled outside the plot
    for p in [0.0, 25.0, 50.0, 75.0, 100.0] {
        painter.hline(plot.x_range(), y(p), Stroke::new(1.0, pal.border));
        painter.text(pos2(plot.left() - 6.0, y(p)), egui::Align2::RIGHT_CENTER, format!("{p:.0}%"), small.clone(), pal.dim);
    }
    // (every other label where they would touch)
    let every = if x(40.0) - x(20.0) < 1.5 * label.x + 4.0 { 40.0 } else { 20.0 };
    for t in [20.0, 40.0, 60.0, 80.0, 100.0] {
        painter.vline(x(t), plot.y_range(), Stroke::new(1.0, pal.border));
        if (t - T_LO) % every != 0.0 {
            continue;
        }
        // the last label ends at the plot's edge instead of running past it, and the first begins there, clear of "0%"
        let align = match t {
            _ if t <= T_LO => egui::Align2::LEFT_TOP,
            _ if t >= T_HI => egui::Align2::RIGHT_TOP,
            _ => egui::Align2::CENTER_TOP,
        };
        painter.text(pos2(x(t), plot.bottom() + 4.0), align, format!("{t:.0} °C"), small.clone(), pal.dim);
    }
    // below the lowest speed, and from the hot point on, the curve has no say
    let min_rect = Rect::from_min_max(pos2(plot.left(), y(m.min as f32)), plot.right_bottom());
    painter.rect_filled(min_rect, 0.0, pal.hover.gamma_multiply(0.6));
    painter.text(pos2(plot.right() - 4.0, y(m.min as f32) + 2.0), egui::Align2::RIGHT_TOP, m.min_label, small.clone(), pal.dim);
    let hot = Rect::from_min_max(pos2(x(m.hot as f32), plot.top()), plot.right_bottom());
    painter.rect_filled(hot, 0.0, pal.red.gamma_multiply(0.12));
    let full_place = painter.add(Shape::Noop);
    let full = painter.layout_no_wrap(format!("full speed from {} °C", m.hot), small.clone(), pal.dim);
    let mut full_at = pos2(plot.right() - 4.0 - full.size().x, plot.top() + 14.0);
    // the curve, carried flat to both edges as the fan services read it
    let pts: Vec<egui::Pos2> = curve.iter().map(|p| pos2(x(p[0] as f32), y(p[1].max(m.min) as f32))).collect();
    let mut line = vec![pos2(plot.left(), pts[0].y)];
    line.extend(pts.iter().copied());
    line.push(pos2(plot.right(), pts[pts.len() - 1].y));
    painter.add(Shape::line(line, Stroke::new(2.0, pal.accent)));
    // words `gap` right of the point at `x`, or left of it where they would go over the edge
    let beside = |text: String, size: f32, x: f32, gap: f32| {
        let words = painter.layout_no_wrap(text, egui::FontId::proportional(size), pal.text);
        let width = words.size().x;
        let left = if x + gap + width > rect.right() { x - gap - width } else { x + gap };
        (words, left)
    };
    if let Some((temp, fan)) = m.now {
        let at = pos2(x(temp.clamp(T_LO, T_HI)), y(fan.clamp(0.0, 100.0)));
        painter.vline(at.x, plot.y_range(), Stroke::new(1.0, pal.dim.gamma_multiply(0.6)));
        painter.circle(at, 4.5, pal.text, Stroke::new(2.0, pal.field));
        let (words, left) = beside(format!("now {temp:.0} °C, {fan:.0}%"), 11.0, at.x, 6.0);
        let now = Rect::from_min_size(pos2(left, plot.top() + 14.0), words.size());
        painter.galley(now.min, words, pal.text);
        // under it in a chart too narrow for both on one line
        if full_at.x < now.right() + 4.0 {
            full_at.y = now.bottom();
        }
    }
    painter.set(full_place, Shape::galley(full_at, full, pal.dim));
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    if resp.drag_started() {
        *drag = pointer.and_then(|p| {
            pts.iter()
                .enumerate()
                .map(|(i, q)| (i, q.distance(p)))
                .filter(|(_, d)| *d < 16.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        });
    }
    if let (Some(i), Some(p), true) = (*drag, pointer, resp.dragged()) {
        let t = (T_LO + (p.x - plot.left()) / plot.width() * (T_HI - T_LO)).round() as i64;
        let pct = ((plot.bottom() - p.y) / plot.height() * 100.0).round() as i64;
        let before = curve[i];
        move_point(curve, i, t, pct, m.min);
        edited = curve[i] != before;
    }
    if resp.drag_stopped() {
        *drag = None;
    }
    let near = pointer.and_then(|p| pts.iter().position(|q| q.distance(p) < 16.0));
    let mut at_keys = None;
    for (i, q) in pts.iter().enumerate() {
        let (by, on) = keys(ui, &resp, *q, i, curve, m.min);
        if on {
            at_keys = Some(i);
        }
        if by != [0, 0] {
            let before = curve[i];
            move_point(curve, i, before[0] + by[0], before[1].max(m.min) + by[1], m.min);
            edited |= curve[i] != before;
        }
    }
    let lit = drag.or(near).or(at_keys);
    for (i, q) in pts.iter().enumerate() {
        let big = *drag == Some(i) || near == Some(i) || lit == Some(i);
        painter.circle(*q, if big { 7.0 } else { 5.5 }, pal.accent, Stroke::new(2.0, pal.field));
    }
    if let Some(i) = lit {
        if drag.or(near).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        let c = curve[i];
        let (words, left) = beside(format!("{} °C → {}%", c[0], c[1].max(m.min)), 12.0, pts[i].x, 10.0);
        let top = (pts[i].y - 10.0 - words.size().y).max(rect.top());
        painter.galley(pos2(left, top), words, pal.text);
    }
    edited
}

#[cfg(test)]
mod tests {
    use super::*;
    use yggdrasil_ui::testing::Window;

    struct Chart {
        curve: Vec<[i64; 2]>,
        edits: usize,
    }

    impl eframe::App for Chart {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let pal = yggdrasil_ui::theme::palette_with(true, None, false);
            let marks = Marks { min: 20, min_label: "lowest", hot: 90, now: Some((50.0, 40.0)) };
            self.edits += usize::from(editor(ui, &pal, &mut self.curve, &mut None, &marks));
        }
    }

    /// Each point is a stop for Tab, says where it is, and the arrow keys move it, never past its neighbours.
    #[test]
    fn the_points_move_with_the_keyboard() {
        let mut w = Window::open(Chart { curve: vec![[40, 10], [60, 50], [80, 100]], edits: 0 }, vec2(600.0, 240.0));
        w.tab_to("Point 1 of 3");
        assert_eq!(w.node("Point 1 of 3").value(), Some("20% at 40 °C"), "never below the lowest speed");
        w.tab_to("Point 2 of 3");
        assert_eq!(w.app.edits, 0);
        w.press(Key::ArrowUp);
        w.press(Key::ArrowRight);
        w.press_with(Modifiers::SHIFT, Key::ArrowUp);
        assert_eq!((w.app.curve[1], w.app.edits, w.at().as_str()), ([61, 56], 3, "Point 2 of 3"));
        assert_eq!(w.node("Point 2 of 3").value(), Some("56% at 61 °C"));
        for _ in 0..10 {
            w.press_with(Modifiers::SHIFT, Key::ArrowRight);
        }
        assert_eq!((w.app.curve[1], w.app.curve[2]), ([77, 56], [80, 100]));
        w.press(Key::Tab);
        assert_eq!(w.at(), "Point 3 of 3");
    }
}
