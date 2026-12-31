//! yggdrasil-compositor: Yggdrasil's own Wayland compositor, on Smithay. The desktop runs on it.
//!
//! It runs nested in a window (winit backend), headless (virtual outputs in memory, for tests), or on the hardware from a text
//! console (DRM/KMS, udev.rs; developed in a virtual machine, never started inside a running desktop):
//!
//!   yggdrasil-compositor [OPTIONS] [--run COMMAND ARGS... [--run COMMAND ...]]
//!       opens a window and serves a Wayland socket (its name is printed as WAYLAND_DISPLAY=...);
//!       programs given with --run are started inside it (options go before the first --run)
//!   yggdrasil-compositor --headless [--outputs N] [--size WxH] [--scale S] [--output WxH[@S[@HZ]]]... [--run ...]
//!       no window, no GPU: outputs drawn in memory with the software renderer, a control socket for tests (headless.rs)
//!   yggdrasil-compositor --drm [--run ...]
//!       the hardware backend: drives the screens itself, started from a text console (udev.rs)
//!   yggdrasil-compositor ctl COMMAND...
//!       sends one command to a headless or hardware compositor's control socket (control.rs, headless.rs)
//!
//! X11 programs run through XWayland, started when the first one connects (the display is printed as DISPLAY=... at once);
//! YGGDRASIL_COMPOSITOR_XWAYLAND=0 leaves it out (headless leaves it out unless it is 1).
//!
//! See docs/COMPOSITOR.md for what is built and what is not.

mod accesskeys;
mod capture;
mod closed;
mod configs;
mod constraints;
mod control;
mod copies;
mod corners;
mod ctm;
mod deco;
mod draw;
mod filter;
mod frametimes;
mod gestures;
mod grabs;
mod guests;
mod headless;
mod icons;
mod input;
mod kept;
mod keymap;
mod ladder;
mod laptop;
mod look;
mod menus;
mod nextkeys;
mod outputmgmt;
mod outputpower;
mod outputs;
mod pacing;
mod pen;
mod placement;
mod places;
mod pointer;
mod readback;
mod screencopy;
mod shortcuts;
mod state;
mod switcher;
mod sync;
mod tearing;
mod tiling;
mod timing;
mod toplevels;
mod touch;
mod udev;
mod virtuals;
mod wmctl;
mod workspaces;
mod x11asked;
mod xwayland;

use std::sync::Arc;

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::winit::{self, WinitEvent};
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::ping::{Ping, PingSource};
use smithay::reexports::calloop::{EventLoop, Interest, Mode as LoopMode, PostAction};
use smithay::reexports::wayland_server::Display;
use smithay::utils::Transform;
use smithay::wayland::socket::ListeningSocketSource;

use state::{App, ClientState};

/// linux-dmabuf: programs that draw with the GPU (games, browsers, anything on Vulkan or OpenGL) hand their pictures over as GPU
/// buffers. The formats offered are the ones this renderer can read; with the GPU's render node known, programs are also told which
/// GPU to render on (default feedback), which they need to pick the right one on a machine with two.
fn gpu_buffers(
    app: &mut App,
    dh: &smithay::reexports::wayland_server::DisplayHandle,
    backend: &std::rc::Rc<std::cell::RefCell<winit::WinitGraphicsBackend<GlesRenderer>>>,
) {
    use smithay::backend::egl::EGLDevice;
    use smithay::backend::renderer::{ImportDma, ImportEgl};
    use smithay::wayland::dmabuf::DmabufFeedbackBuilder;
    let mut b = backend.borrow_mut();
    let formats: Vec<_> = b.renderer().dmabuf_formats().into_iter().collect();
    if formats.is_empty() {
        eprintln!("yggdrasil-compositor: the renderer reads no GPU buffer formats; programs will use shared memory");
        return;
    }
    let node =
        EGLDevice::device_for_display(b.renderer().egl_context().display()).ok().and_then(|d| d.try_get_render_node().ok().flatten());
    if let Some(path) = node.and_then(|n| n.dev_path()) {
        crate::sync::offer(app, dh, &path);
    }
    let feedback = node.and_then(|n| DmabufFeedbackBuilder::new(n.dev_id(), formats.iter().copied()).build().ok());
    match &feedback {
        Some(f) => {
            app.dmabuf_state.create_global_with_default_feedback::<App>(dh, f);
        }
        None => {
            app.dmabuf_state.create_global::<App>(dh, formats.iter().copied());
        }
    }
    // older Mesa programs still look for wl_drm (EGL's own way); harmless when the driver has no use for it
    let _ = b.renderer().bind_wl_display(dh);
    if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
        eprintln!("dmabuf: {} formats, render node {:?}", formats.len(), node.map(|n| n.dev_path()));
    }
    drop(b);
    let r = backend.clone();
    app.dmabuf_import = Some(Box::new(move |d| r.borrow_mut().renderer().import_dmabuf(d, None).is_ok()));
}

/// Block SIGTERM, SIGINT and SIGHUP and give a signalfd that becomes readable when one comes: every backend ends cleanly on
/// them (its loop stops, the Wayland socket, its lock and the control socket are removed). Called before any thread exists;
/// the programs it starts get them unblocked again (plain_signals).
pub fn end_signals() -> Result<std::os::fd::OwnedFd, String> {
    use std::os::fd::FromRawFd;
    // SAFETY: plain libc calls on a set of our own, before any other thread exists
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        if libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) != 0 {
            return Err("cannot block the signals that end it".into());
        }
        let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
        if fd < 0 {
            return Err(format!("signalfd: {}", std::io::Error::last_os_error()));
        }
        Ok(std::os::fd::OwnedFd::from_raw_fd(fd))
    }
}

/// Stop the loop when `signals` (end_signals) says a signal came.
pub fn quit_on_signals(
    handle: &smithay::reexports::calloop::LoopHandle<'static, App>,
    signals: std::os::fd::OwnedFd,
) -> Result<(), String> {
    use smithay::reexports::calloop::{generic::Generic, Interest, Mode, PostAction};
    handle
        .insert_source(Generic::new(signals, Interest::READ, Mode::Level), |_, fd, app| {
            let mut buf = [0u8; 128];
            // SAFETY: reading into a buffer of our own from the signalfd (one siginfo is 128 bytes)
            let _ = unsafe { libc::read(std::os::fd::AsRawFd::as_raw_fd(&**fd), buf.as_mut_ptr().cast(), buf.len()) };
            app.quit();
            Ok(PostAction::Continue)
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// A program the compositor starts takes SIGTERM, SIGINT and SIGHUP as any program does. The hardware backend blocks them for
/// its signalfd (udev.rs), and a blocked mask is passed on to the programs it starts: in the test machine (2026-11-15) Settings
/// never saw SIGTERM, so a shutdown waited for it.
pub fn plain_signals(c: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: between fork and exec only async-signal-safe calls (sigemptyset, pthread_sigmask) on a set of the child's own
    unsafe {
        c.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            Ok(())
        })
    }
}

/// A YGGDRASIL_COMPOSITOR_* switch that is on unless it says 0, no, off or false (explicit sync, the cursor plane, direct
/// scanout).
pub fn switched_on(var: Option<&str>) -> bool {
    !matches!(var.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "no" | "off" | "false"))
}

/// Start the --run programs: on this compositor's Wayland socket, and X11 ones on its XWayland (never the host's X server).
fn start_programs(run: &[Vec<String>], wayland: &str, x11: Option<u32>) {
    for cmd in run {
        let mut c = std::process::Command::new(&cmd[0]);
        plain_signals(&mut c);
        // never the compositor this one was started inside: a program started here must find this one alone
        c.args(&cmd[1..]).env("WAYLAND_DISPLAY", wayland).env_remove("DISPLAY").env_remove("HYPRLAND_INSTANCE_SIGNATURE");
        if let Some(n) = x11 {
            c.env("DISPLAY", format!(":{n}"));
        }
        match c.spawn() {
            // reaped in the background (as the shortcuts' programs are): one that ends leaves no defunct process
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => eprintln!("yggdrasil-compositor: cannot start {}: {e}", cmd[0]),
        }
    }
}

/// The command line: the options before the first --run, and the --run commands (everything up to the next --run is one).
fn split_args(args: &[String]) -> (Vec<String>, Vec<Vec<String>>) {
    let mut opts = vec![];
    let mut run: Vec<Vec<String>> = vec![];
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--run" {
            let mut cmd = vec![];
            i += 1;
            while i < args.len() && args[i] != "--run" {
                cmd.push(args[i].clone());
                i += 1;
            }
            if !cmd.is_empty() {
                run.push(cmd);
            }
        } else {
            opts.push(args[i].clone());
            i += 1;
        }
    }
    (opts, run)
}

/// What `--help` prints.
const USAGE: &str = "\
yggdrasil-compositor: Yggdrasil's Wayland compositor

  yggdrasil-compositor [--run COMMAND ARGS...]...
      in a window on the running desktop, to try it
  yggdrasil-compositor --headless [--outputs N] [--size WxH] [--scale S] [--output WxH[@S[@HZ]]]... [--run ...]
      without a window or a GPU, for tests
  yggdrasil-compositor --drm [--run ...]
      on the computer's screens, from a text console (yggdrasil-compositor-session starts the desktop so)
  yggdrasil-compositor ctl [--socket PATH] COMMAND...
      sends a command to a compositor that runs

--run starts a program inside it; the options go before the first one. More is in docs/COMPOSITOR.md.
";

/// Whether help is asked for (YGG-290: any word opened a window before), or what is wrong with the options. What a value of theirs
/// may be the backend says that reads it.
fn check_options(opts: &[String]) -> Result<bool, String> {
    let mut left = opts.iter().map(String::as_str);
    while let Some(o) = left.next() {
        let backend = match o {
            "--help" | "-h" => return Ok(true),
            "--headless" | "--drm" => continue,
            "--outputs" | "--size" | "--scale" | "--output" => {
                left.next();
                continue;
            }
            "--backend" => left.next().ok_or("--backend needs a value")?,
            _ => o.strip_prefix("--backend=").ok_or_else(|| format!("no option is called {o}"))?,
        };
        if !["headless", "drm", "udev", "winit"].contains(&backend) {
            return Err(format!("no backend is called {backend}"));
        }
    }
    Ok(false)
}

/// What both backends share: the clients' display, the socket they connect to (printed as WAYLAND_DISPLAY=...), XWayland, the
/// --run programs and the watch on the config files.
fn serve(
    event_loop: &EventLoop<'static, App>,
    display: Display<App>,
    app: &mut App,
    run: Vec<Vec<String>>,
    xwayland_default: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    event_loop.handle().insert_source(Generic::new(display, Interest::READ, LoopMode::Level), |_, display, app| {
        // SAFETY: the display is not dropped while it is registered here.
        unsafe { display.get_mut().dispatch_clients(app).unwrap() };
        Ok(PostAction::Continue)
    })?;
    let socket = ListeningSocketSource::new_auto()?;
    let name = socket.socket_name().to_string_lossy().into_owned();
    println!("WAYLAND_DISPLAY={name}");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    app.socket = name.clone();
    event_loop.handle().insert_source(socket, |stream, _, app| {
        let _ = app.display_handle.insert_client(stream, Arc::new(ClientState::default()));
    })?;
    // X11 programs (XWayland, started when the first one connects). DISPLAY is known at once, so the --run programs start at
    // once either way.
    let xwayland = std::env::var("YGGDRASIL_COMPOSITOR_XWAYLAND").map(|v| v != "0" && v != "off").unwrap_or(xwayland_default);
    let start_run = {
        let name = name.clone();
        move |app: &mut App| start_programs(&run, &name, app.x11_display)
    };
    if !xwayland {
        start_run(app);
    } else if let Err(e) = xwayland::start(app, event_loop.handle(), Box::new(start_run.clone())) {
        eprintln!("yggdrasil-compositor: XWayland could not start ({e}); X11 programs will not run");
        start_run(app);
    }

    // the config files (configs.rs: Settings writes them) are read again once a change to one of them has rested, and the loop
    // sleeps until a change
    match configs::Watch::new(configs::files()) {
        Ok(watch) => {
            event_loop.handle().insert_source(Generic::new(watch, Interest::READ, LoopMode::Level), |_, watch, app| {
                // SAFETY: the watch is not dropped while it is registered here
                if unsafe { watch.get_mut() }.changed() {
                    app.config_changed();
                }
                Ok(PostAction::Continue)
            })?;
        }
        Err(e) => eprintln!("yggdrasil-compositor: the config files cannot be watched ({e}); they are read again only on `reload`"),
    }
    // and what changed before the watch began
    app.reload_config();
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(f) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(f).init();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("ctl") {
        std::process::exit(control::ctl(&args[1..]));
    }
    let (opts, run) = split_args(&args);
    match check_options(&opts) {
        Ok(false) => {}
        Ok(true) => {
            print!("{USAGE}");
            return Ok(());
        }
        Err(e) => {
            eprintln!("yggdrasil-compositor: {e} (yggdrasil-compositor --help lists the options)");
            std::process::exit(2);
        }
    }
    if headless::wanted(&opts) {
        return run_headless(&opts, run);
    }
    if udev::wanted(&opts) {
        return udev::run(run);
    }

    let signals = end_signals()?;
    let event_loop: EventLoop<App> = EventLoop::try_new()?;
    quit_on_signals(&event_loop.handle(), signals)?;
    let display = new_display()?;
    let (ping, ping_source) = smithay::reexports::calloop::ping::make_ping()?;
    run_nested(event_loop, display, ping, ping_source, run)
}

/// The Wayland display. What a program does not read at once is kept for it, up to 1 MiB. With libwayland's own 4 KiB (and what
/// the socket holds) a program that is busy for half a second, a game that loads, was thrown out as soon as a fast mouse moved
/// over it (YGG-538).
fn new_display() -> Result<Display<App>, Box<dyn std::error::Error>> {
    let display: Display<App> = Display::new()?;
    display.handle().set_default_max_buffer_size(1 << 20);
    Ok(display)
}

/// The headless backend (headless.rs): virtual outputs, the software renderer, a control socket.
fn run_headless(opts: &[String], run: Vec<Vec<String>>) -> Result<(), Box<dyn std::error::Error>> {
    let specs = headless::outputs_from(opts)?;
    let runtime = headless::check_env()?;
    let signals = end_signals()?;
    let event_loop: EventLoop<App> = EventLoop::try_new()?;
    quit_on_signals(&event_loop.handle(), signals)?;
    let display = new_display()?;
    let dh = display.handle();
    let (ping, ping_source) = smithay::reexports::calloop::ping::make_ping()?;
    let named = |(i, s)| headless::Connector::new(format!("HEADLESS-{}", i + 1), s);
    let connectors: Vec<_> = specs.iter().copied().enumerate().map(named).collect();
    let outputs: Vec<_> = connectors.iter().map(|c| c.output()).collect();
    toplevels::create_global(&dh);
    // the workspaces for other programs (ext-workspace: a bar, a pager)
    workspaces::create_global(&dh);
    // a screen's colour matrix (hyprsunset: Settings' Night Light)
    ctm::create_global(&dh);
    // screenshots and screen streaming (grim, Sunshine), and screens off and on (yggdrasil-idle): served from the pictures in memory
    screencopy::create_global(&dh);
    outputpower::create_global(&dh);
    // pictures of single windows and screens (ext-image-copy-capture): the panel's window previews
    capture::create_globals(&dh);
    let mut app = App::new(&dh, outputs[0].clone(), event_loop.handle(), event_loop.get_signal(), ping);
    // the screens: each with its wl_output, set as Settings > Displays' file says (outputs.rs); and the standard protocol to
    // list and change them (wlr-output-management)
    for (o, s) in outputs.into_iter().zip(&specs) {
        app.add_output(o, s.scale);
    }
    app.reload_monitors();
    outputmgmt::create_global(&dh);
    serve(&event_loop, display, &mut app, run, false)?;
    headless::run(event_loop, app, ping_source, runtime, connectors)
}

/// The nested backend: a window on the running desktop (winit), drawn with the GPU.
fn run_nested(
    mut event_loop: EventLoop<'static, App>,
    display: Display<App>,
    ping: Ping,
    ping_source: PingSource,
    run: Vec<Vec<String>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let dh = display.handle();
    let (backend, winit) = winit::init::<GlesRenderer>().map_err(|e| format!("cannot open a window: {e}"))?;
    backend.window().set_title("Yggdrasil compositor (nested)");
    let backend = std::rc::Rc::new(std::cell::RefCell::new(backend));

    let mode = Mode { size: backend.borrow().window_size(), refresh: 60_000 };
    let output = Output::new(
        "yggdrasil-1".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Yggdrasil".into(),
            model: "nested window".into(),
            serial_number: String::new(),
        },
    );
    let _global = output.create_global::<App>(&dh);
    toplevels::create_global(&dh);
    // the workspaces for other programs (ext-workspace: a bar, a pager)
    workspaces::create_global(&dh);
    // a screen's colour matrix (hyprsunset: Settings' Night Light)
    ctm::create_global(&dh);
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);

    let mut app = App::new(&dh, output.clone(), event_loop.handle(), event_loop.get_signal(), ping.clone());
    gpu_buffers(&mut app, &dh, &backend);
    // the pointer's look follows what the program under it asks for (nested: the host window's cursor)
    let for_cursor = backend.clone();
    app.cursor_hook = Some(Box::new(move |image| {
        use smithay::input::pointer::CursorImageStatus;
        let b = for_cursor.borrow();
        match image {
            CursorImageStatus::Hidden => b.window().set_cursor_visible(false),
            CursorImageStatus::Named(icon) => {
                b.window().set_cursor_visible(true);
                b.window().set_cursor((*icon).into());
            }
            // a picture of the program's own: shown as the default arrow until the compositor draws pointers itself
            CursorImageStatus::Surface(_) => {
                b.window().set_cursor_visible(true);
                b.window().set_cursor(smithay::input::pointer::CursorIcon::Default.into());
            }
        }
    }));
    // a wake-up asks the window for a new frame; nothing is drawn while nothing changes
    let for_ping = backend.clone();
    // one screen: whatever changed draws it again
    event_loop.handle().insert_source(ping_source, move |_, _, app| {
        app.take_dirty();
        for_ping.borrow().window().request_redraw()
    })?;
    ping.ping();
    app.space.map_output(&output, (0, 0));

    serve(&event_loop, display, &mut app, run, true)?;
    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    let mut filter = filter::Screen::default();
    let mut dh2 = dh.clone();
    // the frames shown, for presentation feedback's sequence numbers
    let mut shown: u64 = 0;
    event_loop.handle().insert_source(winit, move |event, _, app| match event {
        WinitEvent::Resized { size, .. } => {
            output.change_current_state(Some(Mode { size, refresh: 60_000 }), None, None, None);
            app.output_resized();
        }
        WinitEvent::Input(event) => app.on_input(event, false),
        WinitEvent::Redraw => {
            // the host paces this window, and a frame goes out as it is drawn: the timed commits due now are released first
            app.release_timers(&output, app.mono_now());
            let mut backend = backend.borrow_mut();
            // what changed (None: nothing) and the elements' states, once the frame is drawn
            let drawn = {
                let age = backend.buffer_age().unwrap_or(0);
                let Ok((renderer, mut fb)) = backend.bind() else { return };
                // While the session is locked only the locker's own picture is drawn: nothing of the session shows.
                let (elements, clear): (Vec<state::Elem>, [f32; 4]) = if app.locked {
                    (app.lock_elements(renderer, &output), [0.0, 0.0, 0.0, 1.0])
                } else {
                    (app.scene(renderer, &output), [0.05, 0.05, 0.08, 1.0])
                };
                // through the colour filter's shader while one is on (filter.rs)
                let elements = filter.through(renderer, &output, app.filter_matrix(), elements, clear);
                damage_tracker.render_output(renderer, &mut fb, age, &elements, clear).ok().map(|r| (r.damage.cloned(), r.states))
            };
            let (damage, mut states) = drawn.unzip();
            // the windows drawn in the colour filter's pass: their states are the pass's
            if let Some(states) = &mut states {
                filter.add_states_to(states);
            }
            // only what changed is sent on; a frame with no change at all is not even submitted
            let shown_now = match damage.flatten() {
                Some(d) => backend.submit(Some(&d)).is_ok(),
                None => states.is_some(),
            };
            drop(backend);
            if shown_now {
                app.lock_frame_shown(&output, app.lock_frame());
            }
            // an animation running: the next frame
            if app.animating() {
                app.wake();
            }
            // the host paces this window: its surfaces get their frame callbacks after each redraw (and the ones it covers
            // about one a second, frames.rs)
            // the feedback this frame answers, with the frame clock's time and no hardware flags (the host's vblanks are not
            // known here); its fifo updates are latched
            if let Some(states) = &states {
                app.update_primary_scanout(&output, states);
                let feedback = app.take_feedback(&output, states);
                shown += 1;
                let refresh = smithay::wayland::presentation::Refresh::fixed(timing::period(&output));
                let kind = smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::empty();
                timing::present(vec![feedback], app.mono_now(), refresh, shown, kind);
            }
            app.latched(&output);
            app.send_frames_on(&output, app.mono_now());
            app.refresh_space();
            app.foreign_refresh();
            app.workspaces_refresh();
            app.popups.cleanup();
            let _ = dh2.flush_clients();
        }
        WinitEvent::CloseRequested => app.quit(),
        _ => {}
    })?;

    // Replies go out after every pass of the loop, not only after a frame: while nothing is drawn (the idle case) a program
    // waiting on a round trip would otherwise wait until something else woke the loop (vkcube never got its window up).
    event_loop.run(None, &mut app, |app| app.turn_done())?;
    xwayland::remove_display_files(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check_options, split_args, switched_on};

    /// Help is asked for, or an option nobody knows is told, before anything opens (YGG-290); what a --run program is given is its
    /// own.
    #[test]
    fn options_are_known_or_told() {
        let check = |line: &str| {
            let args: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            check_options(&split_args(&args).0)
        };
        for known in [
            "",
            "--drm --run yggdrasil-panel",
            "--headless --outputs 2 --size 1600x900 --scale 1.5 --output 800x600@2@30",
            "--backend headless",
            "--backend=drm",
            "--run foot --help",
        ] {
            assert_eq!(check(known), Ok(false), "{known}");
        }
        assert_eq!(check("--help"), Ok(true));
        assert_eq!(check("--headless -h --run foot"), Ok(true));
        assert_eq!(check("--hepl"), Err("no option is called --hepl".into()));
        assert_eq!(check("foot"), Err("no option is called foot".into()));
        assert_eq!(check("--backend"), Err("--backend needs a value".into()));
        assert_eq!(check("--backend=x11"), Err("no backend is called x11".into()));
    }

    #[test]
    fn a_switch_is_on_unless_it_says_off() {
        // YGGDRASIL_COMPOSITOR_EXPLICIT_SYNC, YGGDRASIL_COMPOSITOR_CURSOR_PLANE, YGGDRASIL_COMPOSITOR_SCANOUT
        assert!(switched_on(None));
        assert!(switched_on(Some("1")));
        assert!(switched_on(Some("")));
        for off in ["0", "no", "OFF", " false "] {
            assert!(!switched_on(Some(off)), "{off}");
        }
    }

    #[test]
    fn options_come_before_the_programs() {
        let a: Vec<String> =
            ["--headless", "--size", "800x600", "--run", "foot", "-e", "true", "--run", "panel"].iter().map(|s| s.to_string()).collect();
        let (opts, run) = split_args(&a);
        assert_eq!(opts, ["--headless", "--size", "800x600"]);
        assert_eq!(run, vec![vec!["foot", "-e", "true"], vec!["panel"]]);
    }

    /// The signals blocked in the thread that starts a program (the hardware backend blocks them for its signalfd) are not
    /// blocked in the program.
    #[test]
    fn programs_started_take_the_end_signals() {
        let blocked_in_child = |plain: bool| {
            std::thread::spawn(move || {
                // SAFETY: the mask of this thread only
                unsafe {
                    let mut set: libc::sigset_t = std::mem::zeroed();
                    libc::sigemptyset(&mut set);
                    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                        libc::sigaddset(&mut set, s);
                    }
                    libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
                }
                let mut c = std::process::Command::new("/bin/sh");
                c.args(["-c", "grep SigBlk /proc/self/status"]);
                if plain {
                    super::plain_signals(&mut c);
                }
                let out = c.output().expect("sh runs");
                let line = String::from_utf8_lossy(&out.stdout).to_string();
                u64::from_str_radix(line.trim().trim_start_matches("SigBlk:").trim(), 16).expect("a mask")
            })
            .join()
            .unwrap()
        };
        let term = 1u64 << (libc::SIGTERM - 1);
        assert_ne!(blocked_in_child(false) & term, 0, "without it the mask is passed on");
        assert_eq!(blocked_in_child(true), 0, "nothing blocked");
    }
}
