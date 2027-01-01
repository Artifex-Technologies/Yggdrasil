//! The small windows that an app opens inside its own window: a question, a form, what there is to know of a file. All of them are
//! made here and look the same (YGG-835): the page's own ground with a line around it and round corners, the title as a plain line in
//! that ground, the same room on every side, and buttons with room around their words.
//!
//! Its answers are one line at its end (`answers`), at the right: the one that changes nothing ("Cancel", "Close") first, the one that
//! does what the window is for last. An app says what each answer is, and the line decides where it stands and how it looks.

use std::sync::Arc;

use eframe::egui::{
    self, vec2, Align2, Color32, FontId, Id, Key, LayerId, Margin, Modifiers, Order, Rect, RichText, Sense, Stroke, TextStyle, Vec2,
};

use crate::theme::Palette;

/// The room around what is in it.
pub const MARGIN: f32 = 16.0;

/// Between the title and what follows.
const BELOW_TITLE: f32 = 12.0;

/// So much of that is the scrolling part's: the ring around its first control is not cut off.
const RING: f32 = 6.0;

/// The side of the close button.
const CLOSE: f32 = 24.0;

/// What the edges take at each side: the margin and the line around it.
const EDGE: f32 = MARGIN + 1.0;

/// At least so much of the app's window stays free at each side of it.
const FREE: f32 = 8.0;

/// Around the words of a button.
const PADDING: Vec2 = vec2(10.0, 4.0);

/// An answer is at least this large, and so far from the next one.
const BUTTON: Vec2 = vec2(80.0, 28.0);
const GAP: f32 = 8.0;

/// Between the answers and what is above them.
const ABOVE: f32 = 16.0;

/// How high the answers are on one line, with the room above them: for a window that keeps them in sight under a list.
pub const ANSWERS: f32 = ABOVE + BUTTON.y;

/// A small window named `title`, in the middle of the app's.
pub fn window<'a>(id: Id, title: impl Into<String>) -> Small<'a> {
    Small { id, title: title.into(), width: 400.0, height: None, open: None, stays: false, at: (Align2::CENTER_CENTER, Vec2::ZERO) }
}

/// How much room there is in a small window under a title of one line, in the app's window as it is now.
pub fn room(ctx: &egui::Context) -> Vec2 {
    ctx.content_rect().size() - 2.0 * Vec2::splat(EDGE + FREE) - vec2(0.0, 20.0 + BELOW_TITLE)
}

#[must_use = "it is drawn with `show`"]
pub struct Small<'a> {
    id: Id,
    title: String,
    width: f32,
    height: Option<f32>,
    open: Option<&'a mut bool>,
    stays: bool,
    at: (Align2, Vec2),
}

pub struct Shown {
    pub response: egui::Response,
    /// Escape was pressed: it is the answer that changes nothing. (A window with a close button is closed by then.)
    pub escaped: bool,
}

impl<'a> Small<'a> {
    /// What is in it is this wide, or as wide as there is room for (400 points, if it is not said).
    pub fn width(self, width: f32) -> Self {
        Small { width, ..self }
    }

    /// With a close button. Escape closes it, too.
    pub fn open(self, open: &'a mut bool) -> Self {
        Small { open: Some(open), ..self }
    }

    /// While `stays`, Escape is not for it but for the window behind it: what it shows goes on.
    pub fn stays(self, stays: bool) -> Self {
        Small { stays, ..self }
    }

    /// Elsewhere than in the middle.
    pub fn at(self, corner: Align2, offset: Vec2) -> Self {
        Small { at: (corner, offset), ..self }
    }

    /// It can be moved, and made larger or smaller: a list or a text that is as long as it is. It opens at most this high.
    pub fn resizable(self, height: f32) -> Self {
        Small { height: Some(height), ..self }
    }

    /// Draws it. What does not fit in the app's window scrolls, under the title.
    pub fn show(self, ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui)) -> Option<Shown> {
        let Small { id, title, width, height, mut open, stays, at: (corner, offset) } = self;
        if open.as_ref().is_some_and(|o| !**o) {
            return None;
        }
        let layer = LayerId::new(Order::Middle, id);
        let staying = |id: Id| id.with("stays");
        let (opened, on_top) = ctx.memory_mut(|m| {
            m.data.insert_temp(staying(id), stays);
            let shown = |l: &LayerId| m.areas().visible_last_frame(l);
            let takes = |l: &LayerId| !m.data.get_temp(staying(l.id)).unwrap_or(false);
            // (egui remembers where those were that are closed by now)
            let top = m.layer_ids().filter(|l| l.order == Order::Middle && shown(l) && takes(l)).last();
            (!shown(&layer), top == Some(layer) && m.top_modal_layer().is_none_or(|l| l == layer))
        });
        // a list that is open in it is closed first, and so is a menu of the page: that has closed itself by now in this frame
        let list = egui::Popup::is_any_open(ctx);
        let before = ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default(id.with("list")), list));
        let mine = on_top && !list && !before;
        let style = ctx.global_style();
        let all = ctx.content_rect();
        let most = all.size() - 2.0 * Vec2::splat(FREE);
        let width = width.min(most.x - 2.0 * EDGE);
        let window = egui::Window::new(&title).id(id).title_bar(false).max_size(most).frame(frame(&style));
        let window = match height {
            Some(high) => {
                window.resizable(true).default_size(vec2(width, high) + Vec2::splat(2.0 * EDGE)).pivot(corner).default_pos(all.center())
            }
            None => window.resizable(false).default_width(width + 2.0 * EDGE).anchor(corner, offset),
        };
        let response = window.show(ctx, |ui| {
            look(ui);
            if height.is_none() {
                // (egui opens a window with room for 420 points)
                ui.set_max_height(most.y - 2.0);
            }
            let wide = if height.is_none() { width } else { ui.available_width() - 2.0 * MARGIN };
            let words = words(ui, &title, if open.is_some() { wide - CLOSE } else { wide });
            // one that takes more than half of the height scrolls with the rest
            let above = words.size().y <= most.y / 2.0;
            let mut top = Some((words, open.as_deref_mut()));
            if let Some((words, open)) = top.take_if(|_| above) {
                let edges = Margin { bottom: (BELOW_TITLE - RING) as i8, ..Margin::same(MARGIN as i8) };
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::Frame::new().inner_margin(edges).show(ui, |ui| line(ui, wide, words, open));
                ui.spacing_mut().item_spacing.y = style.spacing.item_spacing.y;
            }
            // the bar is there without the pointer, too: the buttons may be what is out of sight
            let bar = &mut ui.spacing_mut().scroll;
            bar.dormant_handle_opacity = bar.active_handle_opacity;
            // (egui keeps 64 points for what scrolls otherwise, also where there are fewer)
            let mut area = egui::ScrollArea::vertical()
                .min_scrolled_height(0.0)
                .auto_shrink([false, true])
                .content_margin(Margin { top: if above { RING } else { MARGIN } as i8, ..Margin::same(MARGIN as i8) });
            if opened {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show(ui, |ui| {
                if height.is_none() {
                    ui.set_width(width);
                }
                if let Some((words, open)) = top {
                    line(ui, wide, words, open);
                    ui.add_space(BELOW_TITLE - ui.spacing().item_spacing.y);
                }
                // (the bar of a list in it stands beside its lines, not on their ends)
                ui.spacing_mut().scroll.floating_allocated_width = 10.0;
                add(ui);
                crate::focus::follow(ui);
            });
        })?;
        let escaped = mine && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if let Some(open) = open.filter(|_| escaped) {
            *open = false;
        }
        Some(Shown { response: response.response, escaped })
    }
}

/// What an answer is. They stand in this order, on the line and for Tab.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Aside,
    Quiet,
    Dangerous,
    Main,
}

/// One button of the line `answers`; `gives` is what the line returns when it is pressed.
pub struct Answer<T> {
    kind: Kind,
    words: String,
    gives: T,
    on: bool,
    focus: bool,
    hint: String,
    name: String,
}

fn answer<T>(kind: Kind, words: impl Into<String>, gives: T) -> Answer<T> {
    Answer { kind, words: words.into(), gives, on: true, focus: false, hint: String::new(), name: String::new() }
}

/// It changes nothing: Cancel, Close, Skip.
pub fn quiet<T>(words: impl Into<String>, gives: T) -> Answer<T> {
    answer(Kind::Quiet, words, gives)
}

/// It does what the window is for.
pub fn main<T>(words: impl Into<String>, gives: T) -> Answer<T> {
    answer(Kind::Main, words, gives)
}

/// It deletes something, or cannot be undone.
pub fn dangerous<T>(words: impl Into<String>, gives: T) -> Answer<T> {
    answer(Kind::Dangerous, words, gives)
}

/// It only leads elsewhere, or is a side way. It stands at the other end of the line.
pub fn aside<T>(words: impl Into<String>, gives: T) -> Answer<T> {
    answer(Kind::Aside, words, gives)
}

impl<T> Answer<T> {
    /// It can be pressed.
    pub fn on(self, on: bool) -> Self {
        Answer { on, ..self }
    }

    /// It gets the keyboard now.
    pub fn focus(self, focus: bool) -> Self {
        Answer { focus, ..self }
    }

    /// What the pointer over it says.
    pub fn hint(self, hint: impl Into<String>) -> Self {
        Answer { hint: hint.into(), ..self }
    }

    /// What a screen reader calls it, where its words do not say what it is about.
    pub fn named(self, name: impl Into<String>) -> Self {
        Answer { name: name.into(), ..self }
    }

    fn show(&self, ui: &mut egui::Ui, pal: &Palette, extend: bool) -> egui::Response {
        let words = RichText::new(&self.words);
        let button = match self.kind {
            // (one that cannot be pressed has no fill: a faded accent is hard to tell from some others)
            Kind::Main if self.on => egui::Button::new(words.strong().color(pal.on_accent())).fill(pal.accent),
            Kind::Dangerous => egui::Button::new(words.color(pal.red)),
            _ => egui::Button::new(words),
        };
        ui.style_mut().wrap_mode = Some(if extend { egui::TextWrapMode::Extend } else { egui::TextWrapMode::Wrap });
        let mut r = ui.add_enabled(self.on, button.min_size(ui.max_rect().size()));
        if !self.hint.is_empty() {
            r = r.on_hover_text(&self.hint).on_disabled_hover_text(&self.hint);
        }
        if !self.name.is_empty() {
            r = r.accessible_name(&self.name);
        }
        r
    }
}

/// The answers, at the end of what is in a small window: what was pressed.
pub fn answers<T>(ui: &mut egui::Ui, pal: &Palette, all: impl IntoIterator<Item = Answer<T>>) -> Option<T> {
    answers_beside(ui, pal, "", all)
}

/// The same with `said` at the left of them, or above them where there is no room for it there.
pub fn answers_beside<T>(
    ui: &mut egui::Ui,
    pal: &Palette,
    said: impl Into<RichText>,
    all: impl IntoIterator<Item = Answer<T>>,
) -> Option<T> {
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|a| a.kind);
    ui.add_space(ABOVE - ui.spacing().item_spacing.y);
    let (room, scope) = (ui.available_width(), ui.scope_id());
    // (everything is measured before it is drawn: it stands where it belongs from the first frame on)
    let layout = |text: egui::WidgetText, wide: f32| text.into_galley(ui, None, wide, TextStyle::Button);
    let said: RichText = said.into();
    let words = (!said.is_empty()).then(|| layout(said.clone().into(), f32::INFINITY).size().ceil());
    let texts: Vec<_> = all.iter().map(|a| layout(a.words.as_str().into(), room - 2.0 * PADDING.x)).collect();
    let size = |text: &egui::Galley| (text.size().ceil() + 2.0 * PADDING).max(BUTTON);
    let sizes: Vec<_> = all.iter().zip(&texts).map(|(a, text)| (a.kind, size(text))).collect();
    let (beside, mut places) = places(room, words.map_or(0.0, |w| w.x), &sizes);
    if let (false, Some(_)) = (beside, words) {
        ui.add(egui::Label::new(said.clone()).wrap());
        ui.add_space(GAP - ui.spacing().item_spacing.y);
    }
    let high = places.iter().map(|r| r.bottom()).fold(0.0, f32::max);
    let (_, area) = ui.allocate_space(vec2(room, high));
    places.iter_mut().for_each(|r| *r = r.translate(area.min.to_vec2()));
    if let (true, Some(size)) = (beside, words) {
        let asides = all.iter().zip(&places).filter(|(a, _)| a.kind == Kind::Aside).map(|(_, r)| r.right() + GAP);
        let at = egui::pos2(asides.fold(area.left(), f32::max), area.center().y - size.y / 2.0);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(at, size)));
        ui.add(egui::Label::new(said).extend());
    }
    let (mut pressed, mut held) = (None, false);
    for ((a, place), text) in all.into_iter().zip(places).zip(texts) {
        // (by its words, so it keeps the keyboard when another one comes or goes)
        let id = scope.with(&a.words);
        let middle = egui::Layout::centered_and_justified(egui::Direction::TopDown);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place).scope_id(id).layout(middle));
        look(&mut ui);
        let r = a.show(&mut ui, pal, text.rows.len() == 1);
        // (one before it may have got the keyboard by Tab just now: it keeps it)
        if a.focus && !held {
            r.request_focus();
        }
        held |= r.has_focus();
        if r.clicked() {
            pressed = Some(a.gives);
        }
    }
    pressed
}

/// Where buttons of these sizes stand in a line `room` wide with `words` in it, and whether the words have room beside them. Side by
/// side, what is an aside at the left and the rest at the right; where that is too wide, these two below each other; and where one of
/// them is still too wide, each button below the other at the right, all equally wide.
fn places(room: f32, words: f32, sizes: &[(Kind, Vec2)]) -> (bool, Vec<Rect>) {
    let asides = sizes.iter().take_while(|(k, _)| *k == Kind::Aside).count();
    let wide = |of: &[(Kind, Vec2)]| of.iter().map(|(_, s)| s.x + GAP).sum::<f32>();
    let (left, right) = (wide(&sizes[..asides]), wide(&sizes[asides..]));
    // (each of them has a gap at its end, and the last one needs none)
    let both = left + right <= room + GAP;
    let beside = both && words + left + right <= room;
    let high = sizes.iter().map(|(_, s)| s.y).fold(0.0, f32::max);
    if both || left.max(right) <= room + GAP {
        let second = if both || asides == sizes.len() { 0.0 } else { high + GAP };
        let (mut x, mut all) = (0.0, vec![]);
        for (n, (_, size)) in sizes.iter().enumerate() {
            if n == asides {
                x = room + GAP - right;
            }
            all.push(Rect::from_min_size(egui::pos2(x, if n < asides { 0.0 } else { second }), vec2(size.x, high)));
            x += size.x + GAP;
        }
        return (beside, all);
    }
    let wide = sizes.iter().map(|(_, s)| s.x).fold(0.0, f32::max).min(room);
    let mut y = 0.0;
    let all = sizes.iter().map(|(_, size)| {
        let place = Rect::from_min_size(egui::pos2(room - wide, y), vec2(wide, size.y));
        y += size.y + GAP;
        place
    });
    (false, all.collect())
}

/// Its ground and its edges, without the room inside.
pub fn frame(style: &egui::Style) -> egui::Frame {
    egui::Frame::window(style).fill(style.visuals.panel_fill.to_opaque()).corner_radius(12).inner_margin(0).shadow(egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(90),
    })
}

/// How the controls in it look: as on the page, each with a line around it. The smallest text is large enough to be read.
fn look(ui: &mut egui::Ui) {
    ui.style_mut().text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
    ui.spacing_mut().button_padding = PADDING;
    // a line is as high as a button from its start, so the words beside one stand in its middle
    let button = ui.text_style_height(&TextStyle::Button) + 2.0 * PADDING.y;
    ui.spacing_mut().interact_size.y = button.max(ui.spacing().interact_size.y);
    let v = ui.visuals_mut();
    let w = &mut v.widgets.inactive;
    // (the app's window may be see-through, and this one is not)
    for color in [&mut v.panel_fill, &mut v.extreme_bg_color, &mut v.faint_bg_color, &mut w.bg_fill, &mut w.weak_bg_fill] {
        *color = color.to_opaque();
    }
    if w.bg_stroke.is_empty() {
        w.bg_stroke = v.widgets.noninteractive.bg_stroke;
    }
}

/// The title, on as many lines as it takes.
fn words(ui: &egui::Ui, title: &str, room: f32) -> Arc<egui::Galley> {
    ui.painter().layout(title.into(), FontId::proportional(16.0), ui.visuals().strong_text_color(), room)
}

/// The line with the title, and the close button at its right.
fn line(ui: &mut egui::Ui, wide: f32, words: Arc<egui::Galley>, open: Option<&mut bool>) {
    let (_, place) = ui.allocate_space(vec2(wide, words.size().y));
    let row = words.rows.first().map_or(words.size().y, |r| r.height());
    if let Some(open) = open {
        // its cross ends where everything else does
        let middle = egui::pos2(place.right() - 4.5, place.top() + row / 2.0);
        let r = ui.interact(Rect::from_center_size(middle, Vec2::splat(CLOSE)), ui.scope_id().with("close"), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close window"));
        let v = ui.visuals();
        if r.hovered() {
            ui.painter().rect_filled(r.rect, 6, v.widgets.hovered.bg_fill);
        }
        let ink = Stroke::new(1.5, v.text_color());
        for x in [-4.5, 4.5] {
            ui.painter().line_segment([middle + vec2(x, -4.5), middle + vec2(-x, 4.5)], ink);
        }
        if r.clicked() {
            *open = false;
        }
    }
    // (a screen reader has it as the window's name)
    ui.painter().galley(place.min, words, ui.visuals().strong_text_color());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;
    use eframe::egui::{pos2, Event, Pos2, Shape};

    /// The app's window with what `draw` opens in it, once it stands still. The shapes of the last picture.
    fn pictures(ctx: &egui::Context, size: Vec2, events: Vec<Event>, mut draw: impl FnMut(&egui::Context)) -> Vec<Shape> {
        let (mut events, mut shapes) = (Some(events), vec![]);
        for _ in 0..4 {
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, size));
            // (it fades in)
            let time = Some(ctx.input(|i| i.time) + 0.1);
            let input =
                egui::RawInput { screen_rect, time, events: events.take().unwrap_or_default(), focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| draw(ui.ctx()));
            out.textures_delta.clear();
            shapes.clear();
            out.shapes.into_iter().for_each(|s| single(s.shape, &mut shapes));
        }
        shapes
    }

    fn single(s: Shape, all: &mut Vec<Shape>) {
        match s {
            Shape::Vec(v) => v.into_iter().for_each(|s| single(s, all)),
            s => all.push(s),
        }
    }

    fn key(key: Key) -> Vec<Event> {
        vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]
    }

    fn id() -> Id {
        Id::unique("a-question")
    }

    const LARGE: Vec2 = vec2(900.0, 600.0);

    /// Dark, light and high contrast: the page's own ground all over, a line around it, and the same room on every side.
    #[test]
    fn it_looks_the_same_everywhere() {
        for (dark, high) in [(true, false), (false, false), (true, true), (false, true)] {
            let ctx = egui::Context::default();
            let style = ctx.global_style();
            // (not `theme::apply`: high contrast is the whole program's, also of the tests beside this one)
            let pal = theme::palette_with(dark, None, high);
            let mut of = (*style).clone();
            of.visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
            (of.visuals.panel_fill, of.visuals.window_fill) = (pal.bg, pal.field);
            of.visuals.window_stroke = Stroke::new(1.0, pal.border);
            ctx.set_global_style(of);

            let (mut all, mut inside, mut button) = (Rect::NOTHING, Rect::NOTHING, (Rect::NOTHING, Vec2::ZERO));
            let mut beside = f32::NAN;
            let shapes = pictures(&ctx, LARGE, vec![], |ctx| {
                let shown = window(id(), "Move it?").width(300.0).show(ctx, |ui| {
                    inside = ui.allocate_exact_size(vec2(300.0, 50.0), Sense::hover()).0;
                    let r = ui.button("Move it");
                    button =
                        (r.rect, ui.painter().layout_no_wrap("Move it".into(), TextStyle::Button.resolve(ui.style()), pal.text).size());
                    assert!(!ui.visuals().widgets.inactive.bg_stroke.is_empty(), "a button is told from the ground");
                    ui.horizontal(|ui| {
                        let (words, r) = (ui.label("Its name"), ui.button("Move it"));
                        beside = words.rect.center().y - r.rect.center().y;
                        button.0 = r.rect;
                    });
                });
                all = shown.unwrap().response.rect;
            });
            let room = (inside.left() - all.left(), all.right() - inside.right(), all.bottom() - button.0.bottom());
            assert_eq!(room, (EDGE, EDGE, EDGE), "dark {dark}, high contrast {high}");
            assert!(beside.abs() < 1.0, "the words beside a button are {beside} off its middle");
            let around = button.0.size() - button.1 - vec2(20.0, 8.0);
            assert!(around.abs().max_elem() < 1.0, "room around a button's word: {around:?}");
            let title = shapes.iter().find_map(|s| match s {
                Shape::Text(t) if t.galley.text() == "Move it?" => Some(Rect::from_min_size(t.pos, t.galley.size())),
                _ => None,
            });
            let title = title.expect("the title");
            assert_eq!(title.min - all.min, vec2(EDGE, EDGE));
            assert!((inside.top() - title.bottom() - BELOW_TITLE).abs() < 1.0, "{title:?} {inside:?}");
            // one ground, and nothing of another color over the whole width: no strip under the title
            let wide = shapes.iter().filter_map(|s| match s {
                Shape::Rect(r) if r.rect.width() > all.width() - 4.0 && r.rect.width() < all.width() + 4.0 && r.blur_width == 0.0 => {
                    Some(r.fill)
                }
                _ => None,
            });
            let wide: Vec<Color32> = wide.filter(|c| *c != Color32::TRANSPARENT).collect();
            assert_eq!(wide, [pal.bg], "dark {dark}, high contrast {high}");
        }
    }

    /// Where the app's window is small, or the text large, it ends before the window does, and the rest scrolls. The title stays.
    #[test]
    fn it_is_never_larger_than_the_window() {
        let sizes = [LARGE, vec2(320.0, 240.0), vec2(256.0, 160.0)];
        for (size, high) in sizes.into_iter().flat_map(|s| [(s, None), (s, Some(280.0))]) {
            let ctx = egui::Context::default();
            let mut last = Rect::NOTHING;
            let mut frames = |events| {
                let mut all = Rect::NOTHING;
                pictures(&ctx, size, events, |ctx| {
                    let long = "A question that goes on and on, with the name of what it is about in it, which is long, too?";
                    let shown = Small { height: high, ..window(id(), long) }.show(ctx, |ui| {
                        (0..40).for_each(|n| drop(ui.button(format!("Line {n}"))));
                        last = ui.button("The last one").rect;
                    });
                    all = shown.unwrap().response.rect;
                });
                (all, last)
            };
            frames(vec![]);
            let (all, _) = frames(vec![]);
            assert!(Rect::from_min_size(Pos2::ZERO, size).shrink(FREE - 0.5).contains_rect(all), "{size:?}: {all:?}");
            // the keyboard comes to the last one, and the window shows it
            for _ in 0..41 {
                frames(key(Key::Tab));
            }
            let (_, last) = (0..30).map(|_| frames(vec![])).last().unwrap();
            assert!(all.shrink(RING).contains_rect(last), "{size:?}: {last:?} in {all:?}");
        }
    }

    /// That there is more than what is seen shows without the pointer over it.
    #[test]
    fn it_has_a_bar_where_it_scrolls() {
        for (size, scrolls) in [(vec2(500.0, 200.0), true), (LARGE, false)] {
            let mut all = Rect::NOTHING;
            let shapes = pictures(&egui::Context::default(), size, vec![], |ctx| {
                let shown = window(id(), "Format it?").show(ctx, |ui| (0..8).for_each(|n| drop(ui.button(format!("Line {n}")))));
                all = shown.unwrap().response.rect;
            });
            let bar = |s: &Shape| match s {
                Shape::Rect(r) => r.rect.width() < 8.0 && r.rect.height() > 20.0 && r.rect.right() > all.right() - 8.0 && r.fill.a() > 60,
                _ => false,
            };
            assert_eq!(shapes.iter().any(bar), scrolls, "{size:?}");
        }
    }

    /// Escape is for the one in front, and for a list that is open in it before that.
    #[test]
    fn escape_closes_the_one_in_front() {
        let ctx = egui::Context::default();
        let (mut below, mut above, mut list) = (true, true, Rect::NOTHING);
        let mut frames = |events: Vec<Event>| {
            pictures(&ctx, LARGE, events, |ctx| {
                window(Id::unique("below"), "Below").open(&mut below).show(ctx, |ui| drop(ui.label("words")));
                if above {
                    let shown = window(Id::unique("above"), "Above").show(ctx, |ui| {
                        let combo = egui::ComboBox::from_id_salt("list").show_ui(ui, |ui| ui.label("a line"));
                        list = combo.response.rect;
                    });
                    above = !shown.unwrap().escaped;
                }
            });
            (below, above, list.center())
        };
        let (_, _, pos) = frames(vec![]);
        let click = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frames(vec![Event::PointerMoved(pos), click(true)]);
        frames(vec![click(false)]);
        assert!(egui::Popup::is_any_open(&ctx));
        let of = |(below, above, _)| (below, above);
        assert_eq!(of(frames(key(Key::Escape))), (true, true), "the list closes");
        assert!(!egui::Popup::is_any_open(&ctx));
        assert_eq!(of(frames(key(Key::Escape))), (true, false));
        assert_eq!(of(frames(key(Key::Escape))), (false, false));
    }

    /// One that stays leaves Escape to the window behind it, and to others when it is alone.
    #[test]
    fn one_that_stays_leaves_escape_to_the_one_behind_it() {
        let ctx = egui::Context::default();
        let mut behind = true;
        let mut escape = |stays| {
            let (mut escaped, mut left) = (false, false);
            pictures(&ctx, LARGE, key(Key::Escape), |ctx| {
                window(Id::unique("behind"), "Behind").open(&mut behind).show(ctx, |ui| drop(ui.label("words")));
                let shown = window(id(), "A job").stays(stays).show(ctx, |ui| drop(ui.label("words")));
                escaped |= shown.unwrap().escaped;
                left |= ctx.input(|i| i.key_pressed(Key::Escape));
            });
            (behind, escaped, left)
        };
        // (they open in the first of these)
        escape(true);
        assert_eq!(escape(true), (false, false, false));
        assert_eq!(escape(true), (false, false, true));
        assert_eq!(escape(false), (false, true, false));
    }

    /// Nor does the key that closes a menu of the page behind it close it, too: that one is drawn first.
    #[test]
    fn escape_closes_a_menu_behind_it_alone() {
        let ctx = egui::Context::default();
        let mut open = true;
        let mut frames = |events: Vec<Event>| {
            pictures(&ctx, LARGE, events, |ctx| {
                egui::Area::new(Id::unique("page")).order(Order::Background).fixed_pos(pos2(0.0, 0.0)).show(ctx, |ui| {
                    ui.allocate_response(vec2(90.0, 90.0), Sense::click()).context_menu(|ui| drop(ui.label("an entry")));
                });
                window(id(), "Report").open(&mut open).show(ctx, |ui| drop(ui.label("words")));
            });
            (egui::Popup::is_any_open(&ctx), open)
        };
        let pos = pos2(40.0, 40.0);
        let click = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        frames(vec![Event::PointerMoved(pos)]);
        frames(vec![click(true)]);
        assert_eq!(frames(vec![click(false)]), (true, true));
        assert_eq!(frames(key(Key::Escape)), (false, true));
        assert_eq!(frames(key(Key::Escape)), (false, false));
    }

    /// The close button is at the right in the title's line, ends where what is in it ends, and closes it.
    #[test]
    fn its_close_button_closes_it() {
        let ctx = egui::Context::default();
        let (mut open, mut all) = (true, Rect::NOTHING);
        let mut frames = |events| {
            pictures(&ctx, LARGE, events, |ctx| {
                let shown = window(id(), "Report").open(&mut open).show(ctx, |ui| drop(ui.label("words")));
                all = shown.map_or(all, |s| s.response.rect);
            });
            (open, all)
        };
        let (_, all) = frames(vec![]);
        let pos = pos2(all.right() - EDGE - 4.5, all.top() + EDGE + 9.0);
        let click = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        assert!(frames(vec![Event::PointerMoved(pos), click(true)]).0);
        assert!(!frames(vec![click(false)]).0);
    }

    /// The words and the colors of the button `words`, over the ground of `pal`: of its words and of its fill.
    fn colors(shapes: &[Shape], pal: &Palette, words: &str) -> (Color32, Color32) {
        let text = shapes.iter().position(|s| matches!(s, Shape::Text(t) if t.galley.text() == words)).expect(words);
        let Shape::Text(t) = &shapes[text] else { unreachable!() };
        // (one that is off is faded: this color says how much, the letters' own do not)
        let ink = t.galley.job.sections[0].format.color.gamma_multiply(t.fallback_color.a() as f32 / 255.0);
        let fill = shapes[..text].iter().rev().find_map(|s| match s {
            Shape::Rect(r) if r.rect.expand(1.0).contains(t.pos) => Some(r.fill),
            _ => None,
        });
        let fill = pal.bg.blend(fill.unwrap());
        (fill.blend(ink), fill)
    }

    /// What is pressed last is filled with the accent and read on it, and can be told from one that cannot be pressed: in the dark and
    /// the light style and with high contrast, in every scheme and with every accent.
    #[test]
    fn the_main_answer_is_told_from_one_that_is_off() {
        use theme::contrast;
        let grays = [0, 64, 128, 192, 255].map(|g| [g; 3]);
        let bright = [[255, 230, 0], [101, 0, 11], [40, 160, 90], [124, 84, 214]];
        let accents = || std::iter::once(None).chain(grays.into_iter().chain(bright).map(Some));
        for (s, dark) in yggdrasil_conf::scheme::SCHEMES.iter().flat_map(|s| [(s, true), (s, false)]) {
            for (accent, high) in accents().flat_map(|a| [(a, false), (a, true)]) {
                let pal = if high { theme::palette_with(dark, accent, true) } else { theme::palette_of(s, dark, accent) };
                let what = format!("{}, dark {dark}, {accent:?}, high contrast {high}", s.id);
                let ctx = egui::Context::default();
                ctx.all_styles_mut(|s| {
                    (s.visuals.panel_fill, s.visuals.override_text_color) = (pal.bg, Some(pal.text));
                    s.visuals.widgets.inactive.weak_bg_fill = pal.field;
                });
                let shapes = pictures(&ctx, LARGE, vec![], |ctx| {
                    window(id(), "Which?").show(ctx, |ui| {
                        let line = [dangerous("Delete", 0), quiet("Cancel", 1), main("On", 2)];
                        assert_eq!(answers(ui, &pal, line), None);
                        assert_eq!(answers(ui, &pal, [quiet("Back", 3).on(false), main("Off", 4).on(false)]), None);
                    });
                });
                let of = |words| colors(&shapes, &pal, words);
                let ((ink, fill), (gray, ground)) = (of("On"), of("Off"));
                assert_eq!((ink, fill), (pal.on_accent(), pal.accent), "{what}");
                assert!(contrast(ink, fill) >= yggdrasil_conf::contrast::STATUS, "{what}: {ink:?} on {fill:?}");
                // (an accent that is nearly the ground, as black is in the dark style, leaves the words to tell it)
                let (fills, words) = (contrast(fill, ground), contrast(ink, gray));
                assert!(fills >= 1.5 || words >= 2.0, "{what}: {fills} {words}");
                assert_eq!(of("Off"), of("Back"), "{what}: no accent is left in it");
                assert_eq!((of("Delete"), of("Cancel")), ((pal.red, pal.field), (pal.text, pal.field)), "{what}");
            }
        }
    }

    /// In whatever order an app names its answers, they stand in one, at the right and equally high: from the first frame on, and for
    /// Tab too. The words beside them are at the left.
    #[test]
    fn the_answers_stand_in_one_order() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let pal = theme::palette_with(true, None, false);
        let draw = |events: Vec<Event>| {
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, LARGE));
            let input = egui::RawInput { screen_rect, events, focused: true, ..Default::default() };
            let (mut pressed, mut area) = (None, Rect::NOTHING);
            let mut out = ctx.run_ui(input, |ui| {
                window(id(), "Which?").width(500.0).show(ui.ctx(), |ui| {
                    ui.label("A question");
                    area = ui.max_rect();
                    // (so an app keeps the keyboard in its question)
                    let nowhere = ui.memory(|m| m.focused().is_none());
                    let cancel = quiet("Cancel", 1).focus(nowhere);
                    let line = [main("Move it", 3), cancel, dangerous("Delete", 2), aside("Settings", 0)];
                    pressed = answers_beside(ui, &pal, "2 of 3", line);
                });
            });
            out.textures_delta.clear();
            let tree = out.platform_output.accesskit_update.unwrap();
            let on = tree.nodes.iter().find(|(id, _)| *id == tree.focus).and_then(|(_, n)| n.label()).unwrap_or_default().to_string();
            let mut all = vec![];
            for (_, n) in &tree.nodes {
                let name = n.label().or(n.value()).unwrap_or_default();
                if let (true, Some(b)) = (["Move it", "Cancel", "Delete", "Settings", "2 of 3"].contains(&name), n.bounds()) {
                    all.push((name.to_string(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))));
                }
            }
            all.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
            // (a label is there twice, its words on their own too)
            all.dedup_by(|a, b| a.0 == b.0);
            (pressed, on, area, all)
        };
        // (in the first frame a window is only measured)
        draw(vec![]);
        let (_, _, area, line) = draw(vec![]);
        for _ in 0..3 {
            assert_eq!(draw(vec![]).3, line, "nothing moves");
        }
        let names: Vec<_> = line.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Settings", "2 of 3", "Cancel", "Delete", "Move it"]);
        let at = |n: usize| line[n].1;
        assert_eq!((at(0).left(), at(4).right()), (area.left(), area.right()));
        assert!([at(2), at(3)].iter().zip([at(3), at(4)]).all(|(a, b)| b.left() - a.right() == GAP));
        assert!([0, 2, 3, 4].iter().all(|n| at(*n).y_range() == at(0).y_range() && at(*n).height() >= BUTTON.y));
        assert!((at(1).center().y - at(0).center().y).abs() <= 1.0);
        assert_eq!(draw(vec![]).1, "Cancel");
        for name in ["Delete", "Move it", "Settings", "Cancel", "Delete", "Move it"] {
            draw(key(Key::Tab));
            assert_eq!(draw(vec![]).1, name);
        }
        assert_eq!(draw(key(Key::Enter)).0, Some(3));
    }

    /// Where they do not fit side by side: the asides above the rest, and each below the other where that is too wide, too. All are
    /// whole, in the window, and apart.
    #[test]
    fn the_answers_go_on_more_lines_where_there_is_no_room() {
        let size = |kind, wide| (kind, vec2(wide, 28.0));
        let sizes = [size(Kind::Aside, 160.0), size(Kind::Quiet, 80.0), size(Kind::Main, 100.0)];
        let lefts = |all: &[Rect]| all.iter().map(|r| (r.left(), r.top())).collect::<Vec<_>>();
        for (room, words, beside, want) in [
            (400.0, 36.0, true, vec![(0.0, 0.0), (212.0, 0.0), (300.0, 0.0)]),
            (400.0, 37.0, false, vec![(0.0, 0.0), (212.0, 0.0), (300.0, 0.0)]),
            (356.0, 0.0, false, vec![(0.0, 0.0), (168.0, 0.0), (256.0, 0.0)]),
            (355.0, 0.0, false, vec![(0.0, 0.0), (167.0, 36.0), (255.0, 36.0)]),
            (188.0, 0.0, false, vec![(0.0, 0.0), (0.0, 36.0), (88.0, 36.0)]),
            (187.0, 0.0, false, vec![(27.0, 0.0), (27.0, 36.0), (27.0, 72.0)]),
        ] {
            let (b, all) = places(room, words, &sizes);
            assert_eq!((b && words > 0.0, lefts(&all)), (beside, want), "{room} {words}");
            assert!(all.iter().all(|r| r.left() >= 0.0 && r.right() <= room), "{room}: {all:?}");
            assert!((0..3).all(|a| (0..a).all(|b| !all[a].intersects(all[b]))), "{room}: {all:?}");
        }
        // a window that only closes, and one with an aside alone
        assert_eq!(lefts(&places(300.0, 0.0, &sizes[1..2]).1), [(220.0, 0.0)]);
        assert_eq!(lefts(&places(300.0, 0.0, &sizes[..1]).1), [(0.0, 0.0)]);
    }

    /// What is written small can be read: in a window it is larger than on the page.
    #[test]
    fn small_words_are_large_enough_to_read() {
        let mut size = 0.0;
        pictures(&egui::Context::default(), LARGE, vec![], |ctx| {
            window(id(), "Format it?").show(ctx, |ui| size = TextStyle::Small.resolve(ui.style()).size);
        });
        assert_eq!(size, 12.0);
    }
}
