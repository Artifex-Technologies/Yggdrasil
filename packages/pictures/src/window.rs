//! The viewer's window: the picture, the two bars, the keys, and what they do.

use crate::draw::{icon_button, Icon, Tiles};
use crate::reader::{Picture, Reading};
use crate::text::{Finding, Reader, Text, Way};
use crate::view::{View, STEP};
use crate::{folder, picker};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Modifiers, Pos2, Rect, RichText, Sense, Vec2,
};
use minos_core::undo::Binned;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use yggdrasil_ui::theme::{self, Palette};
use yggdrasil_ui::{chrome, focus, winsize};

pub const NAME: &str = "Picture Viewer";
pub const APP_ID: &str = "yggdrasil-pictures";
const BAR: f32 = 44.0;
pub const SIZES: winsize::Sizes = winsize::Sizes { usual: [1100.0, 760.0], least: [420.0, 320.0] };
/// In the full screen the bars go when the pointer has been still for this long.
const IDLE: Duration = Duration::from_millis(2500);
/// A picture that is read faster than this shows no "Reading".
const PATIENT: Duration = Duration::from_millis(400);

/// The picture in the window.
struct Shown {
    path: PathBuf,
    pic: Picture,
    tiles: Tiles,
    view: View,
    /// Of a moving one: which picture of it, and since when. None: it stands still.
    plays: Option<Instant>,
    frame: usize,
}

impl Shown {
    fn new(path: PathBuf, pic: Picture, plays: bool) -> Shown {
        let plays = (plays && pic.made.frames.len() > 1).then(Instant::now);
        Shown { path, pic, tiles: Tiles::default(), view: View::default(), plays, frame: 0 }
    }

    fn size(&self) -> Vec2 {
        vec2(self.pic.made.w as f32, self.pic.made.h as f32)
    }

    fn moving(&self) -> bool {
        self.pic.made.frames.len() > 1
    }

    /// Goes on to the picture that is due, and says when the next one is.
    fn advance(&mut self, now: Instant) -> Option<Duration> {
        let since = self.plays.as_mut()?;
        let frames = &self.pic.made.frames;
        let stays = |i: usize| Duration::from_millis(frames[i].ms.into());
        // (a window that was not drawn for a while does not run through all it missed)
        if now.duration_since(*since) > Duration::from_secs(2) + stays(self.frame) {
            *since = now;
        }
        while now.duration_since(*since) >= stays(self.frame) {
            *since += stays(self.frame);
            self.frame = (self.frame + 1) % frames.len();
        }
        Some((*since + stays(self.frame)).saturating_duration_since(now))
    }
}

/// What a key, a button or the menu asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Do {
    Step(isize),
    First,
    Last,
    Larger,
    Smaller,
    Whole,
    Real,
    TurnLeft,
    TurnRight,
    FullScreen,
    Leave,
    Play,
    Details,
    Trash,
    Undo,
    Copy,
    CopyPicture,
    Open,
    Folder,
    Wallpaper,
    /// The words in the picture: finds them, or puts them away again.
    Text,
    AllText,
    Choose(Way),
}

/// How a copy to the clipboard went, once it is known, and what is said when it went well.
type Copying = (Receiver<Result<(), String>>, &'static str);

pub struct App {
    exe: PathBuf,
    shown: Option<Shown>,
    /// The one that is being read, to be shown; since when.
    reading: Option<(Reading, Instant)>,
    /// The one after it, read before it is asked for.
    ahead: Option<Reading>,
    next: Option<(PathBuf, Picture)>,
    /// Which way the last step went: that neighbor is read ahead.
    way: isize,
    beside: Vec<PathBuf>,
    listing: Option<Receiver<Vec<PathBuf>>>,
    picking: Option<Receiver<Option<PathBuf>>>,
    /// Why the picture at this path cannot be shown.
    failed: Option<(PathBuf, String)>,
    /// A line over the picture, and since when.
    says: Option<(String, Instant)>,
    /// What was moved to the trash, the newest last.
    trashed: Vec<Binned>,
    details: bool,
    /// What reads the words in a picture; looked up when the window opens. None: not installed.
    pub reader: Option<Reader>,
    asked: Option<Receiver<Option<Reader>>>,
    finding: Option<Finding>,
    /// The words are asked for, but the picture or the answer whether they can be read is not there yet.
    wanted: bool,
    text: Option<Text>,
    /// Something is being put on the clipboard: how it went, and what is said when it went well.
    copying: Option<Copying>,
    full: bool,
    moved: Instant,
    pointer: Option<Pos2>,
    /// The room for the picture, as last drawn, in pixels of the screen.
    room: Rect,
}

fn name_of(p: &Path) -> String {
    yggdrasil_ui::lookalike::visible(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

impl App {
    /// EXE: this program, which is started once more for each picture (reader.rs).
    pub fn new(exe: PathBuf, start: Option<PathBuf>, ctx: &egui::Context) -> App {
        let mut app = App {
            exe,
            shown: None,
            reading: None,
            ahead: None,
            next: None,
            way: 1,
            beside: vec![],
            listing: None,
            picking: None,
            failed: None,
            says: None,
            trashed: vec![],
            details: false,
            reader: None,
            asked: None,
            finding: None,
            wanted: false,
            text: None,
            copying: None,
            full: false,
            moved: Instant::now(),
            pointer: None,
            room: Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0)),
        };
        if let Some(p) = start {
            app.open(p, ctx);
        }
        app
    }

    /// Looks up whether the words in a picture can be read here.
    pub fn look_for_reader(&mut self, ctx: &egui::Context) {
        let ((tx, rx), ctx) = (channel(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Reader::here());
            ctx.request_repaint();
        });
        self.asked = Some(rx);
    }

    fn no_text(&mut self) {
        (self.finding, self.text, self.wanted) = (None, None, false);
    }

    /// The words are shown or being looked for.
    fn with_text(&self) -> bool {
        self.text.is_some() || self.finding.is_some() || self.wanted
    }

    fn start(&self, path: PathBuf, ctx: &egui::Context) -> Reading {
        let ctx = ctx.clone();
        Reading::start(self.exe.clone(), path, move || ctx.request_repaint())
    }

    /// A file from outside: also the other pictures of its folder are looked up.
    fn open(&mut self, path: PathBuf, ctx: &egui::Context) {
        let path = std::path::absolute(&path).unwrap_or(path);
        self.list(path.clone(), ctx);
        self.go(path, ctx);
    }

    fn list(&mut self, path: PathBuf, ctx: &egui::Context) {
        let ((tx, rx), ctx) = (channel(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(folder::beside(&path));
            ctx.request_repaint();
        });
        self.listing = Some(rx);
    }

    fn go(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.failed = None;
        self.says = None;
        self.no_text();
        if let Some((_, pic)) = self.next.take_if(|(p, _)| *p == path) {
            self.reading = None;
            self.show(path, Ok(pic), ctx);
            return;
        }
        self.next = None;
        let ahead = self.ahead.take_if(|r| r.path == path);
        self.ahead = None;
        let reading = ahead.unwrap_or_else(|| self.start(path, ctx));
        self.reading = Some((reading, Instant::now()));
    }

    fn show(&mut self, path: PathBuf, pic: Result<Picture, String>, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("{} - {NAME}", name_of(&path))));
        // (they were those of the picture before it)
        (self.finding, self.text) = (None, None);
        match pic {
            Ok(pic) => {
                if pic.made.cut {
                    self.say("Only the beginning of it is shown: it is longer than there is memory for");
                }
                self.shown = Some(Shown::new(path, pic, !theme::reduce_motion()));
            }
            Err(why) => {
                self.shown = None;
                self.failed = Some((path, why));
            }
        }
        self.look_ahead(ctx);
    }

    /// Reads the picture that is probably next, when this computer has the memory for two.
    fn look_ahead(&mut self, ctx: &egui::Context) {
        let Some(at) = self.at() else { return };
        let light = self.shown.as_ref().is_none_or(|s| s.pic.weight() < 512 << 20);
        let next = folder::step(&self.beside, &at, self.way).filter(|_| light && self.reading.is_none()).cloned();
        let have = |p: &PathBuf| self.next.as_ref().is_some_and(|(n, _)| n == p) || self.ahead.as_ref().is_some_and(|r| r.path == *p);
        if let Some(p) = next.filter(|p| !have(p)) {
            self.next = None;
            self.ahead = Some(self.start(p, ctx));
        }
    }

    /// The picture that the window is about, also while it is still being read.
    pub fn at(&self) -> Option<PathBuf> {
        let reading = self.reading.as_ref().map(|(r, _)| r.path.clone());
        reading.or_else(|| self.shown.as_ref().map(|s| s.path.clone())).or_else(|| self.failed.as_ref().map(|(p, _)| p.clone()))
    }

    fn say(&mut self, what: impl Into<String>) {
        self.says = Some((what.into(), Instant::now()));
    }

    /// What other threads have ready.
    fn arrivals(&mut self, ctx: &egui::Context) {
        if let Some(all) = self.listing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.beside = all;
            self.listing = None;
            self.look_ahead(ctx);
        }
        if let Some(chosen) = self.picking.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.picking = None;
            if let Some(p) = chosen {
                self.open(p, ctx);
            }
        }
        if let Some(reader) = self.asked.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.reader, self.asked) = (reader, None);
        }
        if let Some((done, went_well)) = self.copying.as_ref().and_then(|(rx, says)| Some((rx.try_recv().ok()?, *says))) {
            self.copying = None;
            self.say(done.map_or_else(|why| format!("Not copied: {why}"), |()| went_well.into()));
        }
        if let Some(text) = self.finding.as_ref().and_then(|f| f.done()) {
            self.finding = None;
            match text {
                Ok(text) if text.is_empty() => self.say("No text was found in this picture"),
                Ok(text) => self.text = Some(text),
                Err(why) => self.say(format!("The text cannot be read: {why}")),
            }
        }
        if let Some(pic) = self.reading.as_ref().and_then(|(r, _)| r.done()) {
            let (r, _) = self.reading.take().unwrap();
            self.show(r.path.clone(), pic, ctx);
        }
        if let Some(pic) = self.ahead.as_ref().and_then(|r| r.done()) {
            let r = self.ahead.take().unwrap();
            // (what cannot be read says so when it is its turn)
            self.next = pic.ok().map(|p| (r.path.clone(), p));
        }
        if self.wanted && self.reading.is_none() && self.asked.is_none() {
            self.wanted = false;
            self.find_text(ctx);
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()));
        if let Some(p) = dropped {
            self.open(p, ctx);
        }
    }

    fn keys(&mut self, ctx: &egui::Context) -> Vec<Do> {
        // a button that has the keyboard is pressed by Space and Enter
        let free = ctx.memory(|m| m.focused().is_none());
        let plain = [
            (Key::ArrowRight, Do::Step(1)),
            (Key::ArrowLeft, Do::Step(-1)),
            (Key::PageDown, Do::Step(1)),
            (Key::PageUp, Do::Step(-1)),
            (Key::Backspace, Do::Step(-1)),
            (Key::Home, Do::First),
            (Key::End, Do::Last),
            (Key::Plus, Do::Larger),
            (Key::Equals, Do::Larger),
            (Key::Minus, Do::Smaller),
            (Key::Num0, Do::Whole),
            (Key::Num1, Do::Real),
            (Key::R, Do::TurnRight),
            (Key::F, Do::FullScreen),
            (Key::F11, Do::FullScreen),
            (Key::Escape, Do::Leave),
            (Key::P, Do::Play),
            (Key::I, Do::Details),
            (Key::T, Do::Text),
            (Key::Delete, Do::Trash),
        ];
        let text = self.text.is_some();
        // (Escape closes the menu first)
        let menu = egui::Popup::is_any_open(ctx);
        ctx.input_mut(|i| {
            // what goes on and off does not flicker while its key is held
            let switch = |k: &Key| matches!(k, Key::T | Key::F | Key::F11 | Key::P | Key::I);
            i.events.retain(|e| !matches!(e, egui::Event::Key { key, pressed: true, repeat: true, .. } if switch(key)));
            let ctrl = [(Key::Z, Do::Undo), (Key::C, Do::Copy), (Key::O, Do::Open), (Key::Plus, Do::Larger), (Key::Minus, Do::Smaller)];
            let mut all: Vec<Do> = ctrl.into_iter().filter(|(k, _)| i.consume_key(Modifiers::COMMAND, *k)).map(|(_, d)| d).collect();
            // (the copy key arrives as an event of its own)
            if i.events.iter().any(|e| matches!(e, egui::Event::Copy)) {
                all.push(Do::Copy);
            }
            if text {
                if i.consume_key(Modifiers::COMMAND, Key::A) {
                    all.push(Do::AllText);
                }
                let ways = [
                    (Key::ArrowRight, Way::Word(1)),
                    (Key::ArrowLeft, Way::Word(-1)),
                    (Key::ArrowDown, Way::Line(1)),
                    (Key::ArrowUp, Way::Line(-1)),
                ];
                for (k, way) in ways {
                    all.extend((0..i.count_and_consume_key(Modifiers::SHIFT, k)).map(|_| Do::Choose(way)));
                }
            }
            if i.consume_key(Modifiers::SHIFT, Key::R) {
                all.push(Do::TurnLeft);
            }
            all.extend(
                plain
                    .into_iter()
                    .filter(|(k, _)| !(menu && *k == Key::Escape))
                    .filter(|(k, _)| i.consume_key(Modifiers::NONE, *k))
                    .map(|(_, d)| d),
            );
            if free && i.consume_key(Modifiers::NONE, Key::Space) {
                all.push(Do::Step(1));
            }
            all
        })
    }

    fn act(&mut self, what: Do, ctx: &egui::Context) {
        let (room, middle) = (self.room, self.room.center());
        match what {
            Do::Step(by) => {
                if let Some(p) = self.at().and_then(|at| folder::step(&self.beside, &at, by).cloned()) {
                    self.way = by.signum();
                    self.go(p, ctx);
                }
            }
            Do::First | Do::Last => {
                let end = if what == Do::First { self.beside.first() } else { self.beside.last() };
                if let Some(p) = end.filter(|p| Some(*p) != self.at().as_ref()).cloned() {
                    self.way = if what == Do::First { 1 } else { -1 };
                    self.go(p, ctx);
                }
            }
            Do::Leave if self.with_text() => self.no_text(),
            Do::Leave if self.full => self.full_screen(ctx),
            Do::Leave if self.details => self.details = false,
            Do::Leave => {}
            Do::FullScreen => self.full_screen(ctx),
            Do::Details => self.details = !self.details,
            Do::Trash => self.trash(ctx),
            Do::Undo => self.undo(ctx),
            Do::Copy => match self.text.as_ref().map(Text::text) {
                Some(text) => self.copy_text(text, ctx),
                None => self.copy(ctx),
            },
            Do::CopyPicture => self.copy(ctx),
            Do::Text if self.with_text() => self.no_text(),
            Do::Text => self.find_text(ctx),
            Do::AllText => self.text.iter_mut().for_each(Text::all),
            Do::Choose(way) => self.text.iter_mut().for_each(|t| t.go(way)),
            Do::Folder => self.folder(),
            Do::Wallpaper => self.wallpaper(),
            Do::Open => {
                if self.picking.is_none() {
                    let ((tx, rx), ctx) = (channel(), ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(picker::pick());
                        ctx.request_repaint();
                    });
                    self.picking = Some(rx);
                }
            }
            _ => {
                let Some(s) = &mut self.shown else { return };
                let size = s.size();
                match what {
                    Do::Larger => s.view.by(STEP, middle, size, room),
                    Do::Smaller => s.view.by(1.0 / STEP, middle, size, room),
                    Do::Whole => s.view.fit_again(),
                    Do::Real => s.view.to(1.0, middle, size, room),
                    Do::TurnLeft => s.view.turn(false),
                    Do::TurnRight => s.view.turn(true),
                    Do::Play if s.moving() => {
                        s.plays = if s.plays.is_some() { None } else { Some(Instant::now()) };
                        // (the words were those of the picture it stood at)
                        self.no_text();
                    }
                    _ => {}
                }
            }
        }
    }

    /// Looks for the words in the picture as it is shown. A moving one stops for it.
    fn find_text(&mut self, ctx: &egui::Context) {
        if self.reading.is_some() || self.asked.is_some() {
            self.wanted = true;
            return;
        }
        let Some(s) = &mut self.shown else { return };
        let Some(reader) = &self.reader else {
            return self.say("Text recognition is not installed. Agora has it.");
        };
        s.plays = None;
        let again = ctx.clone();
        self.finding = Some(Finding::start(reader, &s.pic, s.frame, &s.view, move || again.request_repaint()));
        self.says = None;
    }

    fn copy_text(&mut self, text: String, ctx: &egui::Context) {
        let Some(copy) = self.reader.as_ref().map(|r| r.copy.clone()) else { return };
        self.put("Text copied", move || copy(&text), ctx);
    }

    /// Something goes to the clipboard, and WENT_WELL is said when it is there.
    fn put(&mut self, went_well: &'static str, put: impl FnOnce() -> Result<(), String> + Send + 'static, ctx: &egui::Context) {
        let ((tx, rx), ctx) = (channel(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(put());
            ctx.request_repaint();
        });
        self.copying = Some((rx, went_well));
    }

    fn full_screen(&mut self, ctx: &egui::Context) {
        self.full = !self.full;
        self.moved = Instant::now();
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.full));
    }

    /// The file goes to the trash of its drive, and the next picture is shown.
    fn trash(&mut self, ctx: &egui::Context) {
        let Some(at) = self.at() else { return };
        let Some(home) = minos_core::fileops::trash_root() else { return };
        let gone = minos_core::trash::to_trash(std::slice::from_ref(&at), &home);
        let Some(there) = gone.items.into_iter().next() else {
            let why = gone.failed.first().cloned().unwrap_or_else(|| "its drive has no trash".into());
            self.say(format!("Not moved to the trash: {why}"));
            return;
        };
        self.trashed.push(there);
        let next = folder::step(&self.beside, &at, self.way).cloned();
        self.beside.retain(|p| *p != at);
        self.reading = None;
        self.shown = None;
        self.no_text();
        match next {
            Some(p) => self.go(p, ctx),
            None => ctx.send_viewport_cmd(egui::ViewportCommand::Title(NAME.into())),
        }
        self.say(format!("{} is in the trash. Ctrl+Z brings it back.", name_of(&at)));
    }

    fn undo(&mut self, ctx: &egui::Context) {
        let Some(there) = self.trashed.pop() else { return };
        let name = name_of(&there.place);
        match picker::put_back(&there) {
            Ok(back) => {
                self.open(back, ctx);
                self.say(format!("{name} is back"));
            }
            Err(why) => self.say(format!("{name} cannot be brought back: {why}")),
        }
    }

    fn copy(&mut self, ctx: &egui::Context) {
        let Some(s) = &self.shown else { return };
        let (path, format) = (s.path.clone(), s.pic.made.format.clone());
        self.put("Copied", move || picker::copy(&path, &format), ctx);
    }

    fn folder(&mut self) {
        let Some(at) = self.at() else { return };
        let dir = at.parent().unwrap_or(&at).to_path_buf();
        let open = std::process::Command::new("minos").arg(&dir).stdin(std::process::Stdio::null()).spawn();
        match open {
            // (it is waited for, or it would stay in the list of processes)
            Ok(mut c) => drop(std::thread::spawn(move || c.wait())),
            Err(e) => self.say(format!("The folder cannot be opened: {e}")),
        }
    }

    fn wallpaper(&mut self) {
        let Some(at) = self.shown.as_ref().map(|s| s.path.clone()) else { return };
        let set = at.to_str().ok_or("its name has letters that cannot be written down".to_string()).and_then(yggdrasil_conf::set_wallpaper);
        self.say(set.map_or_else(|why| format!("Not set as the wallpaper: {why}"), |()| "Set as the wallpaper".into()));
    }

    /// The pointer and the fingers on the picture.
    fn hands(&mut self, r: &egui::Response, ctx: &egui::Context) -> Option<Do> {
        let px = ctx.pixels_per_point();
        let room = self.room;
        let choosing = self.choose(r, ctx);
        let mut asks = (r.double_clicked() && self.text.is_none()).then_some(Do::FullScreen);
        let Some(s) = &mut self.shown else { return asks };
        let size = s.size();
        let at = ctx.input(|i| i.pointer.latest_pos()).filter(|p| r.rect.contains(*p)).map(|p| (p.to_vec2() * px).to_pos2());
        if r.hovered() || ctx.input(|i| i.any_touches()) {
            let (pinch, wheel, slide) =
                ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta(), i.multi_touch().map(|t| t.translation_delta)));
            let at = at.unwrap_or(room.center());
            if pinch != 1.0 {
                s.view.by(pinch, at, size, room);
            } else if wheel.y != 0.0 {
                s.view.by((wheel.y * 0.004).exp(), at, size, room);
            }
            if let Some(d) = slide {
                s.view.drag(d * px, size, room.size());
            }
        }
        if choosing {
            return asks;
        }
        let movable = s.view.moves(size, room.size());
        if movable {
            if r.dragged() {
                s.view.drag(r.drag_delta() * px, size, room.size());
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            } else if r.hovered() {
                ctx.set_cursor_icon(CursorIcon::Grab);
            }
        } else if r.drag_stopped() && ctx.input(|i| i.any_touches() || i.pointer.velocity().x.abs() > 300.0) {
            // a finger that pushes the whole picture aside goes on to the next one
            let way = ctx.input(|i| i.pointer.velocity().x);
            asks = asks.or((way.abs() > 300.0).then_some(Do::Step(if way < 0.0 { 1 } else { -1 })));
        }
        asks
    }

    /// Where the picture is in the window, in points.
    fn place(&self, px: f32) -> Option<Rect> {
        let s = self.shown.as_ref()?;
        let place = s.view.place(s.size(), self.room);
        let place = place.translate(place.min.round() - place.min);
        Some(Rect::from_min_max((place.min.to_vec2() / px).to_pos2(), (place.max.to_vec2() / px).to_pos2()))
    }

    /// The pointer or a finger chooses words. True: what it does is not for the picture.
    fn choose(&mut self, r: &egui::Response, ctx: &egui::Context) -> bool {
        let Some(place) = self.place(ctx.pixels_per_point()) else { return false };
        let (Some(t), Some(s)) = (&mut self.text, &self.shown) else { return false };
        let (now, began, shift) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.press_origin(), i.modifiers.shift));
        // (two fingers make the picture larger or move it; the first one alone looked like the pointer)
        if ctx.input(|i| i.multi_touch().is_some()) {
            t.take_back();
            return false;
        }
        if r.drag_started_by(egui::PointerButton::Primary) {
            if let Some(i) = began.and_then(|p| t.at(p, &s.view, place)) {
                t.hold(i, !shift);
            }
        }
        if t.held() {
            ctx.set_cursor_icon(CursorIcon::Text);
            if let Some(i) = now.and_then(|p| t.nearest(p, &s.view, place)).filter(|_| r.dragged()) {
                t.to(i, false);
            }
            if !r.dragged() {
                t.let_go();
            }
            return true;
        }
        let under = now.filter(|_| r.hovered()).and_then(|p| t.at(p, &s.view, place));
        if under.is_some() {
            ctx.set_cursor_icon(CursorIcon::Text);
        }
        // (Enter on the picture is a click without a place)
        if let Some(p) = r.interact_pointer_pos().filter(|_| r.clicked_by(egui::PointerButton::Primary)) {
            match t.at(p, &s.view, place) {
                Some(i) if r.double_clicked() => t.line(i),
                Some(i) => t.to(i, !shift),
                None => t.none(),
            }
        }
        // (over a word the hand that moves the picture is not shown)
        under.is_some() && !r.dragged() && !r.drag_stopped()
    }

    fn menu(&self, ui: &mut egui::Ui) -> Option<Do> {
        let mut asks = None;
        let s = self.shown.as_ref()?;
        let mut line = |ui: &mut egui::Ui, says: &str, key: &str, what: Do| {
            if ui.add(egui::Button::new(says).shortcut_text(key)).clicked() {
                asks = Some(what);
                ui.close();
            }
        };
        if let Some(t) = &self.text {
            line(ui, if t.count() > 0 { "Copy the chosen text" } else { "Copy all text" }, "Ctrl+C", Do::Copy);
            line(ui, "Choose all text", "Ctrl+A", Do::AllText);
            line(ui, "Hide the text", "T", Do::Text);
            ui.separator();
            line(ui, "Copy the picture", "", Do::CopyPicture);
        } else {
            line(ui, "Copy", "Ctrl+C", Do::Copy);
            if self.reader.is_some() {
                line(ui, "Find text", "T", Do::Text);
            }
        }
        line(ui, "Set as wallpaper", "", Do::Wallpaper);
        line(ui, "Open its folder", "", Do::Folder);
        ui.separator();
        line(ui, "Whole picture", "0", Do::Whole);
        line(ui, "Real size", "1", Do::Real);
        line(ui, "Turn right", "R", Do::TurnRight);
        line(ui, "Turn left", "Shift+R", Do::TurnLeft);
        if s.moving() {
            line(ui, if s.plays.is_some() { "Stop" } else { "Play" }, "P", Do::Play);
        }
        line(ui, if self.details { "Hide details" } else { "Details" }, "I", Do::Details);
        ui.separator();
        line(ui, "Move to trash", "Delete", Do::Trash);
        asks
    }

    fn top(&mut self, ui: &mut egui::Ui, pal: &Palette, asks: &mut Vec<Do>) {
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if !self.full {
                chrome::strip_start(ui, pal);
            }
            self.top_rest(ui, pal, asks);
        });
    }

    /// The top row but for window buttons at its left.
    fn top_rest(&mut self, ui: &mut egui::Ui, pal: &Palette, asks: &mut Vec<Do>) {
        let whole = ui.max_rect();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if self.full {
                ui.add_space(10.0);
                if icon_button(ui, pal, Icon::Window, "Leave full screen", "Leave full screen (Esc)", true).clicked() {
                    asks.push(Do::FullScreen);
                }
            } else {
                chrome::window_controls(ui, pal);
            }
            let left = ui.available_width();
            ui.allocate_ui_with_layout(vec2(left, whole.height()), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(8.0);
                if icon_button(ui, pal, Icon::Open, "Open", "Open a picture (Ctrl+O)", true).clicked() {
                    asks.push(Do::Open);
                }
                ui.add_space(6.0);
                if let Some(at) = self.at() {
                    let count = self.beside.iter().position(|p| *p == at).filter(|_| self.beside.len() > 1);
                    let count = count.map(|i| format!("{} of {}", i + 1, self.beside.len())).unwrap_or_default();
                    let wide = (ui.available_width() - 90.0).max(40.0);
                    ui.scope(|ui| {
                        ui.set_max_width(wide);
                        ui.add(egui::Label::new(RichText::new(name_of(&at)).strong().color(pal.text)).truncate().selectable(false));
                    });
                    ui.label(RichText::new(count).color(pal.dim).small());
                }
                if !self.full {
                    let rest = ui.available_width();
                    chrome::drag_area(ui, rest);
                }
            });
        });
    }

    fn bottom(&mut self, ui: &mut egui::Ui, pal: &Palette, asks: &mut Vec<Do>) {
        let others = self.beside.len() > 1;
        let there = self.shown.is_some();
        let narrow = ui.available_width() < 540.0;
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if narrow {
                ui.spacing_mut().item_spacing.x = 2.0;
            }
            ui.add_space(8.0);
            button(ui, pal, asks, (Icon::Before, "Previous picture", "Previous picture (Left)"), others, Do::Step(-1));
            button(ui, pal, asks, (Icon::After, "Next picture", "Next picture (Right)"), others, Do::Step(1));
            ui.add_space(10.0);
            // (in a narrow window the menu has it)
            if !narrow {
                button(ui, pal, asks, (Icon::TurnLeft, "Turn left", "Turn left (Shift+R)"), there, Do::TurnLeft);
            }
            button(ui, pal, asks, (Icon::TurnRight, "Turn right", "Turn right (R)"), there, Do::TurnRight);
            if let Some(s) = self.shown.as_ref().filter(|s| s.moving()) {
                let (icon, name) = if s.plays.is_some() { (Icon::Stop, "Stop") } else { (Icon::Play, "Play") };
                button(ui, pal, asks, (icon, name, &format!("{name} (P)")), true, Do::Play);
            }
            if self.reader.is_some() {
                let on = self.with_text();
                let name = if on { "Hide the text" } else { "Find text" };
                button(ui, pal, asks, (Icon::Text, name, &format!("{name} (T)")), there, Do::Text);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                button(ui, pal, asks, (Icon::Trash, "Move to trash", "Move to trash (Delete)"), self.at().is_some(), Do::Trash);
                button(ui, pal, asks, (Icon::Details, "Details", "Details (I)"), there, Do::Details);
                if !self.full {
                    button(ui, pal, asks, (Icon::Full, "Full screen", "Full screen (F)"), true, Do::FullScreen);
                }
                ui.add_space(10.0);
                button(ui, pal, asks, (Icon::Larger, "Larger", "Larger (+)"), there, Do::Larger);
                if let Some(s) = &self.shown {
                    let k = s.view.scale(s.size(), self.room.size());
                    let says = format!("{:.0}%", k * 100.0);
                    let (hint, what) = if s.view.whole() { ("Real size (1)", Do::Real) } else { ("Whole picture (0)", Do::Whole) };
                    let b = egui::Button::new(RichText::new(says).color(pal.text)).frame(false).min_size(vec2(52.0, 28.0));
                    if ui.add(b).on_hover_text(hint).clicked() {
                        asks.push(what);
                    }
                }
                button(ui, pal, asks, (Icon::Smaller, "Smaller", "Smaller (-)"), there, Do::Smaller);
            });
        });
    }

    fn about(&self, s: &Shown) -> Vec<(&'static str, String)> {
        let m = &s.pic.made;
        let mut v = vec![("Name", name_of(&s.path)), ("Size", format!("{} \u{d7} {}", m.w, m.h)), ("Kind", m.format.clone())];
        if s.moving() {
            let long: u32 = m.frames.iter().map(|f| f.ms).sum();
            v.push(("Moving", format!("{} pictures, {:.1} s", m.frames.len(), long as f32 / 1000.0)));
        }
        if let Ok(f) = std::fs::metadata(&s.path) {
            v.push(("File", minos_core::listing::human_size(f.len())));
            if let Ok(t) = f.modified() {
                v.push(("Changed", minos_core::fmt::local(t)));
            }
        }
        if let Some(d) = s.path.parent() {
            v.push(("Folder", d.to_string_lossy().into_owned()));
        }
        v
    }

    /// The picture and what is said over it. FREE: where no bar lies over it.
    fn middle(&mut self, ui: &mut egui::Ui, pal: &Palette, free: Rect, asks: &mut Vec<Do>) {
        let ctx = ui.ctx().clone();
        let (rect, px) = (ui.max_rect(), ctx.pixels_per_point());
        self.room = Rect::from_min_max((rect.min.to_vec2() * px).to_pos2(), (rect.max.to_vec2() * px).to_pos2());
        let r = ui.interact(rect, egui::Id::unique("picture"), Sense::click_and_drag());
        asks.extend(self.hands(&r, &ctx));
        r.context_menu(|ui| asks.extend(self.menu(ui)));
        let now = Instant::now();
        if let Some(s) = &mut self.shown {
            if let Some(due) = s.advance(now) {
                ctx.request_repaint_after(due);
            }
            let named = format!("{}, {} by {}", name_of(&s.path), s.pic.made.w, s.pic.made.h);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &named));
            s.tiles.paint(ui, &s.pic, s.frame, &s.view, self.room, pal);
            let (view, place) = (s.view, self.place(px));
            if let (Some(t), Some(place)) = (&self.text, place) {
                t.paint(&ui.painter().with_clip_rect(rect), &view, place, pal);
            }
        } else if self.reading.is_none() {
            self.nothing(ui, pal, asks);
        }
        if let Some((_, since)) = &self.reading {
            match PATIENT.checked_sub(since.elapsed()) {
                Some(rest) => ctx.request_repaint_after(rest),
                None => note(ui, pal, free, "Reading the picture"),
            }
        } else if let Some(f) = &self.finding {
            match PATIENT.checked_sub(f.since.elapsed()) {
                Some(rest) => ctx.request_repaint_after(rest),
                None => note(ui, pal, free, "Looking for text"),
            }
        } else if let Some((says, since)) = &self.says {
            match Duration::from_secs(4).checked_sub(since.elapsed()) {
                Some(rest) => {
                    note(ui, pal, free, says);
                    ctx.request_repaint_after(rest);
                }
                None => self.says = None,
            }
        }
        if let Some(t) = &self.text {
            card(ui, pal, free, t, asks);
        }
        if let Some(s) = self.shown.as_ref().filter(|_| self.details) {
            let lines = self.about(s);
            egui::Window::new("Details")
                .title_bar(false)
                .resizable(false)
                .anchor(Align2::RIGHT_TOP, vec2(-12.0, BAR + 12.0))
                .default_width(300.0)
                .frame(egui::Frame::window(&ctx.global_style()).inner_margin(14.0))
                .show(&ctx, |ui| {
                    egui::Grid::new("details").num_columns(2).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
                        for (what, says) in lines {
                            ui.label(RichText::new(what).color(pal.dim));
                            ui.scope(|ui| {
                                ui.set_max_width(260.0);
                                ui.add(egui::Label::new(RichText::new(says).color(pal.text)).wrap());
                            });
                            ui.end_row();
                        }
                    });
                });
        }
    }

    /// No picture: why, and the way to one.
    fn nothing(&mut self, ui: &mut egui::Ui, pal: &Palette, asks: &mut Vec<Do>) {
        let card = Rect::from_center_size(ui.max_rect().center(), vec2(ui.max_rect().width().min(460.0) - 24.0, 150.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(card).layout(Layout::top_down(Align::Center)), |ui| {
            let (head, text) = match &self.failed {
                Some((p, why)) => (format!("{} cannot be shown", name_of(p)), format!("Because {why}.")),
                None => ("No picture is open".into(), "Open one, or drop it on this window.".into()),
            };
            ui.label(RichText::new(head).size(18.0).strong().color(pal.text));
            ui.add_space(4.0);
            ui.label(RichText::new(text).color(pal.dim));
            ui.add_space(12.0);
            let open =
                egui::Button::new(RichText::new("Open a picture").color(pal.on_accent())).fill(pal.accent).min_size(vec2(150.0, 34.0));
            if ui.add(open).clicked() {
                asks.push(Do::Open);
            }
        });
    }

    /// Everything in the window.
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        theme::apply_accessibility(&ctx);
        let (dark, accent) = (theme::system_dark(), theme::system_accent());
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        if !self.full {
            chrome::resize_edges(&ctx);
        }
        self.arrivals(&ctx);
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        if pointer != self.pointer {
            (self.pointer, self.moved) = (pointer, Instant::now());
        }
        let mut asks = self.keys(&ctx);
        let screen = ctx.content_rect();
        let ground = if self.full { Color32::BLACK } else { pal.bg };
        let bars =
            |r: Rect| (Rect::from_min_size(r.min, vec2(r.width(), BAR)), Rect::from_min_max(pos2(r.left(), r.bottom() - BAR), r.max));
        let (above, below) = bars(screen);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(ground)).show(ui, |ui| {
            let near = pointer.is_some_and(|p| above.contains(p) || below.contains(p)) || ctx.memory(|m| m.focused().is_some());
            let bars_there = !self.full || self.moved.elapsed() < IDLE || near || self.text.is_some();
            let room = if self.full { screen } else { Rect::from_min_max(above.left_bottom(), below.right_top()) };
            let free = if self.full && bars_there { Rect::from_min_max(above.left_bottom(), below.right_top()) } else { room };
            ui.scope_builder(egui::UiBuilder::new().max_rect(room), |ui| self.middle(ui, &pal, free, &mut asks));
            if bars_there {
                let fill = if self.full { pal.strip.gamma_multiply(0.92) } else { pal.strip };
                for r in [above, below] {
                    ui.painter().rect_filled(r, 0.0, fill);
                }
                ui.scope_builder(egui::UiBuilder::new().max_rect(above), |ui| self.top(ui, &pal, &mut asks));
                ui.scope_builder(egui::UiBuilder::new().max_rect(below), |ui| self.bottom(ui, &pal, &mut asks));
                // (with the words the bars stay, and nothing is left to wait for)
                if let Some(rest) = IDLE.checked_sub(self.moved.elapsed()).filter(|rest| self.full && !near && !rest.is_zero()) {
                    ctx.request_repaint_after(rest);
                }
            } else {
                ctx.set_cursor_icon(CursorIcon::None);
            }
        });
        for a in asks {
            self.act(a, &ctx);
            ctx.request_repaint();
        }
        if !self.full {
            chrome::outline(&ctx, &pal);
        }
        focus::ring(&ctx, &pal);
        focus::watch(&ctx);
    }
}

/// One of the bars' buttons: its picture, its name and what the pointer is told; it asks for WHAT when it is ON.
fn button(ui: &mut egui::Ui, pal: &Palette, asks: &mut Vec<Do>, (icon, name, hint): (Icon, &str, &str), on: bool, what: Do) {
    if icon_button(ui, pal, icon, name, hint, on).clicked() {
        asks.push(what);
    }
}

/// What can be done with the words, over the upper edge of the picture.
fn card(ui: &mut egui::Ui, pal: &Palette, rect: Rect, t: &Text, asks: &mut Vec<Do>) {
    let (n, of) = (t.count(), t.len());
    let says = match (n, of) {
        (0, 1) => "1 word".to_string(),
        (0, _) => format!("{of} words"),
        _ => format!("{n} of {of} words"),
    };
    let size = vec2(330.0_f32.min(rect.width() - 24.0), 44.0);
    let r = Rect::from_min_size(pos2(rect.center().x - size.x / 2.0, rect.top() + 12.0), size);
    // (a click beside its buttons is not one on the picture under it)
    ui.interact(r, egui::Id::unique("words"), Sense::click_and_drag());
    // what a screen reader says by itself: that there are words, then each one that the choosing comes to
    let now = t.last().map_or_else(|| format!("Text found: {says}"), |word| format!("{word}, {says} chosen"));
    let heard = ui.interact(r.shrink(1.0), egui::Id::unique("words-heard"), Sense::hover());
    heard.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &now));
    ui.ctx().accesskit_node_builder(heard.id, |n| n.set_live(egui::accesskit::Live::Polite));
    ui.painter().rect(r, 10.0, pal.strip, egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    ui.scope_builder(egui::UiBuilder::new().max_rect(r.shrink2(vec2(14.0, 6.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.add(egui::Label::new(RichText::new(&says).color(pal.text)).selectable(false))
            // a screen reader hears the words themselves
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{says}: {}", t.text())));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(egui::Button::new("Done").min_size(vec2(56.0, 30.0))).clicked() {
                asks.push(Do::Text);
            }
            let copy = if n > 0 { "Copy" } else { "Copy all" };
            let b = egui::Button::new(RichText::new(copy).color(pal.on_accent())).fill(pal.accent).min_size(vec2(72.0, 30.0));
            if ui.add(b).on_hover_text("Ctrl+C").clicked() {
                asks.push(Do::Copy);
            }
        });
    });
}

/// A line at the lower edge of the picture.
fn note(ui: &egui::Ui, pal: &Palette, rect: Rect, says: &str) {
    let p = ui.painter();
    let text = p.layout(says.to_owned(), FontId::proportional(14.0), pal.text, rect.width() - 60.0);
    let r = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 34.0), text.size() + vec2(28.0, 14.0));
    p.rect(r, 10.0, pal.strip, egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    p.galley(r.min + vec2(14.0, 7.0), text, pal.text);
    // (a screen reader says it by itself when it comes)
    let heard = ui.interact(r, egui::Id::unique("note"), Sense::hover());
    heard.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, says));
    ui.ctx().accesskit_node_builder(heard.id, |n| n.set_live(egui::accesskit::Live::Polite));
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        SIZES.keep(ui.ctx());
        self.frame(ui);
    }
}
