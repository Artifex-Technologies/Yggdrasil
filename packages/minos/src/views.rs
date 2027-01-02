//! The view, order and grouping of the folder that is open, and whether they are its own (YGG-709; the rule is in
//! `minos_core::folder_views`).

use eframe::egui::{self, RichText};
use minos_core::folder_views::FolderView;
use minos_core::state::State;
use minos_core::{archive, fileops, listing, places};
use std::path::Path;
use yggdrasil_ui::theme;

use crate::{Action, App, Pane};

pub(crate) enum Own {
    /// The folder keeps the view it has now.
    Keep,
    InsideToo(bool),
    /// It has none any more.
    Usual,
}

impl Pane {
    /// The order of the folder that is open now, before it is drawn.
    pub(crate) fn settle_order(&mut self, st: &State) {
        let dir = self.tabs[self.active].dir();
        let want = st.view_from(&dir).map_or(self.usual, |(_, v)| v.sort);
        if self.sort != want {
            self.sort = want;
            if !places::is_virtual(&dir) {
                let t = self.cur();
                listing::sort_entries(&mut t.entries, want);
                t.anchor = None;
            }
        }
    }
}

impl App {
    /// Changes how the open folder is shown: its own view, that of the folder above it, or the usual one, whichever it has.
    pub(crate) fn change_view(&mut self, p: usize, change: impl FnOnce(&mut FolderView)) {
        let pane = &mut self.panes[p];
        let dir = pane.tabs[pane.active].dir();
        let at = self.st.view_from(&dir).map(|(at, _)| at.to_path_buf());
        if let Some(v) = at.and_then(|at| self.st.folder_views.get_mut(&at)) {
            change(v);
        } else {
            let mut v = FolderView { view: self.st.view, group: self.st.group, sort: pane.usual, inside_too: false };
            change(&mut v);
            (self.st.view, self.st.group, pane.usual) = (v.view, v.group, v.sort);
        }
        self.dirty = true;
    }

    pub(crate) fn own_view(&mut self, p: usize, own: Own) {
        let pane = &self.panes[p];
        let dir = pane.tabs[pane.active].dir();
        match own {
            Own::Keep => {
                let v = FolderView { view: self.st.view_in(&dir), group: self.st.group_in(&dir), sort: pane.sort, inside_too: false };
                self.st.folder_views.insert(dir, v);
            }
            Own::InsideToo(too) => {
                if let Some(v) = self.st.folder_views.get_mut(&dir) {
                    v.inside_too = too;
                }
            }
            Own::Usual => drop(self.st.folder_views.remove(&dir)),
        }
        self.dirty = true;
    }
}

/// The layout menu's part about this folder.
pub(crate) fn menu(ui: &mut egui::Ui, st: &State, dir: &Path, pi: usize, actions: &mut Vec<Action>) {
    if places::is_virtual(dir) || archive::split(dir).is_some() || fileops::in_trash_tree(dir) {
        return;
    }
    ui.separator();
    theme::in_menu(ui, |ui| ui.label(RichText::new("This folder").small()));
    let from = st.view_from(dir);
    let mut own = from.is_some_and(|(at, _)| at == dir);
    let tip = "Changes to the layout, sorting, and grouping apply only to this folder, and it always opens with them";
    if ui.checkbox(&mut own, "Custom view").on_hover_text(tip).changed() {
        actions.push(Action::OwnView(pi, if own { Own::Keep } else { Own::Usual }));
    }
    match from {
        Some((at, mut v)) if at == dir => {
            if ui.checkbox(&mut v.inside_too, "Include subfolders").changed() {
                actions.push(Action::OwnView(pi, Own::InsideToo(v.inside_too)));
            }
        }
        Some((at, _)) => {
            let name = at.file_name().unwrap_or(at.as_os_str()).to_string_lossy();
            theme::in_menu(ui, |ui| ui.label(RichText::new(format!("Uses the view of \u{201c}{name}\u{201d}")).small()));
        }
        None => {}
    }
}
