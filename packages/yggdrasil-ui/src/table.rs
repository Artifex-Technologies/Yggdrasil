//! The lines of a table (YGG-239): the ones in sight are drawn, and for Tab the table is one stop, the chosen line or else the first,
//! as lists are elsewhere. A line that is chosen in another way (a key of the window, "Go to details") comes into sight. From there the arrow keys, Page Up and Down, Home and End choose another line and show it. A screen reader
//! hears each line as an entry of a list, chosen or not.

use std::fmt::Debug;
use std::hash::Hash;

use eframe::egui::{
    self, pos2, style::ScrollAnimation, vec2, Align, FocusDirection, Id, Key, Modifiers, Popup, Rect, Response, Role, Sense, SetOpenCommand,
};

use crate::focus;

/// Draws `len` lines of the height `high` in the rest of `ui`, by `line`, which gets a line's number, its place and what the mouse and
/// the keyboard do on it, and says what a screen reader hears of it. `chosen` is the chosen line, `key` what a line is about, the same
/// wherever sorting puts it, or None for one that cannot be chosen: a heading, or a button of its own (drawn by `line`). The line that the keyboard has chosen, if it has.
pub fn lines<K: Hash + Debug>(
    ui: &mut egui::Ui,
    name: &str,
    high: f32,
    len: usize,
    chosen: Option<usize>,
    key: impl Fn(usize) -> Option<K>,
    mut line: impl FnMut(&mut egui::Ui, usize, Rect, &Response),
) -> Option<usize> {
    let table = Id::unique(("table", name));
    let id = |i: usize| key(i).map(|k| table.with(k));
    let focused = ui.memory(|m| m.focused());
    let on_line = focused.and_then(|f| (0..len).find(|i| id(*i) == Some(f)));
    // the line with the keyboard is gone (its process ended, its group was closed): the table still has it, at the same place
    let had = table.with("had");
    let lost = ui.data(|d| d.get_temp::<(Id, usize)>(had)).filter(|h| on_line.is_none() && focused == Some(h.0)).map(|h| h.1);
    let near = |at: usize| (at..len).chain((0..at.min(len)).rev()).find(|i| key(*i).is_some());
    let stop = on_line.or(chosen).or_else(|| near(lost.unwrap_or(0)));
    let mut to = None;
    egui::ScrollArea::vertical().id_salt(name).auto_shrink([false, false]).show_rows(ui, high, len, |ui, range| {
        let (top, step) = (ui.max_rect().top(), high + ui.spacing().item_spacing.y);
        let (left, wide) = (ui.max_rect().left(), ui.available_width());
        let place = |i: usize| Rect::from_min_size(pos2(left, top + (i as f32 - range.start as f32) * step), vec2(wide, high));
        let mut on = None;
        for i in range.clone() {
            let rect = place(i);
            let resp = match id(i) {
                Some(id) if Some(i) == stop => ui.interact(rect, id, Sense::click()),
                Some(id) => ui.interact(rect, id, Sense::CLICK),
                None => ui.interact(rect, table.with(("heading", i)), Sense::hover()),
            };
            ui.advance_cursor_after_rect(rect);
            line(ui, i, rect, &resp);
            if resp.clicked() {
                resp.request_focus();
            }
            if Some(i) == stop {
                on = Some(resp);
            }
        }
        // the chosen line keeps the keyboard while it is out of sight
        let on = on.or_else(|| stop.and_then(|i| Some(ui.interact(place(i), id(i)?, Sense::click()))));
        let (Some(at), Some(on)) = (stop, on) else { return };
        // a button under the last line is seen with it
        let bring = |ui: &egui::Ui, i: usize| {
            let end = if i + 2 == len && id(i + 1).is_none() { i + 1 } else { i };
            ui.scroll_to_rect_animation(place(i).union(place(end)), None::<Align>, ScrollAnimation::none());
        };
        if lost.is_some() {
            on.request_focus();
        }
        // chosen by something else than the table, or what stands under the table took its room: it is shown again
        let seen = table.with("seen");
        let now = (chosen.and_then(id), if on.has_focus() { ui.clip_rect().height() } else { 0.0 });
        let before: Option<(Option<Id>, f32)> = ui.data_mut(|d| d.get_temp_mut_or_default::<Option<_>>(seen).replace(now));
        let moved = chosen.is_some() && before.is_some_and(|b| b.0 != now.0 || (now.1 > 0.0 && b.1 > now.1));
        if (on.gained_focus() || moved) && !ui.clip_rect().contains_rect(place(at)) {
            bring(ui, at);
        }
        if let Some(next) = focus::line(&on, at, len) {
            // (over what cannot be chosen, and not past the last line that can)
            let after = || (next..len).find(|i| id(*i).is_some());
            let before = || (0..=next).rev().find(|i| id(*i).is_some());
            let next = if next > at { after().or_else(before) } else { before().or_else(after) };
            if let Some((next, id)) = next.filter(|n| *n != at).and_then(|n| Some((n, id(n)?))) {
                ui.memory_mut(|m| m.request_focus(id));
                bring(ui, next);
                to = Some(next);
            }
        }
        if let Some(line) = ui.memory(|m| m.focused()).and_then(|f| Some((f, (0..len).find(|i| id(*i) == Some(f))?))) {
            ui.data_mut(|d| d.insert_temp(had, line));
        }
    });
    to
}

/// Gives the keyboard to the line about `key` of the table `name`. Before the table is drawn; the arrow key that asked for it is used up.
pub fn take(ctx: &egui::Context, name: &str, key: impl Hash + Debug) {
    ctx.input_mut(|i| [Key::ArrowUp, Key::ArrowDown].map(|k| i.count_and_consume_key(Modifiers::NONE, k)));
    ctx.memory_mut(|m| {
        m.move_focus(FocusDirection::None);
        m.request_focus(Id::unique(("table", name)).with(key));
    });
}

/// Right (true) or Left (false) on the line that has the keyboard. (egui would go to what is beside the table.)
pub fn sideways(resp: &Response) -> Option<bool> {
    if !resp.has_focus() {
        return None;
    }
    let (left, right) = resp.ctx.input(|i| (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight)));
    if left == right {
        return None;
    }
    resp.ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
    Some(right)
}

/// A line's menu: a right click opens it, and so do the Menu key and Shift + F10 on the line that has the keyboard, which goes to its
/// first entry then and back to the line when it closes.
pub fn menu(resp: &Response, add: impl FnOnce(&mut egui::Ui)) {
    let ctx = &resp.ctx;
    let by_key = resp.id.with("menu by key");
    let pressed =
        resp.has_focus() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Menu) || i.consume_key(Modifiers::SHIFT, Key::F10));
    if pressed || resp.secondary_clicked() {
        ctx.data_mut(|d| d.insert_temp(by_key, pressed));
    }
    let keyed = ctx.data(|d| d.get_temp(by_key)).unwrap_or(false);
    let mut popup = Popup::context_menu(resp);
    if keyed {
        popup = popup.at_position(resp.rect.left_bottom() + vec2(36.0, 0.0));
    }
    if pressed {
        popup = popup.open_memory(SetOpenCommand::Bool(true));
    }
    let shown = popup.show(|ui| {
        add(ui);
        // (its first frame only measures it: nothing in it takes the keyboard yet)
        if keyed && resp.has_focus() {
            let layer = ui.layer_id();
            let first = ctx.viewport(|v| v.this_pass.widgets.get_layer(layer).find(|w| w.enabled && w.sense.is_focusable()).map(|w| w.id));
            if let Some(first) = first {
                ctx.memory_mut(|m| m.request_focus(first));
            }
        }
    });
    if shown.is_none() && keyed {
        ctx.data_mut(|d| d.remove::<bool>(by_key));
        resp.request_focus();
    }
}

/// What a screen reader hears of a line that can be chosen: its name, what else it shows (`about`), whether it is chosen, and of one with
/// others in it whether they show.
pub fn said(resp: &Response, name: &str, chosen: bool, open: Option<bool>, about: impl FnOnce() -> String) {
    one_of(resp, Role::ListBoxOption, chosen, name);
    // (not in the name: the numbers change every second, and a reader says a changed name again)
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        node.set_description(about());
        if let Some(open) = open {
            node.set_expanded(open);
        }
    });
}

/// The same of any choice among several, a tab of the window as well.
pub fn one_of(resp: &Response, role: Role, chosen: bool, name: &str) {
    resp.widget_info(|| egui::WidgetInfo::labeled(role, true, name));
    resp.ctx.accesskit_node_builder(resp.id, |node| node.set_selected(chosen));
}
