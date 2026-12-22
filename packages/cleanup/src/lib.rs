//! Free up space: what of a person's home folder can go, how much room each part takes, and removing what was chosen.
//!
//! No user interface, and nothing read from the environment: the caller says where the home folder and its caches are
//! ([`Places`]) and how to tell what runs ([`Computer`]), so a test's made-up home is the only one it can reach.
//!
//! What may go is a fixed list (apps.rs). Every folder is opened from the home folder's own handle down, by real folders of the
//! same drive only (yggdrasil-trash's dir.rs): a cache folder that is a link, or that another drive is mounted on, is left
//! alone and named ([`Found::refused`]), and so is one that lies outside the home folder or may not be read.

mod apps;
mod running;

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub use apps::App;
use apps::{Base, Place, CACHES, SHADERS};
use yggdrasil_trash::dir::{leads_down, why, Dir, Meta, Sweep, Tally};
use yggdrasil_trash::{local, Bin};

/// A download is old when nothing about it changed for this long.
pub const OLD_DAYS: i64 = 90;

/// How often a count looks whether a game started, and whether it ended.
const GAME_LOOK: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 5000 });

/// The kinds, in the order they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Browser and app caches: an item for each app.
    Caches,
    /// The pictures' previews: one item.
    Previews,
    /// Game shaders: Steam's and the graphics driver's, an item each.
    Shaders,
    /// What lies in the trash: an item for each.
    Trash,
    /// Files and folders in Downloads that did not change for [`OLD_DAYS`]: an item for each. They go to the trash.
    Downloads,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Caches, Kind::Previews, Kind::Shaders, Kind::Trash, Kind::Downloads];

    fn apps(self) -> &'static [App] {
        match self {
            Kind::Caches => CACHES,
            Kind::Shaders => SHADERS,
            _ => &[],
        }
    }
}

/// Where a person's folders are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    pub home: PathBuf,
    pub cache: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub downloads: Option<PathBuf>,
}

impl Places {
    /// The folders of `home`, as the environment variables that `var` reads and `user-dirs.dirs` name them.
    pub fn new(home: &Path, var: impl Fn(&str) -> Option<OsString>) -> Places {
        let is_home = |p: &Path| p.components().eq(home.components());
        // were the home folder itself the cache folder, a person's own `pip` or `spotify` folder in it would pass for a cache
        let fits = |p: &PathBuf| p.is_absolute() && !is_home(p);
        let xdg = |name: &str, usual: &str| var(name).map(PathBuf::from).filter(fits).unwrap_or_else(|| home.join(usual));
        let config = xdg("XDG_CONFIG_HOME", ".config");
        let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|t| downloads_of(&t, home));
        let downloads = named.unwrap_or_else(|| home.join("Downloads"));
        Places {
            home: home.to_path_buf(),
            cache: xdg("XDG_CACHE_HOME", ".cache"),
            data: xdg("XDG_DATA_HOME", ".local/share"),
            // the home folder itself there means that there is no such folder
            downloads: Some(downloads).filter(|d| !is_home(d)),
            config,
        }
    }

    pub fn trash(&self) -> PathBuf {
        self.data.join("Trash")
    }

    pub fn previews(&self) -> PathBuf {
        self.cache.join("thumbnails")
    }

    fn base(&self, base: Base) -> &Path {
        match base {
            Base::Home => &self.home,
            Base::Cache => &self.cache,
            Base::Config => &self.config,
            Base::Data => &self.data,
        }
    }

    /// The folders of an app: its own, and the same in its Flatpak's.
    fn folders(&self, app: &App) -> Vec<(PathBuf, &'static [&'static str])> {
        let of = |p: &Place| (self.base(p.base).join(p.root), p.parts);
        let flat = |p: &Place| {
            let set = match p.base {
                Base::Home => return None,
                Base::Cache => "cache",
                Base::Config => "config",
                Base::Data => "data",
            };
            Some((self.home.join(".var/app").join(app.flatpak?).join(set).join(p.root), p.parts))
        };
        app.places.iter().map(of).chain(app.places.iter().filter_map(flat)).collect()
    }
}

/// `XDG_DOWNLOAD_DIR="$HOME/Downloads"` in user-dirs.dirs.
fn downloads_of(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().rev().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = value.trim().trim_matches('"').replace("\\", "");
    match value.strip_prefix("$HOME") {
        Some(rel) => Some(home.join(rel.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
    }
}

/// How to tell what is installed and what runs.
pub struct Computer<'a> {
    /// `/proc`.
    pub proc: &'a Path,
    /// Programs that count as a game beside those yggdrasil-gametime knows.
    pub games: &'a [String],
    pub installed: &'a dyn Fn(&App) -> bool,
    /// The systemd scopes that run now.
    pub scopes: &'a dyn Fn() -> Vec<String>,
    /// Whether one of these scopes is of the app with this desktop id.
    pub in_scope: &'a dyn Fn(&str, &[String]) -> bool,
    /// The time now, in seconds since 1970.
    pub now: i64,
}

/// What runs, looked at once.
struct Running {
    programs: BTreeSet<String>,
    scopes: Vec<String>,
    game: bool,
}

impl Computer<'_> {
    fn game(&self) -> bool {
        yggdrasil_gametime::find_game(self.proc, self.games, std::process::id()).is_some()
    }

    fn look(&self) -> Running {
        Running { programs: running::programs(self.proc), scopes: (self.scopes)(), game: self.game() }
    }

    fn runs(&self, app: &App, r: &Running) -> bool {
        // the graphics driver has no program: a game is what uses its shaders
        app.programs.is_empty() && r.game
            || app.programs.iter().any(|p| r.programs.contains(*p))
            || app.desktop.iter().any(|d| (self.in_scope)(d, &r.scopes))
    }

    /// The names of the apps with caches that run now.
    pub fn open_apps(&self) -> BTreeSet<&'static str> {
        let r = self.look();
        CACHES.iter().chain(SHADERS).filter(|a| self.runs(a, &r)).map(|a| a.name).collect()
    }
}

/// One thing that can be chosen: an app's cache, an item of the trash, an old download.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The app's name, or the file's own name, byte for byte.
    pub id: OsString,
    /// What removing it gives back (a download: what it takes, as it only goes to the trash).
    pub bytes: u64,
    /// A folder in it could not be looked into, so it is more than that.
    pub partial: bool,
    /// The folder to look at.
    pub folder: PathBuf,
    /// Only parts of that folder go: an app keeps other things beside its cache.
    pub parts: bool,
    /// When it was put in the trash, or when a download last changed: "2026-12-03".
    pub day: Option<String>,
    /// Its app runs now, so it is left out.
    pub open: bool,
    /// What it was when it was counted: something else of the same name is not removed for it.
    seen: Option<Meta>,
}

impl Item {
    pub fn new(id: impl Into<OsString>, bytes: u64, folder: impl Into<PathBuf>) -> Item {
        Item { id: id.into(), bytes, partial: false, folder: folder.into(), parts: false, day: None, open: false, seen: None }
    }

    /// Its name to read (never to open it by).
    pub fn name(&self) -> String {
        plain(&self.id.to_string_lossy())
    }
}

/// A name as one line in the order it is stored: no line breaks, and no marks that turn the writing direction and so make a name
/// read as another.
fn plain(name: &str) -> String {
    let turns = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    name.chars().map(|c| if c.is_control() || turns(c) { '\u{fffd}' } else { c }).collect()
}

/// What a kind has: the largest item first. Nothing in it: the kind is not there.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: Kind,
    pub items: Vec<Item>,
    /// A line for each folder that was not looked at, and why.
    pub refused: Vec<String>,
}

/// A count or a removal, told to stop: from another thread, at any time.
#[derive(Clone, Default)]
pub struct Stop(Arc<(Mutex<bool>, Condvar)>);

impl Stop {
    pub fn stop(&self) {
        *self.0 .0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.0 .1.notify_all();
    }

    fn asked(&self) -> bool {
        *self.0 .0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits this long, or until stopped (true).
    fn wait(&self, long: Duration) -> bool {
        let asked = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        *self.0 .1.wait_timeout_while(asked, long, |asked| !*asked).unwrap_or_else(|e| e.into_inner()).0
    }
}

/// What a count says while it goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// A game runs, and the count waits for its end (true); it goes on (false).
    Waits(bool),
    Found(Found),
}

/// This thread at the lowest priority, for the processor and for the disk.
pub fn background() {
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    const IOPRIO_CLASS_IDLE: libc::c_int = 3;
    // SAFETY: plain system calls about this thread alone (0: itself)
    unsafe {
        let me = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, me, 19);
        libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, IOPRIO_CLASS_IDLE << 13);
    }
}

struct Stopped;

/// The home folder held open, and what was refused in it.
struct Home<'a> {
    dir: Dir,
    at: &'a Places,
    refused: BTreeSet<String>,
}

impl<'a> Home<'a> {
    fn open(at: &'a Places) -> io::Result<Home<'a>> {
        Ok(Home { dir: Dir::root(&at.home)?, at, refused: BTreeSet::new() })
    }

    /// `path` as a person reads it.
    fn short(&self, path: &Path) -> String {
        path.strip_prefix(&self.at.home).map_or_else(|_| path.display().to_string(), |rel| format!("~/{}", rel.display()))
    }

    /// `path` as it leads down from the home folder; the home folder itself and all outside it are refused.
    fn below<'p>(&self, path: &'p Path) -> Result<&'p Path, String> {
        let rel = |p: &'p Path| p.strip_prefix(&self.at.home).ok().filter(|rel| leads_down(rel));
        rel(path).ok_or_else(|| {
            // a cache folder that is elsewhere as a whole is named once, not for each app
            let whole = path.ancestors().find(|p| [&self.at.cache, &self.at.config, &self.at.data].iter().any(|b| b == p));
            let named = whole.filter(|b| rel(b).is_none()).unwrap_or(path);
            format!("{} is left alone: it is not a folder inside your home folder", self.short(named))
        })
    }

    /// Why `rel` cannot be opened, naming the folder on the way that is the reason.
    fn refusal(&self, rel: &Path, e: &io::Error) -> String {
        let mut way: Vec<&Path> = rel.ancestors().filter(|p| !p.as_os_str().is_empty()).collect();
        way.reverse();
        let first = way.into_iter().find_map(|p| self.dir.open(p).err().map(|e| (p, e)));
        let (at, reason) = first.as_ref().map_or((rel, e), |(p, e)| (*p, e));
        format!("~/{} is left alone: {}", at.display(), why(reason))
    }

    /// The folder at `path`. None when it is not there, or refused (noted).
    fn folder(&mut self, path: &Path) -> Option<Dir> {
        match self.reach(path) {
            Ok(d) => d,
            Err(line) => {
                self.refused.insert(line);
                None
            }
        }
    }

    fn reach(&self, path: &Path) -> Result<Option<Dir>, String> {
        let rel = self.below(path)?;
        match self.dir.open(rel).and_then(Dir::readable) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(self.refusal(rel, &e)),
        }
    }

    /// The cache folders of an app that are there: each with the folder of the app it is in.
    fn caches(&mut self, app: &App) -> Vec<(PathBuf, PathBuf, Dir)> {
        let mut out = Vec::new();
        for (root, parts) in self.at.folders(app) {
            let paths = if parts.is_empty() { vec![root.clone()] } else { parts.iter().map(|p| root.join(p)).collect() };
            for path in paths {
                if let Some(d) = self.folder(&path) {
                    out.push((root.clone(), path, d));
                }
            }
        }
        out
    }

    fn app(&mut self, app: &App, open: bool, go: &mut dyn FnMut() -> bool) -> Result<Option<Item>, Stopped> {
        let mut sum = Tally::default();
        let mut shown = None;
        for (root, path, dir) in self.caches(app) {
            let before = sum.bytes;
            if !sum.add_contents(&dir, go) {
                return Err(Stopped);
            }
            if sum.bytes > before {
                shown.get_or_insert((root != path, root));
            }
        }
        Ok(shown.map(|(parts, folder)| Item { partial: sum.partial, parts, open, ..Item::new(app.name, sum.bytes, folder) }))
    }

    fn items(&mut self, kind: Kind, pc: &Computer, running: &Running, go: &mut dyn FnMut() -> bool) -> Result<Vec<Item>, Stopped> {
        let mut items = Vec::new();
        match kind {
            Kind::Caches | Kind::Shaders => {
                for app in kind.apps().iter().filter(|a| a.programs.is_empty() || (pc.installed)(a)) {
                    items.extend(self.app(app, pc.runs(app, running), go)?);
                }
            }
            Kind::Previews => {
                let path = self.at.previews();
                if let Some(dir) = self.folder(&path) {
                    let mut sum = Tally::default();
                    if !sum.add_contents(&dir, go) {
                        return Err(Stopped);
                    }
                    if sum.bytes > 0 {
                        items.push(Item { partial: sum.partial, ..Item::new("Picture previews", sum.bytes, path) });
                    }
                }
            }
            Kind::Trash => {
                let path = self.at.trash();
                if let Some(bin) = self.folder(&path).map(Bin::open) {
                    self.refused.extend(bin.refused.iter().cloned());
                    let files = path.join("files");
                    for name in bin.names() {
                        let Some(dir) = bin.files() else { break };
                        let Some((seen, sum)) = measure(dir, &name, go)? else { continue };
                        let day = bin.day(&name);
                        items.push(Item { partial: sum.partial, day, seen: Some(seen), ..Item::new(name, sum.bytes, &files) });
                    }
                }
            }
            Kind::Downloads => {
                let Some(path) = self.at.downloads.clone() else { return Ok(items) };
                let dir = self.folder(&path);
                for name in dir.as_ref().and_then(|d| d.names().ok()).unwrap_or_default() {
                    let Some(dir) = &dir else { break };
                    if let Some((seen, sum)) = old_download(dir, &name, pc.now, go)? {
                        let day = Some(local(sum.newest)[..10].to_string());
                        items.push(Item { day, seen: Some(seen), ..Item::new(name, sum.bytes, &path) });
                    }
                }
            }
        }
        items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
        Ok(items)
    }
}

/// `name` in `dir` and all in it; None when it is gone.
fn measure(dir: &Dir, name: &OsStr, go: &mut dyn FnMut() -> bool) -> Result<Option<(Meta, Tally)>, Stopped> {
    let Ok(seen) = dir.meta(name) else { return Ok(None) };
    let mut sum = Tally::default();
    if sum.add(dir, name, go) {
        Ok(Some((seen, sum)))
    } else {
        Err(Stopped)
    }
}

/// The same for a download nothing changed in for [`OLD_DAYS`]. A link, a hidden file, and a folder that could not be looked into
/// as a whole (it may have something new in it) are none.
fn old_download(dir: &Dir, name: &OsStr, now: i64, go: &mut dyn FnMut() -> bool) -> Result<Option<(Meta, Tally)>, Stopped> {
    let hidden = name.as_encoded_bytes().starts_with(b".");
    let kept = |(m, t): &(Meta, Tally)| (m.file || m.folder) && !t.partial && now - t.newest >= OLD_DAYS * 86_400;
    Ok(if hidden { None } else { measure(dir, name, go)?.filter(kept) })
}

/// Counts what each kind holds, one folder after the other, and tells it kind by kind. It waits while a game runs, and ends when
/// it is stopped. Changes nothing. Meant for a thread of its own, after [`background`].
pub fn count(at: &Places, pc: &Computer, stop: &Stop, tell: &dyn Fn(Told)) {
    let mut home = match Home::open(at) {
        Ok(h) => h,
        Err(e) => {
            let line = format!("{} cannot be opened: {}", at.home.display(), why(&e));
            return tell(Told::Found(Found { kind: Kind::Caches, items: Vec::new(), refused: vec![line] }));
        }
    };
    let mut looked: Option<Instant> = None;
    let mut go = || {
        if stop.asked() {
            return false;
        }
        if looked.is_none_or(|t| t.elapsed() >= GAME_LOOK) {
            let mut waited = false;
            while pc.game() {
                if !std::mem::replace(&mut waited, true) {
                    tell(Told::Waits(true));
                }
                if stop.wait(GAME_LOOK) {
                    return false;
                }
            }
            if waited {
                tell(Told::Waits(false));
            }
            looked = Some(Instant::now());
        }
        true
    };
    if !go() {
        return;
    }
    let running = pc.look();
    for kind in Kind::ALL {
        let Ok(items) = home.items(kind, pc, &running, &mut go) else { return };
        tell(Told::Found(Found { kind, items, refused: std::mem::take(&mut home.refused).into_iter().collect() }));
    }
}

/// How cleaning one kind went.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub kind: Kind,
    /// The room given back.
    pub freed: u64,
    /// What went to the trash: its room comes back when the trash is emptied.
    pub trashed: u64,
    /// Apps that ran, so their caches were left out.
    pub left_out: Vec<String>,
    /// What could not be removed and why, the first ones; `failed_count` is all of them.
    pub failed: Vec<String>,
    pub failed_count: u64,
}

impl Outcome {
    pub fn new(kind: Kind) -> Outcome {
        Outcome { kind, freed: 0, trashed: 0, left_out: Vec::new(), failed: Vec::new(), failed_count: 0 }
    }

    fn fail(&mut self, line: String) {
        self.failed_count += 1;
        self.failed.push(line);
    }

    /// What a removal did; `of` says what its paths are in.
    fn took(&mut self, sweep: &Sweep, of: &str) {
        self.freed += sweep.freed;
        self.failed_count += sweep.left_count;
        self.failed.extend(sweep.left.iter().map(|l| {
            let path = plain(&l.path.to_string_lossy());
            let sep = if of.is_empty() || path.is_empty() { "" } else { "/" };
            format!("{of}{sep}{path}: {}", l.why)
        }));
    }
}

const CHANGED: &str = "it changed since it was shown, so it stays";

/// Removes what was chosen (items a [`count`] told of) and says how it went, kind by kind. Each folder is opened again, whether
/// an app runs is looked at again just before its cache goes, and an item that is not what was counted any more stays.
/// Downloads go to the trash, and after it: what is trashed here is not deleted by the same cleaning.
/// Stopped, it ends where it is.
pub fn clean(at: &Places, pc: &Computer, chosen: &[(Kind, Vec<Item>)], stop: &Stop) -> Vec<Outcome> {
    let mut chosen: Vec<&(Kind, Vec<Item>)> = chosen.iter().filter(|(_, items)| !items.is_empty()).collect();
    chosen.sort_by_key(|(kind, _)| *kind);
    let mut out = Vec::new();
    let mut go = || !stop.asked();
    for (kind, items) in chosen {
        let mut o = Outcome::new(*kind);
        match Home::open(at) {
            Ok(mut home) => match kind {
                Kind::Caches | Kind::Shaders => clean_apps(&mut home, pc, *kind, items, &mut o, &mut go),
                Kind::Previews => {
                    if let Some(dir) = home.folder(&at.previews()) {
                        let mut s = Sweep::new(&mut go);
                        s.empty(&dir);
                        o.took(&s, &home.short(&at.previews()));
                    }
                    home.refused.into_iter().for_each(|l| o.fail(l));
                }
                Kind::Trash => clean_trash(&mut home, items, &mut o, &mut go),
                Kind::Downloads => trash_downloads(&mut home, pc.now, items, &mut o, &mut go),
            },
            Err(e) => o.fail(format!("{}: {}", at.home.display(), why(&e))),
        }
        out.push(o);
    }
    out
}

fn clean_apps(home: &mut Home, pc: &Computer, kind: Kind, items: &[Item], o: &mut Outcome, go: &mut dyn FnMut() -> bool) {
    for app in kind.apps().iter().filter(|a| items.iter().any(|i| i.id == a.name)) {
        if pc.runs(app, &pc.look()) {
            o.left_out.push(app.name.to_string());
            continue;
        }
        for (_, path, dir) in home.caches(app) {
            let mut s = Sweep::new(go);
            s.empty(&dir);
            o.took(&s, &home.short(&path));
        }
    }
    std::mem::take(&mut home.refused).into_iter().for_each(|l| o.fail(l));
}

fn clean_trash(home: &mut Home, items: &[Item], o: &mut Outcome, go: &mut dyn FnMut() -> bool) {
    let bin = home.folder(&home.at.trash()).map(Bin::open);
    std::mem::take(&mut home.refused).into_iter().for_each(|l| o.fail(l));
    let Some(bin) = bin else { return };
    bin.refused.iter().for_each(|l| o.fail(l.clone()));
    let Some(files) = bin.files() else { return };
    for item in items {
        match files.meta(&item.id) {
            // restored or removed since it was counted
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => o.fail(format!("{}: {}", item.name(), why(&e))),
            Ok(now) if Some(now) != item.seen => o.fail(format!("{}: {CHANGED}", item.name())),
            Ok(_) => {
                let mut s = Sweep::new(go);
                bin.remove(&item.id, &mut s);
                o.took(&s, "");
            }
        }
    }
    bin.tidy();
}

fn trash_downloads(home: &mut Home, now: i64, items: &[Item], o: &mut Outcome, go: &mut dyn FnMut() -> bool) {
    let Some(downloads) = &home.at.downloads else { return };
    let from = home.folder(downloads);
    let trash = home.at.trash();
    let bin = home.below(&trash).and_then(|rel| {
        let made = home.dir.make(rel).and_then(Bin::make);
        made.map_err(|e| format!("The trash cannot be used, so nothing was moved to it. {}", home.refusal(rel, &e)))
    });
    std::mem::take(&mut home.refused).into_iter().for_each(|l| o.fail(l));
    let Some(from) = from else { return };
    let bin = match bin {
        Ok(b) => b,
        Err(line) => return o.fail(line),
    };
    for item in items {
        let moved = match old_download(&from, &item.id, now, go) {
            Err(Stopped) => return,
            Ok(Some((seen, _))) if Some(seen) == item.seen => bin.put(&from, &item.id, &downloads.join(&item.id)),
            // gone meanwhile: nothing to do
            Ok(None) if from.meta(&item.id).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) => continue,
            Ok(_) => Err(io::Error::other(CHANGED)),
        };
        match moved {
            Ok(()) => o.trashed += item.bytes,
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => o.fail(format!("{}: the trash is on another drive", item.name())),
            Err(e) => o.fail(format!("{}: {}", item.name(), why(&e))),
        }
    }
}

#[cfg(test)]
mod tests;
