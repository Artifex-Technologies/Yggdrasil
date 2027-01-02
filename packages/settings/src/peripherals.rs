//! Settings > Peripherals: the Mouse and Keyboard pages.
//!
//! - **Mouse**: pointer speed, acceleration (adaptive or flat), scroll speed, natural scrolling and the main button's side, for
//!   every mouse and, where the compositor lists its mice, per mouse; Find my mouse.
//! - **Keyboard**: how soon and how fast a held key repeats, Num Lock at sign-in (on, off or as it was left), the layout (the system's, for every account: `localectl`), and
//!   "Keyboard and mouse lights off while dimmed" (idle.conf's `lights_off`, moved here from Power).
//! - **Lights, DPI and polling rate**, only when there is something to show: Razer devices through OpenRazer's daemon
//!   (razer.rs), each with its lighting zones (brightness, effect, colour) and, for a mouse, its DPI, polling rate and battery;
//!   keyboards on the Keyboard page, mice and mouse mats on the Mouse page. Logitech (Solaar), Corsair (ckb-next) and the other
//!   tools Agora offers get a row that opens them when installed. With none of it installed, a line points to Agora.
//!
//! The mouse and keyboard settings go to ~/.config/yggdrasil/input.conf (yggdrasil-wm's `input`), which the session reads at
//! every start, and to the running compositor at once (`Desk::apply_input`). Everything that asks something of the system runs
//! on a background thread; the page never waits.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use yggdrasil_conf::lighting::{self, Colours, Effect as LightEffect, Light, LightingConf, Speed as LightSpeed};
use yggdrasil_ui::theme::Palette;
use yggdrasil_wm::input::{self, Accel, InputConf, Pointer};

use crate::razer::{self, Change};
use crate::{sys, ui};

/// What tells the login screen, which cannot read input.conf, that Num Lock at sign-in was changed: the arguments for pkexec (None: it
/// was not). Its own state is not kept there, so Remember is on.
fn login_screen_numlock(before: &InputConf, now: &InputConf) -> Option<[&'static str; 3]> {
    let choice = |c: &InputConf| c.numlock.unwrap_or_default();
    (choice(before) != choice(now)).then(|| {
        let [flag, word] = yggdrasil_conf::greeter::numlock_args(choice(now) != input::NumLock::Off);
        [yggdrasil_conf::display::SYSTEM_HELPER, flag, word]
    })
}

/// The choices for Num Lock at sign-in, in the order they are shown, and their words.
const NUMLOCKS: [input::NumLock; 3] = [input::NumLock::On, input::NumLock::Off, input::NumLock::Remember];
const NUMLOCK_WORDS: [&str; 3] = ["On", "Off", "Remember"];

/// Programs that set up devices of other makers: (program, title, what it is). A row opens each one installed.
/// Other makers' own tools, offered when installed, for what this page does not do yet (receivers, macros, button mapping).
/// None is a lighting app: lighting is set here, so nobody is sent to another program for it.
const TOOLS: [(&str, &str, &str); 3] = [
    ("solaar", "Logitech devices", "Solaar: receivers, battery, and the devices' own settings"),
    ("ckb-next", "Corsair keyboards and mice", "ckb-next: macros, keys, and DPI"),
    ("piper", "Gaming mouse buttons", "Piper: Logitech, SteelSeries, Roccat, and others"),
];
const OPENRAZER: &str = "openrazer-daemon";
/// How long a colour must stay put in the picker before it is sent (it changes on every pixel of a drag).
const COLOUR_SETTLE: Duration = Duration::from_millis(400);
/// The Razer devices are read again this often while their page is open (battery, changes made elsewhere).
const REREAD: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sub {
    Main,
    Mouse,
    Keyboard,
    Lighting,
}

/// OpenRazer's state.
#[derive(Clone, Debug)]
enum Razer {
    Loading(Instant),
    /// openrazer-daemon is not installed
    Missing,
    /// installed, not running
    Stopped,
    Devices(Vec<razer::Device>),
    Failed(String),
}

/// The system's keyboard layout (localectl's X11 settings).
#[derive(Clone, Debug, Default, PartialEq)]
struct Layout {
    layout: String,
    variant: String,
    model: String,
    options: String,
}

/// Software this computer's devices ask for that is not installed (yggdrasil-device-offers --json).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceOffer {
    pub id: String,
    pub name: String,
    pub note: String,
    pub components: Vec<String>,
    /// "Don't ask again" was answered: it is not offered by itself any more.
    pub never: bool,
}

/// The device-offers program (packages/device-offers, installed by Agora's package off the PATH): what it offers, installing
/// one, undoing "Don't ask again".
const OFFERS: &str = "/usr/lib/yggdrasil/device-offers";

/// `yggdrasil-device-offers --json`'s list; nothing for anything else.
pub fn parse_offers(json: &str) -> Vec<DeviceOffer> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);
    let text =
        |o: &serde_json::Value, k: &str| o[k].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(200).collect::<String>();
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|o| o["id"].as_str().is_some_and(|i| !i.is_empty()))
                .map(|o| DeviceOffer {
                    id: text(o, "id"),
                    name: text(o, "name"),
                    note: text(o, "note"),
                    components: o["components"]
                        .as_array()
                        .map(|c| c.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                        .unwrap_or_default(),
                    never: o["never"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read_offers() -> Vec<DeviceOffer> {
    sys::run(OFFERS, &["--json"]).map(|j| parse_offers(&j)).unwrap_or_default()
}

enum Msg {
    /// The compositor's mice (None: it cannot list them).
    Mice(Option<Vec<String>>),
    /// Whether there is a touchpad.
    Touchpad(bool),
    Offers(Vec<DeviceOffer>),
    Razer(Razer),
    Layout(Option<Layout>),
    /// What a change said: an error, or a note.
    Note(String, bool),
}

/// The compositor the session runs on, as far as these pages care.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Comp {
    Own,
    Other,
}

fn compositor() -> Comp {
    if crate::fixture::get().is_some() || sys::desk().is_some() {
        Comp::Own
    } else {
        Comp::Other
    }
}

/// A program is installed (the fixture's list in a made-up system).
fn installed(program: &str) -> bool {
    if let Some(f) = crate::fixture::get() {
        return f.tools.iter().any(|t| t == program);
    }
    ["/usr/bin", "/usr/local/bin"].iter().any(|d| std::path::Path::new(d).join(program).is_file())
}

pub struct State {
    pub sub: Sub,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    conf: InputConf,
    acting: crate::acting_ui::State,
    /// The last settings given to the compositor, and which change is the newest (an older one still on its way is skipped).
    applied: Arc<Mutex<InputConf>>,
    generation: Arc<AtomicU64>,
    mice: Option<Vec<String>>,
    touchpad: bool,
    comp: Comp,
    razer: Razer,
    razer_read: Instant,
    /// A worker that makes the Razer changes in the order asked (started at the first one).
    razer_tx: Option<Sender<(String, Change)>>,
    /// Lighting: the choice as the page shows it, the text in each colour field (by device name, "" for every device, and
    /// whether it is the second colour), and since when a change waits to be saved and sent (a colour being picked settles
    /// first).
    lighting: Option<LightingConf>,
    light_text: std::collections::HashMap<(String, bool), String>,
    light_dirty: Option<Instant>,
    layout: Option<Layout>,
    lights_off: bool,
    tools: Vec<usize>,
    openrazer: bool,
    note: Option<(String, bool)>,
    try_text: String,
    /// The star key's group (read when the Keyboard page is first shown)
    star: Option<crate::starkey::State>,
    offers: Vec<DeviceOffer>,
    /// An offer being installed or asked about again (its id): its buttons wait.
    offer_busy: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        let (tx, rx) = channel();
        State {
            sub: Sub::Main,
            tx,
            rx,
            conf: InputConf::default(),
            applied: Arc::default(),
            generation: Arc::default(),
            mice: None,
            touchpad: false,
            comp: Comp::Other,
            razer: Razer::Loading(Instant::now()),
            razer_read: Instant::now(),
            razer_tx: None,
            lighting: None,
            light_text: Default::default(),
            light_dirty: None,
            layout: None,
            lights_off: true,
            tools: vec![],
            openrazer: false,
            note: None,
            try_text: String::new(),
            star: None,
            acting: Default::default(),
            offers: vec![],
            offer_busy: None,
        }
    }
}

impl State {
    /// For the size test: keys that act as another, and the window that changes one.
    #[cfg(test)]
    pub fn acts(&mut self) {
        self.conf.acting = [(58, 29), (99, 0), (229, 228)].into();
        self.acting.chosen();
    }

    /// Opening on one of its pages.
    pub fn on(sub: Sub) -> State {
        State { sub, ..Default::default() }
    }

    /// Reads everything again: the settings file and the installed tools at once (small), the rest in the background.
    pub fn open(&mut self, ctx: &egui::Context) {
        self.conf = InputConf::load();
        *self.applied.lock().unwrap_or_else(|e| e.into_inner()) = self.conf.clone();
        self.lights_off = sys::lights_off();
        self.tools = (0..TOOLS.len()).filter(|&i| installed(TOOLS[i].0)).collect();
        self.openrazer = installed(OPENRAZER);
        self.comp = compositor();
        self.note = None;
        self.read_razer(ctx);
        let (tx, c) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Mice(read_mice()));
            let _ = tx.send(Msg::Touchpad(read_touchpad()));
            let _ = tx.send(Msg::Layout(read_layout()));
            let _ = tx.send(Msg::Offers(read_offers()));
            c.request_repaint();
        });
    }

    fn read_razer(&mut self, ctx: &egui::Context) {
        if !matches!(self.razer, Razer::Devices(_)) {
            self.razer = Razer::Loading(Instant::now());
        }
        self.razer_read = Instant::now();
        let (tx, c, installed) = (self.tx.clone(), ctx.clone(), self.openrazer);
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Razer(read_razer(installed)));
            c.request_repaint();
        });
    }

    /// Takes what the background threads found, and sends a colour that has settled.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Mice(m) => self.mice = m,
                Msg::Touchpad(there) => self.touchpad = there,
                Msg::Offers(o) => {
                    self.offers = o;
                    self.offer_busy = None;
                }
                Msg::Razer(r) => self.razer = r,
                Msg::Layout(l) => self.layout = l,
                Msg::Note(n, error) => self.note = (!n.is_empty()).then_some((n, error)),
            }
        }
        if let Some(at) = self.light_dirty {
            if at.elapsed() >= COLOUR_SETTLE && !ctx.input(|i| i.pointer.any_down()) {
                self.light_dirty = None;
                self.apply_lighting(ctx);
            } else {
                ctx.request_repaint_after(COLOUR_SETTLE);
            }
        }
        // the Razer devices are read again now and then while a page that shows them is open (not while a colour is picked)
        let showing = matches!(self.sub, Sub::Mouse | Sub::Keyboard | Sub::Lighting);
        if showing && self.light_dirty.is_none() && self.razer_read.elapsed() >= REREAD && matches!(self.razer, Razer::Devices(_)) {
            let idle = !ctx.input(|i| i.pointer.any_down()) && ctx.input(|i| i.viewport().focused != Some(false));
            if idle {
                self.read_razer(ctx);
            }
        }
        if showing {
            ctx.request_repaint_after(REREAD);
        }
    }

    /// Saves the settings and gives them to the compositor (in the background, newest last).
    fn apply_input(&mut self, now: InputConf, ctx: &egui::Context) {
        self.conf = now.clone();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (latest, applied, tx, c) = (self.generation.clone(), self.applied.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut before = applied.lock().unwrap_or_else(|e| e.into_inner());
            if latest.load(Ordering::SeqCst) != generation {
                return; // a newer change follows with everything in it
            }
            let r = if crate::fixture::get().is_some() {
                // a made-up system takes it and changes nothing (the pictures of the page have no message in them)
                Ok(())
            } else {
                // (another login screen has no such helper)
                let handed = login_screen_numlock(&before, &now).filter(|args| std::path::Path::new(args[0]).exists());
                now.save()
                    .and_then(|_| match sys::desk() {
                        // the compositor reads input.conf again
                        Some(d) => d.reload(),
                        // no compositor of ours: kept for the next sign-in
                        None => Ok(()),
                    })
                    .and_then(|_| handed.map_or(Ok(()), |args| sys::act("pkexec", &args)))
            };
            *before = now;
            let _ = tx.send(match r {
                Ok(()) => Msg::Note(String::new(), false),
                Err(e) => Msg::Note(e, true),
            });
            c.request_repaint();
        });
    }

    fn razer_change(&mut self, ctx: &egui::Context, id: &str, change: Change) {
        // shown at once; read again if the device refused it
        if let Razer::Devices(list) = &mut self.razer {
            if let Some(d) = list.iter_mut().find(|d| d.id == id) {
                match &change {
                    Change::Brightness(z, b) => d.zones.iter_mut().filter(|x| x.kind == *z).for_each(|x| x.brightness = Some(*b)),
                    Change::Effect(z, e, paint, m) => d.zones.iter_mut().filter(|x| x.kind == *z).for_each(|x| {
                        x.effect = Some(*e);
                        (x.colours, x.color, x.color2) = (paint.colours, paint.first, paint.second);
                        if e.has_speed() {
                            x.speed = Some(m.speed_number() as i32);
                        }
                        if *e == razer::Effect::Wave {
                            x.wave_dir = Some(m.wave_number());
                        }
                    }),
                    Change::Dpi(v) => {
                        if let Some(dpi) = &mut d.dpi {
                            (dpi.x, dpi.y) = (*v, *v);
                        }
                    }
                    Change::Poll(r) => {
                        if let Some(p) = &mut d.poll {
                            p.0 = *r;
                        }
                    }
                }
            }
        }
        let tx = self.razer_tx.get_or_insert_with(|| {
            let (tx, rx) = channel::<(String, Change)>();
            let (back, c) = (self.tx.clone(), ctx.clone());
            let installed = self.openrazer;
            std::thread::spawn(move || {
                let mut bus = None;
                // ends when the page's state goes (its sender with it)
                while let Ok((id, change)) = rx.recv() {
                    let r = if crate::fixture::get().is_some() {
                        Ok(())
                    } else {
                        if bus.is_none() {
                            bus = razer::session().ok();
                        }
                        match &bus {
                            Some(b) => razer::apply_on(b, &id, &change),
                            None => Err("Couldn't connect to the session bus.".into()),
                        }
                    };
                    if let Err(e) = r {
                        let _ = back.send(Msg::Note(e, true));
                        let _ = back.send(Msg::Razer(read_razer(installed)));
                        c.request_repaint();
                    }
                }
            });
            tx
        });
        let _ = tx.send((id.to_string(), change));
    }

    /// The Peripherals page itself: the way to Mouse and Keyboard.
    pub fn main_page(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let razer_mice = self.razer_devices(|d| d.is_mouse_side()).next().is_some();
        let razer_keys = self.razer_devices(|d| d.is_keyboard_side()).next().is_some();
        let mut go = None;
        ui::group(ui, pal, None, |ui| {
            let mouse = if razer_mice {
                "Pointer speed, acceleration, scrolling, buttons, DPI, and polling rate"
            } else {
                "Pointer speed, acceleration, scrolling, and buttons"
            };
            if ui::nav_row(ui, pal, true, "Mouse", Some(mouse), |_| {}) {
                go = Some(Sub::Mouse);
            }
            let keys = if razer_keys {
                "Key repeat, layout, shortcuts, spelling, and languages"
            } else {
                "Key repeat, layout, lights off while dimmed, shortcuts, spelling, and languages"
            };
            if ui::nav_row(ui, pal, false, "Keyboard", Some(keys), |_| {}) {
                go = Some(Sub::Keyboard);
            }
            if ui::nav_row(ui, pal, false, "Lighting", Some("Color and effects for keyboard, mouse, and other lights"), |_| {}) {
                go = Some(Sub::Lighting);
            }
        });
        // Razer devices that are neither (a headset, a dock, a chroma stand): their lights here
        let others: Vec<razer::Device> = self.razer_devices(|d| !d.is_mouse_side() && !d.is_keyboard_side()).cloned().collect();
        let ctx = ui.ctx().clone();
        for d in &others {
            self.razer_device(ui, pal, &ctx, d);
        }
        self.offers_group(ui, pal, &ctx);
        if let Some(s) = go {
            self.sub = s;
        }
    }

    /// Device software: what this computer's devices ask for that is not installed, as the sign-in offer says it, with Install;
    /// the ones answered "Don't ask again" with Ask again.
    fn offers_group(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        if self.offers.is_empty() {
            return;
        }
        let mut act: Option<(&'static str, String)> = None;
        ui::group(ui, pal, Some("Device software"), |ui| {
            for (n, o) in self.offers.iter().enumerate() {
                let what = if o.note.is_empty() { format!("Not installed: {}.", o.components.join(", ")) } else { o.note.clone() };
                let sub = if o.never { format!("{what} You chose not to be asked again.") } else { what };
                let free = self.offer_busy.is_none();
                ui::row(ui, pal, n == 0, &o.name, Some(&sub), |ui| {
                    if ui
                        .add_enabled(
                            free,
                            egui::Button::new(if self.offer_busy.as_deref() == Some(&o.id) { "Working…" } else { "Install" }),
                        )
                        .clicked()
                    {
                        act = Some(("--install", o.id.clone()));
                    }
                    if o.never
                        && ui
                            .add_enabled(free, egui::Button::new("Ask again"))
                            .on_hover_text("Offer this again when it isn't installed")
                            .clicked()
                    {
                        act = Some(("--ask-again", o.id.clone()));
                    }
                });
            }
        });
        if let Some((what, id)) = act {
            self.offer_busy = Some(id.clone());
            let (tx, c) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                // installing asks for the password in the desktop's password box and says how it went in a notification
                if let Err(e) = sys::act(OFFERS, &[what, &id]) {
                    let _ = tx.send(Msg::Note(if e.is_empty() { "That didn't work.".into() } else { e }, true));
                }
                let _ = tx.send(Msg::Offers(read_offers()));
                c.request_repaint();
            });
        }
        self.note(ui, pal);
    }

    fn razer_devices(&self, keep: impl Fn(&razer::Device) -> bool) -> impl Iterator<Item = &razer::Device> {
        let list: &[razer::Device] = match &self.razer {
            Razer::Devices(l) => l,
            _ => &[],
        };
        list.iter().filter(move |d| keep(d))
    }

    fn note(&self, ui: &mut egui::Ui, pal: &Palette) {
        if let Some((n, error)) = &self.note {
            ui.add_space(6.0);
            ui.label(RichText::new(n).size(12.5).color(if *error { pal.red } else { pal.dim }));
        }
    }

    /// Settings > Peripherals > Mouse.
    pub fn mouse_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        self.note(ui, pal);
        let mut conf = self.conf.clone();
        let mut commit = false;
        ui::group(ui, pal, Some("All mice"), |ui| {
            let base = Pointer::default();
            commit |= pointer_rows(ui, pal, &mut conf.all, &base, true);
            if !conf.all.is_empty() {
                ui::row(
                    ui,
                    pal,
                    false,
                    "Reset to defaults",
                    Some("The speed and scrolling of the mouse itself, with acceleration"),
                    |ui| {
                        if ui::quiet(ui, pal, "Reset").clicked() {
                            conf.all = Pointer::default();
                            commit = true;
                        }
                    },
                );
            }
        });
        // each mouse the compositor has, and those with settings of their own that are not plugged in now
        let mut names: Vec<String> = self.mice.clone().unwrap_or_default();
        names.extend(conf.devices.keys().cloned());
        names.sort();
        names.dedup();
        if !names.is_empty() {
            ui::group(ui, pal, Some("Individual mice"), |ui| {
                for (i, name) in names.iter().enumerate() {
                    let connected = self.mice.as_ref().is_some_and(|m| m.contains(name));
                    let mut own = conf.devices.contains_key(name);
                    let sub = match (own, connected) {
                        (true, true) => "Custom settings",
                        (true, false) => "Custom settings · not connected",
                        (false, _) => "Uses the settings for all mice",
                    };
                    ui::row(ui, pal, i == 0, &input::pretty(name), Some(sub), |ui| {
                        if ui::switch(ui, pal, &mut own).on_hover_text("Use custom settings for this mouse").changed() {
                            if own {
                                // it starts from what every mouse does now
                                let all = &conf.all;
                                let start = Pointer {
                                    sensitivity: Some(all.sensitivity.unwrap_or(0.0)),
                                    accel: Some(all.accel.unwrap_or(Accel::Adaptive)),
                                    scroll_factor: Some(all.scroll_factor.unwrap_or(1.0)),
                                    natural_scroll: Some(all.natural_scroll.unwrap_or(false)),
                                    left_handed: Some(all.left_handed.unwrap_or(false)),
                                    ..Default::default()
                                };
                                conf.devices.insert(name.clone(), start);
                            } else {
                                conf.devices.remove(name);
                            }
                            commit = true;
                        }
                    });
                    if let Some(p) = conf.devices.get_mut(name) {
                        let all = conf.all.clone();
                        ui.indent(("mouse", name.as_str()), |ui| {
                            commit |= pointer_rows(ui, pal, p, &all, false);
                        });
                    }
                }
            });
        }
        if self.comp == Comp::Other {
            ui.add_space(6.0);
            ui.label(RichText::new("Saved. Takes effect the next time you sign in to Yggdrasil.").size(12.0).color(pal.dim));
        }
        if commit {
            self.apply_input(conf, ctx);
        }
        if self.touchpad {
            let was = yggdrasil_conf::PanelConf::load();
            let mut panel = was;
            ui::group(ui, pal, Some("Touchpad"), |ui| {
                let what = "Swipe up with three fingers to open it, or down to close it. When off, the swipe goes to the app";
                ui::row(ui, pal, true, "Open the start menu with three fingers", Some(what), |ui| {
                    ui::switch(ui, pal, &mut panel.start_swipe);
                });
            });
            if panel != was {
                if let Err(e) = panel.save(&was) {
                    self.note = Some((e, true));
                }
            }
        }
        let mice: Vec<razer::Device> = self.razer_devices(|d| d.is_mouse_side()).cloned().collect();
        for d in &mice {
            self.razer_device(ui, pal, ctx, d);
        }
        self.razer_status(ui, pal, ctx);
        // Find my mouse (the panel; ~/.config/yggdrasil/tools.conf)
        let mut tools = yggdrasil_conf::tools::ToolsConf::load();
        ui::group(ui, pal, Some("Tools"), |ui| {
            ui::row(ui, pal, true, "Find my mouse", Some("Press Ctrl twice to show a spotlight on the pointer"), |ui| {
                if ui::switch(ui, pal, &mut tools.find_mouse).changed() {
                    let _ = tools.save();
                }
            });
        });
        self.tool_rows(ui, pal);
    }

    /// Settings > Peripherals > Keyboard, its own part: typing, the layout, the lights, Razer keyboards. (Shortcuts and spelling
    /// follow from main.rs.)
    pub fn keyboard_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        self.note(ui, pal);
        let mut conf = self.conf.clone();
        let mut commit = false;
        ui::group(ui, pal, Some("Typing"), |ui| {
            let mut delay = conf.repeat_delay.unwrap_or(input::DEFAULT_REPEAT_DELAY) as f32;
            ui::row(ui, pal, true, "Repeat delay", Some("How long you hold a key before it repeats"), |ui| {
                let r = ui::slider_range(ui, pal, &mut delay, 150.0..=1000.0, " ms");
                if released(&r) {
                    conf.repeat_delay = Some(delay.round() as u32);
                    commit = true;
                }
            });
            let mut rate = conf.repeat_rate.unwrap_or(input::DEFAULT_REPEAT_RATE) as f32;
            ui::row(ui, pal, false, "Repeat rate", Some("Characters per second while a key repeats"), |ui| {
                let r = ui::slider_range(ui, pal, &mut rate, 5.0..=60.0, "/s");
                if released(&r) {
                    conf.repeat_rate = Some(rate.round() as u32);
                    commit = true;
                }
            });
            let now = conf.numlock.unwrap_or_default();
            ui::row(
                ui,
                pal,
                false,
                "Num Lock at sign-in",
                Some("Num Lock's setting at the login screen and when the desktop starts"),
                |ui| {
                    let at = NUMLOCKS.iter().position(|n| *n == now).unwrap_or(0);
                    if let Some(i) = ui::segmented(ui, pal, &NUMLOCK_WORDS, at) {
                        conf.numlock = Some(NUMLOCKS[i]);
                        commit = true;
                    }
                },
            );
            ui::row(ui, pal, false, "Try it", Some("Hold down a key in the box"), |ui| {
                ui::field(ui, pal, &mut self.try_text, "Type here", 220.0, false);
            });
            if conf.repeat_delay.is_some() || conf.repeat_rate.is_some() {
                ui::row(ui, pal, false, "Reset to defaults", Some("600 ms, then 25 per second"), |ui| {
                    if ui::quiet(ui, pal, "Reset").clicked() {
                        conf.repeat_delay = None;
                        conf.repeat_rate = None;
                        commit = true;
                    }
                });
            }
        });
        if commit {
            self.apply_input(conf, ctx);
        }
        // a keyboard with a star key (a ThinkPad's F12): what it does
        crate::starkey::group(ui, pal, self.star.get_or_insert_with(crate::starkey::State::read));
        if sys::session() {
            if let Some(acting) = self.acting.group(ui, pal, &self.conf.acting) {
                self.apply_input(InputConf { acting, ..self.conf.clone() }, ctx);
            }
        }
        self.layout_group(ui, pal, ctx);
        let mut lights = self.lights_off;
        ui::group(ui, pal, Some("Lights"), |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Keyboard and mouse lights off while dimmed",
                Some(
                    "Also while the screen is off or the screensaver is on. They turn back on when you return. Works with Razer keyboards, \
                     mice, and mouse mats (OpenRazer) and laptop keyboard backlights",
                ),
                |ui| {
                    if ui::switch(ui, pal, &mut lights).changed() {
                        let (tx, c) = (self.tx.clone(), ctx.clone());
                        std::thread::spawn(move || {
                            let r = sys::set_lights_off(lights);
                            let _ = tx.send(Msg::Note(r.err().unwrap_or_default(), true));
                            c.request_repaint();
                        });
                    }
                },
            );
        });
        self.lights_off = lights;
        let keyboards: Vec<razer::Device> = self.razer_devices(|d| d.is_keyboard_side()).cloned().collect();
        for d in &keyboards {
            self.razer_device(ui, pal, ctx, d);
        }
        self.razer_status(ui, pal, ctx);
    }

    fn layout_group(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(now) = self.layout.clone() else { return };
        let (layouts, variants) = xkb();
        let mut chosen: Option<(String, String)> = None;
        ui::group(ui, pal, Some("Layout"), |ui| {
            let name = |code: &str| layouts.iter().find(|(c, _)| c == code).map(|(_, d)| d.clone()).unwrap_or_else(|| code.to_string());
            ui::row(
                ui,
                pal,
                true,
                "Layout",
                Some("For every account on your computer and the login screen. You'll be asked for your password"),
                |ui| {
                    egui::ComboBox::from_id_salt("kb-layout")
                        .width(240.0_f32.min(ui.available_width()))
                        .selected_text(name(&now.layout))
                        .show_ui(ui, |ui| {
                            ui::long_names(ui);
                            for (code, desc) in layouts.iter() {
                                if ui.selectable_label(*code == now.layout, desc).clicked() && *code != now.layout {
                                    chosen = Some((code.clone(), String::new()));
                                }
                            }
                        });
                },
            );
            let mine: Vec<&(String, String, String)> = variants.iter().filter(|(_, l, _)| *l == now.layout).collect();
            if !mine.is_empty() {
                let vname = |v: &str| {
                    if v.is_empty() {
                        "Standard".to_string()
                    } else {
                        mine.iter().find(|(c, _, _)| c == v).map(|(_, _, d)| d.clone()).unwrap_or_else(|| v.to_string())
                    }
                };
                ui::row(ui, pal, false, "Variant", Some("Such as Dvorak, Colemak, or international"), |ui| {
                    egui::ComboBox::from_id_salt("kb-variant")
                        .width(240.0_f32.min(ui.available_width()))
                        .selected_text(vname(&now.variant))
                        .show_ui(ui, |ui| {
                            ui::long_names(ui);
                            if ui.selectable_label(now.variant.is_empty(), "Standard").clicked() && !now.variant.is_empty() {
                                chosen = Some((now.layout.clone(), String::new()));
                            }
                            for (code, _, desc) in &mine {
                                if ui.selectable_label(*code == now.variant, desc).clicked() && *code != now.variant {
                                    chosen = Some((now.layout.clone(), code.clone()));
                                }
                            }
                        });
                });
            }
        });
        if let Some((layout, variant)) = chosen {
            let (tx, c) = (self.tx.clone(), ctx.clone());
            let (model, options) = (now.model.clone(), now.options.clone());
            std::thread::spawn(move || {
                let r = sys::act("localectl", &["set-x11-keymap", &layout, &model, &variant, &options]);
                if r.is_ok() {
                    // the running session too, at once (the compositor also reads the system's file again when it changes)
                    if let Some(d) = sys::desk() {
                        d.set_keyboard(&layout, &variant);
                    }
                }
                let _ = tx.send(Msg::Note(r.err().unwrap_or_default(), true));
                let _ = tx.send(Msg::Layout(read_layout()));
                c.request_repaint();
            });
        }
    }

    /// One Razer device: its battery, and a mouse's DPI and polling rate (its lights are the Lighting page's).
    fn razer_device(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, d: &razer::Device) {
        let mut todo: Vec<Change> = vec![];
        ui::group(ui, pal, Some(d.name.as_str()), |ui| {
            let mut first = true;
            let mut next_first = || std::mem::replace(&mut first, false);
            if let Some((pct, charging)) = d.battery {
                let text = if charging { format!("{pct:.0}%, charging") } else { format!("{pct:.0}%") };
                ui::row(ui, pal, next_first(), "Battery", None, |ui| {
                    ui.label(text);
                });
            }
            if let Some(dpi) = &d.dpi {
                let mut v = dpi.x as f32;
                ui::row(
                    ui,
                    pal,
                    next_first(),
                    "DPI",
                    Some("How far the pointer moves for each inch you move the mouse. Pointer speed is applied on top"),
                    |ui| {
                        let r = ui::slider_range(ui, pal, &mut v, 100.0..=dpi.max as f32, "");
                        if released(&r) {
                            // in steps of 50, as the mice take it
                            todo.push(Change::Dpi(((v / 50.0).round() * 50.0).max(100.0) as u32));
                        }
                    },
                );
            }
            if let Some((now, rates)) = &d.poll {
                let labels: Vec<String> = rates.iter().map(|r| format!("{r} Hz")).collect();
                let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                let sel = rates.iter().position(|r| r == now).unwrap_or(0);
                ui::row(
                    ui,
                    pal,
                    next_first(),
                    "Polling rate",
                    Some("How many times per second the mouse reports its position. Higher is smoother but uses more battery"),
                    |ui| {
                        if let Some(i) = ui::segmented(ui, pal, &refs, sel) {
                            todo.push(Change::Poll(rates[i]));
                        }
                    },
                );
            }
        });
        for t in todo {
            self.razer_change(ctx, &d.id, t);
        }
    }

    /// Lighting: one choice for every device or each on its own; the desktop's accent colour or one of my own; an effect and
    /// a brightness. What is chosen is saved (lighting.conf: the lighting service shows it again at every sign-in and on a
    /// device plugged in) and sent to the devices at once.
    pub fn lighting_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        self.note(ui, pal);
        let mut conf = self.lighting.take().unwrap_or_else(LightingConf::load);
        let before = conf.clone();
        let devices: Vec<razer::Device> = self.razer_devices(|d| !d.zones.is_empty()).cloned().collect();
        let accent = accent();
        ui::group(ui, pal, None, |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Match the desktop's color",
                Some("Lights use the accent color from Appearance. When off, you choose the color"),
                |ui| {
                    ui::switch(ui, pal, &mut conf.match_accent);
                },
            );
            ui::row(
                ui,
                pal,
                false,
                "All devices together",
                Some("Use the same settings for every light. When off, each device has its own"),
                |ui| {
                    ui::switch(ui, pal, &mut conf.together);
                },
            );
        });
        // the colours in use: the last few chosen, then what the devices show now
        let mut recent = conf.recent.clone();
        let shown = devices.iter().flat_map(|d| d.zones.iter()).filter(|z| z.effect.is_some_and(|e| e.coloured()));
        for c in shown.flat_map(|z| {
            let second = (z.colours == Colours::Two).then_some(z.color2);
            (z.colours != Colours::Random).then_some(z.color).into_iter().chain(second)
        }) {
            if !recent.contains(&c) {
                recent.push(c);
            }
        }
        let own_colour = !conf.match_accent;
        if conf.together {
            let mut l = conf.all;
            let note = together_note(&devices, &l);
            let row = LightRow {
                salt: "",
                title: "All devices",
                own_colour,
                accent,
                recent: &recent,
                offered: LightEffect::ALL.to_vec(),
                colours: l.effect.colours().to_vec(),
                note,
            };
            light_rows(ui, pal, &row, &mut l, &mut self.light_text);
            conf.all = l;
        } else {
            for d in &devices {
                let mut l = conf.devices.get(&d.name).copied().unwrap_or(conf.all);
                // a device by itself is offered what it has (and what it shows now, should that be none of them)
                let offered: Vec<LightEffect> =
                    LightEffect::ALL.into_iter().filter(|e| lights::plan::can_show(d, *e) || *e == l.effect).collect();
                let colours = lights::plan::colours_offered(d, l.effect);
                let note = lights::plan::drawn_effect(d, l.effect).map(|_| drawn_line());
                let row = LightRow { salt: &d.name, title: &d.name, own_colour, accent, recent: &recent, offered, colours, note };
                light_rows(ui, pal, &row, &mut l, &mut self.light_text);
                if conf.devices.contains_key(&d.name) || l != conf.all {
                    conf.devices.insert(d.name.clone(), l);
                }
            }
        }
        if devices.is_empty() {
            ui::footnote(
                ui,
                pal,
                if matches!(self.razer, Razer::Devices(_)) {
                    "No device with lights is connected. Your choice is saved and used when you connect one."
                } else {
                    "No lighting driver is responding (Razer devices need OpenRazer, available in Agora). Your choice is saved."
                },
            );
        }
        self.razer_status(ui, pal, ctx);
        if conf != before {
            self.light_dirty = Some(Instant::now());
            ctx.request_repaint_after(COLOUR_SETTLE);
        }
        self.lighting = Some(conf);
    }

    /// The choice saved, and every attached device told what it should show now.
    fn apply_lighting(&mut self, ctx: &egui::Context) {
        let Some(mut conf) = self.lighting.clone() else { return };
        // a colour of my own that is shown now leads the colours in use (only here, once the picker has come to rest)
        if !conf.match_accent {
            let shown: Vec<[u8; 3]> = if conf.together { vec![conf.all] } else { conf.devices.values().copied().collect() }
                .into_iter()
                .filter(|l| l.effect.coloured() && l.shown_colours() != Colours::Random)
                .flat_map(|l| std::iter::once(l.colour).chain((l.shown_colours() == Colours::Two).then_some(l.colour2)))
                .collect();
            for c in shown {
                conf.remember(c);
            }
            self.lighting = Some(conf.clone());
        }
        if crate::fixture::get().is_none() {
            let (tx, c, saved) = (self.tx.clone(), ctx.clone(), conf.clone());
            std::thread::spawn(move || {
                if let Err(e) = saved.save() {
                    let _ = tx.send(Msg::Note(e, true));
                    c.request_repaint();
                }
            });
        }
        let devices: Vec<razer::Device> = self.razer_devices(|_| true).cloned().collect();
        for (id, change) in lights::plan::razer_changes(&conf, accent(), &devices) {
            self.razer_change(ctx, &id, change);
        }
    }

    /// What there is to say about OpenRazer when it shows no device.
    fn razer_status(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let (title, sub, start) = match &self.razer {
            Razer::Missing | Razer::Devices(_) => return,
            Razer::Loading(at) if at.elapsed() < Duration::from_secs(6) => return,
            Razer::Loading(_) => ("Razer devices", "OpenRazer isn't responding".to_string(), false),
            Razer::Stopped => ("Razer devices", "OpenRazer isn't running".to_string(), true),
            Razer::Failed(e) => ("Razer devices", e.clone(), false),
        };
        let mut again = false;
        let mut run = false;
        ui::group(ui, pal, None, |ui| {
            ui::row(ui, pal, true, title, Some(&sub), |ui| {
                if start && ui::quiet(ui, pal, "Start").clicked() {
                    run = true;
                }
                if ui::quiet(ui, pal, "Refresh").clicked() {
                    again = true;
                }
            });
        });
        if run {
            let (tx, c, installed) = (self.tx.clone(), ctx.clone(), self.openrazer);
            std::thread::spawn(move || {
                let r = sys::act("systemctl", &["--user", "start", "openrazer-daemon.service"]);
                let _ = tx.send(Msg::Note(r.err().unwrap_or_default(), true));
                std::thread::sleep(Duration::from_secs(2));
                let _ = tx.send(Msg::Razer(read_razer(installed)));
                c.request_repaint();
            });
        }
        if again {
            self.read_razer(ctx);
        }
    }

    /// The other makers' tools that are installed, each opened by its row; with nothing for lights installed, where to get it.
    pub fn tool_rows(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        if self.tools.is_empty() && !self.openrazer {
            ui.add_space(10.0);
            ui::beside(ui, |ui| {
                ui.label(
                    RichText::new(
                        "To control lights, DPI, and polling rate, install support for your devices from Agora > Play > Gaming gear.",
                    )
                    .size(12.5)
                    .color(pal.dim),
                );
                if ui::quiet(ui, pal, "Open Agora").clicked() {
                    sys::spawn("agora", &[]);
                }
            });
            return;
        }
        if self.tools.is_empty() {
            return;
        }
        ui::group(ui, pal, Some("Other devices"), |ui| {
            for (n, &i) in self.tools.iter().enumerate() {
                let (program, title, sub) = TOOLS[i];
                ui::row(ui, pal, n == 0, title, Some(sub), |ui| {
                    if ui::quiet(ui, pal, "Open").clicked() {
                        sys::spawn(program, &[]);
                    }
                });
            }
        });
    }
}

/// A slider let go, or moved by a click or a key: the moment to apply it (not on every pixel of a drag).
pub(crate) fn released(r: &egui::Response) -> bool {
    r.drag_stopped() || (r.changed() && !r.dragged())
}

/// The pointer rows for `p` over `base` (every mouse's settings: `base` is the defaults). True when something changed.
fn pointer_rows(ui: &mut egui::Ui, pal: &Palette, p: &mut Pointer, base: &Pointer, first: bool) -> bool {
    let now = p.over(base);
    let mut changed = false;
    let mut speed = (now.sensitivity.unwrap_or(0.0) * 100.0) as f32;
    ui::row(ui, pal, first, "Pointer speed", Some("0% is the mouse's normal speed"), |ui| {
        let r = ui::slider_range(ui, pal, &mut speed, -100.0..=100.0, "%");
        if released(&r) {
            p.sensitivity = Some((speed.round() / 100.0) as f64);
            changed = true;
        }
    });
    let mut accel = now.accel != Some(Accel::Flat);
    ui::row(
        ui,
        pal,
        false,
        "Mouse acceleration",
        Some(
            "The pointer moves farther when you move the mouse faster. When off, it moves exactly as far as the mouse, which is best for \
             most games",
        ),
        |ui| {
            if ui::switch(ui, pal, &mut accel).changed() {
                p.accel = Some(if accel { Accel::Adaptive } else { Accel::Flat });
                changed = true;
            }
        },
    );
    let mut scroll = (now.scroll_factor.unwrap_or(1.0) * 100.0) as f32;
    ui::row(ui, pal, false, "Scroll speed", Some("100% is the mouse's normal speed"), |ui| {
        let r = ui::slider_range(ui, pal, &mut scroll, 10.0..=500.0, "%");
        if released(&r) {
            p.scroll_factor = Some((scroll.round() / 100.0) as f64);
            changed = true;
        }
    });
    let mut natural = now.natural_scroll.unwrap_or(false);
    ui::row(ui, pal, false, "Natural scrolling", Some("Content moves in the direction you scroll, as on a touchpad"), |ui| {
        if ui::switch(ui, pal, &mut natural).changed() {
            p.natural_scroll = Some(natural);
            changed = true;
        }
    });
    let left = now.left_handed.unwrap_or(false);
    ui::row(ui, pal, false, "Main button", Some("Choose Right if you use the mouse with your left hand"), |ui| {
        if let Some(i) = ui::segmented(ui, pal, &["Left", "Right"], left as usize) {
            p.left_handed = Some(i == 1);
            changed = true;
        }
    });
    changed
}

/// The desktop's accent colour: the one chosen in Appearance, else the operating system's.
fn accent() -> [u8; 3] {
    yggdrasil_conf::appearance::load().accent()
}

/// What one light's rows need besides the light itself.
struct LightRow<'a> {
    salt: &'a str,
    title: &'a str,
    own_colour: bool,
    accent: [u8; 3],
    recent: &'a [[u8; 3]],
    /// The effects to choose from.
    offered: Vec<LightEffect>,
    /// The colours the chosen effect can be shown in (one; two, random).
    colours: Vec<Colours>,
    /// Said under the effect (which devices show something else).
    note: Option<String>,
}

/// Said of an effect the lighting service draws.
fn drawn_line() -> String {
    format!("The lighting service runs this effect at {} frames per second while it's selected", lights::draw::FPS)
}

/// What the effect row says when every device shows one choice: the devices that cannot show the effect (they show the
/// nearest they have), those that have it in one colour only, and those it is drawn for.
fn together_note(devices: &[razer::Device], l: &Light) -> Option<String> {
    let names =
        |keep: &dyn Fn(&razer::Device) -> bool| -> Vec<&str> { devices.iter().filter(|d| keep(d)).map(|d| d.name.as_str()).collect() };
    let mut lines = vec![];
    let without = names(&|d| !lights::plan::can_show(d, l.effect));
    if !without.is_empty() && l.effect != LightEffect::Off {
        let (doesnt, uses) = (plural(&without, "doesn't", "don't"), plural(&without, "uses", "use"));
        lines.push(format!("{} {doesnt} support this effect and {uses} the closest one", without.join(", ")));
    }
    let shown = l.shown_colours();
    let one_only = names(&|d| {
        shown != Colours::One && lights::plan::can_show(d, l.effect) && !lights::plan::colours_offered(d, l.effect).contains(&shown)
    });
    if !one_only.is_empty() {
        lines.push(format!("{} {} it in one color", one_only.join(", "), plural(&one_only, "shows", "show")));
    }
    let drawn = names(&|d| lights::plan::drawn_effect(d, l.effect).is_some());
    if !drawn.is_empty() {
        let fps = lights::draw::FPS;
        lines.push(format!("the lighting service runs this effect on {} at {fps} frames per second while it's selected", drawn.join(", ")));
    }
    let mut text = lines.join("; ");
    if let Some(first) = text.get(..1) {
        text = first.to_uppercase() + &text[1..];
    }
    (!text.is_empty()).then_some(text)
}

fn plural<'a>(of: &[&str], one: &'a str, many: &'a str) -> &'a str {
    if of.len() == 1 {
        one
    } else {
        many
    }
}

/// One light's rows: effect (with its speed, or a wave's direction), how many colours, the colour (a picker, a field for a
/// colour code, the colours in use) and the second one, and brightness. `texts`: each colour field's text, by device name and
/// whether it is the second colour.
fn light_rows(
    ui: &mut egui::Ui,
    pal: &Palette,
    row: &LightRow,
    l: &mut Light,
    texts: &mut std::collections::HashMap<(String, bool), String>,
) {
    let (salt, own_colour, accent, recent) = (row.salt, row.own_colour, row.accent, row.recent);
    ui::group(ui, pal, Some(row.title), |ui| {
        ui::row(ui, pal, true, "Effect", row.note.as_deref(), |ui| {
            egui::ComboBox::from_id_salt(("light-fx", salt)).width(140.0).selected_text(l.effect.label()).show_ui(ui, |ui| {
                for e in &row.offered {
                    ui.selectable_value(&mut l.effect, *e, e.label());
                }
            });
        });
        if l.effect.has_speed() {
            let sub = if l.effect == LightEffect::Reactive {
                "How long a key stays lit after you press it"
            } else {
                "How fast the lights change"
            };
            ui::row(ui, pal, false, "Speed", Some(sub), |ui| {
                let labels: Vec<&str> = LightSpeed::ALL.iter().map(|s| s.label()).collect();
                let now = LightSpeed::ALL.iter().position(|s| *s == l.speed).unwrap_or(1);
                if let Some(i) = ui::segmented(ui, pal, &labels, now) {
                    l.speed = LightSpeed::ALL[i];
                }
            });
        }
        if l.effect.has_direction() {
            ui::row(ui, pal, false, "Direction", None, |ui| {
                if let Some(i) = ui::segmented(ui, pal, &["Left to right", "Right to left"], l.leftwards as usize) {
                    l.leftwards = i == 1;
                }
            });
        }
        // one colour, two or random ones, where the effect (and the device) has more than one way
        let shown = if row.colours.contains(&l.shown_colours()) { l.shown_colours() } else { Colours::One };
        if row.colours.len() > 1 {
            let sub = match shown {
                Colours::One => None,
                Colours::Two => Some(match l.effect {
                    LightEffect::Breathing => "Alternates between the two colors",
                    LightEffect::Flame => "The first color is the core of the flames, the second the tips",
                    _ => "Each light uses one of the two",
                }),
                Colours::Random => Some("A new color each time"),
            };
            ui::row(ui, pal, false, "Colors", sub, |ui| {
                let labels: Vec<&str> = row.colours.iter().map(|c| c.label()).collect();
                let now = row.colours.iter().position(|c| *c == shown).unwrap_or(0);
                if let Some(i) = ui::segmented(ui, pal, &labels, now) {
                    l.colours = row.colours[i];
                }
            });
        }
        if l.effect.coloured() && shown != Colours::Random {
            let sub = if own_colour {
                "You can also enter a code: #7c54d6, 124,84,214, rgb(124 84 214), or hsl(258 62% 59%)"
            } else {
                "The desktop's accent color"
            };
            let title = if shown == Colours::Two { "First color" } else { "Color" };
            ui::row(ui, pal, false, title, Some(sub), |ui| {
                if !own_colour {
                    ui::swatch(ui, accent, 22.0);
                    ui.label(lighting::hex(accent));
                    return;
                }
                let text = texts.entry((salt.to_string(), false)).or_default();
                ui::colour_picker(ui, ("light-colour", salt), &mut l.colour, text, recent);
            });
        }
        if l.effect.coloured() && shown == Colours::Two {
            ui::row(ui, pal, false, "Second color", None, |ui| {
                let text = texts.entry((salt.to_string(), true)).or_default();
                ui::colour_picker(ui, ("light-colour2", salt), &mut l.colour2, text, recent);
            });
        }
        if l.effect != LightEffect::Off {
            ui::row(ui, pal, false, "Brightness", None, |ui| {
                let mut v = l.brightness as f32;
                ui::slider_range(ui, pal, &mut v, 0.0..=100.0, "%");
                l.brightness = v.round().clamp(0.0, 100.0) as u8;
            });
        }
    });
}

/// The compositor's mice, one per mouse.
fn read_touchpad() -> bool {
    match crate::fixture::get() {
        Some(f) => {
            f.answer("yggdrasil-compositor", &["ctl", "input"]).is_some_and(|l| l.lines().any(|l| l.split('\t').nth(1) == Some("touchpad")))
        }
        None => sys::desk().is_some_and(|d| d.has_touchpad()),
    }
}

fn read_mice() -> Option<Vec<String>> {
    let devices = match crate::fixture::get() {
        // a made-up system (a fixture) answers as the compositor's `devices`
        Some(f) => f.answer("yggdrasil-compositor", &["ctl", "devices"])?.lines().filter_map(yggdrasil_wm::own::parse_device).collect(),
        None => sys::desk()?.input_devices()?,
    };
    Some(input::mice(&devices))
}

fn read_razer(installed: bool) -> Razer {
    if let Some(f) = crate::fixture::get() {
        return f.razer.clone().map(Razer::Devices).unwrap_or(Razer::Missing);
    }
    if !installed {
        return Razer::Missing;
    }
    let bus = match razer::session() {
        Ok(b) => b,
        Err(e) => return Razer::Failed(e),
    };
    if !razer::running(&bus) {
        return Razer::Stopped;
    }
    match razer::list_on(&bus) {
        Ok(l) => Razer::Devices(l),
        Err(e) => Razer::Failed(format!("OpenRazer isn't responding: {e}")),
    }
}

/// localectl's X11 keyboard settings (None: localectl did not answer).
fn read_layout() -> Option<Layout> {
    Some(parse_localectl(&sys::run("localectl", &["status"])?))
}

fn parse_localectl(text: &str) -> Layout {
    let mut l = Layout::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim().to_string();
        match k.trim() {
            "X11 Layout" => l.layout = v,
            "X11 Variant" => l.variant = v,
            "X11 Model" => l.model = v,
            "X11 Options" => l.options = v,
            _ => {}
        }
    }
    if l.layout.is_empty() {
        l.layout = "us".into();
    }
    l
}

type Layouts = (Vec<(String, String)>, Vec<(String, String, String)>);

/// xkb's layouts (code, name), by name, and variants (code, layout, name), from its rules list; read once.
fn xkb() -> &'static Layouts {
    static L: OnceLock<Layouts> = OnceLock::new();
    L.get_or_init(|| parse_xkb(&std::fs::read_to_string("/usr/share/X11/xkb/rules/base.lst").unwrap_or_default()))
}

fn parse_xkb(text: &str) -> Layouts {
    let (mut layouts, mut variants) = (vec![], vec![]);
    let mut section = "";
    for line in text.lines() {
        if let Some(s) = line.strip_prefix("! ") {
            section = if s.trim() == "layout" {
                "layout"
            } else if s.trim() == "variant" {
                "variant"
            } else {
                ""
            };
            continue;
        }
        let line = line.trim();
        let Some((code, rest)) = line.split_once(char::is_whitespace) else { continue };
        let rest = rest.trim();
        match section {
            "layout" => layouts.push((code.to_string(), rest.to_string())),
            "variant" => {
                if let Some((layout, name)) = rest.split_once(':') {
                    variants.push((code.to_string(), layout.trim().to_string(), name.trim().to_string()));
                }
            }
            _ => {}
        }
    }
    layouts.sort_by_key(|a: &(String, String)| a.1.to_lowercase());
    (layouts, variants)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows one light shows, drawn headless: their texts, top to bottom.
    fn rows(row: &LightRow, l: &mut Light) -> Vec<String> {
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let mut texts = std::collections::HashMap::new();
        let drawn = ui::headless::frame(&ctx, vec![], |ui| light_rows(ui, &pal, row, l, &mut texts));
        drawn.into_iter().map(|(t, _)| t).collect()
    }

    /// The swipe for the start menu is offered only where there is a touchpad (YGG-644).
    #[test]
    fn a_touchpads_row_needs_a_touchpad() {
        for touchpad in [false, true] {
            let mut s = State { touchpad, ..Default::default() };
            let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
            let drawn = ui::headless::frame(&ctx, vec![], |ui| {
                let c = ui.ctx().clone();
                s.mouse_page(ui, &pal, &c)
            });
            assert!(drawn.iter().any(|(t, _)| t == "Pointer speed"));
            assert_eq!(drawn.iter().any(|(t, _)| t == "Open the start menu with three fingers"), touchpad);
        }
    }

    /// The made-up keyboard and mouse of the fixture (peripherals.json): what OpenRazer says of them.
    fn fixture_devices() -> Vec<razer::Device> {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/peripherals.json")).unwrap();
        serde_json::from_value(v["razer"].clone()).unwrap()
    }

    /// With every device together the effect row names what each device does instead: the nearest it has, one colour, or the
    /// effect drawn for it.
    #[test]
    fn the_effect_row_says_which_device_shows_what() {
        let devices = fixture_devices();
        let note = |effect, colours| together_note(&devices, &Light { effect, colours, ..Light::of([1, 2, 3]) });
        assert_eq!(note(LightEffect::Static, Colours::One), None, "both have it");
        let fps = lights::draw::FPS;
        assert_eq!(
            note(LightEffect::Flame, Colours::One).unwrap(),
            format!(
                "The lighting service runs this effect on Razer Keyboard (example), Razer Mouse (example) at {fps} frames per second while it's selected"
            )
        );
        assert_eq!(
            note(LightEffect::Breathing, Colours::Random).unwrap(),
            format!("The lighting service runs this effect on Razer Mouse (example) at {fps} frames per second while it's selected"),
            "the keyboard breathes in random colours itself"
        );
        assert_eq!(
            note(LightEffect::Reactive, Colours::One).unwrap(),
            "Razer Mouse (example) doesn't support this effect and uses the closest one"
        );
        // without frames, the mouse shows one colour for a flame
        let mut devices = devices;
        devices[1].matrix = None;
        let note = together_note(&devices, &Light { effect: LightEffect::Stars, colours: Colours::Two, ..Light::of([1, 2, 3]) });
        assert_eq!(note.unwrap(), "Razer Mouse (example) doesn't support this effect and uses the closest one");
        devices[0].zones[0].two.clear();
        let note = together_note(&devices, &Light { effect: LightEffect::Stars, colours: Colours::Two, ..Light::of([1, 2, 3]) });
        assert_eq!(
            note.unwrap(),
            "Razer Mouse (example) doesn't support this effect and uses the closest one; Razer Keyboard (example) shows it in one color"
        );
    }

    /// The documentation's pictures change a light of a made-up system: it is taken without a word, and nothing is changed.
    #[test]
    fn a_made_up_system_takes_a_change_without_a_word() {
        if std::env::var_os("YGGDRASIL_SETTINGS_FIXTURE").is_none() {
            // (in a process of its own, with an environment of its own)
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "peripherals::tests::a_made_up_system_takes_a_change_without_a_word"])
                .env_clear()
                .env("YGGDRASIL_SETTINGS_FIXTURE", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/system.json"))
                .env("HOME", "/nonexistent")
                .output()
                .unwrap();
            return assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        }
        assert!(crate::fixture::get().is_some());
        let (tx, rx) = channel();
        let (mut s, ctx) = (State { tx, ..State::default() }, egui::Context::default());
        s.razer_change(&ctx, "any", Change::Dpi(800));
        s.apply_input(InputConf::default(), &ctx);
        drop(s);
        // (until both threads have ended)
        let said: Vec<String> = rx.iter().filter_map(|m| if let Msg::Note(n, _) = m { Some(n) } else { None }).collect();
        assert_eq!(said, [""]);
    }

    /// Breathing offers one colour, two and random ones: two shows a first and a second colour, each with its picker; random
    /// shows none; an effect with one colour only has no such row. While the lights follow the desktop, the first colour is the
    /// accent and the second is still picked.
    #[test]
    fn a_light_shows_two_colours_or_random_ones_where_its_effect_has_them() {
        let recent = [[255, 0, 0]];
        let row = |colours: &[Colours], own_colour| LightRow {
            salt: "",
            title: "All devices",
            own_colour,
            accent: [0x7c, 0x54, 0xd6],
            recent: &recent,
            offered: LightEffect::ALL.to_vec(),
            colours: colours.to_vec(),
            note: None,
        };
        let mut l = Light { effect: LightEffect::Breathing, colours: Colours::Two, colour2: [0, 0, 255], ..Light::of([0, 255, 0]) };
        let texts = rows(&row(&Colours::ALL, true), &mut l);
        let has = |t: &str| texts.iter().any(|x| x == t);
        assert!(has("Colors") && has("Two") && has("Random") && has("Alternates between the two colors"), "{texts:?}");
        assert!(has("First color") && has("Second color") && !has("Color"));
        assert!(has("#00ff00") && has("#0000ff"), "each colour's code in its field: {texts:?}");
        // following the desktop: the accent first, the second still my own
        let texts = rows(&row(&Colours::ALL, false), &mut l);
        assert!(texts.iter().any(|t| t == "#7c54d6") && texts.iter().any(|t| t == "Second color"), "{texts:?}");
        // random: no colour to pick
        l.colours = Colours::Random;
        let texts = rows(&row(&Colours::ALL, true), &mut l);
        assert!(texts.iter().any(|t| t == "A new color each time"));
        assert!(!texts.iter().any(|t| t.ends_with("olor") && t != "Colors" && t != "One color"), "{texts:?}");
        // a device whose breathing has one colour only: no choice, one colour, though two were chosen for every device
        l.colours = Colours::Two;
        let texts = rows(&row(&[Colours::One], true), &mut l);
        assert!(!texts.iter().any(|t| t == "Colors" || t == "Second color") && texts.iter().any(|t| t == "Color"), "{texts:?}");
        // a flame's two colours: its core and its tips
        l.effect = LightEffect::Flame;
        let texts = rows(&row(LightEffect::Flame.colours(), true), &mut l);
        assert!(texts.iter().any(|t| t == "The first color is the core of the flames, the second the tips"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "Random"), "a flame has no random colours");
        // reactive has one colour: no such row
        l.effect = LightEffect::Reactive;
        let texts = rows(&row(LightEffect::Reactive.colours(), true), &mut l);
        assert!(!texts.iter().any(|t| t == "Colors") && texts.iter().any(|t| t == "Color"), "{texts:?}");
    }

    /// The desktop fixture's device offers: one to install, one answered "Don't ask again"; junk is no offer.
    #[test]
    fn the_page_sends_no_one_to_a_separate_lighting_app() {
        // lighting is set here; the other makers' tools that stay do more than lights (receivers, macros, buttons)
        let programs: Vec<&str> = TOOLS.iter().map(|t| t.0).collect();
        assert_eq!(programs, ["solaar", "ckb-next", "piper"]);
        assert!(!TOOLS.iter().any(|t| t.2.contains("Polychromatic") || t.2.contains("OpenRGB")));
    }

    #[test]
    fn the_device_offers_come_from_the_offers_program() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/system.json")).unwrap();
        let f: crate::fixture::Fixture = serde_json::from_str(&text).unwrap();
        let o = parse_offers(&f.answer(OFFERS, &["--json"]).unwrap());
        assert_eq!(o.iter().map(|o| (o.id.as_str(), o.never)).collect::<Vec<_>>(), [("razer", false), ("ckb-next", true)]);
        assert_eq!(o[1].components, ["ckb-next"]);
        assert!(parse_offers("not json").is_empty() && parse_offers(r#"[{"name": "no id"}]"#).is_empty());
    }

    #[test]
    fn num_lock_at_sign_in_is_on_unless_chosen_and_the_choice_is_kept_in_input_conf() {
        assert_eq!(InputConf::default().numlock.unwrap_or_default(), input::NumLock::On);
        for (word, n) in NUMLOCK_WORDS.iter().zip(NUMLOCKS) {
            assert_eq!(word.to_lowercase(), n.word(), "the button and the file say the same");
            let c = InputConf { numlock: Some(n), ..Default::default() };
            assert_eq!(InputConf::parse(&c.text()).numlock, Some(n));
        }
        // the login screen is told of a change, and of nothing else
        let with = |numlock| InputConf { numlock, ..Default::default() };
        let told = |a, b| login_screen_numlock(&with(a), &with(b)).map(|args| args.join(" "));
        let (on, off, remember) = (Some(input::NumLock::On), Some(input::NumLock::Off), Some(input::NumLock::Remember));
        assert_eq!(told(None, off).unwrap(), "/usr/lib/yggdrasil/greeter-display --numlock off");
        assert_eq!(told(off, remember).unwrap(), "/usr/lib/yggdrasil/greeter-display --numlock on");
        assert_eq!([told(None, on), told(off, off)], [None, None]);
    }

    #[test]
    fn the_system_layout_is_read() {
        let l = parse_localectl("   System Locale: LANG=de_DE.UTF-8\n       VC Keymap: de\n      X11 Layout: de\n     X11 Variant: nodeadkeys\n     X11 Options: caps:escape\n");
        assert_eq!(l, Layout { layout: "de".into(), variant: "nodeadkeys".into(), model: String::new(), options: "caps:escape".into() });
        assert_eq!(parse_localectl("").layout, "us", "nothing set: US, as the session takes it");
    }

    #[test]
    fn xkbs_lists_are_read() {
        let (l, v) = parse_xkb(
            "! model\n  pc105           Generic 105-key PC\n\n! layout\n  us              English (US)\n  de              German\n\n! variant\n  dvorak          us: English (Dvorak)\n  nodeadkeys      de: German (no dead keys)\n\n! option\n  grp             Switching\n",
        );
        assert_eq!(l, [("us".to_string(), "English (US)".to_string()), ("de".into(), "German".into())], "by name");
        assert_eq!(v[0], ("dvorak".to_string(), "us".to_string(), "English (Dvorak)".to_string()));
        assert_eq!(v.len(), 2, "options are not variants");
    }
}
