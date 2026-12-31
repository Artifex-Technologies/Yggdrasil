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
    ("Files", "minos", 1, 0.2, 96, 12.0, 0.0, 0.1, 44),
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
                        util: gpu * x as f32,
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
        card("chip", "Sample Graphics", true, 7.0, gb / 2, gb / 8, 44.0, 9.0),
        card("card", "Sample RX 12 GB", false, 42.0, 12 * gb, 3 * gb, 52.0, 86.0),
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

pub fn app(tab: Tab, perf: PerfItem) -> App {
    let mut app = App::showing(Arc::new(Shared::new(data(), tab, perf)), tab, perf);
    app.made_up = true;
    app.cpu_info = sys::CpuInfo {
        model: "Sample Processor 8-Core".into(),
        sockets: 1,
        cores: 8,
        logical: 16,
        base_mhz: Some(3800),
        l1: 512 << 10,
        l2: 8 << 20,
        l3: 64 << 20,
        virtualization: true,
    };
    app
}
