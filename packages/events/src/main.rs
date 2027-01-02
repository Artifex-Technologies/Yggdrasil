//! yggdrasil-events: the Event Viewer. Windows' Event Viewer for the Linux journal, in Yggdrasil's look: the System,
//! Application, Security and Setup logs, the kernel's messages, and a log for each desktop program and each service, with
//! levels, filters, an entry's details, live tail and export (logs.rs has what each log reads). Its page Problems shows each error
//! and crash of the last 30 days once (problems.rs, problems_page.rs).
//!
//!     yggdrasil-events [problems|system|application|security|setup|kernel]
//!
//! It reads a page at a time (500 entries, Load older for more) and only while it is open; live tail runs journalctl
//! --follow while it is switched on and the window is drawn. A debug build takes `--demo`: made-up entries
//! (tests/fixtures), nothing is run, for tests and screenshots.

mod entry;
mod export;
mod logs;
mod pacman;
mod problems;
mod problems_page;
mod reader;
#[cfg(test)]
mod reader_tests;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use eframe::egui::{self, vec2, Align2, Color32, CornerRadius, FontId, Margin, RichText, Sense, Stroke};
use jiff::tz::TimeZone;
use yggdrasil_ui::theme::{self, Palette};
use yggdrasil_ui::{chrome, focus, table, widgets};

use entry::{Entry, Level};
use export::Format;
use logs::{Boot, Log, Query, Since};
use reader::{BootInfo, Demo, Follow, Page};

/// At most this many entries are kept (the oldest go when live tail brings more).
const MAX_ROWS: usize = 20_000;
const ROW_H: f32 = 24.0;

struct Row {
    seq: u64,
    e: Entry,
}

enum Msg {
    Page { gen: u64, older: bool, result: Result<Page, String> },
    Problems { gen: u64, result: Result<Option<problems::Found>, String> },
    Boots(Vec<BootInfo>),
    Services(Vec<(String, bool)>),
    Exported(Result<Option<std::path::PathBuf>, String>),
}

/// The list of a log's entries.
const ENTRIES: &str = "Entries";

struct App {
    demo: Option<Arc<Demo>>,
    tz: TimeZone,
    /// What a security monitor's integration adds to the Security log (`events`).
    security_extra: Vec<(String, String)>,
    log: Log,
    boot: Boot,
    boots: Vec<BootInfo>,
    since: Since,
    levels: [bool; 5],
    /// The search box: filters what is loaded as it is typed; Enter asks journalctl for it (`grep`).
    find: String,
    grep: String,
    rows: VecDeque<Row>,
    shown: Vec<usize>,
    next_seq: u64,
    selected: Option<u64>,
    more: bool,
    file_offset: Option<u64>,
    loading: bool,
    gen: u64,
    /// Told to what is being read when it is not wanted any more.
    stop: Arc<AtomicBool>,
    problems: problems_page::Page,
    note: Option<String>,
    error: Option<String>,
    status: String,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    live: bool,
    follow: Option<Follow>,
    services: Option<Vec<(String, bool)>>,
    services_open: bool,
    unit_find: String,
    exporting: bool,
    focus_find: bool,
}

impl App {
    fn new(ctx: &egui::Context, log: Log, demo: Option<Demo>) -> App {
        let (tx, rx) = channel();
        let security_extra =
            yggdrasil_conf::integrations::first("security").and_then(|i| i.get("events").map(logs::parse_extra)).unwrap_or_default();
        let mut app = App {
            demo: demo.map(Arc::new),
            tz: TimeZone::system(),
            security_extra,
            log,
            boot: Boot::Current,
            boots: vec![],
            since: Since::Any,
            levels: [true; 5],
            find: String::new(),
            grep: String::new(),
            rows: VecDeque::new(),
            shown: vec![],
            next_seq: 0,
            selected: None,
            more: false,
            file_offset: None,
            loading: false,
            gen: 0,
            stop: Default::default(),
            problems: Default::default(),
            note: None,
            error: None,
            status: String::new(),
            tx,
            rx,
            live: false,
            follow: None,
            services: None,
            services_open: false,
            unit_find: String::new(),
            exporting: false,
            focus_find: false,
        };
        if app.demo.is_some() {
            // the made-up journal is from 2026-11-30: every boot, so the pictures do not depend on today's date
            app.boot = Boot::All;
            app.tz = TimeZone::get("America/Denver").unwrap_or(TimeZone::UTC);
        } else {
            let (tx, c) = (app.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Boots(reader::boots(false)));
                c.request_repaint();
            });
        }
        app.reload(ctx);
        app
    }

    fn query(&self) -> Query {
        Query {
            log: self.log.clone(),
            extra: if self.log == Log::Security { self.security_extra.clone() } else { vec![] },
            boot: self.boot.clone(),
            since: self.since,
            levels: self.levels_asked(),
            grep: self.grep.clone(),
            older_than: None,
            limit: logs::PAGE,
        }
    }

    /// The levels ticked; a problem's entries are its errors, whatever is ticked for the logs.
    fn levels_asked(&self) -> [bool; 5] {
        if self.log.has_choices() {
            self.levels
        } else {
            [true, true, false, false, false]
        }
    }

    /// Ends what is being read, and lets go of what was.
    fn clear(&mut self) {
        self.follow = None;
        self.gen += 1;
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Default::default();
        self.loading = false;
        self.rows.clear();
        self.shown.clear();
        self.selected = None;
        self.more = false;
        self.file_offset = None;
        self.note = None;
        self.error = None;
    }

    /// Reads the log again from its newest entry (live tail starts again after it).
    fn reload(&mut self, ctx: &egui::Context) {
        self.clear();
        if self.log == Log::Problems {
            self.read_problems(ctx);
        } else {
            self.fetch(ctx, self.query(), None, false);
        }
    }

    fn load_older(&mut self, ctx: &egui::Context) {
        let mut q = self.query();
        q.older_than = self.rows.back().map(|r| r.e.cursor.clone()).filter(|c| !c.is_empty());
        if q.log.journal() && q.older_than.is_none() {
            return;
        }
        self.fetch(ctx, q, self.file_offset, true);
    }

    fn fetch(&mut self, ctx: &egui::Context, q: Query, offset: Option<u64>, older: bool) {
        self.loading = true;
        let (tx, c, gen, demo, tz) = (self.tx.clone(), ctx.clone(), self.gen, self.demo.clone(), self.tz.clone());
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            let result = reader::load(&q, offset, demo.as_deref(), &tz, &stop);
            let _ = tx.send(Msg::Page { gen, older, result });
            c.request_repaint();
        });
    }

    fn receive(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Page { gen, older, result } if gen == self.gen => {
                    self.loading = false;
                    match result {
                        Ok(p) => {
                            if !older {
                                self.rows.clear();
                            }
                            for e in p.entries {
                                self.rows.push_back(Row { seq: self.next_seq, e });
                                self.next_seq += 1;
                            }
                            self.more = p.more && self.rows.len() < MAX_ROWS;
                            self.file_offset = p.file_offset;
                            if p.note.is_some() {
                                self.note = p.note;
                            }
                            self.refilter();
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Problems { gen, result } if gen == self.gen => self.got_problems(result),
                Msg::Page { .. } | Msg::Problems { .. } => {}
                Msg::Boots(b) => self.boots = b,
                Msg::Services(s) => self.services = Some(s),
                Msg::Exported(r) => {
                    self.exporting = false;
                    self.status = match r {
                        Ok(Some(p)) => format!("Exported to {}", p.display()),
                        Ok(None) => String::new(),
                        Err(e) => format!("Couldn't export: {e}"),
                    };
                }
            }
        }
    }

    /// The rows the levels and the search box let through.
    fn refilter(&mut self) {
        let (needle, levels) = (self.find.trim().to_lowercase(), self.levels_asked());
        self.shown =
            self.rows.iter().enumerate().filter(|(_, r)| levels[r.e.level.index()] && r.e.contains(&needle)).map(|(i, _)| i).collect();
    }

    /// Live tail: while switched on, on this boot's journal, journalctl --follow runs and what it reads is put on top. Its
    /// reader stops by itself when the window does not draw what came in (hidden); the next frame drawn starts it again after
    /// the newest entry shown, so nothing is missed.
    fn live_step(&mut self, ctx: &egui::Context) {
        let can =
            self.live && self.log.journal() && self.log.has_choices() && self.boot == Boot::Current && self.demo.is_none() && !self.loading;
        if !can {
            self.follow = None;
            return;
        }
        if self.follow.as_ref().is_some_and(Follow::stopped) {
            let rest = self.follow.as_ref().map(Follow::take).unwrap_or_default();
            self.add_live(rest);
            self.follow = None;
        }
        if self.follow.is_none() {
            let after = self.rows.front().map(|r| r.e.cursor.clone()).filter(|c| !c.is_empty());
            let args = self.query().follow_args(after.as_deref());
            match Follow::start(args, self.levels, ctx.clone()) {
                Ok(f) => self.follow = Some(f),
                Err(e) => {
                    self.live = false;
                    self.error = Some(format!("Couldn't start live updates: {e}"));
                }
            }
        }
        let new = self.follow.as_ref().map(Follow::take).unwrap_or_default();
        self.add_live(new);
    }

    fn add_live(&mut self, new: Vec<Entry>) {
        if new.is_empty() {
            return;
        }
        for e in new {
            self.rows.push_front(Row { seq: self.next_seq, e });
            self.next_seq += 1;
        }
        while self.rows.len() > MAX_ROWS {
            self.rows.pop_back();
        }
        self.refilter();
    }

    fn open_log(&mut self, log: Log, ctx: &egui::Context) {
        if self.log != log {
            if log.has_choices() {
                self.problems.close();
            }
            self.log = log;
            self.reload(ctx);
        }
    }

    fn selected_entry(&self) -> Option<&Entry> {
        let s = self.selected?;
        self.rows.iter().find(|r| r.seq == s).map(|r| &r.e)
    }

    fn export(&mut self, format: Format, ctx: &egui::Context) {
        let entries: Vec<Entry> = self.shown.iter().filter_map(|&i| self.rows.get(i)).map(|r| r.e.clone()).collect();
        if entries.is_empty() {
            self.status = "Nothing to export. No entries are shown.".into();
            return;
        }
        self.exporting = true;
        let (tx, c, tz, title) = (self.tx.clone(), ctx.clone(), self.tz.clone(), self.log.title());
        std::thread::spawn(move || {
            let today = jiff::Zoned::now().strftime("%Y-%m-%d").to_string();
            let result = export::ask_where(&export::suggested_name(&title, format, &today), format).and_then(|path| {
                let Some(path) = path else { return Ok(None) };
                let refs: Vec<&Entry> = entries.iter().collect();
                std::fs::write(&path, export::render(&refs, format, &title, &tz)).map_err(|e| format!("{}: {e}", path.display()))?;
                Ok(Some(path))
            });
            let _ = tx.send(Msg::Exported(result));
            c.request_repaint();
        });
    }

    fn keys(&mut self, ctx: &egui::Context) {
        let (f5, find, up, down) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::F5),
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
            )
        });
        if f5 {
            self.reload(ctx);
        }
        if find {
            self.focus_find = true;
        }
        if self.log == Log::Problems {
            self.problem_keys(ctx, up, down);
        } else if matches!(self.log, Log::Problem { .. }) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.back_to_problems();
        }
        // (a list that has the keyboard has its own keys: yggdrasil-ui's table.rs)
        if (up || down) && !ctx.egui_wants_keyboard_input() && !self.shown.is_empty() {
            let at = self.selected.and_then(|s| self.shown.iter().position(|&i| self.rows[i].seq == s));
            let next = match (at, down) {
                (None, _) => 0,
                (Some(a), true) => (a + 1).min(self.shown.len() - 1),
                (Some(a), false) => a.saturating_sub(1),
            };
            let seq = self.rows[self.shown[next]].seq;
            self.selected = Some(seq);
            table::take(ctx, ENTRIES, seq);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        chrome::resize_edges(&ctx);
        let accent = theme::system_accent();
        let dark = theme::system_dark();
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        self.receive();
        self.live_step(&ctx);
        self.keys(&ctx);

        egui::Panel::top("strip").frame(egui::Frame::new().fill(pal.strip).inner_margin(Margin::symmetric(12, 4))).show(ui, |ui| {
            self.strip(ui, &pal);
        });

        egui::Panel::left("logs")
            .default_size(236.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(Margin::symmetric(10, 10)))
            .show(ui, |ui| self.sidebar(ui, &pal, &ctx));

        let selected = self.selected_entry().cloned();
        if let Some(e) = &selected {
            egui::Panel::bottom("details")
                .resizable(true)
                .default_size(250.0)
                .min_size(120.0)
                .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(Margin::symmetric(16, 10)))
                .show(ui, |ui| self.details(ui, &pal, e));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin { left: 18, right: 14, top: 10, bottom: 8 }))
            .show(ui, |ui| {
                if self.log == Log::Problems {
                    self.problems_page(ui, &pal, &ctx);
                    return;
                }
                self.header(ui, &pal, &ctx);
                self.table(ui, &pal, &ctx);
            });
        chrome::outline(&ctx, &pal);
        focus::ring(&ctx, &pal);
    }
}

impl App {
    /// The top strip: which log it is and what it holds, beside the window buttons.
    fn strip(&self, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            chrome::strip_start(ui, pal);
            // which log it is, and what it holds; one problem's own name stands over its entries
            let log = if matches!(self.log, Log::Problem { .. }) { &Log::Problems } else { &self.log };
            // (cut off where it is long, with room left to move the window by)
            let room = ui.available_width() - chrome::end_width(ui) - 60.0;
            chrome::drag_by(
                ui,
                egui::Rect::from_min_size(egui::pos2(ui.cursor().left(), ui.max_rect().top()), vec2(room.max(0.0), 30.0)),
                "log",
            );
            ui.scope(|ui| {
                ui.set_max_width(room);
                ui.add(egui::Label::new(RichText::new(log.title()).size(17.0).strong()).selectable(false).truncate());
                ui.add_space(6.0);
                if ui.available_width() > 60.0 {
                    ui.add(egui::Label::new(RichText::new(log.about()).size(12.5).color(pal.dim)).selectable(false).truncate());
                }
            });
            chrome::strip_end(ui, pal);
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        egui::ScrollArea::vertical().id_salt("logs-list").auto_shrink([false, false]).show(ui, |ui| {
            let on = matches!(self.log, Log::Problems | Log::Problem { .. });
            if side_row(ui, pal, "Problems", on).on_hover_text(Log::Problems.about()).clicked() {
                if matches!(self.log, Log::Problem { .. }) {
                    self.back_to_problems();
                } else {
                    self.open_log(Log::Problems, ctx);
                }
            }
            ui.add_space(8.0);
            heading(ui, pal, "Logs");
            for log in logs::MAIN {
                let about = log.about();
                if side_row(ui, pal, &log.title(), self.log == log).on_hover_text(about).clicked() {
                    self.open_log(log, ctx);
                }
            }
            ui.add_space(8.0);
            heading(ui, pal, "Desktop");
            for (title, idents) in logs::PROGRAMS {
                let log = Log::Program { title, idents };
                if side_row(ui, pal, title, self.log == log).on_hover_text(idents.join(", ")).clicked() {
                    self.open_log(log, ctx);
                }
            }
            ui.add_space(8.0);
            let services = side_row(ui, pal, "Services", false).on_hover_text("A log for each systemd service");
            ctx.accesskit_node_builder(services.id, |node| node.set_expanded(self.services_open));
            chevron(ui.painter(), egui::pos2(services.rect.right() - 16.0, services.rect.center().y), self.services_open, pal.dim);
            if services.clicked() {
                self.services_open = !self.services_open;
                if self.services_open && self.services.is_none() {
                    let (tx, c, demo) = (self.tx.clone(), ctx.clone(), self.demo.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(Msg::Services(reader::services(demo.as_deref())));
                        c.request_repaint();
                    });
                }
            }
            if self.services_open {
                match &self.services {
                    None => {
                        ui.spinner();
                    }
                    Some(list) => {
                        ui.add(egui::TextEdit::singleline(&mut self.unit_find).hint_text("Find a service").desired_width(f32::INFINITY))
                            .accessible_name("Find a service");
                        let needle = self.unit_find.to_lowercase();
                        let mut open = None;
                        for (name, user) in list.iter().filter(|(n, _)| n.to_lowercase().contains(&needle)).take(400) {
                            let log = Log::Unit { name: name.clone(), user: *user };
                            let label = if *user {
                                format!("{} (yours)", name.trim_end_matches(".service"))
                            } else {
                                name.trim_end_matches(".service").to_string()
                            };
                            if side_row(ui, pal, &label, self.log == log).on_hover_text(name.as_str()).clicked() {
                                open = Some(log);
                            }
                        }
                        if let Some(l) = open {
                            self.open_log(l, ctx);
                        }
                    }
                }
            }
        });
    }

    fn header(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let choices = self.log.has_choices();
        if !choices {
            self.problem_head(ui, pal);
            ui.add_space(4.0);
        }
        let mut changed = false;
        let mut reload = false;
        ui.horizontal_wrapped(|ui| {
            for l in Level::ALL.into_iter().filter(|_| choices) {
                let on = self.levels[l.index()];
                if level_chip(ui, pal, l, on).on_hover_text(format!("Show {} entries", l.name().to_lowercase())).clicked() {
                    self.levels[l.index()] = !on;
                    reload = true;
                }
            }
            if choices {
                ui.add_space(8.0);
            }
            if choices && self.log.journal() {
                let label = reader::boot_label(&self.boot, &self.boots, &self.tz);
                egui::ComboBox::from_id_salt("boot")
                    .selected_text(label)
                    .width(190.0)
                    .show_ui(ui, |ui| {
                        let mut choices = vec![Boot::Current];
                        choices.extend(self.boots.iter().filter(|b| b.index < 0).map(|b| Boot::Id(b.id.clone())));
                        choices.push(Boot::All);
                        for c in choices {
                            let text = reader::boot_label(&c, &self.boots, &self.tz);
                            if ui.selectable_label(self.boot == c, text).clicked() && self.boot != c {
                                self.boot = c;
                                reload = true;
                            }
                        }
                    })
                    .response
                    .accessible_name("Boot");
            }
            if choices {
                egui::ComboBox::from_id_salt("since")
                    .selected_text(self.since.name())
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for s in Since::ALL {
                            if ui.selectable_label(self.since == s, s.name()).clicked() && self.since != s {
                                self.since = s;
                                reload = true;
                            }
                        }
                    })
                    .response
                    .accessible_name("Time range");
            }
            let find = ui.add(
                egui::TextEdit::singleline(&mut self.find)
                    .hint_text("Find (press Enter to search the whole log)")
                    .desired_width(300.0)
                    .margin(vec2(8.0, 4.0)),
            );
            let find = find.accessible_name("Find");
            if self.focus_find {
                find.request_focus();
                self.focus_find = false;
            }
            if find.changed() {
                changed = true;
            }
            if find.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.find.trim() != self.grep.trim() {
                self.grep = self.find.trim().to_string();
                reload = true;
            }
        });
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let live_ok = self.log.journal() && self.boot == Boot::Current && self.demo.is_none();
            if choices {
                ui.add_enabled_ui(live_ok, |ui| {
                    widgets::switch(ui, pal, &mut self.live)
                        .on_hover_text("Show new entries at the top as they come in")
                        .accessible_name("Live");
                    ui.label("Live");
                });
                if !live_ok {
                    self.live = false;
                }
            }
            if ui.button("Refresh").on_hover_text("Reload the log (F5)").clicked() {
                reload = true;
            }
            ui.add_enabled_ui(!self.exporting, |ui| {
                ui.menu_button("Export", |ui| {
                    for f in Format::ALL {
                        if ui.button(f.name()).clicked() {
                            self.export(f, ctx);
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("Save the entries shown here to a file");
            });
            let count = if self.shown.len() == self.rows.len() {
                entries(self.rows.len())
            } else {
                format!("{} of {}", self.shown.len(), entries(self.rows.len()))
            };
            ui.label(RichText::new(count).size(12.5).color(pal.dim));
            if self.loading {
                ui.spinner();
            }
            if !self.status.is_empty() {
                ui.label(RichText::new(&self.status).size(12.5).color(pal.dim));
            }
        });
        if let Some(n) = &self.note {
            ui.label(RichText::new(n).size(12.5).color(pal.amber));
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).size(12.5).color(pal.red));
        }
        if reload {
            if self.grep.trim() != self.find.trim() && self.find.trim().is_empty() {
                self.grep.clear();
            }
            self.reload(ctx);
        } else if changed {
            if self.find.trim().is_empty() && !self.grep.is_empty() {
                self.grep.clear();
                self.reload(ctx);
            } else {
                self.refilter();
            }
        }
        ui.add_space(6.0);
    }

    fn table(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let width = ui.available_width();
        let cols = [110.0, 160.0, 180.0];
        // the header
        let (rect, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
        let p = ui.painter();
        p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, pal.border));
        let mut x = rect.left() + 8.0;
        for (i, name) in ["Level", "Date and time", "Source", "Message"].iter().enumerate() {
            p.text(egui::pos2(x, rect.center().y), Align2::LEFT_CENTER, *name, FontId::proportional(12.5), pal.dim);
            x += cols.get(i).copied().unwrap_or(0.0);
        }
        if self.shown.is_empty() {
            ui.add_space(24.0);
            let what = if self.loading {
                "Loading..."
            } else if self.rows.is_empty() {
                "No entries."
            } else {
                "No entries match your filters."
            };
            ui.vertical_centered(|ui| ui.label(RichText::new(what).color(pal.dim)));
            return;
        }
        let (rows, shown, selected, loading, tz) = (&self.rows, &self.shown, self.selected, self.loading, &self.tz);
        let total = shown.len() + usize::from(self.more);
        let at = selected.and_then(|s| shown.iter().position(|&i| rows[i].seq == s));
        let (mut clicked, mut older) = (None, false);
        let seq = |n: usize| shown.get(n).map(|&i| rows[i].seq);
        let to = table::lines(ui, ENTRIES, ROW_H, total, at, seq, |ui, n, rect, resp| {
            let Some(&i) = shown.get(n) else {
                let button = egui::Button::new("Load older entries");
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                older = ui.add_enabled(!loading, button).clicked();
                return;
            };
            let r = &rows[i];
            let sel = selected == Some(r.seq);
            let p = ui.painter();
            if sel {
                p.rect_filled(rect, CornerRadius::same(4), pal.select);
            } else if resp.hovered() {
                p.rect_filled(rect, CornerRadius::same(4), pal.hover);
            } else if n % 2 == 1 {
                p.rect_filled(rect, CornerRadius::ZERO, pal.row_alt);
            }
            let y = rect.center().y;
            let colour = if sel { level_on_select(pal, r.e.level) } else { level_colour(pal, r.e.level) };
            level_icon(p, egui::pos2(rect.left() + 16.0, y), r.e.level, colour);
            let text = if r.e.level == Level::Verbose { pal.dim } else { pal.text };
            let font = FontId::proportional(13.0);
            let mut x = rect.left() + 28.0;
            p.text(egui::pos2(x, y), Align2::LEFT_CENTER, r.e.level.name(), font.clone(), colour);
            x = rect.left() + 8.0 + cols[0];
            p.text(egui::pos2(x, y), Align2::LEFT_CENTER, entry::time_text(r.e.time_us, tz), font.clone(), text);
            x += cols[1];
            in_room(p, egui::pos2(x, y), cols[2] - 10.0, &r.e.source, font.clone(), text);
            x += cols[2];
            in_room(p, egui::pos2(x, y), rect.right() - 6.0 - x, r.e.first_line(), font, text);
            let name = format!("{}, {}: {}", r.e.level.name(), r.e.source, r.e.first_line());
            table::said(resp, &name, sel, None, || entry::time_text(r.e.time_us, tz));
            if resp.clicked() {
                clicked = Some(r.seq);
            }
        });
        if let Some(s) = clicked {
            self.selected = if self.selected == Some(s) { None } else { Some(s) };
        } else if let Some(n) = to {
            self.selected = seq(n);
        }
        if older {
            self.load_older(ctx);
        }
    }

    fn details(&mut self, ui: &mut egui::Ui, pal: &Palette, e: &Entry) {
        ui.horizontal(|ui| {
            let colour = level_colour(pal, e.level);
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            level_icon(ui.painter(), r.center(), e.level, colour);
            ui.label(RichText::new(format!("{}  ·  {}", e.level.name(), e.source)).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    self.selected = None;
                }
                if ui.button("Copy").on_hover_text("Copy the entry with all its fields").clicked() {
                    ui.ctx().copy_text(details_text(e, &self.tz));
                    self.status = "Copied the entry.".into();
                }
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("details").auto_shrink([false, false]).show(ui, |ui| {
            let mut message = e.message.as_str();
            ui.add(egui::TextEdit::multiline(&mut message).desired_width(f32::INFINITY).desired_rows(2).font(egui::TextStyle::Monospace))
                .accessible_name("Message");
            ui.add_space(6.0);
            egui::Grid::new("general").num_columns(2).spacing(vec2(18.0, 4.0)).show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    if !v.is_empty() {
                        ui.label(RichText::new(k).color(pal.dim));
                        ui.label(v);
                        ui.end_row();
                    }
                };
                row("Date and time", entry::time_full(e.time_us, &self.tz));
                row("Level", format!("{} (priority {})", e.level.name(), e.field("PRIORITY").unwrap_or("none")));
                row("Source", e.source.clone());
                row("Unit", e.unit().unwrap_or("").to_string());
                row("Process", e.field("_PID").map(|p| format!("{p} ({})", e.field("_COMM").unwrap_or("?"))).unwrap_or_default());
                row("User ID", e.field("_UID").unwrap_or("").to_string());
                row("Event ID", e.field("MESSAGE_ID").unwrap_or("").to_string());
                row("Transport", e.field("_TRANSPORT").unwrap_or("").to_string());
                row("Boot", e.field("_BOOT_ID").unwrap_or("").to_string());
                row("Log file", e.field("FILE").unwrap_or("").to_string());
            });
            ui.add_space(6.0);
            egui::CollapsingHeader::new(format!("All fields ({})", e.fields.len())).id_salt("fields").show(ui, |ui| {
                egui::Grid::new("fields").num_columns(2).spacing(vec2(18.0, 3.0)).striped(true).show(ui, |ui| {
                    for (k, v) in &e.fields {
                        ui.label(RichText::new(k).monospace().color(pal.dim));
                        ui.label(RichText::new(v).monospace());
                        ui.end_row();
                    }
                });
            });
        });
    }
}

/// An entry as text with every field (Copy).
fn details_text(e: &Entry, tz: &TimeZone) -> String {
    let mut s = format!("{}  {}  {}\n{}\n\n", entry::time_full(e.time_us, tz), e.level.name(), e.source, e.message);
    for (k, v) in &e.fields {
        s.push_str(&format!("{k}={v}\n"));
    }
    s
}

fn heading(ui: &mut egui::Ui, pal: &Palette, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(pal.dim));
    ui.add_space(2.0);
}

/// A row of the sidebar: a filled pill in the accent colour when it is the open log, as Settings' sidebar.
fn side_row(ui: &mut egui::Ui, pal: &Palette, text: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(9), pal.accent);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(9), pal.hover);
    }
    let ink = if selected { pal.on_accent() } else { pal.text };
    let clip = rect.shrink2(vec2(6.0, 0.0));
    ui.painter().with_clip_rect(clip).text(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.5),
        ink,
    );
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, text));
    resp
}

/// Words in one line from `at` on, which is its middle: where there is no room for all of them they end in "…".
fn in_room(p: &egui::Painter, at: egui::Pos2, room: f32, words: &str, font: FontId, colour: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(words.into(), font, colour);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(0.0));
    let line = p.layout_job(job);
    p.galley(at - vec2(0.0, line.size().y / 2.0), line, colour);
}

/// "1 entry", "3 entries".
fn entries(n: usize) -> String {
    format!("{n} {}", if n == 1 { "entry" } else { "entries" })
}

/// A level's toggle: its icon and name, outlined when off.
fn level_chip(ui: &mut egui::Ui, pal: &Palette, l: Level, on: bool) -> egui::Response {
    let font = FontId::proportional(12.5);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(l.name().to_string(), font.clone(), pal.text).size().x) + 34.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    let p = ui.painter();
    let colour = level_colour(pal, l);
    if on {
        p.rect_filled(rect, CornerRadius::same(13), pal.field);
        p.rect_stroke(rect, CornerRadius::same(13), Stroke::new(1.0, colour), egui::StrokeKind::Inside);
    } else {
        p.rect_stroke(rect, CornerRadius::same(13), Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    }
    let ink = if on { pal.text } else { pal.dim };
    level_icon(p, egui::pos2(rect.left() + 14.0, rect.center().y), l, if on { colour } else { pal.dim });
    p.text(egui::pos2(rect.left() + 26.0, rect.center().y), Align2::LEFT_CENTER, l.name(), font, ink);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, l.name()));
    resp
}

/// A small chevron: pointing down when open, right when closed.
fn chevron(p: &egui::Painter, c: egui::Pos2, open: bool, colour: Color32) {
    let s = Stroke::new(1.5, colour);
    let pts = if open {
        vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 2.0), egui::pos2(c.x + 4.0, c.y - 2.0)]
    } else {
        vec![egui::pos2(c.x - 2.0, c.y - 4.0), egui::pos2(c.x + 2.0, c.y), egui::pos2(c.x - 2.0, c.y + 4.0)]
    };
    p.add(egui::Shape::line(pts, s));
}

fn level_colour(pal: &Palette, l: Level) -> Color32 {
    match l {
        Level::Critical | Level::Error => pal.red,
        Level::Warning => pal.amber,
        Level::Information => pal.accent,
        Level::Verbose => pal.dim,
    }
}

/// The level's colour on the selected row, where amber may not read (YGG-503).
fn level_on_select(pal: &Palette, l: Level) -> Color32 {
    match l {
        Level::Warning => pal.amber_on_select(),
        l => level_colour(pal, l),
    }
}

/// A level's mark, told apart by its shape as well as its colour: a filled disc with "!" (Critical), a ring with "!" (Error),
/// a triangle with "!" (Warning), a ring with "i" (Information), a small dot (Verbose).
fn level_icon(p: &egui::Painter, c: egui::Pos2, l: Level, colour: Color32) {
    let r = 7.0;
    let s = Stroke::new(1.5, colour);
    let font = FontId::proportional(10.0);
    match l {
        Level::Critical => {
            p.circle_filled(c, r, colour);
            p.text(c, Align2::CENTER_CENTER, "!", font, Color32::WHITE);
        }
        Level::Error => {
            p.circle_stroke(c, r - 0.5, s);
            p.text(c, Align2::CENTER_CENTER, "!", font, colour);
        }
        Level::Warning => {
            let pts = vec![egui::pos2(c.x, c.y - r), egui::pos2(c.x + r, c.y + r - 1.0), egui::pos2(c.x - r, c.y + r - 1.0)];
            p.add(egui::Shape::closed_line(pts, s));
            p.text(egui::pos2(c.x, c.y + 1.5), Align2::CENTER_CENTER, "!", FontId::proportional(9.0), colour);
        }
        Level::Information => {
            p.circle_stroke(c, r - 0.5, s);
            p.text(c, Align2::CENTER_CENTER, "i", font, colour);
        }
        Level::Verbose => {
            p.circle_filled(c, 2.5, colour);
        }
    }
}

/// The log an argument names.
fn log_from(arg: &str) -> Option<Log> {
    logs::MAIN.into_iter().chain([Log::Problems]).find(|l| l.title().eq_ignore_ascii_case(arg))
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let demo = args.iter().any(|a| a == "--demo");
    let log = args.iter().filter(|a| !a.starts_with("--")).find_map(|a| log_from(a)).unwrap_or(Log::System);
    let demo_data = if demo { demo_data() } else { None };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 480.0])
            .with_title("Event Viewer")
            .with_app_id("yggdrasil-events")
            // draws its own title bar like the other apps (yggdrasil-ui chrome)
            .with_decorations(false),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        "Event Viewer",
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx, log, demo_data)))
        }),
    )
}

/// The made-up entries for `--demo`: a debug build's only.
#[cfg(debug_assertions)]
fn demo_data() -> Option<Demo> {
    Some(Demo::load())
}

#[cfg(not(debug_assertions))]
fn demo_data() -> Option<Demo> {
    eprintln!("yggdrasil-events: --demo is for test builds only; reading this computer's logs");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_is_opened_by_its_name() {
        assert_eq!(log_from("security"), Some(Log::Security));
        assert_eq!(log_from("Setup"), Some(Log::Setup));
        assert_eq!(log_from("problems"), Some(Log::Problems));
        assert_eq!(log_from("nothing"), None);
    }

    #[test]
    fn a_warning_reads_on_the_selected_row() {
        for dark in [true, false] {
            let pal = theme::palette_with(dark, None, false);
            let r = theme::contrast(level_on_select(&pal, Level::Warning), pal.select);
            assert!(r >= 4.5, "dark {dark}: {r:.2}:1");
        }
    }

    #[test]
    fn copy_gives_the_message_and_every_field() {
        let e = entry::parse_journal_line(
            r#"{"__REALTIME_TIMESTAMP":"1796000000000000","PRIORITY":"4","SYSLOG_IDENTIFIER":"exampled","MESSAGE":"low on space"}"#,
        )
        .unwrap();
        let t = details_text(&e, &TimeZone::UTC);
        assert!(t.starts_with("2026-11-30T00:53:20.000000+00:00  Warning  exampled\nlow on space\n\n"), "{t}");
        assert!(t.contains("SYSLOG_IDENTIFIER=exampled\n"));
    }
}
