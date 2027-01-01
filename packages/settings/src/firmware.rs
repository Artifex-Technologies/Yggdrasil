//! Settings > General > Software Update > Firmware: firmware for the BIOS, Thunderbolt, docks, fingerprint readers, SSDs and
//! other devices, through fwupd (its `fwupdmgr`), from the Linux Vendor Firmware Service (LVFS), where the makers publish it.
//!
//! - **Reading** is `fwupdmgr get-updates --json` and `fwupdmgr get-remotes --json`: what fwupd already knows, on this
//!   computer; neither contacts LVFS, neither needs a password. Read when the page opens and after a refresh or an update;
//!   nothing is read on a timer.
//! - **Refresh** is `fwupdmgr refresh`: it downloads the list of firmware from LVFS (fwupd.org), and only when it is pressed.
//!   A list fetched within the last day is not fetched again (fwupd's own rule; it says so, and so does the page).
//! - **Update** is `fwupdmgr update --no-reboot-check --no-metadata-check DEVICE-ID`, after the page asked: it never restarts the
//!   computer and never fetches the list by itself. fwupd asks polkit itself (its own actions): an active local user may install
//!   firmware LVFS signed without a password (`org.freedesktop.fwupd.update-internal-trusted`, `update-hotplug-trusted`: yes);
//!   anything else asks for an administrator's password through the desktop's password box. Run without a terminal, fwupdmgr
//!   asks nothing and writes its progress to its error output ("Downloading…: 45.0%"), which the page shows as it comes.
//! - **Not installed** (no /usr/bin/fwupdmgr): one line that points to the operating system's component in Agora, with Install
//!   when the device offers list it for this computer (`/usr/lib/yggdrasil/device-offers --install ID`, as Peripherals' Device
//!   software does).
//!
//! A made-up system (fixture) answers from its `run` entries "fwupdmgr get-updates --json" and "fwupdmgr get-remotes --json",
//! counts fwupd as installed when its `tools` name "fwupdmgr", and changes nothing (tests/fixtures/firmware.json).

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui::{self, RichText};
use yggdrasil_conf::size::human_size;
use yggdrasil_ui::theme::Palette;

use crate::{sysupdate, ui};

/// fwupd's command-line client, run as you (fwupd's daemon asks polkit).
pub const FWUPDMGR: &str = "fwupdmgr";
/// Where its package puts it: fwupd is installed when this is there.
const FWUPDMGR_PATH: &str = "/usr/bin/fwupdmgr";
/// The operating system's component and Agora entry that bring fwupd (Labyrinth's `firmware-updates`).
pub const COMPONENT: &str = "firmware-updates";
/// The device offers (packages/device-offers): what this computer's hardware asks for, and installing it.
const OFFERS: &str = "/usr/lib/yggdrasil/device-offers";

/// One release LVFS has for a device, as fwupd gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub version: String,
    /// The firmware's one-line summary ("Firmware for the ... fingerprint reader").
    pub summary: String,
    /// The release notes, as plain paragraphs (a list item starts with "• ").
    pub notes: Vec<String>,
    /// "low", "medium", "high", "critical" or empty.
    pub urgency: String,
    /// The download, in bytes (0: not said).
    pub size: u64,
}

impl Release {
    /// The release notes' summary: their first paragraph (or first item), else the firmware's summary.
    pub fn notes_summary(&self) -> String {
        let first = self.notes.first().map(|n| n.trim_start_matches("• ").to_string()).unwrap_or_default();
        let s = if first.is_empty() { self.summary.clone() } else { first };
        shorten(&s, 220)
    }
}

/// A device fwupd can update (one LVFS has firmware for).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    /// fwupd's device id: 40 hex digits.
    pub id: String,
    pub name: String,
    pub vendor: String,
    /// The firmware on it now.
    pub version: String,
    /// fwupd's flags ("internal", "require-ac", "affects-fde", "needs-reboot", ...).
    pub flags: Vec<String>,
    /// Why it cannot be updated right now ("require-ac-power", "lid-is-closed", "update-pending", ...).
    pub problems: Vec<String>,
    /// Newer firmware, newest first (fwupd installs the first).
    pub releases: Vec<Release>,
}

impl Device {
    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }

    /// Updated already, waiting for the computer to restart to finish.
    pub fn waits_for_restart(&self) -> bool {
        self.has("needs-reboot") || self.has("needs-shutdown") || self.problems.iter().any(|p| p == "update-pending")
    }

    /// What stops an update now, in words (fwupdmgr skips such a device); None when nothing does.
    pub fn blocked(&self) -> Option<String> {
        let words: Vec<String> = self.problems.iter().filter(|p| p.as_str() != "lower-priority").map(|p| problem(p)).collect();
        (!words.is_empty()).then(|| words.join("; "))
    }

    /// What the page says before an update starts.
    pub fn warning(&self) -> String {
        let mut w = vec![];
        if self.has("require-ac") {
            w.push("Keep the charger plugged in until it's finished.".to_string());
        }
        if !self.has("usable-during-update") {
            w.push(format!("{} may not work during the update. Don't unplug it or turn off your computer.", self.name));
        }
        if self.has("affects-fde") {
            w.push("The TPM measures this firmware. If the TPM unlocks your disk, have its recovery key ready.".to_string());
        }
        w.push("Some firmware is installed at the next restart. This page will tell you when that's the case.".to_string());
        w.join(" ")
    }
}

/// A device problem fwupd names (FwupdDeviceProblem), in words.
pub fn problem(p: &str) -> String {
    match p {
        "system-power-too-low" => "The battery is too low. Charge it first",
        "unreachable" => "Not reachable right now",
        "power-too-low" => "Its own battery is too low",
        "update-pending" => "Waiting for a restart to finish an update",
        "require-ac-power" => "Plug in the charger first",
        "lid-is-closed" => "Open the lid first",
        "is-emulated" => "An emulated device",
        "missing-license" => "Needs a license from the manufacturer",
        "system-inhibit" => "The system is blocking updates right now",
        "update-in-progress" => "Already updating",
        "in-use" => "In use right now",
        "display-required" => "Needs a connected screen",
        "insecure-platform" => "Signed with a key that isn't safe",
        "firmware-locked" => "Firmware updates are locked in the firmware setup (BIOS)",
        other => return other.replace('-', " "),
    }
    .to_string()
}

/// What `fwupdmgr get-updates --json` says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    /// Devices with newer firmware, in fwupd's order.
    pub updates: Vec<Device>,
    /// Devices updated already, waiting for a restart.
    pub pending: Vec<Device>,
    /// Devices LVFS knows that have its newest firmware.
    pub current: Vec<String>,
}

fn text(v: &serde_json::Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

fn words(v: &serde_json::Value, k: &str) -> Vec<String> {
    v[k].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// `fwupdmgr get-updates --json`: `{"Devices": [{"Name", "DeviceId", "Vendor", "Version", "Flags", "Problems", "Releases":
/// [{"Version", "Summary", "Description", "Urgency", "Size", ...}]}]}`, every device LVFS has firmware for, with the newer
/// releases where there are any (fwupd 2.x, libfwupd's fwupd_device_add_json and fwupd_release_add_json). An error comes as
/// `{"Error": {"Domain", "Code", "Message"}}`.
pub fn parse_updates(json: &str) -> Result<Listing, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| "Couldn't read the response from fwupd".to_string())?;
    if v["Error"].is_object() {
        let m = text(&v["Error"], "Message");
        return Err(if m.is_empty() { "fwupd couldn't list your devices".into() } else { m });
    }
    let Some(devices) = v["Devices"].as_array() else { return Err("fwupd didn't return a list of devices".into()) };
    let mut out = Listing::default();
    for d in devices {
        let id = text(d, "DeviceId");
        if id.is_empty() {
            continue;
        }
        let releases = d["Releases"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| Release {
                        version: text(r, "Version"),
                        summary: text(r, "Summary"),
                        notes: notes(r["Description"].as_str().unwrap_or("")),
                        urgency: text(r, "Urgency"),
                        size: r["Size"].as_u64().unwrap_or(0),
                    })
                    .filter(|r| !r.version.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let dev = Device {
            name: Some(text(d, "Name")).filter(|n| !n.is_empty()).unwrap_or_else(|| "A device".into()),
            vendor: text(d, "Vendor"),
            version: text(d, "Version"),
            flags: words(d, "Flags"),
            problems: words(d, "Problems"),
            releases,
            id,
        };
        if dev.waits_for_restart() {
            out.pending.push(dev);
        } else if dev.releases.is_empty() {
            out.current.push(dev.name);
        } else {
            out.updates.push(dev);
        }
    }
    Ok(out)
}

/// `fwupdmgr get-remotes --json` (`{"Remotes": [{"Id", "Kind", "Enabled", "Mtime", ...}]}`): when the enabled download
/// remotes' list was last fetched (seconds since 1970, the oldest of them; 0: never), and whether any is enabled at all.
pub fn parse_remotes(json: &str) -> (i64, bool) {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);
    let enabled: Vec<&serde_json::Value> = v["Remotes"]
        .as_array()
        .map(|a| a.iter().filter(|r| r["Enabled"].as_bool() == Some(true) && r["Kind"].as_str() == Some("download")).collect())
        .unwrap_or_default();
    let fetched = enabled.iter().map(|r| r["Mtime"].as_i64().unwrap_or(0)).min().unwrap_or(0);
    (fetched, !enabled.is_empty())
}

/// AppStream's release-notes markup (`<p>`, `<ul>`/`<ol>` with `<li>`, `<em>`, `<code>`) as plain paragraphs; a list item
/// starts with "• ".
pub fn notes(markup: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut item = false;
    let mut rest = markup;
    let flush = |cur: &mut String, item: bool, out: &mut Vec<String>| {
        let t = entities(&cur.split_whitespace().collect::<Vec<_>>().join(" "));
        if !t.is_empty() {
            out.push(if item { format!("• {t}") } else { t });
        }
        cur.clear();
    };
    while let Some(lt) = rest.find('<') {
        cur.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim().to_ascii_lowercase();
        let name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("").to_string();
        if matches!(name.as_str(), "p" | "li" | "ul" | "ol" | "br") {
            flush(&mut cur, item, &mut out);
            item = name == "li" && !tag.starts_with('/');
        }
        rest = &rest[lt + gt + 1..];
    }
    cur.push_str(rest);
    flush(&mut cur, item, &mut out);
    out
}

fn entities(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&")
}

/// At most `max` characters, cut at a word with "…".
fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map(|(a, _)| a).unwrap_or(&cut);
    format!("{}…", cut.trim_end_matches([',', ';', ':', '.']))
}

/// fwupd's device ids are 40 hex digits; nothing else goes on its command line.
pub fn valid_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The arguments for one device's update: never a restart, never a fetch of the list by itself.
pub fn update_args(id: &str) -> Vec<String> {
    ["update", "--no-reboot-check", "--no-metadata-check", id].map(String::from).to_vec()
}

/// The arguments for fetching the list from LVFS.
pub fn refresh_args() -> Vec<String> {
    vec!["refresh".into()]
}

/// A line of fwupdmgr's progress (what it writes without a terminal): "Downloading…: 45.0%" is the status and how far,
/// "Waiting…" a status alone. Anything else is not progress (an error, a note).
pub fn progress(line: &str) -> Option<(String, Option<f32>)> {
    let line = line.trim();
    if let Some((status, pct)) = line.rsplit_once(": ") {
        if let Some(n) = pct.strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()) {
            return Some((status.trim().to_string(), Some(n.clamp(0.0, 100.0))));
        }
    }
    (line.ends_with('…') && !line.contains(": ")).then(|| (line.to_string(), None))
}

/// How a run of fwupdmgr ended: its exit code (None: it could not be started, or was killed) and its last words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Finished {
    pub code: Option<i32>,
    /// The last line it wrote that was not progress (its error, when it failed).
    pub said: String,
}

/// Runs `program` with `args`, its input closed (fwupdmgr then asks nothing); every line of progress is handed to `on_line`
/// as it comes.
pub fn run(program: &str, args: &[String], mut on_line: impl FnMut(&str)) -> Finished {
    let child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return Finished { code: None, said: format!("{program}: {e}") },
    };
    let mut stdout = child.stdout.take();
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let mut said = String::new();
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if progress(&line).is_some() {
                on_line(&line);
            } else if !line.trim().is_empty() {
                said = line.trim().to_string();
            }
        }
    }
    let out = out.join().unwrap_or_default();
    let code = child.wait().ok().and_then(|s| s.code());
    if said.is_empty() {
        said = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    }
    Finished { code, said }
}

/// What the page says when the update of `before` (the device as the page showed it) ended. `after`: the list read again,
/// when it could be. fwupdmgr ends well also when it skipped the device (a problem that came up meanwhile, such as the
/// charger pulled out): the device still on its old version says so.
pub fn update_outcome(before: &Device, f: &Finished, after: Option<&Listing>) -> (String, bool) {
    let name = before.name.as_str();
    let same = |d: &&Device| d.id == before.id || d.name == before.name;
    match f.code {
        Some(0) => {
            if after.is_some_and(|l| l.pending.iter().any(|d| same(&d))) {
                return (format!("Restart your computer to finish updating {name}."), false);
            }
            match after.and_then(|l| l.updates.iter().find(same)).filter(|d| d.version == before.version) {
                Some(d) => (format!("Couldn't update {name}: {}.", d.blocked().unwrap_or_else(|| "fwupd left it unchanged".into())), true),
                None => (format!("The new firmware for {name} is installed."), false),
            }
        }
        Some(2) => (format!("There's nothing to install for {name}. It already has this firmware or is waiting for a restart."), false),
        None if f.said.is_empty() => (format!("Couldn't update {name}: fwupdmgr didn't start."), true),
        _ => (format!("Couldn't update {name}: {}", if f.said.is_empty() { "fwupd didn't give a reason." } else { &f.said }), true),
    }
}

/// What the page says when a refresh ended.
pub fn refresh_outcome(f: &Finished) -> (String, bool) {
    match f.code {
        Some(0) => ("The latest firmware list was downloaded from LVFS.".into(), false),
        Some(2) => ("The list was already downloaded within the last day, so nothing was downloaded now.".into(), false),
        _ => (format!("Couldn't download the list: {}", if f.said.is_empty() { "fwupd didn't give a reason." } else { &f.said }), true),
    }
}

fn installed() -> bool {
    match crate::fixture::get() {
        Some(f) => f.tools.iter().any(|t| t == FWUPDMGR),
        None => std::path::Path::new(FWUPDMGR_PATH).is_file(),
    }
}

/// fwupdmgr's answer to `args` (a fixture's in a made-up system), whatever its exit code: its errors come as JSON too.
fn ask(args: &[&str]) -> Option<String> {
    if let Some(f) = crate::fixture::get() {
        return f.answer(FWUPDMGR, args);
    }
    let out = Command::new(FWUPDMGR).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Everything the page shows, read on this computer (nothing goes to LVFS).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    pub listing: Option<Result<Listing, String>>,
    /// When LVFS's list was last fetched (0: never), and whether a download remote is enabled.
    pub fetched: i64,
    pub remote: bool,
}

pub fn read() -> Known {
    let listing = Some(ask(&["get-updates", "--json"]).map_or_else(|| Err("fwupdmgr didn't respond".into()), |j| parse_updates(&j)));
    let (fetched, remote) = ask(&["get-remotes", "--json"]).map(|j| parse_remotes(&j)).unwrap_or((0, false));
    Known { listing, fetched, remote }
}

/// The device offers' entry that installs the component on this computer, when its hardware asks for it (its id).
fn offer() -> Option<String> {
    let json = crate::sys::run(OFFERS, &["--json"])?;
    crate::peripherals::parse_offers(&json).into_iter().find(|o| o.components.iter().any(|c| c == COMPONENT)).map(|o| o.id)
}

/// What is running.
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Refresh,
    /// A device's update: its id and name.
    Update(String, String),
    Install,
}

enum Msg {
    Read(Known),
    Offer(Option<String>),
    Installed(bool),
    /// A line of progress: the status and how far.
    Progress(String, Option<f32>),
    /// A job ended: what to say (and whether it is an error), and the page read again.
    Done(String, bool, Option<Known>),
}

pub struct State {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub installed: bool,
    pub data: Known,
    /// The device offers' id that installs fwupd here (Install), when there is one.
    pub offer: Option<String>,
    pub job: Option<Job>,
    pub progress: Option<(String, Option<f32>)>,
    /// What the last refresh or update said, and whether it failed.
    pub outcome: Option<(String, bool)>,
    /// A device whose update waits for "Update now".
    pub confirm: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        let (tx, rx) = channel();
        State { tx, rx, installed: false, data: Known::default(), offer: None, job: None, progress: None, outcome: None, confirm: None }
    }
}

impl State {
    /// Reads the page (on a thread of its own): whether fwupd is installed, and what it knows; never while a job runs.
    pub fn open(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            return;
        }
        self.installed = installed();
        self.confirm = None;
        let (tx, c, have) = (self.tx.clone(), ctx.clone(), self.installed);
        std::thread::spawn(move || {
            if have {
                let _ = tx.send(Msg::Read(read()));
            } else {
                let _ = tx.send(Msg::Offer(offer()));
            }
            c.request_repaint();
        });
    }

    /// Takes what the threads sent.
    pub fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Read(r) => self.data = r,
                Msg::Offer(o) => self.offer = o,
                Msg::Installed(i) => self.installed = i,
                Msg::Progress(s, p) => self.progress = Some((s, p)),
                Msg::Done(text, error, r) => {
                    self.job = None;
                    self.progress = None;
                    self.outcome = Some((text, error));
                    if let Some(r) = r {
                        self.data = r;
                    }
                }
            }
        }
    }

    /// The number of updates, once read.
    pub fn count(&self) -> Option<usize> {
        match &self.data.listing {
            Some(Ok(l)) => Some(l.updates.len()),
            _ => None,
        }
    }

    fn start(&mut self, ctx: &egui::Context, job: Job) {
        if self.job.is_some() {
            return;
        }
        self.outcome = None;
        self.confirm = None;
        self.progress = None;
        self.job = Some(job.clone());
        // the device as the page shows it, to tell afterwards whether its firmware changed
        let before = match (&job, &self.data.listing) {
            (Job::Update(id, _), Some(Ok(l))) => l.updates.iter().find(|d| &d.id == id).cloned(),
            _ => None,
        };
        let (tx, c) = (self.tx.clone(), ctx.clone());
        if crate::fixture::get().is_some() {
            let _ = tx.send(Msg::Done("A made-up system (a fixture): nothing is changed.".into(), true, None));
            return;
        }
        std::thread::spawn(move || {
            let line_tx = tx.clone();
            let line_ctx = c.clone();
            let on_line = move |l: &str| {
                if let Some((s, p)) = progress(l) {
                    let _ = line_tx.send(Msg::Progress(s, p));
                    line_ctx.request_repaint();
                }
            };
            let done = match job {
                Job::Refresh => {
                    let f = run(FWUPDMGR, &refresh_args(), on_line);
                    let (text, err) = refresh_outcome(&f);
                    Msg::Done(text, err, Some(read()))
                }
                Job::Update(id, name) => {
                    let f = run(FWUPDMGR, &update_args(&id), on_line);
                    let after = read();
                    let listing = after.listing.as_ref().and_then(|l| l.as_ref().ok());
                    let before = before.unwrap_or(Device { id, name, ..Default::default() });
                    let (text, err) = update_outcome(&before, &f, listing);
                    Msg::Done(text, err, Some(after))
                }
                Job::Install => {
                    let id = offer().unwrap_or_else(|| COMPONENT.to_string());
                    let r = crate::sys::act(OFFERS, &["--install", &id]);
                    let now = installed();
                    let _ = tx.send(Msg::Installed(now));
                    match r {
                        Ok(()) if now => Msg::Done("Firmware updates are installed.".into(), false, Some(read())),
                        Ok(()) => Msg::Done("Installed, but fwupdmgr is missing.".into(), true, None),
                        Err(e) => Msg::Done(format!("Couldn't install: {e}"), true, None),
                    }
                }
            };
            let _ = tx.send(done);
            c.request_repaint();
        });
    }

    /// Software Update > Firmware.
    pub fn page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, clock_24h: bool) {
        self.poll();
        if !self.installed {
            return self.not_installed(ui, pal, ctx);
        }
        let busy = self.job.is_some();
        let mut refresh = false;
        let fetched = match (self.data.listing.is_some(), self.data.remote, self.data.fetched) {
            (false, ..) => String::new(),
            (true, false, _) => "No download source is turned on in fwupd (its remotes)".to_string(),
            (true, true, 0) => "The firmware list hasn't been downloaded yet. Select Refresh to get it".to_string(),
            (true, true, t) => format!("List from LVFS: {}", sysupdate::checked_at(t, yggdrasil_updates::pause::now(), clock_24h)),
        };
        let head = match &self.data.listing {
            None => "Loading…".to_string(),
            Some(Err(_)) => "Couldn't reach fwupd".to_string(),
            Some(Ok(l)) if l.updates.is_empty() => "Your devices' firmware is up to date".to_string(),
            Some(Ok(l)) if l.updates.len() == 1 => "1 firmware update".to_string(),
            Some(Ok(l)) => format!("{} firmware updates", l.updates.len()),
        };
        ui::group(ui, pal, None, |ui| {
            ui::row(ui, pal, true, &head, Some(&fetched).filter(|f| !f.is_empty()).map(|f| f.as_str()), |ui| {
                if self.job == Some(Job::Refresh) {
                    ui.spinner();
                } else if ui.add_enabled_ui(!busy, |ui| ui::action(ui, pal, "Refresh")).inner.clicked() {
                    refresh = true;
                }
            });
        });
        ui::footnote(
            ui,
            pal,
            "Refresh downloads the firmware list from the Linux Vendor Firmware Service (LVFS, fwupd.org), where manufacturers publish it. \
             You don't need an account. Nothing else here contacts it: not opening this page, and not a timer.",
        );
        self.status_lines(ui, pal);
        let mut update: Option<(String, String)> = None;
        if let Some(Err(e)) = &self.data.listing {
            ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, e, Some("The fwupd service isn't responding"), |_| {}));
        }
        if let Some(Ok(l)) = self.data.listing.clone() {
            if !l.updates.is_empty() {
                ui::group(ui, pal, Some("Updates"), |ui| {
                    for (i, d) in l.updates.iter().enumerate() {
                        if i > 0 {
                            ui.separator();
                        }
                        if let Some(go) = self.device(ui, pal, d) {
                            update = Some(go);
                        }
                    }
                });
            }
            if !l.pending.is_empty() {
                ui::group(ui, pal, Some("Waiting for a restart"), |ui| {
                    for (i, d) in l.pending.iter().enumerate() {
                        let sub = match d.releases.first() {
                            Some(r) => format!("{} -> {} · installs when you restart", d.version, r.version),
                            None => "Installs when you restart".to_string(),
                        };
                        ui::row(ui, pal, i == 0, &d.name, Some(&sub), |_| {});
                    }
                });
            }
            if !l.current.is_empty() {
                let n = l.current.len();
                let line = if n == 1 {
                    format!("{} has the latest firmware on LVFS.", l.current[0])
                } else {
                    format!("{n} other devices have the latest firmware on LVFS: {}.", l.current.join(", "))
                };
                ui::footnote(ui, pal, &line);
            }
        }
        if refresh {
            self.start(ctx, Job::Refresh);
        }
        if let Some((id, name)) = update {
            self.start(ctx, Job::Update(id, name));
        }
    }

    /// One device with newer firmware: name, versions, the release notes' summary and the whole notes, and Update (which asks
    /// first). Some((id, name)) when "Update now" was pressed.
    fn device(&mut self, ui: &mut egui::Ui, pal: &Palette, d: &Device) -> Option<(String, String)> {
        let r = d.releases.first()?;
        let mut sub = vec![format!("{} -> {}", d.version, r.version)];
        if !d.vendor.is_empty() {
            sub.insert(0, d.vendor.clone());
        }
        if r.size > 0 {
            sub.push(human_size(r.size));
        }
        if matches!(r.urgency.as_str(), "high" | "critical") {
            sub.push(format!("urgency {}", r.urgency));
        }
        let blocked = d.blocked();
        let mine = self.job == Some(Job::Update(d.id.clone(), d.name.clone()));
        let mut ask = false;
        ui::row(ui, pal, true, &d.name, Some(&sub.join(" · ")), |ui| {
            if mine {
                ui.spinner();
            } else if ui
                .add_enabled_ui(self.job.is_none() && blocked.is_none() && valid_id(&d.id), |ui| ui::action(ui, pal, "Update"))
                .inner
                .clicked()
            {
                ask = true;
            }
        });
        let summary = r.notes_summary();
        if !summary.is_empty() {
            ui.add(egui::Label::new(RichText::new(summary).size(12.5).color(pal.dim)).wrap());
        }
        if r.notes.len() > 1 || r.notes.first().is_some_and(|n| n.chars().count() > 220) {
            egui::CollapsingHeader::new(RichText::new("Release notes").size(12.5)).id_salt(("fw-notes", &d.id)).show(ui, |ui| {
                for n in &r.notes {
                    ui.add(egui::Label::new(RichText::new(n).size(12.5)).wrap());
                }
            });
        }
        if let Some(b) = blocked {
            ui.label(RichText::new(b).size(12.5).color(pal.dim));
        }
        if ask {
            self.confirm = Some(d.id.clone());
        }
        let mut go = None;
        if self.confirm.as_deref() == Some(d.id.as_str()) {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(format!("Update {} to {}? {}", d.name, r.version, d.warning())).size(12.5)).wrap());
            ui.horizontal(|ui| {
                if ui::action(ui, pal, "Update now").clicked() {
                    go = Some((d.id.clone(), d.name.clone()));
                }
                if ui::quiet(ui, pal, "Cancel").clicked() {
                    self.confirm = None;
                }
            });
        }
        ui.add_space(4.0);
        go
    }

    /// The running job's progress, or what the last one said.
    fn status_lines(&self, ui: &mut egui::Ui, pal: &Palette) {
        if let Some((status, pct)) = &self.progress {
            let what = match &self.job {
                Some(Job::Update(_, name)) => format!("{name}: "),
                _ => String::new(),
            };
            ui.add_space(6.0);
            match pct {
                Some(p) => {
                    ui.label(RichText::new(format!("{what}{status} {p:.0}%")).color(pal.dim));
                    yggdrasil_ui::widgets::progress(ui, egui::ProgressBar::new(p / 100.0));
                }
                None => {
                    ui.label(RichText::new(format!("{what}{status}")).color(pal.dim));
                }
            }
        }
        if let Some((text, error)) = &self.outcome {
            ui.add_space(6.0);
            let colour = if *error { pal.red } else { pal.text };
            ui.add(egui::Label::new(RichText::new(text).color(colour)).wrap());
        }
    }

    /// fwupd is not installed: where to get it (Agora's component), and Install when this computer's offers list it.
    fn not_installed(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let mut install = false;
        ui::group(ui, pal, None, |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Firmware updates aren't installed",
                Some(
                    "Get \"Firmware updates\" from Agora to install BIOS, Thunderbolt, dock, fingerprint reader, and SSD firmware from \
                     LVFS with fwupd",
                ),
                |ui| {
                    if ui::quiet(ui, pal, "Open in Agora").clicked() && crate::fixture::get().is_none() {
                        let _ = Command::new("agora").env("AGORA_PAGE", format!("detail:{COMPONENT}")).spawn();
                    }
                    if self.offer.is_some() {
                        if self.job == Some(Job::Install) {
                            ui.spinner();
                        } else if ui.add_enabled_ui(self.job.is_none(), |ui| ui::action(ui, pal, "Install")).inner.clicked() {
                            install = true;
                        }
                    }
                },
            );
        });
        self.status_lines(ui, pal);
        if install {
            self.start(ctx, Job::Install);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> crate::fixture::Fixture {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/firmware.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    /// The committed fixture: a laptop with two updates (its firmware and its fingerprint reader), a disk that is current, and
    /// LVFS's list fetched; all of it made up, in fwupdmgr's own JSON.
    #[test]
    fn a_laptop_with_two_updates_reads() {
        let f = fixture();
        assert!(f.tools.iter().any(|t| t == FWUPDMGR));
        let l = parse_updates(&f.answer(FWUPDMGR, &["get-updates", "--json"]).unwrap()).unwrap();
        assert_eq!(l.updates.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["System Firmware", "Fingerprint Sensor"]);
        let bios = &l.updates[0];
        assert!(valid_id(&bios.id) && bios.has("internal") && bios.has("affects-fde"));
        assert_eq!((bios.version.as_str(), bios.releases[0].version.as_str()), ("0.1.30", "0.1.32"));
        assert_eq!(bios.releases.len(), 2, "newest first; fwupd installs the first");
        assert!(bios.blocked().is_none());
        assert_eq!(
            bios.releases[0].notes_summary(),
            "This release improves the stability of suspend and resume, and updates the embedded controller."
        );
        assert!(bios.releases[0].notes.iter().any(|n| n.starts_with("• ")), "{:?}", bios.releases[0].notes);
        let fp = &l.updates[1];
        assert_eq!(
            (fp.version.as_str(), fp.releases[0].version.as_str(), fp.releases[0].size),
            ("10.01.3121128", "10.01.3273255", 216_480)
        );
        assert_eq!(l.current, ["NVMe SSD"]);
        assert!(l.pending.is_empty());
        let (fetched, remote) = parse_remotes(&f.answer(FWUPDMGR, &["get-remotes", "--json"]).unwrap());
        assert!(remote && fetched > 1_700_000_000, "the enabled download remote (LVFS) and its fetch time; local ones do not count");
    }

    #[test]
    fn errors_problems_and_a_waiting_restart_are_read() {
        let err = r#"{"Error": {"Domain": "FwupdError", "Code": 9, "Message": "Failed to connect to daemon"}}"#;
        assert_eq!(parse_updates(err), Err("Failed to connect to daemon".to_string()));
        assert!(parse_updates("").is_err() && parse_updates("{}").is_err());
        assert_eq!(parse_updates(r#"{"Devices": []}"#), Ok(Listing::default()), "no metadata yet: no device is supported");
        let json = r#"{"Devices": [
            {"Name": "Dock", "DeviceId": "1111111111111111111111111111111111111111", "Version": "1.0", "Flags": ["updatable", "supported"],
             "Problems": ["require-ac-power", "lid-is-closed"], "Releases": [{"Version": "1.1", "Summary": "Dock firmware"}]},
            {"Name": "Embedded Controller", "DeviceId": "2222222222222222222222222222222222222222", "Version": "2.0",
             "Flags": ["internal", "updatable", "needs-reboot"]},
            {"Name": "No id"}
        ]}"#;
        let l = parse_updates(json).unwrap();
        assert_eq!(l.updates[0].blocked().as_deref(), Some("Plug in the charger first; Open the lid first"));
        assert_eq!(l.updates[0].releases[0].notes_summary(), "Dock firmware", "no notes: the firmware's summary");
        assert_eq!(l.pending.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Embedded Controller"]);
        assert!(l.current.is_empty(), "a device without an id is left out");
        assert_eq!(problem("some-new-problem"), "some new problem");
    }

    #[test]
    fn release_notes_become_plain_paragraphs() {
        let n = notes("<p>Fixes &amp; changes:</p><ul><li>Faster <em>wake</em></li><li>Fixes a hang</li></ul><p>Thanks.</p>");
        assert_eq!(n, ["Fixes & changes:", "• Faster wake", "• Fixes a hang", "Thanks."]);
        assert!(notes("").is_empty());
        assert_eq!(notes("plain text, no markup"), ["plain text, no markup"]);
        assert_eq!(notes("<p>cut off <b"), ["cut off"]);
        let long = Release { notes: vec!["word ".repeat(80)], ..Default::default() };
        let s = long.notes_summary();
        assert!(s.ends_with('…') && s.chars().count() <= 221, "{s}");
    }

    #[test]
    fn the_command_lines() {
        let id = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        assert!(valid_id(id));
        assert!(!valid_id("--force") && !valid_id(&id[1..]) && !valid_id(&format!("{}z", &id[1..])));
        assert_eq!(update_args(id), ["update", "--no-reboot-check", "--no-metadata-check", id]);
        assert_eq!(refresh_args(), ["refresh"]);
    }

    #[test]
    fn progress_lines_and_outcomes() {
        assert_eq!(progress("Downloading…: 45.0%"), Some(("Downloading…".into(), Some(45.0))));
        assert_eq!(progress("Writing…: 100.0%\n"), Some(("Writing…".into(), Some(100.0))));
        assert_eq!(progress("Waiting…"), Some(("Waiting…".into(), None)));
        assert_eq!(progress("No updatable devices"), None);
        assert_eq!(progress("Failed: no route to host"), None);
        let ok = Finished { code: Some(0), said: String::new() };
        let dev = |name: &str, version: &str| Device {
            id: "1111111111111111111111111111111111111111".into(),
            name: name.into(),
            version: version.into(),
            ..Default::default()
        };
        let bios = dev("System Firmware", "0.1.30");
        let waiting = Listing { pending: vec![dev("System Firmware", "0.1.30")], ..Default::default() };
        assert!(update_outcome(&bios, &ok, Some(&waiting)).0.contains("Restart your computer to finish"));
        let dock = dev("Dock", "1.0");
        assert_eq!(update_outcome(&dock, &ok, Some(&Listing::default())), ("The new firmware for Dock is installed.".into(), false));
        let newer_still = Listing { updates: vec![dev("Dock", "1.1")], ..Default::default() };
        assert!(!update_outcome(&dock, &ok, Some(&newer_still)).1, "updated, and LVFS has a newer one still");
        let skipped =
            Listing { updates: vec![Device { problems: vec!["require-ac-power".into()], ..dev("Dock", "1.0") }], ..Default::default() };
        assert_eq!(
            update_outcome(&dock, &ok, Some(&skipped)),
            ("Couldn't update Dock: Plug in the charger first.".into(), true),
            "fwupdmgr ends well when it skipped the device"
        );
        let refused = Finished { code: Some(1), said: "Request dismissed".into() };
        assert_eq!(update_outcome(&dock, &refused, None), ("Couldn't update Dock: Request dismissed".into(), true));
        assert!(!update_outcome(&dock, &Finished { code: Some(2), said: String::new() }, None).1, "nothing to do is no error");
        assert!(!refresh_outcome(&Finished { code: Some(2), said: String::new() }).1, "fetched within the day: fwupd's own rule");
        assert!(refresh_outcome(&Finished { code: Some(101), said: "Failed to download".into() }).1);
    }

    /// The update as it runs: a stand-in for fwupdmgr (never the real one) that writes what it was given and fwupdmgr's
    /// progress lines; the page gets the progress, and the outcome from its exit code and last words.
    #[test]
    fn an_update_runs_with_its_progress_and_says_how_it_ended() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-settings-fw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let args_file = dir.join("args");
        let stand_in = dir.join("fwupdmgr");
        crate::testkit::write_script(
            &stand_in,
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf 'Downloading…: 50.0%%\\nWriting…: 100.0%%\\nWaiting…\\n' >&2\n\
                 echo 'Successfully installed firmware'\n[ -t 0 ] && exit 9\nexit 0\n",
                args_file.display()
            ),
        );
        let id = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        let mut lines = vec![];
        let f = run(&stand_in.to_string_lossy(), &update_args(id), |l| lines.push(progress(l).unwrap()));
        assert_eq!(f, Finished { code: Some(0), said: "Successfully installed firmware".into() }, "its input is closed: no terminal");
        assert_eq!(std::fs::read_to_string(&args_file).unwrap(), format!("update\n--no-reboot-check\n--no-metadata-check\n{id}\n"));
        assert_eq!(lines, [("Downloading…".into(), Some(50.0)), ("Writing…".into(), Some(100.0)), ("Waiting…".into(), None)]);
        crate::testkit::write_script(
            &stand_in,
            "#!/bin/sh\necho 'Downloading…: 10.0%' >&2\necho 'Failed to download: no network' >&2\nexit 1\n",
        );
        let f = run(&stand_in.to_string_lossy(), &refresh_args(), |_| {});
        assert_eq!(f, Finished { code: Some(1), said: "Failed to download: no network".into() });
        assert_eq!(refresh_outcome(&f), ("Couldn't download the list: Failed to download: no network".into(), true));
        let missing = run(&dir.join("not-there").to_string_lossy(), &refresh_args(), |_| {});
        assert_eq!(missing.code, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn frame(ctx: &egui::Context, st: &mut State, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        let pal = yggdrasil_ui::theme::palette(true);
        ui::headless::frame(ctx, events, |ui| {
            let c = ui.ctx().clone();
            st.page(ui, &pal, &c, true);
        })
    }

    /// The page drawn from the fixture's answers: both updates with their versions and notes; Update asks first and says what
    /// to mind (the charger, the TPM's recovery key); nothing is run (no job starts until "Update now").
    #[test]
    fn the_page_lists_the_updates_and_asks_before_one() {
        let f = fixture();
        let listing = Some(parse_updates(&f.answer(FWUPDMGR, &["get-updates", "--json"]).unwrap()));
        let (fetched, remote) = parse_remotes(&f.answer(FWUPDMGR, &["get-remotes", "--json"]).unwrap());
        let mut st = State { installed: true, data: Known { listing, fetched, remote }, ..Default::default() };
        let ctx = egui::Context::default();
        let texts = frame(&ctx, &mut st, vec![]);
        let has = |t: &str| texts.iter().any(|(x, _)| x.contains(t));
        assert!(has("2 firmware updates") && has("List from LVFS: ") && has("Refresh"), "{texts:?}");
        assert!(has("System Firmware") && has("Example Computers · 0.1.30 -> 0.1.32 · ") && has("Fingerprint Sensor"));
        assert!(has("This release improves the stability of suspend and resume") && has("Release notes"));
        assert!(has("NVMe SSD has the latest firmware on LVFS."));
        assert!(has("contacts it: not opening this page, and not a timer"));
        let first_update = texts.iter().find(|(t, _)| t == "Update").unwrap().1.center();
        for events in ui::headless::click(first_update) {
            frame(&ctx, &mut st, events);
        }
        assert_eq!(st.confirm.as_deref(), Some("4d1fa1b2c3d4e5f60718293a4b5c6d7e8f901234"));
        assert!(st.job.is_none(), "asked first; nothing runs yet");
        let texts = frame(&ctx, &mut st, vec![]);
        let has = |t: &str| texts.iter().any(|(x, _)| x.contains(t));
        assert!(has("Update System Firmware to 0.1.32?") && has("Keep the charger plugged in") && has("recovery key"), "{texts:?}");
        assert!(has("Update now") && has("Cancel"));
    }

    #[test]
    fn without_fwupd_the_page_points_to_agora() {
        let ctx = egui::Context::default();
        let mut st = State::default();
        let texts = frame(&ctx, &mut st, vec![]);
        let has = |t: &str| texts.iter().any(|(x, _)| x.contains(t));
        assert!(has("Firmware updates aren't installed") && has("Open in Agora") && !has("Install"), "{texts:?}");
        st.offer = Some(COMPONENT.into());
        let texts = frame(&ctx, &mut st, vec![]);
        assert!(texts.iter().any(|(x, _)| x == "Install"), "the hardware asks for it: Install, as Peripherals' device software");
    }
}
