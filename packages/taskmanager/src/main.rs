//! Task Manager: what runs on the computer and what it uses (Processes, Performance, Connections, App history, Startup apps, Users,
//! Details, Services) in the Yggdrasil look, light or dark like the rest of the desktop.
//!
//! The numbers are read in a background thread (once a second by default; the speed can be changed or paused), so the window
//! stays smooth; the graphics cards are asked only while a tab that shows them is open (Processes, Details, Performance),
//! the network per process only while Processes shows in a window that is drawn, the connections and services only
//! while their tab does.
//! Ctrl+Shift+Esc opens it, or brings an open one to the front.

mod busy;
mod connections;
mod demo;
mod desk;
mod drm;
mod efficiency;
mod front;
mod gpu;
mod net;
mod nvml;
mod ollama;
mod procs;
mod record;
mod sensors;
mod services;
mod startup;
mod sys;

use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Sense, Stroke, StrokeKind};
use front::{gpu_names, heat, tones};
use procs::{Group, Kind, Proc};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use yggdrasil_ui::theme::{self, Palette};
use yggdrasil_ui::{chrome, focus, sysicon, table, widgets, winsize};

const APP_ID: &str = "yggdrasil-taskmanager";
/// How often the disks are asked how they are (udisks itself looks every ten minutes).
const HEALTH: Duration = Duration::from_secs(60);
const HISTORY: usize = 60;
const ROW_H: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Processes,
    Performance,
    Connections,
    History,
    Startup,
    Users,
    Details,
    Services,
}

const TABS: [(Tab, &str); 8] = [
    (Tab::Processes, "Processes"),
    (Tab::Performance, "Performance"),
    (Tab::Connections, "Connections"),
    (Tab::History, "App history"),
    (Tab::Startup, "Startup apps"),
    (Tab::Users, "Users"),
    (Tab::Details, "Details"),
    (Tab::Services, "Services"),
];

impl Tab {
    fn code(self) -> u8 {
        TABS.iter().position(|(t, _)| *t == self).unwrap_or(0) as u8
    }
    fn from_code(c: u8) -> Tab {
        TABS.get(c as usize).map(|t| t.0).unwrap_or(Tab::Processes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Speed {
    High,
    Normal,
    Low,
    Paused,
}

impl Speed {
    fn ms(self) -> u64 {
        match self {
            Speed::High => 500,
            Speed::Normal => 1000,
            Speed::Low => 4000,
            Speed::Paused => 0,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Speed::High => "High (twice a second)",
            Speed::Normal => "Normal (every second)",
            Speed::Low => "Low (every 4 seconds)",
            Speed::Paused => "Paused",
        }
    }
}

// ---------------------------------------------------------------- what the background thread keeps

/// A disk's active time, read rate and write rate over the last minute.
type DiskHistory = (VecDeque<f32>, VecDeque<f32>, VecDeque<f32>);
/// One entry of the Performance tab's list: which, title, the line under it, colour, its history and the graph's top.
type PerfEntry<'a> = (PerfItem, String, String, Color32, &'a VecDeque<f32>, f32);

#[derive(Default)]
struct History {
    cpu: VecDeque<f32>,
    cores: Vec<VecDeque<f32>>,
    mem: VecDeque<f32>,
    disks: HashMap<String, DiskHistory>,
    nets: HashMap<String, (VecDeque<f32>, VecDeque<f32>)>,
    gpus: HashMap<String, GpuHistory>,
}

/// A graphics card over the last minute: busy share, each engine's, and memory in use (bytes).
#[derive(Default)]
struct GpuHistory {
    util: VecDeque<f32>,
    engines: Vec<(String, VecDeque<f32>)>,
    mem_ctrl: VecDeque<f32>,
    dedicated: VecDeque<f32>,
    shared: VecDeque<f32>,
}

impl GpuHistory {
    fn engine(&self, name: &str) -> Option<&VecDeque<f32>> {
        self.engines.iter().find(|e| e.0 == name).map(|e| &e.1)
    }
}

fn push(q: &mut VecDeque<f32>, v: f32) {
    if q.len() >= HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

#[derive(Clone, Debug, Default)]
struct Session {
    uid: u32,
    user: String,
    state: String,
}

#[derive(Default)]
struct Data {
    procs: Vec<Proc>,
    groups: Vec<Group>,
    sys: sys::Snapshot,
    gpu: gpu::Snapshot,
    hist: History,
    services: Vec<services::Service>,
    services_at: Option<Instant>,
    startup: Vec<startup::Item>,
    startup_at: Option<Instant>,
    sessions: Vec<Session>,
    sessions_at: Option<Instant>,
    /// Who is connected to what (connections.rs), once it was looked at; and whether Linux refused to say.
    links: Option<Vec<connections::Link>>,
    links_refused: bool,
    /// The record (record.rs), once App history was open.
    record: Option<record::Kept>,
    /// The processor's temperature, that of the disk whose page is open, and what the disks say of themselves (sensors.rs).
    cpu_temp: Option<f32>,
    disk_temp: Option<(String, f32)>,
    health: HashMap<String, sensors::Health>,
    threads: u64,
    generation: u64,
}

struct Shared {
    data: Mutex<Data>,
    tab: AtomicU8,
    interval_ms: AtomicU64,
    refresh_now: AtomicBool,
    /// A graphics card's own page is open on the Performance tab.
    gpu_page: AtomicBool,
    /// The disk whose page is open there, or usize::MAX.
    disk_page: AtomicUsize,
    /// App history shows the record.
    record_page: AtomicBool,
    /// The part of the record that App history shows.
    view: Mutex<record::View>,
    /// When the window last drew a frame (milliseconds after `born`): eframe draws none while the window is minimized or
    /// covered, so the network per process is not read then.
    drawn_ms: AtomicU64,
    born: Instant,
}

impl Shared {
    fn new(data: Data, tab: Tab, perf: PerfItem) -> Shared {
        Shared {
            data: Mutex::new(data),
            tab: AtomicU8::new(tab.code()),
            interval_ms: AtomicU64::new(Speed::Normal.ms()),
            refresh_now: AtomicBool::new(false),
            gpu_page: AtomicBool::new(matches!(perf, PerfItem::Gpu(_))),
            disk_page: AtomicUsize::new(perf.disk()),
            record_page: AtomicBool::new(false),
            view: Default::default(),
            drawn_ms: AtomicU64::new(0),
            born: Instant::now(),
        }
    }

    fn ms(&self) -> u64 {
        self.born.elapsed().as_millis() as u64
    }

    /// The window drew a frame since the last look (with some slack): it shows.
    fn drawn_lately(&self) -> bool {
        let wait = self.interval_ms.load(Ordering::Relaxed).max(1000);
        self.ms().saturating_sub(self.drawn_ms.load(Ordering::Relaxed)) <= wait + 1500
    }
}

fn parse_sessions(json: &str) -> Vec<Session> {
    let Ok(serde_json::Value::Array(v)) = serde_json::from_str::<serde_json::Value>(json) else { return vec![] };
    let mut out: Vec<Session> = vec![];
    for s in v {
        let Some(uid) = s.get("uid").and_then(|x| x.as_u64()) else { continue };
        if out.iter().any(|o| o.uid == uid as u32) {
            continue;
        }
        out.push(Session {
            uid: uid as u32,
            user: s.get("user").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            state: s.get("state").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        });
    }
    out
}

fn sampler(shared: Arc<Shared>, ctx: egui::Context) {
    let mut ps = procs::Sampler::new();
    let mut ss = sys::SysSampler::default();
    let mut gs = gpu::GpuSampler::default();
    let mut ns = net::NetSampler::default();
    let apps = desk::Apps::load();
    let me = unsafe { libc::getuid() };
    let mut health_at: Option<Instant> = None;
    let mut record_at: Option<Instant> = None;
    loop {
        let tab = Tab::from_code(shared.tab.load(Ordering::Relaxed));
        let mut procs = ps.sample();
        // the graphics cards only for the tabs that show them
        let want = match tab {
            // (Processes has a tile for each card)
            Tab::Processes => gpu::Want { devices: shared.drawn_lately(), procs: true, ..Default::default() },
            Tab::Details => gpu::Want { procs: true, ..Default::default() },
            Tab::Performance => gpu::Want { devices: true, page: shared.gpu_page.load(Ordering::Relaxed), ..Default::default() },
            // (the record has its own)
            Tab::History => gpu::Want { procs: shared.drawn_lately() && !shared.record_page.load(Ordering::Relaxed), ..Default::default() },
            _ => gpu::Want::default(),
        };
        let gsnap = gs.sample(&procs, me, want);
        if !gsnap.procs.is_empty() {
            for p in procs.iter_mut() {
                p.gpu = gsnap.procs.get(&p.pid).cloned();
            }
        }
        // Efficiency mode, whoever turned it on: only your processes at the lowest priority are asked for their disk class
        if matches!(tab, Tab::Processes | Tab::Details) {
            for p in procs.iter_mut().filter(|p| !p.kernel && (p.uid == me || me == 0)) {
                p.efficient = efficiency::is_in(p.pid, p.nice);
            }
        }
        // the network per process only for the tab that shows it, and only while the window is drawn
        if tab == Tab::Processes && shared.drawn_lately() {
            let rates = ns.sample(&procs, me);
            for p in procs.iter_mut() {
                p.net = rates.get(&p.pid).copied().flatten();
            }
        }
        let links = (tab == Tab::Connections && shared.drawn_lately()).then(|| connections::read(&mut ns, &procs, me));
        let wins = if matches!(tab, Tab::Processes | Tab::Connections | Tab::History | Tab::Users) { desk::windows() } else { vec![] };
        let groups = procs::group(&procs, &wins, me, &|c, t, e| apps.name(c, t, e));
        let snap = ss.sample();
        let now = Instant::now();
        let shows = matches!(tab, Tab::Processes | Tab::Performance) && shared.drawn_lately();
        let cpu_temp = shows.then(|| sensors::processor(std::path::Path::new("/sys/class/hwmon"))).flatten();
        let page = snap.disks.get(shared.disk_page.load(Ordering::Relaxed)).filter(|_| shows && tab == Tab::Performance);
        let disk_temp =
            page.and_then(|d| Some((d.name.clone(), sensors::disk(std::path::Path::new(&format!("/sys/block/{}/device", d.name)))?)));
        if shows && health_at.is_none_or(|t| now.duration_since(t) >= HEALTH) {
            health_at = Some(now);
            let shared = shared.clone();
            std::thread::spawn(move || {
                // (no answer once: what was known of them stays, a warning above all)
                if let Some(health) = sensors::disks() {
                    shared.data.lock().unwrap().health = health;
                }
            });
        }
        let stale = |at: Option<Instant>, secs: u64| at.map(|t| now.duration_since(t) >= Duration::from_secs(secs)).unwrap_or(true);
        let forced = shared.refresh_now.swap(false, Ordering::Relaxed);
        let (svc_due, st_due, ses_due) = {
            let d = shared.data.lock().unwrap();
            (
                tab == Tab::Services && (forced || stale(d.services_at, 5)),
                tab == Tab::Startup && (forced || stale(d.startup_at, 5)),
                tab == Tab::Users && (forced || stale(d.sessions_at, 5)),
            )
        };
        // (a new minute shows soon after it was written)
        let kept = (tab == Tab::History && (forced || stale(record_at, 10))).then(|| {
            let view = *shared.view.lock().unwrap();
            let before = shared.data.lock().unwrap().record.clone();
            record::kept(view, before)
        });
        if kept.is_some() {
            record_at = Some(now);
        }
        let svcs = svc_due.then(services::list);
        let st = st_due.then(startup::list);
        let ses = ses_due.then(|| {
            std::process::Command::new("loginctl")
                .args(["list-sessions", "--output=json", "--no-pager"])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .map(|o| parse_sessions(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or_default()
        });
        {
            let mut d = shared.data.lock().unwrap();
            let h = &mut d.hist;
            push(&mut h.cpu, snap.cpu);
            if h.cores.len() != snap.cores.len() {
                h.cores = vec![VecDeque::new(); snap.cores.len()];
            }
            for (q, v) in h.cores.iter_mut().zip(&snap.cores) {
                push(q, *v);
            }
            push(&mut h.mem, if snap.mem.total > 0 { snap.mem.used() as f32 / snap.mem.total as f32 * 100.0 } else { 0.0 });
            for disk in &snap.disks {
                let e = h.disks.entry(disk.name.clone()).or_default();
                push(&mut e.0, disk.active);
                push(&mut e.1, disk.read_rate as f32);
                push(&mut e.2, disk.write_rate as f32);
            }
            for a in &snap.adapters {
                let e = h.nets.entry(a.name.clone()).or_default();
                push(&mut e.0, a.send_rate as f32);
                push(&mut e.1, a.recv_rate as f32);
            }
            for g in &gsnap.devices {
                let e = h.gpus.entry(g.key.clone()).or_default();
                if let Some(u) = g.util {
                    push(&mut e.util, u);
                }
                for (name, u) in &g.engines {
                    match e.engines.iter_mut().find(|x| &x.0 == name) {
                        Some(x) => push(&mut x.1, *u),
                        None => {
                            let mut q = VecDeque::new();
                            push(&mut q, *u);
                            e.engines.push((name.clone(), q));
                        }
                    }
                }
                if let Some(m) = g.mem_ctrl {
                    push(&mut e.mem_ctrl, m);
                }
                if let Some(m) = g.dedicated {
                    push(&mut e.dedicated, m as f32);
                }
                if let Some(m) = g.shared {
                    push(&mut e.shared, m as f32);
                }
            }
            d.threads = procs.iter().filter(|p| !p.kernel).map(|p| p.threads as u64).sum();
            d.procs = procs;
            d.groups = groups;
            d.sys = snap;
            (d.cpu_temp, d.disk_temp) = (cpu_temp, disk_temp);
            if want.devices || want.procs {
                d.gpu = gsnap;
            }
            if let Some(links) = links {
                (d.links_refused, d.links) = (links.is_none(), links);
            }
            if kept.is_some() {
                d.record = kept;
            }
            if let Some(s) = svcs {
                d.services = s;
                d.services_at = Some(now);
            }
            if let Some(s) = st {
                d.startup = s;
                d.startup_at = Some(now);
            }
            if let Some(s) = ses {
                d.sessions = s;
                d.sessions_at = Some(now);
            }
            d.generation += 1;
        }
        ctx.request_repaint();
        // wait for the next look; a tab change or a "refresh now" cuts the wait short
        let start = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let ms = shared.interval_ms.load(Ordering::Relaxed);
            if shared.refresh_now.load(Ordering::Relaxed) || shared.tab.load(Ordering::Relaxed) != tab.code() {
                break;
            }
            if ms > 0 && start.elapsed() >= Duration::from_millis(ms) {
                break;
            }
        }
    }
}

// ---------------------------------------------------------------- formatting

fn mb(bytes: u64) -> String {
    let m = bytes as f64 / 1_048_576.0;
    if m >= 1024.0 * 10.0 {
        format!("{:.1} GB", m / 1024.0)
    } else {
        format!("{m:.1} MB")
    }
}

fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e12 {
        format!("{:.1} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{b:.0} B")
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
}

fn rate(bps: f64) -> String {
    let m = bps / 1_048_576.0;
    if m >= 0.05 || bps == 0.0 {
        format!("{m:.1} MB/s")
    } else {
        format!("{:.0} KB/s", bps / 1024.0)
    }
}

fn bits(bytes_per_s: f64) -> String {
    let b = bytes_per_s * 8.0;
    if b >= 1e9 {
        format!("{:.1} Gbps", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} Mbps", b / 1e6)
    } else {
        format!("{:.0} Kbps", b / 1e3)
    }
}

/// A process's network rate as Windows writes it (megabits per second); a dash where it cannot be known.
fn net_text(v: Option<f64>) -> String {
    let Some(bytes) = v else { return "\u{2014}".into() };
    let mbps = bytes * 8.0 / 1e6;
    if mbps >= 1000.0 {
        format!("{:.1} Gbps", mbps / 1000.0)
    } else if mbps == 0.0 {
        "0 Mbps".into()
    } else {
        // a little is not nothing
        format!("{:.1} Mbps", mbps.max(0.1))
    }
}

/// What the Network column counts, on its title.
const NET_TIP: &str = "What each process sent and received over TCP since the last look. QUIC (HTTP/3) and other UDP \
traffic is not seen: Linux counts no bytes per UDP socket. Connections inside the computer are left out. \
\u{2014}: another account's process (Linux shows its connections only to root).";

fn duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (d, h, m, s) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d > 0 {
        format!("{d}:{h:02}:{m:02}:{s:02}")
    } else {
        format!("{h}:{m:02}:{s:02}")
    }
}

fn degrees(celsius: f32) -> String {
    format!("{celsius:.0} °C")
}

/// "36 hours", "71 days".
fn powered(hours: u64) -> String {
    match hours {
        1 => "1 hour".into(),
        0..48 => format!("{hours} hours"),
        _ => format!("{} days", hours / 24),
    }
}

fn priority(nice: i64) -> &'static str {
    match nice {
        i64::MIN..=-10 => "Realtime-like",
        -9..=-5 => "High",
        -4..=-1 => "Above normal",
        0 => "Normal",
        1..=9 => "Below normal",
        _ => "Low",
    }
}

// ---------------------------------------------------------------- tables

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Col {
    Name,
    Status,
    Cpu,
    Mem,
    Disk,
    Pid,
    User,
    Threads,
    Priority,
    Cmd,
    Started,
    CpuTime,
    Read,
    Written,
    Desc,
    Startup,
    Kind,
    Gpu,
    GpuEngine,
    GpuMem,
    GpuShared,
    Net,
    Far,
    Port,
}

#[derive(Clone, Copy)]
struct Column {
    col: Col,
    title: &'static str,
    /// 0 = takes what is left.
    width: f32,
    right: bool,
    /// Shown when the title is pointed at.
    tip: Option<&'static str>,
}

const fn c(col: Col, title: &'static str, width: f32, right: bool) -> Column {
    Column { col, title, width, right, tip: None }
}

impl Column {
    const fn tip(self, tip: &'static str) -> Column {
        Column { tip: Some(tip), ..self }
    }
}

fn widths(cols: &[Column], total: f32) -> Vec<f32> {
    let fixed: f32 = cols.iter().map(|c| c.width).sum();
    let flex = cols.iter().filter(|c| c.width == 0.0).count().max(1) as f32;
    cols.iter().map(|c| if c.width == 0.0 { ((total - fixed) / flex).max(FLEX_LEAST) } else { c.width }).collect()
}

/// The header row: titles that sort when clicked, where there is a `sort`.
fn header(ui: &mut egui::Ui, pal: &Palette, cols: &[Column], mut sort: Option<&mut (Col, bool)>) {
    let h = 30.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let w = widths(cols, rect.width());
    let mut x = rect.left();
    for (col, cw) in cols.iter().zip(w) {
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cw, h));
        let mut resp =
            ui.interact(cell, ui.scope_id().with(("hdr", col.title)), if sort.is_some() { Sense::click() } else { Sense::hover() });
        if let Some(tip) = col.tip {
            resp = resp.on_hover_text(tip);
        }
        if sort.is_some() && resp.hovered() {
            ui.painter().rect_filled(cell, CornerRadius::ZERO, pal.hover);
        }
        if let Some(sort) = sort.as_deref_mut().filter(|_| resp.clicked()) {
            if sort.0 == col.col {
                sort.1 = !sort.1;
            } else {
                *sort = (
                    col.col,
                    !matches!(
                        col.col,
                        Col::Name
                            | Col::User
                            | Col::Status
                            | Col::Cmd
                            | Col::Desc
                            | Col::Kind
                            | Col::Startup
                            | Col::GpuEngine
                            | Col::Far
                            | Col::Port
                    ),
                );
            }
        }
        let sorted = sort.as_deref().filter(|s| s.0 == col.col).map(|s| s.1);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ColumnHeader, true, col.title));
        resp.ctx.accesskit_node_builder(resp.id, |node| {
            use egui::accesskit::SortDirection::{Ascending, Descending};
            if let Some(down) = sorted {
                node.set_sort_direction(if down { Descending } else { Ascending });
            }
        });
        let align = if col.right { Align2::RIGHT_BOTTOM } else { Align2::LEFT_BOTTOM };
        let tx = if col.right { cell.right() - 8.0 } else { cell.left() + 8.0 };
        let p = ui.painter().with_clip_rect(cell);
        p.text(
            pos2(tx, cell.bottom() - 6.0),
            align,
            col.title,
            FontId::proportional(12.0),
            if sorted.is_some() { pal.accent } else { pal.dim },
        );
        if let Some(down) = sorted {
            // a small triangle: up when ascending
            let cx = if col.right { cell.left() + 10.0 } else { cell.right() - 10.0 };
            let cy = cell.bottom() - 12.0;
            let pts = if down {
                vec![pos2(cx - 4.0, cy - 2.0), pos2(cx + 4.0, cy - 2.0), pos2(cx, cy + 3.0)]
            } else {
                vec![pos2(cx - 4.0, cy + 3.0), pos2(cx + 4.0, cy + 3.0), pos2(cx, cy - 2.0)]
            };
            ui.painter().add(egui::Shape::convex_polygon(pts, pal.accent, Stroke::NONE));
        }
        x += cw;
    }
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, pal.border));
}

/// The cells of a line, one for each column.
fn cells(widths: &[f32], line: Rect) -> Vec<Rect> {
    let mut x = line.left();
    let cell = |w: &f32| {
        x += w;
        Rect::from_x_y_ranges(x - w..=x, line.y_range())
    };
    widths.iter().map(cell).collect()
}

/// One cell of text, cut at the cell's edge.
fn cell_text(ui: &egui::Ui, pal: &Palette, rect: Rect, text: &str, right: bool, color: Option<Color32>) {
    written(ui, pal, rect, text, right, color);
}

/// The same, and where the words end.
fn written(ui: &egui::Ui, pal: &Palette, rect: Rect, text: &str, right: bool, color: Option<Color32>) -> f32 {
    let p = ui.painter().with_clip_rect(rect.shrink2(vec2(4.0, 0.0)));
    let (pos, al) = if right {
        (pos2(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER)
    } else {
        (pos2(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER)
    };
    p.text(pos, al, text, FontId::proportional(13.0), color.unwrap_or(pal.text)).right().min(rect.right())
}

/// A heading in a table: its words, and how many lines stand under it.
fn section(ui: &egui::Ui, pal: &Palette, rect: Rect, resp: &egui::Response, title: &str, n: usize) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{title} ({n})")));
    let p = ui.painter();
    let named = p.text(rect.left_center() + vec2(8.0, 2.0), Align2::LEFT_CENTER, title, FontId::proportional(13.5), pal.text);
    let n = p.layout_no_wrap(n.to_string(), FontId::proportional(11.5), pal.dim);
    let chip = Rect::from_min_size(pos2(named.right() + 8.0, named.center().y - 8.0), vec2(n.size().x + 12.0, 16.0));
    p.rect_filled(chip, CornerRadius::same(8), pal.hover);
    p.galley(chip.center() - n.size() / 2.0, n, pal.dim);
}

fn triangle(ui: &egui::Ui, pal: &Palette, center: egui::Pos2, open: bool) {
    let pts = if open {
        vec![pos2(center.x - 4.0, center.y - 2.0), pos2(center.x + 4.0, center.y - 2.0), pos2(center.x, center.y + 3.0)]
    } else {
        vec![pos2(center.x - 2.0, center.y - 4.0), pos2(center.x - 2.0, center.y + 4.0), pos2(center.x + 3.0, center.y)]
    };
    ui.painter().add(egui::Shape::convex_polygon(pts, pal.dim, Stroke::NONE));
}

// ---------------------------------------------------------------- what the user asked for

#[derive(Clone, Debug, PartialEq)]
enum Act {
    /// End (SIGTERM) or force (SIGKILL) these processes; `tree`: they are a whole tree.
    Signal {
        pids: Vec<u32>,
        sig: i32,
        what: String,
    },
    Renice {
        pid: u32,
        nice: i64,
    },
    Service(services::Service, services::Action),
    Startup(startup::Item, bool),
    Focus(String),
    Open(String),
    /// Efficiency mode on or off for these processes of yours (pid, when it started), an app's or one.
    Efficiency {
        procs: Vec<(u32, u64)>,
        on: bool,
        name: String,
    },
    /// The record of App history: on or off, how many days it goes back, and its end.
    Record(bool),
    RecordDays(u32),
    DeleteRecord,
}

/// The Efficiency mode item of a context menu.
struct EffItem {
    on: bool,
    /// Why it cannot be used here, when it cannot.
    blocked: Option<&'static str>,
    /// Your own processes among them (pid, when it started), the app's first.
    procs: Vec<(u32, u64)>,
    name: String,
}

fn efficiency_menu(ui: &mut egui::Ui, item: &EffItem, acts: &mut Vec<Act>) {
    let mut on = item.on;
    let resp = ui.add_enabled(item.blocked.is_none(), egui::Checkbox::new(&mut on, "Efficiency mode"));
    let resp = match item.blocked {
        Some(why) => resp.on_disabled_hover_text(why),
        None => resp.on_hover_text(
            "The lowest processor priority and the idle disk class: it runs and uses the disk when nothing else needs them.",
        ),
    };
    if resp.changed() {
        acts.push(Act::Efficiency { procs: item.procs.clone(), on, name: item.name.clone() });
        ui.close();
    }
}

/// A small green leaf, Windows' sign for Efficiency mode.
fn leaf(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    // a lens between two tips on the diagonal, and a short stem
    let (a, b) = (center + vec2(-4.5, 4.5), center + vec2(5.0, -5.0));
    let side = vec2(1.0, 1.0).normalized() * 3.6;
    let bulge = |i: i32| (std::f32::consts::PI * i as f32 / 8.0).sin();
    let mut pts: Vec<egui::Pos2> = (0..=8).map(|i| a + (b - a) * (i as f32 / 8.0) + side * bulge(i)).collect();
    pts.extend((1..8).rev().map(|i| a + (b - a) * (i as f32 / 8.0) - side * bulge(i)));
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    painter.line_segment([a, a + vec2(-2.5, 2.5)], Stroke::new(1.5, color));
}

/// Where a name may stand in its column `cell`, `from` its left edge: what the process is in keeps its room behind it, the words of
/// Efficiency mode only in a wide column (its leaf always).
fn name_cell(ui: &egui::Ui, cell: Rect, from: f32, suspended: bool, efficient: bool) -> Rect {
    let wide = |words: &str| ui.painter().layout_no_wrap(words.into(), FontId::proportional(13.0), Color32::WHITE).size().x + 12.0;
    let keep = match () {
        _ if suspended => wide("Suspended"),
        _ if efficient && cell.width() >= 240.0 => wide("Efficiency mode") + 18.0,
        _ if efficient => 24.0,
        _ => 0.0,
    };
    Rect::from_min_max(pos2(cell.left() + from, cell.top()), pos2((cell.right() - keep).max(cell.left() + from), cell.bottom()))
}

/// The Status cell, or what follows a name: suspended, or a leaf and "Efficiency mode"; `sel` is a selected row's.
fn status_cell(ui: &egui::Ui, pal: &Palette, rect: Rect, sel: bool, suspended: bool, efficient: bool) {
    if suspended {
        cell_text(ui, pal, rect, "Suspended", false, Some(if sel { pal.amber_on_select() } else { pal.amber }));
    } else if efficient {
        leaf(&ui.painter().with_clip_rect(rect), pos2(rect.left() + 15.0, rect.center().y), pal.green);
        cell_text(ui, pal, Rect::from_min_max(pos2(rect.left() + 18.0, rect.top()), rect.max), "Efficiency mode", false, Some(pal.green));
    }
}

/// What a program uses, as a screen reader says it.
fn uses(cpu: f32, mem: u64, disk: f64, net: Option<f64>, gpu: Option<f32>, gpu_mem: Option<u64>) -> String {
    let mut all = format!("CPU {cpu:.1}%, memory {}, disk {}", mb(mem), rate(disk));
    if net.is_some() {
        all += &format!(", network {}", net_text(net));
    }
    all + &gpu_words(gpu, gpu_mem)
}

fn gpu_words(gpu: Option<f32>, gpu_mem: Option<u64>) -> String {
    let share = gpu.map(|_| format!(", GPU {}", gpu_pct(gpu)));
    let mem = gpu_mem.map(|_| format!(", GPU memory {}", opt_mb(gpu_mem)));
    [share, mem].into_iter().flatten().collect()
}

struct Confirm {
    title: String,
    text: String,
    act: Act,
    /// Its processes, as they were when it was asked.
    seen: Vec<procs::Seen>,
}

struct RunDialog {
    cmd: String,
    admin: bool,
    error: String,
    focus: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PerfItem {
    Cpu,
    Mem,
    Disk(usize),
    Net(usize),
    Gpu(usize),
}

impl PerfItem {
    /// The disk it is, or usize::MAX.
    fn disk(self) -> usize {
        if let PerfItem::Disk(i) = self {
            i
        } else {
            usize::MAX
        }
    }
}

struct App {
    shared: Arc<Shared>,
    tab: Tab,
    speed: Speed,
    search: String,
    proc_sort: (Col, bool),
    detail_sort: (Col, bool),
    hist_sort: (Col, bool),
    svc_sort: (Col, bool),
    link_sort: (Col, bool),
    startup_sort: (Col, bool),
    expanded: HashSet<u32>,
    /// Details: each process under the one that started it, and the ones that keep theirs to themselves.
    tree: bool,
    closed: HashSet<u32>,
    sel_pid: Option<u32>,
    /// On Processes: that process alone, in its opened-out group, not the group it is the first of.
    sel_child: bool,
    /// The chosen process has a line on this tab now (not when the search hides it, say).
    sel_shown: bool,
    /// A program was clicked: in a narrow window its pane is over the list, until it is closed.
    pane_open: bool,
    /// When it came there, in the window's own time.
    pane_at: f64,
    /// The tab that was last moved into sight, and the room there was.
    tab_seen: Option<(Tab, i32)>,
    /// A tile was opened with the keyboard: the entry of the page's list has it next.
    to_entry: bool,
    foot_high: f32,
    /// The system and an account can have a service of the same name.
    sel_service: Option<(services::Scope, String)>,
    sel_startup: Option<String>,
    /// A connection, by its socket.
    sel_link: Option<u64>,
    /// An app of App history (its first process), and a line of Users (the account, and an app of theirs).
    sel_hist: Option<u32>,
    sel_user: Option<(u32, Option<u32>)>,
    /// App history shows the record; None: when it is on.
    busy_shown: Option<bool>,
    busy_sort: (Col, bool),
    sel_busy: Option<String>,
    /// The part of it that is shown, those before it ("Look closer"), and the chosen moment in it (None: the newest).
    view: record::View,
    wider: Vec<record::View>,
    moment: Option<i64>,
    perf: PerfItem,
    per_core: bool,
    confirm: Option<Confirm>,
    run: Option<RunDialog>,
    props: Option<u32>,
    note: Option<(String, Instant)>,
    apps: desk::Apps,
    cpu_info: sys::CpuInfo,
    me: u32,
    results: Arc<Mutex<Vec<String>>>,
    /// The processes in Efficiency mode (pid, when it started) and what they had before.
    efficient: HashMap<(u32, u64), efficiency::Saved>,
    /// `--demo`: the numbers are made up (demo.rs), and nothing is done to a program.
    made_up: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext, tab: Tab, perf: PerfItem) -> App {
        let shared = Arc::new(Shared::new(Data::default(), tab, perf));
        let s = shared.clone();
        let ctx = cc.egui_ctx.clone();
        std::thread::Builder::new().name("sampler".into()).spawn(move || sampler(s, ctx)).expect("sampler thread");
        App::showing(shared, tab, perf)
    }

    /// The window of what `shared` has.
    fn showing(shared: Arc<Shared>, tab: Tab, perf: PerfItem) -> App {
        App {
            shared,
            tab,
            speed: Speed::Normal,
            search: String::new(),
            proc_sort: (Col::Name, false),
            detail_sort: (Col::Name, false),
            hist_sort: (Col::CpuTime, true),
            svc_sort: (Col::Name, false),
            link_sort: (Col::Name, false),
            startup_sort: (Col::Name, false),
            expanded: HashSet::new(),
            tree: false,
            closed: HashSet::new(),
            sel_pid: None,
            sel_child: false,
            sel_shown: false,
            pane_open: false,
            pane_at: 0.0,
            tab_seen: None,
            to_entry: false,
            foot_high: 36.0,
            sel_service: None,
            sel_startup: None,
            sel_link: None,
            sel_hist: None,
            sel_user: None,
            busy_shown: None,
            busy_sort: (Col::Cpu, true),
            sel_busy: None,
            view: Default::default(),
            wider: vec![],
            moment: None,
            perf,
            per_core: false,
            confirm: None,
            run: None,
            props: None,
            note: None,
            apps: desk::Apps::load(),
            cpu_info: sys::cpu_info(),
            me: unsafe { libc::getuid() },
            results: Arc::new(Mutex::new(vec![])),
            efficient: HashMap::new(),
            made_up: false,
        }
    }

    /// The Efficiency mode item for an app's processes (its own first) or one process: turning it off touches only the
    /// ones in it.
    fn eff_item(&self, name: &str, members: &[&Proc]) -> EffItem {
        let on = members.first().is_some_and(|p| p.efficient);
        let own: Vec<&&Proc> = members.iter().filter(|p| !p.kernel && (p.uid == self.me || self.me == 0) && (!on || p.efficient)).collect();
        let blocked = if own.is_empty() {
            Some("Only for your own programs.")
        } else if members.iter().any(|p| procs::is_critical(p)) {
            Some("Not for the desktop's or the system's own processes: everything would slow down with them.")
        } else {
            None
        };
        EffItem { on, blocked, procs: own.iter().map(|p| (p.pid, p.started.to_bits())).collect(), name: name.to_string() }
    }

    fn open(&mut self, tab: Tab) {
        self.tab = tab;
        self.shared.tab.store(tab.code(), Ordering::Relaxed);
    }

    fn page(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        match self.tab {
            Tab::Processes => self.front(ui, pal, data, acts),
            Tab::Performance => self.performance(ui, pal, data, acts),
            Tab::Connections => self.connections(ui, pal, data),
            Tab::History => self.history(ui, pal, data, acts),
            Tab::Startup => self.startup(ui, pal, data, acts),
            Tab::Users => self.users(ui, pal, data),
            Tab::Details => self.details(ui, pal, data, acts),
            Tab::Services => self.services(ui, pal, data, acts),
        }
    }

    /// The tabs; with the `room` they have where they do not all fit and go sideways.
    fn tabs(&mut self, ui: &mut egui::Ui, pal: &Palette, room: Option<i32>) {
        for (t, name) in TABS {
            let sel = self.tab == t;
            let words = tab_words(ui, name, if sel { pal.text } else { pal.dim });
            let (rect, resp) = ui.allocate_exact_size(vec2(words.size().x + 18.0, 28.0), Sense::click());
            if sel || resp.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(8), if sel { pal.select } else { pal.hover });
            }
            ui.painter().galley(rect.center() - words.size() / 2.0, words, pal.text);
            table::one_of(&resp, egui::Role::Tab, sel, name);
            // (opened from elsewhere, by a tile say, it may be out of sight)
            if sel && room.is_some() && self.tab_seen != room.map(|r| (t, r)) {
                ui.scroll_to_rect(rect.expand2(vec2(front::FADE, 0.0)), None);
                self.tab_seen = room.map(|r| (t, r));
            }
            if resp.clicked() {
                self.open(t);
            }
        }
    }

    fn search_box(&mut self, ui: &mut egui::Ui, wide: f32) {
        let hint = egui::TextEdit::singleline(&mut self.search)
            .hint_text(if self.tab == Tab::Connections { "Search by name or address" } else { "Search by name or PID" })
            .margin(Margin::symmetric(8, 5))
            .desired_width(wide - 16.0);
        ui.add(hint).accessible_name("Search");
    }

    fn say(&mut self, msg: impl Into<String>) {
        self.note = Some((msg.into(), Instant::now()));
    }

    fn refresh(&self) {
        self.shared.refresh_now.store(true, Ordering::Relaxed);
    }

    /// Asks first when ending something would hurt (another account's process, the session itself, a forced end, a whole tree).
    fn request(&mut self, act: Act, procs: &[Proc]) {
        let seen = match &act {
            Act::Signal { pids, .. } => {
                pids.iter().filter_map(|pid| procs.iter().find(|p| p.pid == *pid)).map(|p| (p.pid, p.started)).collect()
            }
            _ => vec![],
        };
        if let Act::Efficiency { procs: list, on, name } = &act {
            let alive: HashSet<(u32, u64)> = procs.iter().map(|p| (p.pid, p.started.to_bits())).collect();
            self.efficient.retain(|k, _| alive.contains(k));
            // Linux may not let the processor priority come back up (its limit): said before it is turned on, too
            let first = list.first().and_then(|k| procs.iter().find(|p| p.pid == k.0));
            if let (true, Some(p)) = (*on, first) {
                if efficiency::stays_low_for(p.pid, p.nice as i32) {
                    self.confirm = Some(Confirm {
                        title: format!("Efficiency mode for {name}?"),
                        text: "It gets the lowest processor priority and uses the disk only when nothing else does.\n\n\
                               Linux lets you lower a program's priority but not raise it again here (its \"Max nice priority\" \
                               limit), so turning Efficiency mode off later puts its disk priority back, but its processor \
                               priority stays low until it restarts.\n\nDo you want to go ahead?"
                            .into(),
                        act,
                        seen,
                    });
                    return;
                }
            }
        }
        if let Act::Signal { pids, sig, what } = &act {
            let by: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
            let foreign = pids.iter().any(|p| by.get(p).is_some_and(|p| p.uid != self.me));
            let critical: Vec<String> =
                pids.iter().filter_map(|p| by.get(p)).filter(|p| procs::is_critical(p)).map(|p| p.name.clone()).collect();
            if foreign || !critical.is_empty() || *sig == libc::SIGKILL || pids.len() > 1 && what.contains("tree") {
                let mut text = String::new();
                if !critical.is_empty() {
                    text += &format!("{} is part of the desktop or the system itself: ending it can sign you out, stop sound or input, or stop the computer.\n\n", critical.join(", "));
                }
                if foreign {
                    text += "It belongs to the system (another account), so it asks for your password.\n\n";
                }
                if *sig == libc::SIGKILL {
                    text += "Forcing it to end gives it no chance to save anything.\n\n";
                }
                text += "Do you want to go ahead?";
                self.confirm = Some(Confirm { title: format!("{what}?"), text, act, seen });
                return;
            }
        }
        if matches!(act, Act::DeleteRecord) {
            self.confirm = Some(Confirm {
                title: "Delete the record?".into(),
                text: "What was busy until now can no longer be looked up. While the record is on, it begins anew.".into(),
                act,
                seen,
            });
            return;
        }
        if let Act::RecordDays(days) = act {
            if record::older(&record::folder(), record::now(), days) {
                let days = busy::days(days);
                self.confirm = Some(Confirm {
                    title: format!("Keep only {days}?"),
                    text: "What was recorded before that is deleted.".into(),
                    act,
                    seen,
                });
                return;
            }
        }
        self.apply(act, &seen);
    }

    /// Does it. `seen`: the processes it is about, so that a number which another one has by now is left alone.
    fn apply(&mut self, act: Act, seen: &[procs::Seen]) {
        if self.made_up {
            return self.say("A made-up system: nothing is changed.");
        }
        match act {
            Act::Signal { sig, what, .. } => {
                let failed = procs::signal(seen, sig);
                if !failed.is_empty() {
                    // another account's: through polkit (pkexec asks for the password)
                    let sig_name = if sig == libc::SIGKILL {
                        "KILL"
                    } else if sig == libc::SIGSTOP {
                        "STOP"
                    } else if sig == libc::SIGCONT {
                        "CONT"
                    } else {
                        "TERM"
                    };
                    let mut args = vec!["kill".to_string(), "-s".into(), sig_name.into()];
                    args.extend(failed.iter().map(|p| p.to_string()));
                    self.spawn_checked("pkexec", args, format!("{what}: not allowed"));
                } else {
                    self.say(format!("{what}: done"));
                }
                self.refresh();
            }
            Act::Renice { pid, nice } => {
                let r = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, nice as libc::c_int) };
                if r != 0 {
                    self.spawn_checked(
                        "pkexec",
                        vec!["renice".into(), "-n".into(), nice.to_string(), "-p".into(), pid.to_string()],
                        "Priority: not allowed".into(),
                    );
                } else {
                    self.say(format!("Priority set to {}", priority(nice)));
                }
                self.refresh();
            }
            Act::Record(on) => {
                let verb = if on { "enable" } else { "disable" };
                let args = ["--user", verb, "--now", record::UNIT].map(String::from).into();
                let fail = if on { "The record could not be turned on." } else { "The record could not be turned off." };
                self.spawn_checked("systemctl", args, fail.into());
            }
            Act::RecordDays(days) => {
                match record::keep_days(days) {
                    Ok(()) => record::forget(&record::folder(), record::now(), days),
                    Err(e) => self.say(format!("This could not be saved: {e}")),
                }
                self.refresh();
            }
            Act::DeleteRecord => {
                if let Err(e) = record::delete(&record::folder()) {
                    self.say(format!("The record could not be deleted: {e}"));
                }
                self.moment = None;
                self.refresh();
            }
            Act::Service(s, a) => {
                let results = self.results.clone();
                let shared = self.shared.clone();
                self.say(format!(
                    "{} {}...",
                    match a {
                        services::Action::Start => "Starting",
                        services::Action::Stop => "Stopping",
                        services::Action::Restart => "Restarting",
                        services::Action::Enable => "Switching on",
                        services::Action::Disable => "Switching off",
                    },
                    s.name
                ));
                std::thread::spawn(move || {
                    if let Err(e) = services::run(&s, a) {
                        results.lock().unwrap().push(e);
                    }
                    shared.refresh_now.store(true, Ordering::Relaxed);
                });
            }
            Act::Startup(item, on) => {
                match startup::set(&item, on) {
                    Ok(()) => self.say(format!(
                        "{} {}",
                        item.name,
                        if on { "starts when you sign in" } else { "no longer starts when you sign in" }
                    )),
                    Err(e) => self.say(e),
                }
                self.refresh();
            }
            Act::Focus(addr) => {
                desk::focus_window(&addr);
            }
            Act::Open(target) => {
                let _ = std::process::Command::new("xdg-open")
                    .arg(target)
                    .stdin(std::process::Stdio::null())
                    .spawn()
                    .map(|mut c| std::thread::spawn(move || c.wait()));
            }
            Act::Efficiency { procs: list, on: true, name } => {
                let mut done = 0;
                for k in list {
                    if let Ok(saved) = efficiency::turn_on(k.0) {
                        // one in it already (on its own, then its app) keeps what it had before the first time
                        self.efficient.entry(k).or_insert(saved);
                        done += 1;
                    }
                }
                self.say(if done > 0 {
                    format!("{name} is in Efficiency mode")
                } else {
                    format!("Efficiency mode for {name}: not allowed")
                });
                self.refresh();
            }
            Act::Efficiency { procs: list, on: false, name } => {
                // a helper the app started since it went in has no record of its own: it goes back to what the app had; one
                // put in before this Task Manager opened, to the defaults (nice 0, the disk class that follows the nice)
                let app = list.first().and_then(|k| self.efficient.get(k)).map(|s| s.for_child());
                let (mut back, mut failed) = (efficiency::Back::default(), false);
                for k in list {
                    let saved = self.efficient.remove(&k).or_else(|| app.clone()).unwrap_or_default();
                    match efficiency::turn_off(k.0, &saved) {
                        Ok(b) => back = back.and(b),
                        Err(_) => failed = true,
                    }
                }
                self.say(efficiency::off_note(&name, back, failed));
                self.refresh();
            }
        }
    }

    /// Runs a helper in the background; a failure shows as a note.
    fn spawn_checked(&self, prog: &str, args: Vec<String>, fail: String) {
        let results = self.results.clone();
        let shared = self.shared.clone();
        let prog = prog.to_string();
        std::thread::spawn(move || {
            let ok = std::process::Command::new(&prog)
                .args(&args)
                .stdin(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                results.lock().unwrap().push(fail);
            }
            shared.refresh_now.store(true, Ordering::Relaxed);
        });
    }

    fn matches(&self, text: &str) -> bool {
        self.search.is_empty() || text.to_lowercase().contains(&self.search.to_lowercase())
    }
}

/// Starts a program as Windows' "Run new task" does: a folder or web address opens, anything else runs as a command line.
fn run_task(cmd: &str, admin: bool) -> Result<(), String> {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return Err("Type a program, folder or address.".into());
    }
    let expanded = if let Some(rest) = cmd.strip_prefix('~') {
        format!("{}{rest}", std::env::var("HOME").unwrap_or_default())
    } else {
        cmd.to_string()
    };
    let is_place = std::path::Path::new(&expanded).exists() && !std::path::Path::new(&expanded).is_file()
        || cmd.starts_with("http://")
        || cmd.starts_with("https://");
    let mut c = if is_place && !admin {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&expanded);
        c
    } else {
        let first = cmd.split_whitespace().next().unwrap_or("");
        let found = first.contains('/') && std::path::Path::new(first).exists()
            || std::env::var("PATH").unwrap_or_default().split(':').any(|d| std::path::Path::new(d).join(first).is_file());
        if !found {
            return Err(format!("Cannot find \"{first}\". Check the name and try again."));
        }
        let mut c = std::process::Command::new(if admin { "pkexec" } else { "sh" });
        if admin {
            c.args(["sh", "-c", cmd]);
        } else {
            c.args(["-c", cmd]);
        }
        c
    };
    use std::os::unix::process::CommandExt;
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).process_group(0);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

// ---------------------------------------------------------------- the window

const SIZES: winsize::Sizes = winsize::Sizes { usual: [1100.0, 720.0], least: [600.0, 480.0] };

/// What the tables of Connections, App history, Startup apps and Services need to show all of their columns.
const TABLE_LEAST: f32 = 736.0;
/// The same of a column that takes what is left.
const FLEX_LEAST: f32 = 120.0;

fn tab_words(ui: &egui::Ui, name: &str, color: Color32) -> Arc<egui::Galley> {
    ui.painter().layout_no_wrap(name.into(), FontId::proportional(13.5), color)
}

/// How wide all the tabs are, side by side.
fn tabs_width(ui: &egui::Ui) -> f32 {
    TABS.iter().map(|(_, name)| tab_words(ui, name, Color32::WHITE).size().x + 18.0 + 4.0).sum()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.shared.drawn_ms.store(self.shared.ms(), Ordering::Relaxed);
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        chrome::resize_edges(&ctx);
        SIZES.keep(&ctx);
        let accent = theme::system_accent();
        let dark = theme::system_dark();
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        sysicon::refresh(&ctx);
        let finished = std::mem::take(&mut *self.results.lock().unwrap());
        for e in finished {
            self.say(e);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh();
        }

        let shared = self.shared.clone();
        if self.made_up {
            demo::look(&shared);
        }
        let data = shared.data.lock().unwrap();
        let mut acts: Vec<Act> = vec![];
        // the chosen process ended: its number may be another one's later
        if self.sel_pid.is_some_and(|pid| !data.procs.iter().any(|p| p.pid == pid)) {
            (self.sel_pid, self.pane_open) = (None, false);
        }

        // the search stands at the strip's end, or over the page where the tabs leave no room; tabs that do not fit either go
        // sideways in the strip
        let mut below = false;
        egui::Panel::top("strip").frame(egui::Frame::new().fill(pal.strip).inner_margin(Margin::symmetric(12, 5))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                chrome::strip_start(ui, &pal);
                ui.spacing_mut().item_spacing.x = 4.0;
                // (the 40 points: some of the strip stays free, to move the window by)
                let (wide, room) = (tabs_width(ui), ui.available_width() - chrome::end_width(ui) - 40.0);
                let fit = wide <= room;
                if fit {
                    self.tabs(ui, &pal, None);
                } else {
                    // (level with the window buttons: a tab is 28 points high)
                    let (row, _) = ui.allocate_exact_size(vec2(room.max(60.0), 28.0), Sense::hover());
                    ui.scope_builder(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                        front::sideways(ui, "tabs", pal.strip, wide, |ui| {
                            ui.horizontal(|ui| self.tabs(ui, &pal, Some(room as i32)));
                        });
                    });
                }
                let room = ui.available_width() - chrome::end_width(ui) - 8.0;
                if self.tab != Tab::Performance {
                    below = !fit || room < 160.0;
                    if !below {
                        // (some of the strip stays free, to move the window by)
                        let wide = (room - 34.0).min(240.0);
                        chrome::drag_area(ui, room - wide);
                        self.search_box(ui, wide);
                    }
                }
                chrome::strip_end(ui, &pal);
            });
        });

        // the page, then the foot under it: Tab goes through them in this order (egui's is the order they are drawn in)
        let rest = ui.available_rect_before_wrap();
        let foot = Rect::from_min_max(pos2(rest.left(), rest.bottom() - self.foot_high), rest.max);
        ui.painter().rect_filled(rest, CornerRadius::ZERO, pal.bg);
        let page = Rect::from_min_max(rest.min + vec2(12.0, 10.0), pos2(rest.right() - 12.0, foot.top() - 8.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(page), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(page.expand2(vec2(12.0, 8.0))));
            if below {
                self.search_box(ui, ui.available_width());
                ui.add_space(4.0);
            }
            // a table that needs more room than there is goes sideways
            let least = match self.tab {
                Tab::Processes | Tab::Performance => 0.0,
                Tab::Users => 520.0,
                Tab::History if self.what_was_busy(&data) => 0.0,
                Tab::Details => self.detail_columns(&data, ui.available_width()).iter().map(|c| c.width).sum::<f32>() + FLEX_LEAST,
                Tab::History if data.gpu.per_process => TABLE_LEAST + 150.0,
                _ => TABLE_LEAST,
            };
            if ui.available_width() < least {
                egui::ScrollArea::horizontal().id_salt(self.tab as u8).auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width(least);
                    self.page(ui, &pal, &data, &mut acts);
                    focus::show(ui);
                });
            } else {
                self.page(ui, &pal, &data, &mut acts);
            }
        });
        ui.painter().rect_filled(foot, CornerRadius::ZERO, pal.strip);
        let inside = foot.shrink2(vec2(12.0, 6.0));
        let used = ui.scope_builder(egui::UiBuilder::new().max_rect(inside), |ui| self.foot(ui, &pal, &data, &mut acts)).response.rect;
        let high = used.height() + 12.0;
        if (high - self.foot_high).abs() > 0.5 {
            self.foot_high = high;
            ctx.request_discard("the foot's height");
        }

        // the properties of a process
        if let Some(pid) = self.props {
            let p = data.procs.iter().find(|p| p.pid == pid).cloned();
            let resp = egui::Modal::new(egui::Id::unique("props")).show(&ctx, |ui| {
                ui.set_width(560.0);
                let Some(p) = p else {
                    ui.label("That process has ended.");
                    return false;
                };
                ui.label(RichText::new(format!("{} (PID {})", p.name, p.pid)).size(17.0).strong());
                ui.add_space(8.0);
                let cwd = std::fs::read_link(format!("/proc/{pid}/cwd"))
                    .map(|x| x.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "(not shown for another account's process)".into());
                let started = data.sys.uptime - p.started;
                egui::Grid::new("props-grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                    for (k, v) in [
                        ("Program", p.exe.clone()),
                        ("Command line", p.cmd.clone()),
                        ("Working folder", cwd),
                        ("Account", p.user.clone()),
                        ("Parent", format!("{}", p.ppid)),
                        ("Status", p.state_text().to_string()),
                        ("Started", format!("{} ago", duration(started))),
                        ("Processor time", duration(p.cpu_time)),
                        ("Memory (its own)", mb(p.mem)),
                        ("Threads", p.threads.to_string()),
                        ("Priority", format!("{} (nice {})", priority(p.nice), p.nice)),
                        ("Read from disk", size(p.read)),
                        ("Written to disk", size(p.written)),
                    ]
                    .into_iter()
                    .chain(
                        p.gpu
                            .as_ref()
                            .map(|g| {
                                let mut mem = vec![];
                                if let Some(m) = g.dedicated {
                                    mem.push(format!("{} on the card", mb(m)));
                                }
                                if let Some(m) = g.shared {
                                    mem.push(format!("{} shared", mb(m)));
                                }
                                let share = if g.engine.is_empty() {
                                    "holds a graphics card".to_string()
                                } else {
                                    format!("{} ({})", gpu_pct(g.util), g.engine)
                                };
                                [
                                    ("Graphics", share),
                                    ("Graphics memory", if mem.is_empty() { "not counted by the driver".into() } else { mem.join(", ") }),
                                    ("Graphics libraries", if g.apis.is_empty() { "none seen".into() } else { g.apis.join(", ") }),
                                ]
                            })
                            .into_iter()
                            .flatten(),
                    ) {
                        ui.label(RichText::new(k).color(pal.dim));
                        ui.add(egui::Label::new(v).wrap());
                        ui.end_row();
                    }
                });
                ui.add_space(10.0);
                let mut close = false;
                ui.horizontal(|ui| {
                    if ui.button("Copy command line").clicked() {
                        ui.ctx().copy_text(p.cmd.clone());
                    }
                    if !p.exe.is_empty() && ui.button("Open file location").clicked() {
                        if let Some(dir) = std::path::Path::new(&p.exe).parent() {
                            acts.push(Act::Open(dir.to_string_lossy().to_string()));
                        }
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
                close
            });
            if resp.inner || resp.should_close() {
                self.props = None;
            }
        }

        // asking first
        let mut agreed = None;
        if let Some(cf) = &self.confirm {
            let (title, text) = (cf.title.clone(), cf.text.clone());
            let mut decided: Option<bool> = None;
            let resp = egui::Modal::new(egui::Id::unique("confirm")).show(&ctx, |ui| {
                ui.set_width(440.0);
                ui.label(RichText::new(&title).size(17.0).strong());
                ui.add_space(8.0);
                ui.label(&text);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Go ahead").color(pal.on(pal.red_fill))).fill(pal.red_fill)).clicked() {
                        decided = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        decided = Some(false);
                    }
                });
            });
            if resp.should_close() && decided.is_none() {
                decided = Some(false);
            }
            if let Some(go) = decided {
                agreed = self.confirm.take().filter(|_| go);
            }
        }

        // Run new task
        let mut close_run = false;
        if let Some(run) = &mut self.run {
            let resp = egui::Modal::new(egui::Id::unique("run")).show(&ctx, |ui| {
                ui.set_width(460.0);
                ui.label(RichText::new("Run new task").size(17.0).strong());
                ui.add_space(6.0);
                ui.label("Type the name of a program, folder or internet address, and it opens.");
                ui.add_space(6.0);
                let te = ui.add(
                    egui::TextEdit::singleline(&mut run.cmd)
                        .desired_width(f32::INFINITY)
                        .hint_text("e.g. ghostty, ~/Documents or https://..."),
                );
                let te = te.accessible_name("What to open");
                if run.focus {
                    te.request_focus();
                    run.focus = false;
                }
                ui.checkbox(&mut run.admin, "Create this task with administrator rights (asks for your password)");
                if !run.error.is_empty() {
                    ui.colored_label(pal.red, &run.error);
                }
                ui.add_space(8.0);
                let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() || enter {
                        match run_task(&run.cmd, run.admin) {
                            Ok(()) => close_run = true,
                            Err(e) => run.error = e,
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close_run = true;
                    }
                });
            });
            if resp.should_close() {
                close_run = true;
            }
        }
        if close_run {
            self.run = None;
            self.refresh();
        }

        // a note at the bottom for a few seconds
        if let Some((msg, at)) = &self.note {
            if at.elapsed() < Duration::from_secs(5) {
                let r = ctx.content_rect();
                // (a long one takes a second line)
                let galley = ctx.fonts_mut(|f| f.layout(msg.clone(), FontId::proportional(13.0), pal.text, r.width() - 44.0));
                let size = vec2(galley.size().x + 28.0, (galley.size().y + 14.0).max(30.0));
                let x = (r.center().x + 100.0).min(r.right() - 8.0 - size.x / 2.0);
                let rect = Rect::from_center_size(pos2(x, r.bottom() - 15.0 - size.y / 2.0), size);
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("note")));
                painter.rect(rect, CornerRadius::same(8), pal.field, Stroke::new(1.0, pal.border), StrokeKind::Inside);
                painter.galley(rect.center() - galley.size() / 2.0, galley, pal.text);
                ctx.request_repaint_after(Duration::from_millis(500));
            } else {
                self.note = None;
            }
        }
        let procs = data.procs.clone();
        drop(data);
        for a in acts {
            self.request(a, &procs);
        }
        // (past `request`, which would ask again)
        if let Some(cf) = agreed {
            self.apply(cf.act, &cf.seen);
        }
        chrome::outline(&ctx, &pal);
        focus::ring(&ctx, &pal);
    }
}

// ---------------------------------------------------------------- tabs

/// The command bar under the title (Run new task and the tab's own buttons).
fn command_bar(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        add(ui);
    });
    ui.add_space(6.0);
}

fn sort_groups(v: &mut [&Group], sort: (Col, bool)) {
    v.sort_by(|a, b| {
        let o = match sort.0 {
            Col::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap_or(std::cmp::Ordering::Equal),
            Col::Mem => a.mem.cmp(&b.mem),
            Col::Disk => a.disk.partial_cmp(&b.disk).unwrap_or(std::cmp::Ordering::Equal),
            Col::Status => a.suspended.cmp(&b.suspended),
            Col::CpuTime => a.cpu_time.partial_cmp(&b.cpu_time).unwrap_or(std::cmp::Ordering::Equal),
            Col::Read => a.read.cmp(&b.read),
            Col::Written => a.written.cmp(&b.written),
            Col::Started => b.started.partial_cmp(&a.started).unwrap_or(std::cmp::Ordering::Equal),
            Col::Gpu => a.gpu.partial_cmp(&b.gpu).unwrap_or(std::cmp::Ordering::Equal),
            Col::GpuEngine => a.gpu_engine.cmp(&b.gpu_engine),
            Col::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
            Col::GpuShared => a.gpu_shared.cmp(&b.gpu_shared),
            Col::Net => a.net.partial_cmp(&b.net).unwrap_or(std::cmp::Ordering::Equal),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        if sort.1 {
            o.reverse()
        } else {
            o
        }
    });
}

fn sort_procs(v: &mut [&Proc], sort: (Col, bool)) {
    v.sort_by(|a, b| {
        let o = match sort.0 {
            Col::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap_or(std::cmp::Ordering::Equal),
            Col::Mem => a.mem.cmp(&b.mem),
            Col::Disk => a.disk.partial_cmp(&b.disk).unwrap_or(std::cmp::Ordering::Equal),
            Col::Pid => a.pid.cmp(&b.pid),
            Col::User => a.user.cmp(&b.user),
            Col::Threads => a.threads.cmp(&b.threads),
            Col::Priority => a.nice.cmp(&b.nice),
            Col::Status => a.state.cmp(&b.state),
            Col::Cmd => a.cmd.cmp(&b.cmd),
            Col::Gpu => gpu_util(a).partial_cmp(&gpu_util(b)).unwrap_or(std::cmp::Ordering::Equal),
            Col::GpuEngine => gpu_engine(a).cmp(gpu_engine(b)),
            Col::GpuMem => a.gpu.as_ref().and_then(|g| g.dedicated).cmp(&b.gpu.as_ref().and_then(|g| g.dedicated)),
            Col::GpuShared => a.gpu.as_ref().and_then(|g| g.shared).cmp(&b.gpu.as_ref().and_then(|g| g.shared)),
            Col::Net => a.net.partial_cmp(&b.net).unwrap_or(std::cmp::Ordering::Equal),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.pid.cmp(&b.pid)),
        };
        if sort.1 {
            o.reverse()
        } else {
            o
        }
    });
}

/// The processes above `pid`, its parent first.
fn above(procs: &[Proc], pid: u32) -> impl Iterator<Item = u32> + '_ {
    let parent = |pid: u32| procs.iter().find(|p| p.pid == pid).map(|p| p.ppid);
    std::iter::successors(parent(pid), move |pid| parent(*pid)).take(procs.len())
}

fn gpu_util(p: &Proc) -> Option<f32> {
    p.gpu.as_ref().and_then(|g| g.util)
}

fn gpu_engine(p: &Proc) -> &str {
    p.gpu.as_ref().map(|g| g.engine.as_str()).unwrap_or("")
}

/// A graphics share for a cell: blank when the process holds no card (not "0%", which would claim it was measured).
fn gpu_pct(v: Option<f32>) -> String {
    v.map(|u| format!("{u:.1}%")).unwrap_or_default()
}

fn opt_mb(v: Option<u64>) -> String {
    v.map(mb).unwrap_or_default()
}

/// The graphics columns a table gets on this machine: none when no card gives per-process numbers; the engine only when
/// there is room; shared memory only when some driver counts it.
fn gpu_columns(data: &Data, width: f32, details: bool) -> Vec<Column> {
    if !data.gpu.per_process {
        return vec![];
    }
    let mut v = vec![c(Col::Gpu, "GPU", 70.0, true)];
    if width >= if details { 1330.0 } else { 930.0 } {
        v.push(c(Col::GpuEngine, "GPU engine", 150.0, false));
    }
    if details || width >= 700.0 {
        v.push(c(Col::GpuMem, "GPU memory", 100.0, true));
    }
    if details && data.procs.iter().any(|p| p.gpu.as_ref().is_some_and(|g| g.shared.is_some())) {
        v.push(c(Col::GpuShared, "Shared GPU", 100.0, true));
    }
    v
}

/// The graphics cells of a row, from column `from` on (with the heat behind the share and the memory).
#[allow(clippy::too_many_arguments)]
fn gpu_cells(
    ui: &egui::Ui,
    pal: &Palette,
    cols: &[Column],
    cells: &[Rect],
    from: usize,
    g: (Option<f32>, &str, Option<u64>, Option<u64>),
    vram: u64,
    color: Option<Color32>,
) {
    for (col, r) in cols.iter().zip(cells).skip(from) {
        match col.col {
            Col::Gpu => {
                ui.painter().rect_filled(r.shrink2(vec2(0.0, 1.0)), CornerRadius::same(4), heat(tones(pal).gpu, g.0.unwrap_or(0.0) / 50.0));
                cell_text(ui, pal, *r, &gpu_pct(g.0), true, color);
            }
            Col::GpuEngine => cell_text(ui, pal, *r, g.1, false, Some(pal.dim)),
            Col::GpuMem => {
                let x = g.2.map(|m| m as f64 / vram.max(1) as f64 * 4.0).unwrap_or(0.0) as f32;
                ui.painter().rect_filled(r.shrink2(vec2(0.0, 1.0)), CornerRadius::same(4), heat(tones(pal).gpu, x));
                cell_text(ui, pal, *r, &opt_mb(g.2), true, color);
            }
            Col::GpuShared => cell_text(ui, pal, *r, &opt_mb(g.3), true, color),
            _ => {}
        }
    }
}

/// How many programs a section has and what they use together.
struct Sum {
    n: usize,
    cpu: f32,
    mem: u64,
    disk: f64,
    net: Option<f64>,
    gpu: Option<f32>,
    gpu_mem: Option<u64>,
}

impl Sum {
    fn of(gs: &[&Group]) -> Sum {
        Sum {
            n: gs.len(),
            cpu: gs.iter().map(|g| g.cpu).sum(),
            mem: gs.iter().map(|g| g.mem).sum(),
            disk: gs.iter().map(|g| g.disk).sum(),
            net: gs.iter().filter_map(|g| g.net).reduce(|a, b| a + b),
            gpu: gs.iter().filter_map(|g| g.gpu).reduce(|a, b| a + b),
            gpu_mem: gs.iter().filter_map(|g| g.gpu_mem).reduce(|a, b| a + b),
        }
    }
}

/// A row in the Processes tab.
enum Row<'a> {
    Section(&'static str, Sum),
    Group(&'a Group),
    /// One of a group's processes, and the group's first.
    Child(&'a Proc, u32),
}

impl App {
    fn group_menu(&mut self, ui: &mut egui::Ui, g: &Group, eff: &EffItem, acts: &mut Vec<Act>) {
        let end_what = format!("End {}", g.name);
        if ui.button("End task").clicked() {
            // children first, so a parent cannot start them again
            let mut pids = g.pids.clone();
            pids.reverse();
            acts.push(Act::Signal { pids, sig: libc::SIGTERM, what: end_what.clone() });
            ui.close();
        }
        if ui.button("Force it to end").clicked() {
            acts.push(Act::Signal { pids: g.pids.clone(), sig: libc::SIGKILL, what: format!("Force {} to end", g.name) });
            ui.close();
        }
        if g.suspended {
            if ui.button("Resume").clicked() {
                acts.push(Act::Signal { pids: g.pids.clone(), sig: libc::SIGCONT, what: format!("Resume {}", g.name) });
                ui.close();
            }
        } else if ui.button("Suspend (pause)").clicked() {
            acts.push(Act::Signal { pids: g.pids.clone(), sig: libc::SIGSTOP, what: format!("Suspend {}", g.name) });
            ui.close();
        }
        efficiency_menu(ui, eff, acts);
        ui.separator();
        if let Some(w) = g.windows.first() {
            if ui.button("Bring to front").clicked() {
                acts.push(Act::Focus(w.address.clone()));
                ui.close();
            }
            if ui.button("Close its windows (it may ask to save)").clicked() {
                for w in &g.windows {
                    desk::close_window(&w.address);
                }
                ui.close();
            }
        }
        if ui.button("Go to details").clicked() {
            self.open(Tab::Details);
            (self.sel_pid, self.sel_child) = (Some(g.root), false);
            table::take(ui.ctx(), "Details", g.root);
            ui.close();
        }
        if ui.button("Properties").clicked() {
            self.props = Some(g.root);
            ui.close();
        }
        if ui.button("Search online").clicked() {
            acts.push(Act::Open(format!("https://duckduckgo.com/?q={}", g.name.replace(' ', "+").replace('&', "%26"))));
            ui.close();
        }
    }

    fn proc_menu(&mut self, ui: &mut egui::Ui, p: &Proc, kids: &HashMap<u32, Vec<u32>>, acts: &mut Vec<Act>) {
        if ui.button("End task").clicked() {
            acts.push(Act::Signal { pids: vec![p.pid], sig: libc::SIGTERM, what: format!("End {}", p.name) });
            ui.close();
        }
        if ui.button("End process tree").clicked() {
            let mut pids = procs::descendants(p.pid, kids);
            pids.reverse();
            pids.push(p.pid);
            acts.push(Act::Signal { pids, sig: libc::SIGTERM, what: format!("End the {} process tree", p.name) });
            ui.close();
        }
        if ui.button("Force it to end").clicked() {
            acts.push(Act::Signal { pids: vec![p.pid], sig: libc::SIGKILL, what: format!("Force {} to end", p.name) });
            ui.close();
        }
        if matches!(p.state, 'T' | 't') {
            if ui.button("Resume").clicked() {
                acts.push(Act::Signal { pids: vec![p.pid], sig: libc::SIGCONT, what: format!("Resume {}", p.name) });
                ui.close();
            }
        } else if ui.button("Suspend (pause)").clicked() {
            acts.push(Act::Signal { pids: vec![p.pid], sig: libc::SIGSTOP, what: format!("Suspend {}", p.name) });
            ui.close();
        }
        efficiency_menu(ui, &self.eff_item(&p.name, &[p]), acts);
        ui.menu_button("Set priority", |ui| {
            for (label, nice) in [("High", -5), ("Above normal", -2), ("Normal", 0), ("Below normal", 5), ("Low", 15)] {
                if ui.radio(priority(p.nice) == priority(nice), label).clicked() {
                    acts.push(Act::Renice { pid: p.pid, nice });
                    ui.close();
                }
            }
        });
        ui.separator();
        if !p.exe.is_empty() && ui.button("Open file location").clicked() {
            if let Some(dir) = std::path::Path::new(&p.exe).parent() {
                acts.push(Act::Open(dir.to_string_lossy().to_string()));
            }
            ui.close();
        }
        if ui.button("Copy command line").clicked() {
            ui.ctx().copy_text(p.cmd.clone());
            ui.close();
        }
        if ui.button("Properties").clicked() {
            self.props = Some(p.pid);
            ui.close();
        }
    }

    fn processes(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        let by_pid: HashMap<u32, &Proc> = data.procs.iter().map(|p| (p.pid, p)).collect();
        let kids = procs::children(&data.procs);
        let t = tones(pal);
        let mem_total = data.sys.mem.total.max(1);
        let mut cols = vec![
            c(Col::Name, "Name", 0.0, false),
            c(Col::Cpu, "CPU", 70.0, true),
            c(Col::Mem, "Memory", 100.0, true),
            c(Col::Disk, "Disk", 90.0, true),
            c(Col::Net, "Network", 90.0, true).tip(NET_TIP),
        ];
        cols.extend(gpu_columns(data, ui.available_width(), false));
        let vram: u64 = data.gpu.devices.iter().filter_map(|d| d.dedicated_total).sum();
        header(ui, pal, &cols, Some(&mut self.proc_sort));

        let mut rows: Vec<Row> = vec![];
        for (kind, title) in [(Kind::App, "Apps"), (Kind::Background, "Background processes"), (Kind::System, "System processes")] {
            let mut gs: Vec<&Group> = data
                .groups
                .iter()
                .filter(|g| g.kind() == kind)
                .filter(|g| {
                    self.matches(&g.name)
                        || self.matches(&g.root.to_string())
                        || g.pids.iter().any(|p| by_pid.get(p).is_some_and(|p| self.matches(&p.name) || self.matches(&p.pid.to_string())))
                })
                .collect();
            if gs.is_empty() {
                continue;
            }
            sort_groups(&mut gs, self.proc_sort);
            rows.push(Row::Section(title, Sum::of(&gs)));
            for g in gs {
                rows.push(Row::Group(g));
                if self.expanded.contains(&g.root) && g.pids.len() > 1 {
                    let mut ps: Vec<&Proc> = g.pids.iter().filter_map(|p| by_pid.get(p).copied()).collect();
                    sort_procs(&mut ps, self.proc_sort);
                    rows.extend(ps.into_iter().map(|p| Row::Child(p, g.root)));
                }
            }
        }
        let w = widths(&cols, ui.available_width());
        // a line is a group or one of its processes: the first of them has the group's number
        let line = |row: &Row| match row {
            Row::Section(..) => None,
            Row::Group(g) => Some((g.root, false)),
            Row::Child(p, root) => Some((p.pid, p.pid == *root)),
        };
        let chosen = self.sel_pid.map(|pid| (pid, self.sel_child));
        let at = chosen.and_then(|c| rows.iter().position(|r| line(r) == Some(c)));
        self.sel_shown = at.is_some();
        let to = table::lines(
            ui,
            "Processes",
            ROW_H,
            rows.len(),
            at,
            |i| line(&rows[i]),
            |ui, i, rect, resp| {
                {
                    let row = &rows[i];
                    let sel = at == Some(i);
                    let cells = cells(&w, rect);
                    match row {
                        Row::Section(title, all) => {
                            section(ui, pal, rect, resp, title, all.n);
                            let uses = || uses(all.cpu, all.mem, all.disk, all.net, all.gpu, all.gpu_mem);
                            resp.ctx.accesskit_node_builder(resp.id, |node| node.set_description(uses()));
                            let low = |r: Rect| r.translate(vec2(0.0, 2.0));
                            cell_text(ui, pal, low(cells[1]), &format!("{:.1}%", all.cpu), true, Some(pal.dim));
                            cell_text(ui, pal, low(cells[2]), &mb(all.mem), true, Some(pal.dim));
                            cell_text(ui, pal, low(cells[3]), &rate(all.disk), true, Some(pal.dim));
                            cell_text(ui, pal, low(cells[4]), &net_text(all.net), true, Some(pal.dim));
                            for (col, r) in cols.iter().zip(&cells).skip(5) {
                                match col.col {
                                    Col::Gpu => cell_text(ui, pal, low(*r), &gpu_pct(all.gpu), true, Some(pal.dim)),
                                    Col::GpuMem => cell_text(ui, pal, low(*r), &opt_mb(all.gpu_mem), true, Some(pal.dim)),
                                    _ => {}
                                }
                            }
                        }
                        Row::Group(g) => {
                            if sel {
                                ui.painter().rect_filled(rect, CornerRadius::same(4), pal.select);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(rect, CornerRadius::same(4), pal.hover);
                            }
                            for (i, (v, scale, color)) in [
                                (g.cpu as f64, 25.0f64, t.cpu),
                                (g.mem as f64 / mem_total as f64 * 100.0, 25.0, t.mem),
                                (g.disk / 1_048_576.0, 20.0, t.disk),
                                (g.net.unwrap_or(0.0) * 8.0 / 1e6, 100.0, t.net),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let r = cells[1 + i];
                                ui.painter().rect_filled(r.shrink2(vec2(0.0, 1.0)), CornerRadius::same(4), heat(color, (v / scale) as f32));
                            }
                            let name_r = cells[0];
                            let many = g.pids.len() > 1;
                            let open = self.expanded.contains(&g.root);
                            let mut on_triangle = false;
                            if many {
                                // as in a tree: Right opens it out, Left closes it
                                if let Some(right) = table::sideways(resp).filter(|right| *right != open) {
                                    if right {
                                        self.expanded.insert(g.root);
                                    } else {
                                        self.expanded.remove(&g.root);
                                    }
                                }
                                let tri = Rect::from_center_size(pos2(name_r.left() + 12.0, name_r.center().y), vec2(18.0, 18.0));
                                triangle(ui, pal, tri.center(), open);
                                on_triangle = resp.interact_pointer_pos().is_some_and(|p| tri.expand(4.0).contains(p));
                                if resp.clicked() && on_triangle {
                                    if open {
                                        self.expanded.remove(&g.root);
                                    } else {
                                        self.expanded.insert(g.root);
                                    }
                                }
                            }
                            let icon_r = Rect::from_center_size(pos2(name_r.left() + 32.0, name_r.center().y), vec2(16.0, 16.0));
                            let info = self.apps.find_for(&g.class, by_pid.get(&g.root).map(|p| p.exe.as_str()).unwrap_or(""));
                            let mut names: Vec<&str> = vec![];
                            if let Some(i) = info {
                                names.push(i.icon.as_str());
                            }
                            names.push(if g.kind() == Kind::App { sysicon::DEFAULT_APP_ICON } else { "application-x-executable" });
                            if !sysicon::paint_app(ui.painter(), icon_r, &names) {
                                ui.painter().rect_filled(icon_r.shrink(2.0), CornerRadius::same(3), pal.dim);
                            }
                            let label = if many { format!("{} ({})", g.name, g.pids.len()) } else { g.name.clone() };
                            let efficient = by_pid.get(&g.root).is_some_and(|p| p.efficient);
                            let words = name_cell(ui, name_r, 36.0, g.suspended, efficient);
                            let end = written(ui, pal, words, &label, false, None);
                            status_cell(ui, pal, Rect::from_min_max(pos2(end, name_r.top()), name_r.max), sel, g.suspended, efficient);
                            cell_text(ui, pal, cells[1], &format!("{:.1}%", g.cpu), true, None);
                            cell_text(ui, pal, cells[2], &mb(g.mem), true, None);
                            cell_text(ui, pal, cells[3], &rate(g.disk), true, None);
                            cell_text(ui, pal, cells[4], &net_text(g.net), true, g.net.is_none().then_some(pal.dim));
                            gpu_cells(ui, pal, &cols, &cells, 5, (g.gpu, &g.gpu_engine, g.gpu_mem, g.gpu_shared), vram, None);
                            table::said(resp, &label, sel, many.then_some(open), || {
                                let state = if g.suspended {
                                    "Suspended, "
                                } else if efficient {
                                    "Efficiency mode, "
                                } else {
                                    ""
                                };
                                state.to_string() + &uses(g.cpu, g.mem, g.disk, g.net, g.gpu, g.gpu_mem)
                            });
                            if resp.clicked() {
                                (self.sel_pid, self.sel_child) = (Some(g.root), false);
                                self.pane_open |= !on_triangle;
                            }
                            if resp.double_clicked() && !on_triangle {
                                if let Some(w) = g.windows.first() {
                                    acts.push(Act::Focus(w.address.clone()));
                                } else if many && !self.expanded.remove(&g.root) {
                                    self.expanded.insert(g.root);
                                }
                            }
                            let g2 = (*g).clone();
                            table::menu(resp, |ui| {
                                (self.sel_pid, self.sel_child) = (Some(g2.root), false);
                                let members: Vec<&Proc> = g2.pids.iter().filter_map(|p| by_pid.get(p).copied()).collect();
                                let eff = self.eff_item(&g2.name, &members);
                                self.group_menu(ui, &g2, &eff, acts);
                            });
                        }
                        Row::Child(p, root) => {
                            if sel {
                                ui.painter().rect_filled(rect, CornerRadius::same(4), pal.select);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(rect, CornerRadius::same(4), pal.hover);
                            }
                            for (i, (v, scale, color)) in [
                                (p.cpu as f64, 25.0f64, t.cpu),
                                (p.mem as f64 / mem_total as f64 * 100.0, 25.0, t.mem),
                                (p.disk / 1_048_576.0, 20.0, t.disk),
                                (p.net.unwrap_or(0.0) * 8.0 / 1e6, 100.0, t.net),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                ui.painter().rect_filled(
                                    cells[1 + i].shrink2(vec2(0.0, 1.0)),
                                    CornerRadius::same(4),
                                    heat(color, (v / scale) as f32),
                                );
                            }
                            let name_r = cells[0];
                            let suspended = matches!(p.state, 'T' | 't');
                            let words = name_cell(ui, name_r, 44.0, suspended, p.efficient);
                            let end = written(ui, pal, words, &format!("{}  ({})", p.name, p.pid), false, Some(pal.dim));
                            status_cell(ui, pal, Rect::from_min_max(pos2(end, name_r.top()), name_r.max), sel, suspended, p.efficient);
                            cell_text(ui, pal, cells[1], &format!("{:.1}%", p.cpu), true, None);
                            cell_text(ui, pal, cells[2], &mb(p.mem), true, None);
                            cell_text(ui, pal, cells[3], &rate(p.disk), true, None);
                            cell_text(ui, pal, cells[4], &net_text(p.net), true, p.net.is_none().then_some(pal.dim));
                            let pg = p.gpu.as_ref();
                            gpu_cells(
                                ui,
                                pal,
                                &cols,
                                &cells,
                                5,
                                (gpu_util(p), gpu_engine(p), pg.and_then(|g| g.dedicated), pg.and_then(|g| g.shared)),
                                vram,
                                None,
                            );
                            table::said(resp, &format!("{} ({})", p.name, p.pid), sel, None, || {
                                let state = match p.state {
                                    'T' | 't' => "Suspended, ",
                                    _ if p.efficient => "Efficiency mode, ",
                                    _ => "",
                                };
                                state.to_string() + &uses(p.cpu, p.mem, p.disk, p.net, gpu_util(p), pg.and_then(|g| g.dedicated))
                            });
                            if table::sideways(resp) == Some(false) {
                                self.expanded.remove(root);
                                (self.sel_pid, self.sel_child) = (Some(*root), false);
                            }
                            if resp.clicked() {
                                (self.sel_pid, self.sel_child) = (Some(p.pid), p.pid == *root);
                                self.pane_open = true;
                            }
                            let p2 = (*p).clone();
                            table::menu(resp, |ui| {
                                (self.sel_pid, self.sel_child) = (Some(p2.pid), p2.pid == *root);
                                self.proc_menu(ui, &p2, &kids, acts);
                            });
                        }
                    }
                }
            },
        );
        if let Some((pid, child)) = to.and_then(|i| line(&rows[i])) {
            (self.sel_pid, self.sel_child) = (Some(pid), child);
        }
    }

    fn detail_columns(&self, data: &Data, wide: f32) -> Vec<Column> {
        let mut cols = vec![
            c(Col::Name, "Name", if self.tree { 230.0 } else { 190.0 }, false),
            c(Col::Pid, "PID", 64.0, true),
            c(Col::Status, "Status", 84.0, false),
            c(Col::User, "User", 80.0, false),
            c(Col::Cpu, "CPU", 64.0, true),
            c(Col::Mem, "Memory", 90.0, true),
            c(Col::Threads, "Threads", 70.0, true),
            c(Col::Priority, "Priority", 100.0, false),
        ];
        cols.extend(gpu_columns(data, wide, true));
        cols.push(c(Col::Cmd, "Command line", 0.0, false));
        cols
    }

    fn details(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        let kids = procs::children(&data.procs);
        let cols = self.detail_columns(data, ui.available_width());
        let vram: u64 = data.gpu.devices.iter().filter_map(|d| d.dedicated_total).sum();
        header(ui, pal, &cols, Some(&mut self.detail_sort));
        let searching = !self.search.trim().is_empty();
        // the chosen one is in sight, whatever branch it is in: another one is never chosen in its place
        if let Some(pid) = self.sel_pid.filter(|_| self.tree && !searching) {
            above(&data.procs, pid).for_each(|a| {
                self.closed.remove(&a);
            });
        }
        let found = |p: &Proc| self.matches(&p.name) || self.matches(&p.pid.to_string()) || self.matches(&p.cmd) || self.matches(&p.user);
        let mut ps: Vec<&Proc> = data.procs.iter().filter(|p| !p.kernel && (self.tree || found(p))).collect();
        sort_procs(&mut ps, self.detail_sort);
        let mut open: Vec<Option<bool>> = vec![None; ps.len()];
        let mut depth = vec![0; ps.len()];
        if self.tree {
            let lines = procs::tree(&ps, &self.closed, if searching { Some(&found) } else { None });
            ps = lines.iter().map(|l| l.proc).collect();
            (open, depth) = lines.iter().map(|l| (l.open, l.depth)).unzip();
        }
        let found: Vec<bool> = ps.iter().map(|p| !searching || found(p)).collect();
        let w = widths(&cols, ui.available_width());
        let mem_total = data.sys.mem.total.max(1);
        let at = self.sel_pid.and_then(|pid| ps.iter().position(|p| p.pid == pid));
        self.sel_shown = at.is_some();
        // the line above that this one stands under, and the one the keyboard goes to
        let up = |i: usize| (0..i).rev().find(|a| depth[*a] < depth[i]).map(|a| ps[a].pid);
        let mut go = None;
        let to = table::lines(
            ui,
            "Details",
            ROW_H,
            ps.len(),
            at,
            |i| Some(ps[i].pid),
            |ui, i, rect, resp| {
                let p = ps[i];
                if i % 2 == 1 {
                    ui.painter().rect_filled(rect, CornerRadius::ZERO, pal.row_alt);
                }
                if at == Some(i) {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.select);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.hover);
                }
                let cells = cells(&w, rect);
                ui.painter().rect_filled(cells[4].shrink2(vec2(0.0, 1.0)), CornerRadius::same(4), heat(tones(pal).cpu, p.cpu / 25.0));
                ui.painter().rect_filled(
                    cells[5].shrink2(vec2(0.0, 1.0)),
                    CornerRadius::same(4),
                    heat(tones(pal).mem, (p.mem as f64 / mem_total as f64 * 4.0) as f32),
                );
                let mut name = cells[0];
                let mut on_triangle = false;
                if self.tree {
                    // (from a certain depth on they stand under each other: the name keeps its room)
                    name.min.x += depth[i].min(8) as f32 * 14.0 + 14.0;
                    if let Some(open) = open[i] {
                        let tri = Rect::from_center_size(pos2(name.left(), name.center().y), vec2(18.0, 18.0));
                        triangle(ui, pal, tri.center(), open);
                        // as in every tree: Right opens a line, then goes into it; Left closes it, then goes out of it
                        let side = table::sideways(resp);
                        on_triangle = resp.interact_pointer_pos().is_some_and(|p| tri.expand(3.0).contains(p));
                        let pressed = resp.clicked() && on_triangle;
                        if !searching && (pressed || side.is_some_and(|right| right != open)) {
                            if open {
                                self.closed.insert(p.pid);
                                // closed over the chosen one: this one is chosen
                                if self.sel_pid.is_some_and(|pid| above(&data.procs, pid).any(|a| a == p.pid)) {
                                    (self.sel_pid, self.sel_child) = (Some(p.pid), false);
                                }
                            } else {
                                self.closed.remove(&p.pid);
                            }
                        } else if side == Some(true) {
                            go = Some(ps[i + 1].pid);
                        } else if side == Some(false) {
                            go = up(i);
                        }
                    } else if table::sideways(resp) == Some(false) {
                        go = up(i);
                    }
                }
                cell_text(ui, pal, name, &p.name, false, (!found[i]).then_some(pal.dim));
                cell_text(ui, pal, cells[1], &p.pid.to_string(), true, None);
                cell_text(ui, pal, cells[2], p.state_text(), false, None);
                cell_text(ui, pal, cells[3], &p.user, false, if p.uid == self.me { None } else { Some(pal.dim) });
                cell_text(ui, pal, cells[4], &format!("{:.1}%", p.cpu), true, None);
                cell_text(ui, pal, cells[5], &mb(p.mem), true, None);
                cell_text(ui, pal, cells[6], &p.threads.to_string(), true, None);
                cell_text(ui, pal, cells[7], priority(p.nice), false, None);
                let pg = p.gpu.as_ref();
                gpu_cells(
                    ui,
                    pal,
                    &cols[..cols.len() - 1],
                    &cells,
                    8,
                    (gpu_util(p), gpu_engine(p), pg.and_then(|g| g.dedicated), pg.and_then(|g| g.shared)),
                    vram,
                    None,
                );
                if let Some(last) = cells.last() {
                    cell_text(ui, pal, *last, &p.cmd, false, Some(pal.dim));
                }
                if self.tree {
                    ui.ctx().accesskit_node_builder(resp.id, |node| node.set_level(depth[i] + 1));
                }
                table::said(resp, &format!("{} ({})", p.name, p.pid), at == Some(i), open[i], || {
                    let uses = uses(p.cpu, p.mem, p.disk, p.net, gpu_util(p), pg.and_then(|g| g.dedicated));
                    format!("{}, {}, {uses}, {} threads, priority {}, {}", p.state_text(), p.user, p.threads, priority(p.nice), p.cmd)
                });
                if resp.clicked() {
                    (self.sel_pid, self.sel_child) = (Some(p.pid), false);
                }
                if resp.double_clicked() && !on_triangle {
                    self.props = Some(p.pid);
                }
                let p2 = p.clone();
                table::menu(resp, |ui| {
                    (self.sel_pid, self.sel_child) = (Some(p2.pid), false);
                    self.proc_menu(ui, &p2, &kids, acts);
                });
            },
        );
        if let Some(i) = to {
            (self.sel_pid, self.sel_child) = (Some(ps[i].pid), false);
        }
        if let Some(pid) = go {
            (self.sel_pid, self.sel_child) = (Some(pid), false);
            table::take(ui.ctx(), "Details", pid);
        }
    }

    fn since_start(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data) {
        let mut words = "What each app and your background programs have used since they started.".to_string();
        if data.gpu.per_process {
            words += " GPU and GPU memory: what they use now.";
        }
        ui.label(RichText::new(words).color(pal.dim));
        ui.add_space(6.0);
        let mut cols = vec![
            c(Col::Name, "Name", 0.0, false),
            c(Col::Started, "Running for", 120.0, true),
            c(Col::CpuTime, "CPU time", 110.0, true),
            c(Col::Read, "Read from disk", 130.0, true),
            c(Col::Written, "Written to disk", 130.0, true),
        ];
        if data.gpu.per_process {
            cols.extend([c(Col::Gpu, "GPU", 70.0, true), c(Col::GpuMem, "GPU memory", 110.0, true)]);
        }
        let vram: u64 = data.gpu.devices.iter().filter_map(|d| d.dedicated_total).sum();
        header(ui, pal, &cols, Some(&mut self.hist_sort));
        let mut gs: Vec<&Group> = data.groups.iter().filter(|g| g.kind() != Kind::System && self.matches(&g.name)).collect();
        sort_groups(&mut gs, self.hist_sort);
        let w = widths(&cols, ui.available_width());
        let at = self.sel_hist.and_then(|root| gs.iter().position(|g| g.root == root));
        let to = table::lines(
            ui,
            "App history",
            ROW_H,
            gs.len(),
            at,
            |i| Some(gs[i].root),
            |ui, i, rect, resp| {
                let g = gs[i];
                if i % 2 == 1 {
                    ui.painter().rect_filled(rect, CornerRadius::ZERO, pal.row_alt);
                }
                if at == Some(i) {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.select);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.hover);
                }
                let cells = cells(&w, rect);
                let label = if g.kind() == Kind::App { g.name.clone() } else { format!("{}  (background)", g.name) };
                cell_text(ui, pal, cells[0], &label, false, None);
                cell_text(ui, pal, cells[1], &duration(data.sys.uptime - g.started), true, None);
                cell_text(ui, pal, cells[2], &duration(g.cpu_time), true, None);
                cell_text(ui, pal, cells[3], &size(g.read), true, None);
                cell_text(ui, pal, cells[4], &size(g.written), true, None);
                gpu_cells(ui, pal, &cols, &cells, 5, (g.gpu, "", g.gpu_mem, None), vram, None);
                table::said(resp, &label, at == Some(i), None, || {
                    let (runs, cpu) = (duration(data.sys.uptime - g.started), duration(g.cpu_time));
                    let used = format!("Running for {runs}, CPU time {cpu}, {} read from disk, {} written", size(g.read), size(g.written));
                    used + &gpu_words(g.gpu, g.gpu_mem)
                });
                if resp.clicked() {
                    self.sel_hist = Some(g.root);
                }
            },
        );
        if let Some(i) = to {
            self.sel_hist = Some(gs[i].root);
        }
    }

    fn startup(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        let sel = self.sel_startup.as_ref().and_then(|id| data.startup.iter().find(|i| &i.id == id)).cloned();
        command_bar(ui, |ui| {
            if ui.add_enabled(sel.as_ref().is_some_and(|i| !i.enabled), egui::Button::new("Enable")).clicked() {
                acts.push(Act::Startup(sel.clone().unwrap(), true));
            }
            if ui.add_enabled(sel.as_ref().is_some_and(|i| i.enabled), egui::Button::new("Disable")).clicked() {
                acts.push(Act::Startup(sel.clone().unwrap(), false));
            }
        });
        if data.startup_at.is_none() {
            ui.label(RichText::new("Reading...").color(pal.dim));
            return;
        }
        let cols = [
            c(Col::Name, "Name", 260.0, false),
            c(Col::Desc, "Description", 0.0, false),
            c(Col::Kind, "Kind", 150.0, false),
            c(Col::Status, "Status", 190.0, false),
        ];
        header(ui, pal, &cols, Some(&mut self.startup_sort));
        let mut items: Vec<&startup::Item> =
            data.startup.iter().filter(|i| self.matches(&i.name) || self.matches(&i.comment) || self.matches(&i.id)).collect();
        items.sort_by(|a, b| {
            let o = match self.startup_sort.0 {
                Col::Status => a.enabled.cmp(&b.enabled),
                Col::Kind => a.source.cmp(&b.source),
                Col::Desc => a.comment.cmp(&b.comment),
                _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            };
            if self.startup_sort.1 {
                o.reverse()
            } else {
                o
            }
        });
        let w = widths(&cols, ui.available_width());
        let at = self.sel_startup.as_ref().and_then(|id| items.iter().position(|it| it.id == *id));
        let to = table::lines(
            ui,
            "Startup apps",
            ROW_H,
            items.len(),
            at,
            |i| Some(&items[i].id),
            |ui, i, rect, resp| {
                let it = items[i];
                if at == Some(i) {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.select);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.hover);
                }
                let cells = cells(&w, rect);
                let icon_r = Rect::from_center_size(pos2(cells[0].left() + 16.0, cells[0].center().y), vec2(16.0, 16.0));
                if !it.icon.is_empty() || it.source == Some(startup::Source::Autostart) {
                    sysicon::paint_app(ui.painter(), icon_r, &[it.icon.as_str(), sysicon::DEFAULT_APP_ICON]);
                }
                cell_text(ui, pal, Rect::from_min_max(pos2(cells[0].left() + 22.0, cells[0].top()), cells[0].max), &it.name, false, None);
                cell_text(ui, pal, cells[1], &it.comment, false, Some(pal.dim));
                cell_text(
                    ui,
                    pal,
                    cells[2],
                    if it.source == Some(startup::Source::Service) { "Background service" } else { "App" },
                    false,
                    None,
                );
                let status = if !it.note.is_empty() {
                    format!("{} ({})", if it.enabled { "Enabled" } else { "Disabled" }, it.note)
                } else if it.enabled {
                    "Enabled".into()
                } else {
                    "Disabled".into()
                };
                cell_text(ui, pal, cells[3], &status, false, Some(if it.enabled { pal.green } else { pal.dim }));
                table::said(resp, &it.name, at == Some(i), None, || match it.comment.as_str() {
                    "" => status.clone(),
                    what => format!("{status}, {what}"),
                });
                if resp.clicked() {
                    self.sel_startup = Some(it.id.clone());
                }
                let it2 = it.clone();
                table::menu(resp, |ui| {
                    if ui.button(if it2.enabled { "Disable" } else { "Enable" }).clicked() {
                        acts.push(Act::Startup(it2.clone(), !it2.enabled));
                        ui.close();
                    }
                });
            },
        );
        if let Some(i) = to {
            self.sel_startup = Some(items[i].id.clone());
        }
    }

    fn users(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data) {
        let mem_total = data.sys.mem.total.max(1);
        let cols = [
            c(Col::Name, "User", 0.0, false),
            c(Col::Status, "Status", 120.0, false),
            c(Col::Cpu, "CPU", 80.0, true),
            c(Col::Mem, "Memory", 100.0, true),
            c(Col::Pid, "Processes", 100.0, true),
        ];
        header(ui, pal, &cols, None);
        let mut sessions = data.sessions.clone();
        if !sessions.iter().any(|s| s.uid == self.me) {
            sessions.push(Session {
                uid: self.me,
                user: data.procs.iter().find(|p| p.uid == self.me).map(|p| p.user.clone()).unwrap_or_default(),
                state: "active".into(),
            });
        }
        let w = widths(&cols, ui.available_width());
        // an account, with its apps under it
        let mut rows: Vec<(&Session, Option<&Group>)> = vec![];
        for s in sessions.iter().filter(|s| self.matches(&s.user)) {
            rows.push((s, None));
            rows.extend(data.groups.iter().filter(|g| g.uid == s.uid && g.kind() == Kind::App).map(|g| (s, Some(g))));
        }
        let which = |i: usize| (rows[i].0.uid, rows[i].1.map(|g| g.root));
        let at = self.sel_user.and_then(|c| (0..rows.len()).find(|i| which(*i) == c));
        let to = table::lines(
            ui,
            "Users",
            ROW_H,
            rows.len(),
            at,
            |i| Some(which(i)),
            |ui, i, rect, resp| {
                if at == Some(i) {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.select);
                }
                if resp.clicked() {
                    self.sel_user = Some(which(i));
                }
                let cells = cells(&w, rect);
                let (s, app) = rows[i];
                if let Some(g) = app {
                    let name = Rect::from_min_max(pos2(cells[0].left() + 24.0, cells[0].top()), cells[0].max);
                    cell_text(ui, pal, name, &g.name, false, Some(pal.dim));
                    cell_text(ui, pal, cells[2], &format!("{:.1}%", g.cpu), true, Some(pal.dim));
                    cell_text(ui, pal, cells[3], &mb(g.mem), true, Some(pal.dim));
                    cell_text(ui, pal, cells[4], &g.pids.len().to_string(), true, Some(pal.dim));
                    table::said(resp, &g.name, at == Some(i), None, || {
                        format!("CPU {:.1}%, memory {}, {} processes", g.cpu, mb(g.mem), g.pids.len())
                    });
                    return;
                }
                let mine: Vec<&Proc> = data.procs.iter().filter(|p| p.uid == s.uid && !p.kernel).collect();
                let cpu: f32 = mine.iter().map(|p| p.cpu).sum();
                let mem: u64 = mine.iter().map(|p| p.mem).sum();
                ui.painter().rect_filled(cells[2].shrink2(vec2(0.0, 1.0)), CornerRadius::same(4), heat(tones(pal).cpu, cpu / 25.0));
                let share = (mem as f64 / mem_total as f64 * 4.0) as f32;
                ui.painter().rect_filled(cells[3].shrink2(vec2(0.0, 1.0)), CornerRadius::same(4), heat(tones(pal).mem, share));
                let who = format!("{}{}", s.user, if s.uid == self.me { "  (you)" } else { "" });
                cell_text(ui, pal, cells[0], &who, false, None);
                let state = match s.state.as_str() {
                    "active" => "Signed in (in front)",
                    "online" => "Signed in",
                    "closing" => "Signing out",
                    _ => "Signed in",
                };
                cell_text(ui, pal, cells[1], state, false, Some(pal.dim));
                cell_text(ui, pal, cells[2], &format!("{cpu:.1}%"), true, None);
                cell_text(ui, pal, cells[3], &mb(mem), true, None);
                cell_text(ui, pal, cells[4], &mine.len().to_string(), true, None);
                table::said(resp, &who, at == Some(i), None, || {
                    format!("{state}, CPU {cpu:.1}%, memory {}, {} processes", mb(mem), mine.len())
                });
            },
        );
        if let Some(i) = to {
            self.sel_user = Some(which(i));
        }
    }

    fn services(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        let sel = self.sel_service.as_ref().and_then(|c| data.services.iter().find(|s| s.scope() == c.0 && s.name == c.1)).cloned();
        command_bar(ui, |ui| {
            let running = sel.as_ref().is_some_and(|s| s.running());
            if ui.add_enabled(sel.is_some() && !running, egui::Button::new("Start")).clicked() {
                acts.push(Act::Service(sel.clone().unwrap(), services::Action::Start));
            }
            if ui.add_enabled(running, egui::Button::new("Stop")).clicked() {
                acts.push(Act::Service(sel.clone().unwrap(), services::Action::Stop));
            }
            if ui.add_enabled(running, egui::Button::new("Restart")).clicked() {
                acts.push(Act::Service(sel.clone().unwrap(), services::Action::Restart));
            }
            ui.label(RichText::new("The system's services ask for your password.").small().color(pal.dim));
        });
        if data.services_at.is_none() {
            ui.label(RichText::new("Reading...").color(pal.dim));
            return;
        }
        let cols = [
            c(Col::Name, "Name", 280.0, false),
            c(Col::Desc, "Description", 0.0, false),
            c(Col::Status, "Status", 130.0, false),
            c(Col::Startup, "Starts", 120.0, false),
            c(Col::Kind, "Whose", 80.0, false),
        ];
        header(ui, pal, &cols, Some(&mut self.svc_sort));
        let mut v: Vec<&services::Service> =
            data.services.iter().filter(|s| self.matches(&s.display()) || self.matches(&s.description)).collect();
        v.sort_by(|a, b| {
            let o = match self.svc_sort.0 {
                Col::Desc => a.description.cmp(&b.description),
                Col::Status => a.status().cmp(b.status()),
                Col::Startup => a.startup().cmp(b.startup()),
                Col::Kind => a.scope().cmp(&b.scope()),
                _ => a.display().to_lowercase().cmp(&b.display().to_lowercase()),
            };
            if self.svc_sort.1 {
                o.reverse()
            } else {
                o
            }
        });
        let w = widths(&cols, ui.available_width());
        let which = |i: usize| (v[i].scope(), v[i].name.clone());
        let at = self.sel_service.as_ref().and_then(|c| v.iter().position(|s| s.scope() == c.0 && s.name == c.1));
        let to = table::lines(
            ui,
            "Services",
            ROW_H,
            v.len(),
            at,
            |i| Some(which(i)),
            |ui, i, rect, resp| {
                let s = v[i];
                if i % 2 == 1 {
                    ui.painter().rect_filled(rect, CornerRadius::ZERO, pal.row_alt);
                }
                if at == Some(i) {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.select);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), pal.hover);
                }
                let cells = cells(&w, rect);
                cell_text(ui, pal, cells[0], &s.display(), false, None);
                cell_text(ui, pal, cells[1], &s.description, false, Some(pal.dim));
                let col = match s.status() {
                    "Running" => pal.green,
                    "Failed" => pal.red,
                    _ => pal.dim,
                };
                cell_text(ui, pal, cells[2], s.status(), false, Some(col));
                cell_text(ui, pal, cells[3], s.startup(), false, None);
                cell_text(ui, pal, cells[4], s.scope().label(), false, Some(pal.dim));
                table::said(resp, &s.display(), at == Some(i), None, || {
                    let parts = [s.status(), &s.description, s.startup(), s.scope().label()];
                    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", ")
                });
                if resp.clicked() {
                    self.sel_service = Some(which(i));
                }
                let s2 = s.clone();
                table::menu(resp, |ui| {
                    self.sel_service = Some(which(i));
                    for (label, a, ok) in [
                        ("Start", services::Action::Start, !s2.running()),
                        ("Stop", services::Action::Stop, s2.running()),
                        ("Restart", services::Action::Restart, s2.running()),
                        ("Start automatically", services::Action::Enable, s2.file_state == "disabled"),
                        ("Don't start automatically", services::Action::Disable, s2.file_state.starts_with("enabled")),
                    ] {
                        if ui.add_enabled(ok, egui::Button::new(label)).clicked() {
                            acts.push(Act::Service(s2.clone(), a));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Search online").clicked() {
                        acts.push(Act::Open(format!("https://duckduckgo.com/?q={}", s2.name.replace(' ', "+"))));
                        ui.close();
                    }
                });
            },
        );
        if let Some(i) = to {
            self.sel_service = Some(which(i));
        }
    }
}

// ---------------------------------------------------------------- Performance

/// A line graph of `values` (newest at the right) scaled to `max`, filled under the line.
fn graph(ui: &egui::Ui, pal: &Palette, rect: Rect, values: &VecDeque<f32>, max: f32, color: Color32, fill: bool) {
    let p = ui.painter();
    p.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0, color.gamma_multiply(0.7)), StrokeKind::Inside);
    for i in 1..10 {
        let x = rect.left() + rect.width() * i as f32 / 10.0;
        p.vline(x, rect.y_range(), Stroke::new(1.0, pal.border.gamma_multiply(0.5)));
    }
    for i in 1..4 {
        let y = rect.top() + rect.height() * i as f32 / 4.0;
        p.hline(rect.x_range(), y, Stroke::new(1.0, pal.border.gamma_multiply(0.5)));
    }
    if values.len() < 2 || max <= 0.0 {
        return;
    }
    let step = rect.width() / (HISTORY - 1) as f32;
    let start = HISTORY - values.len();
    let pts: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(rect.left() + (start + i) as f32 * step, rect.bottom() - (v / max).clamp(0.0, 1.0) * rect.height()))
        .collect();
    if fill {
        let mut mesh = egui::Mesh::default();
        let fc = color.gamma_multiply(0.25);
        for (i, pt) in pts.iter().enumerate() {
            mesh.colored_vertex(*pt, fc);
            mesh.colored_vertex(pos2(pt.x, rect.bottom()), fc);
            if i > 0 {
                let b = (i as u32 - 1) * 2;
                mesh.add_triangle(b, b + 1, b + 2);
                mesh.add_triangle(b + 1, b + 2, b + 3);
            }
        }
        p.add(mesh);
    }
    p.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
}

fn peak(q: &VecDeque<f32>) -> f32 {
    q.iter().copied().fold(0.0, f32::max)
}

/// A scale for a rate graph: the next round number above the peak (at least 100 KB/s).
fn rate_scale(peak: f32) -> f32 {
    let mut s = 100.0 * 1024.0;
    while s < peak {
        s *= 2.0;
    }
    s
}

fn stat(ui: &mut egui::Ui, pal: &Palette, label: &str, value: &str, big: bool) {
    ui.vertical(|ui| {
        ui.add(egui::Label::new(RichText::new(label).small().color(pal.dim)).extend());
        ui.add(egui::Label::new(RichText::new(value).size(if big { 20.0 } else { 14.0 })).extend());
    });
}

/// A page's numbers that change, up to `most` to a row, and its fixed facts: beside them in the right half as on Windows, or further
/// right when the numbers need more, and under them where the page is too narrow for that (YGG-439).
fn live_and_fixed(ui: &mut egui::Ui, pal: &Palette, id: &str, most: usize, live: &[(&str, String, bool)], fixed: &[(&str, String)]) {
    const GAP: f32 = 24.0;
    let w = ui.available_width();
    let (small, body) = (egui::TextStyle::Small.resolve(ui.style()), egui::TextStyle::Body.resolve(ui.style()));
    let long = |text: &str, font: &FontId| ui.painter().layout_no_wrap(text.to_string(), font.clone(), pal.text).size().x;
    let each: Vec<f32> =
        live.iter().map(|(k, v, big)| long(k, &small).max(long(v, &FontId::proportional(if *big { 20.0 } else { 14.0 })))).collect();
    let live_w = |n: usize| {
        let column = |c: usize| each.iter().skip(c).step_by(n).fold(ui.spacing().interact_size.x, |a, b| a.max(*b));
        (0..n).map(column).sum::<f32>() + GAP * (n - 1) as f32
    };
    let widest = |of: &dyn Fn(&(&str, String)) -> f32| fixed.iter().map(of).fold(ui.spacing().interact_size.x, f32::max);
    let fixed_w = widest(&|f| long(f.0, &body)) + 16.0 + widest(&|f| long(&f.1, &body));
    let at = (w / 2.0).max(live_w(most) + GAP);
    let mut beside = at + fixed_w <= w;
    let mut n = if beside { most } else { (1..=most).rev().find(|n| live_w(*n) <= w).unwrap_or(1) };
    // a number that gets a digit more and less from second to second does not move everything to and fro
    let key = egui::Id::unique((id, "layout"));
    if let Some((_, b, m)) = ui.data(|d| d.get_temp::<(f32, bool, usize)>(key)).filter(|(was, ..)| *was == w) {
        (beside, n) = (beside && b, n.min(m));
    }
    ui.data_mut(|d| d.insert_temp(key, (w, beside, n)));
    let numbers = |ui: &mut egui::Ui| {
        egui::Grid::new((id, "live", n)).num_columns(n).spacing([GAP, 10.0]).show(ui, |ui| {
            for (i, (k, v, big)) in live.iter().enumerate() {
                stat(ui, pal, k, v, *big);
                if i % n == n - 1 {
                    ui.end_row();
                }
            }
        });
    };
    let facts = |ui: &mut egui::Ui| {
        egui::Grid::new((id, "fixed")).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
            for (k, v) in fixed {
                ui.label(RichText::new(*k).color(pal.dim));
                ui.label(v);
                ui.end_row();
            }
        });
    };
    if beside {
        ui.horizontal_top(|ui| {
            let left = ui.cursor().left();
            numbers(ui);
            ui.add_space(left + at - ui.cursor().left());
            facts(ui);
        });
    } else {
        numbers(ui);
        ui.add_space(14.0);
        facts(ui);
    }
}

/// Cache sizes count in 1024s, as processor makers and Windows give them.
fn cache(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{} KB", bytes / 1024)
    }
}

/// PCIe generation and lanes: "PCIe 3.0 x16".
fn pcie(link: (u32, u32)) -> String {
    format!("PCIe {}.0 x{}", link.0, link.1)
}

/// The numbers of a card's page that it gives, three to a row, as Windows lays them out; the ones it does not give are left
/// out rather than shown as 0 or "-".
fn gpu_stats(g: &gpu::Device) -> Vec<(&'static str, String, bool)> {
    let mut v: Vec<(&'static str, String, bool)> = vec![];
    let used_of = |u: u64, t: Option<u64>| match t {
        Some(t) => format!("{}/{}", gib(u), gib(t)),
        None => gib(u),
    };
    if let Some(u) = g.util {
        v.push(("Utilization", format!("{u:.0}%"), true));
    }
    if let Some(u) = g.dedicated {
        v.push((if g.mem_yours { "Dedicated memory (yours)" } else { "Dedicated GPU memory" }, used_of(u, g.dedicated_total), true));
    }
    if let Some(u) = g.shared {
        v.push((if g.mem_yours { "Shared memory (yours)" } else { "Shared GPU memory" }, used_of(u, g.shared_total), true));
    }
    if let Some(t) = g.temp {
        v.push(("Temperature", format!("{t:.0} °C"), false));
    }
    if let Some(p) = g.power {
        let s = match g.power_limit {
            Some(l) => format!("{p:.0} W / {l:.0} W"),
            None => format!("{p:.1} W"),
        };
        v.push(("Power (limit)", s, false));
    }
    let mhz = |now: Option<u32>, max: Option<u32>| match (now, max) {
        (Some(n), Some(m)) => Some(format!("{n} / {m} MHz")),
        (Some(n), None) => Some(format!("{n} MHz")),
        _ => None,
    };
    if let Some(c) = mhz(g.clock, g.clock_max) {
        v.push(("Core clock (max)", c, false));
    }
    if let Some(c) = mhz(g.mem_clock, g.mem_clock_max) {
        v.push(("Memory clock (max)", c, false));
    }
    match (g.fan_pct, g.fan_rpm) {
        (Some(p), Some(r)) => v.push(("Fan", format!("{p:.0}% ({r} RPM)"), false)),
        (Some(p), None) => v.push(("Fan", format!("{p:.0}%"), false)),
        (None, Some(r)) => v.push(("Fan", format!("{r} RPM"), false)),
        _ => {}
    }
    if let Some(t) = g.pcie_tx {
        v.push(("PCIe send", rate(t), false));
    }
    if let Some(r) = g.pcie_rx {
        v.push(("PCIe receive", rate(r), false));
    }
    v
}

/// The card's fixed facts for the right-hand column.
fn gpu_facts(g: &gpu::Device) -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = vec![];
    v.push((
        "Driver",
        match &g.driver_version {
            Some(ver) => format!("{} {ver}", g.driver),
            None => g.driver.clone(),
        },
    ));
    if let Some(c) = &g.cuda {
        v.push(("CUDA (driver)", c.clone()));
    }
    if let Some(i) = g.integrated {
        v.push(("Kind", if i { "Integrated".into() } else { "Dedicated card".into() }));
    }
    if let Some(l) = g.link {
        let s = match g.link_max {
            Some(m) if m != l => format!("{} (up to {})", pcie(l), pcie(m)),
            _ => pcie(l),
        };
        v.push(("Link", s));
    }
    if let Some(loc) = &g.location {
        v.push(("PCI location", loc.clone()));
    }
    v
}

impl App {
    #[allow(clippy::too_many_arguments)]
    fn gpu_page(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, g: &gpu::Device, q: &GpuHistory, col: Color32) {
        let w = ui.available_width();
        let caption = |ui: &mut egui::Ui, left: &str, right: &str| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(left).small().color(pal.dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(right).small().color(pal.dim));
                });
            });
        };
        ui.label(RichText::new(if g.name.is_empty() { "Graphics" } else { &g.name }).size(17.0).strong());
        ui.add_space(4.0);
        // the engines, two to a row as on Windows (one large graph when the card gives only its overall share)
        if g.engines.is_empty() {
            caption(ui, "Utilization", "100%");
            let (r, _) = ui.allocate_exact_size(vec2(w, 240.0), Sense::hover());
            graph(ui, pal, r, &q.util, 100.0, col, true);
        } else {
            let empty = VecDeque::new();
            let mut graphs: Vec<(&str, f32, &VecDeque<f32>)> =
                g.engines.iter().map(|(n, u)| (n.as_str(), *u, q.engine(n).unwrap_or(&empty))).collect();
            // the memory controller beside the engines (NVIDIA and AMD say how busy it is)
            if let Some(m) = g.mem_ctrl {
                graphs.push(("Memory controller", m, &q.mem_ctrl));
            }
            let per_row = if graphs.len() == 1 { 1 } else { 2 };
            let cw = (w - 12.0 * (per_row as f32 - 1.0)) / per_row as f32;
            let gh = if graphs.len() <= 2 { 180.0 } else { 120.0 };
            for row in graphs.chunks(per_row) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for (name, u, hist) in row {
                        ui.vertical(|ui| {
                            ui.set_width(cw);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(*name).small().color(pal.dim));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(format!("{u:.0}%")).small().color(pal.dim));
                                });
                            });
                            let (r, _) = ui.allocate_exact_size(vec2(cw, gh), Sense::hover());
                            graph(ui, pal, r, hist, 100.0, col, true);
                        });
                    }
                });
                ui.add_space(4.0);
            }
            if g.engines_yours {
                ui.label(
                    RichText::new(
                        "Engines: what your own programs use (other accounts' programs are not readable without administrator rights).",
                    )
                    .small()
                    .color(pal.dim),
                );
            }
        }
        ui.add_space(6.0);
        for (title, used, total, hist) in [
            (
                if g.mem_yours { "Dedicated memory your programs hold" } else { "Dedicated GPU memory usage" },
                g.dedicated,
                g.dedicated_total,
                &q.dedicated,
            ),
            (if g.mem_yours { "Shared memory your programs hold" } else { "Shared GPU memory usage" }, g.shared, g.shared_total, &q.shared),
        ] {
            if used.is_none() {
                continue;
            }
            let top = total.map(|t| t as f32).unwrap_or_else(|| rate_scale(peak(hist)));
            caption(ui, title, &total.map(gib).unwrap_or_default());
            let (r, _) = ui.allocate_exact_size(vec2(w, 60.0), Sense::hover());
            graph(ui, pal, r, hist, top, col, true);
            ui.add_space(4.0);
        }
        ui.add_space(8.0);
        live_and_fixed(ui, pal, "gpu", 3, &gpu_stats(g), &gpu_facts(g));
        // what runs on the cards: Ollama's models, when it is running
        if let Some(models) = &data.gpu.models {
            ui.add_space(14.0);
            ui.label(RichText::new("AI models (Ollama)").size(15.0).strong());
            if models.is_empty() {
                ui.label(RichText::new("Ollama is running; no model is loaded.").small().color(pal.dim));
            } else {
                egui::Grid::new("models").num_columns(5).spacing([20.0, 4.0]).striped(true).show(ui, |ui| {
                    for h in ["Model", "Size", "In graphics memory", "Context", "Unloads at"] {
                        ui.label(RichText::new(h).small().color(pal.dim));
                    }
                    ui.end_row();
                    for m in models {
                        let mut name = m.name.clone();
                        if !m.params.is_empty() {
                            name += &format!("  {} {}", m.params, m.quant);
                        }
                        ui.label(name);
                        ui.label(gib(m.size));
                        ui.label(format!("{} ({:.0}%)", gib(m.size_vram), m.on_gpu()));
                        ui.label(m.context.map(|c| c.to_string()).unwrap_or_default());
                        // "2026-11-15T15:04:05.1+01:00" -> "15:04"
                        ui.label(m.expires.split('T').nth(1).map(|t| t.chars().take(5).collect::<String>()).unwrap_or_default());
                        ui.end_row();
                    }
                });
            }
        }
    }
}

impl App {
    fn performance(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        let _ = acts;
        let front::Tones { cpu: cpu_col, mem: mem_col, disk: disk_col, net: net_col, gpu: gpu_col } = tones(pal);
        let h = &data.hist;
        let mem = &data.sys.mem;
        let mut items: Vec<PerfEntry> = vec![
            (PerfItem::Cpu, "CPU".into(), format!("{:.0}%  {}", data.sys.cpu, front::speed_and_heat(data)), cpu_col, &h.cpu, 100.0),
            (
                PerfItem::Mem,
                "Memory".into(),
                format!("{}/{} ({:.0}%)", gib(mem.used()), gib(mem.total), mem.used() as f64 / mem.total.max(1) as f64 * 100.0),
                mem_col,
                &h.mem,
                100.0,
            ),
        ];
        let empty = VecDeque::new();
        for (i, d) in data.sys.disks.iter().enumerate() {
            let q = h.disks.get(&d.name).map(|e| &e.0).unwrap_or(&empty);
            items.push((PerfItem::Disk(i), format!("Disk {i} ({})", d.name), format!("{}  {:.0}%", d.kind, d.active), disk_col, q, 100.0));
        }
        for (i, a) in data.sys.adapters.iter().enumerate() {
            let q = h.nets.get(&a.name).map(|e| &e.1).unwrap_or(&empty);
            // (two of a kind are told apart by their names, as disks are)
            let alone = data.sys.adapters.iter().filter(|b| b.kind == a.kind).count() == 1;
            let name = if alone { a.kind.clone() } else { format!("{} ({})", a.kind, a.name) };
            items.push((PerfItem::Net(i), name, bits(a.recv_rate + a.send_rate), net_col, q, rate_scale(peak(q))));
        }
        for ((i, g), name) in data.gpu.devices.iter().enumerate().zip(gpu_names(&data.gpu.devices)) {
            let q = h.gpus.get(&g.key).map(|e| &e.util).unwrap_or(&empty);
            let mut sub = g.util.map(|u| format!("{u:.0}%  ")).unwrap_or_default();
            if let Some(t) = g.temp {
                sub += &format!("{t:.0} °C");
            }
            items.push((PerfItem::Gpu(i), name, sub, gpu_col, q, 100.0));
        }
        self.shared.gpu_page.store(matches!(self.perf, PerfItem::Gpu(_)), Ordering::Relaxed);
        // (another disk's page: read now, also while paused)
        let disk = self.perf.disk();
        if self.shared.disk_page.swap(disk, Ordering::Relaxed) != disk && disk != usize::MAX {
            self.refresh();
        }
        let avail = ui.available_rect_before_wrap();
        let list_w = 230.0;
        let list = Rect::from_min_size(avail.min, vec2(list_w, avail.height()));
        let main = Rect::from_min_max(pos2(avail.left() + list_w + 14.0, avail.top()), avail.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            egui::ScrollArea::vertical().id_salt("perf-list").show(ui, |ui| {
                for (item, title, sub, col, q, max) in &items {
                    let (rect, resp) = ui.allocate_exact_size(vec2(list_w - 8.0, 62.0), Sense::click());
                    if self.perf == *item {
                        ui.painter().rect_filled(rect, CornerRadius::same(6), pal.select);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(6), pal.hover);
                    }
                    let g = Rect::from_min_size(rect.left_top() + vec2(8.0, 10.0), vec2(70.0, 42.0));
                    graph(ui, pal, g, q, *max, *col, true);
                    ui.painter().with_clip_rect(rect).text(
                        pos2(g.right() + 10.0, rect.top() + 18.0),
                        Align2::LEFT_CENTER,
                        title,
                        FontId::proportional(14.0),
                        pal.text,
                    );
                    ui.painter().with_clip_rect(rect).text(
                        pos2(g.right() + 10.0, rect.top() + 40.0),
                        Align2::LEFT_CENTER,
                        sub,
                        FontId::proportional(11.5),
                        pal.dim,
                    );
                    table::one_of(&resp, egui::Role::Tab, self.perf == *item, title);
                    resp.ctx.accesskit_node_builder(resp.id, |node| node.set_description(sub.trim()));
                    if self.perf == *item && std::mem::take(&mut self.to_entry) {
                        resp.request_focus();
                    }
                    if resp.clicked() {
                        self.perf = *item;
                    }
                }
                if data.gpu.devices.is_empty() && data.generation < 2 {
                    ui.label(RichText::new("Looking at the graphics cards...").small().color(pal.dim));
                }
            });
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(main), |ui| {
            // a margin on the right: the scroll bar floats over the pane's edge, and the processor's name, the 100% and the graph
            // ran to it and looked cut off (an X1 Yoga, 2026-11-13)
            egui::ScrollArea::vertical().id_salt("perf-main").show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin { left: 0, right: 18, top: 0, bottom: 8 })
                    .show(ui, |ui| self.perf_detail(ui, pal, data, cpu_col, mem_col, disk_col, net_col, gpu_col));
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn perf_detail(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        data: &Data,
        cpu_col: Color32,
        mem_col: Color32,
        disk_col: Color32,
        net_col: Color32,
        gpu_col: Color32,
    ) {
        let h = &data.hist;
        let w = ui.available_width();
        // what it is stands in the list already: here only which one, by its make
        let title = |ui: &mut egui::Ui, kind: &str, make: &str| {
            ui.label(RichText::new(if make.trim().is_empty() { kind } else { make }).size(17.0).strong());
            ui.add_space(4.0);
        };
        let caption = |ui: &mut egui::Ui, left: &str, right: &str| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(left).small().color(pal.dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(right).small().color(pal.dim));
                });
            });
        };
        match self.perf {
            PerfItem::Cpu => {
                let ci = &self.cpu_info;
                title(ui, "CPU", &ci.model);
                ui.horizontal(|ui| {
                    caption(ui, "% Utilization over 60 seconds", "100%");
                });
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.per_core, false, "Overall");
                    ui.selectable_value(&mut self.per_core, true, "Each logical processor");
                });
                if self.per_core && !h.cores.is_empty() {
                    let n = h.cores.len();
                    let cols = ((n as f32).sqrt().ceil() as usize).max(1);
                    let rows = n.div_ceil(cols);
                    let cw = (w - 6.0 * (cols as f32 - 1.0)) / cols as f32;
                    let ch = (cw * 0.55).clamp(40.0, 110.0);
                    let (area, area_resp) = ui.allocate_exact_size(vec2(w, rows as f32 * (ch + 6.0)), Sense::hover());
                    let area_id = area_resp.id;
                    for (i, q) in h.cores.iter().enumerate() {
                        let r = Rect::from_min_size(
                            area.left_top() + vec2((i % cols) as f32 * (cw + 6.0), (i / cols) as f32 * (ch + 6.0)),
                            vec2(cw, ch),
                        );
                        graph(ui, pal, r, q, 100.0, cpu_col, true);
                        let core = ui.interact(r, area_id.with(i), Sense::hover());
                        core.widget_info(|| {
                            let now = q.back().copied().unwrap_or_default();
                            egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Logical processor {i}: {now:.0}%"))
                        });
                    }
                } else {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 300.0), Sense::hover());
                    graph(ui, pal, r, &h.cpu, 100.0, cpu_col, true);
                }
                caption(ui, "60 seconds", "0");
                ui.add_space(10.0);
                let procs = data.procs.iter().filter(|p| !p.kernel).count();
                let speed = data.sys.speed.map(|s| format!("{:.2} GHz", s as f32 / 1000.0)).unwrap_or("-".into());
                let mut live = vec![
                    ("Utilization", format!("{:.0}%", data.sys.cpu), true),
                    ("Speed", speed, true),
                    ("Processes", procs.to_string(), true),
                    ("Threads", data.threads.to_string(), true),
                    ("Up time", duration(data.sys.uptime), true),
                ];
                if let Some(t) = data.cpu_temp {
                    live.push(("Temperature", degrees(t), true));
                }
                let fixed = [
                    ("Base speed", ci.base_mhz.map(|m| format!("{:.2} GHz", m as f32 / 1000.0)).unwrap_or("-".into())),
                    ("Sockets", ci.sockets.to_string()),
                    ("Cores", ci.cores.to_string()),
                    ("Logical processors", ci.logical.to_string()),
                    ("Virtualization", if ci.virtualization { "Supported".into() } else { "Not supported".into() }),
                    ("L1 cache", cache(ci.l1)),
                    ("L2 cache", cache(ci.l2)),
                    ("L3 cache", cache(ci.l3)),
                ];
                live_and_fixed(ui, pal, "cpu", 2, &live, &fixed);
            }
            PerfItem::Mem => {
                let m = &data.sys.mem;
                title(ui, "Memory", &format!("{} of memory", gib(m.total)));
                caption(ui, "Memory usage", &gib(m.total));
                let (r, _) = ui.allocate_exact_size(vec2(w, 260.0), Sense::hover());
                graph(ui, pal, r, &h.mem, 100.0, mem_col, true);
                caption(ui, "60 seconds", "0");
                ui.add_space(8.0);
                // composition: in use, cached, free
                ui.label(RichText::new("Memory composition").small().color(pal.dim));
                let (bar, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                let t = m.total.max(1) as f32;
                let used_w = bar.width() * m.used() as f32 / t;
                let cached_w = bar.width() * (m.cached.min(m.available)) as f32 / t;
                ui.painter().rect_stroke(bar, CornerRadius::ZERO, Stroke::new(1.0, mem_col), StrokeKind::Inside);
                ui.painter().rect_filled(
                    Rect::from_min_size(bar.min, vec2(used_w, bar.height())),
                    CornerRadius::ZERO,
                    mem_col.gamma_multiply(0.6),
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(bar.min + vec2(used_w, 0.0), vec2(cached_w, bar.height())),
                    CornerRadius::ZERO,
                    mem_col.gamma_multiply(0.2),
                );
                ui.add_space(10.0);
                egui::Grid::new("mem").num_columns(3).spacing([28.0, 10.0]).show(ui, |ui| {
                    stat(ui, pal, "In use", &gib(m.used()), true);
                    stat(ui, pal, "Available", &gib(m.available), true);
                    stat(ui, pal, "Cached", &gib(m.cached), true);
                    ui.end_row();
                    stat(ui, pal, "Committed", &format!("{}/{}", gib(m.committed), gib(m.commit_limit)), false);
                    stat(
                        ui,
                        pal,
                        "Swap in use",
                        &format!("{}/{}", gib(m.swap_total.saturating_sub(m.swap_free)), gib(m.swap_total)),
                        false,
                    );
                    ui.end_row();
                });
            }
            PerfItem::Disk(i) => {
                let Some(d) = data.sys.disks.get(i) else { return };
                let empty = (VecDeque::new(), VecDeque::new(), VecDeque::new());
                let q = h.disks.get(&d.name).unwrap_or(&empty);
                title(ui, &format!("Disk {i} ({})", d.name), &d.model);
                let health = data.health.get(&d.name);
                if let Some(h) = health.filter(|h| !h.wrong.is_empty()) {
                    let says = format!("This disk reports a problem. {} Back up what is on it.", h.wrong.join(" "));
                    ui.add(egui::Label::new(RichText::new(says).color(pal.red)).wrap());
                    ui.add_space(4.0);
                }
                caption(ui, "Active time", "100%");
                let (r, _) = ui.allocate_exact_size(vec2(w, 200.0), Sense::hover());
                graph(ui, pal, r, &q.0, 100.0, disk_col, true);
                caption(ui, "60 seconds", "0");
                ui.add_space(8.0);
                let max = rate_scale(peak(&q.1).max(peak(&q.2)));
                caption(ui, "Disk transfer rate (read: solid, write: light)", &rate(max as f64));
                let (r, _) = ui.allocate_exact_size(vec2(w, 140.0), Sense::hover());
                graph(ui, pal, r, &q.1, max, disk_col, true);
                graph(ui, pal, r, &q.2, max, disk_col.gamma_multiply(0.5), false);
                ui.add_space(10.0);
                let live = [
                    ("Active time", format!("{:.0}%", d.active), true),
                    ("Read speed", rate(d.read_rate), true),
                    ("Write speed", rate(d.write_rate), true),
                ];
                let mut fixed = vec![("Capacity", size(d.size)), ("Type", d.kind.clone())];
                let own = data.disk_temp.as_ref().filter(|(name, _)| *name == d.name).map(|(_, t)| *t);
                fixed.extend(own.or(health.and_then(|h| h.temp)).map(|t| ("Temperature", degrees(t))));
                if let Some(h) = health {
                    fixed.push(("Health", if h.wrong.is_empty() { "Good" } else { "Problem" }.into()));
                    fixed.extend(h.used.map(|u| ("Rated life used", format!("{u}%"))));
                    fixed.extend(h.written.map(|w| ("Written so far", size(w))));
                    fixed.extend(h.bad_sectors.map(|n| ("Bad sectors", n.to_string())));
                    fixed.extend(h.hours.map(|n| ("Powered on for", powered(n))));
                }
                live_and_fixed(ui, pal, "disk", 3, &live, &fixed);
            }
            PerfItem::Net(i) => {
                let Some(a) = data.sys.adapters.get(i) else { return };
                let empty = (VecDeque::new(), VecDeque::new());
                let q = h.nets.get(&a.name).unwrap_or(&empty);
                title(ui, &a.kind, &a.name);
                let max = rate_scale(peak(&q.0).max(peak(&q.1)));
                caption(ui, "Throughput (receive: solid, send: light)", &bits(max as f64));
                let (r, _) = ui.allocate_exact_size(vec2(w, 300.0), Sense::hover());
                graph(ui, pal, r, &q.1, max, net_col, true);
                graph(ui, pal, r, &q.0, max, net_col.gamma_multiply(0.55), false);
                caption(ui, "60 seconds", "0");
                ui.add_space(10.0);
                egui::Grid::new("net").num_columns(3).spacing([28.0, 10.0]).show(ui, |ui| {
                    stat(ui, pal, "Send", &bits(a.send_rate), true);
                    stat(ui, pal, "Receive", &bits(a.recv_rate), true);
                    stat(
                        ui,
                        pal,
                        "Link speed",
                        &a.speed
                            .map(|s| if s >= 1000 { format!("{:.1} Gbps", s as f32 / 1000.0) } else { format!("{s} Mbps") })
                            .unwrap_or("-".into()),
                        true,
                    );
                    ui.end_row();
                });
            }
            PerfItem::Gpu(i) => {
                let Some(g) = data.gpu.devices.get(i) else {
                    ui.label("That graphics card is gone.");
                    return;
                };
                let empty = GpuHistory::default();
                let q = h.gpus.get(&g.key).unwrap_or(&empty);
                self.gpu_page(ui, pal, data, g, q, gpu_col);
            }
        }
    }
}

// ---------------------------------------------------------------- start

fn pidfile() -> std::path::PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join(format!("{APP_ID}.pid"))
}

/// An open Task Manager is brought to the front instead of opening a second one (Ctrl+Shift+Esc again).
fn already_open() -> bool {
    let Some(pid) = std::fs::read_to_string(pidfile()).ok().and_then(|s| s.trim().parse::<u32>().ok()) else { return false };
    if pid == std::process::id() {
        return false;
    }
    let (Ok(theirs), Ok(ours)) = (std::fs::read_link(format!("/proc/{pid}/exe")), std::env::current_exe()) else { return false };
    if theirs.to_string_lossy().trim_end_matches(" (deleted)") != ours.to_string_lossy() {
        return false;
    }
    if let Some(w) = desk::windows().into_iter().find(|w| w.pid == pid) {
        desk::focus_window(&w.address);
    }
    true
}

/// `--tab performance` (or processes, connections, history, startup, users, details, services; `gpu` is Performance on the first
/// graphics card): the tab it opens on.
fn start_tab(args: &[String]) -> Tab {
    let want = args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)).map(|s| s.to_lowercase()).unwrap_or_default();
    if want == "gpu" {
        return Tab::Performance;
    }
    TABS.iter()
        .find(|(_, name)| name.to_lowercase().replace("app ", "").starts_with(&want) && !want.is_empty())
        .map(|t| t.0)
        .unwrap_or(Tab::Processes)
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--record") {
        record::run();
    }
    let tab = start_tab(&args);
    let perf = if args.windows(2).any(|w| w[0] == "--tab" && w[1].eq_ignore_ascii_case("gpu")) { PerfItem::Gpu(0) } else { PerfItem::Cpu };
    let made_up = args.iter().any(|a| a == "--demo");
    if !made_up {
        if already_open() {
            return Ok(());
        }
        let _ = std::fs::write(pidfile(), std::process::id().to_string());
    }
    let options = eframe::NativeOptions {
        viewport: SIZES.open(egui::ViewportBuilder::default().with_title("Task Manager").with_app_id(APP_ID).with_decorations(false)),
        ..Default::default()
    };
    let r = eframe::run_native(
        "Task Manager",
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            Ok(Box::new(if made_up { demo::app(tab, perf) } else { App::new(cc, tab, perf) }))
        }),
    );
    if !made_up {
        let _ = std::fs::remove_file(pidfile());
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_like_windows() {
        assert_eq!(mb(150 * 1024 * 1024), "150.0 MB");
        assert_eq!(mb(12 * 1024 * 1024 * 1024), "12.0 GB");
        assert_eq!(rate(0.0), "0.0 MB/s");
        assert_eq!(rate(20_480.0), "20 KB/s");
        assert_eq!(rate(3.0 * 1_048_576.0), "3.0 MB/s");
        assert_eq!(bits(125_000.0), "1.0 Mbps");
        assert_eq!(duration(3725.0), "1:02:05");
        assert_eq!(duration(90061.0), "1:01:01:01");
        assert_eq!(priority(0), "Normal");
        assert_eq!(priority(-5), "High");
        assert_eq!(priority(19), "Low");
        assert_eq!(size(1_500_000_000), "1.5 GB");
        assert_eq!((cache(512 * 1024), cache(16 << 20)), ("512 KB".to_string(), "16.0 MB".to_string()));
    }

    /// "Suspended" as the Status cell draws it reads on the row it is on, selected or not (YGG-503).
    #[test]
    fn suspended_reads_on_a_selected_row() {
        for (dark, sel) in [(false, false), (false, true), (true, false), (true, true)] {
            let pal = theme::palette_with(dark, None, false);
            let mut out = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                status_cell(ui, &pal, Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, ROW_H)), sel, true, false);
            });
            out.textures_delta.clear();
            let ink = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.job.sections[0].format.color),
                _ => None,
            });
            let r = theme::contrast(ink.expect("the cell's text"), if sel { pal.select } else { pal.bg });
            assert!(r >= 4.5, "dark {dark}, selected {sel}: {r:.2}:1");
        }
    }

    /// YGG-439: a card that gives every number had its facts written over them.
    #[test]
    fn numbers_and_facts_never_touch() {
        let g = gpu::Device {
            driver: "nvidia".into(),
            driver_version: Some("610.43.02".into()),
            cuda: Some("13.4".into()),
            integrated: Some(false),
            util: Some(100.0),
            dedicated: Some(10 << 30),
            dedicated_total: Some(11 << 30),
            shared: Some(20 << 30),
            shared_total: Some(47 << 30),
            temp: Some(84.0),
            power: Some(251.0),
            power_limit: Some(300.0),
            clock: Some(1965),
            clock_max: Some(2160),
            mem_clock: Some(7000),
            mem_clock_max: Some(7000),
            fan_pct: Some(100.0),
            fan_rpm: Some(3300),
            link: Some((3, 16)),
            link_max: Some((4, 16)),
            pcie_tx: Some(9e8),
            pcie_rx: Some(9e8),
            location: Some("0000:01:00.0".into()),
            ..Default::default()
        };
        let (live, fixed) = (gpu_stats(&g), gpu_facts(&g));
        let pal = theme::palette(true);
        // the narrowest window's page, up to one over the whole of a wide screen
        let (mut under, mut beside) = (0, 0);
        for w in (460..1600).step_by(20) {
            let ctx = egui::Context::default();
            let mut texts: Vec<(String, Rect)> = vec![];
            // (a grid knows its columns from the frame before)
            for _ in 0..3 {
                let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(w as f32, 700.0));
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| live_and_fixed(ui, &pal, "gpu", 3, &live, &fixed));
                out.textures_delta.clear();
                texts = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some((t.galley.text().into(), t.galley.rect.translate(t.pos.to_vec2()))),
                        _ => None,
                    })
                    .collect();
            }
            assert_eq!(texts.len(), 2 * (live.len() + fixed.len()), "at {w}");
            for (i, (a, ra)) in texts.iter().enumerate() {
                assert!(ra.right() <= w as f32, "{a:?} ends at {} of {w}", ra.right());
                for (b, rb) in &texts[i + 1..] {
                    assert!(!ra.shrink(0.5).intersects(rb.shrink(0.5)), "{a:?} and {b:?} at {w}");
                }
            }
            let top = |of: &str| texts.iter().find(|(t, _)| t == of).unwrap().1.top();
            if top("Driver") > top("PCIe receive") {
                under += 1;
            } else {
                beside += 1;
            }
        }
        assert!(under > 0 && beside > 0, "{under} {beside}");
    }

    #[test]
    fn sessions() {
        let v = parse_sessions(
            r#"[{"session":"3","uid":1000,"user":"me","seat":"seat0","state":"active"},{"session":"4","uid":1000,"user":"me","state":"online"},{"session":"9","uid":1001,"user":"agent","state":"online"}]"#,
        );
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].user.as_str(), v[0].state.as_str()), ("me", "active"));
        assert!(parse_sessions("x").is_empty());
    }

    #[test]
    fn running_a_task_checks_the_program() {
        assert!(run_task("", false).is_err());
        assert!(run_task("no-such-program-xyz --flag", false).unwrap_err().contains("no-such-program-xyz"));
    }

    #[test]
    fn rate_scales_round_up() {
        assert_eq!(rate_scale(0.0), 102_400.0);
        assert_eq!(rate_scale(150_000.0), 204_800.0);
        let mut q = VecDeque::new();
        for i in 0..70 {
            push(&mut q, i as f32);
        }
        assert_eq!(q.len(), HISTORY);
        assert_eq!(peak(&q), 69.0);
    }

    #[test]
    fn start_tabs() {
        let a = |s: &str| start_tab(&["x".into(), "--tab".into(), s.into()]);
        assert_eq!(a("performance"), Tab::Performance);
        assert_eq!(a("history"), Tab::History);
        assert_eq!(a("Services"), Tab::Services);
        assert_eq!(a("gpu"), Tab::Performance);
        assert_eq!(start_tab(&["x".into()]), Tab::Processes);
        assert_eq!(a(""), Tab::Processes);
    }

    #[test]
    fn widths_share_what_is_left() {
        let cols = [c(Col::Name, "Name", 0.0, false), c(Col::Cpu, "CPU", 80.0, true), c(Col::Mem, "Memory", 100.0, true)];
        assert_eq!(widths(&cols, 500.0), vec![320.0, 80.0, 100.0]);
        assert_eq!(widths(&cols, 200.0)[0], 120.0, "the name column keeps a minimum");
    }
}

#[cfg(test)]
mod reader_tests;
