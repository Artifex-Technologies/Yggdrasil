//! Agora: apps in one place, laid out like an app store (Discover, Create, Work, Play, Develop, Categories,
//! Updates). Sources: the operating system's own reviewed catalog (its `packages` integration), plus repositories you add (marked as
//! not reviewed).

mod after;
mod again;
mod brand;
mod carry;
mod carry_page;
mod catalog;
mod details;
mod history;
mod holes;
mod install;
mod names;
#[cfg(test)]
mod reader_tests;
mod recent;
#[cfg(test)]
mod test_home;
mod vendor;

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use catalog::{Catalog, Entry, Installed, Offer, Repo, Source};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, Rect, RichText, Sense, Stroke, UiBuilder,
};
use theme::Palette;
use yggdrasil_ui::{chrome, sysicon, theme};

const TABS: [&str; 4] = ["Create", "Work", "Play", "Develop"];

#[derive(Clone, Debug, PartialEq)]
enum Page {
    Discover,
    Tab(&'static str),
    Categories,
    /// A category's sub-category: (category, sub-category)
    Sub(String, String),
    Updates,
    /// Installs and removals in progress, and finished ones.
    Activity,
    /// Apps installed through the Marketplace.
    History,
    /// The installed apps as a file, and such a file from another computer (carry.rs).
    Carry,
    Detail(usize),
    /// Every app of one publisher (a click on the name on an app's page).
    Publisher(String),
    Sources,
    Search,
}

enum Msg {
    Installed(Installed),
    /// The repository of each package that an app here is made of.
    Repositories(HashMap<String, String>),
    /// A repository's download finished: its index and the result.
    Fetched(usize, Result<String, String>),
    /// An install or remove finished (its entry id).
    Finished(String),
    /// The helper does something more that nobody shows, after what was found.
    Another(again::Place),
    /// More about an app arrived (None: nothing found), or a picture did.
    Details(String, Option<details::Details>),
    Image(String, Option<std::path::PathBuf>),
    /// The result of looking for updates.
    Updates(catalog::Found),
    /// Which of them close a security hole; it comes after them, as it may have to be fetched.
    Holes(holes::Holes),
    /// About a list of apps: saved, opened, or how much there is to download.
    Carry(carry_page::News),
}

struct App {
    pal: Palette,
    page: Page,
    history: Vec<Page>,
    search: String,
    /// recent searches, and whether the pointer was over their list (so a click on one lands before the field's focus goes)
    recent: recent::Recent,
    recent_hover: bool,
    /// package operations waiting their turn
    queue: install::Queue,
    catalogs: Vec<Catalog>,
    repos: Vec<Repo>,
    /// Errors per repository, by index into `repos`.
    repo_status: Vec<String>,
    apps: Vec<Entry>,
    /// Look-alike names (names.rs), by index into `apps`; all None while the privacy pack's warnings are off.
    name_flags: Vec<Option<names::Flag>>,
    installed: Installed,
    /// the repository each package of the catalogs comes from
    repositories: HashMap<String, String>,
    busy: HashSet<String>,
    /// Installs, removals and updates run inside the Marketplace (newest last), and which of them show their log.
    jobs: Vec<install::Shared>,
    installs: Vec<history::Item>,
    update_list: Vec<catalog::Update>,
    /// Those that close a security hole, with what the operating system says of each hole (YGG-745).
    holes: holes::Holes,
    /// Whether the last check's list is the update servers' own, and why not; None before the first check (updates paused).
    updates_asked: Option<yggdrasil_updates::Asked>,
    /// Why the AUR could not be asked about the apps that came from it (YGG-542).
    aur_silent: Option<String>,
    /// AUR updates a full update holds back (YGG-224), and the packages I answered "keep holding it back" for.
    held_list: Vec<catalog::Update>,
    kept_back: Vec<String>,
    /// What is part of the operating system and this computer does not have: a full update installs it too (YGG-353).
    joined: Vec<catalog::Joined>,
    /// What the last update left to do: a repair, a restart (YGG-540).
    after: after::After,
    checking: bool,
    last_check: Option<Instant>,
    /// The operating system's catalog as it was when the list of apps was last built (`catalog::os_catalog_mark`).
    catalog_mark: u64,
    show_log: HashSet<String>,
    /// What each entry's last job ran (its name, what it did, its commands, what a cancel removes), for Retry;
    /// the entries whose stalled job is being cancelled to run again (YGG-194); a kept output being read (its first line and
    /// its text).
    last_cmd: HashMap<String, LastCmd>,
    retry: HashSet<String>,
    reading: Option<(String, String)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    // the "add a repository" form
    add_name: String,
    add_url: String,
    add_kind: usize,
    add_confirm: bool,
    pending_add: Option<Repo>,
    /// The app whose REMOVE waits for a yes, because add-ons of it are installed and go with it: its index and id.
    confirm_remove: Option<(usize, String)>,
    /// Apps with a caution whose install waits for a yes, by id: asked about one after the other (`caution_dialog`).
    cautions: Vec<String>,
    status: String,
    // more about the app being looked at
    details: HashMap<String, Option<details::Details>>,
    details_loading: HashSet<String>,
    images: HashMap<String, Option<std::path::PathBuf>>,
    img_loading: HashSet<String>,
    online: Option<bool>,
    carry: carry_page::Carry,
}

fn hue_of(id: &str) -> f32 {
    let mut h: u32 = 2166136261;
    for b in id.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    (h % 360) as f32 / 360.0
}

fn tint(id: &str, s: f32, v: f32) -> Color32 {
    let c = egui::ecolor::Hsva::new(hue_of(id), s, v, 1.0);
    let [r, g, b] = c.to_srgb();
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
thread_local! {
    /// What a test's `run_in_terminal` was given.
    static TERMINAL: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
}

/// The tests open no terminal.
#[cfg(test)]
fn run_in_terminal(script: String, _id: String, _tx: Sender<Msg>, _ctx: egui::Context) {
    TERMINAL.with_borrow_mut(|t| t.push(script));
}

/// Run `script` in a terminal (password prompts and output are visible there) and tell the app when it ends.
#[cfg(not(test))]
fn run_in_terminal(script: String, id: String, tx: Sender<Msg>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let full = format!("{script}; echo; echo 'Finished. Press Enter to close this window.'; read _");
        let _ = std::process::Command::new("ghostty").args(["-e", "sh", "-c", &full]).status();
        let _ = tx.send(Msg::Finished(id));
        ctx.request_repaint();
    });
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        let dark = theme::system_dark();
        let accent = theme::system_accent();
        theme::apply(ctx, dark, accent);
        let mut app = App {
            recent: recent::Recent::load(recent::Recent::path()),
            repos: catalog::load_repos(),
            installs: history::load(),
            online: details::online_allowed(),
            ..App::bare(theme::palette_for(dark, accent))
        };
        app.rebuild(ctx, false);
        app.refresh_installed(ctx);
        app.find_again(ctx, &again::Place::here());
        // AGORA_PAGE=tab:Create | categories | updates | sources | carry:/a/list.json | detail:krita | search:word (for screenshots and tests)
        if let Ok(p) = std::env::var("AGORA_PAGE") {
            let (kind, arg) = p.split_once(':').unwrap_or((p.as_str(), ""));
            app.page = match kind {
                "tab" => TABS.iter().find(|t| **t == arg).map(|t| Page::Tab(t)).unwrap_or(Page::Discover),
                "categories" => Page::Categories,
                "updates" => Page::Updates,
                "sources" => Page::Sources,
                "carry" => {
                    if !arg.is_empty() {
                        app.open_list(ctx, Some(arg.into()));
                    }
                    Page::Carry
                }
                "detail" => app.apps.iter().position(|a| a.id == arg).map(Page::Detail).unwrap_or(Page::Discover),
                "search" => {
                    app.search = arg.to_string();
                    Page::Search
                }
                _ => Page::Discover,
            };
        }
        app
    }

    /// The app before anything is read or asked for (the tests start from here).
    fn bare(pal: Palette) -> App {
        let (tx, rx) = channel();
        App {
            pal,
            page: Page::Discover,
            history: vec![],
            search: String::new(),
            recent: Default::default(),
            recent_hover: false,
            queue: Default::default(),
            catalogs: vec![],
            repos: vec![],
            repo_status: vec![],
            apps: vec![],
            name_flags: vec![],
            installed: Installed::default(),
            repositories: HashMap::new(),
            busy: HashSet::new(),
            jobs: vec![],
            installs: vec![],
            update_list: vec![],
            holes: Default::default(),
            updates_asked: None,
            aur_silent: None,
            held_list: vec![],
            kept_back: vec![],
            joined: vec![],
            checking: false,
            last_check: None,
            after: Default::default(),
            catalog_mark: 0,
            show_log: HashSet::new(),
            last_cmd: HashMap::new(),
            retry: HashSet::new(),
            reading: None,
            tx,
            rx,
            add_name: String::new(),
            add_url: String::new(),
            add_kind: 0,
            add_confirm: false,
            pending_add: None,
            confirm_remove: None,
            cautions: vec![],
            status: String::new(),
            details: HashMap::new(),
            details_loading: HashSet::new(),
            images: HashMap::new(),
            img_loading: HashSet::new(),
            online: None,
            carry: Default::default(),
        }
    }

    /// Put the built-in catalog and every enabled repository (from its last download; `download` fetches them again) together.
    fn rebuild(&mut self, ctx: &egui::Context, download: bool) {
        self.catalog_mark = catalog::os_catalog_mark();
        let edition = catalog::edition();
        // the operating system's catalog is always first (empty when it has none)
        let os = catalog::os_catalog().and_then(|t| catalog::parse_catalog(&t, catalog::os_name(), true).ok()).unwrap_or_default();
        let mut cats = vec![catalog::for_edition(os, &edition)];
        self.repo_status = vec![String::new(); self.repos.len()];
        let repos = self.repos.clone();
        for (i, r) in repos.iter().enumerate() {
            if !r.enabled {
                continue;
            }
            match catalog::cached(&r.url) {
                Some(t) => match catalog::load_repo(r, &t) {
                    Ok(c) => cats.push(c),
                    Err(e) => self.repo_status[i] = e,
                },
                None => self.repo_status[i] = "not downloaded yet".into(),
            }
            if download || catalog::cached(&r.url).is_none() {
                self.fetch_repo(i, ctx);
            }
        }
        self.apps = cats.iter().flat_map(|c| c.apps.clone()).collect();
        self.name_flags = if yggdrasil_ui::privacy_prefs::get(yggdrasil_ui::privacy_prefs::LOOKALIKE_WARNINGS) {
            names::flags(&self.apps, catalog::os_name())
        } else {
            vec![None; self.apps.len()]
        };
        self.catalogs = cats;
        self.judge_list();
    }

    fn fetch_repo(&mut self, i: usize, ctx: &egui::Context) {
        let (url, tx, ctx) = (self.repos[i].url.clone(), self.tx.clone(), ctx.clone());
        self.repo_status[i] = "downloading...".into();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Fetched(i, catalog::fetch(&url)));
            ctx.request_repaint();
        });
    }

    /// The check Agora makes by itself (at its start, then every half hour while open, never beside a job): none while updates are
    /// paused (Settings > General > Software Update > Pause updates); the next one is due half an hour later.
    fn auto_check(&mut self, ctx: &egui::Context) {
        if yggdrasil_updates::pause::until(yggdrasil_updates::pause::now()).is_some() {
            self.last_check = Some(Instant::now());
            return;
        }
        self.check_updates(ctx);
    }

    /// Look for updates in the background (it needs the network and takes a few seconds).
    fn check_updates(&mut self, ctx: &egui::Context) {
        if self.checking {
            return;
        }
        self.checking = true;
        self.last_check = Some(Instant::now());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let found = catalog::check_updates();
            let updates = found.updates.clone();
            let _ = tx.send(Msg::Updates(found));
            ctx.request_repaint();
            let _ = tx.send(Msg::Holes(catalog::holes(&updates)));
            ctx.request_repaint();
        });
    }

    fn refresh_installed(&self, ctx: &egui::Context) {
        let packages = self.apps.iter().filter_map(|a| if let Source::Pacman(p) = &a.source { Some(p) } else { None });
        let packages = packages.flatten().cloned().collect();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Installed(catalog::read_installed()));
            ctx.request_repaint();
            let _ = tx.send(Msg::Repositories(catalog::repositories(&packages)));
            ctx.request_repaint();
        });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Repositories(from) => self.repositories = from,
                Msg::Installed(i) => {
                    // the list of updates is looked for separately; keep it
                    let u = std::mem::take(&mut self.installed.updates);
                    self.installed = i;
                    self.installed.updates = u;
                    self.judge_list();
                    self.bring_the_rest(ctx);
                }
                Msg::Updates(found) => {
                    self.checking = false;
                    self.installed.updates = catalog::own_updates(&found.updates);
                    self.update_list = found.updates;
                    self.updates_asked = Some(found.asked);
                    self.aur_silent = found.aur_silent;
                    self.held_list = found.held;
                    self.kept_back = catalog::kept_back();
                    self.joined = found.joined;
                }
                Msg::Holes(holes) => self.holes = holes,
                Msg::Fetched(i, res) => {
                    if i < self.repos.len() {
                        match res.and_then(|t| catalog::load_repo(&self.repos[i], &t)) {
                            Ok(_) => {
                                self.rebuild(ctx, false);
                                self.refresh_installed(ctx);
                            }
                            Err(e) => {
                                if i < self.repo_status.len() {
                                    self.repo_status[i] = e;
                                }
                            }
                        }
                    }
                }
                Msg::Another(place) => self.find_again(ctx, &place),
                Msg::Finished(id) => {
                    self.busy.remove(&id);
                    // a stalled job cancelled to run again (YGG-194)
                    if self.retry.remove(&id) {
                        self.run_again(ctx, &id);
                    }
                    // the next waiting package operation's turn
                    if let Some(p) = self.queue.next(&self.jobs) {
                        self.launch(ctx, p);
                    }
                    self.refresh_installed(ctx);
                    self.last_check = None; // look again soon: what was just installed may change the list
                    self.after.look_anew();
                    self.installs = history::load();
                    // an update may have replaced the operating system's catalog: its new apps are shown without a restart
                    if catalog::os_catalog_mark() != self.catalog_mark {
                        self.rebuild(ctx, false);
                    }
                }
                Msg::Carry(news) => self.carry_news(news),
                Msg::Details(id, d) => {
                    self.details_loading.remove(&id);
                    self.details.insert(id, d);
                }
                Msg::Image(url, p) => {
                    self.img_loading.remove(&url);
                    self.images.insert(url, p);
                }
            }
        }
    }

    /// Start looking up more about an app (once), and its pictures when that is allowed.
    fn want_details(&mut self, ctx: &egui::Context, idx: usize) {
        let Some(e) = self.apps.get(idx).cloned() else { return };
        if e.appstream.is_empty() && e.flathub.is_empty() {
            return;
        }
        if !self.details.contains_key(&e.id) && !self.details_loading.contains(&e.id) {
            self.details_loading.insert(e.id.clone());
            let (tx, ctx2, online, e2) = (self.tx.clone(), ctx.clone(), self.online == Some(true), e.clone());
            std::thread::spawn(move || {
                let d = details::load(&e2.id, &e2.appstream, &e2.flathub, online);
                let _ = tx.send(Msg::Details(e2.id.clone(), d));
                ctx2.request_repaint();
            });
        }
        if self.online == Some(true) {
            let urls: Vec<String> = self
                .details
                .get(&e.id)
                .and_then(|d| d.as_ref())
                .map(|d| d.screenshots.iter().take(6).map(|s| s.url.clone()).collect())
                .unwrap_or_default();
            for url in urls {
                if !self.images.contains_key(&url) && !self.img_loading.contains(&url) {
                    self.img_loading.insert(url.clone());
                    let (tx, ctx2) = (self.tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let p = details::fetch_image(&url);
                        let _ = tx.send(Msg::Image(url, p));
                        ctx2.request_repaint();
                    });
                }
            }
        }
    }

    /// The one-time question about fetching screenshots and fuller descriptions (nothing is fetched before it is answered).
    fn consent_banner(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(self.pal.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Show screenshots and fuller descriptions?").strong());
            ui.label(RichText::new("They are fetched from Flathub and the app's own site, which can see your address and which app you looked at. Nothing is sent until you say yes; you can change it later in Sources.").color(self.pal.dim));
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Allow").color(self.pal.on_accent())).fill(self.pal.accent).min_size(vec2(90.0, 28.0))).clicked() {
                    self.set_online(true);
                }
                if ui.add(egui::Button::new("Not now").min_size(vec2(90.0, 28.0))).clicked() {
                    self.online = Some(false);
                    details::set_online_allowed(false);
                }
            });
        });
        ui.add_space(8.0);
    }

    fn set_online(&mut self, on: bool) {
        self.online = Some(on);
        details::set_online_allowed(on);
        // what was looked up without the internet is looked up again with it
        self.details.retain(|_, d| d.is_some());
    }

    fn go(&mut self, p: Page) {
        // an app opened from search results: the search is worth remembering
        if self.page == Page::Search && matches!(p, Page::Detail(_)) {
            self.recent.remember(&self.search);
        }
        if self.page != p {
            let old = std::mem::replace(&mut self.page, p);
            self.history.push(old);
        }
    }

    // ------------------------------------------------------------ pieces

    /// The app's icon in `rect`: the vendor's (installed, Flathub's, or the catalog's `icon_url`), else its brand logo, else the
    /// pack's, else a coloured tile with its first letter.
    fn icon(&self, ui: &egui::Ui, rect: Rect, e: &Entry) {
        let p = ui.painter();
        let names: Vec<&str> = [e.icon.as_str(), e.id.as_str()].into_iter().filter(|n| !n.is_empty()).collect();
        let r = rect.width() * 0.22;
        // the vendor's own icon first; the pack's only when there is none anywhere
        if let Some(path) = vendor::find(&names, &e.flathub, &e.id, &e.icon_url, self.online == Some(true), ui.ctx()) {
            egui::Image::new(format!("file://{}", path.display()))
                .fit_to_exact_size(rect.size())
                .corner_radius(CornerRadius::same(r as u8))
                .paint_at(ui, rect);
        } else if let Some((svg, col, uri)) = brand::find(&[e.logo.as_str(), e.icon.as_str(), e.id.as_str()]) {
            // no icon of its own (a terminal program): its logo, white on the brand's colour
            p.rect_filled(rect, CornerRadius::same(r as u8), col);
            let inner = rect.shrink(rect.width() * 0.2);
            egui::Image::from_bytes(uri, svg.into_bytes()).fit_to_exact_size(inner.size()).paint_at(ui, inner);
        } else if !sysicon::paint_app(p, rect, &names) {
            p.rect_filled(rect, CornerRadius::same(r as u8), tint(&e.id, 0.55, 0.78));
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                e.name.chars().next().unwrap_or('?').to_uppercase().to_string(),
                FontId::proportional(rect.height() * 0.5),
                Color32::WHITE,
            );
        }
    }

    /// The Get / Open / Update pill for an entry. Returns what was asked.
    fn pill(&mut self, ui: &mut egui::Ui, e: &Entry, big: bool) -> Option<&'static str> {
        let job = self.job_snapshot(&e.id).filter(|j| j.status.active());
        let running_label = job.as_ref().map(|j| {
            if j.status == install::Status::Queued {
                "Waiting".to_string()
            } else {
                j.whole().map(|f| format!("{}%", (f * 100.0) as u32)).unwrap_or_else(|| "...".into())
            }
        });
        let (label, kind) = if let Some(l) = running_label {
            (l, "busy")
        } else if self.busy.contains(&e.id) || catalog::parent_of(&self.apps, e).is_some_and(|p| self.leaving(&self.apps[p].id)) {
            // in a terminal; or an add-on whose parent is being removed: nothing is done to it meanwhile (`must_wait`)
            ("...".to_string(), "busy")
        } else {
            match catalog::offer(&self.apps, &self.installed, e) {
                Offer::View => ("VIEW".to_string(), "view"),
                Offer::Update => ("UPDATE".to_string(), "get"),
                Offer::Open => ("OPEN".to_string(), "open"),
                Offer::Get => ("GET".to_string(), "get"),
                // not buttons: an installed add-on with nothing to start says so, and one whose parent is missing offers
                // nothing here (its page names the parent)
                Offer::Installed => ("Installed".to_string(), "word"),
                Offer::NeedsParent => (String::new(), "word"),
            }
        };
        let size = if big { vec2(92.0, 30.0) } else { vec2(70.0, 26.0) };
        if kind == "word" {
            // it takes no click: one on it is a click on the row it is in
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                &label,
                FontId::proportional(if big { 14.0 } else { 12.5 }),
                self.pal.dim,
            );
            return None;
        }
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        resp.widget_info(|| {
            if kind == "busy" {
                // (how far it is, and nothing to press)
                let how = if label == "..." { "at work" } else { &label };
                return egui::WidgetInfo::labeled(egui::Role::Button, false, format!("{}: {how}", e.name));
            }
            button(format!("{} {}", capitalized(&label.to_lowercase()), e.name))
        });
        let fill = match (kind, resp.hovered()) {
            ("get", true) => self.pal.accent.gamma_multiply(0.85),
            ("get", false) => self.pal.accent,
            (_, true) => self.pal.hover,
            _ => self.pal.field,
        };
        ui.painter().rect_filled(rect, CornerRadius::same(255), fill);
        if let Some(j) = &job {
            // the pill fills with the accent as the install goes (a moving bit when no percentage is known)
            let b = self.shown_frac(ui.ctx(), j);
            if b > 0.0 {
                let bar = Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * b.max(0.06), rect.bottom()));
                ui.painter().with_clip_rect(rect).rect_filled(bar, CornerRadius::same(255), self.pal.accent.gamma_multiply(0.45));
            }
        }
        let col = if kind == "get" { self.pal.on_accent() } else { self.pal.accent };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, &label, FontId::proportional(if big { 14.0 } else { 12.5 }), col);
        if resp.clicked() && kind != "busy" {
            return Some(kind);
        }
        None
    }

    /// The newest job for an entry (running, or the last one that finished).
    fn job_snapshot(&self, id: &str) -> Option<install::Job> {
        self.jobs.iter().rev().filter_map(|j| j.lock().ok().map(|g| g.clone())).find(|j| j.id == id)
    }

    fn is_running(&self, id: &str) -> bool {
        self.job_snapshot(id).map(|j| j.status.active()).unwrap_or(false)
    }

    /// Whether an entry is being removed, or may be: a removal that waits or runs here, or a job in a terminal (which
    /// does not say what it is).
    fn leaving(&self, id: &str) -> bool {
        self.busy.contains(id) || self.job_snapshot(id).is_some_and(|j| j.status.active() && j.op == install::Op::Remove)
    }

    /// Whether a job on this entry has to wait for its family (`catalog::must_wait`): an add-on while its parent is being
    /// removed, an app's removal while one of its add-ons is at work, here or in a terminal.
    fn must_wait(&self, idx: usize, removing: bool) -> bool {
        catalog::must_wait(
            &self.apps,
            idx,
            removing,
            |p| self.leaving(&self.apps[p].id),
            |a| self.is_running(&self.apps[a].id) || self.busy.contains(&self.apps[a].id),
        )
    }

    /// Install, reinstall or remove an entry. Reviewed apps run here with progress (the password asked for in the desktop's own box);
    /// anything else opens a terminal, where the prompts can be read first.
    fn run_job(&mut self, ctx: &egui::Context, idx: usize, op: install::Op) {
        let e = self.apps[idx].clone();
        if self.is_running(&e.id) || self.must_wait(idx, op == install::Op::Remove) {
            return;
        }
        // an add-on is never installed without its parent, whatever asked for it
        if op != install::Op::Remove && catalog::offer(&self.apps, &self.installed, &e) == Offer::NeedsParent {
            return;
        }
        if op == install::Op::Remove && self.remove_with_addons(ctx, idx) {
            return;
        }
        // what comes with a caution is installed after a yes, whatever asked for it
        if op == install::Op::Install && !e.caution.is_empty() {
            if !self.cautions.contains(&e.id) {
                self.cautions.push(e.id);
            }
            return;
        }
        self.start_op(ctx, e, op);
    }

    /// Install, reinstall or remove an entry now: nothing is asked any more.
    fn start_op(&mut self, ctx: &egui::Context, e: Entry, op: install::Op) {
        if e.reviewed {
            if let Some(steps) = install::steps(&e, op) {
                // what to remove again if it is cancelled: an AUR build's folders, a Flatpak that was not there before
                let mut undo = install::Undo::default();
                if op == install::Op::Install || op == install::Op::Reinstall {
                    // installed from the AUR on purpose: its updates may come from there (a full update ignores the rest)
                    if let Source::Aur(p) = &e.source {
                        crate::catalog::remember_aur(p);
                    }
                    if let (Source::Aur(p), Some(h)) = (&e.source, std::env::var_os("HOME")) {
                        undo.dirs = p.iter().map(|x| std::path::PathBuf::from(&h).join(".cache/yay").join(x)).collect();
                    }
                    if let Source::Flatpak(a) = &e.source {
                        if op == install::Op::Install && !self.installed.has(&e) {
                            undo.flatpak = Some(a.clone());
                        }
                    }
                }
                self.start_job(ctx, &e.id, &e.name, op, steps, undo, install::Names::default());
                return;
            }
        }
        let script = if op == install::Op::Remove { catalog::remove_script(&e) } else { catalog::install_script(&e) };
        if let Some(mut script) = script {
            if catalog::lists_first(&e.source, op) {
                script = format!("sudo pacman -Syu && {script}");
            }
            self.busy.insert(e.id.clone());
            run_in_terminal(script, e.id.clone(), self.tx.clone(), ctx.clone());
        }
    }

    /// Removes an app that has installed add-ons: the add-ons first, then the app, as one job (`catalog::removal`). Here
    /// with progress when the app and those add-ons are all reviewed, else in a terminal. False when it has none: it is
    /// removed as any app is.
    fn remove_with_addons(&mut self, ctx: &egui::Context, idx: usize) -> bool {
        let addons = catalog::installed_addons(&self.apps, &self.installed, idx);
        if addons.is_empty() {
            return false;
        }
        let e = self.apps[idx].clone();
        let theirs: Vec<&Entry> = addons.iter().map(|&i| &self.apps[i]).collect();
        let order = catalog::removal(&e, &theirs, &self.installed);
        let reviewed = e.reviewed && theirs.iter().all(|a| a.reviewed);
        let title = format!("{} and its add-ons", e.name);
        let job = if reviewed { install::remove_steps(&order) } else { None };
        if let Some((steps, names)) = job {
            self.start_job(ctx, &e.id, &title, install::Op::Remove, steps, install::Undo::default(), names);
        } else if let Some(script) = catalog::remove_script_all(&order) {
            self.busy.insert(e.id.clone());
            run_in_terminal(script, e.id.clone(), self.tx.clone(), ctx.clone());
        }
        true
    }

    /// REMOVE on an app's page: at once, or after a yes when installed add-ons go with it (`remove_dialog` names them).
    fn ask_remove(&mut self, ctx: &egui::Context, idx: usize) {
        if self.must_wait(idx, true) {
            return;
        }
        if catalog::installed_addons(&self.apps, &self.installed, idx).is_empty() {
            self.run_job(ctx, idx, install::Op::Remove);
        } else {
            self.confirm_remove = Some((idx, self.apps[idx].id.clone()));
        }
    }

    /// The entries the lists show (`catalog::shown`): every list of apps is made from this.
    fn listed(&self) -> Vec<usize> {
        catalog::listed(&self.apps, &self.installed)
    }

    fn run_update_all(&mut self, ctx: &egui::Context) {
        if self.is_running("*update*") {
            return;
        }
        let steps = self.update_steps();
        self.start_job(ctx, "*update*", "All updates", install::Op::UpdateAll, steps, install::Undo::default(), install::Names::default());
    }

    /// What the button of Updates runs: the full update; or only its last step, the apps from the AUR, when the last press could
    /// not do that part and nothing else waits since (YGG-542).
    fn update_steps(&self) -> Vec<install::Step> {
        let only_aur = !self.checking && self.joined.is_empty() && self.update_list.iter().all(|u| u.aur);
        let left = self.job_snapshot("*update*").filter(|j| only_aur && j.aur_left);
        if let Some((j, (_, _, steps, _))) = left.zip(self.last_cmd.get("*update*")) {
            return j.again(steps).0;
        }
        let aur = self.update_list.iter().filter(|u| u.aur).map(|u| u.name.clone()).collect();
        install::update_steps(self.joined.iter().map(|p| p.package.clone()).collect(), aur)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_job(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        name: &str,
        op: install::Op,
        steps: Vec<install::Step>,
        undo: install::Undo,
        names: install::Names,
    ) {
        self.last_cmd.insert(id.to_string(), (name.to_string(), op, steps.clone(), undo.clone()));
        // one package operation at a time: a new one waits its turn (the package database has one lock)
        let job = install::queued(id, name, op);
        job.lock().unwrap().names = names;
        let pending = install::Pending { job: job.clone(), steps, undo };
        if self.queue.must_wait(&self.jobs) {
            self.queue.push(pending);
        } else {
            self.launch(ctx, pending);
        }
        self.jobs.push(job);
        // hide the earlier finished jobs of the same entry
        let keep = self.jobs.len() - 1;
        let mut i = 0;
        self.jobs.retain(|j| {
            let k = i;
            i += 1;
            k == keep || j.lock().map(|g| g.id != id || g.status.active()).unwrap_or(true)
        });
    }

    /// Retry: an entry's last job from the step it stopped at. The ones before it ended well (an app's add-ons are gone).
    fn run_again(&mut self, ctx: &egui::Context, id: &str) {
        let Some((name, op, steps, undo)) = self.last_cmd.get(id).cloned() else { return };
        let (steps, names) = match self.job_snapshot(id) {
            Some(j) => j.again(&steps),
            None => (steps, install::Names::default()),
        };
        self.start_job(ctx, id, &name, op, steps, undo, names);
    }

    /// Runs a job whose turn it is: the desktop is told when it ends, and the next waiting one starts then.
    fn launch(&mut self, ctx: &egui::Context, p: install::Pending) {
        let (repaint, done) = self.follows(ctx, &p.job, true);
        install::run(p.job, p.steps, p.undo, repaint, done);
    }

    /// What was at work when an Agora ended is a job of this one (again.rs).
    fn find_again(&mut self, ctx: &egui::Context, place: &again::Place) {
        for f in again::find(place) {
            let j = f.job.lock().unwrap().clone();
            self.last_cmd.insert(j.id, (j.title, j.op, f.steps.clone(), f.undo.clone()));
            self.jobs.push(f.job.clone());
            let (repaint, done) = self.follows(ctx, &f.job, f.ours);
            let (tx, ctx, place, ours) = (self.tx.clone(), ctx.clone(), place.clone(), f.ours);
            let done = move |status| {
                let more = !ours && status == install::Status::Done;
                done(status);
                // a component's packages are one request and its setup is the next, moments later
                let until = Instant::now() + Duration::from_secs(30);
                while more && Instant::now() < until {
                    if again::another(&place) {
                        let _ = tx.send(Msg::Another(place));
                        ctx.request_repaint();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            };
            again::run(f, install::System::here(), repaint, done);
        }
    }

    /// For a job that runs: how the window is drawn again, and what its end does. The desktop is told of it when an Agora began
    /// the job (`ours`); Settings and the device offer tell of theirs themselves.
    fn follows(
        &self,
        ctx: &egui::Context,
        job: &install::Shared,
        ours: bool,
    ) -> (impl Fn() + Send + Sync + 'static, impl FnOnce(install::Status) + Send + 'static) {
        let (tx, ctx_a, ctx_b, job) = (self.tx.clone(), ctx.clone(), ctx.clone(), job.clone());
        let done = move |status| {
            let j = job.lock().unwrap().clone();
            let (name, op) = (&j.title, j.op);
            let text = match &status {
                install::Status::Done if !j.note.is_empty() => format!("{name} {}, but {}", op.done(), j.note),
                install::Status::Done => format!("{name} {}", op.done()),
                install::Status::Failed(why) => format!("{name}: {why}"),
                install::Status::Cancelled => format!("{name}: canceled, {}", j.cancelled()),
                install::Status::Running | install::Status::Queued => String::new(),
            };
            // only a finished install goes in the history: not a cancelled or failed one, and not a removal or an update
            if ours && status == install::Status::Done && matches!(op, install::Op::Install | install::Op::Reinstall) {
                history::record(&j.id, name, op.done(), j.ended);
            }
            if ours {
                notify(&text);
            }
            // and the window, so it looks at what is installed again
            let _ = tx.send(Msg::Finished(j.id));
            ctx_b.request_repaint();
        };
        (move || ctx_a.request_repaint(), done)
    }

    /// What an install is doing: its phase, a bar, and (on request) the output.
    fn progress_card(&mut self, ui: &mut egui::Ui, j: &install::Job) {
        let (fill, tone) = match &j.status {
            install::Status::Queued => (self.pal.field, self.pal.dim),
            install::Status::Running => (self.pal.field, self.pal.accent),
            install::Status::Done => (self.pal.field, self.pal.green),
            install::Status::Failed(_) => (self.pal.red.gamma_multiply(0.15), self.pal.red),
            install::Status::Cancelled => (self.pal.field, self.pal.amber),
        };
        egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // a job that was cut off: what is left of it; a stalled step: run it again (it is cancelled, what it had is
            // removed, and it starts anew)
            let cut = j.cut && !j.status.active();
            let stopped = j.stalled(Instant::now()).is_some() && !j.cancel_requested && !j.full_update();
            let retry = (cut || stopped) && self.last_cmd.contains_key(&j.id);
            let cancel = j.status.active() && !j.cancel_requested && !j.full_update();
            let details = if self.show_log.contains(&j.id) { "Hide details" } else { "Show details" };
            // a title that leaves these no room has lines of its own above them
            let head = egui::WidgetText::from(RichText::new(card_head(j)).strong());
            let width = |text: egui::WidgetText| {
                text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body).size().x
            };
            let gap = 10.0 + 2.0 * ui.spacing().item_spacing.x;
            let shown = [(retry, "Retry"), (cancel, "Cancel"), (true, details)].into_iter().filter(|(shown, _)| *shown);
            let buttons: f32 = shown.map(|(_, word)| width(RichText::new(word).size(12.5).into()) + gap).sum();
            let beside = width(head.clone()) + buttons <= ui.available_width();
            if !beside {
                ui.label(head.clone());
            }
            ui.horizontal(|ui| {
                if beside {
                    ui.label(head);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if retry {
                        if ui
                            .add(egui::Link::new(RichText::new("Retry").size(12.5).color(self.pal.accent)))
                            .accessible_name(format!("Retry {}", j.title))
                            .clicked()
                        {
                            if cut {
                                self.run_again(&ui.ctx().clone(), &j.id);
                            } else if let Some(h) =
                                self.jobs.iter().find(|h| h.lock().map(|g| g.id == j.id && g.status.active()).unwrap_or(false))
                            {
                                self.retry.insert(j.id.clone());
                                install::request_cancel(h);
                            }
                        }
                        ui.add_space(10.0);
                    }
                    if cancel {
                        if ui
                            .add(egui::Link::new(RichText::new("Cancel").size(12.5).color(self.pal.red)))
                            .accessible_name(format!("Cancel {}", j.title))
                            .clicked()
                        {
                            if let Some(h) = self.jobs.iter().find(|h| h.lock().map(|g| g.id == j.id && g.status.active()).unwrap_or(false))
                            {
                                install::request_cancel(h);
                            }
                        }
                        ui.add_space(10.0);
                    }
                    if ui
                        .add(egui::Link::new(RichText::new(details).size(12.5).color(self.pal.accent)))
                        .accessible_name(format!("{details}, {}", j.title))
                        .clicked()
                        && !self.show_log.remove(&j.id)
                    {
                        self.show_log.insert(j.id.clone());
                    }
                });
            });
            // while it runs, look again now and then: a step that stops printing shows as stalled
            if j.status == install::Status::Running {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(20));
            }
            match (&j.status, j.stalled(Instant::now())) {
                (install::Status::Failed(why), _) => {
                    ui.label(RichText::new(why).color(self.pal.red));
                }
                (install::Status::Done, _) if !j.note.is_empty() => {
                    ui.label(RichText::new(format!("The update is done, but {}", j.note)).size(12.5).color(self.pal.amber));
                }
                (_, Some(quiet)) => {
                    ui.label(RichText::new(stalled_text(quiet, j.full_update())).size(12.5).color(self.pal.amber));
                }
                _ => {
                    ui.label(RichText::new(&j.phase).size(12.5).color(self.pal.dim));
                }
            }
            // the bar
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(4), self.pal.border.gamma_multiply(0.8));
            let b = self.shown_frac(ui.ctx(), j);
            if b > 0.0 {
                ui.painter().rect_filled(
                    Rect::from_min_max(r.min, pos2(r.left() + r.width() * b.max(0.015), r.bottom())),
                    CornerRadius::same(4),
                    tone,
                );
            }
            if self.show_log.contains(&j.id) {
                ui.add_space(6.0);
                egui::ScrollArea::vertical().id_salt(("log", &j.id)).max_height(180.0).stick_to_bottom(true).show(ui, |ui| {
                    for l in j.log.iter().rev().take(60).rev() {
                        ui.label(RichText::new(l).monospace().size(11.5).color(self.pal.dim));
                    }
                });
            }
        });
    }

    /// How far along to draw the bar: what the tool reported, moved on gently while nothing new comes in (a build gives no numbers),
    /// and always eased toward, so it glides instead of jumping.
    fn shown_frac(&self, ctx: &egui::Context, j: &install::Job) -> f32 {
        let since = j.moved.elapsed().as_secs_f32();
        let target = match &j.status {
            install::Status::Done => 1.0,
            install::Status::Failed(_) | install::Status::Cancelled => j.whole().unwrap_or(0.0),
            install::Status::Queued => 0.0,
            install::Status::Running => {
                // before anything is known the bar still starts moving, smoothly, from the moment it is begun
                let start = if j.whole().is_none() { 0.05 * (1.0 - (-j.started.elapsed().as_secs_f32() / 1.2).exp()) } else { 0.0 };
                (j.whole().unwrap_or(0.0).max(start) + 0.10 * (1.0 - (-since / 5.0).exp())).min(0.97)
            }
        };
        ctx.animate_value_with_time(egui::Id::unique(("bar", &j.id)), target, 0.5)
    }

    fn page_history(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.button("Take your apps along...").on_hover_text("Save a list of your apps, or open one from another computer").clicked() {
            self.go(Page::Carry);
        }
        ui.add_space(8.0);
        if self.installs.is_empty() {
            ui.label(
                RichText::new(
                    "Apps you install through Agora appear here once the installation has finished. Canceled installs are not listed.",
                )
                .color(self.pal.dim),
            );
            return;
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} app{}", self.installs.len(), if self.installs.len() == 1 { "" } else { "s" }))
                    .color(self.pal.dim),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Link::new(RichText::new("Clear history").size(12.5).color(self.pal.accent))).clicked() {
                    history::forget(None);
                    self.installs = history::load();
                }
            });
        });
        ui.add_space(6.0);
        let items = self.installs.clone();
        let w = ui.available_width();
        for it in &items {
            // an add-on whose parent is gone is as an app no catalog lists any more: its name and date, nothing to press
            let idx = self.apps.iter().position(|a| a.id == it.id).filter(|&i| catalog::shown(&self.apps, &self.installed, &self.apps[i]));
            let (rect, resp) = ui.allocate_exact_size(vec2(w, 64.0), if idx.is_some() { Sense::click() } else { Sense::hover() });
            resp.widget_info(|| {
                let words = format!("{}, {} on {}", it.name, it.what, it.when);
                egui::WidgetInfo::labeled(if idx.is_some() { egui::Role::Button } else { egui::Role::Label }, true, words)
            });
            if idx.is_some() && resp.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(10), self.pal.hover);
            }
            if let Some(i) = idx {
                let e = self.apps[i].clone();
                self.icon(ui, Rect::from_min_size(rect.min + vec2(6.0, 8.0), vec2(48.0, 48.0)), &e);
            } else {
                ui.painter().rect_filled(
                    Rect::from_min_size(rect.min + vec2(6.0, 8.0), vec2(48.0, 48.0)),
                    CornerRadius::same(11),
                    tint(&it.id, 0.55, 0.78),
                );
            }
            ui.painter().text(
                pos2(rect.left() + 64.0, rect.top() + 22.0),
                Align2::LEFT_CENTER,
                &it.name,
                FontId::proportional(14.5),
                self.pal.text,
            );
            ui.painter().text(
                pos2(rect.left() + 64.0, rect.top() + 42.0),
                Align2::LEFT_CENTER,
                format!("{} on {}", capitalized(&it.what), it.when),
                FontId::proportional(12.0),
                self.pal.dim,
            );
            // its button: Open if it is still installed, Get to install it again
            if let Some(i) = idx {
                let e = self.apps[i].clone();
                let mut asked = None;
                ui.scope_builder(
                    UiBuilder::new().max_rect(Rect::from_min_size(pos2(rect.right() - 82.0, rect.top() + 19.0), vec2(76.0, 28.0))),
                    |ui| {
                        asked = self.pill(ui, &e, false);
                    },
                );
                if let Some(a) = asked {
                    self.do_pill(ctx, i, a);
                } else if resp.clicked() {
                    self.go(Page::Detail(i));
                }
            }
        }
    }

    fn page_activity(&mut self, ui: &mut egui::Ui) {
        let jobs: Vec<install::Job> = self.jobs.iter().rev().filter_map(|j| j.lock().ok().map(|g| g.clone())).collect();
        if jobs.is_empty() {
            ui.label(RichText::new("Nothing running. Installs, removals and updates show up here while they work.").color(self.pal.dim));
        }
        for j in &jobs {
            self.progress_card(ui, j);
            ui.add_space(8.0);
        }
        if jobs.iter().any(|j| !j.status.active()) && ui.button("Clear finished").clicked() {
            self.jobs.retain(|j| j.lock().map(|g| g.status.active()).unwrap_or(false));
        }
        // what earlier jobs printed, kept after Agora closed (YGG-194)
        let kept = install::kept_outputs(&install::jobs_dir());
        if !kept.is_empty() {
            self.section(ui, "Earlier jobs", None);
            for k in &kept {
                if kept_line(ui, &self.pal, k) {
                    let text = std::fs::read_to_string(&k.path).unwrap_or_default();
                    self.reading = Some((k.title.clone(), text));
                }
            }
        }
        if let Some((title, text)) = self.reading.clone() {
            let mut open = true;
            egui::Window::new(title).open(&mut open).default_size(vec2(720.0, 420.0)).collapsible(false).show(ui.ctx(), |ui| {
                yggdrasil_ui::theme::edges(ui);
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0)).selectable(true));
                });
            });
            if !open {
                self.reading = None;
            }
        }
    }

    fn do_pill(&mut self, ctx: &egui::Context, idx: usize, what: &str) {
        let e = self.apps[idx].clone();
        match what {
            "get" => self.run_job(ctx, idx, install::Op::Install),
            "open" => {
                let name = if e.launch.is_empty() { e.id.clone() } else { e.launch.clone() };
                let _ = std::process::Command::new("gtk-launch").arg(name).spawn();
            }
            "view" => {
                if let Source::Plugin { repo } = &e.source {
                    let _ = std::process::Command::new("xdg-open").arg(repo).spawn();
                }
            }
            _ => {}
        }
    }

    /// One app as a row: icon, name, subtitle, button. Clicking elsewhere opens its page.
    fn row(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, idx: usize, width: f32) {
        let e = self.apps[idx].clone();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 64.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(10), self.pal.hover);
        }
        resp.widget_info(|| button(self.row_words(idx)));
        self.icon(ui, Rect::from_min_size(rect.min + vec2(6.0, 8.0), vec2(48.0, 48.0)), &e);
        let tx = rect.left() + 64.0;
        let max_w = rect.width() - 64.0 - 86.0;
        let flagged = self.name_flags.get(idx).is_some_and(|f| f.is_some());
        // a look-alike name is drawn with its hidden characters written out, and marked where the subtitle goes
        let shown = if flagged { yggdrasil_ui::lookalike::visible(&e.name) } else { e.name.clone() };
        let name = fit(ui, &shown, 14.5, max_w, true);
        ui.painter().text(pos2(tx, rect.top() + 22.0), Align2::LEFT_CENTER, name, FontId::proportional(14.5), self.pal.text);
        let (sub, col) = if flagged {
            (fit(ui, &format!("Look-alike name \u{b7} {}", e.subtitle), 12.0, max_w, false), self.pal.amber)
        } else {
            (fit(ui, &e.subtitle, 12.0, max_w, false), self.pal.dim)
        };
        ui.painter().text(pos2(tx, rect.top() + 42.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.0), col);
        if !e.reviewed {
            ui.painter().circle_filled(pos2(rect.right() - 92.0, rect.top() + 12.0), 3.0, self.pal.amber);
        }
        let mut asked = None;
        ui.scope_builder(
            UiBuilder::new().max_rect(Rect::from_min_size(pos2(rect.right() - 82.0, rect.top() + 19.0), vec2(76.0, 28.0))),
            |ui| {
                asked = self.pill(ui, &e, false);
            },
        );
        if let Some(a) = asked {
            self.do_pill(ctx, idx, a);
        } else if resp.clicked() {
            self.go(Page::Detail(idx));
        }
    }

    /// What a screen reader says of an app's row: all that is drawn in it but its button.
    fn row_words(&self, idx: usize) -> String {
        let e = &self.apps[idx];
        let flagged = self.name_flags.get(idx).is_some_and(|f| f.is_some());
        let mut words = if flagged {
            format!("{}, look-alike name, {}", yggdrasil_ui::lookalike::visible(&e.name), e.subtitle)
        } else {
            format!("{}, {}", e.name, e.subtitle)
        };
        if !e.reviewed {
            words += ", not reviewed";
        }
        if catalog::offer(&self.apps, &self.installed, e) == Offer::Installed {
            words += ", installed";
        }
        words
    }

    /// Rows in two columns.
    fn grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, list: &[usize]) {
        let w = ui.available_width();
        let colw = ((w - 16.0) / 2.0).floor();
        for pair in list.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                for &i in pair {
                    self.row(ui, ctx, i, colw);
                }
            });
        }
    }

    fn card(&mut self, ui: &mut egui::Ui, id: &str, tagline: &str, kicker: &str, size: egui::Vec2, big: bool) {
        let Some(idx) = self.apps.iter().position(|a| a.id == id) else { return };
        let e = self.apps[idx].clone();
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        resp.widget_info(|| button(format!("{}, {tagline}", e.name)));
        // a screenshot of the app behind the card, when there is one (and the internet was allowed): dimmed from the left,
        // where the text is, so it stays readable. Otherwise a colour gradient.
        let shot = self
            .details
            .get(&e.id)
            .cloned()
            .flatten()
            .and_then(|d| d.screenshots.first().map(|s| s.url.clone()))
            .and_then(|u| self.images.get(&u).cloned().flatten());
        let tex = shot
            .and_then(|path| {
                ui.ctx()
                    .try_load_texture(&format!("file://{}", path.display()), egui::TextureOptions::LINEAR, egui::SizeHint::default())
                    .ok()
            })
            .and_then(|poll| match poll {
                egui::load::TexturePoll::Ready { texture } => Some(texture),
                _ => None,
            });
        if let Some(t) = &tex {
            let (ta, ca) = (t.size.x / t.size.y, rect.width() / rect.height());
            let uv = if ta > ca {
                let fw = ca / ta;
                Rect::from_min_max(pos2((1.0 - fw) / 2.0, 0.0), pos2((1.0 + fw) / 2.0, 1.0))
            } else {
                let fh = ta / ca;
                let v0 = (1.0 - fh) * 0.35;
                Rect::from_min_max(pos2(0.0, v0), pos2(1.0, v0 + fh))
            };
            ui.painter().add(egui::epaint::RectShape::filled(rect, CornerRadius::same(14), Color32::WHITE).with_texture(t.id, uv));
            // the app's own colour over it, then the dark band from the left
            let tintc = tint(&e.id, 0.7, 0.5);
            ui.painter().rect_filled(rect, CornerRadius::same(14), Color32::from_rgba_unmultiplied(tintc.r(), tintc.g(), tintc.b(), 70));
            // the dark band from the left, as one smooth gradient (dark where the text is, light on the right)
            let (l, w) = (rect.left(), rect.width());
            // a pixel wider than the picture, so its soft rounded edge never shows as light dots at the corners
            gradient_rounded(ui.painter(), rect.expand(1.0), 15.0, |p| {
                let f = ((p.x - l) / w).clamp(0.0, 1.0);
                Color32::from_rgba_unmultiplied(8, 8, 16, ((0.88 - 0.64 * f) * 255.0) as u8)
            });
        }
        if tex.is_none() {
            // one flat colour (no light from the top): the sideways shading below is the only shading
            let base = self
                .catalogs
                .first()
                .and_then(|c| c.tile_colors.get(&e.id))
                .map(|&(r, g, b)| Color32::from_rgb(r, g, b))
                .unwrap_or_else(|| tint(&e.id, 0.62, 0.64));
            ui.painter().rect_filled(rect, CornerRadius::same(14), base);
        }
        if tex.is_none() {
            // the same sideways shading as the screenshot tiles, lighter because a flat colour needs less help: dark where the text is
            let (l, w) = (rect.left(), rect.width());
            gradient_rounded(ui.painter(), rect, 14.0, |p| {
                let f = ((p.x - l) / w).clamp(0.0, 1.0);
                Color32::from_rgba_unmultiplied(8, 8, 16, ((0.50 - 0.48 * f) * 255.0) as u8)
            });
        }
        let p = ui.painter();
        p.text(rect.left_top() + vec2(22.0, 24.0), Align2::LEFT_CENTER, kicker, FontId::proportional(11.5), Color32::from_white_alpha(200));
        p.text(
            rect.left_top() + vec2(22.0, if big { 58.0 } else { 50.0 }),
            Align2::LEFT_CENTER,
            &e.name,
            FontId::proportional(if big { 32.0 } else { 22.0 }),
            Color32::WHITE,
        );
        let t = fit(ui, tagline, if big { 17.0 } else { 14.0 }, size.x - 44.0 - if big { 90.0 } else { 62.0 }, false);
        ui.painter().text(
            rect.left_top() + vec2(22.0, if big { 92.0 } else { 78.0 }),
            Align2::LEFT_CENTER,
            t,
            FontId::proportional(if big { 17.0 } else { 14.0 }),
            Color32::from_white_alpha(230),
        );
        let isz = if big { 72.0 } else { 52.0 };
        self.icon(ui, Rect::from_min_size(rect.right_bottom() - vec2(isz + 20.0, isz + 18.0), vec2(isz, isz)), &e);
        if resp.clicked() {
            self.go(Page::Detail(idx));
        }
    }

    /// The page's name, in the window's top strip; an app's own page begins with the app's.
    fn title(&self) -> Option<String> {
        Some(match &self.page {
            Page::Discover => "Discover".into(),
            Page::Tab(tab) => (*tab).into(),
            Page::Categories => "Categories".into(),
            Page::Sub(_, sub) => sub.clone(),
            Page::Updates => "Updates".into(),
            Page::Activity => "Activity".into(),
            Page::History => "History".into(),
            Page::Carry => "Take your apps along".into(),
            Page::Detail(_) => return None,
            Page::Publisher(name) => format!("From {name}"),
            Page::Sources => "Sources".into(),
            Page::Search => format!("Results for \u{201c}{}\u{201d}", self.search.trim()),
        })
    }

    fn section(&mut self, ui: &mut egui::Ui, text: &str, see_all: Option<Page>) {
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(text).size(19.0).strong());
            if let Some(p) = see_all {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(egui::Link::new(RichText::new("See All").size(13.0).color(self.pal.accent)))
                        .accessible_name(format!("See All, {text}"))
                        .clicked()
                    {
                        self.go(p);
                    }
                });
            }
        });
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.left()..=r.right(), r.top() + 2.0, Stroke::new(1.0, self.pal.border));
        ui.add_space(8.0);
    }

    // ------------------------------------------------------------ pages

    fn page_discover(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.online.is_none() {
            self.consent_banner(ui);
        }
        let listed = self.listed();
        let mut featured: Vec<(String, String, String)> = self.catalogs.first().map(|c| c.featured.clone()).unwrap_or_default();
        featured.retain(|(id, _, _)| self.apps.iter().position(|a| &a.id == id).is_some_and(|i| listed.contains(&i)));
        let w = ui.available_width();
        if let Some((id, tag, kick)) = featured.first() {
            self.card(ui, id, tag, kick, vec2(w, 230.0), true);
        }
        ui.add_space(12.0);
        let rest: Vec<&(String, String, String)> = featured.iter().skip(1).take(3).collect();
        if !rest.is_empty() {
            let cw = ((w - 12.0 * (rest.len() as f32 - 1.0)) / rest.len() as f32).floor();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for (id, tag, kick) in rest {
                    self.card(ui, id, tag, kick, vec2(cw, 150.0), false);
                }
            });
        }
        // the featured apps' screenshots, for the cards (only once the internet was allowed)
        for (id, _, _) in featured.iter().take(4) {
            if let Some(i) = self.apps.iter().position(|a| &a.id == id) {
                self.want_details(ctx, i);
            }
        }
        for tab in TABS {
            let list: Vec<usize> = listed
                .iter()
                .copied()
                .filter(|&i| self.apps[i].category == tab && self.apps[i].from == catalog::os_name())
                .take(6)
                .collect();
            if list.is_empty() {
                continue;
            }
            self.section(ui, &format!("Great for {}", tab.to_lowercase()), Some(Page::Tab(tab)));
            self.grid(ui, ctx, &list);
        }
    }

    fn page_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, tab: &'static str) {
        let listed = self.listed();
        let subs = catalog::subcategories(&self.apps, &listed, tab);
        if subs.is_empty() {
            ui.label(RichText::new("Nothing here yet.").color(self.pal.dim));
        }
        for sub in subs {
            let list: Vec<usize> = catalog::in_subcategory(&self.apps, &listed, tab, &sub).into_iter().take(8).collect();
            self.section(ui, &sub, Some(Page::Sub(tab.to_string(), sub.clone())));
            self.grid(ui, ctx, &list);
        }
    }

    fn page_categories(&mut self, ui: &mut egui::Ui) {
        let listed = self.listed();
        let mut cats: Vec<String> = vec![];
        for a in listed.iter().map(|&i| &self.apps[i]) {
            if a.category != "Plugins" && !cats.contains(&a.category) {
                cats.push(a.category.clone());
            }
        }
        let order = ["Create", "Work", "Play", "Develop", "Internet", "Security", "Utilities", "Plugins"];
        cats.sort_by_key(|c| order.iter().position(|o| o == c).unwrap_or(99));
        if listed.iter().any(|&i| self.apps[i].category == "Plugins") {
            cats.push("Plugins".into());
        }
        for cat in cats {
            self.section(ui, &cat, None);
            let w = ui.available_width();
            let subs = catalog::subcategories(&self.apps, &listed, &cat);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                for sub in subs {
                    let n = catalog::in_subcategory(&self.apps, &listed, &cat, &sub).len();
                    let (rect, resp) = ui.allocate_exact_size(vec2(((w - 30.0) / 4.0).floor().max(150.0), 56.0), Sense::click());
                    resp.widget_info(|| button(format!("{sub}, {n} app{}", if n == 1 { "" } else { "s" })));
                    let fill = if resp.hovered() { self.pal.hover } else { self.pal.field };
                    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
                    ui.painter().circle_filled(rect.left_center() + vec2(22.0, 0.0), 9.0, tint(&sub, 0.55, 0.85));
                    ui.painter().text(
                        rect.left_center() + vec2(42.0, -8.0),
                        Align2::LEFT_CENTER,
                        &sub,
                        FontId::proportional(13.5),
                        self.pal.text,
                    );
                    ui.painter().text(
                        rect.left_center() + vec2(42.0, 10.0),
                        Align2::LEFT_CENTER,
                        format!("{n} app{}", if n == 1 { "" } else { "s" }),
                        FontId::proportional(11.5),
                        self.pal.dim,
                    );
                    if resp.clicked() {
                        self.go(Page::Sub(cat.clone(), sub.clone()));
                    }
                }
            });
        }
    }

    fn page_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, list: Vec<usize>) {
        if list.is_empty() {
            ui.label(RichText::new("Nothing found.").color(self.pal.dim));
            return;
        }
        let total = list.len();
        let shown: Vec<usize> = list.into_iter().take(300).collect();
        self.grid(ui, ctx, &shown);
        if total > shown.len() {
            ui.add_space(8.0);
            ui.label(RichText::new(format!("Showing {} of {}. Search to narrow it down.", shown.len(), total)).color(self.pal.dim));
        }
    }

    fn page_updates(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // before the line below, which may be wider than the page: what comes after it is cut off with it
        // (not while the full update runs, which may begin with what is left to repair)
        if !self.is_running("*update*") {
            // the person comes back from another window, a terminal with the repair perhaps
            if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
                self.after.look_anew();
            }
            self.after.look();
            if self.after.cards(ui, &self.pal) {
                after::ask_for_the_restart();
            }
        }
        let n = self.update_list.len();
        let held = self.held_list.len();
        ui.horizontal(|ui| {
            let text = if self.checking {
                "Checking for updates...".to_string()
            } else {
                updates_line(n, held, self.updates_asked, self.aur_silent.as_deref())
            };
            ui.label(RichText::new(text).color(self.pal.dim));
            if !self.checking && ui.add(egui::Link::new(RichText::new("Check again").size(12.5).color(self.pal.accent))).clicked() {
                self.check_updates(ctx);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(text) = update_button(n, self.joined.len()).filter(|_| !self.is_running("*update*")) {
                    let button = egui::Button::new(RichText::new(text).color(self.pal.on_accent()));
                    if ui.add(button.fill(self.pal.accent).min_size(vec2(150.0, 30.0))).clicked() {
                        self.run_update_all(ctx);
                    }
                }
            });
        });
        if let Some(j) = self.job_snapshot("*update*") {
            ui.add_space(8.0);
            self.progress_card(ui, &j);
        }
        ui.add_space(8.0);
        if !self.joined.is_empty() {
            self.section(ui, &format!("New in {}", catalog::system_name()), None);
            joined_list(ui, &self.pal, &self.joined);
        }
        let closing: Vec<catalog::Update> = self.update_list.iter().filter(|u| self.holes.contains_key(&u.name)).cloned().collect();
        if !closing.is_empty() {
            self.section(ui, "Security fixes", None);
            for u in &closing {
                ui.horizontal(|ui| {
                    cell(ui, [260.0, 20.0], RichText::new(&u.name).size(13.0));
                    ui.label(RichText::new(u.change()).size(12.0).color(self.pal.dim));
                });
                for hole in &self.holes[&u.name] {
                    ui.add(egui::Label::new(RichText::new(hole.line()).size(12.5).color(self.pal.amber)).wrap());
                }
                ui.add_space(4.0);
            }
        }
        let mine = catalog::with_updates(&self.apps, &self.installed);
        if !mine.is_empty() {
            self.section(ui, "Apps with updates", None);
            self.grid(ui, ctx, &mine);
        }
        if n > 0 {
            self.section(ui, "All updates", None);
            let list = self.update_list.clone();
            for u in &list {
                ui.horizontal(|ui| {
                    cell(ui, [260.0, 20.0], RichText::new(&u.name).size(13.0));
                    ui.label(RichText::new(u.change()).size(12.0).color(self.pal.dim));
                    if u.aur {
                        ui.label(RichText::new("AUR").size(11.0).color(self.pal.amber));
                    }
                });
            }
        }
        self.held_back(ui);
    }

    /// The AUR updates a full update holds back (YGG-224), with why, and per package the question asked once: may it update
    /// from the AUR from now on (remembered as if Agora had installed it), or stay held back.
    fn held_back(&mut self, ui: &mut egui::Ui) {
        if self.held_list.is_empty() {
            return;
        }
        self.section(ui, "Held back", None);
        ui.label(
            RichText::new(
                "Installed outside Agora: their updates are held back, so a package of the same name in the AUR cannot replace \
                 them. Let one update from the AUR when you know it came from there.",
            )
            .size(12.5)
            .color(self.pal.dim),
        );
        ui.add_space(4.0);
        let (mut allow, mut keep) = (None, None);
        for u in &self.held_list {
            ui.horizontal(|ui| {
                cell(ui, [260.0, 20.0], RichText::new(&u.name).size(13.0));
                ui.label(RichText::new(u.change()).size(12.0).color(self.pal.dim));
                let link = |ui: &mut egui::Ui, text: &str, colour| {
                    ui.add(egui::Link::new(RichText::new(text).size(12.0).color(colour)))
                        .accessible_name(format!("{}: {text}", u.name))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                };
                if link(ui, "Update it from the AUR from now on", self.pal.accent) {
                    allow = Some(u.name.clone());
                }
                if self.kept_back.contains(&u.name) {
                    ui.label(RichText::new("kept back, as you chose").size(12.0).color(self.pal.dim));
                } else if link(ui, "Keep holding it back", self.pal.dim) {
                    keep = Some(u.name.clone());
                }
            });
        }
        if let Some(name) = allow {
            catalog::remember_aur(std::slice::from_ref(&name));
            let mut found = catalog::Found {
                updates: std::mem::take(&mut self.update_list),
                held: std::mem::take(&mut self.held_list),
                ..Default::default()
            };
            found.allow(&name);
            self.installed.updates = catalog::own_updates(&found.updates);
            (self.update_list, self.held_list) = (found.updates, found.held);
        }
        if let Some(name) = keep {
            catalog::keep_back(&name);
            self.kept_back.push(name);
        }
    }

    fn page_detail(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, idx: usize) {
        let Some(e) = self.apps.get(idx).cloned() else { return };
        self.want_details(ctx, idx);
        let info = self.details.get(&e.id).cloned().flatten();
        ui.add_space(6.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 120.0), Sense::hover());
        self.icon(ui, Rect::from_min_size(rect.min, vec2(110.0, 110.0)), &e);
        let flag = self.name_flags.get(idx).cloned().flatten();
        let shown = if flag.is_some() { yggdrasil_ui::lookalike::visible(&e.name) } else { e.name.clone() };
        ui.painter().text(rect.left_top() + vec2(130.0, 24.0), Align2::LEFT_CENTER, shown, FontId::proportional(28.0), self.pal.text);
        ui.painter().text(rect.left_top() + vec2(130.0, 54.0), Align2::LEFT_CENTER, &e.subtitle, FontId::proportional(14.0), self.pal.dim);
        let os = catalog::os_name();
        let (badge, bcol) =
            if e.reviewed { (format!("Reviewed by {os}"), self.pal.green) } else { (format!("Not reviewed by {os}"), self.pal.amber) };
        ui.painter().circle_filled(rect.left_top() + vec2(136.0, 82.0), 4.0, bcol);
        // who reviewed it, then who makes it: the maker's name is a link to everything of theirs in the catalogs
        let said = ui.painter().text(
            rect.left_top() + vec2(148.0, 82.0),
            Align2::LEFT_CENTER,
            format!("{badge}  \u{b7}  from "),
            FontId::proportional(12.5),
            self.pal.dim,
        );
        let publisher = catalog::publisher_of(&e).to_string();
        // an add-on says whose it is, as a link to that app's page
        let parent = catalog::parent_of(&self.apps, &e).map(|p| (p, self.apps[p].name.clone()));
        let link =
            Rect::from_min_size(pos2(said.right(), said.top() - 2.0), vec2((rect.right() - said.right()).max(60.0), said.height() + 4.0));
        let (mut to_publisher, mut to_parent) = (false, false);
        ui.scope_builder(UiBuilder::new().max_rect(link).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let r = ui
                .add(egui::Link::new(RichText::new(&publisher).size(12.5).color(self.pal.accent)))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("Everything from {publisher}"));
            to_publisher = r.clicked();
            if let Some((_, name)) = &parent {
                ui.label(RichText::new("  \u{b7}  Add-on for ").size(12.5).color(self.pal.dim));
                to_parent = ui
                    .add(egui::Link::new(RichText::new(name).size(12.5).color(self.pal.accent)))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked();
            }
        });
        if to_publisher {
            let old = std::mem::replace(&mut self.page, Page::Publisher(publisher));
            self.history.push(old);
        }
        // an add-on whose parent is not installed cannot be had: where Get would be, its page says what it needs
        let needs = catalog::offer(&self.apps, &self.installed, &e) == Offer::NeedsParent;
        if let Some((_, name)) = parent.as_ref().filter(|_| needs) {
            let at = Rect::from_min_size(rect.left_top() + vec2(130.0, 92.0), vec2((rect.width() - 290.0).max(110.0), 30.0));
            ui.scope_builder(UiBuilder::new().max_rect(at).layout(Layout::left_to_right(Align::Center)), |ui| {
                to_parent |= ui
                    .add(egui::Link::new(RichText::new(format!("Needs {name}")).size(14.0).color(self.pal.accent)))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("An add-on for {name}: install {name} first"))
                    .clicked();
            });
        } else if !needs {
            let mut asked = None;
            ui.scope_builder(
                UiBuilder::new().max_rect(Rect::from_min_size(rect.left_top() + vec2(130.0, 92.0), vec2(110.0, 30.0))),
                |ui| {
                    asked = self.pill(ui, &e, true);
                },
            );
            if let Some(a) = asked {
                self.do_pill(ctx, idx, a);
            }
        }
        if let Some((p, _)) = parent.filter(|_| to_parent) {
            self.go(Page::Detail(p));
        }
        // the open source code, one click away
        if !e.repo.is_empty() {
            ui.scope_builder(
                UiBuilder::new().max_rect(Rect::from_min_size(pos2(rect.right() - 150.0, rect.top() + 92.0), vec2(150.0, 30.0))),
                |ui| {
                    let (r, resp) = ui.allocate_exact_size(vec2(150.0, 30.0), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, "Source code"));
                    ui.painter().rect_stroke(
                        r,
                        CornerRadius::same(255),
                        Stroke::new(1.0, if resp.hovered() { self.pal.accent } else { self.pal.border }),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, "SOURCE CODE", FontId::proportional(13.0), self.pal.accent);
                    if resp.on_hover_text(&e.repo).clicked() {
                        let _ = std::process::Command::new("xdg-open").arg(&e.repo).spawn();
                    }
                },
            );
        }
        let installed = self.installed.has(&e);
        // a look-alike name: why, and what it really is
        if let Some(f) = &flag {
            let program = installed
                .then(|| desktop_id(&e))
                .flatten()
                .and_then(|id| names::exec_of(&id))
                .map(|x| names::program_of_exec(&x))
                .filter(|p| !p.is_empty());
            let mut what = format!("What it really is: {}, from {}.", names::what_it_is(&e), e.from);
            if let Some(p) = program {
                what.push_str(&format!(" It starts {p}."));
            }
            lookalike_panel(ui, &self.pal, &f.words, &what, &yggdrasil_ui::lookalike::visible(&e.name));
            ui.add_space(8.0);
        }
        let can_remove = installed && !e.preinstalled && catalog::remove_script(&e).is_some();
        let idle = !self.is_running(&e.id) && !self.busy.contains(&e.id);
        let mut x = 232.0;
        // reinstall: only for reviewed apps, where it can run here with progress (and never an add-on whose parent is gone:
        // its package would bring the parent back half set up)
        let with_parent = catalog::shown(&self.apps, &self.installed, &e);
        if installed
            && idle
            && e.reviewed
            && with_parent
            && !self.must_wait(idx, false)
            && install::command(&e, install::Op::Reinstall).is_some()
        {
            ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_size(rect.left_top() + vec2(x, 92.0), vec2(108.0, 30.0))), |ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(108.0, 30.0), Sense::click());
                resp.widget_info(|| button(format!("Reinstall {}", e.name)));
                ui.painter().rect_filled(r, CornerRadius::same(255), if resp.hovered() { self.pal.hover } else { self.pal.field });
                ui.painter().text(r.center(), Align2::CENTER_CENTER, "REINSTALL", FontId::proportional(14.0), self.pal.accent);
                if resp.clicked() {
                    self.run_job(ctx, idx, install::Op::Reinstall);
                }
            });
            x += 118.0;
        }
        // not while the family is at work in a way a removal would cross (`must_wait`)
        let can_remove = can_remove && idle && !self.must_wait(idx, true);
        if can_remove {
            // the same pill as OPEN, beside it, with red text
            ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_size(rect.left_top() + vec2(x, 92.0), vec2(92.0, 30.0))), |ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(92.0, 30.0), Sense::click());
                resp.widget_info(|| button(format!("Remove {}", e.name)));
                ui.painter().rect_filled(r, CornerRadius::same(255), if resp.hovered() { self.pal.hover } else { self.pal.field });
                ui.painter().text(r.center(), Align2::CENTER_CENTER, "REMOVE", FontId::proportional(14.0), self.pal.red);
                if resp.clicked() {
                    self.ask_remove(ctx, idx);
                }
            });
        }
        if can_remove {
            x += 102.0;
        }
        // pin to (or take off) the dock: an installed app with a menu entry
        if let Some(id) = installed.then(|| desktop_id(&e)).flatten() {
            let pinned = yggdrasil_conf::dock::pinned().contains(&id);
            ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_size(rect.left_top() + vec2(x, 92.0), vec2(124.0, 30.0))), |ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(124.0, 30.0), Sense::click());
                resp.widget_info(|| button(if pinned { "Unpin from dock" } else { "Pin to dock" }));
                ui.painter().rect_filled(r, CornerRadius::same(255), if resp.hovered() { self.pal.hover } else { self.pal.field });
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    if pinned { "UNPIN" } else { "PIN TO DOCK" },
                    FontId::proportional(14.0),
                    self.pal.accent,
                );
                // the start menu's Pinned grid is the dock's list: pinned here, it is in both
                if resp
                    .on_hover_text(if pinned {
                        "Take it off the dock and Start's Pinned"
                    } else {
                        "Keep it on the dock and in Start's Pinned"
                    })
                    .clicked()
                {
                    if let Err(e) = yggdrasil_conf::dock::set_pinned(&id, !pinned) {
                        eprintln!("agora: the dock's list was not saved: {e}");
                    }
                }
            });
        }
        if let Some(j) = self.job_snapshot(&e.id) {
            ui.add_space(8.0);
            self.progress_card(ui, &j);
        }
        ui.add_space(14.0);
        if !e.reviewed {
            caution_panel(
                ui,
                &self.pal,
                &format!("{} has not reviewed this app", catalog::os_name()),
                &format!("It comes from a catalog or repository that is not {}'s own. Whether it works, and whether it is safe, is up to you: look at where it comes from before you install it.", catalog::os_name()),
            );
            ui.add_space(10.0);
        }
        if !e.caution.is_empty() {
            caution_panel(ui, &self.pal, "Before you install it", &e.caution);
            ui.add_space(10.0);
        }
        if !e.note.is_empty() {
            self.section(ui, if e.reviewed { "Review notes" } else { "Notes" }, None);
            ui.label(RichText::new(&e.note).color(self.pal.dim));
        }
        // pictures: shown when allowed; asked about once
        let has_remote = !e.appstream.is_empty() || !e.flathub.is_empty();
        if has_remote {
            match self.online {
                None => self.consent_banner(ui),
                Some(true) => {
                    if let Some(d) = &info {
                        // only the pictures that came (or are still coming); with none at all there is no Screenshots section
                        let shots: Vec<details::Shot> =
                            d.screenshots.iter().take(6).filter(|s| !matches!(self.images.get(&s.url), Some(None))).cloned().collect();
                        if !shots.is_empty() {
                            self.section(ui, "Screenshots", None);
                            egui::ScrollArea::horizontal().id_salt("shots").auto_shrink([false, true]).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for s in shots.iter() {
                                        ui.vertical(|ui| {
                                            match self.images.get(&s.url).cloned().flatten() {
                                                Some(path) => {
                                                    ui.add(
                                                        egui::Image::new(format!("file://{}", path.display()))
                                                            .fit_to_exact_size(vec2(400.0, 250.0))
                                                            .corner_radius(10),
                                                    );
                                                }
                                                None => {
                                                    let (r, _) = ui.allocate_exact_size(vec2(400.0, 250.0), Sense::hover());
                                                    ui.painter().rect_filled(r, CornerRadius::same(10), self.pal.field);
                                                    ui.painter().text(
                                                        r.center(),
                                                        Align2::CENTER_CENTER,
                                                        if self.img_loading.contains(&s.url) { "Loading..." } else { "No picture" },
                                                        FontId::proportional(13.0),
                                                        self.pal.dim,
                                                    );
                                                }
                                            }
                                            if !s.caption.is_empty() {
                                                ui.add(egui::Label::new(RichText::new(&s.caption).size(12.0).color(self.pal.dim)).wrap());
                                            }
                                        });
                                    }
                                });
                            });
                        }
                    } else if self.details_loading.contains(&e.id) {
                        ui.label(RichText::new("Looking up screenshots...").color(self.pal.dim));
                    }
                }
                Some(false) => {}
            }
        }
        self.section(ui, "About", None);
        match info.as_ref().filter(|d| d.description.len() > e.description.len()) {
            Some(d) => {
                ui.label(&d.description);
            }
            None => {
                ui.label(&e.description);
            }
        }
        // its add-ons, each with its own Get: only while this app is installed (the one rule, `catalog::shown`)
        let addons: Vec<usize> = catalog::addons_of(&self.apps, idx)
            .into_iter()
            .filter(|&i| catalog::shown(&self.apps, &self.installed, &self.apps[i]))
            .collect();
        if !addons.is_empty() {
            self.section(ui, "Add-ons", None);
            let w = ui.available_width().min(560.0);
            for i in addons {
                self.row(ui, ctx, i, w);
            }
        }
        // what goes well with it (Steam: controller support), each with its own Get
        let recommended: Vec<usize> = e
            .recommends
            .iter()
            .filter_map(|r| self.apps.iter().position(|a| &a.id == r))
            .filter(|&i| catalog::shown(&self.apps, &self.installed, &self.apps[i]))
            .collect();
        if !recommended.is_empty() {
            self.section(ui, &format!("Recommended with {}", e.name), None);
            let w = ui.available_width().min(560.0);
            for i in recommended {
                self.row(ui, ctx, i, w);
            }
        }
        self.section(ui, "Information", None);
        if let Some(d) = &info {
            for (k, v) in [("Developer", d.developer.clone()), ("License", d.license.clone())] {
                if !v.is_empty() {
                    ui.horizontal(|ui| {
                        cell(ui, [110.0, 20.0], RichText::new(k).color(self.pal.dim));
                        ui.label(v);
                    });
                }
            }
            if d.homepage.starts_with("https://") {
                ui.horizontal(|ui| {
                    cell(ui, [110.0, 20.0], RichText::new("Website").color(self.pal.dim));
                    if ui.add(egui::Link::new(RichText::new(&d.homepage).color(self.pal.accent))).clicked() {
                        let _ = std::process::Command::new("xdg-open").arg(&d.homepage).spawn();
                    }
                });
            }
        }
        let src = match &e.source {
            Source::Pacman(p) => catalog::whence(p, &self.repositories, catalog::system_id(), catalog::system_name()),
            Source::Aur(p) => format!("AUR (built with yay): {}", p.join(", ")),
            Source::Flatpak(a) => format!("Flathub: {a}"),
            Source::Component(c) => format!("{} component: {c}", catalog::os_name()),
            Source::Plugin { repo } => format!("Plugin repository: {repo}"),
        };
        for (k, v) in [
            ("Source", src),
            ("Source code", e.repo.clone()),
            ("Category", format!("{} \u{203a} {}", e.category, e.subcategory)),
            ("Catalog", e.from.clone()),
        ] {
            if v.is_empty() {
                continue;
            }
            ui.horizontal(|ui| {
                cell(ui, [110.0, 20.0], RichText::new(k).color(self.pal.dim));
                if k == "Source code" {
                    if ui.add(egui::Link::new(RichText::new(&v).color(self.pal.accent))).clicked() {
                        let _ = std::process::Command::new("xdg-open").arg(&v).spawn();
                    }
                } else {
                    ui.label(v);
                }
            });
        }
        if let Some(script) = catalog::shown_install_script(&self.apps, &self.installed, &e) {
            ui.add_space(6.0);
            ui.label(
                RichText::new(if e.reviewed {
                    format!("Installing runs: {script}")
                } else {
                    format!("Installing runs, in a terminal: {script}")
                })
                .size(12.0)
                .color(self.pal.dim),
            );
        }
    }

    fn page_sources(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(
            RichText::new(format!(
                "Where apps come from. {}'s own catalog comes with the system and is reviewed. Anything you add is not.",
                catalog::os_name()
            ))
            .color(self.pal.dim),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let mut on = self.online == Some(true);
            if ui.checkbox(&mut on, "Show screenshots and fuller descriptions from the internet").changed() {
                self.set_online(on);
            }
        });
        ui.label(
            RichText::new(
                "Fetched from Flathub and the app's own site when you open an app. Off, nothing leaves this computer when you browse.",
            )
            .size(12.0)
            .color(self.pal.dim),
        );
        self.section(ui, "Your sources", None);
        let mut changed = false;
        let mut remove: Option<usize> = None;
        let mut refetch = false;
        let os_apps = self.catalogs.first().map(|c| c.apps.len()).unwrap_or(0);
        if os_apps > 0 {
            egui::Frame::new().fill(self.pal.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.painter().circle_filled(ui.cursor().left_center() + vec2(6.0, 0.0), 4.0, self.pal.green);
                    ui.add_space(16.0);
                    ui.label(RichText::new(catalog::os_name()).strong());
                    ui.label(RichText::new(format!("comes with the system, reviewed, {os_apps} apps")).color(self.pal.dim));
                });
            });
        }
        for i in 0..self.repos.len() {
            ui.add_space(6.0);
            egui::Frame::new().fill(self.pal.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let name = self.repos[i].name.clone();
                    if ui.checkbox(&mut self.repos[i].enabled, "").accessible_name(format!("Use {name}")).changed() {
                        changed = true;
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&self.repos[i].name).strong());
                        ui.label(
                            RichText::new(format!(
                                "{}  \u{b7}  {}",
                                if self.repos[i].kind == "omarchy" { "Omarchy plugin registry" } else { "Catalog" },
                                self.repos[i].url
                            ))
                            .size(11.5)
                            .color(self.pal.dim),
                        );
                        if !self.repo_status.get(i).map(|s| s.is_empty()).unwrap_or(true) {
                            ui.label(RichText::new(&self.repo_status[i]).size(11.5).color(self.pal.amber));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Remove").accessible_name(format!("Remove {name}")).clicked() {
                            remove = Some(i);
                        }
                        if ui.button("Refresh").accessible_name(format!("Refresh {name}")).clicked() {
                            refetch = true;
                            self.repo_status[i] = String::new();
                            self.fetch_repo(i, ctx);
                        }
                    });
                });
            });
        }
        let _ = refetch;
        self.section(ui, "Add a source", None);
        caution_panel(
            ui,
            &self.pal,
            &format!("Sources you add are not tested or reviewed by {}", catalog::os_name()),
            "Their apps can do anything your account can do. Add a source only if you trust who runs it, and look at an app before you install it. Whether something works, and whether it is safe, is up to you.",
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            cell(ui, [60.0, 24.0], "Name");
            ui.add(egui::TextEdit::singleline(&mut self.add_name).desired_width(240.0)).accessible_name("Name");
        });
        ui.horizontal(|ui| {
            cell(ui, [60.0, 24.0], "Address");
            ui.add(egui::TextEdit::singleline(&mut self.add_url).hint_text("https://example.org/catalog.json").desired_width(420.0))
                .accessible_name("Address");
        });
        ui.horizontal(|ui| {
            cell(ui, [60.0, 24.0], "Type");
            egui::ComboBox::from_id_salt("addkind")
                .selected_text(["Catalog (a JSON file)", "Omarchy plugin registry"][self.add_kind])
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.add_kind, 0, "Catalog (a JSON file)");
                    ui.selectable_value(&mut self.add_kind, 1, "Omarchy plugin registry");
                })
                .response
                .accessible_name("Type");
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let ok = self.add_url.trim().starts_with("https://") && !self.add_name.trim().is_empty();
            if ui.add_enabled(ok, egui::Button::new("Add source").min_size(vec2(110.0, 28.0))).clicked() {
                self.pending_add = Some(Repo {
                    name: self.add_name.trim().to_string(),
                    url: self.add_url.trim().to_string(),
                    kind: if self.add_kind == 1 { "omarchy".into() } else { "catalog".into() },
                    enabled: true,
                });
                self.add_confirm = false;
            }
            if ui.button("Add the Omarchy plugin market").clicked() {
                self.pending_add =
                    Some(Repo { name: "Omarchy plugins".into(), url: catalog::OMARCHY_URL.into(), kind: "omarchy".into(), enabled: true });
                self.add_confirm = false;
            }
        });
        if !self.status.is_empty() {
            ui.label(RichText::new(&self.status).color(self.pal.amber));
        }
        if let Some(i) = remove {
            self.repos.remove(i);
            changed = true;
        }
        if changed {
            catalog::save_repos(&self.repos);
            self.rebuild(ctx, false);
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(r) = self.pending_add.clone() else { return };
        egui::Window::new("Add this source?").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            yggdrasil_ui::theme::edges(ui);
            ui.set_max_width(440.0);
            ui.label(RichText::new(&r.name).strong());
            ui.label(RichText::new(&r.url).size(12.0).color(self.pal.dim));
            ui.add_space(8.0);
            ui.label(format!("{} has not tested or reviewed anything from this source. Its apps can do anything your account can do, so it is up to you to decide what to trust.", catalog::os_name()));
            ui.add_space(6.0);
            ui.checkbox(&mut self.add_confirm, "I understand, add it");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(self.add_confirm, egui::Button::new("Add")).clicked() {
                    if self.repos.iter().any(|x| x.url == r.url) {
                        self.status = "That address is already in the list.".into();
                    } else {
                        self.repos.push(r.clone());
                        catalog::save_repos(&self.repos);
                        self.add_name.clear();
                        self.add_url.clear();
                        self.status.clear();
                        self.rebuild(ctx, false);
                    }
                    self.pending_add = None;
                }
                if ui.button("Cancel").clicked() {
                    self.pending_add = None;
                }
            });
        });
    }

    /// The question before an app is removed with its installed add-ons: it names them, and a yes removes them first, then
    /// the app, in one job.
    fn remove_dialog(&mut self, ctx: &egui::Context) {
        let Some((idx, id)) = self.confirm_remove.clone() else { return };
        // the list of apps was read again meanwhile, or the add-ons went another way: nothing to ask
        let addons = if self.apps.get(idx).is_some_and(|a| a.id == id) {
            catalog::installed_addons(&self.apps, &self.installed, idx)
        } else {
            vec![]
        };
        if addons.is_empty() {
            self.confirm_remove = None;
            return;
        }
        let name = self.apps[idx].name.clone();
        let theirs: Vec<String> = addons.iter().map(|&i| self.apps[i].name.clone()).collect();
        egui::Window::new(format!("Remove {name}?"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                ui.set_max_width(440.0);
                ui.label(remove_words(&name, &theirs));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Remove").color(self.pal.red)).clicked() {
                        self.confirm_remove = None;
                        self.run_job(ctx, idx, install::Op::Remove);
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_remove = None;
                    }
                });
            });
    }

    /// The question before an app with a caution is installed. Only a click on Install begins it; several wait their turn.
    fn caution_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.cautions.first().cloned() else { return };
        // the list of apps was read again meanwhile, or the app came another way: nothing to ask
        let Some(e) = self.apps.iter().find(|a| a.id == id && !a.caution.is_empty()).filter(|a| !self.installed.has_own(a)).cloned() else {
            self.cautions.remove(0);
            self.bring_the_rest(ctx);
            return;
        };
        egui::Window::new(format!("Install {}?", e.name))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                ui.set_max_width(440.0);
                ui.label(&e.caution);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Install").clicked() {
                        self.cautions.remove(0);
                        self.start_op(ctx, e, install::Op::Install);
                        self.bring_the_rest(ctx);
                    } else if ui.button("Cancel").clicked() {
                        self.cautions.remove(0);
                        self.bring_the_rest(ctx);
                    }
                });
            });
    }
}

/// A rounded rectangle filled with a smooth gradient: a triangle fan whose corner colours come from `color_at`, so the colour
/// changes continuously (no steps) and the corners are properly round.
fn gradient_rounded(painter: &egui::Painter, rect: Rect, radius: f32, color_at: impl Fn(egui::Pos2) -> Color32) {
    let mut pts: Vec<egui::Pos2> = vec![];
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let corners = [
        (rect.right() - r, rect.top() + r, -90.0f32),
        (rect.right() - r, rect.bottom() - r, 0.0),
        (rect.left() + r, rect.bottom() - r, 90.0),
        (rect.left() + r, rect.top() + r, 180.0),
    ];
    for (cx, cy, start) in corners {
        for k in 0..=8 {
            let a = (start + 90.0 * k as f32 / 8.0).to_radians();
            pts.push(pos2(cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(rect.center(), color_at(rect.center()));
    for p in &pts {
        mesh.colored_vertex(*p, color_at(*p));
    }
    for i in 0..pts.len() {
        mesh.add_triangle(0, 1 + i as u32, 1 + ((i + 1) % pts.len()) as u32);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A caution on an amber-tinted panel: what is not reviewed or tested, and what that means. In the text colour, since the grey
/// does not read on the tint (YGG-503).
fn caution_panel(ui: &mut egui::Ui, pal: &Palette, title: &str, body: &str) {
    egui::Frame::new().fill(pal.amber.gamma_multiply(0.18)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong());
            ui.label(body);
        },
    );
}

/// The panel of an app whose name imitates another: `why`, `what` it really is, and its `name` with every character shown. In
/// the text colour, as `caution_panel`.
fn lookalike_panel(ui: &mut egui::Ui, pal: &Palette, why: &str, what: &str, name: &str) {
    egui::Frame::new()
        .fill(pal.amber.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, pal.amber))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Look-alike name").strong().color(pal.amber));
            ui.label(format!("This name may be imitating another app. {why}"));
            ui.label(RichText::new(what).size(12.5));
            ui.label(RichText::new(format!("Its name as written: {name}")).size(12.5));
        });
}

/// `text` cut with an ellipsis to fit `width` points.
fn fit(ui: &egui::Ui, text: &str, size: f32, width: f32, _bold: bool) -> String {
    let font = FontId::proportional(size);
    let fits = |t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x) <= width;
    if fits(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let t: String = chars[..n].iter().collect::<String>() + "\u{2026}";
        if fits(&t) {
            return t;
        }
    }
    "\u{2026}".into()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        theme::apply_accessibility(&ctx);
        self.receive(&ctx);
        chrome::resize_edges(&ctx);
        let dark = theme::system_dark();
        let accent = theme::system_accent();
        theme::apply(&ctx, dark, accent);
        self.pal = theme::palette_for(dark, accent);
        let pal = self.pal;
        // look for updates every half hour while the window is open (and again soon after an install)
        if !self.checking
            && self.last_check.map(|t| t.elapsed() > Duration::from_secs(1800)).unwrap_or(true)
            && self.jobs.iter().all(|j| j.lock().map(|g| !g.status.active()).unwrap_or(true))
        {
            self.auto_check(&ctx);
        }

        // sidebar: search, then the sections
        egui::Panel::left("sections")
            .default_size(220.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(Margin::symmetric(10, 10)))
            .show(ui, |ui| {
                chrome::sidebar_start(ui, &pal);
                ui.add_space(2.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)),
                );
                let r = r.accessible_name("Search");
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.recent.remember(&self.search);
                }
                // recent searches under the empty field while it is in use
                if self.search.trim().is_empty() && !self.recent.items.is_empty() && (r.has_focus() || self.recent_hover) {
                    let mut chosen: Option<String> = None;
                    let mut clear = false;
                    let block = ui
                        .vertical(|ui| {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Recent").size(11.5).color(pal.dim));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    clear = ui
                                        .add(egui::Link::new(RichText::new("Clear").size(11.5).color(pal.accent)))
                                        .accessible_name("Clear the recent searches")
                                        .clicked();
                                });
                            });
                            for q in self.recent.items.iter().take(5) {
                                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                                resp.widget_info(|| button(format!("Search again for {q}")));
                                if resp.hovered() {
                                    ui.painter().rect_filled(rect, CornerRadius::same(6), pal.hover);
                                }
                                ui.painter().text(
                                    rect.left_center() + vec2(10.0, 0.0),
                                    Align2::LEFT_CENTER,
                                    q,
                                    FontId::proportional(13.0),
                                    pal.text,
                                );
                                if resp.clicked() {
                                    chosen = Some(q.clone());
                                }
                            }
                        })
                        .response;
                    self.recent_hover = block.contains_pointer();
                    if clear {
                        self.recent.clear();
                        self.recent_hover = false;
                    }
                    if let Some(q) = chosen {
                        self.search = q;
                        self.recent_hover = false;
                        if self.page != Page::Search {
                            let old = std::mem::replace(&mut self.page, Page::Search);
                            self.history.push(old);
                        }
                    }
                } else {
                    self.recent_hover = false;
                }
                if r.changed() {
                    if self.search.trim().is_empty() {
                        if self.page == Page::Search {
                            self.page = Page::Discover;
                        }
                    } else if self.page != Page::Search {
                        let old = std::mem::replace(&mut self.page, Page::Search);
                        self.history.push(old);
                    }
                }
                ui.add_space(10.0);
                let n_up = self.update_list.len();
                let items: Vec<(&str, Page, Option<usize>)> = vec![
                    ("Discover", Page::Discover, None),
                    ("Create", Page::Tab("Create"), None),
                    ("Work", Page::Tab("Work"), None),
                    ("Play", Page::Tab("Play"), None),
                    ("Develop", Page::Tab("Develop"), None),
                    ("Categories", Page::Categories, None),
                    ("Updates", Page::Updates, if n_up > 0 { Some(n_up) } else { None }),
                    ("Activity", Page::Activity, {
                        let n = self.jobs.iter().filter(|j| j.lock().map(|j| j.status.active()).unwrap_or(false)).count();
                        if n > 0 {
                            Some(n)
                        } else {
                            None
                        }
                    }),
                ];
                for (label, page, badge) in items {
                    let sel = self.page == page || (matches!(page, Page::Tab(t) if matches!(&self.page, Page::Sub(c, _) if c == t)));
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                    side_line(&resp, sel, || badge.map_or(label.into(), |n| format!("{label}, {n}")));
                    if sel {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
                    }
                    ui.painter().text(
                        rect.left_center() + vec2(14.0, 0.0),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(14.0),
                        if sel { pal.accent } else { pal.text },
                    );
                    if let Some(n) = badge {
                        let c = rect.right_center() - vec2(20.0, 0.0);
                        ui.painter().circle_filled(c, 10.0, pal.accent.gamma_multiply(0.9));
                        ui.painter().text(
                            c,
                            Align2::CENTER_CENTER,
                            n.to_string().chars().take(3).collect::<String>(),
                            FontId::proportional(10.5),
                            pal.on_accent(),
                        );
                    }
                    if resp.clicked() {
                        self.search.clear();
                        self.go(page);
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(4.0);
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                    side_line(&resp, self.page == Page::Sources, || "Sources".into());
                    if self.page == Page::Sources {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
                    }
                    ui.painter().text(
                        rect.left_center() + vec2(14.0, 0.0),
                        Align2::LEFT_CENTER,
                        "Sources",
                        FontId::proportional(14.0),
                        pal.dim,
                    );
                    if resp.clicked() {
                        self.go(Page::Sources);
                    }
                    // History sits just above it
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                    let sel = matches!(self.page, Page::History | Page::Carry);
                    side_line(&resp, sel, || "History".into());
                    if sel {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
                    }
                    ui.painter().text(
                        rect.left_center() + vec2(14.0, 0.0),
                        Align2::LEFT_CENTER,
                        "History",
                        FontId::proportional(14.0),
                        pal.dim,
                    );
                    if resp.clicked() {
                        self.go(Page::History);
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin { left: 28, right: 12, top: 6, bottom: 18 }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    let can_back = !self.history.is_empty();
                    let back = ui.add_enabled(can_back, egui::Button::new("\u{2039}").min_size(vec2(30.0, 24.0))).accessible_name("Back");
                    if back.clicked() {
                        if let Some(p) = self.history.pop() {
                            self.page = p;
                        }
                    }
                    if let Some(title) = self.title() {
                        ui.add_space(4.0);
                        // (a long search is cut off, with room left to move the window by)
                        let room = ui.available_width() - chrome::end_width(ui) - 60.0;
                        let words = Rect::from_min_size(pos2(ui.cursor().left(), ui.max_rect().top()), vec2(room.max(0.0), 30.0));
                        chrome::drag_by(ui, words, "title");
                        ui.scope(|ui| {
                            ui.set_max_width(room);
                            ui.add(egui::Label::new(RichText::new(title).size(20.0).strong()).selectable(false).truncate());
                        });
                    }
                    chrome::strip_end(ui, &pal);
                });
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width((ui.available_width() - 20.0).min(1100.0));
                    match self.page.clone() {
                        Page::Discover => self.page_discover(ui, &ctx),
                        Page::Tab(t) => self.page_tab(ui, &ctx, t),
                        Page::Categories => self.page_categories(ui),
                        Page::Sub(cat, sub) => {
                            let list = catalog::in_subcategory(&self.apps, &self.listed(), &cat, &sub);
                            self.page_list(ui, &ctx, list);
                        }
                        Page::Updates => self.page_updates(ui, &ctx),
                        Page::Activity => self.page_activity(ui),
                        Page::History => self.page_history(ui, &ctx),
                        Page::Carry => self.page_carry(ui, &ctx),
                        Page::Detail(i) => self.page_detail(ui, &ctx, i),
                        Page::Publisher(name) => {
                            let list = catalog::by_publisher(&self.apps, &self.listed(), &name);
                            self.page_list(ui, &ctx, list);
                        }
                        Page::Sources => self.page_sources(ui, &ctx),
                        Page::Search => {
                            let list = catalog::search(&self.apps, &self.listed(), &self.search);
                            self.page_list(ui, &ctx, list);
                        }
                    }
                    yggdrasil_ui::focus::follow(ui);
                });
            });
        self.confirm_dialog(&ctx);
        self.remove_dialog(&ctx);
        self.caution_dialog(&ctx);
        chrome::outline(&ctx, &pal);
        yggdrasil_ui::focus::ring(&ctx, &pal);
        if !self.busy.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
        if self.jobs.iter().any(|j| j.lock().map(|j| j.status == install::Status::Running).unwrap_or(false)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(33)); // the bars glide
        }
    }
}

/// An entry's last job: its name, what it did, the commands it ran, what a cancel removes.
type LastCmd = (String, install::Op, Vec<install::Step>, install::Undo);

/// An earlier job's line. Whether what it printed is asked for.
fn kept_line(ui: &mut egui::Ui, pal: &Palette, k: &install::Kept) -> bool {
    let line = ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&k.title).size(13.0));
        ui.label(RichText::new(ago(k.at)).size(12.0).color(pal.dim));
        // (as a whole on the next line: egui makes two controls of one that is broken, and the second has no name)
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.add(egui::Link::new(RichText::new("Show output").size(12.5).color(pal.accent)))
            .accessible_name(format!("Show output, {}", k.title))
            .clicked()
    });
    line.inner
}

/// What a screen reader says of a button that is drawn by hand.
fn button(name: impl Into<String>) -> egui::WidgetInfo {
    egui::WidgetInfo::labeled(egui::Role::Button, true, name.into())
}

/// The same of a page's line in the list at the left, `on` when it is the one that shows.
fn side_line(r: &egui::Response, on: bool, name: impl Fn() -> String) {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tab, true, name()));
    r.ctx.accesskit_node_builder(r.id, |node| node.set_selected(on));
}

/// The first cell of a line, as wide as in the lines around it, its text at the left (`add_sized` centres it).
fn cell(ui: &mut egui::Ui, size: [f32; 2], text: impl Into<egui::WidgetText>) {
    ui.allocate_ui_with_layout(size.into(), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size.into());
        ui.add(egui::Label::new(text).truncate());
    });
}

/// The first line of a job's card.
fn card_head(j: &install::Job) -> String {
    match &j.status {
        install::Status::Queued => format!("{}: waiting its turn", j.title),
        // an install on a system without package lists begins with the whole system's update (`install::steps`)
        install::Status::Running if j.full_update() && j.op != install::Op::UpdateAll => match j.cut {
            true => "Updating the system".into(),
            false => format!("Updating the system first, then {} {}", j.op.verb().to_lowercase(), j.title),
        },
        install::Status::Running if j.op == install::Op::UpdateAll => "Updating everything".into(),
        install::Status::Running => format!("{} {}", j.op.verb(), j.title),
        install::Status::Done => format!("{} {}", j.title, j.op.done()),
        // some of it is gone: the line below says what (YGG-407)
        install::Status::Failed(_) if j.names.partly() => format!("{} were only partly removed", j.title),
        install::Status::Failed(_) if j.cut && j.op == install::Op::UpdateAll => "The update was cut off".into(),
        install::Status::Failed(_) if j.cut => format!("{} {} was cut off", j.op.verb(), j.title),
        install::Status::Failed(_) => format!("{} could not be {}", j.title, j.op.done()),
        install::Status::Cancelled if j.op == install::Op::UpdateAll => "The update was canceled".into(),
        install::Status::Cancelled => format!("{} was canceled", j.title),
    }
}

/// What a stalled step's card says: how long it has printed nothing, and what can be done.
fn stalled_text(quiet: std::time::Duration, full_update: bool) -> String {
    let min = quiet.as_secs() / 60;
    let what = if full_update {
        "it may still be working; if the internet dropped, it may never go on"
    } else {
        "Retry runs it again, Cancel stops it"
    };
    format!("Stalled: nothing new for {min} minutes; {what}")
}

/// What the question before removing an app with installed add-ons says: their names, and the order.
fn remove_words(name: &str, addons: &[String]) -> String {
    if addons.is_empty() {
        return format!("{name} will be removed.");
    }
    let (list, several) = install::listed(addons);
    let (n, they) = if several { ("add-ons", "They are") } else { ("an add-on", "It is") };
    format!("{name} has {n} installed: {list}. {they} removed first, then {name}.")
}

/// "just now", "5 minutes ago", "3 hours ago", "2 days ago" for a time in seconds since 1970.
fn ago(at: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(at);
    let s = (now - at).max(0);
    let (n, unit) = match s {
        0..=59 => return "just now".into(),
        60..=3599 => (s / 60, "minute"),
        3600..=86_399 => (s / 3600, "hour"),
        _ => (s / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// The line at the top of Updates: what a full update takes, and how many it holds back (listed below the rest, YGG-224);
/// a list that is not the update servers' own says why, and never that everything is up to date (YGG-497), and so does one
/// without the AUR's word on the apps that came from it (`aur`: why; YGG-542).
fn updates_line(n: usize, held: usize, asked: Option<yggdrasil_updates::Asked>, aur: Option<&str>) -> String {
    let Some(asked) = asked else { return "Not checked yet.".to_string() };
    let s = |k: usize| if k == 1 { "" } else { "s" };
    let why: Vec<String> = asked.note().map(str::to_string).into_iter().chain(aur.map(install::aur_unchecked)).collect();
    let unsure = !why.is_empty();
    let line = match (n, held) {
        (0, 0) if unsure => "No updates known.".to_string(),
        (0, h) if unsure => format!("No updates known; {h} package{} held back, below.", s(h)),
        (n, h) if h > 0 && unsure => format!("{n} package{} can be updated; {h} held back, below.", s(n)),
        (0, 0) => "Everything is up to date.".to_string(),
        (0, h) => format!("Nothing to update; {h} package{} held back (below).", s(h)),
        (n, 0) => format!("{n} package{} can be updated.", s(n)),
        (n, h) => format!("{n} package{} can be updated; {h} held back (below).", s(n)),
    };
    if unsure {
        format!("{} ({}).", line.trim_end_matches('.'), why.join("; "))
    } else {
        line
    }
}

/// The button of Updates, by how many packages can be updated and how many joined the operating system: both are one full
/// update, which installs the new ones after it.
fn update_button(updates: usize, joined: usize) -> Option<&'static str> {
    match (updates, joined) {
        (0, 0) => None,
        (0, _) => Some("Install what is new"),
        _ => Some("Update all"),
    }
}

/// What is part of the operating system and this computer does not have, a line each.
fn joined_list(ui: &mut egui::Ui, pal: &Palette, joined: &[catalog::Joined]) {
    let what = format!(
        "These belong to {} and this computer does not have them. The next update installs them too; one that you remove afterwards \
         stays away.",
        catalog::system_name()
    );
    ui.label(RichText::new(what).size(12.5).color(pal.dim));
    ui.add_space(4.0);
    for p in joined {
        ui.horizontal(|ui| {
            cell(ui, [260.0, 20.0], RichText::new(&p.name).size(13.0));
            ui.add(egui::Label::new(RichText::new(&p.line).size(12.0).color(pal.dim)).truncate());
        });
    }
}

/// Tells the desktop.
#[cfg(not(test))]
fn notify(text: &str) {
    let _ = std::process::Command::new("notify-send").args(["-a", "Agora", "-i", "agora", text]).status();
}

/// In the tests: kept for them, and the desktop they run on is told nothing.
#[cfg(test)]
fn notify(text: &str) {
    tests::TOLD.lock().unwrap().push(text.to_string());
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 480.0])
            .with_title("Agora")
            .with_app_id("agora")
            .with_decorations(false),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        "Agora",
        options,
        Box::new(|cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx)))
        }),
    )
}

/// The history file's word with its first letter a capital: read as written, it may be empty or start with a letter of more
/// than one byte (YGG-404).
fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The desktop id an app is started by (its catalog `launch`, else its id), when a menu entry of that name is installed. An
/// add-on is started only by what it names: without `launch` it has nothing to pin.
fn desktop_id(e: &Entry) -> Option<String> {
    if e.launch.is_empty() && !e.addon_of.is_empty() {
        return None;
    }
    let id = if e.launch.is_empty() { e.id.clone() } else { e.launch.clone() };
    let id = id.trim_end_matches(".desktop").to_string();
    let data = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")));
    let mut dirs: Vec<std::path::PathBuf> = data.split(':').filter(|d| !d.is_empty()).map(std::path::PathBuf::from).collect();
    dirs.extend(home);
    dirs.push("/var/lib/flatpak/exports/share".into());
    dirs.iter().any(|d| d.join("applications").join(format!("{id}.desktop")).is_file()).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::egui;

    /// YGG-503: every text on Agora's amber-tinted panels reads at 4.5:1 on the tint as drawn over the page, in both styles.
    #[test]
    fn the_amber_panels_read_in_both_styles() {
        use super::*;
        for (dark, lines) in [(true, 2), (true, 4), (false, 2), (false, 4)] {
            let pal = theme::palette_with(dark, None, false);
            let ctx = egui::Context::default();
            theme::apply(&ctx, dark, None);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| match lines {
                2 => caution_panel(ui, &pal, "Not reviewed", "Look at where it comes from"),
                _ => lookalike_panel(ui, &pal, "A letter is Cyrillic.", "What it really is: an app.", "Steam"),
            });
            out.textures_delta.clear();
            let tint = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) => Some(r.fill),
                _ => None,
            });
            let back = pal.bg.blend(tint.expect("the panel's fill"));
            let mut read = 0;
            for s in &out.shapes {
                let egui::Shape::Text(t) = &s.shape else { continue };
                // a text with no colour of its own is drawn in the fallback: the style's text colour
                let own = t.galley.job.sections[0].format.color;
                let r = theme::contrast(if own == Color32::PLACEHOLDER { t.fallback_color } else { own }, back);
                assert!(r >= 4.5, "dark {dark}, {:?}: {r:.2}:1", t.galley.text());
                read += 1;
            }
            assert_eq!(read, lines, "dark {dark}: every text checked");
        }
    }

    #[test]
    fn a_history_line_starts_with_a_capital_whatever_its_first_letter() {
        // the history file is read as written: an empty or a multi-byte first letter once panicked the page (YGG-404)
        assert_eq!(super::capitalized("installed"), "Installed");
        assert_eq!(super::capitalized(""), "");
        assert_eq!(super::capitalized("éteint"), "Éteint");
        assert_eq!(super::capitalized("ß"), "SS");
    }

    #[test]
    fn a_stalled_step_and_an_earlier_job_are_said_in_plain_words() {
        let q = std::time::Duration::from_secs(5 * 60 + 10);
        assert_eq!(super::stalled_text(q, false), "Stalled: nothing new for 5 minutes; Retry runs it again, Cancel stops it");
        assert!(super::stalled_text(q, true).contains("may still be working"));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        assert_eq!(super::ago(now), "just now");
        assert_eq!(super::ago(now - 60), "1 minute ago");
        assert_eq!(super::ago(now - 3 * 3600), "3 hours ago");
        assert_eq!(super::ago(now - 2 * 86_400), "2 days ago");
    }

    /// YGG-402: the question before an app goes with its add-ons names each of them and says the order.
    #[test]
    fn removing_an_app_with_add_ons_names_them() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            super::remove_words("Sarina", &v(&["Tarot"])),
            "Sarina has an add-on installed: Tarot. It is removed first, then Sarina."
        );
        assert_eq!(
            super::remove_words("Sarina", &v(&["Tarot", "Ciphers", "Hardware bench"])),
            "Sarina has add-ons installed: Tarot, Ciphers and Hardware bench. They are removed first, then Sarina."
        );
        assert_eq!(super::remove_words("Krita", &[]), "Krita will be removed.");
    }

    /// YGG-407: the card of a removal that took the add-ons and not the app does not say that the add-ons could not be removed.
    #[test]
    fn a_partly_done_removals_card_says_so() {
        use super::install::{queued, Names, Op, Status};
        let job = queued("card-head", "Sarina and its add-ons", Op::Remove);
        let mut j = job.lock().unwrap();
        j.status = Status::Failed("it stopped with an error (code 3)".into());
        j.names = Names { left: vec![vec!["Tarot".into()], vec!["Sarina".into()]], gone: vec![] };
        assert_eq!(super::card_head(&j), "Sarina and its add-ons could not be removed", "nothing is gone");
        j.names = Names { left: vec![vec!["Sarina".into()]], gone: vec!["Tarot".into()] };
        assert_eq!(super::card_head(&j), "Sarina and its add-ons were only partly removed");
    }

    /// YGG-353: what joined the operating system is offered with the updates and without any.
    #[test]
    fn what_joined_the_system_is_offered_with_and_without_updates() {
        assert_eq!(super::update_button(0, 0), None);
        assert_eq!(super::update_button(3, 0), Some("Update all"));
        assert_eq!(super::update_button(3, 1), Some("Update all"));
        assert_eq!(super::update_button(0, 1), Some("Install what is new"));
    }

    /// What `notify` was given.
    pub static TOLD: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);

    /// An Agora before anything was read, on a system whose last update left nothing to do.
    fn bare() -> super::App {
        super::App { after: super::after::tests::after(None, false), ..super::App::bare(super::theme::palette_with(true, None, false)) }
    }

    /// An Agora that looked for updates and found that these packages joined the operating system.
    fn found(joined: &[(&str, &str, &str)]) -> super::App {
        use super::*;
        let joined =
            joined.iter().map(|(p, name, line)| catalog::Joined { package: (*p).into(), name: (*name).into(), line: (*line).into() });
        let mut app = bare();
        app.tx.send(Msg::Updates(catalog::Found { joined: joined.collect(), ..Default::default() })).unwrap();
        app.receive(&egui::Context::default());
        app
    }

    /// One frame of the Updates page, 700 wide: its texts, with where each is and whether it was cut.
    fn updates_page(ctx: &egui::Context, app: &mut super::App, events: Vec<egui::Event>) -> Vec<(String, egui::Rect, bool)> {
        frame(ctx, events, |ui| app.page_updates(ui, ctx))
    }

    fn frame(ctx: &egui::Context, events: Vec<egui::Event>, draw: impl FnMut(&mut egui::Ui)) -> Vec<(String, egui::Rect, bool)> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 500.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut out = ctx.run_ui(input, draw);
        out.textures_delta.clear();
        let texts = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect(), t.galley.elided)),
            _ => None,
        });
        texts.collect()
    }

    /// YGG-353: the Updates page lists what a look for updates found to have joined the operating system, a line each, cut
    /// where the page ends.
    #[test]
    fn what_joined_the_system_is_listed_a_line_each() {
        let long = "a description of many words ".repeat(20);
        let mut app = found(&[("notes-git", "Notes", "Text in tabs"), ("libexample", "libexample", &long)]);
        let texts = updates_page(&egui::Context::default(), &mut app, vec![]);
        assert!(texts.iter().all(|(_, at, _)| at.right() <= 700.0), "nothing past the page's edge");
        let head = format!("New in {}", super::catalog::system_name());
        let group = texts.iter().position(|(t, ..)| *t == head).expect("the group's head");
        let lines: Vec<_> = texts[group + 2..].iter().map(|(t, _, cut)| (t.as_str(), *cut)).collect();
        assert_eq!(lines, [("Notes", false), ("Text in tabs", false), ("libexample", false), (long.as_str(), true)]);
    }

    /// YGG-540: what the last update left to do stands above the updates, and not while an update runs, which may be the repair.
    #[test]
    fn what_an_update_left_to_do_stands_at_the_top() {
        use super::*;
        let mut app = found(&[("notes-git", "Notes", "Text in tabs")]);
        app.after = after::tests::after(Some(("run0 made-up repair", true)), true);
        let shows = |app: &mut App| {
            let texts = updates_page(&egui::Context::default(), app, vec![]);
            let at = |text: &str| texts.iter().find(|(t, ..)| t == text).map(|(_, at, _)| at.top());
            (at("run0 made-up repair"), at("Restart to finish the update"), at("Notes").expect("the list below"))
        };
        let (repair, restart, list) = shows(&mut app);
        assert!(repair.unwrap() < restart.unwrap() && restart.unwrap() < list);
        let update = install::queued("*update*", "All updates", install::Op::UpdateAll);
        update.lock().unwrap().status = install::Status::Running;
        app.jobs.push(update.clone());
        let (repair, restart, _) = shows(&mut app);
        assert_eq!((repair, restart), (None, None));
        update.lock().unwrap().status = install::Status::Done;
        assert!(shows(&mut app).1.is_some(), "and again when it is over");
    }

    /// The line under the heading may be wider than the page: the button stays in sight all the same.
    #[test]
    fn the_restart_button_is_on_a_narrow_page() {
        use super::*;
        let mut app = found(&[]);
        app.after = after::tests::after(Some(("run0 made-up repair", true)), true);
        app.aur_silent = Some("it did not answer, and why that is so takes quite a few words more than fit there".into());
        let texts = updates_page(&egui::Context::default(), &mut app, vec![]);
        let at = texts.iter().find(|(t, ..)| t == "Restart").expect("the button").1;
        assert!(at.right() <= 700.0, "{at:?}");
    }

    /// YGG-540: the page looks for it itself, again and again while it is there. (In a program of its own, whose files are made up.)
    #[test]
    fn the_updates_page_looks_for_what_an_update_left_to_do() {
        use super::*;
        let texts =
            |app: &mut App, ctx: &egui::Context| -> Vec<String> { updates_page(ctx, app, vec![]).into_iter().map(|(t, ..)| t).collect() };
        if let Some(root) = std::env::var_os("YGGDRASIL_RESTART_ROOT").map(std::path::PathBuf::from) {
            let (mark, note, lock) = ("run/labyrinth-kernel-replaced", "note.json", "var/lib/pacman/db.lck");
            let write = |f: &str, text: &str| std::fs::write(root.join(f), text).unwrap();
            let mut app = App::bare(theme::palette_with(true, None, false));
            let ctx = egui::Context::default();
            let shows = |app: &mut App, text: &str| {
                app.after.look_anew();
                texts(app, &ctx).iter().any(|t| t == text)
            };
            write(mark, "7.3.8-1-made-up\n");
            assert!(shows(&mut app, "Restart to finish the update"));
            write(lock, "");
            assert!(!shows(&mut app, "Restart to finish the update"), "pacman is at work");
            std::fs::remove_file(root.join(lock)).unwrap();
            let job = again::Note::take(&again::Place { state: yggdrasil_conf::restart::agora(), ..again::Place::here() }, "1");
            assert!(job.is_some() && !shows(&mut app, "Restart to finish the update"), "a job of Agora's runs");
            drop(job);
            // what is on the page is young, and it looks all the same when the window gets the focus and when a job has ended
            let restart = |texts: Vec<(String, egui::Rect, bool)>| texts.iter().any(|(t, ..)| t == "Restart to finish the update");
            app.after = after::tests::after(None, false);
            assert!(!restart(updates_page(&ctx, &mut app, vec![])));
            assert!(restart(updates_page(&ctx, &mut app, vec![egui::Event::WindowFocused(true)])));
            app.after = after::tests::after(None, false);
            app.tx.send(Msg::Finished("*update*".into())).unwrap();
            app.receive(&ctx);
            assert!(restart(updates_page(&ctx, &mut app, vec![])));
            write(note, r#"{"title": "Made-up title", "text": "What happened.", "command": "run0 made-up repair"}"#);
            assert!(shows(&mut app, "run0 made-up repair"));
            assert!(!shows(&mut app, "Restart to finish the update"));
            std::fs::remove_file(root.join(note)).unwrap();
            assert!(!shows(&mut app, "run0 made-up repair") && shows(&mut app, "Restart to finish the update"));
            // Restart asks the panel, and no window waits for its answer. This one says no, so the programs are asked to close
            assert_eq!(std::env::var_os("PATH").unwrap(), root.join("bin"));
            let at = updates_page(&ctx, &mut app, vec![]).iter().find(|(t, ..)| t == "Restart").expect("the button").1.center();
            let button = |pressed| {
                let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
                vec![egui::Event::PointerButton { pos: at, button, pressed, modifiers }]
            };
            for events in [vec![egui::Event::PointerMoved(at)], button(true), button(false)] {
                updates_page(&ctx, &mut app, events);
            }
            let asked = || std::fs::read_to_string(root.join("asked")).unwrap_or_default();
            assert!(!asked().contains("no"), "the window waited for the panel");
            write("go", "");
            let end = Instant::now() + Duration::from_secs(60);
            while !asked().contains("reboot") && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(asked(), "restart\nno\nreboot\n");
            std::fs::remove_file(root.join(mark)).unwrap();
            assert!(!shows(&mut app, "Restart to finish the update"));
            return;
        }
        let root = std::env::temp_dir().join(format!("agora-left-to-do-{}", std::process::id()));
        for d in ["run", "var/lib/pacman", "bin"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let stand_in = |name: &str, more: &str| {
            let (file, asked) = (root.join("bin").join(name), root.join("asked"));
            std::fs::write(&file, format!("#!/bin/sh\nexec >> '{}'\necho \"$*\"\n{more}", asked.display())).unwrap();
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        };
        // (it waits until it may answer, for a minute at most)
        let go = root.join("go");
        let answer =
            format!("n=0\nwhile [ ! -e '{}' ] && [ $((n += 1)) -lt 1200 ]; do /usr/bin/sleep 0.05; done\necho no\nexit 1\n", go.display());
        stand_in("yggdrasil-panelctl", &answer);
        stand_in("yggdrasil-logout", "");
        let mut agora = std::process::Command::new(std::env::current_exe().unwrap());
        agora.args(["--exact", "tests::the_updates_page_looks_for_what_an_update_left_to_do"]);
        agora.env("YGGDRASIL_RESTART_ROOT", &root).env("YGGDRASIL_HOLD_NOTE", root.join("note.json")).env("XDG_STATE_HOME", &root);
        agora.env("PATH", root.join("bin"));
        let out = agora.output().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    }

    /// YGG-353: the page's button runs one job: the full update, then what joined the operating system.
    #[test]
    fn the_updates_button_installs_what_joined_the_system_too() {
        use super::*;
        let mut app = found(&[("notes-git", "Notes", "Text in tabs")]);
        // another job runs, so the press only puts the update in line behind it
        let other = install::queued("other", "Other", install::Op::Install);
        other.lock().unwrap().status = install::Status::Running;
        app.jobs.push(other);
        let ctx = egui::Context::default();
        let at = updates_page(&ctx, &mut app, vec![]).iter().find(|(t, ..)| t == "Install what is new").expect("the button").1.center();
        let button = |pressed| {
            let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
            vec![egui::Event::PointerButton { pos: at, button, pressed, modifiers }]
        };
        for events in [vec![egui::Event::PointerMoved(at)], button(true), button(false)] {
            updates_page(&ctx, &mut app, events);
        }
        let steps = app.queue.next(&[]).expect("the update waits its turn").steps;
        assert_eq!(steps, install::update_steps(vec!["notes-git".into()], vec![]));
    }

    /// YGG-542: after an update whose AUR part could not be done the button begins with that part, as long as nothing else waits:
    /// an update from the repositories, or something new in the operating system, comes first as ever.
    #[test]
    fn the_button_begins_with_what_the_last_press_left() {
        use super::*;
        let update = |name: &str, aur: bool| catalog::Update { name: name.into(), aur, ..Default::default() };
        let mut app = found(&[]);
        app.update_list = vec![update("mesa", false), update("spotify", true)];
        let all = install::update_steps(vec![], vec!["spotify".into()]);
        assert_eq!(app.update_steps(), all);
        let job = install::queued("*update*", "All updates", install::Op::UpdateAll);
        app.last_cmd.insert("*update*".into(), ("All updates".into(), install::Op::UpdateAll, all.clone(), Default::default()));
        {
            let mut j = job.lock().unwrap();
            (j.status, j.step, j.aur_left) = (install::Status::Done, 2, true);
        }
        app.jobs.push(job.clone());
        assert_eq!(app.update_steps(), all, "mesa still waits by the list");
        app.update_list.remove(0);
        assert_eq!(app.update_steps(), all[2..]);
        app.checking = true;
        assert_eq!(app.update_steps(), all, "the list is not known yet");
        app.checking = false;
        app.joined = vec![catalog::Joined { package: "notes-git".into(), name: "Notes".into(), line: String::new() }];
        assert_eq!(app.update_steps(), install::update_steps(vec!["notes-git".into()], vec!["spotify".into()]));
        app.joined.clear();
        job.lock().unwrap().aur_left = false;
        assert_eq!(app.update_steps(), all, "the last one did all of it");
    }

    /// YGG-542: a package that takes an old one's place is one line of the page: its name, and that it replaces the old one. It counts,
    /// and an AUR that did not answer is said above.
    #[test]
    fn a_package_that_replaces_another_is_one_line() {
        use super::*;
        let mut app = bare();
        let (old, new) = ("1.0-1".to_string(), "1.1-1".to_string());
        let saga = catalog::Update { name: "saga-git".into(), old, new, replaces: vec!["notes".into()], ..Default::default() };
        let silent = Some("it did not answer".to_string());
        app.tx.send(Msg::Updates(catalog::Found { updates: vec![saga], aur_silent: silent, ..Default::default() })).unwrap();
        app.receive(&egui::Context::default());
        assert!(app.installed.updates.is_empty(), "its own page has no UPDATE: it alone would not take the old one away");
        let texts: Vec<String> = updates_page(&egui::Context::default(), &mut app, vec![]).into_iter().map(|(t, ..)| t).collect();
        let has = |what: &str| texts.iter().filter(|t| *t == what).count();
        assert_eq!(has("1 package can be updated (the apps from the AUR could not be checked: it did not answer)."), 1, "{texts:?}");
        assert_eq!((has("saga-git"), has("1.0-1 -> 1.1-1, replaces notes"), has("Update all")), (1, 1, 1), "{texts:?}");
    }

    /// YGG-745: an update that closes a security hole stands above the others with what was wrong, and in the whole list too.
    #[test]
    fn updates_that_close_a_hole_come_first_and_say_what_it_was() {
        use super::*;
        let mut app = bare();
        let of = |name: &str| catalog::Update { name: name.into(), old: "1-1".into(), new: "2-1".into(), ..Default::default() };
        app.tx.send(Msg::Updates(catalog::Found { updates: vec![of("abc"), of("notes-git")], ..Default::default() })).unwrap();
        app.receive(&egui::Context::default());
        let page = |app: &mut App| updates_page(&egui::Context::default(), app, vec![]);
        assert!(!page(&mut app).iter().any(|(t, ..)| t == "Security fixes"));
        let long = "Any program could read the notes, and this sentence goes on for longer than the page is wide, so it has a second line";
        let hole = |name: &str| holes::Hole { name: "LSB-2027-001".into(), what: long.into(), severity: name.into() };
        // the second is of an update that is no longer in the list
        let holes = [("notes-git", hole("high")), ("gone", hole("low"))].map(|(p, h)| (p.to_string(), vec![h]));
        app.tx.send(Msg::Holes(holes.into())).unwrap();
        app.receive(&egui::Context::default());
        let texts = page(&mut app);
        let from = texts.iter().position(|(t, ..)| t == "Security fixes").expect("the group's head");
        let words: Vec<&str> = texts[from + 1..].iter().map(|(t, ..)| t.as_str()).collect();
        let line = format!("{long} (high, LSB-2027-001)");
        let (change, all) = ("1-1 -> 2-1", "All updates");
        assert_eq!(words, ["notes-git", change, &line, all, "abc", change, "notes-git", change]);
        let (_, at, cut) = &texts[from + 3];
        assert!(at.right() <= 700.0 && at.height() > 24.0 && !cut, "{at:?}");
    }

    /// YGG-562: the names in the list of packages begin at one left edge, and what changes stands in one column beside them.
    #[test]
    fn the_names_of_the_packages_begin_at_the_left() {
        use super::*;
        let mut app = bare();
        let names = ["cef", "adwaita-icon-theme-legacy", &"a-name-that-is-far-too-long-for-its-column-".repeat(3)];
        let of = |name: &str| catalog::Update { name: name.into(), old: "1-1".into(), new: "2-1".into(), ..Default::default() };
        app.tx.send(Msg::Updates(catalog::Found { updates: names.map(of).into(), ..Default::default() })).unwrap();
        app.receive(&egui::Context::default());
        let texts = updates_page(&egui::Context::default(), &mut app, vec![]);
        let left = |what: &str| texts.iter().filter(|(t, ..)| t == what).map(|(_, at, _)| at.left().round()).collect::<Vec<_>>();
        let all: Vec<f32> = names.iter().flat_map(|n| left(n)).collect();
        assert_eq!((all.len(), all.iter().all(|x| *x == all[0])), (3, true), "{texts:?}");
        let changes = left("1-1 -> 2-1");
        assert_eq!((changes.len(), changes.iter().all(|x| *x == changes[0])), (3, true), "{texts:?}");
        assert!(changes[0] >= all[0] + 260.0);
    }

    /// YGG-562: the card of a whole update says so, and not "Updating All updates".
    #[test]
    fn the_card_of_a_whole_update_reads_like_a_sentence() {
        use super::*;
        use install::{Op, Status};
        let head = |op: Op, title: &str, status: Status| {
            let job = install::queued("x", title, op);
            let mut j = job.lock().unwrap();
            j.status = status;
            card_head(&j)
        };
        assert_eq!(head(Op::UpdateAll, "All updates", Status::Running), "Updating everything");
        assert_eq!(head(Op::UpdateAll, "All updates", Status::Cancelled), "The update was canceled");
        assert_eq!(head(Op::Install, "Vivaldi", Status::Running), "Installing Vivaldi");
        assert_eq!(head(Op::Install, "Vivaldi", Status::Cancelled), "Vivaldi was canceled");
    }

    /// YGG-542: the number beside Updates in the sidebar is the page's own, with a package that replaces another in it.
    #[test]
    fn the_sidebars_number_is_the_pages() {
        use super::*;
        let mut app = bare();
        let of = |name: &str, replaces: &[&str]| catalog::Update {
            name: name.into(),
            old: "1-1".into(),
            new: "2-1".into(),
            replaces: replaces.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        };
        let updates = vec![of("mesa", &[]), of("saga-git", &["notes"])];
        app.tx.send(Msg::Updates(catalog::Found { updates, ..Default::default() })).unwrap();
        let ctx = egui::Context::default();
        app.receive(&ctx);
        let texts = frame(&ctx, vec![], |ui| eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest()));
        let numbers: Vec<&str> = texts.iter().map(|(t, ..)| t.as_str()).filter(|t| t.parse::<usize>().is_ok()).collect();
        assert_eq!(numbers, ["2"], "{texts:?}");
    }

    /// YGG-542: an install that begins with the full update (a system without package lists) has no Cancel while that runs, as
    /// Update all has none: pacman stopped half-way leaves the system half updated. The app's own step has it. The card says that
    /// the system is updated first.
    #[test]
    fn the_card_offers_no_cancel_while_the_system_is_updated() {
        use super::*;
        use install::Op::{Install, Remove, UpdateAll};
        let cancel = |op: install::Op, steps: usize, step: usize| {
            let job = install::queued("app", "App", op);
            let mut j = job.lock().unwrap();
            (j.status, j.shares, j.step) = (install::Status::Running, vec![true; steps], step);
            let mut app = bare();
            let texts = frame(&egui::Context::default(), vec![], |ui| app.progress_card(ui, &j));
            let head = "Updating the system first, then installing App";
            assert_eq!(texts.iter().any(|(t, ..)| t == head), op == Install && (steps, step) == (2, 0), "{texts:?}");
            // the Agora that would have gone on with the app is gone (YGG-546)
            j.cut = true;
            app.last_cmd.insert("app".into(), ("App".into(), op, vec![], Default::default()));
            let texts = frame(&egui::Context::default(), vec![], |ui| app.progress_card(ui, &j));
            assert!(texts.iter().all(|(t, ..)| t != head && t != "Retry"), "{texts:?}");
            texts.iter().any(|(t, ..)| t == "Cancel")
        };
        assert_eq!([cancel(Install, 2, 0), cancel(UpdateAll, 3, 0), cancel(UpdateAll, 3, 2)], [false; 3]);
        assert_eq!([cancel(Install, 1, 0), cancel(Install, 2, 1), cancel(Remove, 2, 0)], [true; 3]);
    }

    /// YGG-353: what an update could not install of it is on its card and in the notification of its end.
    #[test]
    fn what_could_not_be_installed_is_said_on_the_card_and_to_the_desktop() {
        use super::*;
        let note = "not all that is new in OS could be installed: Limbo (conflicting files)";
        let mut app = bare();
        let ctx = egui::Context::default();
        let job = install::queued("*update*", "The tests' updates", install::Op::UpdateAll);
        job.lock().unwrap().note = note.into();
        app.launch(&ctx, install::Pending { job: job.clone(), steps: vec![("true".into(), vec![])], undo: Default::default() });
        app.jobs.push(job);
        // sent once the desktop was told
        assert!(matches!(app.rx.recv_timeout(Duration::from_secs(5)), Ok(Msg::Finished(_))));
        assert!(TOLD.lock().unwrap().contains(&format!("The tests' updates completed, but {note}")));
        let texts = updates_page(&ctx, &mut app, vec![]);
        assert!(texts.iter().any(|(t, ..)| *t == format!("The update is done, but {note}")), "{texts:?}");
    }

    /// YGG-546: the card of a job that was cut off says so and offers a Retry, which runs what was left; a job that failed by
    /// itself has none.
    #[test]
    fn a_job_that_was_cut_off_can_be_run_again_from_its_card() {
        use super::*;
        use install::{Op, Status};
        let ctx = egui::Context::default();
        let app = |op: Op, status: Status, cut: bool| {
            let mut app = bare();
            let job = install::queued("x", "Krita", op);
            {
                let mut j = job.lock().unwrap();
                (j.status, j.cut, j.step) = (status, cut, 1);
                j.note = "Agora was closed before the apps from the AUR were updated".into();
            }
            app.jobs.push(job);
            // the first step would fail; it was done
            let steps = ["false", "true"].map(|prog| (prog.to_string(), vec![])).to_vec();
            app.last_cmd.insert("x".into(), ("Krita".into(), op, steps, Default::default()));
            app
        };
        let card = |app: &mut App, events| frame(&ctx, events, |ui| app.page_activity(ui));
        let why = || Status::Failed("Agora was closed before it was done".into());
        for (op, status, cut, says) in [
            (Op::Install, why(), true, ["Installing Krita was cut off", "Agora was closed before it was done"]),
            (Op::Remove, why(), true, ["Removing Krita was cut off", "Agora was closed before it was done"]),
            (Op::UpdateAll, why(), true, ["The update was cut off", "Agora was closed before it was done"]),
            (
                Op::UpdateAll,
                Status::Done,
                true,
                ["Krita completed", "The update is done, but Agora was closed before the apps from the AUR were updated"],
            ),
            (Op::Install, Status::Failed("no".into()), false, ["Krita could not be installed", "no"]),
        ] {
            let texts = card(&mut app(op, status.clone(), cut), vec![]);
            let has = |text: &str| texts.iter().any(|(t, ..)| t == text);
            assert!(says.iter().all(|text| has(text)), "{texts:?}");
            assert_eq!((has("Retry"), has("Cancel")), (cut, false), "{op:?} {status:?}");
        }
        let mut app = app(Op::Remove, why(), true);
        let at = card(&mut app, vec![]).iter().find(|(t, ..)| t == "Retry").unwrap().1.center();
        let button = |pressed| {
            let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
            vec![egui::Event::PointerButton { pos: at, button, pressed, modifiers }]
        };
        for events in [vec![egui::Event::PointerMoved(at)], button(true), button(false)] {
            card(&mut app, events);
        }
        assert!(matches!(app.rx.recv_timeout(Duration::from_secs(5)), Ok(Msg::Finished(_))), "it ran");
        assert_eq!((app.jobs.len(), app.job_snapshot("x").unwrap().status), (1, Status::Done), "the step that was left");
    }

    /// YGG-546: where no note says what a job is, its packages do, and they can be many: they leave the buttons their room.
    #[test]
    fn a_cards_title_leaves_room_for_its_buttons() {
        use super::*;
        let mut app = bare();
        let names = ["openrazer-daemon", "openrazer-driver-dkms", "python-openrazer", "dkms", "linux-headers", "linux-lts-headers"];
        let job = install::queued("1-1", "", install::Op::Install);
        job.lock().unwrap().status = install::Status::Running;
        app.jobs.push(job.clone());
        app.last_cmd.insert("1-1".into(), (String::new(), install::Op::Install, vec![], install::Undo::default()));
        // (one letter more at a time: the last title that has room beside them, and the first one that has none, are both there)
        let (ctx, all) = (egui::Context::default(), names.join(", "));
        for (end, quiet) in (1..=all.len()).flat_map(|end| [(end, false), (end, true)]) {
            {
                let mut g = job.lock().unwrap();
                g.title = all[..end].into();
                // a job that says nothing any more has a Retry too
                g.heard = Instant::now() - if quiet { install::STALL } else { Duration::ZERO };
            }
            let mut texts = frame(&ctx, vec![], |ui| app.page_activity(ui));
            texts.truncate(texts.iter().position(|(t, ..)| t == "Earlier jobs").unwrap_or(texts.len()));
            assert!(texts.iter().all(|(_, at, _)| at.right() <= 700.0), "{texts:?}");
            for (n, (a, at, _)) in texts.iter().enumerate() {
                assert!(texts[n + 1..].iter().all(|(_, other, _)| !at.intersects(*other)), "{a} is written over another: {texts:?}");
            }
            assert_eq!(["Cancel", "Retry"].map(|w| texts.iter().any(|(t, ..)| t == w)), [true, quiet]);
        }
    }

    /// YGG-546: a job that ended with a long sentence keeps its "Show output" inside the window.
    #[test]
    fn the_list_of_earlier_jobs_stays_inside_the_window() {
        use super::*;
        let job = install::queued("long", "All updates", install::Op::UpdateAll);
        {
            let mut j = job.lock().unwrap();
            j.status = install::Status::Done;
            j.note = "Agora was closed before what is new in the system was installed and the apps from the AUR were updated".into();
        }
        // the newest of what the other tests keep there too
        let (dir, at) = (install::jobs_dir(), 1 << 40);
        install::keep_output(&job.lock().unwrap(), &dir, at);
        let mut app = bare();
        let texts = frame(&egui::Context::default(), vec![], |ui| app.page_activity(ui));
        std::fs::remove_file(dir.join(format!("{at}-long.log"))).unwrap();
        assert!(texts.iter().any(|(t, ..)| t.starts_with("All updates (updating), finished, but Agora was closed")), "{texts:?}");
        assert!(texts.iter().all(|(_, at, _)| at.right() <= 700.0), "{texts:?}");
    }

    /// YGG-546: what an Agora left at work is a job of the next one: another waits for it, its end is told and is in the history.
    /// What Settings asked the helper for is shown and no more.
    #[test]
    fn what_an_agora_left_is_a_job_of_the_next_one() {
        use super::*;
        use again::tests::{cancel, step, World, INSTALL};
        use install::{Op, Status};
        let (w, ctx) = (World::new("window"), egui::Context::default());
        let id = format!("krita-{}", std::process::id());
        w.was_at("krita-7", (&id, "The tests' Krita", Op::Install), &[step(&INSTALL)], 0);
        w.transaction("1-1", &cancel("krita-7"), &INSTALL, None);
        let service = w.runs("1-1");
        w.transaction("1-2", &cancel("spell-9"), &["pacman", "-S", "--noconfirm", "the-tests-hunspell"], Some(0));
        let mut app = bare();
        let until = Instant::now() + Duration::from_secs(10);
        // a program that another test starts has a copy of the note's lock until its exec
        while app.jobs.len() < 2 {
            assert!(Instant::now() < until, "both are found");
            app.find_again(&ctx, &w.place());
        }
        assert!(app.is_running(&id));
        let steps = vec![("true".to_string(), vec![])];
        app.start_job(&ctx, "other", "Other", Op::Remove, steps, Default::default(), Default::default());
        app.receive(&ctx);
        assert_eq!(app.job_snapshot("other").unwrap().status, Status::Queued, "nothing starts beside it");
        w.transaction("1-1", &cancel("krita-7"), &INSTALL, Some(0));
        drop(service);
        while app.is_running("other") {
            assert!(Instant::now() < until, "the next one's turn");
            app.receive(&ctx);
        }
        assert_eq!(app.job_snapshot(&id).unwrap().status, Status::Done);
        let told = |part: &str| TOLD.lock().unwrap().iter().any(|t| t.contains(part));
        // the next one's turn is at its end, a moment before it is told
        while !told("The tests' Krita installed") {
            assert!(Instant::now() < until, "its end is told");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!told("the-tests-hunspell"));
        let installed: Vec<(String, i64)> = history::load().into_iter().map(|i| (i.id, i.at)).collect();
        assert!(installed.contains(&(id.clone(), 2000)) && !installed.iter().any(|(id, _)| id == "1-2"), "{installed:?}");
        assert!(app.jobs.iter().any(|j| j.lock().unwrap().title == "the-tests-hunspell"), "it is shown");
        assert!(app.last_cmd.contains_key("1-2") && app.last_cmd.contains_key(&id), "Retry knows what it was");
    }

    /// YGG-583: a component's packages are one request to the helper and its setup is the next. An Agora opened during the first one
    /// shows the second as well.
    #[test]
    fn the_setup_after_the_packages_that_were_found_is_shown_too() {
        use super::*;
        use again::tests::{cancel, World, INSTALL};
        let (w, ctx) = (World::new("setup-follows"), egui::Context::default());
        w.transaction("1-1", &cancel("sudo-7"), &INSTALL, None);
        let service = w.runs("1-1");
        let mut app = bare();
        let until = Instant::now() + Duration::from_secs(20);
        while app.jobs.is_empty() {
            assert!(Instant::now() < until, "the packages");
            app.find_again(&ctx, &w.place());
        }
        w.transaction("1-1", &cancel("sudo-7"), &INSTALL, Some(0));
        drop(service);
        while app.is_running("1-1") {
            assert!(Instant::now() < until, "their end");
            app.receive(&ctx);
        }
        w.transaction("1-2", &cancel("sudo-8"), &["component", "setup", "razer"], Some(0));
        while app.job_snapshot("1-2").is_none_or(|j| j.status != install::Status::Done) {
            assert!(Instant::now() < until, "the setup");
            app.receive(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((app.jobs.len(), app.job_snapshot("1-2").unwrap().title.as_str()), (2, "razer"));
    }

    #[test]
    fn the_updates_line_counts_what_is_held_back_apart() {
        use yggdrasil_updates::Asked;
        assert_eq!(super::updates_line(0, 0, Some(Asked::Answered), None), "Everything is up to date.");
        assert_eq!(super::updates_line(0, 1, Some(Asked::Answered), None), "Nothing to update; 1 package held back (below).");
        assert_eq!(super::updates_line(3, 0, Some(Asked::Answered), None), "3 packages can be updated.");
        assert_eq!(super::updates_line(1, 2, Some(Asked::Answered), None), "1 package can be updated; 2 held back (below).");
        assert_eq!(super::updates_line(0, 0, None, None), "Not checked yet.", "paused: no check ran (YGG-497)");
        // a list that is not the servers' own says why, and never "up to date" (YGG-497)
        assert_eq!(
            super::updates_line(0, 1, Some(Asked::Failed), None),
            "No updates known; 1 package held back, below (the package lists could not be refreshed)."
        );
        assert_eq!(
            super::updates_line(1, 2, Some(Asked::NoAnswer), None),
            "1 package can be updated; 2 held back, below (an update server did not answer)."
        );
        assert_eq!(super::updates_line(0, 0, Some(Asked::NoAnswer), None), "No updates known (an update server did not answer).");
        assert_eq!(
            super::updates_line(3, 0, Some(Asked::Not), None),
            "3 packages can be updated (the package lists are from the system's last sync, the update servers were not asked)."
        );
        // nor when an app from the AUR could not be asked about (YGG-542)
        let silent = Some("it did not answer");
        assert_eq!(
            super::updates_line(0, 0, Some(Asked::Answered), silent),
            "No updates known (the apps from the AUR could not be checked: it did not answer)."
        );
        assert_eq!(
            super::updates_line(2, 0, Some(Asked::NoAnswer), silent),
            "2 packages can be updated (an update server did not answer; the apps from the AUR could not be checked: it did not answer)."
        );
    }
}
