//! GNOME-style building blocks: rounded groups of rows ("boxed lists"), a row with a title,
//! an optional subtitle and a control on the right, a toggle switch, and a segmented choice.

use eframe::egui::{self, vec2, Color32, CornerRadius, Margin, RichText, Sense, Stroke};
use yggdrasil_ui::theme::Palette;

/// A titled group of rows on a raised, rounded card.
pub fn group(ui: &mut egui::Ui, pal: &Palette, title: Option<&str>, add: impl FnOnce(&mut egui::Ui)) {
    if let Some(t) = title {
        ui.add_space(14.0);
        ui.label(RichText::new(t).strong().color(pal.dim));
        ui.add_space(4.0);
    } else {
        ui.add_space(10.0);
    }
    egui::Frame::new()
        .fill(pal.field)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 6))
        .show(ui, |ui| {
            // Fill the column but never more: the frame's own margin and stroke come on top.
            ui.set_width((ui.available_width() - 2.0).max(0.0));
            add(ui);
        });
}

/// A small grey note under a card, as a tablet's settings explain a card in a line under it.
pub fn footnote(ui: &mut egui::Ui, pal: &Palette, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(pal.dim)).wrap());
    });
}

/// One row: title (and subtitle) on the left, `control` on the right. The control is laid out
/// first and the text wraps in the space left, so narrow windows never overlap the two. Rows
/// after the first in a group get a hairline above them. Screen readers hear a control in it that has no name of its own (a
/// switch, a slider, a drop-down) named after the title (`egui::Ui::name_inputs`: nothing is done while none listens).
pub fn row(ui: &mut egui::Ui, pal: &Palette, first: bool, title: &str, subtitle: Option<&str>, control: impl FnOnce(&mut egui::Ui)) {
    row_with(
        ui,
        pal,
        first,
        |ui| {
            ui.add(egui::Label::new(RichText::new(title).size(14.0)).wrap());
        },
        subtitle,
        |ui| ui.name_inputs(title, control),
    );
}

/// To screen readers, `resp` (a row's click target, or its clicked title) is a button named `name` that opens a page, with
/// `about` (the row's grey line) as its description. Nothing is done while no screen reader listens.
pub fn opens_page(resp: &egui::Response, name: &str, about: Option<&str>) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, resp.enabled(), name));
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        // a clicked title label had its text (and the ›) as its value
        node.clear_value();
        if let Some(a) = about {
            node.set_description(a);
        }
    });
}

/// The › at the end of a row that opens a page: only a picture of where the row leads, so screen readers skip it (the row is
/// a button to them, `opens_page`).
pub fn chevron(ui: &mut egui::Ui, pal: &Palette) {
    let r = ui.label(RichText::new("\u{203a}").size(20.0).color(pal.dim));
    ui.ctx().accesskit_node_builder(r.id, |node| node.set_hidden());
}

/// A row whose title opens a page of its own (a › after it; underlined, with a hand, on hover); the control on the right works
/// as in `row`. True when the title was clicked.
pub fn link_row(
    ui: &mut egui::Ui,
    pal: &Palette,
    first: bool,
    title: &str,
    subtitle: Option<&str>,
    control: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut clicked = false;
    row_with(
        ui,
        pal,
        first,
        |ui| {
            let r = ui.add(egui::Label::new(RichText::new(format!("{title}  \u{203a}")).size(14.0)).sense(Sense::click()));
            opens_page(&r, title, subtitle);
            if r.hovered() {
                ui.painter().hline(r.rect.x_range(), r.rect.bottom(), Stroke::new(1.0, pal.text));
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            clicked = r.clicked();
        },
        subtitle,
        control,
    );
    clicked
}

/// A row with anything as its title (a text box, for a name the person types), laid out as `row`.
pub fn row_with(
    ui: &mut egui::Ui,
    pal: &Palette,
    first: bool,
    title: impl FnOnce(&mut egui::Ui),
    subtitle: Option<&str>,
    control: impl FnOnce(&mut egui::Ui),
) {
    if !first {
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.left()..=r.right(), r.top(), Stroke::new(1.0, pal.border));
    }
    let min_h = if subtitle.is_some() { 50.0 } else { 40.0 };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), min_h), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.set_min_height(min_h);
        control(ui);
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.add_space(if subtitle.is_some() { 6.0 } else { 10.0 });
            title(ui);
            if let Some(s) = subtitle {
                ui.add(egui::Label::new(RichText::new(s).size(12.0).color(pal.dim)).wrap());
            }
            ui.add_space(6.0);
        });
    });
}

/// Wi-Fi strength as four rising bars (0-100), the lit ones in the text colour.
pub fn signal_bars(ui: &mut egui::Ui, pal: &Palette, signal: u8) {
    let (rect, _) = ui.allocate_exact_size(vec2(22.0, 18.0), Sense::hover());
    let lit = match signal {
        0..=25 => 1,
        26..=50 => 2,
        51..=75 => 3,
        _ => 4,
    };
    for i in 0..4 {
        let h = 5.0 + 4.0 * i as f32;
        let x = rect.left() + 1.0 + 5.0 * i as f32;
        let bar = egui::Rect::from_min_max(egui::pos2(x, rect.bottom() - h), egui::pos2(x + 3.0, rect.bottom()));
        ui.painter().rect_filled(bar, CornerRadius::same(1), if i < lit { pal.text } else { pal.hover });
    }
}

/// What was clicked on a Wi-Fi network's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetClick {
    None,
    /// The row itself (join it, or open it when there is nothing to join).
    Row,
    /// Its (i): the network's own page.
    Info,
}

/// A Wi-Fi network's row, as on a phone: a check mark when this computer is on it, the name (and a line under it), then on the
/// right a padlock when it is secured, the signal bars and an (i). The whole row is one button; the (i) is a button of its own
/// on top of it (for the pointer, Tab and screen readers alike), named "NAME details".
#[allow(clippy::too_many_arguments)]
pub fn net_row(
    ui: &mut egui::Ui,
    pal: &Palette,
    first: bool,
    check: bool,
    title: &str,
    subtitle: Option<&str>,
    lock: bool,
    signal: Option<u8>,
) -> NetClick {
    let bg = ui.painter().add(egui::Shape::Noop);
    let id = ui.next_auto_id();
    let mut info = egui::Rect::NOTHING;
    let r = ui.scope(|ui| {
        let title_ui = |ui: &mut egui::Ui| {
            ui.horizontal(|ui| {
                if check {
                    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    crate::icons::paint(ui.painter(), rect, crate::icons::Icon::Check, pal.accent);
                    ui.add_space(2.0);
                }
                ui.add(egui::Label::new(RichText::new(title).size(14.0)).wrap());
            });
        };
        row_with(ui, pal, first, title_ui, subtitle, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            info = rect;
            ui.add_space(6.0);
            match signal {
                Some(s) => signal_bars(ui, pal, s),
                None => {
                    ui.allocate_exact_size(vec2(22.0, 18.0), Sense::hover());
                }
            }
            ui.add_space(4.0);
            let (l, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            if lock {
                crate::icons::paint(ui.painter(), l, crate::icons::Icon::Lock, pal.text.gamma_multiply(0.75));
            }
        });
    });
    let resp = ui.interact(r.response.rect, id.with("net"), Sense::click());
    let info_resp = info_button_over(ui, &resp, info, id, title, subtitle);
    if resp.hovered() {
        let mut hl = r.response.rect.expand2(vec2(6.0, 0.0));
        hl.min.y += if first { 3.0 } else { 4.0 };
        hl.max.y -= 3.0;
        ui.painter().set(bg, egui::Shape::rect_filled(hl, CornerRadius::same(8), pal.hover));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if info_resp.hovered() {
        ui.painter().circle_filled(info.center(), 13.0, pal.hover);
    }
    crate::icons::paint(ui.painter(), info.shrink(3.0), crate::icons::Icon::Info, pal.accent);
    clicked(&resp, Some(&info_resp))
}

/// A row's (i): a button of its own over the row's (`row`, the whole row), registered after it so that it is on top and takes
/// its own clicks. Screen readers hear the row as a button named `title` (described by `about`) and the (i) as "TITLE details".
fn info_button_over(
    ui: &mut egui::Ui,
    row: &egui::Response,
    info: egui::Rect,
    id: egui::Id,
    title: &str,
    about: Option<&str>,
) -> egui::Response {
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
    if let Some(a) = about {
        row.ctx.accesskit_node_builder(row.id, |node| node.set_description(a));
    }
    let resp = ui.interact(info.expand(2.0), id.with("info"), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{title} details")));
    resp
}

/// What a click on a row with an (i) was.
fn clicked(row: &egui::Response, info: Option<&egui::Response>) -> NetClick {
    if info.is_some_and(egui::Response::clicked) {
        NetClick::Info
    } else if row.clicked() {
        NetClick::Row
    } else {
        NetClick::None
    }
}

/// A device's row, as on a phone: its name (and a line under it), a status on the right ("Connected", "Not Connected") and, with
/// `info`, an (i). The whole row is one button (to screen readers named after the device, its status the description); the
/// (i) is a button of its own on top of it, as in `net_row`.
pub fn status_row(
    ui: &mut egui::Ui,
    pal: &Palette,
    first: bool,
    title: &str,
    subtitle: Option<&str>,
    status: &str,
    info_button: bool,
) -> NetClick {
    let bg = ui.painter().add(egui::Shape::Noop);
    let id = ui.next_auto_id();
    let mut info = egui::Rect::NOTHING;
    let r = ui.scope(|ui| {
        row(ui, pal, first, title, subtitle, |ui| {
            if info_button {
                let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                info = rect;
                ui.add_space(6.0);
            }
            ui.label(RichText::new(status).color(pal.dim));
        });
    });
    let resp = ui.interact(r.response.rect, id.with("status"), Sense::click());
    let about = match subtitle {
        Some(s) => format!("{status}. {s}"),
        None => status.to_string(),
    };
    let info_resp = if info_button {
        Some(info_button_over(ui, &resp, info, id, title, Some(&about)))
    } else {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
        resp.ctx.accesskit_node_builder(resp.id, |node| node.set_description(about.as_str()));
        None
    };
    if resp.hovered() {
        let mut hl = r.response.rect.expand2(vec2(6.0, 0.0));
        hl.min.y += if first { 3.0 } else { 4.0 };
        hl.max.y -= 3.0;
        ui.painter().set(bg, egui::Shape::rect_filled(hl, CornerRadius::same(8), pal.hover));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if let Some(i) = &info_resp {
        if i.hovered() {
            ui.painter().circle_filled(info.center(), 13.0, pal.hover);
        }
        crate::icons::paint(ui.painter(), info.shrink(3.0), crate::icons::Icon::Info, pal.accent);
    }
    clicked(&resp, info_resp.as_ref())
}

/// The on/off switch, shared with the other apps (yggdrasil-ui).
pub use yggdrasil_ui::widgets::switch;

/// A row of mutually exclusive buttons; returns the index clicked. To screen readers they are radio buttons named by their
/// words, the chosen one checked.
pub fn segmented(ui: &mut egui::Ui, pal: &Palette, options: &[&str], selected: usize) -> Option<usize> {
    let mut clicked = None;
    let rtl = ui.layout().prefer_right_to_left();
    egui::Frame::new().fill(pal.hover).corner_radius(CornerRadius::same(9)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Rows are laid out right to left, which shows the options mirrored; drawing them last to first reads in the
            // order given. Anywhere else (left to right) they are drawn in order.
            let order: Vec<usize> = if rtl { (0..options.len()).rev().collect() } else { (0..options.len()).collect() };
            for i in order {
                let o = &options[i];
                let sel = i == selected;
                let b = egui::Button::new(RichText::new(*o).color(if sel { pal.on_accent() } else { pal.text }))
                    .fill(if sel { pal.accent } else { Color32::TRANSPARENT })
                    .corner_radius(CornerRadius::same(7))
                    .min_size(vec2(70.0, 26.0));
                let resp = ui.add(b);
                // one of a set to screen readers: a radio button, checked when chosen
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, *o));
                if resp.clicked() && !sel {
                    clicked = Some(i);
                }
            }
        });
    });
    clicked
}

/// A flat button in the accent colour, for the main action of a row.
pub fn action(ui: &mut egui::Ui, pal: &Palette, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(pal.on_accent()))
            .fill(pal.accent)
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(80.0, 28.0)),
    )
}

/// An icon-only button in a row: a hover plate, the shape, and a tooltip.
pub fn icon_button(ui: &mut egui::Ui, pal: &Palette, icon: crate::icons::Icon, tip: &str, enabled: bool, danger: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), if enabled { Sense::click() } else { Sense::hover() });
    // a button to screen readers, named as its tooltip
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    if enabled && resp.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(8),
            if danger { Color32::from_rgba_unmultiplied(220, 60, 70, 40) } else { pal.hover },
        );
    }
    let c = if !enabled {
        pal.dim.gamma_multiply(0.4)
    } else if danger && resp.hovered() {
        Color32::from_rgb(235, 90, 100)
    } else {
        pal.text
    };
    crate::icons::paint(ui.painter(), rect.shrink(6.0), icon, c);
    resp.on_hover_text(tip)
}

/// A quiet button for secondary actions.
pub fn quiet(ui: &mut egui::Ui, pal: &Palette, label: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(label)).fill(pal.hover).corner_radius(CornerRadius::same(8)).min_size(vec2(80.0, 28.0)))
}

/// A 0–100 % slider with a visible track and an accent fill up to the handle.
pub fn slider(ui: &mut egui::Ui, pal: &Palette, value: &mut f32) -> egui::Response {
    slider_range(ui, pal, value, 0.0..=100.0, " %")
}

/// The same for any range and unit.
pub fn slider_range(
    ui: &mut egui::Ui,
    pal: &Palette,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.55).clamp(120.0, 260.0);
        let v = &mut ui.style_mut().visuals;
        v.widgets.inactive.bg_fill = pal.hover;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text);
        v.widgets.hovered.bg_fill = pal.hover;
        v.selection.bg_fill = pal.accent;
        ui.add(egui::Slider::new(value, range).trailing_fill(true).show_value(true).suffix(suffix.to_string()).fixed_decimals(0))
    })
    .inner
}

pub fn gib(bytes: u64) -> String {
    let g = bytes as f64 / 1e9;
    if g >= 1000.0 {
        format!("{:.1} TB", g / 1000.0)
    } else {
        format!("{g:.0} GB")
    }
}

/// A row that opens a page: the whole row is the button, with a `>` at the end. `extra` draws anything between the text and the `>`.
/// Returns true when it was clicked. To screen readers the row is a button named `title`, described by `subtitle`.
pub fn nav_row(
    ui: &mut egui::Ui,
    pal: &Palette,
    first: bool,
    title: &str,
    subtitle: Option<&str>,
    extra: impl FnOnce(&mut egui::Ui),
) -> bool {
    nav_row_with(
        ui,
        pal,
        first,
        title,
        |ui| {
            ui.add(egui::Label::new(RichText::new(title).size(14.0)).wrap());
        },
        subtitle,
        extra,
    )
}

/// The same with a title drawn by `title` (more than one line of text, or text in a font of its own); `name` is the button's
/// name to screen readers.
pub fn nav_row_with(
    ui: &mut egui::Ui,
    pal: &Palette,
    first: bool,
    name: &str,
    title: impl FnOnce(&mut egui::Ui),
    subtitle: Option<&str>,
    extra: impl FnOnce(&mut egui::Ui),
) -> bool {
    let bg = ui.painter().add(egui::Shape::Noop);
    let id = ui.next_auto_id();
    let r = ui.scope(|ui| {
        row_with(ui, pal, first, title, subtitle, |ui| {
            chevron(ui, pal);
            extra(ui);
        });
    });
    let resp = ui.interact(r.response.rect, id.with("nav"), Sense::click());
    opens_page(&resp, name, subtitle);
    if resp.hovered() {
        // Inside the card with an even gap, clear of the hairline above and the one below.
        let mut hl = r.response.rect.expand2(vec2(6.0, 0.0));
        hl.min.y += if first { 3.0 } else { 4.0 };
        hl.max.y -= 3.0;
        ui.painter().set(bg, egui::Shape::rect_filled(hl, CornerRadius::same(8), pal.hover));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// A text box that can be seen on a card: dark field, hairline border, rounded. `secret` hides what is typed.
pub fn field(ui: &mut egui::Ui, pal: &Palette, text: &mut String, hint: &str, width: f32, secret: bool) -> egui::Response {
    egui::Frame::new()
        .fill(pal.bg)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            // as tall as its text inside this frame (egui gives a text field a button's height at least since 0.37)
            ui.spacing_mut().interact_size.y = 0.0;
            ui.add(egui::TextEdit::singleline(text).password(secret).hint_text(hint).frame(egui::Frame::NONE).desired_width(width))
        })
        .inner
}

/// The colour picker, laid out right to left in a row's control (Peripherals > Lighting, the accent in Appearance): egui's own
/// picker (a saturation and brightness square, a hue slider, the colour beside the one it had), a field that takes a colour as
/// people write one (`yggdrasil_conf::lighting::parse_colour`: `#7c54d6`, `124,84,214`, `hsl(258 62% 59%)` ...) and the
/// `recent` colours to click. `text` is the field's text, which the page keeps between frames.
pub fn colour_picker(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    colour: &mut [u8; 3],
    text: &mut String,
    recent: &[[u8; 3]],
) -> Picked {
    use yggdrasil_conf::lighting::{hex, parse_colour};
    let before = *colour;
    let mut typing = false;
    ui.push_id(salt, |ui| {
        if egui::color_picker::color_edit_button_srgb(ui, colour).on_hover_text("Pick a colour").changed() {
            *text = hex(*colour);
        }
        if text.is_empty() {
            *text = hex(*colour);
        }
        let field = ui.add(egui::TextEdit::singleline(text).desired_width(150.0).hint_text("#7c54d6"));
        // named for what goes in it: egui leaves a text field without a name for screen readers
        field.ctx.accesskit_node_builder(field.id, |node| node.set_label("Colour code"));
        if field.changed() {
            if let Some(c) = parse_colour(text) {
                *colour = c;
            }
        }
        if field.lost_focus() && parse_colour(text).is_none() {
            *text = hex(*colour);
        }
        typing = field.has_focus();
        for c in recent.iter().rev() {
            if swatch(ui, *c, 18.0).on_hover_text(hex(*c)).clicked() {
                *colour = *c;
                *text = hex(*c);
            }
        }
    });
    Picked { changed: *colour != before, typing }
}

/// What the colour picker did in a frame.
pub struct Picked {
    /// The colour changed (on every step of a drag, and of a code being typed: a page that sends the colour somewhere waits
    /// for it to rest).
    pub changed: bool,
    /// The code field has the keyboard: a code still being typed may be a colour already (`#7c5`) without being the one meant.
    pub typing: bool,
}

/// A small square of a colour, to click (to screen readers a button named by its code, `#7c54d6`).
pub fn swatch(ui: &mut egui::Ui, c: [u8; 3], side: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, yggdrasil_conf::lighting::hex(c)));
    ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
    resp
}

/// Driving a page headless in tests: one frame at a time, its texts read back.
#[cfg(test)]
pub mod headless {
    use eframe::egui;

    /// One frame of `draw` in a window of 1100 x 2400 points: the texts drawn, top to bottom, with where they are.
    pub fn frame(ctx: &egui::Context, events: Vec<egui::Event>, draw: impl FnMut(&mut egui::Ui)) -> Vec<(String, egui::Rect)> {
        frame_in(ctx, egui::vec2(1100.0, 2400.0), events, draw)
    }

    /// The same in a window of `size`.
    pub fn frame_in(
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        draw: impl FnMut(&mut egui::Ui),
    ) -> Vec<(String, egui::Rect)> {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() };
        let out = ctx.run_ui(input, draw);
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut texts = vec![];
        for s in &out.shapes {
            walk(&s.shape, &mut texts);
        }
        out.drop_without_applying_deltas();
        texts.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
        texts
    }

    /// The events of a press and a release at `at`, each for a frame of its own (after one that moves the pointer there).
    pub fn click(at: egui::Pos2) -> [Vec<egui::Event>; 3] {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]]
    }

    /// Where the first text that reads `label` is drawn.
    pub fn at(texts: &[(String, egui::Rect)], label: &str) -> egui::Pos2 {
        texts.iter().find(|(t, _)| t == label).unwrap_or_else(|| panic!("{label:?} not drawn: {texts:?}")).1.center()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picker's field: a code typed in any form people write one is the colour; a code that is none changes nothing and
    /// goes back to the colour's own when the field is left.
    #[test]
    fn the_colour_picker_reads_a_code() {
        let ctx = egui::Context::default();
        let (mut colour, mut text, mut changed) = ([0x7c, 0x54, 0xd6], String::new(), false);
        let frame = |events: Vec<egui::Event>, colour: &mut [u8; 3], text: &mut String, changed: &mut bool| {
            headless::frame(&ctx, events, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    *changed |= colour_picker(ui, "test", colour, text, &[[255, 0, 0]]).changed;
                });
            })
        };
        let texts = frame(vec![], &mut colour, &mut text, &mut changed);
        assert_eq!(text, "#7c54d6", "the field starts with the colour's code");
        for events in headless::click(headless::at(&texts, "#7c54d6")) {
            frame(events, &mut colour, &mut text, &mut changed);
        }
        let all =
            egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        frame(vec![all.clone(), egui::Event::Text("hsl(0 100% 50%)".into())], &mut colour, &mut text, &mut changed);
        assert_eq!((colour, changed), ([255, 0, 0], true), "{text}");
        changed = false;
        frame(vec![all, egui::Event::Text("purple-ish".into())], &mut colour, &mut text, &mut changed);
        assert_eq!((colour, changed), ([255, 0, 0], false), "no colour: nothing changes");
        // leaving the field (a click elsewhere) puts the colour's code back
        for events in headless::click(egui::pos2(5.0, 2000.0)) {
            frame(events, &mut colour, &mut text, &mut changed);
        }
        assert_eq!(text, "#ff0000");
    }
}
