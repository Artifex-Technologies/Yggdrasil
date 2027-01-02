//! Fylgja: the notch. It hangs from the top bar's black tab. Resting the pointer on the tab opens a
//! small card with what is playing; the wheel opens the full notch and moves through its sections;
//! moving the pointer away closes it. This file reads what the sections show (volumes, what was
//! copied, the wallpapers; what is playing comes from media.rs, the load from stats.rs) with the system's own tools, records a spoken
//! question for the assistant, and draws all of it. The parsing is separate from the commands so it can be
//! tested.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use resvg::tiny_skia::Pixmap;
use serde_json::Value;

use crate::drawn::{Counted, Key, Moment};
use crate::media::Media;
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::shell::{Model, PowerAct, StartAct};
use crate::started;
use crate::tones::{self, WHITE};
use yggdrasil_conf::nightlight;
use yggdrasil_conf::wallpapers;

pub const SECTIONS: [&str; 6] = ["Controls", "Today", "Stats", "Notifications", "Wallpaper", "Power"];
pub const CONTROLS: usize = 0;
pub const TODAY: usize = 1;
pub const STATS: usize = 2;
pub const NOTIFS: usize = 3;
pub const WALLPAPER: usize = 4;
const POWER: usize = 5;
pub const WALL_PAGE: usize = 8;

/// Where the notch is: peeking (the small music card), open on a section, or showing the assistant's voice card.
#[derive(Clone, Debug, Default)]
pub struct FyState {
    pub section: usize,
    /// The full notch (the wheel, a click or a shortcut opened it); otherwise just the small card.
    pub open: bool,
    /// Opened by a shortcut: it stays until Esc or a click outside, instead of closing when the pointer leaves.
    pub pinned: bool,
    /// Controls: the list of sound outputs is dropped down from the Audio tile.
    pub picker: bool,
    /// Controls: the volume's mixer (every app playing sound) is dropped down under the volume bar.
    pub mixer: bool,
    /// Controls: Night light's quick setting (the temperature) is dropped down from its tile.
    pub night: bool,
    /// Wallpaper: the list of folders, or of the slideshow's times, dropped down under the section's buttons.
    pub wall_menu: Option<WallMenu>,
    /// The section title the keyboard focus is on, shown as a ring once a key was used; None hides it (the mouse was used, or
    /// no key yet), and the keyboard then starts from the open section.
    pub focus: Option<usize>,
}

/// The Wallpaper section's drop-downs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallMenu {
    /// The folders the pictures come from: the built-in ones, mine (each can be removed), and "Add a folder…".
    Folders,
    /// How often the slideshow changes the picture.
    Every,
}

// the keys the notch and the notification list take, by their evdev codes, as Wayland sends them
const ESC: u32 = 1;
pub const TAB: u32 = 15;
pub const ENTER: u32 = 28;
pub const SPACE: u32 = 57;
pub const KP_ENTER: u32 = 96;
const HOME: u32 = 102;
pub const UP: u32 = 103;
pub const LEFT: u32 = 105;
pub const RIGHT: u32 = 106;
const END: u32 = 107;
pub const DOWN: u32 = 108;
pub const DELETE: u32 = 111;

/// What a key does in the notch (`key_act`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAct {
    /// The keyboard focus goes to this section's title, or to the button in Stats (`TASKS`).
    Focus(usize),
    /// This section opens (its title keeps the focus).
    Open(usize),
    /// The list of sound outputs or Night light's settings, dropped down over the card, closes.
    CloseDropDown,
    /// The notch closes.
    Close,
    /// Task Manager opens, and the notch closes.
    TaskManager,
    Nothing,
}

/// The keyboard is on the button in Stats that opens Task Manager: the place after the last title (`FyState::focus`).
pub const TASKS: usize = SECTIONS.len();

/// Whether Stats shows its button for Task Manager: only when that is installed (and with the readings, as all of Stats).
pub fn has_tasks(m: &Model, section: Option<usize>) -> bool {
    section == Some(STATS) && m.fylgja.task_manager && m.fylgja.stats.ready
}

/// What `key` does in the open notch while Stats shows its button (`has_tasks`): Down goes from the titles to the button, as it goes
/// into the notifications, Up and Tab go back to the title, Enter or Space presses it. Every other key does what it does on the title
/// of Stats, and with the keyboard on a title what it always does (`key_act`).
pub fn stats_key(st: &FyState, key: u32, shift: bool) -> KeyAct {
    match (st.focus == Some(TASKS), key) {
        (false, DOWN) => KeyAct::Focus(TASKS),
        (false, _) => key_act(st, true, key, shift),
        (true, ENTER | KP_ENTER | SPACE) => KeyAct::TaskManager,
        (true, UP | TAB) => KeyAct::Focus(STATS),
        (true, _) => key_act(&FyState { focus: Some(STATS), ..st.clone() }, true, key, shift),
    }
}

/// What `key` (an evdev key code, as Wayland sends it) does with the notch in state `st`; `titles` is whether the section
/// titles are showing (the full notch, not the small card or the assistant's voice card). Left and Right move the focus along
/// the titles and wrap round at the ends, as tabs do; Tab and Shift+Tab move it too; Home and End go to the first and the
/// last; Enter or Space opens the focused section. Escape closes a drop-down that is open over the card, as a click away from
/// it does, and otherwise the notch. The titles are one row, so Up and Down do nothing.
pub fn key_act(st: &FyState, titles: bool, key: u32, shift: bool) -> KeyAct {
    if key == ESC {
        let dropped = (st.section == CONTROLS && (st.picker || st.night)) || (st.section == WALLPAPER && st.wall_menu.is_some());
        return if titles && dropped { KeyAct::CloseDropDown } else { KeyAct::Close };
    }
    if !titles {
        return KeyAct::Nothing;
    }
    let n = SECTIONS.len();
    let at = st.focus.unwrap_or(st.section).min(n - 1);
    let (back, on) = ((at + n - 1) % n, (at + 1) % n);
    match key {
        LEFT => KeyAct::Focus(back),
        RIGHT => KeyAct::Focus(on),
        TAB => KeyAct::Focus(if shift { back } else { on }),
        HOME => KeyAct::Focus(0),
        END => KeyAct::Focus(n - 1),
        ENTER | KP_ENTER | SPACE => KeyAct::Open(at),
        _ => KeyAct::Nothing,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Voice {
    #[default]
    Idle,
    /// Recording a question, this many seconds so far.
    Listening(u64),
    /// The recording is with the assistant; what it heard once the words are known (empty before).
    Thinking(String),
}

/// One app that is playing sound, with its own volume.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppVol {
    pub id: u32,
    pub name: String,
    pub percent: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The first reading has been done (before that the card has nothing true to say).
    pub ready: bool,
    /// The slower readings (networks, Bluetooth, outputs, Night light) have been done too.
    pub slow_ready: bool,
    /// The main output's volume in percent, and whether it is muted.
    pub master: Option<(u32, bool)>,
    pub apps: Vec<AppVol>,
    /// Wi-Fi: None without an adapter, else (radio on, name of the network joined).
    pub wifi: Option<(bool, String)>,
    /// Bluetooth: None without an adapter, else (powered, name of a connected device).
    pub bt: Option<(bool, String)>,
    /// The screen's warm tint (Night light) is on.
    pub night: bool,
    /// Sound outputs as (name, description), and the one in use.
    pub sinks: Vec<(String, String)>,
    pub default_sink: String,
}

/// Everything the notch draws from, kept in the panel's model.
#[derive(Default)]
pub struct FyData {
    pub snap: Snapshot,
    pub voice: Voice,
    /// What is playing, and its cover, ready to draw.
    pub media: Option<Media>,
    pub art: Counted<Option<Pixmap>>,
    /// The pictures on offer (the built-in folders', then my own folders'), the page of them shown, and their small pictures.
    pub walls: Counted<Vec<PathBuf>>,
    /// What each of them is called (yggdrasil_conf::wallfacts::name).
    pub wall_names: Vec<String>,
    pub wall_page: usize,
    /// The page is still the one of the wallpaper there is: nobody has turned it since the card opened.
    pub wall_page_goes: bool,
    /// Those of my folders that are not there.
    pub wall_gone: Vec<PathBuf>,
    pub thumbs: Thumbs,
    /// The picture that is the wallpaper now (marked among the thumbnails).
    pub wall_current: Option<PathBuf>,
    /// My own folders and the slideshow (wallpapers.conf).
    pub wall_conf: wallpapers::Settings,
    /// The Stats section: its readings, which list of apps it shows, and the speed test.
    pub stats: crate::stats::StatsSnap,
    pub top_ram: bool,
    /// Whether Task Manager is installed (asked as the notch opens).
    pub task_manager: bool,
    pub speed: Arc<Mutex<crate::stats::Speed>>,
    /// Today's reminders.
    pub reminders: crate::reminders::Reminders,
    /// Night light's settings, as the Controls show them (yggdrasil_conf::nightlight keeps them in nightlight.conf).
    pub night: nightlight::Settings,
    /// What quick settings reads besides the snapshot (the Windows-style layout).
    pub quick: crate::quick::QSnap,
}

// ---------------------------------------------------------------- parsing

/// `wpctl get-volume` prints "Volume: 0.45" or "Volume: 0.45 [MUTED]".
pub fn parse_wpctl(s: &str) -> Option<(u32, bool)> {
    let v: f32 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.0).round() as u32, s.contains("MUTED")))
}

/// `pactl -f json list sink-inputs`: the apps playing sound.
pub fn parse_sink_inputs(json: &str) -> Vec<AppVol> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(json) else { return vec![] };
    list.iter()
        .filter_map(|i| {
            let id = i.get("index")?.as_u64()? as u32;
            let props = i.get("properties")?;
            let name = ["application.name", "media.name"]
                .iter()
                .find_map(|k| props.get(k).and_then(|v| v.as_str()))
                .unwrap_or("Sound")
                .to_string();
            let vol = i.get("volume")?.as_object()?.values().next()?.get("value_percent")?.as_str()?;
            Some(AppVol { id, name, percent: vol.trim_end_matches('%').parse().ok()? })
        })
        .collect()
}

/// The sound outputs from `pactl -f json list sinks`, as (name, description).
pub fn parse_sinks(json: &str) -> Vec<(String, String)> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(json) else { return vec![] };
    list.iter()
        .filter_map(|i| {
            let name = i.get("name")?.as_str()?.to_string();
            let desc = i.get("description").and_then(|d| d.as_str()).unwrap_or(&name).to_string();
            Some((name, desc))
        })
        .collect()
}

/// Wi-Fi from `nmcli radio wifi`, `nmcli -t -f TYPE device` and `nmcli -t -f NAME,TYPE connection show --active`.
pub fn parse_wifi(radio: &str, devices: &str, active: &str) -> Option<(bool, String)> {
    if !devices.lines().any(|l| l.trim() == "wifi") {
        return None;
    }
    let name = active.lines().find_map(|l| l.strip_suffix(":802-11-wireless")).unwrap_or("").replace("\\:", ":");
    Some((radio.trim() == "enabled", name))
}

/// "Device AA:BB:CC Headphones" -> "Headphones" (the first connected device).
pub fn parse_connected_name(devices: &str) -> String {
    devices.lines().next().map(|l| l.splitn(3, ' ').nth(2).unwrap_or("").trim().to_string()).unwrap_or_default()
}

/// (busy, total) jiffies from the first line of /proc/stat.
pub fn parse_cpu_stat(stat: &str) -> Option<(u64, u64)> {
    let nums: Vec<u64> = stat.lines().next()?.split_whitespace().skip(1).filter_map(|n| n.parse().ok()).collect();
    if nums.len() < 5 {
        return None;
    }
    let total: u64 = nums.iter().take(8).sum();
    Some((total - nums[3] - nums[4], total))
}

/// (used, total) in MiB from /proc/meminfo.
pub fn parse_meminfo(m: &str) -> Option<(u64, u64)> {
    let kb = |k: &str| m.lines().find(|l| l.starts_with(k))?.split_whitespace().nth(1)?.parse::<u64>().ok();
    let total = kb("MemTotal:")?;
    Some(((total - kb("MemAvailable:")?) / 1024, total / 1024))
}

/// `text` in lines of at most `max` pixels, `most` of them: broken between words where it can be, a word longer than a line where
/// the line ends; its own line breaks stay, but for those around it. With more than that "…" ends the last line. Whether there is.
pub fn wrap(font: &paint::Face, size: f32, text: &str, max: f32, most: usize) -> (Vec<String>, bool) {
    let mut lines = vec![];
    let mut rest = text.trim();
    while !rest.is_empty() && lines.len() < most {
        let (line, after) = first_line(font, size, rest, max);
        lines.push(line.to_string());
        rest = after;
    }
    if let Some(last) = lines.last_mut().filter(|_| !rest.is_empty()) {
        // (behind a full stop it would look like four dots)
        *last = fit(font, size, &format!("{}…", last.trim_end_matches(['.', ',', ':', ';'])), max);
    }
    (lines, !rest.is_empty())
}

/// In place of the cover of a song that has none: a tile with two notes on it.
pub fn no_cover(pix: &mut Pixmap, s: f32, icons: &mut Icons, (x, y, w, h): (f32, f32, f32, f32), ground: Rgba, ink: Rgba) {
    paint::fill_rounded(pix, x * s, y * s, w * s, h * s, 8.0 * s, ground);
    crate::quick::icon(pix, s, icons, "audio-x-generic-symbolic", (x + w / 2.0, y + h / 2.0), 26.0, ink);
}

/// The first line of `text`, and what comes after it.
fn first_line<'a>(font: &paint::Face, size: f32, text: &'a str, max: f32) -> (&'a str, &'a str) {
    // where a line may end: at any space but those that hold words together
    let space = |c: char| c != '\n' && c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}');
    let text = text.trim_start_matches(space);
    let mut width = paint::Width::new(font, size);
    let (mut word, mut letter) = (0, 0);
    for (i, c) in text.char_indices() {
        if c == '\n' {
            return (text[..i].trim_end(), &text[i + 1..]);
        }
        if space(c) {
            word = i;
        } else if !on_letter(c) {
            letter = i;
        }
        // (a space at the end may hang over it; a line has a letter, however little room there is)
        if width.push(c) > max && !space(c) && i > 0 {
            let end = [word, letter, i].into_iter().find(|e| *e > 0).unwrap_or(i);
            return (text[..end].trim_end(), text[end..].trim_start_matches(space));
        }
    }
    (text, "")
}

/// Whether `c` stands on the letter before it, as an accent does: no line begins with it.
fn on_letter(c: char) -> bool {
    // the standard library has the table: it escapes what cannot be shown by itself
    !c.is_ascii() && c.escape_debug().len() > 1
}

// ---------------------------------------------------------------- reading

fn out(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Reads what the notch shows while `active` is set, into `shared`: volumes every second; networks, Bluetooth, outputs and
/// Night light (slower, and several programs) every third.
pub fn spawn_poller(active: Arc<AtomicBool>, shared: Arc<Mutex<Snapshot>>) {
    std::thread::spawn(move || {
        let mut snap = Snapshot::default();
        let mut round = 0u32;
        while active.load(Ordering::Relaxed) {
            snap.master = parse_wpctl(&out("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]));
            snap.apps = parse_sink_inputs(&out("pactl", &["-f", "json", "list", "sink-inputs"]));
            crate::quick::fixture_snapshot(&mut snap);
            snap.ready = true;
            if let Ok(mut g) = shared.lock() {
                *g = snap.clone();
            }
            if round.is_multiple_of(3) {
                snap.wifi = parse_wifi(
                    &out("nmcli", &["radio", "wifi"]),
                    &out("nmcli", &["-t", "-f", "TYPE", "device"]),
                    &out("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"]),
                );
                snap.bt = {
                    let show = out("timeout", &["2", "bluetoothctl", "show"]);
                    match crate::status::parse_bt(&show, "") {
                        crate::status::Bt::Missing => None,
                        crate::status::Bt::Off => Some((false, String::new())),
                        _ => Some((true, parse_connected_name(&out("timeout", &["2", "bluetoothctl", "devices", "Connected"])))),
                    }
                };
                snap.night = nightlight::is_on();
                snap.sinks = parse_sinks(&out("pactl", &["-f", "json", "list", "sinks"]));
                snap.default_sink = out("pactl", &["get-default-sink"]).trim().to_string();
                crate::quick::fixture_snapshot(&mut snap);
                snap.slow_ready = true;
                if let Ok(mut g) = shared.lock() {
                    *g = snap.clone();
                }
            }
            round += 1;
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

// ---------------------------------------------------------------- pictures

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// A picture file drawn to fill `w` x `h` (cropped to fit) with round corners; None if it will not load.
pub fn load_image(path: &str, w: u32, h: u32, radius: f32) -> Option<Pixmap> {
    // Drawn several times larger and then averaged down: a cover shrunk straight to 58 px loses its thin lines
    // (frames, small print, hairline strokes), which looked like the picture was cut off.
    let k = if w.max(h) <= 160 { 6 } else { 2 };
    load_image_k(path, w, h, radius, k)
}

/// A picture scaled to fill the whole of a screen (cropped to fit), drawn once at that size: for a wallpaper of a kind that
/// wallpaper.rs does not read itself.
pub fn load_cover(path: &str, w: u32, h: u32) -> Option<Pixmap> {
    load_image_k(path, w, h, 0.0, 1)
}

fn load_image_k(path: &str, w: u32, h: u32, radius: f32, k: u32) -> Option<Pixmap> {
    let (bw, bh) = (w * k, h * k);
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='{bw}' height='{bh}'><image width='{bw}' height='{bh}' preserveAspectRatio='xMidYMid slice' xlink:href=\"{}\"/></svg>",
        xml(path)
    );
    let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default()).ok()?;
    let mut big = Pixmap::new(bw, bh)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut big.as_mut());
    // an unreadable picture leaves it empty
    if !big.data().iter().any(|b| *b != 0) {
        return None;
    }
    let mut pm = Pixmap::new(w, h)?;
    average_down(&big, &mut pm, k);
    round_corners(&mut pm, radius);
    Some(pm)
}

/// Each pixel of `dst` is the average of the k x k block of `src` behind it (premultiplied, so edges stay right).
pub fn average_down(src: &Pixmap, dst: &mut Pixmap, k: u32) {
    let (sw, dw, dh) = (src.width() as usize, dst.width() as usize, dst.height() as usize);
    let k = k as usize;
    let s = src.data();
    let d = dst.data_mut();
    for y in 0..dh {
        for x in 0..dw {
            let mut acc = [0u32; 4];
            for yy in 0..k {
                let row = ((y * k + yy) * sw + x * k) * 4;
                for xx in 0..k {
                    for c in 0..4 {
                        acc[c] += s[row + xx * 4 + c] as u32;
                    }
                }
            }
            let n = (k * k) as u32;
            for c in 0..4 {
                d[(y * dw + x) * 4 + c] = (acc[c] / n) as u8;
            }
        }
    }
}

/// Fade the corners to transparent along a circle of `radius` (about a pixel of smoothing).
pub fn round_corners(pm: &mut Pixmap, radius: f32) {
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let r = radius.min(w.min(h) / 2.0);
    if r <= 0.0 {
        return;
    }
    let stride = pm.width() as usize;
    let rows = pm.height() as usize;
    let data = pm.data_mut();
    for y in 0..rows {
        for x in 0..stride {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = if px < r {
                r
            } else if px > w - r {
                w - r
            } else {
                continue;
            };
            let cy = if py < r {
                r
            } else if py > h - r {
                h - r
            } else {
                continue;
            };
            let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let cover = (r - dist + 0.5).clamp(0.0, 1.0);
            if cover < 1.0 {
                for c in 0..4 {
                    let i = (y * stride + x) * 4 + c;
                    data[i] = (data[i] as f32 * cover) as u8;
                }
            }
        }
    }
}

/// The wallpapers' small pictures, made in the background as a page of them is shown (that page and the next), so a folder of
/// hundreds of pictures costs no more than the pages looked at. At most `THUMBS_KEPT` are kept.
#[derive(Default)]
pub struct Thumbs {
    pub ready: Arc<Mutex<HashMap<PathBuf, Pixmap>>>,
    asked: HashSet<PathBuf>,
    /// The size they are made at, in pixels (the screen's scale changes it).
    size: (u32, u32),
}

const THUMBS_KEPT: usize = 48;

impl Thumbs {
    /// Which of these are there to be drawn, and how big: one made for the scale before may come after all were let go.
    pub fn there(&self, of: &[PathBuf]) -> Vec<Option<(u32, u32)>> {
        self.ready.lock().map(|g| of.iter().map(|p| g.get(p).map(|t| (t.width(), t.height()))).collect()).unwrap_or_default()
    }

    /// Makes the small pictures of `want` that are not made or being made yet, at `size`, in a thread of their own that ends when
    /// they are done. The rest are let go once more than THUMBS_KEPT are kept.
    pub fn ask(&mut self, want: &[PathBuf], size: (u32, u32)) {
        if size != self.size {
            self.size = size;
            self.asked.clear();
            if let Ok(mut g) = self.ready.lock() {
                g.clear();
            }
        }
        if self.asked.len() > THUMBS_KEPT {
            self.asked.retain(|p| want.contains(p));
            if let Ok(mut g) = self.ready.lock() {
                g.retain(|p, _| want.contains(p));
            }
        }
        let todo: Vec<PathBuf> = want.iter().filter(|p| !self.asked.contains(*p)).cloned().collect();
        if todo.is_empty() {
            return;
        }
        self.asked.extend(todo.iter().cloned());
        let into = self.ready.clone();
        std::thread::spawn(move || {
            for p in todo {
                if let Some(pm) = crate::wallpaper::small(&p, size, 6.0 * size.1 as f32 / 56.0) {
                    if let Ok(mut g) = into.lock() {
                        g.insert(p, pm);
                    }
                }
            }
        });
    }
}

/// The pictures of the page shown and of the next (whose small pictures are made ahead).
pub fn wall_pages_shown(walls: &[PathBuf], page: usize) -> Vec<PathBuf> {
    walls.iter().skip(page * WALL_PAGE).take(2 * WALL_PAGE).cloned().collect()
}

/// The page the picture `current` is on (the section opens there), or the first.
pub fn page_of(walls: &[PathBuf], current: Option<&Path>) -> usize {
    current.and_then(|c| walls.iter().position(|p| p == c)).map(|i| i / WALL_PAGE).unwrap_or(0)
}

/// Asks the desktop's file chooser (the FileChooser portal: in Yggdrasil it is Minos) for a folder, in the background, and adds
/// it to my own folders; the panel takes it up from the settings file as it is written.
pub fn add_folder() {
    std::thread::spawn(|| match pick_folder() {
        Some(dir) => {
            let was = wallpapers::Settings::load();
            let mut c = was.clone();
            if c.add_folder(&dir) {
                if let Err(e) = c.save(&was) {
                    eprintln!("yggdrasil-panel: the folder of wallpapers was not kept: {e}");
                }
            }
        }
        None => eprintln!("yggdrasil-panel: no folder was chosen (or the desktop's file chooser could not be reached)"),
    });
}

fn pick_folder() -> Option<PathBuf> {
    use zbus::zvariant::{OwnedValue, Value};
    let conn = crate::bus::session().and_then(|b| b.build()).ok()?;
    let token = format!("yggdrasil_panel_wallpapers_{}", std::process::id());
    let sender = conn.unique_name()?.trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let proxy = zbus::blocking::Proxy::new(&conn, "org.freedesktop.portal.Desktop", request, "org.freedesktop.portal.Request").ok()?;
    let mut answers = proxy.receive_signal("Response").ok()?;
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("directory", Value::from(true));
    opts.insert("accept_label", Value::from("Add"));
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.FileChooser"),
        "OpenFile",
        &("", "Add a folder of wallpapers", opts),
    )
    .ok()?;
    let msg = answers.next()?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().ok()?;
    if code != 0 {
        return None;
    }
    let uris: Vec<String> = results.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok())?;
    uris.first().and_then(|u| crate::notify::file_path(u)).map(PathBuf::from)
}

// ---------------------------------------------------------------- the assistant's voice (an `assistant` integration)

/// Where a recorded question is kept until the assistant has heard it: private to this user, and gone after.
fn voice_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join("yggdrasil-voice");
    std::fs::create_dir_all(&d).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    }
    Some(d)
}

fn quiet(mut c: Command) {
    started::start(c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()));
}

/// The node properties of the voice-input recording. Heimdall's private microphone knows Sarina's voice input by
/// `heimdall.private-mic.exempt`: on LykanOS, with its "Sarina's voice input uses the real microphone" switch on, this one
/// stream records the real microphone; everywhere else (Labyrinth OS always) the property is ignored and it records the
/// private microphone like every app.
pub const RECORD_PROPS: &str = r#"{ heimdall.private-mic.exempt = "sarina-voice" node.description = "Sarina voice input" }"#;

/// pw-record's arguments for a voice question written to `path` (mono, 16 kHz, 16-bit: what speech tools want).
pub fn record_args(path: &std::path::Path) -> Vec<std::ffi::OsString> {
    let mut v: Vec<std::ffi::OsString> =
        ["--rate", "16000", "--channels", "1", "--format", "s16", "--properties", RECORD_PROPS].iter().map(Into::into).collect();
    v.push(path.as_os_str().to_owned());
    v
}

/// Starts recording the microphone (mono, 16 kHz, what speech tools want) to a new file.
pub fn start_recording() -> Result<(Child, PathBuf), String> {
    let dir = voice_dir().ok_or("Couldn't create a private folder for the recording.")?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = dir.join(format!("ask-{stamp}.wav"));
    let mut record = Command::new("pw-record");
    record.args(record_args(&path)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let child =
        hears_sigint(&mut record).spawn().map_err(|_| "Recording needs PipeWire (pw-record), which isn't installed.".to_string())?;
    // the assistant may wake its model while the question is being said, so the answer does not wait for it
    if let Some(w) = crate::assistant::get().and_then(|a| a.warm()) {
        quiet(w);
    }
    Ok((child, path))
}

/// The program hears SIGINT even when the panel was started without: a shell that puts a program in the background may leave SIGINT
/// ignored, every child inherits that, and `stop_recording` would ask in vain.
fn hears_sigint(c: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: signal(2) is one of the calls allowed between fork and exec
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        })
    }
}

/// How long pw-record gets to finish the file. The panel waits for it, so it is short.
const FINISH: std::time::Duration = std::time::Duration::from_secs(1);

/// Ends the recording cleanly (pw-record finishes the file on SIGINT), or by force when it does not end: it must neither go on
/// recording unseen nor hold up the panel.
pub fn stop_recording(child: &mut Child) {
    let _ = rustix::process::kill_process(rustix::process::Pid::from_child(child), rustix::process::Signal::INT);
    let asked = std::time::Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if asked.elapsed() >= FINISH {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// What is said aloud for a reply: the answer without the `Heard: "..."` line the card shows above it.
pub fn spoken_part(reply: &str) -> String {
    let mut lines = reply.lines();
    let first = lines.clone().next().unwrap_or("");
    if first.starts_with("Heard: ") {
        lines.next();
    }
    lines.collect::<Vec<_>>().join("\n").trim().to_string()
}

/// Says the answer aloud with the assistant's voice, in the background. No voice just means silence.
pub fn speak(text: &str) {
    let Some(mut c) = crate::assistant::get().and_then(|a| a.speak()) else { return };
    if text.is_empty() {
        return;
    }
    let text = text.to_string();
    std::thread::spawn(move || {
        use std::io::Write;
        if let Ok(mut c) = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            if let Some(mut si) = c.stdin.take() {
                let _ = si.write_all(text.as_bytes());
            }
            let _ = c.wait();
        }
    });
}

/// Stops whatever the assistant is saying.
pub fn stop_speaking() {
    if let Some(mut c) = crate::assistant::get().and_then(|a| a.speak()) {
        c.arg("--stop");
        quiet(c);
    }
}

/// Her voice saying an answer sentence by sentence as it is written: `labyrinth-sarina-speak --lines` reads each line as it arrives
/// and says it; closing its input ends the answer (it finishes what it has). `--stop` from stop_speaking() ends it at once.
pub struct Speaker {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
}

impl Speaker {
    pub fn start() -> Option<Speaker> {
        let mut c = crate::assistant::get().and_then(|a| a.speak())?;
        c.arg("--lines");
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
        let stdin = child.stdin.take();
        Some(Speaker { child, stdin })
    }

    /// One sentence to say next.
    pub fn say(&mut self, line: &str) {
        use std::io::Write;
        if let Some(si) = self.stdin.as_mut() {
            let _ = si.write_all(line.trim().as_bytes()).and_then(|_| si.write_all(b"\n")).and_then(|_| si.flush());
        }
    }

    /// The answer is complete: the voice finishes what it has and ends.
    pub fn end(mut self) {
        drop(self.stdin.take());
        started::leave(self.child);
    }
}

/// Gives the recording to the assistant and reports its reply or why there is none. Each sentence of the answer is passed on as it
/// arrives (`say`), so it can be spoken while the rest is still being written.
pub fn ask_assistant(
    wav: PathBuf,
    conversation: Option<String>,
    heard: calloop::channel::Sender<String>,
    say: calloop::channel::Sender<String>,
    done: calloop::channel::Sender<Result<String, String>>,
) {
    std::thread::spawn(move || {
        let r = run_ask(&wav, conversation.as_deref(), &heard, &say);
        let _ = std::fs::remove_file(&wav); // the question is not kept
        let _ = done.send(r);
    });
}

/// Runs the assistant's `ask` program, passing on its first line (`Heard: "..."`) as soon as it is printed, so the card can show
/// what was understood while the answer is still being worked on. A conversation's turns share YGGDRASIL_CONVERSATION.
fn run_ask(
    wav: &Path,
    conversation: Option<&str>,
    heard: &calloop::channel::Sender<String>,
    say: &calloop::channel::Sender<String>,
) -> Result<String, String> {
    let name = crate::assistant::name();
    let a = crate::assistant::get().ok_or_else(|| "No assistant is installed.".to_string())?;
    let mut cmd = a.ask(wav);
    if let Some(id) = conversation {
        cmd.env("YGGDRASIL_CONVERSATION", id);
    }
    answer_of(cmd, name, heard, say)
}

/// Whether the `ask` program says that there was nothing to understand: silence, or the assistant's own voice. (Labyrinth's
/// said "I did not catch" before 2027.)
pub fn unheard(line: &str) -> bool {
    line.starts_with("I didn't catch that") || line.starts_with("I did not catch that")
}

/// The answer of an `ask` program, each line of it handed to `say` as soon as it is written; or why there is none, without the
/// line that says what was heard.
fn answer_of(
    mut cmd: Command,
    name: &str,
    heard: &calloop::channel::Sender<String>,
    say: &calloop::channel::Sender<String>,
) -> Result<String, String> {
    use std::io::{BufRead, BufReader};
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| format!("{name} isn't installed correctly. Its program is missing."))?;
    let mut text = String::new();
    // "I didn't catch that" begins an answer, too: said only once it is known to be one
    let mut held: Vec<String> = vec![];
    if let Some(out) = child.stdout.take() {
        for (i, line) in BufReader::new(out).lines().map_while(Result::ok).enumerate() {
            if i == 0 {
                if let Some(h) = line.strip_prefix("Heard: ") {
                    let _ = heard.send(h.to_string());
                }
            } else if !line.trim().is_empty() {
                held.push(line.trim().to_string());
                if !unheard(line.trim()) {
                    held.drain(..).for_each(|l| _ = say.send(l));
                }
            }
            text.push_str(&line);
            text.push('\n');
        }
    }
    let status = child.wait().map_err(|_| format!("{name} couldn't answer."))?;
    let text = text.trim().to_string();
    if status.success() {
        held.drain(..).for_each(|l| _ = say.send(l));
        return Ok(text);
    }
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        use std::io::Read;
        let _ = e.read_to_string(&mut err);
    }
    let text = spoken_part(&text);
    let msg = if text.is_empty() { err.trim().to_string() } else { text };
    Err(if msg.is_empty() { format!("{name} couldn't answer.") } else { msg })
}

// ---------------------------------------------------------------- acting

#[derive(Clone, Debug, PartialEq)]
pub enum Slider {
    Master,
    App(u32),
    /// Night light's temperature.
    Night,
    /// The built-in screen's brightness (quick settings).
    Brightness,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FAct {
    Prev,
    PlayPause,
    Next,
    /// A volume slider: the click's place along `rect` gives the level.
    Slide(Slider),
    Start(StartAct),
    /// Something in the notification list (shared with the right-hand pane).
    Notif(crate::notify::NAct),
    Wall(PathBuf),
    /// The wallpaper page: -1 back, +1 on.
    WallPage(i32),
    /// The slideshow on or off.
    Slideshow,
    /// Opens or closes one of the Wallpaper section's drop-downs.
    WallMenu(WallMenu),
    /// A click on the card away from the open drop-down closes it.
    WallMenuClose,
    /// The slideshow's time, in minutes.
    Every(u32),
    /// Asks for a folder of my own with the desktop's file chooser.
    AddFolder,
    RemoveFolder(PathBuf),
    /// The slideshow takes a folder's pictures or leaves them out (None: the built-in pictures).
    InSlideshow(Option<PathBuf>),
    /// Open the full notch from the small card.
    Expand,
    /// The Controls tiles.
    Wifi,
    WifiMore,
    Bt,
    BtMore,
    /// Mute or unmute the sound output.
    Mute,
    /// Show or hide the list of outputs and app volumes.
    Picker,
    Night,
    /// Opens or closes Night light's settings.
    NightMore,
    /// A click on the card away from the open drop-down closes it.
    NightClose,
    /// Opens Settings > Displays, where the rest of Night light's settings are.
    NightSettings,
    Dark,
    Sink(String),
    /// Opens or closes the volume's mixer.
    Mixer,
    /// A click away from the open list of outputs just closes it.
    PickerClose,
    /// Stats: show the apps using the most RAM instead of CPU, or the other way.
    TopToggle,
    SpeedTest,
    /// Stats: opens Task Manager and closes the notch.
    TaskManager,
    /// Today: something of the reminders.
    Remind(crate::reminders::Act),
    /// The Windows-style layout's quick settings (quick.rs).
    Quick(crate::quick::QAct),
}

#[derive(Clone, Debug)]
pub struct FHit {
    pub rect: (f32, f32, f32, f32),
    pub act: FAct,
}

/// Dark or light, the way Settings > Appearance does it (Yggdrasil's colour scheme and GTK colours, by ygg-theme, in the accent already chosen).
pub fn set_dark(dark: bool) {
    std::thread::spawn(move || {
        let _ = Command::new("ygg-theme").args(["apply", if dark { "--dark" } else { "--light" }]).status();
        let _ = Command::new("liki-minos-icon").args(["-", if dark { "dark" } else { "light" }]).status();
        if yggdrasil_conf::appearance::load().accent_follows_style() {
            let _ = Command::new("liki-build").arg("--rebuild").status();
        }
    });
}

/// Sets a volume from a slider. A drag moves the slider many times a second: one worker applies the newest position, one command at a
/// time, so the commands do not pile up and race each other (the slider felt sluggish while dozens of wpctl ran at once).
pub fn set_volume(target: &Slider, percent: u32) {
    static WORKER: std::sync::OnceLock<std::sync::mpsc::Sender<(Slider, u32)>> = std::sync::OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(Slider, u32)>();
        std::thread::spawn(move || {
            while let Ok(mut job) = rx.recv() {
                // only the newest position of each slider matters
                let mut latest: Vec<(Slider, u32)> = vec![];
                loop {
                    match latest.iter_mut().find(|(s, _)| *s == job.0) {
                        Some(slot) => slot.1 = job.1,
                        None => latest.push(job),
                    }
                    match rx.try_recv() {
                        Ok(next) => job = next,
                        Err(_) => break,
                    }
                }
                for (target, p) in latest {
                    let p = p.min(100);
                    let _ = match target {
                        Slider::Master => Command::new("wpctl")
                            .args(["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{:.2}", p as f32 / 100.0)])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status(),
                        Slider::App(id) => Command::new("pactl")
                            .args(["set-sink-input-volume", &id.to_string(), &format!("{p}%")])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status(),
                        Slider::Brightness => Command::new("yggdrasil-mediakey")
                            .args(["brightness-set", &p.to_string()])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status(),
                        Slider::Night => continue,
                    };
                }
            }
        });
        tx
    });
    let _ = tx.send((target.clone(), percent));
}

// ---------------------------------------------------------------- drawing

/// Dim text (with high contrast `paint::HC_DIM`).
pub fn dim() -> Rgba {
    paint::hc_or(tones::night().dim, paint::HC_DIM)
}
/// Faint lines and tracks (with high contrast `paint::HC_LINE`, lines at 3:1).
fn faint() -> Rgba {
    paint::hc_or(tones::night().line, paint::HC_LINE)
}

/// Whether there is anything to show: the small card only appears when something is playing.
pub fn visible(m: &Model, st: &FyState) -> bool {
    st.open || m.fylgja.media.is_some()
}

/// Whether the section titles are showing in the bar: the full notch is open.
pub fn titles(st: &FyState) -> bool {
    st.open
}

const NOTIFS_H: f32 = 372.0;
/// Where the reminders begin in Today.
const REMINDERS: f32 = 152.0;

/// How big the notification list is in its card on a surface `h` high: on a small screen with large text the card ends where the
/// screen does.
pub fn notifs_size(h: f32) -> (f32, f32) {
    (400.0, NOTIFS_H.min(h) - 22.0)
}

/// The card's size in logical pixels for what it is showing.
pub fn card_size(m: &Model, st: &FyState) -> (f32, f32) {
    if st.open {
        return match st.section {
            0 => (440.0, controls_height(m, st)),
            TODAY => (440.0, REMINDERS + 14.0 + crate::reminders::height(&m.fylgja.reminders)),
            STATS => (crate::stats::CARD_W, crate::stats::card_h(m)),
            NOTIFS => (440.0, NOTIFS_H),
            WALLPAPER => (440.0, wallpaper_height(m, st)),
            _ => (440.0, 192.0),
        };
    }
    (380.0, 96.0)
}

/// The card's place; `slide` is 0 when it is tucked up out of sight and 1 when it hangs fully down.
pub fn card_rect(screen_w: f32, size: (f32, f32), slide: f32) -> (f32, f32, f32, f32) {
    ((screen_w - size.0) / 2.0, -size.1 * (1.0 - slide), size.0, size.1)
}

/// How far an open or close has got after `ms`, eased so it slows as it arrives; at once with reduce motion (Settings >
/// Accessibility), so a slide under way when it is turned on ends there.
pub fn ease(ms: u128) -> f32 {
    if paint::reduce_motion() {
        return 1.0;
    }
    let t = (ms as f32 / SLIDE_MS as f32).clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
}

pub const SLIDE_MS: u128 = 170;

/// `text` when it fits in `max` pixels, else as much of it as does with "…" after it.
pub fn fit(font: &paint::Face, size: f32, text: &str, max: f32) -> String {
    let mut width = paint::Width::new(font, size);
    let mut end = 0;
    for (i, c) in text.char_indices() {
        if !on_letter(c) && width.with('…') <= max {
            end = i;
        }
        if width.push(c) > max {
            return format!("{}…", &text[..end]);
        }
    }
    text.to_string()
}

fn slider(pix: &mut Pixmap, s: f32, x: f32, cy: f32, w: f32, percent: u32, c: Rgba) {
    paint::fill_rounded(pix, x * s, (cy - 3.0) * s, w * s, 6.0 * s, 3.0 * s, faint());
    let fill = w * percent.min(100) as f32 / 100.0;
    if fill > 1.0 {
        paint::fill_rounded(pix, x * s, (cy - 3.0) * s, fill * s, 6.0 * s, 3.0 * s, c);
    }
}

pub fn over(p: (f32, f32), r: (f32, f32, f32, f32)) -> bool {
    paint::over(p, r)
}

/// A round-cornered button with a symbolic icon; a hit is added for it.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
fn icon_button(
    pix: &mut Pixmap,
    s: f32,
    icons: &mut Icons,
    hits: &mut Vec<FHit>,
    pointer: (f32, f32),
    rect: (f32, f32, f32, f32),
    icon: &str,
    act: FAct,
) {
    if over(pointer, rect) {
        paint::fill_rounded(pix, rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s, 10.0 * s, tones::white(28));
    }
    let px = (20.0 * s) as u32;
    if let Some(ic) = icons.get_tinted(icon, px, WHITE) {
        paint::draw_pixmap(pix, ic, ((rect.0 + (rect.2 - 20.0) / 2.0) * s) as i32, ((rect.1 + (rect.3 - 20.0) / 2.0) * s) as i32);
    }
    hits.push(FHit { rect, act });
}

#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
fn media_buttons(pix: &mut Pixmap, s: f32, icons: &mut Icons, hits: &mut Vec<FHit>, pointer: (f32, f32), x: f32, y: f32, playing: bool) {
    let play = if playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" };
    for (i, (icon, act)) in
        [("media-skip-backward-symbolic", FAct::Prev), (play, FAct::PlayPause), ("media-skip-forward-symbolic", FAct::Next)]
            .into_iter()
            .enumerate()
    {
        icon_button(pix, s, icons, hits, pointer, (x + 36.0 * i as f32, y, 34.0, 34.0), icon, act);
    }
}

/// One tile of the Controls grid: a round icon, a label and a line under it; lit when on. A tile may
/// have a chevron at its right with an action of its own.
#[allow(clippy::too_many_arguments)]
fn tile(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    icons: &mut Icons,
    hits: &mut Vec<FHit>,
    pointer: (f32, f32),
    rect: (f32, f32, f32, f32),
    on: bool,
    icon: &str,
    label: &str,
    sub: &str,
    act: FAct,
    more: Option<FAct>,
) {
    let hot = over(pointer, rect);
    // high contrast: an accent bright enough to read with black or white on it, and every tile outlined
    let hc = paint::high_contrast();
    let fill = match (on, hot) {
        (true, true) if hc => paint::night_accent(255),
        (true, true) => paint::lighter(paint::night_accent(255), 16),
        (true, false) => paint::night_accent(255),
        (false, true) => paint::hc_or(tones::night().tile_lit, paint::HC_HOVER),
        (false, false) => paint::hc_or(tones::night().tile, paint::HC_TILE),
    };
    paint::fill_rounded(pix, rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s, 14.0 * s, fill);
    let (x, y, w, h) = rect;
    if hc {
        let line = if on && hot { paint::HC_TEXT } else { paint::HC_LINE };
        paint::stroke_rounded(pix, (x + 0.5) * s, (y + 0.5) * s, (w - 1.0) * s, (h - 1.0) * s, 14.0 * s, s, line);
    }
    let ink = if on { paint::on_night_accent() } else { WHITE };
    let chev = if more.is_some() { 26.0 } else { 0.0 };
    paint::fill_circle(pix, (x + 24.0) * s, (y + h / 2.0) * s, 14.0 * s, tones::at(ink, if on { 40 } else { 20 }));
    crate::quick::icon(pix, s, icons, icon, (x + 24.0, y + h / 2.0), 16.0, ink);
    let room = (w - 46.0 - chev - 4.0) * s;
    paint::draw_text(pix, &fonts.bold, 12.0 * s, (x + 44.0) * s, (y + h / 2.0 - 7.0) * s, ink, &fit(&fonts.bold, 12.0 * s, label, room));
    paint::draw_text(
        pix,
        &fonts.regular,
        10.0 * s,
        (x + 44.0) * s,
        (y + h / 2.0 + 8.0) * s,
        match (on, hc) {
            (true, _) => ink,
            (false, _) => dim(),
        },
        &fit(&fonts.regular, 10.0 * s, sub, room),
    );
    match more {
        Some(m) => {
            hits.push(FHit { rect: (x, y, w - chev, h), act });
            let c = (x + w - chev, y, chev, h);
            paint::fill_rounded(
                pix,
                (c.0) * s,
                (y + 10.0) * s,
                1.0 * s,
                (h - 20.0) * s,
                0.5 * s,
                paint::hc_or(tones::at(ink, 40), paint::HC_LINE),
            );
            if let Some(ic) = icons.get_tinted("pan-down-symbolic", (14.0 * s) as u32, ink) {
                paint::draw_pixmap(pix, ic, ((c.0 + 6.0) * s) as i32, ((y + h / 2.0 - 7.0) * s) as i32);
            }
            hits.push(FHit { rect: c, act: m });
        }
        None => hits.push(FHit { rect, act }),
    }
}

/// How tall the Controls card is: shorter when nothing is playing, taller with the mixer open.
pub fn controls_height(m: &Model, st: &FyState) -> f32 {
    let snap = &m.fylgja.snap;
    let mixer = if st.mixer && !snap.apps.is_empty() { snap.apps.len().min(4) as f32 * 26.0 + 8.0 } else { 0.0 };
    let media = if m.fylgja.media.is_some() { 116.0 } else { 0.0 };
    let base: f32 = 174.0 + media + mixer;
    // Night light's drop-down hangs from its tile over what is below; the card grows if it would reach past the bottom
    if st.night {
        base.max(NIGHT_TOP + NIGHT_H + 14.0)
    } else {
        base
    }
}

/// Night light's drop-down: its top below the card's top, and its height.
const NIGHT_TOP: f32 = 128.0;
const NIGHT_H: f32 = 108.0;

fn rgb((r, g, b): (u8, u8, u8)) -> Rgba {
    (r, g, b, 255)
}

/// 2100 as "2,100".
fn thousands(n: u32) -> String {
    if n >= 1000 {
        format!("{},{:03}", n / 1000, n % 1000)
    } else {
        n.to_string()
    }
}

// ---------------------------------------------------------------- the Wallpaper section

/// Where its parts are, below the card's top: the thumbnails, the row of buttons under them, and a drop-down's list.
const WALL_GRID: f32 = 16.0;
const WALL_ROW: f32 = 146.0;
const WALL_MENU: f32 = 178.0;
const MENU_ROW: f32 = 26.0;
/// The folders of my own the drop-down lists (Settings lists them all).
const FOLDERS_SHOWN: usize = 8;

fn wall_menu_rows(m: &Model, menu: WallMenu) -> usize {
    match menu {
        WallMenu::Every => wallpapers::EVERY.len(),
        // the built-in pictures, mine, and "Add a folder…"
        WallMenu::Folders => m.fylgja.wall_conf.folders.len().min(FOLDERS_SHOWN) + 2,
    }
}

/// The Wallpaper card's height: it grows while a drop-down hangs under its buttons.
pub fn wallpaper_height(m: &Model, st: &FyState) -> f32 {
    match st.wall_menu {
        Some(menu) => 192f32.max(WALL_MENU + wall_menu_rows(m, menu) as f32 * MENU_ROW + 10.0 + 14.0),
        None => 192.0,
    }
}

/// The `i`th thumbnail's place on a page (four to a row, two rows), for a card at `card`.
pub fn thumb_rect(card: (f32, f32, f32, f32), i: usize) -> (f32, f32, f32, f32) {
    let inner = card.2 - 40.0;
    let (tw, gap) = ((inner - 24.0) / 4.0, 8.0);
    let th = tw * 9.0 / 16.0;
    let (c, r) = (i % 4, i / 4);
    (card.0 + 20.0 + c as f32 * (tw + gap), card.1 + WALL_GRID + r as f32 * (th + gap), tw, th)
}

/// The slideshow's time on its button: "15 min", "1 hour", "1 day".
fn every_short(minutes: u32) -> String {
    match minutes {
        60 => "1 hour".into(),
        1440 => "1 day".into(),
        m => format!("{m} min"),
    }
}

/// A tick: the mark of what is chosen (the fonts have no tick mark), centred on (x, y), `r` across from the middle.
fn tick(pix: &mut Pixmap, s: f32, (x, y): (f32, f32), r: f32, c: Rgba) {
    let pts = [(x - r, y + 0.1 * r), (x - 0.3 * r, y + 0.75 * r), (x + r, y - 0.65 * r)];
    paint::stroke_lines(pix, &pts.map(|(px, py)| (px * s, py * s)), 0.32 * r * s, c);
}

/// A small chevron pointing down, centred on (x, y).
fn chevron(pix: &mut Pixmap, s: f32, (x, y): (f32, f32), c: Rgba) {
    let pts = [(x - 3.5, y - 1.5), (x, y + 2.0), (x + 3.5, y - 1.5)];
    paint::stroke_lines(pix, &pts.map(|(px, py)| (px * s, py * s)), 1.4 * s, c);
}

/// A button with a label and a chevron (its drop-down), lit while the pointer is on it or its list is open.
fn menu_button(pix: &mut Pixmap, s: f32, fonts: &Fonts, rect: (f32, f32, f32, f32), label: &str, lit: bool) {
    paint::fill_rounded(pix, rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s, 9.0 * s, tones::white(if lit { 34 } else { 16 }));
    paint::draw_text(pix, &fonts.regular, 11.5 * s, (rect.0 + 11.0) * s, (rect.1 + rect.3 / 2.0) * s, WHITE, label);
    chevron(pix, s, (rect.0 + rect.2 - 13.0, rect.1 + rect.3 / 2.0), dim());
}

/// Wallpaper: a page of thumbnails (the current wallpaper's outlined in the accent with a tick), and under them the slideshow's
/// switch and time, the folders the pictures come from, and the pages.
#[allow(clippy::too_many_arguments)]
fn paint_wallpaper(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    st: &FyState,
    card: (f32, f32, f32, f32),
    pointer: (f32, f32),
    fonts: &Fonts,
    hits: &mut Vec<FHit>,
) {
    let (cx, cy, cw, ch) = card;
    let (x0, inner) = (cx + 20.0, cw - 40.0);
    let d = &m.fylgja;
    let n = d.walls.len();
    let pages = n.div_ceil(WALL_PAGE).max(1);
    let page = d.wall_page.min(pages - 1);
    if n == 0 {
        let text = "No wallpapers found. Add a folder of your own.";
        let tw = paint::text_width(&fonts.regular, 13.0 * s, text);
        paint::draw_text(pix, &fonts.regular, 13.0 * s, (cx + cw / 2.0) * s - tw / 2.0, (cy + 74.0) * s, dim(), text);
    }
    let thumbs = d.thumbs.ready.lock().ok();
    for (i, p) in d.walls.iter().skip(page * WALL_PAGE).take(WALL_PAGE).enumerate() {
        let rect = thumb_rect(card, i);
        match thumbs.as_ref().and_then(|t| t.get(p)) {
            Some(pm) => paint::draw_pixmap(pix, pm, (rect.0 * s) as i32, (rect.1 * s) as i32),
            None => paint::fill_rounded(pix, rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s, 6.0 * s, tones::night().tile),
        }
        if d.wall_current.as_deref() == Some(p.as_path()) {
            // the wallpaper now: an outline in the accent just outside the picture, and a tick in its corner
            let o = 3.0;
            paint::stroke_rounded(
                pix,
                (rect.0 - o) * s,
                (rect.1 - o) * s,
                (rect.2 + 2.0 * o) * s,
                (rect.3 + 2.0 * o) * s,
                8.0 * s,
                2.5 * s,
                paint::night_accent(255),
            );
            let c = (rect.0 + rect.2 - 10.0, rect.1 + 10.0);
            paint::fill_circle(pix, c.0 * s, c.1 * s, 7.5 * s, paint::night_accent(255));
            tick(pix, s, c, 3.6, paint::on_night_accent());
        } else if over(pointer, rect) && st.wall_menu.is_none() {
            paint::stroke_rounded(pix, rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s, 6.0 * s, 2.0 * s, tones::white(150));
        }
        hits.push(FHit { rect, act: FAct::Wall(p.clone()) });
    }
    drop(thumbs);

    // the row of buttons: the slideshow (its switch, then its time), and on the right the folders and the pages
    let ry = cy + WALL_ROW;
    let on = d.wall_conf.slideshow;
    let track = (x0, ry + 5.0, 30.0, 16.0);
    paint::fill_rounded(
        pix,
        track.0 * s,
        track.1 * s,
        track.2 * s,
        track.3 * s,
        8.0 * s,
        if on { paint::night_accent(255) } else { tones::night().off },
    );
    let knob = if on { paint::on_night_accent() } else { WHITE };
    paint::fill_circle(pix, (track.0 + if on { 22.0 } else { 8.0 }) * s, (track.1 + 8.0) * s, 6.0 * s, knob);
    let label = "Slideshow";
    let lw = paint::text_width(&fonts.regular, 12.0 * s, label) / s;
    paint::draw_text(pix, &fonts.regular, 12.0 * s, (x0 + 38.0) * s, (ry + 13.0) * s, WHITE, label);
    hits.push(FHit { rect: (x0, ry, 38.0 + lw, 26.0), act: FAct::Slideshow });
    let mut every_x = x0 + 38.0 + lw + 10.0;
    if on {
        let text = every_short(d.wall_conf.every);
        let w = paint::text_width(&fonts.regular, 11.5 * s, &text) / s + 34.0;
        let rect = (every_x, ry, w, 26.0);
        menu_button(pix, s, fonts, rect, &text, st.wall_menu == Some(WallMenu::Every) || over(pointer, rect));
        hits.push(FHit { rect, act: FAct::WallMenu(WallMenu::Every) });
    } else {
        every_x = x0;
    }
    let mut right = x0 + inner;
    if pages > 1 {
        for (label, by) in [("›", 1), ("‹", -1)] {
            let rect = (right - 24.0, ry, 24.0, 26.0);
            let lw = paint::text_width(&fonts.bold, 16.0 * s, label);
            let c = if over(pointer, rect) { WHITE } else { dim() };
            paint::draw_text(pix, &fonts.bold, 16.0 * s, (rect.0 + 12.0) * s - lw / 2.0, (ry + 13.0) * s, c, label);
            hits.push(FHit { rect, act: FAct::WallPage(by) });
            right -= 26.0;
        }
        right -= 4.0;
    }
    let text = "Folders";
    let fw = paint::text_width(&fonts.regular, 11.5 * s, text) / s + 34.0;
    let folders = (right - fw, ry, fw, 26.0);
    menu_button(pix, s, fonts, folders, text, st.wall_menu == Some(WallMenu::Folders) || over(pointer, folders));
    hits.push(FHit { rect: folders, act: FAct::WallMenu(WallMenu::Folders) });

    // a drop-down under the buttons; a click elsewhere on the card closes it
    let Some(menu) = st.wall_menu else { return };
    hits.push(FHit { rect: (cx, cy, cw, ch), act: FAct::WallMenuClose });
    let rows = wall_menu_rows(m, menu);
    let lw = if menu == WallMenu::Folders { 290.0 } else { 190.0 };
    let lx = if menu == WallMenu::Folders { (folders.0 + folders.2 - lw).max(x0) } else { every_x };
    let (ly, lh) = (cy + WALL_MENU, rows as f32 * MENU_ROW + 10.0);
    paint::fill_rounded(pix, lx * s, ly * s, lw * s, lh * s, 12.0 * s, tones::night().menu);
    paint::stroke_rounded(pix, (lx + 0.5) * s, (ly + 0.5) * s, (lw - 1.0) * s, (lh - 1.0) * s, 12.0 * s, s, tones::white(36));
    let row = |i: usize| (lx + 5.0, ly + 5.0 + MENU_ROW * i as f32, lw - 10.0, MENU_ROW - 2.0);
    let text_at = |pix: &mut Pixmap, x: f32, r: (f32, f32, f32, f32), c: Rgba, text: &str| {
        let shown = fit(&fonts.regular, 11.5 * s, text, (r.0 + r.2 - x - 30.0) * s);
        paint::draw_text(pix, &fonts.regular, 11.5 * s, x * s, (r.1 + r.3 / 2.0) * s, c, &shown);
    };
    let hover = |pix: &mut Pixmap, r: (f32, f32, f32, f32), fill: Option<Rgba>| {
        if let Some(c) = fill.or_else(|| over(pointer, r).then_some(tones::white(24))) {
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, c);
        }
    };
    match menu {
        WallMenu::Every => {
            for (i, &every) in wallpapers::EVERY.iter().enumerate() {
                let r = row(i);
                hover(pix, r, (every == d.wall_conf.every).then(|| paint::night_accent(90)));
                text_at(pix, r.0 + 10.0, r, WHITE, &wallpapers::every_label(every));
                hits.push(FHit { rect: r, act: FAct::Every(every) });
            }
        }
        WallMenu::Folders => {
            // with the slideshow on, a box before each folder: whether the slideshow takes its pictures
            let mut folder_row = |pix: &mut Pixmap, i: usize, folder: Option<&PathBuf>, name: &str, there: bool| {
                let r = row(i);
                let removable = folder.is_some();
                let body = (r.0, r.1, r.2 - if removable { 28.0 } else { 0.0 }, r.3);
                hover(pix, body, None);
                let mut tx = r.0 + 10.0;
                if on {
                    let inside = d.wall_conf.in_slideshow(folder.map(PathBuf::as_path));
                    let b = (r.0 + 9.0, r.1 + r.3 / 2.0 - 7.0, 14.0, 14.0);
                    if inside {
                        paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 4.0 * s, paint::night_accent(255));
                        tick(pix, s, (b.0 + 7.0, b.1 + 7.0), 3.4, paint::on_night_accent());
                    } else {
                        paint::stroke_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 4.0 * s, 1.5 * s, dim());
                    }
                    hits.push(FHit { rect: body, act: FAct::InSlideshow(folder.cloned()) });
                    tx = r.0 + 32.0;
                }
                let name = if there { name.to_string() } else { format!("{name} (not found)") };
                text_at(pix, tx, body, if there { WHITE } else { dim() }, &name);
                if let Some(f) = folder {
                    let x = (r.0 + r.2 - 26.0, r.1, 26.0, r.3);
                    let c = if over(pointer, x) { WHITE } else { dim() };
                    let xw = paint::text_width(&fonts.regular, 14.0 * s, "×");
                    paint::draw_text(pix, &fonts.regular, 14.0 * s, (x.0 + 13.0) * s - xw / 2.0, (x.1 + x.3 / 2.0) * s, c, "×");
                    hits.push(FHit { rect: x, act: FAct::RemoveFolder(f.clone()) });
                }
            };
            folder_row(pix, 0, None, "Built-in pictures", true);
            for (i, f) in d.wall_conf.folders.iter().take(FOLDERS_SHOWN).enumerate() {
                folder_row(pix, i + 1, Some(f), &wallpapers::folder_label(f), !d.wall_gone.contains(f));
            }
            let r = row(rows - 1);
            hover(pix, r, None);
            text_at(pix, r.0 + if on { 32.0 } else { 10.0 }, r, WHITE, "Add a folder…");
            hits.push(FHit { rect: r, act: FAct::AddFolder });
        }
    }
}

/// Night light's drop-down under its tile: the temperature, on a slider painted in the colours it gives (warm at the left), and
/// a button to the rest of its settings in Settings > Displays.
#[allow(clippy::too_many_arguments)]
fn paint_night(pix: &mut Pixmap, s: f32, m: &Model, (x, y, w): (f32, f32, f32), pointer: (f32, f32), fonts: &Fonts, hits: &mut Vec<FHit>) {
    use nightlight::{MAX_TEMP, MIN_TEMP};
    let n = &m.fylgja.night;
    paint::fill_rounded(pix, x * s, y * s, w * s, NIGHT_H * s, 14.0 * s, tones::night().menu);
    paint::stroke_rounded(pix, (x + 0.5) * s, (y + 0.5) * s, (w - 1.0) * s, (NIGHT_H - 1.0) * s, 14.0 * s, s, tones::white(36));
    let (lx, iw) = (x + 14.0, w - 28.0);

    let cy = y + 22.0;
    paint::draw_text(pix, &fonts.bold, 12.0 * s, lx * s, cy * s, WHITE, "Temperature");
    let k = format!("{} K", thousands(n.temp));
    let kw = paint::text_width(&fonts.bold, 12.0 * s, &k);
    paint::draw_text(pix, &fonts.bold, 12.0 * s, (lx + iw) * s - kw, cy * s, WHITE, &k);

    let sy = y + 50.0;
    let slices = 48;
    for i in 0..slices {
        let sw = iw / slices as f32;
        let t = MIN_TEMP + (MAX_TEMP - MIN_TEMP) * i / (slices - 1);
        paint::fill_rounded(pix, (lx + sw * i as f32) * s, (sy - 4.0) * s, (sw + 0.5) * s, 8.0 * s, 0.0, rgb(nightlight::kelvin_rgb(t)));
    }
    let f = (n.temp.clamp(MIN_TEMP, MAX_TEMP) - MIN_TEMP) as f32 / (MAX_TEMP - MIN_TEMP) as f32;
    paint::fill_circle(pix, (lx + iw * f) * s, sy * s, 9.0 * s, WHITE);
    paint::fill_circle(pix, (lx + iw * f) * s, sy * s, 6.0 * s, rgb(nightlight::kelvin_rgb(n.temp)));
    hits.push(FHit { rect: (lx, sy - 12.0, iw, 24.0), act: FAct::Slide(Slider::Night) });

    let b = (lx, y + 70.0, iw, 26.0);
    paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 9.0 * s, tones::white(if over(pointer, b) { 34 } else { 16 }));
    let label = "Night light settings";
    let lw = paint::text_width(&fonts.regular, 11.5 * s, label);
    paint::draw_text(pix, &fonts.regular, 11.5 * s, (b.0 + b.2 / 2.0) * s - lw / 2.0, (b.1 + b.3 / 2.0) * s, WHITE, label);
    hits.push(FHit { rect: b, act: FAct::NightSettings });
}

fn clock(us: u64) -> String {
    format!("{}:{:02}", us / 60_000_000, us / 1_000_000 % 60)
}

/// Controls: Wi-Fi, Bluetooth, sound output, Night light, dark mode, the volume, and what is playing.
#[allow(clippy::too_many_arguments)]
fn paint_controls(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    st: &FyState,
    card: (f32, f32, f32, f32),
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
    hits: &mut Vec<FHit>,
) {
    let (cx, cy, cw, _ch) = card;
    let (x0, inner) = (cx + 20.0, cw - 40.0);
    let snap = &m.fylgja.snap;
    let y0 = cy + 22.0;
    let tw = (inner - 16.0) / 3.0;

    // row 1: Wi-Fi, Bluetooth, sound output
    let wait = !snap.slow_ready;
    let (wifi_on, wifi_sub) = match &snap.wifi {
        Some((true, name)) => (true, if name.is_empty() { "On".to_string() } else { name.clone() }),
        Some((false, _)) => (false, "Off".to_string()),
        None => (
            false,
            match m.status.net {
                crate::status::Net::Wired => "Wired".to_string(),
                crate::status::Net::Phone => "Phone tethering".to_string(),
                _ => "No adapter".to_string(),
            },
        ),
    };
    let wifi_sub = if wait { "…".to_string() } else { wifi_sub };
    tile(
        pix,
        s,
        fonts,
        icons,
        hits,
        pointer,
        (x0, y0, tw, 46.0),
        wifi_on,
        "network-wireless-symbolic",
        "Wi-Fi",
        &wifi_sub,
        FAct::Wifi,
        Some(FAct::WifiMore),
    );
    let (bt_on, bt_sub) = match &snap.bt {
        Some((true, name)) => (true, if name.is_empty() { "On".to_string() } else { name.clone() }),
        Some((false, _)) => (false, "Off".to_string()),
        None => (false, "No adapter".to_string()),
    };
    let bt_sub = if wait { "…".to_string() } else { bt_sub };
    tile(
        pix,
        s,
        fonts,
        icons,
        hits,
        pointer,
        (x0 + tw + 8.0, y0, tw, 46.0),
        bt_on,
        if bt_on { "bluetooth-active-symbolic" } else { "bluetooth-disabled-symbolic" },
        "Bluetooth",
        &bt_sub,
        FAct::Bt,
        Some(FAct::BtMore),
    );
    let muted = matches!(snap.master, Some((_, true)));
    let sink = if wait {
        "…".to_string()
    } else {
        snap.sinks.iter().find(|(n, _)| *n == snap.default_sink).map(|(_, d)| d.clone()).unwrap_or_else(|| "No output".to_string())
    };
    tile(
        pix,
        s,
        fonts,
        icons,
        hits,
        pointer,
        (x0 + 2.0 * (tw + 8.0), y0, tw, 46.0),
        !muted && snap.master.is_some() || st.picker,
        "audio-volume-high-symbolic",
        "Audio",
        &sink,
        FAct::Mute,
        if snap.sinks.is_empty() { None } else { Some(FAct::Picker) },
    );

    // row 2: Night light, dark mode, calm mode
    let n = &m.fylgja.night;
    let night_sub = match (wait, snap.night, n.schedule) {
        (true, ..) => "…".to_string(),
        (_, true, true) => format!("On until {}", nightlight::fmt_time(n.off)),
        (_, false, true) => format!("Off until {}", nightlight::fmt_time(n.on)),
        (_, on, false) => (if on { "On" } else { "Off" }).to_string(),
    };
    tile(
        pix,
        s,
        fonts,
        icons,
        hits,
        pointer,
        (x0, y0 + 54.0, tw, 46.0),
        snap.night,
        "night-light-symbolic",
        "Night light",
        &night_sub,
        FAct::Night,
        Some(FAct::NightMore),
    );
    tile(
        pix,
        s,
        fonts,
        icons,
        hits,
        pointer,
        (x0 + tw + 8.0, y0 + 54.0, tw, 46.0),
        m.dark,
        "weather-clear-night-symbolic",
        "Dark mode",
        if m.dark { "On" } else { "Off" },
        FAct::Dark,
        None,
    );
    use yggdrasil_conf::Calm;
    tile(
        pix,
        s,
        fonts,
        icons,
        hits,
        pointer,
        (x0 + 2.0 * (tw + 8.0), y0 + 54.0, tw, 46.0),
        m.conf.calm != Calm::Off,
        "calm-mode-symbolic",
        "Calm mode",
        match m.conf.calm {
            Calm::Off => "Off",
            Calm::On => "On",
            Calm::Saver => "Power saver",
        },
        FAct::Quick(crate::quick::QAct::Calm),
        None,
    );

    // the master volume, with a caret that drops down the mixer (only when an app is playing sound)
    let vy = y0 + 108.0;
    let vr = (x0, vy, inner, 30.0);
    paint::fill_rounded(pix, vr.0 * s, vr.1 * s, vr.2 * s, vr.3 * s, 15.0 * s, tones::night().tile);
    let pct = snap.master.map(|(p, _)| p).unwrap_or(0);
    let fillw = (inner * pct.min(100) as f32 / 100.0).max(30.0);
    if snap.master.is_some() {
        paint::fill_rounded(
            pix,
            vr.0 * s,
            vr.1 * s,
            fillw * s,
            vr.3 * s,
            15.0 * s,
            if muted { tones::night().muted } else { paint::night_accent(255) },
        );
    }
    let speaker = if muted { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" };
    let label = if snap.master.is_some() {
        format!("{pct}%")
    } else if snap.ready {
        "No sound output".to_string()
    } else {
        String::new()
    };
    let lw = paint::text_width(&fonts.bold, 12.0 * s, &label);
    let has_apps = !snap.apps.is_empty();
    let label_right = x0 + inner - if has_apps { 38.0 } else { 14.0 };
    let caret = (x0 + inner - 34.0, vy, 34.0, 30.0);
    if has_apps && over(pointer, caret) {
        paint::fill_rounded(pix, (caret.0 + 4.0) * s, (vy + 3.0) * s, 26.0 * s, 24.0 * s, 12.0 * s, tones::white(30));
    }
    let mut words = |pix: &mut Pixmap, ink: Rgba| {
        if let Some(ic) = icons.get_tinted(speaker, (16.0 * s) as u32, ink) {
            paint::draw_pixmap(pix, ic, ((x0 + 10.0) * s) as i32, ((vy + 7.0) * s) as i32);
        }
        paint::draw_text(pix, &fonts.bold, 11.0 * s, (x0 + 34.0) * s, (vy + 15.0) * s, ink, "Volume");
        paint::draw_text(pix, &fonts.bold, 12.0 * s, label_right * s - lw, (vy + 15.0) * s, ink, &label);
        let arrow = if st.mixer { "pan-up-symbolic" } else { "pan-down-symbolic" };
        if let Some(ic) = icons.get_tinted(arrow, (14.0 * s) as u32, ink).filter(|_| has_apps) {
            paint::draw_pixmap(pix, ic, ((caret.0 + 10.0) * s) as i32, ((vy + 8.0) * s) as i32);
        }
    };
    // on the volume's fill they are in the ink of the accent, beside it white: a word that the fill ends in has both
    let (bar, end) = ((vr.0 * s, vr.1 * s, vr.2 * s, vr.3 * s), (x0 + fillw) * s);
    if snap.master.is_some() && !muted && paint::on_night_accent() != WHITE {
        paint::beside(pix, bar, (bar.0, end), |pix| words(pix, paint::on_night_accent()));
        paint::beside(pix, bar, (end, bar.0 + bar.2), |pix| words(pix, WHITE));
    } else {
        words(pix, WHITE);
    }
    if snap.master.is_some() {
        // the whole bar is the slider: a click sets the level, and so does dragging along it
        hits.push(FHit { rect: (vr.0, vr.1, if has_apps { vr.2 - 38.0 } else { vr.2 }, vr.3), act: FAct::Slide(Slider::Master) });
    }
    if has_apps {
        hits.push(FHit { rect: caret, act: FAct::Mixer });
    }

    // the mixer: every app that is playing sound, each with its own volume
    let mut next = vy + 40.0;
    if st.mixer && has_apps {
        paint::fill_rounded(
            pix,
            x0 * s,
            (vy + 36.0) * s,
            inner * s,
            (snap.apps.len().min(4) as f32 * 26.0 + 4.0) * s,
            12.0 * s,
            tones::night().well,
        );
        for (i, a) in snap.apps.iter().take(4).enumerate() {
            let y = vy + 52.0 + 26.0 * i as f32;
            paint::draw_text(
                pix,
                &fonts.regular,
                11.5 * s,
                (x0 + 14.0) * s,
                y * s,
                WHITE,
                &fit(&fonts.regular, 11.5 * s, &a.name, 96.0 * s),
            );
            let (sx, sw) = (x0 + 120.0, inner - 120.0 - 56.0);
            slider(pix, s, sx, y, sw, a.percent, paint::accent_pale(0.40));
            let p = format!("{}%", a.percent);
            let pw = paint::text_width(&fonts.regular, 11.0 * s, &p);
            paint::draw_text(pix, &fonts.regular, 11.0 * s, (x0 + inner - 14.0) * s - pw, y * s, dim(), &p);
            hits.push(FHit { rect: (sx, y - 10.0, sw, 20.0), act: FAct::Slide(Slider::App(a.id)) });
        }
        next += snap.apps.len().min(4) as f32 * 26.0 + 8.0;
    }

    // what is playing (left out when nothing is)
    let (my, mh) = (next + 0.0, 106.0);
    if let Some(md) = &m.fylgja.media {
        paint::fill_rounded(pix, x0 * s, my * s, inner * s, mh * s, 14.0 * s, tones::night().well);
        paint::draw_text(
            pix,
            &fonts.regular,
            10.0 * s,
            (x0 + 14.0) * s,
            (my + 14.0) * s,
            dim(),
            &fit(&fonts.regular, 10.0 * s, &sink, 200.0 * s),
        );
        let art = (x0 + 14.0, my + 26.0, 58.0, 58.0);
        match &*m.fylgja.art {
            Some(a) => paint::draw_pixmap(pix, a, (art.0 * s) as i32, (art.1 * s) as i32),
            None => no_cover(pix, s, icons, art, tones::night().tile_lit, dim()),
        }
        let tx = x0 + 84.0;
        let room = (inner - 84.0 - 124.0) * s;
        let title = if md.title.is_empty() { "Playing".to_string() } else { fit(&fonts.bold, 14.0 * s, &md.title, room) };
        paint::draw_text(pix, &fonts.bold, 14.0 * s, tx * s, (my + 46.0) * s, WHITE, &title);
        paint::draw_text(pix, &fonts.regular, 11.0 * s, tx * s, (my + 64.0) * s, dim(), &fit(&fonts.regular, 11.0 * s, &md.artist, room));
        media_buttons(pix, s, icons, hits, pointer, x0 + inner - 120.0, my + 34.0, md.playing);
        if md.len_us > 0 {
            let (bx, bw, by) = (x0 + 14.0 + 40.0, inner - 28.0 - 80.0, my + mh - 12.0);
            paint::draw_text(pix, &fonts.regular, 10.0 * s, (x0 + 14.0) * s, by * s, dim(), &clock(md.pos_us));
            let end = clock(md.len_us);
            let ew = paint::text_width(&fonts.regular, 10.0 * s, &end);
            paint::draw_text(pix, &fonts.regular, 10.0 * s, (x0 + inner - 14.0) * s - ew, by * s, dim(), &end);
            slider(pix, s, bx, by, bw, ((md.pos_us as f32 / md.len_us as f32) * 100.0).min(100.0) as u32, paint::night_accent(255));
        }
    }

    // the list of outputs drops down from the Audio tile over whatever is below it
    if st.picker {
        hits.push(FHit { rect: (cx, cy, cw, 400.0), act: FAct::PickerClose });
        let rows = snap.sinks.len().clamp(1, 5) as f32;
        let (lw, lh) = (220.0, rows * 30.0 + 10.0);
        let lx = x0 + inner - lw;
        let ly = y0 + 50.0;
        paint::fill_rounded(pix, lx * s, ly * s, lw * s, lh * s, 12.0 * s, tones::night().menu);
        paint::stroke_rounded(pix, (lx + 0.5) * s, (ly + 0.5) * s, (lw - 1.0) * s, (lh - 1.0) * s, 12.0 * s, s, tones::white(36));
        if snap.sinks.is_empty() {
            paint::draw_text(pix, &fonts.regular, 11.5 * s, (lx + 14.0) * s, (ly + 22.0) * s, dim(), "No sound outputs found");
        }
        for (i, (name, desc)) in snap.sinks.iter().take(5).enumerate() {
            let rect = (lx + 5.0, ly + 5.0 + 30.0 * i as f32, lw - 10.0, 28.0);
            let current = *name == snap.default_sink;
            if current || over(pointer, rect) {
                paint::fill_rounded(
                    pix,
                    rect.0 * s,
                    rect.1 * s,
                    rect.2 * s,
                    rect.3 * s,
                    8.0 * s,
                    if current { paint::night_accent(90) } else { tones::white(24) },
                );
            }
            paint::draw_text(
                pix,
                &fonts.regular,
                11.5 * s,
                (rect.0 + 10.0) * s,
                (rect.1 + 14.0) * s,
                WHITE,
                &fit(&fonts.regular, 11.5 * s, desc, (rect.2 - 20.0) * s),
            );
            hits.push(FHit { rect, act: FAct::Sink(name.clone()) });
        }
    }

    // Night light's settings drop down from its tile over whatever is below it
    if st.night {
        hits.push(FHit { rect: card, act: FAct::NightClose });
        paint_night(pix, s, m, (x0, cy + NIGHT_TOP, (inner - 8.0) / 2.0), pointer, fonts, hits);
    }
}

/// What other threads put there for the notch, as it is at one moment. The key is taken before and after a drawing and has to have the
/// same both times: what comes in meanwhile is drawn the next time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meanwhile {
    /// Which of the small pictures are there, and how big.
    thumbs: Vec<Option<(u32, u32)>>,
    speed: String,
}

impl Meanwhile {
    pub fn at(m: &Model, st: &FyState, now: Instant) -> Meanwhile {
        let fy = &m.fylgja;
        match st.section {
            WALLPAPER if st.open => Meanwhile { thumbs: fy.thumbs.there(&wall_pages_shown(&fy.walls, fy.wall_page)), ..Default::default() },
            STATS if st.open => Meanwhile { speed: crate::stats::speed_words(m, now), ..Default::default() },
            _ => Meanwhile::default(),
        }
    }
}

/// What it is drawn from: the section that shows, and nothing of the others.
pub fn key(k: &mut Key, m: &Model, st: &FyState, slide: f32, now: &Moment, meanwhile: &Meanwhile) {
    let d = &m.fylgja;
    // (which title the keyboard is on is shown by the bar, and nothing shows that it stays)
    let FyState { section, open, pinned: _, picker, mixer, night, wall_menu, focus } = st;
    k.add(((section, open, picker, mixer, night, wall_menu), slide, &d.media, &d.art));
    if !st.open {
        return;
    }
    match st.section {
        0 => _ = k.add((&d.snap, &d.night, &m.status.net)),
        TODAY => {
            let r = &d.reminders;
            // (what it understands turns with the minute)
            let says = crate::reminders::words(r, m.now_secs, m.conf.clock_24h);
            k.add((&m.clock_secs, m.today, m.wins.iter().filter(|w| w.listed()).count()));
            k.add((&r.line, r.changes, r.on, r.page(), r.pages(), r.shown(), says, m.conf.clock_24h));
        }
        STATS => crate::stats::key(k, m, &meanwhile.speed, *focus == Some(TASKS)),
        NOTIFS => crate::notify::list_key(k, &m.notifs, now.secs),
        WALLPAPER => _ = k.add((&d.walls, d.wall_page, &d.wall_current, &d.wall_conf, (&meanwhile.thumbs, &d.wall_gone))),
        POWER => _ = k.add(m.hibernate),
        _ => {}
    }
}

/// Draws the notch and returns its card and what can be clicked, in logical pixels.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn paint(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    st: &FyState,
    slide: f32,
    pointer: (f32, f32),
    at: &Moment,
    fonts: &Fonts,
    icons: &mut Icons,
) -> ((f32, f32, f32, f32), Vec<FHit>) {
    pix.fill(paint::color((0, 0, 0, 0)));
    let w = pix.width() as f32 / s;
    if !visible(m, st) {
        return ((w / 2.0, 0.0, 0.0, 0.0), vec![]);
    }
    let mut size = card_size(m, st);
    let (_, list_h) = notifs_size(pix.height() as f32 / s);
    if st.open && st.section == NOTIFS {
        size.1 = list_h + 22.0;
    }
    let card = card_rect(w, size, slide);
    let (cx, cy, cw, ch) = card;
    // pure black, square at the top where it joins the bar, round at the bottom
    paint::fill_rounded(pix, cx * s, (cy - 20.0) * s, cw * s, (ch + 20.0) * s, 20.0 * s, tones::BLACK);
    let mut hits: Vec<FHit> = vec![];
    let pad = 20.0;
    let (x0, inner) = (cx + pad, cw - 2.0 * pad);
    let d = &m.fylgja;
    let centred = |pix: &mut Pixmap, font: &paint::Face, size: f32, y: f32, c: Rgba, text: &str| {
        let tw = paint::text_width(font, size * s, text);
        paint::draw_text(pix, font, size * s, (cx + cw / 2.0) * s - tw / 2.0, y * s, c, text);
    };

    // ---- the small card: what is playing
    if !st.open {
        if let Some(md) = &d.media {
            let mut tx = x0;
            if let Some(art) = &*d.art {
                paint::draw_pixmap(pix, art, (x0 * s) as i32, ((cy + 14.0) * s) as i32);
                tx = x0 + art.width() as f32 / s + 12.0;
            } else {
                paint::fill_rounded(pix, x0 * s, (cy + 14.0) * s, 58.0 * s, 58.0 * s, 8.0 * s, tones::night().tile);
                tx = tx.max(x0 + 70.0);
            }
            let room = (cx + cw - pad - 112.0) - tx;
            let title = if md.title.is_empty() { "Playing".to_string() } else { fit(&fonts.bold, 14.0 * s, &md.title, room * s) };
            paint::draw_text(pix, &fonts.bold, 14.0 * s, tx * s, (cy + 34.0) * s, WHITE, &title);
            paint::draw_text(
                pix,
                &fonts.regular,
                12.0 * s,
                tx * s,
                (cy + 54.0) * s,
                dim(),
                &fit(&fonts.regular, 12.0 * s, &md.artist, room * s),
            );
            media_buttons(pix, s, icons, &mut hits, pointer, cx + cw - pad - 108.0, cy + 26.0, md.playing);
            // a click anywhere else on the card opens the full notch
            hits.insert(0, FHit { rect: (cx, cy, cw, ch), act: FAct::Expand });
        }
        return (card, hits);
    }

    // ---- the full notch: the section's name, then the content, then the dots
    // (the section titles are drawn by the bar, in the black band above this card)
    let section = st.section;
    let top = cy + 22.0;

    match section {
        0 => paint_controls(pix, s, m, st, card, pointer, fonts, icons, &mut hits),
        TODAY => {
            let tw = paint::text_width(&fonts.bold, 34.0 * s, &m.clock_secs);
            paint::draw_text(pix, &fonts.bold, 34.0 * s, (cx + cw / 2.0) * s - tw / 2.0, (top + 36.0) * s, WHITE, &m.clock_secs);
            let (y, mo, dd) = m.today;
            centred(pix, &fonts.regular, 14.0, top + 78.0, dim(), &crate::calendar::full_date(y, mo, dd, false));
            let open = m.wins.iter().filter(|w| w.listed()).count();
            centred(pix, &fonts.regular, 12.5, top + 108.0, dim(), &format!("{open} window{} open", if open == 1 { "" } else { "s" }));
            let (now, at) = ((m.now_secs, m.conf.clock_24h), (x0, cy + REMINDERS, inner));
            crate::reminders::draw(pix, s, &d.reminders, now, at, pointer, fonts, &mut hits);
        }
        STATS => crate::stats::paint(pix, s, m, card, st.focus == Some(TASKS), pointer, at.at, fonts, icons, &mut hits),
        NOTIFS => {
            let area = (x0, cy + 14.0, inner, list_h);
            let now = at.secs;
            for (rect, act) in crate::notify::paint_list(pix, s, area, &m.notifs, &crate::notify::on_black(), pointer, now, fonts, icons) {
                hits.push(FHit { rect, act: FAct::Notif(act) });
            }
        }
        WALLPAPER => paint_wallpaper(pix, s, m, st, card, pointer, fonts, &mut hits),
        POWER => {
            let mut acts =
                vec![("system-lock-screen-symbolic", "Lock", PowerAct::Lock), ("system-suspend-symbolic", "Sleep", PowerAct::Sleep)];
            if m.hibernate {
                acts.push(("system-hibernate-symbolic", "Hibernate", PowerAct::Hibernate));
            }
            acts.push(("system-log-out-symbolic", "Log out", PowerAct::Logout));
            acts.push(("system-reboot-symbolic", "Restart", PowerAct::Restart));
            acts.push(("system-shutdown-symbolic", "Shut down", PowerAct::Shutdown));
            let cell = inner / acts.len() as f32;
            for (i, (icon, label, act)) in acts.into_iter().enumerate() {
                let rect = (x0 + cell * i as f32 + 3.0, top + 14.0, cell - 6.0, 84.0);
                paint::fill_rounded(
                    pix,
                    rect.0 * s,
                    rect.1 * s,
                    rect.2 * s,
                    rect.3 * s,
                    14.0 * s,
                    tones::white(if over(pointer, rect) { 34 } else { 14 }),
                );
                if let Some(ic) = icons.get_tinted(icon, (26.0 * s) as u32, WHITE) {
                    paint::draw_pixmap(pix, ic, ((rect.0 + (rect.2 - 26.0) / 2.0) * s) as i32, ((rect.1 + 16.0) * s) as i32);
                }
                let lw = paint::text_width(&fonts.regular, 11.5 * s, label);
                paint::draw_text(pix, &fonts.regular, 11.5 * s, (rect.0 + rect.2 / 2.0) * s - lw / 2.0, (rect.1 + 64.0) * s, dim(), label);
                hits.push(FHit { rect, act: FAct::Start(StartAct::Power(act)) });
            }
        }
        _ => {}
    }

    (card, hits)
}

/// A switch turned (Wi-Fi, Bluetooth) whose new state the system has not reported yet: until it does, or until `until`, the
/// card shows what was asked. Without this, a reading taken just before the click came in after it and flipped the switch
/// back, and a later reading flipped it again, so it looked as if it had switched itself off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wish {
    pub on: bool,
    pub until: std::time::Instant,
}

impl Wish {
    /// How long a wish is held at most: `nmcli radio wifi on` and `bluetoothctl power on` answer within a second or two.
    pub const HOLD: std::time::Duration = std::time::Duration::from_secs(8);

    pub fn new(on: bool, now: std::time::Instant) -> Self {
        Wish { on, until: now + Self::HOLD }
    }
}

/// Holds `wish` over a fresh reading `seen` (None: no adapter): a reading that agrees, or the time running out, ends the wish;
/// until then the reading shows the state asked for.
pub fn hold(wish: &mut Option<Wish>, seen: &mut Option<(bool, String)>, now: std::time::Instant) {
    let Some(w) = *wish else { return };
    match seen {
        Some(s) if s.0 == w.on => *wish = None,
        Some(s) if now < w.until => s.0 = w.on,
        _ => *wish = None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn with_reduce_motion_a_slide_is_over_at_once() {
        use yggdrasil_conf::PanelConf;
        // the first step of an open or close: nearly nothing, then at once all of it
        assert!(super::ease(0) < 0.01 && super::ease(super::SLIDE_MS / 2) < 1.0);
        crate::paint::set_access(&PanelConf { reduce_motion: true, ..PanelConf::default() });
        assert_eq!(super::ease(0), 1.0, "no slide: the card hangs fully down at its first frame");
        assert!(crate::paint::reduce_motion());
        crate::paint::set_access(&PanelConf::default());
        assert!(super::ease(0) < 0.01);
    }

    use super::*;

    /// The recording ends by SIGINT also when the panel was started without it, and by force when it does not listen: the panel
    /// waits for it on its only thread (YGG-655).
    #[test]
    fn a_recording_ends_when_it_is_told_to() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let mut c = Command::new("sleep");
        c.arg("60");
        // SAFETY: signal(2) is allowed between fork and exec
        unsafe {
            c.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_IGN);
                Ok(())
            })
        };
        let mut child = hears_sigint(&mut c).spawn().unwrap();
        stop_recording(&mut child);
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGINT), "asked, not ended by force");

        let mut c = Command::new("sh");
        let mut child = c.args(["-c", "trap '' INT; echo; exec sleep 60"]).stdout(Stdio::piped()).spawn().unwrap();
        std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut [0]).unwrap();
        let asked = std::time::Instant::now();
        stop_recording(&mut child);
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(asked.elapsed() < std::time::Duration::from_secs(20), "{:?}", asked.elapsed());
    }

    /// A reading from before the click does not turn the switch back; the one that agrees ends the wish; a wish the system
    /// never followed ends after its time, and the switch then shows the truth.
    #[test]
    fn a_turned_switch_keeps_its_state_until_the_system_agrees() {
        let t0 = std::time::Instant::now();
        let mut wish = Some(Wish::new(true, t0));
        let mut old = Some((false, String::new()));
        hold(&mut wish, &mut old, t0 + std::time::Duration::from_millis(300));
        assert_eq!(old.as_ref().map(|s| s.0), Some(true), "the stale reading shows what was asked");
        assert!(wish.is_some());
        let mut agrees = Some((true, "Home".to_string()));
        hold(&mut wish, &mut agrees, t0 + std::time::Duration::from_secs(1));
        assert_eq!(wish, None, "the system said so: nothing more to hold");
        // a radio that never came on: after the hold the reading is shown as it is
        let mut wish = Some(Wish::new(true, t0));
        let mut off = Some((false, String::new()));
        hold(&mut wish, &mut off, t0 + Wish::HOLD + std::time::Duration::from_millis(1));
        assert_eq!((wish, off.map(|s| s.0)), (None, Some(false)));
        // the adapter went away
        let mut wish = Some(Wish::new(false, t0));
        let mut gone = None;
        hold(&mut wish, &mut gone, t0);
        assert_eq!((wish, gone), (None, None));
        // no wish: the reading is left alone
        let mut none = None;
        let mut r = Some((false, String::new()));
        hold(&mut none, &mut r, t0);
        assert_eq!(r.map(|s| s.0), Some(false));
    }

    /// The keyboard in the open notch (YGG-215): the arrows move the focus along the titles without opening anything, from the
    /// open section when no focus is shown yet, wrapping at both ends; Enter and Space open the focused one; Escape closes a
    /// drop-down first, then the notch; the small card and the voice card take only Escape.
    #[test]
    fn the_arrows_move_between_sections_and_enter_opens_one() {
        let (left, right, up, down, tab, home, end, enter, space, esc) = (105, 106, 103, 108, 15, 102, 107, 28, 57, 1);
        let last = SECTIONS.len() - 1;
        let on = |section: usize, focus: Option<usize>| FyState { section, open: true, focus, ..Default::default() };
        assert_eq!(key_act(&on(1, None), true, right, false), KeyAct::Focus(2), "from the open section");
        assert_eq!(key_act(&on(1, None), true, left, false), KeyAct::Focus(0));
        assert_eq!(key_act(&on(1, Some(3)), true, right, false), KeyAct::Focus(4), "from the focus once it is shown");
        assert_eq!(key_act(&on(1, Some(3)), true, left, false), KeyAct::Focus(2));
        assert_eq!(key_act(&on(0, Some(last)), true, right, false), KeyAct::Focus(0), "the last wraps round to the first");
        assert_eq!(key_act(&on(0, None), true, left, false), KeyAct::Focus(last), "and the first back to the last");
        assert_eq!(key_act(&on(2, Some(4)), true, tab, false), KeyAct::Focus(5));
        assert_eq!(key_act(&on(2, Some(0)), true, tab, true), KeyAct::Focus(last), "Shift+Tab goes back");
        assert_eq!(key_act(&on(2, Some(4)), true, home, false), KeyAct::Focus(0));
        assert_eq!(key_act(&on(2, None), true, end, false), KeyAct::Focus(last));
        assert_eq!(key_act(&on(1, Some(3)), true, enter, false), KeyAct::Open(3));
        assert_eq!(key_act(&on(1, Some(4)), true, space, false), KeyAct::Open(4));
        assert_eq!(key_act(&on(1, Some(2)), true, 96, false), KeyAct::Open(2), "the keypad's Enter");
        assert_eq!(key_act(&on(1, None), true, enter, false), KeyAct::Open(1), "no focus shown: the open section");
        assert_eq!(key_act(&on(1, Some(3)), true, up, false), KeyAct::Nothing, "one row: Up and Down do nothing");
        assert_eq!(key_act(&on(1, Some(3)), true, down, false), KeyAct::Nothing);
        assert_eq!(key_act(&on(1, Some(3)), true, 30, false), KeyAct::Nothing, "a letter");
        // a focus left past the end (it cannot be, but it must not go out of the titles)
        assert_eq!(key_act(&on(0, Some(99)), true, right, false), KeyAct::Focus(0));
        // Escape: a drop-down over the card first, as a click away from it, then the notch
        assert_eq!(key_act(&on(0, None), true, esc, false), KeyAct::Close);
        let picker = FyState { picker: true, ..on(0, None) };
        assert_eq!(key_act(&picker, true, esc, false), KeyAct::CloseDropDown);
        let night = FyState { night: true, ..on(0, Some(2)) };
        assert_eq!(key_act(&night, true, esc, false), KeyAct::CloseDropDown);
        // the small card and the voice card have no titles to move along
        let small = FyState::default();
        assert_eq!(key_act(&small, false, right, false), KeyAct::Nothing);
        assert_eq!(key_act(&small, false, enter, false), KeyAct::Nothing);
        assert_eq!(key_act(&small, false, esc, false), KeyAct::Close);
        assert_eq!(key_act(&picker, false, esc, false), KeyAct::Close, "a drop-down not showing is not closed first");
        let elsewhere = FyState { section: 2, ..night };
        assert_eq!(key_act(&elsewhere, true, esc, false), KeyAct::Close, "the drop-downs show only on Controls");
    }

    #[test]
    fn the_spoken_part_drops_the_heard_line() {
        assert_eq!(spoken_part("Heard: \"what time is it\"\n\nIt is noon."), "It is noon.");
        assert_eq!(spoken_part("It is noon."), "It is noon.");
        assert_eq!(spoken_part("Heard: \"x\""), "");
    }

    /// LAB-293: when the assistant hears itself, its program first prints what it heard. The panel still has to see that nothing was
    /// understood (it listens once more), and must not say that line as if it were an answer.
    #[test]
    fn a_failed_answer_is_told_without_the_heard_line() {
        let ask = |script: &str| {
            let (heard, heard_rx) = calloop::channel::channel();
            let (say, say_rx) = calloop::channel::channel();
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            let got = answer_of(c, "Sarina", &heard, &say);
            (got, heard_rx.try_recv().ok(), std::iter::from_fn(|| say_rx.try_recv().ok()).collect::<Vec<_>>())
        };
        for words in ["I didn't catch that. It sounded like my own voice.", "I did not catch that: it sounded like my own voice."] {
            let (got, heard, said) = ask(&format!("printf '%s\\n' 'Heard: \"the sun is up\"' '' \"{words}\"; exit 1"));
            assert_eq!((got.clone(), heard.as_deref()), (Err(words.to_string()), Some("\"the sun is up\"")));
            assert!(unheard(&got.unwrap_err()) && said.is_empty(), "{said:?}");
        }
        let (got, _, said) = ask("echo 'Heard: \"hi\"'; echo; echo \"Sarina couldn't answer.\"; exit 1");
        assert_eq!((got, said), (Err("Sarina couldn't answer.".into()), vec!["Sarina couldn't answer.".to_string()]));
        assert_eq!(ask("echo 'Heard: \"hi\"'; echo; exit 1").0, Err("Sarina couldn't answer.".into()), "no reason given");
        assert_eq!(ask("echo broken >&2; exit 1").0, Err("broken".into()));
        let (got, _, said) = ask("echo 'Heard: \"hi\"'; echo; echo One.; echo Two.");
        assert_eq!((got, said), (Ok("Heard: \"hi\"\n\nOne.\nTwo.".into()), vec!["One.".to_string(), "Two.".into()]));
        // an answer that begins like it, or is nothing else, is said
        let (_, _, said) = ask("echo 'Heard: \"hm\"'; echo; echo \"I didn't catch that last part.\"; echo 'Which app?'");
        assert_eq!(said, ["I didn't catch that last part.", "Which app?"]);
        assert_eq!(ask("echo 'Heard: \"hm\"'; echo; echo \"I didn't catch that name.\"").2, ["I didn't catch that name."]);
    }

    /// The voice question's recording says it is Sarina's voice input (Heimdall's LykanOS-only exception reads it) and
    /// keeps speech tools' format; the file comes last.
    #[test]
    fn the_recording_names_itself_for_the_private_microphone() {
        let a = record_args(std::path::Path::new("/run/user/1000/v/ask-1.wav"));
        let s: Vec<&str> = a.iter().map(|x| x.to_str().unwrap()).collect();
        assert_eq!(&s[..6], ["--rate", "16000", "--channels", "1", "--format", "s16"]);
        let p = s.iter().position(|x| *x == "--properties").unwrap();
        assert!(s[p + 1].contains(r#"heimdall.private-mic.exempt = "sarina-voice""#));
        assert!(s[p + 1].starts_with('{') && s[p + 1].ends_with('}'));
        assert_eq!(s.last(), Some(&"/run/user/1000/v/ask-1.wav"));
    }

    #[test]
    fn volume_lines() {
        assert_eq!(parse_wpctl("Volume: 0.45\n"), Some((45, false)));
        assert_eq!(parse_wpctl("Volume: 1.00 [MUTED]\n"), Some((100, true)));
        assert_eq!(parse_wpctl(""), None);
    }

    #[test]
    fn apps_playing_sound() {
        let j = r#"[{"index":42,"volume":{"front-left":{"value":29491,"value_percent":"45%"},"front-right":{"value":29491,"value_percent":"45%"}},"properties":{"application.name":"Spotify","media.name":"Song"}}]"#;
        assert_eq!(parse_sink_inputs(j), vec![AppVol { id: 42, name: "Spotify".into(), percent: 45 }]);
        assert!(parse_sink_inputs("not json").is_empty());
    }

    #[test]
    fn a_place_in_a_song() {
        assert_eq!(clock(242_000_000), "4:02");
    }

    #[test]
    fn controls_readings() {
        let sinks =
            r#"[{"index":1,"name":"alsa_output.pci.analog","description":"Speakers"},{"name":"bluez_sink.X","description":"Headphones"}]"#;
        assert_eq!(
            parse_sinks(sinks),
            vec![("alsa_output.pci.analog".to_string(), "Speakers".to_string()), ("bluez_sink.X".to_string(), "Headphones".to_string())]
        );
        assert!(parse_sinks("").is_empty());
        assert_eq!(
            parse_wifi("enabled\n", "ethernet\nwifi\nloopback\n", "Wired connection 1:802-3-ethernet\nHome 5G:802-11-wireless\n"),
            Some((true, "Home 5G".to_string()))
        );
        assert_eq!(parse_wifi("disabled\n", "wifi\n", ""), Some((false, String::new())));
        assert_eq!(parse_wifi("enabled\n", "ethernet\nloopback\n", ""), None);
        assert_eq!(parse_connected_name("Device AA:BB:CC:DD:EE:FF WH-1000XM4\n"), "WH-1000XM4");
        assert_eq!(parse_connected_name(""), "");
    }

    #[test]
    fn load_numbers() {
        // user nice system idle iowait irq softirq steal
        let (busy, total) = parse_cpu_stat("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4 5\n").unwrap();
        assert_eq!((busy, total), (150, 1000));
        let mem = "MemTotal:       16384000 kB\nMemFree:  1 kB\nMemAvailable:    8192000 kB\n";
        assert_eq!(parse_meminfo(mem), Some((8000, 16000)));
    }

    fn model() -> Model {
        Model {
            apps: Default::default(),
            pinned: vec![],
            wins: vec![],
            dock: Default::default(),
            clock: String::new(),
            clock_secs: String::new(),
            date: String::new(),
            today: (2026, 12, 2),
            user: String::new(),
            notch_open: true,
            fylgja: Default::default(),
            notch_w: 440.0,
            notch_tab: Some(WALLPAPER),
            notch_focus: None,
            notifs: Default::default(),
            tray: Default::default(),
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf: Default::default(),
            dark: true,
            status: Default::default(),
            proton_vpn: false,
            trash_full: false,
            ask_lit: true,
        }
    }

    /// Three pictures with their thumbnails ready (each one colour), the second the wallpaper now.
    fn walls(m: &mut Model, size: (u32, u32)) {
        m.fylgja.walls = (0..3).map(|i| PathBuf::from(format!("/w/{i}.png"))).collect::<Vec<_>>().into();
        m.fylgja.wall_names = ["0", "Himeji", "Ine"].map(String::from).to_vec();
        m.fylgja.wall_current = Some(m.fylgja.walls[1].clone());
        let mut g = m.fylgja.thumbs.ready.lock().unwrap();
        for (p, c) in m.fylgja.walls.iter().zip([(200u8, 40u8, 40u8), (40, 200, 40), (40, 40, 200)]) {
            let mut pm = Pixmap::new(size.0, size.1).unwrap();
            pm.fill(paint::color((c.0, c.1, c.2, 255)));
            g.insert(p.clone(), pm);
        }
    }

    fn open_on_wallpaper() -> FyState {
        FyState { section: WALLPAPER, open: true, ..Default::default() }
    }

    /// The wallpaper now is marked among the thumbnails: an outline in the accent just outside it and a tick in its corner; the
    /// others have neither (YGG-214). The section opens on the page it is on.
    #[test]
    fn the_current_wallpaper_is_marked() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model();
        walls(&mut m, (94, 53));
        let mut pix = Pixmap::new(1200, 420).unwrap();
        let (card, hits) = paint(&mut pix, 1.0, &m, &open_on_wallpaper(), 1.0, (0.0, 0.0), &Moment::now(), &fonts, &mut icons);
        let at = |x: f32, y: f32| {
            let p = pix.pixel(x as u32, y as u32).unwrap().demultiply();
            (p.red(), p.green(), p.blue())
        };
        let (ar, ag, ab, _) = paint::night_accent(255);
        for (i, p) in m.fylgja.walls.iter().enumerate() {
            let r = thumb_rect(card, i);
            assert!(hits.iter().any(|h| h.rect == r && h.act == FAct::Wall(p.clone())), "each thumbnail can be clicked");
            // just above the middle of its top edge, and just left of its left edge
            let ring = [at(r.0 + r.2 / 2.0, r.1 - 3.0), at(r.0 - 3.0, r.1 + r.3 / 2.0)];
            // the tick's corner: the accent's circle round a tick in the colour on the accent
            let corner = at(r.0 + r.2 - 10.0 - 6.0, r.1 + 10.0);
            if i == 1 {
                assert!(ring.iter().all(|c| *c == (ar, ag, ab)), "the current one is outlined: {ring:?}");
                assert_eq!(corner, (ar, ag, ab), "and has the tick's circle");
            } else {
                assert!(ring.iter().all(|c| *c == (0, 0, 0)), "the others are not: {ring:?}");
                assert_ne!(corner, (ar, ag, ab));
            }
        }
        // the page the section opens on is the one with the current picture
        let many: Vec<PathBuf> = (0..20).map(|i| PathBuf::from(format!("/w/{i:02}.png"))).collect();
        assert_eq!(page_of(&many, Some(Path::new("/w/13.png"))), 1);
        assert_eq!(page_of(&many, Some(Path::new("/elsewhere.png"))), 0);
        assert_eq!(page_of(&many, None), 0);
        assert_eq!(wall_pages_shown(&many, 2).len(), 4, "the last page and no next");
    }

    /// The folders drop-down lists the built-in pictures, each folder of mine (one that is not there too, so it can be removed)
    /// and "Add a folder…"; with the slideshow on, a box for each says whether the slideshow takes its pictures. The list a
    /// folder adds is kept in the settings file, passed over while the folder is not there, and gone once it is removed.
    #[test]
    fn my_folders_are_listed_kept_and_removed() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let dir = std::env::temp_dir().join(format!("ygg-panel-walls-{}", std::process::id()));
        let mine = dir.join("Walls");
        let gone = dir.join("Unplugged");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(mine.join("sea.jpg"), b"x").unwrap();
        let mut m = model();
        walls(&mut m, (94, 53));
        let mut c = wallpapers::Settings::default();
        assert!(c.add_folder(&mine), "added");
        c.folders.push(gone.clone()); // added before, and its drive unplugged since
        let pics = wallpapers::pictures(&c);
        assert!(pics.contains(&mine.join("sea.jpg")), "its pictures are offered");
        assert!(!pics.iter().any(|p| p.starts_with(&gone)), "a folder not there is passed over, not an error");
        (m.fylgja.wall_conf, m.fylgja.wall_gone) = (c.clone(), vec![gone.clone()]);
        let mut st = FyState { wall_menu: Some(WallMenu::Folders), ..open_on_wallpaper() };
        let mut pix = Pixmap::new(1200, 520).unwrap();
        let (card, hits) = paint(&mut pix, 1.0, &m, &st, 1.0, (0.0, 0.0), &Moment::now(), &fonts, &mut icons);
        let acts: Vec<&FAct> = hits.iter().map(|h| &h.act).collect();
        assert!(acts.contains(&&FAct::RemoveFolder(mine.clone())) && acts.contains(&&FAct::RemoveFolder(gone.clone())));
        assert!(acts.contains(&&FAct::AddFolder));
        assert!(!acts.iter().any(|a| matches!(a, FAct::InSlideshow(_))), "no boxes while the slideshow is off");
        assert_eq!(card.3, wallpaper_height(&m, &st), "the card grows to hold the list");
        assert!(card.3 > 192.0);
        // with the slideshow on: a box for the built-in pictures and for each of mine
        m.fylgja.wall_conf.slideshow = true;
        let (_, hits) = paint(&mut pix, 1.0, &m, &st, 1.0, (0.0, 0.0), &Moment::now(), &fonts, &mut icons);
        let boxes = hits.iter().filter(|h| matches!(h.act, FAct::InSlideshow(_))).count();
        assert_eq!(boxes, 3);
        // the times drop-down: the five times, and a click away closes it
        st.wall_menu = Some(WallMenu::Every);
        let (_, hits) = paint(&mut pix, 1.0, &m, &st, 1.0, (0.0, 0.0), &Moment::now(), &fonts, &mut icons);
        let times: Vec<u32> = hits.iter().filter_map(|h| if let FAct::Every(e) = h.act { Some(e) } else { None }).collect();
        assert_eq!(times, wallpapers::EVERY);
        assert!(hits.iter().any(|h| h.act == FAct::WallMenuClose));
        assert_eq!(key_act(&st, true, 1, false), KeyAct::CloseDropDown, "Escape closes it first");
        // removed: its pictures are gone from the offer
        c.remove_folder(&mine);
        assert_eq!(c.folders, [gone]);
        assert!(!wallpapers::pictures(&c).contains(&mine.join("sea.jpg")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A screen reader hears the pictures of the page shown by name, the wallpaper now as "current", and can click one.
    #[test]
    fn a_reader_hears_which_wallpaper_is_current() {
        let mut m = model();
        walls(&mut m, (4, 4));
        let (update, actions) = crate::a11y::tree(&m, &[], None);
        let items: Vec<String> = update
            .nodes
            .iter()
            .filter(|(_, n)| n.description() == Some("Wallpaper"))
            .filter_map(|(_, n)| n.label().map(str::to_owned))
            .collect();
        assert_eq!(items, ["0", "Himeji, current", "Ine"], "each by what it is called");
        assert!(actions.values().any(|a| *a == crate::shell::Action::Wallpaper(PathBuf::from("/w/1.png"))));
        // the notch on another section: no such list
        m.notch_tab = Some(1);
        let (update, _) = crate::a11y::tree(&m, &[], None);
        assert!(!update.nodes.iter().any(|(_, n)| n.description() == Some("Wallpaper")));
    }

    /// YGG-673: Stats has a button for Task Manager when that is installed, and only then: along the bottom, inside the card, over
    /// nothing else that is clicked, and ringed while the keyboard is on it.
    #[test]
    fn stats_has_a_button_for_task_manager_when_that_is_installed() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model();
        (m.notch_tab, m.fylgja.stats.ready) = (Some(STATS), true);
        let mut draw = |m: &Model, focus: Option<usize>| {
            let mut pix = Pixmap::new(800, 500).unwrap();
            let st = FyState { section: STATS, open: true, focus, ..Default::default() };
            let (card, hits) = paint(&mut pix, 1.0, m, &st, 1.0, (0.0, 0.0), &Moment::now(), &fonts, &mut icons);
            (pix, card, hits)
        };
        let (_, without, hits) = draw(&m, None);
        assert!(!hits.iter().any(|h| h.act == FAct::TaskManager), "not installed");
        m.fylgja.task_manager = true;
        let (plain, card, hits) = draw(&m, None);
        let all: Vec<_> = hits.iter().filter(|h| h.act == FAct::TaskManager).map(|h| h.rect).collect();
        let [(x, y, w, h)] = all[..] else { panic!("one button: {all:?}") };
        assert!(card.3 > without.3 && x >= card.0 && x + w <= card.0 + card.2 && y + h <= card.1 + card.3, "{all:?} in {card:?}");
        for o in hits.iter().filter(|h| h.act != FAct::TaskManager) {
            assert!(o.rect.1 + o.rect.3 <= y, "{o:?} lies over {all:?}");
        }
        assert!(plain.data() == draw(&m, Some(STATS)).0.data(), "the title's ring is the bar's");
        assert!(plain.data() != draw(&m, Some(TASKS)).0.data(), "the keyboard on the button shows");
        let said = |m: &Model, focus: Option<usize>| {
            let (mut k, st) = (Key::new(), FyState { section: STATS, open: true, focus, ..Default::default() });
            key(&mut k, m, &st, 1.0, &Moment::now(), &Meanwhile::default());
            k.done()
        };
        assert!(said(&m, Some(TASKS)) != said(&m, None), "so it is drawn again");
    }

    /// Down goes from the titles to the button, Up and Tab back, Enter and Space press it; every other key does what it does on the
    /// title of Stats.
    #[test]
    fn the_keys_reach_the_button_in_stats() {
        let on = |focus: Option<usize>| FyState { section: STATS, open: true, focus, ..Default::default() };
        for title in [None, Some(STATS), Some(4)] {
            assert_eq!(stats_key(&on(title), DOWN, false), KeyAct::Focus(TASKS), "from {title:?}");
            for key in [ESC, TAB, ENTER, SPACE, HOME, END, LEFT, RIGHT, UP] {
                assert_eq!(stats_key(&on(title), key, false), key_act(&on(title), true, key, false), "{key} from {title:?}");
            }
        }
        for key in [ENTER, KP_ENTER, SPACE] {
            assert_eq!(stats_key(&on(Some(TASKS)), key, false), KeyAct::TaskManager);
        }
        for (key, shift) in [(UP, false), (TAB, false), (TAB, true)] {
            assert_eq!(stats_key(&on(Some(TASKS)), key, shift), KeyAct::Focus(STATS));
        }
        let rest = [(LEFT, KeyAct::Focus(1)), (RIGHT, KeyAct::Focus(3)), (HOME, KeyAct::Focus(0)), (END, KeyAct::Focus(5))];
        for (key, does) in rest.into_iter().chain([(ESC, KeyAct::Close), (DOWN, KeyAct::Nothing), (30, KeyAct::Nothing)]) {
            assert_eq!(stats_key(&on(Some(TASKS)), key, false), does, "{key}");
        }
    }

    /// Today's reminders: each has its place to click, and a reader hears the field, what the line means, and each of them.
    #[test]
    fn today_has_the_reminders_for_the_mouse_and_a_reader() {
        use crate::reminders::{Act, On, Reminders};
        let Some(fonts) = Fonts::load() else { return };
        let dir = std::env::temp_dir().join(format!("ygg-today-{}", std::process::id()));
        let mut m = model();
        m.now_secs = crate::clock::at((2026, 12, 2), 600);
        m.conf.clock_24h = true;
        let r = &mut m.fylgja.reminders;
        *r = Reminders::load(dir.join("reminders.json"));
        let st = FyState { open: true, section: TODAY, ..Default::default() };
        for i in 0..7 {
            r.line = format!("note {i} 1{i}:30");
            assert!(r.keep(m.now_secs, true));
        }
        (r.page, r.line, r.on) = (0, "tomorrow 15:00 dentist".into(), Some(On::Row(2)));
        m.notch_tab = Some(TODAY);
        for s in [1.0f32, 1.25, 2.0] {
            let mut pix = Pixmap::new((1000.0 * s) as u32, (700.0 * s) as u32).unwrap();
            let mut icons = Icons::new();
            let now = Moment { at: Instant::now(), secs: 0, minute: 0 };
            let (card, hits) = paint(&mut pix, s, &m, &st, 1.0, (0.0, 0.0), &now, &fonts, &mut icons);
            let bottom = card.1 + card.3;
            let all: Vec<&Act> = hits.iter().filter_map(|h| if let FAct::Remind(a) = &h.act { Some(a) } else { None }).collect();
            assert_eq!(all.len(), 2 + 2 * 5 + 2, "{all:?}");
            assert!(hits.iter().all(|h| h.rect.1 + h.rect.3 <= bottom - 6.0 && h.rect.0 + h.rect.2 <= card.0 + card.2), "{hits:?}");
        }
        let (tree, table) = crate::a11y::tree(&m, &[], None);
        let named = |name: &str| tree.nodes.iter().find(|(_, n)| n.label() == Some(name)).unwrap_or_else(|| panic!("no {name}"));
        let field = named("New reminder");
        assert_eq!((field.1.value(), field.1.description()), (Some("tomorrow 15:00 dentist"), Some("Tomorrow, 15:00: dentist")));
        assert_eq!(tree.focus, named("note 1, Today, 11:30").0);
        assert_eq!(table.get(&named("Remove note 3").0 .0), Some(&crate::shell::Action::Quick(FAct::Remind(Act::Remove(4)))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A screen reader finds the button while it shows, presses it, and is on it when the keyboard is.
    #[test]
    fn a_reader_reaches_the_button_in_stats() {
        let press = crate::shell::Action::Quick(FAct::TaskManager);
        let mut m = model();
        (m.fylgja.stats.ready, m.fylgja.task_manager, m.notch_focus) = (true, true, Some(TASKS));
        for (tab, installed, there) in
            [(Some(STATS), true, true), (Some(STATS), false, false), (Some(CONTROLS), true, false), (None, true, false)]
        {
            (m.notch_tab, m.fylgja.task_manager) = (tab, installed);
            let (update, actions) = crate::a11y::tree(&m, &[], None);
            let button = update.nodes.iter().find(|(_, n)| n.label() == Some("Open Task Manager")).map(|(id, _)| *id);
            assert_eq!(button.is_some(), there, "{tab:?}, installed {installed}");
            assert_eq!(button.and_then(|id| actions.get(&id.0)), there.then_some(&press));
            assert_eq!(button == Some(update.focus), there, "the focus");
            let listed = |id| update.nodes.iter().any(|(_, n)| n.children().contains(&id));
            assert!(button.is_none_or(listed), "it hangs in the tree");
        }
    }

    /// YGG-550: a text in lines no wider than their room: broken between words, a word longer than a line where the line ends, the
    /// text's own line breaks and empty lines kept, and nothing of it lost.
    #[test]
    fn a_text_is_broken_into_lines() {
        let Some(fonts) = Fonts::load() else { return };
        let (font, size, room) = (&fonts.regular, 12.0, 120.0);
        let lines = |text: &str, max: f32| wrap(font, size, text, max, usize::MAX).0;
        let within = |lines: &[String], max: f32| lines.iter().all(|l| paint::text_width(font, size, l) <= max);

        let said = "An update was cut short in the middle of lib32-mesa and zlib. Please do not restart before that is repaired.";
        let got = lines(said, room);
        assert!(got.len() > 3 && within(&got, room), "{got:?}");
        assert_eq!(got.join(" "), said, "between words");
        assert!(got.windows(2).all(|l| !within(&[format!("{} {}", l[0], l[1].split(' ').next().unwrap())], room)), "full lines: {got:?}");

        // the app's own breaks
        assert_eq!(lines("one\ntwo", room), ["one", "two"]);
        assert_eq!(lines("\n one \n\n\n two\n\n", room), ["one", "", "", "two"], "empty lines between, none around");
        assert!(lines("", room).is_empty() && lines("\n \n\n", room).is_empty(), "nothing but line breaks");

        // one long word, on a line of its own and as wide as the line is; Chinese has no spaces at all
        for word in ["https://example.org/".to_string() + &"abcdefghij".repeat(20), "\u{8a71}\u{984c}".repeat(60)] {
            let got = lines(&format!("See {word} now"), room);
            assert!(within(&got, room), "{got:?}");
            assert_eq!(got[0], "See");
            assert_eq!(got.concat(), format!("See{word} now"));
            let next = |i: usize| got[i].clone() + &got[i + 1][..got[i + 1].chars().next().unwrap().len_utf8()];
            assert!((1..got.len() - 2).all(|i| !within(&[next(i)], room)), "full lines: {got:?}");
        }

        // an accent stays on its letter, also a Thai one, which is as wide as a letter in a font without it; a no-break space holds what
        // is around it together
        for letters in ["e\u{301}a\u{308}\u{301}", "\u{e01}\u{e31}"] {
            let got = lines(&letters.repeat(60), room);
            assert!(got.len() > 2 && within(&got, room) && got.iter().all(|l| l.starts_with(['e', 'a', '\u{e01}'])), "{got:?}");
        }
        for room in (60..200).step_by(7) {
            let got = lines(&"100\u{a0}GB ".repeat(12), room as f32);
            assert!(got.len() > 1 && got.iter().all(|l| l.starts_with("100") && l.ends_with("GB")), "{room}: {got:?}");
        }

        // no room for a letter, or for all the accents on one: still a letter at a time, and it ends
        assert_eq!(lines("ab c", 1.0), ["a", "b", "c"]);
        assert_eq!(lines(&"\u{8a71}\u{301}".repeat(3), 1.0).concat(), "\u{8a71}\u{301}".repeat(3));

        // no more lines than asked for: "…" at the end of the last says that there is more
        let (three, more) = wrap(font, size, said, room, 3);
        assert!(more && three.len() == 3 && within(&three, room) && three[2].ends_with('…'), "{three:?}");
        assert_eq!(three[..2], lines(said, room)[..2]);
        assert_eq!(wrap(font, size, "one\ntwo", room, 2), (vec!["one".into(), "two".into()], false));
        assert_eq!(wrap(font, size, "one\n\ntwo", room, 1), (vec!["one…".into()], true), "more under it");
        assert_eq!(wrap(font, size, "One.\nTwo.", room, 1), (vec!["One…".into()], true), "three dots, not four");
        assert_eq!(wrap(font, size, "", room, 1), (vec![], false));
    }

    /// The most of a text that fits with "…" after it, and an accent not without its letter.
    #[test]
    fn a_text_too_long_is_cut_where_its_room_ends() {
        let Some(fonts) = Fonts::load() else { return };
        let (font, size) = (&fonts.regular, 12.0);
        let wide = |t: &str| paint::text_width(font, size, t);
        let accents = ['\u{301}', '\u{e31}'];
        for text in ["AVAVA Wave: To. LT", "e\u{301}e\u{301}e\u{301}e\u{301}", "\u{e01}\u{e31}\u{e01}\u{e31}", "\u{8a71}\u{984c}\u{8a71}"] {
            assert_eq!(fit(font, size, text, wide(text)), text, "just enough room");
            for room in (0..wide(text) as i32).map(|r| r as f32) {
                let got = fit(font, size, text, room);
                let kept = got.strip_suffix('…').unwrap_or_else(|| panic!("{got:?} in {room}"));
                assert!(text.starts_with(kept) && (kept.is_empty() || wide(&got) <= room), "{got:?} in {room}");
                let rest = &text[kept.len()..];
                assert!(!rest.starts_with(accents), "{got:?}: the accent of its last letter");
                let next = rest.char_indices().skip(1).find(|(_, c)| !accents.contains(c)).map_or(rest.len(), |(i, _)| i);
                assert!(next == rest.len() || wide(&format!("{kept}{}…", &rest[..next])) > room, "{got:?} in {room}: no more fits");
            }
        }
    }

    /// Words and signs on the accent are in the ink that reads on it, those beside it in white. (With high contrast the accent is a light
    /// one, and what stands on it black.)
    #[test]
    fn what_stands_on_the_accent_is_in_its_ink() {
        let Some(fonts) = Fonts::load() else { return };
        paint::set_access(&yggdrasil_conf::PanelConf { high_contrast: true, ..Default::default() });
        assert_eq!(paint::on_night_accent(), tones::BLACK);
        let mut icons = Icons::new();
        const S: f32 = 2.0;
        let mut draw = |m: &Model, section: usize| {
            let mut pix = Pixmap::new(1600, 1000).unwrap();
            let st = FyState { section, open: true, ..Default::default() };
            let (_, hits) = paint(&mut pix, S, m, &st, 1.0, (0.0, 0.0), &Moment::now(), &fonts, &mut icons);
            (pix, hits)
        };
        // how many pixels of a part are black, and how many white
        let inks = |pix: &Pixmap, (x, y, w, h): (f32, f32, f32, f32)| {
            let (mut black, mut white) = (0, 0);
            for (px, py) in
                ((y * S) as u32..((y + h) * S) as u32).flat_map(|py| ((x * S) as u32..((x + w) * S) as u32).map(move |px| (px, py)))
            {
                let c = pix.pixel(px, py).unwrap();
                black += u32::from(c.red().max(c.green()).max(c.blue()) < 12);
                white += u32::from(c.red().min(c.green()).min(c.blue()) > 230);
            }
            (black, white)
        };
        let place = |hits: &[FHit], act: &FAct| hits.iter().find(|h| h.act == *act).unwrap_or_else(|| panic!("no {act:?}")).rect;
        let mut m = model();
        (m.notch_tab, m.fylgja.snap.ready, m.fylgja.snap.slow_ready) = (None, true, true);

        // a switch, on and off: its word and its sign
        for on in [true, false] {
            m.dark = on;
            let (pix, hits) = draw(&m, CONTROLS);
            let (x, y, w, h) = place(&hits, &FAct::Dark);
            let (black, white) = inks(&pix, (x + 12.0, y + 6.0, w - 24.0, h - 12.0));
            assert!(if on { black > 20 && white == 0 } else { black == 0 && white > 20 }, "on {on}: {black} black, {white} white");
        }
        // the volume: "Volume" at its left, the level at its right
        for (level, muted, left_on, right_on) in
            [(70, false, true, false), (100, false, true, true), (70, true, false, false), (0, false, false, false)]
        {
            m.fylgja.snap.master = Some((level, muted));
            let (pix, hits) = draw(&m, CONTROLS);
            let (x, y, w, h) = place(&hits, &FAct::Slide(Slider::Master));
            for (part, on, what) in
                [((x + 34.0, y, 44.0, h), left_on, "its name"), ((x + w - 50.0, y + 4.0, 38.0, h - 8.0), right_on, "the level")]
            {
                let (black, white) = inks(&pix, part);
                assert!(
                    if on { black > 20 && white == 0 } else { black == 0 && white > 20 },
                    "{level} %, muted {muted}, {what}: {black} black, {white} white"
                );
            }
        }
        // the figures: which list of programs is shown, and the button of the speed test
        m.fylgja.stats.ready = true;
        for ram in [false, true] {
            m.fylgja.top_ram = ram;
            let (pix, hits) = draw(&m, 2);
            let (x, y, _, h) = place(&hits, &FAct::TopToggle);
            let lit = x + if ram { 35.0 } else { 0.0 };
            let (black, white) = inks(&pix, (lit + 7.0, y + 3.0, 21.0, h - 6.0));
            assert!(black > 5 && white == 0, "ram {ram}: {black} black, {white} white");
            let (x, y, w, h) = place(&hits, &FAct::SpeedTest);
            let (black, white) = inks(&pix, (x + 10.0, y + 4.0, w - 20.0, h - 8.0));
            assert!(black > 20 && white == 0, "the speed test: {black} black, {white} white");
        }
    }
}
