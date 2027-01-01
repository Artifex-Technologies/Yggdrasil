//! Small controls more than one app draws the same way.

use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind};
use yggdrasil_conf::DesktopLayout;

use crate::theme::Palette;

/// An on/off switch (the track in the accent colour when on); its response is marked changed when it was flipped.
///
/// To screen readers it is a switch that says whether it is on. Its name is the row's around it (Settings' `ui::row` names
/// the controls in it after its title, as `egui::Ui::name_inputs` does) or one the caller gives
/// (`Response::labelled_by`, `Response::accessible_name`). Nothing of this is done while no screen reader listens.
pub fn switch(ui: &mut egui::Ui, pal: &Palette, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let state = *on;
    // no name of its own: an empty one would hide the row's
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), state, ""));
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = if *on { pal.accent } else { pal.switch_off() };
    ui.painter().rect_filled(rect, CornerRadius::same(12), track);
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 9.0, if *on { pal.on_accent() } else { Color32::WHITE });
    resp
}

/// A progress bar whose track is seen in the light style too, where egui's is white like the fields.
pub fn progress(ui: &mut egui::Ui, bar: egui::ProgressBar) -> egui::Response {
    ui.scope(|ui| {
        let v = ui.visuals_mut();
        if !v.dark_mode {
            v.extreme_bg_color = v.widgets.inactive.bg_fill;
        }
        ui.add(bar)
    })
    .inner
}

/// A text box for a password: it hides what is typed, and keeps no undo history. egui keeps that history with the box's id, also after
/// the box is gone, so Ctrl+Z in one that is shown again would bring an earlier password back, also one for something else.
/// All password boxes are made here (`tests/one_place.rs`).
pub fn password(ui: &mut egui::Ui, field: egui::TextEdit<'_>) -> egui::Response {
    let resp = ui.add(field.password(true));
    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
        state.clear_undoer();
    }
    resp
}

/// A glyph `icon_button` draws as lines, so it needs no font that has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    /// › (a closed part)
    ChevronRight,
    /// ⌄ (an open part)
    ChevronDown,
    ArrowUp,
    ArrowDown,
    /// ×
    Close,
    /// ⓘ (more about what it stands beside), in the accent colour, as beside a network in Settings
    Info,
}

/// A small square button with a glyph (`Glyph`), as in a find box: no frame until hovered, the accent ring while it has the
/// keyboard, dimmed when the `Ui` is disabled (`Ui::add_enabled_ui`). To screen readers a button named `name`; `hover` is its
/// tooltip (name the shortcut there). Enter or Space press it when it has the keyboard, as any egui button.
pub fn icon_button(ui: &mut egui::Ui, pal: &Palette, glyph: Glyph, name: &str, hover: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    let p = ui.painter();
    if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        p.rect_filled(rect, CornerRadius::same(4), pal.hover);
    }
    if resp.has_focus() {
        p.rect_stroke(rect, CornerRadius::same(4), crate::focus::stroke(pal), StrokeKind::Inside);
    }
    let ink = Stroke::new(1.5, if enabled { pal.text } else { pal.dim.gamma_multiply(0.6) });
    let c = rect.center();
    let r = 4.5;
    if glyph == Glyph::Info {
        let color = if enabled { pal.accent } else { ink.color };
        p.circle_stroke(c, 7.5, Stroke::new(1.4, color));
        p.circle_filled(pos2(c.x, c.y - 3.4), 1.1, color);
        p.line_segment([pos2(c.x, c.y - 0.8), pos2(c.x, c.y + 3.9)], Stroke::new(1.6, color));
    }
    let lines: &[[egui::Vec2; 2]] = match glyph {
        Glyph::ChevronRight => &[[vec2(-2.0, -r), vec2(2.5, 0.0)], [vec2(2.5, 0.0), vec2(-2.0, r)]],
        Glyph::ChevronDown => &[[vec2(-r, -2.0), vec2(0.0, 2.5)], [vec2(0.0, 2.5), vec2(r, -2.0)]],
        Glyph::ArrowUp => &[[vec2(0.0, r), vec2(0.0, -r)], [vec2(-r, -0.5), vec2(0.0, -r)], [vec2(0.0, -r), vec2(r, -0.5)]],
        Glyph::ArrowDown => &[[vec2(0.0, -r), vec2(0.0, r)], [vec2(-r, 0.5), vec2(0.0, r)], [vec2(0.0, r), vec2(r, 0.5)]],
        Glyph::Info => &[],
        Glyph::Close => &[[vec2(-r, -r), vec2(r, r)], [vec2(-r, r), vec2(r, -r)]],
    };
    for [a, b] in lines {
        p.line_segment([pos2(c.x + a.x, c.y + a.y), pos2(c.x + b.x, c.y + b.y)], ink);
    }
    resp.on_hover_text(hover)
}

/// The desktop's two layouts as Settings > Appearance and the installer offer them: each with its name and what it has.
pub const LAYOUTS: [(DesktopLayout, &str, &str); 2] =
    [(DesktopLayout::MacOs, "macOS-style", "Top bar and dock"), (DesktopLayout::Windows, "Windows-style", "Taskbar")];

/// A layout's card in `layout_choice`, for an app that gives it the keyboard.
pub fn layout_card(layout: DesktopLayout) -> egui::Id {
    egui::Id::unique(("layout-card", layout.as_str()))
}

/// The layout choice: a card for each layout with a small picture of it, its name and what it has, the one in use outlined in
/// the accent; one under the other where there is no room for them beside each other. Returns the layout clicked when it is not
/// the one in use. To screen readers each card is a radio button named after its layout, checked when in use.
pub fn layout_choice(ui: &mut egui::Ui, pal: &Palette, current: DesktopLayout) -> Option<DesktopLayout> {
    const SIZE: egui::Vec2 = vec2(172.0, 150.0);
    const GAP: f32 = 12.0;
    let mut out = None;
    let cards = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        for (layout, name, what) in LAYOUTS {
            let on = layout == current;
            let (rect, _) = ui.allocate_exact_size(SIZE, Sense::hover());
            let resp = ui.interact(rect, layout_card(layout), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, name));
            let p = ui.painter();
            let fill = if resp.hovered() && !on { pal.hover } else { pal.field };
            p.rect_filled(rect, CornerRadius::same(10), fill);
            let edge = if on { Stroke::new(2.0, pal.accent) } else { Stroke::new(1.0, pal.border) };
            p.rect_stroke(rect, CornerRadius::same(10), edge, StrokeKind::Inside);
            let pic = Rect::from_min_size(rect.min + vec2(14.0, 12.0), vec2(rect.width() - 28.0, 86.0));
            layout_picture(p, pic, layout, pal);
            let font = |size: f32| egui::FontId::proportional(size);
            p.text(pos2(rect.center().x, pic.bottom() + 16.0), egui::Align2::CENTER_CENTER, name, font(14.0), pal.text);
            p.text(pos2(rect.center().x, pic.bottom() + 34.0), egui::Align2::CENTER_CENTER, what, font(12.0), pal.dim);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !on {
                out = Some(layout);
            }
        }
    };
    if ui.available_width() < 2.0 * SIZE.x + GAP {
        ui.vertical(cards);
    } else {
        ui.horizontal(cards);
    }
    out
}

/// A small picture of a layout in `r`: a screen with a window on it, and the top bar and the dock, or the taskbar with its start
/// button and apps in the middle and the status and the clock at its right end.
fn layout_picture(p: &egui::Painter, r: Rect, layout: DesktopLayout, pal: &Palette) {
    let wallpaper = pal.bg.lerp_to_gamma(pal.accent, 0.35);
    p.rect_filled(r, CornerRadius::same(6), wallpaper);
    let shelf = pal.field.lerp_to_gamma(pal.text, 0.12);
    let mark = pal.text.gamma_multiply(0.7);
    // a window in the middle
    let win = Rect::from_center_size(r.center() - vec2(0.0, 4.0), vec2(r.width() * 0.5, r.height() * 0.42));
    p.rect_filled(win, CornerRadius::same(3), pal.field);
    p.rect_filled(Rect::from_min_size(win.min, vec2(win.width(), 6.0)), CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, shelf);
    // the apps: the first (the start button on the taskbar) in the accent
    let apps = |at: egui::Pos2, n: usize, start: bool| {
        for i in 0..n {
            let c = if i == 0 && start { pal.accent } else { mark };
            p.rect_filled(Rect::from_min_size(at + vec2(i as f32 * 9.0, 0.0), vec2(6.0, 6.0)), CornerRadius::same(2), c);
        }
    };
    match layout {
        DesktopLayout::MacOs => {
            p.rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 7.0)), CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, shelf);
            p.rect_filled(Rect::from_min_size(r.min + vec2(6.0, 2.5), vec2(5.0, 2.0)), CornerRadius::ZERO, mark);
            p.rect_filled(Rect::from_min_size(pos2(r.right() - 16.0, r.top() + 2.5), vec2(10.0, 2.0)), CornerRadius::ZERO, mark);
            let dock = Rect::from_center_size(pos2(r.center().x, r.bottom() - 9.0), vec2(5.0 * 9.0 + 7.0, 12.0));
            p.rect_filled(dock, CornerRadius::same(4), shelf);
            apps(dock.min + vec2(4.5, 3.0), 5, false);
        }
        DesktopLayout::Windows => {
            let bar = Rect::from_min_size(pos2(r.left(), r.bottom() - 12.0), vec2(r.width(), 12.0));
            p.rect_filled(bar, CornerRadius { nw: 0, ne: 0, sw: 6, se: 6 }, shelf);
            apps(pos2(r.center().x - 2.5 * 9.0 + 1.5, bar.top() + 3.0), 5, true);
            p.rect_filled(Rect::from_min_size(pos2(r.right() - 30.0, bar.top() + 5.0), vec2(9.0, 2.0)), CornerRadius::ZERO, mark);
            p.rect_filled(Rect::from_min_size(pos2(r.right() - 16.0, bar.top() + 4.0), vec2(10.0, 4.0)), CornerRadius::ZERO, mark);
        }
    }
    p.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, pal.border), StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accessibility tree of one frame of `draw`, as a screen reader would get it (AccessKit on).
    fn tree(ctx: &egui::Context, draw: impl FnMut(&mut egui::Ui)) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
        ctx.enable_accesskit();
        let mut draw = draw;
        let mut out = ctx.run_ui(Default::default(), |ui| draw(ui));
        out.textures_delta.clear();
        out.platform_output.accesskit_update.expect("AccessKit is on").nodes
    }

    #[test]
    fn a_switch_is_a_named_switch_with_its_state() {
        let ctx = egui::Context::default();
        let pal = crate::theme::palette(true);
        for on in [false, true] {
            let mut v = on;
            let nodes = tree(&ctx, |ui| {
                ui.name_inputs("Night Light", |ui| switch(ui, &pal, &mut v));
            });
            let sw: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Switch).collect();
            assert_eq!(sw.len(), 1, "one switch");
            let n = &sw[0].1;
            assert_eq!(n.label(), Some("Night Light"), "named after the row");
            let want = if on { egui::accesskit::Toggled::True } else { egui::accesskit::Toggled::False };
            assert_eq!(n.toggled(), Some(want), "on or off");
            assert!(n.supports_action(egui::accesskit::Action::Click), "a reader can flip it");
        }
    }

    /// An icon button is a button named for screen readers, disabled in a disabled `Ui`, and Enter presses it when it has the
    /// keyboard.
    #[test]
    fn an_icon_button_is_a_named_button_the_keyboard_presses() {
        let ctx = egui::Context::default();
        let pal = crate::theme::palette(true);
        let nodes = tree(&ctx, |ui| {
            icon_button(ui, &pal, Glyph::ArrowDown, "Next match", "Next match (Enter)");
            ui.add_enabled_ui(false, |ui| icon_button(ui, &pal, Glyph::ArrowUp, "Previous match", "Previous match (Shift+Enter)"));
        });
        let buttons: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).map(|(_, n)| n).collect();
        let named: Vec<_> = buttons.iter().map(|n| (n.label(), n.is_disabled())).collect();
        assert!(named.contains(&(Some("Next match"), false)), "{named:?}");
        assert!(named.contains(&(Some("Previous match"), true)), "{named:?}");
        let mut pressed = 0;
        for events in [
            vec![],
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                let r = icon_button(ui, &pal, Glyph::Close, "Close", "Close (Escape)");
                r.request_focus();
                pressed += r.clicked() as usize;
            });
            out.textures_delta.clear();
        }
        assert_eq!(pressed, 1);
    }

    /// The layout choice: a radio button for each layout, named after it, the one in use checked; a click on the other one
    /// chooses it, one on the layout in use nothing.
    #[test]
    fn the_layout_choice_is_two_named_radio_buttons() {
        let ctx = egui::Context::default();
        let pal = crate::theme::palette(true);
        let nodes = tree(&ctx, |ui| {
            layout_choice(ui, &pal, DesktopLayout::Windows);
        });
        let radios: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::RadioButton).map(|(_, n)| n).collect();
        let mut named: Vec<_> = radios.iter().map(|n| (n.label(), n.toggled())).collect();
        named.sort_by_key(|(l, _)| l.map(str::to_lowercase));
        use egui::accesskit::Toggled;
        assert_eq!(named, [(Some("macOS-style"), Some(Toggled::False)), (Some("Windows-style"), Some(Toggled::True))]);
        assert!(radios.iter().all(|n| n.supports_action(egui::accesskit::Action::Click)), "a reader can choose either");
        // a click on each card, a press and a release in frames of their own (after one that moves the pointer there)
        let click = |ctx: &egui::Context, at: egui::Pos2, current: DesktopLayout| {
            let mut got = None;
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
                let input = egui::RawInput { events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    if let Some(l) = layout_choice(ui, &pal, current) {
                        got = Some(l);
                    }
                });
                out.textures_delta.clear();
            }
            got
        };
        let ctx = egui::Context::default();
        // the cards from the panel's top left: the first at x 0..172, the second 12 points after it
        assert_eq!(click(&ctx, egui::pos2(270.0, 60.0), DesktopLayout::MacOs), Some(DesktopLayout::Windows));
        assert_eq!(click(&ctx, egui::pos2(80.0, 60.0), DesktopLayout::Windows), Some(DesktopLayout::MacOs));
        assert_eq!(click(&ctx, egui::pos2(80.0, 60.0), DesktopLayout::MacOs), None, "the layout in use: nothing to change");
    }

    #[test]
    fn without_a_reader_nothing_is_built() {
        let ctx = egui::Context::default();
        let pal = crate::theme::palette(true);
        let mut v = true;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.name_inputs("Night Light", |ui| switch(ui, &pal, &mut v));
        });
        out.textures_delta.clear();
        assert!(out.platform_output.accesskit_update.is_none(), "no tree while no screen reader listens");
    }
}
