//! Video Player (yggdrasil-player): Yggdrasil's video and music player. VLC (libVLC 3) plays the file; the window around the picture is Yggdrasil's own (the same
//! look as Minos and Settings). A sound file has no picture: its title, artist and album stand in the window instead.
//!
//!   yggdrasil-player [FILE]
//!   yggdrasil-player [--title TEXT] [--audio URL] [--start SECONDS] [--mute] [--user-agent UA] [--referrer URL] URL     a stream (https://, or a ytdlp: source yt-dlp fetches), as Apollo plays videos: the
//!                                                                          picture's address, the sound's when it comes apart
//!
//! Keys: Space or K play/pause, Left/Right (J/L) ten seconds back/on, Up/Down volume, M mute, F or a double-click full screen,
//! Esc leaves full screen, O opens a file. A file can also be dropped on the window.

use yggdrasil_player::vlc;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions,
};
use yggdrasil_ui::marquee;
use yggdrasil_ui::theme::{self, Palette};
use yggdrasil_ui::{chrome, focus};

/// The name people see, the launcher's own.
const NAME: &str = "Video Player";
/// The bars fade out after this long without the mouse moving (while a video plays).
const IDLE: Duration = Duration::from_millis(2500);
const TOP_H: f32 = 40.0;
/// Room the top bar keeps between the title and the window buttons, to drag the window by.
const TITLE_DRAG_ROOM: f32 = 24.0;
const BOTTOM_H: f32 = 74.0;
const STEP_MS: i64 = 10_000;
const VIDEO_TYPES: [&str; 14] = ["mkv", "mp4", "m4v", "avi", "mov", "webm", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "ogv", "3gp"];
const SOUND_TYPES: [&str; 13] = ["mp3", "flac", "ogg", "oga", "opus", "wav", "m4a", "m4b", "aac", "wma", "aif", "aiff", "mka"];

struct Playing {
    /// The window's title: the file's name, or the title Apollo passed for a stream.
    title: String,
    vlc: vlc::Player,
    tex: Option<TextureHandle>,
    /// What it is when it is sound without a picture.
    song: Option<vlc::Song>,
    /// The shape the picture is shown in, width and height (the film's own).
    shape: egui::Vec2,
    /// logind's hold while it plays. VLC's own thread lets go at the end: a window behind the lock screen is not drawn, and does
    /// not notice it.
    held: Arc<Mutex<Option<Hold>>>,
}

impl Playing {
    fn new(title: String, mut vlc: vlc::Player) -> Playing {
        let held: Arc<Mutex<Option<Hold>>> = Default::default();
        let at_its_end = held.clone();
        vlc.when_over(Box::new(move || drop(at_its_end.lock().unwrap().take())));
        Playing { title, vlc, tex: None, song: None, shape: egui::Vec2::ZERO, held }
    }

    fn play(&self) {
        // before it plays: a file that ends at once must not leave it behind
        self.hold();
        self.vlc.play();
    }

    /// A film's hold as long as it is not known to be music.
    fn hold(&self) {
        *self.held.lock().unwrap() = hold(self.song.is_some());
    }

    fn let_go(&self) {
        *self.held.lock().unwrap() = None;
    }

    /// The hold changed to the other kind when it is known by now which one plays.
    fn hold_as_it_is(&self) {
        let mut held = self.held.lock().unwrap();
        if held.as_ref().is_some_and(|h| h.music != self.song.is_some()) {
            *held = hold(self.song.is_some());
        }
    }
}

/// Something the window does after drawing a frame (the frame's widgets only note what was clicked).
type Deferred = Box<dyn FnOnce(&mut App, &egui::Context)>;

struct App {
    now: Option<Playing>,
    error: Option<String>,
    picking: Option<Receiver<Option<PathBuf>>>,
    last_motion: Instant,
    last_pointer: Option<egui::Pos2>,
    fullscreen: bool,
    volume: i32,
    muted: bool,
    /// Where the seek bar is being dragged to (the jump happens on letting go).
    scrub: Option<f32>,
}

/// 1:02:03, or 2:03 under an hour.
fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn has_type(p: &Path, types: &[&str]) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| types.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_playable(p: &Path) -> bool {
    has_type(p, &VIDEO_TYPES) || has_type(p, &SOUND_TYPES)
}

fn title_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The song's title: its own, or NAME, the file's without its ending (VLC gives the file's whole name when there is none).
fn song_title<'a>(song: &'a vlc::Song, name: &'a str) -> &'a str {
    let own = |t: &&str| !(has_type(Path::new(t), &SOUND_TYPES) && title_of(Path::new(t)) == name);
    song.title.as_deref().filter(own).unwrap_or(name)
}

/// The reason for the hold while music plays: yggdrasil-idle (packages/idle/src/policy.rs, `MUSIC`) knows it by these words, and
/// then only keeps the computer from going to sleep. The screen goes dark and locks as ever.
const MUSIC: &str = "Music is playing";

/// logind's "not idle" while something plays; dropping it ends that.
struct Hold {
    music: bool,
    _lock: zbus::zvariant::OwnedFd,
}

/// Asks logind to hold off dimming, locking and sleep (yggdrasil-idle and others honour it), for MUSIC only sleep. Not a lock on
/// sleep itself: with one, logind refuses the person's own Sleep too.
fn hold(music: bool) -> Option<Hold> {
    let sys = zbus::blocking::Connection::system().ok()?;
    let login =
        zbus::blocking::Proxy::new(&sys, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager").ok()?;
    let why = if music { MUSIC } else { "A video is playing" };
    login.call("Inhibit", &("idle", NAME, why, "block")).ok().map(|lock| Hold { music, _lock: lock })
}

/// file:///home/x/My%20Film.mkv -> /home/x/My Film.mkv
fn path_from_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// The desktop's own file chooser (the FileChooser portal; in Yggdrasil it is Minos), for one file.
fn pick_file() -> Option<PathBuf> {
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedValue, Value};
    let conn = zbus::blocking::Connection::session().ok()?;
    let token = format!("yggdrasil_player_{}", std::process::id());
    let sender = conn.unique_name()?.trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let proxy = zbus::blocking::Proxy::new(&conn, "org.freedesktop.portal.Desktop", request, "org.freedesktop.portal.Request").ok()?;
    let mut answers = proxy.receive_signal("Response").ok()?;
    let endings = VIDEO_TYPES.iter().chain(&SOUND_TYPES).map(|e| (0, format!("*.{e}"))).collect();
    let filters: Vec<(&str, Vec<(u32, String)>)> = vec![("Videos and music", endings)];
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("filters", Value::from(filters));
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.FileChooser"),
        "OpenFile",
        &("", "Open a video or music", opts),
    )
    .ok()?;
    let msg = answers.next()?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().ok()?;
    if code != 0 {
        return None;
    }
    let uris: Vec<String> = results.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok())?;
    uris.first().and_then(|u| path_from_uri(u))
}

/// What to play when the window opens: a file, or a stream.
enum Start {
    File(PathBuf),
    Stream {
        url: String,
        audio: Option<String>,
        title: String,
        start: Option<f64>,
        muted: bool,
        user_agent: Option<String>,
        referer: Option<String>,
    },
}

/// The command line: `[--title T] [--audio URL] [--start S] URL` for a stream, otherwise a file (or a file:// URI).
fn parse_args(args: Vec<std::ffi::OsString>) -> Option<Start> {
    let mut audio = None;
    let mut title = None;
    let mut start = None;
    let mut muted = false;
    let mut user_agent = None;
    let mut referer = None;
    let mut rest = vec![];
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--audio") => audio = it.next().and_then(|x| x.into_string().ok()),
            Some("--title") => title = it.next().and_then(|x| x.into_string().ok()),
            Some("--start") => start = it.next().and_then(|x| x.into_string().ok()).and_then(|x| x.parse::<f64>().ok()),
            Some("--mute") => muted = true,
            Some("--user-agent") => user_agent = it.next().and_then(|x| x.into_string().ok()),
            Some("--referrer") => referer = it.next().and_then(|x| x.into_string().ok()),
            Some("--") => rest.extend(it.by_ref()),
            _ => rest.push(a),
        }
    }
    let first = rest.into_iter().next()?;
    let text = first.to_string_lossy().to_string();
    let fine = |u: &str| u.starts_with("https://") || yggdrasil_player::relay::ytdlp_parts(u).is_some();
    if fine(&text) {
        let audio = audio.filter(|a: &String| fine(a));
        let title: String = title.unwrap_or_else(|| "Stream".into()).chars().filter(|c| !c.is_control()).take(200).collect();
        return Some(Start::Stream { url: text, audio, title, start, muted, user_agent, referer });
    }
    let p = PathBuf::from(first);
    Some(Start::File(if text.starts_with("file://") { path_from_uri(&text).unwrap_or(p) } else { p }))
}

impl App {
    fn new(start: Option<Start>, ctx: &egui::Context) -> App {
        let mut app = App {
            now: None,
            error: None,
            picking: None,
            last_motion: Instant::now(),
            last_pointer: None,
            fullscreen: false,
            volume: 100,
            muted: false,
            scrub: None,
        };
        match start {
            Some(Start::File(f)) => app.open(f, ctx),
            Some(Start::Stream { url, audio, title, start, muted, user_agent, referer }) => {
                app.muted = muted;
                app.open_stream(&url, audio.as_deref(), title, start, user_agent.as_deref(), referer.as_deref(), ctx)
            }
            None => {}
        }
        app
    }

    #[allow(clippy::too_many_arguments)]
    fn open_stream(
        &mut self,
        url: &str,
        audio: Option<&str>,
        title: String,
        start: Option<f64>,
        user_agent: Option<&str>,
        referer: Option<&str>,
        ctx: &egui::Context,
    ) {
        self.close();
        let c = ctx.clone();
        match vlc::Player::open_stream_with(url, audio, start, user_agent, referer, Box::new(move || c.request_repaint())) {
            Ok(p) => {
                let now = Playing::new(title, p);
                now.play();
                now.vlc.set_volume(if self.muted { 0 } else { self.volume });
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("{} — {NAME}", now.title)));
                self.now = Some(now);
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{title}: {e}")),
        }
    }

    fn open(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.close();
        let c = ctx.clone();
        match vlc::Player::open(&path, Box::new(move || c.request_repaint())) {
            Ok(p) => {
                let now = Playing::new(title_of(&path), p);
                now.play();
                now.vlc.set_volume(if self.muted { 0 } else { self.volume });
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("{} — {NAME}", now.title)));
                self.now = Some(now);
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{}: {e}", path.display())),
        }
    }

    fn close(&mut self) {
        self.now = None;
    }

    fn toggle_pause(&mut self) {
        if let Some(n) = self.now.as_mut() {
            match n.vlc.state() {
                vlc::State::Playing => {
                    n.vlc.set_pause(true);
                    n.let_go();
                }
                vlc::State::Ended | vlc::State::Stopped => {
                    n.vlc.set_time(0);
                    n.play();
                }
                _ => {
                    n.vlc.set_pause(false);
                    n.hold();
                }
            }
        }
    }

    fn step(&mut self, ms: i64) {
        if let Some(n) = self.now.as_ref() {
            let len = n.vlc.length();
            let t = n.vlc.time() + ms;
            n.vlc.set_time(if len > 0 { t.min(len - 1000) } else { t }.max(0));
        }
    }

    fn set_volume(&mut self, v: i32) {
        self.volume = v.clamp(0, 125);
        self.muted = false;
        if let Some(n) = &self.now {
            n.vlc.set_volume(self.volume);
        }
    }

    fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(n) = &self.now {
            n.vlc.set_volume(if self.muted { 0 } else { self.volume });
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
    }

    fn start_pick(&mut self) {
        if self.picking.is_some() {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(pick_file());
        });
        self.picking = Some(rx);
    }

    fn keys(&mut self, ctx: &egui::Context) {
        use egui::Key;
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        // Tab goes through the buttons, which it brings back when they had faded; the arrows are the film's, whatever has the keyboard
        let on = ctx.memory(|m| m.focused());
        if pressed(Key::Tab) || on.is_some() && pressed(Key::Enter) {
            self.last_motion = Instant::now();
        }
        if [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown].into_iter().any(pressed) && !egui::Popup::is_any_open(ctx) {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        if pauses(ctx) {
            self.toggle_pause();
        }
        if pressed(Key::ArrowLeft) || pressed(Key::J) {
            self.step(-STEP_MS);
        }
        if pressed(Key::ArrowRight) || pressed(Key::L) {
            self.step(STEP_MS);
        }
        if pressed(Key::ArrowUp) {
            self.set_volume(self.volume + 5);
        }
        if pressed(Key::ArrowDown) {
            self.set_volume(self.volume - 5);
        }
        if pressed(Key::M) {
            self.toggle_mute();
        }
        if pressed(Key::F) {
            self.toggle_fullscreen(ctx);
        }
        if pressed(Key::Escape) && self.fullscreen {
            self.toggle_fullscreen(ctx);
        }
        if pressed(Key::O) {
            self.start_pick();
        }
    }

    /// Takes VLC's newest picture into the texture, keeps the saved spot fresh, makes a jump that was waiting.
    fn tick(&mut self, ctx: &egui::Context) {
        let Some(n) = self.now.as_mut() else { return };
        let fresh = n.vlc.with_frame(|f| {
            if !f.fresh || f.w == 0 {
                return None;
            }
            f.fresh = false;
            Some((egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.rgba), f.shape))
        });
        if let Some(Some((img, shape))) = fresh {
            n.shape = vec2(shape.0 as f32, shape.1 as f32);
            match n.tex.as_mut() {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => n.tex = Some(ctx.load_texture("video", img, TextureOptions::LINEAR)),
            }
        }
        // asked again: the tags can come after the sound, and a film's picture too
        n.song = if n.tex.is_none() { n.vlc.song() } else { None };
        n.hold_as_it_is();
        if n.vlc.state() == vlc::State::Error {
            self.error = Some(format!("Could not play {}", n.title));
        }
    }

    /// The bars stay while there is no picture they would cover.
    fn bars_shown(&self, ctx: &egui::Context) -> bool {
        if self.now.as_ref().is_some_and(|n| n.song.is_some()) {
            return true;
        }
        let playing = self.now.as_ref().map(|n| n.vlc.state() == vlc::State::Playing).unwrap_or(false);
        let over_bars = ctx.input(|i| i.pointer.hover_pos()).map(|p| {
            let r = ctx.content_rect();
            p.y < r.top() + TOP_H || p.y > r.bottom() - BOTTOM_H
        });
        !playing || self.last_motion.elapsed() < IDLE || over_bars.unwrap_or(false) || self.scrub.is_some()
    }
}

/// Where a picture of SHAPE goes in FULL: as large as fits, in the middle.
fn fitted(full: Rect, shape: egui::Vec2) -> Rect {
    let k = (full.width() / shape.x).min(full.height() / shape.y);
    Rect::from_center_size(full.center(), shape * k)
}

/// A song in the place of the picture, between the bars: a note, its title, and who it is by and from.
fn song_card(ui: &mut egui::Ui, pal: &Palette, song: &vlc::Song, name: &str, full: Rect) {
    let room = Rect::from_min_max(full.min + vec2(24.0, TOP_H), full.max - vec2(24.0, BOTTOM_H));
    let side = (room.height() - 110.0).clamp(48.0, 200.0);
    let below = [&song.artist, &song.album].into_iter().flatten();
    let high = side + 44.0 + 24.0 * below.clone().count() as f32;
    let card = Rect::from_center_size(room.center(), vec2(room.width(), high));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(card).layout(egui::Layout::top_down(egui::Align::Center)));
    let (square, _) = c.allocate_exact_size(vec2(side, side), Sense::hover());
    let p = c.painter();
    p.rect_filled(square, side * 0.12, pal.accent);
    // two quavers under one beam
    let (at, u, ink) = (square.center(), side / 10.0, pal.on_accent());
    for x in [-1.6, 1.8] {
        p.circle_filled(at + vec2(x * u, 2.0 * u), 0.95 * u, ink);
        p.rect_filled(Rect::from_min_max(at + vec2((x + 0.6) * u, -2.4 * u), at + vec2((x + 0.95) * u, 2.0 * u)), 0.0, ink);
    }
    p.rect_filled(Rect::from_min_max(at + vec2(-u, -2.6 * u), at + vec2(2.75 * u, -1.6 * u)), 0.0, ink);
    c.add_space(12.0);
    c.add(egui::Label::new(RichText::new(song_title(song, name)).size(20.0).strong().color(Color32::WHITE)).truncate());
    for line in below {
        c.add(egui::Label::new(RichText::new(line).size(14.0).color(Color32::from_gray(190))).truncate());
    }
}

/// A round icon button drawn with lines (play, pause, ...).
#[derive(Clone, Copy, PartialEq)]
enum Icon {
    Play,
    Pause,
    Back,
    Forward,
    Volume,
    Muted,
    Fullscreen,
    Windowed,
    Open,
}

fn icon_button(ui: &mut egui::Ui, pal: &Palette, icon: Icon, size: f32, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    let resp = resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.circle_filled(rect.center(), size / 2.0, Color32::from_white_alpha(28));
    }
    let c = rect.center();
    let s = size * 0.26;
    let ink = Color32::WHITE;
    let line = Stroke::new(2.0, ink);
    match icon {
        Icon::Play => {
            p.add(egui::Shape::convex_polygon(vec![c + vec2(-s * 0.7, -s), c + vec2(s, 0.0), c + vec2(-s * 0.7, s)], ink, Stroke::NONE));
        }
        Icon::Pause => {
            p.rect_filled(Rect::from_center_size(c - vec2(s * 0.45, 0.0), vec2(s * 0.5, s * 2.0)), 1.5, ink);
            p.rect_filled(Rect::from_center_size(c + vec2(s * 0.45, 0.0), vec2(s * 0.5, s * 2.0)), 1.5, ink);
        }
        Icon::Back | Icon::Forward => {
            let d = if icon == Icon::Back { -1.0 } else { 1.0 };
            p.circle_stroke(c, s * 1.15, Stroke::new(1.6, pal.dim));
            p.text(c, Align2::CENTER_CENTER, "10", FontId::proportional(size * 0.30), ink);
            p.add(egui::Shape::convex_polygon(
                vec![c + vec2(d * s * 0.2, -s * 1.15 - 3.0), c + vec2(d * s * 0.2, -s * 1.15 + 3.0), c + vec2(d * s * 0.75, -s * 1.15)],
                ink,
                Stroke::NONE,
            ));
        }
        Icon::Volume | Icon::Muted => {
            let body = vec![
                c + vec2(-s, -s * 0.4),
                c + vec2(-s * 0.4, -s * 0.4),
                c + vec2(s * 0.2, -s),
                c + vec2(s * 0.2, s),
                c + vec2(-s * 0.4, s * 0.4),
                c + vec2(-s, s * 0.4),
            ];
            p.add(egui::Shape::convex_polygon(body, ink, Stroke::NONE));
            if icon == Icon::Muted {
                p.line_segment([c + vec2(s * 0.5, -s * 0.45), c + vec2(s * 1.15, s * 0.45)], line);
                p.line_segment([c + vec2(s * 1.15, -s * 0.45), c + vec2(s * 0.5, s * 0.45)], line);
            } else {
                p.add(egui::Shape::Path(egui::epaint::PathShape::line(
                    (0..=8)
                        .map(|k| {
                            let a = -0.8 + 1.6 * k as f32 / 8.0;
                            c + vec2(s * 0.35 + a.cos() * s * 0.75, a.sin() * s * 0.75)
                        })
                        .collect(),
                    line,
                )));
            }
        }
        Icon::Fullscreen | Icon::Windowed => {
            let o = if icon == Icon::Fullscreen { 0.0 } else { s * 0.5 };
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let corner = c + vec2(sx * s, sy * s);
                let toward = |dx: f32, dy: f32| corner + vec2(dx, dy);
                let (a, b) = if icon == Icon::Fullscreen {
                    (vec2(-sx * s * 0.6, 0.0), vec2(0.0, -sy * s * 0.6))
                } else {
                    (vec2(-sx * o, 0.0), vec2(0.0, -sy * o))
                };
                let k = if icon == Icon::Fullscreen { corner } else { corner + vec2(-sx * o, -sy * o) };
                let _ = toward;
                p.line_segment([k, k + if icon == Icon::Fullscreen { a } else { vec2(sx * o, 0.0) }], line);
                p.line_segment([k, k + if icon == Icon::Fullscreen { b } else { vec2(0.0, sy * o) }], line);
            }
        }
        Icon::Open => {
            let r = Rect::from_center_size(c + vec2(0.0, s * 0.15), vec2(s * 2.2, s * 1.6));
            p.rect_stroke(r, 2.0, Stroke::new(1.6, ink), StrokeKind::Inside);
            p.line_segment([r.left_top() + vec2(0.0, -s * 0.3), r.left_top() + vec2(s * 0.8, -s * 0.3)], Stroke::new(1.6, ink));
        }
    }
    resp
}

/// What a screen reader says of a bar that is dragged: `name`, how far it is in words, and it may turn it up or down (1 or -1).
fn slider_said(resp: &egui::Response, name: &str, share: f32, words: &str) -> i32 {
    use egui::accesskit::Action::{Decrement, Increment};
    resp.widget_info(|| egui::WidgetInfo::slider(true, (share * 100.0).round() as f64, name));
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        node.set_value(words);
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.add_action(Increment);
        node.add_action(Decrement);
    });
    resp.ctx
        .input(|i| i.num_accesskit_action_requests(resp.id, Increment) as i32 - i.num_accesskit_action_requests(resp.id, Decrement) as i32)
}

/// The seek bar: where it is, how much there is, and a dot to drag. Returns the fraction let go at (to jump to).
fn seek_bar(ui: &mut egui::Ui, pal: &Palette, at: f32, scrub: &mut Option<f32>, length_ms: i64) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), if resp.hovered() || scrub.is_some() { 6.0 } else { 4.0 }));
    let frac_at = |x: f32| ((x - track.left()) / track.width()).clamp(0.0, 1.0);
    let mut jump = None;
    if resp.dragged() || resp.drag_started() {
        if let Some(p) = resp.interact_pointer_pos() {
            *scrub = Some(frac_at(p.x));
        }
    }
    if resp.drag_stopped() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            jump = Some(frac_at(p.x));
        }
        *scrub = None;
    }
    let shown = scrub.unwrap_or(at);
    let time = |share: f32| clock((share as f64 * length_ms as f64) as i64);
    let by = slider_said(&resp, "Position", shown, &format!("{} of {}", time(shown), time(1.0)));
    if by != 0 && length_ms > 0 {
        jump = Some((at + by as f32 * STEP_MS as f32 / length_ms as f32).clamp(0.0, 1.0));
    }
    let p = ui.painter();
    p.rect_filled(track, 3.0, Color32::from_white_alpha(60));
    p.rect_filled(Rect::from_min_max(track.min, pos2(track.left() + track.width() * shown, track.bottom())), 3.0, pal.accent);
    if resp.hovered() || scrub.is_some() {
        p.circle_filled(pos2(track.left() + track.width() * shown, track.center().y), 7.0, Color32::WHITE);
        if let (Some(h), true) = (resp.hover_pos(), length_ms > 0) {
            let f = frac_at(h.x);
            resp.clone().on_hover_text_at_pointer(time(f));
        }
    }
    jump
}

/// A key that pauses the film or goes on with it. Space presses the button that has the keyboard: both would do it twice.
fn pauses(ctx: &egui::Context) -> bool {
    let on_button = ctx.memory(|m| m.focused()).is_some();
    ctx.input(|i| i.key_pressed(egui::Key::K) || i.key_pressed(egui::Key::Space) && !on_button)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        let accent = theme::system_accent();
        theme::apply(&ctx, true, accent);
        let pal = theme::palette_for(true, accent);
        if !self.fullscreen {
            chrome::resize_edges(&ctx);
        }

        // a file chosen in the chooser, or dropped on the window
        if let Some(rx) = &self.picking {
            if let Ok(r) = rx.try_recv() {
                self.picking = None;
                if let Some(p) = r {
                    self.open(p, &ctx);
                }
            }
        }
        let dropped: Option<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()));
        if let Some(p) = dropped {
            if is_playable(&p) {
                self.open(p, &ctx);
            } else {
                self.error = Some(format!("{} is not a video or a sound file", p.display()));
            }
        }
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        if pointer != self.last_pointer {
            self.last_pointer = pointer;
            self.last_motion = Instant::now();
        }
        self.keys(&ctx);
        self.tick(&ctx);

        let show_bars = self.bars_shown(&ctx);
        let full = ctx.content_rect();
        let playing_something = self.now.is_some();
        let bg = if playing_something { Color32::BLACK } else { pal.bg };
        let mut actions: Vec<Deferred> = vec![];

        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg)).show(ui, |ui| {
            // the picture, as large as fits
            // (for the mouse; the keyboard has its keys for it, and buttons)
            let video = ui.interact(full, ui.scope_id().with("video"), Sense::CLICK);
            if let Some(n) = &self.now {
                if let Some(t) = &n.tex {
                    let r = fitted(full, n.shape);
                    ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                } else if let Some(song) = &n.song {
                    song_card(ui, &pal, song, &n.title, full);
                }
                if video.double_clicked() {
                    actions.push(Box::new(|a, c| {
                        a.toggle_pause();
                        a.toggle_fullscreen(c);
                    }));
                } else if video.clicked() {
                    actions.push(Box::new(|a, _| a.toggle_pause()));
                }
            }
            if !show_bars {
                ctx.set_cursor_icon(CursorIcon::None);
            }

            // start screen: open, or go on with something
            if !playing_something {
                let card = Rect::from_center_size(full.center(), vec2(full.width().min(520.0) - 32.0, full.height().min(420.0) - 60.0));
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(card).layout(egui::Layout::top_down(egui::Align::Center)));
                c.add_space(8.0);
                c.label(RichText::new(NAME).size(26.0).strong().color(pal.text));
                c.label(RichText::new("Open a video or music, or drop a file on this window").color(pal.dim));
                c.add_space(14.0);
                let open = c.add(
                    egui::Button::new(RichText::new("Open a file…").size(15.0).color(pal.on_accent()))
                        .fill(pal.accent)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(180.0, 36.0)),
                );
                if open.clicked() {
                    actions.push(Box::new(|a, _| a.start_pick()));
                }
                if let Some(e) = &self.error {
                    c.add_space(12.0);
                    c.label(RichText::new(e).color(pal.red));
                }
            }

            // the top bar: name, open, window buttons (not in full screen)
            if show_bars && !self.fullscreen {
                let top = Rect::from_min_size(full.min, vec2(full.width(), TOP_H));
                ui.painter().rect_filled(top, 0.0, if playing_something { Color32::from_black_alpha(150) } else { pal.bg });
                let mut c = ui.new_child(
                    egui::UiBuilder::new().max_rect(top.shrink2(vec2(10.0, 5.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                chrome::strip_start(&mut c, &pal);
                if icon_button(&mut c, &pal, Icon::Open, 28.0, "Open a file (O)").clicked() {
                    actions.push(Box::new(|a, _| a.start_pick()));
                }
                // the title: clipped at the strip's end (room kept to drag the window), scrolling when it does not fit
                if let Some(n) = &self.now {
                    let room = c.available_width() - chrome::end_width(&c) - TITLE_DRAG_ROOM;
                    let font = egui::TextStyle::Body.resolve(c.style());
                    marquee::marquee(&mut c, &n.title, font, Color32::from_gray(230), room);
                }
                chrome::strip_end(&mut c, &pal);
            }

            // the bottom bar: seek bar, then play, jumps, time, volume, tracks, full screen
            if show_bars && playing_something {
                let n = self.now.as_ref().unwrap();
                let bottom = Rect::from_min_max(pos2(full.left(), full.bottom() - BOTTOM_H), full.max);
                ui.painter().rect_filled(bottom, 0.0, Color32::from_black_alpha(160));
                let mut c = ui.new_child(
                    egui::UiBuilder::new().max_rect(bottom.shrink2(vec2(16.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)),
                );
                let (t, len) = (n.vlc.time().max(0), n.vlc.length());
                let at = if len > 0 { (t as f64 / len as f64) as f32 } else { 0.0 };
                if let Some(f) = seek_bar(&mut c, &pal, at, &mut self.scrub, len) {
                    actions.push(Box::new(move |a, _| {
                        if let Some(n) = &a.now {
                            n.vlc.set_time((f as f64 * n.vlc.length() as f64) as i64);
                        }
                    }));
                }
                c.horizontal(|c| {
                    let playing = n.vlc.state() == vlc::State::Playing;
                    if icon_button(
                        c,
                        &pal,
                        if playing { Icon::Pause } else { Icon::Play },
                        38.0,
                        if playing { "Pause (Space)" } else { "Play (Space)" },
                    )
                    .clicked()
                    {
                        actions.push(Box::new(|a, _| a.toggle_pause()));
                    }
                    if icon_button(c, &pal, Icon::Back, 34.0, "10 seconds back (Left)").clicked() {
                        actions.push(Box::new(|a, _| a.step(-STEP_MS)));
                    }
                    if icon_button(c, &pal, Icon::Forward, 34.0, "10 seconds on (Right)").clicked() {
                        actions.push(Box::new(|a, _| a.step(STEP_MS)));
                    }
                    let shown = self.scrub.map(|f| (f as f64 * len as f64) as i64).unwrap_or(t);
                    c.label(RichText::new(format!("{} / {}", clock(shown), clock(len))).color(Color32::from_gray(225)).monospace());
                    c.with_layout(egui::Layout::right_to_left(egui::Align::Center), |c| {
                        if icon_button(c, &pal, if self.fullscreen { Icon::Windowed } else { Icon::Fullscreen }, 34.0, "Full screen (F)")
                            .clicked()
                        {
                            actions.push(Box::new(|a, c| a.toggle_fullscreen(c)));
                        }
                        let subs = n.vlc.subtitles();
                        if subs.len() > 1 {
                            let cur = n.vlc.subtitle();
                            c.menu_button(RichText::new("Subtitles").color(Color32::WHITE), |m| {
                                for (id, name) in subs {
                                    let label = if id < 0 { "Off".to_string() } else { name };
                                    if m.selectable_label(id == cur, label).clicked() {
                                        actions.push(Box::new(move |a, _| {
                                            if let Some(n) = &a.now {
                                                n.vlc.set_subtitle(id);
                                            }
                                        }));
                                        m.close();
                                    }
                                }
                            });
                        }
                        let audio = n.vlc.audio_tracks();
                        if audio.len() > 2 {
                            let cur = n.vlc.audio_track();
                            c.menu_button(RichText::new("Audio").color(Color32::WHITE), |m| {
                                for (id, name) in audio.into_iter().filter(|(id, _)| *id >= 0) {
                                    if m.selectable_label(id == cur, name).clicked() {
                                        actions.push(Box::new(move |a, _| {
                                            if let Some(n) = &a.now {
                                                n.vlc.set_audio_track(id);
                                            }
                                        }));
                                        m.close();
                                    }
                                }
                            });
                        }
                        // volume: a short bar, the speaker mutes
                        let (vr, vresp) = c.allocate_exact_size(vec2(96.0, 18.0), Sense::click_and_drag());
                        let track = Rect::from_center_size(vr.center(), vec2(vr.width(), 4.0));
                        let level = if self.muted { 0.0 } else { self.volume as f32 / 125.0 };
                        c.painter().rect_filled(track, 2.0, Color32::from_white_alpha(60));
                        c.painter().rect_filled(
                            Rect::from_min_max(track.min, pos2(track.left() + track.width() * level, track.bottom())),
                            2.0,
                            pal.accent,
                        );
                        if let Some(p) = vresp.interact_pointer_pos().filter(|_| vresp.dragged() || vresp.clicked()) {
                            let v = (((p.x - track.left()) / track.width()).clamp(0.0, 1.0) * 125.0).round() as i32;
                            actions.push(Box::new(move |a, _| a.set_volume(v)));
                        }
                        let percent = if self.muted { 0 } else { self.volume };
                        let by = slider_said(&vresp, "Volume", level, &format!("{percent}%"));
                        if by != 0 {
                            actions.push(Box::new(move |a, _| a.set_volume(a.volume + 5 * by)));
                        }
                        vresp.on_hover_text(format!("Volume {percent}% (Up/Down)"));
                        if icon_button(c, &pal, if self.muted || self.volume == 0 { Icon::Muted } else { Icon::Volume }, 32.0, "Mute (M)")
                            .clicked()
                        {
                            actions.push(Box::new(|a, _| a.toggle_mute()));
                        }
                    });
                });
            }
        });
        for a in actions {
            a(self, &ctx);
        }
        if !self.fullscreen {
            chrome::outline(&ctx, &pal);
        }
        focus::ring(&ctx, &pal);
        // the clock and the fading bars move on without a new picture (paused, or a picture not yet in)
        if self.now.is_some() {
            ctx.request_repaint_after(if show_bars { Duration::from_millis(250) } else { IDLE });
        }
    }

    fn on_exit(&mut self) {
        self.close();
    }
}

fn main() -> eframe::Result {
    let start = parse_args(std::env::args_os().skip(1).collect());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 660.0])
            .with_min_inner_size([480.0, 300.0])
            .with_title(NAME)
            .with_app_id("yggdrasil-player")
            .with_drag_and_drop(true)
            .with_decorations(false),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        NAME,
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            Ok(Box::new(App::new(start, &cc.egui_ctx)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_fills_a_frame_of_its_shape() {
        let full = Rect::from_min_size(pos2(8.0, 40.0), vec2(960.0, 540.0));
        for film in [vec2(1280.0, 720.0), vec2(1920.0, 1080.0)] {
            assert_eq!(fitted(full, film), full, "to the pixel");
        }
        assert_eq!(fitted(full, vec2(720.0, 1280.0)), Rect::from_center_size(full.center(), vec2(303.75, 540.0)), "a phone's");
        assert_eq!(fitted(full, vec2(1920.0, 800.0)), Rect::from_center_size(full.center(), vec2(960.0, 400.0)), "a wide one");
    }

    #[test]
    fn the_command_line() {
        let a = |v: &[&str]| parse_args(v.iter().map(std::ffi::OsString::from).collect());
        match a(&["--title", "A film\u{7}", "--audio", "https://a", "--start", "61.5", "https://v"]) {
            Some(Start::Stream { url, audio, title, start, .. }) => {
                assert_eq!((url.as_str(), audio.as_deref(), title.as_str(), start), ("https://v", Some("https://a"), "A film", Some(61.5)));
            }
            _ => panic!("a stream"),
        }
        assert!(matches!(a(&["--audio", "http://plain", "https://v"]), Some(Start::Stream { audio: None, .. })), "plain http is not taken");
        assert!(matches!(a(&["/home/a/x.mkv"]), Some(Start::File(_))));
        assert!(matches!(a(&["file:///home/a/My%20Film.mkv"]), Some(Start::File(p)) if p == Path::new("/home/a/My Film.mkv")));
        assert!(a(&[]).is_none());
    }

    #[test]
    fn uris_become_paths() {
        assert_eq!(path_from_uri("file:///home/a/My%20Film%20(2004).mkv"), Some(PathBuf::from("/home/a/My Film (2004).mkv")));
        assert_eq!(path_from_uri("file:///x/%C3%A9t%C3%A9.mp4"), Some(PathBuf::from("/x/été.mp4")));
        assert_eq!(path_from_uri("https://x"), None);
    }

    #[test]
    fn times_read_like_a_clock() {
        assert_eq!(clock(3_723_000), "1:02:03");
        assert_eq!(clock(123_000), "2:03");
        assert_eq!(clock(-5), "0:00");
    }

    #[test]
    fn files_to_play_are_recognised_by_their_ending() {
        assert!(is_playable(Path::new("/a/b.MKV")) && is_playable(Path::new("/a/b.Mp3")));
        assert!(!is_playable(Path::new("/a/b.txt")) && !is_playable(Path::new("/a/mp3")));
    }

    #[test]
    fn a_song_without_a_title_has_the_files_name() {
        let song = |t: Option<&str>| vlc::Song { title: t.map(String::from), artist: None, album: None };
        assert_eq!(song_title(&song(Some("Test tone")), "01 tone"), "Test tone");
        assert_eq!(song_title(&song(Some("01 tone.MP3")), "01 tone"), "01 tone", "what VLC says without one");
        assert_eq!(song_title(&song(None), "01 tone"), "01 tone");
        assert_eq!(song_title(&song(Some("Mr. Nobody")), "Mr"), "Mr. Nobody");
    }

    #[test]
    fn the_idle_program_knows_music_by_the_same_words() {
        let idle = include_str!("../../idle/src/policy.rs");
        assert!(idle.contains(&format!("const MUSIC: &str = \"{MUSIC}\";")));
    }

    /// The types Settings > Default apps sets for music and for videos: the player can be chosen for all of them.
    #[test]
    fn the_desktop_file_names_what_it_plays() {
        let file = include_str!("../yggdrasil-player.desktop");
        assert!(file.contains(&format!("\nName={NAME}\n")), "the launcher's name is the window's");
        assert!(file.contains(";vlc;"), "found by VLC's name too");
        let types: Vec<&str> = file.lines().find_map(|l| l.strip_prefix("MimeType=")).unwrap().split_terminator(';').collect();
        for t in ["audio/mpeg", "audio/flac", "audio/ogg", "audio/x-wav", "video/mp4", "video/x-matroska", "video/webm"] {
            assert!(types.contains(&t), "{t}");
        }
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;
    use yggdrasil_ui::testing::Window;

    #[test]
    fn every_control_has_a_name() {
        Window::open(App::new(None, &Default::default()), vec2(1100.0, 660.0)).all_named();

        let film = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/films/720p.mp4");
        let Ok(vlc) = vlc::Player::open(&film, Box::new(|| {})) else {
            eprintln!("libVLC does not start here (no plugins?): the bar under a film is not looked at");
            return;
        };
        let mut app = App::new(None, &Default::default());
        app.now = Some(Playing::new("A film".into(), vlc));
        let mut w = Window::open(app, vec2(1100.0, 660.0));
        w.all_named();
        assert_eq!(w.node("Volume").value(), Some("100%"));
        assert_eq!(w.node("Position").value(), Some("0:00 of 0:00"));
        // on a button the arrow keys are still the film's: here the volume, one step down
        w.tab_to("Mute (M)");
        w.press(egui::Key::ArrowDown);
        assert_eq!((w.at().as_str(), w.app.volume), ("Mute (M)", 95));
    }

    #[test]
    fn space_on_a_button_is_that_buttons() {
        let mut w = Window::open(App::new(None, &Default::default()), vec2(1100.0, 660.0));
        let space =
            |pressed| egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        w.frame(vec![space(true), space(false)]);
        assert!(pauses(&w.ctx), "nothing has the keyboard");
        w.tab_to("Minimize");
        w.frame(vec![space(true), space(false)]);
        assert!(!pauses(&w.ctx));
    }
}
