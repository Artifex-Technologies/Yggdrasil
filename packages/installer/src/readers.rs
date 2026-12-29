//! What the installer's pages say to screen readers about the controls drawn by hand, or drawn with egui's widgets but meaning
//! something else (a button that is a choice): each gives egui its role, name and state (`egui::Response::widget_info`,
//! AccessKit's node builder). Nothing of this is done while no screen reader listens (egui builds no tree then).

use eframe::egui;

/// `r` is a choice to screen readers: a radio button (one of several) or a check box (any of several) named `name`, checked
/// when `on`. A greyed-out one says so.
pub fn choice(r: &egui::Response, role: egui::Role, name: &str, on: bool) {
    r.widget_info(|| egui::WidgetInfo::selected(role, r.enabled(), on, name));
}

/// `r` is a button named `name` to screen readers.
pub fn button(r: &egui::Response, name: &str) {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, r.enabled(), name));
}

/// What a screen reader says after a control's name: `text` as its description.
pub fn describe(r: &egui::Response, text: &str) {
    r.ctx.accesskit_node_builder(r.id, |node| node.set_description(text));
}

/// The place `ui` lays out is a list to screen readers, named `name`, whose items are added in it (`item`).
pub fn list(ui: &egui::Ui, name: &str) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(egui::Role::ListBox);
        node.set_label(name);
    });
}

/// The place `ui` lays out is a group of choices of one (radio buttons) to screen readers, named `name`.
pub fn choices(ui: &egui::Ui, name: &str) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(egui::Role::RadioGroup);
        node.set_label(name);
    });
}

/// `r` is a picture to screen readers, named `name`, with what it shows in words.
pub fn picture(r: &egui::Response, name: &str, shows: &str) {
    r.ctx.accesskit_node_builder(r.id, |node| {
        node.set_role(egui::Role::Image);
        node.set_label(name);
        node.set_description(shows);
    });
}

/// `r` is an item of a list (`list`) to screen readers, named `name`, selected when it is the one chosen.
pub fn item(r: &egui::Response, name: &str, selected: bool) {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBoxOption, r.enabled(), name));
    r.ctx.accesskit_node_builder(r.id, |node| node.set_selected(selected));
}

/// Text that only repeats what the control around it already says to screen readers (a font card's name and line): skipped.
pub fn hide(r: &egui::Response) {
    r.ctx.accesskit_node_builder(r.id, |node| node.set_hidden());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use egui::accesskit::{Node, NodeId, Role, Toggled};

    /// The accessibility tree of the last of `frames` frames of `draw` (AccessKit on, as when a screen reader listens), in
    /// reading order (depth first from the root, as a reader goes through it).
    pub fn tree_after(frames: usize, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<(NodeId, Node)> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut update = None;
        for _ in 0..frames {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 900.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| draw(ui));
            out.textures_delta.clear();
            update = out.platform_output.accesskit_update;
        }
        in_order(update.expect("AccessKit is on"))
    }

    /// A tree in reading order.
    pub fn in_order(update: egui::accesskit::TreeUpdate) -> Vec<(NodeId, Node)> {
        let mut todo = vec![update.tree.as_ref().map(|t| t.root).unwrap_or(update.focus)];
        let mut order = vec![];
        while let Some(id) = todo.pop() {
            if let Some((_, node)) = update.nodes.iter().find(|(n, _)| *n == id) {
                todo.extend(node.children().iter().rev().copied());
                order.push((id, node.clone()));
            }
        }
        order
    }

    /// The tree of one frame of `draw`.
    pub fn tree(draw: impl FnMut(&mut egui::Ui)) -> Vec<(NodeId, Node)> {
        tree_after(1, draw)
    }

    /// A node's name as a screen reader gets it: its own (a label's is its text), else the text of the nodes that label it
    /// (`labelled_by`).
    pub fn name(nodes: &[(NodeId, Node)], node: &Node) -> Option<String> {
        if let Some(l) = node.label().or(node.value().filter(|_| node.role() == Role::Label)) {
            return Some(l.to_string());
        }
        let text = |id: &NodeId| nodes.iter().find(|(n, _)| n == id).and_then(|(_, n)| n.label().or(n.value()).map(str::to_string));
        let parts: Vec<String> = node.labelled_by().iter().filter_map(text).collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// The (role, name) of each node of these roles, in the tree's order.
    pub fn named(nodes: &[(NodeId, Node)], roles: &[Role]) -> Vec<(Role, Option<String>)> {
        nodes.iter().filter(|(_, n)| roles.contains(&n.role())).map(|(_, n)| (n.role(), name(nodes, n))).collect()
    }

    #[test]
    fn a_button_drawn_as_a_choice_is_a_named_choice_with_its_state() {
        let nodes = tree(|ui| {
            for (name, on) in [("QWERTY", true), ("AZERTY", false)] {
                let r = ui.button(format!("  {name}  ")).on_hover_text("how the letters are arranged");
                choice(&r, egui::Role::RadioButton, name, on);
            }
            let r = ui.add_enabled(false, egui::Button::new("✔  Vivaldi"));
            choice(&r, egui::Role::CheckBox, "Vivaldi", true);
            describe(&r, "Chromium-based");
        });
        let got: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| matches!(n.role(), Role::RadioButton | Role::CheckBox))
            .map(|(_, n)| (n.role(), n.label(), n.toggled(), n.description(), n.is_disabled()))
            .collect();
        assert_eq!(
            got,
            [
                (Role::RadioButton, Some("QWERTY"), Some(Toggled::True), Some("how the letters are arranged"), false),
                (Role::RadioButton, Some("AZERTY"), Some(Toggled::False), Some("how the letters are arranged"), false),
                (Role::CheckBox, Some("Vivaldi"), Some(Toggled::True), Some("Chromium-based"), true),
            ]
        );
    }

    #[test]
    fn a_list_and_its_items_with_the_chosen_one_selected() {
        let nodes = tree(|ui| {
            list(ui, "Language");
            for (name, on) in [("English", true), ("Deutsch", false)] {
                let r = ui.button(name);
                item(&r, name, on);
            }
            let hidden = ui.label("only a picture of it");
            hide(&hidden);
        });
        let lists: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == Role::ListBox).collect();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].1.label(), Some("Language"));
        let items: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ListBoxOption)
            .map(|(id, n)| (n.label(), n.is_selected(), lists[0].1.children().contains(id)))
            .collect();
        assert_eq!(items, [(Some("English"), Some(true), true), (Some("Deutsch"), Some(false), true)], "in the list");
        assert!(nodes.iter().any(|(_, n)| n.is_hidden()), "the text that repeats the control is skipped");
    }

    #[test]
    fn without_a_reader_nothing_is_built() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            list(ui, "Language");
            let r = ui.button("English");
            item(&r, "English", true);
            describe(&r, "the language");
        });
        out.textures_delta.clear();
        assert!(out.platform_output.accesskit_update.is_none(), "no tree while no screen reader listens");
    }
}
