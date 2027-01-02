//! Fylgja's Stats section: gauges for the processor, graphics card and memory; the disk, network and
//! uptime; the apps using the most; and an internet speed test. Read once a second, and only while
//! the Stats section is showing. The parsing and number formatting are separate so they can be tested.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use resvg::tiny_skia::Pixmap;

use yggdrasil_conf::size::human_size;

use crate::drawn::Key;
use crate::fylgja::{fit, over, FAct, FHit};
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::shell::Model;
use crate::tones::{self, WHITE};

pub const CARD_W: f32 = 486.0;

/// Width of each gauge tile, and the space round the ring (the same above, below and at the sides).
const TILE_W: f32 = 96.0;
const CHIP_FONT: f32 = 8.0;

/// Dim text (with high contrast `paint::HC_DIM`).
fn dim() -> Rgba {
    paint::hc_or(tones::night().dim, paint::HC_DIM)
}
/// Faint lines and tracks (with high contrast `paint::HC_LINE`, lines at 3:1).
fn faint() -> Rgba {
    paint::hc_or(tones::night().groove, paint::HC_LINE)
}
/// A tile on the black card (with high contrast `paint::HC_TILE`).
fn tile() -> Rgba {
    paint::hc_or(tones::night().well, paint::HC_TILE)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub percent: u32,
    pub clock_mhz: u32,
    pub vram_used_mb: u64,
    pub vram_total_mb: u64,
}

/// An app (all of its processes) and what it uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TopApp {
    /// The program's name as the kernel keeps it (15 letters at most).
    pub comm: String,
    /// Share of the whole processor, in percent.
    pub cpu: f32,
    pub rss_mb: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatsSnap {
    pub ready: bool,
    pub cpu_name: String,
    pub cpu_percent: u32,
    pub cpu_ghz: f32,
    pub gpu: Option<Gpu>,
    pub mem_used_mb: u64,
    pub mem_total_mb: u64,
    pub mem_free_mb: u64,
    pub disk_name: String,
    /// In bytes.
    pub disk_used: u64,
    pub disk_total: u64,
    pub down_bps: u64,
    pub up_bps: u64,
    pub uptime_s: u64,
    pub top_cpu: Vec<TopApp>,
    pub top_ram: Vec<TopApp>,
}

#[derive(Clone, Debug, Default)]
pub enum Speed {
    #[default]
    Idle,
    /// "Download" or "Upload", whichever is being measured.
    Running(&'static str),
    Done {
        down_mbps: f32,
        up_mbps: f32,
        at: Instant,
    },
    Failed(String),
}

// ---------------------------------------------------------------- parsing and formatting

/// "Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz" -> "Intel Core i9-9900K".
pub fn clean_cpu_name(raw: &str) -> String {
    let mut s = raw.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    if let Some(i) = s.find(" @ ") {
        s.truncate(i);
    }
    let s = s.replace(" CPU", "").replace(" Processor", "");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first "model name" in /proc/cpuinfo.
pub fn cpu_name_from(cpuinfo: &str) -> String {
    cpuinfo
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| clean_cpu_name(v.trim()))
        .unwrap_or_default()
}

/// One `nvidia-smi --query-gpu=name,utilization.gpu,clocks.gr,memory.used,memory.total --format=csv,noheader,nounits` line.
pub fn parse_nvidia(line: &str) -> Option<Gpu> {
    let f: Vec<&str> = line.trim().split(',').map(|x| x.trim()).collect();
    if f.len() < 5 {
        return None;
    }
    Some(Gpu {
        name: f[0].trim_start_matches("NVIDIA ").to_string(),
        percent: f[1].parse().ok()?,
        clock_mhz: f[2].parse().ok()?,
        vram_used_mb: f[3].parse().ok()?,
        vram_total_mb: f[4].parse().ok()?,
    })
}

/// Bytes received and sent over the real network interfaces, from /proc/net/dev.
pub fn parse_net_dev(text: &str) -> (u64, u64) {
    let (mut rx, mut tx) = (0u64, 0u64);
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else { continue };
        let name = name.trim();
        if name == "lo" || name.starts_with("veth") || name.starts_with("docker") || name.starts_with("br-") || name.starts_with("virbr") {
            continue;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        if f.len() >= 9 {
            rx += f[0];
            tx += f[8];
        }
    }
    (rx, tx)
}

/// (name, utime + stime in ticks, resident pages) from a /proc/PID/stat line.
pub fn parse_proc_stat(line: &str) -> Option<(String, u64, u64)> {
    let open = line.find('(')?;
    let close = line.rfind(')')?;
    let name = line[open + 1..close].to_string();
    let f: Vec<&str> = line[close + 1..].split_whitespace().collect();
    // after the name: state is field 0, utime 11, stime 12, rss 21
    let utime: u64 = f.get(11)?.parse().ok()?;
    let stime: u64 = f.get(12)?.parse().ok()?;
    let rss: i64 = f.get(21)?.parse().ok()?;
    Some((name, utime + stime, rss.max(0) as u64))
}

pub fn fmt_rate(bps: u64) -> String {
    if bps >= 1_000_000 {
        format!("{:.1} MB/s", bps as f32 / 1_000_000.0)
    } else if bps >= 1_000 {
        format!("{} KB/s", bps / 1_000)
    } else {
        format!("{bps} B/s")
    }
}

/// "1.2M", "300K", "12": for the narrowest tile.
pub fn fmt_rate_tiny(bps: u64) -> String {
    if bps >= 1_000_000 {
        format!("{:.1}M", bps as f32 / 1_000_000.0)
    } else if bps >= 1_000 {
        format!("{}K", bps / 1_000)
    } else {
        format!("{bps}")
    }
}

pub fn fmt_uptime(s: u64) -> String {
    let (d, h, m) = (s / 86_400, s / 3_600 % 24, s / 60 % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} m")
    } else {
        format!("{m} m")
    }
}

pub fn fmt_mb(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1} GB", mb as f32 / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

/// "5 min ago" for the speed test's last result.
pub fn fmt_ago(secs: u64) -> String {
    let now = crate::notify::now_secs();
    crate::notify::ago(now.saturating_sub(secs), now)
}

/// Mbps from bytes moved over `secs` seconds.
pub fn mbps(bytes: u64, secs: f32) -> f32 {
    if secs <= 0.0 {
        0.0
    } else {
        bytes as f32 * 8.0 / 1_000_000.0 / secs
    }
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

fn cpu_ghz() -> f32 {
    let mut sum = 0u64;
    let mut n = 0u64;
    if let Ok(rd) = std::fs::read_dir("/sys/devices/system/cpu") {
        for e in rd.flatten() {
            if let Some(khz) =
                std::fs::read_to_string(e.path().join("cpufreq/scaling_cur_freq")).ok().and_then(|t| t.trim().parse::<u64>().ok())
            {
                sum += khz;
                n += 1;
            }
        }
    }
    if n > 0 {
        return sum as f32 / n as f32 / 1_000_000.0;
    }
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    info.lines()
        .find(|l| l.starts_with("cpu MHz"))
        .and_then(|l| l.split_once(':'))
        .and_then(|(_, v)| v.trim().parse::<f32>().ok())
        .map(|m| m / 1000.0)
        .unwrap_or(0.0)
}

fn amd_gpu() -> Option<Gpu> {
    for e in std::fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if !n.starts_with("card") || n.contains('-') {
            continue;
        }
        let d = e.path().join("device");
        let read = |f: &str| std::fs::read_to_string(d.join(f)).ok().map(|t| t.trim().to_string());
        let Some(busy) = read("gpu_busy_percent").and_then(|b| b.parse::<u32>().ok()) else { continue };
        let mb = |f: &str| read(f).and_then(|b| b.parse::<u64>().ok()).map(|b| b / 1_048_576).unwrap_or(0);
        let clock = read("pp_dpm_sclk")
            .and_then(|t| t.lines().find(|l| l.contains('*')).and_then(|l| l.split_whitespace().nth(1).map(String::from)))
            .and_then(|m| m.trim_end_matches("Mhz").trim_end_matches("MHz").parse::<u32>().ok())
            .unwrap_or(0);
        return Some(Gpu {
            name: read("product_name").unwrap_or_else(|| "AMD Radeon".to_string()),
            percent: busy,
            clock_mhz: clock,
            vram_used_mb: mb("mem_info_vram_used"),
            vram_total_mb: mb("mem_info_vram_total"),
        });
    }
    None
}

/// The disk the system is on, as "Model (device)" or just "Disk (device)".
fn root_disk_name() -> String {
    let src = out("findmnt", &["-no", "SOURCE", "/"]);
    let dev = src.trim().split('[').next().unwrap_or("").trim().to_string();
    let parent = out("lsblk", &["-no", "PKNAME", &dev]).lines().next().unwrap_or("").trim().to_string();
    let base = if parent.is_empty() { dev.trim_start_matches("/dev/").to_string() } else { parent };
    if base.is_empty() {
        return "Disk".to_string();
    }
    let model = out("lsblk", &["-dno", "MODEL", &format!("/dev/{base}")]).trim().to_string();
    if model.is_empty() {
        format!("Disk ({base})")
    } else {
        format!("{model} ({base})")
    }
}

/// Reads the numbers once a second into `shared` while `active` is set; the heavy ones only while `wanted` is.
pub fn spawn_poller(active: Arc<AtomicBool>, wanted: Arc<AtomicBool>, shared: Arc<Mutex<StatsSnap>>) {
    std::thread::spawn(move || {
        let mut snap =
            StatsSnap { cpu_name: cpu_name_from(&std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default()), ..Default::default() };
        let mut disk_name: Option<String> = None;
        let mut prev_cpu: Option<(u64, u64)> = None;
        let mut prev_procs: HashMap<u32, u64> = HashMap::new();
        let mut prev_net: Option<((u64, u64), Instant)> = None;
        let page_mb = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let mut has_nvidia = true;
        // NVIDIA's card has answered with a reading at least once: then a bad reading ("[N/A]" while it wakes) is only that
        // reading, never the end of asking it
        let mut nvidia_seen = false;
        // a debug build's made-up apps (YGGDRASIL_PANEL_FIXTURE's "top_apps"), in place of the processes it finds
        let fixture_apps = crate::quick::fixture_top_apps();
        while active.load(Ordering::Relaxed) {
            if !wanted.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            }
            let started = Instant::now();
            // processor
            let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
            let cur = crate::fylgja::parse_cpu_stat(&stat);
            let total_delta = match (prev_cpu, cur) {
                (Some(p), Some(c)) if c.1 > p.1 => {
                    snap.cpu_percent = (((c.0 - p.0) * 100) / (c.1 - p.1)) as u32;
                    c.1 - p.1
                }
                _ => 0,
            };
            prev_cpu = cur;
            snap.cpu_ghz = cpu_ghz();
            // processes, and the apps using the most
            let mut now: HashMap<u32, u64> = HashMap::new();
            let mut by_app: HashMap<String, (u64, u64)> = HashMap::new();
            if let Ok(rd) = std::fs::read_dir("/proc") {
                for e in rd.flatten() {
                    let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
                    let Some((name, ticks, rss)) = std::fs::read_to_string(e.path().join("stat")).ok().and_then(|l| parse_proc_stat(&l))
                    else {
                        continue;
                    };
                    let delta = prev_procs.get(&pid).map(|p| ticks.saturating_sub(*p)).unwrap_or(0);
                    now.insert(pid, ticks);
                    let ent = by_app.entry(name).or_insert((0, 0));
                    ent.0 += delta;
                    ent.1 += rss * page_mb / 1_048_576;
                }
            }
            prev_procs = now;
            let apps: Vec<TopApp> = by_app
                .into_iter()
                .map(|(comm, (d, mb))| TopApp {
                    comm,
                    cpu: if total_delta > 0 { d as f32 * 100.0 / total_delta as f32 } else { 0.0 },
                    rss_mb: mb,
                })
                .collect();
            let mut by_cpu = apps.clone();
            by_cpu.sort_by(|a, b| b.cpu.partial_cmp(&a.cpu).unwrap_or(std::cmp::Ordering::Equal));
            snap.top_cpu = by_cpu.into_iter().take(4).collect();
            let mut by_ram = apps;
            if let Some(made_up) = &fixture_apps {
                snap.top_cpu = made_up.clone();
                snap.top_cpu.sort_by(|a, b| b.cpu.partial_cmp(&a.cpu).unwrap_or(std::cmp::Ordering::Equal));
                snap.top_cpu.truncate(4);
                by_ram = made_up.clone();
            }
            by_ram.sort_by_key(|a| std::cmp::Reverse(a.rss_mb));
            snap.top_ram = by_ram.into_iter().take(4).collect();
            // memory
            if let Some((used, total)) = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| crate::fylgja::parse_meminfo(&m)) {
                snap.mem_used_mb = used;
                snap.mem_total_mb = total;
                snap.mem_free_mb = total.saturating_sub(used);
            }
            // graphics card: NVIDIA's while nvidia-smi answers with a reading; when it is missing or fails (it prints its
            // "couldn't communicate with the NVIDIA driver" on standard output: installed, but no NVIDIA card or driver in
            // use), the AMD card's from sysfs from then on
            let nvidia = if has_nvidia {
                let o = out(
                    "nvidia-smi",
                    &["--query-gpu=name,utilization.gpu,clocks.gr,memory.used,memory.total", "--format=csv,noheader,nounits"],
                );
                let g = o.lines().next().and_then(parse_nvidia);
                nvidia_seen |= g.is_some();
                has_nvidia = nvidia_seen;
                g
            } else {
                None
            };
            snap.gpu = if nvidia_seen { nvidia } else { nvidia.or_else(amd_gpu) };
            // disk, network, uptime
            let name = disk_name.get_or_insert_with(root_disk_name).clone();
            snap.disk_name = name;
            let df = out("df", &["-B1", "--output=used,size", "/"]);
            let n: Vec<u64> = df.lines().nth(1).unwrap_or("").split_whitespace().filter_map(|v| v.parse().ok()).collect();
            if n.len() == 2 {
                snap.disk_used = n[0];
                snap.disk_total = n[1];
            }
            let net = parse_net_dev(&std::fs::read_to_string("/proc/net/dev").unwrap_or_default());
            if let Some((p, at)) = prev_net {
                let dt = at.elapsed().as_secs_f32().max(0.2);
                snap.down_bps = (net.0.saturating_sub(p.0) as f32 / dt) as u64;
                snap.up_bps = (net.1.saturating_sub(p.1) as f32 / dt) as u64;
            }
            prev_net = Some((net, Instant::now()));
            snap.uptime_s = std::fs::read_to_string("/proc/uptime")
                .ok()
                .and_then(|u| u.split_whitespace().next().and_then(|v| v.parse::<f32>().ok()))
                .unwrap_or(0.0) as u64;
            snap.ready = true;
            if let Ok(mut g) = shared.lock() {
                *g = snap.clone();
            }
            let spent = started.elapsed();
            if spent < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_secs(1) - spent);
            }
        }
    });
}

// ---------------------------------------------------------------- the speed test

/// Measures download and upload against Cloudflare's speed-test servers with `curl` (several
/// connections at once). It connects to the internet only when this is called, i.e. when you press the button.
pub fn run_speedtest(state: Arc<Mutex<Speed>>) {
    {
        let Ok(mut g) = state.lock() else { return };
        if matches!(*g, Speed::Running(_)) {
            return;
        }
        *g = Speed::Running("Download");
    }
    std::thread::spawn(move || {
        let set = |s: Speed| {
            if let Ok(mut g) = state.lock() {
                *g = s;
            }
        };
        let down = measure(true);
        let Some(down) = down else { return set(Speed::Failed("Couldn't reach the speed test server. Check your connection.".into())) };
        set(Speed::Running("Upload"));
        let Some(up) = measure(false) else { return set(Speed::Failed("The upload test failed.".into())) };
        set(Speed::Done { down_mbps: down, up_mbps: up, at: Instant::now() });
    });
}

/// Four downloads of 10 MB, or three uploads of 5 MB, at the same time; the total over the longest.
fn measure(download: bool) -> Option<f32> {
    let n = if download { 4 } else { 3 };
    let started = Instant::now();
    let mut kids = vec![];
    for _ in 0..n {
        kids.push(transfer("curl", download)?);
    }
    let mut bytes = 0u64;
    for k in kids {
        bytes += k.join().ok()??;
    }
    if bytes == 0 {
        return None;
    }
    Some(mbps(bytes, started.elapsed().as_secs_f32()))
}

/// One download of 10 MB or upload of 5 MB with CURL (by argv; the upload's zeros written into its standard input from here,
/// where a shell line once ran `head -c 5000000 /dev/zero | curl ... --data-binary @-`): the bytes curl reports moved.
fn transfer(curl: &str, download: bool) -> Option<std::thread::JoinHandle<Option<u64>>> {
    use std::io::{Read, Write};
    let mut c = Command::new(curl);
    if download {
        c.args(["-s", "-m", "40", "-o", "/dev/null", "-w", "%{size_download}", "https://speed.cloudflare.com/__down?bytes=10000000"]);
        c.stdin(Stdio::null());
    } else {
        c.args(["-s", "-m", "40", "-o", "/dev/null", "-w", "%{size_upload}", "--data-binary", "@-", "https://speed.cloudflare.com/__up"]);
        c.stdin(Stdio::piped());
    }
    let mut kid = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let stdin = kid.stdin.take();
    let mut out = kid.stdout.take()?;
    Some(std::thread::spawn(move || {
        if let Some(mut w) = stdin {
            // curl may stop reading (a time-out, an error): a write that fails then ends the feeding
            let zeros = [0u8; 64 * 1024];
            let mut left = 5_000_000usize;
            while left > 0 {
                let n = left.min(zeros.len());
                if w.write_all(&zeros[..n]).is_err() {
                    break;
                }
                left -= n;
            }
        }
        let mut text = String::new();
        let _ = out.read_to_string(&mut text);
        let _ = kid.wait();
        Some(text.trim().parse::<f64>().unwrap_or(0.0) as u64)
    }))
}

// ---------------------------------------------------------------- drawing

/// A chip's width, counted from its letters (a space is half as wide) so that the card's height can be known before drawing.
fn chip_w(text: &str) -> f32 {
    text.chars().map(|c| if c == ' ' { 2.15 } else { 4.3 }).sum::<f32>() + 7.0
}

/// The chips on each gauge tile: the processor, the graphics card, the memory.
fn chip_texts(st: &StatsSnap) -> [Vec<String>; 3] {
    let gpu = match &st.gpu {
        Some(g) => {
            let clock =
                if g.clock_mhz >= 1000 { format!("{:.1} GHz", g.clock_mhz as f32 / 1000.0) } else { format!("{} MHz", g.clock_mhz) };
            vec![clock, format!("{:.1}/{:.0} GB", g.vram_used_mb as f32 / 1024.0, g.vram_total_mb as f32 / 1024.0)]
        }
        None => vec![],
    };
    [vec![format!("{:.1} GHz", st.cpu_ghz)], gpu, vec![format!("{} free", fmt_mb(st.mem_free_mb))]]
}

/// The chips laid side by side, starting a new row when the next would not fit.
fn chip_rows(chips: &[String]) -> Vec<Vec<usize>> {
    let avail = TILE_W - 8.0;
    let mut rows: Vec<Vec<usize>> = vec![];
    let mut used = 0.0;
    for (i, c) in chips.iter().enumerate() {
        let w = chip_w(c);
        if rows.is_empty() || used + 3.0 + w > avail {
            rows.push(vec![i]);
            used = w;
        } else {
            rows.last_mut().unwrap().push(i);
            used += 3.0 + w;
        }
    }
    rows
}

/// How many rows of chips the tallest tile needs (at least one).
fn chip_row_count(st: &StatsSnap) -> usize {
    chip_texts(st).iter().map(|c| chip_rows(c).len()).max().unwrap_or(1).max(1)
}

/// The gauge tiles' height for that many rows of chips.
fn tile_h(rows: usize) -> f32 {
    121.0 + 18.0 * (rows as f32 - 1.0) + 16.0 + 12.0
}

/// The card's height: the gauge tiles, the row under them, the button for Task Manager when that is installed, and the space round
/// and between.
pub fn card_h(m: &Model) -> f32 {
    let tasks = if m.fylgja.task_manager { 6.0 + TASKS_H } else { 0.0 };
    10.0 + tile_h(chip_row_count(&m.fylgja.stats)) + 6.0 + 44.0 + tasks + 10.0
}

/// The button for Task Manager, along the bottom of the card: its height.
const TASKS_H: f32 = 30.0;

fn chip(pix: &mut Pixmap, s: f32, fonts: &Fonts, x: f32, y: f32, text: &str) {
    let w = chip_w(text);
    paint::fill_rounded(pix, x * s, y * s, w * s, 16.0 * s, 4.0 * s, tones::night().tile_lit);
    let tw = paint::text_width(&fonts.regular, CHIP_FONT * s, text);
    paint::draw_text(pix, &fonts.regular, CHIP_FONT * s, (x + w / 2.0) * s - tw / 2.0, (y + 8.0) * s, WHITE, text);
}

/// A gauge tile: a ring with the percentage, then the name, two lines of detail and chips.
#[allow(clippy::too_many_arguments)]
fn gauge(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    rect: (f32, f32, f32, f32),
    frac: f32,
    label_pct: &str,
    color: Rgba,
    title: &str,
    sub: &str,
    chips: &[String],
) {
    let (x, y, w, h) = rect;
    paint::fill_rounded(pix, x * s, y * s, w * s, h * s, 14.0 * s, tile());
    let (cx, cy, r) = (x + w / 2.0, y + (w - 58.0) / 2.0 + 29.0, 26.0);
    paint::stroke_arc(pix, cx * s, cy * s, r * s, 6.0 * s, 1.0, faint());
    paint::stroke_arc(pix, cx * s, cy * s, r * s, 6.0 * s, frac.clamp(0.0, 1.0), color);
    let tw = paint::text_width(&fonts.bold, 14.0 * s, label_pct);
    paint::draw_text(pix, &fonts.bold, 14.0 * s, cx * s - tw / 2.0, cy * s, WHITE, label_pct);
    let t = paint::text_width(&fonts.bold, 13.0 * s, title);
    paint::draw_text(pix, &fonts.bold, 13.0 * s, cx * s - t / 2.0, (y + 89.0) * s, WHITE, title);
    // the processor or card's name over up to two lines
    let (lines, _) = crate::fylgja::wrap(&fonts.regular, 8.5 * s, sub, (w - 8.0) * s, 2);
    for (i, l) in lines.iter().enumerate() {
        let lw = paint::text_width(&fonts.regular, 8.5 * s, l);
        paint::draw_text(pix, &fonts.regular, 8.5 * s, cx * s - lw / 2.0, (y + 101.0 + 11.0 * i as f32) * s, dim(), l);
    }
    // the chips side by side, centred, a new row when they would not fit
    for (r, row) in chip_rows(chips).iter().enumerate() {
        let total: f32 = row.iter().map(|&i| chip_w(&chips[i])).sum::<f32>() + 3.0 * (row.len() - 1) as f32;
        let mut at = cx - total / 2.0;
        for &i in row {
            chip(pix, s, fonts, at, y + 121.0 + 18.0 * r as f32, &chips[i]);
            at += chip_w(&chips[i]) + 3.0;
        }
    }
}

fn small_tile(pix: &mut Pixmap, s: f32, fonts: &Fonts, rect: (f32, f32, f32, f32), label: &str, value: &str) {
    let (x, y, w, h) = rect;
    paint::fill_rounded(pix, x * s, y * s, w * s, h * s, 12.0 * s, tile());
    let mut size = 12.0;
    while size > 9.0 && paint::text_width(&fonts.bold, size * s, value) > (w - 16.0) * s {
        size -= 0.5;
    }
    paint::draw_text(
        pix,
        &fonts.bold,
        9.0 * s,
        (x + 10.0) * s,
        (y + 12.0) * s,
        dim(),
        &fit(&fonts.bold, 9.0 * s, &label.to_uppercase(), (w - 16.0) * s),
    );
    paint::draw_text(pix, &fonts.bold, size * s, (x + 10.0) * s, (y + 29.0) * s, WHITE, &fit(&fonts.bold, size * s, value, (w - 16.0) * s));
}

/// The name to show for a program: the matching app's, else the program's own.
fn app_name<'a>(m: &'a Model, comm: &'a str) -> (&'a str, Option<&'a str>) {
    for a in m.apps.iter() {
        let prog = crate::apps::command(&a.exec).first().map(|p| p.rsplit('/').next().unwrap_or(p).to_string()).unwrap_or_default();
        let cut: String = prog.chars().take(15).collect();
        if !comm.is_empty() && (cut == comm || (comm.len() >= 6 && cut.starts_with(comm))) {
            return (&a.name, Some(&a.icon));
        }
    }
    (comm, None)
}

/// What it is drawn from; `speed`: what the speed test says (`speed_words`); `on_tasks`: the keyboard is on the button for Task Manager.
pub fn key(k: &mut Key, m: &Model, speed: &str, on_tasks: bool) {
    k.add((&m.fylgja.stats, m.fylgja.top_ram, &m.apps, speed, (m.fylgja.task_manager, on_tasks)));
}

/// What the card shows, for a screen reader: which line it is, and what it says.
pub fn reader_lines(m: &Model) -> Vec<(&'static str, String)> {
    let (d, st) = (&m.fylgja, &m.fylgja.stats);
    if !st.ready {
        return vec![];
    }
    let [cpu, gpu, ram] = chip_texts(st).map(|c| c.join(", "));
    let gpu = match &st.gpu {
        Some(g) => format!("Graphics card {}%, {}, {gpu}", g.percent, g.name),
        None => "No graphics data".into(),
    };
    let top = if d.top_ram { &st.top_ram } else { &st.top_cpu };
    let top = top.iter().map(|a| {
        let uses = if d.top_ram { fmt_mb(a.rss_mb) } else { format!("{:.0}%", a.cpu) };
        format!("{} {uses}", app_name(m, &a.comm).0)
    });
    let speed = match d.speed.lock().map(|g| g.clone()).unwrap_or_default() {
        Speed::Done { down_mbps, up_mbps, .. } => format!("{down_mbps:.0} Mbps down, {up_mbps:.0} Mbps up"),
        Speed::Running(phase) => format!("measuring, {phase}"),
        Speed::Failed(why) => why,
        Speed::Idle => "not measured yet".into(),
    };
    vec![
        ("cpu", format!("Processor {}%, {}, {cpu}", st.cpu_percent, st.cpu_name)),
        ("gpu", gpu),
        ("ram", format!("Memory {} of {} used, {ram}", fmt_mb(st.mem_used_mb), fmt_mb(st.mem_total_mb))),
        ("disk", format!("{}: {} of {} used", st.disk_name, human_size(st.disk_used), human_size(st.disk_total))),
        ("network", format!("Network: {} down, {} up", fmt_rate(st.down_bps), fmt_rate(st.up_bps))),
        ("uptime", format!("Up for {}", fmt_uptime(st.uptime_s))),
        ("top", format!("Top apps: {}", top.collect::<Vec<_>>().join(", "))),
        ("speed", format!("Internet speed: {speed}")),
    ]
}

/// What the card says of the speed test at `now`, all of it: another thread writes that.
pub fn speed_words(m: &Model, now: Instant) -> String {
    let speed = m.fylgja.speed.lock().map(|g| g.clone()).unwrap_or_default();
    format!("{} {speed:?}", speed_head(&speed, now))
}

fn speed_head(speed: &Speed, now: Instant) -> String {
    match speed {
        Speed::Done { at, .. } => format!("Internet speed · {}", fmt_ago(now.saturating_duration_since(*at).as_secs())),
        Speed::Running(phase) => format!("Internet speed · {phase}…"),
        _ => "Internet speed".to_string(),
    }
}

/// Draws the Stats section inside `card` and adds its clickable parts to `hits`; `on_tasks` as in `key`.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    card: (f32, f32, f32, f32),
    on_tasks: bool,
    pointer: (f32, f32),
    now: Instant,
    fonts: &Fonts,
    icons: &mut Icons,
    hits: &mut Vec<FHit>,
) {
    let (cx, cy, cw, _ch) = card;
    let d = &m.fylgja;
    let st = &d.stats;
    if !st.ready {
        return;
    }
    let (x0, y0) = (cx + 10.0, cy + 10.0);
    let rw = 160.0;
    let left_w = cw - 20.0 - rw - 6.0;
    let tw = (left_w - 12.0) / 3.0;
    let rows = chip_row_count(st);
    let th = tile_h(rows);
    let chips = chip_texts(st);

    // processor
    gauge(
        pix,
        s,
        fonts,
        (x0, y0, tw, th),
        st.cpu_percent as f32 / 100.0,
        &format!("{}%", st.cpu_percent),
        paint::night_accent(255),
        "CPU",
        &st.cpu_name,
        &chips[0],
    );
    // graphics card
    match &st.gpu {
        Some(g) => gauge(
            pix,
            s,
            fonts,
            (x0 + tw + 6.0, y0, tw, th),
            g.percent as f32 / 100.0,
            &format!("{}%", g.percent),
            tones::status().gauge_2,
            "GPU",
            &g.name,
            &chips[1],
        ),
        None => gauge(pix, s, fonts, (x0 + tw + 6.0, y0, tw, th), 0.0, "–", tones::status().gauge_2, "GPU", "No graphics data", &[]),
    }
    // memory
    let pct = if st.mem_total_mb > 0 { st.mem_used_mb as f32 / st.mem_total_mb as f32 } else { 0.0 };
    gauge(
        pix,
        s,
        fonts,
        (x0 + 2.0 * (tw + 6.0), y0, tw, th),
        pct,
        &format!("{}%", (pct * 100.0).round() as u32),
        tones::status().gauge_3,
        "RAM",
        &format!("{} / {}", fmt_mb(st.mem_used_mb), fmt_mb(st.mem_total_mb)),
        &chips[2],
    );
    // under them: disk, network, uptime
    let by = y0 + th + 6.0;
    small_tile(pix, s, fonts, (x0, by, tw, 44.0), &st.disk_name, &format!("{} / {}", human_size(st.disk_used), human_size(st.disk_total)));
    {
        // what comes in and what goes out, side by side (the type shrinks a little if the pair is wide)
        let (nx, ny) = (x0 + tw + 6.0, by);
        paint::fill_rounded(pix, nx * s, ny * s, tw * s, 44.0 * s, 12.0 * s, tile());
        paint::draw_text(pix, &fonts.bold, 9.0 * s, (nx + 10.0) * s, (ny + 12.0) * s, dim(), "NETWORK");
        let avail = tw - 20.0;
        let (mut down, mut up) = (fmt_rate(st.down_bps), fmt_rate(st.up_bps));
        let mut size = 10.5;
        let width = |size: f32, a: &str, b: &str| {
            paint::text_width(&fonts.bold, size * s, a) / s
                + paint::text_width(&fonts.bold, size * s, b) / s
                + 2.0 * ((size - 3.0).max(5.0) + 2.0)
                + 8.0
        };
        if width(size, &down, &up) > avail {
            // a wide pair goes without the space ("1.2MB/s")
            (down, up) = (down.replace(' ', ""), up.replace(' ', ""));
        }
        while width(size, &down, &up) > avail && size > 8.0 {
            size -= 0.5;
        }
        if width(size, &down, &up) > avail {
            // still too wide: leave off the "B/s"
            (down, up) = (fmt_rate_tiny(st.down_bps), fmt_rate_tiny(st.up_bps));
        }
        let ry = ny + 29.0;
        let mut x = nx + 10.0;
        for (icon, text) in [("go-down-symbolic", &down), ("go-up-symbolic", &up)] {
            // the arrow is smaller than the number beside it
            let isz = (size - 3.0).max(5.0);
            if let Some(ic) = icons.get_tinted(icon, (isz * s) as u32, dim()) {
                paint::draw_pixmap(pix, ic, (x * s) as i32, ((ry - isz / 2.0) * s) as i32);
            }
            x += isz + 2.0;
            paint::draw_text(pix, &fonts.bold, size * s, x * s, ry * s, WHITE, text);
            x += paint::text_width(&fonts.bold, size * s, text) / s + 8.0;
        }
    }
    small_tile(pix, s, fonts, (x0 + 2.0 * (tw + 6.0), by, tw, 44.0), "Uptime", &fmt_uptime(st.uptime_s));

    // right column: the apps using the most
    let rx = x0 + left_w + 6.0;
    paint::fill_rounded(pix, rx * s, y0 * s, rw * s, 112.0 * s, 14.0 * s, tile());
    paint::draw_text(pix, &fonts.regular, 9.5 * s, (rx + 12.0) * s, (y0 + 13.0) * s, dim(), "Top apps");
    // CPU | RAM: the one in use is lit, a click on either switches
    let seg = (rx + rw - 12.0 - 70.0, y0 + 4.0, 70.0, 18.0);
    paint::fill_rounded(pix, seg.0 * s, seg.1 * s, seg.2 * s, seg.3 * s, 9.0 * s, tones::night().tile_lit);
    let on_x = if d.top_ram { seg.0 + 35.0 } else { seg.0 };
    paint::fill_rounded(pix, on_x * s, seg.1 * s, 35.0 * s, seg.3 * s, 9.0 * s, paint::night_accent(255));
    for (i, label) in ["CPU", "RAM"].iter().enumerate() {
        let lw = paint::text_width(&fonts.bold, 9.0 * s, label);
        let lit = (i == 1) == d.top_ram;
        paint::draw_text(
            pix,
            &fonts.bold,
            9.0 * s,
            (seg.0 + 35.0 * i as f32 + 17.5) * s - lw / 2.0,
            (seg.1 + 9.0) * s,
            if lit { paint::on_night_accent() } else { dim() },
            label,
        );
    }
    hits.push(FHit { rect: seg, act: FAct::TopToggle });
    let list = if d.top_ram { &st.top_ram } else { &st.top_cpu };
    let maxv = list.iter().map(|a| if d.top_ram { a.rss_mb as f32 } else { a.cpu }).fold(0.0f32, f32::max).max(0.001);
    for (i, a) in list.iter().enumerate() {
        let ry = y0 + 34.0 + 19.0 * i as f32;
        let (name, icon) = app_name(m, &a.comm);
        let mut tx = rx + 12.0;
        if let Some(ic) = icon.and_then(|i| icons.get(i, (14.0 * s) as u32)) {
            paint::draw_pixmap(pix, ic, (tx * s) as i32, ((ry - 8.0) * s) as i32);
            tx += 20.0;
        } else {
            paint::fill_rounded(pix, tx * s, (ry - 8.0) * s, 14.0 * s, 14.0 * s, 4.0 * s, tones::night().groove);
            let l: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let lw = paint::text_width(&fonts.bold, 8.5 * s, &l);
            paint::draw_text(pix, &fonts.bold, 8.5 * s, (tx + 7.0) * s - lw / 2.0, ry * s - 1.0 * s, WHITE, &l);
            tx += 20.0;
        }
        let value = if d.top_ram { fmt_mb(a.rss_mb) } else { format!("{:.0}%", a.cpu) };
        let vw = paint::text_width(&fonts.regular, 9.5 * s, &value);
        paint::draw_text(pix, &fonts.regular, 9.5 * s, (rx + rw - 12.0) * s - vw, ry * s, dim(), &value);
        paint::draw_text(
            pix,
            &fonts.bold,
            10.0 * s,
            tx * s,
            ry * s,
            WHITE,
            &fit(&fonts.bold, 10.0 * s, name, (rx + rw - 12.0 - tx) * s - vw - 8.0 * s),
        );
        let frac = (if d.top_ram { a.rss_mb as f32 } else { a.cpu }) / maxv;
        paint::fill_rounded(pix, tx * s, (ry + 6.0) * s, (rx + rw - 12.0 - tx) * s, 2.0 * s, 1.0 * s, faint());
        paint::fill_rounded(
            pix,
            tx * s,
            (ry + 6.0) * s,
            ((rx + rw - 12.0 - tx) * frac).max(2.0) * s,
            2.0 * s,
            1.0 * s,
            if d.top_ram { tones::status().gauge_3 } else { paint::night_accent(255) },
        );
    }

    // the speed test, down to the end of the tiles; its button has as much room under it as beside it
    let (sy, sh) = (y0 + 118.0, th + 50.0 - 118.0);
    paint::fill_rounded(pix, rx * s, sy * s, rw * s, sh * s, 14.0 * s, tile());
    let b = (rx + 12.0, sy + sh - 12.0 - 26.0, rw - 24.0, 26.0);
    let speed = d.speed.lock().map(|g| g.clone()).unwrap_or_default();
    let head = speed_head(&speed, now);
    paint::draw_text(pix, &fonts.regular, 9.5 * s, (rx + 12.0) * s, (sy + 13.0) * s, dim(), &head);
    match &speed {
        Speed::Done { down_mbps, up_mbps, .. } => {
            paint::draw_text(pix, &fonts.bold, 17.0 * s, (rx + 12.0) * s, (sy + 30.0) * s, WHITE, &format!("{down_mbps:.0}"));
            let w1 = paint::text_width(&fonts.bold, 17.0 * s, &format!("{down_mbps:.0}")) / s;
            paint::draw_text(pix, &fonts.regular, 9.0 * s, (rx + 14.0 + w1) * s, (sy + 30.0) * s, dim(), "Mbps down");
            paint::draw_text(pix, &fonts.bold, 17.0 * s, (rx + 90.0) * s, (sy + 30.0) * s, WHITE, &format!("{up_mbps:.0}"));
            let w2 = paint::text_width(&fonts.bold, 17.0 * s, &format!("{up_mbps:.0}")) / s;
            paint::draw_text(pix, &fonts.regular, 9.0 * s, (rx + 92.0 + w2) * s, (sy + 30.0) * s, dim(), "Mbps up");
        }
        Speed::Failed(why) => {
            paint::draw_text(
                pix,
                &fonts.regular,
                9.5 * s,
                (rx + 12.0) * s,
                (sy + 30.0) * s,
                tones::status().red_text,
                &fit(&fonts.regular, 9.5 * s, why, (rw - 24.0) * s),
            );
        }
        Speed::Running(_) => {
            paint::draw_text(pix, &fonts.regular, 11.0 * s, (rx + 12.0) * s, (sy + 30.0) * s, WHITE, "Measuring…");
        }
        Speed::Idle => {
            paint::draw_text(pix, &fonts.regular, 10.5 * s, (rx + 12.0) * s, (sy + 30.0) * s, dim(), "Not measured yet");
        }
    }
    let running = matches!(speed, Speed::Running(_));
    paint::fill_rounded(
        pix,
        b.0 * s,
        b.1 * s,
        b.2 * s,
        b.3 * s,
        10.0 * s,
        if running {
            paint::accent_over(tones::night().well, 0.35)
        } else if over(pointer, b) {
            paint::lighter(paint::night_accent(255), 26)
        } else {
            paint::night_accent(255)
        },
    );
    let label = if running { "Testing…" } else { "Run speed test" };
    let lw = paint::text_width(&fonts.bold, 11.0 * s, label);
    paint::draw_text(
        pix,
        &fonts.bold,
        11.0 * s,
        (b.0 + b.2 / 2.0) * s - lw / 2.0,
        (b.1 + b.3 / 2.0) * s,
        if running { WHITE } else { paint::on_night_accent() },
        label,
    );
    if !running {
        hits.push(FHit { rect: b, act: FAct::SpeedTest });
    }

    // the way to Task Manager, along the bottom
    if d.task_manager {
        let b = (x0, by + 44.0 + 6.0, cw - 20.0, TASKS_H);
        let (x, y, w, h) = (b.0 * s, b.1 * s, b.2 * s, b.3 * s);
        paint::fill_rounded(
            pix,
            x,
            y,
            w,
            h,
            12.0 * s,
            if over(pointer, b) { paint::hc_or(tones::night().tile_lit, paint::HC_HOVER) } else { tile() },
        );
        // the keyboard's focus, ringed as the bar rings a title
        if on_tasks {
            let line = 1.5 * s;
            paint::stroke_rounded(
                pix,
                x + line / 2.0,
                y + line / 2.0,
                w - line,
                h - line,
                12.0 * s - line / 2.0,
                line,
                paint::night_accent(255),
            );
        }
        let label = "Open Task Manager";
        let (sign, gap) = (18.0, 8.0);
        let lw = paint::text_width(&fonts.bold, 11.0 * s, label) / s;
        let lx = b.0 + (b.2 - sign - gap - lw) / 2.0;
        crate::taskbar::paint_menu_glyph(pix, s, crate::taskbar::GRAPH, None, (lx, b.1 + (b.3 - sign) / 2.0), WHITE);
        paint::draw_text(pix, &fonts.bold, 11.0 * s, (lx + sign + gap) * s, (b.1 + b.3 / 2.0) * s, WHITE, label);
        hits.push(FHit { rect: b, act: FAct::TaskManager });
    }
}

#[cfg(test)]
mod tests {
    /// Writes an executable script with `install -m 755`, a program of its own, so that no thread of this test process ever holds
    /// it open for writing: another test's program started meanwhile would inherit that handle until its exec, and running the
    /// script then fails with "Text file busy" (ETXTBSY).
    fn write_script(path: &std::path::Path, text: &str) {
        let src = path.with_extension("script-text");
        std::fs::write(&src, text).unwrap();
        let ok = std::process::Command::new("install").args(["-m", "755"]).arg(&src).arg(path).status().is_ok_and(|s| s.success());
        let _ = std::fs::remove_file(&src);
        assert!(ok, "install could not write {}", path.display());
    }

    // differential: the shell lines transfer() replaced and transfer() itself, against one stand-in curl that writes down its
    // arguments and how many bytes it was given, and answers with that count
    #[test]
    fn transfers_make_the_calls_the_shell_lines_made() {
        let d = std::env::temp_dir().join(format!("panel-speed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let curl = d.join("curl");
        let log = d.join("log");
        write_script(
            &curl,
            &format!(
                "#!/bin/sh\nn=$(wc -c | tr -d ' ')\nprintf '%s|' \"$@\" >> '{}'\necho \" $n\" >> '{0}'\nprintf '%s' \"$n\"\n",
                log.display()
            ),
        );
        let c = curl.to_string_lossy().into_owned();
        let old = |download: bool| {
            let script = if download {
                "curl -s -m 40 -o /dev/null -w '%{size_download}' 'https://speed.cloudflare.com/__down?bytes=10000000'"
            } else {
                "head -c 5000000 /dev/zero | curl -s -m 40 -o /dev/null -w '%{size_upload}' --data-binary @- 'https://speed.cloudflare.com/__up'"
            };
            let o = Command::new("sh").args(["-c", &script.replace("curl", &c)]).stdin(Stdio::null()).output().unwrap();
            String::from_utf8_lossy(&o.stdout).trim().parse::<f64>().unwrap_or(0.0) as u64
        };
        for download in [true, false] {
            let _ = std::fs::remove_file(&log);
            let was = old(download);
            let was_log = std::fs::read_to_string(&log).unwrap();
            let _ = std::fs::remove_file(&log);
            let now = transfer(&c, download).unwrap().join().unwrap().unwrap();
            assert_eq!((now, std::fs::read_to_string(&log).unwrap()), (was, was_log), "download {download}");
            assert_eq!(now, if download { 0 } else { 5_000_000 });
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;

    /// The speed test's button has as much room under it as beside it, with one row of chips and with two (YGG-856). The row it ends
    /// with is over Task Manager's button.
    #[test]
    fn the_speed_tests_button_is_clear_of_its_card() {
        let Some(fonts) = Fonts::load() else { return };
        let mut m = crate::quick::tests_model();
        (m.fylgja.stats.ready, m.fylgja.task_manager) = (true, true);
        let gpu = |vram| Gpu { name: "Graphics".into(), percent: 5, clock_mhz: 1500, vram_used_mb: vram, vram_total_mb: vram };
        for (vram, rows) in [(8192, 1), (1024 * 1000, 2)] {
            m.fylgja.stats.gpu = Some(gpu(vram));
            assert_eq!(chip_row_count(&m.fylgja.stats), rows);
            let (card, mut hits) = ((0.0, 0.0, 486.0, card_h(&m)), vec![]);
            let mut pix = Pixmap::new(486, 300).unwrap();
            paint(&mut pix, 1.0, &m, card, false, (-9.0, -9.0), Instant::now(), &fonts, &mut Icons::new(), &mut hits);
            let at = |act: fn(&FAct) -> bool| hits.iter().find(|h| act(&h.act)).unwrap().rect;
            let (speed, tasks) = (at(|a| matches!(a, FAct::SpeedTest)), at(|a| matches!(a, FAct::TaskManager)));
            let (beside, under) = (card.2 - 10.0 - (speed.0 + speed.2), tasks.1 - 6.0 - (speed.1 + speed.3));
            assert!((beside - under).abs() < 0.01 && under >= 10.0, "{rows}: {beside} beside it, {under} under it");
        }
    }

    /// A card's memory in use has its unit apart, and stands beside the clock on a card with two digits of both too.
    #[test]
    fn a_graphics_cards_chips_stay_in_one_row() {
        let gpu = |used, total| Gpu { clock_mhz: 1635, vram_used_mb: used, vram_total_mb: total, ..Gpu::default() };
        let chips = |used, total| chip_texts(&StatsSnap { gpu: Some(gpu(used, total)), ..StatsSnap::default() })[1].clone();
        assert_eq!(chips(3277, 11264), ["1.6 GHz", "3.2/11 GB"]);
        assert_eq!(chip_rows(&chips(12_500, 24_576)).len(), 1);
    }

    #[test]
    fn names_and_numbers() {
        assert_eq!(clean_cpu_name("Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz"), "Intel Core i9-9900K");
        assert_eq!(clean_cpu_name("AMD Ryzen 7 7840HS w/ Radeon 780M Graphics"), "AMD Ryzen 7 7840HS w/ Radeon 780M Graphics");
        assert_eq!(cpu_name_from("processor\t: 0\nmodel name\t: AMD Ryzen 9 5900X 12-Core Processor\n"), "AMD Ryzen 9 5900X 12-Core");
        assert_eq!(fmt_rate(1_234_567), "1.2 MB/s");
        assert_eq!(fmt_rate(300_400), "300 KB/s");
        assert_eq!(fmt_rate(12), "12 B/s");
        assert_eq!(fmt_uptime(5 * 3600 + 12 * 60 + 9), "5 h 12 m");
        assert_eq!(fmt_uptime(3 * 86_400 + 4 * 3600), "3 d 4 h");
        assert_eq!(fmt_uptime(125), "2 m");
        assert_eq!(fmt_mb(19_866), "19.4 GB");
        assert_eq!(fmt_mb(512), "512 MB");
        assert_eq!(fmt_ago(30), "just now");
        assert_eq!(fmt_ago(300), "5 min ago");
        assert_eq!(fmt_ago(3600), "1 hour ago");
        assert!((mbps(10_000_000, 1.0) - 80.0).abs() < 0.01);
        assert_eq!(mbps(5, 0.0), 0.0);
    }

    #[test]
    fn readings() {
        let g = parse_nvidia("NVIDIA GeForce RTX 2080 Ti, 12, 1950, 1024, 11264\n").unwrap();
        assert_eq!(
            (g.name.as_str(), g.percent, g.clock_mhz, g.vram_used_mb, g.vram_total_mb),
            ("GeForce RTX 2080 Ti", 12, 1950, 1024, 11264)
        );
        assert!(parse_nvidia("").is_none());
        assert!(parse_nvidia("No devices were found").is_none());
        let net = "Inter-|   Receive\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets\n    lo: 1000 1 0 0 0 0 0 0 1000 1 0 0 0 0 0 0\n enp0s1: 5000 10 0 0 0 0 0 0 700 5 0 0 0 0 0 0\n veth1: 9999 1 0 0 0 0 0 0 9999 1 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(net), (5000, 700));
        let line = "1234 (Web Content) S 1 1234 1234 0 -1 4194560 100 0 0 0 150 50 0 0 20 0 5 0 100 1000000 2500 18446744073709551615";
        assert_eq!(parse_proc_stat(line), Some(("Web Content".to_string(), 200, 2500)));
        assert!(parse_proc_stat("garbage").is_none());
    }
}
