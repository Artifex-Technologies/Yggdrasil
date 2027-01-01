//! What the top bar shows besides the clock: the desktops (workspaces), the network, Proton VPN (vpn.rs) and Bluetooth.
//! Read on threads of their own when they change, so the bar never waits on them and nothing is read while nothing happens: the
//! desktops from the compositor (yggdrasil-wm) after its events say they moved, by the thread that hears those; the network and
//! Bluetooth with the system's own tools after NetworkManager or BlueZ signal a change on the system bus. Neither waits for the
//! other: a compositor that is busy may take long to answer, and so may bluetoothctl. The parsing is separate from the commands so
//! it can be tested.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use yggdrasil_wm::own::patience;

use crate::asks::{Asked, PATIENCE};
use crate::vpn::{self, Vpn};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Net {
    /// No connection.
    #[default]
    Off,
    /// Wi-Fi, with its signal strength in percent.
    Wifi(u8),
    Wired,
    /// A phone sharing its connection over USB carries the traffic (YGG-107: with the phone and a Wi-Fi both up, the bar
    /// showed the Wi-Fi while everything went through the phone).
    Phone,
}

impl Net {
    /// The bar's icon for it (the signal shows in four steps).
    pub fn icon(self) -> &'static str {
        match self {
            Net::Off => "network-offline-symbolic",
            Net::Wired => "network-wired-symbolic",
            Net::Phone => "phone-symbolic",
            Net::Wifi(sig) if sig >= 75 => "network-wireless-signal-excellent-symbolic",
            Net::Wifi(sig) if sig >= 50 => "network-wireless-signal-good-symbolic",
            Net::Wifi(sig) if sig >= 25 => "network-wireless-signal-ok-symbolic",
            Net::Wifi(_) => "network-wireless-signal-weak-symbolic",
        }
    }

    /// What a screen reader says for it.
    pub fn words(self) -> String {
        match self {
            Net::Off => "no network".into(),
            Net::Wired => "wired network".into(),
            Net::Phone => "phone's network".into(),
            Net::Wifi(sig) => format!("Wi-Fi, signal {sig}%"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Bt {
    /// No Bluetooth adapter.
    #[default]
    Missing,
    Off,
    On,
    Connected,
}

impl Bt {
    /// The bar's icon for it.
    pub fn icon(self) -> &'static str {
        match self {
            Bt::Off => "bluetooth-disabled-symbolic",
            Bt::Connected => "bluetooth-active-symbolic",
            Bt::Missing | Bt::On => "bluetooth-paired-symbolic",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Desktop {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Status {
    pub desktops: Vec<Desktop>,
    pub current: usize,
    pub net: Net,
    pub bt: Bt,
    pub vpn: Vpn,
    /// The compositor says a window is being moved (its "move" and "moved"): only then does the panel look for a drag to the
    /// notch (YGG-145).
    pub moving: bool,
}

/// A part of it that was read again.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// The compositor says that its desktops changed: what it has now, and which is shown. (None: no answer.) A window that goes from
    /// one to another may change nothing of it, but what lies under the pop-ups.
    Desktops(Option<(Vec<Desktop>, usize)>),
    Moving(bool),
    Links(Net, Bt, Vpn),
}

impl Status {
    /// True: the bar shows something else now. (A window that moves changes nothing drawn.)
    pub fn take(&mut self, news: News) -> bool {
        let before = self.clone();
        match news {
            News::Desktops(Some((desktops, current))) => (self.desktops, self.current) = (desktops, current),
            // (the bar keeps what it has)
            News::Desktops(None) => {}
            News::Moving(moving) => self.moving = moving,
            News::Links(net, bt, vpn) => (self.net, self.bt, self.vpn) = (net, bt, vpn),
        }
        Status { moving: before.moving, ..self.clone() } != before
    }
}

/// The most desktops the "+" will make.
pub const MAX_DESKTOPS: usize = 9;

fn out(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        // (what it says is compared with English words)
        .env("LC_ALL", "C.UTF-8")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// The desktops the compositor has (the numbered workspaces that hold a window or are shown), in order, and the position of the
/// one in front. One is shown at least: with none there was no answer.
fn desktops(d: &yggdrasil_wm::Desk) -> Option<(Vec<Desktop>, usize)> {
    let found = d.desktops();
    let named = found.ids.iter().map(|id| Desktop { id: id.to_string(), name: format!("Desktop {id}") });
    (!found.ids.is_empty()).then(|| (named.collect(), found.at))
}

/// `nmcli -t -f TYPE,STATE device` and `nmcli -t -f IN-USE,SIGNAL dev wifi`.
pub fn parse_net(devices: &str, wifi: &str) -> Net {
    let up = |t: &str| devices.lines().any(|l| l.trim() == format!("{t}:connected"));
    if up("wifi") {
        let signal = wifi.lines().find_map(|l| l.strip_prefix("*:")).and_then(|s| s.trim().parse::<u8>().ok()).unwrap_or(60);
        Net::Wifi(signal)
    } else if up("ethernet") {
        Net::Wired
    } else {
        Net::Off
    }
}

/// `bluetoothctl show` (empty when there is no adapter) and `bluetoothctl devices Connected`.
pub fn parse_bt(show: &str, connected: &str) -> Bt {
    if show.trim().is_empty() || !show.contains("Controller") {
        Bt::Missing
    } else if !show.lines().any(|l| l.trim() == "Powered: yes") {
        Bt::Off
    } else if connected.lines().any(|l| l.trim_start().starts_with("Device ")) {
        Bt::Connected
    } else {
        Bt::On
    }
}

/// The link the internet goes through decides (the lowest default route, /proc/net/route); without one, what is connected.
pub fn net_from(route: &str, sys: &std::path::Path, devices: &str, wifi: &str) -> Net {
    use yggdrasil_netjoin::list::{internet_link, link_kind, Link};
    match internet_link(route, sys).map(|d| link_kind(sys, &d)) {
        Some(Link::Wifi) => match parse_net("wifi:connected", wifi) {
            Net::Wifi(s) => Net::Wifi(s),
            _ => Net::Wifi(60),
        },
        Some(Link::Phone) => Net::Phone,
        Some(Link::Wired) => Net::Wired,
        None => parse_net(devices, wifi),
    }
}

/// Runs nmcli with these arguments.
type Nmcli = Box<dyn Fn(&[&str]) -> String + Send>;

/// Where the network and Bluetooth are read from.
struct Sources {
    nmcli: Nmcli,
    bt: fn() -> Bt,
    /// /proc/net/route and /sys.
    route: PathBuf,
    sys: PathBuf,
}

impl Sources {
    fn real() -> Sources {
        Sources { nmcli: Box::new(|args| out("nmcli", args)), bt: read_bt, route: "/proc/net/route".into(), sys: "/sys".into() }
    }

    fn net(&self) -> Net {
        net_from(
            &std::fs::read_to_string(&self.route).unwrap_or_default(),
            &self.sys,
            &(self.nmcli)(&["-t", "-f", "TYPE,STATE", "device"]),
            // the signal of the network in use only: never a scan (`dev wifi` alone rescans when the last scan is 30 s old and
            // waits for it, 5.4 s on the laptop: YGG-129)
            &(self.nmcli)(&["-t", "-f", "IN-USE,SIGNAL", "dev", "wifi", "list", "--rescan", "no"]),
        )
    }

    /// NetworkManager's connectivity check: "full", "limited", "portal", "none", "unknown".
    fn connectivity(&self) -> String {
        (self.nmcli)(&["-t", "-f", "CONNECTIVITY", "general"]).trim().to_string()
    }

    /// Proton VPN's connection, if it has one.
    fn vpn(&self) -> Option<vpn::Link> {
        let active = || (self.nmcli)(&["-t", "-f", vpn::FIELDS, "connection", "show", "--active"]);
        vpn::tunnel_there(&self.sys).then(active).and_then(|active| vpn::link(&active))
    }
}

fn read_bt() -> Bt {
    parse_bt(&out("timeout", &["2", "bluetoothctl", "show"]), &out("timeout", &["2", "bluetoothctl", "devices", "Connected"]))
}

/// What a change asks to be read again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    pub net: bool,
    pub bt: bool,
    /// The Wi-Fi in use has this signal strength now (from NetworkManager's signal itself: nothing to run).
    pub signal: Option<u8>,
    /// The network was gone, or the computer slept, or this is the first reading: whether a VPN's server still answers is not known.
    pub doubt: bool,
    /// NetworkManager says that the computer goes to sleep, or that it does not sleep any more.
    pub asleep: Option<bool>,
}

impl Parts {
    const ALL: Parts = Parts { net: true, bt: true, signal: None, doubt: true, asleep: None };
    fn add(&mut self, o: Parts) {
        self.net |= o.net;
        self.bt |= o.bt;
        self.signal = o.signal.or(self.signal);
        self.doubt |= o.doubt;
        self.asleep = o.asleep.or(self.asleep);
    }

    /// NetworkManager's own state (its StateChanged): 10 asleep, 20 disconnected, 30 disconnecting, from 40 on it has or gets a network.
    fn of_state(state: u32) -> Parts {
        Parts { net: true, doubt: state < 40, asleep: Some(state == 10), ..Parts::default() }
    }
}

/// A burst of signals (NetworkManager says several things as a connection comes up) is read once it has been quiet this long,
/// and at least this often while it goes on.
const QUIET: Duration = Duration::from_millis(150);
const LONGEST: Duration = Duration::from_secs(1);
/// Nothing signals that a VPN's server has answered. While that alone is missing it is looked for after this long, then after twice as
/// long each time.
const LOOK: Duration = Duration::from_millis(250);

/// Reads the desktops, the network and Bluetooth at the start, and again only when something says they changed; sends each reading of
/// the network and Bluetooth that looks different in the bar from the one before (the signal shows in four steps). A network that wants
/// a sign-in first (a shop's guest Wi-Fi) gets one notification with a Sign in button, and is preferred until it is online, so the
/// portal's drop after the terms does not end on another network.
/// `said`: what the compositor tells the panel alone. `asked`: what the panel asks the compositor, and tells it (asks.rs).
pub fn spawn(tx: calloop::channel::Sender<News>, asked: Asked, said: impl Fn(yggdrasil_wm::PanelWord) + Send + 'static) {
    let (wake, woken) = mpsc::channel::<Parts>();
    std::thread::spawn(move || {
        if let Ok(conn) = crate::bus::system().and_then(|b| b.build()) {
            watch_system_bus(conn, wake);
        }
    });
    let desktops_tx = tx.clone();
    std::thread::spawn(move || {
        patience(PATIENCE);
        if let Some(desk) = yggdrasil_wm::Desk::detect() {
            watch_compositor(desk, &asked, |news| desktops_tx.send(news).is_ok(), said);
        }
        // (on another compositor there is nothing to hear)
        asked.until(None, None);
    });
    std::thread::spawn(move || read_links(&Sources::real(), &woken, |news| tx.send(news).is_ok()));
}

/// Reads the network, Proton VPN and Bluetooth, and again what `woken` says. `tell`: false when nobody hears it any more.
fn read_links(from: &Sources, woken: &mpsc::Receiver<Parts>, tell: impl Fn(News) -> bool) {
    let (mut net, mut bt) = Default::default();
    let mut connectivity = String::new();
    let mut signing_in: Option<String> = None;
    let (mut link, mut follow, mut asleep, mut look) = (None, vpn::Follow::default(), false, LOOK);
    let mut parts = Parts::ALL;
    let mut sent = None;
    let mut show = |net: Net, bt: Bt, vpn: Vpn| {
        let looks = Some((net.icon(), bt, vpn));
        std::mem::replace(&mut sent, looks) == looks || tell(News::Links(net, bt, vpn))
    };
    loop {
        if parts.net {
            net = from.net();
            link = from.vpn();
            look = LOOK;
            let c = from.connectivity();
            if portal_appeared(&connectivity, &c) {
                let active = (from.nmcli)(&["-t", "-f", "UUID,TYPE", "connection", "show", "--active"]);
                if let Some(u) = active_wifi(&active) {
                    prefer_while_signing_in(&u, true);
                    signing_in = Some(u);
                }
                ask_portal_sign_in();
            }
            if c == "full" {
                if let Some(u) = signing_in.take() {
                    prefer_while_signing_in(&u, false);
                }
            }
            connectivity = c;
        }
        if parts.bt {
            bt = (from.bt)();
        }
        if let (Some(sig), false, Net::Wifi(_)) = (parts.signal, parts.net, net) {
            net = Net::Wifi(sig);
        }
        let slept = asleep;
        asleep = parts.asleep.unwrap_or(slept);
        let away = asleep || net == Net::Off;
        let received = vpn::received(&from.sys);
        let vpn = follow.state(link.as_ref(), received, parts.doubt || slept || away);
        if !show(net, bt, vpn) {
            return;
        }
        // wait for the next change
        let first =
            if !away && follow.awaits(link.as_ref(), received) { woken.recv_timeout(look) } else { woken.recv().map_err(Into::into) };
        let first = match first {
            Ok(first) => first,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                look *= 2;
                parts = Parts::default();
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        // then for its burst to settle; only that a VPN may be gone is told at once
        parts = Parts::default();
        let until = Instant::now() + LONGEST;
        let mut next = Ok(first);
        while let Ok(p) = next {
            parts.add(p);
            if p.doubt && matches!(vpn, Vpn::On(_)) && !show(net, bt, Vpn::Wait) {
                return;
            }
            if Instant::now() >= until {
                break;
            }
            next = woken.recv_timeout(QUIET);
        }
    }
}

/// The system bus's signals from NetworkManager and BlueZ (and either of them starting or stopping), as the parts to read again.
/// Blocks on the bus; besides the Wi-Fi in use (asked once, then followed through the signals), nothing is asked of it.
fn watch_system_bus(conn: zbus::blocking::Connection, wake: mpsc::Sender<Parts>) {
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};
    let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else { return };
    let rules = [
        "type='signal',sender='org.freedesktop.NetworkManager'",
        "type='signal',sender='org.bluez'",
        "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.NetworkManager'",
        "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.bluez'",
    ];
    for r in rules {
        let Ok(rule) = zbus::MatchRule::try_from(r) else { return };
        if dbus.add_match_rule(rule).is_err() {
            return;
        }
    }
    // the access point each Wi-Fi device uses: its strength is the bar's signal
    let mut active: HashMap<String, String> = active_access_points(&conn);
    for msg in zbus::blocking::MessageIterator::from(&conn).flatten() {
        let hdr = msg.header();
        if hdr.message_type() != zbus::message::Type::Signal {
            continue;
        }
        let path = hdr.path().map(|p| p.as_str().to_string()).unwrap_or_default();
        let member = hdr.member().map(|m| m.as_str()).unwrap_or("");
        let none = Parts::default();
        let parts = match member {
            "NameOwnerChanged" => match msg.body().deserialize::<(String, String, String)>() {
                Ok((name, _, _)) if name == "org.bluez" => Parts { bt: true, ..none },
                Ok((name, _, _)) if name == "org.freedesktop.NetworkManager" => {
                    active = active_access_points(&conn);
                    Parts { net: true, doubt: true, asleep: Some(false), ..none }
                }
                _ => continue,
            },
            "PropertiesChanged" => {
                let Ok((iface, changed, _)) = msg.body().deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>() else {
                    continue;
                };
                if let Some(ap) = changed.get("ActiveAccessPoint").and_then(|v| OwnedObjectPath::try_from(v.try_clone().ok()?).ok()) {
                    active.insert(path.clone(), ap.to_string());
                }
                let strength = changed.get("Strength").and_then(|v| u8::try_from(v).ok());
                let keys: Vec<&str> = changed.keys().map(String::as_str).collect();
                let used: Vec<&str> = active.values().map(String::as_str).collect();
                signal_parts(&path, &iface, &keys, strength, &used)
            }
            "InterfacesAdded" | "InterfacesRemoved" => {
                let ifaces: Vec<String> = match member {
                    "InterfacesAdded" => msg
                        .body()
                        .deserialize::<(OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>)>()
                        .map(|(_, m)| m.into_keys().collect())
                        .unwrap_or_default(),
                    _ => msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>().map(|(_, v)| v).unwrap_or_default(),
                };
                ifaces.iter().map(|i| signal_parts(&path, i, &[], None, &[])).fold(none, |mut a, p| {
                    a.add(p);
                    a
                })
            }
            "StateChanged" if path == "/org/freedesktop/NetworkManager" => msg.body().deserialize().map_or(none, Parts::of_state),
            // a device's StateChanged and the like
            _ => signal_parts(&path, "", &[], None, &[]),
        };
        if parts != none && wake.send(parts).is_err() {
            return;
        }
    }
}

/// The access point each Wi-Fi device of NetworkManager's uses now (device path to access point path).
fn active_access_points(conn: &zbus::blocking::Connection) -> std::collections::HashMap<String, String> {
    use zbus::zvariant::OwnedObjectPath;
    let nm = "org.freedesktop.NetworkManager";
    let Ok(p) = zbus::blocking::Proxy::new(conn, nm, "/org/freedesktop/NetworkManager", nm) else { return Default::default() };
    let devices: Vec<OwnedObjectPath> = p.call("GetDevices", &()).unwrap_or_default();
    devices
        .into_iter()
        .filter_map(|d| {
            let w = zbus::blocking::Proxy::new(conn, nm, d.clone(), "org.freedesktop.NetworkManager.Device.Wireless").ok()?;
            let ap: OwnedObjectPath = w.get_property("ActiveAccessPoint").ok()?;
            Some((d.to_string(), ap.to_string()))
        })
        .collect()
}

/// Which parts a signal can change, by the object it is about, its interface and the properties that changed (none: the object
/// came or went, or another signal), given the access points in use. What shows nowhere wakes nothing: counters, bit rates, scans,
/// the strength of networks not in use, Bluetooth devices seen while searching. The strength of the one in use is passed on as
/// it is.
pub fn signal_parts(path: &str, iface: &str, keys: &[&str], strength: Option<u8>, in_use: &[&str]) -> Parts {
    let none = Parts::default();
    let net = Parts { net: true, ..none };
    let bt = Parts { bt: true, ..none };
    if iface.starts_with("org.bluez.") {
        return match iface {
            "org.bluez.Adapter1" if keys.is_empty() || keys.contains(&"Powered") => bt,
            "org.bluez.Device1" if keys.contains(&"Connected") => bt,
            _ => none,
        };
    }
    if path.starts_with("/org/bluez") {
        return none;
    }
    match iface {
        "org.freedesktop.NetworkManager.Device.Statistics" => none,
        "org.freedesktop.NetworkManager.Device.Wireless" if !keys.is_empty() => {
            if keys.contains(&"ActiveAccessPoint") {
                net
            } else {
                none
            }
        }
        "org.freedesktop.NetworkManager.AccessPoint" if !keys.is_empty() => match strength {
            Some(s) if in_use.contains(&path) => Parts { signal: Some(s), ..none },
            _ => none,
        },
        _ if path.starts_with("/org/freedesktop") => net,
        _ => none,
    }
}

/// The compositor's events (yggdrasil-wm): the desktops are read again when one can have moved them (it says so once at the start).
/// Blocks on the connection; if the compositor restarts, it is waited for and listened to again. Between its events it is asked what
/// the panel wants to know. `tell`: false when nobody hears it any more.
fn watch_compositor(desk: yggdrasil_wm::Desk, asked: &Asked, tell: impl Fn(News) -> bool, said: impl Fn(yggdrasil_wm::PanelWord)) {
    use std::io::BufRead;
    use std::os::fd::AsFd;
    let mut old = false;
    loop {
        if let Some(stream) = if old { desk.events() } else { desk.panel_events() } {
            let mut lines = std::io::BufReader::new(stream);
            let (mut line, was_old, mut moved) = (String::new(), old, false);
            loop {
                line.clear();
                if lines.buffer().is_empty() {
                    // (after all that it said at once: one answer is for all of it)
                    if std::mem::take(&mut moved) && !tell(News::Desktops(desktops(&desk))) {
                        return;
                    }
                    asked.until(Some(lines.get_ref().as_fd()), None);
                }
                // one event per line; a line past 64 KB is not one (and is not kept growing)
                match std::io::Read::take(&mut lines, 64 * 1024).read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if !line.ends_with('\n') => break,
                    Ok(_) => {
                        let l = line.trim_end();
                        // the compositor of a session that started before an update: it knows no `watch panel`
                        if !old && l.starts_with("error") {
                            old = true;
                            break;
                        }
                        if let Some(word) = yggdrasil_wm::panel_word(l) {
                            said(word);
                        }
                        moved |= yggdrasil_wm::moves_desktops(l);
                        if yggdrasil_wm::window_move(l).is_some_and(|m| !tell(News::Moving(m))) {
                            return;
                        }
                    }
                }
            }
            if old != was_old {
                continue;
            }
        }
        // the compositor went away (or is restarting): no window is being moved; try again in a while
        if !tell(News::Moving(false)) {
            return;
        }
        asked.until(None, Some(Duration::from_secs(5)));
    }
}

/// An address that a sign-in page catches: plain http (a portal cannot redirect https), and NetworkManager's own check, so a
/// network that has already let you in shows only "NetworkManager is online".
pub const PORTAL_PROBE: &str = "http://ping.archlinux.org/nm-check.txt";

/// The sign-in page the network sent the check to (curl's redirect_url), if it is a web address.
pub fn portal_page(redirect: &str) -> Option<&str> {
    let r = redirect.trim();
    ((r.starts_with("https://") || r.starts_with("http://")) && !r.contains(char::is_whitespace)).then_some(r)
}

/// The Wi-Fi connection in use (its NetworkManager id), from `nmcli -t -f UUID,TYPE connection show --active`.
pub fn active_wifi(text: &str) -> Option<String> {
    text.lines().find_map(|l| l.split_once(':').filter(|(_, t)| t.trim() == "802-11-wireless").map(|(u, _)| u.to_string()))
}

/// While a network's sign-in page is open, NetworkManager prefers that network: many portals drop the connection once when the
/// terms are accepted, and the computer then joined another saved network (a phone's hotspot) instead of coming back. Its usual
/// priority returns once it is online (`restore`).
pub fn prefer_while_signing_in(uuid: &str, on: bool) {
    let prio = if on { "100" } else { "0" };
    let _ = std::process::Command::new("nmcli")
        .args(["connection", "modify", uuid, "connection.autoconnect-priority", prio])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Whether this reading is a new sign-in page: the network just started asking (it did not in the reading before).
pub fn portal_appeared(before: &str, now: &str) -> bool {
    now == "portal" && before != "portal"
}

/// A guest or shop network that wants you to sign in or accept its terms first (a captive portal): a notification with a Sign in
/// button that opens the page in the browser, as a phone does. Runs on a thread of its own (it waits for the button).
pub fn ask_portal_sign_in() {
    std::thread::spawn(|| {
        let answer = std::process::Command::new("notify-send")
            .args([
                "-a",
                "Wi-Fi",
                "-i",
                "network-wireless-symbolic",
                "--action=open=Sign in",
                "--wait",
                "Sign in to this Wi-Fi network",
                "It asks you to sign in or accept its terms before it lets you online.",
            ])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        if answer.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "open") {
            // the sign-in page's own address, asked of the network: opening the plain-http check in the browser could be upgraded
            // to https first and meet the portal's stand-in certificate ("not private") instead of its page
            let asked = out("curl", &["-s", "-o", "/dev/null", "--max-time", "5", "-w", "%{redirect_url}", PORTAL_PROBE]);
            let page = portal_page(&asked).unwrap_or(PORTAL_PROBE).to_string();
            crate::started::start(std::process::Command::new("xdg-open").arg(page).stdin(std::process::Stdio::null()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_page_is_asked_about_once_when_it_appears() {
        assert!(portal_appeared("full", "portal"));
        assert!(portal_appeared("", "portal"));
        assert!(!portal_appeared("portal", "portal"), "not again while it stays");
        assert!(!portal_appeared("portal", "full"));
        assert_eq!(active_wifi("abc-1:802-11-wireless\nlo-1:loopback\n"), Some("abc-1".into()));
        assert_eq!(active_wifi("lo-1:loopback\n"), None);
        assert_eq!(portal_page("https://guest.example.com/terms?x=1\n"), Some("https://guest.example.com/terms?x=1"));
        assert_eq!(portal_page(""), None);
        assert_eq!(portal_page("javascript:alert(1)"), None);
    }

    /// YGG-627: what the compositor says to the panel alone; and one from before that, which knows only `watch`.
    #[test]
    fn the_compositor_is_heard_an_old_one_too() {
        use std::io::{BufRead, Write};
        for old in [false, true] {
            let run = std::env::temp_dir().join(format!("yggdrasil-panel-watch-{}-{old}", std::process::id()));
            std::fs::create_dir_all(&run).unwrap();
            let ctl = run.join("yggdrasil-compositor-wayland-7.ctl");
            let listener = std::os::unix::net::UnixListener::bind(&ctl).unwrap();
            let from = run.clone();
            let desk = yggdrasil_wm::Desk::from_env(move |k| match k {
                "XDG_RUNTIME_DIR" => Some(from.clone().into()),
                "WAYLAND_DISPLAY" => Some("wayland-7".into()),
                _ => None,
            });
            let (tell, told) = mpsc::channel();
            let (say, said) = mpsc::channel();
            let (asks, questions) = crate::asks::pair(calloop::channel::channel::<crate::asks::Then<()>>().0);
            std::thread::spawn(move || {
                watch_compositor(desk.unwrap(), &questions, move |n| tell.send(n).is_ok(), move |w| say.send(w).unwrap())
            });
            let asked = |answer: &str| {
                let mut s = listener.accept().unwrap().0;
                let mut line = String::new();
                std::io::BufReader::new(&s).read_line(&mut line).unwrap();
                s.write_all(answer.as_bytes()).unwrap();
                (line, s)
            };
            let wait = Duration::from_secs(4); // (less than the pause before a compositor that went away is tried again)
            let mut open = if old {
                assert_eq!(asked("error: unknown command\n").0, "watch panel\n");
                let (line, s) = asked("desktops\n");
                assert_eq!(line, "watch\n");
                s
            } else {
                let (line, s) = asked("desktops\nstart\nlocked\n");
                assert_eq!(line, "watch panel\n");
                use yggdrasil_wm::PanelWord::{Locked, Start};
                assert_eq!([said.recv_timeout(wait).unwrap(), said.recv_timeout(wait).unwrap()], [Start, Locked]);
                s
            };
            // what else it said is heard before the desktops are asked for
            assert_eq!(asked("1\t0\t-\n2\t1\tshown\nok\n").0, "workspaces\n");
            let two = Desktop { id: "2".into(), name: "Desktop 2".into() };
            assert_eq!(told.recv_timeout(wait), Ok(News::Desktops(Some((vec![two], 0)))), "old {old}");
            // one answer is for all that came at once, and none is told, too: the windows may have changed
            open.write_all(b"desktops\nmove\ndesktops\n").unwrap();
            assert_eq!(told.recv_timeout(wait), Ok(News::Moving(true)));
            assert_eq!(asked("").0, "workspaces\n");
            assert_eq!(told.recv_timeout(wait), Ok(News::Desktops(None)));
            // while nothing is said it is asked what the panel wants to know
            let (tell, answer) = mpsc::channel();
            asks.tell(move || tell.send("asked").unwrap());
            assert_eq!(answer.recv_timeout(wait), Ok("asked"));
            assert!(said.try_recv().is_err());
            std::fs::remove_dir_all(&run).unwrap();
        }
    }

    #[test]
    fn only_signals_that_show_wake_the_reading() {
        let none = Parts::default();
        let net = Parts { net: true, ..none };
        let bt = Parts { bt: true, ..none };
        let sig = |p: &str, i: &str, k: &[&str]| signal_parts(p, i, k, None, &[]);
        let (ap, other) = ("/org/freedesktop/NetworkManager/AccessPoint/1", "/org/freedesktop/NetworkManager/AccessPoint/650");
        let wifi = "org.freedesktop.NetworkManager.Device.Wireless";
        let dev = "/org/freedesktop/NetworkManager/Devices/3";
        assert_eq!(sig("/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager", &["Connectivity"]), net);
        assert_eq!(sig(dev, "", &[]), net, "StateChanged");
        // what a Wi-Fi PC's NetworkManager says every few seconds (seen 2026-11-13): none of it is worth a reading
        assert_eq!(sig(dev, wifi, &["Bitrate"]), none);
        assert_eq!(sig(dev, wifi, &["LastScan"]), none);
        assert_eq!(sig(dev, wifi, &["ActiveAccessPoint"]), net, "another network joined");
        let ap_sig = |p: &str, k: &[&str], s| signal_parts(p, "org.freedesktop.NetworkManager.AccessPoint", k, s, &[ap]);
        assert_eq!(ap_sig(ap, &["Strength"], Some(63)), Parts { signal: Some(63), ..none }, "the one in use: its strength, no command");
        assert_eq!(ap_sig(other, &["Strength", "LastSeen"], Some(52)), none, "a network not in use");
        assert_eq!(ap_sig(ap, &["LastSeen"], None), none, "a scan's stamp");
        assert_eq!(sig(dev, "org.freedesktop.NetworkManager.Device.Statistics", &["RxBytes"]), none);
        assert_eq!(sig("/org/bluez/hci0", "org.bluez.Adapter1", &["Powered"]), bt);
        assert_eq!(sig("/org/bluez/hci0", "org.bluez.Adapter1", &["Discovering"]), none);
        assert_eq!(sig("/", "org.bluez.Adapter1", &[]), bt, "an adapter plugged in or out");
        assert_eq!(sig("/org/bluez/hci0/dev_11", "org.bluez.Device1", &["RSSI"]), none, "a device seen while searching");
        assert_eq!(sig("/org/bluez/hci0/dev_11", "org.bluez.Device1", &["Connected"]), bt);
        assert_eq!(sig("/", "org.bluez.Device1", &[]), none, "a device found");
        assert_eq!(sig("/org/bluez/hci0", "", &[]), none);
    }

    #[test]
    fn what_was_read_again_changes_its_part_alone() {
        let desktops = |n: usize| vec![Desktop::default(); n];
        let mut s = Status::default();
        assert!(s.take(News::Links(Net::Wired, Bt::On, Vpn::Off)));
        assert!(!s.take(News::Links(Net::Wired, Bt::On, Vpn::Off)), "the same again");
        assert!(s.take(News::Desktops(Some((desktops(2), 1)))));
        assert!(!s.take(News::Desktops(None)), "without an answer the bar keeps what it has");
        assert!(!s.take(News::Moving(true)), "nothing drawn changes");
        assert_eq!(s, Status { desktops: desktops(2), current: 1, net: Net::Wired, bt: Bt::On, vpn: Vpn::Off, moving: true });
        assert!(s.take(News::Desktops(Some((desktops(2), 0)))));
    }

    #[test]
    fn the_bar_shows_the_link_the_internet_goes_through() {
        let sys = std::env::temp_dir().join(format!("panel-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sys);
        for (name, driver, wireless) in [("wlan0", "iwlwifi", true), ("usb0", "ipheth", false)] {
            let d = sys.join("devices").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::create_dir_all(sys.join("drivers").join(driver)).unwrap();
            std::os::unix::fs::symlink(sys.join("drivers").join(driver), d.join("driver")).unwrap();
            let net = sys.join("class/net").join(name);
            std::fs::create_dir_all(&net).unwrap();
            std::os::unix::fs::symlink(&d, net.join("device")).unwrap();
            if wireless {
                std::fs::create_dir_all(net.join("wireless")).unwrap();
            }
        }
        let head = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";
        let line = |i: &str, metric: u32| format!("{i}\t00000000\t010200C0\t0003\t0\t0\t{metric}\t00000000\t0\t0\t0\n");
        let both = "wifi:connected\nethernet:connected\n";
        // the phone and a Wi-Fi both up, the phone's route first: the phone, not the Wi-Fi
        let route = format!("{head}{}{}", line("wlan0", 600), line("usb0", 100));
        assert_eq!(net_from(&route, &sys, both, "*:78\n"), Net::Phone);
        assert_eq!(Net::Phone.icon(), "phone-symbolic");
        // only the Wi-Fi's route: the Wi-Fi with its signal
        assert_eq!(net_from(&format!("{head}{}", line("wlan0", 600)), &sys, both, "*:78\n"), Net::Wifi(78));
        // no default route at all (being set up): what is connected, as before
        assert_eq!(net_from(head, &sys, both, "*:40\n"), Net::Wifi(40));
        std::fs::remove_dir_all(&sys).unwrap();
    }

    #[test]
    fn network_prefers_wifi_with_its_signal() {
        assert_eq!(parse_net("wifi:connected\nethernet:unavailable\n", " :40\n*:78\n"), Net::Wifi(78));
        assert_eq!(parse_net("ethernet:connected\nwifi:disconnected\n", ""), Net::Wired);
        assert_eq!(parse_net("wifi:disconnected\n", ""), Net::Off);
    }

    #[test]
    fn bluetooth_states() {
        let on = "Controller AA:BB (public)\n\tPowered: yes\n";
        assert_eq!(parse_bt("", ""), Bt::Missing);
        assert_eq!(parse_bt("Controller AA:BB\n\tPowered: no\n", ""), Bt::Off);
        assert_eq!(parse_bt(on, ""), Bt::On);
        assert_eq!(parse_bt(on, "Device 11:22 Headphones\n"), Bt::Connected);
    }

    /// A bus of the test's own.
    fn bus(dir: &std::path::Path) -> (std::process::Child, impl Fn() -> zbus::blocking::Connection) {
        let d = dir.display();
        let conf = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={d}/bus</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>"#
        );
        std::fs::write(dir.join("conf"), conf).unwrap();
        let mut daemon = std::process::Command::new("dbus-daemon");
        daemon.arg(format!("--config-file={d}/conf")).arg("--nofork");
        // it never outlives the test, however that ends
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut daemon, || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            })
        };
        let daemon = daemon.spawn().expect("dbus-daemon (the dbus package) runs");
        let (since, at) = (Instant::now(), dir.join("bus"));
        let connect = move || loop {
            match std::os::unix::net::UnixStream::connect(&at) {
                Ok(bus) => break zbus::blocking::connection::Builder::async_io_unix_stream(bus).build().unwrap(),
                Err(e) => assert!(since.elapsed() < Duration::from_secs(30), "no bus: {e}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        (daemon, connect)
    }

    /// NetworkManager as far as the panel asks it over the bus.
    struct Manager;

    #[zbus::interface(name = "org.freedesktop.NetworkManager")]
    impl Manager {
        fn get_devices(&self) -> Vec<zbus::zvariant::OwnedObjectPath> {
            vec![]
        }
    }

    /// A connection over OpenVPN that was there before the panel: nothing signals it, and its tunnel has no count to look at.
    #[test]
    fn an_openvpn_from_before_the_panel_is_found_without_a_signal() {
        let dir = std::env::temp_dir().join(format!("ygg-openvpn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sys/class/net/tun0")).unwrap();
        std::fs::write(dir.join("sys/class/net/tun0/tun_flags"), "0x1001").unwrap();
        let nmcli: Nmcli = Box::new(|args| match args {
            [.., "device"] => "wifi:connected\n".into(),
            [.., "--active"] => "vpn:activated:p:ProtonVPN CH#1\n".into(),
            _ => String::new(),
        });
        let from = Sources { nmcli, bt: Bt::default, route: dir.join("route"), sys: dir.join("sys") };
        let (_wake, woken) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        std::thread::spawn(move || read_links(&from, &woken, move |news| tell.send(news).is_ok()));
        let next = || told.recv_timeout(Duration::from_secs(10));
        assert_eq!(next(), Ok(News::Links(Net::Wifi(60), Bt::Missing, Vpn::Wait)));
        assert_eq!(next(), Ok(News::Links(Net::Wifi(60), Bt::Missing, Vpn::On(vpn::country("CH#1")))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// From NetworkManager's signals to what the bar is told, with a NetworkManager, an nmcli and a /sys of the test's own: the kill
    /// switch alone, a server that takes its time, the computer's sleep, a network that goes, and the end.
    #[test]
    fn proton_vpn_is_followed_by_networkmanagers_signals() {
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!("ygg-vpn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let net = dir.join("sys/class/net");
        std::fs::create_dir_all(net.join("pvpnksintrf0")).unwrap();
        let (mut daemon, connect) = bus(&dir);
        // what nmcli says of the devices and of the active connections, and how often it was asked for these
        let says = Arc::new(Mutex::new(("wifi:connected\n", "dummy:activated:k:pvpn-killswitch\n", 0)));
        let heard = says.clone();
        let nmcli: Nmcli = Box::new(move |args| {
            let mut says = heard.lock().unwrap();
            match args {
                [.., "device"] => says.0.into(),
                [.., "--active"] => {
                    says.2 += 1;
                    says.1.into()
                }
                _ => String::new(),
            }
        });
        let from = Sources { nmcli, bt: Bt::default, route: dir.join("route"), sys: dir.join("sys") };
        let received = |bytes: u64| {
            std::fs::create_dir_all(net.join("proton0/statistics")).unwrap();
            // (never half written for the one who reads it)
            std::fs::write(dir.join("rx"), bytes.to_string()).unwrap();
            std::fs::rename(dir.join("rx"), net.join("proton0/statistics/rx_bytes")).unwrap();
        };
        let (wake, woken) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        let (listens, manager) = (connect(), connect());
        let path = "/org/freedesktop/NetworkManager";
        manager.object_server().at(path, Manager).unwrap();
        manager.request_name("org.freedesktop.NetworkManager").unwrap();
        std::thread::spawn(move || watch_system_bus(listens, wake));
        std::thread::spawn(move || read_links(&from, &woken, move |news| tell.send(news).is_ok()));
        let next = || match told.recv_timeout(Duration::from_secs(30)) {
            Ok(News::Links(net, _, vpn)) => (net != Net::Off, vpn),
            other => panic!("{other:?}"),
        };
        let quiet = |what: &str| assert_eq!(told.recv_timeout(Duration::from_millis(700)), Err(mpsc::RecvTimeoutError::Timeout), "{what}");
        let state =
            |state: u32| manager.emit_signal(None::<&str>, path, path[1..].replace('/', ".").as_str(), "StateChanged", &state).unwrap();
        assert_eq!(next(), (true, Vpn::Off));
        // (the watcher listens once one of its signals has come through)
        let since = Instant::now();
        while says.lock().unwrap().2 == 0 {
            assert!(since.elapsed() < Duration::from_secs(30), "no signal came through");
            std::fs::create_dir_all(net.join("tun9")).unwrap();
            std::fs::write(net.join("tun9/tun_flags"), "0x1001").unwrap();
            state(70);
            std::thread::sleep(Duration::from_millis(50));
        }
        quiet("the kill switch is no connection");
        let on = Vpn::On(vpn::country("CH-US#1"));
        received(0);
        says.lock().unwrap().1 = "dummy:activated:k:pvpn-killswitch\nwireguard:activating:p:ProtonVPN CH-US#1\n";
        state(70);
        assert_eq!(next(), (true, Vpn::Wait));
        says.lock().unwrap().1 = "dummy:activated:k:pvpn-killswitch\nwireguard:activated:p:ProtonVPN CH-US#1\n";
        state(70);
        quiet("activated, and no answer yet");
        // the server answers, which nothing signals
        received(92);
        assert_eq!(next(), (true, on));
        let asked = says.lock().unwrap().2;
        quiet("at rest");
        assert_eq!(says.lock().unwrap().2, asked, "nothing is asked at rest");
        // it sleeps and wakes up: NetworkManager still calls it activated
        state(10);
        assert_eq!(next(), (true, Vpn::Wait));
        received(4000);
        state(40);
        state(70);
        quiet("awake, and no answer since");
        received(4092);
        assert_eq!(next(), (true, on));
        // the network goes and comes back
        says.lock().unwrap().0 = "wifi:disconnected\n";
        state(20);
        assert_eq!(next(), (true, Vpn::Wait), "at once");
        assert_eq!(next(), (false, Vpn::Wait));
        says.lock().unwrap().0 = "wifi:connected\n";
        state(70);
        assert_eq!(next(), (true, Vpn::Wait));
        received(4200);
        assert_eq!(next(), (true, on));
        // nmcli has no answer once: what the tunnel received before is none of the server's
        let was = std::mem::take(&mut says.lock().unwrap().1);
        state(70);
        assert_eq!(next(), (true, Vpn::Off));
        says.lock().unwrap().1 = was;
        state(70);
        assert_eq!(next(), (true, Vpn::Wait));
        received(4300);
        assert_eq!(next(), (true, on));
        says.lock().unwrap().1 = "dummy:activated:k:pvpn-killswitch\n";
        state(70);
        assert_eq!(next(), (true, Vpn::Off), "the kill switch stays, the connection is gone");
        let _ = (daemon.kill(), daemon.wait());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
