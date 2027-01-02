//! What the headless tests share: the compositor started in a private folder (never the running desktop's), a small Wayland
//! client that speaks the protocols Yggdrasil's programs use, screenshots, and a time limit for every test.
//!
//! Nothing here opens a screen, a GPU or an input device: the compositor draws in memory (pixman), and keys and the pointer are
//! made inside it through its control socket. Every process started here dies with the test (PR_SET_PDEATHSIG), and a test that
//! runs past its limit ends the whole test program, so a hang never outlives CI's step.
#![allow(dead_code)] // each test file uses its own part

pub mod dnd;
pub mod guest;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wayland_client::backend::{protocol::ProtocolError, ObjectId};
use wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_callback, wl_callback::WlCallback, wl_compositor::WlCompositor, wl_keyboard, wl_keyboard::WlKeyboard,
    wl_output, wl_output::WlOutput, wl_pointer, wl_pointer::WlPointer, wl_registry::WlRegistry, wl_seat, wl_seat::WlSeat, wl_shm,
    wl_shm::WlShm, wl_shm_pool::WlShmPool, wl_surface::WlSurface, wl_touch, wl_touch::WlTouch,
};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1, ext_foreign_toplevel_list_v1,
    ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1,
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1, ext_idle_notification_v1::ExtIdleNotificationV1, ext_idle_notifier_v1::ExtIdleNotifierV1,
};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1, ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1,
    ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1,
    ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1, ext_session_lock_surface_v1,
    ext_session_lock_surface_v1::ExtSessionLockSurfaceV1, ext_session_lock_v1, ext_session_lock_v1::ExtSessionLockV1,
};
use wayland_protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1, ext_workspace_group_handle_v1::ExtWorkspaceGroupHandleV1, ext_workspace_handle_v1,
    ext_workspace_handle_v1::ExtWorkspaceHandleV1, ext_workspace_manager_v1, ext_workspace_manager_v1::ExtWorkspaceManagerV1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1, wp_fractional_scale_v1::WpFractionalScaleV1,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface, xdg_surface::XdgSurface, xdg_toplevel, xdg_toplevel::XdgToplevel, xdg_wm_base, xdg_wm_base::XdgWmBase,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1, zxdg_output_v1::ZxdgOutputV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::ZwlrLayerShellV1, zwlr_layer_surface_v1, zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1, zwlr_output_configuration_v1,
    zwlr_output_configuration_v1::ZwlrOutputConfigurationV1, zwlr_output_head_v1, zwlr_output_head_v1::ZwlrOutputHeadV1,
    zwlr_output_manager_v1, zwlr_output_manager_v1::ZwlrOutputManagerV1, zwlr_output_mode_v1, zwlr_output_mode_v1::ZwlrOutputModeV1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1, zwlr_output_power_v1::ZwlrOutputPowerV1,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

pub use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
pub use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity};

// ------------------------------------------------------------------ time limits and children

/// Ends the whole test program when a test runs past its limit (its children die with it). Dropped at the end of the test.
pub struct Limit(Arc<AtomicBool>);

pub fn limit(secs: u64, name: &'static str) -> Limit {
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if d.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("test {name}: still running after {secs} s, ending the test program");
        std::process::exit(124);
    });
    Limit(done)
}

impl Drop for Limit {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A child that is killed when the thread that started it ends (the test), even if the test panics or is cut off.
pub fn dies_with_test(cmd: &mut Command) -> &mut Command {
    // SAFETY: prctl is async-signal-safe and touches nothing of the parent
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        })
    }
}

/// The variables that lead to the running desktop: never passed on.
pub const DESKTOP_VARS: &[&str] = &[
    "WAYLAND_DISPLAY",
    "WAYLAND_SOCKET",
    "DISPLAY",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "YGGDRASIL_COMPOSITOR_CTL",
];

// ------------------------------------------------------------------ the compositor

pub struct Compositor {
    pub child: Child,
    pub dir: PathBuf,
    pub wayland: PathBuf,
    pub ctl: PathBuf,
    /// what it printed (both streams), for a failing test to show
    pub log: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Compositor {
    /// Start `yggdrasil-compositor --headless ARGS` in a folder of its own (short: a socket path must fit in 108 bytes).
    pub fn start(args: &[&str]) -> Compositor {
        Compositor::start_with(args, |_| {})
    }

    /// The same, with `setup` run on the test's folder first (its `home` holds the compositor's config: home/.config/yggdrasil).
    pub fn start_with(args: &[&str], setup: impl FnOnce(&Path)) -> Compositor {
        Compositor::start_env(args, &[], setup)
    }

    /// The same, with variables of the test's own for the compositor (PATH: the programs its shortcuts find).
    ///
    /// Every test's compositor starts with "reduce motion" on (panel.conf, as Settings writes it), so windows show at once and
    /// screenshots need no waiting; the animation tests (tests/look.rs) remove that line in `setup`.
    pub fn start_env(args: &[&str], env: &[(&str, &str)], setup: impl FnOnce(&Path)) -> Compositor {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("ygg-hl-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir_all(dir.join("home/.config/yggdrasil")).unwrap();
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\n").unwrap();
        setup(&dir);
        // YGGDRASIL_COMPOSITOR: another build of it (tests/apps-podman.sh runs the tests in a container)
        let bin = std::env::var_os("YGGDRASIL_COMPOSITOR")
            .map(PathBuf::from)
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_yggdrasil-compositor").into());
        let mut cmd = Command::new(bin);
        cmd.arg("--headless").args(args);
        for v in DESKTOP_VARS {
            cmd.env_remove(v);
        }
        // the system's keyboard files (keymap.rs) are the test's own (home/../etc): none unless a test writes them
        cmd.env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("HOME", dir.join("home"))
            .env("YGGDRASIL_COMPOSITOR_ETC", dir.join("etc"))
            .env("YGGDRASIL_COMPOSITOR_XWAYLAND", "0")
            .envs(env.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = dies_with_test(&mut cmd).spawn().expect("start the compositor");
        let log = Arc::new(std::sync::Mutex::new(vec![]));
        let l2 = log.clone();
        let err = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                l2.lock().unwrap().push(line);
            }
        });
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let (mut wayland, mut ctl) = (None, None);
        while wayland.is_none() || ctl.is_none() {
            let line = lines.next().expect("the compositor ended before it was ready").unwrap();
            // every line is kept, these too (DISPLAY=:n comes among them: XWayland's display is bound at the start)
            log.lock().unwrap().push(line.clone());
            if let Some(v) = line.strip_prefix("WAYLAND_DISPLAY=") {
                wayland = Some(dir.join("run").join(v));
            } else if let Some(v) = line.strip_prefix("YGGDRASIL_COMPOSITOR_CTL=") {
                ctl = Some(PathBuf::from(v));
            }
        }
        // keep reading what it prints, so it never blocks on a full pipe
        let l3 = log.clone();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                l3.lock().unwrap().push(line);
            }
        });
        Compositor { child, dir, wayland: wayland.unwrap(), ctl: ctl.unwrap(), log }
    }

    /// One command on the control socket: the lines before "ok", or the error.
    pub fn ctl(&self, cmd: &str) -> Result<Vec<String>, String> {
        let mut s = UnixStream::connect(&self.ctl).map_err(|e| format!("the control socket: {e}"))?;
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        s.write_all(format!("{cmd}\n").as_bytes()).map_err(|e| e.to_string())?;
        let mut lines: Vec<String> = BufReader::new(s).lines().map_while(Result::ok).collect();
        match lines.pop().as_deref() {
            Some("ok") => Ok(lines),
            Some(e) => Err(e.to_string()),
            None => Err("no answer".into()),
        }
    }

    /// A command that must succeed. (An X11 window is listed a moment before XWayland has given it its surface.)
    pub fn must(&self, cmd: &str) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.ctl(cmd) {
                Ok(lines) => return lines,
                Err(e) if e.ends_with("has no surface yet") && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("{cmd}: {e}"),
            }
        }
    }

    pub fn connect(&self) -> Client {
        Client::connect(&self.wayland)
    }

    /// The windows as the control socket lists them.
    pub fn windows(&self) -> Vec<WinInfo> {
        self.must("windows").iter().map(|l| WinInfo::parse(l)).collect()
    }

    pub fn window(&self, app_id: &str) -> Option<WinInfo> {
        self.windows().into_iter().find(|w| w.app_id == app_id)
    }

    pub fn layers(&self) -> Vec<LayerInfo> {
        self.must("layers").iter().map(|l| LayerInfo::parse(l)).collect()
    }

    pub fn focus(&self) -> String {
        self.must("focus").join("\n")
    }

    /// The commits of the full screen windows on an output so far (the `frames` command's "game NAME N"): under variable
    /// refresh on the hardware backend only these start a refresh of the screen (udev.rs, `vrr_flip`).
    pub fn game_commits(&self, output: &str) -> u64 {
        let prefix = format!("game {output} ");
        let lines = self.must("frames");
        lines.iter().find_map(|l| l.strip_prefix(&prefix)).unwrap_or_else(|| panic!("no {prefix}line in {lines:?}")).parse().unwrap()
    }

    /// Wait (up to `secs`) until `done` holds for the compositor; `what` names it in the failure.
    pub fn wait(&self, secs: u64, what: &str, done: impl Fn(&Compositor) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done(self) {
            if Instant::now() > deadline {
                panic!(
                    "timed out waiting for {what}\nwindows: {:?}\nlayers: {:?}\nfocus: {}\ncompositor log (end):\n{}",
                    self.ctl("windows"),
                    self.ctl("layers"),
                    self.focus(),
                    self.log_tail(30)
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn log_tail(&self, n: usize) -> String {
        let l = self.log.lock().unwrap();
        l[l.len().saturating_sub(n)..].join("\n")
    }

    /// How many lines the log has now (each is read a moment after it is written), and whether one since the first `from` holds this.
    pub fn log_len(&self) -> usize {
        std::thread::sleep(Duration::from_millis(50));
        self.log.lock().unwrap().len()
    }

    pub fn logged(&self, from: usize, what: &str) -> bool {
        self.log.lock().unwrap()[from..].iter().any(|l| l.contains(what))
    }

    pub fn screenshot(&self, output: &str) -> Picture {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = self.dir.join(format!("shot-{}.png", N.fetch_add(1, Ordering::SeqCst)));
        self.must(&format!("screenshot {output} {}", path.display()));
        Picture::load(&path)
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        let _ = self.ctl("quit");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Does this while a program stands still, as on a computer that is too busy for it: it comes to all of it at once.
pub fn while_stopped(pid: u32, what: impl FnOnce()) {
    // SAFETY: signals to a program the test started
    unsafe { libc::kill(pid as i32, libc::SIGSTOP) };
    // (it stops a moment after the signal; its state comes after its name, which is in brackets)
    while !std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap().contains(") T ") {
        std::thread::sleep(Duration::from_millis(1));
    }
    what();
    unsafe { libc::kill(pid as i32, libc::SIGCONT) };
}

// ------------------------------------------------------------------ X11 programs

/// Whether XWayland is installed: the X11 tests are skipped where it is not.
pub fn xwayland_installed() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("Xwayland").is_file()))
}

/// The compositor's Xwayland process, if one runs.
pub fn xwayland_of(comp: &Compositor) -> Option<u32> {
    let parent = comp.child.id().to_string();
    std::fs::read_dir("/proc").ok()?.filter_map(Result::ok).find_map(|e| {
        let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
        // pid (comm) state ppid ...
        let (head, rest) = stat.rsplit_once(')')?;
        let comm = head.split_once('(')?.1;
        let ppid = rest.split_whitespace().nth(1)?;
        (comm == "Xwayland" && ppid == parent && !rest.trim_start().starts_with('Z'))
            .then(|| e.file_name().to_string_lossy().parse().ok())?
    })
}

/// Has input waited for the X server as long as it may, since the compositor's log had `from` lines (`YGGDRASIL_COMPOSITOR_DEBUG`
/// set)? This computer has too much to do then for a test to say where it lands.
pub fn waited_out(comp: &Compositor, from: usize) -> bool {
    // (the log is read a moment after it is written)
    std::thread::sleep(Duration::from_millis(50));
    comp.logged(from, "input waited 100ms ")
}

/// The compositor with XWayland, on the screens of `args` and with `setup` run on the test's folder first, and the X display
/// it printed.
pub fn with_xwayland_on(args: &[&str], setup: impl FnOnce(&Path)) -> (Compositor, String) {
    with_xwayland_env(args, &[], setup)
}

/// As `with_xwayland_on`, with more environment for the compositor (YGGDRASIL_COMPOSITOR_DEBUG=1 puts XWayland's own messages
/// and the compositor's debug lines in its log, for a failure's report).
pub fn with_xwayland_env(args: &[&str], env: &[(&str, &str)], setup: impl FnOnce(&Path)) -> (Compositor, String) {
    let mut all = vec![("YGGDRASIL_COMPOSITOR_XWAYLAND", "1")];
    all.extend_from_slice(env);
    let comp = Compositor::start_env(args, &all, setup);
    let start = Instant::now();
    loop {
        let found = comp.log.lock().unwrap().iter().find_map(|l| l.strip_prefix("DISPLAY=").map(str::to_string));
        if let Some(d) = found {
            return (comp, d);
        }
        assert!(start.elapsed() < Duration::from_secs(20), "XWayland did not start: {}", comp.log_tail(20));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A screen's counts from `frames`: (passes that drew it, frames with a change, flips).
pub fn counts(comp: &Compositor, name: &str) -> (u64, u64, u64) {
    let lines = comp.must("frames");
    let line = lines.iter().find(|l| l.starts_with(&format!("output {name} "))).unwrap_or_else(|| panic!("{name} in {lines:?}"));
    let n = |key: &str| line.split(' ').find_map(|w| w.strip_prefix(key)).unwrap().parse().unwrap();
    (n("passes="), n("drawn="), n("flips="))
}

/// Wait until nothing is drawn any more on any screen (150 ms with no pass).
pub fn settle(comp: &Compositor) {
    let passes = |comp: &Compositor| comp.must("frames")[1].clone();
    let mut last = passes(comp);
    loop {
        std::thread::sleep(Duration::from_millis(150));
        let now = passes(comp);
        if now == last {
            return;
        }
        last = now;
    }
}

/// Every screen shows what there is to see now: once at rest, drawn again, none of them changes. (A screenshot draws them all.)
pub fn nothing_is_old(comp: &Compositor, what: &str) {
    settle(comp);
    let drawn = || -> Vec<String> {
        let changed = |l: String| Some(format!("{} {}", l.split(' ').nth(1)?, l.split(' ').find(|w| w.starts_with("drawn="))?));
        comp.must("frames").into_iter().filter(|l| l.starts_with("output ")).filter_map(changed).collect()
    };
    let before = drawn();
    comp.screenshot("HEADLESS-1");
    assert_eq!(drawn(), before, "{what}: a screen showed an old picture (its changes counted before and after it was drawn again)");
}

/// A line of `windows`: app id, title, place, size, workspace (1-based), states.
#[derive(Debug, Clone)]
pub struct WinInfo {
    pub app_id: String,
    pub title: String,
    pub at: (i32, i32),
    pub size: (i32, i32),
    pub workspace: u32,
    pub states: Vec<String>,
}

impl WinInfo {
    fn parse(l: &str) -> WinInfo {
        let p: Vec<&str> = l.split('\t').collect();
        assert_eq!(p.len(), 6, "a windows line: {l:?}");
        WinInfo {
            app_id: p[0].into(),
            title: p[1].into(),
            at: pair(p[2], ','),
            size: pair(p[3], 'x'),
            workspace: p[4].parse().unwrap(),
            states: p[5].split(',').map(String::from).collect(),
        }
    }
    pub fn has(&self, state: &str) -> bool {
        self.states.iter().any(|s| s == state)
    }
    pub fn rect(&self) -> (i32, i32, i32, i32) {
        (self.at.0, self.at.1, self.size.0, self.size.1)
    }
}

/// A line of `layers`: output, namespace, layer, place, size.
#[derive(Debug, Clone)]
pub struct LayerInfo {
    pub output: String,
    pub namespace: String,
    pub layer: String,
    pub at: (i32, i32),
    pub size: (i32, i32),
    /// none, exclusive or on-demand
    pub keyboard: String,
}

impl LayerInfo {
    fn parse(l: &str) -> LayerInfo {
        let p: Vec<&str> = l.split('\t').collect();
        assert_eq!(p.len(), 6, "a layers line: {l:?}");
        LayerInfo {
            output: p[0].into(),
            namespace: p[1].into(),
            layer: p[2].into(),
            at: pair(p[3], ','),
            size: pair(p[4], 'x'),
            keyboard: p[5].into(),
        }
    }
}

/// "x,y" and "wxh" from the control socket's lists.
pub fn pair(s: &str, sep: char) -> (i32, i32) {
    let (a, b) = s.split_once(sep).unwrap_or_else(|| panic!("{s:?} is not a pair"));
    (a.parse().unwrap(), b.parse().unwrap())
}

// ------------------------------------------------------------------ the client

#[derive(Default, Debug, Clone)]
pub struct Out {
    pub name: String,
    pub mode: (i32, i32),
    pub scale: i32,
    pub logical: (i32, i32),
    pub position: (i32, i32),
}

/// One xdg toplevel's side of things.
#[derive(Default, Debug, Clone)]
pub struct Win {
    pub configured: bool,
    /// the last configure's size (0, 0: the client chooses)
    pub size: (i32, i32),
    /// the last configure's states (xdg_toplevel::State values)
    pub states: Vec<u32>,
    pub close_asked: bool,
    /// the last xdg_toplevel.configure_bounds (0, 0: none sent)
    pub bounds: (i32, i32),
}

/// One screen copy's side of things (wlr-screencopy).
#[derive(Default, Debug, Clone)]
pub struct CopyState {
    /// format, width, height, stride
    pub buffer: Option<(u32, u32, u32, u32)>,
    pub buffer_done: bool,
    pub damage: Vec<(u32, u32, u32, u32)>,
    pub ready: bool,
    pub failed: bool,
}

#[derive(Default)]
pub struct State {
    pub outputs: Vec<Out>,
    /// the seat's capabilities (wl_seat's bits: 1 pointer, 2 keyboard, 4 touch)
    pub seat_caps: u32,
    /// wl_touch's events: ("down", id, x, y) on the surface, ("motion", ...), ("up", id, 0, 0), ("frame", ...)
    pub touches: Vec<(&'static str, i32, f64, f64)>,
    /// the serial of the last finger down (a move, a resize or a drag made with that finger names it)
    pub touch_serial: u32,
    /// every layer surface's configures (width, height), each acked, in the order the surfaces were made
    pub layer_sizes: Vec<(u32, u32)>,
    pub layer_configures: HashMap<usize, Vec<(u32, u32)>>,
    pub layer_closed: bool,
    pub wins: Vec<Win>,
    /// the last toplevel's first configure arrived, and its size (kept for the older tests)
    pub toplevel_configured: bool,
    pub toplevel_size: (i32, i32),
    /// what the fractional scale object said last (in 120ths)
    pub preferred_scale: Option<u32>,
    pub closed: bool,
    /// the surface the keyboard is on (wl_keyboard enter/leave), and the keys pressed while there: (surface, kernel code)
    pub kb_focus: Option<ObjectId>,
    pub keys: Vec<(ObjectId, u32)>,
    /// every wl_keyboard event but the keymap and the repeat, in the order they came
    pub kb_log: Vec<KbEvent>,
    pub keymap: bool,
    /// frame callbacks answered (wl_callback done), per window index (`Client::frame` asks for one)
    pub frames: HashMap<usize, u32>,
    /// the colour matrix managers told they are blocked (hyprland-ctm-control-v1), by the number they were bound with
    pub ctm_blocked: Vec<usize>,
    /// relative motion told (zwp-relative-pointer-v1): (dx, dy, dx without acceleration, dy without)
    pub relative: Vec<(f64, f64, f64, f64)>,
    /// gestures on a touchpad (zwp-pointer-gestures-v1), the movements of one put together: "swipe-begin 3", "swipe 0,-200", ...
    pub gestures: Vec<String>,
    pub swiped: (f64, f64),
    /// a pointer lock's or confinement's events, in order: "locked", "unlocked", "confined", "unconfined"
    pub held: Vec<&'static str>,
    /// the last keymap's text (xkb's), and how many keymaps came
    pub keymap_text: String,
    pub keymaps: usize,
    pub pointer_on: Option<ObjectId>,
    /// the serial of the last pointer enter (a cursor surface is set with it)
    pub pointer_serial: u32,
    /// the serial of the last button press (a drag is started with it)
    pub button_serial: u32,
    /// where the pointer is on the surface it is on (enter and motion), the buttons pressed, those let go, and the scrolls
    /// (axis, value)
    pub pointer_at: (f64, f64),
    pub buttons: Vec<u32>,
    pub released: Vec<u32>,
    pub axis: Vec<(u32, f64)>,
    /// the keyboard's repeat (rate, delay) each time it was told, in order: the last one is in force
    pub repeats: Vec<(i32, i32)>,
    /// the keyboard's locked modifiers (xkb's mask: Num Lock is Mod2, 16) as last told
    pub locked_mods: u32,
    /// ext-session-lock
    pub locked: bool,
    pub lock_finished: bool,
    pub lock_sizes: HashMap<usize, (u32, u32)>,
    /// wlr-screencopy
    pub copies: Vec<CopyState>,
    /// wlr-output-power: the last mode per control (0 off, 1 on), and failures
    pub power: HashMap<usize, u32>,
    /// ext-idle-notify: idled and resumed events, per notification
    pub idled: HashMap<usize, u32>,
    pub resumed: HashMap<usize, u32>,
    /// wlr-output-management
    pub mgmt: Mgmt,
    /// ext-foreign-toplevel-list: the windows as listed, in the order they came
    pub listed: Vec<Listed>,
    pub list_finished: bool,
    /// ext-image-copy-capture: each session's side (a session's frames report to it too)
    pub caps: Vec<CapState>,
    /// ext-workspace: the workspaces as told, the group's capabilities and the screens it entered, and the dones
    pub ws: Vec<Ws>,
    pub ws_group_caps: Option<u32>,
    /// the workspace group (to ask it for a new workspace)
    pub ws_group: Option<ExtWorkspaceGroupHandleV1>,
    /// workspaces the compositor said were removed
    pub ws_removed: usize,
    pub ws_group_outputs: usize,
    pub ws_done: usize,
    /// tablet-v2 (tests/tablet.rs): every tool's events in the order they came, each with the tool's type first ("pen
    /// proximity_in", "eraser pressure 32767", "pen frame"), the tools' types as told, and the last proximity_in's serial
    pub pen: Vec<String>,
    pub pen_types: HashMap<ObjectId, String>,
    /// the surface a pen is on
    pub pen_on: Option<ObjectId>,
    pub pen_serial: u32,
    /// the serial of the pen's last tip down (a move made with the tip names it)
    pub pen_down_serial: u32,
}

/// A wl_keyboard event: enter (the surface, the keys held, kernel codes), leave, a key (the surface with the keyboard, the
/// kernel code, pressed or let go), the modifiers (xkb's depressed mask: Alt is Mod1, 8, in the compositor's keymap).
#[derive(Debug, Clone, PartialEq)]
pub enum KbEvent {
    Enter(ObjectId, Vec<u32>),
    Leave(ObjectId),
    Key(Option<ObjectId>, u32, bool),
    Mods(u32),
}

/// One workspace as ext-workspace tells it.
#[derive(Debug, Clone)]
pub struct Ws {
    pub handle: ExtWorkspaceHandleV1,
    pub id: String,
    pub name: String,
    pub coordinates: Vec<u8>,
    pub active: bool,
    pub can_activate: bool,
    pub in_group: bool,
}

/// One window as ext-foreign-toplevel-list tells it.
#[derive(Debug, Clone)]
pub struct Listed {
    pub handle: ExtForeignToplevelHandleV1,
    pub title: String,
    pub app_id: String,
    pub identifier: String,
    /// how many `done` events came
    pub done: u32,
    pub closed: bool,
}

/// One ext-image-copy-capture session's side of things, and its frame's.
#[derive(Default, Debug, Clone)]
pub struct CapState {
    pub size: Option<(u32, u32)>,
    pub formats: Vec<u32>,
    pub done: u32,
    pub stopped: bool,
    pub ready: bool,
    pub failed: Option<u32>,
    pub damage: Vec<(i32, i32, i32, i32)>,
    pub transform: Option<u32>,
}

/// A frame on its way: its buffer's memory is read back when it is ready.
pub struct CopyFrame {
    pub frame: ExtImageCopyCaptureFrameV1,
    pub index: usize,
    file: File,
    size: (u32, u32),
    buffer: WlBuffer,
}

/// A head as wlr-output-management tells it.
#[derive(Debug, Clone)]
pub struct HeadInfo {
    pub head: ZwlrOutputHeadV1,
    pub name: String,
    pub enabled: bool,
    pub current: Option<ObjectId>,
    pub at: (i32, i32),
    pub scale: f64,
    /// wl_output's number for its turn
    pub transform: u32,
    pub finished: bool,
}

/// A mode of a head: its size, refresh (mHz), preferred, gone.
#[derive(Debug, Clone, Default)]
pub struct ModeInfo {
    pub head: Option<ObjectId>,
    pub size: (i32, i32),
    pub refresh: i32,
    pub preferred: bool,
    pub finished: bool,
}

#[derive(Debug, Default)]
pub struct Mgmt {
    pub heads: Vec<HeadInfo>,
    pub modes: HashMap<ObjectId, (ZwlrOutputModeV1, ModeInfo)>,
    /// the last `done`'s serial, and how many came
    pub serial: Option<u32>,
    pub dones: usize,
    /// each configuration's answer: "succeeded", "failed" or "cancelled"
    pub answers: HashMap<usize, &'static str>,
}

impl Mgmt {
    pub fn head(&self, name: &str) -> &HeadInfo {
        self.heads.iter().find(|h| h.name == name && !h.finished).unwrap_or_else(|| panic!("no head {name}: {:?}", self.heads))
    }

    /// A head's modes that are still there: (size, refresh, preferred) and the object.
    pub fn modes_of(&self, name: &str) -> Vec<((i32, i32), i32, bool, ZwlrOutputModeV1)> {
        let id = self.head(name).head.id();
        self.modes
            .values()
            .filter(|(_, m)| m.head.as_ref() == Some(&id) && !m.finished)
            .map(|(o, m)| (m.size, m.refresh, m.preferred, o.clone()))
            .collect()
    }

    /// The size of a head's mode now.
    pub fn current_size(&self, name: &str) -> Option<(i32, i32)> {
        let c = self.head(name).current.clone()?;
        self.modes.get(&c).map(|(_, m)| m.size)
    }
}

pub struct Client {
    pub conn: Connection,
    pub queue: EventQueue<State>,
    pub qh: QueueHandle<State>,
    pub state: State,
    pub globals: GlobalList,
    pub compositor: WlCompositor,
    pub shm: WlShm,
    pub layer_shell: ZwlrLayerShellV1,
    pub wm_base: XdgWmBase,
    pub fractional: WpFractionalScaleManagerV1,
    pub wl_outputs: Vec<WlOutput>,
    pub seat: WlSeat,
    pub dir: PathBuf,
}

/// A window of the test's own: an xdg toplevel with one colour.
pub struct Window {
    pub index: usize,
    pub surface: WlSurface,
    pub xdg: XdgSurface,
    pub toplevel: XdgToplevel,
}

pub struct LayerSurf {
    pub index: usize,
    pub surface: WlSurface,
    pub layer: ZwlrLayerSurfaceV1,
}

impl Client {
    pub fn connect(socket: &Path) -> Client {
        let conn = Connection::from_socket(UnixStream::connect(socket).expect("the Wayland socket")).unwrap();
        let (globals, queue) = registry_queue_init::<State>(&conn).unwrap();
        let qh = queue.handle();
        let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
        let shm: WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
        // (a sandboxed program is not offered it: guests.rs, security.rs)
        let layer_shell: ZwlrLayerShellV1 =
            globals.bind(&qh, 1..=4, ()).unwrap_or_else(|_| ZwlrLayerShellV1::inert(conn.backend().downgrade()));
        let wm_base: XdgWmBase = globals.bind(&qh, 1..=5, ()).expect("xdg-shell");
        let fractional: WpFractionalScaleManagerV1 = globals.bind(&qh, 1..=1, ()).expect("fractional scale");
        let xdg_mgr: ZxdgOutputManagerV1 = globals.bind(&qh, 1..=3, ()).expect("xdg-output");
        let seat: WlSeat = globals.bind(&qh, 1..=7, ()).expect("wl_seat");
        let mut state = State::default();
        let mut wl_outputs = vec![];
        for g in globals.contents().clone_list().into_iter().filter(|g| g.interface == "wl_output") {
            let i = state.outputs.len();
            state.outputs.push(Out::default());
            let o: WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, i);
            xdg_mgr.get_xdg_output(&o, &qh, i);
            wl_outputs.push(o);
        }
        let dir = socket.parent().unwrap().to_path_buf();
        let mut c = Client { conn, queue, qh, state, globals, compositor, shm, layer_shell, wm_base, fractional, wl_outputs, seat, dir };
        c.roundtrip();
        c.roundtrip();
        c
    }

    pub fn roundtrip(&mut self) {
        self.queue.roundtrip(&mut self.state).expect("roundtrip");
    }

    /// Round trips until `done` holds (or 10 s pass).
    pub fn until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(&self.state) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The protocol error this client is ended with (5 s at most). Nothing is written while it waits (YGG-467): the compositor
    /// closes the connection after the error, and a request written then (a roundtrip's sync) fails before the error is read.
    /// The reads never wait by themselves (blocking_dispatch would, for ever, when no error comes).
    pub fn protocol_error(&mut self, what: &str) -> ProtocolError {
        let _ = self.conn.flush();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(e) = self.conn.protocol_error() {
                return e;
            }
            assert!(Instant::now() < deadline, "no protocol error for {what}");
            self.read();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Takes what has come for this client, and neither writes anything nor waits.
    pub fn read(&mut self) {
        if let Some(guard) = self.conn.prepare_read() {
            let _ = guard.read();
        }
        let _ = self.queue.dispatch_pending(&mut self.state);
    }

    /// Take the touch (once the seat has one; the events land in `state.touches`).
    pub fn touch(&mut self) -> WlTouch {
        let t = self.seat.get_touch(&self.qh, ());
        self.roundtrip();
        t
    }

    /// Take the keyboard and the pointer (the events land in `state`).
    pub fn input(&mut self) -> (WlKeyboard, WlPointer) {
        let k = self.seat.get_keyboard(&self.qh, ());
        let p = self.seat.get_pointer(&self.qh, ());
        self.roundtrip();
        (k, p)
    }

    /// Relative motion for the pointer, as a game asks for it (`state.relative` gets it).
    pub fn relative_motion(&mut self, p: &WlPointer) -> ZwpRelativePointerV1 {
        let m: ZwpRelativePointerManagerV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("zwp-relative-pointer-manager-v1");
        let r = m.get_relative_pointer(p, &self.qh, ());
        self.roundtrip();
        r
    }

    /// The gestures of a touchpad, as a browser asks for them (`state.gestures` gets them).
    pub fn gestures(&mut self, p: &WlPointer) -> (ZwpPointerGestureSwipeV1, ZwpPointerGesturePinchV1, ZwpPointerGestureHoldV1) {
        let m: ZwpPointerGesturesV1 = self.globals.bind(&self.qh, 3..=3, ()).expect("zwp-pointer-gestures-v1");
        let all = (m.get_swipe_gesture(p, &self.qh, ()), m.get_pinch_gesture(p, &self.qh, ()), m.get_hold_gesture(p, &self.qh, ()));
        self.roundtrip();
        all
    }

    /// A lock of the pointer on a window, for as long as it lives (`state.held` gets "locked" and "unlocked").
    pub fn lock_pointer(&mut self, w: &Window, p: &WlPointer) -> ZwpLockedPointerV1 {
        let c: ZwpPointerConstraintsV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("zwp-pointer-constraints-v1");
        let l = c.lock_pointer(&w.surface, p, None, zwp_pointer_constraints_v1::Lifetime::Persistent, &self.qh, ());
        w.surface.commit();
        self.roundtrip();
        l
    }

    /// The pointer kept inside a window, for as long as it lives (`state.held` gets "confined" and "unconfined").
    pub fn confine_pointer(&mut self, w: &Window, p: &WlPointer) -> ZwpConfinedPointerV1 {
        let c: ZwpPointerConstraintsV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("zwp-pointer-constraints-v1");
        let l = c.confine_pointer(&w.surface, p, None, zwp_pointer_constraints_v1::Lifetime::Persistent, &self.qh, ());
        w.surface.commit();
        self.roundtrip();
        l
    }

    /// A buffer of one colour (ARGB), in a file the compositor maps.
    pub fn buffer(&self, w: i32, h: i32, argb: u32) -> WlBuffer {
        let (pool, f) = self.pool(w * h * 4);
        // (copied in ever larger pieces: pixel by pixel took a test that looks at the time most of a refresh on a slow computer)
        (&f).write_all(&argb.to_le_bytes().repeat((w * h) as usize)).unwrap();
        let b = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        b
    }

    /// A shared-memory pool of `size` bytes, and its file.
    pub fn pool(&self, size: i32) -> (WlShmPool, File) {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = self.dir.join(format!("buf-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let f = File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        f.set_len(size as u64).unwrap();
        let _ = std::fs::remove_file(&path);
        let pool = self.shm.create_pool(f.as_fd(), size, &self.qh, ());
        (pool, f)
    }

    /// A bar on the Top layer, anchored to the top, left and right edges (or all four with `height` 0) of the first output.
    pub fn layer(&mut self, height: u32) -> (WlSurface, ZwlrLayerSurfaceV1) {
        let anchor = if height == 0 {
            Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right
        } else {
            Anchor::Top | Anchor::Left | Anchor::Right
        };
        let l = self.layer_with(0, Layer::Top, "test-bar", anchor, (0, height), 0, KeyboardInteractivity::None);
        (l.surface, l.layer)
    }

    /// A layer surface: on output `output`, the layer, namespace, anchor, size, exclusive zone and keyboard wish; returns when it
    /// has its first configure (not yet drawn: see `draw_layer`).
    #[allow(clippy::too_many_arguments)]
    pub fn layer_with(
        &mut self,
        output: usize,
        layer: Layer,
        namespace: &str,
        anchor: Anchor,
        size: (u32, u32),
        zone: i32,
        keyboard: KeyboardInteractivity,
    ) -> LayerSurf {
        let surface = self.compositor.create_surface(&self.qh, ());
        let _fs = self.fractional.get_fractional_scale(&surface, &self.qh, ());
        static N: AtomicUsize = AtomicUsize::new(0);
        let index = N.fetch_add(1, Ordering::SeqCst);
        let ls = self.layer_shell.get_layer_surface(&surface, Some(&self.wl_outputs[output]), layer, namespace.into(), &self.qh, index);
        ls.set_anchor(anchor);
        ls.set_size(size.0, size.1);
        ls.set_exclusive_zone(zone);
        ls.set_keyboard_interactivity(keyboard);
        surface.commit();
        self.until("the layer surface's first configure", |s| s.layer_configures.contains_key(&index));
        LayerSurf { index, surface, layer: ls }
    }

    /// Draw a layer surface in one colour at the size it was given.
    pub fn draw_layer(&mut self, l: &LayerSurf, argb: u32) {
        let (w, h) = *self.state.layer_configures[&l.index].last().unwrap();
        let b = self.buffer(w as i32, h as i32, argb);
        l.surface.attach(Some(&b), 0, 0);
        l.surface.damage_buffer(0, 0, w as i32, h as i32);
        l.surface.commit();
        self.roundtrip();
    }

    /// A window: an xdg toplevel with this app id and title. Returns after its first configure (not yet drawn: see `draw`).
    pub fn window(&mut self, app_id: &str, title: &str) -> Window {
        let index = self.state.wins.len();
        self.state.wins.push(Win::default());
        let surface = self.compositor.create_surface(&self.qh, ());
        let xdg = self.wm_base.get_xdg_surface(&surface, &self.qh, index);
        let toplevel = xdg.get_toplevel(&self.qh, index);
        toplevel.set_app_id(app_id.into());
        toplevel.set_title(title.into());
        surface.commit();
        self.until("the window's first configure", |s| s.wins[index].configured);
        Window { index, surface, xdg, toplevel }
    }

    /// The workspaces as ext-workspace lists them (bound now; `state.ws` follows from here on).
    pub fn workspaces(&mut self) -> ExtWorkspaceManagerV1 {
        let m: ExtWorkspaceManagerV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("ext-workspace");
        self.roundtrip();
        self.roundtrip();
        m
    }

    /// The windows as ext-foreign-toplevel-list lists them (bound now; `state.listed` follows from here on).
    pub fn toplevel_list(&mut self) -> ExtForeignToplevelListV1 {
        let list: ExtForeignToplevelListV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("ext-foreign-toplevel-list");
        self.roundtrip();
        self.roundtrip();
        list
    }

    /// The listed window with this app id (the last one that is not closed).
    pub fn listed(&self, app_id: &str) -> Option<Listed> {
        self.state.listed.iter().rev().find(|l| l.app_id == app_id && !l.closed).cloned()
    }

    /// A capture session for a window of the list (`paint_cursors` off), and its index in `state.caps`.
    pub fn capture_window(&mut self, handle: &ExtForeignToplevelHandleV1) -> (usize, ExtImageCopyCaptureSessionV1) {
        let m: ExtForeignToplevelImageCaptureSourceManagerV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("toplevel capture source");
        let source = m.create_source(handle, &self.qh, ());
        self.session(&source, false)
    }

    /// A capture session for a screen, with the pointer painted in or not.
    pub fn capture_output(&mut self, output: usize, cursors: bool) -> (usize, ExtImageCopyCaptureSessionV1) {
        let m: ExtOutputImageCaptureSourceManagerV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("output capture source");
        let source = m.create_source(&self.wl_outputs[output], &self.qh, ());
        self.session(&source, cursors)
    }

    fn session(&mut self, source: &ExtImageCaptureSourceV1, cursors: bool) -> (usize, ExtImageCopyCaptureSessionV1) {
        let copier: ExtImageCopyCaptureManagerV1 = self.globals.bind(&self.qh, 1..=1, ()).expect("ext-image-copy-capture");
        let index = self.state.caps.len();
        self.state.caps.push(CapState::default());
        let options = if cursors { Options::PaintCursors } else { Options::empty() };
        let session = copier.create_session(source, options, &self.qh, index);
        self.until("the session's buffer constraints or its end", |s| s.caps[index].done > 0 || s.caps[index].stopped);
        (index, session)
    }

    /// Ask for a copy into a buffer of this size and format (wl_shm's number: 0 ARGB8888, 1 XRGB8888).
    pub fn begin_copy(&mut self, index: usize, session: &ExtImageCopyCaptureSessionV1, size: (u32, u32), format: u32) -> CopyFrame {
        let (w, h) = size;
        let (pool, file) = self.pool((w * h * 4) as i32);
        let f = if format == 0 { wl_shm::Format::Argb8888 } else { wl_shm::Format::Xrgb8888 };
        let buffer = pool.create_buffer(0, w as i32, h as i32, (w * 4) as i32, f, &self.qh, ());
        pool.destroy();
        let c = &mut self.state.caps[index];
        (c.ready, c.failed) = (false, None);
        let frame = session.create_frame(&self.qh, index);
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, w as i32, h as i32);
        frame.capture();
        let _ = self.conn.flush();
        CopyFrame { frame, index, file, size, buffer }
    }

    /// Wait (up to `secs`) for a copy: its picture and its bytes (B G R A), or the failure's reason (None: no answer in time).
    pub fn end_copy(&mut self, f: CopyFrame, secs: f64) -> Result<(Picture, Vec<u8>), Option<u32>> {
        let deadline = Instant::now() + Duration::from_secs_f64(secs);
        let i = f.index;
        while !self.state.caps[i].ready && self.state.caps[i].failed.is_none() {
            if Instant::now() > deadline {
                f.frame.destroy();
                f.buffer.destroy();
                self.roundtrip();
                return Err(None);
            }
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(10));
        }
        f.frame.destroy();
        f.buffer.destroy();
        if let Some(r) = self.state.caps[i].failed {
            return Err(Some(r));
        }
        let (w, h) = f.size;
        let mut bytes = vec![0u8; (w * h * 4) as usize];
        use std::os::unix::fs::FileExt;
        f.file.read_exact_at(&mut bytes, 0).unwrap();
        Ok((Picture::from_xrgb(w as usize, h as usize, (w * 4) as usize, &bytes), bytes))
    }

    /// Draw a window in one colour: at the size it was last given, or `size` when it may choose.
    /// Asks for a frame callback on the window's surface, as a program does before it draws again (`state.frames` counts them).
    pub fn frame(&mut self, w: &Window) {
        w.surface.frame(&self.qh, w.index);
        w.surface.commit();
        self.roundtrip();
    }

    /// How many of the window's frame callbacks were answered.
    pub fn frames(&self, w: &Window) -> u32 {
        self.state.frames.get(&w.index).copied().unwrap_or(0)
    }

    /// Draw `w` in `argb` with boxes of other colours on it ((x, y, width, height, argb), in the buffer's pixels), at the size
    /// the compositor gave it, else `size`.
    pub fn draw_marked(&mut self, w: &Window, size: (i32, i32), argb: u32, marks: &[(i32, i32, i32, i32, u32)]) -> (i32, i32) {
        let given = self.state.wins[w.index].size;
        let (bw, bh) = if given.0 > 0 && given.1 > 0 { given } else { size };
        let (pool, f) = self.pool(bw * bh * 4);
        let mut data = Vec::with_capacity((bw * bh * 4) as usize);
        for y in 0..bh {
            for x in 0..bw {
                let c = marks.iter().rev().find(|m| x >= m.0 && x < m.0 + m.2 && y >= m.1 && y < m.1 + m.3).map_or(argb, |m| m.4);
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
        (&f).write_all(&data).unwrap();
        let b = pool.create_buffer(0, bw, bh, bw * 4, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        w.surface.attach(Some(&b), 0, 0);
        w.surface.damage_buffer(0, 0, bw, bh);
        w.surface.commit();
        self.roundtrip();
        (bw, bh)
    }

    pub fn draw(&mut self, w: &Window, size: (i32, i32), argb: u32) -> (i32, i32) {
        let given = self.state.wins[w.index].size;
        let (bw, bh) = if given.0 > 0 && given.1 > 0 { given } else { size };
        let b = self.buffer(bw, bh, argb);
        w.surface.attach(Some(&b), 0, 0);
        w.surface.damage_buffer(0, 0, bw, bh);
        w.surface.commit();
        self.roundtrip();
        (bw, bh)
    }
}

/// A program that asks to lock, for the tests of the lock (the real lock screen is in tests/apps.rs).
pub struct Locker {
    pub c: Client,
    pub lock: ExtSessionLockV1,
    pub surfaces: Vec<(WlSurface, ExtSessionLockSurfaceV1)>,
}

impl Locker {
    /// Ask to lock, with a lock surface on every screen there is.
    pub fn ask(comp: &Compositor) -> Locker {
        let c = comp.connect();
        let mgr: ExtSessionLockManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("ext-session-lock");
        let lock = mgr.lock(&c.qh, ());
        let outputs = c.wl_outputs.clone();
        let mut l = Locker { surfaces: vec![], lock, c };
        for o in &outputs {
            l.cover(o);
        }
        l.c.roundtrip();
        l
    }

    /// A lock surface on this screen; its size comes as `state.lock_sizes` at its place in `surfaces`.
    pub fn cover(&mut self, o: &WlOutput) {
        let s = self.c.compositor.create_surface(&self.c.qh, ());
        let role = self.lock.get_lock_surface(&s, o, &self.c.qh, self.surfaces.len());
        self.surfaces.push((s, role));
    }

    /// A lock surface on the screen that came last.
    pub fn cover_newest(&mut self) {
        self.c.roundtrip();
        let screens = self.c.globals.contents().clone_list().into_iter().filter(|g| g.interface == "wl_output");
        let g = screens.max_by_key(|g| g.name).unwrap();
        let o: WlOutput = self.c.globals.registry().bind(g.name, 4, &self.c.qh, 0);
        self.cover(&o);
    }

    /// Draw lock surface `i` in one colour.
    pub fn draw(&mut self, i: usize, argb: u32) {
        self.c.until("the lock surface's size", |s| s.lock_sizes.contains_key(&i));
        let (w, h) = self.c.state.lock_sizes[&i];
        let b = self.c.buffer(w as i32, h as i32, argb);
        let s = &self.surfaces[i].0;
        s.attach(Some(&b), 0, 0);
        s.damage_buffer(0, 0, w as i32, h as i32);
        s.commit();
        self.c.roundtrip();
    }

    /// It was told `locked` by now.
    pub fn told(&mut self) -> bool {
        self.c.roundtrip();
        self.c.state.locked
    }

    pub fn until_told(&mut self) {
        self.c.until("locked", |s| s.locked);
    }

    pub fn unlock(mut self, comp: &Compositor) {
        self.lock.unlock_and_destroy();
        self.c.roundtrip();
        assert_eq!(comp.must("lock"), ["unlocked"]);
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, usize> for State {
    fn event(st: &mut Self, _: &WlOutput, event: wl_output::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let o = &mut st.outputs[*i];
        match event {
            wl_output::Event::Mode { width, height, .. } => o.mode = (width, height),
            wl_output::Event::Scale { factor } => o.scale = factor,
            wl_output::Event::Name { name } => o.name = name,
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for State {
    fn event(st: &mut Self, _: &ZxdgOutputV1, event: zxdg_output_v1::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let o = &mut st.outputs[*i];
        match event {
            zxdg_output_v1::Event::LogicalSize { width, height } => o.logical = (width, height),
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.position = (x, y),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, usize> for State {
    fn event(
        st: &mut Self,
        ls: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                ls.ack_configure(serial);
                st.layer_sizes.push((width, height));
                st.layer_configures.entry(*i).or_default().push((width, height));
            }
            zwlr_layer_surface_v1::Event::Closed => {
                st.closed = true;
                st.layer_closed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(_: &mut Self, wm: &XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, usize> for State {
    fn event(st: &mut Self, xs: &XdgSurface, event: xdg_surface::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            xs.ack_configure(serial);
            st.wins[*i].configured = true;
            st.toplevel_configured = true;
        }
    }
}

impl Dispatch<XdgToplevel, usize> for State {
    fn event(st: &mut Self, _: &XdgToplevel, event: xdg_toplevel::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            xdg_toplevel::Event::Configure { width, height, states } => {
                st.wins[*i].size = (width, height);
                st.wins[*i].states = states.as_chunks::<4>().0.iter().map(|c| u32::from_ne_bytes(*c)).collect();
                st.toplevel_size = (width, height);
            }
            xdg_toplevel::Event::Close => st.wins[*i].close_asked = true,
            xdg_toplevel::Event::ConfigureBounds { width, height } => st.wins[*i].bounds = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for State {
    fn event(st: &mut Self, _: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            st.preferred_scale = Some(scale);
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(st: &mut Self, _: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            st.seat_caps = match capabilities {
                WEnum::Value(c) => c.bits(),
                WEnum::Unknown(u) => u,
            };
        }
    }
}

impl Dispatch<WlTouch, ()> for State {
    fn event(st: &mut Self, _: &WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { serial, id, x, y, .. } => {
                st.touch_serial = serial;
                st.touches.push(("down", id, x, y));
            }
            wl_touch::Event::Motion { id, x, y, .. } => st.touches.push(("motion", id, x, y)),
            wl_touch::Event::Up { id, .. } => st.touches.push(("up", id, 0.0, 0.0)),
            wl_touch::Event::Frame => st.touches.push(("frame", 0, 0.0, 0.0)),
            wl_touch::Event::Cancel => st.touches.push(("cancel", 0, 0.0, 0.0)),
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(st: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { fd, size, .. } => {
                st.keymap = true;
                st.keymaps += 1;
                // read where it is (the file is shared: its offset is not to be moved)
                use std::os::unix::fs::FileExt;
                let mut buf = vec![0u8; size as usize];
                if File::from(fd).read_exact_at(&mut buf, 0).is_ok() {
                    st.keymap_text = String::from_utf8_lossy(&buf).trim_end_matches('\0').to_string();
                }
            }
            wl_keyboard::Event::Enter { surface, keys, .. } => {
                let held = keys.as_chunks::<4>().0.iter().map(|b| u32::from_ne_bytes(*b)).collect();
                st.kb_log.push(KbEvent::Enter(surface.id(), held));
                st.kb_focus = Some(surface.id());
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => st.repeats.push((rate, delay)),
            wl_keyboard::Event::Leave { surface, .. } => {
                st.kb_log.push(KbEvent::Leave(surface.id()));
                st.kb_focus = None;
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(state), .. } => {
                let pressed = state == wl_keyboard::KeyState::Pressed;
                st.kb_log.push(KbEvent::Key(st.kb_focus.clone(), key, pressed));
                if let (true, Some(f)) = (pressed, &st.kb_focus) {
                    st.keys.push((f.clone(), key));
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_locked, .. } => {
                st.locked_mods = mods_locked;
                st.kb_log.push(KbEvent::Mods(mods_depressed))
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(st: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Enter { surface, serial, surface_x, surface_y } => {
                st.pointer_on = Some(surface.id());
                st.pointer_serial = serial;
                st.pointer_at = (surface_x, surface_y);
            }
            wl_pointer::Event::Leave { .. } => st.pointer_on = None,
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => st.pointer_at = (surface_x, surface_y),
            wl_pointer::Event::Button { button, serial, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                st.button_serial = serial;
                st.buttons.push(button)
            }
            wl_pointer::Event::Button { button, state: WEnum::Value(wl_pointer::ButtonState::Released), .. } => st.released.push(button),
            wl_pointer::Event::Axis { axis, value, .. } => st.axis.push((
                match axis {
                    WEnum::Value(a) => a as u32,
                    WEnum::Unknown(u) => u,
                },
                value,
            )),
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockV1, ()> for State {
    fn event(st: &mut Self, _: &ExtSessionLockV1, event: ext_session_lock_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            ext_session_lock_v1::Event::Locked => st.locked = true,
            ext_session_lock_v1::Event::Finished => st.lock_finished = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, usize> for State {
    fn event(
        st: &mut Self,
        ls: &ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure { serial, width, height } = event {
            ls.ack_configure(serial);
            st.lock_sizes.insert(*i, (width, height));
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let c = &mut st.copies[*i];
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer { format, width, height, stride } => {
                let f = match format {
                    WEnum::Value(f) => f as u32,
                    WEnum::Unknown(u) => u,
                };
                c.buffer = Some((f, width, height, stride));
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => c.buffer_done = true,
            zwlr_screencopy_frame_v1::Event::Damage { x, y, width, height } => c.damage.push((x, y, width, height)),
            zwlr_screencopy_frame_v1::Event::Ready { .. } => c.ready = true,
            zwlr_screencopy_frame_v1::Event::Failed => c.failed = true,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputPowerV1, usize> for State {
    fn event(st: &mut Self, _: &ZwlrOutputPowerV1, event: zwlr_output_power_v1::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_output_power_v1::Event::Mode { mode } => {
                st.power.insert(*i, if matches!(mode, WEnum::Value(zwlr_output_power_v1::Mode::Off)) { 0 } else { 1 });
            }
            zwlr_output_power_v1::Event::Failed => {
                st.power.insert(*i, u32::MAX);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => *st.idled.entry(*i).or_default() += 1,
            ext_idle_notification_v1::Event::Resumed => *st.resumed.entry(*i).or_default() += 1,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(State: ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);
delegate_noop!(State: wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(State: wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);

impl Dispatch<ExtWorkspaceManagerV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ExtWorkspaceManagerV1,
        event: ext_workspace_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_workspace_manager_v1::Event::Workspace { workspace } => st.ws.push(Ws {
                handle: workspace,
                id: String::new(),
                name: String::new(),
                coordinates: vec![],
                active: false,
                can_activate: false,
                in_group: false,
            }),
            ext_workspace_manager_v1::Event::WorkspaceGroup { workspace_group } => st.ws_group = Some(workspace_group),
            ext_workspace_manager_v1::Event::Done => st.ws_done += 1,
            _ => {}
        }
    }

    event_created_child!(State, ExtWorkspaceManagerV1, [
        ext_workspace_manager_v1::EVT_WORKSPACE_GROUP_OPCODE => (ExtWorkspaceGroupHandleV1, ()),
        ext_workspace_manager_v1::EVT_WORKSPACE_OPCODE => (ExtWorkspaceHandleV1, ()),
    ]);
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ExtWorkspaceGroupHandleV1,
        event: ext_workspace_group_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_workspace_group_handle_v1::Event::Capabilities { capabilities } => {
                st.ws_group_caps = Some(match capabilities {
                    WEnum::Value(c) => c.bits(),
                    WEnum::Unknown(u) => u,
                })
            }
            ext_workspace_group_handle_v1::Event::OutputEnter { .. } => st.ws_group_outputs += 1,
            ext_workspace_group_handle_v1::Event::OutputLeave { .. } => st.ws_group_outputs -= 1,
            ext_workspace_group_handle_v1::Event::WorkspaceEnter { workspace } => {
                if let Some(w) = st.ws.iter_mut().find(|w| w.handle == workspace) {
                    w.in_group = true;
                }
            }
            ext_workspace_group_handle_v1::Event::WorkspaceLeave { workspace } => {
                if let Some(w) = st.ws.iter_mut().find(|w| w.handle == workspace) {
                    w.in_group = false;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtWorkspaceHandleV1, ()> for State {
    fn event(
        st: &mut Self,
        h: &ExtWorkspaceHandleV1,
        event: ext_workspace_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_workspace_handle_v1::Event::Removed = event {
            st.ws.retain(|w| w.handle != *h);
            st.ws_removed += 1;
            h.destroy();
            return;
        }
        let Some(w) = st.ws.iter_mut().find(|w| w.handle == *h) else { return };
        match event {
            ext_workspace_handle_v1::Event::Id { id } => w.id = id,
            ext_workspace_handle_v1::Event::Name { name } => w.name = name,
            ext_workspace_handle_v1::Event::Coordinates { coordinates } => w.coordinates = coordinates,
            ext_workspace_handle_v1::Event::State { state } => {
                w.active = matches!(state, WEnum::Value(s) if s.contains(ext_workspace_handle_v1::State::Active))
            }
            ext_workspace_handle_v1::Event::Capabilities { capabilities } => {
                w.can_activate =
                    matches!(capabilities, WEnum::Value(c) if c.contains(ext_workspace_handle_v1::WorkspaceCapabilities::Activate))
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ExtForeignToplevelListV1,
        event: ext_foreign_toplevel_list_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } => st.listed.push(Listed {
                handle: toplevel,
                title: String::new(),
                app_id: String::new(),
                identifier: String::new(),
                done: 0,
                closed: false,
            }),
            ext_foreign_toplevel_list_v1::Event::Finished => st.list_finished = true,
            _ => {}
        }
    }

    event_created_child!(State, ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        st: &mut Self,
        h: &ExtForeignToplevelHandleV1,
        event: ext_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(t) = st.listed.iter_mut().find(|t| t.handle == *h) else { return };
        match event {
            ext_foreign_toplevel_handle_v1::Event::Title { title } => t.title = title,
            ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => t.app_id = app_id,
            ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } => t.identifier = identifier,
            ext_foreign_toplevel_handle_v1::Event::Done => t.done += 1,
            ext_foreign_toplevel_handle_v1::Event::Closed => t.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let c = &mut st.caps[*i];
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                c.size = Some((width, height));
                c.formats.clear();
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat { format } => c.formats.push(match format {
                WEnum::Value(f) => f as u32,
                WEnum::Unknown(u) => u,
            }),
            ext_image_copy_capture_session_v1::Event::Done => c.done += 1,
            ext_image_copy_capture_session_v1::Event::Stopped => c.stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let c = &mut st.caps[*i];
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform { transform } => {
                c.transform = Some(match transform {
                    WEnum::Value(t) => t as u32,
                    WEnum::Unknown(u) => u,
                })
            }
            ext_image_copy_capture_frame_v1::Event::Damage { x, y, width, height } => c.damage.push((x, y, width, height)),
            ext_image_copy_capture_frame_v1::Event::Ready => c.ready = true,
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                c.failed = Some(match reason {
                    WEnum::Value(r) => r as u32,
                    WEnum::Unknown(u) => u,
                })
            }
            _ => {}
        }
    }
}
// drag and drop: the source and its offers are not looked at, only what the compositor does with the drag
delegate_noop!(State: ignore wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager);
delegate_noop!(State: ignore wayland_client::protocol::wl_data_source::WlDataSource);
delegate_noop!(State: ignore wayland_client::protocol::wl_data_offer::WlDataOffer);
impl Dispatch<wayland_client::protocol::wl_data_device::WlDataDevice, ()> for State {
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_data_device::WlDataDevice,
        _: wayland_client::protocol::wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
    event_created_child!(State, wayland_client::protocol::wl_data_device::WlDataDevice, [
        wayland_client::protocol::wl_data_device::EVT_DATA_OFFER_OPCODE => (wayland_client::protocol::wl_data_offer::WlDataOffer, ()),
    ]);
}
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore WlSurface);

use wayland_protocols::wp::pointer_constraints::zv1::client::{
    zwp_confined_pointer_v1::{self, ZwpConfinedPointerV1},
    zwp_locked_pointer_v1::{self, ZwpLockedPointerV1},
    zwp_pointer_constraints_v1::{self, ZwpPointerConstraintsV1},
};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_hold_v1::{self, ZwpPointerGestureHoldV1},
    zwp_pointer_gesture_pinch_v1::{self, ZwpPointerGesturePinchV1},
    zwp_pointer_gesture_swipe_v1::{self, ZwpPointerGestureSwipeV1},
    zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};
use wayland_protocols::wp::relative_pointer::zv1::client::{
    zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
    zwp_relative_pointer_v1::{self, ZwpRelativePointerV1},
};
delegate_noop!(State: ignore ZwpPointerGesturesV1);

impl Dispatch<ZwpPointerGestureSwipeV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ZwpPointerGestureSwipeV1,
        event: zwp_pointer_gesture_swipe_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_pointer_gesture_swipe_v1::Event;
        match event {
            Event::Begin { fingers, .. } => {
                st.swiped = (0.0, 0.0);
                st.gestures.push(format!("swipe-begin {fingers}"));
            }
            Event::Update { dx, dy, .. } => st.swiped = (st.swiped.0 + dx, st.swiped.1 + dy),
            Event::End { .. } => {
                st.gestures.push(format!("swipe {:.0},{:.0}", st.swiped.0, st.swiped.1));
                st.gestures.push("swipe-end".into());
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_pointer_gesture_pinch_v1::Event;
        match event {
            Event::Begin { fingers, .. } => st.gestures.push(format!("pinch-begin {fingers}")),
            Event::Update { scale, .. } => st.gestures.push(format!("pinch {scale}")),
            Event::End { .. } => st.gestures.push("pinch-end".into()),
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGestureHoldV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ZwpPointerGestureHoldV1,
        event: zwp_pointer_gesture_hold_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_pointer_gesture_hold_v1::Event;
        match event {
            Event::Begin { fingers, .. } => st.gestures.push(format!("hold-begin {fingers}")),
            Event::End { .. } => st.gestures.push("hold-end".into()),
            _ => {}
        }
    }
}

delegate_noop!(State: ignore ZwpRelativePointerManagerV1);
delegate_noop!(State: ignore ZwpPointerConstraintsV1);

impl Dispatch<ZwpRelativePointerV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion { dx, dy, dx_unaccel, dy_unaccel, .. } = event {
            st.relative.push((dx, dy, dx_unaccel, dy_unaccel));
        }
    }
}

impl Dispatch<ZwpLockedPointerV1, ()> for State {
    fn event(st: &mut Self, _: &ZwpLockedPointerV1, event: zwp_locked_pointer_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => st.held.push("locked"),
            zwp_locked_pointer_v1::Event::Unlocked => st.held.push("unlocked"),
            _ => {}
        }
    }
}

impl Dispatch<ZwpConfinedPointerV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ZwpConfinedPointerV1,
        event: zwp_confined_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_confined_pointer_v1::Event::Confined => st.held.push("confined"),
            zwp_confined_pointer_v1::Event::Unconfined => st.held.push("unconfined"),
            _ => {}
        }
    }
}

/// hyprland-ctm-control-v1's client side (the protocol hyprsunset speaks; the compositor's protocols/ file).
#[allow(dead_code, non_camel_case_types, non_upper_case_globals, non_snake_case, unused_imports, missing_docs, clippy::all)]
pub mod ctm_proto {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/hyprland-ctm-control-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/hyprland-ctm-control-v1.xml");
}
use ctm_proto::hyprland_ctm_control_manager_v1::{self, HyprlandCtmControlManagerV1};

impl Dispatch<HyprlandCtmControlManagerV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &HyprlandCtmControlManagerV1,
        event: hyprland_ctm_control_manager_v1::Event,
        n: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            hyprland_ctm_control_manager_v1::Event::Blocked => st.ctm_blocked.push(*n),
        }
    }
}

impl Dispatch<WlCallback, usize> for State {
    fn event(st: &mut Self, _: &WlCallback, event: wl_callback::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = event {
            *st.frames.entry(*index).or_default() += 1;
        }
    }
}
delegate_noop!(State: ignore ZwlrLayerShellV1);
delegate_noop!(State: ignore ZxdgOutputManagerV1);
delegate_noop!(State: ignore WpFractionalScaleManagerV1);
delegate_noop!(State: wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter);
delegate_noop!(State: wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport);
delegate_noop!(State: ExtSessionLockManagerV1);
// regions have no events (tests/hostile.rs makes some)
delegate_noop!(State: wayland_client::protocol::wl_region::WlRegion);
// positioners have no events, and the hostile tests ignore what their menus are told
delegate_noop!(State: wayland_protocols::xdg::shell::client::xdg_positioner::XdgPositioner);
delegate_noop!(State: ignore wayland_protocols::xdg::shell::client::xdg_popup::XdgPopup);
delegate_noop!(State: ZwlrScreencopyManagerV1);
delegate_noop!(State: ZwlrOutputPowerManagerV1);
delegate_noop!(State: ExtIdleNotifierV1);
delegate_noop!(State: ignore ZwlrOutputConfigurationHeadV1);

impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    fn event(st: &mut Self, _: &ZwlrOutputManagerV1, event: zwlr_output_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => st.mgmt.heads.push(HeadInfo {
                head,
                name: String::new(),
                enabled: false,
                current: None,
                at: (0, 0),
                scale: 0.0,
                transform: 0,
                finished: false,
            }),
            zwlr_output_manager_v1::Event::Done { serial } => {
                st.mgmt.serial = Some(serial);
                st.mgmt.dones += 1;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for State {
    fn event(st: &mut Self, head: &ZwlrOutputHeadV1, event: zwlr_output_head_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zwlr_output_head_v1::Event::Mode { mode } = &event {
            st.mgmt.modes.insert(mode.id(), (mode.clone(), ModeInfo { head: Some(head.id()), ..Default::default() }));
            return;
        }
        let Some(h) = st.mgmt.heads.iter_mut().find(|h| h.head == *head) else { return };
        match event {
            zwlr_output_head_v1::Event::Name { name } => h.name = name,
            zwlr_output_head_v1::Event::Enabled { enabled } => h.enabled = enabled != 0,
            zwlr_output_head_v1::Event::CurrentMode { mode } => h.current = Some(mode.id()),
            zwlr_output_head_v1::Event::Position { x, y } => h.at = (x, y),
            zwlr_output_head_v1::Event::Scale { scale } => h.scale = scale,
            zwlr_output_head_v1::Event::Transform { transform } => h.transform = transform.into_result().map(|t| t as u32).unwrap_or(99),
            zwlr_output_head_v1::Event::Finished => h.finished = true,
            _ => {}
        }
    }

    wayland_client::event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for State {
    fn event(st: &mut Self, mode: &ZwlrOutputModeV1, event: zwlr_output_mode_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some((_, m)) = st.mgmt.modes.get_mut(&mode.id()) else { return };
        match event {
            zwlr_output_mode_v1::Event::Size { width, height } => m.size = (width, height),
            zwlr_output_mode_v1::Event::Refresh { refresh } => m.refresh = refresh,
            zwlr_output_mode_v1::Event::Preferred => m.preferred = true,
            zwlr_output_mode_v1::Event::Finished => m.finished = true,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let answer = match event {
            zwlr_output_configuration_v1::Event::Succeeded => "succeeded",
            zwlr_output_configuration_v1::Event::Failed => "failed",
            zwlr_output_configuration_v1::Event::Cancelled => "cancelled",
            _ => return,
        };
        st.mgmt.answers.insert(*i, answer);
    }
}

// ------------------------------------------------------------------ screenshots

/// One screen copy through wlr-screencopy: the picture, and the copy's events.
pub fn copy(
    c: &mut Client,
    mgr: &ZwlrScreencopyManagerV1,
    output: usize,
    region: Option<(i32, i32, i32, i32)>,
    with_damage: bool,
) -> (Picture, CopyState) {
    let i = c.state.copies.len();
    c.state.copies.push(CopyState::default());
    let o = c.wl_outputs[output].clone();
    let frame = match region {
        None => mgr.capture_output(0, &o, &c.qh, i),
        Some((x, y, w, h)) => mgr.capture_output_region(0, &o, x, y, w, h, &c.qh, i),
    };
    c.until("the copy's buffer size", |s| s.copies[i].buffer_done || s.copies[i].failed);
    let (fmt, w, h, stride) = c.state.copies[i].buffer.expect("a buffer size");
    assert_eq!(fmt, 1, "XRGB8888");
    let (pool, file) = c.pool((stride * h) as i32);
    let buf = pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Xrgb8888, &c.qh, ());
    pool.destroy();
    if with_damage {
        frame.copy_with_damage(&buf);
    } else {
        frame.copy(&buf);
    }
    c.until("the copy", |s| s.copies[i].ready || s.copies[i].failed);
    assert!(!c.state.copies[i].failed, "the copy failed");
    let mut data = vec![0u8; (stride * h) as usize];
    std::os::unix::fs::FileExt::read_exact_at(&file, &mut data, 0).unwrap();
    frame.destroy();
    buf.destroy();
    (Picture::from_xrgb(w as usize, h as usize, stride as usize, &data), c.state.copies[i].clone())
}

pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

impl Picture {
    pub fn load(path: &Path) -> Picture {
        let decoder = png::Decoder::new(File::open(path).expect("the screenshot"));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        let rgb = match info.color_type {
            png::ColorType::Rgb => buf[..info.buffer_size()].to_vec(),
            // grim writes RGBA
            png::ColorType::Rgba => buf[..info.buffer_size()].as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect(),
            t => panic!("a screenshot in {t:?}"),
        };
        Picture { w: info.width as usize, h: info.height as usize, rgb }
    }

    /// A picture from XRGB8888 rows (a screen copy).
    pub fn from_xrgb(w: usize, h: usize, stride: usize, data: &[u8]) -> Picture {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for row in data.chunks(stride).take(h) {
            for px in row[..w * 4].as_chunks::<4>().0 {
                rgb.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        Picture { w, h, rgb }
    }

    pub fn at(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let i = (y * self.w + x) * 3;
        (self.rgb[i], self.rgb[i + 1], self.rgb[i + 2])
    }

    /// How many pixels of a rectangle have exactly this colour.
    pub fn count(&self, (x, y, w, h): (i32, i32, i32, i32), colour: (u8, u8, u8)) -> usize {
        let mut n = 0;
        for yy in y.max(0)..(y + h).min(self.h as i32) {
            for xx in x.max(0)..(x + w).min(self.w as i32) {
                if self.at(xx as usize, yy as usize) == colour {
                    n += 1;
                }
            }
        }
        n
    }

    /// The share of a rectangle's pixels that are not `colour` (0 to 1).
    pub fn share_not(&self, r: (i32, i32, i32, i32), colour: (u8, u8, u8)) -> f64 {
        let total = (r.2.max(0) * r.3.max(0)) as f64;
        if total == 0.0 {
            return 0.0;
        }
        1.0 - self.count(r, colour) as f64 / total
    }
}

impl Picture {
    /// Write it as an 8-bit RGB PNG.
    pub fn save(&self, path: &Path) {
        let file = File::create(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), self.w as u32, self.h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&self.rgb).unwrap();
    }

    /// Whether a window's picture of one colour fills the rectangle but for its rounded corners (radius `r`): every pixel of
    /// the cross between the corners has the colour.
    pub fn fills(&self, (x, y, w, h): (i32, i32, i32, i32), colour: (u8, u8, u8), r: i32) -> bool {
        self.count((x, y + r, w, h - 2 * r), colour) == (w * (h - 2 * r)) as usize
            && self.count((x + r, y, w - 2 * r, h), colour) == ((w - 2 * r) * h) as usize
    }
}

/// A screenshot compared with its snapshot, the PNG in tests/snapshots (embedded at build time, so the tests need no checkout:
/// the container runs them from the build folder). The same within a little (pixman's anti-aliasing may differ by a shade
/// between versions): at most 0.2 % of the pixels off by more than 3 in a channel. `YGGDRASIL_UPDATE_SNAPSHOTS=1` writes the
/// snapshot instead (then build again); on a difference the picture is written next to the test's folder to look at.
#[macro_export]
macro_rules! snapshot {
    ($pic:expr, $name:literal) => {
        $crate::common::compare_snapshot(
            &$pic,
            $name,
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots/", $name, ".png")),
        )
    };
}

pub fn compare_snapshot(pic: &Picture, name: &str, committed: &[u8]) {
    if std::env::var_os("YGGDRASIL_UPDATE_SNAPSHOTS").is_some() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots");
        std::fs::create_dir_all(&dir).unwrap();
        pic.save(&dir.join(format!("{name}.png")));
        return;
    }
    let here = std::env::temp_dir().join(format!("ygg-snapshot-{name}.png"));
    assert!(!committed.is_empty(), "no snapshot {name} yet: YGGDRASIL_UPDATE_SNAPSHOTS=1 cargo test, then look at it and build again");
    let path = std::env::temp_dir().join(format!("ygg-snapshot-{}-{name}-committed.png", std::process::id()));
    std::fs::write(&path, committed).unwrap();
    let want = Picture::load(&path);
    let _ = std::fs::remove_file(&path);
    let same_size = (want.w, want.h) == (pic.w, pic.h);
    let off = if same_size {
        want.rgb.chunks(3).zip(pic.rgb.chunks(3)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 3)).count()
    } else {
        usize::MAX
    };
    if !same_size || off * 500 > pic.w * pic.h {
        pic.save(&here);
        panic!("the screen differs from snapshot {name} ({off} pixels off); this run's picture: {}", here.display());
    }
}

/// Where a maximized window goes in the free room of a screen with a dock along its bottom: from side to side, up to the bar's
/// room, and as far from the dock as the bar's pills are from the screen's edge (3). Without a dock it is all of the free room.
pub fn maximized_over_dock((x, y, w, h): (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (x, y, w, h - 3)
}

/// The colour the compositor clears its background with (0.05, 0.05, 0.08), as the screenshot has it.
pub fn background(pic: &Picture) -> (u8, u8, u8) {
    pic.at(pic.w - 1, pic.h - 1)
}

// ------------------------------------------------------------------ Yggdrasil's own programs (tests/apps.rs, tests/churn.rs)
//
// Each program runs with nothing of the running desktop: an empty environment but for PATH=/usr/bin (a test may give its own),
// the compositor's private runtime folder and home, its Wayland socket, a session bus of the test's own (no service
// activation), no system bus (an address where none listens), and empty folders in place of /dev/input (YGGDRASIL_PANEL_INPUT:
// the panel never reads the computer's mice), of /proc for the panel's game-time check and its watch on nearly full drives
// (YGGDRASIL_PANEL_PROC) and of the integration files the panel reads (YGGDRASIL_PANEL_ADDONS: it runs none of the computer's
// add-ons, and a warning of the computer's security monitor is no pop-up in a test). It dies with the test.

/// The dock's file for "nothing pinned": an app that is not installed (the dock leaves it out). A file with no app at all
/// falls back to the system's default list (/usr/share/yggdrasil/dock), which a machine with Yggdrasil installed has.
pub const NOTHING_PINNED: &str = "ygg-test-nothing-pinned\n";

/// For egui windows drawn in software: Mesa's llvmpipe through EGL on shared memory, no GPU (and none is opened).
pub const SOFT: [(&str, &str); 3] = [
    ("LIBGL_ALWAYS_SOFTWARE", "1"),
    ("__EGL_VENDOR_LIBRARY_FILENAMES", "/usr/share/glvnd/egl_vendor.d/50_mesa.json"),
    ("WGPU_BACKEND", "gl"),
];

/// A program named by a variable, or None (the test is skipped) unless every program is required.
pub fn program(var: &str) -> Option<PathBuf> {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(p) if p.is_file() => Some(p),
        Some(p) => panic!("{var}={}: no such program", p.display()),
        None => {
            assert!(std::env::var_os("YGGDRASIL_TEST_APPS_REQUIRED").is_none(), "{var} is not set");
            eprintln!("skipped: {var} is not set");
            None
        }
    }
}

/// A session bus of the test's own: no service files, so nothing installed is ever started by it.
pub struct Bus {
    pub child: Child,
    pub address: String,
}

impl Bus {
    pub fn start(dir: &Path) -> Bus {
        let socket = dir.join("bus");
        let conf = dir.join("bus.conf");
        std::fs::write(
            &conf,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                socket.display()
            ),
        )
        .unwrap();
        let mut cmd = Command::new("/usr/bin/dbus-daemon");
        cmd.arg(format!("--config-file={}", conf.display())).arg("--nofork").env_clear().stdout(Stdio::null()).stderr(Stdio::null());
        let child = dies_with_test(&mut cmd).spawn().expect("dbus-daemon (the dbus package) runs");
        let deadline = Instant::now() + Duration::from_secs(10);
        // (its socket is there a moment before anybody listens on it)
        while UnixStream::connect(&socket).is_err() {
            assert!(Instant::now() < deadline, "the test's session bus did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        Bus { child, address: format!("unix:path={}", socket.display()) }
    }

    /// busctl on this bus: the answer's text.
    pub fn call(&self, args: &[&str]) -> Result<String, String> {
        let mut cmd = Command::new("/usr/bin/busctl");
        cmd.arg(format!("--address={}", self.address)).args(args).env_clear().env("PATH", "/usr/bin");
        let out = dies_with_test(&mut cmd).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    pub fn has(&self, name: &str) -> bool {
        self.call(&["status", name]).is_ok()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One of Yggdrasil's programs inside the compositor.
pub struct App {
    pub child: Child,
    pub log: PathBuf,
}

impl App {
    pub fn start(comp: &Compositor, bin: &Path, bus: Option<&Bus>, env: &[(&str, &str)]) -> App {
        App::start_with(comp, bin, bus, env, &[])
    }

    /// [`App::start`] with arguments.
    pub fn start_with(comp: &Compositor, bin: &Path, bus: Option<&Bus>, env: &[(&str, &str)], args: &[&str]) -> App {
        let (mut cmd, log) = App::command(comp, bin, bus, env, args);
        let child = dies_with_test(&mut cmd).spawn().unwrap_or_else(|e| panic!("{} starts: {e}", bin.display()));
        App { child, log }
    }

    /// The same, not started yet, and the file that gets what it prints.
    pub fn command(comp: &Compositor, bin: &Path, bus: Option<&Bus>, env: &[(&str, &str)], args: &[&str]) -> (Command, PathBuf) {
        let name = bin.file_name().unwrap().to_string_lossy().into_owned();
        let log = comp.dir.join(format!("{name}.log"));
        let home = comp.dir.join("home");
        // the panel follows the mouse buttons of the input devices: given the computer's own, every click and drag at the running
        // desktop woke the panel under test
        let input = comp.dir.join("input");
        std::fs::create_dir_all(&input).unwrap();
        let procs = comp.dir.join("proc");
        std::fs::create_dir_all(&procs).unwrap();
        let addons = comp.dir.join("addons");
        std::fs::create_dir_all(&addons).unwrap();
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .env_clear()
            .env("PATH", "/usr/bin")
            .env("HOME", &home)
            .env("USER", "yggdrasil-test")
            .env("LANG", "C.UTF-8")
            .env("RUST_BACKTRACE", "1")
            .env("XDG_RUNTIME_DIR", comp.dir.join("run"))
            .env("YGGDRASIL_PANEL_INPUT", &input)
            .env("YGGDRASIL_PANEL_PROC", &procs)
            .env("YGGDRASIL_PANEL_ADDONS", &addons)
            .env("DBUS_SYSTEM_BUS_ADDRESS", format!("unix:path={}/no-system-bus", comp.dir.display()))
            .env("WAYLAND_DISPLAY", comp.wayland.file_name().unwrap())
            // no bus at all unless the test gives its own: never the desktop's
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                bus.map(|b| b.address.clone()).unwrap_or_else(|| format!("unix:path={}/no-bus", comp.dir.display())),
            )
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(std::fs::File::options().append(true).open(&log).unwrap());
        (cmd, log)
    }

    pub fn log(&self) -> String {
        let mut s = String::new();
        let _ = std::fs::File::open(&self.log).and_then(|mut f| f.read_to_string(&mut s));
        s
    }

    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Wait for it to end on its own: its exit code.
    pub fn wait_exit(&mut self, secs: u64) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline {
            if let Ok(Some(st)) = self.child.try_wait() {
                return st.code();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Wait until a program's surfaces are listed, failing with its log.
pub fn wait_for(comp: &Compositor, app: &mut App, secs: u64, what: &str, done: impl Fn(&Compositor) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !done(comp) {
        if !app.running() || Instant::now() > deadline {
            panic!(
                "{what}: {}\nlayers: {:?}\nwindows: {:?}\nits log:\n{}\ncompositor log:\n{}",
                if app.running() { "timed out" } else { "the program ended" },
                comp.ctl("layers"),
                comp.ctl("windows"),
                app.log(),
                comp.log_tail(20)
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The layer surface with this namespace, if one is listed.
pub fn layer<'a>(layers: &'a [LayerInfo], ns: &str) -> Option<&'a LayerInfo> {
    layers.iter().find(|l| l.namespace == ns)
}

// Presentation timing (YGG-154): wp_presentation's feedback, wp_fifo_v1 and wp_commit_timing_v1, as a game or a video
// player uses them.

use wayland_protocols::wp::alpha_modifier::v1::client::{
    wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1, wp_alpha_modifier_v1::WpAlphaModifierV1,
};
use wayland_protocols::wp::commit_timing::v1::client::{
    wp_commit_timer_v1::WpCommitTimerV1, wp_commit_timing_manager_v1::WpCommitTimingManagerV1,
};
use wayland_protocols::wp::fifo::v1::client::{wp_fifo_manager_v1::WpFifoManagerV1, wp_fifo_v1::WpFifoV1};
use wayland_protocols::wp::presentation_time::client::{
    wp_presentation::{self, WpPresentation},
    wp_presentation_feedback::{self, WpPresentationFeedback},
};
use wayland_protocols::wp::tearing_control::v1::client::{
    wp_tearing_control_manager_v1::WpTearingControlManagerV1, wp_tearing_control_v1::WpTearingControlV1,
};

/// What a presentation feedback was told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Told {
    #[default]
    Waiting,
    /// shown at `t` (the compositor's clock), at refresh `refresh` ns, vblank `seq`, with these flags
    Presented {
        t: Duration,
        refresh: u32,
        seq: u64,
        flags: u32,
    },
    Discarded,
}

/// One presentation feedback's answer, and whether it named the output first (sync_output).
#[derive(Debug, Default)]
pub struct FeedbackLog {
    pub told: Told,
    pub synced: bool,
}

pub type Feedback = Arc<std::sync::Mutex<FeedbackLog>>;

/// The clock wp_presentation names (clock_id).
pub type PresentationClock = Arc<std::sync::Mutex<Option<u32>>>;

/// Now on CLOCK_MONOTONIC, the clock the compositor's presentation times and commit timestamps are on.
pub fn monotonic_now() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a timespec that lives through the call
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

impl Client {
    /// wp_presentation, bound (its clock_id lands in the returned value).
    pub fn presentation(&mut self) -> (WpPresentation, PresentationClock) {
        let clock = PresentationClock::default();
        let p: WpPresentation = self.globals.bind(&self.qh, 1..=2, clock.clone()).expect("wp_presentation");
        self.roundtrip();
        (p, clock)
    }

    /// A presentation feedback for the surface's next commit.
    pub fn feedback(&self, p: &WpPresentation, surface: &WlSurface) -> Feedback {
        let log = Feedback::default();
        p.feedback(surface, &self.qh, log.clone());
        log
    }

    /// Round trips until the feedback is answered, or `secs` pass (then it fails, saying `what`).
    pub fn told(&mut self, fb: &Feedback, secs: f64, what: &str) -> Told {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        loop {
            let told = fb.lock().unwrap().told;
            if told != Told::Waiting {
                return told;
            }
            assert!(Instant::now() < end, "no answer to the feedback of {what} within {secs} s");
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn fifo_manager(&self) -> WpFifoManagerV1 {
        self.globals.bind(&self.qh, 1..=1, ()).expect("wp_fifo_manager_v1")
    }

    /// wp_tearing_control_manager_v1 (YGG-157): a game asks for its frames to tear with it.
    pub fn tearing_control(&self) -> WpTearingControlManagerV1 {
        self.globals.bind(&self.qh, 1..=1, ()).expect("wp_tearing_control_manager_v1")
    }

    /// wp_alpha_modifier_v1 (YGG-638): a surface is drawn see-through with it.
    pub fn alpha_modifier(&self) -> WpAlphaModifierV1 {
        self.globals.bind(&self.qh, 1..=1, ()).expect("wp_alpha_modifier_v1")
    }

    pub fn commit_timing(&self) -> WpCommitTimingManagerV1 {
        self.globals.bind(&self.qh, 1..=1, ()).expect("wp_commit_timing_manager_v1")
    }
}

impl Dispatch<WpPresentation, PresentationClock> for State {
    fn event(
        _: &mut Self,
        _: &WpPresentation,
        event: wp_presentation::Event,
        clock: &PresentationClock,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            *clock.lock().unwrap() = Some(clk_id);
        }
    }
}

impl Dispatch<WpPresentationFeedback, Feedback> for State {
    fn event(
        _: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        log: &Feedback,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut log = log.lock().unwrap();
        match event {
            wp_presentation_feedback::Event::SyncOutput { .. } => log.synced = true,
            wp_presentation_feedback::Event::Presented { tv_sec_hi, tv_sec_lo, tv_nsec, refresh, seq_hi, seq_lo, flags } => {
                let secs = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                let flags = match flags {
                    WEnum::Value(k) => k.bits(),
                    WEnum::Unknown(u) => u,
                };
                log.told =
                    Told::Presented { t: Duration::new(secs, tv_nsec), refresh, seq: (u64::from(seq_hi) << 32) | u64::from(seq_lo), flags };
            }
            wp_presentation_feedback::Event::Discarded => log.told = Told::Discarded,
            _ => {}
        }
    }
}

delegate_noop!(State: WpFifoManagerV1);
delegate_noop!(State: WpFifoV1);
delegate_noop!(State: WpCommitTimingManagerV1);
delegate_noop!(State: WpCommitTimerV1);
delegate_noop!(State: WpTearingControlManagerV1);
delegate_noop!(State: WpAlphaModifierV1);
delegate_noop!(State: WpAlphaModifierSurfaceV1);
delegate_noop!(State: WpTearingControlV1);
