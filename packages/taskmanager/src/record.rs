//! The record behind App history's "What was busy" (YGG-794): once a minute, how busy the computer was and which programs used the
//! most. Off until it is turned on; then `yggdrasil-taskmanager --record` runs as a user service. It holds programs' names and
//! numbers, never a window's title, a command line or an address, and nothing leaves the computer.
//!
//! One file a day (~/.local/state/yggdrasil/taskmanager/2026-12-31.jsonl, the day in UTC), one line a minute; a file older than the
//! chosen number of days is deleted.

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use yggdrasil_conf::{conffile, dirs};

use crate::procs::{self, Group, Proc};
use crate::{desk, gpu, sys};

pub const UNIT: &str = "yggdrasil-taskmanager-record.service";
/// How often it looks (seconds).
pub const EVERY: i64 = 60;
/// How many days can be kept, and how many are when nothing was chosen.
pub const DAYS: [u32; 4] = [1, 7, 30, 90];
const USUAL_DAYS: u32 = 7;
const DAY: i64 = 86_400;
/// How far back can be looked: its words, and hours.
pub const SPANS: [(&str, u32); 6] = [
    ("Last hour", 1),
    ("Last 6 hours", 6),
    ("Last 24 hours", 24),
    ("Last 7 days", 7 * 24),
    ("Last 30 days", 30 * 24),
    ("Last 90 days", 90 * 24),
];

/// What a program used: a share of the whole processor (%), memory (bytes), disk (bytes a second); and on a graphics card, where one
/// tells it, a share of that (%) and its memory (bytes).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Busy {
    pub name: String,
    pub cpu: f32,
    pub mem: u64,
    pub disk: f64,
    pub gpu: Option<f32>,
    pub gpu_mem: Option<u64>,
}

/// A minute: the whole computer, and its busiest programs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moment {
    /// Its end (seconds since 1970).
    pub at: i64,
    pub cpu: f32,
    pub mem: u64,
    pub mem_all: u64,
    pub disk: f64,
    /// Received and sent.
    pub net: (f64, f64),
    /// The busiest graphics card (%), and the memory of all, used and there.
    pub gpu: Option<f32>,
    pub gpu_mem: Option<(u64, u64)>,
    pub busy: Vec<Busy>,
}

impl Moment {
    pub fn line(&self) -> String {
        let tenth = |x: f32| (x as f64 * 10.0).round() / 10.0;
        let one = |b: &Busy| {
            let mut all = vec![json!(b.name), json!(tenth(b.cpu)), json!(b.mem), json!(b.disk as u64)];
            if b.gpu.is_some() || b.gpu_mem.is_some() {
                all.extend([json!(b.gpu.map(tenth)), json!(b.gpu_mem)]);
            }
            all
        };
        let busy: Vec<_> = self.busy.iter().map(one).collect();
        let net = [self.net.0 as u64, self.net.1 as u64];
        let mut m = json!({"at": self.at, "cpu": tenth(self.cpu), "mem": [self.mem, self.mem_all], "disk": self.disk as u64, "net": net, "busy": busy});
        if let Some(gpu) = self.gpu {
            m["gpu"] = json!(tenth(gpu));
        }
        if let Some(mem) = self.gpu_mem {
            m["gpu_mem"] = json!(mem);
        }
        m.to_string()
    }

    /// None for a line that was cut off (the computer lost its power).
    pub fn parse(line: &str) -> Option<Moment> {
        let v: Value = serde_json::from_str(line).ok()?;
        let pair = |k: &str| Some((v[k][0].as_f64()?, v[k][1].as_f64()?));
        let one = |b: &Value| {
            Some(Busy {
                name: b[0].as_str()?.into(),
                cpu: b[1].as_f64()? as f32,
                mem: b[2].as_u64()?,
                disk: b[3].as_f64()?,
                gpu: b[4].as_f64().map(|x| x as f32),
                gpu_mem: b[5].as_u64(),
            })
        };
        let mem = pair("mem")?;
        Some(Moment {
            at: v["at"].as_i64()?,
            cpu: v["cpu"].as_f64()? as f32,
            mem: mem.0 as u64,
            mem_all: mem.1 as u64,
            disk: v["disk"].as_f64()?,
            net: pair("net")?,
            gpu: v["gpu"].as_f64().map(|x| x as f32),
            gpu_mem: pair("gpu_mem").map(|(used, all)| (used as u64, all as u64)),
            busy: v["busy"].as_array()?.iter().filter_map(one).collect(),
        })
    }
}

/// Several minutes on the way to being one: the averages.
#[derive(Default)]
struct Sum {
    n: f64,
    at: i64,
    cpu: f64,
    mem: f64,
    mem_all: u64,
    disk: f64,
    net: (f64, f64),
    gpu: Mean,
    gpu_mem: Mean,
    gpu_mem_all: u64,
    busy: HashMap<String, SumOf>,
}

/// A program's sums, and in how many minutes it was.
#[derive(Default)]
struct SumOf {
    times: f64,
    cpu: f64,
    mem: f64,
    disk: f64,
    gpu: Option<f64>,
    gpu_mem: Mean,
}

/// The mean of what was known.
#[derive(Default)]
struct Mean(f64, f64);

impl Mean {
    fn add(&mut self, x: Option<f64>) {
        if let Some(x) = x {
            *self = Mean(self.0 + x, self.1 + 1.0);
        }
    }

    fn get(&self) -> Option<f64> {
        (self.1 > 0.0).then_some(self.0 / self.1)
    }
}

impl Sum {
    fn add(&mut self, m: Moment) {
        self.n += 1.0;
        if m.at >= self.at {
            (self.at, self.mem_all) = (m.at, m.mem_all);
        }
        (self.cpu, self.mem, self.disk) = (self.cpu + m.cpu as f64, self.mem + m.mem as f64, self.disk + m.disk);
        self.net = (self.net.0 + m.net.0, self.net.1 + m.net.1);
        self.gpu.add(m.gpu.map(f64::from));
        self.gpu_mem.add(m.gpu_mem.map(|g| g.0 as f64));
        // (a card that sleeps is not in it)
        self.gpu_mem_all = self.gpu_mem_all.max(m.gpu_mem.map_or(0, |g| g.1));
        for b in m.busy {
            let e = self.busy.entry(b.name).or_default();
            (e.times, e.cpu, e.mem, e.disk) = (e.times + 1.0, e.cpu + b.cpu as f64, e.mem + b.mem as f64, e.disk + b.disk);
            e.gpu = b.gpu.map(f64::from).into_iter().chain(e.gpu).reduce(|a, b| a + b);
            e.gpu_mem.add(b.gpu_mem.map(|m| m as f64));
        }
    }

    /// (A program's memory is that of the minutes it ran.)
    fn mean(self) -> Option<Moment> {
        let n = (self.n > 0.0).then_some(self.n)?;
        let known = self.gpu.1;
        let one = |(name, b): (String, SumOf)| Busy {
            name,
            cpu: (b.cpu / n) as f32,
            mem: (b.mem / b.times) as u64,
            disk: b.disk / n,
            // (of the minutes in which the card said something)
            gpu: b.gpu.map(|g| (g / if known > 0.0 { known } else { n }) as f32),
            gpu_mem: b.gpu_mem.get().map(|m| m as u64),
        };
        let mut busy: Vec<Busy> = self.busy.into_iter().map(one).collect();
        busy.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then_with(|| a.name.cmp(&b.name)));
        Some(Moment {
            at: self.at,
            cpu: (self.cpu / n) as f32,
            mem: (self.mem / n) as u64,
            mem_all: self.mem_all,
            disk: self.disk / n,
            net: (self.net.0 / n, self.net.1 / n),
            gpu: self.gpu.get().map(|g| g as f32),
            gpu_mem: self.gpu_mem.get().map(|m| (m as u64, self.gpu_mem_all)),
            busy,
        })
    }
}

/// Which part of the record is shown: so many hours, up to a time or up to now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub hours: u32,
    pub end: Option<i64>,
}

impl Default for View {
    fn default() -> View {
        View { hours: 1, end: None }
    }
}

impl View {
    /// How many seconds one bar is.
    pub fn secs(&self) -> i64 {
        match self.hours {
            0..=1 => 60,
            2..=6 => 120,
            7..=12 => 300,
            13..=24 => 600,
            25..=168 => 3600,
            169..=720 => 4 * 3600,
            _ => 12 * 3600,
        }
    }

    /// When the first bar begins. (Whole ones: a bar is the same minutes at every look.)
    fn from(&self, now: i64) -> i64 {
        let whole = |t: i64| t.div_euclid(self.secs()) * self.secs();
        let now = whole(now) + self.secs();
        self.end.map_or(now, |t| whole(t).min(now)) - self.hours as i64 * 3600
    }

    /// The one bar at `begins`, in smaller ones: at least the hour around it.
    pub fn closer(&self, begins: i64) -> View {
        let secs = self.secs();
        let end = if secs < 3600 { begins + secs / 2 + 1800 } else { begins + secs };
        View { hours: (secs / 3600).max(1) as u32, end: Some(end) }
    }
}

/// The bars: when the first one begins, how long each is, and what it holds (None: the computer was off, or nothing was recorded).
#[derive(Clone, Debug, Default)]
pub struct Bars {
    pub from: i64,
    pub secs: i64,
    pub all: Vec<Option<Moment>>,
}

impl Bars {
    pub fn of(view: View, now: i64, moments: impl Iterator<Item = Moment>) -> Bars {
        let (from, secs) = (view.from(now), view.secs());
        let mut all: Vec<Sum> = std::iter::repeat_with(Sum::default).take((view.hours as i64 * 3600 / secs) as usize).collect();
        for m in moments {
            // (it was written at the end of its minute)
            let i = (m.at - EVERY / 2 - from).div_euclid(secs);
            if let Some(bar) = usize::try_from(i).ok().and_then(|i| all.get_mut(i)) {
                bar.add(m);
            }
        }
        Bars { from, secs, all: all.into_iter().map(Sum::mean).collect() }
    }

    /// Whether programs' shares of a graphics card, and its memory, are known anywhere in it.
    pub fn gpu(&self) -> (bool, bool) {
        let any = |of: &dyn Fn(&Busy) -> bool| self.all.iter().flatten().any(|m| m.busy.iter().any(of));
        (any(&|b| b.gpu.is_some()), any(&|b| b.gpu_mem.is_some()))
    }

    pub fn begins(&self, i: usize) -> i64 {
        self.from + i as i64 * self.secs
    }

    /// The bar with this time, or the last one that holds something.
    pub fn at(&self, time: Option<i64>) -> Option<usize> {
        let of = |t: i64| usize::try_from((t - self.from).div_euclid(self.secs)).ok().filter(|i| *i < self.all.len());
        time.and_then(of).or_else(|| self.all.iter().rposition(Option::is_some))
    }

    /// The next one with something in it, to the left or the right.
    pub fn beside(&self, i: usize, right: bool) -> Option<usize> {
        if right {
            (i + 1..self.all.len()).find(|k| self.all[*k].is_some())
        } else {
            (0..i).rev().find(|k| self.all[*k].is_some())
        }
    }
}

/// The programs worth a place in the record: the first in each of processor, memory, disk and graphics card that use anything worth naming.
fn busiest(groups: &[Group]) -> Vec<Busy> {
    let mut all: Vec<Busy> = vec![];
    for g in groups.iter().filter(|g| !g.name.is_empty()) {
        // (two of the same name, such as two terminals' shells, are one line)
        match all.iter_mut().find(|b| b.name == g.name) {
            Some(b) => {
                (b.cpu, b.mem, b.disk) = (b.cpu + g.cpu, b.mem + g.mem, b.disk + g.disk);
                b.gpu = b.gpu.into_iter().chain(g.gpu).reduce(|a, b| (a + b).min(100.0));
                b.gpu_mem = b.gpu_mem.into_iter().chain(g.gpu_mem).reduce(|a, b| a + b);
            }
            None => {
                all.push(Busy { name: g.name.clone(), cpu: g.cpu, mem: g.mem, disk: g.disk, gpu: g.gpu, gpu_mem: g.gpu_mem });
            }
        }
    }
    let mut keep = vec![false; all.len()];
    let mut first = |most: usize, of: &dyn Fn(&Busy) -> f64, least: f64| {
        let mut order: Vec<usize> = (0..all.len()).filter(|i| of(&all[*i]) >= least).collect();
        order.sort_by(|a, b| of(&all[*b]).total_cmp(&of(&all[*a])));
        order.into_iter().take(most).for_each(|i| keep[i] = true);
    };
    first(8, &|b| b.cpu as f64, 0.1);
    first(5, &|b| b.mem as f64, 100e6);
    first(5, &|b| b.disk, 50e3);
    first(5, &|b| b.gpu.unwrap_or(0.0) as f64, 1.0);
    first(5, &|b| b.gpu_mem.unwrap_or(0) as f64, 100e6);
    let mut kept = keep.into_iter();
    all.retain(|_| kept.next().unwrap());
    all.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
    all
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn folder() -> PathBuf {
    dirs::state().join("taskmanager")
}

fn config() -> PathBuf {
    dirs::config().join("taskmanager.conf")
}

/// A time in words, by strftime(3); in UTC for the files' names.
pub fn clock(at: i64, form: &str, utc: bool) -> String {
    let form = std::ffi::CString::new(form).unwrap_or_default();
    let mut buf = [0u8; 64];
    let n = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if utc {
            libc::gmtime_r(&at, &mut tm);
        } else {
            libc::localtime_r(&at, &mut tm);
        }
        libc::strftime(buf.as_mut_ptr().cast(), buf.len(), form.as_ptr(), &tm)
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn file_of(dir: &Path, at: i64) -> PathBuf {
    dir.join(clock(at, "%Y-%m-%d.jsonl", true))
}

/// The record's own files, by their names' form: nothing else in the folder is read or deleted.
fn files(dir: &Path) -> Vec<(String, PathBuf)> {
    let own = |n: &str| n.len() == 16 && n.ends_with(".jsonl") && n[..10].bytes().all(|b| b.is_ascii_digit() || b == b'-');
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter_map(|e| Some((e.file_name().into_string().ok()?, e.path()))).filter(|(n, _)| n.is_ascii() && own(n)).collect()
}

fn add(dir: &Path, m: &Moment) -> std::io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let path = file_of(dir, m.at);
    let mut f = std::fs::OpenOptions::new().append(true).read(true).create(true).mode(0o600).open(path)?;
    // (after a line that was cut off this one starts anew)
    let whole = {
        use std::os::unix::fs::FileExt;
        let len = f.metadata()?.len();
        let mut last = *b"\n";
        len == 0 || f.read_exact_at(&mut last, len - 1).is_ok() && last[0] == b'\n'
    };
    f.write_all(format!("{}{}\n", if whole { "" } else { "\n" }, m.line()).as_bytes())
}

/// The first day that is kept, as its file is called.
fn first(now: i64, days: u32) -> String {
    clock(now - days as i64 * DAY, "%Y-%m-%d.jsonl", true)
}

/// Whether there is something from before the last `days`.
pub fn older(dir: &Path, now: i64, days: u32) -> bool {
    files(dir).iter().any(|(n, _)| *n < first(now, days))
}

fn remove(dir: &Path, which: impl Fn(&str) -> bool) {
    for (_, p) in files(dir).into_iter().filter(|(n, _)| which(n)) {
        let _ = std::fs::remove_file(p);
    }
}

/// Deletes the days before the last `days`.
pub fn forget(dir: &Path, now: i64, days: u32) {
    let first = first(now, days);
    remove(dir, |n| n < first.as_str());
}

/// Whether the kernel's clock was set by one that is right (over the network).
fn clock_is_right() -> bool {
    let mut t: libc::timex = unsafe { std::mem::zeroed() };
    unsafe { libc::adjtimex(&mut t) != -1 && t.status & libc::STA_UNSYNC == 0 }
}

/// All of it.
pub fn delete(dir: &Path) -> std::io::Result<()> {
    files(dir).into_iter().try_for_each(|(_, p)| std::fs::remove_file(p))
}

/// The minutes of the days from `from` to `to`, a day at a time.
fn read(dir: &Path, from: i64, to: i64) -> impl Iterator<Item = Moment> + use<'_> {
    (from.div_euclid(DAY)..=to.div_euclid(DAY)).flat_map(move |day| {
        // (a line that was cut may end in half a letter)
        let bytes = std::fs::read(file_of(dir, day * DAY)).unwrap_or_default();
        String::from_utf8_lossy(&bytes).lines().filter_map(Moment::parse).collect::<Vec<_>>()
    })
}

pub fn days() -> u32 {
    days_in(&conffile::text(&config()))
}

fn days_in(text: &str) -> u32 {
    let value = text.lines().filter_map(|l| l.split_once('=')).rfind(|(k, _)| k.trim() == "record_days");
    value.and_then(|(_, v)| v.trim().parse().ok()).filter(|d| (1..=366).contains(d)).unwrap_or(USUAL_DAYS)
}

pub fn keep_days(days: u32) -> std::io::Result<()> {
    let head = "# The Task Manager's settings\n";
    conffile::change(&config(), |old| conffile::set(old, head, &[("record_days", days.to_string())], |k| k))
}

fn recording() -> bool {
    let out = std::process::Command::new("systemctl")
        .args(["--user", "is-enabled", UNIT])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    out.is_ok_and(|o| o.stdout.trim_ascii() == b"enabled")
}

/// What the page shows of it.
#[derive(Clone, Debug)]
pub struct Kept {
    pub on: bool,
    pub days: u32,
    /// How much room it takes.
    pub bytes: u64,
    pub view: View,
    pub bars: Arc<Bars>,
    pub now: i64,
    pub clock_24h: bool,
}

/// `before`, the last answer, spares reading it again while nothing was added.
pub fn kept(view: View, before: Option<Kept>) -> Kept {
    let (dir, now) = (folder(), now());
    let bytes = files(&dir).iter().filter_map(|(_, p)| p.metadata().ok()).map(|m| m.len()).sum();
    let from = view.from(now);
    let same = before.filter(|b| (b.view, b.bytes, b.bars.from) == (view, bytes, from));
    let bars = same.map_or_else(|| Arc::new(Bars::of(view, now, read(&dir, from, from + view.hours as i64 * 3600 + EVERY))), |b| b.bars);
    Kept { on: recording(), days: days(), bytes, view, bars, now, clock_24h: yggdrasil_conf::PanelConf::load().clock_24h }
}

/// A program counts with all it used in the minute: with its children that came and went meanwhile, and what started since the last look,
/// for which there is no earlier number to compare with, with everything so far.
fn whole_minute(procs: &mut [Proc], uptime: f64, secs: f64) {
    let processors = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as f64;
    for p in procs.iter_mut().filter(|p| !p.kernel) {
        if p.started > uptime - secs {
            p.cpu = (p.cpu_time / secs / processors * 100.0) as f32;
            p.disk = (p.read + p.written) as f64 / secs;
        } else {
            p.cpu += p.kids_cpu;
        }
        p.cpu = p.cpu.min(100.0);
    }
}

/// How long to sleep until the next full minute (seconds; at least half a minute, should the clock be put a little right meanwhile).
fn until_next(now: f64) -> f64 {
    let every = EVERY as f64;
    let left = every - now.rem_euclid(every);
    if left < every / 2.0 {
        left + every
    } else {
        left
    }
}

/// After an update the new program goes on; after its package was removed it ends.
fn go_on_as_the_new_one() {
    use std::os::unix::process::CommandExt;
    let exe = std::fs::read_link("/proc/self/exe").unwrap_or_default();
    let Some(path) = exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")) else { return };
    if !Path::new(path).exists() {
        std::process::exit(0);
    }
    let e = std::process::Command::new(path).arg("--record").exec();
    eprintln!("yggdrasil-taskmanager: the updated program cannot be started: {e}");
}

/// `--record`: runs until it is stopped.
pub fn run() -> ! {
    let (mut ps, mut ss) = (procs::Sampler::new(), sys::SysSampler::default());
    let me = unsafe { libc::getuid() };
    let mut apps = desk::Apps::load();
    let mut gs = gpu::GpuSampler::default();
    let want = gpu::Want { procs: true, minute: true, ..Default::default() };
    let (mut looks, mut last) = (0u32, Instant::now());
    let (mut told, dir) = (false, folder());
    gs.sample(&ps.sample(), me, want);
    ss.sample();
    loop {
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        std::thread::sleep(Duration::from_secs_f64(until_next(time)));
        let at = now();
        let (mut procs, snap) = (ps.sample(), ss.sample());
        whole_minute(&mut procs, snap.uptime, last.elapsed().as_secs_f64());
        last = Instant::now();
        let mut cards = gs.sample(&procs, me, want);
        for p in procs.iter_mut() {
            p.gpu = cards.procs.remove(&p.pid);
        }
        // (without the title, which says what is open in a program, nor a class that no menu entry knows: a browser gives a web app's
        // window one made from its address. Without a name here the process's is taken.)
        let groups = procs::group(&procs, &desk::windows(), me, &|class, _, exe| apps.known(class, exe).unwrap_or_default());
        let m = Moment {
            at,
            cpu: snap.cpu,
            mem: snap.mem.used(),
            mem_all: snap.mem.total,
            disk: snap.disks.iter().map(|d| d.read_rate + d.write_rate).sum(),
            net: sys::net_rate(&snap.adapters),
            // (one that sleeps does nothing)
            gpu: cards.devices.iter().filter_map(|g| g.util).chain(cards.asleep.then_some(0.0)).reduce(f32::max).filter(|_| !cards.unknown),
            gpu_mem: cards.devices.iter().filter_map(|g| g.dedicated.zip(g.dedicated_total)).reduce(|a, b| (a.0 + b.0, a.1 + b.1)),
            busy: busiest(&groups),
        };
        match add(&dir, &m) {
            Ok(()) => told = false,
            // (once, not every minute while the disk is full)
            Err(e) if !told => {
                eprintln!("yggdrasil-taskmanager: the record cannot be written: {e}");
                told = true;
            }
            Err(_) => {}
        }
        if looks % 60 == 0 {
            // (right after a start the clock may still be wrong: nothing is deleted by one that is a year ahead)
            let right = clock_is_right();
            if looks > 0 || right {
                forget(&dir, at, days());
            }
            if right {
                let tomorrow = clock(at + DAY, "%Y-%m-%d.jsonl", true);
                remove(&dir, |n| n > tomorrow.as_str());
            }
            apps = desk::Apps::load();
        }
        looks += 1;
        go_on_as_the_new_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::Kind;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Folder {
            let d = std::env::temp_dir().join(format!("ygg794-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            Folder(d)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn busy(name: &str, cpu: f32, mem: u64, disk: f64) -> Busy {
        Busy { name: name.into(), cpu, mem, disk, ..Default::default() }
    }

    fn minute(at: i64, cpu: f32, busy: Vec<Busy>) -> Moment {
        Moment { at, cpu, mem: 8 << 30, mem_all: 32 << 30, disk: 1000.0, net: (500.0, 20.0), gpu: None, gpu_mem: None, busy }
    }

    const NOON: i64 = 1_798_718_400; // 2026-12-31 12:00 UTC

    #[test]
    fn what_was_written_is_read_again() {
        use std::os::unix::fs::PermissionsExt;
        let d = Folder::new("written");
        let a = minute(NOON - 86_400, 12.5, vec![busy("Paint \"2\"\n", 10.3, 5, 7.0)]);
        // with a graphics card, and a program on one that does not tell its share
        let on = |gpu, gpu_mem| Busy { gpu, gpu_mem, ..busy("Game", 1.0, 2, 0.0) };
        let b = Moment { gpu: Some(40.5), gpu_mem: Some((6, 8)), ..minute(NOON, 50.0, vec![on(Some(38.0), Some(5)), on(None, Some(1))]) };
        add(&d.0, &a).unwrap();
        // the power went while a line was written
        let mut f = std::fs::OpenOptions::new().append(true).open(file_of(&d.0, a.at)).unwrap();
        f.write_all(b"{\"at\":17987,\"busy\":[[\"Caf\xc3").unwrap();
        let c = minute(NOON - 86_340, 1.0, vec![]);
        add(&d.0, &c).unwrap();
        add(&d.0, &b).unwrap();
        let of = |from, to| read(&d.0, from, to).collect::<Vec<_>>();
        assert_eq!(of(NOON - 2 * 86_400, NOON), [a, c, b.clone()]);
        assert_eq!(of(NOON - 60, NOON), [b], "whole days are read");
        assert_eq!(of(NOON + 86_400, NOON + 86_460), []);
        let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&d.0), mode(&file_of(&d.0, NOON))), (0o700, 0o600), "nobody else reads it");
    }

    #[test]
    fn only_the_chosen_days_stay_and_only_its_own_files_go() {
        let d = Folder::new("days");
        for n in 0..10 {
            add(&d.0, &minute(NOON - n * 86_400, 1.0, vec![])).unwrap();
        }
        std::fs::write(d.0.join("2020-01-01.txt"), "mine").unwrap();
        std::fs::write(d.0.join("my-notes-of.jsonl"), "mine").unwrap();
        assert!(older(&d.0, NOON, 7) && !older(&d.0, NOON, 30));
        forget(&d.0, NOON, 7);
        assert!(!older(&d.0, NOON, 7));
        let mut left: Vec<String> = files(&d.0).into_iter().map(|f| f.0).collect();
        left.sort();
        assert_eq!((left.len(), left[0].as_str()), (8, "2026-12-24.jsonl"), "seven whole days and today");
        delete(&d.0).unwrap();
        assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 2);
    }

    #[test]
    fn the_busiest_of_each_kind_are_kept() {
        let g = |name: &str, cpu, mem, disk| Group { name: name.into(), kind: Some(Kind::App), cpu, mem, disk, ..Default::default() };
        let mut all: Vec<Group> = (0..20).map(|i| g(&format!("idle {i}"), 0.0, 1_000_000, 0.0)).collect();
        all.extend((0..12).map(|i| g(&format!("cpu {i}"), 1.0 + i as f32, 0, 0.0)));
        all.extend([
            g("big", 0.0, 9 << 30, 0.0),
            g("copy", 0.0, 0, 5e6),
            g("sh", 20.0, 1, 0.0),
            g("sh", 21.0, 1, 0.0),
            g("", 99.0, 0, 0.0),
        ]);
        let kept = busiest(&all);
        assert_eq!((kept.len(), &kept[0]), (10, &busy("sh", 41.0, 2, 0.0)), "eight by processor, one by memory, one by disk: {kept:?}");
        assert!(kept.iter().all(|b| b.gpu.is_none() && b.gpu_mem.is_none()));
        // (two of a name are one, never more than the whole card)
        let on = |name: &str, gpu, gpu_mem| Group { gpu, gpu_mem, ..g(name, 0.0, 0, 0.0) };
        all.extend([
            on("sh", Some(70.0), Some(1 << 30)),
            on("sh", Some(60.0), None),
            on("model", None, Some(6 << 30)),
            on("bar", Some(0.2), Some(5 << 20)),
        ]);
        let cards = busiest(&all);
        let of = |n: &str| cards.iter().find(|b| b.name == n).map(|b| (b.gpu, b.gpu_mem));
        assert_eq!((of("sh"), of("model"), of("bar")), (Some((Some(100.0), Some(1 << 30))), Some((None, Some(6 << 30))), None));
        assert!(["big", "copy"].iter().all(|n| kept.iter().any(|b| b.name == *n)));
    }

    #[test]
    fn several_minutes_are_averaged() {
        let mut sum = Sum::default();
        // (the clock was set back between the two)
        sum.add(minute(120, 30.0, vec![busy("a", 20.0, 200, 60.0), busy("b", 40.0, 7, 0.0)]));
        sum.add(Moment { mem_all: 1, ..minute(60, 10.0, vec![busy("a", 10.0, 100, 0.0)]) });
        let m = sum.mean().unwrap();
        assert_eq!((m.at, m.cpu, m.disk, m.mem_all), (120, 20.0, 1000.0, 32 << 30));
        assert_eq!(m.busy, [busy("b", 20.0, 7, 0.0), busy("a", 15.0, 150, 30.0)]);
        assert_eq!(Sum::default().mean(), None);
        // the card's numbers: of the minutes that had them, a program's share over the whole time
        let on = |gpu, mem| Busy { gpu, gpu_mem: Some(mem), ..busy("a", 0.0, 0, 0.0) };
        let mut sum = Sum::default();
        sum.add(Moment { gpu: Some(30.0), gpu_mem: Some((4, 16)), ..minute(60, 0.0, vec![on(Some(30.0), 4)]) });
        sum.add(Moment { gpu: Some(10.0), gpu_mem: Some((2, 1)), ..minute(120, 0.0, vec![on(None, 2)]) });
        sum.add(minute(180, 0.0, vec![]));
        let m = sum.mean().unwrap();
        assert_eq!((m.gpu, m.gpu_mem, &m.busy[0]), (Some(20.0), Some((3, 16)), &on(Some(15.0), 3)));
    }

    #[test]
    fn a_bar_holds_its_minutes() {
        let now = NOON + 30;
        let of = |view, at: &[i64]| Bars::of(view, now, at.iter().map(|at| minute(*at, 10.0, vec![])).collect::<Vec<_>>().into_iter());
        let hour = View::default();
        // (written at the end of the minute it is about: at 12:00:00, or a little late, the one from 11:59)
        let b = of(hour, &[NOON - 3600, NOON - 3480, NOON - 60, NOON, NOON + 1]);
        assert_eq!((b.all.len(), b.begins(59)), (60, NOON));
        let full: Vec<usize> = (0..60).filter(|i| b.all[*i].is_some()).collect();
        assert_eq!(full, [0, 57, 58], "the oldest is before the first bar");
        assert_eq!((b.at(None), b.at(Some(NOON - 100)), b.at(Some(now - 9999))), (Some(58), Some(57), Some(58)));
        assert_eq!((b.beside(57, false), b.beside(0, false), b.beside(0, true)), (Some(0), None, Some(57)));
        for (_, hours) in SPANS {
            let view = View { hours, end: None };
            let b = of(view, &[NOON + 60]);
            assert!(b.all.len() as i64 * b.secs == hours as i64 * 3600 && b.all.len() <= 180 && b.all.last().unwrap().is_some());
        }
        let none = of(hour, &[]);
        assert_eq!((none.at(Some(now)), none.at(None)), (Some(59), None), "a chosen moment without anything stays chosen");
    }

    #[test]
    fn a_closer_look_comes_down_to_the_minute() {
        let now = NOON + 30;
        for (_, hours) in SPANS {
            let (mut view, mut looks) = (View { hours, end: None }, 0);
            // the bar that ends five hours ago, or the first
            let begins = |v: &View| {
                let b = Bars { from: v.from(now), secs: v.secs(), all: vec![None; (v.hours as i64 * 3600 / v.secs()) as usize] };
                b.begins(b.at(Some(NOON - 5 * 3600)).unwrap_or(0))
            };
            while view.secs() > 60 {
                let at = begins(&view);
                let closer = view.closer(at);
                assert!(closer.secs() < view.secs(), "{view:?} -> {closer:?}");
                let (from, to) = (closer.from(now), closer.from(now) + closer.hours as i64 * 3600);
                assert!(from <= at && to >= at + view.secs().min(3600), "{view:?} -> {closer:?}: the whole bar is in it");
                (view, looks) = (closer, looks + 1);
            }
            assert!(looks <= 2 && view.from(now) + 3600 <= NOON + 60, "{hours}: {looks}, {view:?}");
        }
        let newest = View { hours: 24, end: None }.closer(NOON);
        assert_eq!(newest.from(now), NOON + 60 - 3600, "not into the future");
    }

    #[test]
    fn a_look_at_every_full_minute() {
        assert_eq!([0.25, 29.0, 31.0, 59.5].map(until_next), [59.75, 31.0, 89.0, 60.5]);
    }

    #[test]
    fn the_days_to_keep() {
        for (text, days) in
            [("", 7), ("record_days = 30\n", 30), ("record_days = 0\n", 7), ("record_days = many\n", 7), ("record_days=1", 1)]
        {
            assert_eq!(days_in(text), days, "{text:?}");
        }
    }

    #[test]
    fn a_new_program_counts_with_all_it_used() {
        let cpus = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) } as f64;
        let mut v = [
            Proc { started: 970.0, cpu_time: 6.0 * cpus, read: 600, written: 60, ..Default::default() },
            Proc { started: 900.0, cpu_time: 600.0, cpu: 3.0, kids_cpu: 4.0, ..Default::default() },
        ];
        whole_minute(&mut v, 1000.0, 60.0);
        assert_eq!((v[0].cpu, v[0].disk, v[1].cpu), (10.0, 11.0, 7.0));
    }
}
