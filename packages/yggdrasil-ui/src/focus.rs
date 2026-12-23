//! Where the keyboard is, for a window used without a mouse: one ring, the same around whatever has the keyboard (`ring`), and
//! a page that moves to it (`follow`). An app calls `ring` once, at the end of its frame, and `follow` at the end of what a
//! scroll area holds; nothing in between has to draw or know anything. The window buttons show the ring themselves (`chrome`).
//! A long list is one stop for Tab, not one for each of its lines (`line`).

use eframe::egui::{self, CornerRadius, Event, FocusDirection, Id, Key, Rect, Stroke, StrokeKind};

use crate::theme::Palette;

/// The room between a control and the ring: on a control filled with the accent a ring in the accent would not be seen.
const GAP: f32 = 2.0;
const WIDTH: f32 = 2.0;

/// What the ring looks like everywhere: a line in the accent colour.
pub fn stroke(pal: &Palette) -> Stroke {
    Stroke::new(WIDTH, pal.accent)
}

#[derive(Clone, Copy, Default)]
struct State {
    /// What the page last moved to: moved to once, so that it can still be scrolled away from.
    followed: Option<Id>,
    /// The mouse was pressed after the last key: the person sees where they click, and no ring is drawn.
    mouse: bool,
}

fn state<R>(ctx: &egui::Context, change: impl FnOnce(&mut State) -> R) -> R {
    ctx.data_mut(|d| change(d.get_temp_mut_or_default(Id::unique("keyboard-focus"))))
}

/// The ring around what has the keyboard, in any layer (a page, a dialog, an open list). Call it at the end of the frame: it
/// speaks of what was drawn before it. While the window is in the background there is none.
pub fn ring(ctx: &egui::Context, pal: &Palette) {
    let focused = ctx.memory(|m| m.focused());
    let at = focused.and_then(|id| ctx.viewport(|v| v.this_pass.widgets.get(id).copied()));
    let (active, clicked, typed) = ctx.input(|i| {
        let key = i.events.iter().any(|e| matches!(e, Event::Key { pressed: true, .. }));
        (i.focused, i.pointer.any_pressed(), key)
    });
    let mouse = state(ctx, |s| {
        // (what gets the keyboard before it is there, a list's next line, is moved to once it is)
        if focused.is_none() || at.is_some() {
            s.followed = focused;
        }
        s.mouse = (s.mouse || clicked) && !typed;
        s.mouse
    });
    let Some(w) = at.filter(|w| active && !mouse && w.interact_rect.is_positive()) else { return };
    // where a scroll area cuts the control off it cuts the ring off too, and nowhere else
    let (all, seen) = (w.rect, w.interact_rect);
    let side = |cut: bool, at: f32, open: f32| if cut { at } else { open };
    let clip = Rect::from_min_max(
        egui::pos2(
            side(seen.left() > all.left(), seen.left(), f32::NEG_INFINITY),
            side(seen.top() > all.top(), seen.top(), f32::NEG_INFINITY),
        ),
        egui::pos2(
            side(seen.right() < all.right(), seen.right(), f32::INFINITY),
            side(seen.bottom() < all.bottom(), seen.bottom(), f32::INFINITY),
        ),
    );
    let corners = ctx.global_style().visuals.widgets.inactive.corner_radius + CornerRadius::same(GAP as u8);
    ctx.layer_painter(w.layer_id).with_clip_rect(clip).rect_stroke(all.expand(GAP), corners, stroke(pal), StrokeKind::Outside);
}

/// Moves the scroll area `ui` is in to what has just got the keyboard in it, ring and all; true when it did. Call it last in
/// the scroll area. For one scroll area in another, the outer one then has to show the inner one (`Ui::scroll_to_rect`).
pub fn follow(ui: &egui::Ui) -> bool {
    let ctx = ui.ctx();
    let Some(id) = ctx.memory(|m| m.focused()).filter(|id| state(ctx, |s| s.followed != Some(*id))) else { return false };
    let Some(w) = ctx.viewport(|v| v.this_pass.widgets.get(id).copied()) else { return false };
    if w.layer_id != ui.layer_id() || !ui.min_rect().intersects(w.rect) {
        return false;
    }
    state(ctx, |s| s.followed = Some(id));
    ui.scroll_to_rect(w.rect.expand(GAP + WIDTH), None);
    true
}

/// The keys of a list that is one stop for Tab, as lists are elsewhere: from the line that has the keyboard (`r`, line `at` of
/// `len`) the arrow keys go to the next one, Page Up and Down ten on, Home and End to its ends. The line they go to, for the
/// caller to give the keyboard to. Only the line at the stop may sense `Sense::click()`; the others are for the mouse
/// (`Sense::CLICK`).
pub fn line(r: &egui::Response, at: usize, len: usize) -> Option<usize> {
    if !r.has_focus() || len == 0 {
        return None;
    }
    let (by, home, end) = r.ctx.input(|i| {
        let n = |key| i.num_presses(key) as isize;
        let by = n(Key::ArrowDown) - n(Key::ArrowUp) + 10 * (n(Key::PageDown) - n(Key::PageUp));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast, palette_with};
    use eframe::egui::{vec2, Color32, Modifiers, Pos2, Sense, Shape};

    /// A frame of a small window, 200 points high.
    fn draw(ctx: &egui::Context, events: Vec<Event>, page: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0)));
        let time = Some(ctx.input(|i| i.time) + 0.1);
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
        // the wheel: the last button half out of sight, then all of it
        let wheel = |y: f32| {
            let (unit, phase, source) = (egui::MouseWheelUnit::Point, egui::TouchPhase::Move, egui::MouseWheelSource::Wheel);
            vec![
                Event::PointerMoved(Pos2::new(50.0, 50.0)),
                Event::MouseWheel { unit, phase, source, delta: vec2(0.0, y), modifiers: Modifiers::NONE },
            ]
        };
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
}
