//! Settings > Wi-Fi & Network > Several connections at once: Heimdall's heimdall-multilink (Heimdall/docs/MULTILINK.md).
//!
//! - **Read**, without root: the service's `/run/heimdall-multilink/status.json` while it runs (once a second, while this page
//!   is open and the window is in front); while it is off, `heimdall-multilink status --json` (every few seconds: it looks at
//!   the links itself). The window is woken only when what was read changed, so a page with nothing moving draws nothing.
//! - **Change**: `pkexec /usr/bin/heimdall-multilink on|off|set LINK ROLE [--share N|none] [--cap MB|none] [--per day|month]`
//!   (polkit action org.heimdall.multilink: the administrator's password, remembered for a few minutes).

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use yggdrasil_ui::theme::Palette;

use crate::ui;

const BIN: &str = "/usr/bin/heimdall-multilink";
const STATUS: &str = "/run/heimdall-multilink/status.json";

pub fn installed() -> bool {
    match crate::fixture::get() {
        Some(f) => f.tools.iter().any(|t| t == "heimdall-multilink"),
        None => std::path::Path::new(BIN).exists(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub name: String,
    pub role: String,
    pub up: bool,
    pub healthy: Option<bool>,
    pub weight: Option<u64>,
    pub rate: u64,
    pub share_now: u64,
    pub rtt_ms: Option<u64>,
    pub share_limit: Option<u64>,
    pub data_cap_mb: Option<u64>,
    pub period: String,
    pub used_bytes: u64,
    pub over_cap: bool,
    /// Best mode (HEI-88): why this link counts as poor now (None: it does not), and in how many seconds it is good again.
    pub poor_why: Option<String>,
    pub good_in: Option<u64>,
    /// A Wi-Fi link's network as Heimdall trusts it (YGG-74; looked up from its active profile); None for other links.
    pub trust: Option<crate::wifitrust::Level>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// active, paused, waiting or off
    pub state: String,
    pub reason: String,
    pub combined_rate: u64,
    pub links: Vec<Link>,
    /// The health checks' servers, IPv4 and IPv6 ("IP:port"); empty from a Heimdall before they were shown.
    pub probe4: Vec<String>,
    pub probe6: Vec<String>,
    /// "best" (the better link, one at a time) or "spread"; empty from a Heimdall before best mode (HEI-88).
    pub mode: String,
    /// Best mode: the link new connections take (IPv4, else IPv6), and why, in Heimdall's words.
    pub in_use: Option<String>,
    pub why: String,
}

/// The service's status file, or `heimdall-multilink status --json` (the same shape, `state` "off").
pub fn parse(json: &str) -> Option<Status> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let s = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let links = v["links"]
        .as_array()?
        .iter()
        .map(|l| Link {
            name: s(l, "name"),
            role: s(l, "role"),
            up: l["up"].as_bool().unwrap_or(false),
            healthy: match (l["healthy4"].as_bool(), l["healthy6"].as_bool()) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(false) || b.unwrap_or(false)),
            },
            weight: l["weight4"].as_u64().or(l["weight6"].as_u64()),
            rate: l["rate"].as_u64().unwrap_or(0),
            share_now: l["share_now"].as_u64().unwrap_or(0),
            rtt_ms: l["rtt_ms"].as_u64(),
            share_limit: l["share_limit"].as_u64(),
            data_cap_mb: l["data_cap_mb"].as_u64(),
            period: s(l, "period"),
            used_bytes: l["used_bytes"].as_u64().unwrap_or(0),
            over_cap: l["over_cap"].as_bool().unwrap_or(false),
            poor_why: l["poor_why"].as_str().filter(|_| l["poor"].as_bool().unwrap_or(false)).map(String::from),
            good_in: l["good_in"].as_u64(),
            trust: None,
        })
        .collect();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
    };
    Some(Status {
        state: s(&v, "state"),
        reason: s(&v, "reason"),
        combined_rate: v["combined_rate"].as_u64().unwrap_or(0),
        links,
        probe4: list("probe4"),
        probe6: list("probe6"),
        mode: s(&v, "mode"),
        in_use: v["in_use"].as_str().or(v["in_use6"].as_str()).map(String::from),
        why: s(&v, "why"),
    })
}

/// YGG-74: each Wi-Fi link's trust, from the profiles connected now (`nmcli -t -f UUID,DEVICE connection show --active`)
/// and Heimdall's trusted file (`wifitrust::level_in_file`: a profile not in it is untrusted). Links that are not Wi-Fi, or
/// with no connected profile, or no readable file, get none.
pub fn with_trust(mut st: Status, active: &str, trusted: Option<&str>) -> Status {
    let profiles = crate::sys::active_profiles(active);
    for l in st.links.iter_mut().filter(|l| kind(&l.name) == "Wi-Fi") {
        l.trust = profiles
            .iter()
            .find(|(_, dev)| *dev == l.name)
            .and_then(|(uuid, _)| trusted.and_then(|t| crate::wifitrust::level_in_file(t, uuid)));
    }
    st
}

/// What kind of connection an interface is, from the name the system gave it.
pub fn kind(name: &str) -> &'static str {
    let usb = name.starts_with("en") && name.contains('u') && name.find('s').is_some_and(|s| name[s..].contains('u'));
    if name.starts_with("wl") {
        "Wi-Fi"
    } else if usb || name.starts_with("usb") || name.starts_with("rndis") {
        "USB (phone or adapter)"
    } else if name.starts_with("ww") {
        "Mobile data"
    } else if name.starts_with("bnep") {
        "Bluetooth (phone)"
    } else if name.starts_with("en") || name.starts_with("eth") {
        "Ethernet"
    } else {
        "Network"
    }
}

/// Bytes per second as megabits per second, as connection speeds are given.
pub fn mbit(bytes_per_s: u64) -> String {
    let m = bytes_per_s as f64 * 8.0 / 1e6;
    if m >= 10.0 {
        format!("{m:.0} Mbit/s")
    } else {
        format!("{m:.1} Mbit/s")
    }
}

/// One link's line under its name.
pub fn describe(l: &Link, state: &str) -> String {
    let mut parts: Vec<String> = vec![kind(&l.name).to_string()];
    match l.trust {
        Some(crate::wifitrust::Level::Untrusted) => parts.push("untrusted network, all protections on".into()),
        Some(crate::wifitrust::Level::Trusted) => parts.push("trusted network".into()),
        Some(crate::wifitrust::Level::Home) => parts.push("home network".into()),
        None => {}
    }
    if !l.up {
        parts.push("not connected".into());
    } else if let Some(why) = &l.poor_why {
        parts.push(match l.good_in {
            Some(s) if s > 0 => format!("{why}: not used, back in {} min if it stays good", s.div_ceil(60)),
            _ => format!("{why}: not used"),
        });
    } else if state == "active" && l.role != "off" {
        match l.healthy {
            Some(false) => parts.push("no internet right now".into()),
            Some(true) => {
                parts.push(mbit(l.rate));
                match l.weight {
                    Some(w) => parts.push(format!("{w} % of new connections")),
                    None if l.role == "backup" || l.over_cap => parts.push("on standby as backup".into()),
                    None => {}
                }
            }
            None => parts.push("checking…".into()),
        }
    }
    if let Some(cap) = l.data_cap_mb {
        let per = if l.period == "day" { "today" } else { "this month" };
        // (in the MB of 1,000,000 bytes that Heimdall keeps the cap in, not human_size's)
        parts.push(format!("{} of {cap} MB {per}{}", l.used_bytes / 1_000_000, if l.over_cap { ": cap reached" } else { "" }));
    }
    parts.join(" · ")
}

enum Msg {
    Status(Option<Status>),
    Done(Result<(), String>),
}

pub struct Panel {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    shown: Option<Status>,
    busy: bool,
    error: String,
    /// read again at once (after a change made here)
    poke: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    /// the link whose limits are open, and the cap being typed
    open: Option<String>,
    cap_text: String,
    /// The health checks' servers being changed (4 or 6), and what is typed (YGG-74)
    probes_open: Option<u8>,
    probes_text: String,
}

fn read() -> Option<Status> {
    let file = match crate::fixture::get() {
        Some(f) => f.file(STATUS),
        None => std::fs::read_to_string(STATUS).ok(),
    };
    let st = file.and_then(|t| parse(&t)).or_else(|| parse(&crate::sys::run(BIN, &["status", "--json"])?))?;
    // a made-up system has no trust levels (wifitrust.rs)
    let trusted = if crate::fixture::get().is_some() { None } else { std::fs::read_to_string(crate::wifitrust::TRUSTED).ok() };
    let active = crate::sys::run("nmcli", &["-t", "-f", "UUID,DEVICE", "connection", "show", "--active"]).unwrap_or_default();
    Some(with_trust(st, &active, trusted.as_deref()))
}

fn run(args: Vec<String>) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    let o = Command::new("pkexec").arg(BIN).args(&args).output().map_err(|e| format!("pkexec: {e}"))?;
    match o.status.code() {
        Some(0) => Ok(()),
        // the password dialog was closed
        Some(126) | Some(127) => Err(String::new()),
        _ => Err(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("Couldn't change this").to_string()),
    }
}

impl Panel {
    pub fn new(ctx: &egui::Context) -> Panel {
        let (tx, rx) = channel();
        let p = Panel {
            tx,
            rx,
            shown: None,
            busy: false,
            error: String::new(),
            poke: Arc::default(),
            alive: Arc::new(AtomicBool::new(true)),
            paused: Arc::default(),
            open: None,
            cap_text: String::new(),
            probes_open: None,
            probes_text: String::new(),
        };
        let (tx, ctx, alive, paused, poke) = (p.tx.clone(), ctx.clone(), p.alive.clone(), p.paused.clone(), p.poke.clone());
        let _ = std::thread::Builder::new().name("multilink".into()).spawn(move || {
            let mut last: Option<Option<Status>> = None;
            let mut last_read = Instant::now() - Duration::from_secs(60);
            while alive.load(Ordering::Acquire) {
                // the status file once a second; the slower look of `status --json` every 5 seconds while it is off
                let off = last.as_ref().is_some_and(|s| s.as_ref().is_none_or(|s| s.state == "off"));
                let every = if off { Duration::from_secs(5) } else { Duration::from_secs(1) };
                let due = last_read.elapsed() >= every || poke.swap(false, Ordering::AcqRel);
                if due && !paused.load(Ordering::Acquire) {
                    last_read = Instant::now();
                    let s = read();
                    if last.as_ref() != Some(&s) {
                        last = Some(s.clone());
                        let _ = tx.send(Msg::Status(s));
                        ctx.request_repaint();
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        p
    }

    /// Hold the reads while the window is in the background.
    pub fn pause(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    fn act(&mut self, ctx: &egui::Context, args: Vec<String>) {
        self.busy = true;
        self.error.clear();
        let (tx, ctx, poke) = (self.tx.clone(), ctx.clone(), self.poke.clone());
        std::thread::spawn(move || {
            let r = run(args);
            poke.store(true, Ordering::Release);
            let _ = tx.send(Msg::Done(r));
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Status(s) => self.shown = s,
                Msg::Done(r) => {
                    self.busy = false;
                    if let Err(e) = r {
                        self.error = e;
                    }
                }
            }
        }
        if !self.error.is_empty() {
            ui.colored_label(pal.red, &self.error);
        }
        let Some(st) = self.shown.clone() else {
            ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, "Checking your connections…", None, |_| {}));
            return;
        };
        let on = st.state != "off";
        let mut want: Option<Vec<String>> = None;
        ui::group(ui, pal, None, |ui| {
            let best = st.mode == "best";
            let sub = match st.state.as_str() {
                "active" if best => match &st.in_use {
                    Some(l) if st.why.is_empty() => format!("New connections use {l}, the better one right now"),
                    Some(_) => st.why.clone(),
                    None => "None of your connections can reach the internet right now".into(),
                },
                "active" => {
                    let n = st.links.iter().filter(|l| l.weight.is_some()).count();
                    format!(
                        "New connections are spread across {n} connection{} · {} in total right now",
                        if n == 1 { "" } else { "s" },
                        mbit(st.combined_rate)
                    )
                }
                "paused" => format!("Paused: {}", st.reason),
                "waiting" => "Waiting for a second connection (Wi-Fi, Ethernet, or a phone over USB)".into(),
                _ => "Off. Your connections work as usual, one at a time".into(),
            };
            let title = if best { "Use the better connection" } else { "Use several connections at once" };
            ui::row(ui, pal, true, title, Some(&sub), |ui| {
                let mut v = on;
                ui.add_enabled_ui(!self.busy, |ui| {
                    if ui::switch(ui, pal, &mut v).changed() {
                        want = Some(vec![if v { "on" } else { "off" }.into()]);
                    }
                });
            });
            // a Heimdall with best mode (HEI-88) says which one it is in
            if !st.mode.is_empty() {
                ui::row(
                    ui,
                    pal,
                    false,
                    "Mode",
                    Some(if best {
                        "The better one uses Wi-Fi or Ethernet while it's good, and your phone when it drops, loses data, or lags"
                    } else {
                        "Spread splits new connections across all of them, for many downloads at once"
                    }),
                    |ui| {
                        ui.add_enabled_ui(!self.busy, |ui| {
                            if let Some(k) = ui::segmented(ui, pal, &["The better one", "Spread"], usize::from(!best)) {
                                want = Some(vec!["mode".into(), ["best", "spread"][k].into()]);
                            }
                        });
                    },
                );
            }
        });
        if st.links.is_empty() {
            ui::footnote(ui, pal, "No internet connection is on right now.");
        } else {
            ui::group(ui, pal, Some("Connections"), |ui| {
                for (i, l) in st.links.iter().enumerate() {
                    let sub = describe(l, &st.state);
                    let roles = ["Use", "Backup only", "Off"];
                    let sel = match l.role.as_str() {
                        "backup" => 1,
                        "off" => 2,
                        _ => 0,
                    };
                    let mut toggle = false;
                    ui::row(ui, pal, i == 0, &l.name, Some(&sub), |ui| {
                        ui.add_enabled_ui(!self.busy, |ui| {
                            if let Some(k) = ui::segmented(ui, pal, &roles, sel) {
                                want = Some(vec!["set".into(), l.name.clone(), ["use", "backup", "off"][k].into()]);
                            }
                            let label = if self.open.as_deref() == Some(&l.name) { "Done" } else { "Limits" };
                            if ui::quiet(ui, pal, label).clicked() {
                                toggle = true;
                            }
                        });
                    });
                    if toggle {
                        if self.open.as_deref() == Some(&l.name) {
                            self.open = None;
                        } else {
                            self.open = Some(l.name.clone());
                            self.cap_text = l.data_cap_mb.map(|c| c.to_string()).unwrap_or_default();
                        }
                    }
                    if self.open.as_deref() == Some(&l.name) {
                        let shares = ["No limit", "25 %", "50 %", "75 %"];
                        let cur = match l.share_limit {
                            Some(25) => 1,
                            Some(50) => 2,
                            Some(75) => 3,
                            _ => 0,
                        };
                        ui::row(ui, pal, false, "Largest share of new connections", Some("For a connection you want to use less"), |ui| {
                            ui.add_enabled_ui(!self.busy, |ui| {
                                if let Some(k) = ui::segmented(ui, pal, &shares, cur) {
                                    let v = ["none", "25", "50", "75"][k];
                                    want = Some(vec!["set".into(), l.name.clone(), l.role.clone(), "--share".into(), v.into()]);
                                }
                            });
                        });
                        let per = if l.period == "day" { 0 } else { 1 };
                        ui::row(
                            ui,
                            pal,
                            false,
                            "Data cap",
                            Some(
                                "For mobile data. Past the cap, this connection is only used as backup until the next day or month. Leave \
                                 it empty for no cap",
                            ),
                            |ui| {
                                ui.add_enabled_ui(!self.busy, |ui| {
                                    let mut cap = None;
                                    if ui::action(ui, pal, "Set").clicked() {
                                        cap = Some(per);
                                    }
                                    if let Some(k) = ui::segmented(ui, pal, &["Day", "Month"], per) {
                                        cap = Some(k);
                                    }
                                    ui.label("MB per");
                                    ui::field(ui, pal, &mut self.cap_text, "MB", 70.0, false);
                                    if let Some(k) = cap {
                                        let t = self.cap_text.trim();
                                        let v = if t.is_empty() || t == "0" { "none".to_string() } else { t.to_string() };
                                        if v == "none" || v.parse::<u64>().is_ok() {
                                            want = Some(vec![
                                                "set".into(),
                                                l.name.clone(),
                                                l.role.clone(),
                                                "--cap".into(),
                                                v,
                                                "--per".into(),
                                                ["day", "month"][k].into(),
                                            ]);
                                        } else {
                                            self.error = "Enter the data cap as a number of megabytes.".into();
                                        }
                                    }
                                });
                            },
                        );
                    }
                }
            });
        }
        // YGG-74: which servers tell that a link reaches the internet (a Heimdall from before shows none: nothing to change)
        if !st.probe4.is_empty() || !st.probe6.is_empty() {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Health checks"), |ui| {
                for (n, (fam, list)) in [(4u8, &st.probe4), (6u8, &st.probe6)].into_iter().enumerate() {
                    let title = if fam == 4 { "IPv4 servers" } else { "IPv6 servers" };
                    let open = self.probes_open == Some(fam);
                    ui::row(ui, pal, n == 0, title, Some(&list.join(", ")), |ui| {
                        if ui.add_enabled(!self.busy, egui::Button::new(if open { "Cancel" } else { "Change…" })).clicked() {
                            self.probes_open = if open { None } else { Some(fam) };
                            self.probes_text = list.join(", ");
                        }
                    });
                    if open {
                        ui::line(ui, |ui| {
                            ui.add_space(12.0);
                            let hint = if fam == 4 { "9.9.9.9:443, 1.1.1.1:443" } else { "[2620:fe::fe]:443" };
                            ui::field(ui, pal, &mut self.probes_text, hint, 320.0, false).accessible_name(title);
                            if ui.add_enabled(!self.busy, egui::Button::new("Save")).clicked() {
                                want = Some(vec!["probes".into(), fam.to_string(), self.probes_text.split_whitespace().collect()]);
                                self.probes_open = None;
                            }
                            if ui.add_enabled(!self.busy, egui::Button::new("Defaults")).clicked() {
                                want = Some(vec!["probes".into(), fam.to_string(), "default".into()]);
                                self.probes_open = None;
                            }
                        });
                    }
                }
            });
            ui::footnote(
                ui,
                pal,
                "Every 2 seconds, each connection briefly connects to one of these servers to check that it can reach the internet. The \
                 servers see each connection's public address. Up to 8 of each kind, as address:port.",
            );
        }
        ui::footnote(
            ui,
            pal,
            "This helps when your connections reach the internet in different ways, such as two providers, or your provider and a phone's \
             mobile data. Wi-Fi and Ethernet from the same router share that router's one line, so together they're no faster.",
        );
        ui::footnote(
            ui,
            pal,
            "Each new connection uses one of them and stays there, so a download over a single connection is never faster, but many at \
             once are (a game store, a web page, a download manager). Sites see a different address for each connection and may ask you to \
             log in again. With a VPN on, there's nothing to spread, so this pauses until the VPN is off. If it's turned off, stops, or \
             crashes, normal routing returns right away. Untrusted Wi-Fi keeps all its protections.",
        );
        ui::footnote(
            ui,
            pal,
            "To use a phone as the second connection, turn on USB tethering. On an iPhone, turn on Personal Hotspot, connect the cable, \
             and tap Trust (this needs usbmuxd). On Android, turn on USB tethering. Set a data cap for mobile data.",
        );
        if let Some(args) = want {
            self.act(ctx, args);
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACTIVE: &str = r#"{"state":"active","reason":"","since":1,"new_links":"use","combined_rate":5250000,"links":[
        {"name":"wlan0","role":"use","up":true,"ipv4":true,"ipv6":true,"healthy4":true,"healthy6":true,"weight4":70,"weight6":null,
         "rtt_ms":12,"rate":4000000,"peak":5000000,"share_now":76,"share_limit":null,"data_cap_mb":null,"period":"month","used_bytes":0,"over_cap":false},
        {"name":"enp0s20f0u1","role":"use","up":true,"ipv4":true,"ipv6":false,"healthy4":true,"healthy6":false,"weight4":30,"weight6":null,
         "rtt_ms":40,"rate":1250000,"peak":1300000,"share_now":24,"share_limit":null,"data_cap_mb":2000,"period":"month","used_bytes":512000000,"over_cap":false}]}"#;

    #[test]
    fn the_status_reads() {
        let s = parse(ACTIVE).unwrap();
        assert_eq!(s.state, "active");
        assert_eq!(s.links.len(), 2);
        assert_eq!(describe(&s.links[0], &s.state), "Wi-Fi · 32 Mbit/s · 70 % of new connections");
        assert_eq!(
            describe(&s.links[1], &s.state),
            "USB (phone or adapter) · 10 Mbit/s · 30 % of new connections · 512 of 2000 MB this month"
        );
        assert_eq!(mbit(s.combined_rate), "42 Mbit/s");
    }

    /// YGG-74: the health checks' servers are read (none from an older Heimdall), and each Wi-Fi link shows how Heimdall
    /// trusts its network, from the profile connected on it; the USB link shows none.
    #[test]
    fn probes_and_trust() {
        let with = ACTIVE.trim_end().trim_end_matches('}').to_string()
            + r#","probe4":["9.9.9.9:443","1.1.1.1:443"],"probe6":["[2620:fe::fe]:443"]}"#;
        let s = parse(&with).unwrap();
        assert_eq!((s.probe4.join(","), s.probe6.join(",")), ("9.9.9.9:443,1.1.1.1:443".to_string(), "[2620:fe::fe]:443".to_string()));
        assert!(parse(ACTIVE).unwrap().probe4.is_empty());
        let active = "aaaa-1:wlan0\nbbbb-2:usb0\n";
        let trusted = r#"{"aaaa-1": {"ssid": "Birchwood Library", "level": "trusted"}}"#;
        let t = with_trust(s.clone(), active, Some(trusted));
        assert_eq!(t.links[0].trust, Some(crate::wifitrust::Level::Trusted));
        assert_eq!(t.links[1].trust, None);
        assert_eq!(describe(&t.links[0], &t.state), "Wi-Fi · trusted network · 32 Mbit/s · 70 % of new connections");
        let u = with_trust(s.clone(), active, Some("{}"));
        assert_eq!(describe(&u.links[0], &u.state), "Wi-Fi · untrusted network, all protections on · 32 Mbit/s · 70 % of new connections");
        // no file, or the link on no profile: nothing said
        assert_eq!(with_trust(s.clone(), active, None).links[0].trust, None);
        assert_eq!(with_trust(s, "", Some(trusted)).links[0].trust, None);
    }

    #[test]
    fn off_and_broken_answers() {
        let off = parse(r#"{"state":"off","reason":"","combined_rate":0,"links":[{"name":"wlan0","role":"use","up":true,"ipv4":true,"ipv6":true,"share_limit":null,"data_cap_mb":null,"period":"month"}]}"#).unwrap();
        assert_eq!(describe(&off.links[0], &off.state), "Wi-Fi");
        assert!(parse("not json").is_none());
    }

    /// HEI-88: best mode's status: the mode, the link in use and why, and a poor link's reason and time to be good again.
    #[test]
    fn best_mode_is_read() {
        let best = r#"{"state":"active","reason":"","combined_rate":0,"mode":"best","in_use":"usb0","in_use6":null,
            "why":"the Wi-Fi (wlan0) lost 4 of the last 15 checks: on the phone (usb0) now",
            "links":[{"name":"wlan0","role":"use","up":true,"healthy4":true,"weight4":null,"rate":0,"poor":true,
                      "poor_why":"lost 4 of the last 15 checks","good_in":150,"kind":"wifi"},
                     {"name":"usb0","role":"use","up":true,"healthy4":true,"weight4":100,"rate":0,"poor":false,"poor_why":null,"kind":"phone"}]}"#;
        let s = parse(best).unwrap();
        assert_eq!((s.mode.as_str(), s.in_use.as_deref()), ("best", Some("usb0")));
        assert!(s.why.contains("on the phone"));
        assert_eq!(describe(&s.links[0], &s.state), "Wi-Fi · lost 4 of the last 15 checks: not used, back in 3 min if it stays good");
        assert_eq!(s.links[1].poor_why, None);
        // an older Heimdall: no mode, nothing of best mode shown
        let old = parse(ACTIVE).unwrap();
        assert_eq!((old.mode.as_str(), old.in_use.as_deref()), ("", None));
    }

    #[test]
    fn kinds_from_names() {
        assert_eq!(kind("wlp3s0"), "Wi-Fi");
        assert_eq!(kind("eno2"), "Ethernet");
        assert_eq!(kind("enp5s0"), "Ethernet");
        assert_eq!(kind("enp0s20f0u1c4i2"), "USB (phone or adapter)");
        assert_eq!(kind("bnep0"), "Bluetooth (phone)");
        assert_eq!(mbit(150_000), "1.2 Mbit/s");
    }
}
