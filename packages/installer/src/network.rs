//! The Network step, right after Welcome: join a network before installing, or go on without one. Wired is shown when a cable is
//! in, the Wi-Fi networks in range when the computer has Wi-Fi (none of it when it has no adapter); a secured network asks for
//! its password, joined through NetworkManager's D-Bus call (yggdrasil-netjoin, the same as Settings': the password never on a
//! command line, a profile that failed is not kept). Nothing on this page blocks Next. As Welcome is left the page is decided
//! (`decision`): not shown when the computer is online by cable, or has no Wi-Fi adapter at all. The adapters are read again
//! with every look, so a USB Wi-Fi adapter plugged in while the page is open shows up with its networks; with two adapters the
//! list is what both hear, and a join goes to the one that hears the network best. A network joined here goes to the installed
//! system with the rest of the live session's NetworkManager profiles (yggdrasil-install-system).

use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align2, CornerRadius, FontId, RichText, Sense, Stroke};
use yggdrasil_netjoin::join::{is_length, Request, REFUSED};
use yggdrasil_netjoin::list::{nmcli, Snapshot, Wifi};
use yggdrasil_netjoin::mac::{self, Adapter};
use yggdrasil_ui::theme::Palette;

use crate::keyboard::{entered, steady, Keyboard, Stop};
use crate::watching::Watching;

/// What the page (and the summary) says while the computer is offline.
pub const OFFLINE_NOTE: &str = "Without a network, the system may not get everything it needs: drivers and software for your devices \
                                (such as Razer and Corsair mice and keyboards), browsers that aren't included with this installer, and the \
                                latest updates. You can connect later in Settings > Wi-Fi & network to get them.";

/// Added on the summary when the computer is offline and has no Wi-Fi adapter.
pub const PLUG_IN: &str = "To connect now, plug in a network cable or a USB Wi-Fi adapter.";

/// Whether the page is needed, from the adapters as Welcome is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Online by cable, or no Wi-Fi adapter (the page would have nothing to offer).
    Skip,
    Show,
    /// A cable is in and NetworkManager is still connecting it (getting an address): ask again in a moment.
    Wait,
}

pub fn decision(s: &Snapshot) -> Decision {
    if !s.has_wifi() || s.wired_up() {
        Decision::Skip
    } else if s.devices.iter().any(|d| d.kind == "ethernet" && d.state.starts_with("connecting")) {
        Decision::Wait
    } else {
        Decision::Show
    }
}

/// The adapters, asked again every `every` while a cable is still connecting, for at most `limit`.
pub fn settle(adapters: fn() -> Snapshot, limit: Duration, every: Duration) -> Snapshot {
    let until = Instant::now() + limit;
    loop {
        let s = adapters();
        if decision(&s) != Decision::Wait || Instant::now() >= until {
            return s;
        }
        std::thread::sleep(every);
    }
}

/// The summary's amber note: the offline note, and how to connect now when there is no Wi-Fi adapter.
pub fn summary_note(s: Option<&Snapshot>) -> Option<String> {
    let note = state(s).note()?;
    Some(if s.is_some_and(|s| s.has_wifi()) { note.to_string() } else { format!("{note} {PLUG_IN}") })
}

/// Where the computer is on the network.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Not read yet.
    Checking,
    /// Online by cable.
    Wired,
    /// Online through this Wi-Fi network.
    Wifi(String),
    /// Has network hardware, not connected.
    Offline,
    /// No wired or Wi-Fi adapter at all.
    NoHardware,
}

pub fn state(s: Option<&Snapshot>) -> State {
    let Some(s) = s else { return State::Checking };
    if s.wired_up() {
        State::Wired
    } else if let Some(n) = s.wifi_up() {
        State::Wifi(n)
    } else if s.devices.is_empty() {
        State::NoHardware
    } else {
        State::Offline
    }
}

impl State {
    /// The note about going on without a network: shown while offline (or with no network hardware), never while online or
    /// before the first look.
    pub fn note(&self) -> Option<&'static str> {
        matches!(self, State::Offline | State::NoHardware).then_some(OFFLINE_NOTE)
    }

    /// The summary's line.
    pub fn summary(&self) -> String {
        match self {
            State::Checking => String::new(),
            State::Wired => "Connected (wired)".into(),
            State::Wifi(n) => format!("Connected to “{n}” (Wi-Fi)"),
            State::Offline | State::NoHardware => "Not connected".into(),
        }
    }
}

/// How many of four bars a signal fills (as Settings and nmcli show it).
pub fn bars(signal: u8) -> usize {
    match signal {
        0..=25 => 1,
        26..=50 => 2,
        51..=75 => 3,
        _ => 4,
    }
}

/// Where the page's answers come from: NetworkManager, or (the demo, the tests) made-up ones.
#[derive(Clone, Copy)]
pub struct Backend {
    /// The adapters and the networks in range (may wait for a scan: asked on a thread).
    pub read: fn() -> Snapshot,
    /// The adapters only (quick: asked as Welcome is left, to know whether the page is needed).
    pub adapters: fn() -> Snapshot,
    /// Ask for a new scan (and wait a moment for it).
    pub rescan: fn(),
    /// Switch Wi-Fi on.
    pub radio_on: fn() -> Result<(), String>,
    /// Join a network (a hidden one too; with this computer's real address when asked).
    pub join: fn(&Request) -> Result<(), String>,
}

/// The adapters' addresses (over D-Bus, read only), asked again only when the adapters change (a USB one plugged in).
fn addresses_for(s: &Snapshot) -> Vec<Adapter> {
    static LAST: std::sync::Mutex<(Vec<String>, Vec<Adapter>)> = std::sync::Mutex::new((Vec::new(), Vec::new()));
    let names: Vec<String> = s.devices.iter().map(|d| d.device.clone()).collect();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.0 != names || last.1.is_empty() {
        *last = (names, mac::adapters());
    }
    last.1.clone()
}

fn system_read() -> Snapshot {
    let mut s = Snapshot::read(nmcli);
    s.addresses = addresses_for(&s);
    s.private_wifi = mac::nm_private_wifi();
    s
}
fn system_adapters() -> Snapshot {
    Snapshot::adapters(nmcli)
}
fn system_rescan() {
    let _ = nmcli(&["device", "wifi", "rescan"]);
    std::thread::sleep(Duration::from_secs(3));
}
fn system_radio_on() -> Result<(), String> {
    nmcli(&["radio", "wifi", "on"]).map(|_| ()).ok_or_else(|| "Couldn't turn on Wi-Fi.".into())
}

/// NetworkManager on this computer.
pub const SYSTEM: Backend = Backend {
    read: system_read,
    adapters: system_adapters,
    rescan: system_rescan,
    radio_on: system_radio_on,
    join: yggdrasil_netjoin::join::join,
};

/// A computer without any network hardware, which is what the window's tests have unless they say otherwise: a test must not ask
/// the computer it runs on, which may be online.
pub const NOTHING: Backend = Backend {
    read: Snapshot::default,
    adapters: Snapshot::default,
    rescan: || {},
    radio_on: || Ok(()),
    join: |_| Err("no network hardware".into()),
};

/// The made-up computer of `--demo`: a Wi-Fi adapter, an Ethernet port without a cable, and networks with made-up names.
/// Nothing is asked of NetworkManager and nothing is joined.
pub fn demo_snapshot() -> Snapshot {
    let dev = |d: &str, k: &str, s: &str| yggdrasil_netjoin::list::NetDevice {
        device: d.into(),
        kind: k.into(),
        state: s.into(),
        connection: String::new(),
    };
    let net = |n: &str, signal: u8, secured: bool| Wifi { in_use: false, ssid: n.into(), signal, secured, bssids: vec![] };
    // made-up, locally administered addresses
    let adapter = |d: &str, kind: &str, a: &str| Adapter {
        device: d.into(),
        kind: kind.into(),
        address: a.into(),
        permanent: a.into(),
        ..Adapter::default()
    };
    Snapshot {
        wifi_on: true,
        devices: vec![dev("eth0", "ethernet", "unavailable"), dev("wlan0", "wifi", "disconnected")],
        networks: vec![
            net("Example-5G", 84, true),
            net("Example-Guest", 66, false),
            net("Cafe-Example", 47, true),
            net("Example-2G", 22, true),
        ],
        addresses: vec![adapter("eth0", "ethernet", "02:00:00:00:00:10"), adapter("wlan0", "wifi", "02:00:00:00:00:01")],
        private_wifi: true,
    }
}

/// The same computer with its first network joined (`--demo summary-updates`).
pub fn demo_joined() -> Snapshot {
    let mut s = demo_snapshot();
    s.devices.iter_mut().filter(|d| d.kind == "wifi").for_each(|d| d.state = "connected".into());
    s.networks[0].in_use = true;
    s
}
fn demo_rescan() {
    std::thread::sleep(Duration::from_millis(600));
}
fn demo_radio_on() -> Result<(), String> {
    Err("This is a demo, so nothing is changed.".into())
}
fn demo_join(_: &Request) -> Result<(), String> {
    std::thread::sleep(Duration::from_millis(800));
    Err("This is a demo, so no network is joined.".into())
}
pub const DEMO: Backend =
    Backend { read: demo_snapshot, adapters: demo_snapshot, rescan: demo_rescan, radio_on: demo_radio_on, join: demo_join };

enum Msg {
    Read(Snapshot),
    Joined(Request, Result<(), String>, Snapshot),
    Radio(Result<(), String>, Snapshot),
}

/// What the open form's fields say under them (YGG-504), since the form was opened or its last join began: a field left empty
/// says what it needs, and a refused password, or one of a length that none has, says so until another is typed.
#[derive(Default)]
struct Fields {
    name: Field,
    password: Field,
    /// The last join was given a password: only then can one have been refused.
    given: bool,
    /// What is wrong with that password.
    wrong: Option<String>,
}

/// Whether a field was left since the form was opened. It had to have the keyboard in this form first: the one of a form opened
/// in the same place before loses it as this one opens, and egui takes the two for the same field.
#[derive(Default)]
struct Field {
    had: bool,
    left: bool,
}

impl Field {
    fn look(&mut self, r: &egui::Response) {
        self.had |= r.has_focus();
        self.left |= self.had && r.lost_focus();
    }
}

/// Whether two looks show the same: a signal that moves a little changes nothing on the page until it fills another bar.
fn looks_the_same(a: &Snapshot, b: &Snapshot) -> bool {
    let shown = |s: &Snapshot| {
        let mut s = s.clone();
        s.networks.iter_mut().for_each(|w| w.signal = bars(w.signal) as u8);
        s
    };
    shown(a) == shown(b)
}

pub struct Net {
    pub backend: Backend,
    pub snap: Option<Snapshot>,
    read_at: Option<Instant>,
    /// The one read, scan or join under way.
    pending: Option<Receiver<Msg>>,
    /// The page's own looks, over and over: the networks too (the Network page), or the adapters only (the pages after it).
    looks: Option<(bool, Watching<Snapshot>)>,
    /// The open form: a network's password (and address choice), or a hidden network's name, security and password. The
    /// password leaves with the join and is not kept.
    pub form: Option<Request>,
    fields: Fields,
    /// The network being joined.
    pub joining: Option<String>,
    /// The last join's outcome: (it worked, what to say). A refused password goes to its field while that is shown (`form`).
    pub message: Option<(bool, String)>,
    /// Online by cable, or without a Wi-Fi adapter, as Welcome was left: the page is not shown.
    pub skip_page: bool,
    /// Skipped for want of a Wi-Fi adapter: a later look that finds one (a USB adapter plugged in) offers the page again.
    skipped_without_wifi: bool,
    /// The decision as Welcome is left, under way on a thread.
    deciding: Option<Receiver<Snapshot>>,
    /// A Wi-Fi adapter appeared since the last look (a USB one plugged in): the other pages offer to join a network.
    pub new_adapter: bool,
    /// A join worked (the page returns to where the person came from, when they came from further on).
    pub joined: bool,
    /// A form was just opened: it has the keyboard, and the page scrolls it into view (on this many frames: the first one may not
    /// know the page's full height yet).
    pub scroll_to_form: u8,
    /// A rescan, or Wi-Fi being switched on, is under way (`free`).
    asked: bool,
    /// Where the keyboard goes now that what the person asked for is done.
    pub then: Option<Stop>,
    /// The network whose row has the keyboard, and which row that is.
    at: Option<(String, usize)>,
}

impl Net {
    pub fn new(backend: Backend) -> Net {
        Net {
            backend,
            snap: None,
            read_at: None,
            pending: None,
            looks: None,
            form: None,
            fields: Fields::default(),
            joining: None,
            message: None,
            skip_page: false,
            skipped_without_wifi: false,
            deciding: None,
            new_adapter: false,
            joined: false,
            scroll_to_form: 0,
            asked: false,
            then: None,
            at: None,
        }
    }

    /// Whether the computer is online now.
    pub fn online(&self) -> bool {
        matches!(self.state(), State::Wired | State::Wifi(_))
    }

    pub fn state(&self) -> State {
        state(self.snap.as_ref())
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Leaving Welcome: whether the page is needed, asked of the adapters there and then (not of an older look), so a cable
    /// plugged in a moment ago counts; up to 5 s while a cable is still connecting. On a thread: Welcome shows a spinner until
    /// `decided` says it is done. The page then stays as decided while it is on screen.
    pub fn start_deciding(&mut self, ctx: &egui::Context) {
        if self.deciding.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.deciding = Some(rx);
        let (adapters, ctx) = (self.backend.adapters, ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(settle(adapters, Duration::from_secs(5), Duration::from_millis(250)));
            ctx.request_repaint();
        });
    }

    pub fn deciding(&self) -> bool {
        self.deciding.is_some()
    }

    /// True once, when the decision started by `start_deciding` has come.
    pub fn decided(&mut self) -> bool {
        let Some(s) = self.deciding.as_ref().and_then(|rx| rx.try_recv().ok()) else { return false };
        self.deciding = None;
        self.apply(s);
        true
    }

    /// The decision without a thread (the tests).
    #[cfg(test)]
    pub fn decide_now(&mut self, limit: Duration, every: Duration) {
        self.apply(settle(self.backend.adapters, limit, every));
    }

    fn apply(&mut self, a: Snapshot) {
        self.skip_page = decision(&a) == Decision::Skip;
        self.skipped_without_wifi = self.skip_page && !a.has_wifi();
        if self.skip_page {
            // the summary speaks from this until the next look
            let networks = self.snap.take().map(|s| s.networks).unwrap_or_default();
            self.snap = Some(Snapshot { networks, ..a });
        }
    }

    fn take(&mut self, mut s: Snapshot) {
        // a network whose form is open stays, with no signal, when a look does not hear it: its password is being typed
        if let (Some(f), Some(old)) = (self.form.as_ref().filter(|f| !f.hidden && s.has_wifi()), &self.snap) {
            if !s.networks.iter().any(|w| w.ssid == f.ssid) {
                s.networks.extend(old.networks.iter().find(|w| w.ssid == f.ssid).map(|w| Wifi { signal: 0, in_use: false, ..w.clone() }));
            }
        }
        let wifi = |s: &Snapshot| s.devices.iter().filter(|d| d.kind == "wifi").count();
        if self.snap.as_ref().is_some_and(|old| wifi(&s) > wifi(old)) {
            self.new_adapter = true;
        }
        if self.skipped_without_wifi && s.has_wifi() {
            // a Wi-Fi adapter appeared after the page was skipped for want of one: the page is offered again
            self.skip_page = false;
            self.skipped_without_wifi = false;
        }
        self.snap = Some(s);
    }

    #[cfg(test)]
    pub fn heard(&mut self, s: Snapshot) {
        self.take(s);
    }

    /// The adapters only: the networks and addresses stay as they were.
    fn take_adapters(&mut self, a: Snapshot) {
        let old = self.snap.clone().unwrap_or_default();
        let addresses = if a.devices.iter().map(|d| &d.device).eq(old.devices.iter().map(|d| &d.device)) { old.addresses } else { vec![] };
        self.take(Snapshot { networks: old.networks, addresses, private_wifi: old.private_wifi, ..a });
    }

    fn run(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, rx) = channel();
        self.pending = Some(rx);
        // a look of before this must not be the last word: they begin anew after it
        self.looks = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    /// A new look at the network, on a thread (nothing when one is under way).
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.pending.is_none() {
            let read = self.backend.read;
            self.read_at = Some(Instant::now());
            self.run(ctx, move || Msg::Read(read()));
        }
    }

    /// On the pages after this one: the adapters only (quick, no scan), every `every`, so a cable or a USB Wi-Fi adapter plugged
    /// in later is noticed (the notes go, the summary's line changes, a page offers to join).
    pub fn watch(&mut self, ctx: &egui::Context, every: Duration) {
        self.poll();
        self.look(ctx, false, every);
    }

    /// Takes in what a thread found; looks again, at the networks too, `every` so often.
    pub fn tick(&mut self, ctx: &egui::Context, every: Duration) {
        self.poll();
        if self.snap.is_none() {
            self.refresh(ctx);
        }
        self.look(ctx, true, every);
    }

    /// No more looks (the pages from Installing on).
    pub fn rest(&mut self) {
        self.looks = None;
    }

    /// Has the looks go on, on a thread that wakes the window only for a change; not while something is under way, whose own look
    /// comes last.
    fn look(&mut self, ctx: &egui::Context, all: bool, every: Duration) {
        if self.pending.is_some() || self.looks.as_ref().is_some_and(|(a, _)| *a == all) {
            return;
        }
        let first = every.saturating_sub(self.read_at.map_or(every, |t| t.elapsed()));
        let read = if all { self.backend.read } else { self.backend.adapters };
        self.looks = Some((all, Watching::start(ctx, (first, every), None, read, looks_the_same)));
    }

    pub fn poll(&mut self) {
        if let Some((all, s)) = self.looks.as_ref().and_then(|(all, w)| Some((*all, w.news()?))) {
            self.read_at = Some(Instant::now());
            if all {
                self.take(s);
            } else {
                self.take_adapters(s);
            }
        }
        let Some(rx) = &self.pending else { return };
        let Ok(m) = rx.try_recv() else { return };
        self.pending = None;
        self.asked = false;
        match m {
            Msg::Read(s) => self.take(s),
            Msg::Radio(r, s) => {
                self.take(s);
                self.then = Some(Stop::First);
                if let Err(e) = r {
                    self.message = Some((false, e));
                }
            }
            Msg::Joined(asked, r, s) => {
                self.take(s);
                self.joining = None;
                self.read_at = Some(Instant::now());
                self.message = Some(match r {
                    Ok(()) => {
                        self.form = None;
                        self.joined = true;
                        self.then = Some(Stop::Next);
                        (true, format!("Connected to “{}”. This network is saved for the installed system.", asked.ssid))
                    }
                    Err(e) => {
                        // a password too short or too long never left the page: it stays to be put right
                        if let Some(f) = self.form.as_mut().filter(|_| is_length(&e)) {
                            f.password = asked.password;
                        }
                        // the form opens again, and with it what it says of the password: into view, as when it was opened
                        self.scroll_to_form = 2;
                        (false, e)
                    }
                });
            }
        }
    }

    /// Whether what the person asks for can start now: the page's own look, if one is under way, is dropped for it, what they
    /// asked for before is not. (The buttons for it are not greyed out meanwhile: that would take the keyboard away from them
    /// at every look.)
    fn free(&mut self) -> bool {
        if self.asked || self.joining.is_some() {
            return false;
        }
        self.pending = None;
        self.asked = true;
        true
    }

    pub fn rescan(&mut self, ctx: &egui::Context) {
        if self.free() {
            let (rescan, read) = (self.backend.rescan, self.backend.read);
            self.read_at = Some(Instant::now());
            self.run(ctx, move || {
                rescan();
                Msg::Read(read())
            });
        }
    }

    pub fn radio_on(&mut self, ctx: &egui::Context) {
        if self.free() {
            let (on, read) = (self.backend.radio_on, self.backend.read);
            self.message = None;
            self.run(ctx, move || {
                let r = on();
                std::thread::sleep(Duration::from_secs(2));
                Msg::Radio(r, read())
            });
        }
    }

    /// Opens a network's form, nothing typed in it yet.
    pub fn open(&mut self, r: Request) {
        self.form = Some(r);
        self.fields = Fields::default();
        self.scroll_to_form = 2;
    }

    /// `--demo error-network-password-refused|error-network-password-short`: this network's form, just not joined with
    /// `password`, and `why`.
    pub fn demo_not_joined(&mut self, ssid: &str, password: &str, why: &str) {
        self.open(Request::new(ssid, password));
        self.fields.given = true;
        self.message = Some((false, why.into()));
    }

    /// Join what the form says (an open network: `Request::new(name, "")`). The password leaves this page with the join and is
    /// not kept; the form stays open to try again when it did not work, empty but for a password NetworkManager was never given
    /// (too short or too long).
    pub fn join(&mut self, ctx: &egui::Context, r: Request) {
        if self.pending.is_some() && self.joining.is_none() {
            // a look is under way: its answer is dropped, the join's own look follows it
            self.pending = None;
        }
        if self.pending.is_some() {
            return;
        }
        if let Some(f) = &mut self.form {
            f.password.clear();
        }
        let (join, read) = (self.backend.join, self.backend.read);
        self.joining = Some(r.ssid.clone());
        self.asked = false;
        self.message = None;
        self.fields = Fields { given: !r.password.is_empty(), ..Fields::default() };
        self.run(ctx, move || {
            let done = join(&r);
            Msg::Joined(r, done, read())
        });
    }
}

/// Four bars and, for a secured network, a lock, drawn at the right end of `rect`.
fn marks(p: &egui::Painter, rect: egui::Rect, pal: &Palette, w: &Wifi, fg: egui::Color32) {
    let lit = bars(w.signal);
    let base = egui::pos2(rect.right() - 34.0, rect.center().y + 8.0);
    for i in 0..4 {
        let h = 5.0 + 4.0 * i as f32;
        let x = base.x + 5.0 * i as f32;
        let bar = egui::Rect::from_min_max(egui::pos2(x, base.y - h), egui::pos2(x + 3.0, base.y));
        p.rect_filled(bar, CornerRadius::same(1), if i < lit { fg } else { pal.border });
    }
    if w.secured {
        let c = egui::pos2(rect.right() - 52.0, rect.center().y + 3.0);
        let body = egui::Rect::from_center_size(c, vec2(11.0, 8.0));
        p.rect_filled(body, CornerRadius::same(2), fg);
        let shackle = egui::Rect::from_min_max(egui::pos2(c.x - 3.5, c.y - 10.0), egui::pos2(c.x + 3.5, c.y - 2.0));
        p.rect_stroke(shackle, CornerRadius::same(3), Stroke::new(1.6, fg), egui::StrokeKind::Middle);
    }
}

/// The frame of a row, with an id after its `name`: the list is read again every few seconds, and the keyboard stays with the
/// network, not with its place.
fn row_frame(ui: &mut egui::Ui, pal: &Palette, name: &str, accent: bool, open: bool) -> (egui::Rect, egui::Response) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(460.0), 36.0), Sense::hover());
    let r = ui.interact(rect, ui.scope_id().with(("network", name)), Sense::click());
    let fill = if accent {
        pal.accent
    } else if r.hovered() || open {
        pal.hover
    } else {
        pal.field
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    if r.hovered() && !accent {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (rect, r)
}

/// A network's row: to screen readers a button named after the network, whether it is secured, its signal and whether this
/// computer is on it the description, expanded while its form is open under it.
fn wifi_row(ui: &mut egui::Ui, pal: &Palette, w: &Wifi, open: bool) -> egui::Response {
    let (rect, r) = row_frame(ui, pal, &w.ssid, w.in_use, open);
    crate::readers::button(&r, &w.ssid);
    crate::readers::describe(&r, &wifi_said(w));
    r.ctx.accesskit_node_builder(r.id, |node| node.set_expanded(open));
    let p = ui.painter();
    let fg = if w.in_use { pal.on_accent() } else { pal.text };
    let label = if w.in_use { format!("✔  {}", w.ssid) } else { w.ssid.clone() };
    p.text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(14.0), fg);
    if w.in_use {
        p.text(rect.right_center() - vec2(66.0, 0.0), Align2::RIGHT_CENTER, "Connected", FontId::proportional(12.0), fg);
    }
    marks(p, rect, pal, w, fg);
    r
}

/// What a screen reader says of a network after its name: "Secured, 3 of 4 bars", "Connected, open, 2 of 4 bars".
fn wifi_said(w: &Wifi) -> String {
    let n = bars(w.signal);
    match (w.in_use, w.secured) {
        (true, true) => format!("Connected, secured, {n} of 4 bars"),
        (true, false) => format!("Connected, open, {n} of 4 bars"),
        (false, true) => format!("Secured, {n} of 4 bars"),
        (false, false) => format!("Open, {n} of 4 bars"),
    }
}

/// An address with a Copy button beside it.
fn address_line(ui: &mut egui::Ui, pal: &Palette, text: &str, mac: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{text} {mac}")).color(pal.dim));
        let copy = ui.small_button("Copy").on_hover_text("Copy the address");
        // (a page can have several: to screen readers each is named with its address)
        crate::readers::button(&copy, &format!("Copy {mac}"));
        if copy.clicked() {
            ui.ctx().copy_text(mac.to_string());
        }
    });
}

enum FormAct {
    None,
    Join,
    Cancel,
}

/// The form under a network's row, or the hidden network's: its name and security (hidden), the password (when it asks for
/// one), the address the network will see with the choice of this computer's real one (while the system gives each network a
/// private address), Join and Cancel. What is wrong with the name or the password is under its field, as on the Account page.
/// Opened, its first field to fill in has the keyboard; Enter goes from the name to the password, and in the last field it
/// joins, or goes to the name that is missing.
/// Each field and its message share a scope: egui tells widgets apart by their place among the others, and a message that comes
/// or goes must not take the keyboard away from what is below it.
fn form(ui: &mut egui::Ui, pal: &Palette, net: &mut Net, snap: &Snapshot) -> FormAct {
    let Net { form: Some(f), fields, message, scroll_to_form: scroll, .. } = net else { return FormAct::None };
    let mut act = FormAct::None;
    let asks = if f.hidden { f.secured } else { snap.networks.iter().find(|w| w.ssid == f.ssid).is_none_or(|w| w.secured) };
    // the field to fill in has the keyboard as the form opens, and keeps it when the mouse chose something beside it
    let opened = *scroll > 0;
    let wanted = |ui: &egui::Ui| opened || ui.input(|i| i.pointer.any_click()) && ui.memory(|m| m.focused().is_none());
    let shown = egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 0, top: 6, bottom: 6 }).show(ui, |ui| {
        let mut enter = false;
        let mut name = None;
        let mut to_password = false;
        if f.hidden {
            ui.scope(|ui| {
                let r = ui
                    .add(egui::TextEdit::singleline(&mut f.ssid).hint_text("Network name").desired_width(300.0).margin(vec2(8.0, 6.0)))
                    .accessible_name("Network name");
                // (a name already there is only gone back to when nothing else is to be typed)
                if wanted(ui) && (f.ssid.is_empty() || !asks) {
                    r.request_focus();
                }
                to_password = entered(&r) && asks;
                enter = entered(&r) && !asks;
                fields.name.look(&r);
                // (only spaces are no name either)
                if f.ssid.trim().is_empty() && (fields.name.left || !f.ssid.is_empty()) {
                    crate::mark_field(ui, pal, &r, "Enter the network's name");
                }
                name = Some(r);
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                crate::level(ui);
                ui.label("Security");
                for (secured, label) in [(false, "None"), (true, "WPA/WPA2/WPA3 Personal")] {
                    let on = f.secured == secured;
                    let b = egui::Button::new(RichText::new(label).color(if on { pal.on_accent() } else { pal.text })).fill(if on {
                        pal.accent
                    } else {
                        pal.field
                    });
                    let r = ui.add(b);
                    // a choice of one
                    crate::readers::choice(&r, egui::Role::RadioButton, label, on);
                    if r.clicked() {
                        f.secured = secured;
                    }
                }
            });
            ui.add_space(4.0);
        }
        // the last field, where Enter joins
        let mut last = name.clone();
        if asks {
            let hint = if f.hidden || f.ssid.is_empty() { "Password".to_string() } else { format!("Password for “{}”", f.ssid) };
            if fields.given {
                if let Some((_, m)) = message.take_if(|(ok, m)| !*ok && (m == REFUSED || is_length(m))) {
                    fields.wrong = Some(if is_length(&m) { m } else { not_joined(&m) });
                }
            }
            ui.scope(|ui| {
                let edit = egui::TextEdit::singleline(&mut f.password).hint_text(&hint).desired_width(300.0).margin(vec2(8.0, 6.0));
                let r = yggdrasil_ui::widgets::password(ui, edit).accessible_name(hint);
                enter = entered(&r);
                if to_password || wanted(ui) && !(f.hidden && f.ssid.is_empty()) {
                    r.request_focus();
                }
                fields.password.look(&r);
                fields.password.left |= enter;
                if r.changed() {
                    fields.wrong = None;
                }
                if let Some(wrong) = &fields.wrong {
                    crate::mark_field(ui, pal, &r, wrong);
                } else if fields.password.left && f.password.is_empty() {
                    crate::mark_field(ui, pal, &r, "Enter the network's password");
                }
                last = Some(r);
            });
            ui.add_space(4.0);
        }
        if snap.private_wifi {
            ui.checkbox(&mut f.real_address, "Use your computer's real address (for networks that reserve or allow specific addresses)");
        }
        let seen = mac::seen_by_network(&snap.addresses, snap.private_wifi, f.real_address);
        let many = seen.len() > 1;
        for (label, m) in seen {
            match m {
                Some(m) => address_line(
                    ui,
                    pal,
                    &if many { format!("{label}: MAC address") } else { "Your computer's Wi-Fi MAC address:".into() },
                    &m,
                ),
                None => {
                    let what = if many {
                        format!("{label}: a private address just for this network")
                    } else {
                        "A private address just for this network (created when you join).".into()
                    };
                    ui.label(RichText::new(what).color(pal.dim));
                }
            }
        }
        ui.add_space(4.0);
        let ready = !f.ssid.trim().is_empty() && (!asks || !f.password.is_empty());
        ui.horizontal(|ui| {
            let b = egui::Button::new(RichText::new("Join").color(pal.on_accent())).fill(pal.accent).min_size(vec2(70.0, 30.0));
            let join = ui.add_enabled(ready, b);
            if opened && last.is_none() {
                join.request_focus();
            }
            if ready && (join.clicked() || enter) {
                act = FormAct::Join;
            } else if let Some(field) = if f.ssid.trim().is_empty() { &name } else { &last }.as_ref().filter(|_| enter) {
                field.request_focus();
            }
            if ui.button("Cancel").clicked() {
                act = FormAct::Cancel;
            }
        });
    });
    if *scroll > 0 {
        *scroll -= 1;
        shown.response.scroll_to_me(Some(egui::Align::BOTTOM));
    }
    act
}

/// What is said of a join that did not work.
fn not_joined(why: &str) -> String {
    format!("{why} Nothing was saved. Check it and try again.")
}

/// The page itself. Opened while the computer is offline, its first network has the keyboard; online, Next.
pub fn page(ui: &mut egui::Ui, pal: &Palette, net: &mut Net, keyboard: &mut Keyboard) {
    let ctx = ui.ctx().clone();
    let st = net.state();
    let snap = net.snap.clone().unwrap_or_default();
    let address_of = |device: &str| snap.addresses.iter().find(|a| a.device == device).map(|a| a.address.clone()).filter(|a| !a.is_empty());
    match &st {
        State::Checking => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Looking for networks…").color(pal.dim));
            });
        }
        State::Wired => {
            ui.label(RichText::new("✔  Connected by cable (Ethernet)").strong().color(pal.green));
            let wired = snap.devices.iter().find(|d| d.kind == "ethernet" && d.state.starts_with("connected"));
            if let Some(m) = wired.and_then(|d| address_of(&d.device)) {
                address_line(ui, pal, "Wired MAC address:", &m);
            }
            ui.label(RichText::new("You're online. Press Next to continue.").color(pal.dim));
        }
        State::Wifi(n) => {
            ui.label(RichText::new(format!("✔  Connected to “{n}”")).strong().color(pal.green));
            ui.label(RichText::new("You're online. Press Next to continue.").color(pal.dim));
        }
        State::NoHardware => {
            ui.label(RichText::new("No network hardware was found.").color(pal.dim));
        }
        State::Offline => {}
    }
    if !snap.wired_up() && snap.cable() {
        ui.add_space(4.0);
        ui.label(RichText::new("A network cable is plugged in. Waiting for it to connect…").color(pal.dim));
        if let Some(m) = snap
            .devices
            .iter()
            .find(|d| d.kind == "ethernet" && yggdrasil_netjoin::list::cable_in(&d.state))
            .and_then(|d| address_of(&d.device))
        {
            address_line(ui, pal, "Wired MAC address:", &m);
        }
    }
    if snap.has_wifi() {
        ui.add_space(12.0);
        let adapters = snap.devices.iter().filter(|d| d.kind == "wifi").count();
        ui.label(RichText::new("Wi-Fi").strong().color(pal.dim));
        if adapters > 1 {
            ui.label(
                RichText::new(format!(
                    "{adapters} Wi-Fi adapters. Networks found by any of them are listed, and the adapter with the best signal is used \
                     to join."
                ))
                .color(pal.dim),
            );
        }
        // each adapter's own address, for networks that reserve or allow addresses
        for a in snap.addresses.iter().filter(|a| a.kind == "wifi" && !a.real().is_empty()) {
            address_line(ui, pal, &format!("{} · MAC address", a.label()), a.real());
        }
        if snap.private_wifi && !snap.addresses.is_empty() {
            ui.label(
                RichText::new(
                    "Each network sees its own private address unless you select “Use your computer's real address” when you join.",
                )
                .color(pal.dim),
            );
        }
        ui.add_space(4.0);
        if !snap.wifi_on {
            ui.label("Wi-Fi is off.");
            ui.horizontal(|ui| {
                let on = steady(ui, "radio", |ui| ui.add(egui::Button::new("Turn on Wi-Fi").min_size(vec2(140.0, 30.0))));
                if !net.online() {
                    keyboard.take(Stop::First, &on);
                }
                if on.clicked() {
                    on.surrender_focus();
                    net.radio_on(&ctx);
                }
                if net.asked {
                    ui.spinner();
                }
            });
        } else {
            if snap.networks.is_empty() {
                ui.label(RichText::new("No networks found yet.").color(pal.dim));
            }
            let mut click: Option<Wifi> = None;
            let mut act = FormAct::None;
            let joining = net.joining.is_some();
            // the row that had the keyboard is gone with its network: the one in its place has it now (the last one: Hidden network)
            let gone =
                net.at.take().filter(|(ssid, _)| snap.networks.iter().all(|w| w.ssid != *ssid)).map(|(_, n)| n.min(snap.networks.len()));
            for (n, w) in snap.networks.iter().enumerate() {
                let open = net.form.as_ref().is_some_and(|f| !f.hidden && f.ssid == w.ssid);
                let row = wifi_row(ui, pal, w, open);
                if gone == Some(n) {
                    row.request_focus();
                }
                if row.has_focus() {
                    net.at = Some((w.ssid.clone(), n));
                }
                if !net.online() {
                    keyboard.take(Stop::First, &row);
                }
                if row.clicked() && !w.in_use && !joining {
                    click = Some(w.clone());
                }
                if open && !joining {
                    act = steady(ui, ("form", &w.ssid), |ui| form(ui, pal, net, &snap));
                    if matches!(act, FormAct::Cancel) {
                        row.request_focus();
                    }
                }
                ui.add_space(4.0);
            }
            // a network that does not broadcast its name: joined by its name
            let hidden_open = net.form.as_ref().is_some_and(|f| f.hidden);
            let (rect, r) = row_frame(ui, pal, "", false, hidden_open);
            crate::readers::button(&r, "Hidden network…");
            r.ctx.accesskit_node_builder(r.id, |node| node.set_expanded(hidden_open));
            if gone == Some(snap.networks.len()) {
                r.request_focus();
            }
            ui.painter().text(
                rect.left_center() + vec2(12.0, 0.0),
                Align2::LEFT_CENTER,
                "Hidden network…",
                FontId::proportional(14.0),
                pal.text,
            );
            if !net.online() {
                keyboard.take(Stop::First, &r);
            }
            if r.clicked() && !joining {
                net.message = None;
                net.open(Request { hidden: true, secured: true, ..Request::default() });
            }
            if hidden_open && !joining {
                act = steady(ui, ("form", ""), |ui| form(ui, pal, net, &snap));
                if matches!(act, FormAct::Cancel) {
                    r.request_focus();
                }
            }
            match act {
                FormAct::Join => {
                    if let Some(f) = net.form.clone() {
                        net.join(&ctx, f);
                    }
                }
                FormAct::Cancel => net.form = None,
                FormAct::None => {}
            }
            if let Some(w) = click {
                net.message = None;
                if w.secured || snap.private_wifi {
                    // a password to type, or the address to choose first
                    if !net.form.as_ref().is_some_and(|f| !f.hidden && f.ssid == w.ssid) {
                        net.open(Request::new(&w.ssid, ""));
                    }
                } else {
                    net.form = None;
                    net.join(&ctx, Request::new(&w.ssid, ""));
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if steady(ui, "rescan", |ui| ui.button("Scan again")).clicked() {
                    net.rescan(&ctx);
                }
                if net.busy() && net.joining.is_none() && net.snap.is_some() {
                    ui.spinner();
                }
            });
        }
    }
    if let Some(n) = &net.joining {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Joining “{n}”…"));
        });
    }
    if let Some((ok, m)) = &net.message {
        ui.add_space(8.0);
        let text = if *ok { m.clone() } else { not_joined(m) };
        ui.add(egui::Label::new(RichText::new(text).color(if *ok { pal.green } else { pal.red })).wrap());
    }
    if let Some(note) = st.note() {
        ui.add_space(14.0);
        ui.add(egui::Label::new(RichText::new(note).color(pal.amber)).wrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use yggdrasil_netjoin::list::NetDevice;

    fn dev(kind: &str, state: &str, conn: &str) -> NetDevice {
        NetDevice { device: format!("{kind}0"), kind: kind.into(), state: state.into(), connection: conn.into() }
    }

    fn snap(devices: Vec<NetDevice>, networks: Vec<Wifi>) -> Snapshot {
        Snapshot { wifi_on: true, devices, networks, ..Snapshot::default() }
    }

    #[test]
    fn the_state_follows_the_adapters() {
        assert_eq!(state(None), State::Checking);
        assert_eq!(
            state(Some(&snap(vec![dev("ethernet", "connected", "Wired 1"), dev("wifi", "disconnected", "")], vec![]))),
            State::Wired
        );
        let wifi = snap(
            vec![dev("ethernet", "unavailable", ""), dev("wifi", "connected", "Example-5G")],
            vec![Wifi { in_use: true, ssid: "Example-5G".into(), signal: 80, secured: true, bssids: vec![] }],
        );
        assert_eq!(state(Some(&wifi)), State::Wifi("Example-5G".into()));
        assert_eq!(state(Some(&snap(vec![dev("wifi", "disconnected", "")], vec![]))), State::Offline);
        assert_eq!(state(Some(&snap(vec![dev("ethernet", "disconnected", "")], vec![]))), State::Offline, "a cable, no Wi-Fi");
        assert_eq!(state(Some(&Snapshot::default())), State::NoHardware);
    }

    #[test]
    fn the_note_shows_while_offline_only() {
        assert_eq!(State::Offline.note(), Some(OFFLINE_NOTE));
        assert_eq!(State::NoHardware.note(), Some(OFFLINE_NOTE), "no network hardware: the same note");
        assert_eq!(State::Wired.note(), None);
        assert_eq!(State::Wifi("Example-5G".into()).note(), None);
        assert_eq!(State::Checking.note(), None, "not before the first look");
        for word in ["drivers", "Razer", "Corsair", "browsers", "updates", "Settings > Wi-Fi & network"] {
            assert!(OFFLINE_NOTE.contains(word), "{word}");
        }
        assert_eq!(State::Wired.summary(), "Connected (wired)");
        assert_eq!(State::Offline.summary(), "Not connected");
    }

    #[test]
    fn signal_bars() {
        assert_eq!([0, 25, 26, 50, 51, 75, 76, 100].map(bars), [1, 1, 2, 2, 3, 3, 4, 4]);
    }

    #[test]
    fn the_demo_has_made_up_networks_and_joins_nothing() {
        let s = demo_snapshot();
        assert!(s.networks.iter().all(|w| w.ssid.contains("Example")));
        assert_eq!(state(Some(&s)), State::Offline);
        assert!(s.has_wifi() && !s.cable());
        assert!((DEMO.join)(&Request::new("Example-5G", "x")).is_err());
        assert!(s.addresses.iter().all(|a| a.real().starts_with("02:00:00:00:00:")), "made-up, locally administered addresses");
        assert!((DEMO.radio_on)().is_err());
    }

    #[test]
    fn the_rules_as_welcome_is_left() {
        let wifi = || dev("wifi", "disconnected", "");
        assert_eq!(decision(&snap(vec![dev("ethernet", "connected", "Wired 1"), wifi()], vec![])), Decision::Skip, "online by cable");
        assert_eq!(
            decision(&snap(vec![dev("ethernet", "connecting (getting IP configuration)", "Wired 1"), wifi()], vec![])),
            Decision::Wait,
            "a cable in, still getting its address"
        );
        assert_eq!(decision(&snap(vec![dev("ethernet", "connecting (prepare)", "")], vec![])), Decision::Skip, "no Wi-Fi: no wait");
        assert_eq!(decision(&snap(vec![dev("ethernet", "connected", "Wired 1")], vec![])), Decision::Skip);
        assert_eq!(decision(&snap(vec![dev("ethernet", "unavailable", "")], vec![])), Decision::Skip, "no Wi-Fi, no cable");
        assert_eq!(decision(&Snapshot::default()), Decision::Skip, "no network hardware at all");
        assert_eq!(decision(&snap(vec![dev("ethernet", "unavailable", ""), wifi()], vec![])), Decision::Show);
        assert_eq!(
            decision(&snap(vec![dev("ethernet", "disconnected", ""), wifi()], vec![])),
            Decision::Show,
            "a cable that did not connect"
        );
        assert_eq!(decision(&snap(vec![wifi()], vec![])), Decision::Show);
    }

    static CONNECTING_CALLS: AtomicUsize = AtomicUsize::new(0);
    /// A cable that is still connecting for the first two looks, then connected.
    fn connects_on_the_third_look() -> Snapshot {
        let state = if CONNECTING_CALLS.fetch_add(1, Ordering::SeqCst) < 2 { "connecting (getting IP configuration)" } else { "connected" };
        snap(vec![dev("ethernet", state, "Wired 1"), dev("wifi", "disconnected", "")], vec![])
    }
    fn never_connects() -> Snapshot {
        snap(vec![dev("ethernet", "connecting (getting IP configuration)", "Wired 1"), dev("wifi", "disconnected", "")], vec![])
    }

    #[test]
    fn a_cable_still_connecting_is_waited_for_a_moment() {
        let ms = Duration::from_millis;
        let mut net = Net::new(Backend { adapters: connects_on_the_third_look, ..FAKE });
        net.decide_now(ms(5000), ms(1));
        assert!(net.skip_page, "it connected while Welcome waited: no page");
        assert_eq!(CONNECTING_CALLS.load(Ordering::SeqCst), 3);
        assert_eq!(net.state(), State::Wired);
        let mut net = Net::new(Backend { adapters: never_connects, ..FAKE });
        let t = Instant::now();
        net.decide_now(ms(60), ms(5));
        assert!(t.elapsed() >= ms(60) && t.elapsed() < ms(2000), "waits its limit, no longer");
        assert!(!net.skip_page, "still connecting after the wait: the page is shown");
    }

    static PLUG_CALLS: AtomicUsize = AtomicUsize::new(0);
    /// The built-in adapter alone for the first look; then a USB adapter beside it, hearing a network of its own.
    fn usb_adapter_plugged_in() -> Snapshot {
        let net = |n: &str, signal: u8| Wifi { in_use: false, ssid: n.into(), signal, secured: true, bssids: vec![] };
        if PLUG_CALLS.fetch_add(1, Ordering::SeqCst) == 0 {
            snap(vec![dev("wifi", "disconnected", "")], vec![net("Example-5G", 40)])
        } else {
            let usb = NetDevice { device: "wlan1".into(), kind: "wifi".into(), state: "disconnected".into(), connection: String::new() };
            snap(vec![dev("wifi", "disconnected", ""), usb], vec![net("Example-5G", 70), net("Example-Far", 55)])
        }
    }

    #[test]
    fn an_adapter_plugged_in_while_the_page_is_open_shows_up() {
        let ctx = egui::Context::default();
        let mut net = Net::new(Backend { read: usb_adapter_plugged_in, ..FAKE });
        let wifi_count = |n: &Net| n.snap.as_ref().map(|s| s.devices.iter().filter(|d| d.kind == "wifi").count());
        net.tick(&ctx, OFTEN);
        wait(&mut net);
        assert_eq!(wifi_count(&net), Some(1));
        assert_eq!(net.snap.as_ref().unwrap().networks.len(), 1);
        // the page looks again by itself, at the adapters too
        wait_until(&mut net, |n| n.tick(&ctx, OFTEN), |n| wifi_count(n) == Some(2));
        let names: Vec<String> = net.snap.as_ref().unwrap().networks.iter().map(|w| w.ssid.clone()).collect();
        assert_eq!(names, ["Example-5G", "Example-Far"], "the networks either adapter hears");
    }

    // ---- joining, with a made-up NetworkManager behind the page (never the real one)

    fn fake_read() -> Snapshot {
        snap(
            vec![dev("wifi", "disconnected", "")],
            vec![Wifi { in_use: false, ssid: "Example-5G".into(), signal: 70, secured: true, bssids: vec![] }],
        )
    }
    fn fake_join(r: &Request) -> Result<(), String> {
        let (ssid, pw) = (r.ssid.as_str(), r.password.as_str());
        assert_eq!(ssid, "Example-5G");
        if pw == "right" {
            Ok(())
        } else {
            Err("The password wasn't accepted.".into())
        }
    }
    const FAKE: Backend = Backend { read: fake_read, adapters: fake_read, rescan: || {}, radio_on: || Ok(()), join: fake_join };

    /// How often the pages look here.
    const OFTEN: Duration = Duration::from_millis(5);

    /// Has the page drawn (`page`) until `there` (10 s at most).
    fn wait_until(net: &mut Net, page: impl Fn(&mut Net), there: impl Fn(&Net) -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            page(net);
            if there(net) {
                return;
            }
            assert!(Instant::now() < until, "waited 10 s: {:?}", net.snap);
            std::thread::sleep(OFTEN);
        }
    }

    /// The looks under way when something is asked for do not come after its own: a network joined stays joined on the page, a
    /// small change of its signal is not one, and the looks go on afterwards.
    #[test]
    fn a_look_of_before_a_join_is_not_the_last_word() {
        let ctx = egui::Context::default();
        let mut net = Net::new(FAKE);
        wait_until(&mut net, |n| n.tick(&ctx, OFTEN), |n| n.looks.is_some());
        net.join(&ctx, Request::new("Example-5G", "right"));
        assert!(net.looks.is_none() && net.busy());
        net.tick(&ctx, OFTEN);
        assert!(net.looks.is_none() || !net.busy(), "no look beside the join");
        wait(&mut net);
        net.tick(&ctx, OFTEN);
        assert!(net.looks.is_some());
        net.rest();
        assert!(net.looks.is_none());
        let with = |signal: u8| snap(vec![], vec![Wifi { signal, ..fake_read().networks.remove(0) }]);
        assert!(looks_the_same(&with(70), &with(72)) && !looks_the_same(&with(70), &with(10)));
    }

    fn wait(net: &mut Net) {
        let until = Instant::now() + Duration::from_secs(5);
        while net.busy() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
            net.poll();
        }
        assert!(!net.busy());
    }

    #[test]
    fn a_wrong_password_says_so_and_is_not_kept() {
        let ctx = egui::Context::default();
        let mut net = Net::new(FAKE);
        net.form = Some(Request::new("Example-5G", "wrong"));
        net.join(&ctx, net.form.clone().unwrap());
        assert_eq!(net.form.as_ref().unwrap().password, "", "the password leaves the page with the join");
        assert_eq!(net.joining.as_deref(), Some("Example-5G"));
        wait(&mut net);
        assert_eq!(net.joining, None);
        assert_eq!(net.message, Some((false, "The password wasn't accepted.".into())));
        assert_eq!(net.form.as_ref().map(|f| f.ssid.as_str()), Some("Example-5G"), "the form stays open to try again");
        assert!(!net.joined);
        net.form.as_mut().unwrap().password = "right".into();
        net.join(&ctx, net.form.clone().unwrap());
        wait(&mut net);
        assert!(net.message.as_ref().is_some_and(|(ok, m)| *ok && m.contains("Example-5G")));
        assert_eq!(net.form, None);
        assert!(net.joined, "a join that worked: the page may return to where the person came from");
    }

    static ASKED: std::sync::Mutex<Vec<Request>> = std::sync::Mutex::new(Vec::new());
    fn recording_join(r: &Request) -> Result<(), String> {
        ASKED.lock().unwrap().push(r.clone());
        Ok(())
    }

    #[test]
    fn a_hidden_network_and_the_real_address_go_to_the_join() {
        let ctx = egui::Context::default();
        let mut net = Net::new(Backend { join: recording_join, ..FAKE });
        let hidden = Request { ssid: "Example-Hidden".into(), password: "pw".into(), hidden: true, secured: true, real_address: true };
        net.form = Some(hidden.clone());
        net.join(&ctx, hidden.clone());
        wait(&mut net);
        assert_eq!(ASKED.lock().unwrap().as_slice(), [hidden], "name, security, password and the address choice, as typed");
        assert!(net.joined && net.form.is_none());
    }

    static WATCH_CALLS: AtomicUsize = AtomicUsize::new(0);
    static CABLE_IN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// What the watch on the later pages sees: offline with the built-in adapter, then a USB Wi-Fi adapter, then a cable.
    fn later_on() -> Snapshot {
        let usb = NetDevice { device: "wlan1".into(), kind: "wifi".into(), state: "disconnected".into(), connection: String::new() };
        match WATCH_CALLS.fetch_add(1, Ordering::SeqCst) {
            _ if CABLE_IN.load(Ordering::SeqCst) => {
                snap(vec![dev("ethernet", "connected", "Wired 1"), dev("wifi", "disconnected", ""), usb], vec![])
            }
            0 => snap(vec![dev("ethernet", "unavailable", ""), dev("wifi", "disconnected", "")], vec![]),
            _ => snap(vec![dev("ethernet", "unavailable", ""), dev("wifi", "disconnected", ""), usb], vec![]),
        }
    }

    #[test]
    fn the_later_pages_notice_an_adapter_or_a_cable() {
        let ctx = egui::Context::default();
        let mut net = Net::new(Backend { adapters: later_on, ..FAKE });
        let known = Wifi { in_use: false, ssid: "Example-5G".into(), signal: 70, secured: true, bssids: vec![] };
        net.snap = Some(Snapshot { networks: vec![known.clone()], private_wifi: true, ..later_on() });
        wait_until(&mut net, |n| n.watch(&ctx, OFTEN), |n| n.new_adapter);
        assert_eq!(net.state(), State::Offline);
        let s = net.snap.clone().unwrap();
        assert_eq!(s.networks, [known], "the watch asks for the adapters only: the networks stay");
        assert!(s.private_wifi);
        net.new_adapter = false;
        CABLE_IN.store(true, Ordering::SeqCst);
        wait_until(&mut net, |n| n.watch(&ctx, OFTEN), |n| n.state() == State::Wired);
        assert!(net.online() && net.state().note().is_none(), "the notes go");
        assert!(!net.new_adapter);
    }

    /// The Network page to screen readers (YGG-269): each network a button by its name, whether it is secured and its signal
    /// the description, expanded while its form is open; "Hidden network…" a button too; the hidden network's form with its
    /// fields named and its security a choice of two, the one chosen checked.
    #[test]
    fn the_networks_and_the_form_are_named_for_screen_readers() {
        use crate::readers::tests::{named, tree};
        use egui::accesskit::{Role, Toggled};
        let pal = yggdrasil_ui::theme::palette(true);
        let mut net = Net::new(DEMO);
        net.snap = Some(demo_snapshot());
        net.form = Some(Request { hidden: true, secured: true, ..Request::default() });
        let nodes = tree(|ui| page(ui, &pal, &mut net, &mut Keyboard::default()));
        let rows: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::Button && n.is_expanded().is_some())
            .map(|(_, n)| (n.label().unwrap_or_default(), n.description(), n.is_expanded() == Some(true)))
            .collect();
        assert_eq!(
            rows,
            [
                ("Example-5G", Some("Secured, 4 of 4 bars"), false),
                ("Example-Guest", Some("Open, 3 of 4 bars"), false),
                ("Cafe-Example", Some("Secured, 2 of 4 bars"), false),
                ("Example-2G", Some("Secured, 1 of 4 bars"), false),
                ("Hidden network…", None, true),
            ]
        );
        let s = |t: &str| Some(t.to_string());
        assert_eq!(
            named(&nodes, &[Role::TextInput, Role::PasswordInput]),
            [(Role::TextInput, s("Network name")), (Role::PasswordInput, s("Password"))]
        );
        let security: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == Role::RadioButton).map(|(_, n)| (n.label(), n.toggled())).collect();
        assert_eq!(security, [(Some("None"), Some(Toggled::False)), (Some("WPA/WPA2/WPA3 Personal"), Some(Toggled::True))]);
        // two addresses, two Copy buttons told apart
        let nodes = tree(|ui| {
            address_line(ui, &pal, "Wired MAC address:", "02:00:00:00:00:01");
            address_line(ui, &pal, "Wi-Fi MAC address:", "02:00:00:00:00:02");
        });
        let copy = |mac: &str| (Role::Button, Some(format!("Copy {mac}")));
        assert_eq!(named(&nodes, &[Role::Button]), [copy("02:00:00:00:00:01"), copy("02:00:00:00:00:02")]);
        // a network this computer is on says so
        let on = Wifi { in_use: true, ssid: "Example-5G".into(), signal: 40, secured: false, bssids: vec![] };
        assert_eq!(wifi_said(&on), "Connected, open, 2 of 4 bars");
    }
}
