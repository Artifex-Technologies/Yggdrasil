//! The bottom bar, as Windows Explorer's: on the left "17 items" in the folder (hidden ones only when they are shown) and its
//! size, then "2 selected" and theirs; a status message for a few seconds; on the right the transfers (transfers.rs).
//!
//! The size: the files directly in the folder are summed from the listing at once; the folders in it are walked on a thread
//! of their own (foldersize.rs), "calculating…" until it is done, and the walk is dropped (stopped) when the folder changes.
//! A folder on a drive that may stall (network and cloud mounts) is never walked: its direct files only, said so.
//!
//! Everything is worked out when the listing, the folder or the selection changes, not on every frame.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align, Layout, RichText, Sense, UiBuilder};
use minos_core::archive;
use minos_core::foldersize::{self, Counted, Counter, Direct};
use minos_core::listing::{self, Entry};
use minos_core::places;
use yggdrasil_ui::theme::Palette;

/// The bar's height in points.
pub const HEIGHT: f32 = 28.0;
/// How long a status message stays.
const MESSAGE_FOR: Duration = Duration::from_secs(8);
/// How many recently counted folders keep their walk's result (YGG-173: a folder visited again shows its size at once).
const RECENT: usize = 24;
/// A folder whose listing keeps changing (a copy into it) is walked again at most this often.
const REWALK_AFTER: Duration = Duration::from_secs(2);

/// What the focused tab shows, borrowed for one frame.
pub struct View<'a> {
    pub dir: &'a Path,
    pub entries: &'a [Entry],
    /// Search results, when the tab shows those instead of the folder.
    pub results: Option<&'a [Entry]>,
    /// The quick filter typed in the search box (a folder's listing only: search results already match the search).
    pub query: &'a str,
    /// The command bar's quick filter (YGG-169), on the folder's listing and on search results alike: the list shows what
    /// passes both, and so does the count (YGG-183).
    pub filter: &'a str,
    pub hidden: bool,
    pub selected: &'a BTreeSet<PathBuf>,
    /// The listing is still on its way (a slow drive, a large archive).
    pub loading: bool,
    /// Show the items and sizes (not in the open and save dialog).
    pub counts: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A folder on a disk: its folders are walked.
    Folder,
    /// A folder on a drive that may stall: only its direct files are summed.
    Stalls,
    /// This PC, a disk's partitions, inside an archive, search results: what the listing says, nothing walked.
    Listing,
    Results,
    Drives,
}

/// The listing a summary was made from: when any of it changes, the summary is made again.
#[derive(Default, PartialEq, Eq)]
struct ListingKey {
    dir: PathBuf,
    /// Where the entries live and how many: a new listing is a new vector (made before the old one is dropped).
    entries: (usize, usize),
    results: Option<(usize, usize)>,
    hidden: bool,
    query: String,
    filter: String,
}

impl ListingKey {
    fn matches(&self, v: &View) -> bool {
        self.dir == v.dir
            && self.entries == (v.entries.as_ptr() as usize, v.entries.len())
            && self.results == v.results.map(|r| (r.as_ptr() as usize, r.len()))
            && self.hidden == v.hidden
            && self.query == v.query
            && self.filter == v.filter
    }
}

/// The selection's sums.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
struct SelSum {
    count: usize,
    bytes: u64,
    /// Folders in the selection whose size is not known yet.
    pending: bool,
    /// Folders in the selection that are not counted (a drive that may stall).
    files_only: bool,
}

#[derive(Default)]
pub struct StatusBar {
    key: ListingKey,
    kind: Option<Kind>,
    /// The listing's sums of what is shown.
    direct: Direct,
    /// The folders shown on the last walk, and whether each passes the filter.
    walk_dirs: Vec<PathBuf>,
    /// The walk for `walk_dirs`, and its result.
    counter: Option<Counter>,
    counted: Option<Counted>,
    /// What the walk was for (the folder and the hidden-items setting), and when it started.
    walk_for: Option<(PathBuf, bool)>,
    walk_started: Option<Instant>,
    /// The listing changed while a walk ran recently: walk again at this time.
    rewalk_at: Option<Instant>,
    /// The folder's total, once the walk is in.
    total: Option<u64>,
    /// Recent walks' results: the folder, the hidden-items setting, the folders walked and what they held (newest last).
    recent: Vec<(PathBuf, bool, Vec<PathBuf>, Counted)>,
    /// The selection's fingerprint (how many, and their paths hashed together) and sums.
    sel_key: (usize, u64, u64),
    sel: SelSum,
    /// Bumped whenever the listing's summary or the walk's result changes, so the selection is summed again.
    generation: u64,
    message: String,
    message_at: Option<Instant>,
}

impl StatusBar {
    /// A status message, shown for a few seconds (an empty one changes nothing).
    pub fn say(&mut self, msg: String) {
        if !msg.is_empty() {
            self.message = msg;
            self.message_at = Some(Instant::now());
        }
    }

    /// A message is showing.
    pub fn has_message(&self) -> bool {
        self.message_at.is_some_and(|at| at.elapsed() < MESSAGE_FOR)
    }

    /// Brings the sums up to date for `v` (cheap when nothing changed).
    fn update(&mut self, ctx: &egui::Context, v: &View) {
        if !self.key.matches(v) {
            self.relist(ctx, v);
        }
        if let Some(c) = self.counter.as_ref().and_then(|c| c.poll()) {
            self.counter = None;
            self.remember(&c);
            self.counted = Some(c);
            self.sum_folders(v);
            self.generation += 1;
        }
        if let Some(at) = self.rewalk_at {
            let now = Instant::now();
            if now >= at {
                self.rewalk_at = None;
                self.walk(ctx, v);
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        let fp = fingerprint(v.selected);
        if (fp.0, fp.1, self.generation) != self.sel_key {
            self.sel_key = (fp.0, fp.1, self.generation);
            self.sel = self.sum_selection(v);
        }
    }

    /// The listing changed (another folder, a reload, the filter, hidden items): sum it again, and walk when needed.
    fn relist(&mut self, ctx: &egui::Context, v: &View) {
        let new_dir = self.key.dir != v.dir;
        if new_dir || self.kind.is_none() {
            self.kind = Some(if places::is_virtual(v.dir) {
                Kind::Drives
            } else if archive::split(v.dir).is_some() {
                Kind::Listing
            } else if places::may_stall(v.dir) {
                Kind::Stalls
            } else {
                Kind::Folder
            });
        }
        let kind = if v.results.is_some() { Kind::Results } else { self.kind.unwrap_or(Kind::Listing) };
        self.key.dir.clear();
        self.key.dir.push(v.dir);
        self.key.entries = (v.entries.as_ptr() as usize, v.entries.len());
        self.key.results = v.results.map(|r| (r.as_ptr() as usize, r.len()));
        self.key.hidden = v.hidden;
        self.key.query.clear();
        self.key.query.push_str(v.query);
        self.key.filter.clear();
        self.key.filter.push_str(v.filter);
        self.generation += 1;
        let (q, f) = (v.query.to_lowercase(), v.filter.to_lowercase());
        self.direct = match v.results {
            Some(r) => foldersize::direct(r, |e| named(&e.name, &f)),
            None if kind == Kind::Drives => foldersize::direct(v.entries, |_| true),
            None => foldersize::direct(v.entries, |e| shown(e, v.hidden, &q, &f)),
        };
        if kind != Kind::Folder {
            self.stop_walk();
            return;
        }
        let walk_for = (v.dir.to_path_buf(), v.hidden);
        if self.walk_for.as_ref() != Some(&walk_for) {
            // another folder, or hidden items shown or hidden: what was counted is for something else
            self.stop_walk();
            self.walk(ctx, v);
        } else if self.walk_started.is_some_and(|t| t.elapsed() < REWALK_AFTER) {
            // the listing keeps changing (a copy into it): keep what is shown, walk again shortly
            self.rewalk_at = Some(self.walk_started.unwrap_or_else(Instant::now) + REWALK_AFTER);
            ctx.request_repaint_after(REWALK_AFTER);
            self.sum_folders(v);
        } else {
            self.walk(ctx, v);
        }
    }

    fn stop_walk(&mut self) {
        self.counter = None;
        self.counted = None;
        self.walk_for = None;
        self.walk_started = None;
        self.rewalk_at = None;
        self.total = None;
        self.walk_dirs.clear();
    }

    /// Walks the folders shown (by the hidden-items setting; the filter only picks which totals are added up, so typing in
    /// it never starts a walk). Until it is in, the last walk's numbers stay (or "calculating…").
    fn walk(&mut self, ctx: &egui::Context, v: &View) {
        self.walk_dirs.clear();
        self.walk_dirs.extend(v.entries.iter().filter(|e| e.is_dir && (v.hidden || !e.hidden)).map(|e| e.path.clone()));
        self.walk_for = Some((v.dir.to_path_buf(), v.hidden));
        self.walk_started = Some(Instant::now());
        if self.walk_dirs.is_empty() {
            self.counter = None;
            self.counted = Some(Counted::default());
            self.sum_folders(v);
            return;
        }
        let c = ctx.clone();
        // a new walk replaces (and so stops) the one before
        self.counter = Some(Counter::start(self.walk_dirs.clone(), move || c.request_repaint()));
        // the last numbers stay up only while they are for this same list of folders
        if self.counted.as_ref().is_some_and(|c| c.bytes.len() != self.walk_dirs.len()) {
            self.counted = None;
        }
        // a folder counted recently, with the same folders in it: its size at once, while the walk counts it again
        if self.counted.is_none() {
            self.counted = self
                .recent
                .iter()
                .rev()
                .find(|(d, h, dirs, _)| d == v.dir && *h == v.hidden && *dirs == self.walk_dirs)
                .map(|(.., c)| c.clone());
        }
        self.sum_folders(v);
    }

    /// Keeps a walk's result for the folder it was for (the newest RECENT only).
    fn remember(&mut self, c: &Counted) {
        let Some((dir, hidden)) = self.walk_for.clone() else { return };
        self.recent.retain(|(d, h, ..)| !(d == &dir && *h == hidden));
        self.recent.push((dir, hidden, self.walk_dirs.clone(), c.clone()));
        if self.recent.len() > RECENT {
            self.recent.remove(0);
        }
    }

    /// The folder's total from the walk: the files shown plus the folders shown (the filter applies).
    fn sum_folders(&mut self, v: &View) {
        self.total = None;
        let Some(c) = &self.counted else { return };
        if c.bytes.len() != self.walk_dirs.len() {
            return;
        }
        let (q, f) = (v.query.to_lowercase(), v.filter.to_lowercase());
        let folders: u64 = self
            .walk_dirs
            .iter()
            .zip(&c.bytes)
            .filter(|(p, _)| {
                let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                named(&n, &q) && named(&n, &f)
            })
            .map(|(_, b)| *b)
            .sum();
        self.total = Some(self.direct.file_bytes + folders);
    }

    fn sum_selection(&self, v: &View) -> SelSum {
        let mut s = SelSum::default();
        if v.selected.is_empty() {
            return s;
        }
        let list = v.results.unwrap_or(v.entries);
        let mut folders = false;
        for e in list.iter().filter(|e| v.selected.contains(&e.path)) {
            s.count += 1;
            if e.is_dir {
                folders = true;
            } else {
                s.bytes += e.size;
            }
        }
        if folders && self.kind == Some(Kind::Folder) && v.results.is_none() {
            match &self.counted {
                Some(c) if c.bytes.len() == self.walk_dirs.len() => {
                    s.bytes += self.walk_dirs.iter().zip(&c.bytes).filter(|(p, _)| v.selected.contains(*p)).map(|(_, b)| *b).sum::<u64>();
                }
                _ => s.pending = true,
            }
        } else if folders && self.kind != Some(Kind::Drives) {
            s.files_only = true;
        }
        s
    }

    /// The bar's left part and the message; `right` draws the right end (the transfers).
    /// What `v` shows and what of it is selected; `label` names the pane in split view.
    fn counts(&mut self, ui: &mut egui::Ui, pal: &Palette, v: &View, label: Option<&str>) {
        let ctx = ui.ctx().clone();
        if v.counts {
            self.update(&ctx, v);
        } else {
            self.stop_walk();
            self.kind = None;
            self.key = ListingKey::default();
        }
        let kind = if v.results.is_some() { Kind::Results } else { self.kind.unwrap_or(Kind::Listing) };
        let dim = |t: String| RichText::new(t).size(12.5).color(pal.dim);
        if let Some(l) = label {
            ui.label(RichText::new(l).size(12.5).color(pal.text));
        }
        if v.counts && v.loading {
            ui.label(dim("Reading…".into()));
        } else if v.counts {
            let n = self.direct.items;
            let noun = if kind == Kind::Results { plural(n, "result", "results") } else { plural(n, "item", "items") };
            ui.label(dim(format!("{n} {noun}")));
            if let Some((size, tip)) = self.size_text(kind) {
                sep(ui, pal);
                let r = ui.label(dim(size));
                if let Some(tip) = tip {
                    r.on_hover_text(tip);
                }
            }
        }
        if v.counts && self.sel.count > 0 {
            sep(ui, pal);
            let mut t = format!("{} selected", self.sel.count);
            if self.sel.pending {
                t += " · calculating…";
            } else if self.sel.bytes > 0 || !self.sel.files_only {
                t += &format!(" · {}", listing::human_size(self.sel.bytes));
                if self.sel.files_only {
                    t += " in files";
                }
            }
            ui.label(dim(t));
        }
    }

    /// The bar: what `v` shows (its counts and the selection's), in split view the other pane's after it (`also`, each
    /// pane's with its side named, YGG-173), a message for a few seconds, and `right` at the right end.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        v: &View,
        also: Option<(&mut StatusBar, &View)>,
        right: impl FnOnce(&mut egui::Ui),
    ) {
        let ctx = ui.ctx().clone();
        let split = also.is_some();
        ui.add_space(6.0);
        self.counts(ui, pal, v, split.then_some("Left:"));
        if let Some((other, ov)) = also {
            sep(ui, pal);
            other.counts(ui, pal, ov, Some("Right:"));
        }
        let message = match self.message_at {
            Some(at) if at.elapsed() < MESSAGE_FOR => {
                ctx.request_repaint_after(MESSAGE_FOR - at.elapsed());
                Some(self.message.as_str())
            }
            _ => None,
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(4.0);
            right(ui);
            if let Some(m) = message {
                let rest = ui.available_rect_before_wrap();
                ui.scope_builder(UiBuilder::new().max_rect(rest).layout(Layout::left_to_right(Align::Center)), |ui| {
                    sep(ui, pal);
                    ui.add(egui::Label::new(RichText::new(m).size(12.5).color(pal.text)).truncate()).on_hover_text(m);
                });
            }
        });
    }

    /// The folder's size as the bar says it, with a tooltip when it needs explaining.
    fn size_text(&self, kind: Kind) -> Option<(String, Option<&'static str>)> {
        let d = &self.direct;
        match kind {
            Kind::Drives => None,
            Kind::Results | Kind::Listing if d.file_bytes == 0 && d.folders > 0 => None,
            Kind::Results | Kind::Listing => {
                let tip = (d.folders > 0).then_some("Folders are not counted here");
                Some((listing::human_size(d.file_bytes), tip))
            }
            Kind::Stalls => Some((
                format!("{} in files", listing::human_size(d.file_bytes)),
                Some("This folder is on a network or cloud drive: only the files directly in it are counted, so the window never waits on the drive"),
            )),
            Kind::Folder if d.folders == 0 => Some((listing::human_size(d.file_bytes), None)),
            Kind::Folder => match (self.total, &self.counted) {
                (Some(t), Some(c)) if c.partial => Some((
                    format!("{}+", listing::human_size(t)),
                    Some("A network or cloud drive mounted inside is not counted"),
                )),
                (Some(t), _) => Some((listing::human_size(t), None)),
                _ => Some(("calculating…".into(), Some("Adding up what the folders hold"))),
            },
        }
    }
}

/// Whether the listing shows `e` (as the tab's list does: hidden items by the setting, the search box's filter and the command
/// bar's by name). `q` and `f` are lowercase.
fn shown(e: &Entry, hidden: bool, q: &str, f: &str) -> bool {
    (hidden || !e.hidden) && named(&e.name, q) && named(&e.name, f)
}

/// A name passes a lowercase filter (none passes all).
fn named(name: &str, f: &str) -> bool {
    f.is_empty() || name.to_lowercase().contains(f)
}

/// How many are selected and their paths hashed together (order does not matter in a set, and is sorted anyway).
fn fingerprint(sel: &BTreeSet<PathBuf>) -> (usize, u64) {
    if sel.is_empty() {
        return (0, 0);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in sel {
        p.hash(&mut h);
    }
    (sel.len(), h.finish())
}

fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 {
        one
    } else {
        many
    }
}

/// A thin upright line between the bar's parts.
fn sep(ui: &mut egui::Ui, pal: &Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(13.0, 14.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), egui::Stroke::new(1.0, pal.border));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("minos-bar-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn wait_for(bar: &mut StatusBar, ctx: &egui::Context, v: &View) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while bar.counter.is_some() {
            bar.update(ctx, v);
            assert!(Instant::now() < deadline, "the walk did not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// YGG-173: a folder counted before shows its size at once when visited again (the walk runs again behind it); one whose
    /// folders changed waits for the new walk.
    #[test]
    fn a_folder_visited_again_shows_its_size_at_once() {
        let a = tmp("again-a");
        let b = tmp("again-b");
        std::fs::create_dir_all(a.join("sub")).unwrap();
        std::fs::write(a.join("sub/x.bin"), vec![0u8; 500]).unwrap();
        std::fs::create_dir_all(b.join("other")).unwrap();
        let (ea, eb) = (listing::read_dir(&a).unwrap(), listing::read_dir(&b).unwrap());
        let ctx = egui::Context::default();
        let none = BTreeSet::new();
        let mut bar = StatusBar::default();
        let va = View {
            dir: &a,
            entries: &ea,
            results: None,
            query: "",
            filter: "",
            hidden: false,
            selected: &none,
            loading: false,
            counts: true,
        };
        bar.update(&ctx, &va);
        // `update` polls the walk it started, and a walk this small can be done by then (a CI run of a4d10ce): while it
        // runs, no figure; once done, its own
        assert!(bar.total.is_none() || bar.counter.is_none(), "the first visit waits for the walk");
        wait_for(&mut bar, &ctx, &va);
        assert_eq!(bar.total, Some(500));
        let vb = View { dir: &b, entries: &eb, ..va };
        bar.update(&ctx, &vb);
        wait_for(&mut bar, &ctx, &vb);
        // back to a: at once, from what was counted, and counted again behind it (a walk that ended adds to `generation`)
        let walked = bar.generation;
        bar.update(&ctx, &va);
        assert_eq!(bar.total, Some(500), "shown at once");
        wait_for(&mut bar, &ctx, &va);
        assert!(bar.generation > walked, "counted again behind it");
        // a's folders changed: no old figure for the new list
        std::fs::create_dir_all(a.join("new")).unwrap();
        let ea2 = listing::read_dir(&a).unwrap();
        let vb2 = View { dir: &b, entries: &eb, ..va };
        bar.update(&ctx, &vb2);
        wait_for(&mut bar, &ctx, &vb2);
        let va2 = View { entries: &ea2, ..va };
        bar.update(&ctx, &va2);
        assert!(bar.total.is_none() || bar.counter.is_none(), "no old figure while the new list is walked");
        wait_for(&mut bar, &ctx, &va2);
        assert_eq!(bar.total, Some(500));
    }

    #[test]
    fn items_and_size_follow_hidden_items_and_the_walk() {
        let d = tmp("sum");
        std::fs::create_dir_all(d.join("docs/deep")).unwrap();
        std::fs::create_dir_all(d.join(".cache")).unwrap();
        std::fs::write(d.join("docs/deep/a.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(d.join(".cache/c.bin"), vec![0u8; 500]).unwrap();
        std::fs::write(d.join("top.txt"), vec![0u8; 24]).unwrap();
        std::fs::write(d.join(".hidden"), vec![0u8; 6]).unwrap();
        let entries = listing::read_dir(&d).unwrap();
        let ctx = egui::Context::default();
        let none = BTreeSet::new();
        let mut bar = StatusBar::default();
        let v = View {
            dir: &d,
            entries: &entries,
            results: None,
            query: "",
            filter: "",
            hidden: false,
            selected: &none,
            loading: false,
            counts: true,
        };
        bar.update(&ctx, &v);
        assert_eq!(bar.kind, Some(Kind::Folder));
        assert_eq!(bar.direct, Direct { items: 2, folders: 1, file_bytes: 24 });
        // `update` starts the walk and looks at it in the same call: a walk of a few files may be done already
        if bar.counter.is_some() {
            assert_eq!(bar.size_text(Kind::Folder).unwrap().0, "calculating…");
        }
        wait_for(&mut bar, &ctx, &v);
        assert_eq!(bar.total, Some(1024), "the hidden folder is not counted while hidden items are not shown");
        // hidden items shown: counted again, with them
        let v = View { hidden: true, ..v };
        bar.update(&ctx, &v);
        assert_eq!(bar.direct.items, 4);
        wait_for(&mut bar, &ctx, &v);
        assert_eq!(bar.total, Some(1530));
        // the filter only picks which totals add up: no new walk
        let v = View { query: "DOC", ..v };
        bar.update(&ctx, &v);
        assert!(bar.counter.is_none());
        assert_eq!((bar.direct.items, bar.total), (1, Some(1000)));
        // the command bar's filter too: the list shows what passes both, and so does the count (YGG-183)
        let v = View { query: "o", filter: "TOP", ..v };
        bar.update(&ctx, &v);
        assert_eq!((bar.direct.items, bar.total), (1, Some(24)), "top.txt only: docs passes the search box's filter, not the bar's");
        let v = View { query: "", filter: "", ..v };
        bar.update(&ctx, &v);
        assert_eq!(bar.direct.items, 4, "both cleared");
    }

    #[test]
    fn the_selection_is_summed_with_its_folders() {
        let d = tmp("sel");
        std::fs::create_dir_all(d.join("f")).unwrap();
        std::fs::write(d.join("f/x"), vec![0u8; 300]).unwrap();
        std::fs::write(d.join("a"), vec![0u8; 40]).unwrap();
        std::fs::write(d.join("b"), vec![0u8; 2]).unwrap();
        let entries = listing::read_dir(&d).unwrap();
        let ctx = egui::Context::default();
        let sel: BTreeSet<PathBuf> = [d.join("a")].into();
        let mut bar = StatusBar::default();
        let v = View {
            dir: &d,
            entries: &entries,
            results: None,
            query: "",
            filter: "",
            hidden: false,
            selected: &sel,
            loading: false,
            counts: true,
        };
        bar.update(&ctx, &v);
        assert_eq!(bar.sel, SelSum { count: 1, bytes: 40, pending: false, files_only: false });
        let sel2: BTreeSet<PathBuf> = [d.join("a"), d.join("f")].into();
        let v = View { selected: &sel2, ..v };
        bar.update(&ctx, &v);
        wait_for(&mut bar, &ctx, &v);
        bar.update(&ctx, &v);
        assert_eq!(bar.sel, SelSum { count: 2, bytes: 340, pending: false, files_only: false });
    }

    #[test]
    fn another_folder_stops_the_walk_of_the_last() {
        let d = tmp("cancel");
        std::fs::create_dir_all(d.join("one/sub")).unwrap();
        std::fs::create_dir_all(d.join("two")).unwrap();
        let one = listing::read_dir(&d.join("one")).unwrap();
        let two = listing::read_dir(&d.join("two")).unwrap();
        let ctx = egui::Context::default();
        let none = BTreeSet::new();
        let mut bar = StatusBar::default();
        let a = d.join("one");
        let v = View {
            dir: &a,
            entries: &one,
            results: None,
            query: "",
            filter: "",
            hidden: false,
            selected: &none,
            loading: false,
            counts: true,
        };
        // starts the walk of one/sub (and looks at it once: a walk of one empty folder may already be done)
        bar.update(&ctx, &v);
        let b = d.join("two");
        let v2 = View { dir: &b, entries: &two, ..v };
        bar.update(&ctx, &v2);
        // two has no folders: nothing walks, and one's walk was dropped (Counter's drop stops its thread)
        assert!(bar.counter.is_none());
        assert_eq!(bar.total, Some(0));
        assert_eq!(bar.walk_for, Some((b.clone(), false)));
    }

    #[test]
    fn listings_that_are_not_walked() {
        let ctx = egui::Context::default();
        let none = BTreeSet::new();
        let e = |name: &str, dir: bool, size: u64| Entry {
            name: name.into(),
            path: PathBuf::from("/x").join(name),
            is_dir: dir,
            size,
            modified: None,
            created: None,
            hidden: false,
            usage: None,
        };
        let results = vec![e("a", false, 5), e("b", true, 0)];
        let mut bar = StatusBar::default();
        let d = tmp("results");
        let v = View {
            dir: &d,
            entries: &[],
            results: Some(&results),
            query: "",
            filter: "",
            hidden: false,
            selected: &none,
            loading: false,
            counts: true,
        };
        bar.update(&ctx, &v);
        assert!(bar.counter.is_none(), "search results are not walked");
        assert_eq!(bar.size_text(Kind::Results).unwrap().0, listing::human_size(5));
        // the command bar's filter on results: counted as the list shows them (YGG-183)
        let only_b = View { filter: "B", ..v };
        bar.update(&ctx, &only_b);
        assert_eq!(bar.direct.items, 1);
        bar.update(&ctx, &v);
        // a folder on a drive that may stall: the direct files only, said so (the rule itself: foldersize's tests)
        bar.kind = Some(Kind::Stalls);
        let (text, tip) = bar.size_text(Kind::Stalls).unwrap();
        assert!(text.ends_with("in files") && tip.is_some());
    }

    #[test]
    fn a_message_shows_for_a_while() {
        let mut bar = StatusBar::default();
        bar.say(String::new());
        assert!(bar.message_at.is_none(), "an empty message changes nothing");
        bar.say("Folder created".into());
        assert_eq!(bar.message, "Folder created");
        assert!(bar.message_at.is_some_and(|t| t.elapsed() < MESSAGE_FOR));
    }
}
