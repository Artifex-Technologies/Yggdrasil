//! Rows that go sideways where a window is too narrow for them: never on a second line, and nothing of them is lost. And a window's
//! tabs, which stand in its top strip, level with the window buttons, and go sideways there.

use std::sync::Arc;

use eframe::egui::containers::scroll_area::{DragScroll, ScrollBarVisibility, ScrollSource};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Sense};

use crate::theme::Palette;
use crate::{chrome, focus, table};

/// How long the ends of such a row take to fade out.
pub const FADE: f32 = 28.0;

/// A row that is wider (`wide`) than its place: two fingers, a drag, the wheel with Shift and the keyboard move it sideways, and it
/// fades out into the `ground` where there is more of it. `wheel`: so does the wheel alone, where nothing around the row goes up and
/// down with it.
pub fn row(ui: &mut egui::Ui, name: &str, ground: Color32, wide: f32, wheel: bool, row: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.style_mut().always_scroll_the_only_direction = wheel;
        let how = ScrollSource { scroll_bar: false, drag: DragScroll::Always, mouse_wheel: true };
        let area = egui::ScrollArea::horizontal().id_salt(name).auto_shrink([false, true]).scroll_source(how);
        let hidden = ScrollBarVisibility::AlwaysHidden;
        let out = area.scroll_bar_visibility(hidden).show(ui, |ui| {
            ui.set_width(wide);
            row(ui);
            focus::beside(ui, FADE);
        });
        // (only as high as the row: where there is more room below, the area's own place is higher)
        let seen = out.inner_rect.with_max_y(out.inner_rect.top() + out.content_size.y.min(out.inner_rect.height()));
        let at = out.state.clamped_offset().x;
        let fade = |edge: f32, inner: f32| {
            let mut m = egui::Mesh::default();
            for (x, c) in [(edge, ground), (inner, Color32::TRANSPARENT)] {
                m.colored_vertex(pos2(x, seen.top()), c);
                m.colored_vertex(pos2(x, seen.bottom()), c);
            }
            m.add_triangle(0, 1, 2);
            m.add_triangle(1, 2, 3);
            ui.painter().add(m);
        };
        if at > 1.0 {
            fade(seen.left(), seen.left() + FADE);
        }
        if at + seen.width() < wide - 1.0 {
            fade(seen.right(), seen.right() - FADE);
        }
    });
}

/// How wide each of `n` tiles is in `room`, `gap` apart and no narrower than `least`. Where they do not all fit, the last one in sight
/// is cut off: there is more to the right.
pub fn tile_width(room: f32, n: usize, least: f32, gap: f32) -> f32 {
    let each = (room + gap) / n as f32 - gap;
    if each >= least {
        return each;
    }
    let whole = ((room + gap) / (least + gap) - 0.4).floor().max(1.0);
    ((room + gap) / (whole + 0.4) - gap).max(least)
}

/// A tab: its name, and a number in a dot beside it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tab<'a> {
    pub name: &'a str,
    pub number: Option<usize>,
}

/// What is left free beside a tab's name, the gap between two tabs, and how high they are in a strip.
const BESIDE: f32 = 18.0;
const GAP: f32 = 4.0;
const HIGH: f32 = 28.0;
/// The dot with a tab's number, and its room.
const DOT: f32 = 9.0;
const WITH_DOT: f32 = 2.0 * DOT + 6.0;
/// What stays free of a strip, to move the window by; and what its tabs have at least.
const FREE: f32 = 40.0;
const LEAST: f32 = 60.0;

impl Tab<'_> {
    fn words(&self, ui: &egui::Ui, color: Color32) -> Arc<egui::Galley> {
        ui.painter().layout_no_wrap(self.name.into(), FontId::proportional(13.5), color)
    }

    fn width(&self, ui: &egui::Ui) -> f32 {
        self.words(ui, Color32::WHITE).size().x + BESIDE + self.number.map_or(0.0, |_| WITH_DOT)
    }

    /// The tab alone, `high` points high.
    pub fn show(&self, ui: &mut egui::Ui, pal: &Palette, chosen: bool, high: f32) -> egui::Response {
        let words = self.words(ui, if chosen { pal.text } else { pal.dim });
        let (rect, resp) = ui.allocate_exact_size(vec2(self.width(ui), high), Sense::click());
        if chosen || resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(8), if chosen { pal.select } else { pal.hover });
        }
        let end = rect.right() - self.number.map_or(0.0, |_| WITH_DOT);
        let at = Rect::from_min_max(rect.min, pos2(end, rect.bottom())).center() - words.size() / 2.0;
        ui.painter().galley(at, words, pal.text);
        if let Some(n) = self.number {
            dot(ui, pal, pos2(rect.right() - BESIDE / 2.0 - DOT, rect.center().y), DOT, n);
        }
        match self.number {
            None => table::one_of(&resp, egui::Role::Tab, chosen, self.name),
            Some(n) => table::one_of(&resp, egui::Role::Tab, chosen, &format!("{}, {n}", self.name)),
        }
        resp
    }
}

/// A number in a dot in the accent color, as beside the name of a page with something new.
pub fn dot(ui: &egui::Ui, pal: &Palette, center: egui::Pos2, radius: f32, n: usize) {
    ui.painter().circle_filled(center, radius, pal.accent.gamma_multiply(0.9));
    let words = if n > 999 { "999".into() } else { n.to_string() };
    ui.painter().text(center, Align2::CENTER_CENTER, words, FontId::proportional(10.5), pal.on_accent());
}

/// The tabs of a window in its top strip, before the strip's end (`chrome::strip_end`): the `chosen` one is always in sight, also when it was
/// opened from elsewhere. Which was clicked, and whether they all fit: where not, they go sideways.
pub fn tabs(ui: &mut egui::Ui, pal: &Palette, all: &[Tab], chosen: Option<usize>) -> (Option<usize>, bool) {
    ui.spacing_mut().item_spacing.x = GAP;
    let wide: f32 = all.iter().map(|t| t.width(ui) + GAP).sum();
    let room = ui.available_width() - chrome::end_width(ui) - FREE;
    let mut clicked = None;
    if wide <= room {
        for (i, t) in all.iter().enumerate() {
            if t.show(ui, pal, chosen == Some(i), HIGH).clicked() {
                clicked = Some(i);
            }
        }
        return (clicked, true);
    }
    // (level with the window buttons)
    let (place, _) = ui.allocate_exact_size(vec2(room.max(LEAST), HIGH), Sense::hover());
    let (id, now) = (ui.scope_id().with("tab-seen"), (chosen, room as i32));
    ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        row(ui, "tabs", pal.strip, wide, true, |ui| {
            ui.horizontal(|ui| {
                for (i, t) in all.iter().enumerate() {
                    let resp = t.show(ui, pal, chosen == Some(i), HIGH);
                    if chosen == Some(i) && ui.data(|d| d.get_temp(id)) != Some(now) {
                        ui.scroll_to_rect(resp.rect.expand2(vec2(FADE, 0.0)), None);
                    }
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
    });
    ui.data_mut(|d| d.insert_temp(id, now));
    (clicked, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::palette_with;
    use eframe::egui::{Event, Key, Modifiers, Vec2};

    fn frame(ctx: &egui::Context, size: Vec2, events: Vec<Event>, page: impl FnMut(&mut egui::Ui)) {
        let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, size));
        let time = Some(ctx.input(|i| i.time) + 0.1);
        let input = egui::RawInput { screen_rect, time, events, focused: true, ..Default::default() };
        ctx.run_ui(input, page).textures_delta.clear();
    }

    /// Tiles share the room, and where they do not fit the last one in sight is cut off, never at a gap.
    #[test]
    fn tiles_that_do_not_fit_show_that_there_is_more() {
        assert_eq!(tile_width(620.0, 3, 200.0, 10.0), 200.0);
        for room in (290..620).map(|r| r as f32) {
            let wide = tile_width(room, 3, 200.0, 10.0);
            let seen = room % (wide + 10.0);
            assert!(wide >= 200.0 && (20.0..wide - 20.0).contains(&seen), "{room}: {wide}, {seen} of the last one");
        }
        // (with room for hardly more than one, that one is no smaller)
        assert_eq!(tile_width(220.0, 3, 200.0, 10.0), 200.0);
    }

    /// The fading end lies on the row alone: what is below it (a list's head below Minos' command bar) keeps its words and its ground.
    #[test]
    fn the_ends_fade_only_on_the_row() {
        let (ctx, pal) = (egui::Context::default(), palette_with(false, None, false));
        for separator in [false, true] {
            let mut below = 0.0;
            let mut out = egui::FullOutput::default();
            for _ in 0..3 {
                out.textures_delta.clear();
                let input =
                    egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 400.0))), ..Default::default() };
                out = ctx.run_ui(input, |ui| {
                    row(ui, "row", pal.bg, 620.0, true, |ui| {
                        ui.horizontal(|ui| {
                            ui.allocate_exact_size(vec2(100.0, 30.0), Sense::hover());
                            if separator {
                                ui.add(egui::Separator::default().vertical().spacing(6.0));
                            }
                        });
                    });
                    below = ui.label("Name").rect.top();
                });
            }
            out.textures_delta.clear();
            let ends: Vec<f32> = out
                .shapes
                .iter()
                .filter_map(|s| if let egui::Shape::Mesh(m) = &s.shape { Some(m.calc_bounds().bottom()) } else { None })
                .collect();
            assert!(!ends.is_empty() && ends.iter().all(|b| *b <= below), "{ends:?} over {below}");
        }
    }

    /// The keyboard goes along a row that is below the end of its page: the row moves sideways to it, and the page down.
    #[test]
    fn a_page_moves_to_a_control_in_a_row_of_it() {
        let (ctx, pal) = (egui::Context::default(), palette_with(true, None, false));
        let mut last = (Rect::NOTHING, Rect::NOTHING);
        let mut page = |ui: &mut egui::Ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(600.0);
                row(ui, "row", pal.bg, 620.0, false, |ui| {
                    ui.horizontal(|ui| {
                        for name in ["one", "two", "three"] {
                            let r = ui.add_sized([200.0, 30.0], egui::Button::new(name));
                            last = (r.rect, r.interact_rect);
                        }
                    });
                });
                focus::follow(ui);
            });
            focus::ring(ui.ctx(), &pal);
        };
        let size = vec2(320.0, 200.0);
        let tab = || Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        for _ in 0..3 {
            frame(&ctx, size, vec![tab()], &mut page);
            (0..20).for_each(|_| frame(&ctx, size, vec![], &mut page));
        }
        let (all, seen) = last;
        assert!(seen.expand(1.0).contains_rect(all), "{seen:?} of {all:?}");
        assert!(all.bottom() <= size.y && all.right() <= size.x, "{all:?}");
    }
}
