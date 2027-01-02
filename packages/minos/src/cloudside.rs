//! Cloud storage in the sidebar (YGG-170): every cloud drive Settings > Cloud storage keeps
//! (`yggdrasil_clouddrives`), with its state. The list is read again when the settings folder changes (Settings wrote it); whether
//! a drive is mounted is read from /proc/self/mountinfo by a thread every few seconds, and only a change wakes the window. The same
//! thread counts now and then how many files are not in it yet, and looks after Proton Drive, whose row is in main.rs.
//! Mounting and unmounting go through the drive's systemd user unit, on a thread. What a mounted drive holds is asked of rclone
//! (`rclone about`, YGG-182) on a thread of its own, at most every five minutes a drive, and shown as its row's bar.

use super::*;
use crate::waitlist::files;
use minos_core::drives::{self, CloudDrive};
use minos_core::{held, uploads};
use std::collections::HashSet;
use std::sync::Mutex;
use yggdrasil_clouddrives::{self as cd, Drive, Kind, Sys};

/// How often the mount table is looked at while there are remotes to watch.
const WATCH_EVERY: Duration = Duration::from_secs(3);
/// How often the files that are not in a drive yet are counted while nothing else changed.
const COUNT_EVERY: Duration = Duration::from_secs(30);
/// How often a mounted drive is asked what it holds (it goes to the service).
const USAGE_EVERY: Duration = Duration::from_secs(5 * 60);

enum Msg {
    /// The watched mount points that are mounted now.
    Mounted(Vec<PathBuf>),
    /// A mount or unmount finished: the drive, and what went wrong.
    Done(String, Result<(), String>),
    /// What a drive holds (None: its service does not say).
    Usage(String, Option<cd::Usage>),
    /// Proton Drive was mounted or went away.
    Proton,
    /// What the watcher found out about the drive with this label.
    Found(String, Found),
}

/// Files that are not in a drive yet: how many, and how many of them failed so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NotIn {
    pub(crate) files: usize,
    pub(crate) failed: usize,
}

#[derive(Clone, Default, PartialEq)]
struct Found {
    /// Why it stays off, from the step before its mount.
    why: Option<String>,
    /// The files that are not in it yet.
    not_in: NotIn,
    /// Where rclone's cache has its files, and where their records.
    cache: Option<(PathBuf, PathBuf)>,
}

/// What the watcher looks at.
#[derive(Clone, Default)]
struct Watched {
    /// The remotes from the list.
    drives: Vec<Drive>,
    /// Whether Proton Drive was added; None while there is nothing of it to look at.
    proton: Option<bool>,
}

pub(crate) struct CloudDrives {
    /// The drives from the list, Proton Drive left out (it has its own row and sign-in).
    pub(crate) list: Vec<Drive>,
    mounted: Vec<PathBuf>,
    /// Drives being mounted or unmounted, and whether to open each once mounted.
    busy: BTreeMap<String, bool>,
    errors: BTreeMap<String, String>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// What the watcher looks at (shared with it); its thread starts with the first remote or with Proton Drive.
    watched: Arc<Mutex<Watched>>,
    watcher: bool,
    proton_moved: bool,
    /// By the drive's label, Proton Drive among them.
    found: BTreeMap<String, Found>,
    /// What each mounted drive holds, and when each was last asked.
    usage: BTreeMap<String, cd::Usage>,
    asked: BTreeMap<String, Instant>,
}

impl CloudDrives {
    pub(crate) fn new(proton_added: bool) -> Self {
        let (tx, rx) = channel();
        let mut c = CloudDrives {
            list: vec![],
            mounted: vec![],
            busy: BTreeMap::new(),
            errors: BTreeMap::new(),
            tx,
            rx,
            watched: Default::default(),
            watcher: false,
            proton_moved: false,
            found: BTreeMap::new(),
            usage: BTreeMap::new(),
            asked: BTreeMap::new(),
        };
        c.reload_list();
        c.watch_proton(proton_added);
        c.mounted = cd::mounted(&cd::Real.mountinfo(), &c.list);
        c
    }

    /// Reads the list again (Settings changed it).
    pub(crate) fn reload_list(&mut self) {
        self.list = cd::load(&cd::Paths::user()).into_iter().filter(|d| !d.is_proton()).collect();
        if let Ok(mut w) = self.watched.lock() {
            w.drives = self.list.iter().filter(|d| matches!(d.kind, Kind::Remote { .. })).cloned().collect();
        }
        self.errors.retain(|n, _| self.list.iter().any(|d| d.name == *n));
    }

    /// Has Proton Drive looked after once it was added, or while files of it still wait on this computer.
    pub(crate) fn watch_proton(&mut self, added: bool) {
        if let Ok(mut w) = self.watched.lock() {
            let waits = || CloudDrive::new(proton_drive()).is_some_and(|d| d.places.iter().any(|p| p.is_dir()));
            w.proton = (added || waits()).then_some(added);
        }
    }

    /// Starts the watcher once there is something to watch.
    fn ensure_watcher(&mut self, ctx: &egui::Context) {
        if self.watcher || self.watched.lock().is_ok_and(|w| w.drives.is_empty() && w.proton.is_none()) {
            return;
        }
        self.watcher = true;
        let (tx, watched, c) = (self.tx.clone(), self.watched.clone(), ctx.clone());
        let mut watch = Watch::new(self.mounted.clone());
        std::thread::spawn(move || loop {
            let w = watched.lock().map(|w| w.clone()).unwrap_or_default();
            for msg in watch.look(&w) {
                if tx.send(msg).is_err() {
                    return;
                }
                c.request_repaint();
            }
            std::thread::sleep(WATCH_EVERY);
        });
    }

    /// Takes what the threads found. A drive mounted from the sidebar opens in pane `focus` (returned) once it is there.
    pub(crate) fn poll(&mut self, ctx: &egui::Context) -> (Option<PathBuf>, Option<String>) {
        self.ensure_watcher(ctx);
        let (mut open, mut say) = (None, None);
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Mounted(now) => {
                    // one that came up by itself has no error any more
                    self.errors.retain(|n, _| !self.list.iter().any(|d| d.name == *n && now.iter().any(|m| m == d.path())));
                    self.mounted = now;
                }
                Msg::Proton => self.proton_moved = true,
                Msg::Found(label, found) => _ = self.found.insert(label, found),
                Msg::Usage(name, u) => match u {
                    Some(u) => {
                        self.usage.insert(name, u);
                    }
                    None => {
                        self.usage.remove(&name);
                    }
                },
                Msg::Done(name, res) => {
                    let wants_open = self.busy.remove(&name).unwrap_or(false);
                    match res {
                        Ok(()) => {
                            self.errors.remove(&name);
                            self.mounted = cd::mounted(&cd::Real.mountinfo(), &self.list);
                            if let Some(d) = self.list.iter().find(|d| d.name == name) {
                                let up = self.mounted.iter().any(|m| m == d.path());
                                if wants_open && up {
                                    open = Some(d.path().to_path_buf());
                                }
                                say = Some(format!("{} is {}", d.label(), if up { "connected" } else { "disconnected" }));
                            }
                        }
                        Err(e) => {
                            say = Some(e.clone());
                            self.errors.insert(name, e);
                        }
                    }
                }
            }
        }
        self.ask_usage(ctx);
        (open, say)
    }

    /// Asks each mounted remote what it holds, on a thread, when it was not asked in the last USAGE_EVERY.
    fn ask_usage(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        for d in &self.list {
            let mounted = matches!(d.kind, Kind::Remote { .. }) && self.mounted.iter().any(|m| m == d.path());
            if !mounted || self.asked.get(&d.name).is_some_and(|t| now.duration_since(*t) < USAGE_EVERY) {
                continue;
            }
            self.asked.insert(d.name.clone(), now);
            let (tx, c, name) = (self.tx.clone(), ctx.clone(), d.name.clone());
            std::thread::spawn(move || {
                let u = cd::about(&cd::Real, &name);
                if tx.send(Msg::Usage(name, u)).is_ok() {
                    c.request_repaint();
                }
            });
        }
    }

    /// A mounted drive's bar and its words ("5 GB used of 15 GB"), when its service says.
    fn usage_of(&self, d: &Drive) -> (Option<f32>, Option<String>) {
        match self.usage.get(&d.name) {
            Some(u) => usage_view(u),
            None => (None, None),
        }
    }

    /// The files that are not in the drive with this label yet, when there are any.
    pub(crate) fn not_in(&self, label: &str) -> Option<NotIn> {
        self.found.get(label).map(|f| f.not_in).filter(|n| n.files > 0)
    }

    /// How many uploads failed so far, and the label of the first drive that has one.
    pub(crate) fn failed(&self) -> Option<(usize, &str)> {
        let first = self.found.iter().find(|(_, f)| f.not_in.failed > 0)?.0;
        Some((self.found.values().map(|f| f.not_in.failed).sum(), first))
    }

    /// The drive with this label.
    pub(crate) fn labeled(&self, label: &str) -> Option<Drive> {
        let proton = proton_drive();
        if proton.label() == label {
            return Some(proton);
        }
        // (a sync app's folder may have the name of a remote: nothing waits for it)
        self.list.iter().find(|d| d.provider().is_some() && d.label() == label).cloned()
    }

    /// How much of a file of a mounted drive is on this computer: none, as long as that is not known. None for a file of no such drive.
    pub(crate) fn avail(&self, path: &Path, size: u64) -> Option<cloud::Avail> {
        let on = self.list.iter().filter(|d| matches!(d.kind, Kind::Remote { .. }) && self.mounted.iter().any(|m| m == d.path()));
        let (drive, rel) = on.filter_map(|d| Some((d, path.strip_prefix(d.path()).ok()?))).next()?;
        let cache = self.found.get(drive.label()).and_then(|f| f.cache.as_ref());
        Some(cache.map_or(cloud::Avail::Cloud, |cache| cloud::cached_state(cache, rel, size)))
    }

    pub(crate) fn state(&self, d: &Drive) -> cd::State {
        cd::state_of(d, &self.mounted, None, None, &places::folder)
    }

    /// Mounts (`up`) or unmounts a drive on a thread; mounting waits up to 20 seconds for the folder to be mounted.
    pub(crate) fn mount(&mut self, ctx: &egui::Context, name: &str, up: bool, open: bool) {
        let Some(d) = self.list.iter().find(|d| d.name == name).cloned() else { return };
        if self.busy.contains_key(name) {
            return;
        }
        self.busy.insert(name.to_string(), open);
        let (tx, c) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let sys = cd::Real;
            let res = if up {
                cd::mount(&sys, &cd::Paths::user(), &d).and_then(|()| {
                    for _ in 0..40 {
                        if !cd::mounted(&sys.mountinfo(), [&d]).is_empty() {
                            return Ok(());
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Err(format!("Couldn't connect {}. To see why, go to Settings > Cloud storage", d.label()))
                })
            } else {
                cd::unmount(&sys, &d)
            };
            let _ = tx.send(Msg::Done(d.name.clone(), res));
            c.request_repaint();
        });
    }
}

/// Proton Drive, at the folder where it is looked for first.
pub(crate) fn proton_drive() -> Drive {
    let mount = places::proton_drive_candidates().into_iter().next().unwrap_or_default();
    Drive { name: cd::PROTON_REMOTE.into(), kind: Kind::Remote { provider: cd::PROTON_TYPE.into(), mount } }
}

/// What the watcher knows.
struct Watch {
    mounted: Vec<PathBuf>,
    proton: DriveWatch,
    others: Vec<DriveWatch>,
}

impl Watch {
    fn new(mounted: Vec<PathBuf>) -> Watch {
        let proton = DriveWatch { mount: places::proton_mount(), ..DriveWatch::new(proton_drive()) };
        Watch { mounted, proton, others: vec![] }
    }

    /// Looks at all of them once: what is new.
    fn look(&mut self, w: &Watched) -> Vec<Msg> {
        let mut news = vec![];
        if let Some(added) = w.proton {
            let mount = places::proton_mount();
            if mount != self.proton.mount {
                news.push(Msg::Proton);
            }
            news.extend(self.proton.look(mount, added));
        }
        self.others.retain(|o| w.drives.contains(&o.drive));
        for d in &w.drives {
            if !self.others.iter().any(|o| o.drive == *d) {
                self.others.push(DriveWatch::new(d.clone()));
            }
        }
        if !w.drives.is_empty() {
            let info = places::mountinfo();
            let now = cd::mounted(&info, &w.drives);
            if now != self.mounted {
                self.mounted.clone_from(&now);
                news.push(Msg::Mounted(now));
            }
            for o in &mut self.others {
                let mount = drives::mounted(&info, &o.drive).then(|| o.drive.path().to_path_buf());
                news.extend(o.look(mount, true));
            }
        }
        news
    }
}

/// What the watcher knows of a drive.
struct DriveWatch {
    drive: Drive,
    mount: Option<PathBuf>,
    /// The changes in rclone's cache. They are read once when the drive goes away: until it is back there come no others.
    cached: Option<Vec<PathBuf>>,
    /// What rclone had to upload at the last count, by its numbers.
    queued: HashSet<u64>,
    found: Option<Found>,
    count_at: Option<Instant>,
}

impl DriveWatch {
    fn new(drive: Drive) -> DriveWatch {
        DriveWatch { drive, mount: None, cached: None, queued: HashSet::new(), found: None, count_at: None }
    }

    /// The drive is mounted at `mount` now, or it is not: what is new about it. `added`: false of a Proton Drive that was not added; its
    /// folder may be a copy another program keeps, and only what was set aside counts.
    fn look(&mut self, mount: Option<PathBuf>, added: bool) -> Option<Msg> {
        if mount != self.mount {
            (self.mount, self.cached, self.count_at) = (mount, None, None);
            self.queued.clear();
        }
        let mut found = self.found.clone().unwrap_or_default();
        found.why = if self.mount.is_none() { cd::why(&cd::Paths::user(), &self.drive) } else { None };
        if self.count_at.is_none_or(|t| Instant::now() >= t) {
            found.not_in = self.count(added)?;
            found.cache = CloudDrive::new(self.drive.clone()).and_then(|d| d.cache());
        }
        (self.found.as_ref() != Some(&found)).then(|| {
            self.found = Some(found.clone());
            Msg::Found(self.drive.label().into(), found)
        })
    }

    /// Now and then: how many files are not in it yet.
    fn count(&mut self, added: bool) -> Option<NotIn> {
        let (start, drive) = (Instant::now(), CloudDrive::new(self.drive.clone())?);
        let (mut names, mut failed) = (HashSet::new(), HashSet::new());
        for a in held::aside(&drive.places) {
            failed.extend(a.why.is_some().then(|| a.rel.clone()));
            names.insert(a.rel);
        }
        let mut here = 0;
        if added {
            // a file that was set aside is counted there, until it is uploaded
            names.extend(drive.left_behind());
            if self.mount.is_some() {
                let queue = cloud::upload_queue_at(&drive.socket).unwrap_or_default();
                let errors = uploads::errors(&drive.socket, &queue);
                // every save is in the queue for a moment: what was there at the last count as well takes longer
                let waits = |i: &&cloud::QueueItem| uploads::failed(i, &errors) || self.queued.contains(&i.id);
                names.extend(queue.iter().filter(waits).map(|i| PathBuf::from(&i.name)));
                failed.extend(queue.iter().filter(|i| uploads::failed(i, &errors)).map(|i| PathBuf::from(&i.name)));
                self.queued = queue.iter().map(|i| i.id).collect();
            } else {
                let records = drive.cache().map(|(_, records)| records).unwrap_or_default();
                let cached = self.cached.get_or_insert_with(|| held::waiting(&records));
                // the person may have stopped one of them
                cached.retain(|rel| std::fs::symlink_metadata(records.join(rel)).is_ok());
                names.extend(cached.iter().cloned());
                here = drive.saved_here();
            }
        }
        // what failed is news only while the drive is on: off, all of it waits for that
        let failed = if self.mount.is_some() { failed.len() } else { 0 };
        // a count that takes long, over many files, is made less often
        self.count_at = Some(start + COUNT_EVERY.max(start.elapsed() * 100));
        Some(NotIn { files: names.len() + here, failed })
    }
}

/// The bar (how full, 0 to 1) and the words for what a drive holds.
fn usage_view(u: &cd::Usage) -> (Option<f32>, Option<String>) {
    match u.total {
        Some(t) => (
            Some((u.used as f64 / t as f64).clamp(0.0, 1.0) as f32),
            Some(format!("{} used of {}", listing::human_size(u.used), listing::human_size(t))),
        ),
        None => (None, Some(format!("{} used", listing::human_size(u.used)))),
    }
}

/// Opens Settings on its Cloud storage page.
pub(crate) fn open_settings() -> Result<(), String> {
    std::process::Command::new("yggdrasil-settings")
        .arg("cloudstorage")
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't open Settings: {e}"))
}

/// The theme icon names for a provider (the drawn cloud when the theme has none).
fn provider_icons(provider: Option<&str>) -> &'static [&'static str] {
    match provider {
        Some("drive") => &["google-drive", "folder-gdrive", "folder-cloud"],
        Some("onedrive") => &["onedrive", "folder-onedrive", "folder-cloud"],
        Some("dropbox") => &["dropbox", "folder-dropbox", "folder-cloud"],
        Some("webdav") => &["nextcloud", "folder-nextcloud", "folder-cloud"],
        _ => &["folder-cloud"],
    }
}

impl App {
    /// Once Proton Drive came up or went away: its row, and the tabs in its folder, which is another folder from then on.
    pub(crate) fn follow_proton(&mut self) {
        if !std::mem::take(&mut self.cloud_drives.proton_moved) {
            return;
        }
        self.read_proton();
        let (drive, hidden) = (proton_drive(), self.st.show_hidden);
        for p in &mut self.panes {
            p.reload(hidden, |dir| dir.starts_with(drive.path()));
            if p.cur().dir().starts_with(drive.path()) {
                (p.watch, p.unwatched) = (None, None);
            }
        }
    }

    /// Under a drive's row: how many files are not in it yet, and how many of them failed. A click lists them.
    pub(crate) fn not_in_drive_row(&self, ui: &mut egui::Ui, pal: &Palette, label: &str, actions: &mut Vec<Action>) {
        let Some(NotIn { files: n, failed }) = self.cloud_drives.not_in(label) else { return };
        let (mut text, mut full) = (format!("{} not in {label} yet", files(n)), String::new());
        if failed > 0 {
            // the drive's name is right above, and there is no room for more
            full = format!("{text}, {failed} failed. ");
            text = format!("{} waiting, {failed} failed", files(n));
        }
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, if failed > 0 { full.trim_end() } else { &text }));
        if r.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
        }
        ui.painter().circle_filled(pos2(rect.left() + 17.0, rect.center().y), 3.5, if failed > 0 { pal.red } else { pal.amber });
        ui.painter().with_clip_rect(rect.shrink2(vec2(4.0, 0.0))).text(
            pos2(rect.left() + 34.0, rect.center().y),
            Align2::LEFT_CENTER,
            &text,
            FontId::proportional(12.5),
            pal.dim,
        );
        if r.clicked() {
            actions.push(Action::ShowWaiting(label.into()));
        }
        r.on_hover_text(format!("{full}Only on your computer so far. Click to see them."));
    }

    /// In the bottom bar, where the transfers are: how many uploads to cloud drives failed. A click lists them.
    pub(crate) fn failed_uploads(drives: &CloudDrives, ui: &mut egui::Ui, pal: &Palette, actions: &mut Vec<Action>) {
        let Some((n, label)) = drives.failed() else { return };
        let text = RichText::new(format!("{n} upload{} failed", if n == 1 { "" } else { "s" })).color(pal.red).strong();
        let r = ui.add(egui::Button::new(text).frame(false)).on_hover_text("Show which files failed and why");
        if r.clicked() {
            actions.push(Action::ShowWaiting(label.into()));
        }
        ui.add_space(8.0);
    }

    /// The made-up list for the screenshots, and the line and the label that lead to it ([`waitlist::WaitList::demo`]).
    #[cfg(debug_assertions)]
    pub(crate) fn demo_uploads(&mut self, mode: &str) {
        let (drive, failed) = (proton_drive(), if mode == "off" { 0 } else { 3 });
        let found = Found { not_in: NotIn { files: 5, failed }, ..Found::default() };
        self.cloud_drives.found.insert(drive.label().into(), found);
        self.wait_list = (mode != "closed").then(|| waitlist::WaitList::demo(drive, mode));
    }

    /// The cloud drives' rows under Cloud storage: a mounted drive (or a sync app's folder that is there) opens on a click; one not
    /// mounted is greyed and mounts on a click or with Connect on right-click.
    pub(crate) fn cloud_drive_rows(&self, ui: &mut egui::Ui, pal: &Palette, actions: &mut Vec<Action>) {
        for d in &self.cloud_drives.list {
            let state = self.cloud_drives.state(d);
            let busy = self.cloud_drives.busy.contains_key(&d.name);
            let is_remote = matches!(d.kind, Kind::Remote { .. });
            // a sync app's folder may be called Proton Drive
            let why = || self.cloud_drives.found.get(d.label()).filter(|_| is_remote)?.why.as_ref();
            let error = self.cloud_drives.errors.get(&d.name).or_else(why);
            let selected = {
                let p = &self.panes[self.focus];
                p.tabs[p.active].dir() == d.path()
            };
            let label = if busy {
                format!("{} ({})", d.label(), if state.usable() { "disconnecting..." } else { "connecting..." })
            } else {
                d.label().to_string()
            };
            let (full, held) = if state == cd::State::Mounted { self.cloud_drives.usage_of(d) } else { (None, None) };
            // the bar turns red when the drive is nearly full, as a disk's does
            let bar = full.map(|f| (f, if f > 0.9 { pal.red } else { pal.accent }));
            let r = if state.usable() {
                side_row(ui, pal, Icon::Cloud, pal.dim, provider_icons(d.provider()), &label, selected, bar)
            } else {
                ui.scope(|ui| {
                    ui.multiply_opacity(0.5);
                    side_row(ui, pal, Icon::Cloud, pal.dim, provider_icons(d.provider()), &label, selected, None)
                })
                .inner
            };
            // the state as a dot: green mounted, red an error
            let dot = if error.is_some() || state.is_error() {
                Some(pal.red)
            } else if state == cd::State::Mounted {
                Some(pal.green)
            } else {
                None
            };
            if let Some(c) = dot {
                ui.painter().circle_filled(pos2(r.rect.right() - 12.0, r.rect.top() + 14.0), 3.5, c);
            }
            let kind = d.provider().map(cd::provider_label).unwrap_or("Folder from a sync app");
            let tip = match (error, state) {
                (Some(e), _) => format!("{kind}: {e}"),
                (None, s) if s.usable() => match &held {
                    Some(h) => format!("{kind}: {}, {h}\n{}", s.label(), d.path().display()),
                    None => format!("{kind}: {}\n{}", s.label(), d.path().display()),
                },
                (None, cd::State::Missing) => format!("{kind}: the folder {} can't be found", d.path().display()),
                (None, s) => format!("{kind}: {}. Click to connect", s.label()),
            };
            let r = r.on_hover_text(tip);
            if r.clicked() && !busy {
                if state.usable() {
                    actions.push(Action::Go(self.focus, d.path().to_path_buf()));
                } else if is_remote {
                    actions.push(Action::CloudMount(d.name.clone(), true));
                }
            }
            if r.middle_clicked() && state.usable() {
                actions.push(Action::OpenTab(self.focus, d.path().to_path_buf()));
            }
            if state.usable() {
                if let Some(p) = drop_on(&r, d.path(), Opens::InFocus) {
                    actions.push(Action::Move(p, d.path().to_path_buf()));
                }
            }
            r.context_menu(|ui| {
                if ui.add_enabled(state.usable(), egui::Button::new("Open")).clicked() {
                    actions.push(Action::Go(self.focus, d.path().to_path_buf()));
                    ui.close();
                }
                if is_remote {
                    let mounted = state == cd::State::Mounted;
                    if ui.add_enabled(!busy && !mounted, egui::Button::new("Connect")).clicked() {
                        actions.push(Action::CloudMount(d.name.clone(), false));
                        ui.close();
                    }
                    if ui.add_enabled(!busy && mounted, egui::Button::new("Disconnect")).clicked() {
                        actions.push(Action::CloudUnmount(d.name.clone()));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Manage cloud drives...").clicked() {
                    actions.push(Action::ManageCloud);
                    ui.close();
                }
            });
            if is_remote {
                self.not_in_drive_row(ui, pal, d.label(), actions);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// How many files are not in the drive, and how many failed, as the watcher counts them with the drive at `mount`, and again after
    /// each of `then`.
    pub(crate) fn counts<const N: usize>(drive: &Drive, mount: Option<&Path>, then: [&dyn Fn(); N]) -> [(usize, usize); N] {
        let mut watch = DriveWatch::new(drive.clone());
        then.map(|then| {
            then();
            watch.count_at = None;
            watch.look(mount.map(Path::to_path_buf), true);
            let NotIn { files, failed } = watch.found.as_ref().unwrap().not_in;
            (files, failed)
        })
    }

    fn remote(name: &str) -> Drive {
        Drive { name: name.into(), kind: Kind::Remote { provider: "drive".into(), mount: Path::new("/nowhere").join(name) } }
    }

    #[test]
    fn only_the_drives_in_the_list_are_looked_at() {
        let mut watch = Watch::new(vec![]);
        for drives in [vec![remote("work"), remote("mail")], vec![remote("mail")], vec![]] {
            watch.look(&Watched { drives: drives.clone(), proton: None });
            assert_eq!(watch.others.iter().map(|o| o.drive.clone()).collect::<Vec<_>>(), drives);
        }
    }

    /// A count walks through all that waits.
    #[test]
    fn files_are_counted_when_a_drive_comes_or_goes_and_else_now_and_then() {
        let mut watch = DriveWatch::new(remote("work"));
        let mut look = |mount: Option<&str>| {
            watch.look(mount.map(PathBuf::from), true);
            watch.count_at.unwrap()
        };
        let first = look(None);
        assert_eq!(look(None), first, "not at every look");
        let on = look(Some("/nowhere/work"));
        assert!(on > first && look(Some("/nowhere/work")) == on && look(None) > on);
    }

    /// The line under a drive says it, and the bottom bar.
    #[test]
    fn the_failed_uploads_of_all_drives_are_counted() {
        let mut c = CloudDrives::new(false);
        c.found.clear();
        assert_eq!(c.failed(), None);
        for (label, files, failed) in [("mail", 2, 0), ("work", 3, 2), ("zoo", 1, 1)] {
            c.found.insert(label.into(), Found { not_in: NotIn { files, failed }, ..Found::default() });
        }
        assert_eq!(c.failed(), Some((3, "work")));
    }

    #[test]
    fn a_drives_usage_is_a_bar_and_words() {
        let gb = 1 << 30;
        let (bar, words) = usage_view(&cd::Usage { used: 5 * gb, total: Some(15 * gb) });
        assert!((bar.unwrap() - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(words.unwrap(), format!("{} used of {}", listing::human_size(5 * gb), listing::human_size(15 * gb)));
        let (bar, words) = usage_view(&cd::Usage { used: gb, total: None });
        assert!(bar.is_none(), "no quota: no bar");
        assert_eq!(words.unwrap(), format!("{} used", listing::human_size(gb)));
        assert_eq!(usage_view(&cd::Usage { used: 20, total: Some(10) }).0, Some(1.0), "never past full");
    }
}
