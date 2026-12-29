//! The icons' files, off the thread that draws (YGG-622): an index of the icon packs' folders, made once and again when a folder
//! changes, and up to two threads that read the files and draw the icons. The cache is paint.rs's `Icons`, which asks here and
//! waits a few milliseconds at most; what comes later is taken up between two pictures (`Icons::arrived`), and until then a letter
//! stands in its place.
//!
//! Two threads, so that one file that does not come (a home on a network drive that is away) leaves the other icons coming. They
//! end when nothing was asked for a while: at rest there is no thread and nothing ticks.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use resvg::tiny_skia::Pixmap;

use crate::paint::{Rgba, ICON_CONTEXTS};

const THREADS: usize = 2;
const IDLE: Duration = Duration::from_secs(5);
/// So long the thread that draws is not told again while more icons are on their way: a menu is drawn again a few times, not
/// once for each of its icons.
const APART: Duration = Duration::from_millis(30);

const EXTS: [&str; 3] = ["svg", "svgz", "png"];
/// The sizes looked for after the one asked for, the best first.
const SIZES: [u32; 15] = [512, 384, 256, 192, 144, 128, 96, 72, 64, 48, 36, 32, 24, 22, 16];

/// Every icon file of the packs in use, by its name.
#[derive(Default)]
pub struct Index {
    dirs: Vec<Dir>,
    /// For each name the folders it is in (a place in `dirs`) and the kind of file (a place in `EXTS`).
    names: HashMap<Box<str>, Vec<(u16, u8)>>,
}

struct Dir {
    path: PathBuf,
    /// The pack's place in the order they are looked in, and the context's.
    pack: u16,
    context: u8,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    /// "scalable" and "symbolic", before any size: their order.
    Any(u8),
    /// A size, "apps/48" (0) before "48x48/apps" (1).
    Size(u32, u8),
}

impl Kind {
    /// The order for an icon asked for in `size`; None for a size that is not looked in.
    fn order(self, size: u32) -> Option<u8> {
        let (px, form) = match self {
            Kind::Any(n) => return Some(n),
            Kind::Size(px, form) => (px, form),
        };
        let nth = if px == size { 0 } else { 1 + SIZES.iter().position(|s| *s == px)? as u8 };
        Some(4 + nth * 2 + form)
    }
}

/// The names in a folder; none for one that cannot be read.
fn names_in(dir: &Path) -> impl Iterator<Item = String> {
    std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok())
}

impl Index {
    /// Reads the folders of the packs, the first looked in first.
    pub fn read(packs: &[PathBuf]) -> Index {
        let mut index = Index::default();
        for (n, pack) in packs.iter().enumerate().filter(|(n, p)| !packs[..*n].contains(p)) {
            let context_of = |name: &str| ICON_CONTEXTS.iter().position(|c| *c == name).map(|c| c as u8);
            let size_of = |name: &str| name.parse::<u32>().ok().filter(|px| px.to_string() == name);
            for outer in names_in(pack) {
                let kind = match outer.as_str() {
                    "scalable" => Some(Kind::Any(1)),
                    "symbolic" => Some(Kind::Any(3)),
                    o => o.split_once('x').filter(|(w, h)| w == h).and_then(|(w, _)| size_of(w)).map(|px| Kind::Size(px, 1)),
                };
                if let Some(kind) = kind {
                    for (c, context) in ICON_CONTEXTS.iter().enumerate() {
                        index.add(pack.join(&outer).join(context), n as u16, c as u8, kind);
                    }
                } else if let Some(c) = context_of(&outer) {
                    for inner in names_in(&pack.join(&outer)) {
                        let kind = match inner.as_str() {
                            "scalable" => Some(Kind::Any(0)),
                            "symbolic" => Some(Kind::Any(2)),
                            i => size_of(i).map(|px| Kind::Size(px, 0)),
                        };
                        if let Some(kind) = kind {
                            index.add(pack.join(&outer).join(&inner), n as u16, c, kind);
                        }
                    }
                }
            }
        }
        index
    }

    fn add(&mut self, path: PathBuf, pack: u16, context: u8, kind: Kind) {
        let Ok(at) = u16::try_from(self.dirs.len()) else { return };
        for file in names_in(&path) {
            let Some((name, ext)) = file.rsplit_once('.') else { continue };
            let Some(ext) = EXTS.iter().position(|e| *e == ext) else { continue };
            self.names.entry(name.into()).or_default().push((at, ext as u8));
        }
        self.dirs.push(Dir { path, pack, context, kind });
    }

    /// The file of the icon `name` that is best for `size`.
    pub fn find(&self, name: &str, size: u32) -> Option<PathBuf> {
        let order = |(at, ext): (u16, u8)| {
            let d = &self.dirs[at as usize];
            Some((d.pack, d.context, d.kind.order(size)?, ext, at))
        };
        let mut all: Vec<_> = self.names.get(name)?.iter().filter_map(|f| order(*f)).collect();
        all.sort_unstable();
        let path = |(.., ext, at): (_, _, _, u8, u16)| self.dirs[at as usize].path.join(format!("{name}.{}", EXTS[ext as usize]));
        // (a link into nowhere, or a file that went since)
        all.into_iter().map(path).find(|p| p.is_file())
    }
}

/// An icon to be drawn: `Icons`' key for it, and from what.
#[derive(Clone)]
pub struct Job {
    pub key: (String, u32),
    pub from: From,
}

#[derive(Clone)]
pub enum From {
    /// The pack's icon of this name (or a file's path), in its own colours, or in one.
    Pack(String, Option<Rgba>),
    /// A picture that is not of the pack.
    File(PathBuf),
}

/// An icon that was drawn, or found missing.
pub struct Done {
    pub key: (String, u32),
    pub pix: Option<Pixmap>,
    /// For which round of the folders (`Work::again`).
    pub round: u64,
}

/// Draws a job with the index: paint.rs's, a stand-in in tests.
pub type Draw = fn(&Index, &Job) -> Option<Pixmap>;

struct Queue {
    now: VecDeque<Job>,
    /// What will probably be asked for, after everything that is.
    ahead: VecDeque<Job>,
    packs: Vec<PathBuf>,
    round: u64,
    threads: usize,
    idle: usize,
    closed: bool,
    /// When the thread that draws was last told.
    told: Option<Instant>,
}

struct Shared {
    queue: Mutex<Queue>,
    more: Condvar,
    /// The index, and the round it was read in. The first thread that needs it reads it, the other waits.
    index: Mutex<(u64, Arc<Index>)>,
    draw: Draw,
    done: mpsc::Sender<Done>,
    /// Says to the thread that draws that something arrived.
    tell: Box<dyn Fn() + Send + Sync>,
}

pub struct Work {
    shared: Arc<Shared>,
    pub done: mpsc::Receiver<Done>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Work {
    pub fn new(packs: Vec<PathBuf>, draw: Draw, tell: impl Fn() + Send + Sync + 'static) -> Work {
        let (tx, done) = mpsc::channel();
        let queue = Queue { now: VecDeque::new(), ahead: VecDeque::new(), packs, round: 1, threads: 0, idle: 0, closed: false, told: None };
        let shared =
            Shared { queue: Mutex::new(queue), more: Condvar::new(), index: Mutex::default(), draw, done: tx, tell: Box::new(tell) };
        Work { shared: Arc::new(shared), done }
    }

    pub fn round(&self) -> u64 {
        lock(&self.shared.queue).round
    }

    /// Asks for an icon: at once, or `ahead` of its being needed. One that waits ahead is taken over when it is needed.
    pub fn ask(&self, job: Job, ahead: bool) {
        let mut q = lock(&self.shared.queue);
        if ahead {
            q.ahead.push_back(job);
        } else {
            q.ahead.retain(|j| j.key != job.key);
            q.now.push_back(job);
        }
        if q.idle > 0 {
            self.shared.more.notify_one();
        }
        if q.idle < q.now.len() + q.ahead.len() && q.threads < THREADS {
            let shared = self.shared.clone();
            // (no thread to be had: the next one asked for tries again, and until then there is a letter)
            if std::thread::Builder::new().name("icons".into()).spawn(move || run(&shared)).is_ok() {
                q.threads += 1;
            }
        }
    }

    /// The folders changed, or others are looked in: what is asked for from now on is looked for anew.
    pub fn again(&self, packs: Vec<PathBuf>) {
        let mut q = lock(&self.shared.queue);
        (q.packs, q.round) = (packs, q.round + 1);
        q.now.clear();
        q.ahead.clear();
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        lock(&self.shared.queue).closed = true;
        self.shared.more.notify_all();
    }
}

fn run(shared: &Shared) {
    let mut q = lock(&shared.queue);
    loop {
        if q.closed {
            break;
        }
        let Some(job) = q.now.pop_front().or_else(|| q.ahead.pop_front()) else {
            q.idle += 1;
            let (back, waited) = shared.more.wait_timeout(q, IDLE).unwrap_or_else(|e| e.into_inner());
            q = back;
            q.idle -= 1;
            if waited.timed_out() && q.now.is_empty() && q.ahead.is_empty() {
                break;
            }
            continue;
        };
        let (packs, round) = (q.packs.clone(), q.round);
        drop(q);
        let index = {
            let mut at = lock(&shared.index);
            if at.0 < round {
                *at = (round, Arc::new(Index::read(&packs)));
            }
            at.1.clone()
        };
        // (a file that brings the drawing down is a missing icon, not a thread that is gone)
        let draw = shared.draw;
        let pix = std::panic::catch_unwind(|| draw(&index, &job)).unwrap_or(None);
        if shared.done.send(Done { key: job.key, pix, round }).is_err() {
            q = lock(&shared.queue);
            break;
        }
        q = lock(&shared.queue);
        if q.now.is_empty() && q.ahead.is_empty() || q.told.is_none_or(|t| t.elapsed() >= APART) {
            q.told = Some(Instant::now());
            drop(q);
            (shared.tell)();
            q = lock(&shared.queue);
        }
    }
    q.threads -= 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("yggdrasil-iconwork-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The search as it was before there was an index (YGG-622): folder by folder, file by file.
    fn searched(packs: &[PathBuf], name: &str, size: u32) -> Option<PathBuf> {
        for t in packs {
            for ctx in ICON_CONTEXTS {
                let mut dirs = vec![
                    t.join(format!("{ctx}/scalable")),
                    t.join(format!("scalable/{ctx}")),
                    t.join(format!("{ctx}/symbolic")),
                    t.join(format!("symbolic/{ctx}")),
                ];
                for s in std::iter::once(size).chain(SIZES) {
                    dirs.push(t.join(format!("{ctx}/{s}")));
                    dirs.push(t.join(format!("{s}x{s}/{ctx}")));
                }
                for d in dirs {
                    if let Some(p) = EXTS.iter().map(|e| d.join(format!("{name}.{e}"))).find(|p| p.is_file()) {
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    #[test]
    fn the_index_finds_what_the_search_through_the_folders_found() {
        let root = scratch("index");
        let packs: Vec<PathBuf> = ["one", "two", "one", "gone"].map(|p| root.join(p)).to_vec();
        // every third of all the places, another third for each name
        let mut n = 0;
        for pack in ["one", "two"] {
            for ctx in ICON_CONTEXTS {
                for place in ["scalable", "symbolic", "48", "44", "16", "512", "7", "048", "48x48@2"] {
                    let by_size = if place.parse::<u32>().is_ok() { format!("{place}x{place}") } else { place.to_string() };
                    for dir in [format!("{ctx}/{place}"), format!("{by_size}/{ctx}")] {
                        let dir = root.join(pack).join(dir);
                        std::fs::create_dir_all(&dir).unwrap();
                        for name in ["a", "b.c", "d"] {
                            for ext in ["png", "svg", "txt"] {
                                n = (n * 31 + 7) % 1009;
                                if n % 11 == 0 {
                                    std::fs::write(dir.join(format!("{name}.{ext}")), "").unwrap();
                                }
                            }
                        }
                    }
                }
            }
        }
        std::fs::create_dir_all(root.join("one/apps/scalable")).unwrap();
        std::os::unix::fs::symlink("/nowhere", root.join("one/apps/scalable/link.svg")).unwrap();
        std::fs::write(root.join("two/apps/48/link.png"), "").unwrap();
        for packs in [&packs[..], &packs[1..2], &packs[3..]] {
            let index = Index::read(packs);
            for name in ["a", "b.c", "d", "link", "none", "", "a.svg"] {
                for size in [7, 16, 22, 44, 48, 100, 512] {
                    assert_eq!(index.find(name, size), searched(packs, name, size), "{name} at {size}");
                }
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn job(name: &str) -> Job {
        Job { key: (name.into(), 8), from: From::Pack(name.into(), None) }
    }

    fn stand_in(_: &Index, job: &Job) -> Option<Pixmap> {
        match job.key.0.as_str() {
            "slow" => std::thread::sleep(Duration::from_secs(5)),
            "bad" => panic!("a file that brings the drawing down"),
            "none" => return None,
            _ => {}
        }
        Pixmap::new(8, 8)
    }

    #[test]
    fn a_file_that_does_not_come_leaves_the_others_coming() {
        let work = Work::new(vec![], stand_in, || {});
        for name in ["slow", "bad", "none", "a", "b"] {
            work.ask(job(name), false);
        }
        let next = || work.done.recv_timeout(Duration::from_secs(3)).map(|d| (d.key.0, d.pix.is_some()));
        let got: Vec<_> = (0..4).map(|_| next().unwrap()).collect();
        assert_eq!(got, [("bad", false), ("none", false), ("a", true), ("b", true)].map(|(n, there)| (n.to_string(), there)));
    }

    #[test]
    fn what_is_needed_comes_before_what_may_be_and_an_older_round_is_told() {
        fn a_moment(_: &Index, _: &Job) -> Option<Pixmap> {
            std::thread::sleep(Duration::from_millis(30));
            None
        }
        let work = Work::new(vec![], a_moment, || {});
        for name in ["1", "2", "3", "4", "5"] {
            work.ask(job(name), true);
        }
        work.ask(job("5"), false);
        work.ask(job("now"), false);
        let all: Vec<_> = (0..6).map(|_| work.done.recv_timeout(Duration::from_secs(3)).unwrap()).collect();
        let at = |name: &str| all.iter().position(|d| d.key.0 == name).unwrap();
        assert!(at("5") < at("3") && at("now") < at("4"), "{:?}", all.iter().map(|d| &d.key.0).collect::<Vec<_>>());
        assert!(work.done.recv_timeout(Duration::from_millis(100)).is_err(), "each once");
        assert!(all.iter().all(|d| d.round == work.round()));
        work.again(vec![]);
        assert!(all.iter().all(|d| d.round < work.round()));
    }
}
