//! Settings > Apps: the installed apps (restart, close, remove), one page of choices per app (network, startup,
//! storage, files, other programs), and the operating system's optional software and Minos on their own tabs.

use std::collections::HashMap;

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, Rect, RichText, Sense, Stroke, UiBuilder};
use yggdrasil_conf::size::human_size;
use yggdrasil_ui::{smallwin, sysicon, theme::Palette};

use crate::appmgr::{self, AppInfo, AppPolicy, Kind, NetMode};
use crate::flatpak::{Flatpak, Location, Others};
use crate::icons::Icon;
use crate::ui::icon_button;
use crate::{ui, App};

#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    /// Remove the app (shows the package it would remove).
    Remove(String),
    /// Clear the app's saved settings and data (asks for the password).
    ClearData(String),
}

/// (The last one only where an app's bytes are counted.)
pub const SORTS: [&str; 4] = ["A to Z", "Usage", "Size", "Internet"];

fn span(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs / 60),
        _ if secs % 3600 < 60 => format!("{} h", secs / 3600),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

const NEVER: &str = "Not opened yet";

/// How often it was opened and for how long, for its page.
fn used(a: &AppInfo) -> String {
    let opened = match a.launches {
        _ if a.last_used == 0 => String::new(),
        1 => format!("Opened once, {}", ago(a.last_used)),
        n => format!("Opened {n} times, last {}", ago(a.last_used)),
    };
    match (opened.is_empty(), a.seconds) {
        (true, 0) => NEVER.into(),
        (true, s) => format!("Used for {} in total", span(s)),
        (false, 0) => opened,
        (false, s) => format!("{opened}. Used for {} in total", span(s)),
    }
}

fn ago(last: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let s = now.saturating_sub(last);
    match s {
        0..=89 => "just now".into(),
        90..=5399 => format!("{} min ago", s / 60),
        5400..=129_599 => format!("{} h ago", s / 3600),
        129_600..=172_799 => "yesterday".into(),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// The app's icon: its picture, or a coloured tile with its first letter when the pack has none.
fn app_icon(ui: &mut egui::Ui, pal: &Palette, a: &AppInfo, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    if a.icon_path.as_ref().is_some_and(|file| sysicon::paint_file(ui.painter(), rect, file)) {
        return;
    }
    let fill = pal.tint(0.55);
    ui.painter().rect_filled(rect, CornerRadius::same((size * 0.24) as u8), fill);
    let l: String = a.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, l, FontId::proportional(size * 0.5), pal.on(fill));
}

fn sorted<'a>(apps: &'a [AppInfo], sort: usize, sizes: &HashMap<String, u64>, filter: &str, system: bool) -> Vec<&'a AppInfo> {
    let f = filter.trim().to_lowercase();
    let mut v: Vec<&AppInfo> = apps
        .iter()
        .filter(|a| {
            (system || !a.system || !a.running.is_empty() || a.net != NetMode::Allow)
                && (f.is_empty() || a.name.to_lowercase().contains(&f) || a.id.to_lowercase().contains(&f))
        })
        .collect();
    match sort {
        1 => v.sort_by(|a, b| {
            b.seconds
                .cmp(&a.seconds)
                .then(b.launches.cmp(&a.launches))
                .then(b.last_used.cmp(&a.last_used))
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        2 => v.sort_by(|a, b| {
            sizes.get(&b.id).unwrap_or(&0).cmp(sizes.get(&a.id).unwrap_or(&0)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        3 => v.sort_by_key(|a| (std::cmp::Reverse(a.bytes.map_or(0, |(got, sent)| got.saturating_add(sent))), a.name.to_lowercase())),
        _ => v.sort_by_key(|a| a.name.to_lowercase()),
    }
    v
}

/// The letter an app is listed under in A to Z: its first letter, "#" for a digit or anything else.
pub fn letter(name: &str) -> String {
    match name.chars().next() {
        Some(c) if c.is_alphabetic() => c.to_uppercase().collect(),
        _ => "#".into(),
    }
}

/// The list cut into its letters' sections, in order (A to Z only).
pub fn by_letter<'a>(list: &[&'a AppInfo]) -> Vec<(String, Vec<&'a AppInfo>)> {
    let mut out: Vec<(String, Vec<&AppInfo>)> = Vec::new();
    for a in list {
        let l = letter(&a.name);
        match out.last_mut() {
            Some((k, v)) if *k == l => v.push(a),
            _ => out.push((l, vec![a])),
        }
    }
    out
}

/// Over an app whose name imitates another one's.
const LOOKALIKE: &str = "Look-alike name";

impl App {
    /// Apps, as on a tablet: Default apps (and the system's optional software) on a card at the top, then every
    /// installed app, A to Z under its letter, with a search.
    pub(crate) fn page_apps(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        if self.app_sel.is_none() && self.app_tab == 0 {
            let mut open_defaults = false;
            ui::group(ui, pal, None, |ui| {
                open_defaults = ui::nav_row(ui, pal, true, "Default apps", Some("Choose which apps open your files and links"), |_| {});
                if ui::nav_row(ui, pal, false, "Optional software", Some("Parts of the system you can add or remove"), |_| {}) {
                    self.app_tab = 1;
                }
            });
            if open_defaults {
                self.open_page(crate::Page::DefaultApps, ctx);
                return;
            }
        }
        match (self.app_tab, self.app_sel.clone()) {
            (0, Some(id)) => self.app_detail(ui, pal, ctx, &id),
            (0, None) => self.app_list(ui, pal, ctx),
            _ => self.page_apps_software(ui, pal),
        }
        self.app_confirm_window(ctx, pal);
    }

    fn app_list(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(apps) = self.data.installed.clone() else { return crate::loading(ui) };
        ui.add_space(14.0);
        ui::field(ui, pal, &mut self.app_filter, "Search apps", ui.available_width(), false).accessible_name("Search apps");
        ui.add_space(6.0);
        ui::line(ui, |ui| {
            // (as high as the choice beside it, so that the words stand in the middle)
            ui.set_min_height(32.0);
            ui.label(RichText::new("Sort by").color(pal.dim));
            let counted = apps.iter().any(|a| a.bytes.is_some());
            if let Some(i) = ui::segmented(ui, pal, &SORTS[..SORTS.len() - usize::from(!counted)], self.app_sort) {
                self.app_sort = i;
            }
            ui.add_space(8.0);
            ui::tick(ui, pal, &mut self.app_system, "Show system tools");
        });
        let list = sorted(&apps, self.app_sort, &self.app_sizes, &self.app_filter, self.app_system);
        // A to Z: a card per letter, the letter over it; by usage or size one card
        let sections = if self.app_sort == 0 { by_letter(&list) } else { vec![(String::new(), list)] };
        let mut action: Option<(String, &'static str)> = None;
        if sections.iter().all(|(_, v)| v.is_empty()) {
            ui::group(ui, pal, None, |ui| {
                ui.add_space(12.0);
                ui.label(RichText::new("No apps match.").color(pal.dim));
                ui.add_space(12.0);
            });
        }
        for (head, list) in sections.iter().filter(|(_, v)| !v.is_empty()) {
            ui::group(ui, pal, (!head.is_empty()).then_some(head.as_str()), |ui| self.app_rows(ui, pal, list, &mut action));
        }
        self.app_list_action(ctx, &apps, action);
    }

    /// The rows of one card of the list: icon, name and what is known, and restart, close and remove on the right.
    fn app_rows(&self, ui: &mut egui::Ui, pal: &Palette, list: &[&AppInfo], action: &mut Option<(String, &'static str)>) {
        {
            // the name over what is known of it, as high as they are; in a narrow window the buttons are under them
            let space = ui.spacing().item_spacing;
            let under = ui.available_width() < 320.0;
            let words = ui.available_width() - 34.0 - 8.0 - space.x - if under { 0.0 } else { 120.0 };
            let high = |ui: &egui::Ui, text: &str, size: f32, width: f32| {
                ui.painter().layout(text.to_string(), egui::FontId::proportional(size), pal.text, width).size().y
            };
            for (i, a) in list.iter().enumerate() {
                let known = self.known_of(a);
                let mimics = self.lookalike_warn && yggdrasil_ui::lookalike::check(&a.name).suspicious();
                let name = if mimics { yggdrasil_ui::lookalike::visible(&a.name) } else { a.name.clone() };
                // (beside the warning, which has a line of its own where there is little room)
                let warning = if mimics { ui::width_of(ui, LOOKALIKE, 11.0) + space.x } else { 0.0 };
                let over = if mimics && under { high(ui, LOOKALIKE, 11.0, words) + space.y } else { 0.0 };
                let beside = if under { words } else { words - warning };
                let text = 2.0 + over + high(ui, &name, 14.0, beside) + space.y + high(ui, &known, 12.0, words);
                let height = (text + 18.0).max(56.0);
                if i > 0 {
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.left()..=r.right(), r.top(), Stroke::new(1.0, pal.border));
                }
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), height + if under { 34.0 } else { 0.0 }), Sense::click());
                ui::opens_page(&resp, &a.name, None);
                if resp.hovered() {
                    ui.painter().rect_filled(rect.shrink2(vec2(-6.0, 2.0)), CornerRadius::same(8), pal.hover.gamma_multiply(0.6));
                }
                let mut left = ui.new_child(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_size(rect.min + vec2(0.0, 10.0), vec2(words + 34.0 + 8.0 + space.x, height - 20.0)))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                app_icon(&mut left, pal, a, 34.0);
                left.add_space(8.0);
                left.vertical(|ui| {
                    ui.add_space(2.0);
                    let warn = |ui: &mut egui::Ui| {
                        ui.label(RichText::new(LOOKALIKE).size(11.0).strong().color(pal.amber))
                            .on_hover_text("Its name looks like another app's. Open it to see which app it really is");
                    };
                    let name = |ui: &mut egui::Ui| drop(ui.add(egui::Label::new(RichText::new(&name).size(14.0)).wrap()));
                    match (mimics, under) {
                        (true, false) => {
                            ui.horizontal(|ui| {
                                warn(ui);
                                name(ui);
                            });
                        }
                        (true, true) => {
                            warn(ui);
                            name(ui);
                        }
                        _ => name(ui),
                    }
                    ui.add(egui::Label::new(RichText::new(&known).size(12.0).color(pal.dim)).wrap());
                });
                let buttons = if under { rect.bottom() - 36.0 } else { rect.center().y - 15.0 };
                let mut buttons = ui.new_child(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_size(pos2(rect.right() - 110.0, buttons), vec2(110.0, 30.0)))
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                if icon_button(&mut buttons, pal, Icon::Trash, "Remove", true, true).clicked() {
                    *action = Some((a.id.clone(), "remove"));
                }
                if icon_button(&mut buttons, pal, Icon::Close, "Close", !a.running.is_empty(), false).clicked() {
                    *action = Some((a.id.clone(), "close"));
                }
                if icon_button(&mut buttons, pal, Icon::Restart, "Restart", !a.running.is_empty(), false).clicked() {
                    *action = Some((a.id.clone(), "restart"));
                }
                if resp.clicked() && action.is_none() {
                    *action = Some((a.id.clone(), "open"));
                }
            }
        }
    }

    /// What the list says of an app under its name.
    fn known_of(&self, a: &AppInfo) -> String {
        let mut bits: Vec<String> = vec![];
        if !a.running.is_empty() {
            bits.push("Running".into());
        }
        let used = a.seconds >= 60;
        match a.launches {
            // (not said of one that was used all the same: it was opened some other way)
            0 if used || !a.running.is_empty() => {}
            0 => bits.push(NEVER.into()),
            1 => bits.push("Opened once".into()),
            n => bits.push(format!("Opened {n} times")),
        }
        if used {
            bits.push(format!("Used for {}", span(a.seconds)));
        }
        let size = self.app_sizes.get(&a.id).map(|b| human_size(*b)).unwrap_or_default();
        if !size.is_empty() && size != "0 B" {
            bits.push(size);
        }
        if let Some((got, sent)) = a.bytes.filter(|_| self.app_sort == 3) {
            bits.push(format!("{} of internet data", human_size(got.saturating_add(sent))));
        }
        if a.net != NetMode::Allow {
            bits.push(match a.net {
                NetMode::Block => "no network".into(),
                NetMode::Ethernet => "Ethernet only".into(),
                NetMode::Ask => "asks before connecting".into(),
                _ => "Wi-Fi only".into(),
            });
        }
        bits.join(" · ")
    }

    fn app_list_action(&mut self, ctx: &egui::Context, apps: &[AppInfo], action: Option<(String, &'static str)>) {
        if let Some((id, what)) = action {
            let app = apps.iter().find(|a| a.id == id).cloned();
            match (what, app) {
                // (what a Flatpak app may see is read anew: another program may have changed it)
                ("open", _) => (self.app_sel, self.flatpak) = (Some(id), None),
                ("remove", _) => self.app_confirm = Some(Confirm::Remove(id)),
                ("close", Some(a)) => self.change(ctx, move || stop_app(&a)),
                ("restart", Some(a)) => self.change(ctx, move || {
                    stop_app(&a)?;
                    std::thread::sleep(std::time::Duration::from_millis(900));
                    appmgr::launch(&a)
                }),
                _ => {}
            }
        }
    }

    fn app_detail(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, id: &str) {
        let Some(apps) = self.data.installed.clone() else { return crate::loading(ui) };
        let Some(a) = apps.iter().find(|a| a.id == id).cloned() else {
            self.app_sel = None;
            return;
        };
        let developer = yggdrasil_conf::PanelConf::load().developer;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            app_icon(ui, pal, &a, 40.0);
            // (its name stands above, in the path)
            let words = if a.comment.is_empty() { &a.id } else { &a.comment };
            ui.add(egui::Label::new(RichText::new(words).color(pal.dim)).wrap());
        });
        // a name that imitates another (letters of another alphabet, hidden characters): what it really is
        if let Some((why, what)) = crate::privpack::name_warning(&a.name, &a.exec, self.lookalike_warn) {
            ui::group(ui, pal, None, |ui| {
                ui.label(RichText::new("Look-alike name").strong().color(pal.amber));
                ui.label(format!("This name may be imitating another app. {why}"));
                ui.label(RichText::new(format!("{what} ID: {}.", a.id)).size(12.0).color(pal.dim));
            });
        }

        let mut net: Option<NetMode> = None;
        let mut startup: Option<bool> = None;
        let mut policy: Option<AppPolicy> = None;
        let mut clear_cache = false;
        let mut clear_data = false;
        let mut remove = false;
        let mut restart = false;
        let mut close = false;

        let network_rules = appmgr::has_network_rules();
        if network_rules {
            ui::group(ui, pal, Some("Network"), |ui| {
                let allowed = a.net != NetMode::Block;
                let top = ui.cursor().top();
                let left = ui.min_rect().left();
                ui::row(
                    ui,
                    pal,
                    true,
                    "Network",
                    Some(if allowed {
                        "Turn this off or click its name to block this app from the network"
                    } else {
                        "This app can't send anything off your computer"
                    }),
                    |ui| {
                        let mut on = allowed;
                        if ui::switch(ui, pal, &mut on).changed() {
                            net = Some(if on { NetMode::Allow } else { NetMode::Block });
                        }
                        if developer && allowed {
                            // Developer options: limit it to one kind of connection
                            let label = match a.net {
                                NetMode::Ethernet => "Ethernet only",
                                NetMode::Wifi => "Wi-Fi only",
                                _ => "Any connection",
                            };
                            egui::ComboBox::from_id_salt("net-mode").selected_text(label).show_ui(ui, |ui| {
                                for (m, l) in [
                                    (NetMode::Allow, "Any connection"),
                                    (NetMode::Ethernet, "Ethernet only"),
                                    (NetMode::Wifi, "Wi-Fi only"),
                                ] {
                                    if ui.selectable_label(a.net == m, l).clicked() {
                                        net = Some(m);
                                    }
                                }
                            });
                        }
                    },
                );
                // clicking the name toggles it too (the part of the row left of the controls)
                let name_area = Rect::from_min_max(pos2(left, top), pos2(left + (ui.available_width() - 260.0).max(120.0), top + 44.0));
                // for the pointer only (no stop for Tab, nothing to screen readers): the switch is the control
                if ui.interact(name_area, ui.scope_id().with("net-name"), Sense::CLICK).clicked() {
                    net = Some(if allowed { NetMode::Block } else { NetMode::Allow });
                }
                if a.net != NetMode::Block {
                    ui::row(ui, pal, false, "Ask before connecting to a new place", Some("You'll get a notification to allow or deny each new address the app connects to. The connection waits until you answer"), |ui| {
                    let mut on = a.net == NetMode::Ask;
                    if ui::switch(ui, pal, &mut on).changed() {
                        net = Some(if on { NetMode::Ask } else { NetMode::Allow });
                    }
                });
                }
                ui.label(RichText::new("Applies when you open the app from the dock, the start menu, or here. You'll be asked for your password to change it. If the app is running, restart the app to apply the change.").size(11.5).color(pal.dim));
                ui.add_space(6.0);
            });
        }

        if network_rules && a.net == NetMode::Ask {
            let stale = self.ask_cache.as_ref().map(|(t, app, _)| app != &a.id || t.elapsed().as_secs() >= 3).unwrap_or(true);
            if stale {
                self.ask_cache = Some((std::time::Instant::now(), a.id.clone(), appmgr::ask_decisions(&a.id)));
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(3));
            let decisions = self.ask_cache.as_ref().map(|c| c.2.clone()).unwrap_or_default();
            let mut forget: Option<String> = None;
            ui::group(ui, pal, Some("Your allowed and denied places"), |ui| {
                if decisions.is_empty() {
                    ui::row(
                        ui,
                        pal,
                        true,
                        "Nothing yet",
                        Some("When the app first tries to connect somewhere new, you'll get a notification. Your answers are listed here"),
                        |_| {},
                    );
                }
                for (i, d) in decisions.iter().enumerate() {
                    let title = if d.name.is_empty() { d.ip.clone() } else { d.name.clone() };
                    let sub = format!(
                        "{}{}",
                        if d.allowed { "Allowed" } else { "Denied" },
                        if d.name.is_empty() { String::new() } else { format!(" · {}", d.ip) }
                    );
                    ui::row(ui, pal, i == 0, &title, Some(&sub), |ui| {
                        if ui::quiet(ui, pal, "Forget").clicked() {
                            forget = Some(d.ip.clone());
                        }
                    });
                }
            });
            if let Some(ip) = forget {
                appmgr::ask_forget(&a.id, &ip);
                self.ask_cache = None;
            }
        }

        ui::group(ui, pal, Some("General"), |ui| {
            ui::row(ui, pal, true, "Startup", None, |ui| {
                let mut on = a.startup;
                if ui::switch(ui, pal, &mut on).changed() {
                    startup = Some(on);
                }
            });
            ui::row(ui, pal, false, "Status", Some(&used(&a)), |ui| {
                if icon_button(ui, pal, Icon::Close, "Close", !a.running.is_empty(), false).clicked() {
                    close = true;
                }
                if icon_button(ui, pal, Icon::Restart, "Restart", !a.running.is_empty(), false).clicked() {
                    restart = true;
                }
                ui.label(RichText::new(if a.running.is_empty() { "Not running" } else { "Running" }).color(if a.running.is_empty() {
                    pal.dim
                } else {
                    pal.accent
                }));
            });
            if let Some((got, sent)) = a.bytes {
                let words = format!("{} received and {} sent in the last 30 days", human_size(got), human_size(sent));
                ui::row(ui, pal, false, "Internet", Some(&words), |_| {});
            }
        });

        let dirs = appmgr::data_dirs(&a);
        let cache: u64 = dirs.iter().filter(|(_, k)| *k == Kind::Cache).map(|(p, _)| self.app_dir_size(p)).sum();
        let data: u64 = dirs.iter().filter(|(_, k)| *k == Kind::Data).map(|(p, _)| self.app_dir_size(p)).sum();
        ui::group(ui, pal, Some("Storage"), |ui| {
            ui::row(ui, pal, true, "Cache", Some(&format!("{} · temporary files the app can recreate", human_size(cache))), |ui| {
                if ui::quiet(ui, pal, "Clear cache").clicked() {
                    clear_cache = true;
                }
            });
            ui::row(
                ui,
                pal,
                false,
                "Settings and data",
                Some(&format!("{} · the app's saved settings and files. Clearing them is like a fresh install", human_size(data))),
                |ui| {
                    if ui::quiet(ui, pal, "Clear data…").clicked() {
                        clear_data = true;
                    }
                },
            );
        });

        if a.flatpak {
            self.flatpak_group(ui, pal, ctx, &a);
        }

        // the sandbox is bubblewrap's: without it there is no sandbox section at all. A Flatpak app has Flatpak's, above (one that
        // was put into this one earlier can still be taken out)
        if appmgr::has_sandbox() && (!a.flatpak || a.policy.sandbox) && std::path::Path::new("/usr/bin/bwrap").exists() {
            ui::group(ui, pal, Some("Privacy sandbox (experimental)"), |ui| {
                let mut p = a.policy.clone();
                let mut changed = false;
                ui::row(
                    ui,
                    pal,
                    true,
                    "Run in a sandbox",
                    Some("Limits which files and apps it can see. Takes effect the next time you open it"),
                    |ui| {
                        changed |= ui::switch(ui, pal, &mut p.sandbox).changed();
                    },
                );
                if p.sandbox {
                    ui::row(
                        ui,
                        pal,
                        false,
                        "Files it can see",
                        Some("All of your files, or only the folders you add (and its own settings)"),
                        |ui| {
                            let sel = if p.files_all { 0 } else { 1 };
                            if let Some(i) = ui::segmented(ui, pal, &["All files", "Chosen folders"], sel) {
                                p.files_all = i == 0;
                                changed = true;
                            }
                        },
                    );
                    if !p.files_all {
                        let mut remove_at: Option<usize> = None;
                        for (i, f) in p.folders.iter().enumerate() {
                            ui::row(ui, pal, false, f, None, |ui| {
                                if icon_button(ui, pal, Icon::Close, "Stop sharing this folder", true, true).clicked() {
                                    remove_at = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove_at {
                            p.folders.remove(i);
                            changed = true;
                        }
                        ui::row(ui, pal, false, "Add a folder", Some("Enter its path, such as ~/Documents"), |ui| {
                            let add = ui::action(ui, pal, "Add").clicked();
                            ui.add(egui::TextEdit::singleline(&mut self.app_folder).hint_text("~/Documents").desired_width(200.0))
                                .accessible_name("Folder to add");
                            if add && !self.app_folder.trim().is_empty() {
                                let raw = self.app_folder.trim().to_string();
                                let path = if let Some(rest) = raw.strip_prefix("~/") {
                                    format!("{}/{rest}", std::env::var("HOME").unwrap_or_default())
                                } else {
                                    raw
                                };
                                if std::path::Path::new(&path).is_dir() && !p.folders.contains(&path) {
                                    p.folders.push(path);
                                    changed = true;
                                }
                                self.app_folder.clear();
                            }
                        });
                    }
                    ui::row(ui, pal, false, "Can see other apps", Some("When this is off, it can't see what else is running"), |ui| {
                        changed |= ui::switch(ui, pal, &mut p.see_others).changed();
                    });
                }
                if changed {
                    policy = Some(p);
                }
            });
        }

        ui::group(ui, pal, None, |ui| {
            ui::row(ui, pal, true, "Remove this app", Some("Uninstalls it from your computer"), |ui| {
                if ui::quiet(ui, pal, "Remove…").clicked() {
                    remove = true;
                }
            });
        });

        // apply
        if let Some(m) = net {
            let id = a.id.clone();
            self.change(ctx, move || appmgr::set_network(&id, m));
        }
        if let Some(on) = startup {
            let app = a.clone();
            self.change(ctx, move || appmgr::set_startup(&app, on));
        }
        if let Some(p) = policy {
            let id = a.id.clone();
            self.change(ctx, move || appmgr::save_policy(&id, &p));
        }
        if clear_cache {
            let app = a.clone();
            self.change(ctx, move || appmgr::clear_dirs(&app, Kind::Cache).map(|_| ()));
        }
        if clear_data {
            self.app_confirm = Some(Confirm::ClearData(a.id.clone()));
        }
        if remove {
            self.app_confirm = Some(Confirm::Remove(a.id.clone()));
        }
        if close {
            let app = a.clone();
            self.change(ctx, move || stop_app(&app));
        }
        if restart {
            let app = a.clone();
            self.change(ctx, move || {
                stop_app(&app)?;
                std::thread::sleep(std::time::Duration::from_millis(900));
                appmgr::launch(&app)
            });
        }
    }

    /// What a Flatpak app may see (flatpak.rs): where the computer is, and the other programs.
    fn flatpak_group(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, a: &AppInfo) {
        let access = match &self.flatpak {
            Some((id, access)) if *id == a.id => *access,
            _ => {
                self.flatpak = Some((a.id.clone(), None));
                let (tx, ctx, id) = (self.tx.clone(), ctx.clone(), a.id.clone());
                std::thread::spawn(move || {
                    let access = Flatpak::here().access(&id);
                    let _ = tx.send(crate::Msg::Flatpak(id, access));
                    ctx.request_repaint();
                });
                None
            }
        };
        let Some(access) = access else { return };
        type Set = fn(&Flatpak, &str, bool) -> Result<(), String>;
        let mut set: Option<(Set, bool)> = None;
        ui::group(ui, pal, Some("Privacy"), |ui| {
            if let Some(l) = access.location {
                let words = match l {
                    Location::Off => "Off. It isn't told where you are",
                    Location::Asks => "It asks you the first time",
                    Location::Allowed => "You allowed it to see where you are",
                    Location::Direct => "It can see where you are without asking",
                };
                ui::row(ui, pal, true, "Location", Some(words), |ui| {
                    let mut on = l != Location::Off;
                    if ui::switch(ui, pal, &mut on).changed() {
                        set = Some((Flatpak::set_location, on));
                    }
                });
            }
            let first = access.location.is_none();
            let words = match access.others {
                Others::Hidden => "No. They're hidden from it by Flatpak",
                Others::Off => "Off. It can't see what else is running",
                Others::On => "It can see and control them. Some editors and terminals need this",
            };
            ui::row(ui, pal, first, "Can see other apps", Some(words), |ui| {
                // (an app that does not ask for it has nothing to switch)
                let mut on = access.others == Others::On;
                if access.others != Others::Hidden && ui::switch(ui, pal, &mut on).changed() {
                    set = Some((Flatpak::set_others, on));
                }
            });
            if !a.running.is_empty() {
                ui::footnote(ui, pal, "Changes apply the next time you open the app.");
            }
        });
        if let Some((set, on)) = set {
            let (tx, id) = (self.tx.clone(), a.id.clone());
            self.change(ctx, move || {
                let f = Flatpak::here();
                let done = set(&f, &id, on);
                let _ = tx.send(crate::Msg::Flatpak(id.clone(), f.access(&id)));
                done
            });
        }
    }

    /// The size of a folder, measured once in the background and remembered.
    fn app_dir_size(&mut self, p: &std::path::Path) -> u64 {
        if let Some(s) = self.dir_sizes.get(p) {
            return *s;
        }
        let tx = self.tx.clone();
        let path = p.to_path_buf();
        self.dir_sizes.insert(path.clone(), 0);
        std::thread::spawn(move || {
            let n = appmgr::dir_size(&path);
            let _ = tx.send(crate::Msg::DirSize(path, n));
        });
        0
    }

    fn app_confirm_window(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(c) = self.app_confirm.clone() else { return };
        let apps = self.data.installed.clone().unwrap_or_default();
        let id = match &c {
            Confirm::Remove(i) | Confirm::ClearData(i) => i.clone(),
        };
        let Some(a) = apps.iter().find(|a| a.id == id).cloned() else {
            self.app_confirm = None;
            return;
        };
        let mut answer = None;
        let owner = if matches!(c, Confirm::Remove(_)) { self.app_owner(&a) } else { None };
        let escaped = ui::dialog(match c {
            Confirm::Remove(_) => format!("Remove {}?", a.name),
            Confirm::ClearData(_) => format!("Clear {}'s data?", a.name),
        })
        .width(420.0)
        .show(ctx, |ui| {
            match &c {
                Confirm::Remove(_) => {
                    match &owner {
                        Some((pkg, true)) => {
                            ui.label(format!("This removes the Flatpak {pkg}. Its saved data is kept unless you clear it first."));
                        }
                        Some((pkg, false)) if appmgr::protected(pkg) => {
                            ui.label(
                                RichText::new(format!("This app is part of the desktop (package {pkg}), so you can't remove it here."))
                                    .color(pal.accent),
                            );
                        }
                        Some((pkg, false)) => {
                            ui.label(format!(
                                "This uninstalls the package {pkg} and its system-wide settings. Your own settings and files are kept."
                            ));
                        }
                        None => {
                            ui.label(
                                RichText::new("You can't remove this app here because it isn't clear which package it came from.")
                                    .color(pal.accent),
                            );
                        }
                    };
                }
                Confirm::ClearData(_) => {
                    ui.label("The next time you open the app, it starts fresh, as if newly installed. These folders will be deleted:");
                    ui.add_space(4.0);
                    for (p, k) in appmgr::data_dirs(&a).into_iter().filter(|(_, k)| *k == Kind::Data) {
                        let _ = k;
                        ui.label(RichText::new(p.display().to_string()).size(12.0));
                    }
                    ui.add_space(4.0);
                    if appmgr::files_wait(&a) {
                        ui.label("Files still waiting to upload to a cloud drive won't be deleted.");
                    }
                    ui.label("You'll be asked for your password.");
                }
            }
            let removable = match (&c, &owner) {
                (Confirm::Remove(_), Some((pkg, false))) => !appmgr::protected(pkg),
                (Confirm::Remove(_), Some((_, true))) => true,
                (Confirm::Remove(_), None) => false,
                _ => true,
            };
            let yes = if matches!(c, Confirm::Remove(_)) { "Remove" } else { "Clear data" };
            answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), smallwin::dangerous(yes, true).on(removable)]);
        });
        if answer == Some(true) {
            self.app_confirm = None;
            self.app_sel = if matches!(c, Confirm::Remove(_)) { None } else { self.app_sel.clone() };
            match c {
                Confirm::Remove(_) => {
                    if let Some((pkg, flat)) = owner {
                        self.change(ctx, move || {
                            if flat {
                                crate::sys::act("flatpak", &["uninstall", "-y", "--noninteractive", &pkg])
                            } else {
                                crate::sys::act("pkexec", &["pacman", "-Rns", "--noconfirm", &pkg])
                            }
                        });
                    }
                }
                Confirm::ClearData(_) => {
                    let app = a.clone();
                    self.change(ctx, move || {
                        crate::sys::act("pkexec", &["/usr/bin/true"])?;
                        appmgr::clear_dirs(&app, Kind::Data).map(|_| ())
                    });
                }
            }
        } else if answer.is_some() || escaped {
            self.app_confirm = None;
        }
    }

    /// Which package (or Flatpak) the app came from, looked up once.
    fn app_owner(&mut self, a: &AppInfo) -> Option<(String, bool)> {
        if let Some(o) = self.owners.get(&a.id) {
            return o.clone();
        }
        let o = appmgr::owner(a);
        self.owners.insert(a.id.clone(), o.clone());
        o
    }
}

/// Close an app: stop the scopes it runs in.
fn stop_app(a: &AppInfo) -> Result<(), String> {
    if a.running.is_empty() {
        return Ok(());
    }
    let mut args = vec!["--user".to_string(), "stop".to_string()];
    args.extend(a.running.iter().cloned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    crate::sys::act("systemctl", &refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> AppInfo {
        AppInfo { id: name.to_lowercase(), name: name.into(), ..Default::default() }
    }

    #[test]
    fn it_is_said_that_files_for_a_cloud_drive_are_not_deleted() {
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let h = std::env::temp_dir().join(format!("yggdrasil-settings-clear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        std::env::set_var("HOME", &h);
        std::env::remove_var("XDG_DATA_HOME");
        let mut a = App::bare();
        (a.data.installed, a.app_confirm) = (Some(vec![app("Minos")]), Some(Confirm::ClearData("minos".into())));
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let mut said = |folder: &str| {
            std::fs::create_dir_all(h.join(".local/share/minos").join(folder)).unwrap();
            let mut frame = || ui::headless::frame(&ctx, vec![], |ui| a.app_confirm_window(ui.ctx(), &pal));
            // (a window shows from its second frame on)
            frame();
            let texts = frame();
            assert!(texts.iter().any(|(t, _)| t == "Clear Minos's data?"), "{texts:?}");
            texts.iter().any(|(t, _)| t == "Files still waiting to upload to a cloud drive won't be deleted.")
        };
        let there = [said("other"), said("cloud-waiting/work/saved 2026-12-24 07-00-00")];
        let _ = std::fs::remove_dir_all(&h);
        assert_eq!(there, [false, true]);
    }

    /// A Flatpak app's page has Flatpak's own sandbox, and not ours, unless the app was put into ours earlier. What is not there is
    /// not shown: the location on a computer without a location service, a switch for what the app does not ask for.
    #[test]
    fn how_an_app_was_used_is_said_in_plain_words() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let said = |launches, last_used, seconds| used(&AppInfo { launches, last_used, seconds, ..Default::default() });
        assert_eq!(said(0, 0, 0), "Not opened yet");
        assert_eq!(said(0, 0, 90), "Used for 1 min in total");
        assert_eq!(said(1, now - 600, 180_000), "Opened once, 10 min ago. Used for 50 h in total");
        assert_eq!(said(7, now - 7200, 3720), "Opened 7 times, last 2 h ago. Used for 1 h 2 min in total");
    }

    #[test]
    fn a_flatpak_apps_page_says_what_it_may_see() {
        use crate::flatpak::Access;
        let mut a = App::bare();
        let app = AppInfo { id: "org.example.App".into(), name: "Example".into(), flatpak: true, ..Default::default() };
        a.data.installed = Some(vec![app]);
        a.app_sel = Some("org.example.App".into());
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let mut page = |access: Option<Access>| {
            a.flatpak = Some(("org.example.App".into(), access));
            let mut frame = || ui::headless::frame(&ctx, vec![], |ui| a.page_apps(ui, &pal, &ui.ctx().clone()));
            frame();
            frame().into_iter().map(|(t, _)| t).collect::<Vec<String>>()
        };
        let has = |page: &[String], words: &str| page.iter().any(|t| t == words);
        let all = page(Some(Access { location: Some(Location::Asks), others: Others::On }));
        assert!(has(&all, "Location") && has(&all, "It asks you the first time"), "{all:?}");
        assert!(has(&all, "It can see and control them. Some editors and terminals need this"), "{all:?}");
        assert!(!all.iter().any(|t| t.starts_with("Privacy sandbox")), "{all:?}");
        let less = page(Some(Access { location: None, others: Others::Hidden }));
        assert!(!has(&less, "Location") && has(&less, "No. They're hidden from it by Flatpak"), "{less:?}");
        // Flatpak does not know it: nothing is claimed
        assert!(!has(&page(None), "Can see other apps"));
    }

    #[test]
    fn a_to_z_has_a_section_per_letter() {
        let apps = [app("calculator"), app("Agora"), app("7-Zip"), app("Ägypten"), app("Browser"), app("Builder")];
        let list = sorted(&apps, 0, &HashMap::new(), "", true);
        let s = by_letter(&list);
        let heads: Vec<&str> = s.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(heads, ["#", "A", "B", "C", "Ä"]);
        assert_eq!(s[2].1.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Browser", "Builder"]);
        // the search narrows the list first
        let list = sorted(&apps, 0, &HashMap::new(), "bu", true);
        assert_eq!(by_letter(&list).len(), 1);
    }

    #[test]
    fn apps_are_sorted_by_their_bytes_where_they_are_counted() {
        let with = |name: &str, bytes| AppInfo { bytes, ..app(name) };
        let mut apps = [with("Web", Some((3 << 30, 1 << 20))), app("Calculator"), with("Sync", Some((0, 5 << 30)))];
        let names: Vec<String> = sorted(&apps, 3, &HashMap::new(), "", true).iter().map(|a| a.name.clone()).collect();
        assert_eq!(names, ["Sync", "Web", "Calculator"]);
        let mut a = App::bare();
        a.app_sort = 3;
        assert_eq!(a.known_of(&apps[0]), "Not opened yet · 3.0 GB of internet data");
        a.app_sort = 0;
        assert_eq!(a.known_of(&apps[0]), "Not opened yet");

        // the choice is there only when something is counted
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let mut offered = |apps: &[AppInfo]| {
            a.data.installed = Some(apps.to_vec());
            ui::headless::frame(&ctx, vec![], |ui| a.page_apps(ui, &pal, &ctx));
            ui::headless::frame(&ctx, vec![], |ui| a.page_apps(ui, &pal, &ctx)).iter().any(|(t, _)| t == "Internet")
        };
        assert!(offered(&apps));
        apps.iter_mut().for_each(|a| a.bytes = None);
        assert!(!offered(&apps));
    }
}
