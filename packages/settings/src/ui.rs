//! GNOME-style building blocks: rounded groups of rows ("boxed lists"), a row with a title,
//! an optional subtitle and a control on the right, a toggle switch, and a segmented choice.

use eframe::egui::{self, vec2, AtomExt, Color32, CornerRadius, Margin, RichText, Sense, Stroke};
use yggdrasil_ui::smallwin;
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
            // as wide as the page, as the buttons above the cards are (egui has taken the frame's margin and line off already)
            ui.set_width(ui.available_width().max(0.0));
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
/// switch, a slider, a drop-down, a `field`) named after the title (`egui::Ui::name_inputs`: nothing is done while none listens).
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

/// A row with a command to copy: what it does, and under that the command on a line of its own in the code font.
pub fn command_row(ui: &mut egui::Ui, pal: &Palette, does: &str, command: &str) {
    let text = |ui: &mut egui::Ui| {
        ui.add(egui::Label::new(RichText::new(does).size(14.0)).wrap());
        ui.add(egui::Label::new(RichText::new(command).monospace().size(12.5).color(pal.dim)).wrap());
    };
    row_with(ui, pal, false, text, None, |_| {});
}

/// To screen readers, `resp` (a row's click target, or its clicked title) is a button named `name` that opens a page, with
/// `about` (the row's grey line) as its description. Nothing is done while no screen reader listens.
pub fn opens_page(resp: &egui::Response, name: &str, about: Option<&str>) {
    #[cfg(test)]
    headless::opens(resp, name);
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
        |ui| ui.name_inputs(title, control),
    );
    clicked
}

/// The least room a row's text keeps beside its control. With less, the control goes on a line of its own under the text.
const ROW_TEXT: f32 = 180.0;
/// A row this wide (the usual window's) always has its control beside the text.
const ROW_WIDE: f32 = 700.0;

/// The room above and below a row's text, at least.
const AROUND: f32 = 9.0;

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
        // in the middle of the room between two rows, so both have the same around them
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.left()..=r.right(), r.top() - ui.spacing().item_spacing.y / 2.0, Stroke::new(1.0, pal.border));
    }
    // the text stands in the middle of the row: as tall as it was the frame before, else as one line of each; drawn again when
    // it is another height (a line that wraps)
    let text_id = ui.auto_id_with("text");
    let lines = |ui: &egui::Ui| {
        let line = |size: f32| ui.ctx().fonts_mut(|f| f.row_height(&egui::FontId::proportional(size)));
        line(14.0) + subtitle.map_or(0.0, |_| ui.spacing().item_spacing.y + line(12.0))
    };
    let tall: f32 = ui.data(|d| d.get_temp(text_id)).unwrap_or_else(|| lines(ui));
    let min_h = (tall + 2.0 * AROUND).max(40.0);
    let text = |ui: &mut egui::Ui, room: f32| {
        ui.add_space(((room - tall) / 2.0).max(AROUND));
        let from = ui.cursor().top();
        title(ui);
        if let Some(s) = subtitle {
            ui.add(egui::Label::new(RichText::new(s).size(12.0).color(pal.dim)).wrap());
        }
        let now = ui.min_rect().bottom() - from;
        if (now - tall).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(text_id, now));
            ui.ctx().request_discard("a row's text moves");
        }
        // (egui puts its own space before this one)
        ui.add_space((((room - now) / 2.0).max(AROUND) - ui.spacing().item_spacing.y).max(0.0));
    };
    // how wide the control is shows once it is drawn: remembered from the frame before, and this one drawn again when that
    // moves the control
    let room = ui.available_width();
    let id = ui.auto_id_with("control");
    let fits = |control: f32| room >= ROW_WIDE || control <= 0.0 || control + 12.0 + ROW_TEXT <= room;
    let known: f32 = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let control = |ui: &mut egui::Ui| {
        let right = ui.max_rect().right();
        control(ui);
        let mut now = right - ui.min_rect().left();
        // on lines of its own it shows less than its width
        if known > room {
            now = now.max(known);
        }
        if now != known {
            ui.data_mut(|d| d.insert_temp(id, now));
            if fits(now) != fits(known) {
                ui.ctx().request_discard("a row's control moves");
            }
        }
    };
    if fits(known) {
        ui.allocate_ui_with_layout(vec2(room, min_h), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_min_height(min_h);
            control(ui);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| text(ui, min_h));
        });
    } else {
        // (one part of the page, as above: what follows stays the same thing to egui when a row changes)
        ui.scope(|ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| text(ui, 0.0));
            let line = egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(known > room);
            let height = ui.spacing().interact_size.y;
            ui.allocate_ui_with_layout(vec2(room, height), line, control);
        });
        ui.add_space(8.0);
    }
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
        ui.painter().rect_filled(bar, CornerRadius::same(1), if i < lit { pal.text } else { pal.border });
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
    #[cfg(test)]
    headless::opens(&resp, &format!("{title} details"));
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

/// A row of mutually exclusive buttons, in more than one line where they do not fit; returns the index clicked. To screen
/// readers they are radio buttons named by their words, the chosen one checked.
pub fn segmented(ui: &mut egui::Ui, pal: &Palette, options: &[&str], selected: usize) -> Option<usize> {
    const GAP: f32 = 2.0;
    let mut clicked = None;
    let rtl = ui.layout().prefer_right_to_left();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = |o: &&str| {
        let words = ui.painter().layout_no_wrap(o.to_string(), font.clone(), pal.text).size().x;
        (words + 2.0 * PADDING.x).max(70.0) + GAP
    };
    let widths: Vec<f32> = options.iter().map(width).collect();
    own_line(ui, widths.iter().sum::<f32>() + 6.0);
    let room = ui.available_width() - 6.0;
    let lines = lines(&widths, room, GAP);
    let mut draw = |ui: &mut egui::Ui, i: usize| {
        let o = &options[i];
        let sel = i == selected;
        let b = egui::Button::new(RichText::new(*o).color(if sel { pal.on_accent() } else { pal.text }))
            .fill(if sel { pal.accent } else { Color32::TRANSPARENT })
            .corner_radius(CornerRadius::same(7))
            .min_size(vec2(70.0, 26.0));
        ui.spacing_mut().button_padding.x = PADDING.x;
        let resp = ui.add(b);
        // one of a set to screen readers: a radio button, checked when chosen
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, *o));
        if resp.clicked() && !sel {
            clicked = Some(i);
        }
    };
    let words = ui.fonts_mut(|f| f.row_height(&font)) + 2.0 * ui.spacing().button_padding.y;
    let height = words.max(26.0).max(ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(lines_size(&lines, &widths, height, GAP) + vec2(6.0, 6.0), *ui.layout(), |ui| {
        ui.spacing_mut().interact_size.y = height;
        egui::Frame::new().fill(pal.hover).corner_radius(CornerRadius::same(9)).inner_margin(Margin::same(3)).show(ui, |ui| {
            draw_lines(ui, &lines, GAP, rtl, &mut draw);
        });
    });
    clicked
}

/// Round spots of `side`, as many as `count`, each drawn by `draw` with its number: in one line where there is room for it, and on more
/// where there is not, in the order given.
pub fn spots(ui: &mut egui::Ui, count: usize, side: f32, mut draw: impl FnMut(&mut egui::Ui, usize)) {
    let gap = ui.spacing().item_spacing.x;
    let widths = vec![side + gap; count];
    own_line(ui, widths.iter().sum());
    let (lines, rtl) = (lines(&widths, ui.available_width(), gap), ui.layout().prefer_right_to_left());
    let height = side.max(ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(lines_size(&lines, &widths, height, gap), *ui.layout(), |ui| {
        ui.spacing_mut().interact_size.y = height;
        draw_lines(ui, &lines, gap, rtl, &mut draw);
    });
}

/// The room `lines` of things take, each line `height` high. Asked for before they are drawn, and each line starts at its height:
/// egui puts what is nested in the middle by the height of one control and lets it grow downwards, below the row's middle.
fn lines_size(lines: &[Vec<usize>], widths: &[f32], height: f32, gap: f32) -> egui::Vec2 {
    let wide = lines.iter().map(|l| l.iter().map(|i| widths[*i]).sum::<f32>() - gap).fold(0.0, f32::max);
    vec2(wide, lines.len() as f32 * (height + gap) - gap)
}

/// Which of the things of these widths, each with the `gap` after it, go on which line.
fn lines(widths: &[f32], room: f32, gap: f32) -> Vec<Vec<usize>> {
    let mut lines: Vec<Vec<usize>> = vec![];
    let mut left = 0.0;
    for (i, w) in widths.iter().enumerate() {
        match lines.last_mut() {
            Some(line) if w - gap <= left => line.push(i),
            _ => {
                lines.push(vec![i]);
                left = room;
            }
        }
        left -= w;
    }
    lines
}

fn draw_lines(ui: &mut egui::Ui, lines: &[Vec<usize>], gap: f32, rtl: bool, draw: &mut impl FnMut(&mut egui::Ui, usize)) {
    let mut line_of = |ui: &mut egui::Ui, line: &[usize]| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            // Rows are laid out right to left, which shows the things mirrored; drawing them last to first reads in the
            // order given. Anywhere else (left to right) they are drawn in order.
            let order: Vec<usize> = if rtl { line.iter().rev().copied().collect() } else { line.to_vec() };
            order.into_iter().for_each(|i| draw(ui, i));
        });
    };
    match lines {
        [line] => line_of(ui, line),
        _ => {
            ui.with_layout(egui::Layout::top_down(if rtl { egui::Align::Max } else { egui::Align::Min }), |ui| {
                ui.spacing_mut().item_spacing.y = gap;
                lines.iter().for_each(|line| line_of(ui, line));
            });
        }
    }
}

/// The inside of whatever is over the page: with its `edges` (a title, margins) it is never higher than Settings' window, and
/// what does not fit in that scrolls. Opened again it is at its start.
fn over_page<T>(ui: &mut egui::Ui, edges: f32, add: impl FnOnce(&mut egui::Ui) -> T) -> T {
    let ctx = ui.ctx().clone();
    ui.set_max_height(ctx.content_rect().height() - edges);
    let opened = crate::keys::window(ui, ui.scope_id().with("start"));
    // (egui keeps 64 points for what scrolls otherwise, also where there are fewer)
    let mut area = egui::ScrollArea::vertical().min_scrolled_height(0.0);
    if opened {
        area = area.vertical_scroll_offset(0.0);
    }
    // (its bar stands beside what is in it, not on the ends of the lines)
    ui.spacing_mut().scroll.floating_allocated_width = 10.0;
    area.show(ui, |ui| {
        let shown = add(ui);
        yggdrasil_ui::focus::follow(ui);
        shown
    })
    .inner
}

/// A window of Settings' own over the page (a question, a form), as every small window of our apps is (yggdrasil-ui's `smallwin`):
/// in the middle, and never larger than Settings' window.
#[cfg_attr(test, track_caller)]
pub fn dialog<'a>(title: impl Into<String>) -> Dialog<'a> {
    #[cfg(test)]
    headless::shown_window(std::panic::Location::caller());
    let title = title.into();
    let id = egui::Id::unique(("dialog", &title));
    Dialog { window: smallwin::window(id, title).width(326.0), id }
}

pub struct Dialog<'a> {
    window: smallwin::Small<'a>,
    id: egui::Id,
}

impl<'a> Dialog<'a> {
    /// With a close button.
    pub fn open(self, open: &'a mut bool) -> Self {
        Dialog { window: self.window.open(open), ..self }
    }

    /// Lower than the middle, where there is room for that: over another one, which stays in sight.
    pub fn lower(self, ctx: &egui::Context, by: f32) -> Self {
        let below = ctx.memory(|m| m.area_rect(self.id)).map_or(0.0, |r| (ctx.content_rect().height() - r.height()) / 2.0);
        Dialog { window: self.window.at(egui::Align2::CENTER_CENTER, vec2(0.0, by.min(below).max(0.0))), ..self }
    }

    /// This wide inside, for more than a question.
    pub fn width(self, width: f32) -> Self {
        Dialog { window: self.window.width(width), ..self }
    }

    /// True when Escape was pressed: the answer that changes nothing.
    #[must_use = "Escape closes it"]
    pub fn show(self, ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui)) -> bool {
        let shown = self.window.show(ctx, |ui| {
            crate::keys::window(ui, ui.scope_id().with("start"));
            add(ui);
        });
        shown.is_some_and(|s| s.escaped)
    }
}

/// What covers the page until it is closed: Esc and a click beside it close it too (`should_close`). It is never higher than
/// Settings' window (`over_page`). `name` is what screen readers call it.
#[cfg_attr(test, track_caller)]
pub fn modal(id: egui::Id, name: &str, frame: egui::Frame) -> Modal {
    #[cfg(test)]
    headless::shown_window(std::panic::Location::caller());
    let area = egui::Modal::default_area(id).accessible_name(name);
    Modal { modal: egui::Modal::new(id).area(area).frame(frame), edges: frame.total_margin().sum().y + 16.0 }
}

pub struct Modal {
    modal: egui::Modal,
    edges: f32,
}

impl Modal {
    /// Along the left edge of the window, as high as it.
    pub fn at_the_side(mut self) -> Self {
        self.modal.area = self.modal.area.anchor(egui::Align2::LEFT_TOP, vec2(0.0, 0.0));
        self.edges -= 16.0;
        self
    }

    pub fn show<T>(self, ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui) -> T) -> egui::ModalResponse<T> {
        self.modal.show(ctx, |ui| over_page(ui, self.edges, add))
    }
}

/// How wide `text` is on one line.
pub fn width_of(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(size), Color32::WHITE).size().x
}

/// Words among the buttons of a line that wraps (`line`): where they do not fit beside them they get a line of
/// their own, or more. (Left to egui, their second line touches the buttons.)
pub fn words(ui: &mut egui::Ui, text: RichText) {
    if width_of(ui, text.text(), egui::TextStyle::Body.resolve(ui.style()).size) <= ui.available_size_before_wrap().x {
        ui.label(text);
        return;
    }
    if !ui.layout().main_wrap() {
        // (`line` sees how long it is, and goes on more)
        ui.add(egui::Label::new(text).extend());
        return;
    }
    ui.end_row();
    ui.vertical(|ui| ui.add(egui::Label::new(text).wrap()));
    ui.end_row();
}

/// In a line that wraps, what is `width` wide goes on the next one rather than over the end of this one, or in what is left there.
fn own_line(ui: &mut egui::Ui, width: f32) {
    let left = ui.available_size_before_wrap().x;
    if ui.layout().main_wrap() && left < width && left < ui.available_width() - 1.0 {
        ui.end_row();
    }
}

/// What stands beside each other where there is room for it, and one under the other where there is not.
pub fn beside(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    on_one_line(ui, add, |ui, add| ui.vertical(add).response);
}

/// What stands on one line where there is room for it, and on more where there is not.
pub fn line(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    on_one_line(ui, add, |ui, add| ui.horizontal_wrapped(add).response)
}

fn on_one_line<F>(ui: &mut egui::Ui, add: F, or: impl FnOnce(&mut egui::Ui, F) -> egui::Response) -> egui::Response
where
    F: FnOnce(&mut egui::Ui),
{
    let id = ui.auto_id_with("one line");
    let known: f32 = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let room = ui.available_width();
    if known > room {
        return or(ui, add);
    }
    // how wide it is shows once it is drawn
    let line = ui.horizontal(add).response;
    if line.rect.width() > room {
        ui.data_mut(|d| d.insert_temp(id, line.rect.width()));
        ui.ctx().request_discard("it goes on more lines");
    }
    line
}

/// Around the words of a button, as in the small windows (yggdrasil-ui's `smallwin`): they never touch its edge.
const PADDING: egui::Vec2 = vec2(10.0, 4.0);

/// The buttons and drop-downs of a page have that room at the sides of their words. (Their height stays.)
pub fn roomy(ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding.x = PADDING.x;
}

/// Adds a button of ours, with that room on every side.
fn add_button(ui: &mut egui::Ui, enabled: bool, button: egui::Button) -> egui::Response {
    let was = std::mem::replace(&mut ui.spacing_mut().button_padding, PADDING);
    let resp = ui.add_enabled(enabled, button);
    ui.spacing_mut().button_padding = was;
    resp
}

/// A box to tick, with `words` after it. It has a line around it: without a tick it is as dark as the card it stands on.
pub fn tick(ui: &mut egui::Ui, pal: &Palette, on: &mut bool, words: &str) -> egui::Response {
    let line = &mut ui.visuals_mut().widgets.inactive.bg_stroke;
    let was = std::mem::replace(line, Stroke::new(1.0, pal.dim));
    let resp = ui.checkbox(on, words);
    ui.visuals_mut().widgets.inactive.bg_stroke = was;
    resp
}

/// A button's word, in the middle of it. (A button places it as the things around it are placed: in a column at its left.)
fn in_the_middle(word: RichText) -> egui::Atom<'static> {
    word.atom_grow(true)
}

/// A flat button in the accent colour, for the main action of a row.
pub fn action(ui: &mut egui::Ui, pal: &Palette, label: &str) -> egui::Response {
    let button = egui::Button::new(in_the_middle(RichText::new(label).color(pal.on_accent())));
    add_button(ui, true, button.fill(pal.accent).corner_radius(CornerRadius::same(8)).min_size(vec2(80.0, 28.0)))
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
    quiet_if(ui, pal, label, true)
}

/// The same, only `enabled` at times.
pub fn quiet_if(ui: &mut egui::Ui, pal: &Palette, label: &str, enabled: bool) -> egui::Response {
    let button = egui::Button::new(in_the_middle(RichText::new(label)));
    add_button(ui, enabled, button.fill(pal.hover).corner_radius(CornerRadius::same(8)).min_size(vec2(80.0, 28.0)))
}

/// A button with `words` on it that opens a menu, whose items are in `add`. To screen readers it is named `name`, and has a menu.
pub fn menu(ui: &mut egui::Ui, name: &str, words: RichText, add: impl FnOnce(&mut egui::Ui)) {
    let menu = ui.menu_button(words, add);
    let (button, ctx) = (menu.response.accessible_name(name), ui.ctx());
    // closed from the keyboard: the button has it again, and so has what a window over the page gives it back to (keys.rs)
    if menu.inner.is_some() && !egui::Popup::is_id_open(ctx, egui::Popup::default_response_id(&button)) {
        let had = ctx.memory(|m| m.focused()).and_then(|id| ctx.viewport(|v| v.this_pass.widgets.get(id).map(|w| w.layer_id)));
        if had.is_some_and(|layer| layer != ui.layer_id()) {
            button.request_focus();
        }
    }
    button.ctx.accesskit_node_builder(button.id, |node| node.set_has_popup(egui::accesskit::HasPopup::Menu));
}

/// In a drop-down's list, for names of any length: one that is wider than the window goes on in a second line.
pub fn long_names(ui: &mut egui::Ui) {
    ui.set_max_width(ui.ctx().content_rect().width() - 40.0);
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
}

/// A 0–100% slider with a visible track and an accent fill up to the handle.
pub fn slider(ui: &mut egui::Ui, pal: &Palette, value: &mut f32) -> egui::Response {
    slider_range(ui, pal, value, 0.0..=100.0, "%")
}

/// A slider's line is filled with the accent, and egui marks the number in its box with the same colour: the number stands out
/// from it (Tab into the box marks it).
pub fn accent_fill(v: &mut egui::Visuals, pal: &Palette) {
    v.selection.bg_fill = pal.accent;
    v.selection.stroke = Stroke::new(1.0, pal.on_accent());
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
        ui.spacing_mut().slider_width = (ui.available_width() * 0.5).clamp(100.0, 260.0);
        let v = &mut ui.style_mut().visuals;
        v.widgets.inactive.bg_fill = pal.hover;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text);
        v.widgets.hovered.bg_fill = pal.hover;
        accent_fill(v, pal);
        ui.add(egui::Slider::new(value, range).trailing_fill(true).show_value(true).suffix(suffix.to_string()).fixed_decimals(0))
    })
    .inner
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
    // (as wide as what lights up under the pointer, so the ring around it keeps clear of the words)
    let resp = ui.interact(r.response.rect.expand2(vec2(6.0, 0.0)), id.with("nav"), Sense::click());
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

/// The button in a dialog that shows keys and takes new ones: framed while it waits for them.
pub fn press_keys(ui: &mut egui::Ui, pal: &Palette, label: &str, listens: bool, enabled: bool) -> egui::Response {
    let size = egui::vec2(ui.available_width().min(420.0), 44.0);
    let b = egui::Button::new(RichText::new(label).monospace()).fill(pal.hover).corner_radius(8).min_size(size);
    let b = if listens { b.stroke(Stroke::new(1.5, pal.mark())) } else { b };
    let middle = egui::Layout::centered_and_justified(egui::Direction::TopDown);
    ui.allocate_ui_with_layout(size, middle, |ui| ui.add_enabled(enabled, b)).inner
}

/// A text box that can be seen on a card: dark field, hairline border, rounded. `secret` hides what is typed. To screen readers
/// `hint` describes it, as an example of what goes in it is no name: that is its row's title, or `accessible_name`.
pub fn field(ui: &mut egui::Ui, pal: &Palette, text: &mut String, hint: &str, width: f32, secret: bool) -> egui::Response {
    own_line(ui, width.min(120.0) + 18.0);
    // (the text field's own frame: one drawn around it is stretched to the height of the row it stands in)
    let frame = egui::Frame::new()
        .fill(pal.bg)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8, 4));
    let field = egui::TextEdit::singleline(text).hint_text(hint).frame(frame).desired_width(width);
    let field = if secret { yggdrasil_ui::widgets::password(ui, field) } else { ui.add(field) };
    field.ctx.accesskit_node_builder(field.id, |node| {
        node.clear_placeholder();
        node.set_description(hint);
    });
    field
}

/// egui's button for a colour, and its picker over the page. egui's own (`color_edit_button_srgb`) is as high in every window,
/// higher than a small one: this one takes the room there is.
fn colour_button(ui: &mut egui::Ui, colour: &mut [u8; 3]) -> egui::Response {
    use egui::color_picker::{color_picker_color32, Alpha};
    let [r, g, b] = *colour;
    let mut now = Color32::from_rgb(r, g, b);
    let popup = ui.auto_id_with("popup");
    let (rect, mut resp) = ui.allocate_exact_size(ui.spacing().interact_size, Sense::click());
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ColorWell, ui.is_enabled(), "Color");
        info.current_text_value = Some(yggdrasil_conf::lighting::hex(*colour));
        info
    });
    let look = if egui::Popup::is_id_open(ui.ctx(), popup) { ui.visuals().widgets.open } else { *ui.style().interact(&resp) };
    let rect = rect.expand(look.expansion);
    ui.painter().rect_filled(rect.shrink(1.0), look.corner_radius - CornerRadius::same(1), now);
    ui.painter().rect_stroke(rect, look.corner_radius, Stroke::new(1.0, look.bg_fill), egui::StrokeKind::Inside);
    let menu = egui::Popup::menu(&resp).id(popup).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let picked = menu.show(|ui| {
        // over the square are three lines: the numbers, the colour and the hue
        let line = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        ui.spacing_mut().slider_width = (ui.ctx().content_rect().height() - 40.0 - 3.0 * line).clamp(120.0, 275.0);
        over_page(ui, 24.0, |ui| color_picker_color32(ui, &mut now, Alpha::Opaque))
    });
    if picked.is_some_and(|p| p.inner) {
        *colour = [now.r(), now.g(), now.b()];
        resp.mark_changed();
    }
    resp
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
        if colour_button(ui, colour).on_hover_text("Choose a color").changed() {
            *text = hex(*colour);
        }
        if text.is_empty() {
            *text = hex(*colour);
        }
        let field = ui.add(egui::TextEdit::singleline(text).desired_width(150.0).hint_text("#7c54d6"));
        // named for what goes in it: egui leaves a text field without a name for screen readers
        field.ctx.accesskit_node_builder(field.id, |node| node.set_label("Color code"));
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

    /// Notes what opens a page (a row, an (i)) while it is drawn: the test of every page follows them (sizes.rs). Once each, also
    /// where egui draws a frame a second time.
    pub fn opens(resp: &egui::Response, name: &str) {
        let (id, name) = (resp.id, name.to_string());
        resp.ctx.data_mut(|d| {
            let noted = d.get_temp_mut_or_default::<Vec<(egui::Id, String)>>(egui::Id::unique("opens"));
            if !noted.iter().any(|(at, _)| *at == id) {
                noted.push((id, name));
            }
        });
    }

    /// What was noted since the last time this was asked.
    #[cfg(debug_assertions)] // (only sizes.rs asks)
    pub fn opened(ctx: &egui::Context) -> Vec<(egui::Id, String)> {
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default(egui::Id::unique("opens"))))
    }

    /// The windows of Settings' own shown in this process, by where the sources make them (file, line).
    pub static WINDOWS: std::sync::Mutex<std::collections::BTreeSet<(String, u32)>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());

    pub fn shown_window(at: &std::panic::Location) {
        WINDOWS.lock().unwrap().insert((at.file().to_string(), at.line()));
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

    /// A short word stands in the middle of its button in a column as in a row, and a long one makes the button wider: it has the
    /// same room at both sides.
    #[test]
    fn a_button_has_its_word_in_the_middle() {
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let long = "A label that is wider than the button's least width";
        for button in [action, quiet] {
            let mut rects = vec![];
            let texts = headless::frame(&ctx, vec![], |ui| {
                rects.clear();
                rects.push(button(ui, &pal, "Use").rect);
                rects.push(button(ui, &pal, long).rect);
                ui.horizontal(|ui| rects.push(button(ui, &pal, "Use").rect));
            });
            assert_eq!((rects.len(), texts.len()), (3, 3));
            for (r, (word, at)) in rects.iter().zip(&texts) {
                assert!((r.center() - at.center()).length() < 1.5, "{word}: {at:?} in {r:?}");
            }
            let room = rects[1].width() - texts[1].1.width();
            assert!(rects[0].width() >= 80.0 && room >= 18.0, "{room}: {rects:?}");
        }
    }

    /// A box without a tick is as dark as its card, so it has a line around it.
    #[test]
    fn a_box_to_tick_has_a_line_around_it() {
        let (ctx, pal, mut on, mut at) = (egui::Context::default(), yggdrasil_ui::theme::palette(true), false, egui::Rect::NOTHING);
        let out = ctx.run_ui(Default::default(), |ui| at = tick(ui, &pal, &mut on, "Show system tools").rect);
        let boxes = out.shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = &s.shape { Some(r) } else { None });
        let mut boxes = boxes.filter(|r| at.contains_rect(r.rect) && r.rect.width() < 20.0);
        let line = boxes.any(|r| r.stroke.width >= 1.0 && r.stroke.color == pal.dim);
        out.drop_without_applying_deltas();
        assert!(line, "{at:?}");
    }

    /// A card goes as far as the page does, as the buttons above the cards do.
    #[test]
    fn a_card_is_as_wide_as_the_page() {
        let (ctx, pal, mut ends) = (egui::Context::default(), yggdrasil_ui::theme::palette(true), (0.0, 0.0));
        headless::frame(&ctx, vec![], |ui| {
            let page = ui.max_rect().right();
            group(ui, &pal, None, |ui| drop(ui.label("x")));
            ends = (page, ui.min_rect().right());
        });
        assert!((ends.0 - ends.1).abs() < 0.1, "{ends:?}");
    }

    /// A command can be told from the words around it: it has its own line, in the code font.
    #[test]
    fn a_command_has_a_line_of_its_own_in_the_code_font() {
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let (does, command) = ("See the restore points and their numbers", "run0 labyrinth-rollback list");
        let out = ctx.run_ui(Default::default(), |ui| command_row(ui, &pal, does, command));
        let words = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t) } else { None });
        let words: Vec<_> =
            words.map(|t| (t.galley.text().to_string(), t.pos.y, t.galley.job.sections[0].format.font_id.family.clone())).collect();
        out.drop_without_applying_deltas();
        assert_eq!(words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), [does, command]);
        assert!(words[1].1 > words[0].1 && words[1].2 == egui::FontFamily::Monospace, "{words:?}");
    }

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

    /// A text box is as tall in a row with a line under its title as in one without, or on its own (YGG-790).
    #[test]
    fn a_text_box_is_not_stretched_by_its_row() {
        let ctx = egui::Context::default();
        let pal = crate::theme::palette_for(true, None);
        let mut heights = vec![];
        for _ in 0..3 {
            heights.clear();
            headless::frame(&ctx, vec![], |ui| {
                let (mut text, mut on) = (String::new(), vec![]);
                on.push(field(ui, &pal, &mut text, "alone", 200.0, false));
                row(ui, &pal, true, "Name", None, |ui| on.push(field(ui, &pal, &mut text, "one", 200.0, false)));
                row(ui, &pal, false, "Password", Some("At least 6 characters"), |ui| {
                    on.push(field(ui, &pal, &mut text, "two", 200.0, true))
                });
                heights = on.iter().map(|r| r.rect.height()).collect();
            });
        }
        assert!(heights.iter().all(|h| (h - heights[0]).abs() < 0.5 && *h < 30.0), "{heights:?}");
    }

    /// A row's text and its control stand at one height, in the middle between the lines above and below the row, whatever the
    /// control is and also where the text wraps.
    #[test]
    fn a_rows_text_and_control_stand_in_its_middle() {
        let pal = yggdrasil_ui::theme::palette(true);
        let long = "A description that goes on for so long that it does not fit in one line beside the control. ".repeat(3);
        for (width, about) in [(1100.0, None), (1100.0, Some("One line")), (900.0, Some(long.as_str()))] {
            let (mut rects, mut ends) = (vec![], vec![]);
            let texts = headless::frame_in(&egui::Context::default(), vec2(width, 900.0), vec![], |ui| {
                rects.clear();
                ends.clear();
                for i in 0..4 {
                    row(ui, &pal, i == 0, "Title", about, |ui| match i {
                        0 => rects.push(switch(ui, &pal, &mut true).rect),
                        1 => drop(segmented(ui, &pal, &["Slow", "Fast"], 0)),
                        2 => {
                            let mut last = egui::Rect::NOTHING;
                            spots(ui, 3, 22.0, |ui, _| last = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover()).0);
                            rects.push(last);
                        }
                        _ => rects.push(action(ui, &pal, "Do it").rect),
                    });
                    // (where the line between this row and the next is)
                    ends.push(ui.cursor().top() - ui.spacing().item_spacing.y / 2.0);
                }
            });
            let titles: Vec<_> = texts.iter().filter(|(t, _)| t == "Title").map(|t| t.1).collect();
            let abouts: Vec<_> = texts.iter().filter(|(t, _)| Some(t.as_str()) == about).map(|t| t.1).collect();
            assert_eq!((titles.len(), abouts.len()), (4, if about.is_some() { 4 } else { 0 }), "{texts:?}");
            rects.insert(1, texts.iter().find(|(t, _)| t == "Slow").unwrap().1);
            for i in 1..4 {
                let middle = (ends[i - 1] + ends[i]) / 2.0;
                let text = (titles[i].top() + abouts.get(i).unwrap_or(&titles[i]).bottom()) / 2.0;
                assert!((text - middle).abs() <= 1.5, "row {i} at {width}: its text's middle is {text}, the row's {middle}");
                let control = rects[i].center().y;
                assert!((control - middle).abs() <= 1.5, "row {i} at {width}: its control's middle is {control}, the row's {middle}");
            }
        }
    }

    /// A row's control is beside its text while that has room, and on a line of its own under it in a narrow window, from the
    /// first frame on; options that do not fit in one line go on in the next.
    #[test]
    fn a_rows_control_goes_under_its_text_where_it_does_not_fit() {
        let pal = yggdrasil_ui::theme::palette(true);
        let draw = |width: f32| {
            let texts = headless::frame_in(&egui::Context::default(), vec2(width, 400.0), vec![], |ui| {
                row(ui, &pal, true, "Speed", Some("How fast the pointer goes"), |ui| {
                    segmented(ui, &pal, &["Slow", "Usual", "Fast"], 0);
                });
            });
            ["How fast the pointer goes", "Slow", "Usual", "Fast"].map(|name| {
                let r = texts.iter().find(|(t, _)| t == name).unwrap_or_else(|| panic!("no {name}: {texts:?}")).1;
                assert!(r.left() >= 0.0 && r.right() <= width, "{name} at {width}: {r}");
                r
            })
        };
        let [text, slow, usual, fast] = draw(1100.0);
        assert!(slow.center().y < text.bottom() && slow.right() < usual.left() && usual.right() < fast.left());
        let [text, slow, usual, fast] = draw(300.0);
        assert!(slow.top() > text.bottom() && slow.right() < usual.left() && usual.right() < fast.left());
        assert_eq!(slow.top(), fast.top());
        let [text, slow, usual, fast] = draw(170.0);
        assert!(slow.top() > text.bottom() && slow.top() == usual.top() && fast.top() > slow.bottom());
    }
}
