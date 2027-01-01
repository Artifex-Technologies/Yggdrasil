//! The page "Take your apps with you" (carry.rs): saves the list of this computer, or opens one, shows what it means here, and installs
//! what is ticked the way Agora installs anything: the system's reviewed apps here with progress, the rest in one terminal window
//! where its questions and recipes can be read.

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui::{self, vec2, Rect, RichText};

use crate::carry::{self, Known, List, Row, State};
use crate::catalog::{self, Offer, Source};
use crate::{install, run_in_terminal, App, Msg};

/// What the terminal window with the rest is known by among the things at work.
const REST: &str = "*list*";

#[derive(Default)]
pub struct Carry {
    /// Something runs in the background: the words for it.
    pub busy: Option<&'static str>,
    /// How the last save or open ended, and whether badly.
    said: Option<(String, bool)>,
    opened: Option<Opened>,
    /// Ticked add-ons that wait for their app to be installed, by entry id.
    add_ons: Vec<String>,
    /// What is installed in a terminal window once the installs here have ended.
    rest: Vec<Source>,
}

struct Opened {
    list: List,
    known: Known,
    rows: Vec<Row>,
    /// `carry::key` of what is ticked.
    picked: HashSet<String>,
    /// How much pacman downloads for these packages: asked for them, and its answer once it came.
    size: Option<(Vec<String>, Option<Option<u64>>)>,
}

pub enum News {
    /// Saved, with the words for it; None: no file was chosen.
    Saved(Result<Option<String>, String>),
    Opened(Result<Option<(List, Known)>, String>),
    Size(Vec<String>, Option<u64>),
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "December 30, 2026" of "2026-12-30"; empty when it is no day.
fn long_day(day: &str) -> String {
    let months = "January February March April May June July August September October November December";
    let mut parts = day.split('-').map(|p| p.parse::<usize>().ok());
    let (Some(Some(y)), Some(Some(m)), Some(Some(d)), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    match months.split(' ').nth(m.wrapping_sub(1)) {
        Some(month) if (1..=31).contains(&d) => format!("{month} {d}, {y}"),
        _ => String::new(),
    }
}

impl App {
    /// The entries of the operating system's catalog: the first ones of `apps`, so an index is good for both.
    fn own_apps(&self) -> &[catalog::Entry] {
        let n = self.catalogs.first().map_or(0, |c| c.apps.len()).min(self.apps.len());
        &self.apps[..n]
    }

    /// What the opened list means here, worked out again: something was installed, or the catalogs were read.
    pub fn judge_list(&mut self) {
        let Some(mut o) = self.carry.opened.take() else { return };
        o.rows = carry::judge(&o.list, self.own_apps(), &self.installed, &o.known);
        self.carry.opened = Some(o);
    }

    fn save_list(&mut self, ctx: &egui::Context) {
        self.carry.busy = Some("Checking what's installed...");
        self.carry.said = None;
        let (own, tx, ctx) = (self.own_apps().to_vec(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let save = || {
                let mut list = carry::gather(&own, &catalog::read_installed(), &carry::Here::read());
                let day = std::process::Command::new("date").arg("+%F").output().map_err(|e| e.to_string())?;
                list.saved = String::from_utf8_lossy(&day.stdout).trim().to_string();
                if list.apps.is_empty() && list.others.is_empty() {
                    return Err("You haven't installed anything besides what comes with the system.".to_string());
                }
                let Some(path) = carry::choose("Save your app list", Some("my-apps.json"))? else { return Ok(None) };
                std::fs::write(&path, carry::write(&list)).map_err(|e| format!("Couldn't save the list: {e}"))?;
                let others = match list.others.len() {
                    0 => String::new(),
                    n => format!(" and {}", count(n, "other package", "other packages")),
                };
                Ok(Some(format!("Saved {}{others} in {}.", count(list.apps.len(), "app", "apps"), path.display())))
            };
            let _ = tx.send(Msg::Carry(News::Saved(save())));
            ctx.request_repaint();
        });
    }

    /// Opens a list: the file given, else the one chosen in the desktop's file window.
    pub fn open_list(&mut self, ctx: &egui::Context, file: Option<PathBuf>) {
        self.carry.busy = Some("Checking what's in the list...");
        self.carry.said = None;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let open = || {
                let Some(path) = file.map_or_else(|| carry::choose("Open an app list", None), |f| Ok(Some(f)))? else {
                    return Ok(None);
                };
                let list = carry::open(&path)?;
                let known = Known::ask(&list);
                Ok(Some((list, known)))
            };
            let _ = tx.send(Msg::Carry(News::Opened(open())));
            ctx.request_repaint();
        });
    }

    pub fn carry_news(&mut self, news: News) {
        match news {
            News::Size(asked, bytes) => {
                if let Some(size) = self.carry.opened.as_mut().and_then(|o| o.size.as_mut()).filter(|s| s.0 == asked) {
                    size.1 = Some(bytes);
                }
            }
            News::Saved(end) => {
                self.carry.busy = None;
                self.carry.said = match end {
                    Ok(words) => words.map(|w| (w, false)),
                    Err(e) => Some((e, true)),
                };
            }
            News::Opened(end) => {
                self.carry.busy = None;
                match end {
                    Ok(None) => {}
                    Err(e) => self.carry.said = Some((e, true)),
                    Ok(Some((list, known))) => {
                        self.carry.opened = Some(Opened { list, known, rows: vec![], picked: HashSet::new(), size: None });
                        self.judge_list();
                        if let Some(o) = &mut self.carry.opened {
                            o.picked = o.rows.iter().filter(|r| r.app && r.state == State::Get).map(|r| carry::key(&r.source)).collect();
                        }
                    }
                }
            }
        }
    }

    /// The rows that are ticked and can be installed.
    fn ticked(&self) -> Vec<Row> {
        let Some(o) = &self.carry.opened else { return vec![] };
        let own = self.own_apps();
        let on = |r: &&Row| o.picked.contains(&carry::key(&r.source)) && carry::can_tick(&o.rows, &o.picked, own, &self.installed, r);
        o.rows.iter().filter(on).cloned().collect()
    }

    /// Whether Agora installs a row itself: the system's reviewed apps, and its own components.
    fn installs_here(&self, r: &Row) -> bool {
        r.entry.is_some_and(|i| self.apps[i].reviewed || matches!(r.source, Source::Component(_)))
    }

    fn install_list(&mut self, ctx: &egui::Context) {
        let ticked = self.ticked();
        let (here, rest): (Vec<Row>, Vec<Row>) = ticked.into_iter().partition(|r| self.installs_here(r));
        self.carry.rest = rest.into_iter().map(|r| r.source).collect();
        for i in here.iter().filter_map(|r| r.entry) {
            if catalog::offer(&self.apps, &self.installed, &self.apps[i]) == Offer::NeedsParent {
                self.carry.add_ons.push(self.apps[i].id.clone());
            } else {
                self.run_job(ctx, i, install::Op::Install);
            }
        }
        self.bring_the_rest(ctx);
    }

    /// Goes on with what waits: an add-on once its app is installed (never when that failed or was cancelled), and the terminal
    /// window once nothing is being installed here, because both need the package database.
    pub fn bring_the_rest(&mut self, ctx: &egui::Context) {
        for id in std::mem::take(&mut self.carry.add_ons) {
            let Some(i) = self.apps.iter().position(|e| e.id == id) else { continue };
            let Some(parent) = catalog::parent_of(&self.apps, &self.apps[i]) else { continue };
            if self.installed.has_own(&self.apps[parent]) {
                self.run_job(ctx, i, install::Op::Install);
            } else if self.cautions.contains(&self.apps[parent].id)
                || self
                    .job_snapshot(&self.apps[parent].id)
                    .is_some_and(|j| !matches!(j.status, install::Status::Failed(_) | install::Status::Cancelled))
            {
                self.carry.add_ons.push(id);
            }
        }
        // (an app whose caution waits for an answer may become a job)
        let working = !self.carry.add_ons.is_empty()
            || !self.cautions.is_empty()
            || self.jobs.iter().any(|j| j.lock().is_ok_and(|j| j.status.active()));
        if working || self.busy.contains(REST) {
            return;
        }
        // looked at now: an install before it may have fetched the package lists
        let rest = std::mem::take(&mut self.carry.rest);
        if let Some(script) = carry::terminal_script(&rest, yggdrasil_updates::lists_missing()) {
            self.busy.insert(REST.into());
            run_in_terminal(script, REST.into(), self.tx.clone(), ctx.clone());
        }
    }

    pub fn page_carry(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let dim = self.pal.dim;
        ui.label(
            RichText::new(
                "Save a list of the apps you installed, then open it in Agora on another computer and choose what to install. The list \
                 doesn't include your settings, your files, or anything that comes with the system.",
            )
            .color(dim),
        );
        ui.add_space(8.0);
        let idle = self.carry.busy.is_none();
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(idle, egui::Button::new("Save a list...").min_size(vec2(120.0, 28.0))).clicked() {
                self.save_list(ctx);
            }
            if ui.add_enabled(idle, egui::Button::new("Open a list...").min_size(vec2(120.0, 28.0))).clicked() {
                self.open_list(ctx, None);
            }
            if let Some(words) = self.carry.busy {
                let spinner = ui.spacing().interact_size.y + ui.spacing().item_spacing.x;
                if spinner + crate::wide(ui, words) > ui.available_size_before_wrap().x {
                    ui.end_row();
                }
                ui.spinner();
                ui.label(RichText::new(words).color(dim));
            }
        });
        if let Some((words, bad)) = &self.carry.said {
            ui.add_space(4.0);
            ui.label(RichText::new(words).color(if *bad { self.pal.amber } else { self.pal.text }));
        }
        if self.carry.opened.is_some() {
            self.opened_list(ui, ctx);
        }
    }

    fn opened_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(o) = &self.carry.opened else { return };
        let (rows, saved) = (o.rows.clone(), long_day(&o.list.saved));
        self.section(ui, &if saved.is_empty() { "App list".to_string() } else { format!("App list from {saved}") }, None);
        let ticked = self.ticked();
        self.ask_size(ctx, &ticked);
        ui.horizontal(|ui| {
            let label = match ticked.len() {
                0 => "Install".to_string(),
                n => format!("Install {n}"),
            };
            let free = self.carry.rest.is_empty() && self.carry.add_ons.is_empty() && !self.busy.contains(REST);
            let working = ticked.iter().filter_map(|r| r.entry).any(|i| self.is_running(&self.apps[i].id));
            let button = egui::Button::new(RichText::new(label).color(self.pal.on_accent())).fill(self.pal.accent);
            if ui.add_enabled(free && !working && !ticked.is_empty(), button.min_size(vec2(110.0, 28.0))).clicked() {
                self.install_list(ctx);
            }
            ui.add(egui::Label::new(RichText::new(self.size_line(&ticked)).color(self.pal.dim)).wrap());
        });
        if ticked.iter().any(|r| !self.installs_here(r)) {
            let os = catalog::os_name();
            ui.label(
                RichText::new(format!(
                    "Anything {os} hasn't reviewed is installed in a terminal window, where you can see what it does and answer yes or no."
                ))
                .size(12.0)
                .color(self.pal.dim),
            );
        }
        for (app, title) in [(true, "Apps"), (false, "Other packages")] {
            let part: Vec<&Row> = rows.iter().filter(|r| r.app == app && r.state == State::Get).collect();
            if part.is_empty() {
                continue;
            }
            self.section(ui, title, None);
            if !app {
                ui.label(
                    RichText::new(
                        "Tools, drivers, and parts that aren't in the app menu. Some only make sense on the computer they came from, so \
                         select the ones you know.",
                    )
                    .size(12.0)
                    .color(self.pal.dim),
                );
                ui.add_space(4.0);
            }
            for r in part {
                self.list_row(ui, &rows, r);
            }
        }
        let names = |state: fn(&State) -> bool| rows.iter().filter(|r| state(&r.state)).map(|r| r.name.clone()).collect::<Vec<_>>();
        let here = names(|s| *s == State::Here);
        if !here.is_empty() {
            self.section(ui, &format!("Already installed ({})", here.len()), None);
            ui.label(RichText::new(here.join(", ")).color(self.pal.dim));
        }
        if rows.iter().any(|r| matches!(r.state, State::Gone(_))) {
            self.section(ui, "Not available here", None);
            for r in &rows {
                if let State::Gone(why) = &r.state {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&r.name);
                        ui.label(RichText::new(why).size(12.0).color(self.pal.dim));
                    });
                }
            }
        }
    }

    fn list_row(&mut self, ui: &mut egui::Ui, rows: &[Row], r: &Row) {
        let Some(o) = &self.carry.opened else { return };
        let key = carry::key(&r.source);
        let can = carry::can_tick(rows, &o.picked, self.own_apps(), &self.installed, r);
        let was = can && o.picked.contains(&key);
        let mut on = was;
        ui.horizontal_wrapped(|ui| {
            // an empty tick box has nearly the page's color: a line around it
            let edge = &mut ui.visuals_mut().widgets.inactive.bg_stroke;
            if edge.is_empty() {
                *edge = egui::Stroke::new(1.0, self.pal.border);
            }
            if rows.iter().any(|x| x.app == r.app && x.entry.is_some() && x.state == State::Get) {
                // a column of its own, empty for a package that the catalog has no picture of
                let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
                if let Some(i) = r.entry {
                    self.icon(ui, Rect::from_center_size(rect.center(), vec2(20.0, 20.0)), &self.apps[i]);
                }
            }
            ui.add_enabled(can, egui::Checkbox::new(&mut on, r.name.as_str()));
            let parent = r.entry.filter(|_| !can).and_then(|i| catalog::parent_of(&self.apps, &self.apps[i]));
            let words = match parent {
                Some(p) => format!("needs {}", self.apps[p].name),
                None => r.whence.to_string(),
            };
            ui.label(RichText::new(words).size(12.0).color(self.pal.dim));
        });
        if on != was {
            if let Some(o) = &mut self.carry.opened {
                if on {
                    o.picked.insert(key);
                } else {
                    o.picked.remove(&key);
                }
            }
        }
    }

    /// The repositories' packages among the ticked rows, a component's own among them.
    fn repository_packages(&self, ticked: &[Row]) -> Vec<String> {
        let known = self.carry.opened.as_ref().and_then(|o| o.known.repositories.as_ref());
        let mut packages: Vec<String> = vec![];
        for r in ticked {
            match &r.source {
                Source::Pacman(p) => packages.extend(p.iter().cloned()),
                Source::Component(id) => {
                    let own = self.installed.components.iter().find(|c| &c.0 == id).map(|c| c.1.as_slice()).unwrap_or_default();
                    packages.extend(own.iter().filter(|p| known.is_some_and(|k| k.contains(*p))).cloned());
                }
                _ => {}
            }
        }
        packages.sort();
        packages.dedup();
        packages
    }

    /// Asks pacman how much it would download for what is ticked, once for each choice and one question at a time.
    fn ask_size(&mut self, ctx: &egui::Context, ticked: &[Row]) {
        let packages = self.repository_packages(ticked);
        let Some(o) = &mut self.carry.opened else { return };
        if o.known.repositories.is_none() || o.size.as_ref().is_some_and(|(asked, answer)| *asked == packages || answer.is_none()) {
            return;
        }
        o.size = Some((packages.clone(), None));
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let bytes = carry::download(&packages);
            let _ = tx.send(Msg::Carry(News::Size(packages, bytes)));
            ctx.request_repaint();
        });
    }

    /// "About 1.2 GB to download, not including what's built from the AUR", as far as it is known.
    fn size_line(&self, ticked: &[Row]) -> String {
        let Some(o) = self.carry.opened.as_ref().filter(|_| !ticked.is_empty()) else { return String::new() };
        let packages = self.repository_packages(ticked);
        let own = match &o.size {
            _ if packages.is_empty() => Some(0),
            Some((asked, Some(bytes))) if *asked == packages => *bytes,
            Some((_, None)) => return "Calculating the size...".into(),
            _ => None,
        };
        let flatpaks = ticked.iter().filter_map(|r| if let Source::Flatpak(id) = &r.source { Some(id) } else { None });
        let sizes: Option<u64> = flatpaks.map(|id| carry::bytes(o.known.flathub.as_ref()?.get(id)?)).sum();
        let aur = ticked.iter().any(|r| matches!(r.source, Source::Aur(_)));
        match own.zip(sizes).map(|(a, b)| a + b) {
            None => "The download size isn't known.".into(),
            Some(0) if aur => "Built on your computer from the AUR. The size isn't known in advance.".into(),
            Some(0) => "Nothing to download.".into(),
            Some(n) => {
                format!("About {} to download{}", carry::size_words(n), if aur { ", not including what's built from the AUR" } else { "" })
            }
        }
    }
}

#[cfg(test)]
#[path = "carry_page_tests.rs"]
mod tests;
