//! The small windows that an app opens inside its own window: a question, a form, what there is to know of a file. All of them are
//! made here and look the same (YGG-835): the page's own ground with a line around it and round corners, the title as a plain line in
//! that ground, the same room on every side, and buttons with room around their words.
//!
//! The answer that does something comes first in the line of buttons, the one that changes nothing ("Cancel", "Close") after it.

use std::sync::Arc;

use eframe::egui::{self, vec2, Align2, Color32, FontId, Id, Key, LayerId, Margin, Modifiers, Order, Rect, Sense, Stroke, Vec2};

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

/// Its ground and its edges, without the room inside.
pub fn frame(style: &egui::Style) -> egui::Frame {
    egui::Frame::window(style).fill(style.visuals.panel_fill.to_opaque()).corner_radius(12).inner_margin(0).shadow(egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(90),
    })
}

/// How the controls in it look: as on the page, each with a line around it.
fn look(ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding = vec2(10.0, 4.0);
    // a line is as high as a button from its start, so the words beside one stand in its middle
    let button = ui.text_style_height(&egui::TextStyle::Button) + 8.0;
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
                    button = (
                        r.rect,
                        ui.painter().layout_no_wrap("Move it".into(), egui::TextStyle::Button.resolve(ui.style()), pal.text).size(),
                    );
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
}
