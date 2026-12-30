//! Space shows the chosen file large, over the window (YGG-707): what the preview pane can show of it, in more detail. The arrows go on
//! to the next file, or through those that are chosen; Space or Escape closes it. Nothing is opened, run or changed.

use eframe::egui::{self, vec2, Align, Align2, Key, Layout, Modifiers, RichText};
use minos_core::preview::Body;
use minos_core::state::ViewMode;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::icons::Icon;
use crate::theme::Palette;
use crate::{icon_button, usage_bar, Action, App, Nav, PreviewState};

/// A picture is read no larger than this, however large the screen: it is kept in memory.
const LARGEST: u32 = 2560;
/// While an arrow is held down only the file it stops at is read.
const REST: Duration = Duration::from_millis(80);

pub(crate) struct Look {
    shown: PreviewState,
    /// The chosen files in the order of the list, when it is more than one, and which of them it is.
    among: Vec<PathBuf>,
    at: usize,
    /// What it is to show, and since when.
    want: Option<(PathBuf, Instant)>,
}

/// `Space` was pressed, by itself and not held down.
fn space(i: &egui::InputState) -> bool {
    i.events.iter().any(
        |e| matches!(e, egui::Event::Key { key: Key::Space, pressed: true, repeat: false, modifiers, .. } if *modifiers == Modifiers::NONE),
    )
}

fn no_space(i: &mut egui::InputState) {
    i.consume_key(Modifiers::NONE, Key::Space);
    i.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == " "));
}

impl App {
    /// Whether Space opens it: not in the middle of a name that is being typed to find it.
    pub(crate) fn look_wanted(&self, ctx: &egui::Context) -> bool {
        if !ctx.input(space) || ctx.memory(|m| m.focused().is_some()) || self.selected_in_focus().is_empty() {
            return false;
        }
        let typing = ctx.data(|d| d.get_temp::<(String, f64)>(egui::Id::unique("minos-typefind")));
        if typing.is_some_and(|(_, at)| ctx.input(|i| i.time) - at <= 1.0) {
            return false;
        }
        ctx.input_mut(no_space);
        true
    }

    pub(crate) fn open_look(&mut self, ctx: &egui::Context) {
        let hidden = self.st.show_hidden;
        let t = self.panes[self.focus].cur();
        let group = self.st.group_in(&t.dir());
        let among: Vec<PathBuf> = match t.selected.len() {
            0 => return,
            1 => vec![],
            _ => {
                let order = t.order(hidden, group);
                order.into_iter().map(|i| t.shown()[i].path.clone()).filter(|p| t.selected.contains(p)).collect()
            }
        };
        let (screen, side) = ctx.input(|i| (i.content_rect().size() * i.pixels_per_point, i.max_texture_side));
        let px = (screen.max_elem() as u32).clamp(640, LARGEST).min(side as u32);
        self.look = Some(Look { shown: PreviewState::new(px, 3), among, at: 0, want: None });
    }

    /// The keys while it is open; no other shortcut is for the files behind it.
    pub(crate) fn look_keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let (close, open, back, on) = ctx.input_mut(|i| {
            let close = space(i) || i.consume_key(Modifiers::NONE, Key::Escape);
            no_space(i);
            let mut key = |k| i.consume_key(Modifiers::NONE, k);
            (close, key(Key::Enter), key(Key::ArrowLeft) | key(Key::ArrowUp), key(Key::ArrowRight) | key(Key::ArrowDown))
        });
        if back || on {
            self.look_on(on, actions);
        }
        if open {
            self.open_looked_at(actions);
        } else if close {
            self.look = None;
        }
    }

    fn open_looked_at(&mut self, actions: &mut Vec<Action>) {
        let Some(l) = self.look.take() else { return };
        actions.push(match l.among.get(l.at) {
            Some(p) if !p.is_dir() => Action::OpenFile(p.clone()),
            Some(p) => Action::Go(self.focus, p.clone()),
            None => Action::KeyOpen(self.focus),
        });
    }

    /// To the next one, or the one before.
    fn look_on(&mut self, on: bool, actions: &mut Vec<Action>) {
        let Some(l) = &mut self.look else { return };
        if l.among.is_empty() {
            let pane = &self.panes[self.focus];
            let gallery = self.st.view_in(&pane.tabs[pane.active].dir()) == ViewMode::Gallery;
            let nav = match (gallery, on) {
                (true, true) => Nav::Right,
                (true, false) => Nav::Left,
                (false, true) => Nav::Down,
                (false, false) => Nav::Up,
            };
            actions.push(Action::KeyNav(self.focus, nav, false));
        } else {
            l.at = if on { (l.at + 1).min(l.among.len() - 1) } else { l.at.saturating_sub(1) };
        }
    }

    pub(crate) fn show_look(&mut self, ctx: &egui::Context, pal: &Palette, actions: &mut Vec<Action>) {
        let chosen = self.selected_in_focus();
        let Some(l) = &self.look else { return };
        let want = match l.among.get(l.at) {
            Some(p) if chosen.contains(p) => p.clone(),
            None if chosen.len() == 1 => chosen[0].clone(),
            // it was deleted, or another folder is open now
            _ => return self.look = None,
        };
        let drive = self.drive_preview(std::slice::from_ref(&want));
        let proton = self.st.proton_mount.clone();
        let Some(l) = &mut self.look else { return };
        let first = l.want.is_none();
        if l.want.as_ref().is_none_or(|(p, _)| *p != want) {
            l.want = Some((want.clone(), Instant::now()));
        }
        let rested = l.want.as_ref().map_or(REST, |(_, since)| since.elapsed());
        if l.shown.key.as_deref() != Some(std::slice::from_ref(&want)) {
            if first || rested >= REST {
                l.shown.key = Some(vec![want.clone()]);
                l.shown.request(ctx, vec![want.clone()], drive, proton.as_deref());
            } else {
                ctx.request_repaint_after(REST - rested);
            }
        }
        l.shown.poll(ctx);

        let name = want.file_name().unwrap_or(want.as_os_str()).to_string_lossy().into_owned();
        let place = (!l.among.is_empty()).then(|| format!("{} of {}", l.at + 1, l.among.len()));
        let size = ctx.content_rect().size() * vec2(0.86, 0.88);
        let (mut close, mut open, mut step) = (false, false, None);
        let frame = egui::Frame::new()
            .fill(pal.bg.to_opaque())
            .stroke(egui::Stroke::new(1.0, pal.border))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(14));
        let modal = egui::Modal::new(egui::Id::unique("minos-look")).frame(frame).show(ctx, |ui| {
            ui.set_min_size(size - vec2(28.0, 28.0));
            ui.set_max_size(size - vec2(28.0, 28.0));
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                close = icon_button(ui, pal, Icon::Close, "Close (Space)", true, false).clicked();
                open = ui.button("Open").on_hover_text("Enter").clicked();
                if icon_button(ui, pal, Icon::Forward, "Next (Right)", true, false).clicked() {
                    step = Some(true);
                }
                if icon_button(ui, pal, Icon::Back, "Previous (Left)", true, false).clicked() {
                    step = Some(false);
                }
                if let Some(place) = place {
                    ui.label(RichText::new(place).color(pal.dim));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&name).strong().size(16.0).color(pal.text)).truncate());
                });
            });
            ui.add_space(8.0);
            draw(ui, pal, &l.shown);
        });
        if step.is_some() {
            self.look_on(step == Some(true), actions);
        }
        if open {
            self.open_looked_at(actions);
        } else if close || modal.backdrop_response.clicked() {
            self.look = None;
        }
    }
}

fn draw(ui: &mut egui::Ui, pal: &Palette, ps: &PreviewState) {
    let Some(d) = &ps.data else {
        ui.centered_and_justified(|ui| ui.label(RichText::new("Loading...").color(pal.dim)));
        return;
    };
    // what there is to say of it on a line or two at the bottom; the rest is what it looks like
    let mut line = vec![d.subtitle.clone()];
    line.extend(d.details.iter().filter(|(k, _)| k != "Type" && k != "Size").map(|(k, v)| format!("{k}: {v}")));
    line.retain(|s| !s.is_empty());
    let words = egui::WidgetText::from(RichText::new(line.join("     ")).size(12.5).color(pal.dim));
    let words = words.into_galley(ui, Some(egui::TextWrapMode::Wrap), ui.available_width(), egui::TextStyle::Body);
    let room = vec2(ui.available_width(), (ui.available_height() - words.size().y - 12.0).max(40.0));
    let (rect, _) = ui.allocate_exact_size(room, egui::Sense::hover());
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let ui_in = &mut inner;
    match (&d.body, &ps.texture) {
        (Body::Image { width, height, .. }, Some(tex)) => {
            let (w, h) = (*width as f32, *height as f32);
            let scale = (room.x / w).min(room.y / h).min(2.0);
            let at = Align2::CENTER_CENTER.align_size_within_rect(vec2(w, h) * scale, rect);
            let r = ui_in.put(at, egui::Image::new((tex.id(), at.size())).corner_radius(6));
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &d.title));
        }
        (Body::Text { text, truncated }, _) => {
            egui::Frame::new().fill(pal.field).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui_in, |ui| {
                // each file starts at its top
                egui::ScrollArea::vertical().id_salt(&ps.key).auto_shrink([false, false]).show(ui, |ui| {
                    let page = ui.clip_rect().height() * 0.9;
                    let by = ui.input(|i| (i.num_presses(Key::PageUp) as f32 - i.num_presses(Key::PageDown) as f32) * page);
                    if by != 0.0 {
                        ui.scroll_with_delta(vec2(0.0, by));
                    }
                    let words = if *truncated { format!("{text}\n...") } else { text.clone() };
                    ui.add(egui::Label::new(RichText::new(words).monospace().size(13.5).color(pal.text)).wrap());
                });
            });
        }
        (Body::Lines(lines), _) => {
            egui::ScrollArea::vertical().id_salt(&ps.key).auto_shrink([false, false]).show(ui_in, |ui| {
                for l in lines {
                    ui.add(egui::Label::new(RichText::new(l).size(15.0).color(pal.text)).truncate());
                }
            });
        }
        (Body::Drive { total, free }, _) => {
            usage_bar(ui_in, pal, *total, *free, room.x.min(480.0));
        }
        (Body::Message(m), _) => {
            ui_in.centered_and_justified(|ui| ui.label(RichText::new(m).size(15.0).color(pal.dim)));
        }
        _ => {
            ui_in.centered_and_justified(|ui| ui.label(RichText::new("This kind of file cannot be shown here").size(15.0).color(pal.dim)));
        }
    }
    ui.add_space(6.0);
    ui.label(words);
}

#[cfg(test)]
impl Look {
    pub(crate) fn picture(&self) -> Option<(u32, u32)> {
        match &self.shown.data.as_ref()?.body {
            Body::Image { width, height, .. } => Some((*width, *height)),
            _ => None,
        }
    }
}
