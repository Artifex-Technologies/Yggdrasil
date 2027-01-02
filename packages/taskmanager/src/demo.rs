//! `--demo`: the window with a made-up computer and made-up programs, for pictures. Nothing of this computer is read but its menu
//! entries and icons, and nothing is done to a program (`App::made_up`).

use super::*;

/// A name, its window class or program, how many processes, CPU %, MB of memory, KB/s of disk, Mbps of network, GPU %, MB of its memory.
type Program = (&'static str, &'static str, usize, f32, u64, f64, f64, f32, u64);

const APPS: [Program; 6] = [
    ("Vivaldi", "vivaldi-stable", 14, 6.2, 2310, 410.0, 38.4, 9.0, 612),
    ("Steam", "steam", 7, 1.1, 684, 5200.0, 142.0, 1.0, 188),
    ("Ghostty", "com.mitchellh.ghostty", 2, 0.4, 142, 0.0, 0.0, 0.5, 96),
    ("Spotify", "spotify", 5, 0.9, 398, 36.0, 1.3, 0.3, 74),
    ("Saga", "saga", 1, 0.1, 88, 0.0, 0.0, 0.0, 41),
    ("Minos", "minos", 1, 0.2, 96, 12.0, 0.0, 0.1, 44),
];
const BACKGROUND: [Program; 7] = [
    ("cargo", "cargo", 9, 21.4, 1480, 9400.0, 0.0, 0.0, 0),
    ("pipewire", "pipewire", 1, 0.6, 22, 0.0, 0.0, 0.0, 0),
    ("sunshine", "sunshine", 1, 0.3, 74, 0.0, 0.2, 0.4, 118),
    ("syncthing", "syncthing", 1, 0.4, 121, 88.0, 2.1, 0.0, 0),
    ("yggdrasil-panel", "yggdrasil-panel", 1, 0.1, 64, 0.0, 0.0, 0.0, 0),
    ("wireplumber", "wireplumber", 1, 0.0, 18, 0.0, 0.0, 0.0, 0),
    ("ssh-agent", "ssh-agent", 1, 0.0, 4, 0.0, 0.0, 0.0, 0),
];
const SYSTEM: [Program; 4] = [
    ("systemd", "systemd", 1, 0.0, 14, 0.0, 0.0, 0.0, 0),
    ("NetworkManager", "NetworkManager", 1, 0.0, 21, 0.0, 0.0, 0.0, 0),
    ("udisksd", "udisksd", 1, 0.0, 12, 0.0, 0.0, 0.0, 0),
    ("dbus-broker", "dbus-broker", 2, 0.0, 7, 0.0, 0.0, 0.0, 0),
];

/// A minute that goes up and down about `middle`, by `swing`, and ends there; `n` makes it another one.
fn wave(n: u32, middle: f32, swing: f32) -> VecDeque<f32> {
    let at = |i: usize| {
        let (x, n) = (i as f32, n as f32);
        ((x * 0.31 + n).sin() * 0.5 + (x * 0.83 + n * 2.0).sin() * 0.3 + (x * 1.9 + n * 0.7).sin() * 0.2) * swing
    };
    (0..HISTORY).map(|i| (middle + at(i) - at(HISTORY - 1)).max(0.0)).collect()
}

fn data() -> Data {
    let uid = unsafe { libc::getuid() };
    let mut d = Data { threads: 2184, generation: 9, ..Default::default() };
    d.sys.uptime = 19_422.0;
    let mut pid = 1200;
    for (kind, of) in [(Kind::App, &APPS[..]), (Kind::Background, &BACKGROUND[..]), (Kind::System, &SYSTEM[..])] {
        for (name, class, many, cpu, mem, disk, net, gpu, vram) in of.iter().copied() {
            let root = pid;
            let (own, user) = if kind == Kind::System { (0, "root") } else { (uid, "example") };
            // the first has half of it, the others the rest
            let part = |i: usize| {
                if many == 1 {
                    1.0
                } else if i == 0 {
                    0.5
                } else {
                    0.5 / (many - 1) as f64
                }
            };
            for i in 0..many {
                let x = part(i);
                d.procs.push(Proc {
                    pid,
                    ppid: [1, root, root].get(i).copied().unwrap_or(root + 7),
                    name: class.rsplit('.').next().unwrap().into(),
                    exe: format!("/usr/bin/{}", class.rsplit('.').next().unwrap()),
                    cmd: format!("/usr/bin/{}", class.rsplit('.').next().unwrap()),
                    uid: own,
                    user: user.into(),
                    state: 'S',
                    threads: 6,
                    started: 310.0,
                    efficient: name == "syncthing",
                    cpu: cpu * x as f32,
                    mem: ((mem << 20) as f64 * x) as u64,
                    disk: disk * 1024.0 * x,
                    net: (own == uid).then_some(net * 1e6 / 8.0 * x),
                    gpu: (vram > 0).then(|| gpu::ProcGpu {
                        util: Some(gpu * x as f32),
                        dedicated: Some(((vram << 20) as f64 * x) as u64),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
                pid += 7;
            }
            d.groups.push(Group {
                kind: Some(kind),
                name: name.into(),
                class: class.into(),
                root,
                pids: (0..many as u32).map(|i| root + 7 * i).collect(),
                cpu,
                mem: mem << 20,
                disk: disk * 1024.0,
                // (as if it had gone on like this for the five hours, and read more at its start)
                cpu_time: cpu as f64 / 100.0 * 16.0 * 1200.0,
                read: ((mem << 20) as f64 * 1.7 + disk * 9e5) as u64,
                written: (disk * 21e5) as u64,
                net: (own == uid).then_some(net * 1e6 / 8.0),
                threads: 6 * many as u32,
                uid: own,
                started: 310.0,
                suspended: name == "Saga",
                gpu: (vram > 0).then_some(gpu),
                gpu_mem: (vram > 0).then_some(vram << 20),
                ..Default::default()
            });
        }
    }
    let gb = 1u64 << 30;
    (d.sys.cpu, d.sys.speed) = (32.0, Some(4120));
    d.sys.cores = vec![32.0; 16];
    d.sys.mem = sys::Mem { total: 32 * gb, available: 19 * gb, swap_total: 8 * gb, swap_free: 8 * gb, ..Default::default() };
    let disk = |name: &str, model: &str, kind: &str, size, active, read_rate, write_rate| sys::Disk {
        name: name.into(),
        model: model.into(),
        kind: kind.into(),
        size,
        active,
        read_rate,
        write_rate,
    };
    d.sys.disks = vec![
        disk("nvme0n1", "Sample NVMe 2TB", "SSD (NVMe)", 2_000_398_934_016, 9.0, 5.1e6, 10.4e6),
        disk("sda", "Sample Disk 4TB", "HDD", 4_000_787_030_016, 0.0, 0.0, 0.0),
    ];
    d.sys.adapters = vec![sys::Adapter {
        name: "enp5s0".into(),
        card: true,
        kind: "Ethernet".into(),
        speed: Some(2500),
        recv_rate: 21.4e6,
        send_rate: 1.6e6,
    }];
    let card = |key: &str, name: &str, integrated, util, own: u64, used: u64, temp, power| gpu::Device {
        key: key.into(),
        name: name.into(),
        integrated: Some(integrated),
        util: Some(util),
        dedicated: Some(used),
        dedicated_total: Some(own),
        temp: Some(temp),
        power: Some(power),
        ..Default::default()
    };
    d.gpu.per_process = true;
    d.gpu.devices = vec![
        card("chip", "Intel UHD Graphics 630", true, 7.0, gb / 2, gb / 8, 44.0, 9.0),
        card("card", "NVIDIA GeForce RTX 2080 Ti", false, 42.0, 11 * gb, 3 * gb, 52.0, 86.0),
    ];
    (d.cpu_temp, d.disk_temp) = (Some(54.0), Some(("nvme0n1".into(), 41.0)));
    let fine = |used, written, hours| sensors::Health { used, written, hours: Some(hours), temp: Some(33.0), ..Default::default() };
    d.health.insert("nvme0n1".into(), fine(Some(4), Some(35_400_000_000_000), 1708));
    d.health.insert("sda".into(), fine(None, None, 9120));
    let h = &mut d.hist;
    (h.cpu, h.mem) = (wave(1, 32.0, 24.0), wave(2, 40.6, 1.6));
    h.cores = (0..16).map(|i| wave(i, 32.0, 30.0)).collect();
    h.disks.insert("nvme0n1".into(), (wave(3, 9.0, 9.0), wave(4, 5.1e6, 9e6), wave(5, 10.4e6, 14e6)));
    h.disks.insert("sda".into(), Default::default());
    h.nets.insert("enp5s0".into(), (wave(6, 1.6e6, 1e6), wave(7, 21.4e6, 9e6)));
    for (key, n, middle, swing) in [("card", 8, 42.0, 30.0), ("chip", 9, 7.0, 6.0)] {
        h.gpus.insert(key.into(), GpuHistory { util: wave(n, middle, swing), ..Default::default() });
    }
    d.links = Some(links(&d));
    d.record = Some(record(DAY, record::now()));
    d
}

/// What the made-up programs are connected to (addresses that are kept for examples, RFC 5737 and 3849).
fn links(d: &Data) -> Vec<connections::Link> {
    use connections::{Link, State};
    let uid = unsafe { libc::getuid() };
    // the program and which of its processes ("": the system's), TCP, its state, both ends, and what went over it (KB in and out)
    let of = [
        ("Vivaldi", 1, true, State::Connected, "192.0.2.20:50112", "203.0.113.24:443", (18_420, 912)),
        ("Vivaldi", 1, true, State::Connected, "192.0.2.20:50126", "198.51.100.7:443", (2_204, 148)),
        ("Vivaldi", 1, true, State::Connected, "[2001:db8:20::14]:50140", "[2001:db8:51::7]:443", (640, 96)),
        ("Vivaldi", 1, false, State::Connected, "192.0.2.20:41922", "203.0.113.90:443", (0, 0)),
        ("Steam", 2, true, State::Connected, "192.0.2.20:50208", "198.51.100.144:443", (4_812_000, 21_400)),
        ("Steam", 0, true, State::Connected, "192.0.2.20:50190", "203.0.113.160:27017", (310, 88)),
        ("Spotify", 1, true, State::Connected, "192.0.2.20:50304", "203.0.113.77:4070", (9_730, 204)),
        ("Ghostty", 1, true, State::Connected, "10.0.0.20:50410", "10.0.0.9:22", (84, 31)),
        ("syncthing", 0, true, State::Connected, "10.0.0.20:22000", "10.0.0.31:51544", (128_000, 7_300)),
        ("cargo", 1, true, State::Connecting, "192.0.2.20:50422", "198.51.100.61:443", (0, 0)),
        ("Steam", 0, true, State::Waiting, "127.0.0.1:27060", "0.0.0.0:0", (0, 0)),
        ("Spotify", 0, false, State::Waiting, "0.0.0.0:57621", "0.0.0.0:0", (0, 0)),
        ("syncthing", 0, true, State::Waiting, "[::]:22000", "[::]:0", (0, 0)),
        ("syncthing", 0, true, State::Waiting, "127.0.0.1:8384", "0.0.0.0:0", (0, 0)),
        ("sunshine", 0, true, State::Waiting, "[::]:47989", "[::]:0", (0, 0)),
        ("", 0, true, State::Waiting, "127.0.0.1:631", "0.0.0.0:0", (0, 0)),
        ("", 0, false, State::Waiting, "0.0.0.0:5353", "0.0.0.0:0", (0, 0)),
    ];
    type Made<'a> = (&'a str, usize, bool, State, &'a str, &'a str, (u64, u64));
    let one = |(i, (name, which, tcp, state, own, far, (received, sent))): (usize, Made)| Link {
        inode: 90_000 + i as u64,
        uid: if name.is_empty() { 0 } else { uid },
        pid: d.groups.iter().find(|g| g.name == name).map(|g| g.pids[which]),
        tcp,
        state,
        own: own.parse().unwrap(),
        far: far.parse().unwrap(),
        bytes: tcp.then_some((received << 10, sent << 10)),
    };
    of.into_iter().enumerate().map(one).collect()
}

pub const DAY: record::View = record::View { hours: 24, end: None };

/// The minute of the day, by the clock where the computer is.
fn minute(at: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&at, &mut tm) };
    (tm.tm_hour * 60 + tm.tm_min) as i64
}

/// The last time before `now` at which the build of every morning was busy: 11:40.
pub fn build(now: i64) -> i64 {
    now - (minute(now) - (11 * 60 + 40)).rem_euclid(1440) * 60
}

/// The made-up day up to `now`: a quiet night, work, a big build before noon and a game in the evening.
pub fn record(view: record::View, now: i64) -> record::Kept {
    use record::{Busy, Moment};
    let last = minute(now);
    let one = |i: i64| {
        let at = now - 1440 * 60 + i * 60;
        let hour = (last + i).rem_euclid(1440) as f32 / 60.0;
        let wave = |k: f32| ((i as f32 * k).sin() + (i as f32 * k * 2.7).cos()) * 0.5;
        let on = |from: f32, to: f32| if (from..to).contains(&hour) { 1.0 } else { 0.0 };
        let (work, build, game) = (on(7.8, 17.5), on(10.7, 11.9), on(18.6, 20.7));
        let mb = |m: f32| (m * 1e6) as u64;
        let (none, on_card) = (Busy::default, |x: f32| Some((x + 2.0 * wave(0.3)).max(0.0)));
        let mut busy = vec![
            Busy {
                name: "Vivaldi".into(),
                cpu: 1.0 + 6.0 * work + 2.0 * wave(0.11),
                mem: mb(900.0 + 1400.0 * work),
                disk: 4e5,
                gpu: on_card(3.0 + 5.0 * work),
                gpu_mem: Some(mb(480.0)),
            },
            Busy {
                name: "cargo".into(),
                cpu: 71.0 * build * (1.0 + 0.2 * wave(0.7)),
                mem: mb(6100.0 * build),
                disk: 38e6 * build as f64,
                ..none()
            },
            Busy {
                name: "Steam".into(),
                cpu: 0.3 + 1.1 * game,
                mem: mb(680.0),
                disk: 2e5 * game as f64,
                gpu: on_card(1.0 + game),
                gpu_mem: Some(mb(210.0)),
            },
            Busy {
                name: "Sample Game".into(),
                cpu: 44.0 * game * (1.0 + 0.15 * wave(0.5)),
                mem: mb(9400.0 * game),
                disk: 9e6 * game as f64,
                gpu: on_card(91.0 * game),
                gpu_mem: Some(mb(6100.0 * game)),
            },
            Busy { name: "Spotify".into(), cpu: 0.9 * work, mem: mb(398.0), disk: 4e4 * work as f64, ..none() },
            Busy { name: "syncthing".into(), cpu: 0.4 + 0.3 * wave(0.05), mem: mb(121.0), disk: 1e5, ..none() },
            Busy { name: "yggdrasil-panel".into(), cpu: 0.1, mem: mb(64.0), disk: 0.0, gpu: on_card(1.0), gpu_mem: Some(mb(58.0)) },
        ];
        busy.retain(|b| b.cpu >= 0.1);
        let cpu = busy.iter().map(|b| b.cpu).sum::<f32>() + 2.0;
        let mem = busy.iter().map(|b| b.mem).sum::<u64>() + (5 << 30);
        let net = (4e5 * work as f64 + 2e5, 6e4);
        let gpu = busy.iter().filter_map(|b| b.gpu).reduce(|a, b| a + b);
        let gpu_mem = Some((busy.iter().filter_map(|b| b.gpu_mem).sum::<u64>() + mb(300.0), 11 << 30));
        Moment { at, cpu, mem, mem_all: 32 << 30, disk: busy.iter().map(|b| b.disk).sum(), net, gpu, gpu_mem, busy }
    };
    // (asleep from half past midnight to a quarter past six, but never just now)
    let slept = |i: &i64| *i < 1430 && (30..375).contains(&(last + i).rem_euclid(1440));
    let bars = Arc::new(record::Bars::of(view, now, (1..=1440).filter(|i| !slept(i)).map(one)));
    record::Kept { on: true, days: 7, bytes: 3_412_000, view, bars, now, clock_24h: true }
}

/// What the sampler does in the real window: the part of the record that is asked for.
pub fn look(shared: &Shared) {
    let view = *shared.view.lock().unwrap();
    let kept = &mut shared.data.lock().unwrap().record;
    if kept.as_ref().is_some_and(|k| k.view != view) {
        *kept = Some(record(view, record::now()));
    }
}

pub fn app(tab: Tab, perf: PerfItem) -> App {
    let mut app = App::showing(Arc::new(Shared::new(data(), tab, perf)), tab, perf);
    app.made_up = true;
    // (the build before noon)
    app.view = DAY;
    *app.shared.view.lock().unwrap() = DAY;
    app.moment = app.shared.data.lock().unwrap().record.as_ref().map(|k| build(k.now));
    app.cpu_info = sys::CpuInfo {
        model: "Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz".into(),
        sockets: 1,
        cores: 8,
        logical: 16,
        base_mhz: Some(3600),
        l1: 512 << 10,
        l2: 2 << 20,
        l3: 16 << 20,
        virtualization: true,
    };
    app
}
