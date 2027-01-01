//! Where the keyboard is, for a window used without a mouse: one ring, the same around whatever has the keyboard (`ring`), and
//! a page that moves to it (`follow`). An app calls `ring` once, at the end of its frame, and `follow` at the end of what a
//! scroll area holds; nothing in between has to draw or know anything. The window buttons show the ring themselves (`chrome`).
//! A long list is one stop for Tab, not one for each of its lines (`line`), and one that scrolls by itself in the page is a `list`.
//! An app that draws no ring calls `watch` instead.

use eframe::egui::{self, vec2, CornerRadius, Event, FocusDirection, Id, Key, Modifiers, Rect, Stroke, StrokeKind};

use crate::theme::Palette;

/// The room between a control and the ring: on a control filled with the accent a ring in the accent would not be seen.
const GAP: f32 = 2.0;
const WIDTH: f32 = 2.0;
/// The frames in one place that make a page still (egui draws the first one after it was asked to move where it was).
const STILL: u8 = 3;

/// What the ring looks like everywhere: a line in the accent colour.
pub fn stroke(pal: &Palette) -> Stroke {
    Stroke::new(WIDTH, pal.accent)
}

#[derive(Clone, Copy, Default)]
struct State {
    /// What the page last moved to: moved to once, so that it can still be scrolled away from.
    followed: Option<Id>,
    /// What a row in it last moved sideways to (`beside`).
    aside: Option<Id>,
    /// What had the keyboard at the end of the last frame, where that was, and the window's size, in points.
    had: Option<Id>,
    place: Option<Rect>,
    size: egui::Vec2,
    /// For how many frames it has been in one place since it got the keyboard, up to `STILL`; then the page looks at it `again`.
    still: u8,
    again: bool,
    /// The mouse was pressed after the last key: the person sees where they click, and no ring is drawn.
    mouse: bool,
    /// The page was scrolled after the last key: it stays there, also when what has the keyboard moves.
    away: bool,
}

fn state<R>(ctx: &egui::Context, change: impl FnOnce(&mut State) -> R) -> R {
    ctx.data_mut(|d| change(d.get_temp_mut_or_default(Id::unique("keyboard-focus"))))
}

/// The ring around what has the keyboard, in any layer (a page, a dialog, an open list). Call it at the end of the frame: it
/// speaks of what was drawn before it. While the window is in the background there is none.
pub fn ring(ctx: &egui::Context, pal: &Palette) {
    watch(ctx);
    let focused = ctx.memory(|m| m.focused());
    let at = focused.and_then(|id| ctx.viewport(|v| v.this_pass.widgets.get(id).copied()));
    let active = ctx.input(|i| i.focused);
    let mouse = state(ctx, |s| {
        // (what gets the keyboard before it is there, a list's next line, is moved to once it is)
        if focused.is_none() || at.is_some() {
            s.followed = focused;
        }
        s.mouse
    });
    let Some(w) = at.filter(|w| active && !mouse && w.interact_rect.is_positive()) else { return };
    // where a scroll area cuts the control off it cuts the ring off too, and nowhere else
    let (all, seen) = (w.rect, w.interact_rect);
    let side = |cut: bool, at: f32, open: f32| if cut { at } else { open };
    // (by more than a point: places are rounded to whole pixels)
    let clip = Rect::from_min_max(
        egui::pos2(
            side(seen.left() > all.left() + 1.0, seen.left(), f32::NEG_INFINITY),
            side(seen.top() > all.top() + 1.0, seen.top(), f32::NEG_INFINITY),
        ),
        egui::pos2(
            side(seen.right() < all.right() - 1.0, seen.right(), f32::INFINITY),
            side(seen.bottom() < all.bottom() - 1.0, seen.bottom(), f32::INFINITY),
        ),
    );
    let corners = ctx.global_style().visuals.widgets.inactive.corner_radius + CornerRadius::same(GAP as u8);
    ctx.layer_painter(w.layer_id).with_clip_rect(clip).rect_stroke(all.expand(GAP), corners, stroke(pal), StrokeKind::Outside);
}

/// Moves the page `ui`, a scroll area's, to what has just got the keyboard in it, ring and all, and with Page Up and Down: Tab
/// goes to controls, never to the text below them. Call it last in the scroll area. A list that scrolls by itself within the
/// page is a `list`.
pub fn follow(ui: &egui::Ui) {
    show(ui);
    if ui.memory(|m| m.allows_interaction(ui.layer_id())) {
        let n = |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key)) as f32;
        let pages = n(Key::PageUp) - n(Key::PageDown);
        if pages != 0.0 {
            state(ui.ctx(), |s| s.away = true);
            ui.scroll_with_delta(vec2(0.0, 0.8 * pages * ui.clip_rect().height()));
        }
    }
}

/// The same without Page Up and Down: for a scroll area beside others (a side bar), where they are not for this one.
pub fn show(ui: &egui::Ui) {
    if let Some(at) = arrived(ui) {
        bring(ui, at);
    }
}

/// The same in a row that goes sideways: `clear` points beside the control are in sight too, where it fades out at its ends. A page
/// that the row is in moves up or down to it by its own `follow`.
pub fn beside(ui: &egui::Ui, clear: f32) {
    let ctx = ui.ctx();
    let focused = ctx.memory(|m| m.focused()).filter(|id| state(ctx, |s| s.aside != Some(*id) || s.again));
    if let Some((id, at)) = focused.and_then(|id| Some((id, place(ui, id)?))) {
        state(ctx, |s| s.aside = Some(id));
        ui.scroll_to_rect(at.expand2(vec2(clear, 0.0)), None);
    }
}

/// Moves the page `ui`, a scroll area's, until `r` is in sight. egui keeps the room between two controls on both sides of it: for one
/// that is nearly as high as the page there is no such room, and the page would stay where it is or go the other way.
fn bring(ui: &egui::Ui, r: Rect) {
    let (seen, gap) = (ui.clip_rect(), ui.spacing().item_spacing.y);
    let spare = seen.height() - r.height();
    if !(0.0..2.0 * gap).contains(&spare) {
        return ui.scroll_to_rect(r, None);
    }
    let room = spare / 2.0;
    let by = match (r.top() < seen.top(), r.bottom() > seen.bottom()) {
        (true, _) => r.top() - room - seen.top(),
        (_, true) => r.bottom() + room - seen.bottom(),
        _ => return,
    };
    // (what is to be in the middle goes there exactly, without the gap)
    ui.scroll_to_rect(Rect::from_center_size(seen.center() + vec2(0.0, by), egui::Vec2::ZERO), Some(egui::Align::Center));
}

/// Where what has just got the keyboard is, with its ring, when it was drawn in `ui` (which `ui`'s own rectangle does not tell:
/// scrolled, it reaches over what is above and below the scroll area). The caller has moved to it then: it is told once, and
/// once more when all is still (`watch`).
fn arrived(ui: &egui::Ui) -> Option<Rect> {
    let ctx = ui.ctx();
    let id = ctx.memory(|m| m.focused()).filter(|id| state(ctx, |s| s.followed != Some(*id) || s.again))?;
    let at = place(ui, id)?;
    state(ctx, |s| (s.followed, s.again) = (Some(id), false));
    Some(at)
}

/// Where the control `id` is, with its ring, when it was drawn in `ui`.
fn place(ui: &egui::Ui, id: Id) -> Option<Rect> {
    ui.ctx().viewport(|v| {
        let widgets = &v.this_pass.widgets;
        let ((layer, start), (its_layer, place)) = (widgets.order(ui.unique_id())?, widgets.order(id)?);
        (its_layer == layer && place > start).then(|| widgets.get(id).map(|w| w.rect.expand(GAP + WIDTH)))?
    })
}

/// A list that scrolls by itself (`area`) within a page that may scroll too. It moves to the line that has just got the keyboard,
/// and the page to the list, or to that line when the list is taller than what is seen of the page; a control outside the list
/// moves nothing in it. `lines` draws the list, from the part of it that is seen (as `ScrollArea::show_viewport` gives it), and
/// returns the line to show in its middle, if there is one now.
pub fn list(ui: &mut egui::Ui, area: egui::ScrollArea, lines: impl FnOnce(&mut egui::Ui, Rect) -> Option<Rect>) {
    let shown = area.show_viewport(ui, |ui, viewport| {
        // all of the list, also where the page cuts it off: egui's own scrolling only knows the part in sight, and goes too far
        let seen = Rect::from_min_size(ui.max_rect().min + viewport.min.to_vec2(), viewport.size());
        let middle = lines(ui, viewport);
        let line = arrived(ui);
        let by = match (middle, line) {
            (Some(r), _) => seen.center().y - r.center().y,
            (None, Some(r)) if r.top() < seen.top() => seen.top() - r.top(),
            (None, Some(r)) => (seen.bottom() - r.bottom()).min(0.0),
            _ => return None,
        };
        // (not past its ends)
        let all = ui.min_rect();
        let by = by.min(seen.top() - all.top()).max((seen.bottom() - all.bottom()).min(0.0));
        if by != 0.0 {
            ui.scroll_with_delta(vec2(0.0, by));
        }
        line.map(|r| r.translate(vec2(0.0, by)))
    });
    if let Some(line) = shown.inner {
        let whole = shown.inner_rect.height() <= ui.clip_rect().height();
        bring(ui, if whole { shown.inner_rect } else { line });
    }
}

/// Where the keyboard goes, from one frame to the next. `ring` calls it; an app without that calls it at the end of its frame.
pub fn watch(ctx: &egui::Context) {
    let focused = ctx.memory(|m| m.focused());
    let place = focused.and_then(|id| ctx.viewport(|v| v.this_pass.widgets.get(id).map(|w| w.rect)));
    let size = ctx.content_rect().size();
    let (clicked, typed, wheel) = ctx.input(|i| {
        let key = i.events.iter().any(|e| matches!(e, Event::Key { pressed: true, .. }));
        (i.pointer.any_pressed(), key, i.events.iter().any(|e| matches!(e, Event::MouseWheel { .. })))
    });
    let (went, looking) = state(ctx, |s| {
        s.mouse = (s.mouse || clicked) && !typed;
        let went = std::mem::replace(&mut s.had, focused) != focused;
        // Looked at again once it is still: a page asked to move while it moves stops at the wrong place (egui adds what is
        // missing to a place it has already left), and a window made smaller, larger text, or a page that grew above it takes it
        // out of sight.
        s.away &= !typed && !went;
        let pushed = !went && s.place.is_some() && s.place != place && !s.away;
        if std::mem::replace(&mut s.size, size) != size && !s.mouse || went || pushed {
            s.still = 0;
        }
        if clicked || wheel {
            (s.still, s.away) = (STILL, true);
        }
        let looking = s.still < STILL && place.is_some();
        if looking {
            s.still = if s.place == place { s.still + 1 } else { 0 };
        }
        s.again = looking && s.still == STILL;
        s.aside = s.aside.filter(|_| s.aside == focused);
        s.place = place;
        (went && !s.mouse, looking)
    });
    if looking {
        ctx.request_repaint();
    }
    if let Some(id) = focused.filter(|_| went) {
        close_left_lists(ctx, id);
    }
}

/// Closes an open list (a drop-down's, a menu's) that the keyboard has left with Tab, for `id`. egui leaves it open, over what
/// has the keyboard then: a key would change what nobody sees.
fn close_left_lists(ctx: &egui::Context, id: Id) {
    let left = ctx.viewport(|v| {
        let open: Vec<Id> = v.this_pass.layers.values().flat_map(|l| l.open_popups.iter().copied()).collect();
        let at = v.this_pass.widgets.get(id).or_else(|| v.prev_pass.widgets.get(id));
        // in a list, or at the button that opened one (egui names a list after its button)
        let there = open.contains(&id.with("popup")) || at.is_none_or(|w| open.contains(&w.layer_id.id));
        !open.is_empty() && !there
    });
    if left {
        egui::Popup::close_all(ctx);
        ctx.request_repaint();
    }
}

/// The keys of a list that is one stop for Tab, as lists are elsewhere: from the line that has the keyboard (`r`, line `at` of
/// `len`) the arrow keys go to the next one, Page Up and Down ten on, Home and End to its ends. The line they go to, for the
/// caller to give the keyboard to. Only the line at the stop may sense `Sense::click()`; the others are for the mouse
/// (`Sense::CLICK`).
pub fn line(r: &egui::Response, at: usize, len: usize) -> Option<usize> {
    if !r.has_focus() || len == 0 {
        return None;
    }
    let (by, home, end) = r.ctx.input_mut(|i| {
        let by = i.num_presses(Key::ArrowDown) as isize - i.num_presses(Key::ArrowUp) as isize;
        // (taken: they would move the page too)
        let mut pages = |key| i.count_and_consume_key(Modifiers::NONE, key) as isize;
        let by = by + 10 * (pages(Key::PageDown) - pages(Key::PageUp));
        (by, i.key_pressed(Key::Home), i.key_pressed(Key::End))
    });
    // egui would go from the list to whatever is above or below it
    if r.ctx.input(|i| i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp)) {
        r.ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
    }
    let to = match (home, end) {
        (true, _) => 0,
        (_, true) => len - 1,
        _ => at.saturating_add_signed(by).min(len - 1),
    };
    (to != at).then_some(to)
}

/// A list whose search field keeps the keyboard while the arrow keys choose in the list: a screen reader says the chosen `line` as if
/// the keyboard were on it. Not while something is typed, or the field would not be heard.
pub fn stands_for(field: &egui::Response, line: &egui::Response) {
    field.ctx.accesskit_node_builder(field.id, |node| node.set_active_descendant(line.id.accesskit_id()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast, palette_with};
    use eframe::egui::{Color32, Pos2, Sense, Shape};

    /// A frame of a small window, 200 points high.
    fn draw(ctx: &egui::Context, events: Vec<Event>, page: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        draw_after(ctx, 0.1, events, page)
    }

    fn draw_after(
        ctx: &egui::Context,
        seconds: f64,
        events: Vec<Event>,
        page: impl FnMut(&mut egui::Ui),
    ) -> Vec<egui::epaint::ClippedShape> {
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0) / ctx.zoom_factor()));
        let time = Some(ctx.input(|i| i.time) + seconds);
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, time, events, focused: true, ..Default::default() }, page);
        out.textures_delta.clear();
        out.shapes
    }

    fn press(key: Key) -> Vec<Event> {
        vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]
    }

    fn tab() -> Vec<Event> {
        press(Key::Tab)
    }

    /// The rings in a picture: where each is, and how far it may be seen.
    fn rings(shapes: &[egui::epaint::ClippedShape], pal: &Palette) -> Vec<(Rect, Rect)> {
        let ring = |s: &egui::epaint::ClippedShape| match &s.shape {
            Shape::Rect(r) if r.stroke == stroke(pal) && r.fill == Color32::TRANSPARENT => Some((r.rect, s.clip_rect)),
            _ => None,
        };
        shapes.iter().filter_map(ring).collect()
    }

    /// The ring is around a button filled with the accent, clear of it, in a colour that stands out from the page (WCAG: 3 to 1)
    /// on the light, the dark and both high-contrast palettes; it goes when the mouse is used, and comes back with a key.
    #[test]
    fn the_ring_is_around_what_has_the_keyboard_and_is_seen_on_every_palette() {
        for (dark, high) in [(true, false), (false, false), (true, true), (false, true)] {
            let pal = palette_with(dark, None, high);
            assert!(contrast(stroke(&pal).color, pal.bg) >= 3.0, "dark {dark}, high contrast {high}");
            let ctx = egui::Context::default();
            let mut at = Rect::NOTHING;
            let mut page = |ui: &mut egui::Ui| {
                at = ui.add(egui::Button::new("Next").fill(pal.accent)).rect;
                ring(ui.ctx(), &pal);
            };
            assert_eq!(rings(&draw(&ctx, vec![], &mut page), &pal).len(), 0, "nothing has the keyboard");
            let shown = rings(&draw(&ctx, tab(), &mut page), &pal);
            let press = |pressed| Event::PointerButton {
                pos: Pos2::new(250.0, 150.0),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let clicked = rings(&draw(&ctx, vec![press(true)], &mut page), &pal).len();
            draw(&ctx, vec![press(false)], &mut page);
            let typed = rings(&draw(&ctx, tab(), &mut page), &pal).len();
            assert_eq!((clicked, typed), (0, 1), "the mouse, then a key");
            assert_eq!(shown.iter().map(|r| r.0).collect::<Vec<_>>(), [at.expand(GAP)]);
        }
    }

    /// In a scroll area longer than the window, Tab moves the page to each button it stops at, with room for the ring, and the
    /// page can be scrolled away from it; what the area cuts off takes its part of the ring with it.
    #[test]
    fn the_page_moves_to_what_has_the_keyboard_once() {
        let pal = crate::theme::palette(true);
        let ctx = egui::Context::default();
        let mut offset = 0.0;
        let mut seen = vec![Rect::NOTHING; 20];
        let mut page = |ui: &mut egui::Ui| {
            ui.add_space(8.0);
            offset = egui::ScrollArea::vertical()
                .max_height(150.0)
                .show(ui, |ui| {
                    for r in &mut seen {
                        *r = ui.horizontal(|ui| (ui.add_space(8.0), ui.button("One of twenty").rect).1).inner;
                    }
                    follow(ui);
                })
                .state
                .clamped_offset()
                .y;
            ring(ui.ctx(), &pal);
            (offset, seen.clone())
        };
        let mut last = (0.0, vec![]);
        let mut frame = |events: Vec<Event>| {
            let shapes = draw(&ctx, events, |ui| last = page(ui));
            (last.0, last.1.clone(), rings(&shapes, &pal))
        };
        frame(vec![]);
        for n in 0..20 {
            frame(tab());
            for _ in 0..10 {
                frame(vec![]);
            }
            let (_, at, ring) = frame(vec![]);
            assert_eq!(ring.len(), 1, "button {n}");
            let (r, clip) = ring[0];
            assert_eq!(r, at[n].expand(GAP), "around button {n}");
            assert!(
                r.top() >= WIDTH && r.bottom() <= 160.0 && clip.contains_rect(r),
                "button {n} is in sight, ring and all: {r:?} {clip:?}"
            );
        }
        let (down, ..) = frame(vec![]);
        assert!(down > 100.0, "{down}");
        // the wheel, as soon as it has the keyboard: the last button half out of sight, then all of it
        let wheel = |y: f32| {
            let (unit, phase, source) = (egui::MouseWheelUnit::Point, egui::TouchPhase::Move, egui::MouseWheelSource::Wheel);
            vec![
                Event::PointerMoved(Pos2::new(50.0, 50.0)),
                Event::MouseWheel { unit, phase, source, delta: vec2(0.0, y), modifiers: Modifiers::NONE },
            ]
        };
        let last = ctx.memory(|m| m.focused()).expect("a button has the keyboard");
        ctx.memory_mut(|m| m.surrender_focus(last));
        frame(vec![]);
        ctx.memory_mut(|m| m.request_focus(last));
        frame(wheel(200.0));
        for _ in 0..20 {
            frame(vec![]);
        }
        let (up, at, ring) = frame(vec![]);
        assert!(up < down - 100.0, "it stays where it was scrolled to: {up}");
        assert!(at[19].top() > 160.0 && ring.is_empty(), "no ring over what is below the area: {ring:?}");
    }

    /// A list of 30 lines between two buttons is one stop for Tab; the arrow keys, Page Up and Down, Home and End move within
    /// it, also twice in a frame and in one frame after another (a slow computer), and never out of it.
    #[test]
    fn a_list_is_one_stop_and_its_keys_stay_in_it() {
        let ctx = egui::Context::default();
        let mut at = 3;
        let mut frame = |events: Vec<Event>| {
            draw(&ctx, events, |ui| {
                let _ = ui.button("Above");
                let mut to = None;
                for i in 0..30 {
                    let sense = if i == at { Sense::click() } else { Sense::CLICK };
                    let r = ui.interact(ui.available_rect_before_wrap(), Id::unique(("line", i)), sense);
                    if i == at {
                        to = line(&r, at, 30);
                    }
                }
                if let Some(to) = to {
                    at = to;
                    ui.memory_mut(|m| m.request_focus(Id::unique(("line", to))));
                }
                let _ = ui.button("Below");
            });
            ctx.memory(|m| m.focused()).and_then(|id| (0..30).find(|i| id == Id::unique(("line", *i))))
        };
        assert_eq!((frame(vec![]), frame(tab()), frame(vec![])), (None, None, None), "the button above");
        frame(tab());
        assert_eq!(frame(vec![]), Some(3));
        let twice = [press(Key::ArrowDown), press(Key::ArrowDown)].concat();
        assert_eq!((frame(twice), frame(press(Key::ArrowDown)), frame(press(Key::ArrowUp))), (Some(5), Some(6), Some(5)));
        assert_eq!((frame(press(Key::PageDown)), frame(press(Key::PageUp))), (Some(15), Some(5)));
        assert_eq!((frame(press(Key::End)), frame(press(Key::ArrowDown)), frame(vec![])), (Some(29), Some(29), Some(29)));
        assert_eq!((frame(press(Key::Home)), frame(press(Key::ArrowUp)), frame(vec![])), (Some(0), Some(0), Some(0)));
        frame(tab());
        let next = frame(vec![]);
        assert!(next.is_none() && ctx.memory(|m| m.focused()).is_some(), "the button below: {next:?}");
    }

    /// Frames until everything is still.
    fn settle(ctx: &egui::Context, mut page: impl FnMut(&mut egui::Ui)) {
        for _ in 0..15 {
            draw(ctx, vec![], &mut page);
        }
    }

    /// A page 150 points high, longer than that: two buttons, a list 60 high of 20 lines, a button, as long again. Where the
    /// list and the page are scrolled to, and what is seen of each control.
    #[derive(Default)]
    struct Page {
        list: f32,
        page: f32,
        seen: Vec<(&'static str, usize, Rect, Rect)>,
    }

    impl Page {
        fn show(&mut self, ui: &mut egui::Ui) {
            self.seen.clear();
            let button = |ui: &mut egui::Ui, seen: &mut Vec<_>, name: &'static str, n: usize| {
                let r = ui.push_id((name, n), |ui| ui.button(name)).inner;
                seen.push((name, n, r.rect, r.interact_rect));
                r.rect
            };
            let shown = egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                button(ui, &mut self.seen, "Above", 0);
                button(ui, &mut self.seen, "Above", 1);
                list(ui, egui::ScrollArea::vertical().id_salt("list").max_height(60.0), |ui, viewport| {
                    self.list = viewport.top();
                    for n in 0..20 {
                        button(ui, &mut self.seen, "Line", n);
                    }
                    None
                });
                button(ui, &mut self.seen, "Below", 0);
                ui.add_space(300.0);
                button(ui, &mut self.seen, "Below", 1);
                follow(ui);
            });
            self.page = shown.state.clamped_offset().y;
            watch(ui.ctx());
        }

        /// The keyboard goes to a control `tabs` further on, a frame for each; then all of it is in sight, with room for the ring.
        fn go(&mut self, ctx: &egui::Context, tabs: usize, to: (&str, usize)) {
            for _ in 0..tabs {
                draw(ctx, tab(), |ui| self.show(ui));
            }
            settle(ctx, |ui| self.show(ui));
            let has = |r: &Rect| ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)).is_some_and(|f| f.rect == *r);
            let (name, n, all, seen) = self.seen.iter().find(|(_, _, r, _)| has(r)).expect("something has the keyboard");
            assert_eq!((*name, *n), to);
            assert_eq!(all, seen, "{to:?} is in sight");
        }
    }

    /// The keyboard moves a list to the list's own lines, and nothing outside it moves it, though all its lines together reach
    /// over what is above and below it; the page then goes to the control itself. The same once the text is larger.
    #[test]
    fn a_list_moves_to_its_own_lines_and_the_page_to_the_rest() {
        let ctx = egui::Context::default();
        let mut p = Page::default();
        settle(&ctx, |ui| p.show(ui));
        p.go(&ctx, 1, ("Above", 0));
        p.go(&ctx, 1, ("Above", 1));
        assert_eq!((p.list, p.page), (0.0, 0.0));
        p.go(&ctx, 1, ("Line", 0));
        p.go(&ctx, 15, ("Line", 15));
        let down = p.list;
        assert!(down > 200.0, "{down}");
        // half of the page is seen now, without the end of the list
        ctx.set_zoom_factor(2.0);
        p.go(&ctx, 0, ("Line", 15));
        assert!(p.page > 0.0);
        ctx.set_zoom_factor(1.0);
        p.go(&ctx, 5, ("Below", 0));
        let end = p.list;
        assert!(end > down, "{end}");
        p.go(&ctx, 1, ("Below", 1));
        assert!(p.page > 200.0, "{}", p.page);
        p.go(&ctx, 1, ("Above", 0));
        assert_eq!((p.list, p.page), (end, 0.0), "the page moves to it, the list stays");
        // Shift+Tab, to a line from outside the list
        let back = |ctx: &egui::Context, p: &mut Page| {
            let modifiers = Modifiers::SHIFT;
            let key = |pressed| Event::Key { key: Key::Tab, physical_key: None, pressed, repeat: false, modifiers };
            draw(ctx, vec![key(true), key(false)], |ui| p.show(ui));
        };
        back(&ctx, &mut p);
        p.go(&ctx, 0, ("Below", 1));
        back(&ctx, &mut p);
        p.go(&ctx, 0, ("Below", 0));
        back(&ctx, &mut p);
        p.go(&ctx, 0, ("Line", 19));
        assert_eq!(p.list, end);
    }

    /// Tab held down goes on while the page still moves to the last control; where it stops, that one is in sight.
    #[test]
    fn the_page_keeps_up_with_tab() {
        for (tabs, seconds) in (1..12).flat_map(|tabs| [(tabs, 0.1), (tabs, 0.02)]) {
            let ctx = egui::Context::default();
            let mut page = |ui: &mut egui::Ui| {
                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    for n in 0..12 {
                        let _ = ui.button("One of twelve");
                        ui.add_space(20.0 * n as f32);
                    }
                    follow(ui);
                });
                watch(ui.ctx());
            };
            draw(&ctx, vec![], &mut page);
            for n in 0..tabs + 60 {
                draw_after(&ctx, seconds, if n < tabs { tab() } else { vec![] }, &mut page);
            }
            let r = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)).expect("a button has the keyboard");
            assert_eq!(r.interact_rect, r.rect, "after {tabs}, {seconds} s apart");
        }
    }

    /// A list as high as the page, or nearly: from below and from above it the page goes to all of it.
    #[test]
    fn a_list_as_high_as_the_page_is_wholly_in_sight() {
        for high in (144..=150).map(|h| h as f32) {
            let ctx = egui::Context::default();
            let mut spots = vec![];
            let mut frames = |keep: usize| {
                for n in 0..40 {
                    draw(&ctx, vec![], |ui| {
                        egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                            // (less than the gap: that much of the list is out of sight at first)
                            ui.spacing_mut().item_spacing.y = 8.0;
                            ui.add_space(6.0);
                            // (as the time zones are: one that takes only the room it finds is never cut off)
                            let (place, _) = ui.allocate_exact_size(vec2(200.0, high), Sense::hover());
                            let mut place = ui.new_child(egui::UiBuilder::new().max_rect(place));
                            list(&mut place, egui::ScrollArea::vertical().id_salt("list"), |ui, _| {
                                spots = (0..20).map(|_| ui.button("A line")).collect();
                                None
                            });
                            ui.add_space(6.0);
                            follow(ui);
                        });
                        if n == 0 {
                            spots[keep].request_focus();
                        }
                        watch(ui.ctx());
                    });
                }
                assert_eq!(spots[keep].interact_rect, spots[keep].rect, "line {keep} of a list {high} high");
            };
            for line in [19, 0, 19, 10, 0] {
                frames(line);
            }
        }
    }

    /// What has the keyboard stays in sight when the page grows above it (a larger font chosen there, a line that appears), and is
    /// left alone where the person has scrolled the page away from it, until the next key.
    #[test]
    fn a_page_that_grows_keeps_what_has_the_keyboard_in_sight() {
        let ctx = egui::Context::default();
        let frames = |events: Vec<Event>, above: f32| {
            let (mut seen, mut all) = (Rect::NOTHING, Rect::NOTHING);
            for n in 0..40 {
                draw(&ctx, if n == 0 { events.clone() } else { vec![] }, |ui| {
                    egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                        ui.add_space(above);
                        let r = ui.button("Larger");
                        (seen, all) = (r.interact_rect, r.rect);
                        ui.add_space(600.0);
                        follow(ui);
                    });
                    watch(ui.ctx());
                });
            }
            seen == all
        };
        let wheel = |y: f32| {
            let (unit, phase, source) = (egui::MouseWheelUnit::Point, egui::TouchPhase::Move, egui::MouseWheelSource::Wheel);
            let wheel = Event::MouseWheel { unit, phase, source, delta: vec2(0.0, y), modifiers: Modifiers::NONE };
            vec![Event::PointerMoved(Pos2::new(50.0, 50.0)), wheel]
        };
        assert!(frames(tab(), 100.0));
        assert!(frames(vec![], 300.0), "the page grew by more than it shows");
        assert!(frames(vec![], 40.0) && frames(vec![], 400.0), "and again");
        for away in [wheel(-300.0), press(Key::PageDown)] {
            assert!(!frames(away, 400.0), "scrolled away from");
            assert!(!frames(vec![], 380.0), "it stays away");
            assert!(frames(press(Key::Enter), 400.0), "a key brings it back");
        }
    }

    /// Page Down moves the page by most of what is seen of it (for the text that Tab never comes to), but not while they move in a
    /// list or are for a dialog above the page.
    #[test]
    fn the_page_keys_move_the_page() {
        let ctx = egui::Context::default();
        let (mut p, mut at, mut dialog) = (0.0, 0, false);
        let mut frames = |events: Vec<Event>, over: bool| {
            dialog |= over;
            for n in 0..10 {
                draw(&ctx, if n == 0 { events.clone() } else { vec![] }, |ui| {
                    let shown = egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                        let r = ui.button("A line of ten");
                        if let Some(to) = line(&r, at, 10) {
                            at = to;
                        }
                        ui.add_space(1000.0);
                        follow(ui);
                    });
                    p = shown.state.clamped_offset().y;
                    if dialog {
                        egui::Modal::new(Id::unique("dialog")).show(ui.ctx(), |ui| ui.label("A question"));
                    }
                });
            }
            (p, at)
        };
        frames(vec![], false);
        assert_eq!(frames(press(Key::PageDown), false), (120.0, 0));
        assert_eq!(frames(press(Key::PageUp), false), (0.0, 0));
        assert_eq!(frames(tab(), false), (0.0, 0));
        assert_eq!(frames(press(Key::PageDown), false), (0.0, 9), "the line has the keyboard");
        frames(vec![], true);
        assert_eq!(frames(press(Key::PageDown), false).0, 0.0, "a dialog over the page");
    }

    /// An open drop-down closes as Tab or Shift+Tab goes on from it, and not before: neither as it opens, nor while the arrow keys
    /// go through it, nor when the mouse opened it and something else has the keyboard.
    #[test]
    fn an_open_list_closes_when_the_keyboard_leaves_it() {
        let ctx = egui::Context::default();
        let mut combo = Rect::NOTHING;
        let mut frames = |events: Vec<Event>| {
            let mut open = false;
            for n in 0..4 {
                draw(&ctx, if n == 0 { events.clone() } else { vec![] }, |ui| {
                    let _ = ui.button("Above");
                    let list = egui::ComboBox::from_id_salt("list").show_ui(ui, |ui| {
                        for name in ["One", "Two", "Three"] {
                            let _ = ui.selectable_label(false, name);
                        }
                    });
                    combo = list.response.rect;
                    let _ = ui.button("Below");
                    watch(ui.ctx());
                    open = egui::ComboBox::is_open(ui.ctx(), list.response.id);
                });
            }
            (open, combo.center())
        };
        let key = |key, modifiers| vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }];
        for back in [Modifiers::NONE, Modifiers::SHIFT] {
            frames(vec![]);
            ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(Id::NULL)));
            assert!(!frames(tab()).0 && !frames(tab()).0, "closed");
            assert!(frames(press(Key::Enter)).0, "Enter opens it");
            assert!(frames(press(Key::ArrowDown)).0 && frames(press(Key::ArrowDown)).0, "the arrow keys stay in it");
            let mut stops = 0;
            while frames(key(Key::Tab, back)).0 {
                stops += 1;
                assert!(stops < 5, "{back:?}: still open");
            }
        }
        // the mouse, and "Above" gets the keyboard by itself
        ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(Id::NULL)));
        let (_, pos) = frames(tab());
        let above = ctx.memory(|m| m.focused()).expect("the button above");
        let click = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frames(vec![Event::PointerMoved(pos)]);
        frames(vec![click(true)]);
        assert!(frames(vec![click(false)]).0, "the mouse opens it");
        ctx.memory_mut(|m| m.surrender_focus(above));
        frames(vec![]);
        ctx.memory_mut(|m| m.request_focus(above));
        assert!(frames(vec![]).0, "Tab did not take it there");
    }
}
