//! Minos draws its own title bar, as Vivaldi and Spotify do: the top strip (menu, theme, status)
//! doubles as the title bar, with the window buttons at its right end, so there is no separate
//! grey system title bar above it and no frame below. The buttons are macOS traffic lights in the
//! Windows order (minimize, maximize, close), matching the rest of the desktop.
//!
//! Without a system frame the window manager offers no edges to resize by, so `resize_edges`
//! turns the outer few pixels of the window into resize handles.

use eframe::egui::viewport::ResizeDirection;
use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Rect, Sense, Stroke, ViewportCommand};

use crate::theme::Palette;

const BUTTON: f32 = 13.0; // diameter of a traffic light
const GAP: f32 = 8.0;
const EDGE: f32 = 6.0;
/// The edges a fingertip resizes from (left, right, bottom; the top stays EDGE so the title bar still moves the window).
const TOUCH_EDGE: f32 = 22.0; // width of the invisible resize handles

const MINIMIZE: Color32 = Color32::from_rgb(0xfe, 0xbc, 0x2e);
const MAXIMIZE: Color32 = Color32::from_rgb(0x28, 0xc8, 0x40);
const CLOSE: Color32 = Color32::from_rgb(0xff, 0x5f, 0x57);

/// Whether the window is maximized: the compositor says so and it nearly fills its screen. The compositor's word alone
/// is not taken: one said "maximized" for a floating window (1280x800 on a 3440x1440 screen: YGG-75), which then read "Restore"
/// and could not be maximized with a double-click; Daedalus checks the size the same way (`frame::fills`).
fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let v = i.viewport();
        really_maximized(v.maximized, v.inner_rect, v.monitor_size)
    })
}

/// `maximized`'s rule, from what the viewport knows (sizes in points); without the sizes, the flag as it is.
fn really_maximized(flag: Option<bool>, inner: Option<Rect>, monitor: Option<egui::Vec2>) -> bool {
    flag.unwrap_or(false)
        && match (inner, monitor) {
            (Some(r), Some(m)) => fills(r.width(), r.height(), m.x, m.y),
            _ => true,
        }
}

/// Whether a window of this size fills a screen of that size, allowing for a bar and a dock (a maximized window leaves
/// room for them).
pub fn fills(w: f32, h: f32, screen_w: f32, screen_h: f32) -> bool {
    w + 160.0 >= screen_w && h + 160.0 >= screen_h
}

/// The rest of the strip: drag to move the window, double-click to maximize or restore. For the pointer and fingers only: it
/// takes no keyboard focus, so it is no stop for Tab and nothing (unnamed) to screen readers.
pub fn drag_area(ui: &mut egui::Ui, width: f32) {
    let (_, resp) = ui.allocate_exact_size(vec2(width.max(0.0), ui.available_height().max(30.0)), Sense::CLICK | Sense::DRAG);
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let ctx = ui.ctx();
        if ctx.input(|i| i.any_touches()) {
            // a finger: the compositor will not move a window for a touch, so it is moved from here (touchmove.rs)
            if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
                let z = ctx.zoom_factor() as f64;
                crate::touchmove::begin(crate::touchmove::Kind::Move, (p.x as f64 * z, p.y as f64 * z));
            }
        } else {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }
    if resp.double_clicked() {
        let m = maximized(ui.ctx());
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!m));
    }
}

/// Width the window buttons take, for laying out the strip.
pub fn controls_width() -> f32 {
    3.0 * BUTTON + 2.0 * GAP + 10.0
}

/// Minimize, maximize and close, drawn as traffic lights; the symbol shows while hovering the group.
pub fn window_controls(ui: &mut egui::Ui, pal: &Palette) {
    let (area, group) = ui.allocate_exact_size(vec2(controls_width(), 30.0), Sense::hover());
    let hover_group = group.hovered() || ui.rect_contains_pointer(area);
    let ctx = ui.ctx().clone();
    let y = area.center().y;
    let buttons = [(MINIMIZE, "Minimize"), (MAXIMIZE, if maximized(&ctx) { "Restore" } else { "Maximize" }), (CLOSE, "Close")];
    for (i, (colour, tip)) in buttons.iter().enumerate() {
        let cx = area.left() + 5.0 + BUTTON / 2.0 + i as f32 * (BUTTON + GAP);
        let rect = Rect::from_center_size(pos2(cx, y), vec2(BUTTON, BUTTON));
        let resp = ui.interact(rect.expand(3.0), ui.scope_id().with(("window-button", i)), Sense::click()).on_hover_text(*tip);
        // a button to screen readers, named as its tooltip
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, *tip));
        let p = ui.painter();
        p.circle_filled(rect.center(), BUTTON / 2.0, *colour);
        p.circle_stroke(rect.center(), BUTTON / 2.0, Stroke::new(0.5, Color32::from_black_alpha(60)));
        if hover_group {
            let ink = Stroke::new(1.4, Color32::from_black_alpha(150));
            let c = rect.center();
            let r = BUTTON * 0.24;
            match i {
                0 => {
                    p.line_segment([c - vec2(r, 0.0), c + vec2(r, 0.0)], ink);
                }
                1 => {
                    p.line_segment([c - vec2(r, 0.0), c + vec2(r, 0.0)], ink);
                    p.line_segment([c - vec2(0.0, r), c + vec2(0.0, r)], ink);
                }
                _ => {
                    p.line_segment([c - vec2(r, r), c + vec2(r, r)], ink);
                    p.line_segment([c + vec2(-r, r), c + vec2(r, -r)], ink);
                }
            }
        }
        if resp.clicked() {
            match i {
                0 => minimize(&ctx),
                1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(&ctx))),
                _ => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
    }
    let _ = pal;
}

/// Minimizes the window: the standard request to the compositor (xdg_toplevel's set_minimized).
fn minimize(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
}

/// The outer EDGE pixels of the window resize it (not while maximized or full screen).
pub fn resize_edges(ctx: &egui::Context) {
    let touch = ctx.input(|i| i.any_touches());
    let zoom = ctx.zoom_factor() as f64;
    // a finger's move or resize under way (touchmove.rs): follow the finger until it lifts
    if crate::touchmove::active() {
        match ctx.input(|i| i.pointer.interact_pos()).filter(|_| touch && ctx.input(|i| i.pointer.primary_down())) {
            Some(p) => {
                crate::touchmove::update((p.x as f64 * zoom, p.y as f64 * zoom));
                ctx.request_repaint();
            }
            None => crate::touchmove::end(),
        }
        return;
    }
    let (full, max) = (ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)), maximized(ctx));
    if full || max {
        return;
    }
    let screen = ctx.viewport_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    // a fingertip needs a wider edge than a pointer; the top edge stays thin, so the title bar still moves the window
    let side = if touch { TOUCH_EDGE } else { EDGE };
    let (l, r) = (pos.x - screen.left() < side, screen.right() - pos.x < side);
    let (t, b) = (pos.y - screen.top() < EDGE, screen.bottom() - pos.y < side);
    let dir = match (l, r, t, b) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast)),
        (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeWest)),
        (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeEast)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeNorth)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeSouth)),
        _ => None,
    };
    if let Some((d, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            if touch {
                crate::touchmove::begin(
                    crate::touchmove::Kind::Resize { left: l, right: r, top: t, bottom: b },
                    (pos.x as f64 * zoom, pos.y as f64 * zoom),
                );
            } else {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
            }
        }
    }
}

/// A hairline around the window, so its edge stays visible against a dark background now that the
/// system frame (and its shadow) is gone.
pub fn outline(ctx: &egui::Context, pal: &Palette) {
    if maximized(ctx) || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let rect = ctx.viewport_rect().shrink(0.5);
    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("window-outline"))).rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// YGG-75: a compositor's "maximized" for a floating window is not taken; a window that fills its screen beside a bar
    /// is; without sizes the compositor's word stands.
    #[test]
    fn maximized_means_the_window_fills_its_screen() {
        let screen = Some(vec2(3440.0, 1440.0));
        let rect = |w: f32, h: f32| Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h)));
        assert!(!really_maximized(Some(true), rect(1280.0, 800.0), screen));
        assert!(really_maximized(Some(true), rect(3440.0, 1392.0), screen)); // beside a 48 px bar
        assert!(really_maximized(Some(true), rect(3424.0, 1300.0), screen)); // and a dock, with gaps
        assert!(!really_maximized(Some(false), rect(3440.0, 1440.0), screen));
        assert!(!really_maximized(None, rect(3440.0, 1440.0), screen));
        assert!(really_maximized(Some(true), None, screen));
        assert!(really_maximized(Some(true), rect(1280.0, 800.0), None));
        assert!(fills(1920.0, 1080.0, 1920.0, 1080.0) && !fills(1280.0, 800.0, 1920.0, 1080.0));
    }
}
