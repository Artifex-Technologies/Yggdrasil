//! General > Storage > Free up space (`yggdrasil-settings storage:cleanup`): what can go, how much room it takes, and the tick that
//! says it may. packages/cleanup counts and removes; this is the page.
//!
//! - Quick cleanup is what programs make again by themselves: ticked from the start, but for the game shaders. Yours to decide (the
//!   trash, build folders, old downloads, big old files, duplicates) is never ticked from the start; its lists have a tick for each
//!   thing.
//! - The bar at the bottom says what is gained. Clean up asks with the whole list first, and exactly that list goes; afterwards the
//!   page says what was freed, and what stayed and why.
//! - A tick is for one thing, not for its name: another thing that gets the name is not ticked. A cleaning takes the ticks of
//!   Yours to decide with it, as what it moves to the trash is a new thing there.
//! - System files are the administrator's: their sizes are shown like the others', and cleaning them asks for the password once, first
//!   of all. Without it they stay, and the rest goes on. A helper removes them, which is told their kinds and nothing else.
//! - Counting runs on a thread of the lowest priority, waits while a game runs, and ends when the page is left. A cleaning that was
//!   confirmed goes on, and its result waits for the page; it ends half way when Settings is closed.
//! - A fixture's list is made up, and nothing is removed then (fixture.rs). The tests never reach the real home folder: they get an
//!   empty list, or bring a made-up home of their own.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, pos2, vec2, CornerRadius, FontId, Margin, Rect, RichText, Sense, Stroke, StrokeKind};
use yggdrasil_cleanup::{self as cleanup, system, Computer, Found, Item, Kind, Outcome, Places, Stop, Told};
use yggdrasil_conf::size::human_size;
use yggdrasil_ui::smallwin;
use yggdrasil_ui::theme::Palette;

use crate::cleanup_past::{self, Past};
use crate::{appmgr, ui, App, Page};

pub const TITLE: &str = "Free up space";
/// The word after `storage:` that opens this page.
pub const SUB: &str = "cleanup";

/// How many things of a list are drawn before "Show more".
const LIST_STEP: usize = 200;
/// How many lines of what could not be removed are shown.
const FAILED_SHOWN: usize = 50;

const QUICK: [Kind; 3] = [Kind::Caches, Kind::Previews, Kind::Shaders];
const YOURS: [Kind; 5] = [Kind::Trash, Kind::Builds, Kind::Downloads, Kind::Big, Kind::Duplicates];
/// Ticked from the start. (The shaders and the last two of the system's have a price.)
const STARTED: [Kind; 5] = [Kind::Caches, Kind::Previews, Kind::OldPackages, Kind::Logs, Kind::Crashes];
/// How many past cleanups are shown.
const PAST_SHOWN: usize = 5;
/// Removes the system's part, as root through pkexec (packages/cleanup, system.rs).
const HELPER: &str = "/usr/lib/yggdrasil/cleanup";

fn title(kind: Kind) -> &'static str {
    match kind {
        Kind::Caches => "Browser and app caches",
        Kind::Previews => "Picture previews",
        Kind::Shaders => "Game shaders",
        Kind::Trash => "Trash",
        Kind::Builds => "Build folders",
        Kind::Downloads => "Old downloads",
        Kind::Big => "Large old files",
        Kind::Duplicates => "Duplicate files",
        Kind::OldPackages => "Old packages",
        Kind::Logs => "Old logs",
        Kind::Crashes => "Crash reports",
        Kind::CurrentPackages => "Current packages",
        Kind::RestorePoints => "Old restore points",
    }
}

/// The things of this kind lie all over the home folder, each named by its way from there.
fn all_over(kind: Kind) -> bool {
    matches!(kind, Kind::Builds | Kind::Big | Kind::Duplicates)
}

fn of_system(kind: Kind) -> bool {
    Kind::SYSTEM.contains(&kind)
}

type CountSystem = fn(&Stop, &dyn Fn(Told));
type CleanSystem = fn(&[Kind]) -> Result<Vec<Outcome>, String>;

/// Counts the system's part, when there is a helper that can remove it.
fn count_system(stop: &Stop, tell: &dyn Fn(Told)) {
    if Path::new(HELPER).is_file() {
        system::count(&system::Machine::here(), stop, tell);
    }
}

/// Has the helper remove these kinds. Err: nothing of them went, and why.
fn clean_system(kinds: &[Kind]) -> Result<Vec<Outcome>, String> {
    let done = std::process::Command::new("pkexec").arg(HELPER).args(kinds.iter().map(|k| k.word())).output();
    let done = done.map_err(|e| system::refused(None, &e.to_string()))?;
    let read = done.status.success().then(|| system::read(&String::from_utf8_lossy(&done.stdout))).flatten();
    read.ok_or_else(|| system::refused(done.status.code(), &String::from_utf8_lossy(&done.stderr)))
}

/// This computer: the person's folders, and how to tell what is installed and what runs.
pub(crate) struct Here {
    places: Places,
    proc: PathBuf,
    installed: fn(&cleanup::App) -> bool,
    scopes: fn() -> Vec<String>,
    now: fn() -> i64,
    count_system: CountSystem,
    clean_system: CleanSystem,
    /// The file of the past cleanups.
    past: PathBuf,
}

impl Here {
    pub(crate) fn new() -> Here {
        let places = Places::new(&appmgr::home(), |v| std::env::var_os(v));
        let past = cleanup_past::path(&places.home, std::env::var_os("XDG_STATE_HOME"));
        let now = || jiff::Timestamp::now().as_second();
        Here { places, proc: "/proc".into(), installed, scopes: appmgr::running_units, now, count_system, clean_system, past }
    }

    pub(crate) fn with<T>(&self, f: impl FnOnce(&Computer) -> T) -> T {
        let games = yggdrasil_gametime::game_names(&std::fs::read_to_string(yggdrasil_gametime::CONFIG).unwrap_or_default());
        f(&Computer {
            proc: &self.proc,
            games: &games,
            installed: &self.installed,
            scopes: &self.scopes,
            in_scope: &|id, units| !appmgr::units_of(id, units).is_empty(),
            now: (self.now)(),
        })
    }
}

fn installed(app: &cleanup::App) -> bool {
    let dirs = appmgr::desktop_dirs();
    app.desktop.iter().any(|id| dirs.iter().any(|d| d.join(format!("{id}.desktop")).is_file()))
        || app.programs.iter().any(|p| crate::tools_ui::installed(p))
}

enum Source {
    Here(Arc<Here>),
    /// A fixture's list, or the tests' own: nothing is read and nothing removed.
    MadeUp(Vec<Found>),
}

impl Source {
    fn new() -> Source {
        match crate::fixture::get() {
            Some(f) => Source::MadeUp(made_up(&f.cleanup)),
            None if cfg!(test) => Source::MadeUp(Vec::new()),
            None => Source::Here(Arc::new(Here::new())),
        }
    }
}

/// A fixture's list as a count tells it.
fn made_up(list: &[crate::fixture::CleanupFixture]) -> Vec<Found> {
    Kind::ALL
        .into_iter()
        .map(|kind| {
            let item = |i: &crate::fixture::CleanupFixture| {
                let mut item = Item::new(&i.name, i.bytes, &i.folder);
                (item.day, item.open, item.parts) = (i.day.clone(), i.open, i.parts);
                item.note.clone_from(&i.note);
                item.partial = kind == Kind::RestorePoints;
                item
            };
            let items = list.iter().filter(|i| i.kind == kind.word()).map(item).collect();
            Found { kind, items, refused: Vec::new() }
        })
        .collect()
}

/// A count on its thread; dropped, it ends.
struct Count {
    told: Receiver<Told>,
    stop: Stop,
}

impl Drop for Count {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

struct Clean {
    /// How it went, and why the system's part stayed when it was to go.
    done: Receiver<(Vec<Outcome>, Option<String>)>,
    stop: Stop,
}

/// The question before anything goes: what was ticked when it was asked, which is what goes.
struct Ask {
    chosen: Vec<(Kind, Vec<Item>)>,
    gain: String,
    lines: Vec<Line>,
    /// where each line ends, in a list this wide
    ends: (f32, Vec<f32>),
    left_out: Option<String>,
}

enum Line {
    /// A kind, and what it takes.
    Kind(String, String),
    Thing(String, String),
}

pub struct Panel {
    source: Source,
    count: Option<Count>,
    /// The count waits for a game to end.
    waits: bool,
    found: BTreeMap<Kind, Found>,
    /// What is ticked, by its name, as it was then.
    ticked: BTreeMap<Kind, BTreeMap<OsString, Item>>,
    /// The kinds that were ticked from the start already: a later count leaves the ticks as they are.
    started: BTreeSet<Kind>,
    /// The kind whose list is open, and how much of it is drawn.
    open: Option<Kind>,
    drawn: usize,
    ask: Option<Ask>,
    clean: Option<Clean>,
    pub(crate) result: Option<Vec<Outcome>>,
    status: String,
    /// The past cleanups, the newest first.
    past: Vec<Past>,
    /// The window is so low that the page itself ends with what the bar says (`bar`).
    low: bool,
    /// Something was removed: Storage reads the disks again.
    cleaned: bool,
    /// The window was in front in the last frame.
    front: bool,
    look: Option<Receiver<BTreeSet<&'static str>>>,
}

impl App {
    /// The page's counting lives while the page is shown; a cleaning goes on until its result was seen.
    pub(crate) fn keep_cleanup(&mut self, ctx: &egui::Context) {
        if self.free_up {
            self.cleanup.get_or_insert_with(|| Panel::new(Source::new(), ctx)).poll(ctx);
        } else if let Some(p) = self.cleanup.take_if(|p| p.clean.is_none()) {
            if p.cleaned && self.page == Page::Storage {
                self.load(Page::Storage, ctx);
            }
        }
    }
}

impl Panel {
    fn new(source: Source, ctx: &egui::Context) -> Panel {
        let past = match &source {
            Source::Here(h) => cleanup_past::load(&h.past),
            Source::MadeUp(_) => {
                crate::fixture::get().map_or_else(Vec::new, |f| f.cleanups.iter().filter_map(|l| Past::parse(l)).collect())
            }
        };
        let mut p = Panel {
            past,
            source,
            count: None,
            waits: false,
            found: BTreeMap::new(),
            ticked: BTreeMap::new(),
            started: BTreeSet::new(),
            open: None,
            drawn: LIST_STEP,
            ask: None,
            clean: None,
            result: None,
            status: String::new(),
            low: false,
            cleaned: false,
            front: true,
            look: None,
        };
        p.recount(ctx);
        p
    }

    /// The list that is open, as the page's header names it.
    pub fn open_label(&self) -> Option<String> {
        self.open.map(|k| title(k).to_string())
    }

    /// Closes the list that is open; false when none is.
    pub fn close_list(&mut self) -> bool {
        self.open.take().is_some()
    }

    fn recount(&mut self, ctx: &egui::Context) {
        self.count = None;
        self.waits = false;
        self.found.clear();
        match &self.source {
            Source::MadeUp(found) => found.clone().into_iter().for_each(|f| self.take(f)),
            Source::Here(here) => {
                let (tx, told) = channel();
                let stop = Stop::default();
                let (here, stopped, ctx) = (here.clone(), stop.clone(), ctx.clone());
                std::thread::spawn(move || {
                    cleanup::background();
                    let tell = |t| {
                        let _ = tx.send(t);
                        ctx.request_repaint();
                    };
                    here.with(|pc| cleanup::count(&here.places, pc, &stopped, &tell));
                    (here.count_system)(&stopped, &tell);
                    // the end of the count is told by the channel's end
                    drop(tx);
                    ctx.request_repaint();
                });
                self.count = Some(Count { told, stop });
            }
        }
    }

    /// What a kind has: what makes itself again is ticked the first time, and a tick stays while its thing is there.
    fn take(&mut self, f: Found) {
        let first = self.started.insert(f.kind);
        let ticked = self.ticked.entry(f.kind).or_default();
        // (one of the system's is ticked as a whole, however many there are of it by now)
        if first && STARTED.contains(&f.kind) || of_system(f.kind) && !ticked.is_empty() {
            *ticked = f.items.iter().map(by_name).collect();
        } else {
            let there: BTreeMap<&OsStr, &Item> = f.items.iter().map(|i| (i.id.as_os_str(), i)).collect();
            ticked.retain(|id, was| there.get(id.as_os_str()).is_some_and(|i| i.same(was)));
        }
        self.found.insert(f.kind, f);
    }

    /// Takes in what the threads told, and looks again which apps are open when the window comes to the front.
    fn poll(&mut self, ctx: &egui::Context) {
        while let Some(c) = &self.count {
            match c.told.try_recv() {
                Ok(Told::Waits(w)) => self.waits = w,
                Ok(Told::Found(f)) => self.take(f),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.count = None,
            }
        }
        match self.clean.as_ref().map(|c| c.done.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(done) => {
                self.clean = None;
                self.cleaned = true;
                match done {
                    Ok((o, refused)) => {
                        if let (Some(new), Source::Here(here)) = (Past::of(&o), &self.source) {
                            // a history that cannot be written is no reason to say that the cleaning failed
                            self.past = cleanup_past::add(&here.past, new).unwrap_or_else(|_| std::mem::take(&mut self.past));
                        }
                        self.result = (!o.is_empty()).then_some(o);
                        self.status = refused.unwrap_or_default();
                    }
                    Err(_) => self.status = "The cleanup stopped before it finished.".into(),
                }
                self.recount(ctx);
            }
        }
        if let Some(open) = self.look.as_ref().and_then(|l| l.try_recv().ok()) {
            self.look = None;
            for kind in [Kind::Caches, Kind::Shaders] {
                let items = self.found.get_mut(&kind).into_iter().flat_map(|f| &mut f.items);
                items.for_each(|i| i.open = i.id.to_str().is_some_and(|n| open.contains(n)));
            }
        }
        let front = ctx.input(|i| i.viewport().focused) != Some(false);
        let came = front && !std::mem::replace(&mut self.front, front);
        if let (true, Source::Here(here)) = (came, &self.source) {
            let (tx, look) = channel();
            let (here, ctx) = (here.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(here.with(|pc| pc.open_apps()));
                ctx.request_repaint();
            });
            self.look = Some(look);
        }
    }

    fn items(&self, kind: Kind) -> &[Item] {
        self.found.get(&kind).map_or(&[], |f| &f.items)
    }

    fn is_ticked(&self, kind: Kind, item: &Item) -> bool {
        self.ticked.get(&kind).is_some_and(|t| t.contains_key(&item.id))
    }

    /// What goes when it is asked for now: what is ticked, without the apps that are open.
    fn chosen(&self) -> Vec<(Kind, Vec<&Item>)> {
        let of = |k: Kind| self.items(k).iter().filter(|i| !i.open && self.is_ticked(k, i)).collect::<Vec<_>>();
        Kind::ALL.into_iter().map(|k| (k, of(k))).filter(|(_, items)| !items.is_empty()).collect()
    }

    /// A kind's tick: over all that can go of it.
    fn tick(&self, kind: Kind) -> Tick {
        let can = self.items(kind).iter().filter(|i| !i.open);
        let (all, on) = can.fold((0, 0), |(all, on), i| (all + 1, on + usize::from(self.is_ticked(kind, i))));
        match (all, on) {
            (0, _) => Tick::Never,
            (_, 0) => Tick::Off,
            _ if all == on => Tick::On,
            _ => Tick::Some,
        }
    }

    /// The click on a kind's tick: all of it, or nothing when all was ticked.
    fn flip(&mut self, kind: Kind) {
        let on = self.tick(kind) != Tick::On;
        let ticked = if on { self.items(kind).iter().map(by_name).collect() } else { BTreeMap::new() };
        self.ticked.insert(kind, ticked);
        // the current packages do not go without the old ones
        match (kind, on) {
            (Kind::CurrentPackages, true) if self.tick(Kind::OldPackages) == Tick::Off => self.flip(Kind::OldPackages),
            (Kind::OldPackages, false) => drop(self.ticked.remove(&Kind::CurrentPackages)),
            _ => {}
        }
    }

    fn flip_item(&mut self, kind: Kind, item: &Item) {
        let ticked = self.ticked.entry(kind).or_default();
        if ticked.remove(&item.id).is_none() {
            ticked.extend([by_name(item)]);
        }
    }

    /// Opens a folder in Minos.
    fn view(&self, folder: &Path) {
        if matches!(self.source, Source::Here(_)) {
            crate::sys::spawn("minos", &[&folder.to_string_lossy()]);
        }
    }

    fn short(&self, path: &Path) -> String {
        let home = match &self.source {
            Source::Here(h) => path.strip_prefix(&h.places.home).ok(),
            Source::MadeUp(_) => None,
        };
        home.map_or_else(|| path.display().to_string(), |rel| format!("~/{}", rel.display()))
    }

    fn start(&mut self, ctx: &egui::Context, chosen: Vec<(Kind, Vec<Item>)>) {
        self.result = None;
        self.status.clear();
        self.open = None;
        let Source::Here(here) = &self.source else {
            self.status = "A made-up system (a fixture): nothing is changed.".into();
            return;
        };
        self.count = None;
        // what was ticked goes, and a download comes into the trash, maybe under the name of something ticked there
        // (nor is what has a price ticked again for the next time)
        let kept = |k: &Kind| QUICK.contains(k) || STARTED.contains(k);
        self.ticked.retain(|k, _| kept(k));
        let (tx, done) = channel();
        let stop = Stop::default();
        let (here, stopped, ctx) = (here.clone(), stop.clone(), ctx.clone());
        std::thread::spawn(move || {
            cleanup::background();
            let kinds: Vec<Kind> = chosen.iter().map(|(k, _)| *k).filter(|k| of_system(*k)).collect();
            // the password first: whoever clicked is still there
            let system = if kinds.is_empty() { Ok(Vec::new()) } else { (here.clean_system)(&kinds) };
            let (system, refused) = system.map_or_else(|why| (Vec::new(), Some(why)), |o| (o, None));
            let mut all = here.with(|pc| cleanup::clean(&here.places, pc, &chosen, &stopped));
            all.extend(system);
            let _ = tx.send((all, refused));
            ctx.request_repaint();
        });
        self.clean = Some(Clean { done, stop });
    }

    /// The bar under the page, always in view: what is gained, and Clean up. Not there while there is nothing to clean, and in a low
    /// window it is the end of the page instead, which would have no room over it. `left` is the page's own margin.
    pub fn bar(&mut self, ui: &mut egui::Ui, pal: &Palette, left: i8) {
        self.low = ui.available_height() < 280.0;
        if self.low || self.clean.is_none() && self.found.values().all(|f| f.items.is_empty()) {
            return;
        }
        let frame = egui::Frame::new().fill(pal.sidebar).inner_margin(Margin { left, right: 26, top: 4, bottom: 6 });
        let shown = egui::Panel::bottom("free-up-space").frame(frame).show(ui, |ui| self.gained(ui, pal));
        let top = shown.response.rect;
        ui.painter().hline(top.x_range(), top.top(), Stroke::new(1.0, pal.border));
    }

    /// What is gained, and Clean up; Stop while it cleans.
    fn gained(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let chosen = self.chosen();
        let (head, line) = match &self.clean {
            Some(_) => {
                ("Cleaning up\u{2026}".to_string(), "You can leave this page, but keep Settings open until it's finished.".to_string())
            }
            None => gain(&chosen),
        };
        let mut ask = false;
        let head = |ui: &mut egui::Ui| {
            ui.add(egui::Label::new(RichText::new(head).size(15.0).strong()).wrap());
        };
        let button = |ui: &mut egui::Ui| match &self.clean {
            Some(c) => {
                if ui::quiet(ui, pal, "Stop").clicked() {
                    c.stop.stop();
                }
            }
            None => ask = ui.add_enabled_ui(!chosen.is_empty(), |ui| ui::action(ui, pal, "Clean up")).inner.clicked(),
        };
        // as wide as the page's cards
        let width = ui.available_width().min(766.0);
        ui.allocate_ui(vec2(width, 0.0), |ui| ui::row_with(ui, pal, true, head, Some(&line), button));
        if ask {
            self.ask = Some(self.question());
        }
    }

    fn question(&self) -> Ask {
        let chosen = self.chosen();
        let all_trash = chosen.iter().all(|(k, _)| k.to_trash());
        let mut lines = Vec::new();
        for (kind, items) in &chosen {
            let much = match items.first() {
                Some(i) if *kind == Kind::RestorePoints => i.name(),
                _ => amount(items.iter().copied()),
            };
            // the sentence above them says what happens to most of them
            let to_trash = if kind.to_trash() && !all_trash { " (go to the trash)" } else { "" };
            lines.push(Line::Kind(format!("{}{to_trash}", title(*kind)), much));
            if *kind != Kind::Previews && !of_system(*kind) {
                lines.extend(items.iter().map(|i| Line::Thing(i.name(), amount([*i]))));
            }
        }
        let open = |k: Kind| self.items(k).iter().filter(move |i| i.open && self.is_ticked(k, i));
        let open: Vec<String> = [Kind::Caches, Kind::Shaders].into_iter().flat_map(open).map(Item::name).collect();
        let left_out = (!open.is_empty()).then(|| format!("Open apps will be skipped: {}.", listed(&open)));
        let gain = gain(&chosen).0;
        let chosen = chosen.into_iter().map(|(k, items)| (k, items.into_iter().cloned().collect())).collect();
        Ask { chosen, gain, lines, ends: Default::default(), left_out }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        if !self.status.is_empty() {
            ui.colored_label(pal.red, &self.status);
        }
        match self.open {
            _ if self.clean.is_some() => waiting(ui, "Cleaning up\u{2026}"),
            Some(kind) => self.list(ui, pal, kind),
            None => self.kinds(ui, pal),
        }
        if self.low && (self.clean.is_some() || self.found.values().any(|f| !f.items.is_empty())) {
            self.gained(ui, pal);
        }
        self.ask_window(ui.ctx(), pal);
    }

    fn kinds(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        if let Some(o) = &self.result {
            if result(ui, pal, o) {
                self.result = None;
            }
        }
        let (mut flip, mut open) = (None, None);
        for (head, kinds) in [
            ("Quick cleanup \u{b7} recreated when needed", &QUICK[..]),
            ("Your choice \u{b7} nothing here is selected for you", &YOURS[..]),
            ("System files \u{b7} you'll be asked for a password", &Kind::SYSTEM[..]),
        ] {
            let kinds: Vec<Kind> = kinds.iter().copied().filter(|k| !self.items(*k).is_empty()).collect();
            if kinds.is_empty() {
                continue;
            }
            ui::group(ui, pal, Some(head), |ui| {
                for (i, kind) in kinds.into_iter().enumerate() {
                    let items = self.items(kind);
                    // what is open does not go, so it does not count, unless there is nothing else
                    let none = items.iter().all(|i| i.open);
                    let row = Row {
                        name: title(kind),
                        about: about(kind, items),
                        size: match kind {
                            Kind::RestorePoints => "Unknown size".into(),
                            _ => amount(items.iter().filter(|i| none || !i.open)),
                        },
                        link: match kind {
                            k if YOURS.contains(&k) => "Choose",
                            k if of_system(k) => "",
                            _ => "View",
                        },
                    };
                    let (ticked, opened) = tick_row(ui, pal, i == 0, &row, self.tick(kind));
                    flip = flip.or(ticked.then_some(kind));
                    open = open.or(opened.then_some(kind));
                }
            });
        }
        if let Some(k) = flip {
            self.flip(k);
        }
        match open {
            // one folder, no list
            Some(Kind::Previews) => self.items(Kind::Previews).iter().for_each(|i| self.view(&i.folder)),
            Some(k) => {
                self.open = Some(k);
                self.drawn = LIST_STEP;
            }
            None => {}
        }
        if self.waits {
            ui.add_space(12.0);
            ui.label(RichText::new("A game is running. Sizes will be calculated when it ends.").color(pal.dim));
        } else if self.count.is_some() {
            waiting(ui, "Calculating sizes\u{2026}");
        } else if self.found.values().all(|f| f.items.is_empty()) {
            ui.add_space(12.0);
            ui.label("There's nothing to clean up.");
        }
        let refused: BTreeSet<&String> = self.found.values().flat_map(|f| &f.refused).collect();
        for line in refused {
            ui::footnote(ui, pal, line);
        }
        if !self.past.is_empty() {
            ui::group(ui, pal, Some("Past cleanups"), |ui| {
                for (i, p) in self.past.iter().take(PAST_SHOWN).enumerate() {
                    let kinds: Vec<String> = p.kinds.iter().map(|k| title(*k).to_string()).collect();
                    let freed = if p.freed > 0 { human_size(p.freed) } else { String::new() };
                    ui::row(ui, pal, i == 0, &day(&p.day), Some(&kinds.join(", ")), |ui| drop(ui.label(freed)));
                }
            });
        }
    }

    /// A kind's list: a tick for each app or thing.
    fn list(&mut self, ui: &mut egui::Ui, pal: &Palette, kind: Kind) {
        let items = self.items(kind);
        if items.is_empty() {
            ui.add_space(12.0);
            ui.label("There's nothing left here.");
            return;
        }
        let (mut flip_all, mut flip, mut view) = (false, None, None);
        let yours = YOURS.contains(&kind);
        ui::group(ui, pal, None, |ui| {
            if yours {
                let mut about = about(kind, items);
                if kind == Kind::Big {
                    about +=
                        &format!(" Disk images and virtual machine disks are included after {} days without changes.", cleanup::IMAGE_DAYS);
                }
                // where the folder is the same for all of them, it is opened from here
                let link = if all_over(kind) { "" } else { "View" };
                let row = Row { name: "All items", about, size: amount(items), link };
                let (ticked, opened) = tick_row(ui, pal, true, &row, self.tick(kind));
                flip_all = ticked;
                view = opened.then(|| items[0].folder.clone());
            }
            for (i, item) in items.iter().take(self.drawn).enumerate() {
                let about = match (&item.day, kind) {
                    _ if item.open => "Open now, so it will be skipped".to_string(),
                    (Some(d), Kind::Trash) => format!("Moved to the trash on {}", day(d)),
                    _ if kind == Kind::Duplicates => item.note.clone(),
                    (Some(d), _) if item.note.is_empty() => format!("Last changed {}", day(d)),
                    (Some(d), _) => format!("{}. Last changed {}.", item.note, day(d)),
                    (None, Kind::Trash) => String::new(),
                    (None, _) if item.parts => format!("Only the cache in {}", self.short(&item.folder)),
                    (None, _) => self.short(&item.folder),
                };
                let name = item.name();
                let link = if yours && !all_over(kind) { "" } else { "View" };
                let row = Row { name: &name, about, size: amount([item]), link };
                let tick = match (item.open, self.is_ticked(kind, item)) {
                    (true, _) => Tick::Never,
                    (_, true) => Tick::On,
                    _ => Tick::Off,
                };
                let (ticked, opened) = ui.push_id(&item.id, |ui| tick_row(ui, pal, i == 0 && !yours, &row, tick)).inner;
                if ticked {
                    flip = Some(item.clone());
                }
                if opened {
                    view = Some(item.folder.clone());
                }
            }
        });
        let more = items.len().saturating_sub(self.drawn);
        if let Some(f) = view {
            self.view(&f);
        }
        if flip_all {
            self.flip(kind);
        }
        if let Some(item) = flip {
            self.flip_item(kind, &item);
        }
        if more > 0 {
            ui.add_space(8.0);
            if ui::quiet(ui, pal, &format!("Show {} more", more.min(LIST_STEP))).clicked() {
                self.drawn += LIST_STEP;
            }
        }
    }

    /// "Clean up?": everything that goes, by name. Esc and a click beside it cancel, too.
    fn ask_window(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(ask) = &mut self.ask else { return };
        let mut answer = None;
        let screen = ctx.content_rect().size();
        let id = egui::Id::unique("cleanup-question");
        let frame = smallwin::frame(&ctx.global_style()).inner_margin(smallwin::MARGIN);
        let shown = ui::modal(id, "Clean up?", frame).show(ctx, |ui| {
            ui.set_width(440.0_f32.min(screen.x - 60.0));
            ui.label(RichText::new("Clean up?").size(16.0).strong());
            ui.add_space(6.0);
            // (when all of it goes to the trash, the first sentence has said so)
            let trashed = ask.chosen.iter().filter(|(k, _)| k.to_trash()).count();
            let goes = match trashed {
                0 => " These items will be deleted:",
                n if n == ask.chosen.len() => "",
                _ => " These items will be removed:",
            };
            ui.add(egui::Label::new(format!("{}.{goes}", ask.gain)).wrap());
            ui.add_space(8.0);
            let list = egui::Frame::new().stroke(Stroke::new(1.0, pal.border)).corner_radius(CornerRadius::same(8));
            list.inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                // always to be seen when there is more than fits
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                let area = egui::ScrollArea::vertical().max_height((screen.y * 0.45).min(320.0)).auto_shrink([false, true]);
                area.show_viewport(ui, |ui, view| {
                    // a long list by the keyboard: its lines take no focus
                    let page = |k| ui.input_mut(|i| i.count_and_consume_key(egui::Modifiers::NONE, k)) as f32 * 200.0;
                    ui.scroll_with_delta(vec2(0.0, page(egui::Key::PageUp) - page(egui::Key::PageDown)));
                    // each line is as high as its name is long; only those in view are drawn, for there can be thousands
                    if ask.ends.0 != ui.available_width() {
                        let mut end = 0.0;
                        let ends = ask.lines.iter().map(|l| {
                            end += line_height(ui, l);
                            end
                        });
                        ask.ends = (ui.available_width(), ends.collect());
                    }
                    let ends = &ask.ends.1;
                    ui.set_height(ends.last().copied().unwrap_or_default());
                    let top = ui.max_rect().top();
                    let first = ends.partition_point(|end| *end < view.top());
                    ui.skip_ahead_auto_ids(first);
                    for n in (first..ends.len()).take_while(|n| *n == 0 || ends[n - 1] < view.bottom()) {
                        let from = if n == 0 { 0.0 } else { ends[n - 1] };
                        let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top + from..=top + ends[n]);
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| line(ui, pal, &ask.lines[n], rect.height()));
                    }
                });
            });
            let mut say = |text: &str| {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(text).size(12.5)).wrap());
            };
            let goes = |kind| ask.chosen.iter().any(|(k, _)| *k == kind);
            let for_good = match (goes(Kind::Trash), goes(Kind::RestorePoints)) {
                (true, true) => "Items deleted from the trash and deleted restore points can't be recovered.",
                (true, false) => "Items deleted from the trash can't be recovered.",
                (false, true) => "Deleted restore points can't be recovered.",
                (false, false) => "",
            };
            if !for_good.is_empty() {
                say(for_good);
            }
            if goes(Kind::Builds) {
                say("Rebuilding a build folder takes time and often needs the internet.");
            }
            if goes(Kind::CurrentPackages) {
                say("You'll need the internet to reinstall any of the current packages.");
            }
            if ask.chosen.iter().any(|(k, _)| of_system(*k)) {
                say("Cleaning system files needs an administrator's password.");
            }
            if let Some(l) = &ask.left_out {
                say(l);
            }
            let yes = if for_good.is_empty() { smallwin::main("Clean up", true) } else { smallwin::dangerous("Clean up", true) };
            answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), yes]);
        });
        if answer == Some(true) {
            if let Some(ask) = self.ask.take() {
                self.start(ctx, ask.chosen);
            }
        } else if answer.is_some() || shown.should_close() {
            self.ask = None;
        }
    }
}

/// What a line of the question says: its name, the size at the right, and how far in it begins.
fn parts(l: &Line) -> (RichText, &str, f32) {
    match l {
        Line::Kind(kind, size) => (RichText::new(kind).strong(), size.as_str(), 0.0),
        Line::Thing(name, size) => (RichText::new(name), size.as_str(), 10.0),
    }
}

/// How high that line is: as its name is where it has room for it.
fn line_height(ui: &egui::Ui, l: &Line) -> f32 {
    let (name, size, dent) = parts(l);
    let high = |text: &str, font: f32, width: f32| {
        ui.painter().layout(text.to_string(), egui::FontId::proportional(font), egui::Color32::WHITE, width).size()
    };
    let size = high(size, 12.5, f32::INFINITY);
    let room = ui.available_width() - dent - size.x - 3.0 * ui.spacing().item_spacing.x;
    (high(name.text(), 13.0, room).y.max(size.y) + 4.0).max(22.0)
}

/// One line of the question: a kind in strong, or a thing with its size at the right.
fn line(ui: &mut egui::Ui, pal: &Palette, l: &Line, height: f32) {
    let (name, size, dent) = parts(l);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), height), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.set_min_height(height);
        if !size.is_empty() {
            ui.label(RichText::new(size).size(12.5).color(pal.dim));
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(dent);
            ui.add(egui::Label::new(name.size(13.0)).wrap());
        });
    });
}

/// A tick for this thing.
fn by_name(item: &Item) -> (OsString, Item) {
    (item.id.clone(), item.clone())
}

fn waiting(ui: &mut egui::Ui, text: &str) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(text);
    });
}

/// How cleaning went. True when Done was clicked.
fn result(ui: &mut egui::Ui, pal: &Palette, all: &[Outcome]) -> bool {
    let mut done = false;
    let (head, lines, failed) = told(all);
    ui::group(ui, pal, None, |ui| {
        let title = |ui: &mut egui::Ui| {
            let r = ui.add(egui::Label::new(RichText::new(&head).size(15.0).strong()).wrap());
            // read out when it appears
            ui.ctx().accesskit_node_builder(r.id, |n| n.set_live(egui::accesskit::Live::Polite));
        };
        let line = (!lines.is_empty()).then(|| lines.join(" "));
        ui::row_with(ui, pal, true, title, line.as_deref(), |ui| done = ui::quiet(ui, pal, "Done").clicked());
        for f in &failed {
            ui.add(egui::Label::new(RichText::new(f).size(12.0)).wrap());
        }
        if !failed.is_empty() {
            ui.add_space(6.0);
        }
    });
    done
}

/// The result in words: the head, the lines under it, and what could not be removed.
fn told(all: &[Outcome]) -> (String, Vec<String>, Vec<String>) {
    let freed: u64 = all.iter().map(|o| o.freed).sum();
    let trashed: u64 = all.iter().map(|o| o.trashed).sum();
    let moved: u64 = all.iter().map(|o| o.moved as u64).sum();
    let points: u64 = all.iter().map(|o| o.points).sum();
    let to_trash = (moved > 0).then(|| format!("{} moved to the trash", things(moved)));
    let gone = (points > 0).then(|| format!("{points} restore point{} deleted", if points == 1 { "" } else { "s" }));
    let mut lines = Vec::new();
    // what the head does not say
    let mut gone_line = gone.clone();
    let head = match (freed, to_trash) {
        (0, None) => gone_line.take().unwrap_or_else(|| "No space was freed".to_string()),
        (0, Some(to_trash)) => to_trash,
        (f, to_trash) => {
            lines.extend(to_trash.map(|t| t + "."));
            format!("{} freed", human_size(f))
        }
    };
    lines.extend(gone_line.map(|g| g + "."));
    if gone.is_some() {
        lines.push("The space will be freed gradually over the next few minutes.".into());
    }
    // none for a second name of a file whose first one stays where it is
    if trashed > 0 {
        lines.push(format!("Empty the trash to free up {}.", human_size(trashed)));
    }
    let open: Vec<String> = all.iter().flat_map(|o| o.left_out.clone()).collect();
    if !open.is_empty() {
        lines.push(format!("The caches of open apps were skipped: {}.", listed(&open)));
    }
    let count: u64 = all.iter().map(|o| o.failed_count).sum();
    let mut failed: Vec<String> = all.iter().flat_map(|o| o.failed.iter().cloned()).take(FAILED_SHOWN).collect();
    if count > 0 {
        lines.push(format!("{} couldn't be removed:", things(count)));
        let more = count - failed.len() as u64;
        if more > 0 {
            failed.push(format!("and {more} more"));
        }
    }
    (head, lines, failed)
}

fn things(n: u64) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

/// The bar's two lines for what is ticked. What goes to the trash gives no room back yet, so it is no gain.
fn gain(chosen: &[(Kind, Vec<&Item>)]) -> (String, String) {
    let (trash, gone): (Vec<_>, Vec<_>) = chosen.iter().partition(|(k, _)| k.to_trash());
    let all = |of: &[&(Kind, Vec<&Item>)]| cleanup::sum(of.iter().flat_map(|(_, items)| items.iter().copied()));
    let trashed = || format!("{} will go to the trash", least(all(&trash)));
    let gained = || match all(&gone) {
        (sum, false) => format!("You'll free up about {}", human_size(sum)),
        _ if gone.iter().all(|(k, _)| *k == Kind::RestorePoints) => "The space you'll free up isn't known yet".into(),
        more => format!("You'll free up {}", least(more)),
    };
    let head = match (gone.is_empty(), trash.is_empty()) {
        (true, true) => return ("Nothing selected".into(), "Select what you want to clean up.".into()),
        (true, false) => trashed(),
        (false, true) => gained(),
        (false, false) => format!("{}, and {}", gained(), trashed()),
    };
    let kinds = if chosen.len() == 1 { "1 category selected".into() } else { format!("{} categories selected", chosen.len()) };
    (head, format!("{kinds}. You'll see the full list before anything is deleted."))
}

/// What some items take together.
fn amount<'a>(items: impl IntoIterator<Item = &'a Item>) -> String {
    least(cleanup::sum(items))
}

/// A sum, and whether it may be more.
fn least((sum, more): (u64, bool)) -> String {
    if more {
        format!("at least {}", human_size(sum))
    } else {
        human_size(sum)
    }
}

/// The grey line of a kind.
fn about(kind: Kind, items: &[Item]) -> String {
    let open: Vec<String> = items.iter().filter(|i| i.open).map(Item::name).collect();
    let all_open = open.len() == items.len();
    let left = match (open, all_open) {
        (o, _) if o.is_empty() => String::new(),
        (o, true) => format!("Close {} to clear this.", listed(&o)),
        (o, false) => format!("Open apps will be skipped: {}.", listed(&o)),
    };
    match kind {
        Kind::Caches if all_open => left,
        Kind::Caches => {
            let all: Vec<String> = items.iter().map(Item::name).collect();
            format!("{}. {left}", listed(&all)).trim_end().to_string()
        }
        Kind::Previews => "Recreated when you open a folder".into(),
        Kind::Shaders if left.is_empty() => "Games may stutter the first time you play them again".into(),
        Kind::Shaders => format!("Games may stutter the first time you play them again. {left}"),
        Kind::Trash => {
            let count = if items.len() == 1 { "1 item".into() } else { format!("{} items", items.len()) };
            match items.iter().filter_map(|i| i.day.as_ref()).min() {
                Some(d) if items.len() == 1 => format!("{count}, from {}", day(d)),
                Some(d) => format!("{count}, oldest from {}", day(d)),
                None => count,
            }
        }
        Kind::Builds => format!("Not changed for {} days. Your project's tools can recreate them.", cleanup::BUILD_DAYS),
        Kind::Downloads => format!("Not changed for {} days. They go to the trash.", cleanup::OLD_DAYS),
        Kind::Big => {
            format!("Over {} GB, not changed for {} days. They go to the trash.", cleanup::BIG >> 30, cleanup::OLD_DAYS)
        }
        Kind::Duplicates => "Files with the same content. One copy is kept, and the rest go to the trash.".into(),
        Kind::OldPackages => "Downloaded earlier. The newest version of each is kept.".into(),
        Kind::Logs => format!("The last {} days are kept", system::LOG_DAYS),
        Kind::Crashes => "What was in memory when an app crashed".into(),
        Kind::CurrentPackages => "Clears every downloaded package. Your apps stay, but you'll need the internet to reinstall one.".into(),
        Kind::RestorePoints => {
            let count = items.first().map(Item::name).unwrap_or_default();
            format!("{count} created automatically. The newest, the ones from before the last updates, and your own are kept.")
        }
    }
}

/// "A", "A and B", "A, B, and C", "A, B, C, and 4 more".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [first @ .., last] if first.len() < 3 => format!("{}, and {last}", first.join(", ")),
        _ => format!("{}, and {} more", names[..3].join(", "), names.len() - 3),
    }
}

/// "2026-12-03" as "Dec 3" ("3 Dec" where the day is written first), with the year when it is another one than now.
fn day(d: &str) -> String {
    let Ok(date) = d.parse::<jiff::civil::Date>() else { return d.to_string() };
    let this = jiff::Zoned::now().year() == date.year();
    date.strftime(if this { yggdrasil_conf::dates::day() } else { yggdrasil_conf::dates::day_year() }).to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tick {
    Off,
    /// A part of what it stands for.
    Some,
    On,
    /// Nothing can be ticked: its app is open.
    Never,
}

struct Row<'a> {
    name: &'a str,
    about: String,
    size: String,
    /// "View", "Choose", or nothing.
    link: &'a str,
}

/// A row with a tick at its start, a size, and a word at its end that opens something. A click on the row anywhere else flips the
/// tick. True for each when it was clicked.
///
/// To screen readers the row is a check box named by its title, with the grey line and the size as its description, and the word a
/// button "View TITLE". Tab goes to the tick, then to the word, then to the next row, and scrolls each into view.
fn tick_row(ui: &mut egui::Ui, pal: &Palette, first: bool, row: &Row, tick: Tick) -> (bool, bool) {
    const BOX: f32 = 20.0;
    const DENT: f32 = BOX + 14.0;
    const GAP: f32 = 14.0;
    let width = ui.available_width();
    let accent = pal.accent.lerp_to_gamma(pal.text, 0.35);
    let p = &ui.painter().clone();
    let one = |text: &str, color| p.layout_no_wrap(text.to_string(), FontId::proportional(14.0), color);
    let word = |w: &str| one(&format!("{w} \u{203a}"), accent);
    // the sizes stand in one column whichever word follows them
    let words = word("View").size().x.max(word("Choose").size().x);
    let size = one(&row.size, if tick == Tick::Never { pal.dim } else { pal.text });
    // in a narrow window they are a line of their own under the text
    let beside = width - DENT - GAP - size.size().x - GAP - words;
    let under_it = beside < 120.0;
    let room = if under_it { width - DENT } else { beside };
    let wrap = |text: &str, pt, color| p.layout(text.to_string(), FontId::proportional(pt), color, room);
    let name = wrap(row.name, 14.0, pal.text);
    let about = (!row.about.is_empty()).then(|| wrap(&row.about, 12.0, pal.dim));
    let text = name.size().y + about.as_ref().map_or(0.0, |a| a.size().y + 2.0);
    let last = if under_it { size.size().y + 10.0 } else { 0.0 };
    let height = (text + 14.0).max(if about.is_some() { 50.0 } else { 40.0 }) + last;

    let can = tick != Tick::Never;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), if can { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| match tick {
        // without a state egui tells it as half ticked
        Tick::Some => egui::WidgetInfo::labeled(egui::Role::CheckBox, can, row.name),
        _ => egui::WidgetInfo::selected(egui::Role::CheckBox, can, tick == Tick::On, row.name),
    });
    ui.ctx().accesskit_node_builder(resp.id, |n| {
        n.set_description(if row.about.is_empty() { row.size.clone() } else { format!("{} {}", row.about, row.size) });
    });
    let open = (!row.link.is_empty()).then(|| {
        let top = if under_it { rect.bottom() - last - 6.0 } else { rect.top() + 1.0 };
        let at = Rect::from_min_max(pos2(rect.right() - words - GAP / 2.0, top), rect.max);
        let open = ui.interact(at, resp.id.with("open"), Sense::click());
        ui::opens_page(&open, &format!("{} {}", row.link, row.name), None);
        open
    });
    for r in [Some(&resp), open.as_ref()].into_iter().flatten().filter(|r| r.gained_focus()) {
        r.scroll_to_me(None);
    }

    if !first {
        p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, pal.border));
    }
    let mid = rect.center().y - last / 2.0;
    let square = Rect::from_center_size(pos2(rect.left() + BOX / 2.0, mid), vec2(BOX, BOX));
    let round = CornerRadius::same(6);
    match tick {
        Tick::On | Tick::Some => {
            p.rect_filled(square, round, pal.accent);
            if tick == Tick::On {
                crate::icons::paint(p, square.shrink(3.0), crate::icons::Icon::Check, pal.on_accent());
            } else {
                p.hline(square.shrink(5.0).x_range(), mid, Stroke::new(2.2, pal.on_accent()));
            }
        }
        Tick::Off => {
            let edge = if resp.hovered() { pal.text } else { pal.dim };
            p.rect_stroke(square, round, Stroke::new(1.2, edge), StrokeKind::Inside);
        }
        Tick::Never => {}
    }
    let ring = |r: Rect, round| p.rect_stroke(r, round, Stroke::new(1.5, accent), StrokeKind::Outside);
    if resp.has_focus() {
        ring(square.expand(2.0), CornerRadius::same(8));
    }
    let left = rect.left() + DENT;
    let top = mid - text / 2.0;
    let under = top + name.size().y + 2.0;
    p.galley(pos2(left, top), name, pal.text);
    if let Some(a) = about {
        p.galley(pos2(left, under), a, pal.dim);
    }
    let (size_at, line) =
        if under_it { (left, rect.bottom() - 7.0 - last / 2.0) } else { (rect.right() - words - GAP - size.size().x, mid) };
    p.galley(pos2(size_at, line - size.size().y / 2.0), size, pal.text);
    if let Some(open) = &open {
        let g = word(row.link);
        let at = Rect::from_min_size(pos2(rect.right() - g.size().x, line - g.size().y / 2.0), g.size());
        if open.hovered() {
            p.hline(at.x_range(), at.bottom(), Stroke::new(1.0, accent));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if open.has_focus() {
            ring(at.expand2(vec2(5.0, 3.0)), CornerRadius::same(5));
        }
        p.galley(at.min, g, accent);
    }
    (resp.clicked(), open.is_some_and(|o| o.clicked()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::accesskit::{Role, Toggled};
    use std::time::{Duration, Instant};
    use yggdrasil_ui::theme::palette;

    type Texts = Vec<(String, Rect)>;

    /// The list of the pictures' fixture.
    fn whole() -> Vec<Found> {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/system.json")).unwrap();
        made_up(&serde_json::from_str::<crate::fixture::Fixture>(&text).unwrap().cleanup)
    }

    /// The person's own part of it.
    fn example() -> Vec<Found> {
        whole().into_iter().filter(|f| !of_system(f.kind)).collect()
    }

    fn without(kinds: &[Kind]) -> Vec<Found> {
        example().into_iter().filter(|f| !kinds.contains(&f.kind)).collect()
    }

    struct Rig {
        ctx: egui::Context,
        panel: Panel,
        /// The width of the window (the page's alone: no sidebar here).
        width: f32,
    }

    impl Rig {
        fn new(source: Source) -> Rig {
            let ctx = egui::Context::default();
            Rig { panel: Panel::new(source, &ctx), ctx, width: 800.0 }
        }

        fn made_up(found: Vec<Found>) -> Rig {
            Rig::new(Source::MadeUp(found))
        }

        fn draw(panel: &mut Panel, ui: &mut egui::Ui) {
            let pal = palette(true);
            panel.poll(&ui.ctx().clone());
            panel.bar(ui, &pal, 32);
            egui::CentralPanel::default().show(ui, |ui| panel.show(ui, &pal));
        }

        /// A frame with these events, and what is drawn after it (the bar and the question find their size in their first frame).
        fn frame(&mut self, events: Vec<egui::Event>) -> Texts {
            let size = vec2(self.width, 2400.0);
            ui::headless::frame_in(&self.ctx, size, events, |ui| Rig::draw(&mut self.panel, ui));
            ui::headless::frame_in(&self.ctx, size, vec![], |ui| Rig::draw(&mut self.panel, ui))
        }

        fn click(&mut self, at: egui::Pos2) {
            ui::headless::click(at).into_iter().for_each(|e| {
                self.frame(e);
            });
        }

        fn press(&mut self, key: egui::Key) -> Texts {
            let key = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
            self.frame(vec![key(true)]);
            self.frame(vec![key(false)])
        }

        /// The page as a screen reader gets it: role, name, description, state, and whether it has the keyboard.
        fn tree(&mut self) -> Vec<(Role, String, String, Option<Toggled>, bool)> {
            self.ctx.enable_accesskit();
            let input =
                egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(self.width, 2400.0))), ..Default::default() };
            let out = self.ctx.run_ui(input, |ui| Rig::draw(&mut self.panel, ui));
            let update = out.platform_output.accesskit_update.clone().unwrap();
            out.drop_without_applying_deltas();
            let text = |t: Option<&str>| t.unwrap_or_default().to_string();
            update
                .nodes
                .iter()
                .map(|(id, n)| (n.role(), text(n.label()), text(n.description()), n.toggled(), *id == update.focus))
                .collect()
        }

        fn focused(&mut self) -> String {
            self.tree().into_iter().find(|n| n.4).unwrap().1
        }

        /// Frames until `done`, for what the threads tell.
        fn until(&mut self, done: impl Fn(&Panel) -> bool) -> Texts {
            let start = Instant::now();
            loop {
                let t = self.frame(vec![]);
                if done(&self.panel) {
                    // what came may have come between the two: once more, with every size known
                    return self.frame(vec![]);
                }
                assert!(start.elapsed() < Duration::from_secs(20), "waited too long: {t:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Of two texts the one with the date as this person's region writes it.
    fn here(month_first: &'static str, day_first: &'static str) -> &'static str {
        if yggdrasil_conf::dates::month_first() {
            month_first
        } else {
            day_first
        }
    }

    fn has(texts: &Texts, t: &str) -> bool {
        texts.iter().any(|(x, _)| x == t)
    }

    fn at(texts: &Texts, t: &str) -> egui::Pos2 {
        ui::headless::at(texts, t)
    }

    /// The question's own "Clean up", beside its Cancel.
    fn confirm(texts: &Texts) -> egui::Pos2 {
        let y = at(texts, "Cancel").y;
        texts.iter().find(|(t, r)| t == "Clean up" && (r.center().y - y).abs() < 5.0).expect("the question").1.center()
    }

    #[test]
    fn no_test_reaches_the_real_home_folder() {
        assert!(matches!(Source::new(), Source::MadeUp(found) if found.is_empty()));
    }

    #[test]
    fn the_kinds_with_their_sizes_and_what_is_gained() {
        let mut r = Rig::made_up(whole());
        let t = r.frame(vec![]);
        for text in [
            "Quick cleanup \u{b7} recreated when needed",
            "Browser and app caches",
            "Vivaldi, VS Code, Firefox, and 4 more. Open apps will be skipped: Vivaldi.",
            "10.6 GB",
            "Picture previews",
            "202 MB",
            "Game shaders",
            "Games may stutter the first time you play them again",
            "Your choice \u{b7} nothing here is selected for you",
            "Trash",
            here("6 items, oldest from Dec 3", "6 items, oldest from 3 Dec"),
            "13.4 GB",
            "Build folders",
            "Not changed for 7 days. Your project's tools can recreate them.",
            "17.5 GB",
            "Old downloads",
            "Not changed for 90 days. They go to the trash.",
            "Large old files",
            "Over 1 GB, not changed for 90 days. They go to the trash.",
            "92.1 GB",
            "Duplicate files",
            "Files with the same content. One copy is kept, and the rest go to the trash.",
            "System files \u{b7} you'll be asked for a password",
            "Old packages",
            "2.1 GB",
            "Old logs",
            "The last 14 days are kept",
            "Crash reports",
            "Current packages",
            "Old restore points",
            "29 created automatically. The newest, the ones from before the last updates, and your own are kept.",
            "Unknown size",
            "You'll free up about 14.8 GB",
            "5 categories selected. You'll see the full list before anything is deleted.",
        ] {
            assert!(has(&t, text) || text.contains("Dec") && t.iter().any(|(x, _)| x.starts_with(text)), "{text}: {t:?}");
        }
        assert!(!has(&t, "Calculating sizes\u{2026}") && !has(&t, "There's nothing to clean up."));
        // ticked from the start: what makes itself again, but not the shaders, and nothing that is the person's own
        let ticks = Kind::ALL.map(|k| r.panel.tick(k));
        let home = [Tick::On, Tick::On, Tick::Off, Tick::Off, Tick::Off, Tick::Off, Tick::Off, Tick::Off];
        let system = [Tick::On, Tick::On, Tick::On, Tick::Off, Tick::Off];
        assert_eq!(ticks.split_at(Kind::HOME.len()), (&home[..], &system[..]));
    }

    #[test]
    fn a_kind_with_nothing_in_it_is_not_shown_and_nothing_at_all_is_one_sentence() {
        let mut r = Rig::made_up(without(&[Kind::Trash, Kind::Builds, Kind::Downloads, Kind::Big, Kind::Duplicates, Kind::Shaders]));
        let t = r.frame(vec![]);
        assert!(has(&t, "Picture previews"));
        for gone in ["Trash", "Old downloads", "Game shaders", "Your choice \u{b7} nothing here is selected for you"] {
            assert!(!has(&t, gone), "{gone}");
        }
        // what is not there is not hinted at
        assert!(!t.iter().any(|(x, _)| ["Crash", "System", "Build", "Big", "Duplicate"].iter().any(|w| x.contains(w))), "{t:?}");
        let mut empty = Found { kind: Kind::Caches, items: vec![], refused: vec!["~/.cache was skipped: why".into()] };
        let t = Rig::made_up(vec![empty.clone()]).frame(vec![]);
        assert_eq!(t.iter().map(|(x, _)| x.as_str()).collect::<Vec<_>>(), ["There's nothing to clean up.", "~/.cache was skipped: why"]);
        empty.refused.clear();
        assert_eq!(Rig::made_up(vec![empty]).frame(vec![]).len(), 1, "one sentence, no bar, no button");
    }

    #[test]
    fn what_goes_to_the_trash_and_what_is_open_is_no_gain() {
        let mut r = Rig::made_up(example());
        r.panel.flip(Kind::Downloads);
        let t = r.frame(vec![]);
        assert!(has(&t, "You'll free up about 10.8 GB, and 1.1 GB will go to the trash"), "{t:?}");
        r.panel.flip(Kind::Caches);
        r.panel.flip(Kind::Previews);
        assert!(has(&r.frame(vec![]), "1.1 GB will go to the trash"));
        r.panel.flip(Kind::Downloads);
        let t = r.frame(vec![]);
        assert!(has(&t, "Nothing selected"));
        // with nothing ticked the button does nothing
        r.click(at(&t, "Clean up"));
        assert!(r.panel.ask.is_none());
        // the app is closed meanwhile: its cache counts, as it was ticked from the start
        r.panel.flip(Kind::Caches);
        let (tx, look) = channel();
        tx.send(BTreeSet::new()).unwrap();
        r.panel.look = Some(look);
        assert!(has(&r.frame(vec![]), "You'll free up about 15.4 GB"));
        // and an app opened meanwhile does not
        let (tx, look) = channel();
        tx.send(["Vivaldi", "VS Code", "Firefox", "yay", "npm", "pip", "Discord"].into()).unwrap();
        r.panel.look = Some(look);
        let t = r.frame(vec![]);
        assert!(has(&t, "Close Vivaldi, VS Code, Firefox, and 4 more to clear this."), "{t:?}");
        assert!(has(&t, "Nothing selected") && r.panel.tick(Kind::Caches) == Tick::Never);
    }

    #[test]
    fn a_question_lists_what_goes_and_only_that_goes() {
        let mut r = Rig::made_up(example());
        r.panel.flip(Kind::Trash);
        r.panel.flip(Kind::Downloads);
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        for text in [
            "Clean up?",
            "You'll free up about 24.2 GB, and 1.1 GB will go to the trash. These items will be removed:",
            "Browser and app caches",
            "VS Code",
            "202 MB",
            "13.4 GB",
            "Holiday video, first cut.mkv",
            "Items deleted from the trash can't be recovered.",
            "Open apps will be skipped: Vivaldi.",
        ] {
            assert!(has(&t, text), "{text}: {t:?}");
        }
        assert!(!has(&t, "Vivaldi") && r.panel.status.is_empty(), "nothing has happened yet");
        assert!(!has(&t, "Manual.pdf"), "below what fits");
        r.press(egui::Key::PageDown);
        // it glides there
        let t = (0..60).map(|_| r.frame(vec![])).last().unwrap();
        assert!(has(&t, "Old downloads (go to the trash)") && has(&t, "Manual.pdf"), "the keyboard scrolls the list: {t:?}");
        r.press(egui::Key::Enter);
        assert!(r.panel.ask.is_some(), "Enter does not delete");
        r.press(egui::Key::Tab);
        assert_eq!(r.focused(), "Cancel", "and Cancel comes first");
        // what a count finds while the question is open is not added to it
        let asked = r.panel.ask.as_ref().unwrap().chosen.clone();
        r.panel.started.clear();
        r.panel.take(Found { kind: Kind::Previews, items: vec![Item::new("Picture previews", 7_000_000_000, "/")], refused: vec![] });
        r.frame(vec![]);
        assert_eq!(r.panel.ask.as_ref().unwrap().chosen, asked);
        r.press(egui::Key::Escape);
        assert!(r.panel.ask.is_none() && r.panel.status.is_empty(), "Esc cancels");
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        r.click(at(&t, "Cancel"));
        assert!(r.panel.ask.is_none() && r.panel.status.is_empty(), "Cancel cancels");
        // a fixture changes nothing, and says so
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        r.click(confirm(&t));
        assert!(r.panel.ask.is_none() && r.panel.clean.is_none());
        assert!(has(&r.frame(vec![]), "A made-up system (a fixture): nothing is changed."));
    }

    #[test]
    fn each_thing_in_a_list_has_a_tick_of_its_own() {
        let mut r = Rig::made_up(example());
        let t = r.frame(vec![]);
        // Trash's Choose: the first of the two
        r.click(at(&t, "Choose \u{203a}"));
        assert_eq!(r.panel.open_label().as_deref(), Some("Trash"));
        let t = r.frame(vec![]);
        assert!(t.iter().any(|(x, _)| x.starts_with(here("Moved to the trash on Dec 9", "Moved to the trash on 9 Dec"))), "{t:?}");
        r.click(at(&t, "Screen recording.mp4"));
        assert_eq!(r.panel.tick(Kind::Trash), Tick::Some);
        assert_eq!(r.panel.chosen().iter().find(|c| c.0 == Kind::Trash).unwrap().1.len(), 1);
        r.click(at(&t, "All items"));
        assert_eq!(r.panel.tick(Kind::Trash), Tick::On);
        r.click(at(&t, "All items"));
        assert_eq!(r.panel.tick(Kind::Trash), Tick::Off);
        assert!(r.panel.close_list() && !r.panel.close_list());
        // an open app has no tick; the others are ticked one by one
        r.panel.open = Some(Kind::Caches);
        let t = r.frame(vec![]);
        assert!(
            has(&t, "Open now, so it will be skipped")
                && has(&t, "Only the cache in ~/.config/Code")
                && has(&t, "Only the cache in ~/.cache/yay")
        );
        r.click(at(&t, "Vivaldi"));
        assert_eq!(r.panel.tick(Kind::Caches), Tick::On);
        r.click(at(&t, "Firefox"));
        assert_eq!(r.panel.tick(Kind::Caches), Tick::Some);
        assert!(has(&r.frame(vec![]), "You'll free up about 7.2 GB"));
    }

    #[test]
    fn a_long_list_is_drawn_a_part_at_a_time() {
        let items = (0..450).map(|i| Item::new(format!("file {i}"), 1000, "/")).collect();
        let mut r = Rig::made_up(vec![Found { kind: Kind::Trash, items, refused: vec![] }]);
        r.panel.open = Some(Kind::Trash);
        // drawn far below the window, so counted by screen readers' nodes
        let rows = |r: &mut Rig| r.tree().iter().filter(|n| n.0 == Role::CheckBox).count();
        assert_eq!(rows(&mut r), 201);
        r.panel.drawn += LIST_STEP;
        assert_eq!(rows(&mut r), 401);
        // all of them go when all are ticked, and the question has a line for each
        r.panel.flip(Kind::Trash);
        assert_eq!(r.panel.question().lines.len(), 451);
    }

    /// What lies all over the home folder says where it is and what it is; each is ticked and looked at on its own.
    #[test]
    fn build_folders_big_files_and_duplicates_one_by_one() {
        let mut r = Rig::made_up(example());
        r.panel.open = Some(Kind::Builds);
        let t = r.frame(vec![]);
        let says = here("Cargo rebuilds it. Last changed Nov 21", "Cargo rebuilds it. Last changed 21 Nov");
        assert!(has(&t, "Projects/example-app/target") && t.iter().any(|(x, _)| x.starts_with(says)), "{t:?}");
        let named = |r: &mut Rig, what: &str| r.tree().into_iter().filter(|n| n.0 == Role::Button && n.1.starts_with(what)).count();
        assert_eq!(named(&mut r, "View "), 2, "each has a folder of its own");
        r.click(at(&t, "Projects/example-app/target"));
        r.panel.open = Some(Kind::Big);
        let t = r.frame(vec![]);
        assert!(t.iter().any(|(x, _)| x.starts_with("A virtual machine's disk. Last changed")), "{t:?}");
        assert!(t.iter().any(|(x, _)| x.starts_with(here("Last changed May 17", "Last changed 17 May"))), "{t:?}");
        r.click(at(&t, "Virtual machines/windows-11.qcow2"));
        r.panel.open = Some(Kind::Duplicates);
        let t = r.frame(vec![]);
        assert!(has(&t, "Same as Pictures/2026/coast.jpg, which is kept"), "{t:?}");
        r.panel.open = None;
        assert_eq!([Kind::Builds, Kind::Big, Kind::Duplicates].map(|k| r.panel.tick(k)), [Tick::Some, Tick::Some, Tick::Off]);
        let t = r.frame(vec![]);
        assert!(has(&t, "You'll free up about 27.6 GB, and 68.9 GB will go to the trash"), "{t:?}");
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        for line in [
            "Build folders",
            "16.8 GB",
            "Projects/example-app/target",
            "Large old files (go to the trash)",
            "68.9 GB",
            "Virtual machines/windows-11.qcow2",
            "Rebuilding a build folder takes time and often needs the internet.",
        ] {
            assert!(has(&t, line), "{line}: {t:?}");
        }
        assert!(!t.iter().any(|(x, _)| x.contains("can't be recovered")), "{t:?}");
    }

    #[test]
    fn every_row_tick_and_button_has_a_name() {
        let mut r = Rig::made_up(example());
        r.panel.flip_item(Kind::Trash, &Item::new("Draft.odt", 0, ""));
        let mut boxes: Vec<_> = r.tree().into_iter().filter(|n| n.0 == Role::CheckBox).map(|n| (n.1, n.3)).collect();
        boxes.sort_by(|a, b| a.0.cmp(&b.0));
        let want = [
            ("Browser and app caches", Toggled::True),
            ("Build folders", Toggled::False),
            ("Duplicate files", Toggled::False),
            ("Game shaders", Toggled::False),
            ("Large old files", Toggled::False),
            ("Old downloads", Toggled::False),
            ("Picture previews", Toggled::True),
            ("Trash", Toggled::Mixed),
        ];
        assert_eq!(boxes, want.map(|(n, t)| (n.to_string(), Some(t))));
        let tree = r.tree();
        let previews = tree.iter().find(|n| n.1 == "Picture previews").unwrap();
        assert_eq!(previews.2, "Recreated when you open a folder 202 MB");
        let buttons: Vec<_> = tree.iter().filter(|n| n.0 == Role::Button).map(|n| n.1.as_str()).collect();
        for b in [
            "Clean up",
            "View Browser and app caches",
            "View Picture previews",
            "View Game shaders",
            "Choose Trash",
            "Choose Old downloads",
        ] {
            assert!(buttons.contains(&b), "{b}: {buttons:?}");
        }
        for open in Kind::HOME {
            r.panel.open = Some(open);
            let tree = r.tree();
            assert!(tree.iter().filter(|n| matches!(n.0, Role::Button | Role::CheckBox)).all(|n| !n.1.is_empty()), "{tree:?}");
        }
        let vivaldi = |r: &mut Rig| {
            r.panel.open = Some(Kind::Caches);
            r.tree().into_iter().find(|n| n.1 == "Vivaldi").unwrap()
        };
        let (_, _, about, ticked, _) = vivaldi(&mut r);
        assert_eq!((about.as_str(), ticked), ("Open now, so it will be skipped 4.7 GB", Some(Toggled::False)));
        r.panel.result = Some(vec![Outcome { freed: 1_000_000, ..Outcome::new(Kind::Previews) }]);
        r.panel.open = None;
        assert!(r.tree().iter().any(|n| n.0 == Role::Button && n.1 == "Done"));
    }

    #[test]
    fn the_keyboard_reaches_everything_in_order() {
        let mut r = Rig::made_up(without(&[Kind::Shaders, Kind::Downloads]));
        r.tree();
        let order: Vec<String> = (0..7)
            .map(|_| {
                r.press(egui::Key::Tab);
                r.focused()
            })
            .collect();
        let want =
            ["Browser and app caches", "View Browser and app caches", "Picture previews", "View Picture previews", "Trash", "Choose Trash"];
        let start = order.iter().position(|n| n == want[0]).expect("reached");
        assert!(start <= 1, "after the bar's button at most: {order:?}");
        assert_eq!(order[start..start + want.len()], want, "{order:?}");
        // on Trash's Choose or the bar: back to Trash's tick
        while r.focused() != "Trash" {
            r.press(egui::Key::Tab);
        }
        r.press(egui::Key::Space);
        assert_eq!(r.panel.tick(Kind::Trash), Tick::On);
        r.press(egui::Key::Tab);
        r.press(egui::Key::Enter);
        assert_eq!(r.panel.open_label().as_deref(), Some("Trash"));
    }

    /// Text size 150% makes the window two thirds as wide in the page's own points: nothing overlaps, nothing is cut off.
    #[test]
    fn a_narrow_page_wraps() {
        for width in [800.0, 460.0, 380.0] {
            let mut r = Rig::made_up(example());
            r.width = width;
            let mut pages = vec![r.frame(vec![])];
            for k in [Kind::Caches, Kind::Trash, Kind::Builds, Kind::Big, Kind::Duplicates] {
                r.panel.open = Some(k);
                pages.push(r.frame(vec![]));
            }
            for t in pages {
                let page: Vec<_> = t.iter().filter(|(x, _)| !["Clean up"].contains(&x.as_str())).collect();
                for (i, (a, ra)) in page.iter().enumerate() {
                    assert!(ra.right() <= width - 8.0, "{width}: {a:?} ends at {}", ra.right());
                    for (b, rb) in &page[i + 1..] {
                        assert!(!ra.shrink(0.5).intersects(rb.shrink(0.5)), "{width}: {a:?} over {b:?}");
                    }
                }
            }
        }
    }

    /// A home folder in the temporary folder, as the page's own.
    struct Home(PathBuf);

    impl Home {
        fn new(tag: &str) -> Home {
            let p = std::env::temp_dir().join(format!("ygg-settings-cleanup-{tag}-{}", std::process::id()));
            std::fs::create_dir(&p).unwrap();
            std::fs::create_dir(p.join("proc")).unwrap();
            for f in ["home/.cache/thumbnails/large/a.png", "home/.local/share/Trash/files/old", "home/Documents/keep"] {
                let f = p.join(f);
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, vec![b'x'; 9000]).unwrap();
            }
            Home(p)
        }

        fn here(&self) -> Arc<Here> {
            Arc::new(self.its())
        }

        fn its(&self) -> Here {
            let places = Places::new(&self.0.join("home"), |_| None);
            // 91 days from now, when what is made here is an old download
            let now = || jiff::Timestamp::now().as_second() + 91 * 86_400;
            let past = self.0.join("state/cleanups");
            let (count_system, clean_system): (CountSystem, CleanSystem) = (|_, _| {}, |_| panic!("nothing of the system's was ticked"));
            Here { places, proc: self.0.join("proc"), installed: |_| false, scopes: Vec::new, now, count_system, clean_system, past }
        }

        /// A new file: another one than any that had this name before.
        fn file(&self, rel: &str, bytes: usize) -> PathBuf {
            let (new, at) = (self.0.join("new"), self.0.join("home").join(rel));
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&new, vec![b'x'; bytes]).unwrap();
            std::fs::rename(new, &at).unwrap();
            at
        }

        fn has(&self, rel: &str) -> bool {
            self.0.join("home").join(rel).exists()
        }

        fn game(&self) {
            std::fs::create_dir(self.0.join("proc/7")).unwrap();
            std::fs::write(self.0.join("proc/7/cmdline"), "gamescope\0").unwrap();
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cleaning_removes_what_was_confirmed_and_says_so() {
        let home = Home::new("clean");
        let mut r = Rig::new(Source::Here(home.here()));
        let t = r.until(|p| p.count.is_none());
        assert!(has(&t, "Picture previews") && has(&t, "Trash"), "{t:?}");
        // (whether a folder takes room of its own depends on the file system)
        let told = t.iter().find_map(|(x, _)| x.strip_prefix("You'll free up about ")).expect("what is gained");
        let freed = format!("{told} freed");
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        assert!(home.has(".cache/thumbnails/large/a.png"), "asked first");
        r.click(confirm(&t));
        let t = r.until(|p| p.result.is_some() && p.count.is_none());
        assert!(!home.has(".cache/thumbnails/large") && home.has(".local/share/Trash/files/old") && home.has("Documents/keep"));
        assert!(has(&t, &freed) && !has(&t, "Recreated when you open a folder") && has(&t, "Nothing selected"), "{t:?}");
        assert!(has(&t, "Past cleanups") && has(&t, "Picture previews"), "{t:?}");
        assert!(r.panel.cleaned);
        r.click(at(&t, "Done"));
        let t = r.frame(vec![]);
        assert!(!has(&t, &freed));
        // the trash: ticked by hand
        r.click(at(&t, "Trash"));
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        r.click(confirm(&t));
        let t = r.until(|p| p.result.is_some() && p.count.is_none());
        assert!(!home.has(".local/share/Trash/files/old") && has(&t, "There's nothing to clean up."), "{t:?}");
    }

    fn confirmed(r: &mut Rig) -> Texts {
        let t = r.frame(vec![]);
        r.click(confirm(&t));
        r.until(|p| p.result.is_some() && p.count.is_none())
    }

    /// What changes between the question and the click: nothing is added to the list, and another thing of a listed name stays.
    #[test]
    fn exactly_what_the_question_listed_goes() {
        let home = Home::new("listed");
        for f in ["Trash/files/first", "Trash/files/swapped", "Trash/files/not ticked"] {
            home.file(&format!(".local/share/{f}"), 9000);
        }
        for f in ["Downloads/first", "Downloads/swapped"] {
            home.file(f, 9000);
        }
        let mut r = Rig::new(Source::Here(home.here()));
        r.until(|p| p.count.is_none());
        r.panel.flip(Kind::Trash);
        r.panel.flip(Kind::Downloads);
        r.panel.flip_item(Kind::Trash, &Item::new("not ticked", 0, ""));
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let thing = |l: &Line| match l {
            Line::Thing(name, _) => Some(name.clone()),
            Line::Kind(..) => None,
        };
        let listed: Vec<String> = r.panel.ask.iter().flat_map(|a| a.lines.iter().filter_map(thing)).collect();
        assert_eq!(listed, ["first", "old", "swapped", "first", "swapped"]);
        // new things, other things under listed names, a new count, and other ticks, all behind the question
        for f in [".local/share/Trash/files/new", ".local/share/Trash/files/swapped", "Downloads/new", "Downloads/swapped"] {
            home.file(f, 9000);
        }
        r.panel.recount(&r.ctx.clone());
        r.until(|p| p.count.is_none());
        r.panel.flip(Kind::Trash);
        assert!(r.panel.chosen().iter().any(|(k, items)| *k == Kind::Trash && items.len() == 5), "all are ticked now");
        confirmed(&mut r);
        let failed: Vec<_> = r.panel.result.as_ref().unwrap().iter().flat_map(|o| o.failed.clone()).collect();
        assert_eq!(failed, ["swapped: it changed after it was shown, so it was kept"; 2]);
        let there = |dir: &str| {
            let names = std::fs::read_dir(home.0.join("home").join(dir)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
            names.collect::<BTreeSet<String>>()
        };
        // the first in the trash is the download that was moved there
        assert_eq!(there(".local/share/Trash/files"), ["first", "new", "not ticked", "swapped"].map(String::from).into());
        assert_eq!(there("Downloads"), ["new", "swapped"].map(String::from).into());
        assert!(!home.has(".cache/thumbnails/large"));
        assert_eq!((r.panel.tick(Kind::Trash), r.panel.tick(Kind::Downloads)), (Tick::Off, Tick::Off), "also of what was ticked and stays");
    }

    /// A tick is for a thing, not for its name.
    #[test]
    fn no_tick_passes_to_another_thing() {
        let home = Home::new("ticks");
        for f in [".local/share/Trash/files/a.iso", ".local/share/Trash/files/b", "Downloads/a.iso", "Downloads/c"] {
            home.file(f, 9000);
        }
        let mut r = Rig::new(Source::Here(home.here()));
        r.until(|p| p.count.is_none());
        r.panel.flip(Kind::Trash);
        r.panel.flip(Kind::Downloads);
        let ticked =
            |r: &Rig, kind| r.panel.chosen().iter().filter(|c| c.0 == kind).flat_map(|c| c.1.iter().map(|i| i.name())).collect::<Vec<_>>();
        assert_eq!(
            (ticked(&r, Kind::Trash), ticked(&r, Kind::Downloads)),
            (vec!["a.iso".into(), "b".into(), "old".into()], vec!["a.iso".into(), "c".into()])
        );
        // counted again without a cleaning: b changed and is the same thing, a.iso in the trash and c are others now, old is gone
        std::fs::write(home.0.join("home/.local/share/Trash/files/b"), "less").unwrap();
        home.file(".local/share/Trash/files/a.iso", 9000);
        home.file("Downloads/c", 9000);
        std::fs::remove_file(home.0.join("home/.local/share/Trash/files/old")).unwrap();
        r.panel.recount(&r.ctx.clone());
        r.until(|p| p.count.is_none());
        assert_eq!((ticked(&r, Kind::Trash), ticked(&r, Kind::Downloads)), (vec!["b".to_string()], vec!["a.iso".to_string()]));
        // a cleaning: the download gets the name that was ticked in the trash
        r.panel.flip(Kind::Trash);
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        confirmed(&mut r);
        assert!(home.has(".local/share/Trash/files/a.iso") && !home.has("Downloads/a.iso") && !home.has(".local/share/Trash/files/b"));
        assert_eq!((r.panel.items(Kind::Trash).len(), r.panel.tick(Kind::Trash), r.panel.tick(Kind::Downloads)), (1, Tick::Off, Tick::Off));
    }

    /// Two names of one file in the trash: with both ticked it is known what comes back, with one of them it is not.
    #[test]
    fn a_sum_that_is_known_is_said_as_it_is() {
        let home = Home::new("sum");
        let file = home.file(".local/share/Trash/files/a", 9000);
        std::fs::hard_link(&file, file.with_file_name("b")).unwrap();
        std::fs::remove_file(file.with_file_name("old")).unwrap();
        std::fs::remove_dir_all(home.0.join("home/.cache")).unwrap();
        let mut r = Rig::new(Source::Here(home.here()));
        let t = r.until(|p| p.count.is_none());
        assert!(has(&t, "12.0 KB"), "the trash as a whole: {t:?}");
        r.panel.flip(Kind::Trash);
        assert!(has(&r.frame(vec![]), "You'll free up about 12.0 KB"));
        r.panel.open = Some(Kind::Trash);
        let t = r.frame(vec![]);
        assert_eq!(t.iter().filter(|(x, _)| x == "at least 0 B").count(), 2, "{t:?}");
        r.click(at(&t, "a"));
        assert!(has(&r.frame(vec![]), "You'll free up at least 0 B"));
        r.click(at(&t, "a"));
        r.click(at(&t, "Clean up"));
        assert!(has(&confirmed(&mut r), "12.0 KB freed"));
        // what goes to the trash is no gain, and one that is not known is "at least" there too
        let mut part = Item::new("part", 21_000_000, "/");
        part.partial = true;
        let whole = Item::new("whole", 5_000_000, "/");
        let head = |of: &[(Kind, Vec<&Item>)]| gain(of).0;
        assert_eq!(head(&[(Kind::Caches, vec![&part, &whole])]), "You'll free up at least 24.8 MB");
        let both = [(Kind::Previews, vec![&whole]), (Kind::Downloads, vec![&part])];
        assert_eq!(head(&both), "You'll free up about 4.8 MB, and at least 20.0 MB will go to the trash");
    }

    /// Asked in every frame, so with thousands of things in the trash nothing is copied for it.
    #[test]
    fn what_is_ticked_is_not_copied_to_add_it_up() {
        let r = Rig::made_up(example());
        let chosen = r.panel.chosen();
        assert!(!chosen.is_empty());
        for (kind, items) in chosen {
            assert!(items.iter().all(|i| r.panel.items(kind).iter().any(|own| std::ptr::eq(own, *i))));
        }
    }

    #[test]
    fn counting_ends_when_the_page_is_left_and_waits_for_a_game() {
        let home = Home::new("left");
        home.game();
        let here = home.here();
        let thread = Arc::downgrade(&here);
        let mut app = App::bare();
        let ctx = egui::Context::default();
        app.page = Page::Storage;
        app.free_up = true;
        app.cleanup = Some(Panel::new(Source::Here(here), &ctx));
        let start = Instant::now();
        while !app.cleanup.as_ref().unwrap().waits {
            app.keep_cleanup(&ctx);
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut r = Rig { panel: app.cleanup.take().unwrap(), ctx: ctx.clone(), width: 800.0 };
        assert!(has(&r.frame(vec![]), "A game is running. Sizes will be calculated when it ends."));
        app.cleanup = Some(r.panel);
        assert!(app.back(), "Back");
        app.keep_cleanup(&ctx);
        assert!(app.cleanup.is_none());
        while thread.strong_count() > 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "the count goes on");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_cleaning_goes_on_when_the_page_is_left_and_its_result_waits() {
        let mut app = App::bare();
        let ctx = egui::Context::default();
        (app.page, app.free_up) = (Page::Storage, true);
        app.keep_cleanup(&ctx);
        let (tx, done) = channel();
        app.cleanup.as_mut().unwrap().clean = Some(Clean { done, stop: Stop::default() });
        (app.page, app.free_up) = (Page::Sound, false);
        app.keep_cleanup(&ctx);
        // closing the window would end it half way
        let mut r = Rig { panel: app.cleanup.take().unwrap(), ctx: ctx.clone(), width: 800.0 };
        assert!(has(&r.frame(vec![]), "You can leave this page, but keep Settings open until it's finished."));
        app.cleanup = Some(r.panel);
        tx.send((vec![Outcome { freed: 5_000_000, ..Outcome::new(Kind::Previews) }], None)).unwrap();
        app.keep_cleanup(&ctx);
        assert!(app.cleanup.is_some());
        (app.page, app.free_up) = (Page::Storage, true);
        app.keep_cleanup(&ctx);
        assert_eq!(app.cleanup.as_ref().unwrap().result.as_ref().unwrap()[0].freed, 5_000_000);
        // seen: the next time the page is left it goes
        (app.page, app.free_up) = (Page::Sound, false);
        app.keep_cleanup(&ctx);
        assert!(app.cleanup.is_none());
    }

    /// The current packages take the old ones with them, so neither tick says otherwise.
    #[test]
    fn current_packages_do_not_go_without_the_old_ones() {
        let mut r = Rig::made_up(whole());
        let ticks = |r: &Rig| [Kind::OldPackages, Kind::CurrentPackages].map(|k| r.panel.tick(k));
        r.panel.flip(Kind::OldPackages);
        assert_eq!(ticks(&r), [Tick::Off, Tick::Off]);
        r.panel.flip(Kind::CurrentPackages);
        assert_eq!(ticks(&r), [Tick::On, Tick::On]);
        r.panel.flip(Kind::CurrentPackages);
        assert_eq!(ticks(&r), [Tick::On, Tick::Off]);
        r.panel.flip(Kind::CurrentPackages);
        r.panel.flip(Kind::OldPackages);
        assert_eq!(ticks(&r), [Tick::Off, Tick::Off]);
    }

    /// The question about system files says what they need and what cannot be undone.
    #[test]
    fn the_question_says_what_the_system_files_mean() {
        let mut r = Rig::made_up(whole().into_iter().filter(|f| of_system(f.kind)).collect());
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        for text in ["Old packages", "2.1 GB", "Old logs", "1.8 GB", "Cleaning system files needs an administrator's password."] {
            assert!(has(&t, text), "{text}: {t:?}");
        }
        assert!(!t.iter().any(|(x, _)| x.contains("can't be recovered") || x.contains("of the current packages")), "{t:?}");
        r.click(at(&t, "Cancel"));
        r.panel.flip(Kind::CurrentPackages);
        r.panel.flip(Kind::RestorePoints);
        let t = r.frame(vec![]);
        assert!(has(&t, "You'll free up at least 9.2 GB"), "{t:?}");
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        for text in [
            "Old restore points",
            "29",
            "Deleted restore points can't be recovered.",
            "You'll need the internet to reinstall any of the current packages.",
        ] {
            assert!(has(&t, text), "{text}: {t:?}");
        }
        let mut r = Rig::made_up(whole().into_iter().filter(|f| f.kind == Kind::RestorePoints).collect());
        r.panel.flip(Kind::RestorePoints);
        assert!(has(&r.frame(vec![]), "The space you'll free up isn't known yet"));
    }

    /// A made-up system beside the made-up home: what is asked of the helper, and what the page makes of its answer.
    #[test]
    fn the_password_is_asked_once_and_without_it_the_rest_still_goes() {
        fn count(_: &Stop, tell: &dyn Fn(Told)) {
            for (kind, bytes) in [(Kind::OldPackages, 5_000_000), (Kind::Logs, 7_000_000), (Kind::RestorePoints, 0)] {
                tell(Told::Found(Found { kind, items: vec![Item::new("2", bytes, "/")], refused: Vec::new() }));
            }
        }
        fn clean(kinds: &[Kind]) -> Result<Vec<Outcome>, String> {
            assert_eq!(kinds, [Kind::OldPackages, Kind::Logs, Kind::RestorePoints]);
            let freed = |kind, freed| Outcome { freed, ..Outcome::new(kind) };
            let points = Outcome { points: 2, ..Outcome::new(Kind::RestorePoints) };
            Ok(vec![freed(Kind::OldPackages, 5_000_000), freed(Kind::Logs, 7_000_000), points])
        }
        let home = Home::new("system");
        let here = |clean_system: CleanSystem| Source::Here(Arc::new(Here { count_system: count, clean_system, ..home.its() }));

        // the password box was closed
        let mut r = Rig::new(here(|_| Err(system::refused(Some(126), ""))));
        let t = r.until(|p| p.count.is_none());
        r.click(at(&t, "Clean up"));
        let t = confirmed(&mut r);
        assert!(
            has(&t, "The system files weren't cleaned up because administrator permission wasn't given.") && has(&t, "Old packages"),
            "{t:?}"
        );
        assert!(!home.has(".cache/thumbnails/large"), "the person's own went");
        assert_eq!(cleanup_past::load(&home.its().past)[0].kinds, [Kind::Previews]);

        // only the system's are left to go, and nobody gives the password: no result to show
        r.click(at(&t, "Done"));
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let t = r.frame(vec![]);
        r.click(confirm(&t));
        let t = r.until(|p| p.clean.is_none() && p.count.is_none());
        assert!(
            r.panel.result.is_none() && has(&t, "The system files weren't cleaned up because administrator permission wasn't given."),
            "{t:?}"
        );

        let mut r = Rig::new(here(clean));
        r.until(|p| p.count.is_none());
        r.panel.flip(Kind::RestorePoints);
        let t = r.frame(vec![]);
        r.click(at(&t, "Clean up"));
        let t = confirmed(&mut r);
        assert!(has(&t, "11.4 MB freed"), "{t:?}");
        assert!(t.iter().any(|(x, _)| x.starts_with("2 restore points deleted. The space will be freed")), "{t:?}");
        assert!(has(&t, "Past cleanups") && has(&t, "Old packages, Old logs, Old restore points"), "{t:?}");
        let ticks = [Kind::OldPackages, Kind::Logs, Kind::RestorePoints].map(|k| r.panel.tick(k));
        assert_eq!(ticks, [Tick::On, Tick::On, Tick::Off], "what cannot be undone is ticked anew each time");
    }

    #[test]
    fn the_result_says_what_stayed_and_why() {
        let mut caches = Outcome { freed: 2_000_000_000, left_out: vec!["Vivaldi".into()], ..Outcome::new(Kind::Caches) };
        let downloads = Outcome { moved: 3, trashed: 1_200_000_000, ..Outcome::new(Kind::Downloads) };
        let (head, lines, failed) = told(&[caches.clone(), downloads.clone()]);
        assert_eq!(head, "1.9 GB freed");
        assert_eq!(
            lines,
            ["3 items moved to the trash.", "Empty the trash to free up 1.1 GB.", "The caches of open apps were skipped: Vivaldi."]
        );
        assert!(failed.is_empty());
        // there may be more in the trash: this is the room of what was moved
        for (moved, head, line) in [
            (3, "3 items moved to the trash", "Empty the trash to free up 1.1 GB."),
            (1, "1 item moved to the trash", "Empty the trash to free up 1.1 GB."),
        ] {
            assert_eq!(told(&[Outcome { moved, ..downloads.clone() }]), (head.into(), vec![line.into()], vec![]));
        }
        // a second name of a file that stays where it is takes no room of its own, but it was moved
        let link = Outcome { moved: 1, ..Outcome::new(Kind::Downloads) };
        assert_eq!(told(std::slice::from_ref(&link)), ("1 item moved to the trash".into(), vec![], vec![]));
        assert_eq!(told(&[caches.clone(), link]).1[0], "1 item moved to the trash.");
        caches.failed = (0..60).map(|i| format!("~/.cache/a/{i}: it belongs to root")).collect();
        caches.failed_count = 75;
        let (_, lines, failed) = told(&[caches]);
        assert_eq!(lines.last().unwrap(), "75 items couldn't be removed:");
        assert_eq!((failed.len(), failed[0].as_str(), failed[50].as_str()), (51, "~/.cache/a/0: it belongs to root", "and 25 more"));
        assert_eq!(told(&[Outcome::new(Kind::Caches)]).0, "No space was freed");
    }

    #[test]
    fn names_and_days_read_as_people_say_them() {
        let l = |n: &[&str]| listed(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!([l(&["A"]), l(&["A", "B"]), l(&["A", "B", "C"])], ["A", "A and B", "A, B, and C"]);
        assert_eq!(l(&["A", "B", "C", "D"]), "A, B, C, and 1 more");
        assert_eq!(day("2019-02-01"), here("Feb 1, 2019", "1 Feb 2019"));
        let year = jiff::Zoned::now().year();
        assert_eq!(day(&format!("{year}-12-03")), here("Dec 3", "3 Dec"));
        assert_eq!(day("not a day"), "not a day");
        let mut one = Item::new("a", 5000, "/");
        (one.day, one.partial) = (Some("2019-02-01".into()), true);
        let one = [one];
        let from = here("1 item, from Feb 1, 2019", "1 item, from 1 Feb 2019");
        assert_eq!((about(Kind::Trash, &one), amount(&one)), (from.into(), "at least 4.9 KB".into()));
    }

    #[test]
    fn the_page_is_found_opened_and_left() {
        let mut app = App::bare();
        app.page = Page::Storage;
        assert_eq!(app.path(), ["General", "Storage"]);
        app.free_up = true;
        app.keep_cleanup(&egui::Context::default());
        assert_eq!(app.path(), ["General", "Storage", TITLE]);
        app.cleanup.as_mut().unwrap().open = Some(Kind::Downloads);
        assert_eq!(app.path(), ["General", "Storage", TITLE, "Old downloads"]);
        assert!(app.back());
        assert_eq!(app.path(), ["General", "Storage", TITLE]);
        assert!(app.back());
        assert_eq!(app.path(), ["General", "Storage"]);
        let words = crate::PAGES.iter().find(|p| p.0 == Page::Storage).unwrap().4;
        for q in ["free up space", "disk cleanup", "clean up", "cache", "trash"] {
            assert!(crate::search_finds("Storage", words, q), "{q}");
        }
    }
}
