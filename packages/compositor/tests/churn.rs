//! The compositor under churn (YGG-87): hundreds of windows opened and closed fast, Wayland ones and X11 ones through XWayland,
//! many living under a tenth of a second as Steam's do, menus opened and closed on them, programs ending with their windows
//! still showing, while the dock is clicked and rested on (its window list takes pictures of the windows, minimized ones too) and
//! Alt+Tab switches, with the panel running and the animations on, as the desktop has them. The laptop's dock froze for about
//! 18 s on 2026-11-20 while I switched and closed windows fast; nothing checked the compositor's memory or its answers under
//! such a load.
//!
//! It fails when, against a baseline taken after a warm-up (the caches filled, XWayland started):
//! - the compositor's memory (VmRSS), its open files or its mappings, each taken once a round has settled, grew past a margin;
//! - the panel's did (its window list's pictures, its icons, its window list; YGG-88);
//! - a churned window is still listed once its round is over, or the dock does not come back to its size;
//! - the control socket left a request unanswered longer than a stall threshold (the input made through it waits the same);
//! - a frame was late: a small surface that draws itself again at every frame callback (as a video does) waited longer than the
//!   threshold for one;
//!   (for both, the time the machine itself stood still meanwhile is not counted: a thread of the test that only sleeps notes
//!   it, `watch_machine`)
//! - the dock's window list took too long to open on an icon rested on, or the panel or the compositor ended.
//!
//! While a control request waits over 200 ms, what every thread of the compositor and of its Xwayland is doing is printed
//! (`sample_stalls`, YGG-464): CI's stalls of 0.5, 0.9 and 6.4 s came without the machine standing still, and none came here.
//!
//! Not part of the normal run (about two minutes): CI's compositor-churn job runs it; by hand, from packages/compositor, with
//! the panel built (packages/panel: cargo build):
//!   YGGDRASIL_TEST_PANEL=$PWD/../../target/debug/yggdrasil-panel cargo test --test churn -- --ignored --nocapture
//! YGGDRASIL_CHURN_ROUNDS=N  measured rounds (default 20). The X11 half needs Xwayland; without it only Wayland windows churn,
//! unless YGGDRASIL_TEST_APPS_REQUIRED is set (CI), which then fails.
//! YGGDRASIL_CHURN_LAYOUT=windows  the same with the Windows-style layout (Settings > Appearance > Layout): the apps' buttons on
//! the taskbar along the bottom (its start button and apps from the left) instead of the dock's icons; the default is the
//! macOS-style layout.
//!
//! The panel runs as in tests/apps.rs, with one difference: its PATH is a folder of the test's own holding only fc-match (its
//! fonts), so a click that lands on the trash or on an app with no window starts nothing.

mod common;

use std::collections::HashMap;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::*;
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_shm, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor as PAnchor, Gravity};
use wayland_protocols::xdg::shell::client::xdg_surface::XdgSurface;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, PropMode, WindowClass};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// What the compositor may hold more after the measured rounds than after the warm-up, and how long it may keep a control
/// request or a frame waiting while the churn runs (measured: see docs/COMPOSITOR.md, "Under churn").
const RSS_MARGIN_KB: u64 = 6144;
const FILES_MARGIN: usize = 8;
const MAPS_MARGIN: usize = 8;
/// The same for the panel, with its own memory margin (its files and mappings have the compositor's): it has about 7 MB in use
/// and grew by 0-0.4 MB here once the window list's pictures were taken on one thread (YGG-88); before, by 28 MB (15 MB in CI).
const PANEL_RSS_MARGIN_KB: u64 = 3072;
const STALL: Duration = Duration::from_millis(500);
const FRAME_GAP: Duration = Duration::from_millis(500);
/// From resting on a dock icon to its window list showing: the panel waits 400 ms on purpose.
const LIST_WAIT: Duration = Duration::from_millis(3000);

/// glibc's allocator for the compositor: a fixed threshold above which allocations are mapped of their own (and given back
/// when freed), and the heap's free top given back above it. By default the threshold grows to the largest block freed so far,
/// up to 32 MB, so a window's closing picture (up to 2 MB here) once freed lands in the heap afterwards and stays resident; the
/// resident size then wobbled by over 4 MB from round to round with nothing leaking (measured: docs/COMPOSITOR.md).
const MALLOC: [(&str, &str); 1] = [("GLIBC_TUNABLES", "glibc.malloc.mmap_threshold=131072:glibc.malloc.trim_threshold=131072")];

/// The Wayland and X11 windows each round makes.
const WAYLAND_PER_ROUND: usize = 36;
const X11_PER_ROUND: usize = 24;

/// The programs that stay all along (their dock icons are clicked) and the ones that come and go with the churn (their icons
/// come and go too). A fixed set: the compositor keeps a window's place per program, so new names every round would grow it.
const RESIDENTS: [&str; 3] = ["ygg-churn-a", "ygg-churn-b", "ygg-churn-c"];
const X11_RESIDENT: &str = "ygg-churn-x";
const CHURN_ONLY: [&str; 3] = ["ygg-churn-1", "ygg-churn-2", "ygg-churn-3"];

/// The heartbeat surface's frame callbacks are counted under this index (tests/common counts them per index).
const HEARTBEAT: usize = usize::MAX;

impl Dispatch<XdgPopup, usize> for State {
    fn event(st: &mut Self, _: &XdgPopup, event: xdg_popup::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_popup::Event::Configure { width, height, .. } = event {
            st.wins[*i].size = (width, height);
        }
    }
}

/// A small xorshift: the same churn on every run.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn ms(&mut self, lo: u64, hi: u64) -> Duration {
        Duration::from_millis(lo + self.next() % (hi - lo + 1))
    }
    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

// ------------------------------------------------------------------ what is measured

/// The compositor's memory and what it holds open, from /proc.
#[derive(Clone, Copy, Debug)]
struct Mem {
    rss: u64,
    anon: u64,
    shmem: u64,
    files: usize,
    maps: usize,
}

fn mem(pid: u32) -> Mem {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).expect("the compositor's status");
    let kb = |key: &str| -> u64 {
        status.lines().find_map(|l| l.strip_prefix(key)).and_then(|v| v.split_whitespace().next()?.parse().ok()).unwrap_or(0)
    };
    let files = std::fs::read_dir(format!("/proc/{pid}/fd")).map(|d| d.count()).unwrap_or(0);
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).map(|m| m.lines().count()).unwrap_or(0);
    Mem { rss: kb("VmRSS:"), anon: kb("RssAnon:"), shmem: kb("RssShmem:"), files, maps }
}

/// The least of five readings over a second, of each of `pids` (the compositor and the panel): a control request of the
/// prober's open at a reading is one file more, and the allocator's wobble is smaller in its lowest reading.
fn settled_mem<const N: usize>(pids: [u32; N]) -> [Mem; N] {
    let mut m = pids.map(mem);
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(250));
        for (m, &pid) in m.iter_mut().zip(&pids) {
            let n = mem(pid);
            *m = Mem {
                rss: m.rss.min(n.rss),
                anon: m.anon.min(n.anon),
                shmem: m.shmem.min(n.shmem),
                files: m.files.min(n.files),
                maps: m.maps.min(n.maps),
            };
        }
    }
    m
}

impl Mem {
    /// The readings in words, for the test's report.
    fn told(&self) -> String {
        format!(
            "{} kB resident ({} anonymous, {} shared), {} files open, {} mappings",
            self.rss, self.anon, self.shmem, self.files, self.maps
        )
    }
}

/// The longest waits seen, and in which round.
#[derive(Default)]
struct Waits {
    round: usize,
    ctl: (Duration, usize),
    ctl_n: u64,
    frame: (Duration, usize),
    frames: u64,
    list: (Duration, usize),
    list_min: Option<Duration>,
    lists: u64,
    lists_missed: u64,
    lists_moving: u64,
    /// window lists opened on a minimized resident (its last picture taken while it was out of sight)
    lists_minimized: u64,
    /// X11 windows asked to close by a hurried click on their close button
    x11_closes: u64,
    /// the long waits (over LONG): when each began, how long, in which round, and whether a control request (else a frame)
    long: Vec<(Instant, Duration, usize, bool)>,
}

/// Waits kept to be weighed against the machine's own pauses (`Pauses`) at the end.
const LONG: Duration = Duration::from_millis(100);

impl Waits {
    fn ctl(&mut self, start: Instant, d: Duration) {
        self.ctl_n += 1;
        if d > self.ctl.0 {
            self.ctl = (d, self.round);
        }
        if d > LONG {
            self.long.push((start, d, self.round, true));
        }
    }
    fn frame(&mut self, start: Instant, d: Duration) {
        self.frames += 1;
        if d > self.frame.0 {
            self.frame = (d, self.round);
        }
        if d > LONG {
            self.long.push((start, d, self.round, false));
        }
    }
    /// The longest control request and frame gap the compositor itself is to answer for: each long wait less the time the
    /// machine itself stood still meanwhile (`pauses`), with its round.
    fn own(&self, pauses: &[(Instant, Instant)]) -> ((Duration, usize), (Duration, usize)) {
        let mut own = ((Duration::ZERO, 0), (Duration::ZERO, 0));
        for &(start, d, round, ctl) in &self.long {
            let end = start + d;
            let paused: Duration = pauses.iter().map(|&(a, b)| b.min(end).saturating_duration_since(a.max(start))).sum();
            let o = d.saturating_sub(paused);
            let worst = if ctl { &mut own.0 } else { &mut own.1 };
            if o > worst.0 {
                *worst = (o, round);
            }
        }
        own
    }
    /// A rest on a dock icon: Some(Some(time)) the list showed, Some(None) it did not, None the dock kept moving.
    fn list(&mut self, d: Option<Option<Duration>>) {
        let Some(d) = d else {
            self.lists_moving += 1;
            return;
        };
        let Some(d) = d else {
            self.lists_missed += 1;
            return;
        };
        self.lists += 1;
        self.list_min = Some(self.list_min.map_or(d, |m| m.min(d)));
        if d > self.list.0 {
            self.list = (d, self.round);
        }
    }
    /// Start counting afresh (after the warm-up), in round `round`.
    fn reset(&mut self, round: usize) {
        *self = Waits { round, ..Waits::default() };
    }
}

// ------------------------------------------------------------------ Wayland windows

/// A picture of one colour, in a buffer the test destroys itself (a buffer left alive keeps the compositor's mapping of it).
fn picture(c: &Client, (w, h): (i32, i32), argb: u32) -> WlBuffer {
    let (pool, f) = c.pool(w * h * 4);
    (&f).write_all(&argb.to_le_bytes().repeat((w * h) as usize)).unwrap();
    let b = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, &c.qh, ());
    pool.destroy();
    b
}

/// The window shown at the size it was given, else `size`; its picture.
fn show(c: &mut Client, w: &Window, size: (i32, i32), argb: u32) -> WlBuffer {
    let given = c.state.wins[w.index].size;
    let size = if given.0 > 0 && given.1 > 0 { given } else { size };
    let b = picture(c, size, argb);
    w.surface.attach(Some(&b), 0, 0);
    w.surface.damage_buffer(0, 0, size.0, size.1);
    w.surface.commit();
    b
}

/// A window's menu (an xdg_popup) and its picture.
struct Menu {
    popup: XdgPopup,
    xdg: XdgSurface,
    surface: WlSurface,
    buf: WlBuffer,
    until: Instant,
}

fn open_menu(c: &mut Client, parent: &Window, life: Duration) -> Menu {
    let index = c.state.wins.len();
    c.state.wins.push(Win::default());
    let surface = c.compositor.create_surface(&c.qh, ());
    let xdg = c.wm_base.get_xdg_surface(&surface, &c.qh, index);
    let pos = c.wm_base.create_positioner(&c.qh, ());
    pos.set_size(180, 140);
    pos.set_anchor_rect(40, 30, 1, 1);
    pos.set_anchor(PAnchor::TopLeft);
    pos.set_gravity(Gravity::BottomRight);
    let popup = xdg.get_popup(Some(&parent.xdg), &pos, &c.qh, index);
    pos.destroy();
    surface.commit();
    c.until("a menu's configure", |s| s.wins[index].configured);
    let buf = picture(c, (180, 140), 0xff30_3040);
    surface.attach(Some(&buf), 0, 0);
    surface.damage_buffer(0, 0, 180, 140);
    surface.commit();
    Menu { popup, xdg, surface, buf, until: Instant::now() + life }
}

fn close_menu(m: Menu) {
    m.popup.destroy();
    m.xdg.destroy();
    m.surface.destroy();
    m.buf.destroy();
}

/// A churned window: its toplevel, its picture, its menu while one is open, and when it goes.
struct Churned {
    w: Window,
    buf: WlBuffer,
    menu: Option<Menu>,
    until: Instant,
}

fn close(x: Churned) {
    if let Some(m) = x.menu {
        close_menu(m);
    }
    x.w.toplevel.destroy();
    x.w.xdg.destroy();
    x.w.surface.destroy();
    x.buf.destroy();
}

/// The windows and menus whose time is up go.
fn close_due(live: &mut Vec<Churned>, all: bool) {
    let now = Instant::now();
    for x in live.iter_mut() {
        if x.menu.as_ref().is_some_and(|m| all || m.until <= now) {
            close_menu(x.menu.take().unwrap());
        }
    }
    let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(live).into_iter().partition(|x| all || x.until <= now);
    *live = keep;
    gone.into_iter().for_each(close);
}

/// One round of Wayland windows from `c` (and programs of their own on `socket`), overlapping: most live under 100 ms, some up
/// to 600 ms, a fifth with a menu; one in ten never shows (destroyed before its first picture), one in ten belongs to a program
/// that ends while its window (and maybe its menu) shows.
fn wayland_round(c: &mut Client, socket: &Path, rng: &mut Rng) {
    let ids: Vec<&str> = RESIDENTS.iter().chain(CHURN_ONLY.iter()).copied().collect();
    let mut live: Vec<Churned> = vec![];
    for k in 0..WAYLAND_PER_ROUND {
        let id = rng.pick(&ids);
        let size = (200 + rng.below(600) as i32, 150 + rng.below(450) as i32);
        let colour = 0xff00_0000 | (rng.next() as u32 & 0x00ff_ffff);
        match rng.below(10) {
            0 => {
                let w = c.window(id, &format!("never shown {k}"));
                w.toplevel.destroy();
                w.xdg.destroy();
                w.surface.destroy();
            }
            1 => {
                let mut p = Client::connect(socket);
                let w = p.window(id, &format!("its program ends {k}"));
                let _buf = show(&mut p, &w, size, colour);
                let _menu = (rng.below(2) == 0).then(|| open_menu(&mut p, &w, Duration::ZERO));
                p.roundtrip();
                std::thread::sleep(rng.ms(0, 80));
                // the connection goes with everything on it, nothing destroyed first
            }
            kind => {
                let w = c.window(id, &format!("churn {k}"));
                let buf = show(c, &w, size, colour);
                let life = if kind <= 6 { rng.ms(5, 95) } else { rng.ms(150, 600) };
                let menu = (kind >= 8).then(|| open_menu(c, &w, rng.ms(10, 120)));
                live.push(Churned { w, buf, menu, until: Instant::now() + life });
            }
        }
        c.roundtrip();
        close_due(&mut live, false);
        c.roundtrip();
        std::thread::sleep(rng.ms(5, 40));
    }
    while !live.is_empty() {
        close_due(&mut live, false);
        c.roundtrip();
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ------------------------------------------------------------------ X11 windows

fn x11_window(x: &RustConnection, root: u32, class: &str, size: (u16, u16), over: bool) -> u32 {
    let win = x.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x0040_8020).override_redirect(over as u32);
    x.create_window(0, win, root, 30, 30, size.0, size.1, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    let wm_class = format!("{class}\0{class}\0");
    x.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, wm_class.as_bytes()).unwrap();
    x.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"churn").unwrap();
    // It can be asked to close (WM_DELETE_WINDOW), as every toolkit's window can; the test does not answer. The hurried clicks
    // in the middle of the screen land on a window's close button now and then (the Windows-style layout's are 46 px wide), and
    // a window that cannot be asked is ended with its whole connection (XKillClient): this test's own, with every window of
    // the round on it ("Broken pipe" at the next flush, 2026-12-08).
    let protocols = x.intern_atom(false, b"WM_PROTOCOLS").unwrap();
    let delete = x.intern_atom(false, b"WM_DELETE_WINDOW").unwrap();
    let (protocols, delete) = (protocols.reply().unwrap().atom, delete.reply().unwrap().atom);
    x.change_property32(PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &[delete]).unwrap();
    win
}

/// One round of X11 windows: overlapping, most living under 100 ms (Steam's), some up to 500 ms, override-redirect menus and
/// tooltips, windows hidden and shown again, and programs that end with their window showing. How many times the compositor
/// asked one of them to close (a hurried click on its close button: WM_DELETE_WINDOW, see x11_window).
fn x11_round(x: &RustConnection, root: u32, display: &str, rng: &mut Rng) -> u64 {
    let classes: Vec<&str> = [X11_RESIDENT].iter().chain(CHURN_ONLY.iter()).copied().collect();
    let mut live: Vec<(u32, Instant)> = vec![];
    for _ in 0..X11_PER_ROUND {
        let class = rng.pick(&classes);
        let size = (200 + rng.below(500) as u16, 150 + rng.below(350) as u16);
        match rng.below(10) {
            0 => {
                // a menu or a tooltip: override-redirect, shown and taken away
                let w = x11_window(x, root, class, (160, 120), true);
                x.map_window(w).unwrap();
                x.flush().unwrap();
                std::thread::sleep(rng.ms(10, 80));
                x.unmap_window(w).unwrap();
                x.destroy_window(w).unwrap();
            }
            1 => {
                // hidden and shown again, then gone
                let w = x11_window(x, root, class, size, false);
                x.map_window(w).unwrap();
                x.flush().unwrap();
                std::thread::sleep(rng.ms(20, 80));
                x.unmap_window(w).unwrap();
                x.flush().unwrap();
                std::thread::sleep(rng.ms(5, 40));
                x.map_window(w).unwrap();
                live.push((w, Instant::now() + rng.ms(20, 200)));
            }
            2 => {
                // a program of its own that ends with its window showing
                let (p, screen) = x11rb::connect(Some(display)).expect("an X11 program connects");
                let proot = p.setup().roots[screen].root;
                let w = x11_window(&p, proot, class, size, false);
                p.map_window(w).unwrap();
                p.flush().unwrap();
                std::thread::sleep(rng.ms(10, 120));
                drop(p);
            }
            kind => {
                let w = x11_window(x, root, class, size, false);
                x.map_window(w).unwrap();
                let life = if kind <= 7 { rng.ms(5, 95) } else { rng.ms(150, 500) };
                live.push((w, Instant::now() + life));
            }
        }
        x.flush().unwrap();
        let now = Instant::now();
        live.retain(|&(w, until)| {
            let keep = until > now;
            if !keep {
                x.destroy_window(w).unwrap();
            }
            keep
        });
        x.flush().unwrap();
        std::thread::sleep(rng.ms(5, 40));
    }
    for (w, until) in live {
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
        x.destroy_window(w).unwrap();
        x.flush().unwrap();
    }
    // every request done (the X server answers in order)
    x.get_input_focus().unwrap().reply().unwrap();
    let mut asked = 0;
    while let Some(e) = x.poll_for_event().unwrap() {
        asked += matches!(e, x11rb::protocol::Event::ClientMessage(_)) as u64;
    }
    asked
}

// ------------------------------------------------------------------ the dock and Alt+Tab

/// The Windows-style layout (YGGDRASIL_CHURN_LAYOUT=windows): the taskbar in place of the dock.
fn windows_layout() -> bool {
    std::env::var("YGGDRASIL_CHURN_LAYOUT").is_ok_and(|v| v == "windows")
}

/// What the dock keeps free around its shelf for icons that grow under the pointer to one and a half times their 44 px (YGG-592): at
/// each end, and above it.
const GROWS: (i32, i32) = (41, 17);

/// The middle of the dock's slot `i` (14 in, then an icon and a gap of 10 per slot; the one under the pointer grows where it is), or of the
/// taskbar's app button `i` (8 in, the start button and each app 40 px with 4 between, 48 px tall).
fn dock_slot(comp: &Compositor, i: usize) -> Option<(i32, i32)> {
    if windows_layout() {
        let bar = layer(&comp.layers(), "yggdrasil-taskbar").cloned().filter(|b| b.size.0 > 0)?;
        return Some((bar.at.0 + 8 + 44 * (i as i32 + 1) + 20, bar.at.1 + 24));
    }
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned()?;
    let icon = dock.size.1 - GROWS.1 - 24;
    Some((dock.at.0 + GROWS.0 + 14 + i as i32 * (icon + 10) + icon / 2, dock.at.1 + GROWS.1 + 9 + icon / 2))
}

fn list_open(comp: &Compositor) -> bool {
    layer(&comp.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0)
}

/// Rest the pointer on the dock's slot `i` until its window list shows: how long that took from the last time the pointer was
/// put on the icon (the dock moves when an app's icon comes or goes, and a person follows the icon), or None when the dock
/// stood still for LIST_WAIT with no list. A dock that never stood still that long in 10 s counts as neither.
fn rest_on_icon(comp: &Compositor, i: usize) -> Option<Option<Duration>> {
    let start = Instant::now();
    let mut placed: Option<((i32, i32), Instant)> = None;
    while start.elapsed() < Duration::from_secs(10) {
        let at = dock_slot(comp, i)?;
        if placed.is_none_or(|(p, _)| p != at) {
            comp.must(&format!("pointer {} {}", at.0 - 3, at.1));
            comp.must(&format!("pointer {} {}", at.0, at.1));
            placed = Some((at, Instant::now()));
        }
        let since = placed.unwrap().1.elapsed();
        if list_open(comp) {
            return Some(Some(since));
        }
        if since > LIST_WAIT {
            return Some(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// The pointer away from the dock, and the window list closed before what comes next (so the next rest is timed from its own
/// start).
fn leave_list(comp: &Compositor) {
    comp.must("pointer 800 300");
    let away = Instant::now();
    while list_open(comp) && away.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The control socket's number for a resident Wayland window (its `clients` line: number, app id, title, ...).
fn resident_number(comp: &Compositor, app_id: &str) -> Option<String> {
    comp.must("clients").iter().find_map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        (f.len() > 2 && f[1] == app_id && f[2] == "resident").then(|| f[0].to_string())
    })
}

/// What a hurried person does while the windows churn, until `done`: clicks the residents' dock icons (a click focuses an
/// app's window, minimizes it when it has the focus, or goes to its next window), rests on one until its window list shows (the
/// time it takes is measured), switches with Alt+Tab (held, and quick), clicks in the middle of the screen, and minimizes a
/// resident, rests on its icon until its window list shows (with the minimized window's last picture) and brings it back.
fn hurry(comp: &Compositor, residents: usize, rng: &mut Rng, done: &AtomicBool, waits: &Mutex<Waits>) {
    while !done.load(Ordering::SeqCst) {
        match rng.below(9) {
            0..=2 => {
                if let Some((x, y)) = dock_slot(comp, rng.below(residents)) {
                    comp.must(&format!("pointer {x} {y}"));
                    comp.must("click left");
                }
            }
            3 => {
                let shown = rest_on_icon(comp, rng.below(residents));
                waits.lock().unwrap().list(shown);
                std::thread::sleep(rng.ms(100, 400));
                leave_list(comp);
            }
            4 => {
                comp.must("key-down alt");
                for _ in 0..1 + rng.below(3) {
                    comp.must("key Tab");
                    std::thread::sleep(rng.ms(20, 120));
                }
                comp.must("key-up alt");
            }
            5 => {
                comp.must("key alt+Tab");
            }
            6 | 7 => {
                comp.must(&format!("pointer {} {}", 500 + rng.below(600), 200 + rng.below(400)));
                comp.must("click left");
            }
            _ => {
                // the Wayland residents are the dock's first icons, in the order they opened
                let i = rng.below(RESIDENTS.len());
                if let Some(id) = resident_number(comp, RESIDENTS[i]) {
                    comp.must(&format!("minimize {id}"));
                    let shown = rest_on_icon(comp, i);
                    let mut w = waits.lock().unwrap();
                    w.lists_minimized += shown.is_some_and(|s| s.is_some()) as u64;
                    w.list(shown);
                    drop(w);
                    std::thread::sleep(rng.ms(100, 400));
                    leave_list(comp);
                    comp.must(&format!("activate {id}"));
                }
            }
        };
        std::thread::sleep(rng.ms(30, 120));
    }
    comp.must("pointer 800 300");
}

// ------------------------------------------------------------------ the watchers

/// Dispatch what has come, then wait up to `timeout` for more and dispatch that.
fn pump(c: &mut Client, timeout: Duration) {
    c.queue.dispatch_pending(&mut c.state).expect("dispatch");
    let _ = c.conn.flush();
    if let Some(guard) = c.queue.prepare_read() {
        let mut fd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd that lives through the call
        if unsafe { libc::poll(&mut fd, 1, timeout.as_millis() as i32) } > 0 {
            let _ = guard.read();
        }
    }
    c.queue.dispatch_pending(&mut c.state).expect("dispatch");
}

/// A small surface on the overlay layer that draws itself again at every frame callback, as a video does: the gaps between
/// its callbacks are the compositor's frames as a program sees them. Its client also holds the resident windows, and answers
/// their configures meanwhile.
fn heartbeat(mut c: Client, hb: LayerSurf, stop: &AtomicBool, waits: &Mutex<Waits>) {
    let bufs = [picture(&c, (16, 16), 0xffff_00ff), picture(&c, (16, 16), 0xff00_ffff)];
    let mut last: Option<Instant> = None;
    let mut i = 0;
    while !stop.load(Ordering::SeqCst) {
        let before = c.state.frames.get(&HEARTBEAT).copied().unwrap_or(0);
        hb.surface.frame(&c.qh, HEARTBEAT);
        hb.surface.attach(Some(&bufs[i % 2]), 0, 0);
        hb.surface.damage_buffer(0, 0, 16, 16);
        hb.surface.commit();
        i += 1;
        while c.state.frames.get(&HEARTBEAT).copied().unwrap_or(0) == before && !stop.load(Ordering::SeqCst) {
            pump(&mut c, Duration::from_millis(50));
        }
        let now = Instant::now();
        if let (Some(l), false) = (last, stop.load(Ordering::SeqCst)) {
            waits.lock().unwrap().frame(l, now - l);
        }
        last = Some(now);
    }
}

/// A control request every 10 ms: how long each waits for its answer (`asked` holds when the one waiting was sent).
fn prober(comp: &Compositor, stop: &AtomicBool, waits: &Mutex<Waits>, asked: &Mutex<Option<Instant>>) {
    while !stop.load(Ordering::SeqCst) {
        let t = Instant::now();
        *asked.lock().unwrap() = Some(t);
        let r = comp.ctl("frames");
        *asked.lock().unwrap() = None;
        let d = t.elapsed();
        assert!(r.is_ok(), "the control socket did not answer: {r:?} after {d:?}");
        waits.lock().unwrap().ctl(t, d);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// When the machine itself stood still: a thread of the test that only sleeps 5 ms at a time notes each sleep that took over
/// PAUSE (from when it should have woken to when it did). A virtual machine of a CI runner held by its host, or a host too busy
/// to run anything, stalls the compositor and the test alike; a wait that came of that is not the compositor's (a control
/// request waited 893 ms in CI on 2026-12-08, every other run under 200 ms).
const PAUSE: Duration = Duration::from_millis(50);

fn watch_machine(stop: &AtomicBool, pauses: &Mutex<Vec<(Instant, Instant)>>) {
    let nap = Duration::from_millis(5);
    while !stop.load(Ordering::SeqCst) {
        let t = Instant::now();
        std::thread::sleep(nap);
        let woke = Instant::now();
        if woke - t > nap + PAUSE {
            pauses.lock().unwrap().push((t + nap, woke));
        }
    }
}

// ------------------------------------------------------------------ what the compositor does while a request waits (YGG-464)

/// A control request waiting longer than this has the threads of the compositor and of the programs it started read, every
/// SAMPLE_EVERY while it waits, at most SAMPLES times. Well under STALL: a stall of 506 ms failed CI unexplained when it was a
/// second. The test started the compositor, so it may read its threads' system
/// calls under Yama's ptrace_scope 1 (an ancestor may), as CI's does.
const SAMPLE_AFTER: Duration = Duration::from_millis(200);
const SAMPLE_EVERY: Duration = Duration::from_millis(100);
const SAMPLES: usize = 8;

/// The samples are kept until the request is answered and printed then: a machine too busy to answer may hold up the printing too
/// (in both stalls of 2026-12-28 only the first sample came).
fn sample_stalls(pid: u32, stop: &AtomicBool, asked: &Mutex<Option<Instant>>) {
    // the request sampled last (when it was sent), its samples so far and when the last was taken
    let mut sampled: Option<(Instant, usize, Instant)> = None;
    let mut told = String::new();
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(25));
        let now = *asked.lock().unwrap();
        if !told.is_empty() && now != sampled.map(|s| s.0) {
            print!("{}", std::mem::take(&mut told));
        }
        let Some(sent) = now else { continue };
        let waited = sent.elapsed();
        if waited < SAMPLE_AFTER {
            continue;
        }
        let (n, last) = match sampled {
            Some((s, n, last)) if s == sent => (n, Some(last)),
            _ => (0, None),
        };
        if n >= SAMPLES || last.is_some_and(|l| l.elapsed() < SAMPLE_EVERY) {
            continue;
        }
        let began = Instant::now();
        let threads = threads_now(pid);
        told += &format!("churn: a control request has waited {waited:?}; the threads now (read in {:?}):\n{threads}", began.elapsed());
        // how long the machine's programs waited for the processor, the disk and memory (the kernel's pressure figures)
        for what in ["cpu", "io", "memory"] {
            told += &format!("  pressure, {what}: {}\n", proc_text(&format!("/proc/pressure/{what}")).replace('\n', "; "));
        }
        sampled = Some((sent, n + 1, Instant::now()));
    }
    print!("{told}");
}

/// A /proc file's text, trimmed; what went wrong instead when it cannot be read.
fn proc_text(path: &str) -> String {
    std::fs::read_to_string(path).map_or_else(|e| format!("({e})"), |t| t.trim().to_owned())
}

/// The processes whose parent is `pid`.
fn children_of(pid: u32) -> Vec<u32> {
    let Ok(all) = std::fs::read_dir("/proc") else { return vec![] };
    all.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|n| {
            let stat = std::fs::read_to_string(format!("/proc/{n}/stat")).unwrap_or_default();
            // after the name in parentheses: the state, then the parent
            stat.rsplit_once(") ").and_then(|(_, r)| r.split(' ').nth(1)?.parse::<u32>().ok()) == Some(pid)
        })
        .collect()
}

/// Every thread of `pid` and of the programs it started (Xwayland): its state, the kernel function it waits in and its system
/// call; for a call on a file, or a poll of files, where each leads, and for a Unix socket, who holds its other end.
fn threads_now(pid: u32) -> String {
    let mut procs = vec![pid];
    procs.extend(children_of(pid));
    // who may hold a socket's other end: those, this test and what it started (the panel, the bus)
    let me = std::process::id();
    let mut near = procs.clone();
    near.push(me);
    near.extend(children_of(me).into_iter().filter(|p| !procs.contains(p)));
    let peers = socket_peers();
    let mut out = String::new();
    for &p in &procs {
        let name = proc_text(&format!("/proc/{p}/comm"));
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{p}/task")) else { continue };
        let mut tids: Vec<u32> = tasks.filter_map(|t| t.ok()?.file_name().to_str()?.parse().ok()).collect();
        tids.sort_unstable();
        for t in tids {
            let dir = format!("/proc/{p}/task/{t}");
            let stat = proc_text(&format!("{dir}/stat"));
            let state = stat.rsplit_once(") ").and_then(|(_, r)| r.chars().next()).unwrap_or('?');
            out += &format!(
                "  {name} {p}/{t} ({}) {state} in {}: {}\n",
                proc_text(&format!("{dir}/comm")),
                proc_text(&format!("{dir}/wchan")),
                call_told(p, &proc_text(&format!("{dir}/syscall")), &near, &peers)
            );
        }
    }
    out
}

/// The system calls worth naming, and whether each waits on a file (its first argument) or on a poll of files (an array of pollfd
/// and its length).
#[derive(Clone, Copy, PartialEq)]
enum On {
    Nothing,
    File,
    Poll,
}

fn syscall(nr: i64) -> Option<(&'static str, On)> {
    Some(match nr {
        libc::SYS_read => ("read", On::File),
        libc::SYS_write => ("write", On::File),
        libc::SYS_readv => ("readv", On::File),
        libc::SYS_writev => ("writev", On::File),
        libc::SYS_nanosleep => ("nanosleep", On::Nothing),
        libc::SYS_sendto => ("sendto", On::File),
        libc::SYS_recvfrom => ("recvfrom", On::File),
        libc::SYS_sendmsg => ("sendmsg", On::File),
        libc::SYS_recvmsg => ("recvmsg", On::File),
        libc::SYS_wait4 => ("wait4", On::Nothing),
        libc::SYS_fsync => ("fsync", On::File),
        libc::SYS_futex => ("futex", On::Nothing),
        libc::SYS_clock_nanosleep => ("clock_nanosleep", On::Nothing),
        libc::SYS_openat => ("openat", On::Nothing),
        libc::SYS_newfstatat => ("newfstatat", On::Nothing),
        libc::SYS_pselect6 => ("pselect6", On::Nothing),
        libc::SYS_ppoll => ("ppoll", On::Poll),
        libc::SYS_epoll_pwait => ("epoll_pwait", On::File),
        libc::SYS_epoll_pwait2 => ("epoll_pwait2", On::File),
        nr => return older_syscall(nr),
    })
}

/// Those that only x86-64 still has: elsewhere the C library makes one of the above (or a call with a folder) of them.
#[cfg(target_arch = "x86_64")]
fn older_syscall(nr: i64) -> Option<(&'static str, On)> {
    Some(match nr {
        libc::SYS_poll => ("poll", On::Poll),
        libc::SYS_select => ("select", On::Nothing),
        libc::SYS_rename => ("rename", On::Nothing),
        libc::SYS_unlink => ("unlink", On::Nothing),
        libc::SYS_epoll_wait => ("epoll_wait", On::File),
        _ => return None,
    })
}

#[cfg(not(target_arch = "x86_64"))]
fn older_syscall(_: i64) -> Option<(&'static str, On)> {
    None
}

/// A thread's /proc syscall line in words: `running`, no call (its own code), or the call and the files it waits on.
fn call_told(p: u32, line: &str, near: &[u32], peers: &HashMap<u64, u64>) -> String {
    let w: Vec<&str> = line.split_whitespace().collect();
    let Some(nr) = w.first().and_then(|n| n.parse::<i64>().ok()) else { return line.to_owned() };
    if nr < 0 {
        return "in its own code, not in a system call".into();
    }
    let arg = |i: usize| w.get(i).and_then(|a| u64::from_str_radix(a.trim_start_matches("0x"), 16).ok()).unwrap_or(0);
    let Some((name, on)) = syscall(nr) else { return format!("system call {nr}") };
    let fds = match on {
        On::Nothing => return name.into(),
        On::File => vec![arg(1) as i32],
        On::Poll => poll_fds(p, arg(1), arg(2)),
    };
    let told: Vec<String> = fds.iter().map(|&fd| fd_told(p, fd, near, peers)).collect();
    format!("{name}({})", told.join("; "))
}

/// The files a poll waits on: its pollfd array read from the process's memory (at most 16).
fn poll_fds(p: u32, addr: u64, n: u64) -> Vec<i32> {
    use std::io::{Read, Seek, SeekFrom};
    let mut buf = vec![0u8; n.min(16) as usize * 8];
    let read = std::fs::File::open(format!("/proc/{p}/mem")).and_then(|mut f| {
        f.seek(SeekFrom::Start(addr))?;
        f.read_exact(&mut buf)
    });
    if read.is_err() {
        return vec![];
    }
    buf.as_chunks::<8>().0.iter().map(|c| i32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// Where file `fd` of process `p` leads; for a Unix socket, who holds its other end.
fn fd_told(p: u32, fd: i32, near: &[u32], peers: &HashMap<u64, u64>) -> String {
    let target = std::fs::read_link(format!("/proc/{p}/fd/{fd}")).map_or_else(|e| format!("({e})"), |t| t.display().to_string());
    let Some(inode) = target.strip_prefix("socket:[").and_then(|s| s.strip_suffix(']')).and_then(|s| s.parse::<u64>().ok()) else {
        return format!("fd {fd} {target}");
    };
    match peers.get(&inode) {
        Some(&peer) => format!("fd {fd} {target}, {}", holder(peer, near)),
        None => format!("fd {fd} {target}, its other end not known"),
    }
}

/// Which of `near` holds the socket `inode`, and as which file.
fn holder(inode: u64, near: &[u32]) -> String {
    let want = format!("socket:[{inode}]");
    let me = std::process::id();
    for &p in near {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{p}/fd")) else { continue };
        for e in fds.flatten() {
            if std::fs::read_link(e.path()).is_ok_and(|t| t.as_os_str() == want.as_str()) {
                let who = if p == me { "this test".to_owned() } else { proc_text(&format!("/proc/{p}/comm")) };
                return format!("its other end held by {who} ({p}) as fd {}", e.file_name().to_string_lossy());
            }
        }
    }
    format!("its other end {want} held elsewhere")
}

/// Each Unix socket's other end (inode to inode) from `ss` (iproute2); none when it cannot run.
fn socket_peers() -> HashMap<u64, u64> {
    let Ok(o) = std::process::Command::new("ss").arg("-xaH").output() else { return HashMap::new() };
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let n = w.len();
            // `* INODE * PEER` at the end of each line
            let (inode, peer) = (w.get(n.checked_sub(3)?)?.parse().ok()?, w.get(n - 1)?.parse().ok()?);
            (peer != 0).then_some((inode, peer))
        })
        .collect()
}

/// The sampler reads a thread blocked on a socket: a shell waiting to read its input, a socket whose other end this test
/// holds.
#[test]
fn a_thread_waiting_on_a_socket_is_told_with_who_holds_its_other_end() {
    let (mine, its) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut sh = std::process::Command::new("sh")
        .args(["-c", "read x"])
        .stdin(std::process::Stdio::from(std::os::fd::OwnedFd::from(its)))
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let told = loop {
        let t = threads_now(sh.id());
        if t.contains("read(fd 0") || Instant::now() > end {
            break t;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = sh.kill();
    let _ = sh.wait();
    assert!(told.contains(" S in "), "{told}");
    assert!(told.contains("read(fd 0 socket:["), "{told}");
    if std::process::Command::new("ss").arg("-V").output().is_ok() {
        let want = format!("its other end held by this test ({}) as fd {}", std::process::id(), mine.as_raw_fd());
        assert!(told.contains(&want), "{told}");
    }
}

/// The same for a poll (as the compositor's waits on an X11 reply and on its event loop are): a thread of this test polls a
/// socket, and the files it polls are read from its memory.
#[test]
fn a_thread_in_a_poll_is_told_with_the_files_it_polls() {
    use std::os::unix::net::UnixStream;
    let (polled, other) = UnixStream::pair().unwrap();
    let fd = polled.as_raw_fd();
    let waiting = std::thread::spawn(move || {
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd, alive for the call
        unsafe { libc::poll(&mut p, 1, 10_000) };
    });
    let want = format!("poll(fd {fd} socket:[");
    let end = Instant::now() + Duration::from_secs(5);
    let told = loop {
        let t = threads_now(std::process::id());
        if t.contains(&want) || Instant::now() > end {
            break t;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    (&other).write_all(b"x").unwrap();
    waiting.join().unwrap();
    let line = told.lines().find(|l| l.contains(&want)).unwrap_or_else(|| panic!("no thread in a poll of fd {fd}: {told}"));
    if std::process::Command::new("ss").arg("-V").output().is_ok() {
        let held = format!("its other end held by this test ({}) as fd {}", std::process::id(), other.as_raw_fd());
        assert!(line.contains(&held), "{line}");
    }
    drop(polled);
}

// ------------------------------------------------------------------ the test

/// Sets its flag when dropped: at the end of a scope, and when a panic leaves it (the threads waiting on the flag end, so the
/// failure is told at once instead of at the time limit).
struct Raise<'a>(&'a AtomicBool);

impl Drop for Raise<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The PATH the panel gets: a folder with only fc-match in it.
fn panel_path(dir: &Path) -> String {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fc = std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join("fc-match")).find(|f| f.is_file()))
        .expect("fc-match (fontconfig) for the panel's fonts");
    std::os::unix::fs::symlink(fc, bin.join("fc-match")).unwrap();
    bin.display().to_string()
}

#[test]
#[ignore]
fn windows_churning_under_the_dock_and_alt_tab_leave_no_memory_behind_and_never_stall() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let rounds: usize = std::env::var("YGGDRASIL_CHURN_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(20).max(1);
    let x11 = xwayland_installed();
    assert!(x11 || std::env::var_os("YGGDRASIL_TEST_APPS_REQUIRED").is_none(), "Xwayland is not installed");
    let _l = limit(120 + 20 * rounds as u64, "windows churning");
    // the desktop as it is by default: animations on (no "reduce motion"), nothing pinned in the dock
    let setup = |dir: &Path| {
        let conf = dir.join("home/.config/yggdrasil/panel.conf");
        if windows_layout() {
            std::fs::write(conf, "layout = windows\ntaskbar_align = start\n").unwrap();
        } else {
            std::fs::remove_file(conf).unwrap();
        }
        std::fs::write(dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    };
    let (comp, display) = if x11 {
        let (comp, d) = with_xwayland_env(&["--size", "1600x900"], &MALLOC, setup);
        (comp, Some(d))
    } else {
        (Compositor::start_env(&["--size", "1600x900"], &MALLOC, setup), None)
    };
    let pid = comp.child.id();
    let bus = Bus::start(&comp.dir);
    let path = panel_path(&comp.dir);
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", path.as_str())];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    let shelf: &[&str] = if windows_layout() { &["yggdrasil-taskbar"] } else { &["yggdrasil-panel", "yggdrasil-dock"] };
    wait_for(&comp, &mut p, 60, "the bar and the dock, or the taskbar", |c| {
        let l = c.layers();
        shelf.iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    println!("churn: {} measured rounds of {WAYLAND_PER_ROUND} Wayland and {} X11 windows", rounds, if x11 { X11_PER_ROUND } else { 0 });

    // the residents, and the heartbeat on the overlay layer at the left edge (out of the way of the dock and the clicks)
    let mut hb = comp.connect();
    let _residents: Vec<(Window, WlBuffer)> = RESIDENTS
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let w = hb.window(id, "resident");
            let b = show(&mut hb, &w, (500 + 60 * i as i32, 360), 0xff20_4060 + 0x30 * i as u32);
            hb.roundtrip();
            (w, b)
        })
        .collect();
    let beat = hb.layer_with(0, Layer::Overlay, "ygg-churn-heartbeat", Anchor::Left, (16, 16), 0, KeyboardInteractivity::None);
    let x = display.as_deref().map(|d| {
        let (x, screen) = x11rb::connect(Some(d)).expect("connect to XWayland");
        let root = x.setup().roots[screen].root;
        let w = x11_window(&x, root, X11_RESIDENT, (520, 380), false);
        x.map_window(w).unwrap();
        x.flush().unwrap();
        (x, root)
    });
    let resident_count = RESIDENTS.len() + x.is_some() as usize;
    comp.wait(20, "the residents listed", |c| c.windows().len() == resident_count);
    // the taskbar keeps its length whatever it holds: the panel is given a moment instead
    let dock_width = if windows_layout() {
        std::thread::sleep(Duration::from_secs(1));
        0
    } else {
        wait_for(&comp, &mut p, 20, "the residents in the dock", |c| {
            // nothing pinned: one icon per resident, then the line (11 px with the gap after it) and the trash
            let width = |icon: i32| 2 * GROWS.0 + 28 + (resident_count as i32 + 1) * (icon + 10) - 10 + 11;
            layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == width(d.size.1 - GROWS.1 - 24))
        });
        layer(&comp.layers(), "yggdrasil-dock").unwrap().size.0
    };

    let stop = AtomicBool::new(false);
    let waits = Mutex::new(Waits::default());
    let pauses = Mutex::new(vec![]);
    let asked = Mutex::new(None);
    let mut wc = comp.connect();
    let mut rng = Rng::new(87);
    let warmup = 3;
    let mut base = None;
    let mut last = None;
    let mut windows = 0;
    std::thread::scope(|s| {
        // a failing round ends the watchers too (the scope waits for them)
        let _stop = Raise(&stop);
        s.spawn(|| heartbeat(hb, beat, &stop, &waits));
        s.spawn(|| prober(&comp, &stop, &waits, &asked));
        s.spawn(|| watch_machine(&stop, &pauses));
        s.spawn(|| sample_stalls(pid, &stop, &asked));
        for round in 1..=warmup + rounds {
            let started = Instant::now();
            let done = AtomicBool::new(false);
            let mut wr = Rng::new(rng.next());
            let mut xr = Rng::new(rng.next());
            let mut ir = Rng::new(rng.next());
            std::thread::scope(|r| {
                let _done = Raise(&done);
                let hurried = r.spawn(|| hurry(&comp, resident_count, &mut ir, &done, &waits));
                let xs = match (&x, display.as_deref()) {
                    (Some((xc, root)), Some(d)) => {
                        let (root, xr) = (*root, &mut xr);
                        Some(r.spawn(move || x11_round(xc, root, d, xr)))
                    }
                    _ => None,
                };
                wayland_round(&mut wc, &comp.wayland, &mut wr);
                if let Some(h) = xs {
                    let asked = h.join().expect("the X11 windows");
                    waits.lock().unwrap().x11_closes += asked;
                }
                done.store(true, Ordering::SeqCst);
                hurried.join().expect("the dock and Alt+Tab");
            });
            windows += WAYLAND_PER_ROUND + if x.is_some() { X11_PER_ROUND } else { 0 };
            let churned = started.elapsed();
            // settled: every churned window gone, the dock back at its size (the panel caught up), the animations over
            comp.wait(10, "only the residents left", |c| c.windows().len() == resident_count);
            wait_for(&comp, &mut p, 10, "the dock back at its size", |c| {
                (windows_layout() || layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == dock_width)) && !list_open(c)
            });
            std::thread::sleep(Duration::from_millis(1000));
            assert!(p.running(), "the panel ended in round {round}: {}", p.log());
            let [m, pm] = settled_mem([pid, p.child.id()]);
            if round == warmup {
                println!("churn: after the warm-up ({warmup} rounds, {windows} windows): {}; the panel {}", m.told(), pm.told());
                let w = waits.lock().unwrap();
                println!("churn: (warm-up: longest control request {:?}, longest frame gap {:?})", w.ctl.0, w.frame.0);
                drop(w);
                waits.lock().unwrap().reset(1);
                base = Some((m, pm));
            } else if let Some((b, pb)) = base {
                println!(
                    "churn: round {}: churned {:.1} s; {} kB resident ({:+}), {} files ({:+}), {} mappings ({:+}); the panel {} kB ({:+})",
                    round - warmup,
                    churned.as_secs_f64(),
                    m.rss,
                    m.rss as i64 - b.rss as i64,
                    m.files,
                    m.files as i64 - b.files as i64,
                    m.maps,
                    m.maps as i64 - b.maps as i64,
                    pm.rss,
                    pm.rss as i64 - pb.rss as i64
                );
                last = Some((m, pm));
                waits.lock().unwrap().round = round + 1 - warmup;
            }
        }
        stop.store(true, Ordering::SeqCst);
    });

    let (base, pbase) = base.unwrap();
    let (end, pend) = last.unwrap();
    let w = waits.into_inner().unwrap();
    println!("churn: after {rounds} more rounds ({windows} windows in all): {}; the panel {}", end.told(), pend.told());
    println!(
        "churn: growth {:+} kB resident (allowed {RSS_MARGIN_KB}), {:+} files (allowed {FILES_MARGIN}), {:+} mappings (allowed {MAPS_MARGIN})",
        end.rss as i64 - base.rss as i64,
        end.files as i64 - base.files as i64,
        end.maps as i64 - base.maps as i64
    );
    println!(
        "churn: the panel's growth {:+} kB resident (allowed {PANEL_RSS_MARGIN_KB}), {:+} files, {:+} mappings",
        pend.rss as i64 - pbase.rss as i64,
        pend.files as i64 - pbase.files as i64,
        pend.maps as i64 - pbase.maps as i64
    );
    let pauses = pauses.into_inner().unwrap();
    let (own_ctl, own_frame) = w.own(&pauses);
    println!(
        "churn: the machine itself stood still {} times, {:?} in all, the longest {:?}",
        pauses.len(),
        pauses.iter().map(|(a, b)| *b - *a).sum::<Duration>(),
        pauses.iter().map(|(a, b)| *b - *a).max().unwrap_or_default()
    );
    println!(
        "churn: longest wait for a control request {:?} in round {} ({} requests); the compositor's own {:?} in round {} (allowed {STALL:?})",
        w.ctl.0, w.ctl.1, w.ctl_n, own_ctl.0, own_ctl.1
    );
    println!(
        "churn: longest gap between frames {:?} in round {} ({} frames); the compositor's own {:?} in round {} (allowed {FRAME_GAP:?})",
        w.frame.0, w.frame.1, w.frames, own_frame.0, own_frame.1
    );
    println!("churn: X11 windows asked to close by a click on their close button: {}", w.x11_closes);
    println!(
        "churn: the dock's window list showed {:?} to {:?} after resting on an icon, {} times ({} of them on a minimized \
         resident, brought back after); {} times not (allowed none, and {LIST_WAIT:?}); {} rests given up while the dock kept moving",
        w.list_min.unwrap_or_default(),
        w.list.0,
        w.lists,
        w.lists_minimized,
        w.lists_missed,
        w.lists_moving
    );
    assert!(p.running(), "the panel ended: {}", p.log());
    assert!(end.rss <= base.rss + RSS_MARGIN_KB, "the compositor grew by {} kB over {rounds} rounds", end.rss - base.rss);
    assert!(end.files <= base.files + FILES_MARGIN, "the compositor holds {} more files open", end.files - base.files);
    assert!(end.maps <= base.maps + MAPS_MARGIN, "the compositor holds {} more mappings", end.maps - base.maps);
    assert!(pend.rss <= pbase.rss + PANEL_RSS_MARGIN_KB, "the panel grew by {} kB over {rounds} rounds", pend.rss - pbase.rss);
    assert!(pend.files <= pbase.files + FILES_MARGIN, "the panel holds {} more files open", pend.files - pbase.files);
    assert!(pend.maps <= pbase.maps + MAPS_MARGIN, "the panel holds {} more mappings", pend.maps - pbase.maps);
    assert!(own_ctl.0 <= STALL, "a control request waited {:?} more than the machine stood still (round {})", own_ctl.0, own_ctl.1);
    assert!(own_frame.0 <= FRAME_GAP, "a frame came {:?} late, more than the machine stood still (round {})", own_frame.0, own_frame.1);
    assert!(w.lists_missed == 0 && w.list.0 <= LIST_WAIT, "the dock's window list took {:?} (round {})", w.list.0, w.list.1);
}
