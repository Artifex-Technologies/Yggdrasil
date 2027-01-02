//! Settings > Security > Limbo: the sandboxes (Limbo's guests). Written against Limbo's protocol (Limbo/docs/SETTINGS_PAGE.md,
//! "Protocol"), through the `limbo` command so the page never speaks HTTP itself:
//! - `limbo settings show --json` (user.sock: read-only, never a password) gives the status, the instances and the licenses;
//! - a change runs `limbo instance ... --json` as the person; when Limbo answers `password_required` (the switch is on) the
//!   same command runs again through `pkexec`, which asks for the password;
//! - root-only things (the switch, adding, removing or showing a license) always go through `pkexec limbo ...`; a license key goes
//!   on stdin, never on a command line, and one that is shown is kept nowhere but here, until it is hidden or the page is left.
//!
//! Quarantine verdicts are not here: Heimdall decides what is held, and its page (Settings > Security) shows held guests too. A
//! held guest's row says so. Text that came from a guest (none is shown here today) would be shown as plain text.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use yggdrasil_conf::size::human_size;
use yggdrasil_ui::{smallwin, theme::Palette};

use crate::icons::Icon;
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
    /// libvirt does not say which guests run (Limbo's LIM-65); an older Limbo calls them stopped then.
    pub libvirt_silent: bool,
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
    /// What it runs with now, when it was started with another network than `network` says; else empty.
    pub started_network: String,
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

impl Instance {
    /// Nobody knows whether it runs: libvirt does not answer.
    fn unknown(&self) -> bool {
        self.state == "unknown"
    }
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
    let bad = || "Enter it as ADDRESS:tcp:PORT or ADDRESS:udp:PORT, such as 1.1.1.1:udp:53".to_string();
    let (rest, port) = t.rsplit_once(':').ok_or_else(bad)?;
    let (addr, proto) = rest.rsplit_once(':').ok_or_else(bad)?;
    if addr.is_empty() || addr.contains(',') || addr.chars().any(char::is_whitespace) {
        return Err(bad());
    }
    if proto != "tcp" && proto != "udp" {
        return Err("The protocol must be tcp or udp".into());
    }
    let port = port.parse::<i64>().ok().filter(|p| (1..=65535).contains(p)).ok_or("The port must be a number from 1 to 65535")?;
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
    /// Limbo answered with an error (code, what to show)
    Error(String, String),
}

/// T with a capital at its start, but for the name of a program or a file there ("qemu-img snapshot: ...").
fn sentence(t: &str) -> String {
    let mut letters = t.chars();
    match letters.next() {
        Some(first) if !t.split(' ').next().is_some_and(|word| word.contains(['-', '/', '_'])) => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => t.to_string(),
    }
}

/// What to show of the error V, which Limbo answered with CODE: what happened, and below it what to do. They are two lines because the
/// second can end in a command, which has no period after it. An answer with one text only has it in `error`.
fn said(v: &serde_json::Value, code: &str) -> Option<String> {
    let error = v.get("error")?.as_str()?;
    let text = |key: &str| v[key].as_str().map(str::trim).filter(|t| !t.is_empty());
    let Some(message) = text("message") else {
        return Some(sentence(error.strip_prefix(&format!("{code}: ")).unwrap_or(error)));
    };
    let message = sentence(message) + if message.contains(". ") && !message.ends_with(['.', '!', '?', '…']) { "." } else { "" };
    Some(text("remedy").map_or(message.clone(), |remedy| format!("{message}\n{}", sentence(remedy))))
}

/// `limbo settings show --json`'s answer (or the error object it prints on failure).
pub fn parse(json: &str) -> Option<Shown> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let code = v["code"].as_str().unwrap_or("");
    if let Some(said) = said(&v, code) {
        return Some(Shown::Error(code.to_string(), said));
    }
    let s = &v["status"];
    let space = &s["space"];
    let status = Status {
        version: s["version"].as_str().unwrap_or("").to_string(),
        kvm: s["kvm"].as_bool().unwrap_or(false),
        ask_password: s["ask_password"].as_bool().unwrap_or(true),
        default_cpus: s["default_cpus"].as_i64().unwrap_or(0),
        default_memory_mb: s["default_memory_mb"].as_i64().unwrap_or(0),
        libvirt_silent: s["libvirt_answers"].as_bool() == Some(false),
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
                    started_network: i["started_network"].as_str().unwrap_or("").to_string(),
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

/// Limbo's sizes, which are signed numbers there.
pub fn size(b: i64) -> String {
    human_size(b.max(0) as u64)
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
    } else if i.unknown() {
        "status unknown".to_string()
    } else {
        "stopped".to_string()
    };
    let words = |network: &str| {
        match network {
            "none" => "no network",
            "allowlist" => "listed addresses only",
            "internet-only" => "internet only",
            n => n,
        }
        .to_string()
    };
    let net = match i.started_network.as_str() {
        now if i.running && !now.is_empty() => format!("{} this time (next start: {})", words(now), words(&i.network)),
        _ => words(&i.network),
    };
    let mut s = format!(
        "{os} · {state} · {} processor{} · {} memory · {net} · {} of changes",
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
        return Err("Processors must be from 0 to 64".into());
    }
    if mem != 0 && !(512..=1 << 20).contains(&mem) {
        return Err("Memory must be 0, or 512 MB or more".into());
    }
    Ok(vec!["settings".into(), "defaults".into(), cpus.to_string(), mem.to_string()])
}

/// Does an answer ask for the password (the switch is on)?
pub fn wants_password(out: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(out).ok().and_then(|v| v["code"].as_str().map(|c| c == "password_required")).unwrap_or(false)
}

enum Msg {
    Shown(Option<Shown>),
    Snaps(String, SnapList),
    /// A change: the guest it was about and what Limbo has to say of it (`note`), or why it was not made.
    Done(Result<Option<(String, String)>, String>),
    Report(Result<std::path::PathBuf, String>),
    /// A license's key (its id first), or why it is not shown.
    Key(String, Result<String, String>),
}

pub struct Panel {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    shown: Option<Shown>,
    busy: bool,
    status: String,
    /// A guest, and what Limbo said of the last change to it; until the next one.
    note: Option<(String, String)>,
    loaded: Option<Instant>,
    /// the license being added (name, key) and whether the form is open; the instance whose space is about to be freed
    lic_name: String,
    lic_key: String,
    adding: bool,
    /// The one license whose key is shown, and that key: gone when it is hidden, and with the page (main.rs drops the panel).
    key: Option<(String, String)>,
    /// The license whose trash button was pressed once and is red now; the one that its removal is asked about (id, name).
    armed: Option<String>,
    lic_confirm: Option<(String, String)>,
    programs: Programs,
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
#[derive(Clone)]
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
    match crate::fixture::get() {
        Some(f) => f.tools.iter().any(|t| t == "limbo"),
        None => std::path::Path::new(LIMBO).exists(),
    }
}

/// What a command of Limbo's printed: its answer or its error object, or what it says on stderr when there is neither (it has no
/// object when it can't reach Limbo, or doesn't know the command).
fn printed(out: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&out.stdout);
    if !text.trim().is_empty() {
        return text.into_owned();
    }
    let text = String::from_utf8_lossy(&out.stderr);
    text.strip_prefix("limbo: ").unwrap_or(&text).to_string()
}

/// What happened and what to do when OUT says that the command couldn't reach Limbo (`Get "http://limbo/...": dial unix SOCKET: connect:
/// permission denied`).
fn not_reached(out: &str) -> Option<(&'static str, &'static str)> {
    let why = out.split_once("dial unix ")?.1;
    Some(if why.contains("permission denied") {
        (
            "Only Limbo's users can see this page",
            "To see it without a password, join the limbo-users group with sudo gpasswd -a YOUR-NAME limbo-users, and then sign in again",
        )
    } else {
        ("Limbo isn't running", "To check it, run systemctl status limbo")
    })
}

/// What Limbo prints for a question; None when it does not start. (A made-up system answers itself.)
fn ask(limbo: &str, args: &[&str]) -> Option<String> {
    if let Some(f) = crate::fixture::get() {
        return f.answer(LIMBO, args);
    }
    let out = Command::new(limbo).args(args).stdin(Stdio::null()).output().ok()?;
    Some(printed(&out))
}

/// `answer`, and what Limbo said of a change to a guest (`limbo instance VERB NAME`): the guest and its sentence.
fn change(p: &Programs, args: &[String], root: bool, stdin: Option<String>) -> Result<Option<(String, String)>, String> {
    let out = answer(p, args, root, stdin)?;
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    let note = v["note"].as_str().filter(|n| !n.is_empty());
    Ok(match (args, note) {
        ([what, _, name, ..], Some(note)) if what == "instance" => Some((name.clone(), note.to_string())),
        _ => None,
    })
}

const NO_PASSWORD: &str = "Nothing was changed. This needs an administrator.";

/// A license's key: `pkexec limbo license reveal ID` (Limbo writes down that it was asked for, never the key).
fn reveal(p: &Programs, id: &str) -> Result<String, String> {
    let out = answer(p, &["license".into(), "reveal".into(), id.into()], true, None).map_err(|e| {
        if e == NO_PASSWORD {
            "The key wasn't shown. This needs an administrator.".into()
        } else {
            e
        }
    })?;
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    v["key"].as_str().map(String::from).ok_or("Limbo didn't return the key".into())
}

/// Runs `limbo ARGS --json` as the person, and through pkexec when Limbo asks for the password (or `root` says it must). What it
/// answered.
fn answer(p: &Programs, args: &[String], root: bool, stdin: Option<String>) -> Result<String, String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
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
            c.spawn().map_err(|_| if pk { "pkexec isn't available".to_string() } else { "Limbo isn't installed".to_string() })?;
        if let (Some(text), Some(mut w)) = (&stdin, child.stdin.take()) {
            let _ = w.write_all(text.as_bytes());
        }
        let o = child.wait_with_output().map_err(|e| e.to_string())?;
        if o.status.success() {
            return Ok(String::from_utf8_lossy(&o.stdout).into_owned());
        }
        if pk && matches!(o.status.code(), Some(126) | Some(127)) {
            return Err(NO_PASSWORD.into());
        }
        Err(printed(&o))
    };
    match go(root) {
        Ok(out) => Ok(out),
        Err(out) if !root && wants_password(&out) => go(true).map_err(|e| why(&e)),
        Err(out) => Err(why(&out)),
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
    if crate::fixture::get().is_some() {
        return Err("No report: a made-up system (a fixture)".into());
    }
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
    let o = Command::new("pkexec").args(&args).stdin(Stdio::null()).output().map_err(|_| "pkexec isn't available".to_string())?;
    if !o.status.success() {
        if matches!(o.status.code(), Some(126) | Some(127)) {
            return Err("The report wasn't created. This needs an administrator.".into());
        }
        return Err(format!("Couldn't create the report: {}", printed(&o).lines().next().unwrap_or("Limbo isn't responding")));
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).ok_or("Couldn't find your home folder")?;
    let date =
        Command::new("date").arg("+%Y-%m-%d").output().map(|d| String::from_utf8_lossy(&d.stdout).trim().to_string()).unwrap_or_default();
    let path = report_path(&home, &date, &|p| p.exists());
    std::fs::write(&path, &o.stdout).map_err(|e| format!("Couldn't save the report: {e}"))?;
    let _ = Command::new("xdg-open").arg(&path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    Ok(path)
}

/// What to show of OUT, with which a command of Limbo's failed.
fn why(out: &str) -> String {
    match parse(out) {
        Some(Shown::Error(_, said)) => said,
        _ => match not_reached(out) {
            Some((happened, _)) => happened.into(),
            None => out.lines().next().map_or("Limbo isn't responding".into(), sentence),
        },
    }
}

impl Panel {
    pub fn new(ctx: &egui::Context) -> Panel {
        Panel::with(ctx, Programs::default())
    }

    fn with(ctx: &egui::Context, programs: Programs) -> Panel {
        let (tx, rx) = channel();
        let mut p = Panel {
            tx,
            rx,
            shown: None,
            busy: false,
            status: String::new(),
            note: None,
            loaded: None,
            lic_name: String::new(),
            lic_key: String::new(),
            adding: false,
            key: None,
            armed: None,
            lic_confirm: None,
            programs,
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
        let (tx, ctx, limbo) = (self.tx.clone(), ctx.clone(), self.programs.limbo.clone());
        std::thread::spawn(move || {
            let out = ask(&limbo, &["settings", "show", "--json"]).unwrap_or_default();
            // no JSON: it can't be reached, or is a Limbo from before this page (it has no `settings show`)
            let shown = parse(&out).unwrap_or_else(|| Shown::Error(if not_reached(&out).is_some() { "away" } else { "old" }.into(), out));
            let _ = tx.send(Msg::Shown(Some(shown)));
            ctx.request_repaint();
        });
    }

    /// A guest's snapshots (LIM-21: `limbo instance snapshots NAME --json`, as the person: listing needs no password).
    fn load_snaps(&mut self, ctx: &egui::Context, name: String) {
        self.snaps = Some((name.clone(), None));
        let (tx, ctx, limbo) = (self.tx.clone(), ctx.clone(), self.programs.limbo.clone());
        std::thread::spawn(move || {
            let r = ask(&limbo, &["instance", "snapshots", &name, "--json"])
                .ok_or("Limbo isn't installed".to_string())
                .and_then(|out| parse_snaps(&out).ok_or_else(|| why(&out)));
            let _ = tx.send(Msg::Snaps(name, r));
            ctx.request_repaint();
        });
    }

    fn act(&mut self, ctx: &egui::Context, args: Vec<String>, root: bool, stdin: Option<String>) {
        self.busy = true;
        self.status.clear();
        self.note = None;
        let (tx, ctx, p) = (self.tx.clone(), ctx.clone(), self.programs.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Done(change(&p, &args, root, stdin)));
            ctx.request_repaint();
        });
    }

    /// Asks for a license's key. One that comes after the page was left goes nowhere.
    fn show_key(&mut self, ctx: &egui::Context, id: String) {
        self.busy = true;
        self.status.clear();
        let (tx, ctx, p) = (self.tx.clone(), ctx.clone(), self.programs.clone());
        std::thread::spawn(move || {
            let r = reveal(&p, &id);
            let _ = tx.send(Msg::Key(id, r));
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
                    match r {
                        Ok(note) => self.note = note,
                        Err(e) => self.status = e,
                    }
                    self.load(ctx);
                    if let Some(name) = self.snaps.as_ref().map(|(n, _)| n.clone()) {
                        self.load_snaps(ctx, name);
                    }
                }
                Msg::Key(id, r) => {
                    self.busy = false;
                    match r {
                        Ok(key) => self.key = Some((id, key)),
                        Err(e) => self.status = e,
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
            ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, "Loading…", None, |_| {}));
            return;
        };
        let (status, instances, licenses) = match shown {
            Shown::Ready { status, instances, licenses } => (status, instances, licenses),
            Shown::Error(code, said) => {
                let (title, sub) = match (code.as_str(), not_reached(&said)) {
                    ("old", _) => {
                        ("This version of Limbo is too old for this page", "Update Limbo (limbo-git) to see its guests and usage here")
                    }
                    ("away", Some(words)) => words,
                    _ => ("Limbo isn't responding", said.as_str()),
                };
                ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, title, Some(sub), |_| {}));
                return;
            }
        };
        let mut job: Option<(Vec<String>, bool, Option<String>)> = None;
        let mut open_snaps: Option<String> = None;
        let mut show_key: Option<String> = None;
        ui::group(ui, pal, Some("Now"), |ui| {
            ui::row(ui, pal, true, "Limbo", Some(&format!("Version {}", status.version)), |ui| {
                ui.label("Running");
            });
            ui::row(
                ui,
                pal,
                false,
                "Hardware virtualization (KVM)",
                Some(if status.kvm { "Guests run at full speed" } else { "Not available. Turn on VT-x or AMD-V in the firmware setup." }),
                |ui| {
                    ui.label(if status.kvm { "Available" } else { "Off" });
                },
            );
            let sub =
                format!("Base images {} · guest changes {} · evidence {}", size(status.images), size(status.guests), size(status.evidence));
            ui::row(ui, pal, false, "Space used", Some(&sub), |ui| {
                ui.label(size(status.total));
            });
        });
        ui.add_space(8.0);
        ui::group(ui, pal, None, |ui| {
            let mut ask = status.ask_password;
            ui::row(
                ui,
                pal,
                true,
                "Ask for my password to change Limbo",
                Some(
                    "When this is off, you can start, stop, and change your own guests without it. Quarantine decisions and anything \
                     Heimdall restricted always ask for it.",
                ),
                |ui| {
                    if ui.add_enabled_ui(!self.busy, |ui| ui::switch(ui, pal, &mut ask)).inner.changed() {
                        job = Some((vec!["settings".into(), "password".into(), if ask { "on" } else { "off" }.into()], true, None));
                    }
                },
            );
            // a new guest's processors and memory when its description names none (YGG-139), root's: with the password
            let (mut cpus, mut mem) = self.defaults.unwrap_or((status.default_cpus, status.default_memory_mb));
            let sub = "Used when a guest's description doesn't set them. 0 means Limbo's own default: 2 processors, 4096 MB";
            ui::row(ui, pal, false, "Defaults for new guests", Some(sub), |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.add(egui::DragValue::new(&mut cpus).range(0..=64).suffix(" processors"))
                        .accessible_name("Processors of a new guest");
                    ui.add(egui::DragValue::new(&mut mem).range(0..=1 << 20).speed(64).suffix(" MB"))
                        .accessible_name("Memory of a new guest");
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
                None => "What the guests did and every hold from the last seven days, in plain language (Markdown), for you or someone \
                         helping you"
                    .to_string(),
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
            if status.libvirt_silent {
                let sub = "There's no way to tell which guests are running, and none can be started or stopped. Run systemctl status \
                     libvirtd to check it.";
                ui::row(ui, pal, true, "libvirt isn't responding", Some(sub), |_| {});
            }
            if mine.is_empty() {
                ui::row(
                    ui,
                    pal,
                    !status.libvirt_silent,
                    "You don't have any guests yet",
                    Some("An administrator can add one with sudo limbo instance add MANIFEST"),
                    |_| {},
                );
            }
            for (n, i) in mine.iter().enumerate() {
                ui::row(ui, pal, n == 0 && !status.libvirt_silent, &i.name, Some(&describe(i)), |ui| {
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
                                (
                                    "internet-only",
                                    "Internet only",
                                    "The internet, but never your computer, your home network, or other guests",
                                ),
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
                        .on_hover_text("What it can connect to from its next start. You'll be asked for your password.");
                    if i.running {
                        if ui::quiet_if(ui, pal, "Stop", can).clicked() {
                            job = Some((vec!["instance".into(), "stop".into(), i.name.clone()], false, None));
                        }
                    } else if !i.unknown() {
                        if ui::quiet_if(ui, pal, "Start", can).clicked() {
                            job = Some((vec!["instance".into(), "start".into(), i.name.clone()], false, None));
                        }
                        // (one that has no network anyway starts without it)
                        let has_network = !["", "none"].contains(&i.network.as_str());
                        if can && (has_network || i.own_bytes > 0) {
                            ui::menu(ui, &format!("More for {}", i.name), RichText::new("More…"), |ui| {
                                // this once; what it may reach at its other starts stays as it is set
                                let hint = "It can't connect to anything this time, not even your computer. You usually don't need a \
                                            password.";
                                if has_network && ui.button("Start without network").on_hover_text(hint).clicked() {
                                    let args = ["instance", "start", &i.name, "--no-network"].map(String::from).to_vec();
                                    job = Some((args, false, None));
                                    ui.close();
                                }
                                if i.own_bytes > 0 {
                                    let hint = "Save the guest as it is now so you can go back to it later";
                                    if ui.button("Snapshots…").on_hover_text(hint).clicked() {
                                        open_snaps = Some(i.name.clone());
                                        ui.close();
                                    }
                                    if ui.button("Free space…").clicked() {
                                        self.free_confirm = Some(i.name.clone());
                                        ui.close();
                                    }
                                }
                            });
                        }
                    }
                });
                if let Some((_, note)) = self.note.as_ref().filter(|(name, _)| *name == i.name) {
                    egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 12, top: 0, bottom: 8 }).show(ui, |ui| {
                        let said = ui.add(egui::Label::new(RichText::new(note).size(13.0)).wrap());
                        ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
                    });
                }
                let listed = i.network == "allowlist";
                if listed || self.allow_for.as_deref() == Some(i.name.as_str()) {
                    let editable = !self.busy && !i.held;
                    for (k, e) in i.allow.iter().enumerate() {
                        ui::line(ui, |ui| {
                            ui.add_space(24.0);
                            ui.label(RichText::new(format!("{}  ·  {} port {}", e.addr, e.proto, e.port)).size(13.0));
                            let only = i.allow.len() == 1;
                            let r = ui.add_enabled(editable && !only, egui::Button::new("Remove")).on_disabled_hover_text(if only {
                                "A guest with listed addresses needs at least one. Choose No network instead."
                            } else {
                                "Not available right now"
                            });
                            if r.clicked() {
                                let mut rest = i.allow.clone();
                                rest.remove(k);
                                job = Some((allow_args(&i.name, &rest), true, None));
                            }
                        });
                    }
                    ui::line(ui, |ui| {
                        ui.add_space(24.0);
                        let text = self.allow_text.entry(i.name.clone()).or_default();
                        ui::field(ui, pal, text, "1.1.1.1:udp:53", 240.0, false)
                            .accessible_name(format!("Addresses {} can connect to", i.name));
                        let label = if listed { "Add address" } else { "Use listed addresses" };
                        if ui.add_enabled(editable && !text.trim().is_empty(), egui::Button::new(label)).clicked() {
                            match parse_allowed(text) {
                                Ok(a) if listed && i.allow.contains(&a) => self.status = format!("{} is already listed", a.text()),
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
                    .on_hover_text("Applies from its next start. You'll be asked for your password.");
                    ui.add_space(4.0);
                }
            }
        });
        if !others.is_empty() {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Runs and test guests"), |ui| {
                for (n, i) in others.iter().enumerate() {
                    let who = if i.kind == "run" { "A test or analysis run by Sarina or Heimdall" } else { "Started manually" };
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
                    Some("Only needed for apps that require a real Windows guest. Wine never needs one."),
                    |_| {},
                );
            }
            for (n, l) in licenses.iter().enumerate() {
                let key = self.key.as_ref().filter(|(id, _)| *id == l.id).map(|(_, key)| key.clone());
                let shown = key.is_some();
                let key = key.unwrap_or_else(|| l.masked.clone());
                let sub = if l.assigned.is_empty() { key } else { format!("{key} · used by {}", l.assigned.join(", ")) };
                ui::row(ui, pal, n == 0, &l.name, Some(&sub), |ui| {
                    let armed = self.armed.as_ref() == Some(&l.id);
                    let trash = trash_button(ui, pal, &l.name, !self.busy, armed);
                    if trash.clicked() {
                        self.armed = (!armed).then(|| l.id.clone());
                        self.lic_confirm = armed.then(|| (l.id.clone(), l.name.clone()));
                    } else if armed && (trash.clicked_elsewhere() || trash.lost_focus()) {
                        self.armed = None;
                    }
                    let (icon, does) = if shown { (Icon::EyeOff, "Hide") } else { (Icon::Eye, "Show") };
                    if ui::icon_button(ui, pal, icon, &format!("{does} the key of {}", l.name), !self.busy, false).clicked() {
                        self.key = None;
                        show_key = (!shown).then(|| l.id.clone());
                    }
                    // (the person's own Windows guests: Limbo gives a key to no other)
                    let guests: Vec<_> = instances.iter().filter(|i| i.mine && i.kind == "instance" && i.os == "windows").collect();
                    if !guests.is_empty() && !self.busy {
                        ui::menu(ui, &format!("Use {} for", l.name), RichText::new("Use for…"), |ui| {
                            ui.set_max_width((ui.ctx().content_rect().width() - 40.0).min(300.0));
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                            ui.label(RichText::new("Used when Windows is installed in the guest").size(12.0).color(pal.dim));
                            for g in guests {
                                let mut on = l.assigned.contains(&g.name);
                                if ui::tick(ui, pal, &mut on, &g.name).changed() {
                                    let verb = if on { "assign" } else { "unassign" };
                                    job = Some((vec!["license".into(), verb.into(), l.id.clone(), g.name.clone()], false, None));
                                    ui.close();
                                }
                            }
                        });
                    }
                });
            }
            ui::row(
                ui,
                pal,
                false,
                "Add a license",
                Some("Only an administrator can read it. It's shown masked and never logged or given to Sarina or Heimdall."),
                |ui| {
                    if ui::quiet(ui, pal, if self.adding { "Cancel" } else { "Add…" }).clicked() {
                        self.adding = !self.adding;
                        self.lic_key.clear();
                    }
                },
            );
            if self.adding {
                ui::line(ui, |ui| {
                    ui.add_space(12.0);
                    ui::field(ui, pal, &mut self.lic_name, "Name, such as Windows 11 Pro", 220.0, false).accessible_name("Name");
                    ui::field(ui, pal, &mut self.lic_key, "XXXXX-XXXXX-XXXXX-XXXXX-XXXXX", 300.0, true).accessible_name("License key");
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
        ui.label(
            RichText::new(
                "Held guests and quarantined files are on Heimdall's page (Settings > Security). You'll be asked for your password when a \
                 change needs it.",
            )
            .size(11.5)
            .color(pal.dim),
        );
        if let Some(name) = self.free_confirm.clone() {
            let mut answer = None;
            let escaped = ui::dialog(format!("Free up space in {name}?")).show(ctx, |ui| {
                ui.label("Everything that changed inside this guest since it was created will be deleted. It will start again as new.");
                answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), smallwin::dangerous("Free space", true)]);
            });
            if answer == Some(true) {
                job = Some((vec!["instance".into(), "free-space".into(), name, "--yes".into()], false, None));
            }
            if answer.is_some() || escaped {
                self.free_confirm = None;
            }
        }
        if let Some((id, name)) = self.lic_confirm.clone() {
            let mut answer = None;
            let escaped = ui::dialog(format!("Remove {name}?")).show(ctx, |ui| {
                ui.label(
                    "Limbo will delete this key. Copies of Windows that are already installed keep it. You'll be asked for your password.",
                );
                answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), smallwin::dangerous("Remove", true)]);
            });
            if answer == Some(true) {
                job = Some((vec!["license".into(), "remove".into(), id], true, None));
            }
            if answer.is_some() || escaped {
                self.lic_confirm = None;
            }
        }
        if let Some(id) = show_key {
            self.show_key(ctx, id);
        }
        if let Some(name) = open_snaps {
            self.load_snaps(ctx, name);
        }
        if let Some(a) = self.snapshots_window(ctx, pal) {
            job = Some((a, false, None));
        }
        if let Some((args, root, stdin)) = job {
            self.act(ctx, args, root, stdin);
        }
    }

    /// The snapshots window: the list, oldest first, each with Go back and Forget (both asked first), and Take a snapshot
    /// now. The command to run, if one was chosen.
    fn snapshots_window(&mut self, ctx: &egui::Context, pal: &Palette) -> Option<Vec<String>> {
        let (name, list) = self.snaps.clone()?;
        let s = |x: &[&str]| x.iter().map(|a| a.to_string()).collect::<Vec<String>>();
        let mut run = None;
        let mut close = false;
        let escaped = ui::dialog(format!("Snapshots of {name}")).width(420.0).show(ctx, |ui| {
            ui.label("A snapshot saves this guest's disk as it is now. Going back to one deletes everything that changed since.");
            ui.add_space(6.0);
            let (mut ready, mut full) = (false, false);
            match &list {
                None => {
                    ui.label("Loading…");
                }
                Some(Err(e)) => {
                    ui.label(e);
                }
                Some(Ok(l)) => {
                    if let Some(kept) = l.before_start {
                        let now = KEPT.iter().position(|(_, n)| *n == kept);
                        ui.label("Keep snapshots from before each start");
                        // (a number set on the command line that is not among these: none is lit)
                        let names = KEPT.map(|(name, _)| name);
                        let picked = ui.add_enabled_ui(!self.busy, |ui| ui::segmented(ui, pal, &names, now.unwrap_or(KEPT.len()))).inner;
                        if let Some(i) = picked.filter(|i| Some(*i) != now) {
                            let n = if i == 0 { "off".to_string() } else { KEPT[i].1.to_string() };
                            run = Some(s(&["instance", "set", &name, "--start-snapshots", &n]));
                        }
                        ui.label(
                            "Only the newest ones are kept, up to the number you choose. Snapshots you take yourself are never removed.",
                        );
                        ui.add_space(6.0);
                    }
                    if l.list.is_empty() {
                        ui.label("No snapshots yet.");
                    }
                    let (auto, own): (Vec<&Snap>, Vec<&Snap>) = l.list.iter().partition(|sn| sn.before_start);
                    let titled = !auto.is_empty();
                    for (title, group) in [("Taken by you", &own), ("Taken before a start", &auto)] {
                        if titled && !group.is_empty() {
                            ui.strong(title);
                        }
                        for sn in group {
                            ui::line(ui, |ui| {
                                ui.label(taken_text(&sn.taken));
                                if ui.add_enabled(!self.busy, egui::Button::new("Go back…")).clicked() {
                                    self.snap_confirm = Some((name.clone(), sn.id.clone(), true));
                                }
                                if ui.add_enabled(!self.busy, egui::Button::new("Delete…")).clicked() {
                                    self.snap_confirm = Some((name.clone(), sn.id.clone(), false));
                                }
                            });
                        }
                    }
                    (ready, full) = (!self.busy, own.len() >= MAX_SNAPSHOTS);
                }
            }
            let hint = if full { "You can keep up to 8. Delete one first." } else { "" };
            let take = smallwin::main("Take a snapshot now", true).on(ready && !full).hint(hint);
            match smallwin::answers(ui, pal, [smallwin::quiet("Close", false), take]) {
                Some(true) => run = Some(s(&["instance", "snapshot", &name])),
                Some(false) => close = true,
                None => {}
            }
        });
        if let Some((guest, id, back)) = self.snap_confirm.clone() {
            let mut answer = None;
            let title = if back { format!("Go back to this snapshot of {guest}?") } else { "Delete this snapshot?".to_string() };
            let escaped = ui::dialog(title).lower(ctx, 40.0).show(ctx, |ui| {
                ui.label(if back {
                    "Everything that changed in the guest since this snapshot will be deleted. The snapshot is kept."
                } else {
                    "The guest stays as it is now, but you won't be able to go back to this point."
                });
                let yes = smallwin::dangerous(if back { "Go back" } else { "Delete" }, true);
                answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), yes]);
            });
            if answer == Some(true) {
                let verb = if back { "restore" } else { "forget-snapshot" };
                run = Some(s(&["instance", verb, &guest, &id, "--yes"]));
            }
            if answer.is_some() || escaped {
                self.snap_confirm = None;
            }
        }
        if close || escaped {
            self.snaps = None;
            self.snap_confirm = None;
        }
        run
    }
}

/// The trash button of a license: red once it is pressed (`armed`), and pressed again it asks.
fn trash_button(ui: &mut egui::Ui, pal: &Palette, name: &str, enabled: bool, armed: bool) -> egui::Response {
    if !armed {
        return ui::icon_button(ui, pal, Icon::Trash, &format!("Remove {name}"), enabled, true);
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let tip = format!("Remove {name}: press again to continue");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tip));
    ui.painter().rect_filled(rect, egui::CornerRadius::same(8), pal.red_fill);
    crate::icons::paint(ui.painter(), rect.shrink(6.0), Icon::Trash, pal.on(pal.red_fill));
    resp.on_hover_text(tip)
}

/// A guest's snapshots as read, or why they could not be.
type SnapList = Result<Snaps, String>;

/// The most snapshots taken by hand that a guest keeps (Limbo's own limit).
const MAX_SNAPSHOTS: usize = 8;

/// The numbers of snapshots taken before a start that can be chosen here (Limbo allows 0 to 5).
const KEPT: [(&str, i64); 4] = [("Off", 0), ("1", 1), ("3", 3), ("5", 5)];

/// What `limbo instance snapshots NAME --json` answers: a guest's snapshots, and how many are kept of those that Limbo takes by itself
/// before each start (LIM-56; None: this Limbo does not take any).
#[derive(Clone, Debug, PartialEq)]
pub struct Snaps {
    pub list: Vec<Snap>,
    pub before_start: Option<i64>,
}

/// One snapshot of a guest's disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Snap {
    pub id: String,
    pub taken: String,
    pub before_start: bool,
}

/// `{"snapshots": [{"id": ..., "taken": ..., "before_start": true}], "start_snapshots": 3}`; None for anything else (an error, an older
/// Limbo).
pub fn parse_snaps(text: &str) -> Option<Snaps> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let snap = |s: &serde_json::Value| {
        let before_start = s["before_start"].as_bool() == Some(true);
        Some(Snap { id: s["id"].as_str()?.to_string(), taken: s["taken"].as_str()?.to_string(), before_start })
    };
    let list = v["snapshots"].as_array()?.iter().map(snap).collect::<Option<_>>()?;
    Some(Snaps { list, before_start: v["start_snapshots"].as_i64() })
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
        let one = Snap { id: "limbo-20261201T120000Z".into(), taken: "2026-12-01T12:00:00Z".into(), before_start: false };
        assert_eq!(l, Snaps { list: vec![one], before_start: None }, "a Limbo without LIM-56");
        let l = parse_snaps(
            r#"{"snapshots":[{"id":"limbo-start-20261201T120000Z","taken":"2026-12-01T12:00:00Z","before_start":true}],"start_snapshots":3}"#,
        );
        assert!(l.is_some_and(|l| l.list[0].before_start && l.before_start == Some(3)));
        assert_eq!(parse_snaps(r#"{"snapshots":[],"start_snapshots":0}"#), Some(Snaps { list: vec![], before_start: Some(0) }));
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
        answer(&p, &allow_args("lab", &list), true, None).unwrap();
        list.remove(0);
        answer(&p, &allow_args("lab", &list), true, None).unwrap();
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
        answer(&p, &defaults_args(4, 8192).unwrap(), true, None).unwrap();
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

    /// The page with two Windows guests and a key, in front of stand-ins for Limbo and pkexec that write down what they are asked.
    struct Rig {
        ctx: egui::Context,
        panel: Option<Panel>,
        dir: std::path::PathBuf,
        pal: Palette,
        /// what a screen reader says by itself in the last frame
        announced: Vec<String>,
    }

    const KEY: &str = "AAAAA-BBBBB-CCCCC-DDDDD-7K2QF";

    impl Rig {
        /// `pkexec` is the body of its script.
        fn new(name: &str, pkexec: &str) -> Rig {
            let dir = std::env::temp_dir().join(format!("settings-limbo-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let guest =
                |name: &str, os: &str, mine: bool| format!(r#"{{"name": "{name}", "kind": "instance", "os": "{os}", "mine": {mine}}}"#);
            let guests = [guest("scanner", "windows", true), guest("lab", "linux", true), guest("theirs", "windows", false)].join(", ");
            let license = r#"{"id": "lic-1", "name": "Windows 11 Pro", "masked": "XXXXX-XXXXX-XXXXX-XXXXX-7K2QF", "assigned": []}"#;
            let shown = format!(r#"{{"status": {{}}, "instances": [{guests}], "licenses": [{license}]}}"#);
            std::fs::write(dir.join("shown"), shown).unwrap();
            let script = |name: &str, body: String| {
                crate::testkit::write_script(&dir.join(name), &body);
                dir.join(name).to_string_lossy().into_owned()
            };
            let d = dir.display();
            let limbo = format!(
                "#!/bin/sh\n[ -e '{d}/away' ] && {{ cat '{d}/away' >&2; exit 1; }}\n\
                 [ \"$1\" = settings ] && exec cat '{d}/shown'\necho \"limbo $*\" >> '{d}/seen'\n\
                 [ -e '{d}/fails' ] && {{ cat '{d}/fails'; exit 1; }}\n\
                 [ \"$2\" = start ] && exec cat '{d}/started'\n\
                 [ \"$2\" = reveal ] && echo '{{\"id\":\"lic-1\",\"key\":\"{KEY}\"}}' || echo '{{}}'\n"
            );
            let programs = Programs {
                limbo: script("limbo", limbo),
                pkexec: script("pkexec", format!("#!/bin/sh\necho pkexec >> '{d}/seen'\n{pkexec}\n")),
            };
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let panel = Some(Panel::with(&ctx, programs));
            let pal = yggdrasil_ui::theme::palette(true);
            let mut r = Rig { ctx, panel, dir, pal, announced: vec![] };
            r.until("the page", |t| t.iter().any(|(t, _)| t == "Windows 11 Pro"));
            r
        }

        /// A frame with these events: the texts drawn, and the controls by the names a screen reader says.
        fn frame(&mut self, events: Vec<egui::Event>) -> (Texts, Texts) {
            let size = egui::vec2(1100.0, 2400.0);
            let input =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() };
            let (ctx, panel, pal) = (self.ctx.clone(), self.panel.as_mut().unwrap(), &self.pal);
            let out = ctx.run_ui(input, |ui| panel.show(ui, pal, &ui.ctx().clone()));
            let mut texts = vec![];
            fn walk(s: &egui::Shape, out: &mut Texts) {
                match s {
                    egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|s| walk(&s.shape, &mut texts));
            let update = out.platform_output.accesskit_update.clone().unwrap();
            out.drop_without_applying_deltas();
            let live = |n: &egui::accesskit::Node| (n.live() == Some(egui::accesskit::Live::Polite)).then(|| n.value().map(String::from));
            self.announced = update.nodes.iter().filter_map(|(_, n)| live(n)?).collect();
            let spoken = update.nodes.iter().filter_map(|(_, n)| {
                let b = n.bounds()?;
                let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                Some((n.label()?.to_string(), rect))
            });
            (texts, spoken.collect())
        }

        fn until(&mut self, what: &str, done: impl Fn(&Texts) -> bool) {
            let start = Instant::now();
            loop {
                let (texts, _) = self.frame(vec![]);
                if done(&texts) && !self.panel.as_ref().unwrap().busy {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "waited too long for {what}: {texts:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn has(&mut self, words: &str) -> bool {
            self.frame(vec![]);
            self.frame(vec![]).0.iter().any(|(t, _)| t.contains(words))
        }

        fn click_at(&mut self, at: egui::Pos2) {
            for events in ui::headless::click(at) {
                self.frame(events);
            }
        }

        /// A click on the last control with this name (a question's button is drawn after the page's).
        fn click(&mut self, name: &str) {
            self.frame(vec![]);
            let (_, spoken) = self.frame(vec![]);
            let at = spoken.iter().rfind(|(n, _)| n == name).unwrap_or_else(|| panic!("{name:?} is not there: {spoken:?}")).1.center();
            self.click_at(at);
        }

        fn seen(&self) -> String {
            std::fs::read_to_string(self.dir.join("seen")).unwrap_or_default()
        }
    }

    /// Escape is for the question over the list first, then for the list.
    #[test]
    fn escape_closes_one_window_after_the_other() {
        let mut r = Rig::new("escape", YES);
        let p = r.panel.as_mut().unwrap();
        p.snaps = Some(("lab".into(), Some(Ok(Snaps { list: vec![], before_start: None }))));
        p.snap_confirm = Some(("lab".into(), "limbo-20261201T120000Z".into(), true));
        assert!(r.has("No snapshots yet.") && r.has("Go back to this snapshot of lab?"));
        let escape =
            egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        r.frame(vec![escape.clone()]);
        assert!(!r.has("Go back to this snapshot of lab?") && r.has("No snapshots yet."));
        r.frame(vec![escape]);
        assert!(!r.has("No snapshots yet."));
        assert!(!r.dir.join("seen").exists(), "nothing is asked of Limbo");
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    type Texts = Vec<(String, egui::Rect)>;

    const YES: &str = "exec \"$@\"";

    /// YGG-418: the eye asks for the password and shows the key, a second click hides it, and the page forgets it when it is left.
    #[test]
    fn the_eye_shows_a_key_and_hides_it() {
        let mut r = Rig::new("eye", YES);
        assert!(r.has("XXXXX-7K2QF") && !r.has(KEY));
        r.click("Show the key of Windows 11 Pro");
        r.until("the key", |t| t.iter().any(|(t, _)| t.contains(KEY)));
        assert_eq!(r.seen(), "pkexec\nlimbo license reveal lic-1 --json\n");
        r.click("Hide the key of Windows 11 Pro");
        assert!(r.has("XXXXX-7K2QF") && !r.has(KEY));
        assert!(r.panel.as_ref().unwrap().key.is_none(), "it is kept nowhere");
        // the page is left with a key shown, and with one on its way: main.rs drops the panel
        r.click("Show the key of Windows 11 Pro");
        r.until("the key", |t| t.iter().any(|(t, _)| t.contains(KEY)));
        let programs = r.panel.take().unwrap().programs;
        r.panel = Some(Panel::with(&r.ctx, programs));
        r.until("the page again", |t| t.iter().any(|(t, _)| t == "Windows 11 Pro"));
        assert!(!r.has(KEY));
    }

    #[test]
    fn without_the_password_no_key_is_shown() {
        let mut r = Rig::new("refused", "exit 126");
        r.click("Show the key of Windows 11 Pro");
        r.until("why", |t| t.iter().any(|(t, _)| t == "The key wasn't shown. This needs an administrator."));
        assert!(!r.has(KEY));
        assert_eq!(r.seen(), "pkexec\n");
    }

    /// YGG-688: while libvirt does not answer, the page says that, calls no guest stopped, and offers nothing that would be refused. Once
    /// it answers again, all of it is back.
    #[test]
    fn a_guest_nobody_knows_of_is_not_called_stopped() {
        let mut r = Rig::new("unknown", YES);
        let buttons = |r: &mut Rig| {
            r.frame(vec![]);
            let named = |n: &String| ["Start", "Stop", "Free space…", "Snapshots…"].contains(&n.as_str());
            r.frame(vec![]).1.into_iter().map(|(n, _)| n).filter(named).collect::<Vec<_>>()
        };
        assert!(!r.has("libvirt isn't responding") && r.has("· stopped ·"));
        assert_eq!(buttons(&mut r), ["Start"; 3]);
        let known = std::fs::read_to_string(r.dir.join("shown")).unwrap();
        let guest = r#""kind": "instance", "state": "unknown", "running": false, "disk": {"own_bytes": 52428800}"#;
        let unknown = known.replace(r#""kind": "instance""#, guest).replace(r#""status": {}"#, r#""status": {"libvirt_answers": false}"#);
        for (shown, silent) in [(&unknown, true), (&known, false)] {
            std::fs::write(r.dir.join("shown"), shown).unwrap();
            let programs = r.panel.take().unwrap().programs;
            r.panel = Some(Panel::with(&r.ctx, programs));
            r.until("the page again", |t| t.iter().any(|(t, _)| t == "Windows 11 Pro"));
            assert_eq!(r.has("libvirt isn't responding"), silent);
            assert_eq!((r.has("· status unknown ·"), r.has("· stopped ·")), (silent, !silent));
            assert_eq!(buttons(&mut r).len(), if silent { 0 } else { 3 });
        }
    }

    /// YGG-241: a guest with a network can be started without it for once, without the password; one that has none anyway cannot. While it
    /// runs so, its line says that, and what it gets next time.
    #[test]
    fn a_guest_starts_without_network_for_once() {
        let mut r = Rig::new("offline", "exit 126");
        let known = std::fs::read_to_string(r.dir.join("shown")).unwrap();
        let again = |r: &mut Rig, lab: &str| {
            let shown = known.replace(r#""name": "lab""#, &format!(r#""name": "lab", {lab}"#));
            std::fs::write(r.dir.join("shown"), shown).unwrap();
            let programs = r.panel.take().unwrap().programs;
            r.panel = Some(Panel::with(&r.ctx, programs));
            r.until("the page again", |t| t.iter().any(|(t, _)| t == "Windows 11 Pro"));
            r.frame(vec![]);
            r.frame(vec![]).1.iter().filter(|(n, _)| n == "More for lab").count()
        };
        assert_eq!(again(&mut r, r#""network": "none""#), 0);
        assert_eq!(again(&mut r, r#""network": "internet-only""#), 1);
        r.click("More for lab");
        r.click("Start without network");
        r.until("the answer", |_| true);
        assert_eq!(r.seen(), "limbo instance start lab --no-network --json\n", "and pkexec is not asked");
        assert_eq!(again(&mut r, r#""network": "internet-only", "running": true, "started_network": "none""#), 0);
        assert!(r.has("· no network this time (next start: internet only) ·"));
    }

    /// YGG-582: what Limbo says of a start stands under that guest, a screen reader says it, and the next change takes it away.
    #[test]
    fn what_limbo_says_of_a_guest_stands_under_it_until_the_next_change() {
        let mut r = Rig::new("note", YES);
        let note = "No key was pressed for the Windows CD, because the installation was already started once and the guest's disk isn't empty \
                    anymore. The guest starts from its disk. If the installation was interrupted, free up the guest's space before you start it \
                    again: limbo instance stop scanner; limbo instance free-space scanner";
        std::fs::write(r.dir.join("started"), serde_json::json!({"name": "scanner", "running": true, "note": note}).to_string()).unwrap();
        // the topmost Start button is the first guest's
        r.frame(vec![]);
        let starts = r.frame(vec![]).1.into_iter().filter(|(n, _)| n == "Start").map(|(_, at)| at.center());
        let start = starts.min_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
        r.click_at(start);
        r.until("the note", |t| t.iter().any(|(t, _)| t == note));
        assert_eq!(r.seen(), "limbo instance start scanner --json\n");
        let (texts, _) = r.frame(vec![]);
        let at = |words: &str| texts.iter().find(|(t, _)| t == words).unwrap_or_else(|| panic!("{words}: {texts:?}")).1;
        assert!(at("scanner").bottom() < at(note).top() && at(note).bottom() < at("lab").top(), "between its guest and the next");
        assert!(at(note).right() < 1100.0, "the whole sentence can be read");
        assert_eq!(r.announced, [note]);
        std::fs::write(r.dir.join("started"), "{}").unwrap();
        r.click_at(start);
        r.until("the answer", |_| true);
        assert!(!r.has(note));
        assert_eq!(r.seen().lines().count(), 2);
    }

    /// YGG-418: the first click only turns the trash button red, the second asks, and only the answer removes the key.
    #[test]
    fn one_click_never_removes_a_key() {
        let mut r = Rig::new("trash", YES);
        let (first, second) = ("Remove Windows 11 Pro", "Remove Windows 11 Pro: press again to continue");
        r.click(first);
        assert!(!r.has("Remove Windows 11 Pro?"), "no question yet");
        // a click anywhere else puts the button back, so the next one is a first click again
        r.click_at(egui::pos2(1090.0, 2390.0));
        r.click(first);
        assert!(!r.has("Remove Windows 11 Pro?"));
        r.click(second);
        assert!(r.has("Remove Windows 11 Pro?"));
        r.click("Cancel");
        assert!(!r.has("Remove Windows 11 Pro?"));
        assert_eq!(r.seen(), "", "nothing was asked of Limbo so far");
        r.click(first);
        r.click(second);
        r.click("Remove");
        r.until("the answer", |_| true);
        assert_eq!(r.seen(), "pkexec\nlimbo license remove lic-1 --json\n");
    }

    /// A key is given to one's own Windows guests only, as the person (Limbo asks for the password when it is set to).
    #[test]
    fn a_key_goes_to_a_windows_guest_of_ones_own() {
        let mut r = Rig::new("use", YES);
        r.click("Use Windows 11 Pro for");
        let (_, spoken) = r.frame(vec![]);
        let offered = |name: &str| spoken.iter().any(|(n, _)| n == name);
        assert!(offered("scanner") && !offered("theirs"), "{spoken:?}");
        r.click("scanner");
        r.until("the answer", |_| true);
        assert_eq!(r.seen(), "limbo license assign lic-1 scanner --json\n");
    }

    #[test]
    fn errors_and_the_password() {
        let e = r#"{"error": "password_required: changing Limbo needs your password. Run the same command with sudo or pkexec", "code": "password_required",
            "message": "changing Limbo needs your password", "remedy": "run the same command with sudo or pkexec"}"#;
        assert!(wants_password(e));
        assert!(!wants_password(r#"{"error": "x", "code": "not_owner"}"#));
        assert!(!wants_password("not json"));
        let shown = "Changing Limbo needs your password\nRun the same command with sudo or pkexec";
        assert_eq!(parse(e), Some(Shown::Error("password_required".into(), shown.into())));
    }

    /// YGG-861: nobody reads Limbo's code, and what to do is a line of its own, as it can end in a command.
    #[test]
    fn an_error_says_what_happened_and_what_to_do() {
        for (answer, shown) in [
            (
                r#"{"code":"out_of_range","error":"out_of_range: the number of processors is out of range (your computer has 16). Choose 1 to 16",
                    "message":"the number of processors is out of range (your computer has 16)","remedy":"choose 1 to 16"}"#,
                "The number of processors is out of range (your computer has 16)\nChoose 1 to 16",
            ),
            (
                r#"{"code":"start_failed","error":"start_failed: no. Yes. Run limbo doctor","message":"couldn't start \"lab\": no room. Free some",
                    "remedy":"run limbo doctor"}"#,
                "Couldn't start \"lab\": no room. Free some.\nRun limbo doctor",
            ),
            (r#"{"code":"internal","error":"couldn't read the stored licenses"}"#, "Couldn't read the stored licenses"),
            (
                r#"{"code":"not_owner","error":"not_owner: this guest is somebody else's","message":"","remedy":""}"#,
                "This guest is somebody else's",
            ),
            (r#"{"code":"x","error":"x: y","message":"only this"}"#, "Only this"),
            (r#"{"error":"école: no"}"#, "École: no"),
            (
                r#"{"code":"start_failed","error":"start_failed: no","message":"no KVM. Check the kvm modules.","remedy":"run limbo doctor"}"#,
                "No KVM. Check the kvm modules.\nRun limbo doctor",
            ),
            (r#"{"code":"internal","error":"qemu-img snapshot: no space left"}"#, "qemu-img snapshot: no space left"),
            ("unknown command\nmore", "Unknown command"),
            (r#"Post "http://limbo/v1/x": dial unix /run/limbo/user.sock: connect: connection refused (is ...)"#, "Limbo isn't running"),
            ("", "Limbo isn't responding"),
        ] {
            assert_eq!(why(answer), shown);
        }
    }

    /// The same on the page, after a start that failed.
    #[test]
    fn the_page_shows_why_a_start_failed_without_its_code() {
        let mut r = Rig::new("fails", YES);
        let answer = serde_json::json!({
            "code": "start_failed", "error": "start_failed: couldn't start \"lab\": no room. Run limbo doctor",
            "message": "couldn't start \"lab\": no room", "remedy": "run limbo doctor"
        });
        std::fs::write(r.dir.join("fails"), answer.to_string()).unwrap();
        let (_, spoken) = r.frame(vec![]);
        let start = spoken.into_iter().find(|(n, _)| n == "Start").unwrap().1.center();
        r.click_at(start);
        r.until("the reason", |t| t.iter().any(|(t, _)| t == "Couldn't start \"lab\": no room\nRun limbo doctor"));
        assert!(!r.frame(vec![]).0.iter().any(|(t, _)| t.contains("start_failed")));
    }

    /// Limbo's command answers with no JSON when it can't reach Limbo: the page called that a version that is too old.
    #[test]
    fn the_page_says_why_limbo_cannot_be_reached() {
        let mut r = Rig::new("away", YES);
        for (said, title, sub) in [
            (
                "limbo: Get \"http://limbo/v1/status\": dial unix /run/limbo/user.sock: connect: no such file or directory (is Limbo running, and \
                 are you in the limbo-users group?)\n",
                "Limbo isn't running",
                "To check it, run systemctl status limbo",
            ),
            (
                "limbo: Get \"http://limbo/v1/status\": dial unix /run/limbo/user.sock: connect: permission denied (is Limbo running, and are \
                 you in the limbo-users group?)\n",
                "Only Limbo's users can see this page",
                "To see it without a password, join the limbo-users group with sudo gpasswd -a YOUR-NAME limbo-users, and then sign in again",
            ),
            (
                "limbo: unknown command \"settings\"\n",
                "This version of Limbo is too old for this page",
                "Update Limbo (limbo-git) to see its guests and usage here",
            ),
        ] {
            std::fs::write(r.dir.join("away"), said).unwrap();
            let ctx = r.ctx.clone();
            r.panel.as_mut().unwrap().load(&ctx);
            r.until(title, |t| [title, sub].iter().all(|words| t.iter().any(|(t, _)| t == words)));
        }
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
        assert_eq!(size(21474836480), "20.0 GB");
        assert_eq!(size(52428800), "50.0 MB");
        assert_eq!(size(4096), "4.0 KB");
        assert_eq!(size(-1), "0 B");
        assert_eq!(memory(4096), "4 GB");
        assert_eq!(memory(1536), "1.5 GB");
        assert_eq!(memory(512), "512 MB");
    }
}
