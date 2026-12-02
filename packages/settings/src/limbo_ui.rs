//! Settings > Security > Limbo: the sandboxes (Limbo's guests). Written against Limbo's protocol (Limbo/docs/SETTINGS_PAGE.md,
//! "Protocol"), through the `limbo` command so the page never speaks HTTP itself:
//! - `limbo settings show --json` (user.sock: read-only, never a password) gives the status, the instances and the licenses;
//! - a change runs `limbo instance ... --json` as the person; when Limbo answers `password_required` (the switch is on) the
//!   same command runs again through `pkexec`, which asks for the password;
//! - root-only things (the switch, adding or removing a license) always go through `pkexec limbo ...`; a license key goes on
//!   stdin, never on a command line.
//!
//! Quarantine verdicts are not here: Heimdall decides what is held, and its page (Settings > Security) shows held guests too. A
//! held guest's row says so. Text that came from a guest (none is shown here today) would be shown as plain text.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use yggdrasil_ui::theme::Palette;

use crate::ui;

const LIMBO: &str = "/usr/bin/limbo";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub version: String,
    pub kvm: bool,
    pub ask_password: bool,
    /// A new guest's processors and memory (MiB) when its description names none; 0: Limbo's own (YGG-139).
    pub default_cpus: i64,
    pub default_memory_mb: i64,
    pub total: i64,
    pub images: i64,
    pub guests: i64,
    pub evidence: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Instance {
    pub name: String,
    pub kind: String,
    pub os: String,
    pub state: String,
    pub running: bool,
    pub cpus: i64,
    pub memory_mb: i64,
    pub network: String,
    pub own_bytes: i64,
    pub base_bytes: i64,
    pub owner: String,
    pub mine: bool,
    pub held_by_heimdall: bool,
    pub held: bool,
    pub pending: bool,
    /// What an `allowlist` guest may reach, as it will start (Limbo's effective list; empty in every other mode).
    pub allow: Vec<Allowed>,
}

/// One address an `allowlist` guest may reach.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Allowed {
    pub addr: String,
    pub proto: String,
    pub port: i64,
}

impl Allowed {
    /// As `limbo instance set --allow` takes it: ADDRESS:tcp|udp:PORT.
    pub fn text(&self) -> String {
        format!("{}:{}:{}", self.addr, self.proto, self.port)
    }
}

/// One entry as typed (`1.1.1.1:udp:53`, `2606:4700::1111:tcp:443`, `10.0.0.0/8:tcp:22`), read from the right as Limbo reads
/// `--allow`; Limbo checks the address itself when the list is sent.
pub fn parse_allowed(text: &str) -> Result<Allowed, String> {
    let t = text.trim();
    let bad = || "Write it as ADDRESS:tcp:PORT or ADDRESS:udp:PORT, e.g. 1.1.1.1:udp:53".to_string();
    let (rest, port) = t.rsplit_once(':').ok_or_else(bad)?;
    let (addr, proto) = rest.rsplit_once(':').ok_or_else(bad)?;
    if addr.is_empty() || addr.contains(',') || addr.chars().any(char::is_whitespace) {
        return Err(bad());
    }
    if proto != "tcp" && proto != "udp" {
        return Err("The protocol is tcp or udp".into());
    }
    let port = port.parse::<i64>().ok().filter(|p| (1..=65535).contains(p)).ok_or("The port is a number from 1 to 65535")?;
    Ok(Allowed { addr: addr.into(), proto: proto.into(), port })
}

/// The root command that gives a guest exactly this list: `--allow` replaces the whole list, so every change sends all of it.
pub fn allow_args(name: &str, list: &[Allowed]) -> Vec<String> {
    vec![
        "instance".into(),
        "set".into(),
        name.into(),
        "--network".into(),
        "allowlist".into(),
        "--allow".into(),
        list.iter().map(Allowed::text).collect::<Vec<_>>().join(","),
    ]
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct License {
    pub id: String,
    pub name: String,
    pub masked: String,
    pub assigned: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Ready {
        status: Status,
        instances: Vec<Instance>,
        licenses: Vec<License>,
    },
    /// Limbo answered with an error (code, the line to show)
    Error(String, String),
}

/// `limbo settings show --json`'s answer (or the error object it prints on failure).
pub fn parse(json: &str) -> Option<Shown> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Some(Shown::Error(v["code"].as_str().unwrap_or("").to_string(), e.to_string()));
    }
    let s = &v["status"];
    let space = &s["space"];
    let status = Status {
        version: s["version"].as_str().unwrap_or("").to_string(),
        kvm: s["kvm"].as_bool().unwrap_or(false),
        ask_password: s["ask_password"].as_bool().unwrap_or(true),
        default_cpus: s["default_cpus"].as_i64().unwrap_or(0),
        default_memory_mb: s["default_memory_mb"].as_i64().unwrap_or(0),
        total: space["total_bytes"].as_i64().unwrap_or(0),
        images: space["images_bytes"].as_i64().unwrap_or(0),
        guests: space["guests_bytes"].as_i64().unwrap_or(0),
        evidence: space["evidence_bytes"].as_i64().unwrap_or(0),
    };
    let instances = v["instances"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|i| Instance {
                    name: i["name"].as_str().unwrap_or("").to_string(),
                    kind: i["kind"].as_str().unwrap_or("").to_string(),
                    os: i["os"].as_str().unwrap_or("").to_string(),
                    state: i["state"].as_str().unwrap_or("").to_string(),
                    running: i["running"].as_bool().unwrap_or(false),
                    cpus: i["cpus"].as_i64().unwrap_or(0),
                    memory_mb: i["memory_mb"].as_i64().unwrap_or(0),
                    network: i["network"].as_str().unwrap_or("").to_string(),
                    own_bytes: i["disk"]["own_bytes"].as_i64().unwrap_or(0),
                    base_bytes: i["disk"]["base_bytes"].as_i64().unwrap_or(0),
                    owner: i["owner"].as_str().unwrap_or("").to_string(),
                    mine: i["mine"].as_bool().unwrap_or(false),
                    held_by_heimdall: i["held_by_heimdall"].as_bool().unwrap_or(false),
                    held: !i["hold"].is_null() && i.get("hold").is_some(),
                    pending: i["pending"].as_bool().unwrap_or(false),
                    allow: i["allow"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|x| Allowed {
                                    addr: x["addr"].as_str().unwrap_or("").to_string(),
                                    proto: x["proto"].as_str().unwrap_or("").to_string(),
                                    port: x["port"].as_i64().unwrap_or(0),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let licenses = v["licenses"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|l| License {
                    id: l["id"].as_str().unwrap_or("").to_string(),
                    name: l["name"].as_str().unwrap_or("").to_string(),
                    masked: l["masked"].as_str().unwrap_or("").to_string(),
                    assigned: l["assigned"]
                        .as_array()
                        .map(|x| x.iter().filter_map(|g| g.as_str().map(String::from)).collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Shown::Ready { status, instances, licenses })
}

/// Bytes as people read them (GB with one decimal from 1 GB on).
pub fn size(b: i64) -> String {
    let b = b.max(0) as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} kB", b / 1e3)
    }
}

/// Memory as it is sold: 4096 MB is "4 GB".
pub fn memory(mb: i64) -> String {
    if mb >= 1024 && mb % 1024 == 0 {
        format!("{} GB", mb / 1024)
    } else if mb >= 1024 {
        format!("{:.1} GB", mb as f64 / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

/// The line under an instance's name.
pub fn describe(i: &Instance) -> String {
    let os = match i.os.as_str() {
        "windows" => "Windows",
        "linux" => "Linux",
        o => o,
    };
    let state = if i.held_by_heimdall {
        "held by Heimdall (Settings > Security)".to_string()
    } else if i.held {
        "held".to_string()
    } else if i.running {
        "running".to_string()
    } else {
        "stopped".to_string()
    };
    let net = match i.network.as_str() {
        "none" => "no network",
        "allowlist" => "a few sites only",
        "internet-only" => "internet, not your network",
        n => n,
    };
    let mut s = format!(
        "{os} · {state} · {} processor{} · {} memory · {net} · its own changes {}",
        i.cpus,
        if i.cpus == 1 { "" } else { "s" },
        memory(i.memory_mb),
        size(i.own_bytes)
    );
    if i.pending {
        s.push_str(" · changes apply at its next start");
    }
    if !i.mine && !i.owner.is_empty() {
        s.push_str(&format!(" · belongs to {}", i.owner));
    }
    s
}

/// `limbo settings defaults CPUS MEMORY_MB`'s arguments, or why these values cannot be set: processors 0 to 64, memory 0
/// or at least 512 MiB (a manifest's own ranges; 0 is Limbo's own).
pub fn defaults_args(cpus: i64, mem: i64) -> Result<Vec<String>, String> {
    if !(0..=64).contains(&cpus) {
        return Err("Processors: 0 to 64".into());
    }
    if mem != 0 && !(512..=1 << 20).contains(&mem) {
        return Err("Memory: 0, or 512 MiB or more".into());
    }
    Ok(vec!["settings".into(), "defaults".into(), cpus.to_string(), mem.to_string()])
}

/// Does an answer ask for the password (the switch is on)?
pub fn wants_password(out: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(out).ok().and_then(|v| v["code"].as_str().map(|c| c == "password_required")).unwrap_or(false)
}

enum Msg {
    Shown(Option<Shown>),
    Snaps(String, Result<Vec<Snap>, String>),
    Done(Result<(), String>),
    Report(Result<std::path::PathBuf, String>),
}

pub struct Panel {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    shown: Option<Shown>,
    busy: bool,
    status: String,
    loaded: Option<Instant>,
    /// the license being added (name, key) and whether the form is open; the instance whose space is about to be freed
    lic_name: String,
    lic_key: String,
    adding: bool,
    free_confirm: Option<String>,
    /// The guest whose snapshots window is open and its list (None while it loads), and a "go back" (true) or "forget"
    /// being asked about: (guest, snapshot, go back).
    snaps: Option<(String, Option<SnapList>)>,
    snap_confirm: Option<(String, String, bool)>,
    /// Where the last report was saved.
    saved: Option<String>,
    /// The address being typed for each guest's list, and the guest whose first address is being asked for (it is not on
    /// listed addresses yet).
    allow_text: std::collections::HashMap<String, String>,
    allow_for: Option<String>,
    /// A new guest's processors and memory as being edited (from the status until changed).
    defaults: Option<(i64, i64)>,
}

/// The programs a change runs: Limbo's command and pkexec (a test gives stand-ins).
pub struct Programs {
    pub limbo: String,
    pub pkexec: String,
}

impl Default for Programs {
    fn default() -> Programs {
        Programs { limbo: LIMBO.into(), pkexec: "pkexec".into() }
    }
}

pub fn installed() -> bool {
    std::path::Path::new(LIMBO).exists()
}

fn show_json() -> String {
    // a debug build may read the answer from $YGGDRASIL_LIMBO_FIXTURE (to look at the page without Limbo); release builds never do
    if cfg!(debug_assertions) {
        if let Some(t) = std::env::var_os("YGGDRASIL_LIMBO_FIXTURE").and_then(|f| std::fs::read_to_string(f).ok()) {
            return t;
        }
    }
    Command::new(LIMBO)
        .args(["settings", "show", "--json"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Runs `limbo ARGS --json` as the person, and through pkexec when Limbo asks for the password (or `root` says it must).
pub fn run(p: &Programs, args: &[String], root: bool, stdin: Option<String>) -> Result<(), String> {
    let go = |pk: bool| -> Result<String, String> {
        let mut c = if pk { Command::new(&p.pkexec) } else { Command::new(&p.limbo) };
        if pk {
            c.arg(&p.limbo);
        }
        c.args(args).arg("--json").stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child =
            c.spawn().map_err(|_| if pk { "pkexec is not available".to_string() } else { "Limbo is not installed".to_string() })?;
        if let (Some(text), Some(mut w)) = (&stdin, child.stdin.take()) {
            let _ = w.write_all(text.as_bytes());
        }
        let o = child.wait_with_output().map_err(|e| e.to_string())?;
        let out = String::from_utf8_lossy(&o.stdout).to_string();
        if o.status.success() {
            return Ok(out);
        }
        if pk && matches!(o.status.code(), Some(126) | Some(127)) {
            return Err("Not changed: the password was not given.".into());
        }
        Err(out)
    };
    match go(root) {
        Ok(_) => Ok(()),
        Err(out) if !root && wants_password(&out) => go(true).map(|_| ()).map_err(|e| one_line(&e)),
        Err(out) => Err(one_line(&out)),
    }
}

/// Where a report is kept: ~/Documents (else the home folder), named by the date, a number added if one exists.
pub fn report_path(home: &std::path::Path, date: &str, exists: &dyn Fn(&std::path::Path) -> bool) -> std::path::PathBuf {
    let docs = home.join("Documents");
    let dir = if exists(&docs) { docs } else { home.to_path_buf() };
    let mut p = dir.join(format!("Limbo report {date}.md"));
    let mut n = 2;
    while exists(&p) {
        p = dir.join(format!("Limbo report {date} ({n}).md"));
        n += 1;
    }
    p
}

/// `limbo report` for the last seven days, through pkexec (the audit log and the quarantine records are root's), kept as
/// Markdown in the person's Documents and opened with their Markdown app.
fn save_report() -> Result<std::path::PathBuf, String> {
    // the timeline in plain words (Limbo's --plain), when this Limbo has it: its help says so, asked without root first, so
    // the password is asked once
    let plain = Command::new(LIMBO)
        .args(["report", "-h"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|h| String::from_utf8_lossy(&h.stderr).contains("-plain"));
    let mut args = vec![LIMBO, "report", "--since", "7d"];
    if plain {
        args.push("--plain");
    }
    let o = Command::new("pkexec").args(&args).stdin(Stdio::null()).output().map_err(|_| "pkexec is not available".to_string())?;
    if !o.status.success() {
        if matches!(o.status.code(), Some(126) | Some(127)) {
            return Err("No report: the password was not given.".into());
        }
        let err = String::from_utf8_lossy(&o.stderr);
        return Err(format!("No report: {}", err.lines().next().unwrap_or("Limbo did not answer")));
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).ok_or("No home folder")?;
    let date =
        Command::new("date").arg("+%Y-%m-%d").output().map(|d| String::from_utf8_lossy(&d.stdout).trim().to_string()).unwrap_or_default();
    let path = report_path(&home, &date, &|p| p.exists());
    std::fs::write(&path, &o.stdout).map_err(|e| format!("Not saved: {e}"))?;
    let _ = Command::new("xdg-open").arg(&path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    Ok(path)
}

fn one_line(out: &str) -> String {
    match parse(out) {
        Some(Shown::Error(_, line)) => line,
        _ => out.lines().next().unwrap_or("Limbo did not answer").to_string(),
    }
}

impl Panel {
    pub fn new(ctx: &egui::Context) -> Panel {
        let (tx, rx) = channel();
        let mut p = Panel {
            tx,
            rx,
            shown: None,
            busy: false,
            status: String::new(),
            loaded: None,
            lic_name: String::new(),
            lic_key: String::new(),
            adding: false,
            free_confirm: None,
            snaps: None,
            snap_confirm: None,
            saved: None,
            allow_text: Default::default(),
            allow_for: None,
            defaults: None,
        };
        p.load(ctx);
        p
    }

    fn load(&mut self, ctx: &egui::Context) {
        self.loaded = Some(Instant::now());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            // an answer that is not Limbo's JSON: a Limbo from before this page (it has no `settings show`)
            let out = show_json();
            let shown = parse(&out).or_else(|| Some(Shown::Error("old".into(), out.lines().next().unwrap_or("").to_string())));
            let _ = tx.send(Msg::Shown(shown));
            ctx.request_repaint();
        });
    }

    /// A guest's snapshots (LIM-21: `limbo instance snapshots NAME --json`, as the person: listing needs no password).
    fn load_snaps(&mut self, ctx: &egui::Context, name: String) {
        self.snaps = Some((name.clone(), None));
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = Command::new(LIMBO)
                .args(["instance", "snapshots", &name, "--json"])
                .stdin(Stdio::null())
                .output()
                .map_err(|_| "Limbo is not installed".to_string())
                .and_then(|o| {
                    let out = String::from_utf8_lossy(&o.stdout).to_string();
                    parse_snaps(&out).ok_or_else(|| one_line(&out))
                });
            let _ = tx.send(Msg::Snaps(name, r));
            ctx.request_repaint();
        });
    }

    fn act(&mut self, ctx: &egui::Context, args: Vec<String>, root: bool, stdin: Option<String>) {
        self.busy = true;
        self.status.clear();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Done(run(&Programs::default(), &args, root, stdin)));
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Shown(s) => self.shown = s,
                Msg::Snaps(name, list) => {
                    if let Some((open, l)) = &mut self.snaps {
                        if *open == name {
                            *l = Some(list);
                        }
                    }
                }
                Msg::Done(r) => {
                    self.busy = false;
                    self.defaults = None;
                    if let Err(e) = r {
                        self.status = e;
                    }
                    self.load(ctx);
                    if let Some(name) = self.snaps.as_ref().map(|(n, _)| n.clone()) {
                        self.load_snaps(ctx, name);
                    }
                }
                Msg::Report(r) => {
                    self.busy = false;
                    match r {
                        Ok(p) => self.saved = Some(p.display().to_string()),
                        Err(e) => self.status = e,
                    }
                }
            }
        }
        // the guests start and stop elsewhere too (Sarina's runs, Heimdall's holds): read again now and then while shown
        if !self.busy && self.loaded.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.load(ctx);
        }
        ctx.request_repaint_after(Duration::from_secs(5));
        if !self.status.is_empty() {
            ui.colored_label(pal.red, &self.status);
        }
        let Some(shown) = self.shown.clone() else {
            ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, "Asking Limbo…", None, |_| {}));
            return;
        };
        let (status, instances, licenses) = match shown {
            Shown::Ready { status, instances, licenses } => (status, instances, licenses),
            Shown::Error(code, line) => {
                let (title, sub) = match code.as_str() {
                    "old" => ("This Limbo is older than this page".to_string(), "Update Limbo (limbo-git) to see its guests and figures here".to_string()),
                    "" if line.contains("permission denied") => ("Limbo's figures are for its users".to_string(), "Join the limbo-users group to see them without the password: sudo gpasswd -a YOUR-NAME limbo-users, then sign in again".to_string()),
                    _ if line.contains("no such file") || line.contains("connection refused") => ("Limbo is not running".to_string(), "Check it with: systemctl status limbo".to_string()),
                    _ => ("Limbo did not answer".to_string(), line),
                };
                ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, &title, Some(&sub), |_| {}));
                return;
            }
        };
        let mut job: Option<(Vec<String>, bool, Option<String>)> = None;
        let mut open_snaps: Option<String> = None;
        ui::group(ui, pal, Some("Now"), |ui| {
            ui::row(ui, pal, true, "Limbo", Some(&format!("Version {}", status.version)), |ui| {
                ui.label("Running");
            });
            ui::row(
                ui,
                pal,
                false,
                "Hardware virtualization (KVM)",
                Some(if status.kvm { "Guests run at full speed" } else { "Not available: switch on VT-x or AMD-V in the firmware setup" }),
                |ui| {
                    ui.label(if status.kvm { "Available" } else { "Off" });
                },
            );
            let sub = format!(
                "Base images {} · guests' own changes {} · kept as evidence {}",
                size(status.images),
                size(status.guests),
                size(status.evidence)
            );
            ui::row(ui, pal, false, "Space used", Some(&sub), |ui| {
                ui.label(size(status.total));
            });
        });
        ui.add_space(8.0);
        ui::group(ui, pal, None, |ui| {
            let mut ask = status.ask_password;
            ui::row(ui, pal, true, "Ask for my password for Limbo changes", Some("Off: you start, stop and change your own guests without it. Quarantine decisions and anything Heimdall restricted always ask"), |ui| {
                if ui.add_enabled_ui(!self.busy, |ui| ui::switch(ui, pal, &mut ask)).inner.changed() {
                    job = Some((vec!["settings".into(), "password".into(), if ask { "on" } else { "off" }.into()], true, None));
                }
            });
            // a new guest's processors and memory when its description names none (YGG-139), root's: with the password
            let (mut cpus, mut mem) = self.defaults.unwrap_or((status.default_cpus, status.default_memory_mb));
            let sub = "For a guest whose description names none. 0 is Limbo's own: 2 processors, 4096 MiB";
            ui::row(ui, pal, false, "New guests get", Some(sub), |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.add(egui::DragValue::new(&mut cpus).range(0..=64).suffix(" processors"));
                    ui.add(egui::DragValue::new(&mut mem).range(0..=1 << 20).speed(64).suffix(" MiB"));
                    let changed = (cpus, mem) != (status.default_cpus, status.default_memory_mb);
                    match defaults_args(cpus, mem) {
                        Ok(args) => {
                            if ui.add_enabled(changed, egui::Button::new("Apply")).clicked() {
                                job = Some((args, true, None));
                            }
                        }
                        Err(why) => {
                            ui.label(why);
                        }
                    }
                });
            });
            if (cpus, mem) != self.defaults.unwrap_or((status.default_cpus, status.default_memory_mb)) {
                self.defaults = Some((cpus, mem));
            }
        });
        ui.add_space(8.0);
        ui::group(ui, pal, None, |ui| {
            let sub = match &self.saved {
                Some(p) => format!("Saved: {p}"),
                None => "What the guests did and every hold of the last seven days, in plain words (Markdown), for you or for someone helping you".to_string(),
            };
            ui::row(ui, pal, true, "Evidence report", Some(&sub), |ui| {
                if ui.add_enabled(!self.busy, egui::Button::new("Save a report…")).clicked() {
                    self.busy = true;
                    self.status.clear();
                    let (tx, ctx) = (self.tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(Msg::Report(save_report()));
                        ctx.request_repaint();
                    });
                }
            });
        });
        ui.add_space(8.0);
        let mine: Vec<&Instance> = instances.iter().filter(|i| i.kind == "instance").collect();
        let others: Vec<&Instance> = instances.iter().filter(|i| i.kind != "instance").collect();
        ui::group(ui, pal, Some("Guests"), |ui| {
            if mine.is_empty() {
                ui::row(
                    ui,
                    pal,
                    true,
                    "No guests of your own yet",
                    Some("An administrator adds one with: sudo limbo instance add MANIFEST"),
                    |_| {},
                );
            }
            for (n, i) in mine.iter().enumerate() {
                ui::row(ui, pal, n == 0, &i.name, Some(&describe(i)), |ui| {
                    let can = !self.busy && !i.held && (i.mine || i.owner.is_empty());
                    // what the guest may reach: root's choice, with the password every time; from its next start
                    let shown = match i.network.as_str() {
                        "none" => "No network",
                        "internet-only" => "Internet only",
                        "allowlist" => "Listed addresses",
                        _ => "Network",
                    };
                    egui::ComboBox::from_id_salt(("limbo-net", &i.name))
                        .selected_text(shown)
                        .width(130.0)
                        .show_ui(ui, |ui| {
                            for (mode, label, hint) in [
                                ("none", "No network", "Nothing in or out"),
                                ("internet-only", "Internet only", "The internet, never this computer, the home network or other guests"),
                            ] {
                                if ui
                                    .add_enabled(!self.busy && !i.held, egui::Button::selectable(i.network == mode, label))
                                    .on_hover_text(hint)
                                    .clicked()
                                    && i.network != mode
                                {
                                    job = Some((
                                        vec!["instance".into(), "set".into(), i.name.clone(), "--network".into(), mode.into()],
                                        true,
                                        None,
                                    ));
                                    self.allow_for = None;
                                }
                            }
                            // listed addresses need at least one: the first is asked for below, and sent with the mode
                            if ui
                                .add_enabled(!self.busy && !i.held, egui::Button::selectable(i.network == "allowlist", "Listed addresses"))
                                .on_hover_text("Only the addresses you list")
                                .clicked()
                                && i.network != "allowlist"
                            {
                                self.allow_for = Some(i.name.clone());
                            }
                        })
                        .response
                        .on_hover_text("What it may reach, from its next start (asks for your password)");
                    if i.running {
                        if ui.add_enabled(can, egui::Button::new("Stop")).clicked() {
                            job = Some((vec!["instance".into(), "stop".into(), i.name.clone()], false, None));
                        }
                    } else {
                        if ui.add_enabled(can, egui::Button::new("Start")).clicked() {
                            job = Some((vec!["instance".into(), "start".into(), i.name.clone()], false, None));
                        }
                        if i.own_bytes > 0 && ui.add_enabled(can, egui::Button::new("Free space…")).clicked() {
                            self.free_confirm = Some(i.name.clone());
                        }
                        if i.own_bytes > 0
                            && ui
                                .add_enabled(can, egui::Button::new("Snapshots…"))
                                .on_hover_text("Keep the guest as it is now, and go back to that later")
                                .clicked()
                        {
                            open_snaps = Some(i.name.clone());
                        }
                    }
                });
                let listed = i.network == "allowlist";
                if listed || self.allow_for.as_deref() == Some(i.name.as_str()) {
                    let editable = !self.busy && !i.held;
                    for (k, e) in i.allow.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.label(RichText::new(format!("{}  ·  {} port {}", e.addr, e.proto, e.port)).size(13.0));
                            let only = i.allow.len() == 1;
                            let r = ui.add_enabled(editable && !only, egui::Button::new("Remove")).on_disabled_hover_text(if only {
                                "A guest on listed addresses needs at least one: choose No network instead"
                            } else {
                                "Not now"
                            });
                            if r.clicked() {
                                let mut rest = i.allow.clone();
                                rest.remove(k);
                                job = Some((allow_args(&i.name, &rest), true, None));
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        let text = self.allow_text.entry(i.name.clone()).or_default();
                        ui::field(ui, pal, text, "1.1.1.1:udp:53", 240.0, false);
                        let label = if listed { "Add address" } else { "Use listed addresses" };
                        if ui.add_enabled(editable && !text.trim().is_empty(), egui::Button::new(label)).clicked() {
                            match parse_allowed(text) {
                                Ok(a) if listed && i.allow.contains(&a) => self.status = format!("{} is listed already", a.text()),
                                Ok(a) => {
                                    let mut list = if listed { i.allow.clone() } else { vec![] };
                                    list.push(a);
                                    job = Some((allow_args(&i.name, &list), true, None));
                                    text.clear();
                                    self.allow_for = None;
                                }
                                Err(e) => self.status = e,
                            }
                        }
                        if !listed && ui::quiet(ui, pal, "Cancel").clicked() {
                            self.allow_for = None;
                        }
                    })
                    .response
                    .on_hover_text("From its next start; asks for your password");
                    ui.add_space(4.0);
                }
            }
        });
        if !others.is_empty() {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Runs and test guests"), |ui| {
                for (n, i) in others.iter().enumerate() {
                    let who = if i.kind == "run" { "A test or analysis run (Sarina's or Heimdall's)" } else { "Started by hand" };
                    ui::row(ui, pal, n == 0, &i.name, Some(&format!("{who} · {}", describe(i))), |_| {});
                }
            });
        }
        ui.add_space(8.0);
        ui::group(ui, pal, Some("Windows licenses"), |ui| {
            if licenses.is_empty() {
                ui::row(
                    ui,
                    pal,
                    true,
                    "None added",
                    Some("Only for programs that need a real Windows guest; Wine never needs one"),
                    |_| {},
                );
            }
            for (n, l) in licenses.iter().enumerate() {
                let sub =
                    if l.assigned.is_empty() { l.masked.clone() } else { format!("{} · used by {}", l.masked, l.assigned.join(", ")) };
                ui::row(ui, pal, n == 0, &l.name, Some(&sub), |ui| {
                    if ui.add_enabled(!self.busy, egui::Button::new("Remove")).clicked() {
                        job = Some((vec!["license".into(), "remove".into(), l.id.clone()], true, None));
                    }
                });
            }
            ui::row(
                ui,
                pal,
                false,
                "Add a license",
                Some("Kept where only the administrator can read it, shown masked, never logged or given to Sarina or Heimdall"),
                |ui| {
                    if ui::quiet(ui, pal, if self.adding { "Cancel" } else { "Add…" }).clicked() {
                        self.adding = !self.adding;
                        self.lic_key.clear();
                    }
                },
            );
            if self.adding {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui::field(ui, pal, &mut self.lic_name, "A name, e.g. Windows 11 Pro", 220.0, false);
                    ui::field(ui, pal, &mut self.lic_key, "XXXXX-XXXXX-XXXXX-XXXXX-XXXXX", 300.0, true);
                    let ok = !self.lic_name.trim().is_empty() && self.lic_key.trim().len() >= 29 && !self.busy;
                    if ui.add_enabled(ok, egui::Button::new("Add")).clicked() {
                        // the key goes on stdin, never on a command line (every account can read those)
                        job = Some((
                            vec!["license".into(), "add".into(), "--name".into(), self.lic_name.trim().to_string()],
                            true,
                            Some(format!("{}\n", self.lic_key.trim())),
                        ));
                        self.lic_key.clear();
                        self.adding = false;
                    }
                });
                ui.add_space(6.0);
            }
        });
        ui.label(RichText::new("Held guests and quarantined files are on Heimdall's page (Settings > Security). Changes that need it ask for your password.").size(11.5).color(pal.dim));
        if let Some(name) = self.free_confirm.clone() {
            let mut close = false;
            egui::Window::new(format!("Free the space of {name}?"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label("Everything changed inside this guest since it was made is deleted: it starts again as new.");
                    ui.horizontal(|ui| {
                        if ui.button("Free space").clicked() {
                            job = Some((vec!["instance".into(), "free-space".into(), name.clone(), "--yes".into()], false, None));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.free_confirm = None;
            }
        }
        if let Some(name) = open_snaps {
            self.load_snaps(ctx, name);
        }
        if let Some(a) = self.snapshots_window(ctx) {
            job = Some((a, false, None));
        }
        if let Some((args, root, stdin)) = job {
            self.act(ctx, args, root, stdin);
        }
    }

    /// The snapshots window: the list, oldest first, each with Go back and Forget (both asked first), and Take a snapshot
    /// now. The command to run, if one was chosen.
    fn snapshots_window(&mut self, ctx: &egui::Context) -> Option<Vec<String>> {
        let (name, list) = self.snaps.clone()?;
        let s = |x: &[&str]| x.iter().map(|a| a.to_string()).collect::<Vec<String>>();
        let mut run = None;
        let mut close = false;
        egui::Window::new(format!("Snapshots of {name}"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("A snapshot keeps this guest's disk as it is now. Going back to one deletes what changed since.");
                ui.add_space(6.0);
                match &list {
                    None => {
                        ui.label("Reading…");
                    }
                    Some(Err(e)) => {
                        ui.label(e);
                    }
                    Some(Ok(l)) => {
                        if l.is_empty() {
                            ui.label("No snapshots yet.");
                        }
                        for sn in l {
                            ui.horizontal(|ui| {
                                ui.label(taken_text(&sn.taken));
                                if ui.add_enabled(!self.busy, egui::Button::new("Go back…")).clicked() {
                                    self.snap_confirm = Some((name.clone(), sn.id.clone(), true));
                                }
                                if ui.add_enabled(!self.busy, egui::Button::new("Forget…")).clicked() {
                                    self.snap_confirm = Some((name.clone(), sn.id.clone(), false));
                                }
                            });
                        }
                        ui.add_space(6.0);
                        let full = l.len() >= MAX_SNAPSHOTS;
                        ui.horizontal(|ui| {
                            let take = ui.add_enabled(!self.busy && !full, egui::Button::new("Take a snapshot now"));
                            let take = if full { take.on_disabled_hover_text("It keeps 8 at most: forget one first") } else { take };
                            if take.clicked() {
                                run = Some(s(&["instance", "snapshot", &name]));
                            }
                            if ui.button("Close").clicked() {
                                close = true;
                            }
                        });
                    }
                }
                if list.as_ref().is_none_or(|l| l.is_err()) && ui.button("Close").clicked() {
                    close = true;
                }
            });
        if let Some((guest, id, back)) = self.snap_confirm.clone() {
            let mut done = false;
            let title = if back { format!("Go back to the snapshot of {guest}?") } else { "Forget this snapshot?".to_string() };
            egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 40.0)).show(
                ctx,
                |ui| {
                    ui.label(if back {
                        "Everything the guest changed since this snapshot is deleted. The snapshot stays."
                    } else {
                        "The guest stays as it is now; this point can no longer be gone back to."
                    });
                    ui.horizontal(|ui| {
                        let label = if back { "Go back" } else { "Forget" };
                        if ui.button(label).clicked() {
                            let verb = if back { "restore" } else { "forget-snapshot" };
                            run = Some(s(&["instance", verb, &guest, &id, "--yes"]));
                            done = true;
                        }
                        if ui.button("Cancel").clicked() {
                            done = true;
                        }
                    });
                },
            );
            if done {
                self.snap_confirm = None;
            }
        }
        if close {
            self.snaps = None;
            self.snap_confirm = None;
        }
        run
    }
}

/// A guest's snapshots as read, or why they could not be.
type SnapList = Result<Vec<Snap>, String>;

/// The most snapshots a guest keeps (Limbo's own limit).
const MAX_SNAPSHOTS: usize = 8;

/// One snapshot of a guest's disk, as `limbo instance snapshots NAME --json` lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Snap {
    pub id: String,
    pub taken: String,
}

/// `{"snapshots": [{"id": ..., "taken": ...}]}`; None for anything else (an error, an older Limbo).
pub fn parse_snaps(text: &str) -> Option<Vec<Snap>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    v["snapshots"]
        .as_array()?
        .iter()
        .map(|s| Some(Snap { id: s["id"].as_str()?.to_string(), taken: s["taken"].as_str()?.to_string() }))
        .collect()
}

/// "2026-12-01T12:00:00Z" as "2026-12-01 12:00 UTC" (what is shown; anything else as it came).
pub fn taken_text(t: &str) -> String {
    match (t.get(0..10), t.get(11..16)) {
        (Some(d), Some(hm)) if t.ends_with('Z') && t.as_bytes().get(10) == Some(&b'T') => format!("{d} {hm} UTC"),
        _ => t.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LIM-21: the snapshot list as Limbo answers it, and the time as shown.
    #[test]
    fn a_guests_snapshots_are_read_and_their_times_shown() {
        let l = parse_snaps(r#"{"snapshots":[{"id":"limbo-20261201T120000Z","taken":"2026-12-01T12:00:00Z"}]}"#).unwrap();
        assert_eq!(l, [Snap { id: "limbo-20261201T120000Z".into(), taken: "2026-12-01T12:00:00Z".into() }]);
        assert_eq!(parse_snaps(r#"{"snapshots":[]}"#), Some(vec![]));
        assert_eq!(parse_snaps(r#"{"code":"not_found"}"#), None);
        assert_eq!(parse_snaps(r#"{"snapshots":[{"id":5}]}"#), None);
        assert_eq!(taken_text("2026-12-01T12:00:00Z"), "2026-12-01 12:00 UTC");
        assert_eq!(taken_text("yesterday"), "yesterday");
    }

    const SHOW: &str = r#"{"status": {"version": "1.0.0", "running": true, "kvm": true, "ask_password": true,
        "space": {"total_bytes": 21474836480, "images_bytes": 8589934592, "guests_bytes": 1073741824, "evidence_bytes": 0, "exchange_bytes": 4096},
        "instances": {"total": 2, "running": 1, "held": 0}},
      "instances": [
        {"name": "lab", "kind": "instance", "os": "linux", "state": "running", "running": true, "address": "", "cpus": 2, "memory_mb": 4096,
         "network": "none", "disk": {"base_bytes": 2147483648, "own_bytes": 52428800, "virtual_bytes": 0, "disk_gb": 0},
         "shared_folder": "off", "clipboard": "off", "devices": [], "disposable": false, "owner": "ada", "mine": true,
         "hold": null, "held_by_heimdall": false, "pending": false, "license": "", "overrides": {}},
        {"name": "run-x1", "kind": "run", "os": "linux", "state": "held", "running": false, "cpus": 1, "memory_mb": 2048, "network": "none",
         "disk": {"base_bytes": 1, "own_bytes": 0}, "owner": "", "mine": false,
         "hold": {"id": "q-1", "status": "open", "level": "isolate", "by": "heimdall", "since": "2026-11-05T08:00:00Z"}, "held_by_heimdall": true}],
      "licenses": [{"id": "lic-1", "name": "Windows 11 Pro", "masked": "XXXXX-XXXXX-XXXXX-XXXXX-7K2QF", "added": "x", "assigned": ["win11"]}]}"#;

    /// YGG-65: an allowlist guest's addresses are read, a typed one is read from the right as Limbo reads `--allow`, and adding
    /// or removing one sends the whole list through pkexec to Limbo (stand-ins for both record what they were given).
    #[test]
    fn the_listed_addresses_are_read_and_sent_whole() {
        let show = r#"{"status": {}, "licenses": [], "instances": [
            {"name": "lab", "kind": "instance", "network": "allowlist",
             "allow": [{"addr": "1.1.1.1", "port": 53, "proto": "udp"}, {"addr": "2606:4700::1111", "port": 443, "proto": "tcp"}]},
            {"name": "plain", "kind": "instance", "network": "none", "allow": []}]}"#;
        let Some(Shown::Ready { instances, .. }) = parse(show) else { panic!("not parsed") };
        let texts = |l: &[Allowed]| l.iter().map(Allowed::text).collect::<Vec<_>>().join(",");
        assert_eq!(texts(&instances[0].allow), "1.1.1.1:udp:53,2606:4700::1111:tcp:443");
        assert!(instances[1].allow.is_empty());

        assert_eq!(parse_allowed(" 9.9.9.9:tcp:853 ").unwrap().text(), "9.9.9.9:tcp:853");
        let v6 = parse_allowed("2606:4700::1111:udp:53").unwrap();
        assert_eq!((v6.addr.as_str(), v6.proto.as_str(), v6.port), ("2606:4700::1111", "udp", 53));
        assert_eq!(parse_allowed("10.0.0.0/8:tcp:22").unwrap().addr, "10.0.0.0/8");
        for bad in ["1.1.1.1:53", "1.1.1.1:icmp:0", "1.1.1.1:tcp:70000", "1.1.1.1:tcp:0", ":tcp:80", "a,b:tcp:1", "a b:tcp:1", ""] {
            assert!(parse_allowed(bad).is_err(), "{bad}");
        }

        let dir = std::env::temp_dir().join(format!("settings-limbo-allow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let seen = dir.join("seen");
        let script = |name: &str, body: String| {
            let p = dir.join(name);
            crate::testkit::write_script(&p, &body);
            p.to_string_lossy().into_owned()
        };
        let p = Programs {
            limbo: script("limbo", format!("#!/bin/sh\necho \"limbo $*\" >> '{}'\necho '{{}}'\n", seen.display())),
            pkexec: script("pkexec", format!("#!/bin/sh\necho pkexec >> '{}'\nexec \"$@\"\n", seen.display())),
        };
        let mut list = instances[0].allow.clone();
        list.push(parse_allowed("9.9.9.9:tcp:853").unwrap());
        run(&p, &allow_args("lab", &list), true, None).unwrap();
        list.remove(0);
        run(&p, &allow_args("lab", &list), true, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            "pkexec\nlimbo instance set lab --network allowlist --allow 1.1.1.1:udp:53,2606:4700::1111:tcp:443,9.9.9.9:tcp:853 --json\n\
             pkexec\nlimbo instance set lab --network allowlist --allow 2606:4700::1111:tcp:443,9.9.9.9:tcp:853 --json\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// YGG-139: a new guest's defaults are read from the status (0 when Limbo leaves them out), checked as Limbo checks
    /// them, and set through pkexec with `limbo settings defaults`.
    #[test]
    fn a_new_guests_defaults_are_shown_and_set() {
        let Some(Shown::Ready { status, .. }) = parse(SHOW) else { panic!("not parsed") };
        assert_eq!((status.default_cpus, status.default_memory_mb), (0, 0));
        let show = r#"{"status": {"ask_password": false, "default_cpus": 4, "default_memory_mb": 8192}, "instances": [], "licenses": []}"#;
        let Some(Shown::Ready { status, .. }) = parse(show) else { panic!("not parsed") };
        assert_eq!((status.default_cpus, status.default_memory_mb), (4, 8192));

        assert_eq!(defaults_args(4, 8192).unwrap(), ["settings", "defaults", "4", "8192"]);
        assert_eq!(defaults_args(0, 0).unwrap(), ["settings", "defaults", "0", "0"]);
        for (c, m) in [(65, 0), (-1, 0), (2, 100), (2, -5)] {
            assert!(defaults_args(c, m).is_err(), "{c} {m}");
        }

        let dir = std::env::temp_dir().join(format!("settings-limbo-defaults-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let seen = dir.join("seen");
        let script = |name: &str, body: String| {
            let p = dir.join(name);
            crate::testkit::write_script(&p, &body);
            p.to_string_lossy().into_owned()
        };
        let p = Programs {
            limbo: script("limbo", format!("#!/bin/sh\necho \"limbo $*\" >> '{}'\necho '{{}}'\n", seen.display())),
            pkexec: script("pkexec", format!("#!/bin/sh\necho pkexec >> '{}'\nexec \"$@\"\n", seen.display())),
        };
        run(&p, &defaults_args(4, 8192).unwrap(), true, None).unwrap();
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), "pkexec\nlimbo settings defaults 4 8192 --json\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_answer_parses() {
        let Some(Shown::Ready { status, instances, licenses }) = parse(SHOW) else { panic!("not parsed") };
        assert_eq!((status.kvm, status.ask_password, status.total), (true, true, 21474836480));
        assert_eq!(instances.len(), 2);
        assert!(instances[0].mine && instances[0].running && !instances[0].held);
        assert!(instances[1].held && instances[1].held_by_heimdall);
        assert_eq!(licenses[0].assigned, vec!["win11".to_string()]);
        assert!(describe(&instances[1]).contains("held by Heimdall"));
        assert!(describe(&instances[0]).contains("2 processors") && describe(&instances[0]).contains("no network"));
    }

    #[test]
    fn errors_and_the_password() {
        let e = r#"{"error": "password_required: Limbo changes need the password on this computer.", "code": "password_required"}"#;
        assert!(wants_password(e));
        assert!(!wants_password(r#"{"error": "x", "code": "not_owner"}"#));
        assert!(!wants_password("not json"));
        assert_eq!(
            parse(e),
            Some(Shown::Error("password_required".into(), "password_required: Limbo changes need the password on this computer.".into()))
        );
    }

    #[test]
    fn reports_go_to_documents_and_never_over_an_earlier_one() {
        use std::path::{Path, PathBuf};
        let home = Path::new("/home/ada");
        let taken = |list: &'static [&'static str]| move |p: &Path| list.iter().any(|x| Path::new(x) == p);
        assert_eq!(
            report_path(home, "2026-11-07", &taken(&["/home/ada/Documents"])),
            PathBuf::from("/home/ada/Documents/Limbo report 2026-11-07.md")
        );
        assert_eq!(
            report_path(home, "2026-11-07", &taken(&["/home/ada/Documents", "/home/ada/Documents/Limbo report 2026-11-07.md"])),
            PathBuf::from("/home/ada/Documents/Limbo report 2026-11-07 (2).md")
        );
        assert_eq!(
            report_path(home, "2026-11-07", &taken(&[])),
            PathBuf::from("/home/ada/Limbo report 2026-11-07.md"),
            "no Documents folder"
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(size(21474836480), "21.5 GB");
        assert_eq!(size(52428800), "52 MB");
        assert_eq!(size(4096), "4 kB");
        assert_eq!(memory(4096), "4 GB");
        assert_eq!(memory(1536), "1.5 GB");
        assert_eq!(memory(512), "512 MB");
    }
}
