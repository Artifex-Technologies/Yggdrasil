//! Settings > Cloud storage (YGG-170): the cloud drives Minos lists under Cloud storage, with their state (connected,
//! not connected, an error), Add, Connect / Disconnect, "Connect at sign-in" and Remove. The drives, their units and rclone's remotes are
//! `yggdrasil_clouddrives`; this is the page.
//!
//! - Add: the provider's own sign-in through rclone. Google Drive, OneDrive, Dropbox and Box: `rclone config create NAME TYPE`
//!   runs as a child of Settings, which shows what it prints while the browser sign-in waits (Cancel stops it). Proton Drive,
//!   WebDAV / Nextcloud and S3 want a user name and a password or keys: rclone's own questions (`... --all`) in a terminal, so the
//!   password is typed into rclone and never passes through Settings or a command line; the page waits for the remote to appear.
//!   No account of ours is involved. An existing rclone remote, or a folder a sync app keeps, can be added too.
//! - Each drive is changed by itself: while one is being mounted or removed, the others and Add can be used. A mount that is under way can
//!   be stopped.
//! - Remove asks first, and removes the remote and the mount unit only, never files in the cloud.
//! - When rclone is missing the page says so and shows the install command; nothing is installed.
//!
//! Everything slow (rclone, systemctl) runs on a thread. While the page is open the state is read again every few seconds (the
//! mount table and one `systemctl --user show`); rclone's remotes when the page opens, after a change, and while a sign-in is
//! awaited. A debug build with a fixture answers from it (fixture.rs) and changes nothing.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use yggdrasil_clouddrives::{self as cd, Drive, Kind, Left, Provider, Remote, SignIn, State, Sys};
use yggdrasil_ui::{smallwin, theme::Palette};

use crate::ui;

/// How often the state is read again while the page is open.
const REFRESH: Duration = Duration::from_secs(3);
/// The most lines of a sign-in's output kept on the page.
const OUTPUT_LINES: usize = 200;

/// The system as Settings sees it: a fixture's made-up answers in a debug build started with one, the real one otherwise.
struct SettingsSys;

impl cd::Sys for SettingsSys {
    fn run(&self, cmd: &str, args: &[&str]) -> Option<String> {
        crate::sys::run(cmd, args)
    }

    fn act(&self, cmd: &str, args: &[&str]) -> Result<(), String> {
        crate::sys::act(cmd, args)
    }

    fn mountinfo(&self) -> String {
        if crate::fixture::get().is_some() {
            return crate::sys::run("cat", &["/proc/self/mountinfo"]).unwrap_or_default();
        }
        cd::Real.mountinfo()
    }

    fn find(&self, program: &str) -> Option<PathBuf> {
        match crate::fixture::get() {
            Some(f) => f.tools.iter().any(|t| t == program).then(|| PathBuf::from("/usr/bin").join(program)),
            None => cd::Real.find(program),
        }
    }
}

/// A change asked for on a drive's page: the drive, and on (mount, mount at sign-in) or off.
type Change = (Drive, bool);

/// One drive as shown: the drive, its state, why it stays off when that is known, and whether it is mounted at sign-in.
#[derive(Clone, Debug)]
struct Shown {
    drive: Drive,
    state: State,
    why: Option<String>,
    at_login: bool,
}

enum Msg {
    /// The drives read again; with rclone's remotes when they were asked for too.
    Loaded { drives: Vec<Shown>, remotes: Option<Result<Vec<Remote>, String>>, rclone: bool },
    /// Before a drive is removed: what is not in it yet, when that is known.
    Ask(u64, Drive, Option<Left>),
    /// Whether the folder of a drive that is being added can be its own; with the provider when there is a sign-in to come.
    Folder(u64, Drive, Option<&'static Provider>, Result<(), String>),
    /// A change finished: what to say.
    Done(u64, Result<String, String>),
}

/// A change of a drive that is under way.
struct Work {
    /// Its answer comes with this number.
    id: u64,
    /// "Connecting Google Drive"
    what: String,
    /// It is being mounted, which can be stopped.
    start: bool,
}

/// What is being added.
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    Provider(&'static Provider),
    /// An rclone remote that is not listed yet (its name).
    Existing(String),
    Folder,
}

/// A sign-in running: the browser kind as a child whose output is shown, the terminal kind as a terminal window.
struct SignInRun {
    child: Child,
    name: String,
    provider: &'static Provider,
    mount: PathBuf,
    lines: Arc<Mutex<Vec<String>>>,
    started: Instant,
}

struct AddForm {
    choice: Option<Choice>,
    name: String,
    /// The folder; it follows the name until it is changed by hand.
    folder: String,
    folder_edited: bool,
    run: Option<SignInRun>,
    /// Its folder is being looked at; the answer comes with this number. One on a share that is away takes as long as it takes.
    looks: Option<u64>,
    error: String,
}

pub struct Panel {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    drives: Option<Vec<Shown>>,
    remotes: Option<Result<Vec<Remote>, String>>,
    rclone: bool,
    loaded: Instant,
    loading: bool,
    /// What is under way, one change at a time for each drive (by its name).
    busy: BTreeMap<String, Work>,
    works: u64,
    /// What the last change of each drive did, or what went wrong.
    status: BTreeMap<String, Result<String, String>>,
    add: Option<AddForm>,
    confirm_remove: Option<(Drive, Option<Left>)>,
    home: PathBuf,
    /// The drive whose own page is open (its name), from its row or its (i).
    open: Option<String>,
}

const ADDED: &str = "was added. You'll find it in Minos under Cloud storage";

/// The drives with their states, read on a thread. rclone's remotes are asked for when `cached` has none (the page opened, a
/// change was made, a sign-in is awaited); in between the last answer is used, so the quick reads start no rclone.
fn load(cached: Option<Result<Vec<Remote>, String>>) -> Msg {
    let sys = SettingsSys;
    let paths = cd::Paths::user();
    let rclone = sys.find("rclone").is_some();
    let asked = (cached.is_none() && rclone).then(|| cd::remotes(&sys));
    let remotes = cached.as_ref().or(asked.as_ref()).and_then(|r| r.as_ref().ok());
    let known: Vec<Remote> = remotes.cloned().unwrap_or_default();
    let drives = cd::with_proton(&cd::load(&paths), &known, &paths.home);
    let units = cd::units(&sys, &drives);
    let mounts = cd::mounted(&sys.mountinfo(), &drives);
    let shown = drives
        .into_iter()
        .map(|d| {
            let unit = d.unit().and_then(|u| units.get(&u).cloned());
            // whether it is signed in is known only when rclone's remotes could be read
            let signed_in = match d.kind {
                Kind::Remote { .. } if remotes.is_some() => Some(known.iter().any(|r| r.name == d.name && r.signed_in)),
                _ => None,
            };
            let state = cd::state_of(&d, &mounts, unit.as_ref(), signed_in, &|p| p.is_dir());
            Shown { at_login: unit.is_some_and(|u| u.enabled), why: cd::why(&paths, &d), drive: d, state }
        })
        .collect();
    Msg::Loaded { drives: shown, remotes: asked, rclone }
}

/// `~/x` as a path under home; anything else as typed.
fn expand(home: &Path, typed: &str) -> PathBuf {
    match typed.trim().strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if typed.trim() == "~" => home.to_path_buf(),
        None => PathBuf::from(typed.trim()),
    }
}

/// A path shown with ~ for home.
fn short(home: &Path, p: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

/// Several folders, as they are read out.
fn places(home: &Path, to: &[PathBuf]) -> String {
    to.iter().map(|p| short(home, p)).collect::<Vec<_>>().join(" and ")
}

/// After "NAME was removed": the files that waited for `whom`, and where they are now.
fn moved(home: &Path, left: Option<Left>, whom: &str) -> String {
    let Some(Left { files, to }) = left else { return String::new() };
    let (s, are) = if files == 1 { ("", "is") } else { ("s", "are") };
    format!(". {files} file{s} that hadn't been uploaded to {whom} {are} in {}", places(home, &to))
}

impl Panel {
    pub fn new(ctx: &egui::Context) -> Panel {
        let (tx, rx) = channel();
        let mut p = Panel {
            tx,
            rx,
            drives: None,
            remotes: None,
            rclone: true,
            loaded: Instant::now(),
            loading: false,
            busy: BTreeMap::new(),
            works: 0,
            status: BTreeMap::new(),
            add: None,
            confirm_remove: None,
            home: cd::Paths::user().home,
            open: None,
        };
        p.refresh(ctx, true);
        p
    }

    /// The open drive's name for the header's path (Cloud storage › Google Drive), while a drive's page is open.
    pub fn open_label(&self) -> Option<String> {
        let name = self.open.as_ref()?;
        let shown = self.drives.iter().flatten().find(|s| &s.drive.name == name);
        Some(shown.map(|s| s.drive.label().to_string()).unwrap_or_else(|| name.clone()))
    }

    /// Back from a drive's page to the list.
    pub fn close_drive(&mut self) {
        self.open = None;
    }

    fn refresh(&mut self, ctx: &egui::Context, full: bool) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.loaded = Instant::now();
        let cached = if full { None } else { self.remotes.clone() };
        self.thread(ctx, move || load(cached));
    }

    /// Does what is slow on a thread, and takes what came of it.
    fn thread(&self, ctx: &egui::Context, job: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }

    /// Something begins to be done with a drive; its answer comes with the number returned.
    pub fn begin(&mut self, drive: &str, what: String, start: bool) -> u64 {
        self.works += 1;
        self.status.remove(drive);
        self.busy.insert(drive.into(), Work { id: self.works, what, start });
        self.works
    }

    /// It is over: the drive's name. None when something else was begun meanwhile (a mount that was stopped).
    fn over(&mut self, id: u64) -> Option<String> {
        self.busy.extract_if(.., |_, w| w.id == id).next().map(|(drive, _)| drive)
    }

    /// Runs a change of a drive on a thread; the page reads everything again when it is done. A mount gives way to what comes after it.
    fn act<F>(&mut self, ctx: &egui::Context, d: Drive, doing: &str, start: bool, job: F)
    where
        F: FnOnce(Drive) -> Result<String, String> + Send + 'static,
    {
        if self.busy.get(&d.name).is_some_and(|w| !w.start) {
            return;
        }
        if crate::fixture::get().is_some() {
            self.status.insert(d.name, Err("A made-up system (a fixture): nothing is changed.".into()));
            return;
        }
        let id = self.begin(&d.name, format!("{doing} {}", d.label()), start);
        self.thread(ctx, move || Msg::Done(id, job(d)));
    }

    fn names_taken(&self) -> Vec<String> {
        let mut v: Vec<String> = self.drives.iter().flatten().map(|s| s.drive.name.clone()).collect();
        v.extend(self.remotes.iter().flatten().flatten().map(|r| r.name.clone()));
        // (one that is being added is in neither yet)
        v.extend(self.busy.keys().cloned());
        v
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Loaded { drives, remotes, rclone } => {
                    self.loading = false;
                    self.drives = Some(drives);
                    self.rclone = rclone;
                    if remotes.is_some() {
                        self.remotes = remotes;
                    }
                }
                Msg::Ask(id, d, left) => {
                    // (not over another page, when this one was left meanwhile)
                    if self.over(id).is_some() && self.open.as_ref() == Some(&d.name) {
                        self.confirm_remove = Some((d, left));
                    }
                }
                Msg::Folder(id, d, provider, ok) => {
                    // (the form may have been closed meanwhile)
                    let Some(f) = self.add.as_mut().filter(|f| f.looks == Some(id)) else { continue };
                    f.looks = None;
                    match (ok, provider) {
                        (Err(e), _) => f.error = e,
                        (Ok(()), Some(p)) => self.start_sign_in(ctx, p, d.name.clone(), d.path().to_path_buf()),
                        (Ok(()), None) => {
                            self.add = None;
                            self.add_drive(ctx, d, ADDED);
                        }
                    }
                }
                Msg::Done(id, r) => {
                    if let Some(drive) = self.over(id) {
                        self.status.insert(drive, r);
                        self.loading = false;
                        self.refresh(ctx, true);
                    }
                }
            }
        }
        self.poll_sign_in(ctx);
        // read again every few seconds while the window is in front, or while a sign-in in a terminal (in front instead) is awaited
        let waiting = self.add.as_ref().is_some_and(|a| a.run.is_some());
        let background = ctx.input(|i| i.viewport().focused == Some(false) || i.viewport().minimized == Some(true));
        if waiting || !background {
            if self.loaded.elapsed() >= REFRESH {
                self.refresh(ctx, waiting);
            }
            ctx.request_repaint_after(REFRESH);
        }

        if !self.rclone {
            ui::group(ui, pal, None, |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "rclone isn't installed",
                    Some(&format!(
                        "Cloud drives need rclone. Install it with your system's package manager. On Arch-based systems: {}",
                        cd::INSTALL_HINT
                    )),
                    |ui| {
                        if ui::quiet(ui, pal, "Copy command").clicked() {
                            ui.ctx().copy_text(cd::INSTALL_HINT.into());
                        }
                    },
                );
            });
        }

        let Some(drives) = self.drives.clone() else {
            ui.add_space(14.0);
            ui.label(RichText::new("Loading your cloud drives...").color(pal.dim));
            return;
        };
        // a drive's own page, from its row or its (i): what it is, its folder, its state, Connect / Disconnect, Connect at sign-in, Remove
        match self.open.as_ref().and_then(|n| drives.iter().find(|s| &s.drive.name == n)).cloned() {
            Some(s) => {
                let (mount, login) = self.drive_page(ui, pal, &s);
                self.apply(ctx, mount, login);
                self.status_line(ui, pal, Some(&s.drive.name));
                self.remove_window(ctx, pal);
                return;
            }
            // gone (removed): back to the list
            None => self.open = None,
        }
        let mut open = None;
        ui::group(ui, pal, Some("Cloud drives"), |ui| {
            if drives.is_empty() {
                ui::row(
                    ui,
                    pal,
                    true,
                    "No cloud drives yet",
                    Some("Add one below and it will appear in Minos under Cloud storage"),
                    |_| {},
                );
            }
            for (i, s) in drives.iter().enumerate() {
                let d = &s.drive;
                let kind = d.provider().map(cd::provider_label).unwrap_or("Folder from a sync app");
                let sub = format!("{kind} \u{b7} {}", short(&self.home, d.path()));
                if ui::status_row(ui, pal, i == 0, d.label(), Some(&sub), s.state.label(), true) != ui::NetClick::None {
                    open = Some(d.name.clone());
                }
            }
        });
        if open.is_some() {
            self.open = open;
            ctx.request_repaint();
        }
        ui::footnote(
            ui,
            pal,
            "Connected drives appear in Minos under Cloud storage. To connect, disconnect, or remove a drive, select its info button.",
        );

        ui.add_space(10.0);
        if self.add.is_none() {
            ui::beside(ui, |ui| {
                ui.add_space(4.0);
                if ui::action(ui, pal, "Add a cloud drive").clicked() {
                    self.add = Some(AddForm {
                        choice: None,
                        name: String::new(),
                        folder: String::new(),
                        folder_edited: false,
                        run: None,
                        looks: None,
                        error: String::new(),
                    });
                    self.refresh(ctx, true);
                }
            });
        } else {
            self.add_form(ui, pal, ctx);
        }
        self.status_line(ui, pal, None);
        self.remove_window(ctx, pal);
    }

    /// What is under way, and what the last change did or what went wrong: with `drive`, or with each.
    fn status_line(&self, ui: &mut egui::Ui, pal: &Palette, drive: Option<&str>) {
        let shown = |name: &str| drive.is_none_or(|d| d == name);
        for (_, w) in self.busy.iter().filter(|(name, _)| shown(name)) {
            ui.add_space(8.0);
            ui::line(ui, |ui| {
                ui.spinner();
                ui.label(RichText::new(format!("{}...", w.what)).color(pal.dim));
            });
        }
        for (_, said) in self.status.iter().filter(|(name, _)| shown(name)) {
            ui.add_space(8.0);
            ui.label(match said {
                Ok(s) => RichText::new(s).color(pal.dim),
                Err(e) => RichText::new(e).color(pal.red),
            });
        }
    }

    /// Runs a Connect / Disconnect and an At sign-in change asked for on a drive's page.
    fn apply(&mut self, ctx: &egui::Context, mount: Option<Change>, login: Option<Change>) {
        if let Some((d, up)) = mount {
            self.act(ctx, d, if up { "Connecting" } else { "Disconnecting" }, up, move |d| {
                let r = if up { cd::mount(&SettingsSys, &cd::Paths::user(), &d) } else { cd::unmount(&SettingsSys, &d) };
                r.map(|()| format!("{} is {}", d.label(), if up { "connected" } else { "disconnected" }))
            });
        }
        if let Some((d, on)) = login {
            self.act(ctx, d, "Changing", false, move |d| {
                cd::set_at_login(&SettingsSys, &cd::Paths::user(), &d, on).map(|()| {
                    if on {
                        format!("{} will connect when you sign in", d.label())
                    } else {
                        format!("{} won't connect when you sign in", d.label())
                    }
                })
            });
        }
    }

    /// A drive's own page: what it is, its folder (open it in Minos), its state, Connect / Disconnect and At sign-in (rclone
    /// remotes), and Remove. Returns the Connect / Disconnect and At sign-in asked for.
    fn drive_page(&mut self, ui: &mut egui::Ui, pal: &Palette, s: &Shown) -> (Option<Change>, Option<Change>) {
        let d = &s.drive;
        let work = self.busy.get(&d.name);
        let (busy, starting) = (work.is_some(), work.is_some_and(|w| w.start));
        let rclone = self.rclone;
        let remote = matches!(d.kind, Kind::Remote { .. });
        let (mut mount, mut login) = (None, None);
        let kind = d.provider().map(cd::provider_label).unwrap_or("Folder from a sync app");
        let folder = short(&self.home, d.path());
        ui::group(ui, pal, None, |ui| {
            ui::row(ui, pal, true, "Type", None, |ui| {
                ui.label(RichText::new(kind).color(pal.dim));
            });
            ui::row(ui, pal, false, "Folder", Some(&folder), |ui| {
                if ui.add_enabled_ui(s.state.usable(), |ui| ui::quiet(ui, pal, "Open in Minos")).inner.clicked() {
                    let _ = Command::new("minos").arg(d.path()).spawn();
                }
            });
            let why = s.why.as_deref().filter(|_| s.state != State::Mounted);
            ui::row(ui, pal, false, "Status", why, |ui| {
                let colour = match s.state {
                    State::Mounted | State::Ready => pal.green,
                    st if st.is_error() => pal.red,
                    State::Starting => pal.amber,
                    _ => pal.dim,
                };
                ui.label(RichText::new(s.state.label()).color(colour));
            });
        });
        // connecting a drive is rclone's: without it there is no such group
        if remote && rclone {
            ui::group(ui, pal, Some("Connection"), |ui| {
                let (now, about, label) = match s.state {
                    State::Mounted => ("Connected", Some("Your files are in Minos and download when you open them"), "Disconnect"),
                    State::Starting => ("Connecting...", None, "Stop"),
                    _ => ("Not connected", Some("Connect to see your files in Minos. They download when you open them"), "Connect"),
                };
                let up = matches!(s.state, State::Mounted | State::Starting);
                ui::row(ui, pal, true, now, about, |ui| {
                    // (systemd has the start by now, so that stopping the unit ends it)
                    if ui.add_enabled_ui(!busy || starting && up, |ui| ui::quiet(ui, pal, label)).inner.clicked() {
                        mount = Some((d.clone(), !up));
                    }
                });
                ui::row(ui, pal, false, "Connect at sign-in", None, |ui| {
                    let mut on = s.at_login;
                    if ui.add_enabled_ui(!busy, |ui| ui::switch(ui, pal, &mut on)).inner.changed() {
                        login = Some((d.clone(), on));
                    }
                });
            });
        }
        let mut remove = false;
        ui::group(ui, pal, None, |ui| {
            let what = if remote {
                "Signs you out and removes the drive from your computer. Your files stay in the cloud"
            } else {
                "Removes it from the list. The folder and its files stay on your computer"
            };
            ui::row(ui, pal, true, "Remove from your computer", Some(what), |ui| {
                remove = ui.add_enabled_ui(!busy, |ui| ui::quiet(ui, pal, "Remove")).inner.clicked();
            });
        });
        if remove {
            let id = self.begin(&d.name, format!("Checking for files that aren't in {} yet", d.label()), false);
            let d = d.clone();
            self.thread(ui.ctx(), move || {
                let left = cd::not_in(&SettingsSys, &d);
                Msg::Ask(id, d, left)
            });
        }
        ui::footnote(
            ui,
            pal,
            if remote {
                "The drive stays connected when you close Minos."
            } else {
                "The cloud's own app syncs this folder. Minos only shows it."
            },
        );
        (mount, login)
    }

    /// Add a cloud drive: choose what, name it, sign in (or add it at once).
    fn add_form(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let taken = self.names_taken();
        let home = self.home.clone();
        let existing: Vec<Remote> = self
            .remotes
            .iter()
            .flatten()
            .flatten()
            .filter(|r| r.name != cd::PROTON_REMOTE && !self.drives.iter().flatten().any(|s| s.drive.name == r.name))
            .cloned()
            .collect();
        let proton_there = self.remotes.iter().flatten().flatten().any(|r| r.name == cd::PROTON_REMOTE);
        let rclone = self.rclone;
        let Some(f) = self.add.as_mut() else { return };
        let mut close = false;
        // a remote to be added, with the provider when it has to be signed in to first
        let mut remote: Option<(Drive, Option<&'static Provider>)> = None;
        let mut add_now: Option<Drive> = None;
        ui::group(ui, pal, Some("Add a cloud drive"), |ui| {
            ui.add_space(8.0);
            // what to add, as a drop-down: the providers, an rclone remote set up before, or a sync app's folder
            let running = f.run.is_some() || f.looks.is_some();
            const EXISTING: &str = "An existing rclone remote";
            const FOLDER: &str = "A folder from a sync app";
            let current = match &f.choice {
                Some(Choice::Provider(p)) => p.label,
                Some(Choice::Existing(_)) => EXISTING,
                Some(Choice::Folder) => FOLDER,
                None => "Choose...",
            };
            let mut picked: Option<Choice> = None;
            ui::line(ui, |ui| {
                ui.label(RichText::new("Provider").color(pal.dim));
                ui.add_space(8.0);
                ui.add_enabled_ui(!running, |ui| {
                    let width = 260.0_f32.min(ui.available_width());
                    let what = egui::ComboBox::from_id_salt("cloud-add-what").selected_text(current).width(width).height(400.0);
                    let what = what.show_ui(ui, |ui| {
                        // the providers and rclone's own remotes only with rclone (and a remote not listed yet); without it, the
                        // sync app's folder alone
                        if rclone {
                            for p in cd::PROVIDERS.iter() {
                                let on = f.choice.as_ref() == Some(&Choice::Provider(p));
                                if ui.selectable_label(on, p.label).on_hover_text(p.about).clicked() {
                                    picked = Some(Choice::Provider(p));
                                }
                            }
                        }
                        if rclone && !existing.is_empty() {
                            let on = matches!(f.choice, Some(Choice::Existing(_)));
                            if ui.selectable_label(on, EXISTING).on_hover_text("A remote you already set up in rclone").clicked() {
                                picked = existing.first().map(|r| Choice::Existing(r.name.clone()));
                            }
                        }
                        let on = f.choice == Some(Choice::Folder);
                        if ui
                            .selectable_label(on, FOLDER)
                            .on_hover_text(
                                "The folder of a cloud's own desktop app (Proton Drive, Nextcloud...), which keeps it up to date",
                            )
                            .clicked()
                        {
                            picked = Some(Choice::Folder);
                        }
                    });
                    what.response.accessible_name("Provider");
                });
            });
            match picked {
                Some(Choice::Provider(p)) => {
                    f.choice = Some(Choice::Provider(p));
                    f.name = if p.kind == cd::PROTON_TYPE { cd::PROTON_REMOTE.into() } else { cd::default_name(p, &taken) };
                    f.folder_edited = false;
                    f.error.clear();
                }
                Some(Choice::Existing(name)) => {
                    f.choice = Some(Choice::Existing(name.clone()));
                    f.name = name;
                    f.folder_edited = false;
                    f.error.clear();
                }
                Some(Choice::Folder) => {
                    f.choice = Some(Choice::Folder);
                    f.name.clear();
                    f.folder.clear();
                    f.folder_edited = true;
                    f.error.clear();
                }
                None => {}
            }
            ui.add_space(8.0);
            let Some(choice) = f.choice.clone() else {
                ui.label(RichText::new("Choose a provider. You'll sign in on its own page, through rclone.").color(pal.dim));
                ui.add_space(8.0);
                return;
            };
            let proton = matches!(choice, Choice::Provider(p) if p.kind == cd::PROTON_TYPE);
            if proton {
                // the remote and its folder are the ones Minos's own Proton Drive sign-in and its mount service use
                f.folder = "~/ProtonDrive".into();
            } else if !f.folder_edited {
                f.folder = short(&home, &cd::default_mount(&home, &f.name));
            }
            if let Choice::Existing(cur) = &choice {
                let mut pick = cur.clone();
                ui.horizontal(|ui| {
                    ui.label("Remote");
                    let remote = egui::ComboBox::from_id_salt("cloud-existing").selected_text(pick.clone()).show_ui(ui, |ui| {
                        for r in &existing {
                            ui.selectable_value(&mut pick, r.name.clone(), format!("{} ({})", r.name, cd::provider_label(&r.provider)));
                        }
                    });
                    remote.response.accessible_name("Remote");
                });
                if pick != *cur {
                    f.choice = Some(Choice::Existing(pick.clone()));
                    f.name = pick;
                }
            } else {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let name = ui.add_enabled_ui(!running && !proton, |ui| ui::field(ui, pal, &mut f.name, "Name", 220.0, false));
                    name.inner.accessible_name("Name");
                });
            }
            ui.horizontal(|ui| {
                let what = if choice == Choice::Folder { "Folder" } else { "Folder on your computer" };
                ui.label(what);
                let r = ui.add_enabled_ui(!running && !proton, |ui| ui::field(ui, pal, &mut f.folder, "~/Cloud/Name", 320.0, false)).inner;
                if r.accessible_name(what).changed() {
                    f.folder_edited = true;
                }
            });
            if let Choice::Provider(p) = &choice {
                ui.label(RichText::new(p.about).color(pal.dim));
                if p.sign_in == SignIn::Terminal {
                    ui.label(
                        RichText::new(
                            "A terminal will open with rclone's questions. Answer them there. This page waits until you're finished.",
                        )
                        .color(pal.dim),
                    );
                }
            }
            if proton && proton_there {
                ui.label(RichText::new("Proton Drive has already been added. It's in the list above.").color(pal.amber));
            }
            ui.add_space(6.0);
            let folder = expand(&home, &f.folder);
            ui.horizontal(|ui| {
                let label = match &choice {
                    _ if f.looks.is_some() => "Checking the folder...",
                    Choice::Provider(_) if running => "Signing in...",
                    Choice::Provider(_) => "Sign in",
                    _ => "Add",
                };
                let ok = !running && !(proton && proton_there);
                if ui.add_enabled_ui(ok, |ui| ui::action(ui, pal, label)).inner.clicked() {
                    f.error.clear();
                    let name = f.name.trim().to_string();
                    let drive = |name: &str, provider| Drive { name: name.into(), kind: Kind::Remote { provider, mount: folder.clone() } };
                    match &choice {
                        Choice::Folder => {
                            if name.is_empty() || name.chars().any(char::is_control) || taken.contains(&name) {
                                f.error = "Enter a name that isn't in use yet".into();
                            } else if !cd::valid_path(&folder) {
                                f.error = "Enter the folder's full path (~/ is your home folder)".into();
                            } else {
                                add_now = Some(Drive { name, kind: Kind::Folder { path: folder.clone() } });
                            }
                        }
                        Choice::Existing(r) => {
                            let provider = existing.iter().find(|x| x.name == *r).map(|x| x.provider.clone()).unwrap_or_default();
                            if !cd::valid_new_name(r) {
                                f.error = "This remote can't be connected because of its name. It can only have letters, numbers, -, and _, and no - at the end. Rename it in rclone first"
                                    .into();
                            } else if !cd::valid_path(&folder) {
                                f.error = "Enter the folder's full path (~/ is your home folder)".into();
                            } else {
                                remote = Some((drive(r, provider), None));
                            }
                        }
                        Choice::Provider(p) => {
                            if !proton && (!cd::valid_new_name(&name) || taken.iter().any(|t| t.eq_ignore_ascii_case(&name))) {
                                f.error =
                                    "Enter a name that isn't in use yet, with only letters, numbers, -, and _, and no - at the end".into();
                            } else if !cd::valid_path(&folder) {
                                f.error = "Enter the folder's full path (~/ is your home folder)".into();
                            } else {
                                remote = Some((drive(&name, p.kind.into()), Some(p)));
                            }
                        }
                    }
                }
                if ui::quiet(ui, pal, "Cancel").clicked() {
                    close = true;
                }
                if running {
                    ui.spinner();
                }
            });
            if !f.error.is_empty() {
                ui.label(RichText::new(&f.error).color(pal.red));
            }
            if let Some(run) = &f.run {
                let lines = run.lines.lock().map(|l| l.clone()).unwrap_or_default();
                if run.provider.sign_in == SignIn::Browser || !lines.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Output from rclone").color(pal.dim));
                    egui::Frame::new().fill(pal.bg).corner_radius(egui::CornerRadius::same(8)).inner_margin(egui::Margin::same(8)).show(
                        ui,
                        |ui| {
                            egui::ScrollArea::vertical().max_height(160.0).stick_to_bottom(true).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for l in &lines {
                                    ui.label(RichText::new(l).monospace().size(12.0));
                                }
                            });
                        },
                    );
                }
            }
            ui.add_space(8.0);
        });
        if let Some(d) = add_now {
            self.add_drive(ctx, d, ADDED);
            close = true;
        }
        match remote {
            // Proton Drive's folder is always its own
            Some((d, Some(p))) if d.is_proton() => self.start_sign_in(ctx, p, d.name.clone(), d.path().to_path_buf()),
            Some((d, provider)) => {
                self.works += 1;
                let id = self.works;
                if let Some(f) = self.add.as_mut() {
                    f.looks = Some(id);
                }
                self.thread(ctx, move || {
                    let ok = cd::check_folder(&SettingsSys, &cd::Paths::user(), &d);
                    Msg::Folder(id, d, provider, ok)
                });
            }
            None => {}
        }
        if close {
            if let Some(mut run) = self.add.take().and_then(|f| f.run) {
                // the sign-in is ours: stopped with the form
                let _ = run.child.kill();
                let _ = run.child.wait();
            }
        }
    }

    /// Puts a drive into the list, and says so: its name, and `then`.
    fn add_drive(&mut self, ctx: &egui::Context, d: Drive, then: &'static str) {
        let home = self.home.clone();
        self.act(ctx, d, "Adding", false, move |d| {
            let label = d.label().to_string();
            let left = cd::add(&SettingsSys, &cd::Paths::user(), d)?;
            Ok(format!("{label} {then}{}", moved(&home, left, "an earlier drive with that name")))
        });
    }

    fn start_sign_in(&mut self, ctx: &egui::Context, p: &'static Provider, name: String, mount: PathBuf) {
        let Some(f) = self.add.as_mut() else { return };
        if crate::fixture::get().is_some() {
            f.error = "A made-up system (a fixture): nothing is changed.".into();
            return;
        }
        let mut argv: Vec<String> = vec!["rclone".into()];
        argv.extend(cd::sign_in_args(&name, p));
        let lines: Arc<Mutex<Vec<String>>> = Default::default();
        let child = match p.sign_in {
            SignIn::Browser => {
                Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map(
                    |mut c| {
                        for out in [
                            c.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
                            c.stderr.take().map(|e| Box::new(e) as _),
                        ]
                        .into_iter()
                        .flatten()
                        {
                            let (lines, ctx) = (lines.clone(), ctx.clone());
                            std::thread::spawn(move || {
                                for l in BufReader::new(out).lines().map_while(Result::ok) {
                                    if let Ok(mut v) = lines.lock() {
                                        v.push(l);
                                        let extra = v.len().saturating_sub(OUTPUT_LINES);
                                        v.drain(..extra);
                                    }
                                    ctx.request_repaint();
                                }
                            });
                        }
                        c
                    },
                )
            }
            SignIn::Terminal => {
                let installed = |n: &str| cd::Real.find(n).is_some();
                match cd::in_terminal(&argv, std::env::var("TERMINAL").ok().as_deref(), &installed) {
                    Some(cmd) => Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).spawn(),
                    None => Err(std::io::Error::other("no terminal app is installed")),
                }
            }
        };
        match child {
            Ok(child) => f.run = Some(SignInRun { child, name, provider: p, mount, lines, started: Instant::now() }),
            Err(e) => f.error = format!("Couldn't start the sign-in: {e}"),
        }
    }

    /// A sign-in that finished: a browser one by its exit, a terminal one when rclone has the remote (some terminals hand the
    /// window to a running copy of themselves and return at once, so their exit says nothing).
    fn poll_sign_in(&mut self, ctx: &egui::Context) {
        let Some(f) = self.add.as_mut() else { return };
        let Some(run) = f.run.as_mut() else { return };
        let exited = run.child.try_wait().ok().flatten();
        let has_remote = self.remotes.iter().flatten().flatten().any(|r| r.name == run.name && r.signed_in);
        let finished = match run.provider.sign_in {
            SignIn::Browser => exited.is_some(),
            SignIn::Terminal => has_remote,
        };
        if !finished {
            if run.provider.sign_in == SignIn::Terminal && run.started.elapsed() > Duration::from_secs(30 * 60) {
                f.error = "The sign-in in the terminal took too long".into();
                f.run = None;
            }
            return;
        }
        let ok = match exited {
            Some(st) if run.provider.sign_in == SignIn::Browser => st.success(),
            _ => true,
        };
        let (name, provider, mount) = (run.name.clone(), run.provider, run.mount.clone());
        if !ok {
            f.error = "Couldn't finish signing in. Try again".into();
            f.run = None;
            return;
        }
        f.run = None;
        self.add = None;
        if provider.kind == cd::PROTON_TYPE {
            self.status.insert(cd::PROTON_REMOTE.into(), Ok("Proton Drive was added. Connect it to see its files".into()));
            self.loading = false;
            self.refresh(ctx, true);
        } else {
            let d = Drive { name, kind: Kind::Remote { provider: provider.kind.into(), mount } };
            self.add_drive(ctx, d, "was added. Connect it to see its files");
        }
    }

    /// "Remove NAME?": what goes and what stays, then the removal on a thread.
    fn remove_window(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some((d, left)) = self.confirm_remove.clone() else { return };
        let mut answer = None;
        let escaped = ui::dialog(format!("Remove {}?", d.label())).width(420.0).show(ctx, |ui| {
            let what = match d.kind {
                Kind::Remote { .. } => format!(
                    "You'll be signed out of {}, and it will be removed from your computer. Your files stay in the cloud. To see them \
                     here, add the drive again.",
                    d.label()
                ),
                Kind::Folder { .. } => {
                    format!("{} will be removed from the list. The folder and its files stay where they are.", d.label())
                }
            };
            ui.add(egui::Label::new(what).wrap());
            if let Some(Left { files, to }) = left.filter(|l| l.files > 0) {
                let (s, are, they) = if files == 1 { ("", "isn't", "It") } else { ("s", "aren't", "They") };
                let to = places(&self.home, &to);
                ui.add_space(6.0);
                ui.add(egui::Label::new(format!("{files} file{s} {are} in {} yet. {they} will be moved to {to}.", d.label())).wrap());
            }
            answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), smallwin::dangerous("Remove", true)]);
        });
        if answer.is_some() || escaped {
            self.confirm_remove = None;
        }
        if answer == Some(true) {
            let home = self.home.clone();
            self.act(ctx, d, "Removing", false, move |d| {
                let left = cd::remove(&SettingsSys, &cd::Paths::user(), &d)?;
                Ok(format!("{} was removed{}", d.label(), moved(&home, left, "it")))
            });
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // leaving the page stops a browser sign-in still waiting (a terminal one goes on in its own window)
        if let Some(run) = self.add.as_mut().and_then(|f| f.run.as_mut()) {
            if run.provider.sign_in == SignIn::Browser {
                let _ = run.child.kill();
                let _ = run.child.wait();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::headless;

    fn panel(rclone: bool) -> Panel {
        let (tx, rx) = channel();
        Panel {
            tx,
            rx,
            drives: None,
            remotes: None,
            rclone,
            // (never read again: a test that takes longer than that would get this computer's own drives)
            loaded: Instant::now() + Duration::from_secs(3600),
            loading: false,
            busy: BTreeMap::new(),
            works: 0,
            status: BTreeMap::new(),
            add: None,
            confirm_remove: None,
            home: "/home/me".into(),
            open: None,
        }
    }

    fn shown() -> Shown {
        Shown {
            drive: Drive { name: "GoogleDrive".into(), kind: Kind::Remote { provider: "drive".into(), mount: "/home/me/Cloud/G".into() } },
            state: State::NotMounted,
            why: None,
            at_login: false,
        }
    }

    fn one_drive() -> Shown {
        let mount = "/home/me/Cloud/O".into();
        Shown { drive: Drive { name: "OneDrive".into(), kind: Kind::Remote { provider: "onedrive".into(), mount } }, ..shown() }
    }

    fn form(choice: Choice, name: &str, folder: &Path) -> AddForm {
        AddForm {
            choice: Some(choice),
            name: name.into(),
            folder: folder.display().to_string(),
            folder_edited: true,
            run: None,
            looks: None,
            error: String::new(),
        }
    }

    /// `test` with a home folder of its own, and with these programs (name, what a shell does) in front of the real ones: nothing real is
    /// asked or changed.
    fn with_programs(programs: &[(&str, &str)], test: impl FnOnce(&Path)) {
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("yggdrasil-settings-drives-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("bin")).unwrap();
        for (name, does) in programs {
            let text = home.join("text");
            std::fs::write(&text, format!("#!/bin/sh\ncd {}\n{does}\n", home.display())).unwrap();
            // by a program of its own: one that a thread here has open for writing cannot be run
            assert!(Command::new("install").args(["-m", "755"]).arg(&text).arg(home.join("bin").join(name)).status().unwrap().success());
        }
        let path = format!("{}/bin:{}", home.display(), std::env::var("PATH").unwrap_or_default());
        let new = [
            ("HOME", home.clone()),
            ("XDG_CONFIG_HOME", home.join("config")),
            ("XDG_RUNTIME_DIR", home.join("run")),
            ("PATH", path.into()),
        ];
        let old = new.map(|(name, value)| {
            let old = std::env::var_os(name);
            std::env::set_var(name, value);
            (name, old)
        });
        test(&home);
        for (name, old) in old {
            match old {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The page drawn, with what the system says read again each time, until `label` is on it; then a click there, and what is drawn next.
    fn click(p: &mut Panel, ctx: &egui::Context, label: &str) -> Vec<String> {
        let pal = yggdrasil_ui::theme::palette(true);
        let texts = until(p, ctx, label);
        let at = texts.iter().find(|(t, _)| t == label).unwrap().1.center();
        let mut frame = |events| headless::frame(ctx, events, |ui| p.show(ui, &pal, ctx));
        headless::click(at).into_iter().for_each(|e| _ = frame(e));
        frame(vec![]).into_iter().map(|(t, _)| t).collect()
    }

    /// Draws the page until these words are on it: everything it says then, and where.
    fn until(p: &mut Panel, ctx: &egui::Context, label: &str) -> Vec<(String, egui::Rect)> {
        let (pal, asked) = (yggdrasil_ui::theme::palette(true), Instant::now());
        loop {
            p.refresh(ctx, false);
            let texts = headless::frame(ctx, vec![], |ui| p.show(ui, &pal, ctx));
            if texts.iter().any(|(t, _)| t == label) {
                return texts;
            }
            assert!(asked.elapsed() < Duration::from_secs(20), "{label:?} not drawn: {texts:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Draws until something on the page begins with these words. Nothing is read again meanwhile.
    fn wait_for(frame: &mut impl FnMut(Vec<egui::Event>) -> Vec<(String, egui::Rect)>, words: &str) {
        let asked = Instant::now();
        loop {
            let texts = frame(vec![]);
            if texts.iter().any(|(t, _)| t.starts_with(words)) {
                return;
            }
            assert!(asked.elapsed() < Duration::from_secs(20), "{words:?} not drawn: {texts:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The words in it.
    fn words(mut draw: impl FnMut(&mut egui::Ui, &Palette)) -> Vec<String> {
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let mut frame = || headless::frame(&ctx, vec![], |ui| draw(ui, &pal));
        // (a window shows from its second frame on)
        frame();
        frame().into_iter().map(|(t, _)| t).collect()
    }

    /// A drive's own page: Connect and At sign-in are rclone's, so without rclone there is no Connection group (nothing greyed out).
    #[test]
    fn without_rclone_a_drive_has_no_mounting() {
        let draw = |rclone| {
            let mut p = panel(rclone);
            words(|ui, pal| _ = p.drive_page(ui, pal, &shown()))
        };
        let with = draw(true);
        assert!(with.iter().any(|t| t == "Connection") && with.iter().any(|t| t == "Connect at sign-in"), "{with:?}");
        let without = draw(false);
        assert!(!without.iter().any(|t| t == "Connection" || t == "Connect" || t == "Connect at sign-in"), "{without:?}");
        assert!(without.iter().any(|t| t == "Remove"), "the drive's own page is there: {without:?}");
    }

    /// Nothing of a drive that isn't connected is in Minos, so the page doesn't say so.
    #[test]
    fn the_page_says_the_files_are_in_minos_only_when_they_are() {
        let mut p = panel(true);
        for (state, there, connect) in [(State::Mounted, 1, 0), (State::Starting, 0, 0), (State::NotMounted, 0, 1), (State::Failed, 0, 1)] {
            let said = words(|ui, pal| _ = p.drive_page(ui, pal, &Shown { state, ..shown() }));
            let n = |words: &str| said.iter().filter(|t| t.starts_with(words)).count();
            assert_eq!((n("Your files are in Minos"), n("Connect to see your files in Minos")), (there, connect), "{state:?} {said:?}");
        }
    }

    #[test]
    fn why_a_drive_stays_off_is_under_its_state() {
        let mut p = panel(true);
        for (state, there) in [(State::Failed, true), (State::NotMounted, true), (State::Mounted, false)] {
            let s = Shown { state, why: Some("~/Cloud/G is not empty.".into()), ..shown() };
            let said = words(|ui, pal| _ = p.drive_page(ui, pal, &s));
            assert_eq!(said.iter().any(|t| t == "~/Cloud/G is not empty."), there, "{state:?} {said:?}");
        }
    }

    /// What a click on this button of the drive's page asks for: that it is mounted, or not.
    fn asked(p: &mut Panel, s: &Shown, button: &str) -> Option<bool> {
        let (ctx, pal, mut mount) = (egui::Context::default(), yggdrasil_ui::theme::palette(true), None);
        let mut frame = |events| headless::frame(&ctx, events, |ui| mount = p.drive_page(ui, &pal, s).0.or(mount.take()));
        let at = headless::at(&frame(vec![]), button);
        headless::click(at).into_iter().for_each(|e| _ = frame(e));
        mount.map(|(d, up)| {
            assert_eq!(d, s.drive);
            up
        })
    }

    /// One that is slow to answer holds up no other.
    #[test]
    fn each_drive_is_changed_by_itself() {
        let mut p = panel(true);
        p.drives = Some(vec![shown(), one_drive()]);
        p.begin("GoogleDrive", "Removing Google Drive".into(), false);
        assert_eq!((asked(&mut p, &shown(), "Connect"), asked(&mut p, &one_drive(), "Connect")), (None, Some(true)));
        // a mount can be stopped from when systemd has it, and there is no second one
        p.begin("GoogleDrive", "Connecting Google Drive".into(), true);
        for (state, button, stopped) in
            [(State::NotMounted, "Connect", None), (State::Starting, "Stop", Some(false)), (State::Mounted, "Disconnect", Some(false))]
        {
            assert_eq!(asked(&mut p, &Shown { state, ..shown() }, button), stopped, "{button}");
        }
        // what is done with it is said on its own page and in the list
        let mut on = |open: Option<&str>| {
            p.open = open.map(String::from);
            words(|ui, pal| p.show(ui, pal, &ui.ctx().clone())).iter().any(|t| t == "Connecting Google Drive...")
        };
        assert_eq!([on(Some("GoogleDrive")), on(None), on(Some("OneDrive"))], [true, true, false]);
        // the name of one that is being added is taken
        p.drives = None;
        assert_eq!(p.names_taken(), ["GoogleDrive"]);
    }

    #[test]
    fn a_mount_that_is_under_way_can_be_stopped() {
        let systemctl = r#"case $2 in
            show) echo Id=yggdrasil-cloud-GoogleDrive.service; [ -e starting ] && echo ActiveState=activating || echo ActiveState=inactive;;
            start) : > starting; while [ ! -e stop ]; do sleep 0.01; done; echo 'Job canceled.' >&2; rm starting; exit 1;;
            stop) : > stop; while [ -e starting ]; do sleep 0.01; done;;
            esac"#;
        with_programs(
            &[("rclone", r#"echo '{"GoogleDrive": {"type": "drive", "token": "made-up"}}'"#), ("systemctl", systemctl)],
            |home| {
                let kind = Kind::Remote { provider: "drive".into(), mount: home.join("Cloud/G") };
                cd::save(&cd::Paths::user(), &[Drive { kind, ..shown().drive }]).unwrap();
                let (mut p, ctx) = (panel(true), egui::Context::default());
                p.open = Some("GoogleDrive".into());
                let said = click(&mut p, &ctx, "Connect");
                assert!(said.iter().any(|t| t == "Connecting Google Drive..."), "{said:?}");
                click(&mut p, &ctx, "Stop");
                until(&mut p, &ctx, "Google Drive is disconnected");
                // (its state is read again after that)
                let said = until(&mut p, &ctx, "Connect");
                assert!(!said.iter().any(|(t, _)| t.contains("canceled")), "{said:?}");
            },
        );
        // what a mount says that was stopped is no news, also when it says it late
        let mut p = panel(true);
        p.drives = Some(vec![shown()]);
        let start = p.begin("GoogleDrive", "Connecting Google Drive".into(), true);
        let stop = p.begin("GoogleDrive", "Disconnecting Google Drive".into(), false);
        p.tx.send(Msg::Done(start, Err("Job canceled.".into()))).unwrap();
        let said = words(|ui, pal| p.show(ui, pal, &ui.ctx().clone()));
        assert!(said.iter().any(|t| t == "Disconnecting Google Drive...") && !said.iter().any(|t| t == "Job canceled."), "{said:?}");
        assert_eq!(p.over(stop).as_deref(), Some("GoogleDrive"));
    }

    #[test]
    fn a_drive_that_was_signed_in_to_is_added_while_another_is_being_mounted() {
        with_programs(&[("rclone", "echo {}"), ("systemctl", ""), ("minos-cloud", "exit 2")], |home| {
            let (mut p, ctx) = (panel(true), egui::Context::default());
            p.begin("OneDrive", "Connecting OneDrive".into(), true);
            let (provider, mount) = (cd::provider("drive").unwrap(), home.join("Cloud/work"));
            let child = Command::new("true").spawn().unwrap();
            let run = SignInRun { child, name: "work".into(), provider, mount, lines: Default::default(), started: Instant::now() };
            p.add = Some(AddForm { run: Some(run), ..form(Choice::Provider(provider), "work", home) });
            click(&mut p, &ctx, "work was added. Connect it to see its files");
            assert_eq!(cd::load(&cd::Paths::user()).iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["work"]);
            assert!(p.add.is_none() && p.busy.contains_key("OneDrive"));
        });
    }

    /// A share that is away says nothing for minutes, and the window goes on.
    #[test]
    fn a_folder_that_does_not_answer_holds_up_nothing() {
        with_programs(&[("rclone", "exit 1")], |home| {
            // what is read to look at the folder: it is there once somebody writes it
            let list = cd::Paths::user().list;
            std::fs::create_dir_all(list.parent().unwrap()).unwrap();
            assert!(Command::new("mkfifo").arg(&list).status().unwrap().success());
            std::fs::write(home.join("file"), "").unwrap();
            let (go, answer) = channel();
            let share = std::thread::spawn(move || {
                let told = answer.recv_timeout(Duration::from_secs(10)).is_ok();
                std::fs::write(list, "").unwrap();
                told
            });
            let mut p = panel(true);
            p.drives = Some(vec![]);
            p.remotes = Some(Ok(vec![Remote { name: "work".into(), provider: "drive".into(), signed_in: true }]));
            p.add = Some(form(Choice::Existing("work".into()), "work", &home.join("file")));
            let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
            let mut frame = |events| headless::frame(&ctx, events, |ui| p.show(ui, &pal, &ctx));
            let at = headless::at(&frame(vec![]), "Add");
            headless::click(at).into_iter().for_each(|e| _ = frame(e));
            let said = frame(vec![]);
            assert!(said.iter().any(|(t, _)| t == "Checking the folder..."), "{said:?}");
            go.send(()).unwrap();
            assert!(share.join().unwrap(), "the window waited for it");
            wait_for(&mut frame, "That's a file.");
        });
    }

    /// rclone mounts none with such a name.
    #[test]
    fn a_name_that_ends_in_a_dash_is_refused() {
        with_programs(&[("rclone", "exit 1")], |home| {
            let mut p = panel(true);
            p.remotes = Some(Ok(vec![Remote { name: "work-".into(), provider: "drive".into(), signed_in: true }]));
            let ways = [(Choice::Provider(cd::provider("drive").unwrap()), "Sign in"), (Choice::Existing("work-".into()), "Add")];
            for (choice, button) in ways {
                // (as a new one it is no longer taken)
                p.add = Some(form(choice, if button == "Add" { "work-" } else { "new-" }, &home.join("new")));
                let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
                let mut frame = |events| headless::frame(&ctx, events, |ui| p.add_form(ui, &pal, &ctx));
                let at = headless::at(&frame(vec![]), button);
                headless::click(at).into_iter().for_each(|e| _ = frame(e));
                let said = frame(vec![]);
                assert!(said.iter().any(|(t, _)| t.contains("no - at the end")), "{button} {said:?}");
            }
        });
    }

    #[test]
    fn what_is_not_in_the_cloud_yet_is_said_before_a_drive_is_removed_and_after() {
        let d = shown().drive;
        let left = |files, to: &[&str]| Some(Left { files, to: to.iter().map(PathBuf::from).collect() });
        let asks_on = |page: &str, left| {
            let mut p = panel(true);
            (p.drives, p.open) = (Some(vec![shown(), one_drive()]), Some(page.into()));
            let id = p.begin("GoogleDrive", "Looking for files that are not in Google Drive yet".into(), false);
            p.tx.send(Msg::Ask(id, d.clone(), left)).unwrap();
            let said = words(|ui, pal| p.show(ui, pal, &ui.ctx().clone()));
            assert!(p.busy.is_empty(), "the buttons work again");
            said
        };
        let asks = |left| asks_on("GoogleDrive", left);
        let (one, two) = ("/home/me/Cloud/GoogleDrive (not uploaded)", "/data/GoogleDrive (not uploaded)");
        let said = asks(left(3, &[one, two]));
        let line = "3 files aren't in Google Drive yet. They will be moved to ~/Cloud/GoogleDrive (not uploaded) and /data/GoogleDrive (not uploaded).";
        assert!(said.iter().any(|t| t == line), "{said:?}");
        let said = asks(left(1, &[one]));
        assert!(
            said.iter().any(|t| t == "1 file isn't in Google Drive yet. It will be moved to ~/Cloud/GoogleDrive (not uploaded)."),
            "{said:?}"
        );
        for none in [None, left(0, &[])] {
            let said = asks(none);
            assert!(said.iter().any(|t| t == "Remove Google Drive?") && !said.iter().any(|t| t.contains("yet")), "{said:?}");
        }
        assert!(!asks_on("OneDrive", None).iter().any(|t| t == "Remove Google Drive?"), "its page was left meanwhile");
        let home = Path::new("/home/me");
        assert_eq!(
            moved(home, left(3, &[one]), "it"),
            ". 3 files that hadn't been uploaded to it are in ~/Cloud/GoogleDrive (not uploaded)"
        );
        assert_eq!(moved(home, left(1, &[one]), "it"), ". 1 file that hadn't been uploaded to it is in ~/Cloud/GoogleDrive (not uploaded)");
        assert_eq!(moved(home, None, "it"), "");
    }

    /// What a person keeps in a folder is for no cloud.
    #[test]
    fn a_drive_is_not_added_on_a_folder_that_has_something_in_it() {
        let folder = std::env::temp_dir().join(format!("yggdrasil-settings-cloud-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("mine")).unwrap();
        let mut p = panel(true);
        p.drives = Some(vec![]);
        p.remotes = Some(Ok(vec![Remote { name: "work".into(), provider: "drive".into(), signed_in: true }]));
        p.add = Some(form(Choice::Existing("work".into()), "work", &folder));
        // (another drive that is being mounted keeps nobody from adding one)
        p.begin("OneDrive", "Connecting OneDrive".into(), true);
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let mut frame = |events| headless::frame(&ctx, events, |ui| p.show(ui, &pal, &ctx));
        let add = headless::at(&frame(vec![]), "Add");
        headless::click(add).into_iter().for_each(|e| _ = frame(e));
        wait_for(&mut frame, "That folder isn't empty.");
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(p.busy.len(), 1, "nothing is done");
    }

    #[test]
    fn home_folders_are_typed_and_shown_with_a_tilde() {
        let home = Path::new("/home/me");
        assert_eq!(expand(home, "~/Cloud/x"), PathBuf::from("/home/me/Cloud/x"));
        assert_eq!(expand(home, " /mnt/c "), PathBuf::from("/mnt/c"));
        assert_eq!(expand(home, "~"), PathBuf::from("/home/me"));
        assert_eq!(short(home, Path::new("/home/me/Cloud/x")), "~/Cloud/x");
        assert_eq!(short(home, Path::new("/mnt/c")), "/mnt/c");
    }
}
