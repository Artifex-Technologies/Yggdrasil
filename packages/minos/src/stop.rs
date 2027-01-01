//! The keyboard in Minos's window (YGG-735). The files are one stop for Tab, as a list is elsewhere: the ring is around the file the
//! arrow keys are on, and a screen reader hears that one. Its keys (arrows, Enter, Space, typing a name) are the files' while the
//! keyboard is there or nowhere, which is how the window opens and what a click leaves; on any other control they are that control's.

use super::*;
use egui::{EventFilter, FocusDirection, Id, Key};

/// The stop of pane `pi`'s files.
pub fn id(pi: usize) -> Id {
    Id::unique(("minos-files", pi))
}

/// A button that keeps its id, and so the keyboard, when something above it or beside it comes or goes.
pub fn button(ui: &mut egui::Ui, enabled: bool, text: &str) -> egui::Response {
    let id = ui.scope_id().with(text);
    ui.scope_builder(UiBuilder::new().scope_id(id), |ui| ui.add_enabled(enabled, egui::Button::new(text))).inner
}

/// The keys are the files'.
pub fn free(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused().is_none_or(|f| f == id(0) || f == id(1)))
}

/// `key`, pressed without Ctrl and Alt, taken from what came in: with Shift or without. (`InputState::consume_key` for a plain key also
/// takes the one with Shift or Alt held. Whether they were held the press says itself, as for `with_ctrl`.)
pub fn plain(i: &mut egui::InputState, key: Key) -> Option<Shift> {
    let press = |e: &egui::Event| match e {
        egui::Event::Key { key: k, pressed: true, modifiers: m, .. } if *k == key && !m.command && !m.alt => Some(Shift(m.shift)),
        _ => None,
    };
    let held = i.events.iter().find_map(press);
    i.events.retain(|e| press(e).is_none());
    held
}

/// The keyboard is on the files of pane `pi`, with the ring, from this frame on. (Not where none are drawn: a folder that waits
/// for its drive.)
fn take(ctx: &egui::Context, pi: usize) {
    if ctx.read_response(id(pi)).is_some() {
        ctx.memory_mut(|m| m.request_focus(id(pi)));
    }
}

/// Tab, while the keys are the files'. With two panes it goes to the other one's files, and Shift+Tab to what is before these; with
/// one, both go on from the files. True: to the other pane.
pub fn tab(ctx: &egui::Context, pi: usize, split: bool) -> bool {
    let Some(Shift(shift)) = ctx.input_mut(|i| plain(i, Key::Tab)) else { return false };
    if split && !shift {
        take(ctx, 1 - pi);
        ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        return true;
    }
    take(ctx, pi);
    false
}

/// A key moved through the files: it moves nothing else.
pub fn moved(ctx: &egui::Context, pi: usize) {
    take(ctx, pi);
    ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
}

/// The stop itself, once the files are drawn in `area`. `on`: the file the arrow keys are on, what is marked of it when it is
/// chosen, and what it is to a reader.
pub fn files(ui: &mut egui::Ui, area: Rect, pi: usize, on: Option<(Rect, Id)>) -> egui::Response {
    let mut ui = ui.new_child(UiBuilder::new().max_rect(area));
    ui.shrink_clip_rect(area);
    // (a line that is drawn out of sight has no place)
    let on = on.filter(|(rect, _)| rect.is_finite());
    // (the ring lies around it: within what is marked, not over the lines beside it)
    let place = on.map_or(area, |(rect, _)| rect).shrink(4.0);
    let r = ui.interact(place, id(pi), Sense::focusable_noninteractive());
    ui.memory_mut(|m| m.set_focus_lock_filter(r.id, EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBox, true, "Files"));
    if let Some((_, line)) = on {
        ui.ctx().accesskit_node_builder(r.id, |node| node.set_active_descendant(line.accesskit_id()));
    }
    r
}

/// The table's own edges between its columns take the keyboard and can do nothing with it: it goes past them. They come after the
/// heading, and before the files' stop.
pub fn past(ui: &egui::Ui, pi: usize, edges: &[Id]) {
    let ctx = ui.ctx();
    let Some(at) = ctx.memory(|m| m.focused()).filter(|f| edges.contains(f)) else { return };
    // (an edge has it for the first time in this frame: whatever had it in the one before says where Tab came from)
    let back = ctx.data(|d| d.get_temp(Id::unique("minos-had")).flatten()) == Some(id(pi));
    let before = || {
        ctx.viewport(|v| {
            let all: Vec<_> = v.this_pass.widgets.get_layer(ui.layer_id()).collect();
            let first = all.iter().position(|w| edges.contains(&w.id))?;
            all[..first].iter().rev().find(|w| w.enabled && w.sense.is_focusable()).map(|w| w.id)
        })
    };
    let to = if back { before().unwrap_or(at) } else { id(pi) };
    ctx.memory_mut(|m| m.request_focus(to));
}

/// At the end of the frame: the ring around what has the keyboard.
pub fn ring(ctx: &egui::Context, pal: &Palette) {
    yggdrasil_ui::focus::ring(ctx, pal);
    let had = ctx.memory(|m| m.focused());
    ctx.data_mut(|d| d.insert_temp(Id::unique("minos-had"), had));
}
