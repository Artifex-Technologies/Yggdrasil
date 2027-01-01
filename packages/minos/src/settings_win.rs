//! Minos's own settings (Menu > Settings...): where new windows and tabs open, searching, hidden items, Proton Drive's file
//! marks and the see-through window. They live in the desktop's settings file (yggdrasil_conf::PanelConf) as before; each change
//! is written at once, alone (`PanelConf::save`), so nothing another program changed meanwhile is undone, and every
//! open Minos window follows within a second (they watch the settings folder). Cloud drives are managed in Settings > Cloud
//! Storage; the window has a button to it. One's own actions (own_actions.rs) have a window of their own.

use eframe::egui::{self, Align, Layout, RichText};
use minos_core::own_actions::OwnAction;
use yggdrasil_conf::{PanelConf, StartIn, MINOS_OPACITY_MIN};
use yggdrasil_ui::theme::Palette;
use yggdrasil_ui::widgets::switch;

pub(crate) struct SettingsWin {
    conf: PanelConf,
    error: Option<String>,
    /// One's own actions are shown instead.
    actions: bool,
}

impl SettingsWin {
    pub(crate) fn open() -> SettingsWin {
        SettingsWin { conf: PanelConf::load(), error: None, actions: false }
    }

    /// Draws the window; false once it is closed. `proton`: Proton Drive was added (its row shows only then). `manage` is set
    /// when Manage cloud drives was clicked. `own`: one's own actions, which are kept with Minos's state. `forget`: drops the
    /// folders that were visited.
    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        pal: &Palette,
        proton: bool,
        manage: &mut bool,
        own: &mut Vec<OwnAction>,
        forget: &dyn Fn() -> std::io::Result<()>,
    ) -> bool {
        let mut open = true;
        if self.actions {
            own_actions(ctx, pal, &mut open, own);
            self.actions = open;
            return true;
        }
        let mut changed = false;
        let was = self.conf;
        let c = &mut self.conf;
        let error = &self.error;
        let actions = &mut self.actions;
        egui::Window::new("Minos settings")
            .id(egui::Id::unique("minos-settings"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                ui.set_width(440.0);
                // (its title bar and edges take the rest)
                let room = (ctx.content_rect().height() - 60.0).max(100.0);
                egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| {
                    heading(ui, pal, "Where it opens", true);
                    changed |= choice(
                        ui,
                        pal,
                        "First new window",
                        "Your home folder, or the tabs you had when you last closed Minos",
                        &mut c.minos_first_window,
                        &[(StartIn::Home, "Home"), (StartIn::Last, "Where you left off")],
                    );
                    changed |= choice(
                        ui,
                        pal,
                        "New window while one is open",
                        "Home, or a copy of the folder the open window is in",
                        &mut c.minos_more_windows,
                        &[(StartIn::Home, "Home"), (StartIn::Here, "Copy of where I am")],
                    );
                    changed |= choice(
                        ui,
                        pal,
                        "New tab",
                        "Home, or a copy of the folder the current tab is in",
                        &mut c.minos_new_tab,
                        &[(StartIn::Home, "Home"), (StartIn::Here, "Copy of where I am")],
                    );

                    heading(ui, pal, "Browsing", false);
                    changed |= toggle(
                        ui,
                        pal,
                        "Search inside subfolders",
                        "Searching looks through every folder below the one you are in; off searches only that folder",
                        &mut c.search_subfolders,
                    );
                    changed |= toggle(ui, pal, "Show hidden items", "Files and folders whose names start with a dot", &mut c.show_hidden);
                    changed |= toggle(
                        ui,
                        pal,
                        "Remember visited folders",
                        "Go to folder (Ctrl+K) lists them first; switched off, they are forgotten",
                        &mut c.minos_visited,
                    );
                    if proton {
                        changed |= toggle(
                            ui,
                            pal,
                            "Show Proton Drive file status",
                            "A mark on each Proton Drive file: kept on this computer, or only in the cloud",
                            &mut c.drive_status,
                        );
                    }
                    if ui.button("Your own actions in the right-click menu...").clicked() {
                        *actions = true;
                    }

                    heading(ui, pal, "Window", false);
                    changed |= toggle(ui, pal, "See-through window", "Lets the desktop show through Minos", &mut c.minos_transparent);
                    ui.add_enabled_ui(c.minos_transparent, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("How solid");
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let mut v = c.minos_opacity.clamp(MINOS_OPACITY_MIN, 100);
                                if ui.add(egui::Slider::new(&mut v, MINOS_OPACITY_MIN..=100).trailing_fill(true).suffix(" %")).changed() {
                                    c.minos_opacity = v;
                                    changed = true;
                                }
                            });
                        });
                    });

                    heading(ui, pal, "Cloud Storage", false);
                    help(ui, pal, "Cloud drives are added, mounted and removed in Settings > Cloud Storage");
                    if ui.button("Manage cloud drives...").clicked() {
                        *manage = true;
                    }
                    if let Some(e) = error {
                        ui.add_space(6.0);
                        ui.label(RichText::new(e).color(pal.red));
                    }
                    yggdrasil_ui::focus::follow(ui);
                });
            });
        if changed {
            self.error = self.conf.save(&was).err().map(|e| format!("Not saved: {e}"));
            if was.minos_visited && !self.conf.minos_visited && self.error.is_none() {
                self.error = forget().err().map(|e| format!("The visited folders could not be forgotten: {e}"));
            } else if self.error.is_some() {
                self.conf = was; // shown as it is, and written when it is chosen again
            }
            ctx.request_repaint();
        }
        open
    }
}

/// The entries one adds to the right-click menu; closing them leads back to the settings.
fn own_actions(ctx: &egui::Context, pal: &Palette, open: &mut bool, own: &mut Vec<OwnAction>) {
    egui::Window::new("Your own actions")
        .id(egui::Id::unique("minos-own-actions"))
        .open(open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            yggdrasil_ui::theme::edges(ui);
            ui.set_width(560.0);
            help(ui, pal, "Entries for the right-click menu of files. Each starts a program with the chosen files, which come last, or where %F stands. Kinds are endings such as png jpg, or folders; with none it is there for everything.");
            ui.add_space(6.0);
            let mut gone = None;
            for (i, a) in own.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal(|ui| {
                        let fields = [(&mut a.name, 140.0, "Name"), (&mut a.command, 220.0, "Program"), (&mut a.kinds, 90.0, "Kinds")];
                        for (text, wide, what) in fields {
                            let field = ui.add(egui::TextEdit::singleline(text).desired_width(wide).hint_text(what));
                            ui.ctx().accesskit_node_builder(field.id, |n| n.set_label(what));
                        }
                        if ui.button("Remove").clicked() {
                            gone = Some(i);
                        }
                    });
                    if let Some(e) = a.trouble() {
                        ui.label(RichText::new(e).size(12.0).color(pal.amber));
                    }
                });
            }
            if let Some(i) = gone {
                own.remove(i);
            }
            if ui.button("Add an action").clicked() {
                own.push(OwnAction::default());
            }
        });
}

fn heading(ui: &mut egui::Ui, pal: &Palette, text: &str, first: bool) {
    if !first {
        ui.add_space(10.0);
        ui.separator();
    }
    ui.add_space(4.0);
    ui.label(RichText::new(text).strong().color(pal.dim));
    ui.add_space(2.0);
}

fn help(ui: &mut egui::Ui, pal: &Palette, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(pal.dim));
}

/// A setting that is on or off: its name with the switch on the right, and what it does under it; true when it was flipped.
fn toggle(ui: &mut egui::Ui, pal: &Palette, label: &str, explain: &str, v: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| changed = switch(ui, pal, v).changed());
    });
    help(ui, pal, explain);
    ui.add_space(4.0);
    changed
}

/// A setting with a few choices, side by side on its right; true when another was picked.
fn choice<T: PartialEq + Copy>(ui: &mut egui::Ui, pal: &Palette, label: &str, explain: &str, v: &mut T, opts: &[(T, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (o, name) in opts.iter().rev() {
                if ui.selectable_label(*v == *o, *name).clicked() && *v != *o {
                    *v = *o;
                    changed = true;
                }
            }
        });
    });
    help(ui, pal, explain);
    ui.add_space(4.0);
    changed
}
