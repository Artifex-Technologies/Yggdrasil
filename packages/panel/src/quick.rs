//! The Windows-style layout's quick settings (YGG-20): the flyout the taskbar's status button opens, beside the taskbar on any
//! edge. Over it the card of what is playing (while something plays); in it the tiles (Wi-Fi and Bluetooth, each with a page of
//! its own behind its arrow, airplane mode, accessibility, energy saver, Night Light, dark mode; six to a page, more behind the
//! dots), the brightness and the volume (its arrow opens the Sound output page), and the battery and a way to Settings at its
//! foot. The Wi-Fi, Bluetooth and Sound output pages have a back arrow. Anything this computer does not have (no Wi-Fi or
//! Bluetooth adapter, no backlight, no radio switch, no power profiles, no battery) is left out, never greyed out.
//!
//! It draws Fylgja's Controls model (`fylgja::Snapshot`, read by Fylgja's poller while it is open) in Windows' arrangement and
//! answers with Fylgja's actions where they exist (`fylgja::FAct`); what only it has is `QAct`, and what only it reads is
//! `QSnap`, read by `spawn_poller` while it is open. Pure layout and drawing here; main.rs carries the actions out.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use resvg::tiny_skia::Pixmap;

use crate::drawn::Key;
use crate::fylgja::{FAct, FHit, Slider};
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::shell::Model;
use crate::tones;

pub type Rect = (f32, f32, f32, f32);

/// The flyout's width, and the room inside its edges.
pub const CARD_W: f32 = 360.0;
const PAD: f32 = 16.0;
/// A tile's button and the room under it for its name; three tiles to a row, two rows to a page.
const TILE_H: f32 = 48.0;
const TILE_ROW: f32 = TILE_H + 26.0;
const PER_PAGE: usize = 6;
const SLIDER_ROW: f32 = 44.0;
const FOOT_H: f32 = 48.0;
const HEAD_H: f32 = 52.0;
const ROW_H: f32 = 44.0;
/// The most rows a page lists.
const ROWS_SHOWN: usize = 7;
const MEDIA_H: f32 = 96.0;
const GAP: f32 = 8.0;

/// What the flyout shows: its main page or one of the three behind it, and which page of tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Main,
    Wifi,
    Bluetooth,
    Sound,
}

impl Page {
    fn code(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Debug, Default)]
pub struct QState {
    pub page: Page,
    pub tiles: usize,
}

/// What a click in the flyout does that Fylgja's Controls do not.
#[derive(Clone, Debug, PartialEq)]
pub enum QAct {
    Page(Page),
    /// Another page of tiles (the dots).
    Tiles(usize),
    Airplane,
    Accessibility,
    Saver,
    /// Calm mode: nothing moves as a decoration.
    Calm,
    /// The gear at its foot: Settings.
    Settings,
    MoreWifi,
    MoreBluetooth,
    MoreSound,
    /// Look for Wi-Fi networks again.
    Refresh,
    /// A Wi-Fi network by its name: join it.
    Network(String),
    /// A Bluetooth device by its address: connect or disconnect it.
    Device(String),
    /// Pair a new device (Settings > Bluetooth).
    AddDevice,
    /// The network or the sound output (by its name) that is in use already: a click does nothing, a reader reads it.
    InUse(Page, String),
}

/// A Wi-Fi network in reach.
#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    pub ssid: String,
    pub signal: u32,
    pub secure: bool,
    pub in_use: bool,
    /// Joined before: it joins again without asking.
    pub known: bool,
}

/// A paired Bluetooth device.
#[derive(Clone, Debug, PartialEq)]
pub struct Dev {
    pub mac: String,
    pub name: String,
    pub connected: bool,
}

/// What the flyout reads besides Fylgja's snapshot. None: this computer does not have it (hidden).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QSnap {
    /// The built-in screen's brightness in percent.
    pub brightness: Option<u32>,
    /// Every radio switched off (rfkill).
    pub airplane: Option<bool>,
    /// The power-saver profile in use (power-profiles-daemon).
    pub saver: Option<bool>,
    /// The networks in reach, while the Wi-Fi page is open.
    pub networks: Vec<Net>,
    /// The paired devices, while the Bluetooth page is open.
    pub devices: Vec<Dev>,
}

// ---------------------------------------------------------------- reading

/// `nmcli -t` splits fields with ':' and escapes a ':' or '\' inside one with '\': the first `n` fields and the rest, unescaped.
fn nmcli_fields(line: &str, n: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.last_mut().unwrap().push(next);
                }
            }
            ':' if out.len() < n => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// The networks from `nmcli -t -f IN-USE,SIGNAL,SECURITY,SSID device wifi list` and the known ones from `nmcli -t -f NAME,TYPE
/// connection show`: one entry a name (the strongest), hidden networks left out, the one in use first, then the strongest.
pub fn parse_networks(list: &str, known: &str) -> Vec<Net> {
    let known: Vec<String> =
        known.lines().map(|l| nmcli_fields(l, 2)).filter(|f| f.len() == 2 && f[1] == "802-11-wireless").map(|f| f[0].clone()).collect();
    let mut nets: Vec<Net> = vec![];
    for f in list.lines().map(|l| nmcli_fields(l, 4)).filter(|f| f.len() == 4 && !f[3].is_empty()) {
        let net = Net {
            ssid: f[3].clone(),
            signal: f[1].parse().unwrap_or(0),
            secure: !f[2].is_empty() && f[2] != "--",
            in_use: f[0].trim() == "*",
            known: known.contains(&f[3]),
        };
        match nets.iter_mut().find(|n| n.ssid == net.ssid) {
            Some(n) => {
                n.in_use |= net.in_use;
                n.signal = n.signal.max(net.signal);
            }
            None => nets.push(net),
        }
    }
    nets.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal.cmp(&a.signal)));
    nets
}

/// The devices from `bluetoothctl devices Paired` and `bluetoothctl devices Connected` ("Device AA:BB:... Name" lines).
pub fn parse_devices(paired: &str, connected: &str) -> Vec<Dev> {
    let read = |t: &str| -> Vec<(String, String)> {
        t.lines()
            .filter_map(|l| l.strip_prefix("Device "))
            .filter_map(|l| l.split_once(' '))
            .map(|(m, n)| (m.to_string(), n.trim().to_string()))
            .collect()
    };
    let on: Vec<String> = read(connected).into_iter().map(|(m, _)| m).collect();
    let mut devs: Vec<Dev> = read(paired).into_iter().map(|(mac, name)| Dev { connected: on.contains(&mac), mac, name }).collect();
    devs.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    devs
}

/// Airplane mode from the radios' soft switches (/sys/class/rfkill/*/soft, "1" off): on when every one is off; None without
/// radios.
pub fn airplane_from(softs: &[String]) -> Option<bool> {
    (!softs.is_empty()).then(|| softs.iter().all(|s| s.trim() == "1"))
}

/// The energy saver from power-profiles-daemon's ActiveProfile as busctl prints it (`s "power-saver"`); None when it did not
/// answer.
pub fn saver_from(busctl: &str) -> Option<bool> {
    let v = busctl.trim().strip_prefix("s ")?.trim_matches('"');
    (!v.is_empty()).then_some(v == "power-saver")
}

fn out(cmd: &str, args: &[&str]) -> Option<String> {
    let o = std::process::Command::new(cmd).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
    o.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

pub const PPD: [&str; 3] = ["net.hadess.PowerProfiles", "/net/hadess/PowerProfiles", "net.hadess.PowerProfiles"];

/// Reads what only the flyout shows, every second while `active` is set (the flyout is open), into `shared`: the brightness, the
/// radios and the power profile; the networks while `page` is the Wi-Fi page (a fresh scan when `rescan` is set) and the
/// devices while it is the Bluetooth page.
pub fn spawn_poller(active: Arc<AtomicBool>, page: Arc<AtomicU8>, rescan: Arc<AtomicBool>, shared: Arc<Mutex<QSnap>>) {
    std::thread::spawn(move || {
        let mut snap = QSnap::default();
        let mut round = 0u32;
        while active.load(Ordering::Relaxed) {
            snap.brightness = crate::osd::brightness_now();
            let softs: Vec<String> = std::fs::read_dir("/sys/class/rfkill")
                .map(|d| d.flatten().filter_map(|e| std::fs::read_to_string(e.path().join("soft")).ok()).collect())
                .unwrap_or_default();
            snap.airplane = airplane_from(&softs);
            if round.is_multiple_of(3) {
                let ppd = out("busctl", &["--system", "get-property", PPD[0], PPD[1], PPD[2], "ActiveProfile"]);
                snap.saver = ppd.as_deref().and_then(saver_from);
            }
            let p = page.load(Ordering::Relaxed);
            if fixture_quick(&mut snap) {
                // made up: nothing more is read
            } else if p == Page::Wifi.code() {
                if rescan.swap(false, Ordering::Relaxed) {
                    let _ = out("nmcli", &["device", "wifi", "rescan"]);
                }
                let list = out("nmcli", &["-t", "-f", "IN-USE,SIGNAL,SECURITY,SSID", "device", "wifi", "list", "--rescan", "no"]);
                let known = out("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"]);
                snap.networks = parse_networks(&list.unwrap_or_default(), &known.unwrap_or_default());
            } else if p == Page::Bluetooth.code() {
                let paired = out("timeout", &["2", "bluetoothctl", "devices", "Paired"]).unwrap_or_default();
                let connected = out("timeout", &["2", "bluetoothctl", "devices", "Connected"]).unwrap_or_default();
                snap.devices = parse_devices(&paired, &connected);
            }
            if let Ok(mut g) = shared.lock() {
                *g = snap.clone();
            }
            round += 1;
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// A debug build's made-up readings (YGGDRASIL_PANEL_FIXTURE, a JSON file; scripts/screenshots.sh and the headless tests):
/// what the file names replaces what was read, so quick settings shows a Wi-Fi, Bluetooth and sound of its own on a machine
/// or in a sandbox without them. A release build never reads it.
fn fixture() -> Option<serde_json::Value> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let path = std::env::var_os("YGGDRASIL_PANEL_FIXTURE")?;
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Fylgja's readings with the fixture's over them (`fixture`).
pub fn fixture_snapshot(snap: &mut crate::fylgja::Snapshot) {
    let Some(f) = fixture() else { return };
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let pair = |v: &serde_json::Value| Some((v.get(0)?.as_bool()?, text(v.get(1)?)));
    if let Some(w) = f.get("wifi") {
        snap.wifi = pair(w);
    }
    if let Some(b) = f.get("bt") {
        snap.bt = pair(b);
    }
    if let Some(v) = f.get("volume") {
        snap.master = Some((v.get(0).and_then(|x| x.as_u64()).unwrap_or(0) as u32, v.get(1).and_then(|x| x.as_bool()).unwrap_or(false)));
    }
    if let Some(list) = f.get("sinks").and_then(|v| v.as_array()) {
        snap.sinks = list.iter().filter_map(|p| Some((text(p.get(0)?), text(p.get(1)?)))).collect();
    }
    if let Some(d) = f.get("default_sink") {
        snap.default_sink = text(d);
    }
    if let Some(list) = f.get("apps").and_then(|v| v.as_array()) {
        snap.apps = list
            .iter()
            .filter_map(|a| {
                Some(crate::fylgja::AppVol { id: a.get(0)?.as_u64()? as u32, name: text(a.get(1)?), percent: a.get(2)?.as_u64()? as u32 })
            })
            .collect();
    }
}

/// What the fixture says is playing (`fixture`): then no player is looked for.
pub fn fixture_media() -> Option<crate::media::Media> {
    let f = fixture()?;
    let m = f.get("media")?;
    let text = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
    let playing = m.get("playing").and_then(|p| p.as_bool()).unwrap_or(false);
    Some(crate::media::Media { title: text("title"), artist: text("artist"), playing, ..Default::default() })
}

/// Fylgja's Stats from the fixture (`fixture`): its "Top apps" (`"top_apps": [[PROGRAM, CPU %, RAM MB], ...]`) and its number
/// of processes (`"procs": N`), each None when the fixture names none.
pub fn fixture_stats() -> (Option<Vec<crate::stats::TopApp>>, Option<u32>) {
    let Some(f) = fixture() else { return (None, None) };
    let apps = f.get("top_apps").and_then(|v| v.as_array()).map(|list| {
        list.iter()
            .filter_map(|a| {
                Some(crate::stats::TopApp {
                    comm: a.get(0)?.as_str()?.to_string(),
                    cpu: a.get(1)?.as_f64()? as f32,
                    rss_mb: a.get(2)?.as_u64()?,
                })
            })
            .collect()
    });
    (apps, f.get("procs").and_then(|v| v.as_u64()).map(|n| n as u32))
}

/// A drive's (free, total) bytes from the fixture (`"space": {MOUNT POINT: [FREE, TOTAL]}`). Some whenever there is a fixture, so
/// a panel with made-up readings never reads the computer's own drives.
pub fn fixture_space(point: &std::path::Path) -> Option<Option<(u64, u64)>> {
    let f = fixture()?;
    let drive = point.to_str().and_then(|p| f.get("space")?.get(p));
    Some(drive.and_then(|d| Some((d.get(0)?.as_u64()?, d.get(1)?.as_u64()?))))
}

/// Where a stand-in for the security monitor's API listens (`"monitor": "127.0.0.1:PORT"`).
pub fn fixture_monitor() -> Option<String> {
    Some(fixture()?.get("monitor")?.as_str()?.to_string())
}

/// Quick settings' own readings with the fixture's over them; true when it names the networks and the devices (none are read
/// then).
fn fixture_quick(q: &mut QSnap) -> bool {
    let Some(f) = fixture() else { return false };
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    if let Some(b) = f.get("brightness") {
        q.brightness = b.as_u64().map(|b| b as u32);
    }
    if let Some(a) = f.get("airplane") {
        q.airplane = a.as_bool();
    }
    if let Some(s) = f.get("saver") {
        q.saver = s.as_bool();
    }
    let mut named = false;
    if let Some(list) = f.get("networks").and_then(|v| v.as_array()) {
        named = true;
        q.networks = list
            .iter()
            .filter_map(|n| {
                Some(Net {
                    ssid: text(n.get(0)?),
                    signal: n.get(1)?.as_u64()? as u32,
                    secure: n.get(2)?.as_bool()?,
                    in_use: n.get(3)?.as_bool()?,
                    known: n.get(4)?.as_bool()?,
                })
            })
            .collect();
    }
    if let Some(list) = f.get("devices").and_then(|v| v.as_array()) {
        named = true;
        q.devices = list
            .iter()
            .filter_map(|d| Some(Dev { mac: text(d.get(0)?), name: text(d.get(1)?), connected: d.get(2)?.as_bool()? }))
            .collect();
    }
    named
}

/// The page number the poller is told.
pub fn page_code(p: Page) -> u8 {
    p.code()
}

// ---------------------------------------------------------------- drawing

/// The flyout's colours, following the light or dark style (high contrast: black, white and strong lines); the notification
/// centre (centre.rs) has the same.
pub struct Pal {
    pub bg: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub dim: Rgba,
    pub tile: Rgba,
    pub hot: Rgba,
    pub foot: Rgba,
    pub track: Rgba,
    /// The accent on it, and what is written on that.
    pub accent: Rgba,
    pub on_accent: Rgba,
}

pub fn pal(dark: bool) -> Pal {
    if paint::high_contrast() {
        return Pal {
            bg: tones::BLACK,
            border: paint::HC_LINE,
            text: paint::HC_TEXT,
            dim: paint::HC_DIM,
            tile: paint::HC_TILE,
            hot: paint::HC_HOVER,
            foot: tones::BLACK,
            track: paint::HC_DIM,
            accent: paint::accent(255),
            on_accent: paint::on_accent(),
        };
    }
    let (t, a) = (tones::of(dark), if dark { 246 } else { 248 });
    Pal {
        bg: tones::at(t.card, a),
        border: tones::veil(dark, 34, 30),
        text: t.text,
        dim: t.dim,
        tile: tones::veil(dark, 16, 12),
        hot: tones::veil(dark, 30, 24),
        foot: tones::at(t.foot, a),
        track: tones::veil(dark, 50, 40),
        accent: paint::accent(255),
        on_accent: paint::on_accent(),
    }
}

/// One of the tiles: what it shows and does.
struct Tile {
    icon: &'static str,
    label: String,
    on: bool,
    act: FAct,
    /// Its arrow, to the page behind it.
    more: Option<FAct>,
}

/// The tiles this computer has, in their order.
fn tiles(m: &Model) -> Vec<Tile> {
    let snap = &m.fylgja.snap;
    let q = &m.fylgja.quick;
    let mut v = vec![];
    if let Some((on, name)) = &snap.wifi {
        let label = if *on && !name.is_empty() { name.clone() } else { "Wi-Fi".into() };
        v.push(Tile {
            icon: "network-wireless-symbolic",
            label,
            on: *on,
            act: FAct::Wifi,
            more: Some(FAct::Quick(QAct::Page(Page::Wifi))),
        });
    }
    if let Some((on, name)) = &snap.bt {
        let label = if *on && !name.is_empty() { name.clone() } else { "Bluetooth".into() };
        let icon = if *on { "bluetooth-active-symbolic" } else { "bluetooth-disabled-symbolic" };
        v.push(Tile { icon, label, on: *on, act: FAct::Bt, more: Some(FAct::Quick(QAct::Page(Page::Bluetooth))) });
    }
    if let Some(on) = q.airplane {
        v.push(Tile { icon: "airplane-mode-symbolic", label: "Airplane mode".into(), on, act: FAct::Quick(QAct::Airplane), more: None });
    }
    v.push(Tile {
        icon: "preferences-desktop-accessibility-symbolic",
        label: "Accessibility".into(),
        on: false,
        act: FAct::Quick(QAct::Accessibility),
        more: None,
    });
    if let Some(on) = q.saver {
        v.push(Tile {
            icon: "power-profile-power-saver-symbolic",
            label: "Energy saver".into(),
            on,
            act: FAct::Quick(QAct::Saver),
            more: None,
        });
    }
    v.push(Tile {
        icon: "calm-mode-symbolic",
        label: "Calm mode".into(),
        on: m.conf.calm != yggdrasil_conf::Calm::Off,
        act: FAct::Quick(QAct::Calm),
        more: None,
    });
    v.push(Tile { icon: "night-light-symbolic", label: "Night light".into(), on: snap.night, act: FAct::Night, more: None });
    v.push(Tile { icon: "weather-clear-night-symbolic", label: "Dark mode".into(), on: m.dark, act: FAct::Dark, more: None });
    v
}

/// How many pages of tiles there are.
pub fn tile_pages(m: &Model) -> usize {
    tiles(m).len().div_ceil(PER_PAGE).max(1)
}

pub fn over(p: (f32, f32), r: Rect) -> bool {
    paint::over(p, r)
}

/// How tall the flyout's card is on its page (the card of what is playing comes on top of it).
pub fn card_h(m: &Model, st: &QState) -> f32 {
    match st.page {
        Page::Main => {
            // the brightness with a backlight, the volume with a sound server
            let sliders = m.fylgja.quick.brightness.is_some() as u32 + m.fylgja.snap.master.is_some() as u32;
            PAD + 2.0 * TILE_ROW + 4.0 + sliders as f32 * SLIDER_ROW + 8.0 + FOOT_H
        }
        _ => HEAD_H + rows(m, st.page).min(ROWS_SHOWN) as f32 * ROW_H + 8.0 + FOOT_H,
    }
}

/// How many rows a page lists.
fn rows(m: &Model, page: Page) -> usize {
    match page {
        Page::Main => 0,
        Page::Wifi => m.fylgja.quick.networks.len().max(1),
        Page::Bluetooth => m.fylgja.quick.devices.len() + 1,
        Page::Sound => m.fylgja.snap.sinks.len().max(1) + 1 + m.fylgja.snap.apps.len(),
    }
}

/// The whole flyout's size: the card and, while something plays, the card of what is playing over it.
pub fn size(m: &Model, st: &QState) -> (f32, f32) {
    let media = if m.fylgja.media.is_some() { MEDIA_H + GAP } else { 0.0 };
    (CARD_W, media + card_h(m, st))
}

/// An icon from the icon pack in `c`, centred on (cx, cy); for the few the desktop's own pack lacks, a picture drawn here.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn icon(pix: &mut Pixmap, s: f32, icons: &mut Icons, name: &str, (cx, cy): (f32, f32), size: f32, c: Rgba) -> bool {
    if let Some(ic) = icons.get_tinted(name, (size * s) as u32, c) {
        paint::draw_pixmap(pix, ic, ((cx - size / 2.0) * s).round() as i32, ((cy - size / 2.0) * s).round() as i32);
        return true;
    }
    glyph(pix, s, name, (cx, cy), size / 18.0, c)
}

/// The pictures drawn here, in an 18-unit box scaled by `k`: an airplane, a person (accessibility), a leaf (the energy saver), the
/// sun over still water (calm mode),
/// the circling arrow of a fresh look, a plus, a phone (the bar's network icon while a phone shares its connection, YGG-474) and a
/// screen that goes out (the sign of a shared screen, yggdrasil_conf::signs). False for a name it does not draw.
pub fn glyph(pix: &mut Pixmap, s: f32, name: &str, (cx, cy): (f32, f32), k: f32, c: Rgba) -> bool {
    let at = |x: f32, y: f32| ((cx + x * k) * s, (cy + y * k) * s);
    let line = |pix: &mut Pixmap, pts: &[(f32, f32)], w: f32| {
        let v: Vec<(f32, f32)> = pts.iter().map(|&(x, y)| at(x, y)).collect();
        paint::stroke_lines(pix, &v, w * k * s, c);
    };
    let poly = |pix: &mut Pixmap, pts: &[(f32, f32)]| {
        let v: Vec<(f32, f32)> = pts.iter().map(|&(x, y)| at(x, y)).collect();
        paint::fill_polygon(pix, &v, c);
    };
    match name {
        "airplane-mode-symbolic" => {
            poly(pix, &[(-1.2, -6.5), (0.0, -8.0), (1.2, -6.5), (1.2, 6.0), (-1.2, 6.0)]);
            poly(pix, &[(0.0, -2.5), (8.0, 2.5), (8.0, 4.2), (0.0, 1.8), (-8.0, 4.2), (-8.0, 2.5)]);
            poly(pix, &[(0.0, 5.0), (3.8, 7.4), (3.8, 8.6), (0.0, 7.4), (-3.8, 8.6), (-3.8, 7.4)]);
        }
        "preferences-desktop-accessibility-symbolic" => {
            let (hx, hy) = at(0.0, -6.0);
            paint::fill_circle(pix, hx, hy, 2.0 * k * s, c);
            line(pix, &[(-6.5, -2.5), (6.5, -2.5)], 1.7);
            line(pix, &[(0.0, -2.5), (0.0, 3.0)], 1.9);
            line(pix, &[(-3.5, 8.0), (0.0, 3.0), (3.5, 8.0)], 1.7);
        }
        "calm-mode-symbolic" => {
            // the sun over still water
            let half: Vec<(f32, f32)> =
                (0..=16).map(|i| std::f32::consts::PI * i as f32 / 16.0).map(|a| (-a.cos() * 4.6, 0.6 - a.sin() * 4.6)).collect();
            poly(pix, &half);
            line(pix, &[(-8.0, 3.2), (8.0, 3.2)], 1.6);
            line(pix, &[(-4.5, 6.6), (4.5, 6.6)], 1.6);
        }
        "power-profile-power-saver-symbolic" => {
            // a leaf on a slant, and its vein
            let mut pts = vec![];
            for i in 0..=12 {
                let t = i as f32 / 12.0;
                pts.push((-6.0 + 12.0 * t, -(std::f32::consts::PI * t).sin() * 4.2));
            }
            for i in (0..=12).rev() {
                let t = i as f32 / 12.0;
                pts.push((-6.0 + 12.0 * t, (std::f32::consts::PI * t).sin() * 2.2));
            }
            let (sn, cs) = (-std::f32::consts::FRAC_PI_4).sin_cos();
            let turned: Vec<(f32, f32)> = pts.iter().map(|&(x, y)| (x * cs - y * sn, x * sn + y * cs)).collect();
            poly(pix, &turned);
            line(pix, &[(-7.5, 7.5), (-3.5, 3.5)], 1.6);
        }
        "view-refresh-symbolic" => {
            let (ox, oy) = at(0.0, 0.0);
            paint::stroke_arc(pix, ox, oy, 6.0 * k * s, 1.6 * k * s, 0.8, c);
            poly(pix, &[(4.0, -8.0), (8.5, -5.5), (4.0, -2.5)]);
        }
        "list-add-symbolic" => {
            line(pix, &[(-6.0, 0.0), (6.0, 0.0)], 1.7);
            line(pix, &[(0.0, -6.0), (0.0, 6.0)], 1.7);
        }
        "phone-symbolic" => {
            let ((x, y), (hx, hy)) = (at(-4.5, -7.5), at(0.0, 4.6));
            paint::stroke_rounded(pix, x, y, 9.0 * k * s, 15.0 * k * s, 1.8 * k * s, 1.6 * k * s, c);
            paint::fill_circle(pix, hx, hy, 1.0 * k * s, c);
        }
        "screen-shared-symbolic" => {
            let (x, y) = at(-8.0, -7.0);
            paint::stroke_rounded(pix, x, y, 16.0 * k * s, 11.5 * k * s, 2.0 * k * s, 1.7 * k * s, c);
            line(pix, &[(-4.0, 7.5), (4.0, 7.5)], 1.7);
            line(pix, &[(0.0, 1.8), (0.0, -3.6)], 1.7);
            line(pix, &[(-2.6, -1.4), (0.0, -4.0), (2.6, -1.4)], 1.7);
        }
        _ => return false,
    }
    true
}

/// A chevron drawn with two lines: pointing right, or left (`back`).
pub fn chevron(pix: &mut Pixmap, s: f32, (cx, cy): (f32, f32), back: bool, c: Rgba) {
    let d = if back { -1.0 } else { 1.0 };
    let pts = [((cx - 2.5 * d) * s, (cy - 5.0) * s), ((cx + 2.5 * d) * s, cy * s), ((cx - 2.5 * d) * s, (cy + 5.0) * s)];
    paint::stroke_lines(pix, &pts, 1.6 * s, c);
}

/// A switch: on in the accent, off as an outline.
fn switch(pix: &mut Pixmap, s: f32, r: Rect, on: bool, p: &Pal) {
    let rad = r.3 / 2.0;
    if on {
        paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, rad * s, paint::accent(255));
        paint::fill_circle(pix, (r.0 + r.2 - rad) * s, (r.1 + rad) * s, (rad - 4.0) * s, paint::on_accent());
    } else {
        paint::stroke_rounded(pix, (r.0 + 0.5) * s, (r.1 + 0.5) * s, (r.2 - 1.0) * s, (r.3 - 1.0) * s, rad * s, 1.2 * s, p.dim);
        paint::fill_circle(pix, (r.0 + rad) * s, (r.1 + rad) * s, (rad - 5.0) * s, p.dim);
    }
}

/// A slider's track with its level, and its knob.
fn slider(pix: &mut Pixmap, s: f32, r: Rect, percent: u32, p: &Pal) {
    let cy = r.1 + r.3 / 2.0;
    paint::fill_rounded(pix, r.0 * s, (cy - 2.0) * s, r.2 * s, 4.0 * s, 2.0 * s, p.track);
    let fill = r.2 * percent.min(100) as f32 / 100.0;
    paint::fill_rounded(pix, r.0 * s, (cy - 2.0) * s, fill.max(4.0) * s, 4.0 * s, 2.0 * s, paint::accent(255));
    paint::fill_circle(pix, (r.0 + fill) * s, cy * s, 8.0 * s, p.bg);
    paint::fill_circle(pix, (r.0 + fill) * s, cy * s, 5.5 * s, paint::accent(255));
}

/// What it is drawn from.
pub fn key(k: &mut Key, m: &Model, st: &QState) {
    let d = &m.fylgja;
    k.add((st, &m.hang, &d.snap, &d.quick, &d.media, &d.art, battery(m)));
}

/// Draws the flyout on a pop-up surface of `pix`'s size (`s` pixels to its units), beside the taskbar (`m.hang`). Returns the
/// rectangle it covers (both cards) and what each part does when clicked.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, model, state, pointer, fonts and icons
pub fn paint(pix: &mut Pixmap, s: f32, m: &Model, st: &QState, pointer: (f32, f32), fonts: &Fonts, icons: &mut Icons) -> (Rect, Vec<FHit>) {
    pix.fill(paint::color((0, 0, 0, 0)));
    let area = (pix.width() as f32 / s, pix.height() as f32 / s);
    let size = size(m, st);
    let (x, y0) = match &m.hang {
        Some(h) => h.place(area, size),
        None => (area.0 - size.0 - 8.0, 8.0),
    };
    let p = pal(m.dark);
    let mut hits: Vec<FHit> = vec![];
    let card = |pix: &mut Pixmap, r: Rect| {
        paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 12.0 * s, p.bg);
        paint::stroke_rounded(pix, (r.0 + 0.5) * s, (r.1 + 0.5) * s, (r.2 - 1.0) * s, (r.3 - 1.0) * s, 12.0 * s, s, p.border);
    };
    let mut y = y0;

    // ---- what is playing, on a card of its own over the flyout
    if let Some(media) = &m.fylgja.media {
        let r = (x, y, CARD_W, MEDIA_H);
        card(pix, r);
        let art = (x + PAD, y + (MEDIA_H - 58.0) / 2.0);
        match &*m.fylgja.art {
            Some(a) => paint::draw_pixmap(pix, a, (art.0 * s) as i32, (art.1 * s) as i32),
            None => paint::fill_rounded(pix, art.0 * s, art.1 * s, 58.0 * s, 58.0 * s, 8.0 * s, p.tile),
        }
        let tx = art.0 + 58.0 + 14.0;
        let room = (x + CARD_W - PAD - tx) * s;
        let title = crate::fylgja::fit(&fonts.bold, 13.5 * s, &media.title, room);
        paint::draw_text(pix, &fonts.bold, 13.5 * s, tx * s, (y + 30.0) * s, p.text, &title);
        let artist = crate::fylgja::fit(&fonts.regular, 12.0 * s, &media.artist, room);
        paint::draw_text(pix, &fonts.regular, 12.0 * s, tx * s, (y + 49.0) * s, p.dim, &artist);
        let play = if media.playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" };
        for (i, (name, act)) in
            [("media-skip-backward-symbolic", FAct::Prev), (play, FAct::PlayPause), ("media-skip-forward-symbolic", FAct::Next)]
                .into_iter()
                .enumerate()
        {
            let b = (tx - 6.0 + 38.0 * i as f32, y + 58.0, 34.0, 30.0);
            if over(pointer, b) {
                paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 8.0 * s, p.hot);
            }
            icon(pix, s, icons, name, (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0), 16.0, p.text);
            hits.push(FHit { rect: b, act });
        }
        y += MEDIA_H + GAP;
    }

    let h = card_h(m, st);
    card(pix, (x, y, CARD_W, h));
    match st.page {
        Page::Main => main_page(pix, s, m, st, pointer, fonts, icons, &p, (x, y, CARD_W, h), &mut hits),
        page => sub_page(pix, s, m, page, pointer, fonts, icons, &p, (x, y, CARD_W, h), &mut hits),
    }
    ((x, y0, size.0, size.1), hits)
}

/// The main page: the tiles, the sliders and the foot.
#[allow(clippy::too_many_arguments)]
fn main_page(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    st: &QState,
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
    p: &Pal,
    (x, y, w, h): Rect,
    hits: &mut Vec<FHit>,
) {
    let all = tiles(m);
    let pages = tile_pages(m);
    let page = st.tiles.min(pages - 1);
    let dots = if pages > 1 { 18.0 } else { 0.0 };
    let tw = (w - 2.0 * PAD - dots - 2.0 * GAP) / 3.0;
    for (i, t) in all.iter().skip(page * PER_PAGE).take(PER_PAGE).enumerate() {
        let (tx, ty) = (x + PAD + (i % 3) as f32 * (tw + GAP), y + PAD + (i / 3) as f32 * TILE_ROW);
        let b = (tx, ty, tw, TILE_H);
        let fill = if t.on { paint::accent(255) } else { p.tile };
        paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 10.0 * s, fill);
        let ink = if t.on { paint::on_accent() } else { p.text };
        // under the pointer, over the tile's own ground
        let lit = tones::veil(m.dark || t.on, 26, 20);
        let split = if t.more.is_some() { 30.0 } else { 0.0 };
        let main = (b.0, b.1, b.2 - split, b.3);
        if over(pointer, main) {
            paint::fill_rounded(pix, main.0 * s, main.1 * s, main.2 * s, main.3 * s, 10.0 * s, lit);
        }
        if !icon(pix, s, icons, t.icon, (main.0 + main.2 / 2.0, main.1 + main.3 / 2.0), 18.0, ink) {
            let l: String = t.label.chars().take(1).collect();
            let lw = paint::text_width(&fonts.bold, 14.0 * s, &l);
            paint::draw_text(pix, &fonts.bold, 14.0 * s, (main.0 + main.2 / 2.0) * s - lw / 2.0, (main.1 + main.3 / 2.0) * s, ink, &l);
        }
        hits.push(FHit { rect: main, act: t.act.clone() });
        if let Some(more) = &t.more {
            let c = (b.0 + b.2 - split, b.1, split, b.3);
            if over(pointer, c) {
                paint::fill_rounded(pix, c.0 * s, c.1 * s, c.2 * s, c.3 * s, 10.0 * s, lit);
            }
            let line = if t.on { tones::at(paint::on_accent(), 70) } else { p.border };
            paint::fill_rounded(pix, c.0 * s, (c.1 + 12.0) * s, s, (c.3 - 24.0) * s, 0.0, line);
            chevron(pix, s, (c.0 + c.2 / 2.0, c.1 + c.3 / 2.0), false, ink);
            hits.push(FHit { rect: c, act: more.clone() });
        }
        let label = crate::fylgja::fit(&fonts.regular, 11.5 * s, &t.label, tw * s);
        let lw = paint::text_width(&fonts.regular, 11.5 * s, &label);
        paint::draw_text(pix, &fonts.regular, 11.5 * s, (tx + tw / 2.0) * s - lw / 2.0, (ty + TILE_H + 13.0) * s, p.text, &label);
    }
    // more tiles than one page: a dot for each page down the right, the one shown lit
    if pages > 1 {
        let dx = x + w - PAD - 6.0;
        let top = y + PAD + TILE_ROW - 6.0 * pages as f32;
        for k in 0..pages {
            let cy = top + 12.0 * k as f32 + 6.0;
            let c = if k == page { p.text } else { p.dim };
            paint::fill_circle(pix, dx * s, cy * s, if k == page { 3.5 } else { 2.5 } * s, c);
            hits.push(FHit { rect: (dx - 9.0, cy - 6.0, 18.0, 12.0), act: FAct::Quick(QAct::Tiles(k)) });
        }
    }

    // ---- the brightness (a built-in screen's backlight only) and the volume, its arrow to the outputs and the mixer
    let mut sy = y + PAD + 2.0 * TILE_ROW + 4.0;
    let snap = &m.fylgja.snap;
    let mut row = |pix: &mut Pixmap, icons: &mut Icons, name: &str, button: Option<FAct>, percent: u32, who: Slider, more: Option<FAct>| {
        let cy = sy + SLIDER_ROW / 2.0;
        let b = (x + PAD - 4.0, cy - 16.0, 32.0, 32.0);
        if button.is_some() && over(pointer, b) {
            paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 8.0 * s, p.hot);
        }
        icon(pix, s, icons, name, (b.0 + 16.0, cy), 18.0, p.text);
        if let Some(a) = button {
            hits.push(FHit { rect: b, act: a });
        }
        let end = if more.is_some() { 40.0 } else { 8.0 };
        let track = (x + PAD + 40.0, cy - 12.0, w - 2.0 * PAD - 40.0 - end, 24.0);
        slider(pix, s, track, percent, p);
        hits.push(FHit { rect: track, act: FAct::Slide(who) });
        if let Some(a) = more {
            let c = (x + w - PAD - 30.0, cy - 15.0, 30.0, 30.0);
            if over(pointer, c) {
                paint::fill_rounded(pix, c.0 * s, c.1 * s, c.2 * s, c.3 * s, 8.0 * s, p.hot);
            }
            chevron(pix, s, (c.0 + 15.0, cy), false, p.text);
            hits.push(FHit { rect: c, act: a });
        }
        sy += SLIDER_ROW;
    };
    if let Some(b) = m.fylgja.quick.brightness {
        row(pix, icons, "display-brightness-symbolic", None, b, Slider::Brightness, None);
    }
    if let Some((vol, muted)) = snap.master {
        row(pix, icons, volume_icon(vol, muted), Some(FAct::Mute), vol, Slider::Master, Some(FAct::Quick(QAct::Page(Page::Sound))));
    }

    // ---- the foot: the battery (a laptop's) and Settings
    let fy = y + h - FOOT_H;
    foot(pix, s, p, (x, fy, w, FOOT_H));
    if let Some((pct, charging, level)) = battery(m) {
        crate::shell::draw_battery(pix, s, x + PAD, fy + FOOT_H / 2.0, pct, charging, level, (p.text, m.dark));
        let label = format!("{}%", pct.round() as u32);
        paint::draw_text(pix, &fonts.regular, 12.5 * s, (x + PAD + 32.0) * s, (fy + FOOT_H / 2.0) * s, p.text, &label);
    }
    let g = (x + w - PAD - 32.0, fy + 8.0, 32.0, 32.0);
    if over(pointer, g) {
        paint::fill_rounded(pix, g.0 * s, g.1 * s, g.2 * s, g.3 * s, 8.0 * s, p.hot);
    }
    if !icon(pix, s, icons, "preferences-system-symbolic", (g.0 + 16.0, g.1 + 16.0), 18.0, p.text) {
        crate::taskbar::paint_menu_glyph(pix, s, crate::taskbar::GEAR, None, (g.0 + 7.0, g.1 + 7.0), p.text);
    }
    hits.push(FHit { rect: g, act: FAct::Quick(QAct::Settings) });
}

/// The darker strip at the card's foot, with its corners.
pub fn foot(pix: &mut Pixmap, s: f32, p: &Pal, r: Rect) {
    paint::fill_rounded(pix, (r.0 + 1.0) * s, r.1 * s, (r.2 - 2.0) * s, (r.3 - 1.0) * s, 11.0 * s, p.foot);
    paint::fill_rounded(pix, (r.0 + 1.0) * s, r.1 * s, (r.2 - 2.0) * s, 12.0 * s, 0.0, p.foot);
    paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, s, 0.0, p.border);
}

/// The volume's icon for its level.
pub fn volume_icon(percent: u32, muted: bool) -> &'static str {
    match percent {
        _ if muted => "audio-volume-muted-symbolic",
        0 => "audio-volume-muted-symbolic",
        1..=33 => "audio-volume-low-symbolic",
        34..=66 => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

/// The battery as the battery add-on says it: level, charging, and how it reads (None: no battery).
pub fn battery(m: &Model) -> Option<(f32, bool, crate::addons::Level)> {
    m.addons
        .iter()
        .find(|a| a.id == crate::shell::BATTERY_ADDON)
        .and_then(|a| crate::shell::battery_pill(a).map(|(pct, charging)| (pct, charging, a.level)))
}

/// A page behind the main one: its header (the back arrow, its name, its switch), its rows and its foot.
#[allow(clippy::too_many_arguments)]
fn sub_page(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    page: Page,
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
    p: &Pal,
    (x, y, w, h): Rect,
    hits: &mut Vec<FHit>,
) {
    let snap = &m.fylgja.snap;
    let q = &m.fylgja.quick;
    // header
    let back = (x + 8.0, y + 10.0, 32.0, 32.0);
    if over(pointer, back) {
        paint::fill_rounded(pix, back.0 * s, back.1 * s, back.2 * s, back.3 * s, 8.0 * s, p.hot);
    }
    chevron(pix, s, (back.0 + 16.0, back.1 + 16.0), true, p.text);
    hits.push(FHit { rect: back, act: FAct::Quick(QAct::Page(Page::Main)) });
    let title = match page {
        Page::Wifi => "Wi-Fi",
        Page::Bluetooth => "Bluetooth",
        _ => "Sound output",
    };
    paint::draw_text(pix, &fonts.bold, 14.0 * s, (x + 48.0) * s, (y + HEAD_H / 2.0) * s, p.text, title);
    let toggle = match page {
        Page::Wifi => snap.wifi.as_ref().map(|w| (w.0, FAct::Wifi)),
        Page::Bluetooth => snap.bt.as_ref().map(|b| (b.0, FAct::Bt)),
        _ => None,
    };
    if let Some((on, act)) = toggle {
        let r = (x + w - PAD - 44.0, y + HEAD_H / 2.0 - 11.0, 44.0, 22.0);
        switch(pix, s, r, on, p);
        hits.push(FHit { rect: r, act });
    }
    paint::fill_rounded(pix, (x + 1.0) * s, (y + HEAD_H - 1.0) * s, (w - 2.0) * s, s, 0.0, p.border);

    // rows
    let mut ry = y + HEAD_H + 4.0;
    let mut n = 0;
    let mut text_row = |pix: &mut Pixmap,
                        icons: &mut Icons,
                        name: &str,
                        label: &str,
                        note: &str,
                        selected: bool,
                        act: Option<FAct>,
                        lock: bool| {
        if n >= ROWS_SHOWN {
            return;
        }
        let r = (x + 6.0, ry, w - 12.0, ROW_H - 4.0);
        if selected {
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, p.tile);
        }
        let does = act.as_ref().is_some_and(|a| !matches!(a, FAct::Quick(QAct::InUse(..))));
        if does && over(pointer, r) {
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, p.hot);
        }
        if !name.is_empty() {
            icon(pix, s, icons, name, (x + PAD + 10.0, ry + (ROW_H - 4.0) / 2.0), 18.0, p.text);
        }
        if lock {
            icon(pix, s, icons, "system-lock-screen-symbolic", (x + PAD + 17.0, ry + (ROW_H - 4.0) / 2.0 + 6.0), 10.0, p.text);
        }
        let tx = if name.is_empty() { x + PAD } else { x + PAD + 30.0 };
        let room = (x + w - PAD - tx) * s;
        let cy = ry + (ROW_H - 4.0) / 2.0;
        if name.is_empty() && act.is_none() {
            // a heading or a word about the list (nothing in it yet)
            paint::draw_text(pix, &fonts.bold, 12.0 * s, tx * s, cy * s, p.dim, &crate::fylgja::fit(&fonts.bold, 12.0 * s, label, room));
        } else if note.is_empty() {
            paint::draw_text(
                pix,
                &fonts.regular,
                13.0 * s,
                tx * s,
                cy * s,
                p.text,
                &crate::fylgja::fit(&fonts.regular, 13.0 * s, label, room),
            );
        } else {
            paint::draw_text(
                pix,
                &fonts.regular,
                13.0 * s,
                tx * s,
                (cy - 7.0) * s,
                p.text,
                &crate::fylgja::fit(&fonts.regular, 13.0 * s, label, room),
            );
            paint::draw_text(pix, &fonts.regular, 11.0 * s, tx * s, (cy + 8.0) * s, p.dim, note);
        }
        if let Some(a) = act {
            hits.push(FHit { rect: r, act: a });
        }
        ry += ROW_H;
        n += 1;
    };
    match page {
        Page::Wifi => {
            if q.networks.is_empty() {
                let msg = if snap.wifi.as_ref().is_some_and(|w| w.0) { "Looking for networks" } else { "Wi-Fi is off" };
                text_row(pix, icons, "", msg, "", false, None, false);
            }
            for net in &q.networks {
                let strength = match net.signal {
                    0..=25 => "network-wireless-signal-weak-symbolic",
                    26..=50 => "network-wireless-signal-ok-symbolic",
                    51..=75 => "network-wireless-signal-good-symbolic",
                    _ => "network-wireless-signal-excellent-symbolic",
                };
                let note = if net.in_use {
                    "Connected"
                } else if net.secure {
                    "Secured"
                } else {
                    "Open"
                };
                let act = match net.in_use {
                    true => QAct::InUse(page, net.ssid.clone()),
                    false => QAct::Network(net.ssid.clone()),
                };
                text_row(pix, icons, strength, &net.ssid, note, net.in_use, Some(FAct::Quick(act)), net.secure);
            }
        }
        Page::Bluetooth => {
            for d in &q.devices {
                let note = if d.connected { "Connected" } else { "Paired" };
                text_row(
                    pix,
                    icons,
                    "bluetooth-active-symbolic",
                    &d.name,
                    note,
                    d.connected,
                    Some(FAct::Quick(QAct::Device(d.mac.clone()))),
                    false,
                );
            }
            text_row(pix, icons, "list-add-symbolic", "Add a new device", "", false, Some(FAct::Quick(QAct::AddDevice)), false);
        }
        _ => {
            if snap.sinks.is_empty() {
                text_row(pix, icons, "", "No sound output", "", false, None, false);
            }
            for (name, desc) in &snap.sinks {
                let on = *name == snap.default_sink;
                let act = if on { FAct::Quick(QAct::InUse(page, name.clone())) } else { FAct::Sink(name.clone()) };
                text_row(pix, icons, "audio-volume-high-symbolic", desc, if on { "In use" } else { "" }, on, Some(act), false);
            }
            // the volume mixer: each app that plays, with its own volume
            text_row(pix, icons, "", "Volume mixer", "", false, None, false);
            for a in &snap.apps {
                if n >= ROWS_SHOWN {
                    break;
                }
                let cy = ry + (ROW_H - 4.0) / 2.0;
                let room = 110.0;
                let label = crate::fylgja::fit(&fonts.regular, 12.5 * s, &a.name, room * s);
                paint::draw_text(pix, &fonts.regular, 12.5 * s, (x + PAD) * s, cy * s, p.text, &label);
                let track = (x + PAD + room + 8.0, cy - 12.0, w - 2.0 * PAD - room - 8.0, 24.0);
                slider(pix, s, track, a.percent, p);
                hits.push(FHit { rect: track, act: FAct::Slide(Slider::App(a.id)) });
                ry += ROW_H;
                n += 1;
            }
        }
    }

    // foot: the way to the rest in Settings, and (Wi-Fi) a fresh look for networks
    let fy = y + h - FOOT_H;
    foot(pix, s, p, (x, fy, w, FOOT_H));
    let (more, act) = match page {
        Page::Wifi => ("More Wi-Fi settings", QAct::MoreWifi),
        Page::Bluetooth => ("More Bluetooth settings", QAct::MoreBluetooth),
        _ => ("More volume settings", QAct::MoreSound),
    };
    let mw = paint::text_width(&fonts.regular, 12.5 * s, more) / s;
    let link = (x + PAD - 6.0, fy + 8.0, mw + 12.0, 32.0);
    if over(pointer, link) {
        paint::fill_rounded(pix, link.0 * s, link.1 * s, link.2 * s, link.3 * s, 8.0 * s, p.hot);
    }
    let accent = paint::accent_words(p.text, &[paint::seen(p.foot, p.bg), paint::seen(p.hot, paint::seen(p.foot, p.bg))]);
    paint::draw_text(pix, &fonts.regular, 12.5 * s, (x + PAD) * s, (fy + FOOT_H / 2.0) * s, accent, more);
    hits.push(FHit { rect: link, act: FAct::Quick(act) });
    if page == Page::Wifi {
        let r = (x + w - PAD - 32.0, fy + 8.0, 32.0, 32.0);
        if over(pointer, r) {
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, p.hot);
        }
        icon(pix, s, icons, "view-refresh-symbolic", (r.0 + 16.0, r.1 + 16.0), 16.0, p.text);
        hits.push(FHit { rect: r, act: FAct::Quick(QAct::Refresh) });
    }
}

/// A slider's level in percent: the brightness, the volume or an app's (None: not there).
pub fn level(m: &Model, who: &Slider) -> Option<u32> {
    let snap = &m.fylgja.snap;
    match who {
        Slider::Brightness => m.fylgja.quick.brightness,
        Slider::Master => snap.master.map(|(v, _)| v),
        Slider::App(id) => snap.apps.iter().find(|a| a.id == *id).map(|a| a.percent),
        Slider::Night => {
            use yggdrasil_conf::nightlight::{MAX_TEMP, MIN_TEMP};
            Some((m.fylgja.night.temp.clamp(MIN_TEMP, MAX_TEMP) - MIN_TEMP) * 100 / (MAX_TEMP - MIN_TEMP))
        }
    }
}

/// What a screen reader says for something in quick settings: its name with its state ("Wi-Fi, on, Example"; "Volume, 40%")
/// and what a click does. None: not quick settings' (or no longer there).
pub fn reader_words(a: &FAct, m: &Model) -> Option<(String, String)> {
    let snap = &m.fylgja.snap;
    let q = &m.fylgja.quick;
    let on = |b: bool| if b { "on" } else { "off" };
    let radio = |what: &str, state: &Option<(bool, String)>, joined: &str| {
        let (is_on, name) = state.as_ref()?;
        let with = if *is_on && !name.is_empty() { format!(", {joined} {name}") } else { String::new() };
        Some((format!("{what}, {}{with}", on(*is_on)), format!("Turns {what} {}", on(!*is_on))))
    };
    Some(match a {
        FAct::Wifi => radio("Wi-Fi", &snap.wifi, "connected to")?,
        FAct::Bt => radio("Bluetooth", &snap.bt, "connected to")?,
        FAct::Night => (format!("Night light, {}", on(snap.night)), String::new()),
        FAct::Dark => (format!("Dark mode, {}", on(m.dark)), String::new()),
        FAct::TaskManager => ("Open Task Manager".into(), "Closes Fylgja".into()),
        FAct::Mute => {
            let muted = snap.master.is_some_and(|(_, muted)| muted);
            (format!("Mute, {}", on(muted)), String::new())
        }
        FAct::Slide(who) => {
            let v = level(m, who)?;
            let name = match who {
                Slider::Brightness => "Brightness".to_string(),
                Slider::Master => "Volume".to_string(),
                Slider::App(id) => format!("{} volume", snap.apps.iter().find(|a| a.id == *id)?.name),
                Slider::Night => return None,
            };
            (format!("{name}, {v}%"), String::new())
        }
        FAct::Prev | FAct::PlayPause | FAct::Next => {
            let media = m.fylgja.media.as_ref()?;
            let name = match a {
                FAct::Prev => "Previous",
                FAct::Next => "Next",
                _ if media.playing => "Pause",
                _ => "Play",
            };
            let what = if media.artist.is_empty() { media.title.clone() } else { format!("{} by {}", media.title, media.artist) };
            (name.to_string(), what)
        }
        FAct::Sink(name) => {
            let desc = snap.sinks.iter().find(|(n, _)| n == name).map(|(_, d)| d.clone())?;
            (desc, "Makes it the sound output".into())
        }
        FAct::Quick(qa) => match qa {
            QAct::Page(Page::Main) => ("Back".into(), String::new()),
            QAct::Page(Page::Wifi) => ("Wi-Fi networks".into(), "Opens the Wi-Fi page".into()),
            QAct::Page(Page::Bluetooth) => ("Bluetooth devices".into(), "Opens the Bluetooth page".into()),
            QAct::Page(Page::Sound) => ("Sound output".into(), "Opens the outputs and the volume mixer".into()),
            QAct::Tiles(k) => (format!("Tiles, page {} of {}", k + 1, tile_pages(m)), String::new()),
            QAct::Airplane => (format!("Airplane mode, {}", on(q.airplane?)), String::new()),
            QAct::Accessibility => ("Accessibility".into(), "Opens Settings".into()),
            QAct::Saver => (format!("Energy saver, {}", on(q.saver?)), String::new()),
            QAct::Calm => {
                let calm = m.conf.calm;
                let why = if calm == yggdrasil_conf::Calm::Saver { "Came on with the power saver" } else { "" };
                (format!("Calm mode, {}", on(calm != yggdrasil_conf::Calm::Off)), why.into())
            }
            QAct::Settings => ("Settings".into(), "Opens Settings".into()),
            QAct::MoreWifi => ("More Wi-Fi settings".into(), "Opens Settings".into()),
            QAct::MoreBluetooth => ("More Bluetooth settings".into(), "Opens Settings".into()),
            QAct::MoreSound => ("More volume settings".into(), "Opens Settings".into()),
            QAct::Refresh => ("Look for networks again".into(), String::new()),
            QAct::Network(ssid) => {
                let n = q.networks.iter().find(|n| &n.ssid == ssid)?;
                let how = if n.secure { "secured" } else { "open" };
                let known = if n.known { ", joined before" } else { "" };
                (format!("{ssid}, {how}{known}, signal {}%", n.signal), "Joins it".into())
            }
            QAct::Device(mac) => {
                let d = q.devices.iter().find(|d| &d.mac == mac)?;
                let (state, does) = if d.connected { ("connected", "Disconnects it") } else { ("paired", "Connects it") };
                (format!("{}, {state}", d.name), does.into())
            }
            QAct::AddDevice => ("Add a new device".into(), "Opens Settings".into()),
            QAct::InUse(Page::Wifi, ssid) => {
                let n = q.networks.iter().find(|n| &n.ssid == ssid)?;
                let how = if n.secure { "secured" } else { "open" };
                (format!("{ssid}, {how}, connected, signal {}%", n.signal), String::new())
            }
            QAct::InUse(_, name) => {
                let (_, desc) = snap.sinks.iter().find(|(n, _)| n == name)?;
                (format!("{desc}, in use"), String::new())
            }
        },
        _ => return None,
    })
}

/// A model with nothing in it, for the tests here and in taskbar.rs.
#[cfg(test)]
pub fn tests_model() -> Model {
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
        notch_open: false,
        fylgja: Default::default(),
        notch_w: 0.0,
        notch_tab: None,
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
        trash_full: false,
        ask_lit: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_under_the_pointer_gets_lighter_on_a_dark_card_and_darker_on_a_light_one() {
        assert_eq!([true, false].map(|dark| pal(dark).hot).map(|c| (c.0, c.1, c.2)), [(255, 255, 255), (0, 0, 0)]);
        for dark in [true, false] {
            assert!(pal(dark).hot.3 > pal(dark).tile.3, "more than a tile at rest");
        }
    }

    /// Every symbolic icon the panel's code names is in Liki or drawn by the panel (glyph), so no pack leaves an empty slot in
    /// the bar (YGG-474: a phone's shared connection showed nothing). The battery's own levels (`battery-level-...`) are
    /// never looked up: the panel draws the battery (shell::draw_battery).
    #[test]
    fn every_symbolic_icon_named_here_is_in_liki_or_drawn_here() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let liki = root.join("../liki/share/symbolic");
        let mut named = std::collections::BTreeSet::new();
        // the programs beside the panel send names in notifications, where glyph draws nothing: Liki must have those
        for dir in [root.join("src/bin"), root.join("src")] {
            for f in std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "rs")) {
                let text = std::fs::read_to_string(f).unwrap();
                named.extend(
                    text.split('"')
                        .filter(|w| w.len() > "-symbolic".len() && w.ends_with("-symbolic") && !w.contains(['/', ' ', '\n']))
                        .map(str::to_string),
                );
            }
            if dir.ends_with("bin") {
                let lacking: Vec<&String> = named.iter().filter(|n: &&String| !liki.join(format!("{n}.svg")).is_file()).collect();
                assert!(!named.is_empty() && lacking.is_empty(), "not in Liki: {lacking:?}");
            }
        }
        assert!(named.len() > 30 && named.contains(crate::status::Net::Phone.icon()), "the names are read: {named:?}");
        assert!(liki.join("phone-symbolic.svg").is_file(), "Liki has the phone; the one drawn here is for an older Liki");
        let mut pix = Pixmap::new(18, 18).unwrap();
        named.retain(|n| {
            !n.starts_with("battery-level-")
                && !liki.join(format!("{n}.svg")).is_file()
                && !glyph(&mut pix, 1.0, n, (9.0, 9.0), 1.0, (255, 255, 255, 255))
        });
        assert!(named.is_empty(), "in neither: {named:?}");
    }

    /// The phone the bar draws when the pack in use has none puts ink on the bar, within its box.
    #[test]
    fn the_phone_is_drawn_without_a_pack() {
        let mut pix = Pixmap::new(18, 18).unwrap();
        assert!(glyph(&mut pix, 1.0, "phone-symbolic", (9.0, 9.0), 1.0, (255, 255, 255, 255)));
        let ink = |x: u32, y: u32| pix.pixel(x, y).unwrap().alpha() > 100;
        assert!(ink(4, 9) && ink(13, 9), "its two sides");
        assert!(!ink(9, 9) && !ink(1, 9), "empty inside and beside it");
    }

    #[test]
    fn networks_are_read_once_each_the_one_in_use_first_and_names_with_colons_whole() {
        let list = "*:72:WPA2:Home\\:Net\n:80:WPA2 WPA3:Cafe\n:40::Library\n:55:WPA2:Cafe\n:90:WPA2:\n";
        let known = "Home\\:Net:802-11-wireless\nWired connection 1:802-3-ethernet\nCafe:802-11-wireless\n";
        let nets = parse_networks(list, known);
        let names: Vec<&str> = nets.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Home:Net", "Cafe", "Library"], "hidden networks left out, one entry a name");
        assert!(nets[0].in_use && nets[0].known && nets[0].secure);
        assert_eq!(nets[1].signal, 80, "the strongest of the two");
        assert!(!nets[2].secure && !nets[2].known);
    }

    #[test]
    fn devices_paired_and_connected() {
        let paired = "Device AA:BB:CC:DD:EE:01 Headphones\nDevice AA:BB:CC:DD:EE:02 Mouse\n";
        let devs = parse_devices(paired, "Device AA:BB:CC:DD:EE:02 Mouse\n");
        assert_eq!(devs.iter().map(|d| (d.name.as_str(), d.connected)).collect::<Vec<_>>(), [("Mouse", true), ("Headphones", false)]);
    }

    #[test]
    fn airplane_mode_and_the_energy_saver_are_left_out_when_this_computer_has_none() {
        assert_eq!(airplane_from(&[]), None);
        assert_eq!(airplane_from(&["1\n".into(), "1\n".into()]), Some(true));
        assert_eq!(airplane_from(&["1\n".into(), "0\n".into()]), Some(false));
        assert_eq!(saver_from("s \"power-saver\"\n"), Some(true));
        assert_eq!(saver_from("s \"balanced\""), Some(false));
        assert_eq!(saver_from(""), None);
    }

    fn model() -> Model {
        tests_model()
    }

    /// Only what the computer has: a desktop with no Wi-Fi, Bluetooth, radios or power profiles has Accessibility, Calm mode,
    /// Night light and Dark mode; a laptop has them all, the last two on a second page.
    #[test]
    fn the_tiles_are_what_the_computer_has() {
        let mut m = model();
        let labels = |m: &Model| tiles(m).into_iter().map(|t| t.label).collect::<Vec<_>>();
        assert_eq!(labels(&m), ["Accessibility", "Calm mode", "Night light", "Dark mode"]);
        m.fylgja.snap.wifi = Some((true, "Home".into()));
        m.fylgja.snap.bt = Some((false, String::new()));
        m.fylgja.quick.airplane = Some(false);
        m.fylgja.quick.saver = Some(true);
        assert_eq!(
            labels(&m),
            ["Home", "Bluetooth", "Airplane mode", "Accessibility", "Energy saver", "Calm mode", "Night light", "Dark mode"]
        );
        assert_eq!(tiles(&m).len().div_ceil(PER_PAGE), 2, "the seventh and eighth on a second page");
        let t = tiles(&m);
        assert_eq!(t[0].more, Some(FAct::Quick(QAct::Page(Page::Wifi))));
        assert!(t[4].on, "the energy saver in use");
        assert!(!t[5].on);
        for calm in [yggdrasil_conf::Calm::On, yggdrasil_conf::Calm::Saver] {
            m.conf.calm = calm;
            assert!(tiles(&m)[5].on, "{calm:?}");
        }
    }

    /// The brightness only with a backlight; the pages as tall as their rows.
    #[test]
    fn the_sliders_and_the_pages_follow_what_there_is() {
        let mut m = model();
        let st = QState::default();
        let without = card_h(&m, &st);
        m.fylgja.quick.brightness = Some(40);
        assert_eq!(card_h(&m, &st), without + SLIDER_ROW);
        m.fylgja.snap.master = Some((50, false));
        assert_eq!(card_h(&m, &st), without + 2.0 * SLIDER_ROW, "the volume once a sound server answers");
        let wifi = QState { page: Page::Wifi, tiles: 0 };
        let one = card_h(&m, &wifi);
        m.fylgja.quick.networks =
            (0..12).map(|i| Net { ssid: format!("n{i}"), signal: 50, secure: true, in_use: false, known: false }).collect();
        assert_eq!(card_h(&m, &wifi), one + (ROWS_SHOWN - 1) as f32 * ROW_H, "at most {ROWS_SHOWN} rows");
        m.fylgja.media = None;
        assert_eq!(size(&m, &st).1, card_h(&m, &st));
        m.fylgja.media = Some(Default::default());
        assert_eq!(size(&m, &st).1, card_h(&m, &st) + MEDIA_H + GAP, "the card of what plays on top");
    }

    #[test]
    fn the_volume_icon_follows_the_level() {
        assert_eq!(volume_icon(80, true), "audio-volume-muted-symbolic");
        assert_eq!(volume_icon(20, false), "audio-volume-low-symbolic");
        assert_eq!(volume_icon(100, false), "audio-volume-high-symbolic");
    }
}
