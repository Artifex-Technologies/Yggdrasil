//! General > Storage > Storage analyzer (`yggdrasil-settings storage:map` for the system's own drive): a drive as a picture in
//! which each folder and file has a block as large as the room it takes. packages/cleanup counts (map.rs); this is the page.
//!
//! - A click on a folder's block, or on its row in the list below, goes into it; Back goes up again. A big folder shows faintly what
//!   is in it.
//! - What could not be looked into, or is nobody's file (the file system's own room), is a block of its own on the drive's first
//!   level, so that the picture is as large as what is used.
//! - The picture is for the pointer. The list under it has the same things by name, for the keyboard and for screen readers.
//! - Counting starts when the page is opened, at the lowest priority, waits while a game runs, and ends when the page is left. The
//!   finished picture stays while Storage is open. Nothing is changed here.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, pos2, vec2, CornerRadius, FontId, Rect, RichText, Sense, Stroke, StrokeKind};
use yggdrasil_cleanup::map::{self, Map, Said, Thing};
use yggdrasil_cleanup::{self as cleanup, Stop};
use yggdrasil_conf::size::human_size;
use yggdrasil_ui::theme::Palette;

use crate::cleanup_ui::Here;
use crate::general::Disk;
use crate::{ui, App, Page};

pub const TITLE: &str = "Storage analyzer";
/// The word after `storage:` that opens this page.
pub const SUB: &str = "map";

/// How many blocks the picture has at most, and the smallest share of it that one has.
const BLOCKS: usize = 40;
const LEAST: f64 = 0.004;
/// How many rows the list has before "Show more".
const LIST_STEP: usize = 12;
/// How many kinds of files are listed.
const KINDS: usize = 8;
const GAP: f32 = 2.0;
/// From this width on a name that is too long for its block is cut short there.
const LONG: f32 = 180.0;

enum Source {
    Here(Arc<Here>),
    /// A fixture's drive, or the tests' own.
    MadeUp(Map),
}

impl Source {
    fn new() -> Source {
        match crate::fixture::get() {
            Some(f) => Source::MadeUp(made_up(&f.map)),
            None if cfg!(test) => Source::MadeUp(Map::default()),
            None => Source::Here(Arc::new(Here::new())),
        }
    }
}

/// A drive with these files on it, as a count tells it.
fn made_up(files: &[(String, u64)]) -> Map {
    fn add(folder: &mut Thing, way: &[&str], bytes: u64) {
        folder.bytes += bytes;
        let [name, below @ ..] = way else { return };
        let at = folder.things.iter().position(|t| t.name == *name).unwrap_or_else(|| {
            folder.things.push(Thing { name: name.into(), folder: !below.is_empty(), ..Default::default() });
            folder.things.len() - 1
        });
        add(&mut folder.things[at], below, bytes);
        folder.things.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    }
    let mut m =
        Map { top: Thing { name: "/".into(), folder: true, ..Default::default() }, closed: 12, snapshots: true, ..Default::default() };
    for (path, bytes) in files {
        add(&mut m.top, &path.split('/').collect::<Vec<_>>(), *bytes);
        if let Some(end) = Path::new(path).extension().and_then(|e| e.to_str()) {
            match m.kinds.iter_mut().find(|(k, _)| k == end) {
                Some((_, all)) => *all += bytes,
                None => m.kinds.push((end.into(), *bytes)),
            }
        }
    }
    m.kinds.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    m
}

/// A count on its thread; dropped, it ends.
struct Count {
    said: Receiver<Said>,
    stop: Stop,
}

impl Drop for Count {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

pub struct Panel {
    source: Source,
    pub disk: Disk,
    count: Option<Count>,
    /// The count waits for a game to end.
    waits: bool,
    counted: u64,
    map: Option<Map>,
    /// The folder that is shown: the names that lead to it.
    way: Vec<OsString>,
    listed: usize,
}

/// One block of the picture and one row of the list.
#[derive(Clone, Debug, PartialEq)]
struct Block {
    name: String,
    bytes: u64,
    what: What,
    /// What is in it, drawn faintly inside its block.
    within: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    /// A folder that can be gone into.
    Folder(OsString),
    Thing,
    /// Many small things, or what was not looked into.
    Rest,
}

impl App {
    /// The map lives while Storage is open; its counting only while it is shown.
    pub(crate) fn keep_drive_map(&mut self, ctx: &egui::Context) {
        if self.page != Page::Storage {
            (self.map_open, self.drive_map) = (false, None);
        } else if self.map_open {
            if self.drive_map.is_none() {
                // `storage:map`: the system's own drive, once the disks are read
                let first = self.data.storage.as_ref().and_then(|s| s.disks.first().cloned());
                self.drive_map = first.map(|d| Panel::new(Source::new(), d, ctx));
            }
            if let Some(p) = &mut self.drive_map {
                p.poll();
            }
        } else {
            self.drive_map.take_if(|p| p.map.is_none());
        }
    }

    /// Opens the map of a drive: the one that is there already, when it is this drive's.
    pub(crate) fn open_drive_map(&mut self, disk: &Disk, ctx: &egui::Context) {
        self.map_open = true;
        if self.drive_map.as_ref().is_none_or(|p| p.disk.source != disk.source) {
            self.drive_map = Some(Panel::new(Source::new(), disk.clone(), ctx));
        }
    }
}

impl Panel {
    fn new(source: Source, disk: Disk, ctx: &egui::Context) -> Panel {
        let mut p = Panel { source, disk, count: None, waits: false, counted: 0, map: None, way: vec![], listed: LIST_STEP };
        p.recount(ctx);
        p
    }

    fn recount(&mut self, ctx: &egui::Context) {
        (self.count, self.waits, self.counted, self.listed) = (None, false, 0, LIST_STEP);
        self.way.clear();
        self.map = match &self.source {
            Source::MadeUp(m) => Some(m.clone()),
            Source::Here(here) => {
                let (tx, said) = channel();
                let stop = Stop::default();
                let (here, stopped, ctx, top) = (here.clone(), stop.clone(), ctx.clone(), PathBuf::from(&self.disk.mount));
                std::thread::spawn(move || {
                    cleanup::background();
                    let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
                    here.with(|pc| {
                        map::count(&top, &mounts, pc, &stopped, &|s| {
                            let _ = tx.send(s);
                            ctx.request_repaint();
                        })
                    });
                });
                self.count = Some(Count { said, stop });
                None
            }
        };
    }

    fn poll(&mut self) {
        while let Some(c) = &self.count {
            match c.said.try_recv() {
                Ok(Said::Waits(w)) => self.waits = w,
                Ok(Said::Bytes(b)) => self.counted = b,
                Ok(Said::Done(m)) => self.map = Some(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.count = None,
            }
        }
    }

    /// The folders that were gone into, as the page's header names them.
    pub fn levels(&self) -> Vec<String> {
        self.way.iter().map(|n| map::label(n)).collect()
    }

    /// Goes up one folder; false on the drive's first level.
    pub fn up(&mut self) -> bool {
        self.listed = LIST_STEP;
        self.way.pop().is_some()
    }

    fn folder(&self) -> PathBuf {
        self.way.iter().fold(PathBuf::from(&self.disk.mount), |p, n| p.join(n))
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(map) = &self.map else {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spinner();
                let words = match (self.waits, self.counted) {
                    (true, _) => "A game is running: counting goes on when it has ended.".to_string(),
                    (_, 0) => "Counting\u{2026}".into(),
                    (_, b) => format!("Counting\u{2026} {} of {} so far", human_size(b.min(self.disk.used)), human_size(self.disk.used)),
                };
                ui.add(egui::Label::new(words).wrap());
            });
            return;
        };
        let Some(folder) = map.top.at(&self.way) else { return };
        let top = self.way.is_empty();
        let unseen = if top { self.disk.used.saturating_sub(map.top.bytes) } else { 0 };
        let blocks = blocks(folder, unseen, true);
        let all = folder.bytes + unseen;
        let (mut into, mut again) = (None, false);
        ui.add_space(6.0);
        ui.scope(|ui| {
            // (the words in the middle of the buttons' height)
            ui.spacing_mut().interact_size.y = 28.0;
            ui::line(ui, |ui| {
                ui::words(ui, RichText::new(if top { format!("{} used", human_size(all)) } else { human_size(all) }).size(15.0).strong());
                if ui::quiet(ui, pal, "Show in Files").clicked() && matches!(self.source, Source::Here(_)) {
                    crate::sys::spawn("minos", &[&self.folder().to_string_lossy()]);
                }
                again = ui::quiet(ui, pal, "Count again").clicked();
            });
        });
        ui.add_space(6.0);
        if blocks.is_empty() {
            ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, "Nothing is in here", None, |_| {}));
        } else {
            let name = self.way.last().map_or("this drive".to_string(), |n| map::label(n));
            into = picture(ui, pal, &name, &blocks);
            ui::group(ui, pal, Some("The biggest first"), |ui| {
                for (n, b) in blocks.iter().take(self.listed).enumerate() {
                    let words = format!("{} · {}", human_size(b.bytes), share(b.bytes, all));
                    match &b.what {
                        What::Folder(id) => {
                            if ui::nav_row(ui, pal, n == 0, &b.name, Some(&words), |_| {}) {
                                into = Some(id.clone());
                            }
                        }
                        _ => ui::row(ui, pal, n == 0, &b.name, Some(&words), |_| {}),
                    }
                }
                if blocks.len() > self.listed && ui::action(ui, pal, "Show more").clicked() {
                    self.listed += LIST_STEP;
                }
            });
        }
        if top && !map.kinds.is_empty() {
            ui::group(ui, pal, Some("The biggest kinds of files"), |ui| {
                for (n, (end, bytes)) in map.kinds.iter().take(KINDS).enumerate() {
                    ui::row(ui, pal, n == 0, &format!("{} files", end.to_uppercase()), None, |ui| {
                        ui.label(human_size(*bytes));
                    });
                }
            });
        }
        if top {
            ui::footnote(ui, pal, &note(map));
        }
        if let Some(name) = into {
            self.way.push(name);
            self.listed = LIST_STEP;
        }
        if again {
            self.recount(&ui.ctx().clone());
        }
    }
}

/// What the numbers leave out.
fn note(map: &Map) -> String {
    let mut s = String::from("Only looked at: nothing is changed here. ");
    match map.closed {
        0 => {}
        1 => s.push_str("One folder belongs to the system or to somebody else and could not be looked into. "),
        n => s.push_str(&format!("{n} folders belong to the system or to somebody else and could not be looked into. ")),
    }
    if map.snapshots {
        s.push_str("Restore points are not counted: they share most of what they hold with the system. ");
    }
    s.truncate(s.trim_end().len());
    s
}

fn share(bytes: u64, all: u64) -> String {
    match bytes as f64 * 100.0 / all.max(1) as f64 {
        p if p < 1.0 => "under 1 %".into(),
        p => format!("{p:.0} %"),
    }
}

/// What a folder's picture shows, the biggest first; what is too small for a block of its own is one together, at the end.
/// `deep`: with what is in each folder.
fn blocks(folder: &Thing, unseen: u64, deep: bool) -> Vec<Block> {
    let all = folder.bytes + unseen;
    let seen = |bytes: u64| bytes as f64 >= all as f64 * LEAST;
    let mut out: Vec<Block> = folder
        .things
        .iter()
        .take(BLOCKS)
        .filter(|t| seen(t.bytes))
        .map(|t| {
            let what = if t.folder && !t.things.is_empty() { What::Folder(t.name.clone()) } else { What::Thing };
            let within = if deep { blocks(t, 0, false) } else { vec![] };
            Block { name: map::label(&t.name), bytes: t.bytes, what, within }
        })
        .collect();
    let small = folder.bytes - out.iter().map(|b| b.bytes).sum::<u64>();
    for (name, bytes) in [("Not looked into", unseen), ("Smaller things", small)] {
        if bytes > 0 && (seen(bytes) || out.is_empty()) {
            out.push(Block { name: name.into(), bytes, what: What::Rest, within: vec![] });
        }
    }
    out
}

/// Rectangles in `all` with areas as `sizes` (the largest first), as near to squares as they get: they are laid in rows along the
/// shorter side of what is left, and a row ends when one more would make its worst rectangle longer.
fn squares(sizes: &[f64], all: Rect) -> Vec<Rect> {
    let sum: f64 = sizes.iter().sum();
    let mut out = Vec::with_capacity(sizes.len());
    let mut left = all;
    let scale = (all.width() * all.height()) as f64 / sum.max(f64::MIN_POSITIVE);
    let areas: Vec<f64> = sizes.iter().map(|s| s * scale).collect();
    let mut rest = &areas[..];
    while !rest.is_empty() {
        let side = f64::from(left.width().min(left.height()).max(0.01));
        // how long the worst of the first n is, laid along `side`
        let worst = |n: usize| {
            let row: f64 = rest[..n].iter().sum();
            let deep = row / side;
            rest[..n].iter().map(|a| (a / deep / deep).max(deep * deep / a.max(1e-9))).fold(0.0, f64::max)
        };
        let mut n = 1;
        while n < rest.len() && worst(n + 1) <= worst(n) {
            n += 1;
        }
        let deep = (rest[..n].iter().sum::<f64>() / side) as f32;
        let wide = left.width() >= left.height();
        let mut at = left.min;
        for a in &rest[..n] {
            let long = (*a / f64::from(deep.max(1e-6))) as f32;
            let r = Rect::from_min_size(at, if wide { vec2(deep, long) } else { vec2(long, deep) });
            out.push(r.intersect(all));
            if wide {
                at.y += long;
            } else {
                at.x += long;
            }
        }
        if wide {
            left.min.x += deep;
        } else {
            left.min.y += deep;
        }
        rest = &rest[n..];
    }
    out
}

fn round(r: Rect) -> CornerRadius {
    CornerRadius::same(if r.width().min(r.height()) > 26.0 { 6 } else { 2 })
}

/// How much of the accent the `n`th of `all` blocks has: the biggest the most.
fn tone(n: usize, all: usize) -> f32 {
    0.46 - 0.32 * n as f32 / all.max(1) as f32
}

/// The blocks with their names, and in each big folder what is in it: `faint` is 1 for the folder's own blocks, less within them.
fn draw(p: &egui::Painter, pal: &Palette, blocks: &[Block], rects: &[Rect], faint: f32) {
    let named = blocks.iter().filter(|b| b.what != What::Rest).count();
    for (n, (b, r)) in blocks.iter().zip(rects).enumerate() {
        let fill = if b.what == What::Rest { pal.hover } else { pal.tint(tone(n, named) * faint) };
        let line = Stroke::new(1.0, if pal.high_contrast { pal.border } else { fill });
        let (round, r) = (round(*r), r.shrink(GAP / 2.0));
        p.rect(r, round, fill, line, StrokeKind::Inside);
        let room = r.shrink2(vec2(8.0, 6.0));
        if room.width() < 40.0 || room.height() < 16.0 {
            continue;
        }
        let ink = pal.on(fill);
        // a long name ends in dots on a wide block; what has no room for a short one gets none
        let line = |text: String, height: f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(text, FontId::proportional(height), ink);
            job.wrap = egui::text::TextWrapping::truncate_at_width(room.width());
            Some(p.layout_job(job)).filter(|g| !g.elided || room.width() >= LONG)
        };
        let Some(title) = line(b.name.clone(), 13.0) else { continue };
        let mut under = room.top() + title.size().y + 1.0;
        p.galley(room.min, title, ink);
        if let Some(words) = line(human_size(b.bytes), 12.0).filter(|w| under + w.size().y <= room.bottom() + 2.0) {
            p.galley(pos2(room.left(), under), words.clone(), ink);
            under += words.size().y;
        }
        let inside = Rect::from_min_max(pos2(r.left() + 5.0, under + 4.0), r.max - vec2(5.0, 5.0));
        if !b.within.is_empty() && inside.width() > 90.0 && inside.height() > 50.0 {
            draw(p, pal, &b.within, &squares(&b.within.iter().map(|b| b.bytes as f64).collect::<Vec<_>>(), inside), faint * 0.6);
        }
    }
}

/// The picture. The folder whose block was clicked.
fn picture(ui: &mut egui::Ui, pal: &Palette, name: &str, blocks: &[Block]) -> Option<OsString> {
    let wide = ui.available_width();
    // (a click of the pointer only: the list has the same things for the keyboard)
    let (all, resp) = ui.allocate_exact_size(vec2(wide, (wide * 0.5).clamp(160.0, 360.0)), Sense::CLICK);
    let about = format!("A picture of what is in {name}. The list below has the same things.");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &about));
    let rects = squares(&blocks.iter().map(|b| b.bytes as f64).collect::<Vec<_>>(), all);
    let over = resp.hover_pos().and_then(|p| rects.iter().position(|r| r.contains(p)));
    let p = ui.painter().with_clip_rect(all.intersect(ui.clip_rect()));
    draw(&p, pal, blocks, &rects, 1.0);
    if let Some(n) = over.filter(|n| matches!(blocks[*n].what, What::Folder(_))) {
        p.rect_stroke(rects[n].shrink(GAP / 2.0), round(rects[n]), Stroke::new(2.0, pal.text), StrokeKind::Inside);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let b = &blocks[over?];
    let clicked = resp.clicked();
    let sum: u64 = blocks.iter().map(|b| b.bytes).sum();
    resp.on_hover_text_at_pointer(format!("{}\n{} · {}", b.name, human_size(b.bytes), share(b.bytes, sum)));
    match &b.what {
        What::Folder(id) if clicked => Some(id.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use yggdrasil_ui::theme::{contrast, palette, palette_with};

    const GB: u64 = 1 << 30;

    fn disk(mount: &str, used: u64) -> Disk {
        Disk { source: "/dev/x".into(), mount: mount.into(), size: used * 2, used, avail: used }
    }

    fn example() -> Map {
        let files =
            [("home/Videos/a.mkv", 40), ("home/Videos/old/b.mkv", 20), ("home/Pictures/c.png", 10), ("usr/lib/d.so", 20), ("swapfile", 8)];
        made_up(&files.map(|(p, gb)| (p.to_string(), gb * GB)))
    }

    struct Rig {
        ctx: egui::Context,
        panel: Panel,
    }

    type Texts = Vec<(String, Rect)>;

    impl Rig {
        fn new(source: Source, disk: Disk) -> Rig {
            let ctx = egui::Context::default();
            Rig { panel: Panel::new(source, disk, &ctx), ctx }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Texts {
            let pal = palette(true);
            self.panel.poll();
            ui::headless::frame(&self.ctx, events, |ui| self.panel.show(ui, &pal));
            ui::headless::frame(&self.ctx, vec![], |ui| self.panel.show(ui, &pal))
        }

        fn click(&mut self, at: egui::Pos2) -> Texts {
            ui::headless::click(at).into_iter().for_each(|e| {
                self.frame(e);
            });
            self.frame(vec![])
        }
    }

    fn has(texts: &Texts, t: &str) -> bool {
        texts.iter().any(|(x, _)| x == t)
    }

    #[test]
    fn blocks_are_as_large_as_what_they_stand_for() {
        let all = Rect::from_min_size(pos2(10.0, 20.0), vec2(700.0, 350.0));
        for sizes in [vec![1.0], vec![40.0, 30.0, 20.0, 6.0, 3.0, 1.0], (1..=40).rev().map(f64::from).collect(), vec![1e12, 1.0]] {
            let rects = squares(&sizes, all);
            let sum: f64 = sizes.iter().sum();
            for (s, r) in sizes.iter().zip(&rects) {
                let area = f64::from(r.width() * r.height()) / f64::from(all.width() * all.height());
                assert!((area - s / sum).abs() < 0.002, "{s} of {sum}: {area}");
                assert!(all.expand(0.1).contains_rect(*r), "{r:?}");
            }
            for (i, a) in rects.iter().enumerate() {
                let over = |b: &Rect| a.shrink(0.05).intersect(b.shrink(0.05)).is_positive();
                assert!(!rects[i + 1..].iter().any(over), "none lies on another");
            }
        }
        // near to squares: of forty alike none is a thin line
        let alike = squares(&[1.0; 40], all);
        assert!(alike.iter().all(|r| r.width() / r.height() < 3.0 && r.height() / r.width() < 3.0));
    }

    #[test]
    fn a_click_on_a_block_goes_into_the_folder_and_back_goes_up() {
        let mut r = Rig::new(Source::MadeUp(example()), disk("/", 100 * GB));
        let texts = r.frame(vec![]);
        assert!(has(&texts, "100 GB used") && has(&texts, "70.0 GB · 70 %"));
        // what is used and was not found has its block, on the first level only
        assert!(has(&texts, "Not looked into") && has(&texts, "2.0 GB · 2 %"));
        assert!(has(&texts, "MKV files") && has(&texts, "60.0 GB"));
        // the first "home" is in the picture, the second in the list
        let block = ui::headless::at(&texts, "home");
        let texts = r.click(block + vec2(30.0, 40.0));
        assert_eq!(r.panel.levels(), ["home"]);
        assert!(has(&texts, "Pictures") && !has(&texts, "usr") && !has(&texts, "Not looked into") && !has(&texts, "MKV files"));
        // the row in the list does the same
        let row = texts.iter().rfind(|(t, _)| t == "Videos").unwrap().1.center();
        let texts = r.click(row);
        assert_eq!(r.panel.levels(), ["home", "Videos"]);
        // a file is no folder
        let file = ui::headless::at(&texts, "a.mkv");
        r.click(file + vec2(10.0, 30.0));
        assert_eq!(r.panel.levels(), ["home", "Videos"]);
        assert_eq!(r.panel.folder(), Path::new("/home/Videos"));
        assert!(r.panel.up() && r.panel.up() && !r.panel.up());
    }

    #[test]
    fn small_things_are_one_block() {
        let files: Vec<(String, u64)> = (0..200).map(|n| (format!("f{n}"), if n < 3 { 100 * GB } else { GB / 10 })).collect();
        let b = blocks(&made_up(&files).top, 0, true);
        assert_eq!(b.len(), 4);
        assert_eq!((b[3].name.as_str(), b[3].bytes), ("Smaller things", 197 * (GB / 10)));
        assert!(blocks(&Thing::default(), 0, true).is_empty());
        // of a drive nothing could be read from, only that is said
        assert_eq!(blocks(&Thing::default(), GB, true)[0].name, "Not looked into");
    }

    /// The names on the blocks can be read in every scheme's light and dark, on the strongest and the faintest block.
    #[test]
    fn names_can_be_read_on_every_block() {
        for (dark, high) in [(true, false), (false, false), (true, true), (false, true)] {
            for accent in [None, Some([255, 214, 10]), Some([0, 122, 255]), Some([255, 45, 85]), Some([52, 199, 89])] {
                let pal = palette_with(dark, accent, high);
                for (n, faint) in (0..=10).flat_map(|n| [(n, 1.0), (n, 0.6)]) {
                    let fill = pal.tint(tone(n, 10) * faint);
                    assert!(contrast(pal.on(fill), fill) >= 4.5, "{dark} {high} {accent:?} {n}: {}", contrast(pal.on(fill), fill));
                }
                assert!(contrast(pal.on(pal.hover), pal.hover) >= 4.5);
            }
        }
    }

    /// A folder of this computer, counted on its thread.
    #[test]
    fn a_drive_is_counted_and_shown() {
        let dir = std::env::temp_dir().join(format!("settings-drive-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Music")).unwrap();
        std::fs::write(dir.join("Music/song.flac"), vec![1u8; 3 << 20]).unwrap();
        let mut r = Rig::new(Source::Here(Arc::new(Here::new())), disk(dir.to_str().unwrap(), 4 << 20));
        let start = Instant::now();
        while !has(&r.frame(vec![]), "Music") {
            assert!(start.elapsed() < Duration::from_secs(20), "waited too long: {:?}", r.frame(vec![]));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(has(&r.frame(vec![]), "FLAC files"));
    }
}
