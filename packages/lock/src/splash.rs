//! yggdrasil-splash: the screen between signing in and the desktop. The session starts it first thing; it covers every screen
//! with falling columns of characters in the accent colour (Labyrinth: purple) behind the operating system's logo, and fades
//! out once the top bar is up (at the latest after twelve seconds), so the start-up is never a black screen or a console.
//!
//! What it shows is chosen in Settings > Appearance > Boot screen (~/.config/yggdrasil/splash.conf):
//!   mode = animation | messages | picture | off      picture = /path/to/picture
//! "messages" shows what the session is starting (its log), "picture" a picture of your own, "off" nothing at all.
//! It takes no clicks and no keys: what is under it gets them.
//!
//! `yggdrasil-splash --screensaver` is the screensaver (the idle watcher starts it after the time set in Settings > Power and
//! ends it when you are back): the same falling characters, the logo fading away after a few seconds so nothing stands still
//! on the screen, or one of the scenes made of characters (scenes.rs; `scene` in ~/.config/yggdrasil/idle.conf). The key or
//! click that wakes it goes to it, not to the program underneath.
//!
//! `yggdrasil-splash --opening ...` is the lock screen's: how it opens after the right password (opening.rs).

// shared with the lock screen, which uses all of them; the splash only a picture loader and text
#[allow(dead_code)]
mod design;
#[allow(dead_code)]
mod draw;
#[allow(dead_code)]
mod opening;
#[allow(dead_code)]
mod osk;
mod pair;
#[allow(dead_code)]
mod rain;
#[allow(dead_code)]
mod readable;
mod scenes;
#[allow(dead_code)]
mod state;

use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use calloop::channel::{channel, Event as ChanEvent};
use calloop::timer::{TimeoutAction, Timer};
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use tiny_skia::{Pixmap, PixmapMut, PixmapPaint, Transform};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_callback::{self, WlCallback},
    wl_compositor::WlCompositor,
    wl_output::{self, WlOutput},
    wl_region::WlRegion,
    wl_registry,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::alpha_modifier::v1::client::{
    wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1, wp_alpha_modifier_v1::WpAlphaModifierV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use pair::Pair;
use rain::{bgra, blit_faded, clear, Atlas, Rain, FRAME, SLACK};

/// It shows at least this long, so it is seen (a fast start has the top bar up within a second).
const SHORTEST: Duration = Duration::from_millis(2500);
const LONGEST: Duration = Duration::from_secs(12);
const FADE: Duration = Duration::from_millis(450);

#[derive(Clone, PartialEq, Debug)]
enum Mode {
    Animation,
    Messages,
    Picture(std::path::PathBuf),
    Off,
    /// The lock screen opens.
    Opening,
    /// One of the screensaver's scenes.
    Scene(yggdrasil_scenes::Kind),
}

/// ~/.config/yggdrasil/splash.conf, as `key = value` lines.
fn mode_from(text: &str) -> Mode {
    let get = |k: &str| {
        text.lines().filter_map(|l| l.split('#').next()?.split_once('=')).find(|(a, _)| a.trim() == k).map(|(_, v)| v.trim().to_string())
    };
    match get("mode").as_deref() {
        Some("off") | Some("nothing") => Mode::Off,
        Some("messages") => Mode::Messages,
        Some("picture") => match get("picture").map(std::path::PathBuf::from).filter(|p| p.is_file()) {
            Some(p) => Mode::Picture(p),
            None => Mode::Animation,
        },
        _ => Mode::Animation,
    }
}

fn mode() -> Mode {
    mode_from(&std::fs::read_to_string(yggdrasil_conf::dirs::config().join("splash.conf")).unwrap_or_default())
}

struct Screen {
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    size: (u32, u32),
    configured: bool,
    bufs: Option<Pair>,
    pix: Option<Pixmap>,
    rain: Option<Rain>,
    scene: Option<scenes::Show>,
    /// The compositor's own see-through setting for this surface (the fade costs nothing with it); None without the protocol.
    alpha: Option<WpAlphaModifierSurfaceV1>,
    /// When the last frame was drawn.
    last: Option<Instant>,
}

struct App {
    qh: QueueHandle<App>,
    conn: Connection,
    compositor: WlCompositor,
    shm: WlShm,
    layer_shell: ZwlrLayerShellV1,
    screens: Vec<Screen>,
    mode: Mode,
    atlas: Option<Atlas>,
    logo: Option<Pixmap>,
    picture: Option<Pixmap>,
    font: Option<draw::Fonts>,
    started: Instant,
    fading: Option<Instant>,
    /// The lock screen's pictures, since when they are to be shown (None: not yet, the password is being checked), and whether the
    /// lock was told that the compositor has them.
    opening: Option<opening::Shown>,
    opened: Option<Instant>,
    told: bool,
    /// The screens' names, in the order of their globals (for the opening alone).
    names: Vec<(WlOutput, String)>,
    /// The screensaver: runs until it is ended, takes the input that wakes it, the logo fades away.
    screensaver: bool,
    /// A scene stands still, and only another moment of it is shown now and then: Reduce motion is on.
    still: bool,
    /// Set by a thread of its own once the compositor lists the top bar (asking it never holds up a frame).
    ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
    accent: (u8, u8, u8, u8),
    /// YGGDRASIL_SPLASH_STATS=1: the time between frames, printed at the end (for checking the pace).
    stats: Option<Vec<f32>>,
    draw_ms: Option<Vec<f32>>,
    done: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(App: WlCompositor);
delegate_noop!(App: ignore WlShm);
delegate_noop!(App: ignore WlShmPool);
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: WlRegion);
delegate_noop!(App: ZwlrLayerShellV1);
delegate_noop!(App: WpAlphaModifierV1);
delegate_noop!(App: WpAlphaModifierSurfaceV1);

impl Dispatch<WlOutput, ()> for App {
    fn event(app: &mut Self, o: &WlOutput, e: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = e {
            app.names.push((o.clone(), name));
        }
    }
}

/// The compositor has the opening's first pictures: the lock can unlock.
impl Dispatch<WlCallback, ()> for App {
    fn event(app: &mut Self, _: &WlCallback, e: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = e {
            app.opened = Some(Instant::now());
            let _ = std::io::stdout().write_all(b"t").and_then(|()| std::io::stdout().flush());
        }
    }
}

impl Dispatch<WlCallback, usize> for App {
    fn event(app: &mut Self, _: &WlCallback, e: wl_callback::Event, idx: &usize, _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = e {
            app.on_frame(*idx, qh);
        }
    }
}

impl Dispatch<WlBuffer, (usize, usize)> for App {
    fn event(app: &mut Self, _: &WlBuffer, e: wl_buffer::Event, idx: &(usize, usize), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = e {
            if let Some(b) = app.screens.get_mut(idx.0).and_then(|s| s.bufs.as_mut()) {
                b.released(idx.1);
            }
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, usize> for App {
    fn event(app: &mut Self, l: &ZwlrLayerSurfaceV1, e: zwlr_layer_surface_v1::Event, idx: &usize, _: &Connection, qh: &QueueHandle<Self>) {
        match e {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                l.ack_configure(serial);
                let i = *idx;
                if let Some(s) = app.screens.get_mut(i) {
                    if (width, height) != s.size && width > 0 && height > 0 {
                        s.size = (width, height);
                        s.bufs = None; // each destroyed, with the memory they were in
                        s.pix = None;
                        s.rain = None;
                        s.scene = None;
                    }
                    s.configured = true;
                }
                app.prepare(i, qh);
                app.draw(i);
            }
            zwlr_layer_surface_v1::Event::Closed => app.done = true,
            _ => {}
        }
    }
}

impl App {
    /// The screen's buffers and columns, once its size is known.
    fn prepare(&mut self, i: usize, qh: &QueueHandle<App>) {
        let (w, h) = self.screens[i].size;
        if w == 0 || h == 0 || self.screens[i].bufs.is_some() {
            return;
        }
        let Some(bufs) = Pair::new(&self.shm, qh, (w, h), |k| (i, k)) else { return };
        let rain = self.atlas.as_ref().map(|a| Rain::new(a, (w, h), rain::seed() ^ i as u64));
        let scene = if let Mode::Scene(kind) = self.mode { scenes::Show::new(kind, (w, h), rain::seed() ^ i as u64) } else { None };
        let s = &mut self.screens[i];
        s.scene = scene;
        s.bufs = Some(bufs);
        s.pix = if self.mode == Mode::Messages { Pixmap::new(w, h) } else { None };
        s.rain = rain;
    }

    /// The compositor is about to show its next frame on this screen (it says so once per refresh): draw now, in step with the
    /// screen, or, when the last one was drawn less than a frame's time ago (a 180 Hz screen asks 180 times a second), ask
    /// again for the refresh after this one. So the picture moves on at a steady pace on every refresh it changes on.
    fn on_frame(&mut self, i: usize, qh: &QueueHandle<App>) {
        let pace = match self.mode {
            Mode::Messages => Duration::from_millis(250),
            Mode::Scene(_) => scenes::FRAME,
            _ => FRAME,
        };
        let Some(s) = self.screens.get_mut(i) else { return };
        if s.last.map(|t| t.elapsed() + SLACK >= pace).unwrap_or(true) {
            self.draw(i);
        } else {
            // a refresh with nothing new on this surface may not be drawn by the compositor at all, and then its frame callback
            // comes a refresh late (a 22 ms frame now and then): one pixel marked as changed keeps it on the screen's rhythm
            s.surface.damage_buffer(0, 0, 1, 1);
            s.surface.frame(qh, i);
            s.surface.commit();
        }
    }

    /// How far the fade-out has gone (1 = fully shown).
    fn shown(&self) -> f32 {
        match self.fading {
            Some(t) => 1.0 - (t.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0),
            None => 1.0,
        }
    }

    fn draw(&mut self, i: usize) {
        let t0 = Instant::now();
        self.draw_inner(i);
        if let Some(v) = self.draw_ms.as_mut() {
            v.push(t0.elapsed().as_secs_f32() * 1000.0);
        }
    }

    fn draw_inner(&mut self, i: usize) {
        let shown = self.shown();
        let accent = self.accent;
        let qh = self.qh.clone();
        let s = &mut self.screens[i];
        if !s.configured || self.opening.is_some() && self.opened.is_none() {
            return;
        }
        let Some((buffer, bytes, which)) = s.bufs.as_mut().and_then(Pair::take) else { return }; // both still on screen: wait for one
        let (w, h) = s.size;
        let now = Instant::now();
        let dt = s.last.map(|t| (now - t).as_secs_f32()).unwrap_or(0.0).min(0.1);
        if dt > 0.0 && self.stats.is_some() {
            if let Some(v) = self.stats.as_mut() {
                v.push(dt * 1000.0);
            }
        }
        if s.last.is_none() {
            eprintln!("yggdrasil-splash: first frame on screen {i} after {} ms", self.started.elapsed().as_millis());
        }
        s.last = Some(now);
        let mut changed = None;
        match &self.mode {
            Mode::Messages => {
                // text changes rarely: drawn on a picture of its own, then copied over in the buffer's byte order
                let Some(pix) = s.pix.as_mut() else { return };
                pix.fill(tiny_skia::Color::from_rgba8(5, 3, 10, 255));
                if let Some(f) = &self.font {
                    let text = std::fs::read_to_string(yggdrasil_conf::dirs::state().join("session-output.log")).unwrap_or_default();
                    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
                    let fit = ((h as f32 - 80.0) / 22.0) as usize;
                    let (r, g, b, _) = accent;
                    for (k, l) in lines.iter().rev().take(fit).rev().enumerate() {
                        let clean: String = l.chars().filter(|c| !c.is_control()).collect();
                        draw::draw_text(pix, &f.regular, 15.0, 40.0, 50.0 + k as f32 * 22.0, (r, g, b, 255), &clean);
                    }
                }
                for (d, src) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(pix.data().as_chunks::<4>().0) {
                    d[0] = src[2];
                    d[1] = src[1];
                    d[2] = src[0];
                    d[3] = src[3];
                }
            }
            Mode::Picture(_) => {
                let Some(mut pix) = PixmapMut::from_bytes(bytes, w, h) else { return };
                pix.fill(tiny_skia::Color::from_rgba8(10, 3, 5, 255)); // (5, 3, 10) with red and blue swapped
                {
                    if let Some(p) = &self.picture {
                        let k = (w as f32 * 0.9 / p.width() as f32).min(h as f32 * 0.9 / p.height() as f32).min(1.0);
                        let (pw, ph) = (p.width() as f32 * k, p.height() as f32 * k);
                        let paint = PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
                        pix.draw_pixmap(
                            0,
                            0,
                            p.as_ref(),
                            &paint,
                            Transform::from_row(k, 0.0, 0.0, k, (w as f32 - pw) / 2.0, (h as f32 - ph) / 2.0),
                            None,
                        );
                    }
                }
            }
            Mode::Scene(_) => {
                // (without a font there are no characters: a black screen saves it too)
                let Some(scene) = s.scene.as_mut() else { return clear_black(bytes, &s.surface, buffer, (w, h)) };
                let t = self.started.elapsed();
                // Reduce motion: one moment of the scene, a minute later the next
                let t = if self.still { scenes::STILL * (t.as_secs() / scenes::STILL.as_secs()) as u32 } else { t };
                changed = Some(scene.draw(which, bytes, (w, h), t));
            }
            Mode::Opening => {
                let (Some(o), Some(since)) = (&self.opening, self.opened) else { return };
                if o.screens[i].size != (w, h) {
                    return; // (the lock does without)
                }
                // (it stands still until every screen has it and the lock was told)
                let t = if self.told { since.elapsed().as_secs_f32() / o.time().as_secs_f32() } else { 0.0 };
                o.draw(i, bytes, t);
            }
            _ => {
                clear(bytes, rain::GROUND);
                if let (Some(atlas), Some(rain)) = (&self.atlas, &mut s.rain) {
                    // frames come at a steady pace now; one that came late (dt of two frames) moves two steps
                    rain.fall((dt / FRAME.as_secs_f32()).round().max(1.0));
                    rain.draw(atlas, bytes, (w, h), None);
                }
                if let Some(l) = &self.logo {
                    // as the screensaver the logo fades away between 4 and 6 seconds: nothing stands still to mark the screen
                    let k = if self.screensaver {
                        (256.0 * (1.0 - ((self.started.elapsed().as_secs_f32() - 4.0) / 2.0).clamp(0.0, 1.0))) as u32
                    } else {
                        256
                    };
                    blit_faded(bytes, w, h, l, ((w - l.width().min(w)) / 2) as i32, ((h - l.height().min(h)) / 2) as i32, k);
                }
            }
        }
        // the fade: everything towards transparent, so the desktop shows through. The compositor does it when it can (one
        // number per frame); else every pixel here
        if let Some(a) = &s.alpha {
            a.set_multiplier((shown.clamp(0.0, 1.0) as f64 * u32::MAX as f64) as u32);
        } else {
            rain::fade(bytes, (shown * 256.0) as u32);
        }
        s.surface.attach(Some(buffer), 0, 0);
        match changed {
            Some(parts) => parts.iter().for_each(|&(x, y, w, h)| s.surface.damage_buffer(x, y, w, h)),
            None => s.surface.damage_buffer(0, 0, w as i32, h as i32),
        }
        if !self.still {
            s.surface.frame(&qh, i);
        }
        s.surface.commit();
        if self.opening.is_some() && !self.told && self.screens.iter().all(|s| s.last.is_some()) {
            self.told = true;
            self.conn.display().sync(&qh, ());
        }
    }

    /// Reduce motion: the scene's next moment, when its time has come.
    fn next_still(&mut self) {
        for i in 0..self.screens.len() {
            if self.screens[i].last.is_some_and(|t| t.elapsed() >= scenes::STILL) {
                self.draw(i);
            }
        }
    }

    /// The desktop is ready once Yggdrasil's top bar is on a screen (the compositor lists its layer, through yggdrasil-wm).
    fn desktop_ready() -> bool {
        yggdrasil_wm::Desk::detect().and_then(|d| d.has_layer("yggdrasil-panel")).unwrap_or(false)
    }
}

fn clear_black(bytes: &mut [u8], surface: &WlSurface, buffer: &WlBuffer, (w, h): (u32, u32)) {
    clear(bytes, rain::GROUND);
    surface.attach(Some(buffer), 0, 0);
    surface.damage_buffer(0, 0, w as i32, h as i32);
    surface.commit();
}

fn main() {
    let launched = Instant::now();
    let screensaver = std::env::args().any(|a| a == "--screensaver");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opening = args.split_first().filter(|(first, _)| *first == "--opening").map(|(_, screens)| {
        let memory = std::io::stdin().as_fd().try_clone_to_owned().map(std::fs::File::from);
        memory.ok().and_then(|m| opening::Shown::read(screens, &m)).unwrap_or_else(|| std::process::exit(2))
    });
    // the screensaver has a choice of its own (the one in splash.conf is for after signing in)
    let scene = || {
        let conf = std::fs::read_to_string(yggdrasil_conf::dirs::config().join("idle.conf")).unwrap_or_default();
        yggdrasil_scenes::Kind::chosen(&conf).map_or(Mode::Animation, Mode::Scene)
    };
    let mode = match (&opening, screensaver) {
        (Some(_), _) => Mode::Opening,
        (None, true) => scene(),
        (None, false) => mode(),
    };
    if mode == Mode::Off {
        return;
    }
    eprintln!("yggdrasil-splash: {mode:?}");
    let Ok(conn) = Connection::connect_to_env() else {
        eprintln!("yggdrasil-splash: no Wayland display");
        return;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<App>(&conn) else {
        eprintln!("yggdrasil-splash: the compositor did not answer");
        return;
    };
    let qh = queue.handle();
    let (Ok(compositor), Ok(shm), Ok(layer_shell)) = (
        globals.bind::<WlCompositor, _, _>(&qh, 1..=6, ()),
        globals.bind::<WlShm, _, _>(&qh, 1..=1, ()),
        globals.bind::<ZwlrLayerShellV1, _, _>(&qh, 1..=4, ()),
    ) else {
        eprintln!("yggdrasil-splash: the compositor has no layer shell");
        return;
    };
    let still = matches!(mode, Mode::Scene(_)) && yggdrasil_conf::PanelConf::load().reduce_motion;
    let alpha_mgr: Option<WpAlphaModifierV1> = globals.bind(&qh, 1..=1, ()).ok();
    let accent = design::accent(None);
    let mut app = App {
        qh: qh.clone(),
        conn: conn.clone(),
        compositor,
        shm,
        layer_shell,
        screens: vec![],
        atlas: if matches!(mode, Mode::Animation) {
            let t = Instant::now();
            let a = Atlas::new(accent);
            eprintln!("yggdrasil-splash: characters ready in {} ms", t.elapsed().as_millis());
            a
        } else {
            None
        },
        // (none over a scene)
        logo: if matches!(mode, Mode::Scene(_)) { None } else { rain::logo().map(bgra) },
        picture: if let Mode::Picture(p) = &mode { design::load_picture(p).map(bgra) } else { None },
        font: if mode == Mode::Messages { draw::Fonts::load() } else { None },
        mode,
        started: launched,
        fading: None,
        opening,
        opened: None,
        told: false,
        names: vec![],
        screensaver,
        still,
        ready: Default::default(),
        accent,
        stats: std::env::var_os("YGGDRASIL_SPLASH_STATS").map(|_| vec![]),
        draw_ms: std::env::var_os("YGGDRASIL_SPLASH_STATS").map(|_| vec![]),
        done: false,
    };
    // one covering surface per screen, above everything, taking no clicks
    let outputs: Vec<u32> = globals.contents().with_list(|l| l.iter().filter(|g| g.interface == "wl_output").map(|g| g.name).collect());
    // (a screen says its name with version 4)
    let version = if app.opening.is_some() { 4 } else { 1 };
    let mut outputs: Vec<WlOutput> = outputs.iter().map(|&name| globals.registry().bind(name, version, &qh, ())).collect();
    if let Some(o) = &app.opening {
        // those that there is a picture for, in the pictures' order
        let wanted: Vec<String> = o.screens.iter().map(|s| s.name.clone()).collect();
        let _ = queue.roundtrip(&mut app);
        let named = |name: &String| app.names.iter().find(|n| n.1 == *name).map(|n| n.0.clone());
        let Some(found) = wanted.iter().map(named).collect() else { return };
        outputs = found;
    }
    for output in outputs {
        let surface = app.compositor.create_surface(&qh, ());
        let idx = app.screens.len();
        let layer = app.layer_shell.get_layer_surface(
            &surface,
            Some(&output),
            zwlr_layer_shell_v1::Layer::Overlay,
            "yggdrasil-splash".into(),
            &qh,
            idx,
        );
        layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer.set_exclusive_zone(-1);
        let alpha = alpha_mgr.as_ref().map(|m| m.get_surface(&surface, &qh, ()));
        if screensaver {
            // it takes the keyboard and every click: what wakes it must not reach the program underneath
            layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        } else {
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            let region = app.compositor.create_region(&qh, ());
            surface.set_input_region(Some(&region));
            region.destroy();
        }
        surface.commit();
        app.screens.push(Screen {
            surface,
            layer,
            size: (0, 0),
            configured: false,
            bufs: None,
            pix: None,
            rain: None,
            scene: None,
            alpha,
            last: None,
        });
    }
    let Ok(mut event_loop) = EventLoop::<App>::try_new() else { return };
    if WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).is_err() {
        return;
    }
    // the lock's word that the pictures are to be shown, or its end without one
    if app.opening.is_some() {
        let (tx, word) = channel::<bool>();
        let line = std::io::stdout().as_fd().try_clone_to_owned().map(std::fs::File::from);
        std::thread::spawn(move || tx.send(line.is_ok_and(|mut l| l.read(&mut [0]).is_ok_and(|n| n == 1))));
        let _ = event_loop.handle().insert_source(word, |e, _, app: &mut App| match e {
            ChanEvent::Msg(true) => {
                app.opened = Some(Instant::now());
                (0..app.screens.len()).for_each(|i| app.draw(i));
            }
            ChanEvent::Msg(false) => app.done = true,
            ChanEvent::Closed => {}
        });
    }
    // whether the top bar is up, asked in the background four times a second (not for the screensaver: it runs until ended)
    let signs_in = !screensaver && app.opening.is_none();
    if signs_in {
        let ready = app.ready.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SHORTEST);
            while !App::desktop_ready() {
                std::thread::sleep(Duration::from_millis(250));
            }
            ready.store(true, std::sync::atomic::Ordering::Release);
            eprintln!("yggdrasil-splash: the top bar is up");
        });
    }
    // the fade starts once it is (or when it takes too long); frames themselves come from the compositor's frame callbacks
    let _ = event_loop.handle().insert_source(Timer::from_duration(Duration::from_millis(20)), move |_, _, app: &mut App| {
        if signs_in && app.fading.is_none() && (app.started.elapsed() > LONGEST || app.ready.load(std::sync::atomic::Ordering::Acquire)) {
            app.fading = Some(Instant::now());
        }
        if app.fading.map(|t| t.elapsed() > FADE).unwrap_or(false) {
            if !app.done {
                let frames = app.screens.iter().filter(|s| s.last.is_some()).count();
                eprintln!(
                    "yggdrasil-splash: shown on {frames} of {} screens for {} ms",
                    app.screens.len(),
                    app.started.elapsed().as_millis()
                );
            }
            app.done = true;
        }
        app.done |= app.opening.as_ref().zip(app.opened).is_some_and(|(o, since)| app.told && since.elapsed() >= o.time());
        if app.still {
            app.next_still();
        }
        // (nothing to do while a password is checked, which can take long, and the screensaver only ever waits to be ended)
        TimeoutAction::ToDuration(match app.opening.is_some() && app.opened.is_none() {
            true => FADE,
            false if app.screensaver => Duration::from_secs(1),
            false => Duration::from_millis(20),
        })
    });
    while !app.done {
        if event_loop.dispatch(None, &mut app).is_err() {
            break;
        }
        // ended by the compositor for a mistake in the protocol (the Wayland source tells the loop only of the socket's errors)
        if conn.protocol_error().is_some() {
            break;
        }
        let _ = conn.flush();
    }
    if let Some(mut v) = app.draw_ms.take() {
        v.sort_by(|a, b| a.total_cmp(b));
        if !v.is_empty() {
            let pct = |p: f32| v[((v.len() - 1) as f32 * p) as usize];
            eprintln!("drawing a frame takes: median {:.1} ms  95% {:.1}  max {:.1}", pct(0.5), pct(0.95), v[v.len() - 1]);
        }
    }
    if let Some(mut v) = app.stats.take() {
        v.sort_by(|a, b| a.total_cmp(b));
        if !v.is_empty() {
            let pct = |p: f32| v[((v.len() - 1) as f32 * p) as usize];
            eprintln!(
                "frames {}  ms between: median {:.1}  95% {:.1}  99% {:.1}  max {:.1}",
                v.len(),
                pct(0.5),
                pct(0.95),
                pct(0.99),
                v[v.len() - 1]
            );
        }
    }
    for s in &app.screens {
        s.layer.destroy();
        s.surface.destroy();
    }
    let _ = conn.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_is_read_from_the_file() {
        assert_eq!(mode_from(""), Mode::Animation, "nothing chosen: the animation");
        assert_eq!(mode_from("mode = off\n"), Mode::Off);
        assert_eq!(mode_from("mode = messages # what starts\n"), Mode::Messages);
        assert_eq!(mode_from("mode = picture\npicture = /no/such/file.png\n"), Mode::Animation, "a missing picture: the animation");
        let f = std::env::temp_dir().join(format!("ygg-splash-{}.png", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        assert_eq!(mode_from(&format!("mode = picture\npicture = {}\n", f.display())), Mode::Picture(f.clone()));
        let _ = std::fs::remove_file(&f);
    }
}
