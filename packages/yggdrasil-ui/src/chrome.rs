//! Minos draws its own title bar, as Vivaldi and Spotify do: the top strip (menu, theme, status)
//! doubles as the title bar, with the window buttons at one end, so there is no separate
//! grey system title bar above it and no frame below. The buttons follow Settings > Appearance > Layout (YGG-346): in the
//! macOS-style layout macOS traffic lights; in the Windows-style layout
//! Windows 11's plain buttons (a line, a square, or two squares while maximized, an X) the full height of the strip and in the
//! window's corner. They are at the left (close, minimize, maximize) in the macOS-style layout and at the right (minimize,
//! maximize, close) in the Windows-style one, or on the side chosen there (YGG-749): a strip begins with `strip_start` (a
//! sidebar, where the window has one, with `sidebar_start`) and ends with `strip_end`, and one of the two draws them. A window
//! that has only the end keeps them at the right. A change of either reaches open windows at once:
//! `theme::apply_accessibility` reads panel.conf again when the settings folder changes and hands it on (`follow`), so nothing is read per frame. For the keyboard and screen readers they come last: Tab goes through the
//! window's own controls first (`window_controls`).
//!
//! Without a system frame the window manager offers no edges to resize by, so `resize_edges`
//! turns the outer few pixels of the window into resize handles.

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::viewport::ResizeDirection;
use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, ViewportCommand};
use yggdrasil_conf::{ButtonSide, DesktopLayout};

use crate::focus;
use crate::theme::Palette;

const BUTTON: f32 = 13.0; // diameter of a traffic light
const GAP: f32 = 8.0;
const EDGE: f32 = 6.0;
/// The edges a fingertip resizes from (left, right, bottom; the top stays EDGE so the title bar still moves the window).
const TOUCH_EDGE: f32 = 22.0; // width of the invisible resize handles

const MINIMIZE: Color32 = Color32::from_rgb(0xfe, 0xbc, 0x2e);
const MAXIMIZE: Color32 = Color32::from_rgb(0x28, 0xc8, 0x40);
const CLOSE: Color32 = Color32::from_rgb(0xff, 0x5f, 0x57);

/// Windows 11's buttons: each this wide, with a glyph this many points across, drawn in lines one point wide.
const WIN_BUTTON: f32 = 46.0;
const GLYPH: f32 = 10.0;
/// How near the window's top and right edges the strip may end (the app's own margin) for its Windows-style buttons to be
/// moved out onto those edges, into the window's corner as Windows 11 has them.
const SNAP: f32 = 16.0;
/// How far from the window's left edge the strip or sidebar may begin for the buttons at the left to go to the edge, so they
/// are in the same place in every window whatever its own margin.
const SNAP_LEFT: f32 = 40.0;
/// Where the traffic lights' room begins from the window's left edge, and what is kept free after buttons at the left.
const LEFT: f32 = 8.0;
const AFTER: f32 = 6.0;
/// How far below the window's top most strips begin.
const TOP: f32 = 6.0;
/// Close under the pointer: Windows 11's red, and a little darker while pressed.
const CLOSE_RED: Color32 = Color32::from_rgb(0xc4, 0x2b, 0x1c);
const CLOSE_RED_PRESSED: Color32 = Color32::from_rgb(0xb0, 0x27, 0x19);

/// The layout last read from panel.conf (`set_layout`): true for the Windows-style one.
static WINDOWS: AtomicBool = AtomicBool::new(false);

/// The layout the window buttons are drawn for: the macOS-style one until `set_layout` says otherwise.
pub fn layout() -> DesktopLayout {
    if WINDOWS.load(Ordering::Relaxed) {
        DesktopLayout::Windows
    } else {
        DesktopLayout::MacOs
    }
}

/// The window buttons follow `layout` (Settings > Appearance > Layout, panel.conf's `layout`); true when that changed, so the
/// window is drawn again.
fn set_layout(layout: DesktopLayout) -> bool {
    swap_layout(&WINDOWS, layout)
}

/// The side last read from panel.conf (`set_side`): true for the left.
static LEFT_SIDE: AtomicBool = AtomicBool::new(false);

/// The side the window buttons are on: the right until `set_side` says otherwise.
pub fn side() -> ButtonSide {
    if LEFT_SIDE.load(Ordering::Relaxed) {
        ButtonSide::Left
    } else {
        ButtonSide::Right
    }
}

/// The window buttons look and stand as panel.conf says; true when either changed.
pub fn follow(c: &yggdrasil_conf::PanelConf) -> bool {
    let changed = [set_layout(c.layout), set_side(c.buttons())];
    changed.contains(&true)
}

/// The window buttons go to `side` (panel.conf's `window_buttons`, or its layout's own side); true when that changed.
fn set_side(side: ButtonSide) -> bool {
    let left = side == ButtonSide::Left;
    LEFT_SIDE.swap(left, Ordering::Relaxed) != left
}

fn swap_layout(cell: &AtomicBool, layout: DesktopLayout) -> bool {
    let windows = layout == DesktopLayout::Windows;
    cell.swap(windows, Ordering::Relaxed) != windows
}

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

/// What a bar and a dock may take of a screen, either way.
pub(crate) const PANELS: f32 = 160.0;

/// Whether a window of this size fills a screen of that size, allowing for a bar and a dock (a maximized window leaves
/// room for them).
pub fn fills(w: f32, h: f32, screen_w: f32, screen_h: f32) -> bool {
    w + PANELS >= screen_w && h + PANELS >= screen_h
}

/// The rest of the strip: drag to move the window, double-click to maximize or restore. For the pointer and fingers only: it
/// takes no keyboard focus, so it is no stop for Tab and nothing (unnamed) to screen readers.
pub fn drag_area(ui: &mut egui::Ui, width: f32) {
    let (_, resp) = ui.allocate_exact_size(vec2(width.max(0.0), ui.available_height().max(30.0)), Sense::CLICK | Sense::DRAG);
    drag(ui.ctx(), &resp);
}

/// What stands in a strip (a page's name, how far something is) moves the window too, as the room beside it does; `rect` is where
/// it stands. Only for what takes no click of its own. Before it is drawn: words that are cut off show whole under the pointer then.
pub fn drag_by(ui: &egui::Ui, rect: Rect, id: &str) {
    drag(ui.ctx(), &ui.interact(rect, ui.scope_id().with(id), Sense::CLICK | Sense::DRAG));
}

/// The whole ground of a small dialog without a strip drags its window. Before the first widget: what comes later lies over it.
pub fn drag_dialog(ui: &egui::Ui) {
    let ground = ui.interact(ui.ctx().viewport_rect(), ui.scope_id().with("ground"), Sense::CLICK | Sense::DRAG);
    if ground.drag_started_by(egui::PointerButton::Primary) {
        start_move(ui.ctx());
    }
}

/// The beginning of a window's strip: the window buttons, where they are on the left; nothing otherwise.
pub fn strip_start(ui: &mut egui::Ui, pal: &Palette) {
    start_at(ui, pal, layout(), side(), None);
}

/// `strip_start` for this layout and side; `top`: where the buttons' room begins, when not at the strip's own top.
fn start_at(ui: &mut egui::Ui, pal: &Palette, layout: DesktopLayout, side: ButtonSide, top: Option<f32>) {
    if side == ButtonSide::Right {
        return;
    }
    let (at, window) = (ui.cursor().left(), ui.ctx().viewport_rect().left());
    let edge = match layout {
        DesktopLayout::MacOs => window + LEFT,
        DesktopLayout::Windows => window,
    };
    let left = if at > window + SNAP_LEFT { at } else { edge };
    let height = height(ui, layout);
    let (room, _) = ui.allocate_exact_size(vec2((left + width(layout) + AFTER - at).max(0.0), height), Sense::hover());
    let area = Rect::from_min_size(pos2(left, top.unwrap_or(room.top())), vec2(width(layout), height));
    place(ui, pal, layout, ButtonSide::Left, area);
    let pass = ui.ctx().cumulative_pass_nr();
    ending(ui.ctx(), |e| e.at_left = Some(pass));
}

/// The top of a sidebar that reaches the window's top left corner: a row with the window buttons and room to drag the window
/// by, where they are on the left; nothing otherwise.
pub fn sidebar_start(ui: &mut egui::Ui, pal: &Palette) {
    if side() == ButtonSide::Left {
        ui.horizontal(|ui| {
            // as high in the window as a strip has them, whatever the sidebar's own margin
            let top = ui.ctx().viewport_rect().top() + TOP;
            start_at(ui, pal, layout(), side(), Some(top).filter(|t| ui.max_rect().top() <= t + SNAP));
            drag_area(ui, ui.available_width());
        });
    }
}

/// Whether this frame's strip or sidebar has the buttons at the left already.
fn at_left(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ending(ctx, |e| e.at_left == Some(pass))
}

/// The end of a window's strip, after what stands at its left: the room to drag the window by, and the window buttons at the right margin
/// unless the strip or a sidebar began with them.
/// (The gap that egui leaves between the two counts too: without it the strip, and with it all of the page, is that much too wide.)
pub fn strip_end(ui: &mut egui::Ui, pal: &Palette) {
    if at_left(ui.ctx()) {
        drag_area(ui, ui.available_width());
    } else {
        end_with(ui, pal, layout());
    }
}

/// How much of a strip its end takes for the window buttons: nothing once they are at the left.
pub fn end_width(ui: &egui::Ui) -> f32 {
    if at_left(ui.ctx()) {
        0.0
    } else {
        controls_width()
    }
}

/// The strip of a dialog that can only be closed: room to drag it by and a red dot on the window buttons' side, `name` to
/// screen readers. True when it is pressed.
pub fn dialog_strip(ui: &mut egui::Ui, pal: &Palette, name: &str) -> bool {
    let left = side() == ButtonSide::Left;
    let layout = if left { egui::Layout::left_to_right(egui::Align::Center) } else { egui::Layout::right_to_left(egui::Align::Center) };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), layout, |ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::click());
        light(ui, r.center(), 2, resp.hovered());
        if resp.has_focus() {
            ui.painter().circle_stroke(r.center(), BUTTON / 2.0 + 2.5, focus::stroke(pal));
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        drag_area(ui, ui.available_width());
        resp.on_hover_text("Cancel").clicked()
    })
    .inner
}

fn end_with(ui: &mut egui::Ui, pal: &Palette, layout: DesktopLayout) {
    drag_area(ui, ui.available_width() - ui.spacing().item_spacing.x - width(layout));
    controls_for(ui, pal, layout);
}

/// The window goes with what presses on it, until that lets go.
fn start_move(ctx: &egui::Context) {
    // a finger: winit asks for a move with the pointer's press only (touchmove.rs)
    #[cfg(unix)]
    if ctx.input(|i| i.any_touches()) {
        crate::touchmove::move_window();
        return;
    }
    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
}

/// A press and drag on `resp` moves the window; a double-click maximizes or restores it.
fn drag(ctx: &egui::Context, resp: &egui::Response) {
    if resp.drag_started_by(egui::PointerButton::Primary) {
        start_move(ctx);
    }
    if resp.double_clicked() {
        let m = maximized(ctx);
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!m));
    }
}

/// Width the window buttons take, for laying out the strip.
pub fn controls_width() -> f32 {
    width(layout())
}

fn width(layout: DesktopLayout) -> f32 {
    match layout {
        DesktopLayout::MacOs => 3.0 * BUTTON + 2.0 * GAP + 10.0,
        DesktopLayout::Windows => 3.0 * WIN_BUTTON,
    }
}

/// Minimize, maximize (or restore) and close, as the desktop's layout draws them: traffic lights whose symbols show while the
/// group is hovered, or Windows 11's buttons. Either way each is a button to screen readers, named as its tooltip.
///
/// The strip gives them their room here; they are added by `outline`, at the end of the frame, so that they come last for Tab
/// (egui's order is the order controls are added in) and in a screen reader's tree. A window that does not end its frames with
/// `outline` gets them at once.
///
/// Nothing in a strip that began with them (`strip_start`).
pub fn window_controls(ui: &mut egui::Ui, pal: &Palette) {
    if !at_left(ui.ctx()) {
        controls_for(ui, pal, layout());
    }
}

/// The window buttons, with the room their strip gave them.
#[derive(Clone, Copy)]
struct Controls {
    /// The frame they belong to.
    pass: u64,
    layout: DesktopLayout,
    side: ButtonSide,
    pal: Palette,
    area: Rect,
    clip: Rect,
    layer: egui::LayerId,
    strip: egui::Id,
    enabled: bool,
}

/// This window's buttons between the strip and the end of the frame, and the last frame that `outline` ended.
#[derive(Clone, Copy, Default)]
struct Ending {
    waiting: Option<Controls>,
    ended: Option<u64>,
    /// The frame whose strip or sidebar began with them.
    at_left: Option<u64>,
}

fn ending<R>(ctx: &egui::Context, change: impl FnOnce(&mut Ending) -> R) -> R {
    let id = egui::Id::unique(("window-buttons", ctx.viewport_id()));
    ctx.data_mut(|d| change(d.get_temp_mut_or_default(id)))
}

fn height(ui: &egui::Ui, layout: DesktopLayout) -> f32 {
    match layout {
        DesktopLayout::MacOs => 30.0,
        DesktopLayout::Windows => ui.available_height().max(30.0),
    }
}

fn controls_for(ui: &mut egui::Ui, pal: &Palette, layout: DesktopLayout) {
    let height = height(ui, layout);
    let (area, _) = ui.allocate_exact_size(vec2(width(layout), height), Sense::hover());
    place(ui, pal, layout, ButtonSide::Right, area);
}

/// The buttons in `area`: added by `outline`, or at once in a window that does not end its frames with it.
fn place(ui: &egui::Ui, pal: &Palette, layout: DesktopLayout, side: ButtonSide, area: Rect) {
    let ctx = ui.ctx();
    let pass = ctx.cumulative_pass_nr();
    let (clip, layer, strip, enabled) = (ui.clip_rect(), ui.layer_id(), ui.scope_id(), ui.is_enabled());
    let clip = if side == ButtonSide::Left { clip.union(area) } else { clip };
    let controls = Controls { pass, layout, side, pal: *pal, area, clip, layer, strip, enabled };
    let later = ending(ctx, |e| {
        let later = e.ended.is_some_and(|last| last + 1 >= pass);
        e.waiting = later.then_some(controls);
        later
    });
    if !later {
        controls.add(ctx);
    }
}

impl Controls {
    fn add(&self, ctx: &egui::Context) {
        let builder = egui::UiBuilder::new().layer_id(self.layer).max_rect(self.area);
        let mut ui = egui::Ui::new(ctx.clone(), self.strip.with("window-buttons"), builder);
        ui.set_clip_rect(self.clip);
        if !self.enabled {
            ui.disable();
        }
        match self.layout {
            DesktopLayout::MacOs => traffic_lights(&mut ui, self),
            DesktopLayout::Windows => windows_buttons(&mut ui, self),
        }
    }
}

/// The buttons' names (their tooltips): Restore in the middle while the window is maximized.
fn names(maximized: bool) -> [&'static str; 3] {
    ["Minimize", if maximized { "Restore" } else { "Maximize" }, "Close"]
}

/// The buttons from left to right (0 minimize, 1 maximize, 2 close): close is always the one in the corner.
fn order(side: ButtonSide) -> [usize; 3] {
    match side {
        ButtonSide::Left => [2, 0, 1],
        ButtonSide::Right => [0, 1, 2],
    }
}

/// What button `i` (minimize, maximize, close) does.
fn press(ctx: &egui::Context, i: usize) {
    match i {
        0 => minimize(ctx),
        1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(ctx))),
        _ => ctx.send_viewport_cmd(ViewportCommand::Close),
    }
}

/// The three lights in `area` (the group's allocation), left to right.
fn light_rects(area: Rect) -> [Rect; 3] {
    let y = area.center().y;
    [0, 1, 2].map(|i| {
        let cx = area.left() + 5.0 + BUTTON / 2.0 + i as f32 * (BUTTON + GAP);
        Rect::from_center_size(pos2(cx, y), vec2(BUTTON, BUTTON))
    })
}

/// The macOS-style buttons: traffic lights, the symbol showing while hovering the group.
fn traffic_lights(ui: &mut egui::Ui, w: &Controls) {
    let hover_group = ui.rect_contains_pointer(w.area);
    let ctx = ui.ctx().clone();
    let tips = names(maximized(&ctx));
    for (i, rect) in order(w.side).into_iter().zip(light_rects(w.area)) {
        let tip = tips[i];
        let resp = ui.interact(rect.expand(3.0), w.strip.with(("window-button", i)), Sense::click()).on_hover_text(tip);
        // a button to screen readers, named as its tooltip
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
        if resp.has_focus() {
            ui.painter().circle_stroke(rect.center(), BUTTON / 2.0 + 2.5, focus::stroke(&w.pal));
        }
        light(ui, rect.center(), i, hover_group);
        if resp.clicked() {
            press(&ctx, i);
        }
    }
}

/// Traffic light `i` about `c`, with its symbol while the pointer is there.
fn light(ui: &egui::Ui, c: Pos2, i: usize, symbol: bool) {
    let p = ui.painter();
    p.circle_filled(c, BUTTON / 2.0, [MINIMIZE, MAXIMIZE, CLOSE][i]);
    p.circle_stroke(c, BUTTON / 2.0, Stroke::new(0.5, Color32::from_black_alpha(60)));
    if !symbol {
        return;
    }
    let ink = Stroke::new(1.4, Color32::from_black_alpha(150));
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

/// The Windows-style buttons' cells for the group's allocation `area` in the window `screen`: side by side, `WIN_BUTTON`
/// wide, down to the strip's bottom; moved out onto the window's right and top edges when the strip ends within `SNAP` of
/// them (an app's own margin), so they sit in the corner as Windows 11's do. (At the left `strip_start` has put them on that
/// edge already.) A strip too long for a narrow window (its last
/// item spacing, or a window near its smallest) never pushes them past the right edge: they stay in the corner, over the
/// strip's end.
fn windows_cells(area: Rect, screen: Rect, side: ButtonSide) -> [Rect; 3] {
    let right = if side == ButtonSide::Right && area.right() >= screen.right() - SNAP { screen.right() } else { area.right() };
    let top = if area.top() <= screen.top() + SNAP { screen.top() } else { area.top() };
    let left = right - 3.0 * WIN_BUTTON;
    [0, 1, 2].map(|i| {
        let x = left + i as f32 * WIN_BUTTON;
        Rect::from_min_max(pos2(x, top), pos2(x + WIN_BUTTON, area.bottom()))
    })
}

/// Where a cell takes the pointer: all of it, but for the window's resize edges while the window can be resized
/// (`resize_edges` takes a press there; `touch`: a fingertip's wider edge). egui also gives a press to a widget up to `radius`
/// away (its interact radius), so the cell keeps that far from the edges: a press on an edge only ever resizes.
fn hit_rect(cell: Rect, screen: Rect, resizable: bool, touch: bool, radius: f32) -> Rect {
    if !resizable {
        return cell;
    }
    let side = if touch { TOUCH_EDGE } else { EDGE };
    let mut r = cell;
    r.min.y = r.min.y.max(screen.top() + EDGE + radius);
    r.min.x = r.min.x.max(screen.left() + side + radius);
    r.max.x = r.max.x.min(screen.right() - side - radius);
    r
}

/// Whether text in `c` is light, so the palette is a dark one.
fn is_light(c: Color32) -> bool {
    299 * u32::from(c.r()) + 587 * u32::from(c.g()) + 114 * u32::from(c.b()) > 128_000
}

/// A Windows-style button's background (none at rest) and glyph colour: a faint grey under the pointer (black on a light
/// palette, white on a dark one) and a little more while pressed; close turns red with a white glyph. The glyph is the
/// palette's text, dimmed while the window is in the background.
fn windows_look(close: bool, pal: &Palette, hovered: bool, pressed: bool, focused: bool) -> (Option<Color32>, Color32) {
    let dark = is_light(pal.text);
    let ink = if focused || hovered { pal.text } else { pal.dim };
    let grey = |alpha_dark: u8, alpha_light: u8| {
        if dark {
            Color32::from_white_alpha(alpha_dark)
        } else {
            Color32::from_black_alpha(alpha_light)
        }
    };
    match (close, hovered, pressed) {
        (true, _, true) => (Some(CLOSE_RED_PRESSED), Color32::WHITE),
        (true, true, false) => (Some(CLOSE_RED), Color32::WHITE),
        (false, _, true) => (Some(grey(31, 26)), ink),
        (false, true, false) => (Some(grey(20, 15)), ink),
        _ => (None, ink),
    }
}

/// Button `i`'s glyph, `GLYPH` points across about `center` (whole pixels at `ppp` pixels a point, so the lines are sharp):
/// a line; a square, or two overlapping squares while the window is maximized (restore); an X.
fn glyph(i: usize, maximized: bool, center: Pos2, ppp: f32, ink: Color32) -> Vec<Shape> {
    let snap = |v: f32| (v * ppp).round() / ppp;
    // half a pixel: a line one pixel wide is sharp when it runs through the middle of a row or column of pixels
    let h = 0.5 / ppp;
    let (l, t) = (snap(center.x - GLYPH / 2.0), snap(center.y - GLYPH / 2.0));
    let at = |x: f32, y: f32| pos2(l + x, t + y);
    let ink = Stroke::new(1.0, ink);
    match i {
        0 => vec![Shape::line_segment([at(0.0, GLYPH / 2.0 + h), at(GLYPH, GLYPH / 2.0 + h)], ink)],
        1 if !maximized => {
            vec![Shape::rect_stroke(Rect::from_min_size(at(0.0, 0.0), vec2(GLYPH, GLYPH)), CornerRadius::same(1), ink, StrokeKind::Inside)]
        }
        1 => {
            // the front square at the bottom left, and what shows of the one behind it, up and to the right
            let (front, back) = (GLYPH - 2.0, 2.0);
            vec![
                Shape::rect_stroke(Rect::from_min_size(at(0.0, back), vec2(front, front)), CornerRadius::same(1), ink, StrokeKind::Inside),
                Shape::line(
                    vec![at(back + h, back), at(back + h, h), at(GLYPH - h, h), at(GLYPH - h, front - h), at(front, front - h)],
                    ink,
                ),
            ]
        }
        _ => vec![Shape::line_segment([at(0.0, 0.0), at(GLYPH, GLYPH)], ink), Shape::line_segment([at(0.0, GLYPH), at(GLYPH, 0.0)], ink)],
    }
}

/// The Windows-style buttons: plain, the full height of the strip, in the window's top corner.
fn windows_buttons(ui: &mut egui::Ui, w: &Controls) {
    let area = w.area;
    let ctx = ui.ctx().clone();
    let screen = ctx.viewport_rect();
    let max = maximized(&ctx);
    let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
    let (touch, focused) = ctx.input(|i| (i.any_touches(), i.focused));
    let cells = windows_cells(area, screen, w.side);
    // the buttons reach past the strip's own room, onto the window's edges: paint and take the pointer there too
    ui.set_clip_rect(w.clip.union(cells[0].union(cells[2])).intersect(screen));
    // what the buttons moved away from, between the strip's drag area and them, still moves the window
    let gap = Rect::from_min_max(area.min, pos2(cells[0].left().min(area.right()), area.bottom()));
    if gap.width() >= 1.0 {
        let resp = ui.interact(gap, w.strip.with("window-buttons-gap"), Sense::CLICK | Sense::DRAG);
        drag(&ctx, &resp);
    }
    let tips = names(max);
    for (i, cell) in order(w.side).into_iter().zip(cells) {
        let tip = tips[i];
        let hit = hit_rect(cell, screen, !(max || full), touch, ui.style().interaction.interact_radius);
        let resp = ui.interact(hit, w.strip.with(("window-button", i)), Sense::click()).on_hover_text(tip);
        // a button to screen readers, named as its tooltip
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
        let pressed = resp.is_pointer_button_down_on() && resp.contains_pointer();
        let (bg, ink) = windows_look(i == 2, &w.pal, resp.hovered(), pressed, focused);
        let p = ui.painter();
        if let Some(bg) = bg {
            p.rect_filled(cell, CornerRadius::ZERO, bg);
        }
        p.extend(glyph(i, max, cell.center(), ctx.pixels_per_point(), ink));
        if resp.has_focus() {
            // inside: the cells sit in the window's corner
            p.rect_stroke(cell.shrink(2.0), CornerRadius::same(4), focus::stroke(&w.pal), StrokeKind::Inside);
        }
        if resp.clicked() {
            press(&ctx, i);
        }
    }
}

/// Minimizes the window: the standard request to the compositor (xdg_toplevel's set_minimized).
fn minimize(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
}

/// The outer EDGE pixels of the window resize it (not while maximized or full screen).
pub fn resize_edges(ctx: &egui::Context) {
    let touch = ctx.input(|i| i.any_touches());
    #[cfg(unix)]
    let zoom = ctx.zoom_factor() as f64;
    // a finger's resize under way (touchmove.rs): follow the finger until it lifts. A press now is another finger's: the first
    // one lifted since the last picture (a slow one), and is not down any more though a finger is
    #[cfg(unix)]
    if crate::touchmove::active() && ctx.input(|i| i.pointer.primary_pressed()) {
        crate::touchmove::end();
    }
    #[cfg(unix)]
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
    let Some(now) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    // a press is for the edge it went down on, though a slow picture sees it only where it has gone since
    let pressed = ctx.input(|i| i.pointer.primary_pressed());
    let pos = ctx.input(|i| i.pointer.press_origin()).filter(|_| pressed).unwrap_or(now);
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
        if pressed {
            #[cfg(unix)]
            if touch {
                crate::touchmove::begin(
                    crate::touchmove::Edges { left: l, right: r, top: t, bottom: b },
                    (pos.x as f64 * zoom, pos.y as f64 * zoom),
                );
                return;
            }
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
        }
    }
}

/// Whether Yggdrasil's own compositor runs the session: it draws every window's border (rounded, in the accent colour) and
/// clips the window's picture to its rounded corners, so an app draws no edge of its own there.
fn own_compositor() -> bool {
    static OWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OWN.get_or_init(|| names_yggdrasil(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()))
}

fn names_yggdrasil(desktop: &str) -> bool {
    desktop.split(':').any(|d| d.eq_ignore_ascii_case("yggdrasil") || d.eq_ignore_ascii_case("yggdrasil-compositor"))
}

/// The end of the window's frame: the window buttons, last of all its controls (`window_controls`), and a hairline around the
/// window, so its edge stays visible against a dark background where nothing else draws one (a window in another compositor,
/// the login screen's cage). Under Yggdrasil's own compositor there is no hairline: its square line there doubled the
/// compositor's rounded border, ran across the close button and was cut off at the rounded corners.
pub fn outline(ctx: &egui::Context, pal: &Palette) {
    let pass = ctx.cumulative_pass_nr();
    let waiting = ending(ctx, |e| {
        e.ended = Some(pass);
        e.waiting.take()
    });
    if let Some(controls) = waiting.filter(|c| c.pass == pass) {
        controls.add(ctx);
    }
    if own_compositor() || maximized(ctx) || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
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

    /// A name that is cut off in a strip shows whole under the pointer, though the strip is moved by it.
    #[test]
    fn a_name_that_moves_the_window_still_shows_whole() {
        let ctx = egui::Context::default();
        let name = "A name that is much too long for the strip it stands in";
        let mut whole = 0;
        for i in 0..30 {
            let events = vec![egui::Event::PointerMoved(pos2(40.0, 8.0))];
            let events = if i == 2 { events } else { vec![] };
            let screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 300.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, time: Some(i as f64 * 0.1), events, ..Default::default() }, |ui| {
                drag_by(ui, Rect::from_min_size(ui.cursor().min, vec2(120.0, 30.0)), "name");
                ui.scope(|ui| {
                    ui.set_max_width(120.0);
                    ui.add(egui::Label::new(name).selectable(false).truncate());
                });
            });
            out.textures_delta.clear();
            let shows = |s: &egui::Shape| matches!(s, egui::Shape::Text(t) if t.galley.text() == name && !t.galley.elided);
            fn any(s: &egui::Shape, f: &dyn Fn(&egui::Shape) -> bool) -> bool {
                f(s) || matches!(s, egui::Shape::Vec(v) if v.iter().any(|s| any(s, f)))
            }
            whole += usize::from(out.shapes.iter().any(|s| any(&s.shape, &shows)));
        }
        assert!(whole > 0);
    }

    /// YGG-75: a compositor's "maximized" for a floating window is not taken; a window that fills its screen beside a bar
    /// is; without sizes the compositor's word stands.
    #[test]
    fn the_own_compositor_draws_the_border_so_the_app_draws_none() {
        assert!(names_yggdrasil("Yggdrasil"));
        assert!(names_yggdrasil("Yggdrasil-Compositor:Yggdrasil"));
        assert!(!names_yggdrasil(""));
        assert!(!names_yggdrasil("sway"));
        assert!(!names_yggdrasil("KDE:Yggdrasilish"));
    }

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

    /// The window the tests draw in.
    const SCREEN: Rect = Rect { min: Pos2::ZERO, max: Pos2 { x: 900.0, y: 600.0 } };

    /// One frame of a window `SCREEN` big with the buttons for `layout`: at `area` when given, else at the end of a strip as
    /// Settings lays it out (a drag area, then the buttons, in a panel with 12 points of margin on the right and 6 above).
    /// `maximized`: the compositor says so and the window fills its screen.
    fn frame(
        ctx: &egui::Context,
        layout: DesktopLayout,
        maximized: bool,
        area: Option<Rect>,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut input = egui::RawInput { screen_rect: Some(SCREEN), events, focused: true, ..Default::default() };
        let v = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        v.maximized = Some(maximized);
        v.inner_rect = Some(SCREEN);
        v.monitor_size = Some(if maximized { SCREEN.size() } else { vec2(1920.0, 1080.0) });
        let pal = crate::theme::palette(true);
        let mut out = ctx.run_ui(input, |ui| {
            let margin = if area.is_some() { egui::Margin::ZERO } else { egui::Margin { left: 16, right: 12, top: 6, bottom: 0 } };
            egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(margin)).show(ui, |ui| match area {
                Some(area) => {
                    let at = egui::UiBuilder::new().max_rect(area).layout(egui::Layout::left_to_right(egui::Align::Center));
                    ui.scope_builder(at, |ui| controls_for(ui, &pal, layout));
                }
                None => {
                    ui.horizontal(|ui| {
                        end_with(ui, &pal, layout);
                    });
                }
            });
        });
        out.textures_delta.clear();
        out
    }

    /// What the window asked of the compositor while the pointer did `steps` (one frame each); not egui's own theme request
    /// at its first frame.
    fn commands(layout: DesktopLayout, maximized: bool, area: Option<Rect>, steps: Vec<Vec<egui::Event>>) -> Vec<ViewportCommand> {
        let ctx = egui::Context::default();
        let mut sent = vec![];
        for events in steps {
            let out = frame(&ctx, layout, maximized, area, events);
            let asked = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default();
            sent.extend(asked.into_iter().filter(|c| !matches!(c, ViewportCommand::SetTheme(_))));
        }
        sent
    }

    fn button(at: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
    }

    /// A click at `at`: the pointer moved there, pressed and let go, each in a frame of its own.
    fn click(layout: DesktopLayout, maximized: bool, area: Option<Rect>, at: Pos2) -> Vec<ViewportCommand> {
        commands(layout, maximized, area, vec![vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)]])
    }

    /// The buttons' names as a screen reader gets them, left to right.
    fn named_buttons(layout: DesktopLayout, maximized: bool) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let out = frame(&ctx, layout, maximized, None, vec![]);
        let nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
        let mut buttons: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).map(|(_, n)| n.clone()).collect();
        buttons.sort_by(|a, b| a.bounds().map(|r| r.x0).partial_cmp(&b.bounds().map(|r| r.x0)).unwrap());
        buttons.iter().map(|n| n.label().unwrap_or_default().to_string()).collect()
    }

    /// Tab goes through a window's own controls first and the window buttons last, in both layouts, and each shows that it has
    /// the keyboard. The window's strip (with a control of its own) is laid out first, as every app does. A window that does
    /// not end its frames with `outline` still has its buttons.
    #[test]
    fn the_window_buttons_come_last_for_tab_and_show_the_keyboard() {
        let walk = |layout: DesktopLayout, side: ButtonSide, ends: bool| {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let pal = crate::theme::palette(true);
            let draw = |events: Vec<egui::Event>| {
                let input = egui::RawInput { screen_rect: Some(SCREEN), events, focused: true, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    ui.horizontal(|ui| {
                        start_at(ui, &pal, layout, side, None);
                        let _ = ui.button("Menu");
                        if side == ButtonSide::Right {
                            end_with(ui, &pal, layout);
                        }
                    });
                    let _ = ui.button("Next");
                    if ends {
                        outline(ui.ctx(), &pal);
                    }
                });
                out.textures_delta.clear();
                out
            };
            draw(vec![]);
            let ringed = |s: &egui::epaint::ClippedShape| match &s.shape {
                Shape::Circle(c) => c.stroke == focus::stroke(&pal),
                Shape::Rect(r) => r.stroke == focus::stroke(&pal),
                _ => false,
            };
            let mut stops = vec![];
            for _ in 0..5 {
                let (key, modifiers) = (egui::Key::Tab, egui::Modifiers::NONE);
                draw(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
                let out = draw(vec![]);
                let update = out.platform_output.accesskit_update.expect("AccessKit is on");
                let node = update.nodes.iter().find(|(id, _)| *id == update.focus).expect("something has the keyboard");
                stops.push((node.1.label().unwrap_or_default().to_string(), out.shapes.iter().filter(|s| ringed(s)).count()));
            }
            stops
        };
        let stops = |list: [&str; 5]| list.map(|n| (n.to_string(), usize::from(!["Menu", "Next"].contains(&n)))).to_vec();
        for layout in [DesktopLayout::MacOs, DesktopLayout::Windows] {
            let (left, right) = (ButtonSide::Left, ButtonSide::Right);
            assert_eq!(walk(layout, right, true), stops(["Menu", "Next", "Minimize", "Maximize", "Close"]), "{layout:?}");
            assert_eq!(walk(layout, right, false), stops(["Menu", "Minimize", "Maximize", "Close", "Next"]), "{layout:?}, without outline");
            assert_eq!(walk(layout, left, true), stops(["Menu", "Next", "Close", "Minimize", "Maximize"]), "{layout:?}, at the left");
        }
    }

    /// The macOS-style layout keeps the traffic lights as they were: 65 points for the group, 13-point lights 21 apart from 5
    /// points in, each taking clicks 3 points around it, and the same three requests.
    #[test]
    fn the_traffic_lights_are_as_they_were() {
        assert_eq!(width(DesktopLayout::MacOs), 65.0);
        let area = Rect::from_min_max(pos2(100.0, 10.0), pos2(165.0, 40.0));
        let lights = light_rects(area);
        assert_eq!(
            lights.map(|r| (r.center().x, r.center().y, r.width(), r.height())),
            [(111.5, 25.0, 13.0, 13.0), (132.5, 25.0, 13.0, 13.0), (153.5, 25.0, 13.0, 13.0)]
        );
        let area = Rect::from_min_max(pos2(700.0, 100.0), pos2(765.0, 130.0));
        let mac = DesktopLayout::MacOs;
        let [min, max, close] = light_rects(area);
        assert_eq!(click(mac, false, Some(area), min.center()), [ViewportCommand::Minimized(true)]);
        assert_eq!(click(mac, false, Some(area), max.center()), [ViewportCommand::Maximized(true)]);
        assert_eq!(click(mac, true, Some(area), max.center()), [ViewportCommand::Maximized(false)], "restore");
        assert_eq!(click(mac, false, Some(area), close.right_center() + vec2(2.5, 0.0)), [ViewportCommand::Close], "3 points around");
        assert_eq!(named_buttons(mac, false), ["Minimize", "Maximize", "Close"]);
        assert_eq!(named_buttons(mac, true), ["Minimize", "Restore", "Close"]);
    }

    /// YGG-346: the Windows-style layout's buttons are 46 points wide side by side, the strip's height; a strip that ends near
    /// the window's top right corner (an app's margin) has them moved into the corner, one further in keeps them where it put
    /// them.
    #[test]
    fn the_windows_buttons_are_46_points_wide_and_sit_in_the_corner() {
        assert_eq!(width(DesktopLayout::Windows), 138.0);
        let rects = |cells: [Rect; 3]| cells.map(|r| (r.left(), r.top(), r.right(), r.bottom()));
        // 12 points from the right edge and 6 from the top: into the corner, down to the strip's bottom
        let area = Rect::from_min_max(pos2(750.0, 6.0), pos2(888.0, 36.0));
        assert_eq!(
            rects(windows_cells(area, SCREEN, ButtonSide::Right)),
            [(762.0, 0.0, 808.0, 36.0), (808.0, 0.0, 854.0, 36.0), (854.0, 0.0, 900.0, 36.0)]
        );
        // further in (a strip lower down, or one with more room after it): where the strip put them
        let area = Rect::from_min_max(pos2(500.0, 100.0), pos2(638.0, 130.0));
        assert_eq!(
            rects(windows_cells(area, SCREEN, ButtonSide::Right)),
            [(500.0, 100.0, 546.0, 130.0), (546.0, 100.0, 592.0, 130.0), (592.0, 100.0, 638.0, 130.0)]
        );
        let area = Rect::from_min_max(pos2(745.0, 17.0), pos2(883.0, 47.0));
        assert_eq!(windows_cells(area, SCREEN, ButtonSide::Right)[2], area.with_min_x(837.0), "17 points from each edge: left as it is");
        let past = Rect::from_min_max(pos2(766.0, 4.0), pos2(904.0, 34.0));
        assert_eq!(
            windows_cells(past, SCREEN, ButtonSide::Right)[2],
            Rect::from_min_max(pos2(854.0, 0.0), pos2(900.0, 34.0)),
            "4 points past the edge: on it"
        );
        let narrow = Rect::from_min_max(pos2(810.0, 4.0), pos2(948.0, 34.0));
        assert_eq!(
            windows_cells(narrow, SCREEN, ButtonSide::Right).map(|r| r.left()),
            [762.0, 808.0, 854.0],
            "a strip too long: still in the corner"
        );
        // the window's resize edges keep a press while it can be resized: the outer 6 points (22 for a finger) of a corner
        // button, and egui's 5 points of reach around a widget
        let corner = Rect::from_min_max(pos2(854.0, 0.0), pos2(900.0, 36.0));
        assert_eq!(hit_rect(corner, SCREEN, true, false, 5.0), Rect::from_min_max(pos2(854.0, 11.0), pos2(889.0, 36.0)));
        assert_eq!(hit_rect(corner, SCREEN, true, true, 5.0), Rect::from_min_max(pos2(854.0, 11.0), pos2(873.0, 36.0)));
        assert_eq!(hit_rect(corner, SCREEN, false, false, 5.0), corner, "maximized: all of it");
    }

    /// The Windows-style buttons in a strip laid out as the apps do: each click asks what it says, Restore while maximized; the
    /// corner pixel closes a maximized window, and is the resize edge's while the window floats; the room the buttons moved
    /// away from still moves the window; and screen readers get three named buttons.
    #[test]
    fn the_windows_buttons_take_clicks_where_they_are_drawn() {
        let win = DesktopLayout::Windows;
        assert_eq!(click(win, false, None, pos2(785.0, 18.0)), [ViewportCommand::Minimized(true)]);
        assert_eq!(click(win, false, None, pos2(831.0, 18.0)), [ViewportCommand::Maximized(true)]);
        assert_eq!(click(win, true, None, pos2(831.0, 18.0)), [ViewportCommand::Maximized(false)], "restore");
        assert_eq!(click(win, false, None, pos2(877.0, 18.0)), [ViewportCommand::Close]);
        assert_eq!(click(win, false, None, pos2(762.5, 35.5)), [ViewportCommand::Minimized(true)], "the cell's bottom left");
        assert!(click(win, false, None, pos2(899.0, 1.0)).is_empty(), "the corner of a floating window is its resize edge");
        assert!(click(win, false, None, pos2(877.0, 5.0)).is_empty(), "so is its top edge");
        assert_eq!(click(win, false, None, pos2(877.0, 6.0)), [ViewportCommand::Close], "just below it: close");
        assert_eq!(click(win, true, None, pos2(899.0, 1.0)), [ViewportCommand::Close], "a maximized window's corner closes it");
        assert_eq!(click(win, true, None, pos2(820.0, 2.0)), [ViewportCommand::Maximized(false)], "above the strip's own room");
        // the room the buttons moved out of (12 points, as at the end of Settings' strip): a press and a drag move the window
        let area = Rect::from_min_max(pos2(750.0, 6.0), pos2(888.0, 36.0));
        let (from, to) = (pos2(755.0, 20.0), pos2(775.0, 20.0));
        let dragged = commands(
            win,
            false,
            Some(area),
            vec![
                vec![egui::Event::PointerMoved(from)],
                vec![button(from, true)],
                vec![egui::Event::PointerMoved(to)],
                vec![egui::Event::PointerMoved(to)],
            ],
        );
        assert!(dragged.contains(&ViewportCommand::StartDrag), "{dragged:?}");
        assert_eq!(named_buttons(win, false), ["Minimize", "Maximize", "Close"]);
        assert_eq!(named_buttons(win, true), ["Minimize", "Restore", "Close"]);
    }

    /// YGG-749: a strip that begins with the buttons has close in the window's corner, then minimize and maximize; what stands in
    /// it comes after them and its end draws none. The lights are as far from the window's edge
    /// whatever the strip's margin; the Windows-style ones are on it.
    #[test]
    fn a_strip_that_begins_with_the_buttons_has_them_at_the_left() {
        use egui::accesskit::Role::Button;
        let pal = crate::theme::palette(true);
        let draw = |ctx: &egui::Context, layout: DesktopLayout, margin: i8, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(SCREEN), events, focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let margin = egui::Margin { left: margin, right: 12, top: 6, bottom: 0 };
                egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(margin)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        start_at(ui, &pal, layout, ButtonSide::Left, None);
                        let _ = ui.button("Menu");
                        assert_eq!(end_width(ui), 0.0);
                        strip_end(ui, &pal);
                    });
                });
                outline(ui.ctx(), &pal);
            });
            out.textures_delta.clear();
            out
        };
        for (layout, close, minimize, maximize) in [(DesktopLayout::MacOs, 19.5, 40.5, 61.5), (DesktopLayout::Windows, 23.0, 69.0, 115.0)] {
            for margin in [8, 28] {
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                draw(&ctx, layout, margin, vec![]);
                let nodes = draw(&ctx, layout, margin, vec![]).platform_output.accesskit_update.unwrap().nodes;
                assert_eq!(nodes.iter().filter(|(_, n)| n.role() == Button).count(), 4, "{layout:?}: each once");
                let menu = nodes.iter().find(|(_, n)| n.label() == Some("Menu")).unwrap().1.bounds().unwrap();
                let end = if layout == DesktopLayout::MacOs { 73.0 } else { 138.0 };
                assert!(menu.x0 >= end + 6.0 && menu.x0 < end + 20.0, "{layout:?}, {margin}: the menu at {}", menu.x0);
                let click = |x: f32| {
                    let at = pos2(x, 21.0);
                    let mut asked = vec![];
                    for events in [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)]] {
                        asked.extend(draw(&ctx, layout, margin, events).viewport_output[&egui::ViewportId::ROOT].commands.clone());
                    }
                    asked
                };
                assert_eq!(click(close), [ViewportCommand::Close], "{layout:?}, {margin}");
                assert_eq!(click(minimize), [ViewportCommand::Minimized(true)]);
                assert_eq!(click(maximize), [ViewportCommand::Maximized(true)]);
                assert_eq!(click(870.0), [], "nothing at the right");
            }
        }
        // at the right a strip's beginning takes no room
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let at = ui.cursor();
            start_at(ui, &pal, DesktopLayout::MacOs, ButtonSide::Right, None);
            assert_eq!((ui.cursor(), end_width(ui)), (at, controls_width()));
        });
        out.textures_delta.clear();
    }

    /// One picture that sees a press and what the pointer did since: the edge it went down on resizes the window, wherever it is by
    /// then, and one that went down inside does not.
    #[test]
    fn a_press_is_for_the_edge_it_went_down_on() {
        let edge = |from: Pos2, to: Pos2| {
            let ctx = egui::Context::default();
            let events = vec![egui::Event::PointerMoved(from), button(from, true), egui::Event::PointerMoved(to)];
            let input = egui::RawInput { screen_rect: Some(SCREEN), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| resize_edges(ui.ctx()));
            out.textures_delta.clear();
            let asked = out.viewport_output[&egui::ViewportId::ROOT].commands.clone();
            asked.into_iter().filter(|c| matches!(c, ViewportCommand::BeginResize(_))).collect::<Vec<_>>()
        };
        let (left, inside) = (pos2(2.0, 300.0), pos2(80.0, 300.0));
        assert_eq!(edge(left, left), [ViewportCommand::BeginResize(ResizeDirection::West)]);
        assert_eq!(edge(left, inside), [ViewportCommand::BeginResize(ResizeDirection::West)], "moved on since");
        assert_eq!(edge(inside, left), [], "pressed inside");
    }

    /// The glyphs: a 10-point line, a 10-point square, or for restore an 8-point square with the corner of one behind it, and an
    /// X; on whole pixels, the lines through the middle of a pixel.
    #[test]
    fn the_windows_glyphs_are_a_line_a_square_two_squares_and_an_x() {
        let ink = Color32::WHITE;
        let c = pos2(785.0, 18.0);
        let segment = |s: &Shape| match s {
            Shape::LineSegment { points, .. } => *points,
            other => panic!("not a line: {other:?}"),
        };
        let rect = |s: &Shape| match s {
            Shape::Rect(r) => r.rect,
            other => panic!("not a square: {other:?}"),
        };
        let min = glyph(0, false, c, 1.0, ink);
        assert_eq!(min.len(), 1);
        assert_eq!(segment(&min[0]), [pos2(780.0, 18.5), pos2(790.0, 18.5)]);
        let max = glyph(1, false, c, 1.0, ink);
        assert_eq!(max.len(), 1);
        assert_eq!(rect(&max[0]), Rect::from_min_max(pos2(780.0, 13.0), pos2(790.0, 23.0)));
        let restore = glyph(1, true, c, 1.0, ink);
        assert_eq!(restore.len(), 2, "two squares");
        assert_eq!(rect(&restore[0]), Rect::from_min_max(pos2(780.0, 15.0), pos2(788.0, 23.0)));
        match &restore[1] {
            Shape::Path(p) => {
                assert_eq!(p.points.first(), Some(&pos2(782.5, 15.0)));
                assert!(p.points.iter().all(|q| q.x > 782.0 && q.y < 21.0), "behind: up and to the right, {:?}", p.points);
            }
            other => panic!("not the square behind: {other:?}"),
        }
        let close = glyph(2, false, c, 1.0, ink);
        assert_eq!(
            close.iter().map(segment).collect::<Vec<_>>(),
            [[pos2(780.0, 13.0), pos2(790.0, 23.0)], [pos2(780.0, 23.0), pos2(790.0, 13.0)]]
        );
        // at 150 % the square is 15 pixels on whole pixels
        let r = rect(&glyph(1, false, pos2(785.3, 18.3), 1.5, ink)[0]);
        assert!(((r.left() * 1.5).fract(), (r.top() * 1.5).fract()) == (0.0, 0.0) && r.width() == 10.0, "{r:?}");
    }

    /// Hover and press: a faint grey (white on a dark palette, black on a light one), a little more while pressed; close red
    /// with a white glyph, darker while pressed. Nothing behind a button at rest; its glyph in the palette's text colour,
    /// dimmed while the window is in the background.
    #[test]
    fn the_windows_buttons_light_up_as_windows_11s_do() {
        let (dark, light) = (crate::theme::palette(true), crate::theme::palette(false));
        assert_eq!(windows_look(false, &dark, false, false, true), (None, dark.text));
        assert_eq!(windows_look(false, &dark, false, false, false), (None, dark.dim), "in the background");
        assert_eq!(windows_look(false, &dark, true, false, true), (Some(Color32::from_white_alpha(20)), dark.text));
        assert_eq!(windows_look(false, &dark, true, true, true), (Some(Color32::from_white_alpha(31)), dark.text));
        assert_eq!(windows_look(false, &light, true, false, true), (Some(Color32::from_black_alpha(15)), light.text));
        assert_eq!(windows_look(false, &light, true, true, true), (Some(Color32::from_black_alpha(26)), light.text));
        assert_eq!(windows_look(true, &light, true, false, true), (Some(Color32::from_rgb(0xc4, 0x2b, 0x1c)), Color32::WHITE));
        assert_eq!(windows_look(true, &dark, true, true, true), (Some(CLOSE_RED_PRESSED), Color32::WHITE));
        assert_eq!(windows_look(true, &light, false, false, true), (None, light.text), "close at rest: no red");
    }

    /// The layout read from panel.conf decides the buttons and the room they take; a change is reported once.
    #[test]
    fn the_layout_decides_the_buttons() {
        let cell = AtomicBool::new(false);
        assert!(swap_layout(&cell, DesktopLayout::Windows), "macOS-style to Windows-style: a change");
        assert!(!swap_layout(&cell, DesktopLayout::Windows), "the same again: none");
        assert!(swap_layout(&cell, DesktopLayout::MacOs));
        assert_eq!(controls_width(), width(layout()));
    }
}
