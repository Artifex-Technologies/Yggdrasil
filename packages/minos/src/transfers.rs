//! Copies and moves, shown the way Proton Drive shows its transfers. One runs at a time; the ones asked for meanwhile wait
//! their turn (and can be cancelled before they start). Expanded, a panel above the bottom bar on the right: a title, one
//! progress bar for everything, "477 of 1515 transfers completed", and the files: the failures, the one being copied, what comes next
//! (at most a hundred), and the ones before, each with a mark and what became of it. Collapsed, only a slim bar and a line in the bottom bar's right end. The question about
//! a file that already exists stays a dialog in the middle of the window. Extracting an archive is a transfer too: the same
//! list, bar, speed and Cancel, with the bytes counted from what has come out against what the archive's listing says. So is a
//! file pasted or opened out of an archive (YGG-378). Nobody waits behind a long copy for a file to open, so that runs beside the
//! queue; nothing of it shows for the first half second, and once the file is open its line is gone. Files that get another format
//! (convert.rs) are a transfer as well.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RichText, Sense};
use minos_core::archive::{self, ExtractSpec, Out, Put};
use minos_core::convert;
use minos_core::fileops::{self, FileEntry, FileState, Level, Line, Progress, Waiting};
use minos_core::flush::{Drive, Drives};
use minos_core::later;
use minos_core::listing;
use minos_core::notes;
use minos_core::places;
use minos_core::queue::{Phase, Queue, Slot};
use minos_core::undo::{Pair, Side, Step};
use yggdrasil_ui::smallwin;
use yggdrasil_ui::theme::Palette;

use crate::icons::{self, Icon};

enum TEvent {
    Conflict(PathBuf, PathBuf, Sender<Option<fileops::Decision>>),
    Done(fileops::Outcome),
    /// An extraction ended: where it went, or why not (`archive::STOPPED` when Cancel stopped it).
    Extracted(Result<Out, String>),
    /// Files were converted.
    Converted(convert::Done),
}

/// How an extraction ended.
pub struct Extracted {
    pub spec: ExtractSpec,
    pub result: Result<Out, String>,
    /// Heimdall's file guard refused the archive: why, for the pop-up.
    pub refusal: Option<archive::Refusal>,
    /// What is new now.
    pub unpacked: Vec<PathBuf>,
}

/// A step that is taken back or done again by a move.
pub struct Going {
    pub step: Step,
    pub side: Side,
    /// Folders that go when nothing is left in them.
    pub made: Vec<PathBuf>,
    /// What came out of the trash already, and why other things did not.
    pub back: Vec<PathBuf>,
    pub failed: Vec<String>,
}

impl Extracted {
    /// What the status line says of it.
    pub fn said(&self) -> String {
        let name = self.spec.name();
        let what = self.spec.items().unwrap_or_else(|| name.clone());
        let opening = self.spec.put == Put::Open;
        match &self.result {
            Ok(out) => match self.spec.put {
                Put::Here => format!("Extracted {what}"),
                Put::NewFolder => format!("Extracted to {}", out.at.display()),
                Put::Paste => format!("Copied {what} from {name}"),
                Put::Open => {
                    let kept = match out.kept.as_slice() {
                        [] => String::new(),
                        [one] => format!(". A copy you opened earlier was changed, so it was kept in {}", one.display()),
                        more => {
                            format!(
                                ". {} copies you opened earlier were changed, so they were kept in {}",
                                more.len(),
                                self.spec.dest.display()
                            )
                        }
                    };
                    format!("{what} is a read-only copy from {name}. To keep changes, save them as a new file{kept}")
                }
            },
            Err(e) if e == archive::STOPPED => format!("Stopped {} {what}", if opening { "opening" } else { "extracting" }),
            Err(e) if e == fileops::UNWRITTEN => format!("Stopped. What was extracted from {name} {}", fileops::EJECT_FIRST),
            // the pop-up says why
            Err(_) if self.refusal.is_some() => format!("Not extracted: {name}"),
            Err(e) if opening => format!("Couldn't open {what}: {e}"),
            Err(e) => format!("{}: {e}", self.spec.archive.display()),
        }
    }
}

/// A transfer that has just ended, for the window to act on (moved items' tags follow them, the folders are read again).
pub struct Finished {
    pub out: fileops::Outcome,
    pub mv: bool,
    pub dest: PathBuf,
    /// Set when it took back a step, or did it again.
    pub going: Option<Going>,
    /// Set when it was an extraction (the other fields are then empty).
    pub extracted: Option<Extracted>,
    /// Set when files were converted (`out` and `dest` are then empty).
    pub converted: Option<(convert::Spec, convert::Done)>,
}

/// The question about a file that is `there` already: the size and date of the coming one and of that, and where to send the answer.
struct Question {
    there: PathBuf,
    details: [Arc<OnceLock<String>>; 2],
    reply: Sender<Option<fileops::Decision>>,
}

impl Question {
    fn new(ctx: &egui::Context, coming: PathBuf, there: PathBuf, reply: Sender<Option<fileops::Decision>>) -> Self {
        // asked once and on a thread: either can be on a drive that is slow to answer
        let details = [&coming, &there].map(|p| {
            let said: Arc<OnceLock<String>> = Default::default();
            let (s, p, c) = (said.clone(), p.clone(), ctx.clone());
            let read = move || {
                if let Ok(m) = std::fs::metadata(p) {
                    let changed = m.modified().ok().map(minos_core::fmt::local).unwrap_or_default();
                    let _ = s.set(format!("{}, {changed}", listing::human_size(m.len())));
                }
            };
            let _ = later::ask(later::MOMENT, read, move || c.request_repaint());
            said
        });
        Question { there, details, reply }
    }
}

/// One copy or move: waiting, running on its own thread, or ended.
pub struct Job {
    what: String,
    mv: bool,
    /// What to bring (taken by the worker when it starts).
    paths: Vec<PathBuf>,
    dest: PathBuf,
    prog: Arc<Progress>,
    rx: Option<Receiver<TEvent>>,
    asked: Instant,
    started: Option<Instant>,
    /// Recent (seconds, bytes done) readings, for the speed.
    samples: VecDeque<(f64, u64)>,
    /// Bytes and files a second, from the readings.
    speed: f64,
    fspeed: f64,
    /// The file the thread is waiting for an answer about.
    ask: Option<Question>,
    /// "Do this for all": the answer given to every later question.
    sticky: Option<fileops::Decision>,
    all: bool,
    /// It ended early: Cancel, or Stop in the question.
    stopped: bool,
    /// An extraction instead of a copy or move.
    extract: Option<ExtractSpec>,
    /// Files that get another format.
    convert: Option<convert::Spec>,
    /// A move of each of these to its own place, for a step.
    going: Option<(Vec<Pair>, Going)>,
    /// Who is asked about the drives (a stand-in in the tests).
    drive: Arc<dyn Drive>,
}

impl Job {
    fn new(paths: Vec<PathBuf>, dest: PathBuf, mv: bool) -> Self {
        let n = paths.len();
        let what = format!(
            "{} {} to {}",
            if mv { "Moving" } else { "Copying" },
            if n == 1 { paths[0].file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default() } else { format!("{n} items") },
            dest.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| dest.display().to_string())
        );
        let prog = Arc::new(Progress::default());
        if let (true, Ok(mut log)) = (n > 1, prog.log.lock()) {
            // which ones, while it waits its turn (whether they are folders the worker looks up: a drive can take its time)
            let next = paths.iter().take(fileops::AHEAD).map(|p| Waiting { path: p.clone(), is_dir: false }).collect();
            log.ahead.push(Level { next, more: n > fileops::AHEAD });
        }
        Self {
            what,
            mv,
            paths,
            dest,
            prog,
            rx: None,
            asked: Instant::now(),
            started: None,
            samples: VecDeque::new(),
            speed: 0.0,
            fspeed: 0.0,
            ask: None,
            sticky: None,
            all: false,
            stopped: false,
            extract: None,
            convert: None,
            going: None,
            drive: Arc::new(Drives),
        }
    }

    fn back(ways: Vec<Pair>, going: Going) -> Self {
        let mut job = Self::new(ways.iter().map(|w| w.from.clone()).collect(), PathBuf::new(), true);
        job.what = format!("{}: {}", if going.side == Side::Undo { "Undoing" } else { "Redoing" }, going.step.what);
        job.going = Some((ways, going));
        job
    }

    fn extraction(spec: ExtractSpec) -> Self {
        let mut job = Self::new(vec![], spec.dest.clone(), false);
        let (name, items) = (spec.name(), spec.items());
        job.extract = Some(spec);
        job.what = match items {
            Some(items) => format!("{} {items} from {name}", job.verb()),
            None => format!("{} {name}", job.verb()),
        };
        job
    }

    fn conversion(spec: convert::Spec) -> Self {
        let mut job = Self::new(spec.files.clone(), PathBuf::new(), false);
        job.what = format!("Converting {}", spec.what());
        job.convert = Some(spec);
        job
    }

    /// "Opening", "Extracting", "Converting", "Moving" or "Copying".
    fn verb(&self) -> &'static str {
        match (&self.extract, self.mv) {
            (Some(x), _) if x.put == Put::Open => "Opening",
            (Some(_), _) => "Extracting",
            _ if self.convert.is_some() => "Converting",
            (None, true) => "Moving",
            (None, false) => "Copying",
        }
    }

    /// The extraction's total is not known (the archive's listing could not be read): the bar only moves, and the time says
    /// it is alive.
    fn unknown_total(&self) -> bool {
        self.extract.is_some() && !self.prog.scanning.load(Relaxed) && self.prog.total_bytes.load(Relaxed) == 0
    }

    /// All of it came out, and Heimdall still checks it (its virus scanner alone takes seconds to start).
    fn checking(&self) -> bool {
        let (done, total) = (self.prog.done_bytes.load(Relaxed), self.prog.total_bytes.load(Relaxed));
        let writes = self.prog.writing.load(Relaxed);
        self.prog.checked.load(Relaxed) && self.rx.is_some() && total > 0 && done >= total && !writes
    }

    /// An extraction starts on a thread of its own; its line in the list is the archive, or the item taken out of it, with the
    /// bytes unpacked so far.
    fn start_extract(&mut self, ctx: &egui::Context, spec: ExtractSpec) {
        let (tx, rx) = channel();
        let (c, p, drive) = (ctx.clone(), self.prog.clone(), self.drive.clone());
        if let Ok(mut log) = p.log.lock() {
            log.recent.push_back(FileEntry {
                name: spec.items().unwrap_or_else(|| spec.name()),
                src: spec.archive.clone(),
                dst: spec.dest.clone(),
                is_dir: false,
                size: 0,
                done: 0,
                state: FileState::Copying,
            });
        }
        std::thread::spawn(move || {
            // before anything is written there, and the folder it goes to may still have to be made. What is opened is only for now
            let there = || spec.dest.ancestors().find(|d| d.exists()).unwrap_or(&spec.dest);
            let allowed = if spec.put == Put::Open { Ok(()) } else { fileops::refuse_trash(there()) };
            let place = (spec.put != Put::Open).then(|| drive.place(there()));
            let r = allowed.map_err(|e| e.to_string()).and_then(|()| archive::extract_with_progress(&spec, &p));
            let r = r.and_then(|out| place.map_or(Ok(()), |place| fileops::write_out(place, &p, drive)).map(|()| out));
            let _ = tx.send(TEvent::Extracted(r));
            c.request_repaint();
        });
        self.rx = Some(rx);
        self.started = Some(Instant::now());
    }

    fn start_convert(&mut self, ctx: &egui::Context, spec: convert::Spec) {
        let (tx, rx) = channel();
        let (c, p, drive) = (ctx.clone(), self.prog.clone(), self.drive.clone());
        self.prog.scanning.store(true, Relaxed);
        std::thread::spawn(move || {
            let _ = tx.send(TEvent::Converted(convert::run(&spec, &p, drive)));
            c.request_repaint();
        });
        self.rx = Some(rx);
        self.started = Some(Instant::now());
    }

    /// The text of an extraction's line that Heimdall refused: the reason is in the pop-up, the one place it is shown.
    pub const NOT_UNPACKED: &'static str = "Not extracted";

    /// The extraction's line in the list ends well, stopped, or failed with the reason (`refused`: only "Not extracted"). When all
    /// of it is there, what the file guard left out and the files the virus scanner did not check in full are listed under it.
    fn finish_extract(&mut self, result: &Result<Out, String>, refused: bool) {
        let Ok(mut log) = self.prog.log.lock() else { return };
        let Some(mut e) = log.recent.pop_back() else { return };
        let unwritten = result.as_ref().is_err_and(|m| m == fileops::UNWRITTEN);
        match result {
            Err(m) if m == archive::STOPPED => {
                e.state = FileState::Stopped;
                log.recent.push_back(e);
            }
            Err(m) if !unwritten => {
                e.state = FileState::Failed(if refused { Self::NOT_UNPACKED.into() } else { m.clone() });
                log.failures += 1;
                log.failed.push(e);
            }
            _ => {
                let unscanned = self.prog.unscanned.lock().map(|mut u| std::mem::take(&mut *u)).unwrap_or_default();
                log.unscanned = unscanned.len() as u64;
                let left_out = self.prog.left_out.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default();
                log.left_out = left_out.len() as u64;
                // the list shows the newest line first: the archive's own is added last, and these in front of it backwards
                let room = fileops::LOG_CAP - 1;
                for (name, why) in left_out.into_iter().take(room.saturating_sub(unscanned.len())).rev() {
                    log.recent.push_back(FileEntry {
                        src: e.src.join(&name),
                        name,
                        dst: e.dst.clone(),
                        is_dir: false,
                        size: 0,
                        done: 0,
                        state: FileState::LeftOut(format!("Left out: {why}")),
                    });
                }
                for f in unscanned.into_iter().take(room).rev() {
                    log.recent.push_back(FileEntry {
                        name: f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        src: e.src.clone(),
                        dst: f,
                        is_dir: false,
                        size: 0,
                        done: 0,
                        state: FileState::PartlyScanned,
                    });
                }
                e.done = e.size;
                e.state = if unwritten { FileState::Unwritten } else { FileState::Done };
                log.recent.push_back(e);
            }
        }
    }

    /// The worker and the counting thread start.
    fn start(&mut self, ctx: &egui::Context) {
        if let Some(spec) = self.extract.clone() {
            return self.start_extract(ctx, spec);
        }
        if let Some(spec) = self.convert.clone() {
            return self.start_convert(ctx, spec);
        }
        let (tx, rx) = channel();
        let c = ctx.clone();
        let paths = std::mem::take(&mut self.paths);
        let (wp, dest, mv, drive) = (self.prog.clone(), self.dest.clone(), self.mv, self.drive.clone());
        let ways = self.going.as_mut().map(|(ways, going)| (std::mem::take(ways), std::mem::take(&mut going.made)));
        // (counting from the first moment on, though what is to be counted is only known a little later)
        self.prog.scanning.store(true, Relaxed);
        std::thread::spawn(move || {
            let paths = if ways.is_none() { notes::with_theirs(paths, &dest, mv) } else { paths };
            let (srcs, p) = (paths.clone(), wp.clone());
            std::thread::spawn(move || fileops::scan(&srcs, &p));
            let mut ask = |a: &Path, b: &Path| {
                let (rt, rr) = channel();
                tx.send(TEvent::Conflict(a.to_path_buf(), b.to_path_buf(), rt)).ok()?;
                c.request_repaint();
                rr.recv().ok().flatten()
            };
            let out = match ways {
                Some((ways, made)) => fileops::put_back_at(&ways, &made, &mut ask, &wp, drive),
                None => fileops::transfer(&paths, &dest, mv, &mut ask, &wp, drive),
            };
            let _ = tx.send(TEvent::Done(out));
            c.request_repaint();
        });
        self.rx = Some(rx);
        self.started = Some(Instant::now());
    }

    /// Cancel: the worker stops at the next piece (a half-written file is removed) and a pending question is answered Stop. What is
    /// copied is still written to the drive; Cancel then ends that wait too.
    fn cancel(&mut self) {
        self.prog.stop();
        self.answer_stop();
    }

    fn answer_stop(&mut self) {
        if let Some(q) = self.ask.take() {
            let _ = q.reply.send(None);
        }
    }

    /// The speed from the readings of the last four seconds.
    fn sample(&mut self) {
        let Some(t) = self.started else { return };
        let now = t.elapsed().as_secs_f64();
        let done = self.prog.done_bytes.load(Relaxed);
        self.samples.push_back((now, done));
        while self.samples.len() > 2 && now - self.samples[0].0 > 4.0 {
            self.samples.pop_front();
        }
        let (t0, b0) = self.samples[0];
        self.speed = if now - t0 > 0.4 { done.saturating_sub(b0) as f64 / (now - t0) } else { 0.0 };
        self.fspeed = self.prog.done_files.load(Relaxed) as f64 / now.max(0.5);
        if self.extract.is_some() {
            if let Ok(mut log) = self.prog.log.lock() {
                if let Some(e) = log.recent.back_mut().filter(|e| e.state == FileState::Copying) {
                    (e.done, e.size) = (done, self.prog.total_bytes.load(Relaxed));
                }
            }
        }
    }
}

/// Whether an extraction ended because of Cancel, by its error.
fn ended_early(why: &str) -> bool {
    why == archive::STOPPED || why == fileops::UNWRITTEN
}

/// How long a file may take to open, or a folder to be listed, before the window says so: most are there sooner, and nothing is to
/// flash up for them.
pub const HUSH: Duration = Duration::from_millis(500);

/// A file to open that has not taken that long yet.
fn hushed(s: &Slot<Job>) -> bool {
    s.aside && s.phase != Phase::Finished && s.job.asked.elapsed() < HUSH
}

/// Every transfer's numbers together, for the title, the bar and the bottom bar's line.
#[derive(Default)]
struct Totals {
    /// Files, and whole folders that were moved in one step.
    files_done: u64,
    /// None when folders were moved in one step: their files were not done one by one.
    files_total: Option<u64>,
    bytes_done: u64,
    bytes_total: u64,
    /// Still counting what the running one has to do.
    scanning: bool,
    failures: u64,
    /// Files unpacked that the virus scanner did not check in full.
    unscanned: u64,
    /// What the file guard did not unpack.
    left_out: u64,
    queued: usize,
    /// The running one: "Copying", "Moving", "Extracting" or "Opening", its speed, and its own bytes left.
    running: Option<(&'static str, f64, u64)>,
    stopped: bool,
    /// What the running one waits for: its turn on the drive, or the drive itself once everything is copied.
    waits: Option<&'static str>,
    /// The running one is an extraction, and how long it has run when its total is not known (the bar then only moves).
    extracting: bool,
    unknown: Option<u64>,
    /// All of the running one is there, and Heimdall still checks it.
    checking: bool,
}

impl Totals {
    /// How much of everything started is done, 0 to 1 (finished ones count as whole).
    fn frac(&self) -> f32 {
        if self.running.is_none() {
            return 1.0;
        }
        if self.bytes_total == 0 {
            return 0.0;
        }
        (self.bytes_done as f64 / self.bytes_total as f64).clamp(0.0, 1.0) as f32
    }

    /// "12 of 30", or "12" when there is no telling of how many.
    fn files(&self) -> String {
        match self.files_total {
            Some(all) => format!("{} of {all}{}", self.files_done, if self.scanning { "+" } else { "" }),
            None => self.files_done.to_string(),
        }
    }

    /// "about 3 min left", once the totals are counted and the speed is known.
    fn left(&self) -> Option<String> {
        let (_, speed, left) = self.running?;
        if self.scanning || speed <= 1.0 || left == 0 {
            return None;
        }
        Some(format!("about {} left", duration((left as f64 / speed) as u64)))
    }
}

/// "3 h 12 min", "4 min", "12 s" (as the copy window always said it).
pub fn duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{} h {} min", secs / 3600, secs % 3600 / 60)
    } else if secs >= 60 {
        format!("{} min", secs / 60 + 1)
    } else {
        format!("{secs} s")
    }
}

/// What the bottom bar's "2 left out" means.
const LEFT_OUT: &str = "Heimdall doesn't extract links, devices, or encrypted files. Show which ones were in the archive.";

/// What its "2 files not fully scanned" means.
const NOT_FULLY_SCANNED: &str =
    "Extracted, but the virus scanner didn't check everything (large files are over its limits). Show which files.";

/// What the bar says when nothing more comes out and it is not done.
const CHECKING: &str = " · Heimdall is checking it…";

/// How tall one line of the panel's list is.
const ROW_H: f32 = 44.0;
const PANEL_W: f32 = 440.0;

/// The transfers, their panel and their part of the bottom bar. They start as they were last left, at first collapsed.
#[derive(Default)]
pub struct Transfers {
    q: Queue<Job>,
    /// The panel is open; collapsed, only the bottom bar's line shows.
    pub expanded: bool,
}

impl Transfers {
    /// As they were last left.
    pub fn left(expanded: bool) -> Transfers {
        Transfers { expanded, ..Default::default() }
    }

    /// A copy or move of `paths` into `dest`, merging with what is there. It starts at once when nothing else runs, else it
    /// waits its turn. How many are before it.
    pub fn push(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, dest: PathBuf, mv: bool) -> usize {
        let ahead = self.q.iter().filter(|s| s.phase != Phase::Finished && !s.aside).count();
        self.q.push(Job::new(paths, dest, mv));
        ctx.request_repaint();
        ahead
    }

    /// The moves that take back a step, or do it again.
    pub fn push_back(&mut self, ctx: &egui::Context, ways: Vec<Pair>, going: Going) {
        self.q.push(Job::back(ways, going));
        ctx.request_repaint();
    }

    /// What there is to see.
    fn shown(&self) -> impl Iterator<Item = &Slot<Job>> {
        self.q.listed().filter(|s| !hushed(s))
    }

    pub fn is_empty(&self) -> bool {
        self.shown().next().is_none()
    }

    /// Whether something that shows runs or waits.
    fn busy(&self) -> bool {
        self.shown().any(|s| s.phase != Phase::Finished)
    }

    /// The running one the title and the bars are about: of a file being opened and a copy it runs beside, the file, which was
    /// asked for last and is soon done.
    fn current(&self) -> Option<&Slot<Job>> {
        self.shown().filter(|s| s.phase == Phase::Running).max_by_key(|s| s.aside)
    }

    /// Something to take out of an archive (see `ExtractSpec`), in the same list and waiting its turn as a copy does. A file to
    /// open runs beside them, and is not opened twice when it is asked for again while it is on its way.
    pub fn push_extract(&mut self, ctx: &egui::Context, spec: ExtractSpec) {
        if spec.put != Put::Open {
            self.q.push(Job::extraction(spec));
        } else if !self.q.iter().any(|s| s.phase != Phase::Finished && s.job.extract.as_ref() == Some(&spec)) {
            self.q.push_aside(Job::extraction(spec));
        }
        ctx.request_repaint();
    }

    /// Files that get another format, each beside its original.
    pub fn push_convert(&mut self, ctx: &egui::Context, spec: convert::Spec) {
        self.q.push(Job::conversion(spec));
        ctx.request_repaint();
    }

    /// Nothing runs or waits, whether it shows or not.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        !self.q.busy()
    }

    /// One of them waits for an answer.
    pub fn asks(&self) -> bool {
        self.q.running().any(|s| s.job.ask.is_some())
    }

    /// The title of each that has not ended.
    #[cfg(test)]
    pub fn titles(&self) -> Vec<&str> {
        self.q.iter().filter(|s| s.phase != Phase::Finished).map(|s| s.job.what.as_str()).collect()
    }

    /// Quitting: what runs is cancelled and given up to `wait` to stop (an extraction kills its tool and removes its hidden
    /// folder; a copy removes its half-written file, and what is copied is written to the drive). A question it waits on is
    /// answered Stop. Whether all of it stopped in time: a move that did not leaves the originals. The waiting ones never start.
    pub fn stop_for_exit(&mut self, wait: Duration) -> bool {
        let end = Instant::now() + wait;
        let running: Vec<u64> = self.q.running().map(|s| s.id).collect();
        for &id in &running {
            if let Some(Slot { job, .. }) = self.q.get_mut(id) {
                // not as the Cancel button does: the drive gets the time there is
                job.prog.cancel.store(true, Relaxed);
                job.answer_stop();
            }
        }
        let mut all = true;
        for id in running {
            let Some(Slot { job, .. }) = self.q.get_mut(id) else { continue };
            let stopped = match &job.rx {
                None => true,
                Some(rx) => loop {
                    match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                        Ok(TEvent::Conflict(_, _, reply)) => {
                            let _ = reply.send(None);
                        }
                        Ok(TEvent::Done(_) | TEvent::Extracted(_) | TEvent::Converted(_))
                        | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break true,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break false,
                    }
                },
            };
            if stopped {
                job.stopped = true;
                job.rx = None;
                self.q.finish(id);
            }
            all &= stopped;
        }
        all
    }

    /// Cancel: a waiting one is taken off the list, a running one stops.
    fn cancel(&mut self, id: u64) {
        if self.q.cancel_queued(id).is_none() {
            if let Some(s) = self.q.get_mut(id) {
                s.job.cancel();
            }
        }
    }

    /// Takes what the running transfers report, shows the "already exists" dialog while one waits for an answer, and starts
    /// the next one when one ends. The ones that ended.
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<Finished> {
        let mut out = vec![];
        let running: Vec<u64> = self.q.running().map(|s| s.id).collect();
        for id in running {
            let Some(Slot { job, aside, .. }) = self.q.get_mut(id) else { continue };
            let mut finished: Option<fileops::Outcome> = None;
            let mut extracted: Option<Result<Out, String>> = None;
            let mut converted: Option<convert::Done> = None;
            if let Some(rx) = &job.rx {
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        TEvent::Conflict(a, b, reply) => match job.sticky {
                            Some(d) => {
                                let _ = reply.send(Some(d));
                            }
                            None => job.ask = Some(Question::new(ctx, a, b, reply)),
                        },
                        TEvent::Done(out) => finished = Some(out),
                        TEvent::Extracted(r) => {
                            let stopped = r.as_ref().is_err_and(|m| ended_early(m));
                            finished = Some(fileops::Outcome { stopped, ..Default::default() });
                            extracted = Some(r);
                        }
                        TEvent::Converted(done) => {
                            finished = Some(fileops::Outcome { stopped: done.stopped, ..Default::default() });
                            converted = Some(done);
                        }
                    }
                }
            }
            match finished {
                Some(ended) => {
                    job.stopped = ended.stopped;
                    job.rx = None;
                    job.ask = None;
                    job.speed = 0.0;
                    let extracted = extracted.zip(job.extract.clone()).map(|(result, spec)| {
                        let refusal = job.prog.refused.lock().ok().and_then(|mut r| r.take());
                        job.finish_extract(&result, refusal.is_some());
                        let unpacked = job.prog.unpacked.lock().map(|mut u| std::mem::take(&mut *u)).unwrap_or_default();
                        Extracted { spec, result, refusal, unpacked }
                    });
                    let converted = job.convert.clone().zip(converted);
                    let going = job.going.take().map(|(_, going)| going);
                    out.push(Finished { out: ended, mv: job.mv, dest: job.dest.clone(), going, extracted, converted });
                    // an open file needs no line, unless there is something to say of it
                    let over = *aside && job.prog.log.lock().is_ok_and(|l| l.failures == 0 && l.unscanned == 0 && l.left_out == 0);
                    self.q.finish(id);
                    if over {
                        self.q.dismiss(id);
                    }
                }
                None => {
                    if job.rx.is_some() {
                        job.sample();
                    }
                }
            }
        }
        while let Some(slot) = self.q.start_next() {
            slot.job.start(ctx);
        }
        if self.q.busy() {
            // an indeterminate bar moves, so it is drawn more often
            let moving = self.current().is_some_and(|s| s.job.unknown_total());
            ctx.request_repaint_after(Duration::from_millis(if moving { 60 } else { 250 }));
        }
        out
    }

    /// The question of each that waits for an answer.
    pub fn ask(&mut self, ctx: &egui::Context, pal: &Palette) {
        let running: Vec<u64> = self.q.running().map(|s| s.id).collect();
        for id in running {
            if let Some(slot) = self.q.get_mut(id) {
                ask_dialog(ctx, pal, &mut slot.job);
            }
        }
    }

    /// The numbers shown: while one runs, its own (as "Copying 477 of 1515" says); when none runs, all the finished ones
    /// together. The failures and the files not fully scanned are always all of them.
    fn totals(&self) -> Totals {
        let queued = self.shown().filter(|s| s.phase == Phase::Queued).count();
        let mut t = Totals { queued, files_total: Some(0), ..Default::default() };
        let running = self.current().map(|s| s.id);
        for s in self.shown() {
            if s.phase == Phase::Queued {
                continue;
            }
            let p = &s.job.prog;
            let mut failures = 0;
            if let Ok(log) = p.log.lock() {
                failures = log.failures;
                t.unscanned += log.unscanned;
                t.left_out += log.left_out;
            }
            t.failures += failures;
            t.stopped |= s.job.stopped;
            if running.is_some_and(|id| id != s.id) {
                continue;
            }
            let (fd, ft, bd, bt) =
                (p.done_files.load(Relaxed), p.total_files.load(Relaxed), p.done_bytes.load(Relaxed), p.total_bytes.load(Relaxed));
            // the count runs beside the work: what was moved before it came there is not in it
            let (fd, ft, bt) = match s.phase {
                Phase::Finished if s.job.stopped || failures > 0 => (fd, ft.max(fd), bt.max(bd)),
                Phase::Finished => (ft.max(fd), ft.max(fd), bt.max(bd)),
                _ => (fd, ft, bt),
            };
            let folders = p.done_folders.load(Relaxed);
            t.files_done += fd + folders;
            t.files_total = t.files_total.filter(|_| folders == 0).map(|all| all + ft);
            t.bytes_total += bt;
            if s.phase == Phase::Running {
                t.bytes_done += bd;
                t.scanning = p.scanning.load(Relaxed);
                t.waits = p.waits();
                t.running = Some((s.job.verb(), s.job.speed, bt.saturating_sub(bd)));
                t.extracting = s.job.extract.is_some();
                t.checking = s.job.checking();
                if s.job.unknown_total() {
                    t.unknown = Some(s.job.started.map_or(0, |at| at.elapsed().as_secs()));
                }
            } else {
                t.bytes_done += bt;
            }
        }
        t
    }

    /// The panel's title: what runs, else how it all ended.
    fn title(&self, t: &Totals) -> String {
        if let Some(s) = self.current() {
            return s.job.what.clone();
        }
        if t.failures > 0 {
            "Some items failed".into()
        } else if t.stopped {
            "Stopped".into()
        } else if t.queued > 0 {
            "Waiting".into()
        } else {
            "All transfers finished".into()
        }
    }

    /// The bottom bar's right end: a slim bar, "Copying 477 of 1515 · 2.1 GB of 3.4 GB · about 3 min left", the files not fully
    /// scanned in amber, the failures in red, and a chevron; a click opens or closes the panel. Drawn right to left (the
    /// caller's layout).
    pub fn bar(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        if self.is_empty() {
            return;
        }
        let t = self.totals();
        let busy = self.busy();
        if !busy && small_button(ui, pal, Icon::Close, "Clear finished transfers").clicked() {
            self.q.dismiss_finished();
            return;
        }
        let chev = if self.expanded { Icon::ChevronDown } else { Icon::ChevronUp };
        let tip = if self.expanded { "Hide transfers" } else { "Show transfers" };
        let mut toggle = small_button(ui, pal, chev, tip).clicked();
        if t.failures > 0 {
            let r = ui.add(egui::Label::new(RichText::new(format!("{} failed", t.failures)).color(pal.red).strong()).sense(Sense::click()));
            toggle |= r.on_hover_text("Show which files failed and why").clicked();
        }
        if t.unscanned > 0 {
            let what = format!("{} file{} not fully scanned", t.unscanned, if t.unscanned == 1 { "" } else { "s" });
            let r = ui.add(egui::Label::new(RichText::new(what).color(pal.amber).strong()).sense(Sense::click()));
            toggle |= r.on_hover_text(NOT_FULLY_SCANNED).clicked();
        }
        if t.left_out > 0 {
            let what = RichText::new(format!("{} left out", t.left_out)).color(pal.amber).strong();
            let r = ui.add(egui::Label::new(what).sense(Sense::click()));
            toggle |= r.on_hover_text(LEFT_OUT).clicked();
        }
        let line = match t.running {
            Some(_) if t.waits.is_some() => t.waits.unwrap_or_default().to_string(),
            Some((verb, ..)) if t.bytes_total == 0 && t.scanning => {
                format!("{verb} · {}", if t.extracting { "reading the archive…" } else { "counting files…" })
            }
            Some((verb, ..)) if t.unknown.is_some() => {
                format!("{verb} · {} so far · {} elapsed", listing::human_size(t.bytes_done), duration(t.unknown.unwrap_or(0)))
            }
            Some((verb, ..)) => {
                let what = match t.files_total {
                    // one file out of an archive is known by its name
                    Some(1) if t.extracting => self.title(&t),
                    _ => format!("{verb} {}", t.files()),
                };
                let mut s = format!("{what} · {} of {}", listing::human_size(t.bytes_done), listing::human_size(t.bytes_total));
                if t.checking {
                    s += CHECKING;
                } else if let Some(left) = t.left() {
                    s += " · ";
                    s += &left;
                }
                s
            }
            None => format!("{} · {} completed", self.title(&t), t.files()),
        };
        let line = if t.queued > 0 { format!("{line} · {} waiting", t.queued) } else { line };
        let r = ui.add(egui::Label::new(RichText::new(line).color(pal.text)).sense(Sense::click()).truncate());
        toggle |= r.clicked();
        let (rect, r) = ui.allocate_exact_size(vec2(120.0, 14.0), Sense::click());
        let slim = Rect::from_center_size(rect.center(), vec2(120.0, 4.0));
        total_bar(ui, slim, &t, pal);
        toggle |= r.clicked();
        if toggle {
            self.expanded = !self.expanded;
        }
    }

    /// The expanded panel, anchored bottom right, `above` points over the window's bottom edge (the bottom bar's height). A
    /// folder to open when a failed file's "Open the original folder" was chosen.
    pub fn panel(&mut self, ctx: &egui::Context, pal: &Palette, above: f32) -> Option<PathBuf> {
        if !self.expanded || self.is_empty() {
            return None;
        }
        let t = self.totals();
        let title = self.title(&t);
        let busy = self.busy();
        let several = self.shown().count() > 1;
        let mut open: Option<PathBuf> = None;
        let mut collapse = false;
        let mut clear = false;
        let mut cancel: Option<u64> = None;
        let mut dismiss: Option<u64> = None;
        egui::Area::new(egui::Id::unique("minos-transfers"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -(above + 8.0)))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(pal.sidebar)
                    .stroke(egui::Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(10))
                    .shadow(ui.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(PANEL_W);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        // the head: title, how many done, the bar
                        egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 10, top: 12, bottom: 12 }).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.add(egui::Label::new(RichText::new(&title).strong().size(15.0).color(pal.text)).truncate());
                                    ui.add_space(3.0);
                                    let one = t.files_total.unwrap_or(t.files_done) == 1;
                                    let mut sub = format!("{} transfer{} completed", t.files(), if one { "" } else { "s" });
                                    if t.scanning {
                                        sub += " (still counting)";
                                    }
                                    if t.queued > 0 {
                                        sub += &format!(" · {} waiting", t.queued);
                                    }
                                    ui.label(RichText::new(sub).size(12.0).color(pal.dim));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                    if !busy && small_button(ui, pal, Icon::Close, "Clear finished transfers").clicked() {
                                        clear = true;
                                    }
                                    if small_button(ui, pal, Icon::ChevronDown, "Hide (progress stays in the bottom bar)").clicked() {
                                        collapse = true;
                                    }
                                    if let Some(s) = self.current() {
                                        if ui.small_button("Cancel").clicked() {
                                            cancel = Some(s.id);
                                        }
                                    }
                                });
                            });
                            if let Some(s) = self.current() {
                                ui.add_space(6.0);
                                let mut line = match t.unknown {
                                    _ if t.waits.is_some() => t.waits.unwrap_or_default().to_string(),
                                    Some(secs) => format!(
                                        "{} so far  ·  {} elapsed  ·  {}/s",
                                        listing::human_size(t.bytes_done),
                                        duration(secs),
                                        listing::human_size(s.job.speed as u64)
                                    ),
                                    None => format!(
                                        "{} of {}{}  ·  {}/s",
                                        listing::human_size(t.bytes_done),
                                        listing::human_size(t.bytes_total),
                                        if t.scanning { " so far" } else { "" },
                                        listing::human_size(s.job.speed as u64)
                                    ),
                                };
                                if s.job.fspeed > 0.0 && t.waits.is_none() {
                                    line += &format!("  ·  {:.1} files/s", s.job.fspeed);
                                }
                                if t.checking {
                                    line += CHECKING;
                                } else if let Some(left) = t.left().filter(|_| t.waits.is_none()) {
                                    line += "  ·  ";
                                    line += &left;
                                }
                                ui.label(RichText::new(line).size(12.0).color(pal.dim));
                            }
                            ui.add_space(10.0);
                            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 6.0), Sense::hover());
                            total_bar(ui, rect, &t, pal);
                        });
                        let (line, _) = ui.allocate_exact_size(vec2(PANEL_W, 1.0), Sense::hover());
                        ui.painter().rect_filled(line, 0.0, pal.border);
                        // the list: a line per job when there are several, and each job's files
                        let header = usize::from(several);
                        let total: usize = self.shown().map(|s| header + s.job.prog.log.lock().map(|l| l.lines()).unwrap_or(0)).sum();
                        if total == 0 {
                            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
                                ui.label(RichText::new("Counting files…").size(12.0).color(pal.dim));
                            });
                            return;
                        }
                        egui::ScrollArea::vertical().max_height(330.0).auto_shrink([false, true]).show_rows(
                            ui,
                            ROW_H,
                            total,
                            |ui, range| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                let mut at = 0usize;
                                for s in self.shown() {
                                    let Ok(log) = s.job.prog.log.lock() else { continue };
                                    let n = header + log.lines();
                                    if at + n <= range.start {
                                        at += n;
                                        continue;
                                    }
                                    if at >= range.end {
                                        break;
                                    }
                                    for i in range.start.max(at)..range.end.min(at + n) {
                                        let k = i - at;
                                        if several && k == 0 {
                                            match job_row(ui, pal, s, &log) {
                                                Some(RowAct::Cancel) => cancel = Some(s.id),
                                                Some(RowAct::Dismiss) => dismiss = Some(s.id),
                                                None => {}
                                            }
                                        } else {
                                            match log.line(k - header) {
                                                Some(Line::File(e)) => open = file_row(ui, pal, e).or(open.take()),
                                                Some(Line::Waiting(w)) => waiting_row(ui, pal, Some(w)),
                                                Some(Line::More) => waiting_row(ui, pal, None),
                                                None => drop(ui.allocate_exact_size(vec2(PANEL_W, ROW_H), Sense::hover())),
                                            }
                                        }
                                    }
                                    at += n;
                                }
                            },
                        );
                    });
            });
        if let Some(id) = cancel {
            self.cancel(id);
        }
        if let Some(id) = dismiss {
            self.q.dismiss(id);
        }
        if clear {
            self.q.dismiss_finished();
        }
        if collapse {
            self.expanded = false;
        }
        open
    }

    /// Made-up transfers for the screenshots (`minos FOLDER --demo-transfers[=collapsed|=failed]`, debug builds only): one
    /// copying, one waiting, one ended with failures (only that one with `failed`), the panel open unless `collapsed`.
    #[cfg(debug_assertions)]
    pub fn demo(&mut self, mode: &str) {
        self.expanded = mode != "collapsed";
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/home/example"));
        let pics = home.join("Pictures/Holiday 2025");
        let cloud = home.join("Proton Drive/Photos");
        let entry = |name: &str, size: u64, done: u64, state: FileState| FileEntry {
            name: name.into(),
            src: pics.join(name),
            dst: cloud.join("Holiday 2025").join(name),
            is_dir: false,
            size,
            done,
            state,
        };
        // ended: two failed
        let id = self.q.push(Job::new(vec![home.join("Documents/Recipes.md")], home.join("Backup"), false));
        {
            let job = &self.q.get(id).expect("just pushed").job;
            let p = &job.prog;
            p.total_files.store(14, Relaxed);
            p.done_files.store(12, Relaxed);
            p.total_bytes.store(48_000_000, Relaxed);
            p.done_bytes.store(41_000_000, Relaxed);
            let mut log = p.log.lock().expect("demo log");
            log.failures = 2;
            log.failed.push(entry("Budget 2026.ods", 52_000, 0, FileState::Failed("Permission denied".into())));
            log.failed.push(entry(".~lock.Budget 2026.ods#", 90, 0, FileState::Failed("File name too long".into())));
            log.recent.push_back(entry("Trip plan.md", 3_100, 3_100, FileState::Done));
        }
        self.q.start_next();
        self.q.finish(id);
        if mode == "failed" {
            return;
        }
        // running
        let id = self.q.push(Job::new(vec![pics.clone()], cloud.clone(), false));
        self.q.start_next();
        if let Some(s) = self.q.get_mut(id) {
            let job = &mut s.job;
            job.what = "Copying 1515 items to Photos".into();
            job.speed = 7_400_000.0;
            job.fspeed = 3.2;
            job.started = Some(Instant::now());
            let p = &job.prog;
            p.total_files.store(1515, Relaxed);
            p.done_files.store(477, Relaxed);
            p.total_bytes.store(3_400_000_000, Relaxed);
            p.done_bytes.store(2_100_000_000, Relaxed);
            let mut log = p.log.lock().expect("demo log");
            log.failures = 1;
            log.failed.push(entry("IMG_0412.HEIC", 2_900_000, 0, FileState::Failed("No space left on device".into())));
            for i in 0..20u64 {
                let name = format!("IMG_{:04}.jpg", 450 + i);
                let state = if i % 7 == 3 { FileState::Same } else { FileState::Done };
                log.recent.push_back(entry(&name, 4_200_000 + i * 31_000, 4_200_000 + i * 31_000, state));
            }
            log.recent.push_back(entry("VID_0471.mp4", 640_000_000, 410_000_000, FileState::Copying));
            let next = (472..472 + fileops::AHEAD).map(|i| Waiting { path: pics.join(format!("IMG_{i:04}.jpg")), is_dir: false });
            log.ahead = vec![Level { next: next.collect(), more: true }];
        }
        // waiting
        self.q.push(Job::new(vec![home.join("Music")], home.join("Backup"), false));
    }
}

enum RowAct {
    Cancel,
    Dismiss,
}

/// A job's own line (when several are listed): its mark, what it is, how it stands, Cancel or Clear.
fn job_row(ui: &mut egui::Ui, pal: &Palette, s: &Slot<Job>, log: &fileops::FileLog) -> Option<RowAct> {
    let (rect, _) = ui.allocate_exact_size(vec2(PANEL_W, ROW_H), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, pal.strip);
    let (icon, col, state) = match s.phase {
        Phase::Queued => (Icon::Waiting, pal.dim, "Waiting for its turn".to_string()),
        Phase::Running => (Icon::Waiting, pal.accent, s.job.prog.waits().unwrap_or("Running").to_string()),
        Phase::Finished if log.failures > 0 => (Icon::Failed, pal.red, format!("{} failed", log.failures)),
        Phase::Finished if s.job.stopped => (Icon::Skipped, pal.amber, "Stopped".to_string()),
        Phase::Finished => (Icon::Tick, pal.green, "Done".to_string()),
    };
    let ir = Rect::from_center_size(pos2(rect.left() + 26.0, rect.center().y), vec2(18.0, 18.0));
    if s.phase == Phase::Running {
        let pr = &s.job.prog;
        let (d, t) = (pr.done_bytes.load(Relaxed), pr.total_bytes.load(Relaxed));
        icons::paint_ring(&p, ir, if t > 0 { d as f32 / t as f32 } else { 0.0 }, col, pal.border);
    } else {
        icons::paint(&p, ir, icon, col);
    }
    let x = rect.left() + 46.0;
    text_line(&p, pos2(x, rect.top() + 7.0), rect.right() - 90.0 - x, &s.job.what, 13.0, pal.text);
    let failed = s.phase == Phase::Finished && log.failures > 0;
    text_line(&p, pos2(x, rect.top() + 25.0), rect.right() - 90.0 - x, &state, 11.0, if failed { pal.red } else { pal.dim });
    let br = Rect::from_min_size(pos2(rect.right() - 78.0, rect.center().y - 11.0), vec2(66.0, 22.0));
    let mut act = None;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br).layout(Layout::right_to_left(Align::Center)));
    match s.phase {
        Phase::Queued | Phase::Running => {
            if child.small_button("Cancel").clicked() {
                act = Some(RowAct::Cancel);
            }
        }
        Phase::Finished => {
            if small_button(&mut child, pal, Icon::Close, "Clear this transfer").clicked() {
                act = Some(RowAct::Dismiss);
            }
        }
    }
    act
}

/// The line of something not reached yet; None: that more comes than is listed.
fn waiting_row(ui: &mut egui::Ui, pal: &Palette, w: Option<&Waiting>) {
    let (rect, _) = ui.allocate_exact_size(vec2(PANEL_W, ROW_H), Sense::hover());
    let p = ui.painter_at(rect);
    let x = rect.left() + 46.0;
    let room = rect.right() - 14.0 - x;
    let Some(w) = w else {
        text_line(&p, pos2(x, rect.top() + 15.0), room, "More after these", 12.0, pal.dim);
        return;
    };
    icons::paint(&p, Rect::from_center_size(pos2(rect.left() + 26.0, rect.center().y), vec2(18.0, 18.0)), Icon::Waiting, pal.dim);
    text_line(&p, pos2(x, rect.top() + 6.0), room, &fileops::name_of(&w.path), 13.0, pal.text);
    let what = if w.is_dir { "Folder, waiting" } else { "Waiting" };
    text_line(&p, pos2(x, rect.top() + 25.0), room, what, 11.0, pal.dim);
}

/// A file's line: its mark, its name, and what became of it in small text (a failure's reason in red; the pointer on it shows
/// the whole of a long one, or where a file not fully scanned is). Right-click on a failure: copy the error, or open its
/// folder. The folder to open, when chosen.
fn file_row(ui: &mut egui::Ui, pal: &Palette, e: &FileEntry) -> Option<PathBuf> {
    let failed = matches!(e.state, FileState::Failed(_));
    let (rect, r) = ui.allocate_exact_size(vec2(PANEL_W, ROW_H), if failed { Sense::click() } else { Sense::hover() });
    let p = ui.painter_at(rect);
    if r.hovered() {
        p.rect_filled(rect, 0.0, pal.hover);
    }
    let ir = Rect::from_center_size(pos2(rect.left() + 26.0, rect.center().y), vec2(18.0, 18.0));
    let reason_col = match &e.state {
        FileState::Copying => {
            let f = if e.size > 0 { e.done as f32 / e.size as f32 } else { 0.0 };
            icons::paint_ring(&p, ir, f, pal.accent, pal.border);
            pal.dim
        }
        FileState::Writing => {
            icons::paint(&p, ir, Icon::Waiting, pal.accent);
            pal.dim
        }
        FileState::Done | FileState::Replaced | FileState::KeptBoth => {
            icons::paint(&p, ir, Icon::Tick, pal.green);
            pal.dim
        }
        FileState::Skipped | FileState::Same => {
            icons::paint(&p, ir, Icon::Skipped, pal.dim);
            pal.dim
        }
        FileState::Stopped | FileState::PartlyScanned | FileState::LeftOut(_) | FileState::Unwritten | FileState::Kept => {
            icons::paint(&p, ir, Icon::Skipped, pal.amber);
            pal.amber
        }
        FileState::Failed(_) => {
            icons::paint(&p, ir, Icon::Failed, pal.red);
            pal.red
        }
    };
    let x = rect.left() + 46.0;
    let w = rect.right() - 14.0 - x;
    text_line(&p, pos2(x, rect.top() + 6.0), w, &e.name, 13.0, pal.text);
    if e.state == FileState::Copying {
        let s = if e.size == 0 {
            format!("{} so far", listing::human_size(e.done))
        } else {
            format!("{} of {}", listing::human_size(e.done), listing::human_size(e.size))
        };
        text_line(&p, pos2(x, rect.top() + 25.0), w, &s, 11.0, reason_col);
    } else {
        text_line(&p, pos2(x, rect.top() + 25.0), w, e.state.reason(), 11.0, reason_col);
    }
    let mut open = None;
    if e.state == FileState::PartlyScanned {
        r.on_hover_text(e.dst.display().to_string());
    } else if let FileState::LeftOut(why) = &e.state {
        r.on_hover_text(format!("{}\n{why}", e.name));
    } else if failed {
        let r = r.on_hover_text(format!("{}\n{}", e.src.display(), e.state.reason()));
        r.context_menu(|ui| {
            if ui.button("Copy error").clicked() {
                ui.ctx().copy_text(format!("{}: {}", e.src.display(), e.state.reason()));
                ui.close();
            }
            if let Some(dir) = e.src.parent().filter(|d| places::folder(d)) {
                if ui.button("Open the original folder").clicked() {
                    open = Some(dir.to_path_buf());
                    ui.close();
                }
            }
            if let Some(dir) = e.dst.parent().filter(|d| Some(*d) != e.src.parent() && places::folder(d)) {
                if ui.button("Open the destination folder").clicked() {
                    open = Some(dir.to_path_buf());
                    ui.close();
                }
            }
        });
    }
    open
}

/// One line of text from `at`, cut with "…" to `width`.
fn text_line(p: &egui::Painter, at: egui::Pos2, width: f32, text: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::text::TextFormat { font_id: FontId::proportional(size), color, ..Default::default() },
    );
    job.wrap = egui::text::TextWrapping { max_width: width.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.galley(at, p.layout_job(job), color);
}

/// The bar's colour: the accent while it runs, red when something failed, green when all went well.
fn bar_colour(pal: &Palette, t: &Totals) -> Color32 {
    if t.running.is_some() {
        pal.accent
    } else if t.failures > 0 {
        pal.red
    } else if t.stopped {
        pal.amber
    } else {
        pal.green
    }
}

/// The bar for everything: filled to the share done, or, while an extraction's total is not known, a piece sliding along.
fn total_bar(ui: &egui::Ui, rect: Rect, t: &Totals, pal: &Palette) {
    if t.unknown.is_none() {
        return slim_bar(ui.painter(), rect, t.frac(), bar_colour(pal, t), pal);
    }
    let r = CornerRadius::same((rect.height() / 2.0) as u8);
    let p = ui.painter();
    p.rect_filled(rect, r, pal.border);
    let (piece, at) = (rect.width() * 0.3, (ui.input(|i| i.time) * 0.6).fract() as f32);
    let left = rect.left() + (rect.width() + piece) * at - piece;
    let seg = Rect::from_min_max(pos2(left.max(rect.left()), rect.top()), pos2((left + piece).min(rect.right()), rect.bottom()));
    p.rect_filled(seg, r, pal.accent);
}

pub fn slim_bar(p: &egui::Painter, rect: Rect, frac: f32, color: Color32, pal: &Palette) {
    let r = CornerRadius::same((rect.height() / 2.0) as u8);
    p.rect_filled(rect, r, pal.border);
    if frac > 0.0 {
        let mut fill = rect;
        fill.set_width((rect.width() * frac).max(rect.height()));
        p.rect_filled(fill, r, color);
    }
}

/// A small square button with one of Minos's icons.
fn small_button(ui: &mut egui::Ui, pal: &Palette, icon: Icon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), pal.hover);
    }
    icons::paint(ui.painter(), rect.shrink(5.0), icon, pal.text);
    resp.on_hover_text(tip)
}

/// The "already exists" question for the file the worker is waiting on. Keeping both loses nothing: it is the main answer.
fn ask_dialog(ctx: &egui::Context, pal: &Palette, job: &mut Job) {
    let Some(Question { there, details: [coming, already], .. }) = &job.ask else { return };
    let mut answer = None;
    let info = |said: &OnceLock<String>| said.get().cloned().unwrap_or_default();
    let name = there.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = there.parent().map(|p| p.display().to_string()).unwrap_or_default();
    let mut all = job.all;
    let shown = smallwin::window(egui::Id::unique("minos-exists"), "File already exists").show(ctx, |ui| {
        ui.label(RichText::new(&name).strong());
        ui.label(format!("is already in {folder}"));
        ui.add_space(6.0);
        ui.label(format!("Existing file:  {}", info(already)));
        ui.label(format!("New file:  {}", info(coming)));
        ui.add_space(6.0);
        ui.checkbox(&mut all, "Do this for all remaining files that already exist");
        let line = [
            smallwin::quiet("Stop", None),
            smallwin::quiet("Skip", Some(fileops::Decision::Skip)),
            smallwin::dangerous("Replace", Some(fileops::Decision::Replace)).hint("You won't be able to get the existing file back"),
            smallwin::main("Keep both", Some(fileops::Decision::KeepBoth)),
        ];
        answer = smallwin::answers(ui, pal, line);
    });
    job.all = all;
    if let Some(ans) = answer.or(shown.is_some_and(|s| s.escaped).then_some(None)) {
        if let Some(q) = job.ask.take() {
            let _ = q.reply.send(ans);
        }
        if job.all {
            job.sticky = ans;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::scratch::Scratch;
    use minos_core::flush;
    use yggdrasil_trash::turn::Turn;

    fn tmp(tag: &str) -> Scratch {
        Scratch::new(&format!("queue-{tag}"))
    }

    /// Polls until the queue is idle, collecting what ended.
    fn run_all(t: &mut Transfers, ctx: &egui::Context) -> Vec<Finished> {
        let mut out = vec![];
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            out.extend(t.poll(ctx));
            if !t.q.busy() {
                return out;
            }
            assert!(Instant::now() < deadline, "the transfers did not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A stick that writes nothing until the other end of the channel is dropped.
    struct SlowStick(std::sync::Mutex<Receiver<()>>);

    impl Drive for SlowStick {
        fn place(&self, dir: &Path) -> flush::Place {
            flush::Place { kind: flush::Kind::Removable, at: std::fs::File::open(dir).ok().map(Arc::new) }
        }
        fn rename(&self, _: &Turn, _: &Path, _: &Path, _: bool) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(18)) // another drive
        }
        fn flush(&self, _: flush::What, _: &std::fs::File) -> std::io::Result<()> {
            let _ = self.0.lock().unwrap().recv();
            Ok(())
        }
    }

    fn slow_stick() -> (Sender<()>, Arc<dyn Drive>) {
        let (tx, rx) = channel();
        (tx, Arc::new(SlowStick(std::sync::Mutex::new(rx))))
    }

    /// A move of `a.txt` in `d` onto a slow stick, up to where it waits for the drive.
    fn waiting_for_the_drive(d: &Path, ctx: &egui::Context) -> (Transfers, Sender<()>) {
        std::fs::create_dir_all(d.join("stick")).unwrap();
        std::fs::write(d.join("a.txt"), "a").unwrap();
        let (answer, drive) = slow_stick();
        let mut t = Transfers::default();
        t.q.push(Job { drive, ..Job::new(vec![d.join("a.txt")], d.join("stick"), true) });
        let deadline = Instant::now() + Duration::from_secs(20);
        while t.totals().waits.is_none() {
            assert!(t.poll(ctx).is_empty(), "called done before the drive had it");
            assert!(Instant::now() < deadline, "it never waited for the drive");
            std::thread::sleep(Duration::from_millis(5));
        }
        (t, answer)
    }

    /// Cancel on the one that runs.
    fn cancel(t: &mut Transfers) {
        let id = t.q.running().next().unwrap().id;
        t.cancel(id);
    }

    /// YGG-171: a transfer that waits its turn lists its items; of a single one its own line says enough.
    #[test]
    fn a_waiting_transfer_lists_its_items() {
        let d = tmp("waiting-items");
        let ctx = egui::Context::default();
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let (mut t, answer) = waiting_for_the_drive(&d, &ctx);
        for n in ["b.txt", "c.txt", "e.txt"] {
            std::fs::write(d.join(n), n).unwrap();
        }
        t.push(&ctx, vec![d.join("b.txt"), d.join("c.txt")], d.join("stick"), false);
        t.push(&ctx, vec![d.join("e.txt")], d.join("stick"), false);
        t.expanded = true;
        let panel = drawn(&ctx, None, false, |ui| {
            t.panel(ui.ctx(), &pal, 28.0);
        });
        let count = |what: &str| panel.iter().filter(|(s, _)| s == what).count();
        assert_eq!((count("b.txt"), count("c.txt"), count("e.txt"), count("Waiting")), (1, 1, 0, 2), "{panel:?}");
        drop(answer);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// YGG-533: "done" was said while the copy was only in memory. Now the bar, the panel and the list say what is true, the
    /// window goes on, and a second transfer waits its turn.
    #[test]
    fn a_transfer_that_waits_for_the_drive_says_so_and_is_not_done() {
        let d = tmp("writing");
        let ctx = egui::Context::default();
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let (mut t, answer) = waiting_for_the_drive(&d, &ctx);
        std::fs::write(d.join("b.txt"), "b").unwrap();
        assert_eq!(t.push(&ctx, vec![d.join("b.txt")], d.join("stick"), false), 1);
        let start = Instant::now();
        for _ in 0..20 {
            assert!(t.poll(&ctx).is_empty());
        }
        assert!(start.elapsed() < Duration::from_secs(5), "the window's thread does not wait");
        assert_eq!((t.totals().queued, d.join("a.txt").exists(), d.join("stick/b.txt").exists()), (1, true, false));
        let count = |texts: &[(String, Rect)]| texts.iter().filter(|(s, _)| s.starts_with("Writing to the drive…")).count();
        let bar = drawn(&ctx, None, false, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| t.bar(ui, &pal));
        });
        assert!(bar.iter().any(|(s, _)| s == "Writing to the drive… · 1 waiting"), "{bar:?}");
        t.expanded = true;
        let panel = drawn(&ctx, None, false, |ui| {
            t.panel(ui.ctx(), &pal, 28.0);
        });
        // under the title, on the transfer's own line and on its file's
        assert_eq!(count(&panel), 3, "{panel:?}");
        assert!(!panel.iter().any(|(s, _)| s == "Done" || s.contains("transfers finished")), "{panel:?}");
        drop(answer);
        let ended = run_all(&mut t, &ctx);
        assert_eq!((ended.len(), ended[0].out.stats.copied, ended[0].out.stopped), (2, 1, false));
        assert!(!d.join("a.txt").exists() && d.join("stick/a.txt").exists() && d.join("stick/b.txt").exists());
        assert_eq!(t.title(&t.totals()), "All transfers finished");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Another job has the turn on the drive: the lines say so, and Cancel ends it.
    #[test]
    fn a_transfer_that_waits_for_its_turn_says_so() {
        let d = tmp("turn");
        // not on the drive of the other tests, which would wait too
        let to = Path::new("/dev/shm").join(d.file_name().unwrap());
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(d.join("a.txt"), "a").unwrap();
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette_with(true, None, false));
        let mut t = Transfers::default();
        let turn = Turn::at(&to).unwrap();
        t.push(&ctx, vec![d.join("a.txt")], to.clone(), false);
        let start = Instant::now();
        while t.totals().waits.is_none() {
            assert!(t.poll(&ctx).is_empty() && start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() >= Duration::from_secs(2), "{:?}", start.elapsed());
        t.expanded = true;
        let bar = drawn(&ctx, None, false, |ui| t.bar(ui, &pal));
        let panel = drawn(&ctx, None, false, |ui| {
            t.panel(ui.ctx(), &pal, 28.0);
        });
        for lines in [bar, panel] {
            assert!(lines.iter().any(|(s, _)| s == "Waiting for another task on this drive…"), "{lines:?}");
        }
        cancel(&mut t);
        assert!(run_all(&mut t, &ctx)[0].out.stopped);
        drop(turn);
        assert!(!to.join("a.txt").exists());
        let _ = std::fs::remove_dir_all(&to);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_or_quitting_does_not_wait_for_the_drive_and_loses_nothing() {
        let ctx = egui::Context::default();
        let d = tmp("writing-cancel");
        let (mut t, answer) = waiting_for_the_drive(&d, &ctx);
        t.push(&ctx, vec![d.join("a.txt")], d.join("next"), false);
        std::fs::create_dir(d.join("next")).unwrap();
        cancel(&mut t);
        let ended = run_all(&mut t, &ctx);
        assert_eq!((ended.len(), ended[0].out.stopped, ended[0].out.stats.kept), (2, true, 1));
        assert!(d.join("a.txt").exists() && d.join("stick/a.txt").exists());
        let line = t.q.iter().next().unwrap().job.prog.log.lock().unwrap().row(0).unwrap().state.clone();
        assert_eq!(line, FileState::Kept);
        assert!(d.join("next/a.txt").exists(), "the next one ran");
        drop(answer);
        let _ = std::fs::remove_dir_all(&d);
        // quitting gives the drive the time there is, and what runs beside it and is done in that time is done
        let d = tmp("writing-quit");
        let (mut t, answer) = waiting_for_the_drive(&d, &ctx);
        std::fs::write(d.join("b.txt"), "b").unwrap();
        let (quick, drive) = slow_stick();
        drop(quick);
        t.q.push_aside(Job { drive, ..Job::new(vec![d.join("b.txt")], d.join("stick"), true) });
        t.poll(&ctx);
        assert_eq!(t.q.running().count(), 2);
        let deadline = Instant::now() + Duration::from_secs(20);
        while d.join("b.txt").exists() {
            assert!(Instant::now() < deadline, "it waits behind the first");
            std::thread::sleep(Duration::from_millis(5));
        }
        let start = Instant::now();
        assert!(!t.stop_for_exit(Duration::from_millis(300)));
        assert!((Duration::from_millis(300)..Duration::from_secs(10)).contains(&start.elapsed()));
        assert!(d.join("a.txt").exists() && d.join("stick/b.txt").exists());
        assert_eq!(t.q.running().count(), 1);
        drop(answer);
        assert!(t.stop_for_exit(Duration::from_secs(20)), "and what is written in time is moved");
        assert!(!d.join("a.txt").exists() && d.join("stick/a.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The panel is there to be opened; on its own it stays a line and a slim bar in the bottom bar.
    #[test]
    fn the_transfers_start_collapsed() {
        assert!(!Transfers::default().expanded);
    }

    /// A copy that was stopped with the question open left the size and date behind, and the next question about that file showed them.
    #[test]
    fn the_question_shows_the_file_as_it_is_now() {
        let d = tmp("question");
        std::fs::create_dir_all(d.join("dest")).unwrap();
        std::fs::write(d.join("plan.txt"), "coming").unwrap();
        let (ctx, mut t) = (egui::Context::default(), Transfers::default());
        for size in [3, 5000] {
            std::fs::write(d.join("dest/plan.txt"), "x".repeat(size)).unwrap();
            t.push(&ctx, vec![d.join("plan.txt")], d.join("dest"), false);
            let (deadline, want) =
                (Instant::now() + Duration::from_secs(20), format!("Existing file:  {}, ", listing::human_size(size as u64)));
            let mut words = vec![];
            while !words.iter().any(|w: &String| w.starts_with(&want)) {
                assert!(Instant::now() < deadline, "{words:?} does not have {want:?}");
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    t.poll(ui.ctx());
                    t.ask(ui.ctx(), &yggdrasil_ui::theme::palette_with(true, None, false));
                });
                out.textures_delta.clear();
                words = out
                    .shapes
                    .iter()
                    .filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().into()) } else { None })
                    .collect();
            }
            cancel(&mut t);
            run_all(&mut t, &ctx);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Replace loses a file: each answer gives the one its words say, and Enter alone gives none.
    #[test]
    fn each_answer_of_the_question_is_what_it_says() {
        use fileops::Decision::*;
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let answers = [("Stop", None), ("Skip", Some(Skip)), ("Replace", Some(Replace)), ("Keep both", Some(KeepBoth))];
        // (in the narrow one they stand below each other)
        for (size, (words, want)) in [vec2(900.0, 600.0), vec2(320.0, 500.0)].into_iter().flat_map(|s| answers.map(|a| (s, a))) {
            let ctx = egui::Context::default();
            let (reply, given) = channel();
            let mut job = Job::new(vec![], PathBuf::new(), false);
            job.ask = Some(Question { there: "/nowhere/plan.txt".into(), details: Default::default(), reply });
            let mut draw = |events| {
                let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, size));
                let mut out =
                    ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| ask_dialog(ui.ctx(), &pal, &mut job));
                out.textures_delta.clear();
                let text = |s: &egui::epaint::ClippedShape| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == words => Some(t.visual_bounding_rect().center()),
                    _ => None,
                };
                out.shapes.iter().find_map(text)
            };
            draw(vec![]);
            let key = egui::Key::Enter;
            draw(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
            let pos = draw(vec![]).expect(words);
            assert!(given.try_recv().is_err(), "Enter answers");
            let click =
                |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            draw(vec![egui::Event::PointerMoved(pos)]);
            draw(vec![click(true)]);
            draw(vec![click(false)]);
            assert_eq!(given.try_recv(), Ok(want), "{words} {size:?}");
        }
    }

    /// YGG-433: only the note is chosen, and its pictures and its drawing go with it, counted and to be taken back like it.
    #[test]
    fn a_note_goes_with_its_pictures_and_its_drawing() {
        let d = tmp("note");
        std::fs::create_dir_all(d.join("dest")).unwrap();
        std::fs::create_dir_all(d.join("Trip.assets")).unwrap();
        for f in ["Trip.md", "Trip.assets/map.png", "Trip.mtzy", "Other.md"] {
            std::fs::write(d.join(f), f).unwrap();
        }
        let (ctx, mut t) = (egui::Context::default(), Transfers::default());
        t.push(&ctx, vec![d.join("Trip.md")], d.join("dest"), true);
        let ended = run_all(&mut t, &ctx);
        for f in ["Trip.md", "Trip.assets/map.png", "Trip.mtzy"] {
            assert!(!d.join(f).exists() && d.join("dest").join(f).exists(), "{f}");
        }
        assert!(d.join("Other.md").exists());
        let out = &ended[0].out;
        assert_eq!((out.placed.len(), out.done.len()), (3, 3));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A move within a drive may be done before its files are counted.
    #[test]
    fn a_move_that_ended_well_is_done_whatever_was_counted() {
        let d = tmp("quick");
        std::fs::create_dir_all(d.join("dest")).unwrap();
        std::fs::write(d.join("one.txt"), "1").unwrap();
        let (ctx, mut t) = (egui::Context::default(), Transfers::default());
        t.push(&ctx, vec![d.join("one.txt")], d.join("dest"), true);
        run_all(&mut t, &ctx);
        // (the count's thread may still be at it)
        std::thread::sleep(Duration::from_millis(50));
        let p = &t.q.iter().next().unwrap().job.prog;
        p.total_files.store(0, Relaxed);
        p.total_bytes.store(0, Relaxed);
        let said = |t: &Transfers| (t.totals().files_done, t.totals().files_total);
        assert_eq!(said(&t), (1, Some(1)));
        // ended with a failure it says how far it came
        let p = &t.q.iter().next().unwrap().job.prog;
        p.total_files.store(300, Relaxed);
        p.log.lock().unwrap().failures = 1;
        assert_eq!((said(&t), t.totals().files()), ((1, Some(300)), "1 of 300".into()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The files in a folder that goes in one step are not done one by one: with a failure beside it the line said "0 of 3 completed".
    #[test]
    fn a_folder_moved_in_one_step_counts_as_one() {
        let d = tmp("step");
        for dir in ["dest", "a", "b"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        for f in ["a/1.txt", "a/2.txt", "b/3.txt"] {
            std::fs::write(d.join(f), f).unwrap();
        }
        let (ctx, mut t) = (egui::Context::default(), Transfers::default());
        t.push(&ctx, vec![d.join("a"), d.join("b"), d.join("gone")], d.join("dest"), true);
        run_all(&mut t, &ctx);
        assert!(d.join("dest/b/3.txt").exists());
        let said = t.totals();
        assert_eq!((said.files_done, said.files_total, said.failures, said.files()), (2, None, 1, "2".into()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_second_transfer_waits_its_turn_instead_of_being_refused() {
        let d = tmp("queue");
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::create_dir_all(d.join("dest")).unwrap();
        std::fs::write(d.join("a/one.txt"), "1").unwrap();
        std::fs::write(d.join("two.txt"), "2").unwrap();
        let ctx = egui::Context::default();
        let mut t = Transfers::default();
        assert_eq!(t.push(&ctx, vec![d.join("a")], d.join("dest"), false), 0);
        assert_eq!(t.push(&ctx, vec![d.join("two.txt")], d.join("dest"), false), 1, "one ahead of it");
        // a third, cancelled while it waits: it never runs
        t.push(&ctx, vec![d.join("two.txt")], d.join("a"), false);
        t.poll(&ctx); // the first starts
        assert_eq!(t.totals().queued, 2);
        let third = t.q.iter().last().unwrap().id;
        assert!(t.q.cancel_queued(third).is_some());
        let ended = run_all(&mut t, &ctx);
        assert_eq!(ended.len(), 2);
        assert!(d.join("dest/a/one.txt").exists() && d.join("dest/two.txt").exists());
        assert!(!d.join("a/two.txt").exists(), "the cancelled one never ran");
        // both stay listed (finished) until cleared
        assert_eq!(t.q.iter().count(), 2);
        let tot = t.totals();
        assert_eq!((tot.files_done, tot.files_total, tot.failures), (2, Some(2), 0));
        assert_eq!(tot.frac(), 1.0);
        t.q.dismiss_finished();
        assert!(t.is_empty());
    }

    #[test]
    fn a_failure_is_counted_and_titles_the_panel() {
        let d = tmp("fail");
        std::fs::create_dir_all(d.join("dest")).unwrap();
        let ctx = egui::Context::default();
        let mut t = Transfers::default();
        t.push(&ctx, vec![d.join("gone.txt")], d.join("dest"), false);
        let ended = run_all(&mut t, &ctx);
        assert_eq!(ended[0].out.stats.errors.len(), 1);
        let tot = t.totals();
        assert_eq!(tot.failures, 1);
        assert_eq!(t.title(&tot), "Some items failed");
    }

    #[test]
    fn time_left_reads_like_the_copy_window() {
        assert_eq!(duration(12), "12 s");
        assert_eq!(duration(150), "3 min");
        assert_eq!(duration(3 * 3600 + 12 * 60), "3 h 12 min");
        let t = Totals { running: Some(("Copying", 1_000_000.0, 180_000_000)), ..Default::default() };
        assert_eq!(t.left().as_deref(), Some("about 4 min left"));
        let counting = Totals { scanning: true, ..t };
        assert_eq!(counting.left(), None, "no time left while still counting");
    }

    fn spec(d: &Path, name: &str) -> ExtractSpec {
        ExtractSpec { dest: d.join("out"), ..ExtractSpec::all(d.join(name), Put::Here) }
    }

    /// The numbers the bar and the panel show for a running extraction: the share when the total is known, an indeterminate
    /// bar with the elapsed time when it is not, nothing yet while the archive is read.
    #[test]
    fn an_extractions_progress_state() {
        let ctx = egui::Context::default();
        let mut t = Transfers::default();
        t.push_extract(&ctx, spec(Path::new("/x"), "big.zip"));
        t.q.start_next();
        let Slot { id, job, .. } = t.q.running().next().unwrap();
        let (id, p) = (*id, job.prog.clone());
        assert_eq!(job.what, "Extracting big.zip");
        // total known
        p.total_bytes.store(1000, Relaxed);
        p.done_bytes.store(250, Relaxed);
        let k = t.totals();
        assert_eq!((k.running.map(|r| r.0), k.extracting, k.unknown), (Some("Extracting"), true, None));
        assert!((k.frac() - 0.25).abs() < 1e-6);
        // the archive is still being read: not unknown yet
        p.total_bytes.store(0, Relaxed);
        p.scanning.store(true, Relaxed);
        assert!(t.totals().scanning && t.totals().unknown.is_none());
        // unknown: indeterminate, with the time
        p.scanning.store(false, Relaxed);
        t.q.get_mut(id).unwrap().job.started = Some(Instant::now() - Duration::from_secs(7));
        assert_eq!(t.totals().unknown, Some(7));
        // a copy never reports an unknown total
        let mut c = Transfers::default();
        c.push(&ctx, vec![PathBuf::from("/nonexistent-a")], PathBuf::from("/nonexistent-b"), false);
        c.q.start_next();
        assert_eq!(c.totals().unknown, None);
        assert_eq!(c.totals().running.map(|r| r.0), Some("Copying"));
    }

    /// YGG-378: a file to open does not wait for a long copy. Nothing of it shows while it takes less than half a second; then the
    /// title, the bar and Cancel are about it, and the copy goes on.
    #[test]
    fn a_file_to_open_runs_beside_a_copy_and_shows_only_when_it_takes_long() {
        let ctx = egui::Context::default();
        let mut t = Transfers::default();
        let file = |name: &str| ExtractSpec { inner: vec![format!("docs/{name}")], put: Put::Open, ..spec(Path::new("/x"), "a.zip") };
        t.push_extract(&ctx, file("readme.txt"));
        let open = t.q.start_next().unwrap().id;
        assert!(t.is_empty() && t.shown().next().is_none(), "nothing yet, not even an empty bar");
        assert_eq!(t.push(&ctx, vec!["/nonexistent/film.mkv".into()], "/nonexistent/to".into(), false), 0, "it waits for no opening");
        let copy = t.q.start_next().unwrap().id;
        // asked for again, and another one
        t.push_extract(&ctx, file("readme.txt"));
        t.push_extract(&ctx, file("other.txt"));
        assert!(t.q.start_next().is_none() && t.q.iter().count() == 3, "one at a time, and none twice");
        let texts = |t: &Transfers| (t.title(&t.totals()), t.totals().running.unwrap().0, t.totals().queued, t.shown().count());
        assert_eq!(texts(&t), ("Copying film.mkv to to".into(), "Copying", 0, 1));
        for s in t.q.iter().map(|s| s.id).collect::<Vec<_>>() {
            t.q.get_mut(s).unwrap().job.asked -= HUSH;
        }
        assert_eq!(texts(&t), ("Opening readme.txt from a.zip".into(), "Opening", 1, 3));
        // Cancel stops that one, and takes the waiting one off
        t.cancel(t.current().unwrap().id);
        let stopped = |id| t.q.get(id).unwrap().job.prog.cancel.load(Relaxed);
        assert_eq!((stopped(open), stopped(copy)), (true, false));
        let waiting = t.shown().find(|s| s.phase == Phase::Queued).unwrap().id;
        t.cancel(waiting);
        assert_eq!(texts(&t).3, 2);
    }

    /// The bar while Heimdall's virus scanner starts, which is most of the time a small file takes.
    #[test]
    fn the_bar_names_the_one_file_and_says_when_it_is_only_being_checked() {
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let ctx = egui::Context::default();
        let mut t = Transfers::default();
        t.push_extract(&ctx, ExtractSpec { inner: vec!["readme.txt".into()], ..spec(Path::new("/x"), "a.zip") });
        let id = t.q.start_next().unwrap().id;
        let (_worker, rx) = channel();
        let job = &mut t.q.get_mut(id).unwrap().job;
        job.rx = Some(rx);
        let p = job.prog.clone();
        p.checked.store(true, Relaxed);
        p.total_files.store(1, Relaxed);
        p.total_bytes.store(5000, Relaxed);
        let line = |t: &mut Transfers, done: u64| {
            p.done_bytes.store(done, Relaxed);
            let texts = drawn(&ctx, None, false, |ui| t.bar(ui, &pal));
            texts.into_iter().map(|(s, _)| s).find(|s| s.contains("readme.txt")).unwrap()
        };
        assert_eq!(line(&mut t, 2000), "Extracting readme.txt from a.zip · 2.0 KB of 4.9 KB");
        assert_eq!(line(&mut t, 5000), "Extracting readme.txt from a.zip · 4.9 KB of 4.9 KB · Heimdall is checking it…");
        // nothing of what 7-Zip unpacks is checked
        p.checked.store(false, Relaxed);
        assert_eq!(line(&mut t, 5000), "Extracting readme.txt from a.zip · 4.9 KB of 4.9 KB");
    }

    #[test]
    fn the_status_line_says_how_it_ended() {
        let refusal =
            || archive::Refusal { kind: "scan".into(), limit: None, value: 0, max: 0, allowable: false, why: "x".into(), listed: None };
        let out = |at: &str, kept: &[&str]| Ok(Out { at: at.into(), kept: kept.iter().map(PathBuf::from).collect() });
        let copy = "readme.txt is a read-only copy from a.zip. To keep changes, save them as a new file";
        let say = |put, inner: &[&str], result, refusal| {
            let inner = inner.iter().map(|i| i.to_string()).collect();
            Extracted {
                spec: ExtractSpec { inner, put, dest: "/c/open".into(), ..spec(Path::new("/x"), "a.zip") },
                result,
                refusal,
                unpacked: vec![],
            }
            .said()
        };
        let one = &["docs/readme.txt"][..];
        assert_eq!(say(Put::Here, &[], out("/x", &[]), None), "Extracted a.zip");
        assert_eq!(say(Put::NewFolder, &[], out("/x/a", &[]), None), "Extracted to /x/a");
        assert_eq!(say(Put::Paste, one, out("/y/readme.txt", &[]), None), "Copied readme.txt from a.zip");
        assert_eq!(say(Put::Paste, &["a", "b"], out("/y", &[]), None), "Copied 2 items from a.zip");
        assert_eq!(say(Put::Open, one, out("/c/open/1/1/readme.txt", &[]), None), copy);
        assert_eq!(
            say(Put::Open, one, out("/c/open/1/1/readme.txt", &["/c/open/kept-9-1"]), None),
            format!("{copy}. A copy you opened earlier was changed, so it was kept in /c/open/kept-9-1")
        );
        assert_eq!(
            say(Put::Open, one, out("/c/open/1/1/readme.txt", &["/c/open/kept-9-1", "/c/open/kept-9-2"]), None),
            format!("{copy}. 2 copies you opened earlier were changed, so they were kept in /c/open")
        );
        let stopped = || Err(archive::STOPPED.to_string());
        assert_eq!(say(Put::Open, one, stopped(), None), "Stopped opening readme.txt");
        assert_eq!(say(Put::Here, &[], stopped(), None), "Stopped extracting a.zip");
        assert_eq!(
            say(Put::Paste, one, Err(fileops::UNWRITTEN.into()), None),
            "Stopped. What was extracted from a.zip might not be written yet, so eject the drive before you unplug it"
        );
        assert_eq!(say(Put::Open, one, Err("Heimdall blocked it: x".into()), Some(refusal())), "Not extracted: a.zip");
        assert_eq!(
            say(Put::Open, one, Err("it's a link to another file".into()), None),
            "Couldn't open readme.txt: it's a link to another file"
        );
        assert_eq!(say(Put::Paste, one, Err("no".into()), None), "/x/a.zip: no");
    }

    #[test]
    fn an_extractions_line_ends_done_stopped_or_failed_with_its_reason() {
        for (result, refused, want) in [
            (Ok(Out { at: "/x/out".into(), kept: vec![] }), false, FileState::Done),
            (Err(archive::STOPPED.to_string()), false, FileState::Stopped),
            (
                Err("Heimdall's file guard couldn't extract it: x".to_string()),
                false,
                FileState::Failed("Heimdall's file guard couldn't extract it: x".into()),
            ),
            // all of it is there, and so is the note on what was not fully scanned
            (Err(fileops::UNWRITTEN.to_string()), false, FileState::Unwritten),
            // a refusal's reason is in the pop-up only
            (Err("Heimdall blocked it: too large when unpacked".to_string()), true, FileState::Failed("Not extracted".into())),
        ] {
            let mut j = Job::extraction(spec(Path::new("/x"), "a.zip"));
            j.prog.log.lock().unwrap().recent.push_back(FileEntry {
                name: "a.zip".into(),
                src: "/x/a.zip".into(),
                dst: "/x/out".into(),
                is_dir: false,
                size: 10,
                done: 4,
                state: FileState::Copying,
            });
            let there = result.is_ok() || want == FileState::Unwritten;
            *j.prog.unscanned.lock().unwrap() = if there { vec!["/x/out/film.mkv".into()] } else { vec![] };
            j.finish_extract(&result, refused);
            let log = j.prog.log.lock().unwrap();
            let e = log.row(0).unwrap();
            assert_eq!(e.state, want);
            assert_eq!(log.failures, u64::from(matches!(want, FileState::Failed(_))));
            assert_eq!((e.done == e.size, log.unscanned), (there, u64::from(there)), "{want:?}");
        }
    }

    /// Draws with `draw` in a window of 1200 by 800, the pointer at `at` when given (and a click there when `click`): the texts
    /// drawn, and where.
    fn drawn(ctx: &egui::Context, at: Option<egui::Pos2>, click: bool, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<(String, Rect)> {
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut texts = vec![];
        // a click is felt a frame after it, and what it opens is laid out in the one after that
        for frame in 0..4 {
            let events = match (at, frame) {
                (Some(at), 0) => vec![egui::Event::PointerMoved(at)],
                (Some(at), 1) if click => vec![button(at, true), button(at, false)],
                _ => vec![],
            };
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 800.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, &mut draw);
            out.textures_delta.clear();
            texts = out
                .shapes
                .into_iter()
                .filter_map(|c| match c.shape {
                    egui::Shape::Text(t) => Some((t.galley.job.text.clone(), t.visual_bounding_rect())),
                    _ => None,
                })
                .collect();
        }
        texts
    }

    /// YGG-515: files the virus scanner did not check in full are said once, in the bottom bar, with how many; a click there
    /// shows which. It is no failure, and without such files nothing is said.
    #[test]
    fn files_not_fully_scanned_are_said_once_and_a_click_shows_which() {
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let ended = |unscanned: Vec<PathBuf>| {
            let mut t = Transfers::default();
            let id = t.q.push(Job::extraction(spec(Path::new("/x"), "holiday.zip")));
            t.q.start_next();
            let job = &mut t.q.get_mut(id).unwrap().job;
            job.prog.log.lock().unwrap().recent.push_back(FileEntry {
                name: "holiday.zip".into(),
                src: "/x/holiday.zip".into(),
                dst: "/x/out".into(),
                is_dir: false,
                size: 10,
                done: 4,
                state: FileState::Copying,
            });
            *job.prog.unscanned.lock().unwrap() = unscanned;
            job.finish_extract(&Ok(Out { at: "/x/out".into(), kept: vec![] }), false);
            t.q.finish(id);
            t
        };
        let ctx = egui::Context::default();
        let bar = |t: &mut Transfers, click: Option<egui::Pos2>| {
            drawn(&ctx, click, true, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| t.bar(ui, &pal));
            })
        };
        let mut t = ended(vec!["/x/out/holiday/film.mkv".into(), "/x/out/holiday/show.mkv".into()]);
        let texts = bar(&mut t, None);
        let said: Vec<_> = texts.iter().filter(|(s, _)| s.contains("scanned")).collect();
        assert_eq!(said.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["2 files not fully scanned"], "{texts:?}");
        assert!(texts.iter().any(|(s, _)| s.starts_with("All transfers finished")), "it is no failure: {texts:?}");
        assert!(!texts.iter().any(|(s, _)| s.contains("failed")));
        // a click on it opens the panel: the archive's own line, then each of the files in the archive's order
        assert!(!t.expanded);
        bar(&mut t, Some(said[0].1.center()));
        assert!(t.expanded);
        let texts = drawn(&ctx, None, false, |ui| {
            t.panel(ui.ctx(), &pal, 28.0);
        });
        let list: Vec<_> = texts.iter().map(|(s, _)| s.as_str()).skip_while(|s| *s != "holiday.zip").collect();
        let partly = "Extracted, but not fully scanned for viruses";
        assert_eq!(list, ["holiday.zip", "Done", "film.mkv", partly, "show.mkv", partly]);
        assert_eq!(bar(&mut ended(vec!["/x/a".into()]), None).iter().filter(|(s, _)| s == "1 file not fully scanned").count(), 1);
        assert!(!bar(&mut ended(vec![]), None).iter().any(|(s, _)| s.contains("scanned")));
        // more than the list keeps: all are counted, the archive's line and the first of them are listed
        let many = ended((0..fileops::LOG_CAP + 5).map(|i| format!("/x/{i}").into()).collect());
        assert_eq!(many.totals().unscanned as usize, fileops::LOG_CAP + 5);
        let log = many.q.iter().next().unwrap().job.prog.log.lock().unwrap();
        assert_eq!(
            (log.len(), log.row(0).unwrap().name.as_str(), log.row(1).unwrap().name.as_str()),
            (fileops::LOG_CAP, "holiday.zip", "0")
        );
    }

    /// A failure's line is cut to the panel's width; the pointer on it shows the whole reason, with what to do.
    #[test]
    fn the_pointer_on_a_failure_shows_the_whole_reason() {
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let why =
            "Heimdall's file guard couldn't extract it: the disk is full. Free up some space on that disk, or extract it to one with more room";
        let e = FileEntry {
            name: "a.zip".into(),
            src: "/x/a.zip".into(),
            dst: "/x/out".into(),
            is_dir: false,
            size: 0,
            done: 0,
            state: FileState::Failed(why.into()),
        };
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|s| {
            s.interaction.tooltip_delay = 0.0;
            s.interaction.show_tooltips_only_when_still = false;
        });
        let line = drawn(&ctx, None, false, |ui| {
            file_row(ui, &pal, &e);
        });
        let (_, at) = line.iter().find(|(s, _)| s == why).expect("its line");
        assert!(at.width() <= PANEL_W, "cut: {at:?}");
        let hovered = drawn(&ctx, Some(at.center()), false, |ui| {
            file_row(ui, &pal, &e);
        });
        assert!(hovered.iter().any(|(s, _)| *s == format!("/x/a.zip\n{why}")), "{hovered:?}");
    }

    /// Held by a test for as long as it names a file guard of its own: all of them run in one process.
    pub(crate) static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Makes `body` the script at `p`, in place of Heimdall's file guard (MINOS_FILEGUARD).
    pub(crate) fn stand_in(p: &Path, body: &str) {
        script(p, body);
        std::env::set_var("MINOS_FILEGUARD", p);
    }

    /// Makes `body` the script at `p`.
    pub(crate) fn script(p: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(p, body).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        // another test's program started meanwhile can hold the file open for writing for a moment ("Text file busy")
        for _ in 0..200 {
            match std::process::Command::new(p).arg("settle").output() {
                Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }
    }

    /// Through the whole queue with a stand-in for Heimdall's file guard (MINOS_FILEGUARD): it finishes with the bytes counted
    /// up to the end, its line done and the folder in place; a second one is stopped by Cancel and leaves nothing of itself,
    /// the user's own file untouched.
    #[test]
    fn extracting_runs_in_the_queue_and_cancel_removes_only_the_fresh_folder() {
        let d = tmp("extract");
        let _one = GUARD.lock();
        let guard = d.join("guard");
        stand_in(
            &guard,
            "#!/bin/sh\nmkdir \"$5\" || exit 1\ni=1\nwhile [ $i -le ${GUARD_FILES:-3} ]; do head -c 1000 /dev/zero > \"$5/f$i.bin\"; i=$((i+1)); sleep ${GUARD_PAUSE:-0}; done\necho '{\"refused\":null}'\n",
        );
        std::fs::write(d.join("x.zip"), b"not listed").unwrap();
        let ctx = egui::Context::default();
        let mut t = Transfers::default();
        // done
        t.push_extract(&ctx, spec(&d, "x.zip"));
        let out = run_all(&mut t, &ctx);
        assert_eq!(out.len(), 1);
        let x = out[0].extracted.as_ref().expect("an extraction");
        assert!(x.result.is_ok(), "{:?}", x.result);
        assert!(!out[0].out.stopped);
        assert_eq!(std::fs::metadata(d.join("out/f3.bin")).unwrap().len(), 1000);
        assert_eq!(t.q.iter().next().unwrap().job.prog.log.lock().unwrap().row(0).unwrap().state, FileState::Done);
        t.q.dismiss_finished();
        // onto a stick, extracted or pasted: unpacked, and not done before it is written; Cancel ends the wait
        for put in [Put::Here, Put::Paste] {
            let (answer, drive) = slow_stick();
            let dest = d.join(format!("stick/{put:?}"));
            t.q.push(Job { drive, ..Job::extraction(ExtractSpec { put, dest: dest.clone(), ..spec(&d, "x.zip") }) });
            let deadline = Instant::now() + Duration::from_secs(20);
            while t.totals().waits.is_none() {
                assert!(t.poll(&ctx).is_empty() && Instant::now() < deadline, "{put:?} did not wait for the drive");
                std::thread::sleep(Duration::from_millis(5));
            }
            cancel(&mut t);
            let out = run_all(&mut t, &ctx);
            assert!(out[0].out.stopped && dest.join("f3.bin").exists());
            assert!(out[0].extracted.as_ref().unwrap().said().ends_with(fileops::EJECT_FIRST));
            assert_eq!(t.q.iter().next().unwrap().job.prog.log.lock().unwrap().row(0).unwrap().state, FileState::Unwritten);
            drop(answer);
            t.q.dismiss_finished();
        }
        // stopped: slow, into a folder it makes; the user's file next to it stays
        std::env::set_var("GUARD_FILES", "200");
        std::env::set_var("GUARD_PAUSE", "0.2");
        std::fs::write(d.join("mine.txt"), "mine").unwrap();
        let mut s = spec(&d, "x.zip");
        s.dest = d.join("fresh");
        t.push_extract(&ctx, s);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(t.poll(&ctx).is_empty());
            if t.q.running().any(|s| s.job.prog.done_bytes.load(Relaxed) > 0) {
                break;
            }
            assert!(Instant::now() < deadline, "it never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        cancel(&mut t);
        let out = run_all(&mut t, &ctx);
        assert!(out[0].out.stopped);
        assert_eq!(out[0].extracted.as_ref().unwrap().result, Err(archive::STOPPED.to_string()));
        assert!(!d.join("fresh").exists(), "the folder it made is gone");
        assert_eq!(std::fs::read_to_string(d.join("mine.txt")).unwrap(), "mine");
        assert_eq!(t.q.iter().next().unwrap().job.prog.log.lock().unwrap().row(0).unwrap().state, FileState::Stopped);
        t.q.dismiss_finished();
        // quitting mid-extraction: it is stopped before Minos ends, and no hidden folder or tool is left behind
        let mut s = spec(&d, "x.zip");
        s.dest = d.join("quit");
        t.push_extract(&ctx, s);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !t.q.running().any(|s| s.job.prog.done_bytes.load(Relaxed) > 0) {
            assert!(t.poll(&ctx).is_empty());
            assert!(Instant::now() < deadline, "it never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(t.stop_for_exit(Duration::from_secs(10)), "it stopped in time");
        assert!(!d.join("quit").exists(), "the folder it made and its hidden folder are gone");
        assert!(Transfers::default().stop_for_exit(Duration::ZERO), "nothing running: nothing to wait for");
        t.q.dismiss_finished();
        // refused as a bomb: the refusal comes with the result, the pop-up's state offers Allow, and Allow runs the same
        // archive again with --allow-large (then it unpacks); Don't allow would leave nothing
        let bomb = d.join("bombguard");
        stand_in(
            &bomb,
            "#!/bin/sh\ncase \"$*\" in *--allow-large*) mkdir \"$6\" && echo big > \"$6/big.bin\"; echo '{\"refused\":null}';; *) echo '{\"files\":[],\"skipped\":[],\"refused\":\"it unpacks to more than 512 MiB in all\",\"kind\":\"bomb\",\"limit\":\"size\",\"value\":7730941133,\"max\":536870912,\"allowable\":true}'; exit 1;; esac\n",
        );
        t.q.dismiss_finished();
        let mut big = spec(&d, "x.zip");
        big.dest = d.join("bigout");
        t.push_extract(&ctx, big);
        let out = run_all(&mut t, &ctx);
        let x = out[0].extracted.as_ref().unwrap();
        assert!(x.result.is_err() && !out[0].out.stopped);
        let refusal = x.refusal.clone().expect("the guard's refusal");
        assert!(!d.join("bigout").exists(), "nothing left behind, not even the folder");
        let row = t.q.iter().last().unwrap().job.prog.log.lock().unwrap().row(0).unwrap().state.clone();
        assert_eq!(row, FileState::Failed("Not extracted".into()), "the list says only that; the pop-up says why");
        let mut asks = crate::refused::Refusals::default();
        asks.push(x.spec.clone(), refusal);
        let (name, why, allow) = asks.current().unwrap();
        assert_eq!((name.as_str(), allow), ("x.zip", true));
        assert_eq!(why, "This archive is over the 512 MB limit");
        let Some(crate::refused::Answer::Allow(again)) = asks.answer(true) else { panic!("Allow") };
        assert!(again.allow_large);
        t.q.dismiss_finished();
        t.push_extract(&ctx, again);
        let out = run_all(&mut t, &ctx);
        let x = out[0].extracted.as_ref().unwrap();
        assert!(x.result.is_ok() && x.refusal.is_none(), "{:?}", x.result);
        assert_eq!(std::fs::read_to_string(d.join("bigout/big.bin")).unwrap(), "big\n");
        // unpacked, but not fully scanned: no failure, and the count for the bottom bar
        stand_in(
            &bomb,
            "#!/bin/sh\nmkdir \"$5\" && echo f > \"$5/film.mkv\"; echo \"{\\\"files\\\":[{\\\"path\\\":\\\"$5/film.mkv\\\",\\\"clamav\\\":\\\"not-fully-scanned\\\"}],\\\"refused\\\":null,\\\"scan\\\":\\\"partial\\\",\\\"skipped\\\":[{\\\"name\\\":\\\"bin/sh\\\",\\\"reason\\\":\\\"a link\\\"}]}\"\n",
        );
        t.q.dismiss_finished();
        let mut film = spec(&d, "x.zip");
        film.dest = d.join("filmout");
        t.push_extract(&ctx, film);
        let out = run_all(&mut t, &ctx);
        assert!(out[0].extracted.as_ref().unwrap().result.is_ok());
        assert_eq!((t.totals().unscanned, t.totals().left_out, t.totals().failures), (1, 1, 0));
        let row = t.q.iter().last().unwrap().job.prog.log.lock().unwrap().row(1).unwrap().clone();
        assert_eq!((row.dst, row.state), (d.join("filmout/film.mkv"), FileState::PartlyScanned));
        // and what the guard never unpacks is named, with the reason (YGG-576)
        let row = t.q.iter().last().unwrap().job.prog.log.lock().unwrap().row(2).unwrap().clone();
        assert_eq!((row.name.as_str(), row.state.reason()), ("bin/sh", "Left out: a link"));
        std::env::remove_var("MINOS_FILEGUARD");
        let _ = std::fs::remove_dir_all(&d);
    }
}
