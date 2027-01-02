//! yggdrasil-installer: installs the operating system from its live medium. The window is Yggdrasil's (the same look as Settings
//! and Minos, no other toolkit); the work is the OS's own program, named by an integration file of kind "installer":
//!
//!     kind = installer
//!     command = /usr/local/bin/labyrinth-install-system
//!
//! It is run as root (pkexec), gets the choices as one JSON object on its standard input (so no password is ever on a command
//! line), answers `--disks` with the disks it could install onto, and reports with one line each: `STEP n N ms text` (ms, the
//! milliseconds since it started, may be left out), `INFO`, `WARN`, `ERROR text`, `READY`, `DONE`. What it writes on standard
//! output and standard error is kept as the install's log (src/install_log.rs), which the failure and Done pages save. See
//! docs/INSTALLER.md.

mod graphics;
mod install_log;
mod instance;
mod keyboard;
mod languages;
mod network;
mod partitions;
mod prefetch;
mod readers;
mod restart;
mod updates;
mod watching;

// The computer as the live system shows it (/sys, /proc), for the `chosen_if_usb`, `usb_kind` and `chosen_if_machine` rules: the
// same code that offers the software later on the installed system (packages/device-offers).
use device_offers::Hardware;
use std::collections::HashSet;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, vec2, Align, CornerRadius, Layout, Margin, RichText};
use install_system::conf::Loader;
use install_system::plan::{account_problem, Account};
use install_system::secure_boot;
use keyboard::{entered, steady, Keyboard, Stop};
use partitions::whole_gb;
use yggdrasil_conf::needs::Need;
use yggdrasil_conf::size::human_size;
use yggdrasil_netjoin::join::{REFUSED, TOO_SHORT};
use yggdrasil_ui::theme::{self, Palette};
use yggdrasil_ui::{chrome, focus, smallwin, widgets};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Page {
    Welcome,
    /// The desktop's layout, and the system font when the medium has fonts to choose from.
    Appearance,
    Network,
    Keyboard,
    TimeZone,
    Disk,
    Account,
    Browsers,
    Extras,
    Summary,
    Installing,
    Done,
}

const PAGES: [Page; 10] = [
    Page::Welcome,
    Page::Appearance,
    Page::Network,
    Page::Keyboard,
    Page::TimeZone,
    Page::Disk,
    Page::Account,
    Page::Browsers,
    Page::Extras,
    Page::Summary,
];

/// A browser the operating system offers to install (its installer integration's `browsers` file).
#[derive(Clone, Debug, PartialEq)]
struct Browser {
    id: String,
    name: String,
    note: String,
    /// Chosen to start with.
    chosen: bool,
    /// This medium carries all of its `packages`: it needs no internet.
    here: bool,
}

/// An optional part the operating system offers on one page (its installer integration's `extras` file): Labyrinth's AI and
/// security page (Sarina, Heimdall).
#[derive(Clone, Debug, PartialEq)]
struct Extra {
    id: String,
    name: String,
    note: String,
    /// The heading it is shown under (`group`; entries of one group are listed together, in the list's order).
    group: String,
    /// Chosen to start with (`chosen`; `chosen_if_exists`: a file on the live system, i.e. this medium carries it;
    /// `chosen_if_usb`: a plugged-in USB device from one of these vendors, hex ids such as "1532", of the entry's `usb_kind` when it
    /// gives one, or this exact device, "06cb:00fc"; `chosen_if_machine`: what the computer is, one rule or a list of which any
    /// one will do; see device_offers::wanted; or `chosen_if_cmdline`: a word on the live system's kernel command line, such as
    /// "accessibility=on" from the medium's boot entry with speech).
    chosen: bool,
    /// The languages (`chosen_if_language`: "ja", "zh") it is chosen for as well, whenever the language or the keyboard is set to
    /// one of them.
    languages: Vec<String>,
    /// This medium carries it (`chosen_if_exists`): it needs no internet.
    here: bool,
    /// What it needs of the new system (`needs`: "secure-boot", "encryption"): shown and installed only while the choices give it that
    /// (`App::offered`). None: something not known here, so never.
    needs: Option<Vec<Need>>,
}

/// Whether an optional part is for a laptop only: every rule of its `chosen_if_machine` asks for a battery or a tablet switch.
fn for_laptops(e: &serde_json::Value) -> bool {
    let rule = &e["chosen_if_machine"];
    let rules = rule.as_array().map_or(std::slice::from_ref(rule), Vec::as_slice);
    !rules.is_empty() && rules.iter().all(|r| r["battery"] == true || r["tablet_switch"] == true)
}

/// What marks a browser or an optional part that cannot be had without a connection, on a page with some that can.
const NEEDS_INTERNET: &str = "Needs internet";

/// Offline, what the Browsers and the optional parts' page say once, above the rows: nothing when this medium carries all of them
/// (`here`), and which ones it is about when it carries some.
fn offline_note(here: &[bool]) -> Option<String> {
    let which = match (here.contains(&false), here.contains(&true)) {
        (false, _) => return None,
        (true, false) => "these".to_string(),
        (true, true) => format!("the ones marked “{NEEDS_INTERNET}”"),
    };
    Some(format!("You're offline. Connect to the internet to install {which} now, or get them from Agora later."))
}

/// What is said of a browser or an optional part: its note, with the mark when it is one of those that `offline_note` is about.
fn note_of(note: &str, marked: bool) -> String {
    let stop = if note.is_empty() || note.ends_with(['.', '!', '?', ')']) { "" } else { "." };
    if marked {
        // (two sentences in one line both end with a period; one alone has none)
        if note.is_empty() {
            NEEDS_INTERNET.into()
        } else {
            format!("{note}{stop} {NEEDS_INTERNET}.")
        }
    } else {
        note.to_string()
    }
}

/// Whether a package is installed on the live system, and so on this medium, by pacman's records in `db` (`name-version-release`).
fn installed(db: &std::path::Path) -> impl Fn(&str) -> bool {
    let name = |f: std::ffi::OsString| Some(f.to_str()?.rsplitn(3, '-').nth(2)?.to_string());
    let all: HashSet<String> = std::fs::read_dir(db).into_iter().flatten().flatten().filter_map(|e| name(e.file_name())).collect();
    move |package| all.contains(package)
}

/// The OS's optional parts: `{"title", "intro", "extras": [{"id", "name", "note", "group", "chosen" | "chosen_if_exists" |
/// "chosen_if_usb" (+ "usb_kind") | "chosen_if_machine" | "chosen_if_cmdline" | "chosen_if_language": ["ja", ...], "needs"}, ...]}`;
/// what else each entry says is the OS's business. A part for laptops is left out on a computer that is none. `exists` answers for
/// paths (the file system, outside tests); `hw` is the computer (Hardware::read, outside tests); `cmdline` is the live system's kernel
/// command line (/proc/cmdline, outside tests).
fn parse_extras(text: &str, exists: &dyn Fn(&str) -> bool, hw: &Hardware, cmdline: &str) -> (String, String, Vec<Extra>) {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    let list = v["extras"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| hw.battery || hw.tablet_switch || !for_laptops(e))
                .filter_map(|e| {
                    let id = e["id"].as_str()?.to_string();
                    let here = e["chosen_if_exists"].as_str().is_some_and(|p| p.starts_with('/') && exists(p));
                    let chosen = e["chosen"].as_bool().unwrap_or(false)
                        || here
                        || device_offers::wanted(e, hw, exists)
                        || e["chosen_if_cmdline"].as_str().is_some_and(|w| cmdline.split_whitespace().any(|x| x == w));
                    Some(Extra {
                        name: e["name"].as_str().unwrap_or(&id).to_string(),
                        note: e["note"].as_str().unwrap_or("").to_string(),
                        group: e["group"].as_str().unwrap_or("").to_string(),
                        chosen,
                        here,
                        needs: device_offers::needs(e),
                        languages: e["chosen_if_language"]
                            .as_array()
                            .map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                            .unwrap_or_default(),
                        id,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    (v["title"].as_str().unwrap_or("More").to_string(), v["intro"].as_str().unwrap_or("").to_string(), list)
}

/// The browsers in the OS's list: `{"browsers": [{"id", "name", "note", "chosen"}, ...]}` (what else each entry says is the OS's
/// business: how to install it, its `packages` among that). `has`: whether this medium carries a package.
fn parse_browsers(text: &str, has: &dyn Fn(&str) -> bool) -> Vec<Browser> {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    v["browsers"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|b| {
                    let id = b["id"].as_str()?.to_string();
                    let packages = b["packages"].as_array().filter(|l| !l.is_empty());
                    Some(Browser {
                        here: packages.is_some_and(|l| l.iter().all(|p| p.as_str().is_some_and(has))),
                        name: b["name"].as_str().unwrap_or(&id).to_string(),
                        note: b["note"].as_str().unwrap_or("").to_string(),
                        chosen: b["chosen"].as_bool().unwrap_or(false),
                        id,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// How to install onto the chosen disk (the Disk page's choice).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// all of it, erased
    Erase,
    /// into its largest free space, Windows and its EFI partition kept (YGG-66; partitions::beside)
    Beside,
    /// partitions chosen by hand
    Manual,
}

#[derive(Clone, Debug, PartialEq)]
struct Disk {
    path: String,
    size: u64,
    model: String,
    removable: bool,
    /// How it is connected, as lsblk says it: nvme, sata, usb, ... ("" when lsblk does not know)
    transport: String,
    big_enough: bool,
    /// The size of its logical sectors in bytes.
    sector: u32,
    /// gpt, dos, or "" (no partition table)
    table: String,
    /// The file system (LUKS, LVM, RAID) on the disk itself, without a partition table, and its label (`Disk::holds`).
    fstype: String,
    label: String,
    /// The install program's word for the disk as it is; the plan names it, so that another disk under the same name is not touched.
    seen: String,
    parts: Vec<partitions::Part>,
}

/// How long the "Stopping the install" note waits for the install program to end before it offers to close anyway (YGG-302):
/// the program ends the copy at once and stops at the end of any other step, which take seconds as a rule (making Windows'
/// partition smaller can take longer), and then unmounts the disk; a program that has not ended long after that hangs.
const STOP_PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// Closing the window while the install program runs (YGG-268).
#[derive(Clone, Copy, Debug, PartialEq)]
enum CloseAsk {
    /// Keep installing, or stop and close.
    Ask,
    /// It can no longer be told to stop: the window stays.
    CannotStop,
    /// Told to stop: the window closes once it has ended.
    Stopping,
}

/// What the install program said, line by line.
#[derive(Clone, Debug, PartialEq)]
enum Report {
    Step(usize, usize, String),
    /// How much of a step is done (0 to 1) and what it is doing, from the step that follows its programs (YGG-280).
    Progress(usize, f32, String),
    Info(String),
    Warn(String),
    Error(String),
    /// Steps 1 to 7 of a two-part plan are done: the rest of the plan may come.
    Ready,
    /// How far the download of the updates is.
    Updates(updates::State),
    Done,
    /// The install program has ended (the window's own report, after its last line).
    Exited,
}

fn parse_report(line: &str) -> Option<Report> {
    let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
    match kind {
        "STEP" => {
            let mut it = rest.splitn(3, ' ');
            let n = it.next()?.parse().ok()?;
            let total = it.next()?.parse().ok()?;
            // `STEP n N ms text`, or `STEP n N text` from a program that does not time its steps (a step's text never starts
            // with a number)
            let more = it.next().unwrap_or("");
            let digits = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit());
            let text = match more.split_once(' ') {
                Some((ms, text)) if digits(ms) => text,
                None if digits(more) => "",
                _ => more,
            };
            Some(Report::Step(n, total, text.to_string()))
        }
        // `PROGRESS n P text`: P percent of step n
        "PROGRESS" => {
            let mut it = rest.splitn(3, ' ');
            let n = it.next()?.parse().ok()?;
            let percent = it.next()?.parse::<f32>().ok().filter(|p| p.is_finite())?;
            Some(Report::Progress(n, percent.clamp(0.0, 100.0) / 100.0, it.next().unwrap_or("").to_string()))
        }
        "INFO" => Some(Report::Info(rest.to_string())),
        "WARN" => Some(Report::Warn(rest.to_string())),
        "ERROR" => Some(Report::Error(rest.to_string())),
        "DONE" => Some(Report::Done),
        "READY" => Some(Report::Ready),
        "UPDATES" => updates::parse(rest).map(Report::Updates),
        _ => None,
    }
}

/// The bar on the Installing page: the steps before this one, and as much of this one's equal share as the program said is
/// done (`progress`: a step and how much of it); a step it says nothing of counts as half done.
fn bar(step: usize, total: usize, progress: (usize, f32)) -> f32 {
    if total == 0 {
        return 0.0;
    }
    let done = if progress.0 == step { progress.1 } else { 0.5 };
    (step.saturating_sub(1) as f32 + done) / total as f32
}

/// Runs the install program (`argv`: pkexec, the program, its arguments; no password is ever among them) with `input` on its
/// standard input, which with `keep` stays open there for the rest of a two-part plan. What it reports goes to `tx`; every line
/// it writes on standard output and standard error, and the window's lines about it, into `log`. When it ends without saying
/// it is done or why it stopped, the reason comes from how it ended and what it wrote on standard error (`stopped_why`).
fn run_install(
    argv: &[String],
    input: &str,
    keep: Option<&Mutex<Option<std::process::ChildStdin>>>,
    tx: &Sender<Report>,
    log: &Arc<Mutex<install_log::Log>>,
    repaint: &dyn Fn(std::time::Duration),
) {
    let now = std::time::Duration::ZERO;
    let note = |text: String| {
        if let Ok(mut l) = log.lock() {
            l.push(format!("installer: {text}"));
        }
    };
    let child = Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            let why = format!("the installer couldn't start. The system said: {e}");
            note(why.clone());
            let _ = tx.send(Report::Error(why));
            let _ = tx.send(Report::Exited);
            repaint(now);
            return;
        }
    };
    note(format!("started {}", argv.join(" ")));
    // standard error on a thread of its own, into the log as it comes; its last 200 lines kept for the reason
    let (err_tx, err_rx) = channel();
    if let Some(err) = child.stderr.take() {
        let log = log.clone();
        std::thread::spawn(move || {
            let mut last = std::collections::VecDeque::new();
            install_log::each_line(err, |line| {
                if let Ok(mut l) = log.lock() {
                    l.push(format!("stderr: {line}"));
                }
                if last.len() == 200 {
                    last.pop_front();
                }
                last.push_back(line);
            });
            let _ = err_tx.send(Vec::from(last));
        });
    }
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
        if let Some(Ok(mut k)) = keep.map(Mutex::lock) {
            *k = Some(stdin);
        }
    }
    let mut ended = false;
    if let Some(out) = child.stdout.take() {
        install_log::each_line(out, |line| {
            if let Ok(mut l) = log.lock() {
                l.push(line.clone());
            }
            if let Some(r) = parse_report(&line) {
                ended |= matches!(r, Report::Done | Report::Error(_));
                // how far it is, line after line: drawn once a second, not at each
                let far = matches!(r, Report::Progress(..) | Report::Info(_) | Report::Updates(updates::State::Fetching { .. }));
                let _ = tx.send(r);
                repaint(if far { std::time::Duration::from_secs(1) } else { now });
            }
        });
    }
    let status = child.wait();
    // standard error once it has ended too (a program it left running may hold it open: not waited for long)
    let stderr = err_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_default();
    note(match &status {
        Ok(s) => format!("the install program ended ({s})"),
        Err(e) => format!("couldn't tell how the installation ended: {e}"),
    });
    if !ended {
        let why = stopped_why(&status, &stderr);
        note(why.clone());
        let _ = tx.send(Report::Error(why));
    }
    let _ = tx.send(Report::Exited);
    repaint(now);
}

/// A helper run of the install program (`--check-medium`, `--prefetch`, YGG-294): every line it writes on standard output and
/// standard error goes into the install's log under `name` (`NAME: line`, `NAME stderr: line`), and `line` gets each line of
/// its standard output as it comes. Waits for it to end; then why it failed: its `ERROR` line, else (when it did not end well)
/// how it ended and what it wrote on standard error (`stopped_why`); None when it ended well.
fn follow_helper(
    mut child: std::process::Child,
    name: &str,
    log: &Arc<Mutex<install_log::Log>>,
    mut line: impl FnMut(&str),
) -> Option<String> {
    let (err_tx, err_rx) = channel();
    if let Some(err) = child.stderr.take() {
        let (log, name) = (log.clone(), name.to_string());
        std::thread::spawn(move || {
            let mut last = std::collections::VecDeque::new();
            install_log::each_line(err, |l| {
                if let Ok(mut lg) = log.lock() {
                    lg.push(format!("{name} stderr: {l}"));
                }
                if last.len() == 200 {
                    last.pop_front();
                }
                last.push_back(l);
            });
            let _ = err_tx.send(Vec::from(last));
        });
    }
    let mut error = None;
    if let Some(out) = child.stdout.take() {
        install_log::each_line(out, |l| {
            if let Ok(mut lg) = log.lock() {
                lg.push(format!("{name}: {l}"));
            }
            if let Some(e) = l.strip_prefix("ERROR ") {
                error = error.take().or(Some(e.trim().to_string()));
            }
            line(&l);
        });
    }
    let status = child.wait();
    let stderr = err_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_default();
    if let Ok(mut lg) = log.lock() {
        lg.push(match &status {
            Ok(s) => format!("installer: {name} ended ({s})"),
            Err(e) => format!("installer: {name} could not be waited for: {e}"),
        });
    }
    match (error, &status) {
        (Some(e), _) => Some(e),
        (None, Ok(s)) if s.success() => None,
        (None, _) => Some(stopped_why(&status, &stderr)),
    }
}

/// Why the install program stopped when it did not say: a panic's message (and where), pkexec's refusal (126, 127), or its last
/// line on standard error.
fn stopped_why(status: &std::io::Result<std::process::ExitStatus>, stderr: &[String]) -> String {
    if let Some(p) = install_log::panic_message(stderr) {
        return format!("the installer stopped unexpectedly. It said: {p}");
    }
    match status {
        Ok(s) if s.code() == Some(126) || s.code() == Some(127) => "administrator permission wasn't given".into(),
        Ok(s) => match stderr.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()) {
            Some(last) => format!("the installer stopped ({s}). It said: {last}"),
            None => format!("the installer stopped and didn't say why ({s})"),
        },
        Err(e) => e.to_string(),
    }
}

/// The failure and Done pages' "Save the log" once it was clicked: the places it can go, the drives that are plugged in and not
/// open, both looked at again every 2 seconds (on a thread of their own: a broken stick can hold lsblk up), a save under way, and
/// how the last one went.
struct LogSave {
    places: Vec<install_log::Place>,
    drives: Vec<install_log::Place>,
    looks: Option<watching::Watching<[Vec<install_log::Place>; 2]>>,
    saving: Option<Receiver<Result<install_log::Saved, String>>>,
    saved: Option<Result<install_log::Saved, String>>,
}

impl LogSave {
    fn new(places: Vec<install_log::Place>) -> LogSave {
        LogSave { places, drives: vec![], looks: None, saving: None, saved: None }
    }

    /// Has the places and the drives looked at from now on. `but`: the disks installed onto.
    fn watch_drives(&mut self, but: Vec<String>, ctx: &egui::Context) {
        let look = move || [install_log::places_here(), install_log::drives_here(&but)];
        let every = std::time::Duration::from_secs(2);
        self.looks = Some(watching::Watching::start(ctx, (std::time::Duration::ZERO, every), None, look, |a, b| a == b));
    }

    /// The places as they are listed: the drives (the open ones first), then the home folder.
    fn listed(&self) -> impl Iterator<Item = &install_log::Place> {
        let open = |d: &&install_log::Place| !self.places.iter().any(|p| p.device == d.device);
        let (drives, home) = (self.places.iter().filter(|p| p.removable), self.places.iter().filter(|p| !p.removable));
        drives.chain(self.drives.iter().filter(open)).chain(home)
    }
}

/// The install program's `--probe DISK` under way (YGG-309): the disk read as root through pkexec, on a thread of its own (it
/// takes seconds: ntfsresize looks over all of Windows' partition); its partitions as root sees them, or why it failed.
struct Probe {
    disk: String,
    answer: Receiver<Result<Vec<partitions::Part>, String>>,
}

impl Probe {
    fn start(command: &[String], disk: &str, repaint: impl Fn() + Send + 'static) -> Probe {
        let (tx, rx) = channel();
        let argv: Vec<String> = command.iter().cloned().chain(["--probe".to_string(), disk.to_string()]).collect();
        std::thread::spawn(move || {
            let answer = match Command::new("pkexec").args(&argv).stdin(Stdio::null()).output() {
                Ok(out) if out.status.success() => serde_json::from_slice::<serde_json::Value>(&out.stdout)
                    .ok()
                    .and_then(|v| parse_disks(&serde_json::json!([v])).pop())
                    .map(|d| d.parts)
                    .ok_or_else(|| "couldn't read the installer's answer".to_string()),
                Ok(out) => Err(probe_failure(&out)),
                Err(e) => Err(format!("couldn't start pkexec: {e}")),
            };
            let _ = tx.send(answer);
            repaint();
        });
        Probe { disk: disk.to_string(), answer: rx }
    }
}

/// Why `--probe` failed, in a few words: its ERROR line, or pkexec's refusal.
fn probe_failure(out: &std::process::Output) -> String {
    let said = String::from_utf8_lossy(&out.stdout);
    match (said.lines().find_map(|l| l.strip_prefix("ERROR ")), out.status.code()) {
        (Some(e), _) => e.to_string(),
        (None, Some(126 | 127)) => "administrator permission wasn't given".into(),
        (None, code) => format!("the installer stopped ({})", code.map_or("a signal".into(), |c| format!("exit code {c}"))),
    }
}

/// What `--probe` read as root, put into the disk the live user listed: each partition's NTFS state, a FAT's free space, and
/// whether Windows' boot manager is on an EFI partition (one that could not be read leaves it at what the partitions look like).
fn merge_probe(d: &mut Disk, read: &[partitions::Part]) {
    for p in &mut d.parts {
        if let Some(q) = read.iter().find(|q| q.path == p.path) {
            p.ntfs = q.ntfs.clone();
            p.fs_free = q.fs_free.or(p.fs_free);
            p.windows_boot = p.efi.then(|| q.windows_boot.unwrap_or(true));
            p.extended_end = q.extended_end;
        }
    }
}

/// The room around a button's words: as in the small windows of yggdrasil-ui (`smallwin`).
const PADDING: egui::Vec2 = vec2(10.0, 4.0);

/// For a row that begins with something lower than a button: as tall as one from the start, so that all of it stands level (egui puts
/// each part at the middle of the height it knows of by then).
fn level(ui: &mut egui::Ui) {
    ui.set_min_height(ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y);
}

/// Between what stands beside Back and that button: room for the ring around it.
const BESIDE_BACK: f32 = 16.0;

const PASSWORDS_DIFFER: &str = "The passwords don't match";

/// The text fields whose text is checked: what is wrong with one shows under it (`App::field_note`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Field {
    Name,
    Login,
    Hostname,
    Password,
    PasswordAgain,
    DiskPassword,
    DiskPasswordAgain,
}

/// The Account page's fields, from the top, and the encryption's on the Disk page.
const ACCOUNT_FIELDS: [Field; 5] = [Field::Name, Field::Login, Field::Hostname, Field::Password, Field::PasswordAgain];
const DISK_FIELDS: [Field; 2] = [Field::DiskPassword, Field::DiskPasswordAgain];

/// A login name from a full name: "Example User" -> "example".
fn login_from(name: &str) -> String {
    name.split_whitespace().next().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()
}

/// The OS's settings as the install program reads them from its installer integration file (the defaults where it has none):
/// its own account names that are not offered (`reserved_logins`), the space Erase needs (`min_size_gb`), which installing
/// beside Windows needs free, and its boot loader (`boot_loader`), which decides the partitions beside Windows and the texts.
fn os_settings() -> install_system::conf::Os {
    use install_system::conf;
    let integration = conf::installer_integration(&conf::INTEGRATION_DIRS);
    conf::configure(&integration, &conf::os_release("/etc/os-release"), None, None).unwrap_or_default()
}

/// What the live system under `root` and the computer say of Secure Boot, for an OS that has the install set it up (`asked`).
fn secure_boot_here(asked: bool, root: &str, host: &install_system::install::Host) -> Option<secure_boot::Here> {
    let path = std::path::Path::new;
    asked.then(|| secure_boot::Here::read(path(root), path(&host.efi), path(&host.tpm)))
}

/// What stopped the install program, for a person, and the words of the program that failed, when there are some (the log has all
/// of it): "couldn't copy the system. unsquashfs said: WORDS" is told apart there, and "mkfs.btrfs -f failed: WORDS" or
/// "unexpected: WORDS" says nothing to a person, so the step under way is named instead (`step`, its number, of how many, its name).
/// On several disks the message ends with the one where it stopped, which stays with the reason.
fn reason(error: &str, step: &(usize, usize, String)) -> (String, Option<String>) {
    let (said, on) = match error.rfind(" (on /dev/").filter(|_| error.ends_with(')')) {
        Some(at) => error.split_at(at),
        None => (error, ""),
    };
    let named = || match step {
        (0, ..) => "Something went wrong".to_string(),
        (n, of, name) => format!("Something went wrong at step {n} of {of}, “{name}”"),
    };
    let (why, words) = if let Some(at) = said.find(" said: ").and_then(|end| said[..end].rfind(". ")) {
        let words = &said[at + 2..];
        (said[..at].to_string(), Some(words.strip_prefix("It said: ").unwrap_or(words)))
    } else if let Some((program, _)) = said.split_once(" failed: ") {
        (program.rsplit_once(": ").map_or_else(named, |(why, _)| why.to_string()), Some(said))
    } else if let Some(words) = said.strip_prefix("unexpected: ") {
        (named(), Some(words))
    } else {
        (said.to_string(), None)
    };
    let words = words.map(str::trim).filter(|w| !w.is_empty()).map(str::to_string);
    (full_sentence(&format!("{why}{on}")), words)
}

/// `sentence`, and a period at its end.
fn full_sentence(text: &str) -> String {
    let stop = if text.ends_with(['.', '!', '?']) { "" } else { "." };
    format!("{}{stop}", sentence(text))
}

/// A `reason` in red, and under it what the program itself said, small: to be looked up, or copied.
fn reason_ui(ui: &mut egui::Ui, pal: &Palette, (why, words): &(String, Option<String>)) {
    ui.add(egui::Label::new(RichText::new(why).color(pal.red)).wrap().selectable(true));
    if let Some(words) = words {
        ui.add(egui::Label::new(RichText::new(format!("Details: {words}")).size(12.5).color(pal.dim)).wrap().selectable(true));
    }
}

/// A message of the install program's ("that account name is taken by the system") as the window writes it, from a capital.
fn sentence(text: &str) -> String {
    let mut c = text.chars();
    c.next().map(|first| first.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// How a disk is connected, in words ("NVMe", "USB"), from lsblk's TRAN; None when lsblk does not know.
fn transport_name(tran: &str) -> Option<String> {
    let name = match tran {
        "" => return None,
        "nvme" => "NVMe",
        "sata" => "SATA",
        "ata" => "ATA",
        "usb" => "USB",
        "sas" => "SAS",
        "scsi" => "SCSI",
        "mmc" => "SD/MMC",
        "virtio" => "virtio",
        "ieee1394" => "FireWire",
        other => return Some(other.to_uppercase()),
    };
    Some(name.to_string())
}

/// The disks as the install program's `--disks` lists them (JSON, from lsblk).
fn parse_disks(v: &serde_json::Value) -> Vec<Disk> {
    let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    let part = |p: &serde_json::Value| partitions::Part {
        path: text(&p["path"]),
        number: p["number"].as_u64().unwrap_or(0) as u32,
        start: p["start"].as_u64().unwrap_or(0),
        size: p["size"].as_u64().unwrap_or(0),
        fstype: text(&p["fstype"]),
        label: text(&p["label"]),
        efi: p["efi"].as_bool().unwrap_or(false),
        mounted: p["mounted"].as_bool().unwrap_or(false),
        recovery: p["recovery"].as_bool(),
        fs_free: p["fs_free"].as_u64(),
        ntfs: parse_ntfs(&p["ntfs"]),
        windows_boot: p["windows_boot"].as_bool(),
        extended_end: p["extended_end"].as_u64(),
    };
    let disk = |d: &serde_json::Value| Disk {
        path: text(&d["path"]),
        size: d["size"].as_u64().unwrap_or(0),
        model: text(&d["model"]),
        removable: d["removable"].as_bool().unwrap_or(false),
        transport: text(&d["transport"]),
        big_enough: d["big_enough"].as_bool().unwrap_or(false),
        sector: d["sector"].as_u64().and_then(|n| n.try_into().ok()).unwrap_or(512),
        table: text(&d["table"]),
        fstype: text(&d["fstype"]),
        label: text(&d["label"]),
        seen: text(&d["seen"]),
        parts: d["partitions"].as_array().map(|a| a.iter().map(part).collect()).unwrap_or_default(),
    };
    v.as_array().map(|a| a.iter().map(disk).collect()).unwrap_or_default()
}

/// An NTFS partition's state as the install program's `--probe` gives it (install_system::ntfs::Ntfs::to_py), None when it
/// was not read.
fn parse_ntfs(v: &serde_json::Value) -> Option<install_system::ntfs::Ntfs> {
    Some(install_system::ntfs::Ntfs {
        used: i128::from(v["used"].as_u64()?),
        min: i128::from(v["min"].as_u64()?),
        windows: v["windows"].as_bool().unwrap_or(false),
        refused: v["refused"].as_str().map(str::to_string),
    })
}

/// A disk by its model and size, as a screen reader names it on the Disk page ("Sample NVMe 1TB, 932 GB").
fn disk_name(d: &Disk) -> String {
    format!("{}, {}", if d.model.is_empty() { "Disk" } else { &d.model }, human_size(d.size))
}

/// The same, with its device when another of `disks` has the same model and size.
fn disk_among(d: &Disk, disks: &[Disk]) -> String {
    let name = disk_name(d);
    let alike = disks.iter().any(|o| o.path != d.path && disk_name(o) == name);
    if alike {
        format!("{name} ({})", d.path)
    } else {
        name
    }
}

impl Disk {
    /// Whether `other`, listed under the same device later, is still this disk with the same partitions.
    fn same_as(&self, other: &Disk) -> bool {
        let parts = |d: &Disk| d.parts.iter().map(|p| (p.number, p.start, p.size, p.fstype.clone(), p.label.clone())).collect::<Vec<_>>();
        let whole = |d: &Disk| (d.model.clone(), d.size, d.table.clone(), d.fstype.clone(), d.seen.clone());
        whole(self) == whole(other) && parts(self) == parts(other)
    }
}

/// Names in a sentence: "A", "A and B", "A, B, and C".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

/// A password shorter than this gets a hint on the Account page (`SHORT_PASSWORD`).
const GOOD_LENGTH: usize = 8;
const SHORT_PASSWORD: &str = "This password is short and easy to guess. 8 or more characters is safer";

/// What tells one disk from another on the Disk page and in the erase question: its device, how it is connected, whether it
/// is removable and what is on it ("/dev/nvme0n1 · NVMe · Windows (NTFS 400 GB), Recovery, EFI"). Two disks of the same model
/// differ at least in their device.
fn describe_disk(d: &Disk) -> String {
    let mut words = vec![d.path.clone()];
    words.extend(transport_name(&d.transport));
    if d.removable {
        words.push("removable".into());
    }
    words.push(partitions::contents(&d.holds()));
    words.join(" · ")
}

fn run_lines(cmd: &str, args: &[&str]) -> Vec<String> {
    Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// What is said of the encryption's password, as OWN are kept with a password of their own.
fn password_note(own: &[String]) -> String {
    let own = match own {
        [] => String::new(),
        [one] => format!(" {one} keeps its own password."),
        some => format!(" {} keep their own passwords.", listed(some)),
    };
    format!("You'll enter this password every time your computer starts. If you forget it, your data can't be recovered.{own}")
}

/// The same place while encryption is off.
const NOT_ENCRYPTED: &str = "Without this, anyone who has your computer can read your files.";

/// What an encrypted install says of the mount points OPEN, whose partitions it keeps.
fn kept_open(open: &[String]) -> String {
    match open {
        [one] => format!("{one} is kept as it is and isn't encrypted"),
        some => format!("{} are kept as they are and aren't encrypted", listed(some)),
    }
}

/// The warning for an encrypted disk with a keyboard that is not plain US: the boot menu (GRUB) reads the password with the US
/// layout, so letters that sit elsewhere on this keyboard come out differently there. None for US, and with systemd-boot,
/// whose start-up image asks for the password with the keyboard chosen (the new system's vconsole.conf).
fn boot_layout_note(loader: Loader, layout: &str, variant: &str) -> Option<String> {
    if loader == Loader::SystemdBoot || layout == "us" && variant.is_empty() {
        return None;
    }
    Some(format!(
        "At startup, you enter this password before the system knows your keyboard. It's read as if your keyboard were US English, not \
         {}. Use letters and numbers that are in the same place on both (or switch your keyboard to US while you type it). Otherwise, it \
         won't unlock the disk.",
        if variant.is_empty() { layout.to_string() } else { format!("{layout} ({variant})") }
    ))
}

/// How the new system and Windows start once it is installed beside Windows: GRUB's menu offers both at each start; systemd-boot's menu
/// is hidden (Windows is in it), on a boot partition of its own (YGG-443).
fn beside_windows_start(loader: Loader, os: &str) -> String {
    match loader {
        Loader::Grub => format!("Each time your computer starts, you can choose {os} or Windows."),
        Loader::SystemdBoot => {
            "A 1 GB boot partition is created, too. To choose Windows, hold the space bar while your computer starts.".into()
        }
    }
}

fn keymaps() -> Vec<String> {
    let mut v = run_lines("localectl", &["list-x11-keymap-layouts"]);
    if v.is_empty() {
        v = ["us", "gb", "de", "fr", "es", "it", "se", "no", "dk", "fi", "nl", "pt", "br", "ca", "ch", "pl", "cz", "ru", "jp"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    }
    v
}

/// How the letters are arranged: what people know a keyboard by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum KbType {
    Qwerty,
    Qwertz,
    Azerty,
    Dvorak,
    Colemak,
    Other,
}

const KB_TYPES: [(KbType, &str, &str); 6] = [
    (KbType::Qwerty, "QWERTY", "Most keyboards"),
    (KbType::Qwertz, "QWERTZ", "German, Swiss, Czech, Hungarian…"),
    (KbType::Azerty, "AZERTY", "French, Belgian"),
    (KbType::Dvorak, "Dvorak", "Arranged so your fingers move less"),
    (KbType::Colemak, "Colemak", "Like QWERTY, with the most-used letters on the home row"),
    (KbType::Other, "Other alphabets", "Cyrillic, Greek, Arabic, Hebrew, Indic, Thai…"),
];

/// One keyboard to choose: an XKB layout, maybe with a variant (Dvorak and Colemak are variants of a layout).
#[derive(Clone, Debug, PartialEq)]
struct KbChoice {
    layout: String,
    variant: String,
    name: String,
    kind: KbType,
}

impl KbChoice {
    fn key(&self) -> String {
        format!("{}|{}", self.layout, self.variant)
    }
    fn label(&self) -> String {
        if self.variant.is_empty() {
            format!("{}   ({})", self.name, self.layout)
        } else {
            format!("{}   ({}, {})", self.name, self.layout, self.variant)
        }
    }
}

/// The arrangement a layout's letters follow (its default variant).
fn layout_kind(code: &str) -> KbType {
    const AZERTY: [&str; 2] = ["fr", "be"];
    const QWERTZ: [&str; 11] = ["de", "at", "ch", "cz", "sk", "hu", "si", "hr", "ba", "li", "lu"];
    const OTHER_SCRIPTS: [&str; 37] = [
        "ru", "ua", "by", "bg", "mk", "rs", "mn", "kz", "kg", "tj", "uz", "gr", "il", "ara", "eg", "iq", "sy", "ir", "af", "pk", "in",
        "bd", "np", "lk", "th", "la", "kh", "mm", "bt", "ge", "am", "et", "er", "mv", "ma", "jo", "tm",
    ];
    if AZERTY.contains(&code) {
        KbType::Azerty
    } else if QWERTZ.contains(&code) {
        KbType::Qwertz
    } else if OTHER_SCRIPTS.contains(&code) {
        KbType::Other
    } else {
        KbType::Qwerty
    }
}

/// Everything there is to choose, from the XKB list (base.lst): each layout, plus its Dvorak and Colemak variants and the two
/// international US ones many people type with. `available` (localectl's layouts) limits it when not empty.
fn keyboard_choices(lst: &str, available: &[String]) -> Vec<KbChoice> {
    let mut section = "";
    let mut names = std::collections::HashMap::new();
    let mut out = vec![];
    let ok = |l: &str| available.is_empty() || available.iter().any(|a| a == l);
    for line in lst.lines() {
        if let Some(h) = line.strip_prefix("! ") {
            section = if h.trim() == "layout" {
                "layout"
            } else if h.trim() == "variant" {
                "variant"
            } else {
                ""
            };
            continue;
        }
        let Some((code, rest)) = line.trim().split_once(char::is_whitespace) else { continue };
        let rest = rest.trim();
        match section {
            "layout" if ok(code) => {
                names.insert(code.to_string(), rest.to_string());
                out.push(KbChoice { layout: code.into(), variant: String::new(), name: rest.into(), kind: layout_kind(code) });
            }
            "variant" => {
                let Some((layout, name)) = rest.split_once(": ") else { continue };
                if !ok(layout) {
                    continue;
                }
                let kind = if name.contains("Dvorak") {
                    KbType::Dvorak
                } else if name.contains("Colemak") {
                    KbType::Colemak
                } else if layout == "us" && (code == "intl" || code == "altgr-intl") {
                    KbType::Qwerty
                } else {
                    continue;
                };
                out.push(KbChoice { layout: layout.into(), variant: code.into(), name: name.into(), kind });
            }
            _ => {}
        }
    }
    out.sort_by_key(|c| c.name.to_lowercase());
    out
}

/// The live session types with this keyboard from now on (the compositor's keyboard layout, set through yggdrasil-wm), so the
/// box on the page tries the layout chosen. Asked on a thread of its own, so the page never waits for it.
fn try_keyboard(c: &KbChoice) {
    let (layout, variant) = (c.layout.clone(), c.variant.clone());
    std::thread::spawn(move || {
        if let Some(d) = yggdrasil_wm::Desk::detect() {
            d.set_keyboard(&layout, &variant);
        }
    });
}

/// The live system's own time zone (what the medium was set to), as the first guess. No location service is asked.
fn current_timezone() -> String {
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| p.to_string_lossy().split("zoneinfo/").nth(1).map(str::to_string))
        .unwrap_or_else(|| "UTC".into())
}

fn os_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("NAME=").map(|v| v.trim_matches('"').to_string()))
        .unwrap_or_else(|| "the system".into())
}

struct App {
    page: Page,
    /// The Appearance page: the desktop's layout (macOS-style unless Windows-style is chosen), the fonts to choose from as found
    /// on the medium, and the chosen ones' ids (yggdrasil_conf::fonts).
    layout: yggdrasil_conf::DesktopLayout,
    font_found: Vec<yggdrasil_ui::fonts::Found>,
    font: &'static str,
    font_mono: &'static str,
    command: Option<Vec<String>>,
    os: String,
    languages: languages::Languages,
    /// What is typed in the search over the languages.
    language_search: String,
    locale: String,
    kb_choices: Vec<KbChoice>,
    kb_type: KbType,
    keymap: String,
    keymap_variant: String,
    test_text: String,
    /// The time zone page: the map and the list (yggdrasil-tzpicker, the same as Settings').
    zones: yggdrasil_tzpicker::Picker,
    zone: String,
    disks: Vec<Disk>,
    disk: Option<String>,
    /// How to install onto it: erase it, beside Windows, or partitions by hand.
    way: Way,
    /// Whether the way to install is chosen: by the person, or for them on a disk that holds nothing (`choose_disk`).
    mode_chosen: bool,
    /// The free space installing beside Windows needs (the OS's `min_size_gb`: what Erase needs of a whole disk).
    min_bytes: u64,
    /// The OS's boot loader (its installer integration's `boot_loader`): GRUB, or systemd-boot with a boot partition beside
    /// Windows.
    boot_loader: Loader,
    /// What the OS keeps on / (its installer integration's `on_root`): no partition of its own is offered for it.
    on_root: Vec<String>,
    /// What this computer says of Secure Boot, when the OS has the install set it up (its integration's `secure_boot`).
    secure_boot: Option<secure_boot::Here>,
    manual: partitions::Layout,
    /// Beside Windows without enough free space (YGG-309): the room chosen for the new system when Windows' partition is shrunk
    /// (None: the suggestion), the install program's `--probe` of the chosen disk while it runs, and a probe that failed (the
    /// disk, why).
    shrink_to: Option<u64>,
    probe: Option<Probe>,
    probe_failed: Option<(String, String)>,
    disk_error: Option<String>,
    encrypt: bool,
    crypt_pw: String,
    crypt_pw2: String,
    name: String,
    login: String,
    login_touched: bool,
    /// What the Account page checks the account name against besides root, live and greeter: the OS's reserved names and
    /// this system's account database (on the live medium the image's accounts, which the new system has too), the last
    /// answer kept so the database is not asked every frame.
    reserved_logins: HashSet<String>,
    account_exists: fn(&str) -> bool,
    known_account: std::cell::RefCell<Option<(String, bool)>>,
    hostname: String,
    pw: String,
    pw2: String,
    /// The browsers offered (empty: no Browsers page), those chosen (in the list's order) and the default one.
    browsers: Vec<Browser>,
    chosen_browsers: Vec<String>,
    default_browser: String,
    /// The OS's optional parts (empty: no such page), the page's title and line under it, and those chosen.
    extras: Vec<Extra>,
    extras_title: String,
    extras_intro: String,
    chosen_extras: Vec<String>,
    reports: Option<Receiver<Report>>,
    /// The Disk page was confirmed: the install program prepares the disk and copies the system while the later pages are
    /// answered (a two-part plan); its standard input, for the rest of the plan at Install.
    started: bool,
    rest_to: Option<std::sync::Arc<std::sync::Mutex<Option<std::process::ChildStdin>>>>,
    /// The install program runs (the disk part or the install), until it has ended.
    running: bool,
    /// Closing the window while it runs: the question on screen, or the stop under way (YGG-268).
    close_ask: Option<CloseAsk>,
    /// Since when the "Stopping the install" note is shown, and how long it waits for the install program before it offers
    /// to close anyway (YGG-302: a program that hangs would otherwise keep the window forever); once that was chosen, the
    /// window closes with the program still running.
    stopping_since: Option<std::time::Instant>,
    stop_patience: std::time::Duration,
    close_anyway: bool,
    /// Steps 1 to 7 are done (READY).
    ready: bool,
    /// The Disk page's question before the disk work is on screen.
    confirm_erase: bool,
    step: (usize, usize, String),
    /// The step the install program last said how much of is done, and how much (`bar`).
    progress: (usize, f32),
    /// What it is doing, by its last INFO or PROGRESS line.
    doing: String,
    log: Vec<Report>,
    failed: Option<String>,
    /// Every line the install program wrote (standard output and error) and the window's own lines about it, kept across tries
    /// (Back after a failure keeps it), bounded; and the failure and Done pages' "Save the log" once it was clicked.
    install_log: Arc<Mutex<install_log::Log>>,
    save_log: Option<LogSave>,
    /// Why Restart now on the Done page did not restart the computer.
    not_restarted: restart::Why,
    /// The passwords the install program was given, which a saved log does not have in it (`remember_passwords`).
    passwords: Vec<String>,
    /// The Network step: what NetworkManager sees, a join under way, whether the step is skipped (online by cable).
    net: network::Net,
    /// Where the Network step returns to after a join, when it was opened from a later page (a USB Wi-Fi adapter plugged in).
    return_to: Option<Page>,
    /// Getting the install's downloads ready while the person chooses (the install program's --prefetch).
    prefetch: prefetch::Prefetch,
    /// The updates that the install program fetches meanwhile, and the question at the Install click when some are missing.
    updates: updates::Updates,
    /// The install program's check of the medium (`--check-medium`, started as the window opens when the OS asks for it): its
    /// standard input, held while the window is open; closing the window stops the check.
    medium_check: Option<std::process::ChildStdin>,
    /// Why that check failed, when it did (YGG-294): said quietly on the Summary (the install goes on without the check).
    medium_problem: Arc<Mutex<Option<String>>>,
    /// This computer's graphics chips and their drivers, as the OS's program names them (the Summary).
    graphics: Arc<Mutex<graphics::Graphics>>,
    /// The install program's `--preflight` (YGG-272): step 1's checks, asked before anything is agreed. Without a plan as the
    /// window opens (the computer started in legacy mode: said on the Welcome page), and with the Disk page's plan before the
    /// question that starts the disk work (a damaged medium, a mounted disk, a layout that does not fit: said on the Disk page).
    computer_check: Option<Receiver<Report>>,
    computer_problem: Option<String>,
    disk_check: Option<Receiver<Report>>,
    /// The plan the running disk check was started for: its answer opens the question only while the choices are still the same and the
    /// Disk page is still shown.
    disk_check_for: Option<serde_json::Value>,
    /// The latest `INFO` line of the running disk check (what it is checking), shown beside Next while it runs.
    disk_check_info: Option<String>,
    disk_problem: Option<String>,
    /// The disks that were taken out, or are others now, while something was chosen on them by hand.
    disk_lost: Option<String>,
    /// The folder the power supplies are read under ("/"; None in `--demo`, where nothing is read), the looks at them while
    /// the note can show, and whether the computer ran on its battery at the last one.
    power_root: Option<std::path::PathBuf>,
    power_looks: Option<watching::Watching<bool>>,
    on_battery: bool,
    /// The fields the person has been in and left: one left empty says what it needs, one not reached yet does not.
    left_fields: HashSet<Field>,
    /// Where the keyboard goes next; what the window showed in the last frame, and what had the keyboard before a question
    /// opened over it (`move_keyboard`).
    keyboard: Keyboard,
    view: Option<keyboard::View>,
    before_question: Option<egui::Id>,
    /// Screenshots only (`--demo PAGE`): sample disks and names, and nothing can be installed.
    demo: bool,
}

/// The sample computer of `--demo`: a 1 TB disk with Windows on it and an empty 512 GB one.
fn demo_disks() -> Vec<Disk> {
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    let part = |n: u32, start: u64, size: u64, fs: &str, label: &str, efi: bool| partitions::Part {
        path: format!("/dev/nvme0n1p{n}"),
        number: n,
        start,
        size,
        fstype: fs.into(),
        label: label.into(),
        efi,
        mounted: false,
        // as the live user sees it: the install program reads a FAT's free space and NTFS only as root
        recovery: None,
        fs_free: None,
        ntfs: None,
        windows_boot: efi.then_some(true),
        extended_end: None,
    };
    vec![
        Disk {
            path: "/dev/nvme0n1".into(),
            size: 1_000_204_886_016,
            model: "Sample NVMe 1TB".into(),
            removable: false,
            transport: "nvme".into(),
            big_enough: true,
            sector: 512,
            table: "gpt".into(),
            fstype: String::new(),
            label: String::new(),
            seen: "seen".into(),
            parts: vec![
                part(1, MIB, 300 * MIB, "vfat", "SYSTEM", true),
                part(2, 301 * MIB, 16 * MIB, "", "", false),
                part(3, 317 * MIB, 400 * GIB, "ntfs", "Windows", false),
                part(4, 317 * MIB + 400 * GIB, 750 * MIB, "ntfs", "Recovery", false),
            ],
        },
        Disk {
            path: "/dev/sda".into(),
            size: 512_110_190_592,
            model: "Sample SSD 512GB".into(),
            removable: false,
            transport: "sata".into(),
            big_enough: true,
            sector: 512,
            table: String::new(),
            fstype: String::new(),
            label: String::new(),
            seen: "seen".into(),
            parts: vec![],
        },
    ]
}

impl App {
    /// `--demo welcome|network|network-hidden|error-network-password-refused|error-network-password-short|keyboard|timezone|disk|disk-beside|disk-beside-full|disk-beside-shrink|disk-beside-shrink-ask|disk-beside-refused|disk-manual|disk-manual-full|disk-manual-shrink|disk-erase|disk-erase-battery|disk-bitlocker|disk-bitlocker-erase|disk-none|account|error-account-passwords-differ|browsers|summary|summary-beside|summary-beside-shrink|summary-battery|summary-started|installing|done|failed|close`:
    /// a page filled with sample choices, for screenshots (`disk-bitlocker`: the sample Windows encrypted with BitLocker; `disk-none`: no disk found; `-full`:
    /// Windows takes all of the sample disk but 5 GB, too little to install beside it; `-shrink`: the same disk, its Windows read
    /// as root (180 GB used) and shrunk to give 325 GB, `-ask` with the question before the disk work; `-refused`: the same,
    /// Windows hibernated; `summary-battery`: a laptop without its charger; `summary-started`, `installing`, `done`, `failed`: the
    /// install under way, `demo_reports`; `close`: the question when the window is closed while the system is copied). Made-up
    /// networks too: NetworkManager is never asked and nothing is joined.
    /// (`--demo already-running` is the second window's, `main`.)
    fn demo(&mut self, what: &str) {
        self.demo = true;
        self.power_root = None;
        self.on_battery = matches!(what, "disk-erase-battery" | "summary-battery");
        self.net = network::Net::new(network::DEMO);
        self.prefetch = prefetch::Prefetch::new(None, prefetch::start_with_pkexec, self.install_log.clone());
        if what.starts_with("summary-updates") {
            // updates are only fetched with a network
            self.net.backend.adapters = network::demo_joined;
        }
        self.net.snap = Some((self.net.backend.adapters)());
        if what == "network-hidden" {
            // the hidden network's form, filled in, with this computer's real address chosen (made-up names and addresses)
            self.net.form = Some(yggdrasil_netjoin::join::Request {
                ssid: "Example-Hidden".into(),
                password: "sample-password".into(),
                hidden: true,
                secured: true,
                real_address: true,
            });
            self.net.scroll_to_form = 2;
        }
        if what == "error-network-password-refused" {
            // the network did not take the password: its form is still open, to try another
            self.net.demo_not_joined("Example-5G", "", REFUSED);
        }
        if what == "error-network-password-short" {
            self.net.demo_not_joined("Example-5G", "sample", TOO_SHORT);
        }
        self.disks = demo_disks();
        if what.starts_with("disk-bitlocker") {
            // BitLocker hides the volume's own label
            let windows = &mut self.disks[0].parts[2];
            windows.fstype = "BitLocker".into();
            windows.label = String::new();
        }
        let shrink = what.contains("-shrink");
        if what.ends_with("-full") || shrink || what == "disk-beside-refused" {
            // Windows' C: takes all of the disk but 5 GB, its recovery partition after it
            const MIB: u64 = 1 << 20;
            let d = &mut self.disks[0];
            let (c, recovery) = (d.parts[2].start, d.parts[3].size);
            let size = (d.size - MIB - (5 << 30) - recovery - c) / MIB * MIB;
            d.parts[2].size = size;
            d.parts[3].start = c + size;
        }
        if shrink || what == "disk-beside-refused" {
            // Windows' C: as the install program's --probe read it as root: 180 GB used, or hibernated
            let refused = (what == "disk-beside-refused").then(|| install_system::ntfs::Refusal::Hibernated.words());
            self.disks[0].parts[2].ntfs = Some(install_system::ntfs::Ntfs { used: 180 << 30, min: 170 << 30, windows: true, refused });
            // 325 GB for the new system: Windows' 925 GB C: shrinks to 600 GB
            self.shrink_to = shrink.then_some(325 << 30);
        }
        self.disk = Some("/dev/nvme0n1".into());
        // (as a click on the disk does)
        self.manual = partitions::Layout::new(self.boot_loader, "/dev/nvme0n1");
        if what == "disk-none" {
            // a computer whose drive the firmware keeps behind RAID, Intel RST or VMD: the list is read and empty
            self.disks.clear();
            self.disk = None;
        }
        // the sample disk holds Windows: `--demo disk` shows the page before the way to install is chosen, the others after
        self.mode_chosen = !matches!(what, "disk" | "disk-bitlocker" | "disk-none");
        self.crypt_pw = "sample-passphrase".into();
        self.crypt_pw2 = self.crypt_pw.clone();
        self.name = "Example User".into();
        self.login = "example".into();
        self.login_touched = true;
        self.hostname = "example-pc".into();
        self.pw = "sample-password".into();
        self.pw2 = if what == "error-account-passwords-differ" { "another-password".into() } else { self.pw.clone() };
        self.zone = "America/Denver".into();
        if what == "disk-manual" || what == "summary" {
            let d = &self.disks[0];
            let end = d.parts.iter().map(|p| p.start + p.size).max().unwrap_or(0);
            let free = (d.size - end - (1 << 20)) / (1 << 20) * (1 << 20);
            self.manual = partitions::Layout::one(&d.path, partitions::Manual::beside(&d.parts, end, free, self.boot_loader));
        }
        if what == "disk-manual-shrink" {
            // Windows' C: chosen among the partitions and shrunk to 600 GB, nothing made in the room yet
            if let Some(partitions::Beside::Shrink { windows, to, .. }) = self.beside() {
                self.manual = partitions::Layout::new(self.boot_loader, "/dev/nvme0n1");
                let here = self.manual.here();
                here.shrink = Some((windows.clone(), to));
                here.selected = Some(windows);
            }
        }
        if what.starts_with("disk-two") || what == "summary-two" {
            // the system on the empty disk, /home in the free space beside Windows on the other
            const MIB: u64 = 1 << 20;
            let new = |mount: &str, fs: &str| Some(partitions::Use { mount: mount.into(), format: Some(fs.into()) });
            let (home, system) = (&self.disks[0], &self.disks[1]);
            self.disk = Some(system.path.clone());
            self.manual = partitions::Layout::new(self.boot_loader, &system.path);
            let m = self.manual.here();
            m.new_table = true;
            m.add(MIB, 2048 * MIB, new("/boot/efi", "vfat"));
            m.add(2049 * MIB, (system.size / MIB - 2050) * MIB, new("/", "btrfs"));
            let end = home.parts.iter().map(|p| p.start + p.size).max().unwrap_or(0);
            self.manual.show(&home.path);
            self.manual.here().add(end, (home.size - end - MIB) / MIB * MIB, new("/home", "ext4"));
        }
        self.way = match what {
            "disk-two" | "disk-two-ask" | "summary-two" | "disk-manual" | "disk-manual-full" | "disk-manual-shrink" | "summary" => {
                Way::Manual
            }
            "disk-beside" | "disk-beside-full" | "summary-beside" => Way::Beside,
            "disk-beside-shrink" | "disk-beside-shrink-ask" | "disk-beside-refused" | "summary-beside-shrink" => Way::Beside,
            _ => Way::Erase,
        };
        // the reserved names of the sample OS (Labyrinth's, beside the sample optional parts below) when the system has none
        if self.reserved_logins.is_empty() {
            self.reserved_logins = ["sarina", "heimdall"].iter().map(|s| s.to_string()).collect();
        }
        if self.extras.is_empty() {
            self.set_extras(parse_extras(r#"{"title":"AI and security","intro":"Optional. Both can be added or removed later in Agora.","extras":[{"id":"sarina","name":"Sarina","note":"Your local AI assistant","chosen":true},{"id":"heimdall","name":"Heimdall","note":"Watches your computer for attacks"}]}"#, &|_| false, &Hardware::default(), ""));
        }
        if self.browsers.is_empty() {
            self.set_browsers(parse_browsers(r#"{"browsers":[{"id":"vivaldi","name":"Vivaldi","note":"Chromium-based, very customizable","chosen":true},{"id":"firefox","name":"Firefox","note":"Mozilla's browser"},{"id":"librewolf","name":"LibreWolf","note":"Firefox, hardened for privacy"}]}"#, &|_| false));
        }
        self.page = match what {
            "browsers" => Page::Browsers,
            "extras" => Page::Extras,
            "network" | "network-hidden" | "error-network-password-refused" | "error-network-password-short" => Page::Network,
            "keyboard" => Page::Keyboard,
            "appearance" | "font" => Page::Appearance,
            "timezone" => Page::TimeZone,
            "disk"
            | "disk-beside"
            | "disk-beside-full"
            | "disk-beside-shrink"
            | "disk-beside-shrink-ask"
            | "disk-beside-refused"
            | "disk-manual"
            | "disk-manual-full"
            | "disk-manual-shrink"
            | "disk-two"
            | "disk-two-ask"
            | "disk-erase"
            | "disk-erase-battery"
            | "disk-bitlocker"
            | "disk-bitlocker-erase"
            | "disk-none" => Page::Disk,
            "account" | "error-account-passwords-differ" => Page::Account,
            "summary"
            | "summary-graphics"
            | "summary-two"
            | "summary-beside"
            | "summary-beside-shrink"
            | "summary-battery"
            | "summary-started" => Page::Summary,
            "summary-updates" | "summary-updates-waiting" => Page::Summary,
            // `done` and `failed` leave it as an install does, by what is reported
            "installing" | "done" | "failed" => Page::Installing,
            _ => Page::Welcome,
        };
        // the Disk page's question before the disk work starts
        self.confirm_erase =
            matches!(what, "disk-erase" | "disk-erase-battery" | "disk-bitlocker-erase" | "disk-beside-shrink-ask" | "disk-two-ask");
        // the Summary is only reached once the Disk page is confirmed: the disk part is running or done
        if self.page == Page::Summary {
            self.started = true;
            self.ready = what != "summary-started";
            if what == "summary-graphics" {
                let said =
                    "Intel, driver Mesa (vulkan-intel)\nNVIDIA, no driver\nNOTE: This NVIDIA card is older than its driver supports.";
                self.graphics = Arc::new(Mutex::new(graphics::read(said)));
            }
        }
        self.demo_reports(what);
        // the window closed while the system is copied (the disk part, during the Account page)
        if what == "close" {
            self.page = Page::Account;
            self.started = true;
            self.running = true;
            self.step = (5, 10, "Copying the system".into());
            self.close_ask = Some(CloseAsk::Ask);
        }
    }

    /// The sample pages of an install under way (YGG-277): the lines the install program has written by then, read and taken in as
    /// its own are (`parse_report`, `poll`). No program runs (`running` stays off, so closing the window asks nothing).
    fn demo_reports(&mut self, what: &str) {
        let (last, more): (usize, &[&str]) = match what {
            // during the copy, as the last questions are answered
            "summary-started" => (5, &["INFO copied 40%"]),
            // Install was clicked before all updates were there, and the person waits for them
            "summary-updates" | "summary-updates-waiting" => (7, &["READY", "UPDATES 46 80 310000000 744000000"]),
            // Install was clicked, and a browser is fetched
            "installing" => (8, &["INFO downloading and installing Vivaldi"]),
            "done" => (10, &["DONE 0"]),
            "failed" => (
                5,
                &[
                    "INFO copied 40%",
                    "ERROR couldn't copy the system: there isn't enough free space on the disk. unsquashfs said: Write on output file \
                     failed because No space left on device",
                ],
            ),
            _ => return,
        };
        self.started = true;
        let steps = install_system::install::STEPS;
        let mut lines = vec![];
        for (i, text) in steps.iter().enumerate().take(last) {
            if i == 7 {
                lines.push("READY".to_string());
            }
            lines.push(format!("STEP {} {} 0 {text}", i + 1, steps.len()));
        }
        lines.extend(more.iter().map(|l| l.to_string()));
        let (tx, rx) = channel();
        for r in lines.iter().filter_map(|l| parse_report(l)) {
            let _ = tx.send(r);
        }
        self.reports = Some(rx);
        self.poll();
        self.updates.ask = match what {
            "summary-updates" => Some(updates::Ask::Ask),
            "summary-updates-waiting" => Some(updates::Ask::Waiting),
            _ => None,
        };
    }

    fn new() -> App {
        let command = yggdrasil_conf::integrations::first("installer").and_then(|i| i.command("command"));
        let os = os_name();
        let settings = os_settings();
        let install_log: Arc<Mutex<install_log::Log>> = Default::default();
        let mut app = App {
            page: Page::Welcome,
            layout: yggdrasil_conf::DesktopLayout::MacOs,
            // tests choose their fonts; the build machine's own fonts must not add fonts to their Appearance page
            font_found: if cfg!(test) { Vec::new() } else { yggdrasil_ui::fonts::find_choices() },
            font: yggdrasil_conf::fonts::SANS[0].id,
            font_mono: yggdrasil_conf::fonts::MONO[0].id,
            command,
            hostname: os
                .to_lowercase()
                .split_whitespace()
                .next()
                .unwrap_or("computer")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect(),
            os,
            languages: languages::Languages::system(),
            language_search: String::new(),
            locale: "en_US.UTF-8".into(),
            kb_choices: keyboard_choices(&std::fs::read_to_string("/usr/share/X11/xkb/rules/base.lst").unwrap_or_default(), &keymaps()),
            kb_type: KbType::Qwerty,
            keymap: "us".into(),
            keymap_variant: String::new(),
            test_text: String::new(),
            zones: yggdrasil_tzpicker::Picker::new(std::sync::Arc::new(yggdrasil_tzpicker::Catalog::system(&current_timezone()))),
            zone: current_timezone(),
            disks: vec![],
            disk: None,
            way: Way::Erase,
            mode_chosen: false,
            min_bytes: u64::try_from(settings.min_bytes).unwrap_or(u64::MAX),
            boot_loader: settings.boot_loader,
            on_root: settings.on_root,
            // (the tests say themselves what the computer is)
            secure_boot: if cfg!(test) {
                None
            } else {
                secure_boot_here(settings.secure_boot, "/", &install_system::install::Host::real())
            },
            manual: partitions::Layout::default(),
            shrink_to: None,
            probe: None,
            probe_failed: None,
            disk_error: None,
            encrypt: true,
            crypt_pw: String::new(),
            crypt_pw2: String::new(),
            name: String::new(),
            login: String::new(),
            login_touched: false,
            reserved_logins: settings.reserved_extra,
            account_exists: install_system::sys::account_exists,
            known_account: Default::default(),
            pw: String::new(),
            pw2: String::new(),
            browsers: vec![],
            chosen_browsers: vec![],
            default_browser: String::new(),
            extras: vec![],
            extras_title: String::new(),
            extras_intro: String::new(),
            chosen_extras: vec![],
            reports: None,
            started: false,
            rest_to: None,
            running: false,
            close_ask: None,
            stopping_since: None,
            stop_patience: STOP_PATIENCE,
            close_anyway: false,
            ready: false,
            confirm_erase: false,
            step: (0, 0, String::new()),
            progress: (0, 0.0),
            doing: String::new(),
            log: vec![],
            failed: None,
            install_log: install_log.clone(),
            save_log: None,
            not_restarted: restart::Why::default(),
            passwords: vec![],
            net: network::Net::new(if cfg!(test) { network::NOTHING } else { network::SYSTEM }),
            return_to: None,
            updates: updates::Updates::default(),
            // only when the OS asks for it (`prefetch = yes` in its installer integration): it runs the install program as root
            prefetch: prefetch::Prefetch::new(
                yggdrasil_conf::integrations::first("installer")
                    .filter(|i| i.get("prefetch") == Some("yes"))
                    .and_then(|i| i.command("command")),
                prefetch::start_with_pkexec,
                install_log,
            ),
            medium_check: None,
            medium_problem: Default::default(),
            graphics: Default::default(),
            computer_check: None,
            computer_problem: None,
            disk_check: None,
            disk_check_for: None,
            disk_check_info: None,
            disk_problem: None,
            disk_lost: None,
            power_root: Some("/".into()),
            power_looks: None,
            on_battery: false,
            left_fields: HashSet::new(),
            keyboard: Keyboard::default(),
            view: None,
            before_question: None,
            demo: false,
        };
        app.note(format!("yggdrasil-installer {} on {}", env!("CARGO_PKG_VERSION"), app.os));
        let list = yggdrasil_conf::integrations::first("installer").and_then(|i| i.get("browsers").map(str::to_string));
        app.set_browsers(
            list.and_then(|f| std::fs::read_to_string(f).ok())
                .map(|t| parse_browsers(&t, &installed(std::path::Path::new("/var/lib/pacman/local"))))
                .unwrap_or_default(),
        );
        let extras = yggdrasil_conf::integrations::first("installer").and_then(|i| i.get("extras").map(str::to_string));
        if let Some(t) = extras.and_then(|f| std::fs::read_to_string(f).ok()) {
            // the kernel command line: the medium's boot entry with speech says accessibility=on
            let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
            app.set_extras(parse_extras(&t, &|p| std::path::Path::new(p).exists(), &Hardware::read(std::path::Path::new("/")), &cmdline));
        }
        let args: Vec<String> = std::env::args().collect();
        if let Some(i) = args.iter().position(|a| a == "--demo") {
            app.command = None;
            app.demo(args.get(i + 1).map(String::as_str).unwrap_or("welcome"));
            return app;
        }
        app.load_disks();
        app
    }

    /// Starts the install program's check of the medium (`pkexec COMMAND --check-medium`) when the OS's installer integration
    /// asks for it: the image is read and checked while the pages are answered, at the lowest priority and only when memory
    /// holds it, and the install refuses a damaged medium before the disk is touched (docs/INSTALLER.md). Not for `--demo`.
    fn start_medium_check(&mut self) {
        if self.demo {
            return;
        }
        let Some(cmd) = medium_check_command(yggdrasil_conf::integrations::first("installer").as_ref()) else {
            return;
        };
        let argv: Vec<String> = std::iter::once("pkexec".to_string()).chain(cmd).chain(["--check-medium".to_string()]).collect();
        self.run_medium_check(&argv);
    }

    /// Asks the OS's program (`graphics` in its installer integration) which drivers this computer's graphics chips will get, as
    /// the window opens; the Summary shows the answer. It only looks, as the live user. Not for `--demo`.
    fn start_graphics(&mut self, ctx: &egui::Context) {
        let named = yggdrasil_conf::integrations::first("installer").and_then(|i| i.command("graphics"));
        if let Some(argv) = named.filter(|_| !self.demo) {
            self.ask_graphics(ctx, argv);
        }
    }

    fn ask_graphics(&mut self, ctx: &egui::Context, argv: Vec<String>) {
        let (log, graphics, ctx) = (self.install_log.clone(), self.graphics.clone(), ctx.clone());
        std::thread::spawn(move || {
            let said = graphics::ask(&argv);
            let line = match &said {
                Ok(g) => format!("graphics: {}", [&g.chips[..], &g.notes[..]].concat().join("; ")),
                Err(why) => format!("the graphics chips' drivers are not known ({}): {why}", argv.join(" ")),
            };
            *graphics.lock().unwrap_or_else(|p| p.into_inner()) = said.unwrap_or_default();
            if let Ok(mut l) = log.lock() {
                l.push(format!("installer: {line}"));
            }
            ctx.request_repaint();
        });
    }

    /// Runs `argv` as the check of the medium: its standard input held (closed when the window closes), what it writes on
    /// standard output and standard error into the log (YGG-294), and why it failed, if it did, for the Summary.
    fn run_medium_check(&mut self, argv: &[String]) {
        let child = Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                let why = format!("it couldn't be started: {e}");
                self.note(format!("the check of the medium: {why}"));
                *self.medium_problem.lock().unwrap_or_else(|p| p.into_inner()) = Some(why);
                return;
            }
        };
        self.note(format!("started {}", argv.join(" ")));
        self.medium_check = child.stdin.take();
        let (log, problem) = (self.install_log.clone(), self.medium_problem.clone());
        std::thread::spawn(move || {
            let why = follow_helper(child, "check-medium", &log, |_| {});
            if let Some(why) = why {
                if let Ok(mut l) = log.lock() {
                    l.push(format!("installer: the check of the medium failed: {why}"));
                }
                *problem.lock().unwrap_or_else(|p| p.into_inner()) = Some(why);
            }
        });
    }

    /// Asks the install program (`--preflight`, no plan, no root) whether this computer can be installed onto at all, as the window
    /// opens: a computer that started in legacy (CSM) mode is told so on the Welcome page instead of at step 1. Not for `--demo`.
    fn start_computer_check(&mut self, ctx: &egui::Context) {
        let Some(cmd) = self.command.clone().filter(|_| !self.demo) else { return };
        let argv: Vec<String> = cmd.into_iter().chain(["--preflight".to_string()]).collect();
        self.computer_check = Some(self.spawn_check(ctx, argv, String::new()));
    }

    /// The Disk page's Next: step 1's checks on the plan so far (what the Disk page's confirmation would send), as root, before
    /// the question that starts the disk work. A refusal is said on the Disk page; none opens the question.
    fn start_disk_check(&mut self, ctx: &egui::Context) {
        let Some(cmd) = self.command.clone() else { return };
        let argv: Vec<String> = std::iter::once("pkexec".to_string()).chain(cmd).chain(["--preflight".to_string()]).collect();
        self.run_disk_check(ctx, argv);
    }

    /// Runs `argv` as the disk check of the plan so far, for the disk chosen now.
    fn run_disk_check(&mut self, ctx: &egui::Context, argv: Vec<String>) {
        self.disk_problem = None;
        self.disk_lost = None;
        self.disk_check_info = None;
        let plan = self.first_part();
        self.disk_check = Some(self.spawn_check(ctx, argv, format!("{plan}\n")));
        self.disk_check_for = Some(plan);
    }

    /// Forgets a running disk check (another disk or way was chosen meanwhile): its late answer is never read. The check itself
    /// only reads, so it may finish on its own.
    fn drop_disk_check(&mut self) {
        self.disk_check = None;
        self.disk_check_for = None;
        self.disk_check_info = None;
    }

    /// Runs the install program with `argv` and `input` for a check, its reports into the returned channel.
    fn spawn_check(&self, ctx: &egui::Context, argv: Vec<String>, input: String) -> Receiver<Report> {
        let (tx, rx) = channel();
        let c = ctx.clone();
        let log = self.install_log.clone();
        std::thread::spawn(move || run_install(&argv, &input, None, &tx, &log, &|d| c.request_repaint_after(d)));
        rx
    }

    /// The checks' answers: the first refusal is kept, and the question opens when the Disk page's check ended without one.
    fn poll_checks(&mut self) {
        fn drain(rx: &Receiver<Report>) -> (Option<String>, Option<String>, bool) {
            let (mut problem, mut info, mut ended) = (None, None, false);
            while let Ok(r) = rx.try_recv() {
                match r {
                    Report::Error(e) => problem = problem.or(Some(e)),
                    Report::Info(i) if !i.trim().is_empty() => info = Some(i.trim().to_string()),
                    Report::Exited => ended = true,
                    _ => {}
                }
            }
            (problem, info, ended)
        }
        if let Some(rx) = &self.computer_check {
            let (problem, _, ended) = drain(rx);
            self.computer_problem = self.computer_problem.take().or(problem);
            if ended {
                self.computer_check = None;
            }
        }
        if let Some(rx) = &self.disk_check {
            let (problem, info, ended) = drain(rx);
            self.disk_problem = self.disk_problem.take().or(problem);
            if info.is_some() {
                self.disk_check_info = info;
            }
            if ended {
                // the answer is about the plan it was asked for: it opens the question only on the Disk page, for that plan
                let same = self.disk_check_for.as_ref() == Some(&self.first_part());
                let current = self.page == Page::Disk && same;
                if !same {
                    self.disk_problem = None;
                }
                self.drop_disk_check();
                self.confirm_erase = current && self.disk_problem.is_none();
            }
        }
    }

    /// The pages shown: the Network page unless the computer was online by cable as Welcome was left, the Browsers page only when
    /// the OS offers browsers, the optional parts' page only when it offers some.
    fn pages(&self) -> Vec<Page> {
        PAGES
            .iter()
            .copied()
            .filter(|p| {
                (*p != Page::Network || !self.net.skip_page)
                    && (*p != Page::Browsers || !self.browsers.is_empty())
                    && (*p != Page::Extras || !self.offered().is_empty())
            })
            .collect()
    }

    /// The page after `from` (Next). Leaving Welcome, the Network page is decided first (`network::Net::start_deciding`, then
    /// this once `decided`), so the page never disappears while it is on screen.
    fn next_page(&self, from: Page) -> Option<Page> {
        let pages = self.pages();
        pages.iter().position(|p| *p == from).and_then(|i| pages.get(i + 1)).copied()
    }

    /// The Network step opened from a later page (`from`): shown again (it may have been skipped), and back to `from` after a
    /// join or Next.
    fn open_network(&mut self, from: Page) -> Page {
        self.net.skip_page = false;
        self.net.new_adapter = false;
        self.return_to = Some(from);
        Page::Network
    }

    /// The page before `from` (Back).
    fn prev_page(&self, from: Page) -> Option<Page> {
        let pages = self.pages();
        // once the Disk page is confirmed the disk is being prepared: no way back to it (closing the installer starts over)
        pages.iter().position(|p| *p == from).filter(|i| *i > 0).map(|i| pages[i - 1]).filter(|p| !self.started || *p > Page::Disk)
    }

    /// The new system gets what an optional part needs, by the choices so far. (Another system's boot loader on the EFI partition also
    /// keeps the install from setting Secure Boot up; the install program sees that and leaves the part out then.)
    fn gets(&self, need: Need) -> bool {
        match need {
            Need::Encryption => self.encrypt,
            Need::SecureBoot => self.secure_boot.is_some_and(|here| {
                // (erasing the disk makes it btrfs)
                let layout = self.layout();
                let root = layout.as_ref().and_then(|m| m.root_format()).unwrap_or("btrfs");
                here.decide(self.boot_loader, &[], self.encrypt.then_some(root)) == secure_boot::Decision::SetUp
            }),
        }
    }

    /// The optional parts that can be used on the new system. A choice made for one that cannot is kept, for the way back, and counts for
    /// nothing meanwhile.
    fn offered(&self) -> Vec<&Extra> {
        self.extras.iter().filter(|e| e.needs.as_ref().is_some_and(|all| all.iter().all(|n| self.gets(*n)))).collect()
    }

    /// Those of them that are chosen.
    fn offered_chosen(&self) -> Vec<&Extra> {
        self.offered().into_iter().filter(|e| self.chosen_extras.contains(&e.id)).collect()
    }

    fn set_extras(&mut self, (title, intro, list): (String, String, Vec<Extra>)) {
        self.chosen_extras = list.iter().filter(|e| e.chosen).map(|e| e.id.clone()).collect();
        self.extras_title = title;
        self.extras_intro = intro;
        self.extras = list;
        self.extras_by_language();
    }

    /// The optional parts that belong to a language (a font for its letters) start chosen when the language or the keyboard is of
    /// that language, and only then. Asked when either of them changes, so a part switched by hand afterwards stays as it was put.
    fn extras_by_language(&mut self) {
        let spoken = self.locale.split(['_', '.', '@']).next().unwrap_or_default();
        let typed = match self.keymap.as_str() {
            "jp" => "ja",
            "kr" => "ko",
            "cn" | "tw" => "zh",
            _ => "",
        };
        let change: Vec<String> = self
            .extras
            .iter()
            .filter(|e| !e.languages.is_empty() && !e.chosen)
            .filter(|e| e.languages.iter().any(|l| l == spoken || l == typed) != self.chosen_extras.contains(&e.id))
            .map(|e| e.id.clone())
            .collect();
        change.iter().for_each(|id| self.toggle_extra(id));
    }

    fn toggle_extra(&mut self, id: &str) {
        if self.chosen_extras.iter().any(|c| c == id) {
            self.chosen_extras.retain(|c| c != id);
        } else {
            self.chosen_extras.push(id.to_string());
            let order: Vec<&String> = self.extras.iter().map(|e| &e.id).collect();
            self.chosen_extras.sort_by_key(|c| order.iter().position(|o| *o == c));
        }
    }

    fn set_browsers(&mut self, list: Vec<Browser>) {
        self.chosen_browsers = list.iter().filter(|b| b.chosen).map(|b| b.id.clone()).collect();
        self.default_browser = self.chosen_browsers.first().cloned().unwrap_or_default();
        self.browsers = list;
    }

    /// Choose or un-choose a browser; the default stays one of those chosen.
    fn toggle_browser(&mut self, id: &str) {
        if self.chosen_browsers.iter().any(|c| c == id) {
            self.chosen_browsers.retain(|c| c != id);
        } else {
            self.chosen_browsers.push(id.to_string());
            let order: Vec<&String> = self.browsers.iter().map(|b| &b.id).collect();
            self.chosen_browsers.sort_by_key(|c| order.iter().position(|o| *o == c));
        }
        if !self.chosen_browsers.contains(&self.default_browser) {
            self.default_browser = self.chosen_browsers.first().cloned().unwrap_or_default();
        }
    }

    fn browser_name(&self, id: &str) -> String {
        self.browsers.iter().find(|b| b.id == id).map(|b| b.name.clone()).unwrap_or_else(|| id.to_string())
    }

    /// Refresh: another disk under the chosen one's name starts over, as a disk just clicked does (by hand, `load_disks` does it).
    /// Not after an install that may have changed the disk itself.
    fn look_again(&mut self) {
        let before = self.chosen_disk().cloned();
        // (a refusal was about the disks as they were)
        self.disk_problem = None;
        self.load_disks();
        let other = before.zip(self.chosen_disk()).filter(|(was, now)| !was.same_as(now)).map(|(was, _)| was.path);
        if let Some(path) = other.filter(|_| self.way != Way::Manual) {
            self.disk = None;
            self.choose_disk(&path);
            let again = if self.mode_chosen { "" } else { ". Choose again how to install" };
            self.disk_lost = Some(format!("{path} has changed{again}"));
        }
    }

    fn load_disks(&mut self) {
        let Some(cmd) = &self.command else { return };
        let out = Command::new(&cmd[0]).args(&cmd[1..]).arg("--disks").output();
        match out.ok().and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok()) {
            Some(v) => {
                let before = std::mem::replace(&mut self.disks, parse_disks(&v));
                self.disk_error = None;
                let lost = self.manual.forget_missing(&before, &self.disks);
                let by_hand = self.mode_chosen && self.way == Way::Manual;
                self.disk_lost = (by_hand && !lost.is_empty()).then(|| {
                    let (is, it) = if lost.len() == 1 { ("is", "it") } else { ("are", "them") };
                    format!("{} {is} missing or changed, so your choices for {it} were cleared", listed(&lost))
                });
                // the disk chosen at the top is gone: by hand another with a choice on it takes its place, else none is chosen
                if self.disk.is_some() && self.chosen_disk().is_none() {
                    self.disk = self.manual.used(&self.disks).first().filter(|_| by_hand).map(|(d, _)| d.path.clone());
                    self.mode_chosen = self.disk.is_some();
                }
                // the partitions shown are always those of a disk that is there
                if let Some(d) = self.disk.clone().filter(|_| !self.disks.iter().any(|d| d.path == self.manual.shown())) {
                    self.manual.show(&d);
                }
                // read as root again when needed (Windows may have been shut down properly meanwhile)
                self.probe = None;
                self.probe_failed = None;
            }
            None => self.disk_error = Some("Couldn't list the disks".into()),
        }
    }

    /// The question's and the Summary's "Changes to the disk", for each disk that is changed or used: nothing when it is erased (its row
    /// says so); beside Windows, what that does first ("Labyrinth OS goes into the 530 GB of free space after Windows; Windows and its
    /// files are kept", or Windows shrunk: `partitions::shrink_line`), then, as by hand, each partition used.
    fn disk_changes(&self) -> Vec<(&Disk, Vec<String>)> {
        let Some(layout) = self.layout() else { return vec![] };
        let mut all = layout.describe(&self.disks);
        for ((_, lines), (d, m)) in all.iter_mut().zip(layout.used(&self.disks)) {
            let first = match (self.way, self.beside()) {
                (Way::Beside, Some(partitions::Beside::Fits { size, .. })) => Some(partitions::beside_line(&self.os, size)),
                (Way::Beside, Some(partitions::Beside::Shrink { from, to, size, .. })) => {
                    Some(partitions::shrink_line(&self.os, from, to, size))
                }
                (Way::Manual, _) => m.shrunk(&d.parts).map(|(c, to)| partitions::shrink_alone(c.size, to)),
                _ => None,
            };
            if let Some(first) = first {
                lines.insert(0, first);
            }
        }
        all
    }

    /// The disks the install changes or uses, the one of / first: by hand those with a choice on them, else the chosen one.
    fn disks_used(&self) -> Vec<&Disk> {
        let by_hand = self.layout().filter(|_| self.way == Way::Manual);
        let used: Vec<&Disk> = by_hand.iter().flat_map(|l| l.used(&self.disks)).map(|(d, _)| d).collect();
        if used.is_empty() {
            self.chosen_disk().into_iter().collect()
        } else {
            used
        }
    }

    /// Those disks by model and size, for a sentence ("Sample NVMe 1TB (932 GB) and Sample SSD 512GB (477 GB)").
    fn onto(&self) -> String {
        let alike = |d: &Disk| self.disks.iter().any(|o| o.path != d.path && disk_name(o) == disk_name(d));
        let device = |d: &Disk| if alike(d) { format!(", {}", d.path) } else { String::new() };
        let name = |d: &&Disk| {
            let model = if d.model.is_empty() { "the disk" } else { &d.model };
            format!("{model} ({}{})", human_size(d.size), device(d))
        };
        listed(&self.disks_used().iter().map(name).collect::<Vec<_>>())
    }

    /// On more than one disk: that the new system starts only with all of them, and which of them is easily unplugged (then true).
    fn needs_all_disks(&self) -> Option<(String, bool)> {
        let used = self.layout().filter(|_| self.way == Way::Manual)?.needed(&self.disks);
        let names = |of: &[&Disk]| listed(&of.iter().map(|d| disk_among(d, &self.disks)).collect::<Vec<_>>());
        let all = match used.len() {
            0 | 1 => return None,
            n if n < self.disks_used().len() => names(&used), // (another is changed and not used)
            2 => "both disks".to_string(),
            n => format!("all {n} disks"),
        };
        let unplugged: Vec<&Disk> = used.iter().copied().filter(|d| d.removable || d.transport == "usb").collect();
        let which = if unplugged.is_empty() { String::new() } else { format!(", including {}, which can be unplugged", names(&unplugged)) };
        Some((format!("{} needs {all} to start{which}.", self.os), !unplugged.is_empty()))
    }

    /// The disk whose partitions the page shows: by hand one after another, else the chosen one.
    fn disk_shown(&self) -> Option<&Disk> {
        let shown = self.disks.iter().find(|d| d.path == self.manual.shown());
        shown.filter(|_| self.mode_chosen && self.way == Way::Manual).or(self.chosen_disk())
    }

    /// What is formatted is encrypted: the parts of the new system on partitions that are kept as they are, while encryption is on ("/home").
    fn left_open(&self) -> Vec<String> {
        let layout = self.layout().filter(|_| self.encrypt);
        layout.map(|l| l.unencrypted(&self.disks)).unwrap_or_default()
    }

    /// What is still missing on a page before Next (None: it can go on).
    fn chosen_disk(&self) -> Option<&Disk> {
        self.disks.iter().find(|d| Some(&d.path) == self.disk.as_ref())
    }

    /// A disk clicked on the Disk page. Another disk starts over: its partitions unchosen, and the way to install chosen for
    /// the person only when the disk holds nothing (erase); with Windows, BitLocker, another system or data on it they choose.
    fn choose_disk(&mut self, path: &str) {
        if self.disk.as_deref() == Some(path) {
            return;
        }
        self.manual = partitions::Layout::new(self.boot_loader, path);
        self.shrink_to = None;
        self.way = Way::Erase;
        self.mode_chosen = self.disks.iter().find(|d| d.path == path).is_some_and(|d| !partitions::holds_something(&d.holds()));
        self.disk = Some(path.to_string());
        self.disk_problem = None;
        self.disk_lost = None;
        self.drop_disk_check();
    }

    /// On the Summary and in the question before the disk work: whether the computer runs on its battery (YGG-282, YGG-505), read
    /// again after `every`, so the note goes once the charger is plugged in.
    fn watch_power(&mut self, ctx: &egui::Context, every: std::time::Duration) {
        let Some(root) = &self.power_root else { return };
        match &self.power_looks {
            Some(looks) => self.on_battery = looks.news().unwrap_or(self.on_battery),
            None => {
                let root = root.clone();
                self.on_battery = yggdrasil_conf::power_supply::on_battery(&root);
                let look = move || yggdrasil_conf::power_supply::on_battery(&root);
                self.power_looks = Some(watching::Watching::start(ctx, (every, every), Some(self.on_battery), look, |a, b| a == b));
            }
        }
    }

    /// "Install beside Windows", "Erase the disk" or "Choose partitions" clicked. A check of the plan as it was is dropped.
    fn choose_way(&mut self, way: Way) {
        if way != self.way {
            self.drop_disk_check();
            // (a refusal was about the plan as it was)
            self.disk_problem = None;
        }
        self.way = way;
        self.mode_chosen = true;
        self.disk_lost = None;
    }

    /// Whether the chosen disk holds Windows, so "Install beside Windows" is offered (partitions::holds_windows).
    fn windows_on_disk(&self) -> bool {
        self.chosen_disk().is_some_and(|d| partitions::holds_windows(&d.parts, &d.table))
    }

    /// Where "Install beside Windows" puts the new system on the chosen disk, when it holds Windows: its free space, or Windows'
    /// partition shrunk to make room once root read it (YGG-309); a failed read is the reason it cannot be shrunk.
    fn beside(&self) -> Option<partitions::Beside> {
        let d = self.chosen_disk().filter(|_| self.windows_on_disk())?;
        Some(match partitions::beside(d.size, &d.parts, self.min_bytes, self.shrink_to, self.boot_loader) {
            partitions::Beside::TooSmall { largest, needs, refused: None } => {
                let failed = self.probe_failed.as_ref().filter(|(disk, _)| *disk == d.path);
                let refused = failed.map(|(_, why)| format!("Couldn't check the Windows C: drive ({why})"));
                partitions::Beside::TooSmall { largest, needs, refused }
            }
            b => b,
        })
    }

    /// Whether the install program is reading a disk as root (`--probe`).
    fn probing(&self, disk: &str) -> bool {
        self.probe.as_ref().is_some_and(|p| p.disk == disk)
    }

    /// What it reads for: whether Windows is there at all, and with too little room beside it whether C: can be shrunk.
    fn probing_for(&self) -> &'static str {
        let shrinkable = self.chosen_disk().is_some_and(|d| partitions::windows_ntfs(&d.parts).is_some());
        match self.beside() {
            Some(partitions::Beside::TooSmall { .. }) if shrinkable => "Checking if the Windows C: drive can be shrunk to make room",
            _ => "Checking if Windows is on this disk",
        }
    }

    /// A disk that looks as if it held Windows, read as root (`--probe`, through pkexec), once: whether Windows' boot manager is on
    /// its EFI partition (YGG-311), and without enough free space whether and how far Windows' NTFS partition can be shrunk
    /// (YGG-309; not for BitLocker, where there is nothing to read). Not in `--demo`.
    fn probe_if_needed(&mut self, ctx: &egui::Context) {
        if let Some(p) = &self.probe {
            match p.answer.try_recv() {
                Ok(Ok(read)) => {
                    let disk = p.disk.clone();
                    if let Some(d) = self.disks.iter_mut().find(|d| d.path == disk) {
                        merge_probe(d, &read);
                        let unread = |p: &partitions::Part| p.efi && p.windows_boot.is_none();
                        let c_unread = partitions::windows_ntfs(&d.parts).is_some_and(|c| c.ntfs.is_none());
                        if c_unread || d.parts.iter().any(unread) || d.extended_unread() {
                            self.probe_failed = Some((disk, "it wasn't found when the disk was read".into()));
                        }
                    }
                    self.probe = None;
                }
                Ok(Err(why)) => {
                    self.probe_failed = Some((p.disk.clone(), why));
                    self.probe = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.probe = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            return;
        }
        let Some(cmd) = self.command.clone().filter(|_| !self.demo) else { return };
        if let Some(disk) = self.probe_wanted() {
            let c = ctx.clone();
            self.probe = Some(Probe::start(&cmd, &disk, move || c.request_repaint()));
        }
    }

    /// The disk to read as root now (`probe_if_needed`): the one shown, when it holds Windows by its partitions and its EFI
    /// partition was not read yet, or its NTFS partition was not and may have to be shrunk (too little free space, or the partitions
    /// are chosen by hand), or by hand, when it is not known where its extended partition ends; no read of it failed, and it is not to be erased.
    fn probe_wanted(&self) -> Option<String> {
        let d = self.disk_shown()?;
        let windows = partitions::holds_windows(&d.parts, &d.table);
        let c_unread = partitions::windows_ntfs(&d.parts).is_some_and(|c| c.ntfs.is_none());
        let boot_unread = windows && d.parts.iter().any(|p| p.efi && p.windows_boot.is_none());
        let failed = self.probe_failed.as_ref().is_some_and(|(disk, _)| *disk == d.path);
        let by_hand = self.mode_chosen && self.way == Way::Manual;
        let wanted = !self.mode_chosen || self.way != Way::Erase;
        let short = self.disk.as_ref() == Some(&d.path) && matches!(self.beside(), Some(partitions::Beside::TooSmall { .. }));
        let extended = by_hand && d.extended_unread();
        ((boot_unread || extended || c_unread && (short || by_hand && windows)) && !failed && wanted && self.probe.is_none())
            .then(|| d.path.clone())
    }

    /// The partitions as the plan describes them: the layout chosen by hand, or the one beside Windows (None: erased, or no room
    /// beside Windows).
    fn layout(&self) -> Option<partitions::Layout> {
        match self.way {
            Way::Erase => None,
            Way::Manual => Some(self.manual.clone()),
            Way::Beside => match self.beside() {
                Some(partitions::Beside::Fits { manual, .. } | partitions::Beside::Shrink { manual, .. }) => {
                    self.disk.as_ref().map(|disk| partitions::Layout::one(disk, manual))
                }
                _ => None,
            },
        }
    }

    fn missing(&self, page: Page) -> Option<String> {
        match page {
            Page::Welcome if self.computer_problem.is_some() => Some("Can't install on your computer".into()),
            Page::Disk => {
                if self.disk.is_none() {
                    Some("Choose a disk".into())
                } else if !self.mode_chosen {
                    Some("Choose how to install".into())
                } else if self.way == Way::Beside && self.disk.as_ref().is_some_and(|d| self.probing(d)) {
                    Some(self.probing_for().into())
                } else if let (Way::Beside, Some(partitions::Beside::TooSmall { .. })) = (self.way, self.beside()) {
                    Some("Not enough free space".into())
                } else if self.way == Way::Beside && !self.windows_on_disk() {
                    Some("Windows isn't on this disk. Choose how to install.".into())
                } else if self.way == Way::Erase && self.chosen_disk().is_some_and(|d| !d.big_enough) {
                    Some("This disk is too small for the system".into())
                } else if let Some(p) = self.layout().and_then(|l| l.problem(&self.disks)) {
                    Some(p)
                } else {
                    self.field_problem(Field::DiskPassword).or_else(|| self.field_problem(Field::DiskPasswordAgain))
                }
            }
            Page::Account => ACCOUNT_FIELDS.into_iter().find_map(|f| self.field_problem(f)),
            _ => None,
        }
    }

    /// What is wrong with a field's text, or None. The Account page's are checked as the install program checks the plan
    /// (install_system::plan::account_problem), each on its own beside sound others, so that one field's fault does not hide
    /// another's: the account name (its pattern; root, live, greeter, the OS's reserved names, an account the system has), the
    /// password, the full name and the computer's name.
    fn field_problem(&self, field: Field) -> Option<String> {
        let sound = Account { login: Some("a"), password: Some("a"), name: Some("a"), hostname: Some("a") };
        let alone = |a: Account| account_problem(&a, &HashSet::new(), &mut |_| false).map(|p| sentence(p.message()));
        match field {
            Field::Name if self.name.trim().is_empty() => Some("Enter your name".into()),
            Field::Name => alone(Account { name: Some(self.name.trim()), ..sound }),
            Field::Login => {
                // asked of the account database once for a name, not every frame
                let mut exists = |login: &str| {
                    let mut known = self.known_account.borrow_mut();
                    if let Some((_, there)) = known.as_ref().filter(|(l, _)| l == login) {
                        return *there;
                    }
                    let there = (self.account_exists)(login);
                    *known = Some((login.to_string(), there));
                    there
                };
                account_problem(&Account { login: Some(&self.login), ..sound }, &self.reserved_logins, &mut exists)
                    .map(|p| sentence(p.message()))
            }
            Field::Hostname => alone(Account { hostname: Some(&self.hostname), ..sound }),
            Field::Password => alone(Account { password: Some(&self.pw), ..sound }),
            // (an empty first one already says that a password is needed)
            Field::PasswordAgain => (!self.pw.is_empty() && self.pw != self.pw2).then(|| PASSWORDS_DIFFER.into()),
            Field::DiskPassword => {
                (self.encrypt && self.crypt_pw.chars().count() < 8).then(|| "The encryption password needs at least 8 characters".into())
            }
            Field::DiskPasswordAgain => (self.encrypt && !self.crypt_pw.is_empty() && self.crypt_pw != self.crypt_pw2)
                .then(|| "The encryption passwords don't match".into()),
        }
    }

    /// What is wrong with a field, once it is the person's to put right: something is typed in it (the account name also comes
    /// from the full name), or it was left empty. A page just opened marks nothing.
    fn field_note(&self, field: Field) -> Option<String> {
        let typed = match field {
            Field::Name => !self.name.is_empty(),
            Field::Login => !self.login.is_empty() || !self.name.trim().is_empty(),
            Field::Hostname => !self.hostname.is_empty(),
            Field::Password => !self.pw.is_empty(),
            Field::PasswordAgain => !self.pw2.is_empty(),
            Field::DiskPassword => !self.crypt_pw.is_empty(),
            Field::DiskPasswordAgain => !self.crypt_pw2.is_empty(),
        };
        self.field_problem(field).filter(|_| typed || self.left_fields.contains(&field))
    }

    /// Under a field just drawn (`r`), what is wrong with it, when something is (`mark_field`). It takes the keyboard when that is
    /// meant for it, and Enter in it hands it on to the field after it.
    fn after_field(&mut self, ui: &mut egui::Ui, pal: &Palette, r: &egui::Response, field: Field) {
        self.keyboard.take(Stop::Field(field), r);
        if entered(r) {
            let next = |fields: &[Field]| fields.iter().position(|f| *f == field).and_then(|i| fields.get(i + 1)).copied();
            if let Some(next) = next(&ACCOUNT_FIELDS).or_else(|| next(&DISK_FIELDS)) {
                self.keyboard.to(Stop::Field(next));
            }
        }
        if r.lost_focus() {
            self.left_fields.insert(field);
        }
        if let Some(text) = self.field_note(field) {
            mark_field(ui, pal, r, &text);
        }
    }

    /// Next, or Enter in the last field, on a page whose `fields` are not all sound yet: each says what is wrong with it, and the
    /// first of those has the keyboard. False when nothing is wrong with them.
    fn show_faults(&mut self, fields: &[Field]) -> bool {
        self.left_fields.extend(fields);
        let wrong = fields.iter().find(|f| self.field_problem(**f).is_some()).copied();
        if let Some(field) = wrong {
            self.keyboard.to(Stop::Field(field));
        }
        wrong.is_some()
    }

    /// The Welcome page's languages, `height` tall, and the search over them (YGG-287): by a language's own name, its English name,
    /// its country or its code. Enter in the search picks the first one found and goes to it in the list, as on the Time zone page.
    fn language_ui(&mut self, ui: &mut egui::Ui, pal: &Palette, height: f32) {
        ui.label("Language");
        let search = field(ui, "language-search", &mut self.language_search, "Search for a language or country", false)
            .accessible_name("Search languages");
        self.keyboard.take(Stop::First, &search);
        let found = self.languages.found(&self.language_search);
        let mut chosen = self.locale.clone();
        if entered(&search) {
            if let Some(first) = found.first().filter(|_| !self.language_search.trim().is_empty()) {
                chosen = first.clone();
            }
            if found.contains(&chosen) {
                self.keyboard.to(Stop::Line);
            } else {
                search.request_focus();
            }
        }
        ui.add_space(6.0);
        if found.is_empty() {
            ui.label(RichText::new("No matching languages").color(pal.dim));
        } else {
            let label = |code: &str| self.languages.label(code);
            pick_list(ui, pal, "Language", &found, &mut chosen, height, Some(&mut self.keyboard), search.changed(), label);
        }
        if self.locale != chosen {
            self.locale = chosen;
            self.extras_by_language();
        }
    }

    /// The Account page: the fields, each with what is wrong with it under it (the same text as beside Next). To screen
    /// readers each field is named after the label above it, and what is wrong with it is its description. Enter in the last one
    /// is Next, which goes on when the page is complete.
    fn account_page(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        heading(ui, pal, "Your account", "You'll use it to sign in and to change system settings (with sudo).");
        let label = ui.label("Your name");
        let r = field(ui, Field::Name, &mut self.name, "e.g. Example User", false).labelled_by(label.id);
        self.keyboard.take(Stop::First, &r);
        if r.changed() && !self.login_touched {
            self.login = login_from(&self.name);
        }
        self.after_field(ui, pal, &r, Field::Name);
        let label = ui.label("Account name");
        let r = field(ui, Field::Login, &mut self.login, "e.g. example", false).labelled_by(label.id);
        if r.changed() {
            self.login_touched = true;
            // account names have small letters only: "Ada" typed is "ada"
            self.login.make_ascii_lowercase();
        }
        self.after_field(ui, pal, &r, Field::Login);
        let label = ui.label("Computer name");
        let r = field(ui, Field::Hostname, &mut self.hostname, "e.g. my-laptop", false).labelled_by(label.id);
        self.after_field(ui, pal, &r, Field::Hostname);
        ui.add_space(6.0);
        let label = ui.label("Password");
        let r = field(ui, Field::Password, &mut self.pw, "Password", true).labelled_by(label.id);
        self.after_field(ui, pal, &r, Field::Password);
        // only a hint: such a password is taken
        if (1..GOOD_LENGTH).contains(&self.pw.chars().count()) && self.field_note(Field::Password).is_none() {
            readers::describe(&r, SHORT_PASSWORD);
            ui.add(egui::Label::new(RichText::new(SHORT_PASSWORD).color(pal.dim)).wrap());
        }
        let r = field(ui, Field::PasswordAgain, &mut self.pw2, "Confirm password", true).accessible_name("Confirm password");
        self.after_field(ui, pal, &r, Field::PasswordAgain);
        if entered(&r) && !self.show_faults(&ACCOUNT_FIELDS) {
            self.keyboard.to(Stop::PressNext);
        }
    }

    /// The Disk page: the disks, each told apart by its device, connection and contents; how to install (beside Windows when it
    /// is on the disk, erase, or partitions by hand); encryption. With BitLocker on any disk, the note to have Windows' recovery
    /// key saved first; with Windows on the chosen disk and too little free space beside it, how to make room in Windows.
    fn disk_page(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        heading(ui, pal, "Where to install", "Choose a disk and how to install.");
        if let Some(problem) = &self.disk_problem {
            let (why, words) = reason(problem, &(0, 0, String::new()));
            reason_ui(ui, pal, &(format!("Couldn't start installing. {why}"), words));
            ui.add_space(8.0);
        }
        if let Some(lost) = &self.disk_lost {
            ui.add(egui::Label::new(RichText::new(lost).color(pal.amber)).wrap());
            ui.add_space(8.0);
        }
        // why a disk cannot be chosen: the OS's own least size (its integration's `min_size_gb`), as the install program says it
        let too_small = format!("Too small. At least {} is needed.", whole_gb(self.min_bytes));
        // the disk chosen has the keyboard first, or the first one that can be
        let first = self.disk.clone().or_else(|| self.disks.iter().find(|d| d.big_enough).map(|d| d.path.clone()));
        for d in self.disks.clone() {
            let on = self.disk.as_deref() == Some(d.path.as_str());
            // the model and size, and under them what tells it from another disk: its device, how it is
            // connected and what is on it
            let (main, sub) = if on { (pal.on_accent(), pal.on_accent()) } else { (pal.text, pal.dim) };
            let mut job = egui::text::LayoutJob::default();
            RichText::new(format!("{}   {}", if d.model.is_empty() { "Disk" } else { &d.model }, human_size(d.size)))
                .color(main)
                .append_to(&mut job, ui.style(), egui::FontSelection::Default, Align::Center);
            RichText::new(format!("\n{}", describe_disk(&d))).size(12.5).color(sub).append_to(
                &mut job,
                ui.style(),
                egui::FontSelection::Default,
                Align::Center,
            );
            let b =
                egui::Button::new(job).fill(if on { pal.accent } else { pal.field }).min_size(vec2(ui.available_width().min(460.0), 46.0));
            let r = steady(ui, &d.path, |ui| ui.add_enabled(d.big_enough, b)).on_disabled_hover_text(&too_small);
            if d.big_enough && first.as_deref() == Some(d.path.as_str()) {
                self.keyboard.take(Stop::First, &r);
            }
            // to screen readers one of the disks to choose from, by its model and size, the line under them its description
            readers::choice(&r, egui::Role::RadioButton, &disk_name(&d), on);
            let what = describe_disk(&d);
            readers::describe(&r, &if d.big_enough { what } else { format!("{what}. {too_small}") });
            if r.clicked() {
                self.choose_disk(&d.path);
            }
            ui.add_space(4.0);
        }
        if self.disks.is_empty() {
            ui.label(RichText::new(self.disk_error.clone().unwrap_or_else(|| "No disks found".into())).color(pal.amber));
            // the list was read and is empty: the commonest reason on a computer sold with Windows (YGG-275)
            if self.disk_error.is_none() {
                ui.add_space(8.0);
                note_panel(ui, pal, NO_DISK_NOTE);
                ui.add_space(8.0);
            }
        }
        // not while the disk check runs: its answer is about the disks as they were listed
        let again = steady(ui, "again", |ui| ui.add_enabled(self.disk_check.is_none(), egui::Button::new("Refresh")));
        self.keyboard.take(Stop::First, &again);
        if again.clicked() {
            self.look_again();
        }
        // Windows with BitLocker on any disk: its recovery key first (YGG-266); a warning, never a reason to wait
        if self.disks.iter().any(|d| partitions::has_bitlocker(&d.holds())) {
            ui.add_space(8.0);
            bitlocker_note(ui, pal);
        }
        self.probe_if_needed(ui.ctx());
        if let Some(d) = self.chosen_disk().cloned() {
            ui.add_space(12.0);
            let beside = self.beside();
            // what installing beside Windows would do, or why it cannot yet (and why Windows' C: cannot be shrunk for it)
            let beside_what = match &beside {
                Some(partitions::Beside::Fits { size, .. }) => partitions::beside_line(&self.os, *size),
                Some(partitions::Beside::Shrink { from, to, size, .. }) => partitions::shrink_line(&self.os, *from, *to, *size),
                Some(partitions::Beside::TooSmall { needs, largest, refused }) => {
                    let mut what = format!(
                        "Needs {} of free space in one piece. The largest on this disk is {}.",
                        whole_gb(*needs),
                        partitions::less_than(*largest, *needs)
                    );
                    if self.probing(&d.path) {
                        what.push_str(" Checking if the Windows C: drive can be shrunk to make room.");
                    } else if let Some(why) = refused {
                        what = partitions::ended(format!("{what} {why}"));
                    }
                    what
                }
                None => String::new(),
            };
            let mut ways = vec![];
            if beside.is_some() {
                ways.push((Way::Beside, "Install alongside Windows", beside_what));
            }
            ways.push((Way::Erase, "Erase the disk", format!("{} uses the whole disk. Everything on it is erased.", self.os)));
            ways.push((Way::Manual, "Choose partitions", "Create, delete, and choose partitions yourself".to_string()));
            ui.horizontal_wrapped(|ui| {
                for (way, name, what) in ways {
                    let on = self.mode_chosen && self.way == way;
                    let b = egui::Button::new(RichText::new(name).color(if on { pal.on_accent() } else { pal.text }))
                        .fill(if on { pal.accent } else { pal.field })
                        .min_size(vec2(160.0, 32.0));
                    let r = ui.add(b).on_hover_text(&what);
                    // the ways to install, a choice of one (none checked until one is chosen); what each does, its hover
                    // text, is its description
                    readers::choice(&r, egui::Role::RadioButton, name, on);
                    if r.clicked() {
                        self.choose_way(way);
                    }
                }
            });
            // something on the disk: nothing is chosen for the person
            if !self.mode_chosen {
                let keep = if beside.is_some() {
                    ""
                } else if d.table.is_empty() {
                    " It doesn't have a partition table, so you can't keep any of that."
                } else {
                    " To keep what's on it, choose partitions."
                };
                let said = format!("This disk contains {}.{keep}", listed(&partitions::contained(&d.holds())));
                ui.add(egui::Label::new(RichText::new(said).color(pal.amber)).wrap());
            }
            // beside Windows: where it goes, and how the two start
            if let (Way::Beside, true, Some(partitions::Beside::Fits { size, .. })) = (self.way, self.mode_chosen, &beside) {
                ui.add_space(6.0);
                let line = partitions::beside_line(&self.os, *size);
                ui.add(egui::Label::new(format!("{line} {}", beside_windows_start(self.boot_loader, &self.os))).wrap());
            }
            // Windows shrunk to make room (YGG-309): how much room, chosen on a slider, and what that does
            if let (Way::Beside, true, Some(partitions::Beside::Shrink { windows, from, to, size, least, most, .. })) =
                (self.way, self.mode_chosen, &beside)
            {
                self.shrink_ui(ui, pal, &d, windows, (*from, *to, *size), (*least, *most));
            }
            // Windows without room beside it (YGG-274): how to make room in Windows first, unless the disk is to be erased; the
            // reason Windows' C: cannot be shrunk from here before it (YGG-309), or that it is being checked
            if let Some(partitions::Beside::TooSmall { needs, largest, refused }) = beside {
                if !(self.mode_chosen && self.way == Way::Erase) {
                    ui.add_space(8.0);
                    if self.probing(&d.path) {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("{}…", self.probing_for()));
                        });
                    } else {
                        let panel = match refused {
                            Some(why) => partitions::refused_hint(&why, needs, largest),
                            None => partitions::make_room_hint(needs, largest),
                        };
                        note_panel(ui, pal, &panel);
                    }
                }
            }
            if self.way == Way::Manual && self.mode_chosen {
                ui.add_space(8.0);
                let shown = self.manual.shown();
                let failed = self.probe_failed.as_ref().filter(|(disk, _)| *disk == shown);
                let unread = match failed {
                    Some((_, why)) => Some(format!("Couldn't check the Windows C: drive, so it can't be shrunk ({why})")),
                    None => self.probing(shown).then(|| "Checking if the Windows C: drive can be shrunk…".into()),
                };
                partitions::ui(ui, pal, &mut self.manual, &self.disks, unread.as_deref(), &self.on_root, self.encrypt);
                if let Some((needs_all, unplugged)) = self.needs_all_disks() {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(needs_all).color(if unplugged { pal.amber } else { pal.dim })).wrap());
                }
            }
        }
        ui.add_space(16.0);
        let what = if self.way == Way::Erase { "Encrypt the disk (recommended)" } else { "Encrypt the system's partitions (recommended)" };
        steady(ui, "encrypt", |ui| ui.checkbox(&mut self.encrypt, what));
        let own = self.layout().map(|l| l.with_own_password(&self.disks)).unwrap_or_default();
        let said = if self.encrypt { password_note(&own) } else { NOT_ENCRYPTED.into() };
        ui.label(RichText::new(said).color(pal.dim));
        let open = self.left_open();
        if !open.is_empty() {
            // (without the advice to format it, which would erase the files it is kept for)
            let it = if open.len() == 1 { "it" } else { "them" };
            let said = format!("{}. Anyone who has the disk can read {it}.", kept_open(&open));
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(said).color(pal.amber)).wrap());
        }
        if self.encrypt {
            ui.add_space(6.0);
            // named for screen readers, whom the hint alone would not reach once something is typed
            let first = field(ui, Field::DiskPassword, &mut self.crypt_pw, "Encryption password (at least 8 characters)", true)
                .accessible_name("Encryption password");
            self.after_field(ui, pal, &first, Field::DiskPassword);
            let again = field(ui, Field::DiskPasswordAgain, &mut self.crypt_pw2, "Confirm password", true)
                .accessible_name("Confirm encryption password");
            self.after_field(ui, pal, &again, Field::DiskPasswordAgain);
            // Enter in the last field only goes to Next: what Next starts here is pressed for itself
            if entered(&again) && !self.show_faults(&DISK_FIELDS) {
                let waits = self.missing(Page::Disk).is_some();
                self.keyboard.to(if waits { Stop::Field(Field::DiskPasswordAgain) } else { Stop::Next });
            }
            if let Some(note) = boot_layout_note(self.boot_loader, &self.keymap, &self.keymap_variant) {
                // after what is wrong with the password, when something is
                let wrong = self.field_note(Field::DiskPassword);
                readers::describe(&first, &wrong.map_or(note.clone(), |w| format!("{w}. {note}")));
                ui.add_space(4.0);
                ui.label(RichText::new(note).color(pal.amber));
            }
        }
    }

    /// Beside Windows with Windows' C: shrunk (YGG-309): what is shrunk and why, the room for the new system on a slider (whole
    /// GB, from what it needs to what Windows can give) or typed beside it, and what that does. To screen readers both are named
    /// "Space for OS", with their value and range, and what they do as their description.
    fn shrink_ui(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        d: &Disk,
        windows: &str,
        (from, to, size): (u64, u64, u64),
        (least, most): (u64, u64),
    ) {
        const GIB: u64 = 1 << 30;
        let used = d.parts.iter().find(|p| p.path == windows).and_then(|p| p.ntfs.as_ref()).map_or(0, |n| n.used.max(0) as u64);
        let line = partitions::shrink_line(&self.os, from, to, size);
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(format!(
                "There isn't enough free space, so the Windows C: drive ({windows}, {}, {} used) will be made smaller. Your Windows files \
                 are kept, and at least 20 GB or 10% of the drive stays free.",
                human_size(from),
                human_size(used)
            ))
            .wrap(),
        );
        ui.add_space(6.0);
        let name = format!("Space for {}", self.os);
        ui.label(&name);
        let (mut gib, range) = (size / GIB, least / GIB..=most / GIB);
        let before = gib;
        partitions::gb_slider(ui, &name, &line, &mut gib, range);
        if gib != before {
            self.shrink_to = Some(gib * GIB);
        }
        ui.label(RichText::new(format!("Choose between {} and {}", whole_gb(least), whole_gb(most))).color(pal.dim));
        ui.add_space(6.0);
        ui.add(egui::Label::new(format!("{line} {}", beside_windows_start(self.boot_loader, &self.os))).wrap());
    }

    fn plan(&self) -> serde_json::Value {
        let mut plan = serde_json::json!({
            "disk": self.disk.clone().unwrap_or_default(),
            "seen": self.chosen_disk().map(|d| d.seen.clone()).unwrap_or_default(),
            "mode": "erase",
            "encrypt": self.encrypt,
            "encrypt_password": if self.encrypt { self.crypt_pw.clone() } else { String::new() },
            "user": {"name": self.name.trim(), "login": self.login, "password": self.pw},
            "hostname": self.hostname,
            "timezone": self.zone,
            "locale": self.locale,
            "keymap": self.keymap,
            "keymap_variant": self.keymap_variant,
        });
        // the system font (left out when it is the default: then the installed system has no font file of its own, and
        // yggdrasil-theme's default file applies)
        if let Some(obj) = plan.as_object_mut() {
            // the desktop's layout: only the Windows-style one is written into the new account (macOS-style is the default)
            if self.layout != yggdrasil_conf::DesktopLayout::MacOs {
                obj.insert("layout".into(), serde_json::json!(self.layout.as_str()));
            }
            if self.font != yggdrasil_conf::fonts::SANS[0].id {
                obj.insert("font".into(), serde_json::json!(self.font));
            }
            if self.font_mono != yggdrasil_conf::fonts::MONO[0].id {
                obj.insert("font_mono".into(), serde_json::json!(self.font_mono));
            }
        }
        // "Install now" at the question about them: then one browser does not bring them either
        if self.updates.left_out {
            if let Some(obj) = plan.as_object_mut() {
                obj.insert("updates".into(), serde_json::json!(false));
            }
        }
        if !self.browsers.is_empty() {
            if let Some(obj) = plan.as_object_mut() {
                obj.insert("browsers".into(), serde_json::json!(self.chosen_browsers));
                obj.insert("default_browser".into(), serde_json::json!(self.default_browser));
            }
        }
        if !self.extras.is_empty() {
            if let Some(obj) = plan.as_object_mut() {
                obj.insert("extras".into(), serde_json::json!(self.offered_chosen().iter().map(|e| &e.id).collect::<Vec<_>>()));
            }
        }
        if self.way != Way::Erase {
            if let Some(obj) = plan.as_object_mut() {
                match self.layout() {
                    Some(layout) => {
                        if let Some(m) = layout.plan(&self.disks).as_object() {
                            for (k, v) in m {
                                obj.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    // beside Windows without room (Next waits): never a plan that erases the disk; the install program refuses
                    // this one
                    None => {
                        obj.insert("mode".into(), serde_json::json!("none"));
                    }
                }
            }
        }
        plan
    }

    /// What the install will download depends on: the browsers and optional parts chosen (as the plan says them).
    fn choices(&self) -> String {
        let mut c = serde_json::Map::new();
        if !self.browsers.is_empty() {
            c.insert("browsers".into(), serde_json::json!(self.chosen_browsers));
        }
        if !self.extras.is_empty() {
            c.insert("extras".into(), serde_json::json!(self.offered_chosen().iter().map(|e| &e.id).collect::<Vec<_>>()));
        }
        serde_json::Value::Object(c).to_string()
    }

    /// The plan's first part: what the pages up to the Disk page chose, `"stage": "disk"` (what the Disk page's confirmation sends,
    /// and what `--preflight` checks).
    fn first_part(&self) -> serde_json::Value {
        let mut first = self.plan();
        if let Some(obj) = first.as_object_mut() {
            for k in ["user", "hostname", "browsers", "default_browser", "extras"] {
                obj.remove(k);
            }
            obj.insert("stage".into(), serde_json::json!("disk"));
        }
        first
    }

    /// The Disk page confirmed: the install program starts with the first part of the plan (what the pages up to the Disk page
    /// chose, `"stage": "disk"`), prepares the disk, copies the system and builds the start-up image while the later pages
    /// are answered; Install then sends the whole plan (`start_install`).
    fn start_disk_phase(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        let first = self.first_part();
        self.remember_passwords();
        self.started = true;
        self.ready = false;
        self.rest_to = Some(self.spawn_install(ctx, format!("{first}\n")));
    }

    /// The Disk page's point of no return: which disk (its device, connection and what is on it), what is erased now, that the
    /// copy runs while the rest is answered, and that closing the installer after it leaves the disk so. A dialog named after
    /// its question for a screen reader; Cancel comes first for Tab, before the button that erases.
    fn erase_question(&mut self, ctx: &egui::Context, pal: &Palette) {
        let used = self.disks_used();
        let disk = self.onto();
        let bitlocker = used.iter().any(|d| partitions::has_bitlocker(&d.holds()));
        let several = used.len() > 1;
        // each disk, and by hand what is done to it: the Summary, which says it too, is only reached once it is done
        let changes = if self.way == Way::Manual { self.disk_changes() } else { vec![] };
        let lines_of = |d: &Disk| changes.iter().find(|(c, _)| c.path == d.path).map(|(_, lines)| lines.clone()).unwrap_or_default();
        let name = |d: &Disk| if several { format!("{}: {}", disk_name(d), describe_disk(d)) } else { describe_disk(d) };
        let what: Vec<(String, Vec<String>)> = used.iter().map(|d| (name(d), lines_of(d))).collect();
        let needs_all = self.needs_all_disks().map(|(line, _)| line);
        // beside Windows: with systemd-boot a boot partition is made before the new one, and its boot loader goes onto Windows'
        // EFI partition only at the Install click
        let (made, made_now, onto, loader_goes, unfinished) = match self.boot_loader {
            Loader::Grub => (
                "the new partition is created",
                "The new partition is created right away",
                "it",
                "The boot menu goes on the EFI partition that Windows uses, next to Windows' own",
                "the new partition",
            ),
            Loader::SystemdBoot => (
                "a 1 GB boot partition and the new partition are created",
                "A 1 GB boot partition and the new partition are created right away",
                "them",
                "The boot loader goes on the EFI partition that Windows uses, next to Windows' own, when you click Install",
                "the new partitions",
            ),
        };
        // Windows shrunk by hand (YGG-314)
        let shrink = if self.manual.shrinks(&self.disks) {
            "The Windows partition is checked again and shrunk first. If there's a problem, installation stops and nothing on its disk changes. "
        } else {
            ""
        };
        let (these, the_disk, onto_it) = if several { ("These disks", "the disks", "them") } else { ("The disk", "the disk", "it") };
        let (title, body) = match (self.way, self.beside()) {
            (Way::Beside, Some(partitions::Beside::Shrink { from, to, size, .. })) => (
                format!("Shrink Windows and install alongside it on {disk}?"),
                format!(
                    "{} The Windows partition is checked again first. If there's a problem, installation stops and nothing on the \
                         disk changes. Otherwise, {made}, and {} is copied to {onto} while you answer the \
                         remaining questions. {loader_goes}. If you close the installer after this, Windows stays shrunk and \
                         {unfinished} won't be finished.",
                    partitions::shrink_line(&self.os, from, to, size),
                    self.os
                ),
            ),
            (Way::Beside, Some(partitions::Beside::Fits { size, .. })) => (
                format!("Install alongside Windows on {disk}?"),
                format!(
                    "{} {made_now}, and {} is copied to {onto} while you answer the remaining questions. {loader_goes}. If you \
                         close the installer after this, {unfinished} won't be finished, and Windows stays as it is.",
                    partitions::beside_line(&self.os, size),
                    self.os
                ),
            ),
            (Way::Manual, _) => (
                if several {
                    format!("Change {} disks and install {}?", used.len(), self.os)
                } else {
                    format!("Change the disk and install {}?", self.os)
                },
                format!(
                    "{shrink}{these} will be changed right away, and everything on deleted or formatted partitions will be lost. {} is \
                         copied to {onto_it} while you answer the remaining questions. If you close the installer after this, the \
                         changes to {the_disk} stay.",
                    self.os
                ),
            ),
            _ => (
                format!("Erase {disk} and install {}?", self.os),
                format!(
                    "This erases everything on the disk right away, and you can't undo it. {} is copied to it while you answer the \
                         remaining questions.",
                    self.os
                ),
            ),
        };
        let body = format!("{body} {FIXED_AFTER_THIS}");
        let mut answer = None;
        let shown = question(ctx, "erase-question", &title).show(ctx, |ui| {
            // (BitLocker's note is long: the dialog is wider for it)
            question_text(ui, if bitlocker { 640.0 } else { 440.0 }, &title, |ui| {
                for (disk, lines) in &what {
                    ui.add(egui::Label::new(RichText::new(disk).color(pal.text)).wrap());
                    for line in lines {
                        ui.add(egui::Label::new(format!("•  {line}")).wrap());
                    }
                    ui.add_space(8.0);
                }
                if let Some(needs_all) = &needs_all {
                    ui.add(egui::Label::new(needs_all).wrap());
                    ui.add_space(8.0);
                }
                ui.add(egui::Label::new(RichText::new(&body).color(pal.amber)).wrap());
                if bitlocker {
                    ui.add_space(8.0);
                    bitlocker_note(ui, pal);
                }
                if self.on_battery {
                    ui.add_space(8.0);
                    note_panel(ui, pal, BATTERY_NOTE);
                }
            });
            let shrinks = matches!(self.beside(), Some(partitions::Beside::Shrink { .. }));
            let yes = match self.way {
                Way::Beside if shrinks => "Shrink Windows and install",
                Way::Beside => "Install alongside Windows",
                Way::Manual => "Change and install",
                Way::Erase => "Erase and install",
            };
            let cancel = smallwin::quiet("Cancel", false).focus(self.keyboard.answers(ui.ctx()));
            answer = smallwin::answers(ui, pal, [cancel, smallwin::dangerous(yes, true)]);
        });
        if answer == Some(true) {
            self.confirm_erase = false;
            self.start_disk_phase(ctx);
            if let Some(next) = self.next_page(Page::Disk) {
                self.page = next;
            }
        } else if answer.is_some() || shown.should_close() {
            self.confirm_erase = false;
        }
    }

    /// The browsers and optional parts as chosen now, for the download of the updates that runs in the install program.
    fn tell_choices(&self, choices: &str) {
        let Ok(serde_json::Value::Object(mut line)) = serde_json::from_str(choices) else { return };
        line.insert("stage".into(), serde_json::json!("choices"));
        if let Some(Ok(mut to)) = self.rest_to.as_ref().map(|to| to.lock()) {
            if let Some(to) = to.as_mut() {
                let _ = writeln!(to, "{}", serde_json::Value::Object(line));
            }
        }
    }

    /// The Install click: asked first when updates are still on their way.
    fn install_clicked(&mut self) {
        if self.updates.missing() {
            self.updates.ask = Some(updates::Ask::Ask);
        } else {
            self.start_install();
        }
    }

    /// Updates are missing at the Install click: how much and about how long, and the choice between waiting and an install
    /// without them. Waiting shows how far they are and keeps that way open; the install begins by itself once they are ready, or
    /// cannot be had (the network went away). Back and Escape return to the Summary. A dialog named after its question for a screen reader.
    fn updates_question(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(ask) = self.updates.ask else { return };
        if self.close_ask.is_some() {
            return;
        }
        // the install stopped meanwhile: its page says why
        if self.page != Page::Summary {
            self.updates.ask = None;
            return;
        }
        // they came in, or cannot be had, while the question was read or waited on: Install was clicked, so it begins
        if !self.updates.missing() {
            self.updates.ask = None;
            self.start_install();
            return;
        }
        let waiting = ask == updates::Ask::Waiting;
        let title = if waiting { "Waiting for updates" } else { "Wait for updates?" };
        let left = self.updates.left(std::time::Instant::now());
        #[derive(Clone, Copy, PartialEq)]
        enum Answer {
            Back,
            Wait,
            Now,
        }
        let mut answer = None;
        let shown = question(ctx, "updates-question", title).show(ctx, |ui| {
            question_text(ui, 440.0, title, |ui| {
                if waiting {
                    yggdrasil_ui::widgets::progress(ui, egui::ProgressBar::new(self.updates.share()).fill(pal.accent))
                        .accessible_name("Updates");
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(&left).wrap());
                    ui.add(egui::Label::new(RichText::new("Installation continues on its own when they're ready.").color(pal.dim)).wrap());
                } else {
                    let text =
                        format!("The latest updates aren't ready yet. {left} If you don't wait, you can install them after you restart.");
                    ui.add(egui::Label::new(text).wrap());
                }
            });
            // the keyboard is at the answer that skips nothing
            let focus = self.keyboard.answers(ui.ctx());
            let now = smallwin::quiet("Install now and update later", Answer::Now);
            let line = if waiting {
                [smallwin::quiet("Back", Answer::Back).focus(focus), now]
            } else {
                [now, smallwin::main("Wait for updates", Answer::Wait).focus(focus)]
            };
            answer = smallwin::answers(ui, pal, line);
        });
        if answer == Some(Answer::Wait) {
            self.updates.ask = Some(updates::Ask::Waiting);
        } else if answer == Some(Answer::Now) {
            self.updates.ask = None;
            self.updates.left_out = true;
            self.start_install();
        } else if answer == Some(Answer::Back) || shown.should_close() {
            self.updates.ask = None;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }

    fn start_install(&mut self) {
        if self.demo {
            return;
        }
        // the install takes over: getting ready stops (what it fetched is used)
        self.prefetch = prefetch::Prefetch::new(None, prefetch::start_with_pkexec, self.install_log.clone());
        let plan = self.plan().to_string();
        self.remember_passwords();
        self.page = Page::Installing;
        // the Summary comes only after the Disk page started the disk part (start_disk_phase): the rest of the plan goes to
        // that program, and its standard input closes
        let sent = self
            .rest_to
            .take()
            .and_then(|to| to.lock().ok().and_then(|mut s| s.take()))
            .is_some_and(|mut s| s.write_all(format!("{plan}\n").as_bytes()).is_ok());
        if !sent && self.failed.is_none() {
            self.failed = Some("the installer stopped before it got the rest of your choices".into());
        }
    }

    /// Runs the install program with `input` (a two-part plan's first part) on its standard input, its reports into
    /// `reports`; its standard input stays open (returned) for the rest of the plan.
    fn spawn_install(&mut self, ctx: &egui::Context, input: String) -> Arc<Mutex<Option<std::process::ChildStdin>>> {
        let held = Arc::new(Mutex::new(None));
        let Some(cmd) = self.command.clone() else { return held };
        let (tx, rx) = channel();
        self.reports = Some(rx);
        self.running = true;
        let c = ctx.clone();
        let keep = held.clone();
        let log = self.install_log.clone();
        // pkexec asks for the administrator password where there is one (the live medium lets it through)
        let argv: Vec<String> = std::iter::once("pkexec".to_string()).chain(cmd).collect();
        std::thread::spawn(move || run_install(&argv, &input, Some(&keep), &tx, &log, &|d| c.request_repaint_after(d)));
        held
    }

    /// Back on the failure page. A failure comes only once the Disk page's confirmation started the disk part, so it starts
    /// over there (the disk may be half prepared, and is read again).
    fn back_after_failure(&mut self) {
        // (step 1 only looks: nothing is changed before the second)
        let untouched = self.step.0 < 2;
        // from step 2 on the partitions may be others than those the choices by hand were made on: they start anew
        if let (Some(disk), false) = (&self.disk, untouched) {
            self.manual = partitions::Layout::new(self.boot_loader, disk);
        }
        self.failed = None;
        self.log.clear();
        // the log itself is kept for the next try; what the last save said is not
        self.save_log = None;
        self.step = (0, 0, String::new());
        self.progress = (0, 0.0);
        self.doing.clear();
        self.reports = None;
        self.page = Page::Disk;
        self.started = false;
        self.ready = false;
        self.updates = updates::Updates::default();
        self.rest_to = None;
        // refused before anything was changed, perhaps because another disk has the chosen one's name now: compared, and said
        if untouched {
            self.look_again();
        } else {
            self.load_disks();
        }
    }

    /// A line of the window's own in the log.
    fn note(&self, text: String) {
        if let Ok(mut l) = self.install_log.lock() {
            l.push(format!("installer: {text}"));
        }
    }

    /// The failure and Done pages' "Save the log": once clicked, the places it can go (removable drives first, read again every
    /// 2 seconds so that one plugged in meanwhile shows up, then the home folder), and how the last save went.
    fn save_log_ui(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.add_space(12.0);
        let onto: Vec<String> = self.disks_used().iter().map(|d| d.path.clone()).collect();
        let Some(s) = &mut self.save_log else {
            let hint = "Saves everything the installer reported to a file, for a bug report or to read later";
            let save = ui.button("Save the log").on_hover_text(hint);
            // the first on the page, before Restart now or Back: the key that wakes a dark screen must do neither
            self.keyboard.take(Stop::First, &save);
            if save.clicked() {
                let mut s = LogSave::new(install_log::places_here());
                if !self.demo {
                    s.watch_drives(onto, ui.ctx());
                }
                self.save_log = Some(s);
                self.keyboard.leave(&save, Stop::First);
            }
            return;
        };
        if let Some([places, drives]) = s.looks.as_ref().and_then(|w| w.news()) {
            (s.places, s.drives) = (places, drives);
        }
        if let Some(r) = s.saving.as_ref().and_then(|rx| rx.try_recv().ok()) {
            s.saved = Some(r);
            s.saving = None;
        }
        ui.label("Save the log to:");
        let mut chosen = None;
        for p in s.listed() {
            ui.horizontal(|ui| {
                // (not greyed out while it saves: that would take the keyboard away from it)
                let place = steady(ui, (&p.dir, &p.device), |ui| ui.add(egui::Button::new(&p.name).min_size(vec2(140.0, 28.0))));
                self.keyboard.take(Stop::First, &place);
                if place.clicked() && s.saving.is_none() {
                    chosen = Some(p.clone());
                }
                let where_ = match &p.dir {
                    None => format!("removable drive, {}. It's opened to save the log, then closed again.", human_size(p.size)),
                    Some(dir) if p.removable => format!("removable drive, {}", dir.display()),
                    Some(dir) => format!("{} (in memory only, until your computer restarts)", dir.display()),
                };
                ui.add(egui::Label::new(RichText::new(where_).color(pal.dim)).wrap());
            });
        }
        if !s.listed().any(|p| p.removable) {
            ui.label(RichText::new("To save it to a USB drive, plug the drive in. It shows up here after a moment.").color(pal.dim));
        }
        if s.saving.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Saving…");
            });
        }
        match &s.saved {
            Some(Ok(s)) => {
                let name = s.path.file_name().unwrap_or_default().display();
                let said = if s.closed {
                    format!("Saved to the drive as {name}. You can remove the drive.")
                } else {
                    format!("Saved as {}", s.path.display())
                };
                ui.label(RichText::new(said).color(pal.green));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("Couldn't save the log: {e}")).color(pal.red));
            }
            None => {}
        }
        if let Some(place) = chosen {
            self.start_saving(place, ui.ctx());
        }
    }

    /// Keeps the passwords typed now for `start_saving`: another can be typed after a failure and Back, and the log goes on.
    fn remember_passwords(&mut self) {
        let fields = [&self.pw, &self.pw2, &self.crypt_pw, &self.crypt_pw2];
        for typed in fields.into_iter().chain(self.manual.passwords()) {
            if !typed.is_empty() && !self.passwords.contains(typed) {
                self.passwords.push(typed.clone());
            }
        }
    }

    /// Saves the log at `place` on a thread of its own (a USB drive can be slow), `save_log` then says how it went. The install
    /// program writes no password into it; should one be in it all the same, it is taken out here.
    fn start_saving(&mut self, place: install_log::Place, ctx: &egui::Context) {
        self.remember_passwords();
        let text = self.install_log.lock().map(|l| l.text()).unwrap_or_default();
        let text = install_log::without(&text, &self.passwords);
        let Some(s) = &mut self.save_log else { return };
        if self.demo {
            s.saved = Some(Err("this is a demo, so nothing is saved".into()));
            return;
        }
        let (tx, rx) = channel();
        s.saving = Some(rx);
        s.saved = None;
        let c = ctx.clone();
        std::thread::spawn(move || {
            let saved = match place.dir {
                Some(dir) => {
                    install_log::save(&dir, &text).map(|path| install_log::Saved { path, closed: false }).map_err(|e| e.to_string())
                }
                None => install_log::save_on_drive(&place.device, &text, &install_log::udisks, &|device| {
                    install_log::places_here().into_iter().find(|p| p.device == device)?.dir
                }),
            };
            let _ = tx.send(saved);
            c.request_repaint();
        });
    }

    /// The Installing page: the progress and the notes. When the install stopped, that instead, why (selectable, to be copied), what
    /// became of the disk, and "Save the log".
    fn installing_page(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        if let Some(e) = &self.failed {
            title(ui, pal, &format!("Couldn't install {}", self.os));
            ui.add_space(12.0);
            reason_ui(ui, pal, &reason(e, &self.step));
            ui.add_space(6.0);
            ui.add(egui::Label::new(failure_note(self.way, self.step.0, self.disks_used().len() > 1)).wrap());
            self.notes(ui, pal);
            self.save_log_ui(ui, pal);
            return;
        }
        heading(ui, pal, "Installing", "This takes a few minutes. Keep your computer on.");
        let (n, total, text) = self.step.clone();
        let done = egui::ProgressBar::new(bar(n, total, self.progress));
        let done = done.desired_width(ui.available_width().min(460.0)).fill(pal.accent);
        yggdrasil_ui::widgets::progress(ui, done).accessible_name("Installing");
        ui.add_space(6.0);
        ui.label(if total > 0 { format!("{text} ({n} of {total})") } else { "Starting…".into() });
        if !self.doing.is_empty() {
            ui.label(RichText::new(sentence(&self.doing)).color(pal.dim));
        }
        self.notes(ui, pal);
    }

    /// What Restart now on the Done page runs; nothing in `--demo` (YGG-277).
    fn restart_command(&self) -> Option<Command> {
        let mut c = Command::new("systemctl");
        c.arg("reboot");
        (!self.demo).then_some(c)
    }

    /// The Done page: the notes, and "Save the log".
    fn done_page(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        heading(ui, pal, &format!("{} is installed", self.os), "Remove the USB stick and restart your computer.");
        if let Some(why) = self.not_restarted.lock().ok().and_then(|w| w.clone()) {
            ui.add(egui::Label::new(RichText::new(why).color(pal.amber)).wrap());
        }
        // Windows was shrunk (YGG-309, YGG-314): ntfsresize marked its disk to be checked
        if self.layout().is_some_and(|l| l.shrinks(&self.disks)) {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Windows will check its disk the next time it starts, because its partition was shrunk. Let it finish. This can \
                         take a few minutes.",
                    )
                    .color(pal.amber),
                )
                .wrap(),
            );
        }
        if self.encrypt {
            ui.label("Each time your computer starts, you'll enter the encryption password first, then your account's.");
        }
        if let Some(line) = self.updates.done_line() {
            ui.label(RichText::new(line).color(pal.dim));
        }
        self.notes(ui, pal);
        let log = install_system::install::LOG_FILE;
        ui.label(RichText::new(format!("The installation log is saved as {log} on the new system.")).color(pal.dim));
        self.save_log_ui(ui, pal);
    }

    /// The install program's notes (`WARN`).
    fn notes(&self, ui: &mut egui::Ui, pal: &Palette) {
        for r in &self.log {
            if let Report::Warn(w) = r {
                ui.label(RichText::new(format!("Note: {w}")).color(pal.amber));
            }
        }
    }

    /// A close of the window (its close button, Alt+F4, the taskbar) while the install program runs is held back and asked
    /// about (`close_question`); once a stop asked for has ended the program, the window closes. With nothing running it
    /// closes at once.
    fn guard_close(&mut self, ctx: &egui::Context) {
        if self.close_anyway {
            return;
        }
        if self.close_ask == Some(CloseAsk::Stopping) && !self.running {
            self.close_ask = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !self.running || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if self.close_ask.is_none() {
            self.close_ask = Some(if self.failed.is_some() {
                // it stopped already and is unmounting: closes when it has ended
                CloseAsk::Stopping
            } else if self.can_stop() {
                CloseAsk::Ask
            } else {
                CloseAsk::CannotStop
            });
            // the question where it can be seen
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    /// Whether the install program can still be told to stop: in the disk part its standard input is held for the rest of
    /// the plan, and its closing stops the program before its next step (or at READY). Once Install sent the rest, nothing
    /// can tell it to stop.
    fn can_stop(&self) -> bool {
        self.rest_to.as_ref().is_some_and(|to| to.lock().is_ok_and(|s| s.is_some()))
    }

    /// Stop and close: the install program's standard input closes, the way the install program is told to stop.
    fn stop_install(&mut self) {
        if let Some(to) = self.rest_to.take() {
            if let Ok(mut s) = to.lock() {
                s.take();
            }
        }
        self.note("the window was closed during the install: the install program was told to stop".into());
        self.close_ask = Some(CloseAsk::Stopping);
    }

    /// The question when the window is closed while the install program runs: what it is doing, and that stopping leaves the
    /// disk half-written; Keep installing first for Tab, before Stop and close. When it can no longer be stopped it says so
    /// and the window stays; once told to stop, it says it is stopping until the program has ended. A dialog named after its
    /// question for a screen reader.
    fn close_question(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(ask) = self.close_ask else { return };
        // how long the stopping note has waited for the program: after `stop_patience` it offers a way out (YGG-302)
        let waited = if ask == CloseAsk::Stopping {
            Some(self.stopping_since.get_or_insert_with(std::time::Instant::now).elapsed())
        } else {
            self.stopping_since = None;
            None
        };
        let waited_too_long = waited.is_some_and(|w| w >= self.stop_patience);
        if let Some(w) = waited.filter(|_| !waited_too_long) {
            ctx.request_repaint_after(self.stop_patience.saturating_sub(w));
        }
        let disk = if self.disks_used().is_empty() { "the disk".into() } else { self.onto() };
        let the_disk = if self.disks_used().len() > 1 { "the disks" } else { "the disk" };
        let (n, total, text) = &self.step;
        let doing = if *n > 0 {
            format!("Installing {} on {disk}: {} (step {n} of {total}).", self.os, text.to_lowercase())
        } else {
            format!("Installing {} on {disk}.", self.os)
        };
        let half = match self.way {
            Way::Manual => "the partitions changed so far stay changed, and the new system on them won't start until you install again",
            Way::Beside => "Windows is kept, but the new partition next to it won't have a working system until you install again",
            Way::Erase => "it was erased, and it won't have a working system until you install again",
        };
        let (title, body) = match ask {
            CloseAsk::Ask => (
                "Stop installing?",
                format!(
                    "{doing} Stopping now leaves {the_disk} half-written: {half}. It may take a moment to stop, and then this \
                         window closes."
                ),
            ),
            CloseAsk::CannotStop => (
                "Installation can't be stopped now",
                format!(
                    "{doing} After you click Install, installation can't be stopped. Stopping it while it writes the boot menu \
                         could leave your computer unable to start. The installer stays open until it's finished."
                ),
            ),
            CloseAsk::Stopping if waited_too_long => {
                let left = if *n >= 2 {
                    format!("The disk is left half-written ({half}), and the installation may still be using it")
                } else {
                    "Nothing on the disk has been changed yet".to_string()
                };
                (
                    "Stopping installation",
                    format!(
                        "Installation hasn't stopped after {} seconds. It may still be finishing its step or writing to a slow disk, or \
                         it may be stuck. If you close this window anyway, the installation keeps running without it. {left}. Restart \
                         your computer before you install again. That stops it.",
                        self.stop_patience.as_secs()
                    ),
                )
            }
            CloseAsk::Stopping => (
                "Stopping installation",
                if self.failed.is_some() {
                    "Installation stopped. This window closes in a moment.".to_string()
                } else {
                    format!("{doing} It's stopping now, and then this window closes.")
                },
            ),
        };
        #[derive(Clone, Copy, PartialEq)]
        enum Answer {
            Keep,
            Stop,
            Anyway,
        }
        let mut answer = None;
        let shown = question(ctx, "close-question", title).show(ctx, |ui| {
            question_text(ui, 440.0, title, |ui| {
                ui.add(egui::Label::new(RichText::new(&body).color(if ask == CloseAsk::Ask { pal.amber } else { pal.text })).wrap());
                if ask == CloseAsk::Stopping {
                    ui.add_space(8.0);
                    ui.spinner();
                }
            });
            let keep = smallwin::quiet("Keep installing", Answer::Keep);
            let line = match ask {
                CloseAsk::Stopping if waited_too_long => vec![smallwin::quiet("Close anyway", Answer::Anyway)],
                CloseAsk::Stopping => return,
                CloseAsk::CannotStop => vec![keep.focus(self.keyboard.answers(ui.ctx()))],
                CloseAsk::Ask => {
                    vec![keep.focus(self.keyboard.answers(ui.ctx())), smallwin::dangerous("Stop and close", Answer::Stop)]
                }
            };
            answer = smallwin::answers(ui, pal, line);
        });
        // Escape or a click beside it keeps installing; only Close anyway closes the stopping note
        let dismissed = ask != CloseAsk::Stopping && shown.should_close();
        if answer == Some(Answer::Anyway) {
            self.note("the install program had not ended: the window was closed anyway, the program left running".into());
            self.close_anyway = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if answer == Some(Answer::Stop) {
            self.stop_install();
        } else if answer == Some(Answer::Keep) || dismissed {
            self.close_ask = None;
        }
    }

    fn poll(&mut self) {
        let Some(rx) = &self.reports else { return };
        while let Ok(r) = rx.try_recv() {
            match &r {
                Report::Step(n, total, text) => {
                    self.step = (*n, *total, text.clone());
                    // that was the step before
                    self.doing.clear();
                }
                Report::Info(text) => self.doing = text.clone(),
                Report::Progress(n, done, text) => {
                    self.progress = (*n, *done);
                    if !text.is_empty() {
                        self.doing = text.clone();
                    }
                    continue;
                }
                Report::Error(e) => {
                    self.failed = Some(e.clone());
                    // nothing is going on any more
                    self.doing.clear();
                    // a failure while the later pages are answered is shown at once
                    self.page = Page::Installing;
                }
                Report::Ready => self.ready = true,
                Report::Updates(state) => {
                    self.updates.heard(state.clone(), std::time::Instant::now());
                    continue;
                }
                Report::Done => self.page = Page::Done,
                Report::Exited => {
                    self.running = false;
                    continue;
                }
                _ => {}
            }
            self.log.push(r);
        }
    }
}

/// The Summary's rows that the disk part was started from (what the Disk page's confirmation sent), marked "Locked": Back stops at
/// the Disk page, so they cannot be changed any more.
const SET_ROWS: [&str; 8] = ["Language", "Keyboard", "Time zone", "Disk", "Disks", "Encryption", "Layout", "Font"];

/// The erase question's last sentence: the pages up to and including the Disk page are what the disk part of the install is made
/// from, so Back stops there; the Summary marks their rows.
const FIXED_AFTER_THIS: &str = "After this, you won't be able to change the language, appearance, keyboard, time zone, or disk.";

/// What the failure page says about the disk: step 1 only checks; step 2 is where the install program begins to change it, so a
/// stop in step 2 may have come before or after the first change, and a stop after it leaves a disk without a working new
/// system and, when the whole disk was to be erased, one that is already erased.
fn failure_note(way: Way, step: usize, several: bool) -> &'static str {
    match (step, way) {
        (0 | 1, _) => "Nothing on the disk was changed. You can go back, make changes, and try again.",
        (2, Way::Erase) => {
            "The disk may already have been erased. What was on it may be gone, and the new system isn't complete, so your computer may \
             not start from this disk. Go back to try again, or open the installer again."
        }
        (2, Way::Manual) if several => {
            "The disks may already have been changed (the reason above names the one where it stopped), and the new system isn't \
             complete. Go back to choose the partitions again, or open the installer again."
        }
        (2, Way::Manual) => {
            "The disk may already have been changed, and the new system isn't \
             complete. Go back to choose the partitions again, or open the installer again."
        }
        (2, Way::Beside) => {
            "The disk may already have been changed, and the new system isn't \
             complete. Go back to try again, or open the installer again."
        }
        (_, Way::Erase) => {
            "The disk was already erased. What was on it is gone, and the new system isn't complete, so your computer can't start from \
             this disk yet. Go back to try again, or open the installer again."
        }
        (_, Way::Manual) if several => {
            "The disks were already changed, and the new system isn't complete. Go back to choose the partitions again, or open the \
             installer again."
        }
        (_, Way::Manual) => {
            "The disk was already changed, and the new system isn't complete. Go back to \
             choose the partitions again, or open the installer again."
        }
        (_, Way::Beside) => {
            "The disk was already changed, and the new system isn't complete. Go back to \
             try again, or open the installer again."
        }
    }
}

/// What someone keeping Windows with BitLocker needs before going on (YGG-266): installing beside Windows, or changing start-up
/// settings to start the installer (Secure Boot off, another boot order), can make Windows ask for its recovery key at its
/// next start, and without the key Windows and its files cannot be opened.
const BITLOCKER_NOTE: &str = "Windows on your computer is encrypted with BitLocker. Before you continue, save its recovery key \
                              somewhere other than this computer, such as in a photo or on paper. Installing alongside Windows, or \
                              changing startup settings like Secure Boot or the boot order, can make Windows ask for that key the next \
                              time it starts. Without the key, you can't open Windows or its files. You can find it on your Microsoft \
                              account's recovery key page (aka.ms/myrecoverykey), or in Windows: search for Manage BitLocker and choose \
                              Back up your recovery key.";

/// The note on a laptop without its charger, on the Summary (YGG-282) and in the question before the disk work (YGG-505): a
/// warning, never a reason to wait.
const BATTERY_NOTE: &str = "Your computer is running on battery power. Plug in the charger before you continue. If the battery runs out \
                            before installation is finished, the new system won't be complete and may not start.";

/// Why no disk shows on many computers sold with Windows, and what to do (YGG-275): the firmware keeps the drive behind its
/// RAID mode (Intel RST, VMD), where Linux has no driver for it. Windows set up under that mode does not start after the
/// switch to AHCI unless it is started once in Safe Mode, where it takes the AHCI driver in: the two `bcdedit` lines.
const NO_DISK_NOTE: &str = "No disks show up when your computer keeps its drive behind \"RAID On\", \"Intel RST\", or \"VMD\", as many \
                            computers sold with Windows do. In the firmware settings (press F2, Del, or F10 while your computer \
                            starts), set the storage (SATA) mode to AHCI and turn off VMD. Then start from this USB stick again. To \
                            keep Windows on that drive, prepare it before you switch, or it won't start. In Windows, open Command \
                            Prompt as an administrator and run \"bcdedit /set {current} safeboot minimal\". Restart into the firmware \
                            settings, switch to AHCI, and let Windows start once (it starts in Safe Mode). Then run \"bcdedit \
                            /deletevalue {current} safeboot\" and restart. If BitLocker is on, save its recovery key first \
                            (aka.ms/myrecoverykey), because Windows can ask for it after the switch.";

/// The BitLocker note, in amber on a panel of its own: on the Disk page when any disk has BitLocker, and in the question before
/// the disk work when that disk is the one chosen.
fn bitlocker_note(ui: &mut egui::Ui, pal: &Palette) {
    note_panel(ui, pal, BITLOCKER_NOTE);
}

/// A note in amber on a panel of its own (the BitLocker note, how to make room in Windows, the note on the battery).
fn note_panel(ui: &mut egui::Ui, pal: &Palette, text: &str) {
    egui::Frame::new().fill(pal.field).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width().min(780.0));
        ui.add(egui::Label::new(RichText::new(text).color(pal.amber)).wrap());
    });
}

/// A question over the page, named after its `title` for a screen reader: it looks like every small window inside one of our apps.
fn question(ctx: &egui::Context, id: &str, title: &str) -> egui::Modal {
    let id = egui::Id::unique(id);
    let frame = smallwin::frame(&ctx.global_style()).inner_margin(smallwin::MARGIN);
    egui::Modal::new(id).area(egui::Modal::default_area(id).accessible_name(title)).frame(frame)
}

/// What a question over the page says, above its answers: `width` wide, or as wide as the window has room for. Longer than the
/// window it scrolls (Page Up and Down do it too), so the answers are always in sight. Its own part of the dialog: a note that
/// comes or goes in it does not take the keyboard away from them (egui tells them apart by their place among the others).
fn question_text(ui: &mut egui::Ui, width: f32, title: &str, text: impl FnOnce(&mut egui::Ui)) {
    // (what `room` keeps free for a small window's title is the text's here)
    let room = smallwin::room(ui.ctx()) - vec2(0.0, smallwin::ANSWERS);
    ui.set_width(width.min(room.x));
    always_show_scroll_bars(ui);
    egui::ScrollArea::vertical().max_height(room.y).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(title).size(16.0).strong()).wrap());
        ui.add_space(6.0);
        text(ui);
        focus::follow(ui);
    });
}

/// The Summary's quiet line when the check of the medium failed (YGG-294).
fn medium_problem_line(why: &str) -> String {
    format!("Couldn't check the USB stick. {} Installation continues without the check.", reason(why, &(0, 0, String::new())).0)
}

/// The command for the check of the medium: the installer integration's program, when it says `check_medium = yes`.
fn medium_check_command(installer: Option<&yggdrasil_conf::integrations::Integration>) -> Option<Vec<String>> {
    installer.filter(|i| i.get("check_medium") == Some("yes")).and_then(|i| i.command("command"))
}

/// Whether the medium has any font to choose besides the defaults (otherwise the Appearance page offers the layout alone).
fn font_page_wanted(found: &[yggdrasil_ui::fonts::Found]) -> bool {
    found.iter().any(|f| f.file.is_some() && f.choice != &yggdrasil_conf::fonts::SANS[0] && f.choice != &yggdrasil_conf::fonts::MONO[0])
}

fn font_summary(sans: &str, mono: &str) -> String {
    let name =
        |id: &str, list: &[yggdrasil_conf::fonts::Choice]| list.iter().find(|c| c.id == id).map(|c| c.name).unwrap_or(id).to_string();
    format!("{}, {} for code", name(sans, yggdrasil_conf::fonts::SANS), name(mono, yggdrasil_conf::fonts::MONO))
}

/// The summary's Layout line.
fn layout_summary(layout: yggdrasil_conf::DesktopLayout) -> &'static str {
    match layout {
        yggdrasil_conf::DesktopLayout::MacOs => "macOS-style: top bar and dock",
        yggdrasil_conf::DesktopLayout::Windows => "Windows-style: taskbar",
    }
}

/// The Appearance page's two lists of fonts (the fonts the medium has; none when it has only the defaults), each with a line of
/// text in it; the new choice when one was clicked. To screen readers each card is a radio button named after its font, its
/// line about it the description, the one chosen checked (the card's own text is not read again), and each list a group of them.
fn font_page(
    ui: &mut egui::Ui,
    pal: &Palette,
    found: &[yggdrasil_ui::fonts::Found],
    sans: &'static str,
    mono: &'static str,
) -> Option<(&'static str, &'static str)> {
    if !found.is_empty() && !yggdrasil_ui::fonts::has_family(ui.ctx(), &yggdrasil_ui::fonts::preview_name(found[0].choice.id)) {
        yggdrasil_ui::fonts::show_previews(ui.ctx(), found);
    }
    let mut out = None;
    for (title, list, chosen, is_mono) in
        [("Text", yggdrasil_conf::fonts::SANS, sans, false), ("Code and terminals", yggdrasil_conf::fonts::MONO, mono, true)]
    {
        ui.add_space(6.0);
        ui.label(RichText::new(title).color(pal.dim));
        ui.scope_builder(egui::UiBuilder::new().id_salt(title), |ui| {
            readers::choices(ui, title);
            for c in list.iter().filter(|c| found.iter().any(|f| f.choice == *c && f.file.is_some())) {
                let on = c.id == chosen;
                let fill = if on { pal.select } else { pal.field };
                let r = egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 8)).show(
                    ui,
                    |ui| {
                        ui.set_width(ui.available_width().min(620.0));
                        let name = ui.label(RichText::new(c.name).family(yggdrasil_ui::fonts::bold()).color(if on {
                            pal.accent
                        } else {
                            pal.text
                        }));
                        readers::hide(&name);
                        let fam = yggdrasil_ui::fonts::preview_name(c.id);
                        if yggdrasil_ui::fonts::has_family(ui.ctx(), &fam) {
                            let sample = if is_mono {
                                "let total = items.len() + 10; // Il1 O0"
                            } else {
                                "Reading is easier when Il1 and O0 look different."
                            };
                            readers::hide(&ui.label(RichText::new(sample).size(18.0).family(egui::FontFamily::Name(fam.into()))));
                        }
                        readers::hide(&ui.add(egui::Label::new(RichText::new(c.note).size(12.5).color(pal.dim)).wrap()));
                    },
                );
                // (an id of its own: egui takes the keyboard from the frame's, which only the pointer can go to)
                let r = ui.interact(r.response.rect, ui.scope_id().with(("font", c.id)), egui::Sense::click());
                let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                readers::choice(&r, egui::Role::RadioButton, c.name, on);
                readers::describe(&r, c.note);
                if r.clicked() && !on {
                    out = Some(if is_mono { (sans, c.id) } else { (c.id, mono) });
                }
                ui.add_space(4.0);
            }
        });
    }
    out
}

fn title(ui: &mut egui::Ui, pal: &Palette, text: &str) {
    ui.label(RichText::new(text).size(24.0).family(yggdrasil_ui::fonts::bold()).color(pal.text));
}

fn heading(ui: &mut egui::Ui, pal: &Palette, name: &str, sub: &str) {
    title(ui, pal, name);
    ui.add_space(2.0);
    ui.label(RichText::new(sub).color(pal.dim));
    ui.add_space(14.0);
}

/// What is said once above the rows of a page while the computer is offline (`offline_note`).
fn offline_line(ui: &mut egui::Ui, pal: &Palette, note: Option<&str>) {
    if let Some(note) = note {
        ui.add(egui::Label::new(RichText::new(note).color(pal.amber)).wrap());
        ui.add_space(8.0);
    }
}

/// The scroll bars of `ui`'s page and lists, seen whenever there is more than fits, beside the content (YGG-278): egui's own show
/// only under the pointer, and a page cut off between two lines looked complete.
fn always_show_scroll_bars(ui: &mut egui::Ui) {
    let scroll = &mut ui.spacing_mut().scroll;
    scroll.floating_width = 6.0;
    scroll.floating_allocated_width = 10.0;
    scroll.dormant_handle_opacity = scroll.active_handle_opacity;
}

/// The step indicator to screen readers: page `i` (from 0) of the `count` shown.
fn step_text(i: usize, count: usize) -> String {
    format!("Step {} of {count}", i + 1)
}

/// The line beside Next while the Disk page's check runs: what it is checking now (its latest INFO line), when it said.
fn disk_checking_line(info: Option<&str>) -> String {
    match info {
        Some(i) => format!("Checking your computer: {i}"),
        None => "Checking your computer…".to_string(),
    }
}

/// Why Next (or Install) is greyed out, if it is: what the page still misses, the look at the network as Welcome is left, or a
/// system without an install program.
fn next_waits_for(missing: Option<&str>, checking: Option<&str>, no_installer: bool) -> Option<String> {
    if let Some(m) = missing {
        Some(m.to_string())
    } else if let Some(what) = checking {
        Some(what.to_string())
    } else if no_installer {
        Some("This system has no installer".into())
    } else {
        None
    }
}

/// How wide a field is, and a list to pick from.
const FIELD_WIDTH: f32 = 360.0;

/// A one-line field; the caller names it for screen readers (`Response::labelled_by` its label, or `accessible_name`). Its id
/// is its own, not its place on the page: a message that comes or goes above it must not take the keyboard away from it.
fn field(ui: &mut egui::Ui, id: impl egui::AsIdSalt, text: &mut String, hint: &str, secret: bool) -> egui::Response {
    let edit = egui::TextEdit::singleline(text).id_salt(id).hint_text(hint).desired_width(FIELD_WIDTH).margin(vec2(8.0, 6.0));
    if secret {
        yggdrasil_ui::widgets::password(ui, edit)
    } else {
        ui.add(edit)
    }
}

/// What is wrong with a field just drawn (`r`), under it (YGG-279): the message in amber, the field outlined in the same colour
/// (around its own outline, which still shows where the keyboard is), and the message its description to screen readers.
fn mark_field(ui: &mut egui::Ui, pal: &Palette, r: &egui::Response, text: &str) {
    readers::describe(r, text);
    let corners = ui.visuals().widgets.inactive.corner_radius;
    ui.painter().rect_stroke(r.rect, corners, egui::Stroke::new(2.0, pal.amber), egui::StrokeKind::Outside);
    ui.add(egui::Label::new(RichText::new(text).color(pal.amber)).wrap());
}

impl App {
    /// The keyboard chosen now.
    fn kb_chosen(&self) -> Option<&KbChoice> {
        self.kb_choices.iter().find(|c| c.layout == self.keymap && c.variant == self.keymap_variant)
    }

    fn choose_keyboard(&mut self, c: KbChoice) {
        try_keyboard(&c);
        let other = self.keymap != c.layout;
        self.keymap = c.layout;
        self.keymap_variant = c.variant;
        if other {
            self.extras_by_language();
        }
    }
}

/// A button that is ticked when `on`, with a mark before its name. The mark's room is kept on both sides, so the name stands in the
/// middle and the button has one width, ticked or not.
fn tick_button<'a>(pal: &Palette, name: &'a str, on: bool) -> egui::Button<'a> {
    let text = if on { pal.on_accent() } else { pal.text };
    let mark = |color| RichText::new("✔").color(color);
    let none = egui::Color32::TRANSPARENT;
    egui::Button::new((mark(if on { text } else { none }), RichText::new(name).color(text), mark(none)))
        .gap(8.0)
        .fill(if on { pal.accent } else { pal.field })
        .min_size(vec2(170.0, 32.0))
}

/// A list to pick one line from (shown through `label`), the chosen one highlighted and scrolled into view when the list opens.
/// For Tab it is one stop, the chosen line: the arrow keys, Page Up and Down, Home and End go through it (`focus::line`), Enter
/// or Space picks the line they are on. With `goes_to` the chosen line has the keyboard when that is sent to it (`Stop::Line`),
/// and with `again` the list shows the chosen line as when it opens. To screen readers a list named `name` (also
/// what tells it from another list), its lines the items, the chosen one selected.
#[allow(clippy::too_many_arguments)]
fn pick_list(
    ui: &mut egui::Ui,
    pal: &Palette,
    name: &str,
    items: &[String],
    chosen: &mut String,
    height: f32,
    goes_to: Option<&mut Keyboard>,
    again: bool,
    label: impl Fn(&str) -> String,
) {
    let seen = egui::Id::unique(("pick-list-shown", name));
    let opening = again || !ui.ctx().data(|d| d.get_temp::<bool>(seen).unwrap_or(false));
    // the line that has the keyboard: which it is, and its id
    let line = egui::Id::unique(("pick-list-line", name));
    let held = ui.memory(|m| m.focused());
    let held = ui.data(|d| d.get_temp::<(usize, egui::Id)>(line)).filter(|(i, id)| held == Some(*id) && *i < items.len());
    let at = held.map(|(i, _)| i).or_else(|| items.iter().position(|it| it == chosen)).unwrap_or(0);
    // as high as whole lines are: of the next one there is nothing to see, rather than a few specks
    let (line_h, gap) =
        (26.0_f32.max(ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y), ui.spacing().item_spacing.y);
    let lines = ((height + gap) / (line_h + gap)).floor().max(1.0);
    let height = lines * (line_h + gap) - gap;
    steady(ui, name, |ui| {
        // as wide as a field, the scroll bar at its edge
        focus::list(ui, egui::ScrollArea::vertical().id_salt(name).max_height(height).max_width(FIELD_WIDTH), |ui, _| {
            readers::list(ui, name);
            let width = ui.available_width();
            let mut ids = vec![];
            let (mut stop, mut middle) = (None, None);
            for (i, it) in items.iter().enumerate() {
                let on = it == chosen;
                let text = label(it);
                let r = ui.add(
                    egui::Button::new(RichText::new(&text).color(if on { pal.on_accent() } else { pal.text }))
                        .fill(if on { pal.accent } else { egui::Color32::TRANSPARENT })
                        .min_size(vec2(width, 26.0))
                        .truncate()
                        .sense(if i == at { egui::Sense::click() } else { egui::Sense::CLICK }),
                );
                readers::item(&r, &text, on);
                if r.clicked() {
                    *chosen = it.clone();
                }
                if on && opening {
                    // (an even number of lines has no middle one)
                    let half = if lines % 2.0 == 0.0 { (line_h + gap) / 2.0 } else { 0.0 };
                    middle = Some(r.rect.translate(vec2(0.0, half)));
                }
                ids.push(r.id);
                if i == at {
                    stop = Some(r);
                }
            }
            if let Some(stop) = &stop {
                if let Some(keyboard) = goes_to {
                    keyboard.take(Stop::Line, stop);
                }
                let to = focus::line(stop, at, ids.len());
                if let Some(to) = to {
                    ui.memory_mut(|m| m.request_focus(ids[to]));
                }
                let now = to.unwrap_or(at);
                ui.data_mut(|d| d.insert_temp(line, (now, ids[now])));
            }
            middle
        });
    });
    ui.ctx().data_mut(|d| d.insert_temp(seen, true));
}

/// The accent colour that is set, read again only when the settings changed.
fn accent(ctx: &egui::Context) -> Option<[u8; 3]> {
    let id = egui::Id::unique("installer-accent");
    if theme::settings_changed(ctx, "installer-accent") {
        ctx.data_mut(|d| d.insert_temp(id, theme::system_accent()));
    }
    ctx.data(|d| d.get_temp::<Option<[u8; 3]>>(id)).flatten()
}

/// How often the pages look whether the network or the charger changed.
const LOOK_EVERY: std::time::Duration = if cfg!(test) { std::time::Duration::from_millis(20) } else { std::time::Duration::from_secs(4) };

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let accent = accent(ui.ctx());
        // the live session's style (dark unless it was set to light), read once
        static DARK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let dark = *DARK.get_or_init(theme::system_dark);
        theme::apply(ui.ctx(), dark, accent);
        self.window(ui, theme::palette_for(dark, accent));
    }

    /// Also while the window is minimized or hidden: the install program's reports, and a close asked for meanwhile (from the
    /// taskbar, or by the session) is held back while it runs.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.poll_checks();
        self.guard_close(ctx);
    }
}

impl App {
    /// The window in the colours `pal`.
    fn window(&mut self, ui: &mut egui::Ui, pal: Palette) {
        let ctx = ui.ctx().clone();
        chrome::resize_edges(&ctx);
        keyboard::no_repeats(&ctx);
        self.move_keyboard(&ctx);
        let mut go: Option<Page> = None;
        if self.page == Page::Welcome && self.net.decided() {
            go = self.next_page(Page::Welcome);
        }
        // the network, on every page up to the summary: the Network page looks at everything, the others at the adapters only
        // (a cable or a USB Wi-Fi adapter plugged in later)
        match self.page {
            Page::Network => self.net.tick(&ctx, LOOK_EVERY),
            Page::Installing | Page::Done => self.net.rest(),
            // a first full look while the language is chosen, so the Network page has its list at once
            Page::Welcome if self.net.snap.is_none() => self.net.tick(&ctx, std::time::Duration::from_secs(3600)),
            _ => self.net.watch(&ctx, LOOK_EVERY),
        }
        if self.page == Page::Summary || self.confirm_erase {
            self.watch_power(&ctx, LOOK_EVERY);
        } else {
            self.power_looks = None;
        }
        if let Some(stop) = self.net.then.take() {
            self.keyboard.to(stop);
        }
        // after a join opened from a later page: back there
        if self.page == Page::Network && std::mem::take(&mut self.net.joined) {
            go = self.return_to.take().or(go);
        }
        if !matches!(self.page, Page::Installing | Page::Done) {
            let (choices, now) = (self.choices(), std::time::Instant::now());
            if self.updates.tell_now(&choices, self.page == Page::Summary, now) {
                self.tell_choices(&choices);
            }
            // what is chosen comes with the updates, when these are fetched
            self.prefetch.tick(self.net.online() && !self.updates.fetches(), &choices, now);
            // nothing else draws the window again: how far the download is, and the choices once they have stayed put
            let running = self.prefetch.running.is_some().then_some(std::time::Duration::from_secs(1));
            for wait in [running, self.prefetch.settles_in(now), self.updates.settles_in(now)].into_iter().flatten() {
                ctx.request_repaint_after(wait);
            }
        }
        let mut install = false;

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin { left: 28, right: 12, top: 8, bottom: 18 }))
            .show(ui, |ui| {
                ui.spacing_mut().button_padding = PADDING;
                ui.horizontal(|ui| {
                    // (as high as the window's buttons, so what stands before them is in the middle too)
                    ui.set_min_height(30.0);
                    let installing = matches!(self.page, Page::Installing);
                    if !installing {
                        chrome::strip_start(ui, &pal);
                    }
                    // where in the steps we are, beside the window's buttons or, with these at the right (or none), where the strip begins:
                    // to screen readers "Step 3 of 10", of which the bars are a picture
                    let pages = self.pages();
                    if let Some(i) = pages.iter().position(|p| *p == self.page) {
                        // (with room left beside them to move the window by)
                        let wide = ((ui.available_width() - chrome::end_width(ui) - 60.0) / pages.len() as f32
                            - ui.spacing().item_spacing.x)
                            .clamp(8.0, 44.0);
                        let bars = ui.horizontal(|ui| {
                            for (k, _) in pages.iter().enumerate() {
                                let (r, _) = ui.allocate_exact_size(vec2(wide, 4.0), egui::Sense::hover());
                                // (told apart by more than their colour: those to come are thinner)
                                let (r, c) = if k <= i { (r, pal.accent) } else { (r.shrink2(vec2(0.0, 1.0)), pal.mark()) };
                                ui.painter().rect_filled(r, CornerRadius::same(2), c);
                            }
                        });
                        let said = step_text(i, pages.len());
                        bars.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
                        chrome::drag_by(ui, bars.response.rect.expand2(vec2(0.0, 10.0)), "steps");
                    }
                    if installing {
                        chrome::drag_area(ui, ui.available_width());
                    } else {
                        chrome::strip_end(ui, &pal);
                    }
                });
                ui.add_space(16.0);
                let footer = 54.0;
                let body_h = ui.available_height() - footer;
                ui.allocate_ui(vec2(ui.available_width() - 16.0, body_h), |ui| {
                    ui.set_min_height(body_h);
                    always_show_scroll_bars(ui);
                    // a long page (manual partitions, the summary of them) scrolls; the buttons below stay where they are
                    egui::ScrollArea::vertical().id_salt(("page", self.page as u8)).max_height(body_h).auto_shrink([false, false]).show(
                        ui,
                        |ui| {
                            // a USB Wi-Fi adapter plugged in on a later page, while offline: join a network, then come back here
                            if self.net.new_adapter
                                && !self.net.online()
                                && !matches!(self.page, Page::Welcome | Page::Network | Page::Installing | Page::Done)
                            {
                                egui::Frame::new()
                                    .fill(pal.field)
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            level(ui);
                                            ui.label("A Wi-Fi adapter was plugged in.");
                                            if ui
                                                .add(
                                                    egui::Button::new(RichText::new("Join a Wi-Fi network").color(pal.on_accent()))
                                                        .fill(pal.accent),
                                                )
                                                .clicked()
                                            {
                                                go = Some(self.open_network(self.page));
                                            }
                                            let no = ui.button("Not now");
                                            if no.clicked() {
                                                self.net.new_adapter = false;
                                                self.keyboard.leave(&no, Stop::First);
                                            }
                                        });
                                    });
                                ui.add_space(10.0);
                            }
                            // (steady: the offer above comes and goes)
                            steady(ui, "page", |ui| match self.page {
                                Page::Welcome => {
                                    heading(
                                        ui,
                                        &pal,
                                        &format!("Welcome to {}", self.os),
                                        &format!(
                                            "{} will be installed on your computer. It takes a few minutes, and nothing is sent anywhere.",
                                            self.os
                                        ),
                                    );
                                    if self.command.is_none() && !self.demo {
                                        ui.label(
                                            RichText::new("This system has no installer (no integration of kind \"installer\").")
                                                .color(pal.red),
                                        );
                                    }
                                    if let Some(problem) = &self.computer_problem {
                                        reason_ui(ui, &pal, &reason(problem, &(0, 0, String::new())));
                                        ui.add_space(8.0);
                                    }
                                    self.language_ui(ui, &pal, (body_h - 190.0).max(120.0));
                                }
                                Page::Appearance => {
                                    heading(
                                        ui,
                                        &pal,
                                        "Appearance",
                                        "Choose how your desktop is arranged and which font it uses. You can change \
                                                         both later in Settings > Appearance.",
                                    );
                                    ui.label(RichText::new("Layout").color(pal.dim));
                                    ui.add_space(4.0);
                                    if let Some(l) = widgets::layout_choice(ui, &pal, self.layout) {
                                        self.layout = l;
                                    }
                                    if let Some(card) = ctx.read_response(widgets::layout_card(self.layout)) {
                                        self.keyboard.take(Stop::First, &card);
                                    }
                                    if font_page_wanted(&self.font_found) {
                                        ui.add_space(18.0);
                                        ui.label(RichText::new("Font").size(18.0).family(yggdrasil_ui::fonts::bold()).color(pal.text));
                                        ui.label(
                                            RichText::new(
                                                "The font used throughout the system, including here. Choose the one that's easiest \
                                                    to read.",
                                            )
                                            .color(pal.dim),
                                        );
                                    }
                                    if let Some((sans, mono)) = font_page(ui, &pal, &self.font_found, self.font, self.font_mono) {
                                        self.font = sans;
                                        self.font_mono = mono;
                                        let fam = |id: &str, list: &'static [yggdrasil_conf::fonts::Choice]| {
                                            list.iter().find(|c| c.id == id).map(|c| c.family).unwrap_or("sans-serif")
                                        };
                                        let (s, m) = (fam(sans, yggdrasil_conf::fonts::SANS), fam(mono, yggdrasil_conf::fonts::MONO));
                                        // this window shows the choice at once (the live system's own setting is not changed)
                                        yggdrasil_ui::fonts::preview_families(&ctx, Some((s, m)));
                                    }
                                }
                                Page::Network => {
                                    heading(
                                        ui,
                                        &pal,
                                        "Connect to a network",
                                        "Drivers, browsers, and updates are downloaded during installation. A \
                                                                   network you join here is saved for the installed system.",
                                    );
                                    network::page(ui, &pal, &mut self.net, &mut self.keyboard);
                                }
                                Page::Keyboard => {
                                    heading(ui, &pal, "Keyboard", "Choose your keyboard layout. Type in the box to try it.");
                                    // the arrangement first, then the keyboards of that kind
                                    let mut new_type = None;
                                    ui.horizontal_wrapped(|ui| {
                                        for (t, name, what) in KB_TYPES {
                                            let on = self.kb_type == t;
                                            let b =
                                                egui::Button::new(RichText::new(name).color(if on { pal.on_accent() } else { pal.text }))
                                                    .fill(if on { pal.accent } else { pal.field })
                                                    .min_size(vec2(84.0, 30.0));
                                            let r = ui.add(b).on_hover_text(what);
                                            // a choice of one, what the arrangement is for its description
                                            readers::choice(&r, egui::Role::RadioButton, name, on);
                                            if on {
                                                self.keyboard.take(Stop::First, &r);
                                            }
                                            if r.clicked() {
                                                new_type = Some(t);
                                            }
                                        }
                                    });
                                    if let Some(t) = new_type {
                                        self.kb_type = t;
                                        if self.kb_chosen().map(|c| c.kind != t).unwrap_or(true) {
                                            // the usual one of that kind, so something of it is chosen at once
                                            let usual = match t {
                                                KbType::Qwerty => ("us", ""),
                                                KbType::Qwertz => ("de", ""),
                                                KbType::Azerty => ("fr", ""),
                                                KbType::Dvorak => ("us", "dvorak"),
                                                KbType::Colemak => ("us", "colemak"),
                                                KbType::Other => ("", ""),
                                            };
                                            let pick = self
                                                .kb_choices
                                                .iter()
                                                .find(|c| c.kind == t && c.layout == usual.0 && c.variant == usual.1)
                                                .or_else(|| self.kb_choices.iter().find(|c| c.kind == t))
                                                .cloned();
                                            if let Some(c) = pick {
                                                self.choose_keyboard(c);
                                            }
                                        }
                                    }
                                    ui.add_space(6.0);
                                    let shown: Vec<KbChoice> = self.kb_choices.iter().filter(|c| c.kind == self.kb_type).cloned().collect();
                                    let keys: Vec<String> = shown.iter().map(KbChoice::key).collect();
                                    let mut km = format!("{}|{}", self.keymap, self.keymap_variant);
                                    pick_list(ui, &pal, "Keyboard layout", &keys, &mut km, (body_h - 190.0).max(120.0), None, false, |k| {
                                        shown.iter().find(|c| c.key() == k).map(KbChoice::label).unwrap_or_else(|| k.to_string())
                                    });
                                    if km != format!("{}|{}", self.keymap, self.keymap_variant) {
                                        if let Some(c) = shown.iter().find(|c| c.key() == km).cloned() {
                                            self.choose_keyboard(c);
                                        }
                                    }
                                    ui.add_space(8.0);
                                    let try_it = field(ui, "try-keyboard", &mut self.test_text, "Try your keyboard here", false)
                                        .accessible_name("Try your keyboard here");
                                    if entered(&try_it) {
                                        self.keyboard.to(Stop::Next);
                                    }
                                }
                                Page::TimeZone => {
                                    heading(
                                        ui,
                                        &pal,
                                        "Time zone",
                                        "Choose the time zone for the clock. Click your part of the map, or type a city.",
                                    );
                                    if self.keyboard.wanted(Stop::First) {
                                        self.keyboard = Keyboard::default();
                                        self.zones.take_keyboard();
                                    }
                                    let opts =
                                        yggdrasil_tzpicker::Options { list_height: (body_h - 120.0).max(220.0), ..Default::default() };
                                    if let Some(z) = self.zones.show(ui, &pal, &self.zone, opts) {
                                        self.zone = z;
                                    }
                                }
                                Page::Disk => self.disk_page(ui, &pal),
                                Page::Account => self.account_page(ui, &pal),
                                Page::Browsers => {
                                    heading(
                                        ui,
                                        &pal,
                                        "Browsers",
                                        "Choose one or more. The default browser opens your links. You can get the others \
                                                       from Agora at any time.",
                                    );
                                    let mut toggle = None;
                                    let mut make_default = None;
                                    let here: Vec<bool> = self.browsers.iter().map(|b| b.here).collect();
                                    let offline = offline_note(&here).filter(|_| !self.net.online());
                                    offline_line(ui, &pal, offline.as_deref());
                                    for b in &self.browsers {
                                        let note = note_of(&b.note, offline.is_some() && !b.here && here.contains(&true));
                                        let on = self.chosen_browsers.contains(&b.id);
                                        // (steady: the "Default browser" lines come and go with what is chosen)
                                        steady(ui, &b.id, |ui| {
                                            ui.horizontal(|ui| {
                                                let r = ui.add(tick_button(&pal, &b.name, on));
                                                // any number of them: a check box by the browser's name (not the ✔), its note the description
                                                readers::choice(&r, egui::Role::CheckBox, &b.name, on);
                                                readers::describe(&r, &note);
                                                self.keyboard.take(Stop::First, &r);
                                                if r.clicked() {
                                                    toggle = Some(b.id.clone());
                                                }
                                                ui.add(egui::Label::new(RichText::new(note).color(pal.dim)).wrap());
                                            })
                                        });
                                        if on && self.chosen_browsers.len() > 1 {
                                            steady(ui, (&b.id, "default"), |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.add_space(18.0);
                                                    // each chosen browser's "Default browser", named after the browser for a screen reader
                                                    if ui
                                                        .radio(self.default_browser == b.id, "Default browser")
                                                        .accessible_name(format!("{} as the default browser", b.name))
                                                        .clicked()
                                                    {
                                                        make_default = Some(b.id.clone());
                                                    }
                                                })
                                            });
                                        }
                                        ui.add_space(4.0);
                                    }
                                    if let Some(id) = toggle {
                                        self.toggle_browser(&id);
                                    }
                                    if let Some(id) = make_default {
                                        self.default_browser = id;
                                    }
                                    ui.add_space(8.0);
                                    if self.chosen_browsers.is_empty() {
                                        ui.label(RichText::new("No browser selected. You can get one from Agora later.").color(pal.amber));
                                    } else if offline.is_none() && here.contains(&false) {
                                        let which = if here.contains(&true) {
                                            "Browsers that aren't included with the installer"
                                        } else {
                                            "Browsers"
                                        };
                                        let said = format!(
                                            "{which} are downloaded during installation. If one can't be downloaded, you can get it from \
                                             Agora later."
                                        );
                                        ui.add(egui::Label::new(RichText::new(said).color(pal.dim)).wrap());
                                    }
                                }
                                Page::Extras => {
                                    heading(ui, &pal, &self.extras_title.clone(), &self.extras_intro.clone());
                                    let mut toggle = None;
                                    let mut group = "";
                                    // (its own copy: a click on the page changes the choices)
                                    let offered: Vec<Extra> = self.offered().into_iter().cloned().collect();
                                    let here: Vec<bool> = offered.iter().map(|e| e.here).collect();
                                    let offline = offline_note(&here).filter(|_| !self.net.online());
                                    offline_line(ui, &pal, offline.as_deref());
                                    for e in &offered {
                                        let note = note_of(&e.note, offline.is_some() && !e.here && here.contains(&true));
                                        if e.group != group {
                                            group = &e.group;
                                            if !group.is_empty() {
                                                ui.add_space(6.0);
                                                ui.label(RichText::new(group).strong().color(pal.dim));
                                                ui.add_space(4.0);
                                            }
                                        }
                                        let on = self.chosen_extras.contains(&e.id);
                                        ui.horizontal(|ui| {
                                            let r = ui.add(tick_button(&pal, &e.name, on));
                                            readers::choice(&r, egui::Role::CheckBox, &e.name, on);
                                            readers::describe(&r, &note);
                                            self.keyboard.take(Stop::First, &r);
                                            if r.clicked() {
                                                toggle = Some(e.id.clone());
                                            }
                                            ui.add(egui::Label::new(RichText::new(note).color(pal.dim)).wrap());
                                        });
                                        ui.add_space(8.0);
                                    }
                                    if let Some(id) = toggle {
                                        self.toggle_extra(&id);
                                    }
                                }
                                Page::Summary => {
                                    heading(
                            ui,
                            &pal,
                            "Summary",
                            "Check your choices. Installation has already started, so you can't change the rows marked “Locked”.",
                        );
                                    if self.on_battery {
                                        note_panel(ui, &pal, BATTERY_NOTE);
                                        ui.add_space(10.0);
                                    }
                                    let net_state = self.net.state();
                                    let used = self.disks_used();
                                    let how = match self.way {
                                        Way::Erase => "erased",
                                        Way::Beside => "alongside Windows",
                                        Way::Manual => "partitions you chose",
                                    };
                                    let disks: Vec<String> =
                                        used.iter().map(|d| format!("{}, {how}", disk_among(d, &self.disks))).collect();
                                    let open = self.left_open();
                                    let encryption = match (self.encrypt, &open[..]) {
                                        (false, _) => "Off".to_string(),
                                        (true, []) => "On".to_string(),
                                        (true, _) => format!("On. {}.", kept_open(&open)),
                                    };
                                    let graphics = self.graphics.lock().map(|g| g.clone()).unwrap_or_default();
                                    let rows = [
                                        ("Language", self.languages.label(&self.locale)),
                                        ("Keyboard", self.kb_chosen().map(KbChoice::label).unwrap_or_else(|| self.keymap.clone())),
                                        ("Time zone", self.zones.catalog().label(&self.zone)),
                                        ("Network", net_state.summary()),
                                        (if disks.len() > 1 { "Disks" } else { "Disk" }, disks.join("\n")),
                                        ("Encryption", encryption),
                                        ("Account", format!("{} ({})", self.name.trim(), self.login)),
                                        ("Computer name", self.hostname.clone()),
                                        ("Graphics", graphics.chips.join("\n")),
                                        ("Layout", layout_summary(self.layout).to_string()),
                                        (
                                            "Font",
                                            if font_page_wanted(&self.font_found) {
                                                font_summary(self.font, self.font_mono)
                                            } else {
                                                String::new()
                                            },
                                        ),
                                        (
                                            "Browsers",
                                            if self.browsers.is_empty() {
                                                String::new()
                                            } else if self.chosen_browsers.is_empty() {
                                                "None".to_string()
                                            } else {
                                                self.chosen_browsers
                                                    .iter()
                                                    .map(|c| {
                                                        if *c == self.default_browser && self.chosen_browsers.len() > 1 {
                                                            format!("{} (default)", self.browser_name(c))
                                                        } else {
                                                            self.browser_name(c)
                                                        }
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join(", ")
                                            },
                                        ),
                                    ];
                                    let extras: Vec<&str> = self.offered_chosen().iter().map(|e| e.name.as_str()).collect();
                                    let extras_row = match extras[..] {
                                        [] if self.offered().is_empty() => String::new(),
                                        [] => "None".to_string(),
                                        _ => extras.join(", "),
                                    };
                                    let extras_title = self.extras_title.clone();
                                    let rows: Vec<(&str, String)> =
                                        rows.into_iter().chain(std::iter::once((extras_title.as_str(), extras_row))).collect();
                                    // (a long value wraps: beside it are its name and "Locked")
                                    let widest = (ui.available_width() - 210.0).max(120.0);
                                    egui::Grid::new("summary").num_columns(3).max_col_width(widest).spacing(vec2(24.0, 8.0)).show(
                                        ui,
                                        |ui| {
                                            for (k, v) in rows.into_iter().filter(|(_, v)| !v.is_empty()) {
                                                ui.label(RichText::new(k).color(pal.dim));
                                                ui.label(v);
                                                if SET_ROWS.contains(&k) {
                                                    ui.label(RichText::new("Locked").color(pal.dim));
                                                }
                                                ui.end_row();
                                            }
                                        },
                                    );
                                    let changes = self.disk_changes();
                                    if !changes.is_empty() {
                                        ui.add_space(10.0);
                                        let several = changes.len() > 1;
                                        ui.label(
                                            RichText::new(if several { "Changes to the disks" } else { "Changes to the disk" })
                                                .color(pal.dim),
                                        );
                                        for (d, lines) in changes {
                                            if several {
                                                ui.add(egui::Label::new(format!("{} ({})", disk_name(d), d.path)).wrap());
                                            }
                                            for line in lines {
                                                ui.add(egui::Label::new(format!("•  {line}")).wrap());
                                            }
                                        }
                                    }
                                    for note in &graphics.notes {
                                        ui.add_space(10.0);
                                        ui.add(egui::Label::new(RichText::new(note).color(pal.amber)).wrap());
                                    }
                                    if let Some(note) = network::summary_note(self.net.snap.as_ref()) {
                                        ui.add_space(10.0);
                                        ui.add(egui::Label::new(RichText::new(note).color(pal.amber)).wrap());
                                        // offline with Wi-Fi (an adapter plugged in after the step was skipped, or the step skipped): back to it
                                        if self.net.snap.as_ref().is_some_and(|s| s.has_wifi())
                                            && ui.button("Join a Wi-Fi network").clicked()
                                        {
                                            go = Some(self.open_network(Page::Summary));
                                        }
                                    }
                                    // the check of the medium, when it failed (the install goes on without it)
                                    if let Some(why) = self.medium_problem.lock().ok().and_then(|p| p.clone()) {
                                        ui.add_space(6.0);
                                        ui.add(egui::Label::new(RichText::new(medium_problem_line(&why)).color(pal.dim)).wrap());
                                    }
                                    // getting the downloads ready (quietly; nothing waits on it): the updates' line alone while they bring
                                    // what is chosen, or a `--prefetch` stopped or failed before would contradict it
                                    let getting_ready = if self.updates.fetches() { String::new() } else { self.prefetch.status.line() };
                                    for line in [getting_ready, self.updates.line()].iter().filter(|l| !l.is_empty()) {
                                        ui.add_space(6.0);
                                        ui.label(RichText::new(line).color(pal.dim));
                                    }
                                }
                                Page::Installing => self.installing_page(ui, &pal),
                                Page::Done => self.done_page(ui, &pal),
                            });
                            focus::follow(ui);
                        },
                    );
                });
                // Back and Next
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(14.0);
                    match self.page {
                        Page::Done => {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("Restart now").color(pal.on_accent()))
                                        .fill(pal.accent)
                                        .min_size(vec2(120.0, 34.0)),
                                )
                                .clicked()
                            {
                                if let Some(command) = self.restart_command() {
                                    restart::now(command, &self.not_restarted, ui.ctx());
                                }
                            }
                        }
                        Page::Installing => {
                            if self.failed.is_some() && ui.add(egui::Button::new("Back").min_size(vec2(90.0, 34.0))).clicked() {
                                self.back_after_failure();
                            }
                        }
                        page => {
                            let last = page == Page::Summary;
                            let missing = self.missing(page);
                            let label = if last {
                                "Install"
                            } else if page == Page::Network && self.net.state().note().is_some() {
                                "Skip"
                            } else {
                                "Next"
                            };
                            let checking = if page == Page::Welcome && self.net.deciding() {
                                Some("Checking the network…".to_string())
                            } else if page == Page::Disk && self.disk_check.is_some() {
                                Some(disk_checking_line(self.disk_check_info.as_deref()))
                            } else {
                                None
                            };
                            let no_installer = self.command.is_none() && !self.demo;
                            // Next on the right, Back beside it and before it for Tab and screen readers: Next's room is kept for it
                            let text = egui::WidgetText::from(RichText::new(label).color(if last {
                                pal.on(pal.red_fill)
                            } else {
                                pal.on_accent()
                            }))
                            .into_galley(
                                ui,
                                Some(egui::TextWrapMode::Extend),
                                f32::INFINITY,
                                egui::TextStyle::Button,
                            );
                            let (_, room) = ui.allocate_space(vec2((text.size().x + 2.0 * ui.spacing().button_padding.x).max(110.0), 34.0));
                            if let Some(back) = self.prev_page(page) {
                                // not while the disk check runs: its answer belongs to the Disk page
                                let back_ok = !(page == Page::Disk && self.disk_check.is_some());
                                let r = ui.add_enabled(back_ok, egui::Button::new("Back").min_size(vec2(90.0, 34.0)));
                                // the Summary has nothing to choose: the keyboard starts at Back, and Install is gone to
                                if last {
                                    self.keyboard.take(Stop::First, &r);
                                }
                                if r.clicked() {
                                    go = Some(back);
                                }
                            }
                            let next = egui::Button::new(text).fill(if last { pal.red_fill } else { pal.accent }).min_size(room.size());
                            let ready = missing.is_none() && checking.is_none() && !no_installer;
                            let r = ui.new_child(egui::UiBuilder::new().max_rect(room)).add_enabled(ready, next);
                            // the networks are still being looked for: the first of them may yet come
                            let looking = page == Page::Network && self.net.snap.is_none();
                            if ready && !last && !looking {
                                self.keyboard.take(Stop::First, &r);
                            }
                            if !last {
                                self.keyboard.take(Stop::Next, &r);
                            }
                            // (never Install: that one is pressed itself)
                            let enter = !last && self.keyboard.wanted(Stop::PressNext);
                            self.keyboard.take(Stop::PressNext, &r);
                            // why it waits, to screen readers as Next's description (the line beside it comes after the buttons)
                            if let Some(why) = next_waits_for(missing.as_deref(), checking.as_deref(), no_installer) {
                                readers::describe(&r, &why);
                            }
                            if let Some(m) = missing.clone() {
                                r.on_disabled_hover_text(m);
                            } else if r.clicked() || (enter && ready) {
                                if last {
                                    install = true;
                                } else if page == Page::Welcome {
                                    // whether the Network page is needed: asked now, the next page once it is known
                                    self.net.start_deciding(&ctx);
                                } else if page == Page::Network && self.return_to.is_some() {
                                    go = self.return_to.take();
                                } else if page == Page::Disk && !self.started && !self.demo {
                                    // the point of no return: step 1's checks first, then the question; the disk work starts at once
                                    self.start_disk_check(&ctx);
                                } else {
                                    go = self.next_page(page);
                                }
                            }
                            let missing_now = missing.is_some();
                            ui.add_space(BESIDE_BACK - ui.spacing().item_spacing.x);
                            // (in a narrow window its end is cut off, not its beginning)
                            let beside =
                                |ui: &mut egui::Ui, text: String| ui.add(egui::Label::new(RichText::new(text).color(pal.dim)).truncate());
                            if let Some(m) = missing {
                                beside(ui, m);
                            }
                            if let Some(what) = checking {
                                beside(ui, what);
                                ui.spinner();
                            }
                            // the disk work under way while the later pages are answered
                            if self.started && !missing_now {
                                let (n, total, text) = self.step.clone();
                                let line = if self.ready {
                                    "Ready. Click Install to finish.".to_string()
                                } else if total > 0 {
                                    format!("{text} ({n} of {total})")
                                } else {
                                    "Preparing the disk…".to_string()
                                };
                                // (no spinner: it would draw the window without pause for as long as the copy takes)
                                beside(ui, line);
                            }
                        }
                    }
                });
            });
        if let Some(p) = go {
            if self.page == Page::Network && p != Page::Network {
                self.return_to = None;
            }
            self.page = p;
        }
        if install {
            self.install_clicked();
        }
        if self.updates.ask.is_some() {
            self.updates_question(&ctx, &pal);
        }
        if self.confirm_erase {
            self.erase_question(&ctx, &pal);
        }
        if self.close_ask.is_some() {
            self.close_question(&ctx, &pal);
        }
        self.keyboard.give_back(&ctx);
        focus::ring(&ctx, &pal);
        chrome::outline(&ctx, &pal);
    }
}

fn main() -> eframe::Result {
    let demo = std::env::args().skip_while(|a| a != "--demo").nth(1);
    if demo.as_deref() == Some("already-running") {
        return small_window(AlreadyRunning { pid: None, raise: |_| false, not_found: false, keyboard: Keyboard::opened() });
    }
    if demo.as_deref() == Some("still-installing") {
        return small_window(StillInstalling { pid: Some(4242), look: || Some(Some(4242)), ended: false, keyboard: Keyboard::opened() });
    }
    // one installer at a time (YGG-268; not for the screenshots' sample windows); without a runtime folder, no lock
    let _lock = match std::env::var_os("XDG_RUNTIME_DIR").filter(|_| demo.is_none()).map(|d| instance::take(std::path::Path::new(&d))) {
        Some(Ok(instance::Taken::Theirs(pid))) => {
            return small_window(AlreadyRunning { pid, raise: instance::raise, not_found: false, keyboard: Keyboard::opened() })
        }
        Some(Ok(instance::Taken::Ours(held))) => Some(held),
        _ => None,
    };
    // an install program still running from a window that was killed (YGG-299): said instead of starting another
    if demo.is_none() {
        if let Some(pid) = install_running() {
            return small_window(StillInstalling { pid, look: install_running, ended: false, keyboard: Keyboard::opened() });
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 620.0])
            .with_min_inner_size([620.0, 520.0])
            .with_title("Install")
            .with_app_id("yggdrasil-installer")
            .with_decorations(false),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        "Install",
        options,
        Box::new(|cc| {
            // the system font, with the real bold face for the headings
            yggdrasil_ui::fonts::want_bold(&cc.egui_ctx);
            let mut app = App::new();
            app.start_medium_check();
            app.start_computer_check(&cc.egui_ctx);
            app.start_graphics(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

/// The second installer window (YGG-268): another one is open, and an install may run in it. Show it brings that one to the
/// front (`raise`, by its process id) and closes this one; Close closes this one.
struct AlreadyRunning {
    pid: Option<u32>,
    raise: fn(u32) -> bool,
    /// Show it found no window to bring to the front.
    not_found: bool,
    keyboard: Keyboard,
}

impl AlreadyRunning {
    fn show(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.label(RichText::new("The installer is already open").size(20.0).strong());
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                RichText::new("Only one installer can run at a time. The other window may be in the middle of an installation.")
                    .color(pal.text),
            )
            .wrap(),
        );
        if self.not_found {
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(RichText::new("Couldn't bring it to the front. Look for it among your open windows.").color(pal.amber))
                    .wrap(),
            );
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            let show =
                ui.add(egui::Button::new(RichText::new("Show it").color(pal.on_accent())).fill(pal.accent).min_size(vec2(110.0, 34.0)));
            let close = ui.add(egui::Button::new("Close").min_size(vec2(90.0, 34.0)));
            self.keyboard.take(Stop::First, &show);
            if show.clicked() {
                if self.pid.is_some_and(self.raise) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.not_found = true;
                }
            }
            if close.clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

impl eframe::App for AlreadyRunning {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        keyboard::no_repeats(ui.ctx());
        let dark = theme::system_dark();
        let accent = accent(ui.ctx());
        theme::apply(ui.ctx(), dark, accent);
        let pal = theme::palette_for(dark, accent);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin::same(24)))
            .show(ui, |ui| self.show(ui, &pal));
        focus::ring(ui.ctx(), &pal);
    }
}

/// Whether an install program runs (its lock, held for its whole run): Some(its process id, when it wrote one).
fn install_running() -> Option<Option<u32>> {
    install_system::lock::holder(install_system::lock::FILE)
}

/// An install program still runs while no installer window is open (YGG-299): the window that started it was killed, and the
/// program goes on until it has finished or stopped and unmounted the disk. A second install on the same disk meanwhile would
/// write over it, so this window says so instead of starting; Refresh (`look`) says when it has ended.
struct StillInstalling {
    pid: Option<u32>,
    look: fn() -> Option<Option<u32>>,
    /// Refresh found it ended.
    ended: bool,
    keyboard: Keyboard,
}

impl StillInstalling {
    fn show(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.label(RichText::new("An installation is still running").size(20.0).strong());
        ui.add_space(8.0);
        let which = self.pid.map(|p| format!(" (process {p})")).unwrap_or_default();
        let text = if self.ended {
            "It isn't running anymore. Close this window and open the installer again.".to_string()
        } else {
            format!(
                "Its window was closed, but it's still working on the disk{which}. Wait until it's finished, then open the installer \
                 again. If you restart your computer now, the disk is left half-written."
            )
        };
        ui.add(egui::Label::new(RichText::new(text).color(pal.text)).wrap());
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if !self.ended {
                let again =
                    ui.add(egui::Button::new(RichText::new("Refresh").color(pal.on_accent())).fill(pal.accent).min_size(vec2(110.0, 34.0)));
                self.keyboard.take(Stop::First, &again);
                if again.clicked() {
                    match (self.look)() {
                        Some(pid) => self.pid = pid,
                        None => {
                            self.ended = true;
                            self.keyboard.leave(&again, Stop::First);
                        }
                    }
                }
            }
            let close = steady(ui, "close", |ui| ui.add(egui::Button::new("Close").min_size(vec2(90.0, 34.0))));
            self.keyboard.take(Stop::First, &close);
            if close.clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

impl eframe::App for StillInstalling {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        keyboard::no_repeats(ui.ctx());
        let dark = theme::system_dark();
        let accent = accent(ui.ctx());
        theme::apply(ui.ctx(), dark, accent);
        let pal = theme::palette_for(dark, accent);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin::same(24)))
            .show(ui, |ui| self.show(ui, &pal));
        focus::ring(ui.ctx(), &pal);
    }
}

/// A small window of its own instead of the installer (another installer open, an install still running).
fn small_window(app: impl eframe::App + 'static) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([520.0, 260.0]).with_title("Install").with_app_id("yggdrasil-installer"),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        "Install",
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::want_bold(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {

    #[test]
    fn keyboards_are_offered_by_how_the_letters_are_arranged() {
        let lst = "! model\n  pc105  Generic 105-key PC\n\n! layout\n  us              English (US)\n  de              German\n  fr              French\n  ru              Russian\n\n! variant\n  dvorak          us: English (Dvorak)\n  colemak         us: English (Colemak)\n  intl            us: English (US, intl., with dead keys)\n  nodeadkeys      de: German (no dead keys)\n";
        let all = super::keyboard_choices(lst, &[]);
        let kind = |l: &str, v: &str| all.iter().find(|c| c.layout == l && c.variant == v).map(|c| c.kind);
        assert_eq!(kind("us", ""), Some(super::KbType::Qwerty));
        assert_eq!(kind("de", ""), Some(super::KbType::Qwertz));
        assert_eq!(kind("fr", ""), Some(super::KbType::Azerty));
        assert_eq!(kind("ru", ""), Some(super::KbType::Other));
        assert_eq!(kind("us", "dvorak"), Some(super::KbType::Dvorak));
        assert_eq!(kind("us", "colemak"), Some(super::KbType::Colemak));
        assert_eq!(kind("us", "intl"), Some(super::KbType::Qwerty));
        assert_eq!(kind("de", "nodeadkeys"), None, "other variants are not listed");
        assert_eq!(kind("pc105", ""), None, "models are not keyboards");
        // only what the system has, when it says
        assert!(super::keyboard_choices(lst, &["us".to_string()]).iter().all(|c| c.layout == "us"));
        assert_eq!(all.iter().find(|c| c.variant == "dvorak").unwrap().label(), "English (Dvorak)   (us, dvorak)");
    }

    use super::*;
    use device_offers::Usb;

    #[test]
    fn once_the_disk_page_is_confirmed_there_is_no_way_back_to_it() {
        let mut app = App::new();
        app.disk = Some("/dev/vdz".into());
        let after = app.next_page(Page::Disk).unwrap();
        assert_eq!(app.prev_page(after), Some(Page::Disk));
        app.started = true;
        assert_eq!(app.prev_page(after), None, "the disk is being prepared");
        assert!(app.missing(Page::Summary).is_none(), "the erase was confirmed on the Disk page: no box to tick");
        assert!(matches!(parse_report("READY"), Some(Report::Ready)));
    }

    #[test]
    fn what_needs_the_internet_says_so_without_one() {
        let list = r#"{"browsers":[{"id":"a","note":"Fast","packages":["a","a-codecs"]},{"id":"b","note":"Free.","packages":["b","b-codecs"]},{"id":"c"}]}"#;
        let db = std::env::temp_dir().join(format!("yggdrasil-installer-db-{}", std::process::id()));
        ["a-8.3-1", "a-codecs-1:2.0-1.1", "b-1-1", "b-codecs"].iter().for_each(|d| std::fs::create_dir_all(db.join(d)).unwrap());
        let browsers = parse_browsers(list, &installed(&db));
        std::fs::remove_dir_all(&db).unwrap();
        assert_eq!(browsers.iter().map(|b| b.here).collect::<Vec<_>>(), [true, false, false], "b lacks a package, c names none");
        let mut app = App::new();
        app.set_browsers(browsers);
        app.set_extras(parse_extras(
            r#"{"extras":[{"id":"x","note":"On it","chosen_if_exists":"/x"},{"id":"y","note":"Not on it","chosen_if_exists":"/y"}]}"#,
            &|p| p == "/x",
            &Hardware::default(),
            "",
        ));
        let says = |app: &mut App, page, what: &str| {
            app.page = page;
            window_says(app).iter().any(|t| t == what)
        };
        assert!(!app.net.online());
        assert!(says(&mut app, Page::Browsers, "Fast") && says(&mut app, Page::Browsers, "Free. Needs internet."));
        assert!(says(&mut app, Page::Extras, "On it") && says(&mut app, Page::Extras, "Not on it. Needs internet."));
        // what to do about it is said once, above them
        let some = offline_note(&[true, false]).unwrap();
        assert_eq!(
            some,
            "You're offline. Connect to the internet to install the ones marked “Needs internet” now, or get them from Agora later."
        );
        for page in [Page::Browsers, Page::Extras] {
            app.page = page;
            let said = window_says(&mut app);
            assert_eq!(said.iter().filter(|t| t.contains("offline")).collect::<Vec<_>>(), [&some], "{page:?}");
        }
        // with none of them on the medium no row needs the mark
        app.browsers.iter_mut().for_each(|b| b.here = false);
        app.page = Page::Browsers;
        let said = window_says(&mut app);
        assert!(
            said.contains(&"You're offline. Connect to the internet to install these now, or get them from Agora later.".into()),
            "{said:?}"
        );
        assert!(!said.iter().any(|t| t.contains(NEEDS_INTERNET)), "{said:?}");
        assert_eq!(offline_note(&[true, true]), None, "all of them are on it");
        assert_eq!((note_of("Free.", false), note_of("", true)), ("Free.".into(), "Needs internet".into()));
    }

    #[test]
    fn a_desktop_is_offered_nothing_for_laptops() {
        let text = r#"{"extras":[{"id":"cooling","chosen_if_machine":{"cpu_vendor":"GenuineIntel","battery":true}},{"id":"keyboard","chosen_if_machine":{"tablet_switch":true}},
            {"id":"firmware","chosen_if_machine":[{"battery":true},{"present":"/dock"}]},{"id":"mouse"},{"id":"any","chosen_if_machine":[]}]}"#;
        let offered = |hw: &Hardware| parse_extras(text, &|_| false, hw, "").2.into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(offered(&Hardware::default()), ["firmware", "mouse", "any"]);
        let all = ["cooling", "keyboard", "firmware", "mouse", "any"];
        assert_eq!(offered(&Hardware { battery: true, ..Default::default() }), all);
        assert_eq!(offered(&Hardware { tablet_switch: true, ..Default::default() }), all);
    }

    #[test]
    fn the_last_page_names_the_disk_password_and_the_log() {
        let mut app = App::new();
        app.demo("done");
        for encrypt in [true, false] {
            app.encrypt = encrypt;
            let said = window_says(&mut app);
            assert_eq!(said.iter().any(|t| t.contains("the encryption password first")), encrypt, "{said:?}");
            assert!(said.iter().any(|t| t.contains("/var/log/installer.log")), "{said:?}");
        }
    }

    #[test]
    fn browsers_come_from_the_os_and_the_default_stays_chosen() {
        let list = parse_browsers(
            r#"{"browsers":[{"id":"vivaldi","name":"Vivaldi","note":"n","chosen":true,"packages":["vivaldi"]},{"id":"firefox","name":"Firefox"},{"name":"no id"},{"id":"example","name":"Example Browser","flatpak":"org.example.Browser"}]}"#,
            &|_| false,
        );
        assert_eq!(list.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), ["vivaldi", "firefox", "example"]);
        assert!(parse_browsers("not json", &|_| false).is_empty());
        let mut app = App::new();
        app.set_browsers(list);
        assert_eq!((app.chosen_browsers.clone(), app.default_browser.as_str()), (vec!["vivaldi".to_string()], "vivaldi"));
        app.toggle_browser("example");
        app.toggle_browser("firefox");
        assert_eq!(app.chosen_browsers, ["vivaldi", "firefox", "example"], "kept in the list's order");
        app.default_browser = "example".into();
        app.toggle_browser("example");
        assert_eq!(app.default_browser, "vivaldi", "un-choosing the default picks another chosen one");
        let plan = app.plan();
        assert_eq!(plan["browsers"], serde_json::json!(["vivaldi", "firefox"]));
        assert_eq!(plan["default_browser"], "vivaldi");
        assert!(app.pages().contains(&Page::Browsers));
        app.set_browsers(vec![]);
        assert!(!app.pages().contains(&Page::Browsers), "no list from the OS: no page");
        assert!(app.plan().get("browsers").is_none(), "and the plan says nothing about browsers");
    }

    /// The Appearance page comes right after the language on every medium; the layout is macOS-style until Windows-style is
    /// chosen, and only that one goes into the plan (the install writes it into the new account).
    #[test]
    fn the_appearance_page_offers_the_layout_and_the_plan_names_the_windows_style_one() {
        let mut app = App::new();
        assert!(app.font_found.is_empty());
        assert_eq!(app.pages()[..2], [Page::Welcome, Page::Appearance], "with no fonts to choose too");
        assert_eq!(app.layout, yggdrasil_conf::DesktopLayout::MacOs);
        assert!(app.plan().get("layout").is_none(), "the default needs no file");
        assert_eq!(layout_summary(app.layout), "macOS-style: top bar and dock");
        app.layout = yggdrasil_conf::DesktopLayout::Windows;
        assert_eq!(app.plan()["layout"], "windows");
        assert_eq!(layout_summary(app.layout), "Windows-style: taskbar");
        // the demo opens it by either name
        for what in ["appearance", "font"] {
            let mut app = App::new();
            app.demo(what);
            assert_eq!(app.page, Page::Appearance, "{what}");
        }
    }

    #[test]
    fn the_fonts_show_when_the_medium_has_some_and_the_plan_names_a_choice() {
        use yggdrasil_conf::fonts::{MONO, SANS};
        use yggdrasil_ui::fonts::Found;
        let here = |c: &'static yggdrasil_conf::fonts::Choice| Found { choice: c, file: Some("/usr/share/fonts/x.ttf".into()) };
        let mut app = App::new();
        app.font_found = vec![here(&SANS[0]), here(&MONO[0]), Found { choice: &SANS[3], file: None }];
        assert!(!font_page_wanted(&app.font_found), "only the defaults: nothing to choose");
        app.font_found.push(here(&SANS[1]));
        assert!(font_page_wanted(&app.font_found));
        assert_eq!(app.pages()[..2], [Page::Welcome, Page::Appearance], "right after the language");
        assert!(app.plan().get("font").is_none() && app.plan().get("font_mono").is_none(), "the defaults need no file");
        assert_eq!(font_summary(app.font, app.font_mono), "Atkinson Hyperlegible, Atkinson Hyperlegible Mono for code", "the default");
        app.font = SANS[1].id;
        app.font_mono = MONO[1].id;
        let plan = app.plan();
        assert_eq!(plan["font"], "atkinson-hyperlegible-next");
        assert_eq!(plan["font_mono"], "opendyslexic-mono");
        assert_eq!(font_summary(app.font, app.font_mono), "Atkinson Hyperlegible Next, OpenDyslexic Mono for code");
    }

    #[test]
    fn optional_parts_come_from_the_os_and_start_chosen_when_the_medium_has_them() {
        let text = r#"{"title":"AI and security","intro":"Optional.","extras":[{"id":"sarina","name":"Sarina","note":"n","chosen_if_exists":"/usr/bin/sarina","components":["sarina"]},{"id":"heimdall","name":"Heimdall","chosen_if_exists":"/usr/bin/heimdalld"},{"name":"no id"},{"id":"x","chosen_if_exists":"relative/path"}]}"#;
        let (title, intro, list) = parse_extras(text, &|p| p == "/usr/bin/heimdalld" || p == "relative/path", &Hardware::default(), "");
        assert_eq!((title.as_str(), intro.as_str()), ("AI and security", "Optional."));
        assert_eq!(
            list.iter().map(|e| (e.id.as_str(), e.chosen)).collect::<Vec<_>>(),
            [("sarina", false), ("heimdall", true), ("x", false)],
            "only an absolute path counts"
        );
        let mut app = App::new();
        app.set_extras((title, intro, list));
        assert_eq!(app.chosen_extras, ["heimdall"]);
        app.toggle_extra("sarina");
        assert_eq!(app.chosen_extras, ["sarina", "heimdall"], "kept in the list's order");
        app.toggle_extra("heimdall");
        assert_eq!(app.plan()["extras"], serde_json::json!(["sarina"]));
        assert!(app.pages().contains(&Page::Extras));
        app.set_extras((String::new(), String::new(), vec![]));
        assert!(!app.pages().contains(&Page::Extras), "nothing offered: no page");
        assert!(app.plan().get("extras").is_none());
    }

    /// Labyrinth's fingerprint reader: a finger opens nothing without Secure Boot and an encrypted disk.
    const NEEDS_BOTH: &str = r#"{"extras":[{"id":"fingerprint","name":"Fingerprint reader","chosen_if_usb":["06cb:00fc"],"needs":["secure-boot","encryption"]},{"id":"razer","name":"Razer"}]}"#;

    fn with_reader(text: &str) -> App {
        let hw = Hardware { usb: vec![Usb::new("06cb", "00fc", &[])], ..Default::default() };
        let mut app = App::new();
        app.set_extras(parse_extras(text, &|_| false, &hw, ""));
        app
    }

    const SETUP_MODE: secure_boot::Here = secure_boot::Here {
        state: yggdrasil_conf::secure_boot::State::SetupMode,
        tpm2: true,
        sbctl_present: true,
        keys_in_image: false,
        sbctl_configured: false,
    };

    /// The ids on the page, those in the install plan, those in the choices sent after it, and the page is there.
    fn parts(app: &App) -> (Vec<String>, serde_json::Value, serde_json::Value, bool) {
        let shown = app.offered().iter().map(|e| e.id.clone()).collect();
        let choices: serde_json::Value = serde_json::from_str(&app.choices()).unwrap();
        (shown, app.plan()["extras"].clone(), choices["extras"].clone(), app.pages().contains(&Page::Extras))
    }

    #[test]
    fn a_part_is_there_only_while_the_choices_give_it_what_it_needs() {
        use serde_json::json;
        let mut app = with_reader(NEEDS_BOTH);
        app.secure_boot = Some(SETUP_MODE);
        assert!(app.encrypt, "on from the start");
        let both = (vec!["fingerprint".to_string(), "razer".into()], json!(["fingerprint"]), json!(["fingerprint"]), true);
        let without = (vec!["razer".to_string()], json!([]), json!([]), true);
        assert_eq!(parts(&app), both);
        // encryption off after it was ticked: neither shown nor installed; on again: as it was
        app.encrypt = false;
        assert_eq!(parts(&app), without);
        app.encrypt = true;
        assert_eq!(parts(&app), both);
        // the others are chosen meanwhile, and nothing is lost
        app.encrypt = false;
        app.toggle_extra("razer");
        assert_eq!(parts(&app).1, json!(["razer"]));
        app.encrypt = true;
        assert_eq!(parts(&app).1, json!(["fingerprint", "razer"]));
        app.toggle_extra("razer");
        // the page and the last look at the choices say the same
        for on in [true, false, true] {
            app.encrypt = on;
            for page in [Page::Extras, Page::Summary] {
                app.page = page;
                assert_eq!(window_says(&mut app).iter().any(|t| t.contains("Fingerprint reader")), on, "{page:?}");
            }
        }
        // an encrypted / that is not btrfs gets no Secure Boot on systemd-boot
        app.boot_loader = Loader::SystemdBoot;
        app.way = Way::Manual;
        let root = |format: Option<&str>| partitions::Use { mount: "/".into(), format: format.map(str::to_string) };
        for (format, expected) in [("ext4", &without), ("btrfs", &both)] {
            app.manual.here().uses = [("new:1".to_string(), root(Some(format)))].into_iter().collect();
            assert_eq!(&parts(&app), expected, "{format}");
        }
        app.way = Way::Erase;
        assert_eq!(parts(&app), both, "erasing the disk makes it btrfs");
        // the firmware is not ready for it, or the OS does not set it up
        for state in
            [yggdrasil_conf::secure_boot::State::Off, yggdrasil_conf::secure_boot::State::On, yggdrasil_conf::secure_boot::State::Unknown]
        {
            app.secure_boot = Some(secure_boot::Here { state, ..SETUP_MODE });
            assert_eq!(parts(&app), without, "{state:?}");
        }
        app.secure_boot = None;
        assert_eq!(parts(&app), without);
    }

    #[test]
    fn the_page_goes_when_nothing_on_it_can_be_used() {
        let mut app = with_reader(
            &NEEDS_BOTH
                .replace(r#","needs":["secure-boot","encryption"]"#, r#","needs":["encryption"]"#)
                .replace(r#",{"id":"razer","name":"Razer"}"#, ""),
        );
        assert!(app.pages().contains(&Page::Extras));
        app.encrypt = false;
        assert_eq!(
            parts(&app),
            (vec![], serde_json::json!([]), serde_json::json!([]), false),
            "the install still hears that none was chosen"
        );
        app.encrypt = true;
        assert!(app.pages().contains(&Page::Extras));
    }

    /// The OS's switch and the computer's own files, read where the kernel has them.
    #[test]
    fn secure_boot_is_read_only_for_an_os_that_sets_it_up() {
        use yggdrasil_conf::secure_boot::{State, GLOBAL};
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-secure-boot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let real = install_system::install::Host::real();
        assert_eq!((real.efi.as_str(), real.tpm.as_str()), ("/sys/firmware/efi", "/sys/class/tpm"));
        let at = |p: &str| format!("{}{p}", dir.display());
        for (name, value) in [("SetupMode", 1), ("SecureBoot", 0)] {
            std::fs::create_dir_all(at("/sys/firmware/efi/efivars")).unwrap();
            std::fs::write(at(&format!("/sys/firmware/efi/efivars/{name}-{GLOBAL}")), [6, 0, 0, 0, value]).unwrap();
        }
        let host = install_system::install::Host { efi: at(&real.efi), tpm: at(&real.tpm), ..real };
        let root = dir.display().to_string();
        assert_eq!(secure_boot_here(false, &root, &host), None);
        let here = secure_boot_here(true, &root, &host).unwrap();
        assert_eq!((here.state, here.tpm2, here.sbctl_present), (State::SetupMode, false, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_part_that_needs_something_not_known_here_is_left_out() {
        for odd in [r#"["encryption","tpm"]"#, r#""encryption""#, r#"["encryption",5]"#, "null", "true", "{}"] {
            let text = NEEDS_BOTH.replace(r#"["secure-boot","encryption"]"#, odd);
            let app = with_reader(&text);
            assert_eq!(parts(&app).0, ["razer"], "{odd}");
            // the only entry: no page, and the install still hears that none was chosen, so what the medium carries of it goes
            let alone = with_reader(&text.replace(r#",{"id":"razer","name":"Razer"}"#, ""));
            assert_eq!(parts(&alone), (vec![], serde_json::json!([]), serde_json::json!([]), false), "{odd}");
        }
        assert_eq!(with_reader(&NEEDS_BOTH.replace(r#"["secure-boot","encryption"]"#, "[]")).offered().len(), 2, "it needs nothing");
    }

    #[test]
    fn device_software_starts_chosen_when_such_a_device_is_plugged_in() {
        let text = r#"{"extras":[{"id":"razer","group":"Devices","name":"Razer","chosen_if_usb":["1532"]},{"id":"logitech","group":"Devices","name":"Logitech","chosen_if_usb":["046D"]},{"id":"hp","group":"Devices","name":"HP","chosen_if_usb":["03f0"]}]}"#;
        let hw = Hardware { usb: vec![Usb::new("1532", "0084", &[]), Usb::new("046d", "c548", &["mouse"])], ..Default::default() };
        let (_, _, list) = parse_extras(text, &|_| false, &hw, "");
        assert_eq!(
            list.iter().map(|e| (e.id.as_str(), e.chosen)).collect::<Vec<_>>(),
            [("razer", true), ("logitech", true), ("hp", false)],
            "vendor ids compare without case"
        );
        assert!(list.iter().all(|e| e.group == "Devices"));
        let (_, _, none) = parse_extras(text, &|_| false, &Hardware::default(), "");
        assert!(none.iter().all(|e| !e.chosen), "nothing plugged in: nothing ticked");
    }

    #[test]
    fn laptop_software_is_ticked_by_what_the_computer_is() {
        let text = r#"{"extras":[
            {"id":"fingerprint","chosen_if_usb":["06cb:00fc","27c6:6594"]},
            {"id":"thermald","chosen_if_machine":{"cpu_vendor":"GenuineIntel","battery":true,"absent":"/sys/devices/platform/thinkpad_acpi/dytc_lapmode"}},
            {"id":"osk","chosen_if_machine":{"tablet_switch":true}},
            {"id":"odd","chosen_if_machine":{"tablet_switch":true,"colour":"red"}},
            {"id":"empty","chosen_if_machine":{}}]}"#;
        let chosen = |hw: &Hardware, exists: &dyn Fn(&str) -> bool| {
            parse_extras(text, exists, hw, "").2.into_iter().filter(|e| e.chosen).map(|e| e.id).collect::<Vec<_>>()
        };
        let yoga =
            Hardware { usb: vec![Usb::new("06cb", "00fc", &[])], cpu_vendor: "GenuineIntel".into(), battery: true, tablet_switch: true };
        assert_eq!(chosen(&yoga, &|_| false), ["fingerprint", "thermald", "osk"], "an unknown rule key or an empty rule ticks nothing");
        assert_eq!(
            chosen(&yoga, &|p| p.ends_with("dytc_lapmode")),
            ["fingerprint", "osk"],
            "a ThinkPad whose firmware runs the cooling: no thermald"
        );
        let unsupported_reader = Hardware { usb: vec![Usb::new("06cb", "00a2", &[])], ..yoga.clone() };
        assert!(
            !chosen(&unsupported_reader, &|_| false).contains(&"fingerprint".to_string()),
            "a reader libfprint cannot drive is not ticked"
        );
        let desktop = Hardware { cpu_vendor: "GenuineIntel".into(), ..Default::default() };
        assert!(chosen(&desktop, &|_| false).is_empty(), "an Intel desktop: none of it");
        let amd_laptop = Hardware { cpu_vendor: "AuthenticAMD".into(), battery: true, ..Default::default() };
        assert!(chosen(&amd_laptop, &|_| false).is_empty());
        // a list of machine rules: any one of them ticks it (a laptop, or a Thunderbolt controller)
        let text =
            r#"{"extras":[{"id":"fwupd","chosen_if_machine":[{"battery":true},{"present":"/sys/bus/thunderbolt/devices/domain0"}]}]}"#;
        let ticked = |hw: &Hardware, exists: &dyn Fn(&str) -> bool| parse_extras(text, exists, hw, "").2[0].chosen;
        assert!(ticked(&amd_laptop, &|_| false) && !ticked(&desktop, &|_| false));
        assert!(ticked(&desktop, &|p| p == "/sys/bus/thunderbolt/devices/domain0"), "a desktop with a Thunderbolt controller");
    }

    #[test]
    fn the_screen_reader_is_ticked_when_the_medium_was_started_with_speech() {
        let text = r#"{"extras":[{"id":"accessibility","group":"Accessibility","name":"Screen reader and speech","components":["accessibility"],"chosen_if_cmdline":"accessibility=on"},{"id":"razer","chosen_if_usb":["1532"]}]}"#;
        let chosen = |cmdline: &str| {
            parse_extras(text, &|_| false, &Hardware::default(), cmdline)
                .2
                .into_iter()
                .filter(|e| e.chosen)
                .map(|e| e.id)
                .collect::<Vec<_>>()
        };
        // /proc/cmdline after the medium's boot entry with speech (Labyrinth's 02-archiso-speech-linux.conf)
        let speech = "BOOT_IMAGE=/labyrinth/boot/x86_64/vmlinuz-linux-cachyos archisobasedir=labyrinth archisosearchuuid=2026-12-02-10-00-00-00 usbcore.autosuspend=-1 copytoram=n accessibility=on\n";
        assert_eq!(chosen(speech), ["accessibility"]);
        assert!(chosen(&speech.replace(" accessibility=on", "")).is_empty(), "the other boot entries");
        assert_eq!(chosen("accessibility=on quiet"), ["accessibility"], "anywhere on the line");
        for other in ["accessibility=off", "accessibility=onx", "xaccessibility=on", "accessibility", "\"accessibility=on\"", ""] {
            assert!(chosen(other).is_empty(), "{other:?}: the word itself only");
        }
        // ticked, it can still be unticked: the plan then names no optional part
        let mut app = App::new();
        app.set_extras(parse_extras(text, &|_| false, &Hardware::default(), speech));
        assert_eq!(app.plan()["extras"], serde_json::json!(["accessibility"]));
        app.toggle_extra("accessibility");
        assert_eq!(app.plan()["extras"], serde_json::json!([]));
    }

    /// YGG-678: a font for a language's letters starts chosen with that language or keyboard, and can still be switched by hand.
    #[test]
    fn a_part_for_a_language_is_chosen_with_the_language_or_its_keyboard() {
        let text = r#"{"extras":[{"id":"steam","chosen":true},{"id":"letters","chosen_if_language":["ja","ko","zh"]}]}"#;
        let mut app = App::new();
        app.set_extras(parse_extras(text, &|_| false, &Hardware::default(), ""));
        assert_eq!(app.chosen_extras, ["steam"]);
        for (locale, keymap, letters) in [
            ("ja_JP.UTF-8", "us", true),
            ("en_US.UTF-8", "us", false),
            ("en_US.UTF-8", "jp", true),
            ("zh_TW.UTF-8", "de", true),
            ("jam_JM.UTF-8", "de", false),
            ("en_US.UTF-8", "kr", true),
        ] {
            (app.locale, app.keymap) = (locale.into(), keymap.into());
            app.extras_by_language();
            assert_eq!(app.chosen_extras.contains(&"letters".to_string()), letters, "{locale} {keymap}");
            assert!(app.chosen_extras.contains(&"steam".to_string()), "the others stay as they were");
        }
        app.toggle_extra("letters");
        assert_eq!(app.plan()["extras"], serde_json::json!(["steam"]));
    }

    #[test]
    fn the_demo_never_installs_and_its_manual_plan_is_valid() {
        let mut app = App::new();
        app.demo("disk-manual");
        assert!(app.demo && app.command.is_none() && app.page == Page::Disk && app.way == Way::Manual);
        assert!((app.net.backend.join)(&yggdrasil_netjoin::join::Request::new("Example-5G", "x")).is_err(), "the demo joins no network");
        assert_eq!(app.manual.problem(&app.disks), None, "{:?}", app.manual.problem(&app.disks));
        assert_eq!(app.missing(Page::Disk), None);
    }

    use yggdrasil_netjoin::list::{NetDevice, Snapshot};

    fn dev(kind: &str, state: &str) -> NetDevice {
        NetDevice { device: format!("{kind}0"), kind: kind.into(), state: state.into(), connection: String::new() }
    }
    fn wired() -> Snapshot {
        Snapshot {
            wifi_on: true,
            devices: vec![dev("ethernet", "connected"), dev("wifi", "disconnected")],
            networks: vec![],
            ..Snapshot::default()
        }
    }
    fn wired_no_wifi() -> Snapshot {
        Snapshot { wifi_on: false, devices: vec![dev("ethernet", "connected")], networks: vec![], ..Snapshot::default() }
    }
    fn cable_out_no_wifi() -> Snapshot {
        Snapshot { wifi_on: false, devices: vec![dev("ethernet", "unavailable")], networks: vec![], ..Snapshot::default() }
    }
    fn unplugged() -> Snapshot {
        network::demo_snapshot()
    }
    fn no_join(_: &yggdrasil_netjoin::join::Request) -> Result<(), String> {
        panic!("nothing is joined in these tests")
    }
    fn backend(adapters: fn() -> Snapshot) -> network::Backend {
        network::Backend { read: adapters, adapters, rescan: || {}, radio_on: || Ok(()), join: no_join }
    }
    /// Welcome's Next: the decision (as the window's thread makes it, here without the thread), then the Appearance page, and
    /// the page after it.
    fn leave_welcome(app: &mut App) -> Option<Page> {
        let fast = std::time::Duration::from_millis(1);
        app.net.decide_now(fast * 50, fast);
        assert_eq!(app.next_page(Page::Welcome), Some(Page::Appearance));
        app.next_page(Page::Appearance)
    }

    #[test]
    fn the_network_step_comes_after_welcome_and_never_blocks_next() {
        let mut app = App::new();
        app.net = network::Net::new(backend(unplugged));
        assert_eq!(app.pages()[..4], [Page::Welcome, Page::Appearance, Page::Network, Page::Keyboard]);
        assert_eq!(leave_welcome(&mut app), Some(Page::Network), "Wi-Fi, offline: the page is shown");
        assert_eq!(app.prev_page(Page::Network), Some(Page::Appearance));
        assert_eq!(app.prev_page(Page::Keyboard), Some(Page::Network));
        for s in [None, Some(unplugged()), Some(wired()), Some(Snapshot::default())] {
            app.net.snap = s;
            assert_eq!(app.missing(Page::Network), None, "Next is never held back by the network");
        }
        // offline: the note stays on the page and the summary (with Wi-Fi: no "plug in" there)
        app.net.snap = Some(unplugged());
        assert_eq!(app.net.state().note(), Some(network::OFFLINE_NOTE));
        assert_eq!(network::summary_note(app.net.snap.as_ref()).as_deref(), Some(network::OFFLINE_NOTE));
    }

    #[test]
    fn online_by_cable_skips_the_network_step() {
        let mut app = App::new();
        app.net = network::Net::new(backend(wired));
        assert_eq!(leave_welcome(&mut app), Some(Page::Keyboard), "wired and connected as Welcome is left: no Network page");
        assert!(!app.pages().contains(&Page::Network));
        assert_eq!(app.prev_page(Page::Keyboard), Some(Page::Appearance), "Back from Keyboard goes to Appearance");
        assert_eq!(app.net.state(), network::State::Wired);
        assert_eq!(app.net.state().summary(), "Connected (wired)");
        assert_eq!(network::summary_note(app.net.snap.as_ref()), None, "and the summary has no offline note");
        // the cable taken out at Keyboard: nothing bounces back, the page stays away
        app.net.backend = backend(unplugged);
        assert!(!app.pages().contains(&Page::Network));
        // back at Welcome with the cable out: Next decides again
        assert_eq!(leave_welcome(&mut app), Some(Page::Network));
    }

    #[test]
    fn without_a_wifi_adapter_the_network_step_is_skipped() {
        for adapters in [wired_no_wifi as fn() -> Snapshot, cable_out_no_wifi, Snapshot::default] {
            let mut app = App::new();
            app.net = network::Net::new(backend(adapters));
            assert_eq!(leave_welcome(&mut app), Some(Page::Keyboard), "no Wi-Fi adapter: nothing to offer, cable or not");
            assert!(!app.pages().contains(&Page::Network));
        }
        // offline and skipped: the summary still says so, and how to connect now
        let mut app = App::new();
        app.net = network::Net::new(backend(cable_out_no_wifi));
        leave_welcome(&mut app);
        assert_eq!(app.net.state().summary(), "Not connected");
        let note = network::summary_note(app.net.snap.as_ref()).unwrap();
        assert!(note.starts_with(network::OFFLINE_NOTE) && note.ends_with(network::PLUG_IN), "{note}");
    }

    #[test]
    fn a_usb_wifi_adapter_plugged_in_after_the_skip_brings_the_step_back() {
        let ctx = egui::Context::default();
        let mut app = App::new();
        app.net = network::Net::new(backend(cable_out_no_wifi));
        assert_eq!(leave_welcome(&mut app), Some(Page::Keyboard));
        // the summary's next look finds a USB Wi-Fi adapter
        app.net.backend = backend(unplugged);
        app.net.refresh(&ctx);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.net.busy() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.net.poll();
        }
        assert!(app.pages().contains(&Page::Network), "the step is offered again");
        assert_eq!(network::summary_note(app.net.snap.as_ref()).as_deref(), Some(network::OFFLINE_NOTE));
        // a page skipped because of the cable is not brought back by a look
        let mut app = App::new();
        app.net = network::Net::new(backend(wired));
        leave_welcome(&mut app);
        app.net.backend = backend(unplugged);
        app.net.refresh(&ctx);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.net.busy() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.net.poll();
        }
        assert!(!app.pages().contains(&Page::Network));
    }

    #[test]
    fn a_network_joined_later_returns_to_where_the_person_was() {
        let mut app = App::new();
        app.net = network::Net::new(backend(cable_out_no_wifi));
        assert_eq!(leave_welcome(&mut app), Some(Page::Keyboard), "no Wi-Fi at the start: no Network page");
        // a USB Wi-Fi adapter at the disk page: the banner's button opens the Network step, and Next or a join goes back
        app.page = Page::Disk;
        assert_eq!(app.open_network(Page::Disk), Page::Network);
        assert!(app.pages().contains(&Page::Network) && !app.net.new_adapter);
        assert_eq!(app.return_to, Some(Page::Disk));
        // a cable plugged in instead: nothing to ask, the summary says so and the notes go
        app.net.snap = Some(wired_no_wifi());
        assert!(app.net.online());
        assert_eq!(app.net.state().summary(), "Connected (wired)");
        assert_eq!(network::summary_note(app.net.snap.as_ref()), None);
    }

    #[test]
    fn getting_ready_follows_the_choices() {
        let mut app = App::new();
        app.set_browsers(parse_browsers(r#"{"browsers":[{"id":"vivaldi","chosen":true},{"id":"librewolf"}]}"#, &|_| false));
        assert_eq!(app.choices(), r#"{"browsers":["vivaldi"]}"#, "no optional parts offered: none named");
        app.toggle_browser("librewolf");
        app.set_extras(parse_extras(r#"{"extras":[{"id":"razer","chosen":true}]}"#, &|_| false, &Hardware::default(), ""));
        assert_eq!(app.choices(), r#"{"browsers":["vivaldi","librewolf"],"extras":["razer"]}"#);
        // the demo never starts it
        app.demo("summary");
        app.prefetch.tick(true, &app.choices(), std::time::Instant::now() + prefetch::SETTLE * 10);
        assert!(app.prefetch.running.is_none() && app.prefetch.status == prefetch::Status::Idle);
    }

    /// A stand-in for the install program's `--preflight`: a shell that copies what it was given to `copy` and then says `says`.
    fn stand_in(copy: &std::path::Path, says: &str) -> Vec<String> {
        let script = format!("cat > '{}'; echo '{says}'", copy.display());
        ["sh", "-c", &script, "stand-in"].iter().map(|s| s.to_string()).collect()
    }

    /// Waits for the check `app` started (its reports arrive on a thread of their own).
    fn wait_for_checks(app: &mut App) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while (app.computer_check.is_some() || app.disk_check.is_some()) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
            app.poll_checks();
        }
        assert!(app.computer_check.is_none() && app.disk_check.is_none(), "the check ended");
    }

    /// Step 1's checks come before the question (YGG-272): a computer that started in legacy mode is told so on the Welcome page
    /// as the window opens, and the Disk page's Next asks the install program to check the plan (a damaged medium, a mounted
    /// disk, a layout that does not fit) before the erase question: a refusal is said on the Disk page and the question does not
    /// open, a pass opens it.
    #[test]
    fn the_checks_of_step_1_come_before_the_erase_question() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-preflight-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        let uefi = "ERROR your computer started without UEFI, and Example can only be installed on UEFI computers. Turn off Legacy/CSM \
                    in the firmware settings";
        // the Welcome page: legacy boot is said, and Next waits
        let mut app = App::new();
        app.command = Some(stand_in(&dir.join("computer.in"), uefi));
        app.start_computer_check(&ctx);
        wait_for_checks(&mut app);
        assert!(app.computer_problem.as_deref().is_some_and(|p| p.starts_with("your computer started without UEFI")));
        assert_eq!(app.missing(Page::Welcome).as_deref(), Some("Can't install on your computer"));
        let said = window_says(&mut app);
        assert!(
            said.iter().any(|t| t.starts_with("Your computer started without UEFI, and Example can only be installed on UEFI computers")),
            "{said:?}"
        );
        assert_eq!(std::fs::read_to_string(dir.join("computer.in")).unwrap(), "", "no plan is sent for the computer's check");
        // a computer with UEFI: nothing said, Next does not wait
        let mut app = App::new();
        app.command = Some(stand_in(&dir.join("computer.in"), "DONE"));
        app.start_computer_check(&ctx);
        wait_for_checks(&mut app);
        assert!(app.computer_problem.is_none() && app.missing(Page::Welcome).is_none());
        // the demo asks nothing
        let mut app = App::new();
        app.command = Some(stand_in(&dir.join("never"), uefi));
        app.demo = true;
        app.start_computer_check(&ctx);
        assert!(app.computer_check.is_none());

        // the Disk page: a refusal, said where the disk is chosen; the question stays closed
        let mut app = App::new();
        app.demo("disk-erase");
        app.demo = false;
        app.confirm_erase = false;
        app.command =
            Some(stand_in(&dir.join("disk.in"), "ERROR the system image on this USB stick is damaged: write the ISO to the stick again"));
        app.run_disk_check(&ctx, app.command.clone().unwrap());
        wait_for_checks(&mut app);
        assert!(!app.confirm_erase, "a refused check does not ask the question");
        assert_eq!(app.disk_problem.as_deref(), Some("the system image on this USB stick is damaged: write the ISO to the stick again"));
        let said = window_says(&mut app);
        assert!(said.iter().any(|t| t.starts_with("Couldn't start installing. The system image on this USB stick is damaged")), "{said:?}");
        // what it was given: the first part, as the Disk page's confirmation sends it
        let sent: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("disk.in")).unwrap()).unwrap();
        assert_eq!(sent["stage"], "disk");
        assert!(
            sent["disk"].as_str().is_some_and(|d| d.starts_with("/dev/")) && sent.get("user").is_none() && sent.get("hostname").is_none()
        );
        // another disk chosen: the refusal goes
        app.disk_problem = Some("x".into());
        app.choose_disk("/dev/sda");
        assert!(app.disk_problem.is_none());
        // a pass: the question opens
        app.command = Some(stand_in(&dir.join("disk.in"), "DONE"));
        app.run_disk_check(&ctx, app.command.clone().unwrap());
        wait_for_checks(&mut app);
        assert!(app.confirm_erase && app.disk_problem.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A disk check whose disk or way was changed while it ran is dropped (its late answer opens nothing), an answer that comes
    /// once the Disk page was left opens nothing, Back waits while the check runs, and the check's latest INFO line is shown
    /// beside Next.
    #[test]
    fn a_disk_check_answers_only_for_the_disk_and_page_it_was_asked_for() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-late-check-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        let slow = |says: &str| -> Vec<String> {
            let script = format!("cat >/dev/null; echo 'INFO reading the disk'; echo 'INFO checking the image'; sleep 0.3; echo '{says}'");
            ["sh", "-c", &script, "stand-in"].iter().map(|s| s.to_string()).collect()
        };
        let fresh = || {
            let mut app = App::new();
            app.demo("disk-erase");
            app.demo = false;
            app.confirm_erase = false;
            app
        };

        // the INFO lines: the latest is shown beside Next, and Back waits
        let mut app = fresh();
        app.run_disk_check(&ctx, slow("DONE"));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.disk_check_info.as_deref() != Some("checking the image") && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
            app.poll_checks();
        }
        assert_eq!(app.disk_check_info.as_deref(), Some("checking the image"));
        let said = window_says(&mut app);
        assert!(said.iter().any(|t| t == "Checking your computer: checking the image"), "{said:?}");
        assert!(!page_enabled(&mut app, "Back"), "Back waits while the check runs");
        wait_for_checks(&mut app);
        assert!(app.confirm_erase, "a pass for the disk still chosen opens the question");
        assert!(app.disk_check_info.is_none());
        assert_eq!(disk_checking_line(None), "Checking your computer…");

        // another disk chosen while it runs: the check is dropped, and nothing opens
        let mut app = fresh();
        app.run_disk_check(&ctx, slow("DONE"));
        app.choose_disk("/dev/sda");
        assert!(app.disk_check.is_none() && app.disk_check_for.is_none());
        std::thread::sleep(std::time::Duration::from_millis(600));
        app.poll_checks();
        assert!(!app.confirm_erase && app.disk_problem.is_none());

        // another way chosen while it runs: dropped too; the same way again keeps it
        let mut app = fresh();
        app.run_disk_check(&ctx, slow("DONE"));
        app.choose_way(app.way);
        assert!(app.disk_check.is_some());
        app.choose_way(if app.way == Way::Manual { Way::Erase } else { Way::Manual });
        assert!(app.disk_check.is_none());
        std::thread::sleep(std::time::Duration::from_millis(600));
        app.poll_checks();
        assert!(!app.confirm_erase);

        // the page was left meanwhile (or the disk changed without choose_disk): the answer opens nothing
        let mut app = fresh();
        app.run_disk_check(&ctx, slow("DONE"));
        app.page = Page::Account;
        wait_for_checks(&mut app);
        assert!(!app.confirm_erase, "not on the Disk page");
        let mut app = fresh();
        app.run_disk_check(&ctx, slow("DONE"));
        app.disk = Some("/dev/other".into());
        wait_for_checks(&mut app);
        assert!(!app.confirm_erase, "not the disk that was checked");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The Summary is only reached once the Disk page was confirmed (YGG-271), and `--demo summary` shows that state: the rows the
    /// disk part was started from say "Locked", the account's and the later ones do not, no box has to be ticked (the erase question
    /// was the confirmation), and the page no longer says that nothing has been changed.
    #[test]
    fn the_summary_marks_the_rows_the_disk_step_fixed() {
        for demo in ["summary", "summary-beside", "summary-beside-shrink"] {
            let mut app = App::new();
            app.demo(demo);
            assert!(app.started && app.ready, "{demo}: the disk part has begun");
            assert!(app.missing(Page::Summary).is_none(), "{demo}: nothing to tick");
            assert!(app.prev_page(Page::Summary).is_some_and(|p| p > Page::Disk), "{demo}: Back stays after the Disk page");
            let said = window_says(&mut app);
            assert!(
                said.iter().any(|t| t.contains("Installation has already started, so you can't change the rows marked “Locked”")),
                "{demo}: {said:?}"
            );
            assert!(!said.iter().any(|t| t.contains("Nothing has been changed yet") || t.contains("I understand")), "{demo}: {said:?}");
            // each row is its name, its value and, for the fixed ones, "Locked"
            let after = |name: &str| {
                said.iter().position(|t| t == name).map(|i| said[i + 2].clone()).unwrap_or_else(|| panic!("{demo}: {name} in {said:?}"))
            };
            for fixed in ["Language", "Keyboard", "Time zone", "Disk", "Encryption"] {
                assert_eq!(after(fixed), "Locked", "{demo}: {fixed}");
            }
            for open in ["Account", "Computer name"] {
                assert_ne!(after(open), "Locked", "{demo}: {open}");
            }
        }
    }

    /// The note to plug in, on the Summary (YGG-282) and in the question before the disk work (YGG-505): shown with a battery and
    /// no charger plugged in, gone at the next look once it is, and nothing on a desktop, a laptop on its charger or a computer
    /// whose only battery is a wireless mouse's. Neither button waits on it. The computers are made-up folders; `--demo
    /// summary-battery` and `disk-erase-battery` show the note and read nothing.
    #[test]
    fn a_laptop_on_its_battery_is_told_to_plug_in() {
        let note = |app: &mut App| window_says(app).iter().any(|t| t == BATTERY_NOTE);
        let root = std::env::temp_dir().join(format!("yggdrasil-installer-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |computer: &str, supply: &str, files: &[(&str, &str)]| {
            let dir = root.join(computer).join("sys/class/power_supply").join(supply);
            std::fs::create_dir_all(&dir).unwrap();
            for (name, value) in files {
                std::fs::write(dir.join(name), format!("{value}\n")).unwrap();
            }
        };
        let battery = [("type", "Battery"), ("scope", "System"), ("status", "Discharging")];
        put("laptop", "BAT0", &battery);
        put("plugged-in", "AC", &[("type", "Mains"), ("online", "1")]);
        put("plugged-in", "BAT0", &[("type", "Battery"), ("status", "Charging")]);
        put("mouse", "hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("status", "Discharging")]);
        std::fs::create_dir_all(root.join("desktop")).unwrap();
        for (page, button) in [("summary", "Install"), ("disk-erase", "Erase and install")] {
            put("laptop", "AC", &[("type", "Mains"), ("online", "0")]);
            // the page as an install shows it: the sample one, the computer read from the folder
            let shown_on = |computer: &str| {
                let mut app = App::new();
                app.demo(page);
                app.power_root = Some(root.join(computer));
                app
            };
            for (computer, shown) in [("laptop", true), ("plugged-in", false), ("mouse", false), ("desktop", false)] {
                let mut app = shown_on(computer);
                assert_eq!(note(&mut app), shown, "{page}, {computer}");
                assert!(page_enabled(&mut app, button), "{page}, {computer}: {button} does not wait");
            }
            // the charger plugged in while the page is open: seen at the next look
            let mut app = shown_on("laptop");
            assert!(note(&mut app));
            put("laptop", "AC", &[("online", "1")]);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while note(&mut app) {
                assert!(std::time::Instant::now() < until, "{page}: plugged in: the note goes");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        std::fs::remove_dir_all(&root).unwrap();

        for (demo, page, shown) in [
            ("summary-battery", Page::Summary, true),
            ("summary", Page::Summary, false),
            ("disk-erase-battery", Page::Disk, true),
            ("disk-erase", Page::Disk, false),
        ] {
            let mut app = App::new();
            app.demo(demo);
            assert_eq!(app.page, page);
            assert_eq!(note(&mut app), shown, "{demo}");
            assert!(app.power_looks.is_none(), "{demo} reads nothing of this computer");
        }
    }

    /// The question before the disk work with the note to plug in (YGG-505), at its longest (beside Windows, without and with
    /// BitLocker): the note is all it adds, the dialog is as wide as without it and still in the window at 1100 by 620, and the
    /// keyboard stays on its button as the note goes.
    #[test]
    fn the_battery_note_fits_in_the_question_and_leaves_the_keyboard_alone() {
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 620.0));
        let pal = theme::palette(true);
        for demo in ["disk-erase", "disk-bitlocker-erase"] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = App::new();
            app.demo(demo);
            app.choose_way(Way::Beside);
            app.boot_loader = Loader::SystemdBoot;
            // from the question's title to its last button, and the button that has the keyboard
            let question = |app: &mut App, first: Vec<egui::Event>| {
                let mut tree = None;
                for events in [first, vec![], vec![]] {
                    let input = egui::RawInput { screen_rect: Some(window), events, ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| app.erase_question(ui.ctx(), &pal));
                    out.textures_delta.clear();
                    tree = out.platform_output.accesskit_update;
                }
                let tree = tree.expect("AccessKit is on");
                let bounds = |text: &str| {
                    let named = |n: &egui::accesskit::Node| n.value().or(n.label()).is_some_and(|t| t.starts_with(text));
                    tree.nodes.iter().filter(|(_, n)| named(n)).find_map(|(_, n)| n.bounds()).unwrap_or_else(|| panic!("{text}"))
                };
                let (title, last) = (bounds("Install alongside Windows on "), bounds("Install alongside Windows"));
                let place =
                    egui::Rect::from_min_max(egui::pos2(title.x0 as f32, title.y0 as f32), egui::pos2(last.x1 as f32, last.y1 as f32));
                let focus = tree.nodes.iter().find(|(id, _)| *id == tree.focus).and_then(|(_, n)| n.label().map(str::to_string));
                (place, focus)
            };
            app.on_battery = true;
            question(&mut app, vec![]);
            let (with, focus) = question(&mut app, vec![key(egui::Key::Tab)]);
            assert!(window.shrink(20.0).contains_rect(with), "{demo}: {with:?}");
            assert_eq!(focus.as_deref(), Some("Cancel"), "{demo}");
            app.on_battery = false;
            let (without, focus) = question(&mut app, vec![]);
            assert_eq!(focus.as_deref(), Some("Cancel"), "{demo}: still there as the note goes");
            assert!((with.width() - without.width()).abs() < 3.0, "{demo}: {with:?}, {without:?} without the note");

            let plain = question_says(&mut app);
            app.on_battery = true;
            let said = question_says(&mut app);
            assert!(said.iter().any(|t| t == BATTERY_NOTE), "{demo}");
            assert!(plain.iter().all(|t| said.contains(t)), "{demo}: the rest is the same, line for line: {said:?}");
        }
    }

    /// The erase question says which pages can no longer be changed once the disk part starts.
    #[test]
    fn the_erase_question_says_what_can_no_longer_be_changed() {
        for demo in ["disk-erase", "disk-beside-shrink-ask"] {
            let mut app = App::new();
            app.demo(demo);
            let said = question_says(&mut app);
            assert!(said.iter().any(|t| t.ends_with(FIXED_AFTER_THIS)), "{demo}: {said:?}");
        }
    }

    #[test]
    fn the_demo_hidden_network_form_uses_made_up_values() {
        let mut app = App::new();
        app.demo("network-hidden");
        assert_eq!(app.page, Page::Network);
        let f = app.net.form.clone().unwrap();
        assert!(f.hidden && f.secured && f.real_address && f.ssid.starts_with("Example"));
        assert!(app.net.snap.as_ref().unwrap().addresses.iter().all(|a| a.real().starts_with("02:00:00:00:00:")));
    }

    #[test]
    fn the_medium_is_checked_only_when_the_os_asks() {
        let file = std::path::Path::new("/usr/share/yggdrasil/integrations/example-installer.conf");
        let conf = |extra: &str| {
            yggdrasil_conf::integrations::Integration::parse(
                file,
                &format!("kind = installer\ncommand = /usr/bin/yggdrasil-install-system\n{extra}"),
            )
        };
        assert_eq!(
            medium_check_command(conf("check_medium = yes\n").as_ref()),
            Some(vec!["/usr/bin/yggdrasil-install-system".to_string()])
        );
        assert_eq!(medium_check_command(conf("").as_ref()), None);
        assert_eq!(medium_check_command(conf("check_medium = no\n").as_ref()), None);
        assert_eq!(medium_check_command(None), None);
        // the demo never starts it (and nothing in the tests does: App::new alone starts nothing)
        let mut app = App::new();
        app.demo("welcome");
        app.start_medium_check();
        assert!(app.medium_check.is_none());
    }

    #[test]
    fn reports_are_read() {
        assert_eq!(parse_report("STEP 3 9 Encrypting"), Some(Report::Step(3, 9, "Encrypting".into())));
        // the milliseconds since the program started (yggdrasil-install-system since LAB-65) are not part of the text
        assert_eq!(parse_report("STEP 3 9 4521 Encrypting"), Some(Report::Step(3, 9, "Encrypting".into())));
        assert_eq!(
            parse_report("STEP 7 10 61234 Creating the startup image"),
            Some(Report::Step(7, 10, "Creating the startup image".into()))
        );
        assert_eq!(parse_report("STEP 1 10 0"), Some(Report::Step(1, 10, String::new())));
        assert_eq!(parse_report("DONE 70412"), Some(Report::Done));
        assert_eq!(parse_report("TIMING {\"steps\": []}"), None, "the timing record is for the log, not the window");
        assert!(boot_layout_note(Loader::Grub, "us", "").is_none());
        assert!(boot_layout_note(Loader::Grub, "fr", "").unwrap().contains("not fr"));
        assert!(boot_layout_note(Loader::Grub, "us", "dvorak").unwrap().contains("us (dvorak)"));
        assert!(boot_layout_note(Loader::SystemdBoot, "fr", "").is_none(), "systemd-boot's image knows the keyboard");
        assert_eq!(parse_report("INFO copied 40%"), Some(Report::Info("copied 40%".into())));
        // YGG-280: how much of the step is done; a line that is not one is no report
        assert_eq!(
            parse_report("PROGRESS 8 42.5000 installing firefox (3 of 12)"),
            Some(Report::Progress(8, 0.425, "installing firefox (3 of 12)".into()))
        );
        assert_eq!(parse_report("PROGRESS 8 0.0000"), Some(Report::Progress(8, 0.0, String::new())));
        assert_eq!(parse_report("PROGRESS 8 250 x"), Some(Report::Progress(8, 1.0, "x".into())), "never past the step");
        for bad in ["PROGRESS", "PROGRESS 8", "PROGRESS 8 NaN x", "PROGRESS x 1 y"] {
            assert_eq!(parse_report(bad), None, "{bad}");
        }
        assert_eq!(parse_report("ERROR the disk is busy"), Some(Report::Error("the disk is busy".into())));
        assert_eq!(parse_report("DONE"), Some(Report::Done));
        assert_eq!(parse_report("random output"), None);
    }

    /// YGG-280: the install program's lines around step 8, one after the other as the window reads them: the bar never goes back
    /// and stays inside the step's tenth, moving with each PROGRESS line, and the page says what is being done.
    #[test]
    fn the_bar_moves_with_the_program() {
        let mut app = App::new();
        app.page = Page::Installing;
        let (tx, rx) = channel();
        app.reports = Some(rx);
        let mut before = 0.0;
        for (line, at, says) in [
            ("STEP 7 10 900 Creating the startup image", 0.65, ""),
            ("INFO the images are made", 0.65, "The images are made"),
            ("PROGRESS 8 0.0000", 0.65, "The images are made"),
            ("STEP 8 10 1000 Setting up your account and apps", 0.70, "Setting up your account and apps (8 of 10)"),
            ("PROGRESS 8 5.0000 setting up browsers", 0.705, "Setting up browsers"),
            ("INFO downloading and installing firefox", 0.705, "Downloading and installing firefox"),
            ("PROGRESS 8 40.0000 downloading firefox, still working (1 min 20 s)", 0.74, "Downloading firefox, still working (1 min 20 s)"),
            ("PROGRESS 8 99.9000 installing firefox (1 of 1)", 0.7999, "Installing firefox (1 of 1)"),
            ("STEP 9 10 90000 Installing the boot menu", 0.85, "Installing the boot menu (9 of 10)"),
        ] {
            tx.send(parse_report(line).unwrap()).unwrap();
            app.poll();
            let now = bar(app.step.0, app.step.1, app.progress);
            assert!((now - at).abs() < 1e-5 && now >= before, "{line}: {now} after {before}");
            before = now;
            let said = page_says(&mut app, App::installing_page);
            assert!(says.is_empty() || said.iter().any(|(_, t)| t == says), "{line}: {said:?}");
        }
        assert!(app.doing.is_empty(), "step 8's last text does not stay under step 9");
        // nor does one stay on a page that says the installation stopped
        for line in ["PROGRESS 8 40.0000 downloading firefox, still working (1 min 20 s)", "ERROR the disk is full"] {
            tx.send(parse_report(line).unwrap()).unwrap();
        }
        app.poll();
        let said = page_says(&mut app, App::installing_page);
        assert!(said.iter().any(|(_, t)| t == "The disk is full."), "{said:?}");
        assert!(!said.iter().any(|(_, t)| t.contains("still working")), "{said:?}");
        assert_eq!(bar(0, 0, (0, 0.0)), 0.0, "before the first step");
    }

    /// A disk on the Disk page as lsblk and the install program describe it: `parts` as (number, size, fstype, label, efi).
    fn sample_disk(path: &str, transport: &str, parts: &[(u32, u64, &str, &str, bool)]) -> Disk {
        let mut at = MIB;
        let parts = parts
            .iter()
            .map(|(n, size, fs, label, efi)| {
                let p = partitions::Part {
                    path: if path.ends_with(|c: char| c.is_ascii_digit()) { format!("{path}p{n}") } else { format!("{path}{n}") },
                    number: *n,
                    start: at,
                    size: *size,
                    fstype: fs.to_string(),
                    label: label.to_string(),
                    efi: *efi,
                    mounted: false,
                    recovery: None,
                    fs_free: None,
                    ntfs: None,
                    windows_boot: None,
                    extended_end: None,
                };
                at += size;
                p
            })
            .collect();
        Disk {
            path: path.into(),
            size: 1_000_204_886_016,
            model: "Same Model 1TB".into(),
            removable: false,
            transport: transport.into(),
            big_enough: true,
            sector: 512,
            table: "gpt".into(),
            fstype: String::new(),
            label: String::new(),
            seen: "seen".into(),
            parts,
        }
    }

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    /// The disks the descriptions are tried on: Windows (the demo's), BitLocker, empty, Linux (plain, and an encrypted
    /// Labyrinth with swap), a USB stick.
    fn described() -> Vec<(Disk, &'static str)> {
        let bitlocker = sample_disk(
            "/dev/sda",
            "sata",
            &[
                (1, 100 * MIB, "vfat", "", true),
                (2, 16 * MIB, "", "", false),
                (3, 450 * GIB, "BitLocker", "", false),
                (4, 600 * MIB, "ntfs", "", false),
            ],
        );
        let linux = sample_disk("/dev/nvme1n1", "nvme", &[(1, GIB, "vfat", "", true), (2, 464 * GIB, "btrfs", "", false)]);
        let encrypted = sample_disk(
            "/dev/nvme1n1",
            "nvme",
            &[(1, GIB, "vfat", "", true), (2, 16 * GIB, "swap", "", false), (3, 448 * GIB, "crypto_LUKS", "Labyrinth-crypt", false)],
        );
        let mut stick = sample_disk("/dev/sdb", "usb", &[(1, 58 * GIB, "exfat", "STICK", false)]);
        stick.removable = true;
        let unknown = sample_disk("/dev/vda", "", &[]);
        // without a partition table, on the disk itself
        let whole = |fstype: &str, label: &str| {
            let (table, fstype, label) = (String::new(), fstype.to_string(), label.to_string());
            Disk { table, fstype, label, ..sample_disk("/dev/sdd", "sata", &[]) }
        };
        vec![
            (demo_disks()[0].clone(), "/dev/nvme0n1 · NVMe · Windows (NTFS 400 GB), Recovery, EFI"),
            (bitlocker, "/dev/sda · SATA · Windows (BitLocker 450 GB), Recovery, EFI"),
            (demo_disks()[1].clone(), "/dev/sda · SATA · empty"),
            (linux, "/dev/nvme1n1 · NVMe · Linux (btrfs 464 GB), EFI"),
            (encrypted, "/dev/nvme1n1 · NVMe · Labyrinth-crypt (LUKS 448 GB), swap, EFI"),
            (stick, "/dev/sdb · USB · removable · STICK (exFAT 58.0 GB)"),
            (unknown, "/dev/vda · empty"),
            (whole("btrfs", "Photos"), "/dev/sdd · SATA · Photos (btrfs 932 GB)"),
            (whole("crypto_LUKS", ""), "/dev/sdd · SATA · Encrypted (LUKS 932 GB)"),
            (whole("ntfs", ""), "/dev/sdd · SATA · Data (NTFS 932 GB)"),
            (whole("linux_raid_member", ""), "/dev/sdd · SATA · RAID (linux_raid_member 932 GB)"),
        ]
    }

    /// Each disk is told apart by its device, how it is connected and what is on it, in its row and in the erase question
    /// (YGG-263): two disks of the same model look different.
    #[test]
    fn a_disk_is_described_by_its_device_connection_and_contents() {
        for (d, want) in described() {
            assert_eq!(describe_disk(&d), want);
        }
        // a small partition without a file system (Windows' reserved one) is nothing to name; a big one is
        let reserved = sample_disk("/dev/sdc", "sata", &[(1, 16 * MIB, "", "", false)]);
        assert_eq!(describe_disk(&reserved), "/dev/sdc · SATA · empty");
        assert!(!partitions::holds_something(&reserved.parts));
        let unformatted = sample_disk("/dev/sdc", "sata", &[(1, 200 * GIB, "", "", false)]);
        assert_eq!(describe_disk(&unformatted), "/dev/sdc · SATA · unknown data (200 GB)");
        // an NTFS data partition keeps its own name; a labelled recovery partition is "Recovery" whatever its size
        let data =
            sample_disk("/dev/sdc", "sata", &[(1, 900 * GIB, "ntfs", "Games", false), (2, 3 * GIB, "ntfs", "Recovery Image", false)]);
        assert_eq!(describe_disk(&data), "/dev/sdc · SATA · Games (NTFS 900 GB), Recovery");
        // where the type is known it decides: a small unnamed partition and one that is only named so are told in full
        let mut typed = sample_disk(
            "/dev/sdc",
            "sata",
            &[(1, 100 * GIB, "ntfs", "Recovery photos", false), (2, GIB, "ntfs", "", false), (3, 3 * GIB, "ntfs", "WinRE", false)],
        );
        for (p, recovery) in typed.parts.iter_mut().zip([false, false, true]) {
            p.recovery = Some(recovery);
        }
        assert_eq!(describe_disk(&typed), "/dev/sdc · SATA · Recovery photos (NTFS 100 GB), Windows (NTFS 1.0 GB), Recovery");
        assert_eq!(transport_name("mmc").as_deref(), Some("SD/MMC"));
        assert_eq!(transport_name("fc").as_deref(), Some("FC"), "one not listed: as lsblk says it, in capitals");
        // the demo's erase question names the disk by model and size, and under the title by its description
        let mut app = App::new();
        app.demo("disk-erase");
        assert!(app.confirm_erase);
        assert_eq!(app.chosen_disk().map(describe_disk).as_deref(), Some("/dev/nvme0n1 · NVMe · Windows (NTFS 400 GB), Recovery, EFI"));
    }

    /// With Windows, BitLocker, another system or anything else on the chosen disk no way to install is chosen for the person:
    /// Next waits until they pick one. An empty disk is erased unless they say otherwise (YGG-263).
    #[test]
    fn no_way_to_install_is_chosen_for_a_disk_that_holds_something() {
        for (d, _) in described() {
            let mut app = App::new();
            app.encrypt = false;
            let empty = !partitions::holds_something(&d.holds());
            let path = d.path.clone();
            app.disks = vec![d];
            app.choose_disk(&path);
            assert_eq!(app.disk.as_deref(), Some(path.as_str()));
            if empty {
                assert!(app.mode_chosen && app.way == Way::Erase, "{path}: an empty disk is erased unless they say otherwise");
                assert_eq!(app.missing(Page::Disk), None);
            } else {
                assert!(!app.mode_chosen, "{path}: nothing chosen for the person");
                assert_eq!(app.missing(Page::Disk).as_deref(), Some("Choose how to install"), "{path}");
                app.choose_way(Way::Erase);
                assert!(app.mode_chosen && app.way == Way::Erase);
                assert_eq!(app.missing(Page::Disk), None, "{path}: erasing it, chosen");
            }
        }
        // another disk starts over; clicking the chosen one again keeps what was chosen
        let mut app = App::new();
        app.disks = demo_disks();
        app.choose_disk("/dev/nvme0n1");
        app.choose_way(Way::Manual);
        app.choose_disk("/dev/nvme0n1");
        assert!(app.mode_chosen && app.way == Way::Manual, "the same disk: kept");
        app.choose_disk("/dev/sda");
        assert!(app.mode_chosen && app.way == Way::Erase, "the empty disk: erase");
        app.choose_disk("/dev/nvme0n1");
        assert!(!app.mode_chosen && app.way == Way::Erase, "back to the disk with Windows: nothing chosen again");
        // the demo: `disk` before the choice, the others after it
        let mut app = App::new();
        app.demo("disk");
        assert!(!app.mode_chosen && app.missing(Page::Disk).is_some());
        app.demo("disk-erase");
        assert!(app.mode_chosen);
    }

    /// The window's whole tree after a few frames, as a screen reader finds it: each node's text (label or value).
    fn window_says(app: &mut App) -> Vec<String> {
        use crate::readers::tests::tree_after;
        let mut frame = eframe::Frame::_new_kittest();
        let nodes = tree_after(3, |ui| eframe::App::ui(app, ui, &mut frame));
        nodes.iter().filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string)).collect()
    }

    /// Whether the window's button `name` can be clicked, as a screen reader finds it after a few frames.
    fn page_enabled(app: &mut App, name: &str) -> bool {
        use crate::readers::tests::tree_after;
        let mut frame = eframe::Frame::_new_kittest();
        let nodes = tree_after(3, |ui| eframe::App::ui(app, ui, &mut frame));
        let button = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Button && n.label() == Some(name));
        button.is_some_and(|(_, n)| !n.is_disabled())
    }

    /// Whether the Disk page offers "Install beside Windows" for the chosen disk.
    fn offers_beside(app: &mut App) -> bool {
        use crate::readers::tests::tree;
        use egui::accesskit::Role;
        let pal = theme::palette(true);
        let nodes = tree(|ui| app.disk_page(ui, &pal));
        nodes.iter().any(|(_, n)| n.role() == Role::RadioButton && n.label() == Some("Install alongside Windows"))
    }

    /// "Install beside Windows" (YGG-66) is offered only for a disk that holds Windows as lsblk shows it to the live user: a GPT
    /// disk with an EFI partition and an NTFS (not only a recovery partition) or BitLocker one. The install program's `--disks`
    /// JSON as the window reads it, for the disks one meets.
    #[test]
    fn install_beside_windows_is_offered_only_for_a_disk_that_holds_windows() {
        for (d, _) in described() {
            let windows = d.parts.iter().any(|p| matches!(p.fstype.as_str(), "ntfs" | "BitLocker"));
            let path = d.path.clone();
            let mut app = App::new();
            app.disks = vec![d];
            app.choose_disk(&path);
            assert_eq!(app.windows_on_disk(), windows, "{path}");
            assert_eq!(offers_beside(&mut app), windows, "{path}: the choice on the page");
            // chosen anyway (a disk changed under the window): Next waits, and the plan erases nothing
            app.choose_way(Way::Beside);
            if !windows {
                assert_eq!(app.missing(Page::Disk).as_deref(), Some("Windows isn't on this disk. Choose how to install."), "{path}");
                assert_eq!(app.plan()["mode"], "none", "{path}");
            }
        }
        let gpt_windows = r#"{"path": "/dev/nvme0n1", "size": 512110190592, "model": "Sample", "removable": false, "transport": "nvme",
            "big_enough": true, "table": "gpt", "partitions": [
            {"path": "/dev/nvme0n1p1", "number": 1, "start": 1048576, "size": 104857600, "fstype": "vfat", "label": "", "efi": true, "mounted": false, "fs_free": null},
            {"path": "/dev/nvme0n1p2", "number": 2, "start": 105906176, "size": 16777216, "fstype": null, "label": null, "efi": false, "mounted": false, "fs_free": null},
            {"path": "/dev/nvme0n1p3", "number": 3, "start": 122683392, "size": 214748364800, "fstype": "ntfs", "label": "", "efi": false, "mounted": false, "fs_free": null},
            {"path": "/dev/nvme0n1p4", "number": 4, "start": 214871048192, "size": 786432000, "fstype": "ntfs", "label": "", "efi": false, "mounted": false, "fs_free": null}],
            "free": []}"#;
        let one = |table: &str, parts: &[(&str, &str, u64, bool)]| {
            let mut at = 1u64 << 20;
            let parts: Vec<String> = parts
                .iter()
                .enumerate()
                .map(|(i, (fs, label, size, efi))| {
                    let p = format!(
                        r#"{{"path": "/dev/sda{n}", "number": {n}, "start": {at}, "size": {size}, "fstype": {fs}, "label": "{label}", "efi": {efi}, "mounted": false, "fs_free": null}}"#,
                        n = i + 1,
                        fs = if fs.is_empty() { "null".to_string() } else { format!("{fs:?}") }
                    );
                    at += size;
                    p
                })
                .collect();
            format!(
                r#"{{"path": "/dev/sda", "size": 512110190592, "model": "Sample", "removable": false, "transport": "sata", "big_enough": true, "table": "{table}", "partitions": [{}], "free": []}}"#,
                parts.join(",")
            )
        };
        let cases = [
            ("Windows on a GPT disk", gpt_windows.to_string(), true),
            (
                "BitLocker",
                one("gpt", &[("vfat", "", 100 * MIB, true), ("", "", 16 * MIB, false), ("BitLocker", "", 200 * GIB, false)]),
                true,
            ),
            ("a labelled C:", one("gpt", &[("vfat", "SYSTEM", 300 * MIB, true), ("ntfs", "Windows", 300 * GIB, false)]), true),
            (
                "Windows started the old way (MBR, no EFI partition)",
                one("dos", &[("ntfs", "System Reserved", 500 * MIB, false), ("ntfs", "", 200 * GIB, false)]),
                false,
            ),
            ("Windows' partitions on a GPT disk without an EFI partition", one("gpt", &[("ntfs", "", 200 * GIB, false)]), false),
            ("an NTFS stick", one("dos", &[("ntfs", "STICK", 64 * GIB, false)]), false),
            ("only a recovery partition left", one("gpt", &[("vfat", "", 100 * MIB, true), ("ntfs", "Recovery", 750 * MIB, false)]), false),
            ("Linux", one("gpt", &[("vfat", "", GIB, true), ("ext4", "", 200 * GIB, false)]), false),
            ("empty", one("", &[]), false),
        ];
        for (what, json, windows) in cases {
            let disks = parse_disks(&serde_json::from_str(&format!("[{json}]")).unwrap());
            assert_eq!(disks.len(), 1, "{what}");
            let d = &disks[0];
            assert_eq!(partitions::holds_windows(&d.parts, &d.table), windows, "{what}");
            let mut app = App::new();
            let path = d.path.clone();
            app.disks = disks;
            app.choose_disk(&path);
            assert_eq!(offers_beside(&mut app), windows, "{what}: the choice on the page");
        }
    }

    /// The chosen disk as the install program's step 1 reads it as root (`install_system::disks::Disk`): the EFI partition's
    /// free space read (200 MB), Windows' NTFS as `--probe` gave it to the window.
    fn as_root_reads(d: &Disk) -> install_system::disks::Disk {
        use install_system::pyjson::Int;
        let i = |v: u64| Int::new(i128::from(v));
        let py = |t: &str| install_system::pyjson::s(t);
        install_system::disks::Disk {
            path: py(&d.path),
            size: i(d.size),
            model: d.model.clone(),
            removable: false,
            transport: py(&d.transport),
            big_enough: true,
            sector: i128::from(d.sector),
            table: py(&d.table),
            fstype: py(&d.fstype),
            label: py(&d.label),
            seen: d.seen.clone(),
            partitions: d
                .parts
                .iter()
                .map(|p| install_system::disks::Part {
                    path: py(&p.path),
                    number: i(u64::from(p.number)),
                    start: i(p.start),
                    size: i(p.size),
                    fstype: py(&p.fstype),
                    label: py(&p.label),
                    efi: p.efi,
                    mounted: false,
                    recovery: None,
                    fs_free: p.efi.then_some(200 << 20),
                    ntfs: p.ntfs.clone(),
                    windows_boot: p.windows_boot,
                    extended_end: p.extended_end.map(i128::from),
                })
                .collect(),
            free: vec![],
            mbr: None,
            first_usable: None,
        }
    }

    /// The plan without what the demo's sample browsers and optional parts add (no OS's), as the install program reads it,
    /// passing its checks.
    fn checked_plan(app: &App) -> install_system::pyjson::Py {
        let mut plan = app.plan();
        for key in ["browsers", "default_browser", "extras"] {
            plan.as_object_mut().unwrap().remove(key);
        }
        let read = install_system::read_plan(plan.to_string().as_bytes()).unwrap();
        let os =
            install_system::conf::Os { reserved_extra: app.reserved_logins.clone(), boot_loader: app.boot_loader, ..Default::default() };
        let mut exists = |_: &str| false;
        let mut ask = install_system::plan::Ask { zoneinfo: "/usr/share/zoneinfo", account_exists: &mut exists };
        assert_eq!(install_system::plan::check_plan(&read, &os, &mut ask), None);
        read
    }

    /// YGG-309: too little free space beside Windows, its C: read as root: the Disk page shrinks it, the room for the new
    /// system on a slider (named, its value and range, what it does its description); the plan shrinks C: to end where the new
    /// partition starts, and the install program accepts it against the disk as root reads it. The page, the question and the
    /// Summary say the same line; the question's button and the Done page say what happens to Windows.
    #[test]
    fn beside_windows_shrinks_c_and_says_so_everywhere() {
        use egui::accesskit::Role;
        let mut app = App::new();
        app.demo("disk-beside-shrink");
        app.min_bytes = 30 * GIB;
        let line = format!(
            "The Windows C: drive goes from 925 GB to 600 GB, and {} gets 325 GB. Windows will check its disk the next time it starts.",
            app.os
        );
        assert_eq!(app.missing(Page::Disk), None);
        let d = app.chosen_disk().unwrap().clone();
        let c = d.parts[2].clone();
        let Some(partitions::Beside::Shrink { to, size, least, most, .. }) = app.beside() else { panic!("{:?}", app.beside()) };
        assert_eq!((size, least, most), (325 * GIB, 30 * GIB, 725 * GIB));
        let plan = app.plan();
        assert_eq!(plan["shrink"], serde_json::json!({"part": "/dev/nvme0n1p3", "size": to}));
        assert_eq!(plan["create"][0]["start"], serde_json::json!(c.start + to), "the new partition where C: ends now");
        assert_eq!(plan["create"][0]["size"], serde_json::json!(325 * GIB));
        assert_eq!(c.start + to + 325 * GIB, d.parts[3].start, "up to Windows' recovery partition");
        let read = checked_plan(&app);
        assert_eq!(install_system::install::manual_fits(&read, &[as_root_reads(&d)], Loader::Grub).unwrap(), None);
        // the page: the slider, and the line
        let pal = theme::palette(true);
        let nodes = crate::readers::tests::tree(|ui| app.disk_page(ui, &pal));
        let slider = nodes.iter().find(|(_, n)| n.role() == Role::Slider).map(|(_, n)| n).expect("a slider");
        assert_eq!(slider.label(), Some(format!("Space for {}", app.os).as_str()));
        assert_eq!(
            (slider.numeric_value(), slider.min_numeric_value(), slider.max_numeric_value()),
            (Some(325.0), Some(30.0), Some(725.0))
        );
        assert_eq!(slider.description(), Some(line.as_str()));
        let beside = nodes.iter().find(|(_, n)| n.label() == Some("Install alongside Windows")).unwrap();
        assert_eq!(beside.1.description(), Some(line.as_str()));
        assert!(window_says(&mut app).iter().any(|t| t.starts_with(&format!("{line} Each time your computer starts, "))));
        // the question before the disk work
        app.confirm_erase = true;
        let said = question_says(&mut app);
        assert!(said.iter().any(|t| t == "Shrink Windows and install alongside it on Sample NVMe 1TB (932 GB)?"), "{said:?}");
        assert!(said.iter().any(|t| t.starts_with(&format!("{line} The Windows partition is checked again first"))), "{said:?}");
        assert!(said.iter().any(|t| t == "Shrink Windows and install"), "{said:?}");
        // the Summary, first among the changes to the disk
        let mut app = App::new();
        app.demo("summary-beside-shrink");
        app.min_bytes = 30 * GIB;
        let said = window_says(&mut app);
        let bullets: Vec<&String> = said.iter().filter(|t| t.starts_with("•")).collect();
        assert_eq!(bullets.first().map(|b| b.as_str()), Some(format!("•  {line}").as_str()), "{said:?}");
        // the Done page
        app.page = Page::Done;
        assert!(window_says(&mut app).iter().any(|t| t.starts_with("Windows will check its disk the next time it starts")));
        // a smaller room chosen: Windows keeps more
        app.shrink_to = Some(100 * GIB);
        assert!(app.disk_changes()[0].1[0].starts_with("The Windows C: drive goes from 925 GB to 825 GB"), "{:?}", app.disk_changes());
    }

    /// YGG-309: the shrink is offered for an unencrypted Windows without enough free space only once root read its C:
    /// (`--probe`, which the window asks for then, never in `--demo`, never for BitLocker, nor once it failed); a refused C: says
    /// why where the choice is described and above how to make room in Windows, and Next waits.
    #[test]
    fn the_shrink_is_offered_only_for_an_unencrypted_windows_without_room() {
        use egui::accesskit::Role;
        let slider = |app: &mut App| page_says(app, App::disk_page).iter().any(|(r, _)| *r == Role::Slider);
        // room enough: nothing to read, nothing shrunk
        let mut app = App::new();
        app.demo("disk-beside");
        app.demo = false;
        assert!(matches!(app.beside(), Some(partitions::Beside::Fits { .. })));
        assert_eq!(app.probe_wanted(), None);
        // too little, C: not read yet: read as root first (beside Windows chosen, or no way yet), not when erasing
        let mut app = App::new();
        app.demo("disk-beside-full");
        app.min_bytes = 30 * GIB;
        app.demo = false;
        assert!(matches!(app.beside(), Some(partitions::Beside::TooSmall { refused: None, .. })));
        assert_eq!(app.probe_wanted().as_deref(), Some("/dev/nvme0n1"));
        assert!(!slider(&mut app));
        app.choose_way(Way::Erase);
        assert_eq!(app.probe_wanted(), None);
        // its read failed (pkexec refused): the reason, and not asked again until the disks are looked at again
        app.choose_way(Way::Beside);
        app.probe_failed = Some(("/dev/nvme0n1".into(), "administrator permission wasn't given".into()));
        assert_eq!(app.probe_wanted(), None);
        let Some(partitions::Beside::TooSmall { refused: Some(why), .. }) = app.beside() else { panic!() };
        assert_eq!(why, "Couldn't check the Windows C: drive (administrator permission wasn't given)");
        // BitLocker: nothing root could read, the steps in Windows only
        let mut app = App::new();
        app.demo("disk-bitlocker");
        app.min_bytes = 30 * GIB;
        let d = &mut app.disks[0];
        let (c, recovery) = (d.parts[2].start, d.parts[3].size);
        d.parts[2].size = (d.size - MIB - 5 * GIB - recovery - c) / MIB * MIB;
        d.parts[3].start = c + d.parts[2].size;
        app.demo = false;
        app.choose_way(Way::Beside);
        assert!(matches!(app.beside(), Some(partitions::Beside::TooSmall { refused: None, .. })));
        assert_eq!(app.probe_wanted(), None);
        assert!(!slider(&mut app));
        // hibernated: the reason on the choice and above the steps, Next waits; no slider
        let mut app = App::new();
        app.demo("disk-beside-refused");
        app.min_bytes = 30 * GIB;
        let reason = install_system::ntfs::Refusal::Hibernated.words();
        let nodes = crate::readers::tests::tree(|ui| app.disk_page(ui, &theme::palette(true)));
        let beside = nodes.iter().find(|(_, n)| n.label() == Some("Install alongside Windows")).unwrap();
        assert_eq!(
            beside.1.description(),
            Some(
                format!(
                    "Needs 30 GB of free space in one piece. The largest on this disk is 5.0 GB. Can't shrink the Windows C: drive \
                         right now: {reason}."
                )
                .as_str()
            )
        );
        let panel = partitions::refused_hint(&format!("Can't shrink the Windows C: drive right now: {reason}"), 30 * GIB, 5 * GIB);
        let said = page_says(&mut app, App::disk_page);
        assert!(said.iter().any(|(_, t)| *t == panel), "{said:?}");
        assert_eq!(panel.matches("turn off Fast Startup").count(), 1, "{panel}");
        assert!(!said.iter().any(|(r, _)| *r == Role::Slider));
        assert_eq!(app.missing(Page::Disk).as_deref(), Some("Not enough free space"));
        assert_eq!(app.plan()["mode"], "none");
    }

    /// YGG-314: Windows' C: is shrunk among the partitions too, by the same reading as root and the same rules: the install program
    /// takes the plan with a partition made in the room, and the question, the Summary and the Done page say what happens to it.
    #[test]
    fn windows_is_shrunk_among_the_partitions_chosen_by_hand() {
        let says = |app: &mut App, words: &str| page_says(app, App::disk_page).iter().any(|(_, t)| t.contains(words));
        let mut app = App::new();
        app.demo("disk-manual-shrink");
        let line = "The Windows C: drive goes from 925 GB to 600 GB. Windows will check its disk the next time it starts.";
        assert!(says(&mut app, line));
        let d = app.chosen_disk().unwrap().clone();
        let c = d.parts[2].clone();
        let (_, to) = app.manual.here().shrunk(&d.parts).unwrap();
        let shrink = app.manual.here().shrink.clone();
        app.manual = partitions::Layout::one(&d.path, partitions::Manual::beside(&d.parts, c.start + to, 325 * GIB, app.boot_loader));
        app.manual.here().shrink = shrink;
        assert_eq!(app.missing(Page::Disk), None);
        let read = checked_plan(&app);
        assert_eq!(install_system::install::manual_fits(&read, &[as_root_reads(&d)], Loader::Grub).unwrap(), None);
        assert_eq!(app.disk_changes()[0].1[0], line);
        app.confirm_erase = true;
        let asked = window_says(&mut app);
        assert!(
            asked.contains(&format!("•  {line}"))
                && asked.iter().any(|t| t.starts_with("The Windows partition is checked again and shrunk first")),
            "{asked:?}"
        );
        assert!(page_says(&mut app, App::done_page).iter().any(|(_, t)| t.starts_with("Windows will check its disk")));

        // read as root once the partitions are chosen by hand, though there is room beside Windows; what stands against it is said
        let mut app = App::new();
        app.demo("disk-manual");
        app.demo = false;
        app.manual.here().selected = Some("/dev/nvme0n1p3".into());
        assert_eq!(app.probe_wanted().as_deref(), Some("/dev/nvme0n1"));
        assert!(!says(&mut app, "Shrink Windows"));
        app.probe_failed = Some(("/dev/nvme0n1".into(), "administrator permission wasn't given".into()));
        assert_eq!(app.probe_wanted(), None);
        assert!(says(&mut app, "Couldn't check the Windows C: drive, so it can't be shrunk (administrator permission wasn't given)"));
        let hibernated = install_system::ntfs::Refusal::Hibernated.words();
        let mut ntfs = install_system::ntfs::Ntfs { used: 100 << 30, min: 0, windows: true, refused: Some(hibernated.clone()) };
        app.disks[0].parts[2].ntfs = Some(ntfs.clone());
        assert!(says(&mut app, &format!("Can't shrink the Windows C: drive right now: {hibernated}")) && !says(&mut app, "Shrink Windows"));
        ntfs.refused = None;
        app.disks[0].parts[2].ntfs = Some(ntfs);
        assert!(says(&mut app, "Shrink Windows"));
        // not a partition of data, nor one with BitLocker
        app.disks[0].parts[0].windows_boot = Some(false);
        assert!(!says(&mut app, "Shrink Windows"));
        app.disks[0].parts[0].windows_boot = None;
        app.disks[0].parts[2].fstype = "BitLocker".into();
        assert!(!says(&mut app, "Shrink Windows"));
    }

    /// YGG-311: a disk with an EFI partition and an NTFS partition of data looks like one with Windows until root read the EFI
    /// partition; without Windows' boot manager there it is not offered.
    #[test]
    fn a_data_partition_beside_an_efi_partition_is_not_windows() {
        let mut app = App::new();
        app.demo("disk-beside");
        app.demo = false;
        app.disks[0].parts[2].label.clear();
        app.disks[0].parts[0].windows_boot = None;
        app.mode_chosen = false;
        assert!(offers_beside(&mut app));
        assert_eq!(app.probe_wanted().as_deref(), Some("/dev/nvme0n1"), "read though there is room beside it");
        assert_eq!(app.probing_for(), "Checking if Windows is on this disk");
        assert!(describe_disk(&app.disks[0]).contains("Windows (NTFS"), "{}", describe_disk(&app.disks[0]));
        let read = |boot: serde_json::Value| {
            let parts =
                serde_json::json!([{"path": "/dev/nvme0n1p1", "efi": true, "fs_free": 210_763_776, "ntfs": null, "windows_boot": boot}]);
            parse_disks(&serde_json::json!([{"path": "/dev/nvme0n1", "partitions": parts}])).remove(0).parts
        };
        // there, or not to be read: as it looks, and not read again
        for boot in [serde_json::json!(true), serde_json::json!(null)] {
            app.disks[0].parts[0].windows_boot = None;
            merge_probe(&mut app.disks[0], &read(boot));
            assert!(offers_beside(&mut app));
            assert_eq!(app.probe_wanted(), None);
        }
        // not there; chosen before the answer came, Next says so and nothing is planned
        app.choose_way(Way::Beside);
        merge_probe(&mut app.disks[0], &read(serde_json::json!(false)));
        assert!(!offers_beside(&mut app));
        assert_eq!(app.probe_wanted(), None);
        assert_eq!(app.missing(Page::Disk).as_deref(), Some("Windows isn't on this disk. Choose how to install."));
        assert_eq!(app.plan()["mode"], "none");
        let said = describe_disk(&app.disks[0]);
        assert!(said.contains("Data (NTFS") && !said.contains("Windows"), "{said}");
        // a read that failed leaves it as it looks
        app.disks[0].parts[0].windows_boot = None;
        app.probe_failed = Some(("/dev/nvme0n1".into(), "administrator permission wasn't given".into()));
        assert!(offers_beside(&mut app));
        assert_eq!(app.probe_wanted(), None);
    }

    /// YGG-317: the room for the new system on a slider as wide as the page, and in a field beside it; the arrow keys step 1 GB
    /// in either, Page Up and Page Down 10.
    #[test]
    fn the_room_beside_windows_is_set_on_a_wide_slider_or_typed() {
        use egui::accesskit::Role;
        use egui::{Event, Key, Modifiers};
        let mut app = App::new();
        app.demo("disk-beside-shrink");
        app.min_bytes = 30 * GIB;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let frame = |app: &mut App, events: Vec<Event>| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 2000.0));
            let input = egui::RawInput { screen_rect: Some(screen), events, focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.disk_page(ui, &theme::palette(true)));
            out.textures_delta.clear();
            out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default()
        };
        let press = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        frame(&mut app, vec![]);
        let nodes = frame(&mut app, vec![]);
        let named = format!("Space for {}", app.os);
        let of = |role| nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some(named.as_str())).expect("named").clone();
        let (slider, field) = (of(Role::Slider), of(Role::SpinButton));
        let width = |n: &egui::accesskit::Node| n.bounds().map_or(0.0, |b| b.x1 - b.x0);
        assert!(width(&slider.1) > 500.0, "{:?}", slider.1.bounds());
        assert_eq!(field.1.numeric_value(), Some(325.0));
        let gb = |app: &App| match app.beside() {
            Some(partitions::Beside::Shrink { size, .. }) => size / GIB,
            other => panic!("{other:?}"),
        };
        for (n, (id, _)) in [slider, field].iter().enumerate() {
            app.shrink_to = Some(325 * GIB);
            // (as a screen reader focuses it)
            frame(
                &mut app,
                vec![Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Focus,
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: *id,
                    data: None,
                })],
            );
            frame(&mut app, vec![]);
            let (more, less) = if n == 0 { (Key::ArrowRight, Key::ArrowLeft) } else { (Key::ArrowUp, Key::ArrowDown) };
            for (key, then) in [(more, 326), (Key::PageUp, 336), (Key::PageDown, 326), (less, 325)] {
                frame(&mut app, vec![press(key)]);
                frame(&mut app, vec![]);
                assert_eq!(gb(&app), then, "{key:?} in {}", ["the slider", "the field"][n]);
            }
            app.shrink_to = Some(33 * GIB);
            frame(&mut app, vec![press(Key::PageDown)]);
            assert_eq!(gb(&app), 30, "never less than it needs");
            frame(&mut app, vec![]);
        }
        // typed into the field, and taken with Enter
        frame(&mut app, vec![press(Key::A)]);
        let all = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        let select = Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: all };
        frame(&mut app, vec![select, Event::Text("120".into())]);
        frame(&mut app, vec![press(Key::Enter)]);
        frame(&mut app, vec![]);
        assert_eq!(gb(&app), 120);
    }

    /// `--probe`'s answer (install_system's JSON for a disk) put into the disk the live user listed: Windows' NTFS state and the
    /// EFI partition's free space, the rest as it was.
    #[test]
    fn what_root_read_goes_into_the_listed_disk() {
        let mut d = demo_disks().remove(0);
        let answer = serde_json::json!({"path": "/dev/nvme0n1", "partitions": [
            {"path": "/dev/nvme0n1p1", "fs_free": 210_763_776, "ntfs": null},
            {"path": "/dev/nvme0n1p3", "fs_free": null, "ntfs": {"used": 193_273_528_320u64, "min": 182_536_110_080u64, "windows": true, "refused": null}},
            {"path": "/dev/nvme0n1p4", "fs_free": null, "ntfs": {"used": 0, "min": 0, "windows": false, "refused": "it's in use (mounted)"}},
        ]});
        let read = parse_disks(&serde_json::json!([answer])).remove(0).parts;
        merge_probe(&mut d, &read);
        assert_eq!(d.parts[0].fs_free, Some(210_763_776));
        let n = d.parts[2].ntfs.as_ref().unwrap();
        assert_eq!((n.used, n.min, n.windows, n.refused.as_deref()), (193_273_528_320, 182_536_110_080, true, None));
        assert_eq!(d.parts[3].ntfs.as_ref().unwrap().refused.as_deref(), Some("it's in use (mounted)"));
        assert_eq!(d.parts[1].ntfs, None);
        assert_eq!(d.parts[2].size, 400 * GIB, "the rest as listed");
        // pkexec refusing, and the install program's own words
        let out = |code: i32, stdout: &str| std::process::Output {
            status: std::os::unix::process::ExitStatusExt::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: vec![],
        };
        assert_eq!(probe_failure(&out(126, "")), "administrator permission wasn't given");
        assert_eq!(probe_failure(&out(2, "ERROR /dev/sdz isn't a disk you can install on\n")), "/dev/sdz isn't a disk you can install on");
    }

    /// The beside plan (YGG-66): a manual plan the install program accepts as it is, its one new partition the largest free
    /// space on the disk, Windows' EFI partition used as it is, nothing deleted, no new table.
    #[test]
    fn beside_windows_the_plan_takes_the_largest_free_space_and_the_install_accepts_it() {
        let mut app = App::new();
        app.demo("disk-beside");
        assert_eq!(app.missing(Page::Disk), None);
        let d = app.chosen_disk().unwrap().clone();
        let end = d.parts.iter().map(|p| p.start + p.size).max().unwrap();
        let plan = app.plan();
        assert_eq!(plan["mode"], "manual");
        assert_eq!((&plan["new_table"], &plan["delete"]), (&serde_json::json!(false), &serde_json::json!([])));
        let create = plan["create"].as_array().unwrap();
        assert_eq!(create.len(), 1);
        let (start, size) = (create[0]["start"].as_u64().unwrap(), create[0]["size"].as_u64().unwrap());
        assert_eq!(start, end.div_ceil(MIB) * MIB, "right after the recovery partition");
        assert_eq!(start + size, (d.size - MIB) / MIB * MIB, "to one MiB before the end");
        assert_eq!(create[0]["kind"], "linux");
        assert_eq!(
            plan["use"],
            serde_json::json!([
                {"part": "/dev/nvme0n1p1", "mount": "/boot/efi", "format": null},
                {"part": "new:1", "mount": "/", "format": "btrfs"},
            ])
        );
        assert_eq!((&plan["encrypt"], &plan["disk"]), (&serde_json::json!(true), &serde_json::json!("/dev/nvme0n1")));
        // the install program's checks: the plan, then the plan against the disk as root reads it (the EFI partition's free
        // space too)
        let read = checked_plan(&app);
        assert_eq!(install_system::install::manual_fits(&read, &[as_root_reads(&d)], Loader::Grub).unwrap(), None);

        // the bigger of two free spaces, before Windows here
        let mut app = App::new();
        app.min_bytes = 30 * GIB;
        app.encrypt = false;
        let mut d = sample_disk("/dev/sda", "sata", &[(1, 300 * MIB, "vfat", "", true), (2, 16 * MIB, "", "", false)]);
        let c = partitions::Part {
            path: "/dev/sda3".into(),
            number: 3,
            start: 317 * MIB + 400 * GIB,
            size: 500 * GIB,
            fstype: "ntfs".into(),
            label: String::new(),
            efi: false,
            mounted: false,
            recovery: None,
            fs_free: None,
            ntfs: None,
            windows_boot: None,
            extended_end: None,
        };
        d.parts.push(c);
        app.disks = vec![d.clone()];
        app.choose_disk("/dev/sda");
        app.choose_way(Way::Beside);
        let Some(partitions::Beside::Fits { size, .. }) = app.beside() else { panic!("{:?}", app.beside()) };
        assert_eq!(size, 400 * GIB);
        assert_eq!(app.plan()["create"][0]["start"], serde_json::json!(317 * MIB));
        assert_eq!(app.missing(Page::Disk), None);
        assert_eq!(
            app.disk_changes()[0].1[0],
            format!("{} will use the 400 GB of free space. Windows and your files stay as they are.", app.os)
        );
    }

    /// YGG-443: beside Windows for an OS on systemd-boot: a 1 GiB boot partition (XBOOTLDR) at the start of the free space and
    /// / after it, Windows' EFI partition kept; the install program's checks accept it, and the page says how Windows starts.
    #[test]
    fn beside_windows_on_systemd_boot_a_boot_partition_comes_first() {
        let mut app = App::new();
        app.demo("disk-beside");
        app.boot_loader = Loader::SystemdBoot;
        app.encrypt = false;
        assert_eq!(app.missing(Page::Disk), None);
        let d = app.chosen_disk().unwrap().clone();
        let start = d.parts.iter().map(|p| p.start + p.size).max().unwrap().div_ceil(MIB) * MIB;
        let end = (d.size - MIB) / MIB * MIB;
        let plan = app.plan();
        assert_eq!(
            plan["create"],
            serde_json::json!([
                {"id": "1", "start": start, "size": GIB, "kind": "xbootldr"},
                {"id": "2", "start": start + GIB, "size": end - start - GIB, "kind": "linux"},
            ])
        );
        assert_eq!(
            plan["use"],
            serde_json::json!([
                {"part": "/dev/nvme0n1p1", "mount": "/boot/efi", "format": null},
                {"part": "new:1", "mount": "/boot", "format": "vfat"},
                {"part": "new:2", "mount": "/", "format": "btrfs"},
            ])
        );
        let read = checked_plan(&app);
        assert_eq!(install_system::install::manual_fits(&read, &[as_root_reads(&d)], Loader::SystemdBoot).unwrap(), None);
        let said = window_says(&mut app);
        assert!(
            said.iter()
                .any(|t| t
                    .ends_with("A 1 GB boot partition is created, too. To choose Windows, hold the space bar while your computer starts.")),
            "{said:?}"
        );
        assert!(!said.iter().any(|t| t.contains("Each time your computer starts, you can")), "{said:?}");
        // the question before the disk work: two partitions, and Windows' EFI partition only at the Install click
        app.confirm_erase = true;
        let said = question_says(&mut app);
        assert!(
            said.iter().any(|t| t.contains(&format!(
                "A 1 GB boot partition and the new partition are created right away, and {} is copied to them while you answer the remaining questions. The boot loader goes on the EFI partition that Windows uses, next to Windows' own, when you click Install. If you close the installer after this, the new partitions won't be finished, and Windows stays as it is.",
                app.os
            ))),
            "{said:?}"
        );
    }

    /// A list to pick from ends with a whole line at its top and at its bottom, whatever height there is for it, and the chosen line
    /// is in the middle as it opens.
    #[test]
    fn a_list_shows_whole_lines_only() {
        let items: Vec<String> = (10..70).map(|n| format!("Line {n}")).collect();
        let pal = theme::palette(true);
        for height in [150.0, 163.0, 170.0, 198.0, 211.0] {
            let (ctx, mut chosen) = (egui::Context::default(), "Line 40".to_string());
            let mut shapes = vec![];
            for n in 0..6 {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 400.0));
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(n)), ..Default::default() };
                let out = ctx.run_ui(input, |ui| {
                    pick_list(ui, &pal, "Lines", &items, &mut chosen, height, None, false, |l| l.to_string());
                });
                shapes = out.shapes.clone();
                out.drop_without_applying_deltas();
            }
            let lines: Vec<(String, egui::Rect, egui::Rect)> = shapes
                .iter()
                .filter_map(
                    |s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), t, s.clip_rect)) } else { None },
                )
                .map(|(text, t, clip)| (text, egui::Rect::from_center_size(t.visual_bounding_rect().center(), vec2(100.0, 22.0)), clip))
                .collect();
            let at = lines.iter().find(|(t, ..)| *t == chosen).unwrap();
            for (text, r, clip) in &lines {
                let seen = r.bottom().min(clip.bottom()) - r.top().max(clip.top());
                assert!(!(1.0..21.0).contains(&seen), "{text} is cut in a list {height} high: {seen} of 22");
            }
            assert!((at.1.center().y - at.2.center().y).abs() < 20.0, "the chosen line is in the middle of a list {height} high");
        }
    }

    /// A list to pick from is as wide as the field above it, its scroll bar at that edge, also when a name in it is longer.
    #[test]
    fn a_list_ends_where_the_field_above_it_does() {
        let mut items: Vec<String> = (10..70).map(|n| format!("Line {n}")).collect();
        items.push("A very long name ".repeat(12));
        let (ctx, pal, mut chosen, mut text) = (egui::Context::default(), theme::palette(true), "Line 10".to_string(), String::new());
        ctx.enable_accesskit();
        let (mut edge, mut bars) = (0.0, vec![]);
        for n in 0..6 {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 400.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(n)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                always_show_scroll_bars(ui);
                edge = field(ui, "search", &mut text, "", false).rect.right();
                pick_list(ui, &pal, "Lines", &items, &mut chosen, 170.0, None, false, |l| l.to_string());
            });
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
            let bar = |n: &egui::accesskit::Node| (n.role() == egui::accesskit::Role::ScrollBar).then(|| n.bounds()).flatten();
            bars = nodes.iter().filter_map(|(_, n)| bar(n)).map(|b| b.x1 as f32).collect();
        }
        assert_eq!(bars.len(), 1);
        assert!((bars[0] - edge).abs() <= 1.0, "the scroll bar ends at {}, the field at {edge}", bars[0]);
    }

    /// The name on a button that can be ticked is in its middle, ticked or not, and the button is as wide both ways, also for a
    /// name that is wider than the usual button.
    #[test]
    fn a_name_is_in_the_middle_of_its_button_ticked_or_not() {
        let (ctx, pal) = (egui::Context::default(), theme::palette(true));
        for name in ["Vivaldi", "A name that needs more room than that"] {
            let mut widths = vec![];
            for on in [false, true] {
                let mut button = egui::Rect::NOTHING;
                let out = ctx.run_ui(Default::default(), |ui| {
                    ui.horizontal(|ui| button = ui.add(tick_button(&pal, name, on)).rect);
                });
                let text = out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == name => Some(egui::Rect::from_min_size(t.pos, t.galley.size())),
                    _ => None,
                });
                out.drop_without_applying_deltas();
                let off = text.expect("the name").center().x - button.center().x;
                assert!(off.abs() <= 1.0, "{name}, ticked {on}: {off} off the middle");
                widths.push(button.width());
            }
            assert_eq!(widths[0], widths[1], "{name}");
        }
    }

    /// What installing beside Windows does, said the same way on the Disk page, in the question before the disk work and in the
    /// Summary (YGG-66): where the new system goes, its size, and that Windows and its files are kept.
    #[test]
    fn beside_windows_the_page_the_question_and_the_summary_say_what_happens() {
        let mut app = App::new();
        app.demo("disk-beside");
        let line = format!("{} will use the 530 GB of free space. Windows and your files stay as they are.", app.os);
        let said = window_says(&mut app);
        assert!(
            said.iter().any(|t| *t == format!("{line} Each time your computer starts, you can choose {} or Windows.", app.os)),
            "{said:?}"
        );
        assert!(!said.iter().any(|t| t.contains("Shrink Volume")), "room enough: no hint");
        // the question before the disk work
        app.confirm_erase = true;
        let said = question_says(&mut app);
        assert!(said.iter().any(|t| t == "Install alongside Windows on Sample NVMe 1TB (932 GB)?"), "{said:?}");
        assert!(said.iter().any(|t| t.starts_with(&line)), "{said:?}");
        assert!(said.iter().any(|t| t == "Install alongside Windows"), "{said:?}");
        assert!(!said.iter().any(|t| t.contains("erased") || t.contains("Erase")), "nothing is erased: {said:?}");
        // the Summary
        let mut app = App::new();
        app.demo("summary-beside");
        let said = window_says(&mut app);
        assert!(said.iter().any(|t| t == "Sample NVMe 1TB, 932 GB, alongside Windows"), "{said:?}");
        let bullets: Vec<&String> = said.iter().filter(|t| t.starts_with("•")).collect();
        assert_eq!(
            bullets,
            [
                &format!("•  {line}"),
                &"•  /dev/nvme0n1p1 as /boot/efi, kept as it is".to_string(),
                &"•  New 530 GB partition as /, formatted as btrfs".to_string()
            ],
            "{said:?}"
        );
        assert!(!said.iter().any(|t| t.contains("will be erased")), "{said:?}");
    }

    /// Too little free space beside Windows (YGG-274): the Disk page says how to make room in Windows first (Fast Startup and
    /// hibernation off, then Shrink Volume in Disk Management, in MB), Next waits saying how much is needed; erasing the disk
    /// instead needs no hint. Choosing partitions by hand on such a disk shows the hint too.
    #[test]
    fn too_little_room_beside_windows_says_how_to_make_it_in_windows() {
        use egui::accesskit::Role;
        for page in ["disk-beside-full", "disk-manual-full", "disk-beside", "disk-erase"] {
            let mut app = App::new();
            app.demo(page);
            app.min_bytes = 30 * GIB;
            let full = page.ends_with("-full");
            let hint = partitions::make_room_hint(30 * GIB, 5 * GIB);
            let shown = page_says(&mut app, App::disk_page).iter().any(|(_, t)| *t == hint);
            assert_eq!(shown, full, "{page}");
            if page == "disk-beside-full" {
                assert_eq!(app.missing(Page::Disk).as_deref(), Some("Not enough free space"));
                assert_eq!(app.plan()["mode"], "none", "never a plan that erases");
                let said = page_says(&mut app, App::disk_page);
                assert!(said.iter().any(|(r, t)| *r == Role::RadioButton && t == "Install alongside Windows"), "still offered");
                let pal = theme::palette(true);
                let nodes = crate::readers::tests::tree(|ui| app.disk_page(ui, &pal));
                let beside = nodes.iter().find(|(_, n)| n.label() == Some("Install alongside Windows")).unwrap();
                assert_eq!(beside.1.description(), Some("Needs 30 GB of free space in one piece. The largest on this disk is 5.0 GB."));
                // erasing instead: no hint, nothing waits
                app.choose_way(Way::Erase);
                assert!(!page_says(&mut app, App::disk_page).iter().any(|(_, t)| *t == hint));
                assert_eq!(app.missing(Page::Disk), None);
            }
        }
        assert_eq!(
            partitions::make_room_hint(30 * GIB, 5 * GIB),
            "You need 30 GB of free space in one piece, and the largest on this disk is 5.0 GB. To make room, start \
             Windows and turn off Fast Startup (Control Panel > Power Options > Choose what the power buttons do) and hibernation \
             (powercfg /h off, as an administrator). Then open Disk Management, right-click C:, choose Shrink Volume, and enter at \
             least 30800 MB. Then start from this USB stick again."
        );
    }

    /// The erase question as a screen reader finds it: a dialog named after its question, with the disk's description in it;
    /// the first Tab focuses Cancel, not the button that erases, also when a field of the page under it had the focus (YGG-263).
    #[test]
    fn the_erase_question_is_a_named_dialog_and_tab_reaches_cancel_first() {
        use egui::accesskit::{NodeId, Role};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let pal = theme::palette(true);
        let mut app = App::new();
        app.demo("disk");
        app.choose_way(Way::Erase);
        let mut field = String::from("sample-passphrase");
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 620.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                // a field of the Disk page, focused before the question opens
                let r = ui.add(egui::TextEdit::singleline(&mut field));
                if !app.confirm_erase {
                    r.request_focus();
                }
                if app.confirm_erase {
                    app.erase_question(ui.ctx(), &pal);
                }
            });
            out.textures_delta.clear();
            out.platform_output.accesskit_update.expect("AccessKit is on")
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        app.confirm_erase = true;
        let mut tree = frame(&mut app, vec![]);
        for _ in 0..2 {
            tree = frame(&mut app, vec![]);
        }
        let label = |nodes: &[(NodeId, egui::accesskit::Node)], id: NodeId| {
            nodes.iter().find(|(n, _)| *n == id).and_then(|(_, node)| node.label().map(str::to_string))
        };
        let dialogs: Vec<_> = tree.nodes.iter().filter(|(_, n)| n.role() == Role::Dialog).collect();
        assert_eq!(dialogs.len(), 1, "one dialog");
        let question = format!("Erase Sample NVMe 1TB (932 GB) and install {}?", os_name());
        assert_eq!(dialogs[0].1.label(), Some(question.as_str()), "named after its question");
        let says: Vec<String> = tree.nodes.iter().filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string)).collect();
        assert!(says.iter().any(|t| t == "/dev/nvme0n1 · NVMe · Windows (NTFS 400 GB), Recovery, EFI"), "{says:?}");
        let tab =
            egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut app, vec![tab.clone()]);
        let tree = frame(&mut app, vec![]);
        assert_eq!(label(&tree.nodes, tree.focus).as_deref(), Some("Cancel"), "the first Tab");
        frame(&mut app, vec![tab]);
        let tree = frame(&mut app, vec![]);
        assert_eq!(label(&tree.nodes, tree.focus).as_deref(), Some("Erase and install"), "the second");
        assert!(app.confirm_erase && !app.started, "nothing was pressed");
    }

    /// The question before the disk work as a screen reader finds it: each node's text (label or value), after a few frames.
    fn question_says(app: &mut App) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let pal = theme::palette(true);
        let mut tree = None;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 620.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.erase_question(ui.ctx(), &pal));
            out.textures_delta.clear();
            tree = out.platform_output.accesskit_update;
        }
        tree.expect("AccessKit is on").nodes.iter().filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string)).collect()
    }

    /// Windows with BitLocker on a disk (YGG-266): the Disk page says to have its recovery key saved before going on and where
    /// to find it, whichever disk is chosen, and Next does not wait on it; the question before the disk work says it again
    /// when the disk with BitLocker is the one erased or changed by hand. Without BitLocker neither says anything of it.
    #[test]
    fn the_bitlocker_recovery_key_note_where_windows_is_encrypted() {
        let note = |said: &[(egui::accesskit::Role, String)]| said.iter().any(|(_, t)| t == BITLOCKER_NOTE);
        let mut app = App::new();
        app.demo("disk");
        assert!(!partitions::has_bitlocker(&app.disks[0].parts));
        assert!(!note(&page_says(&mut app, App::disk_page)), "Windows without BitLocker: nothing to say");
        assert!(!question_says(&mut app).iter().any(|t| t == BITLOCKER_NOTE));
        let mut app = App::new();
        app.demo("disk-bitlocker");
        assert_eq!(describe_disk(app.chosen_disk().unwrap()), "/dev/nvme0n1 · NVMe · Windows (BitLocker 400 GB), Recovery, EFI");
        let said = page_says(&mut app, App::disk_page);
        assert!(note(&said), "{said:?}");
        for words in ["save its recovery key", "Secure Boot", "aka.ms/myrecoverykey", "Back up your recovery key"] {
            assert!(BITLOCKER_NOTE.contains(words), "{words}");
        }
        // a warning, never a reason to wait
        app.choose_way(Way::Erase);
        assert_eq!(app.missing(Page::Disk), None);
        // the question, erasing that disk, installing beside Windows on it or changing it by hand
        for way in [Way::Erase, Way::Beside, Way::Manual] {
            app.way = way;
            let said = question_says(&mut app);
            assert!(said.iter().any(|t| t == BITLOCKER_NOTE), "{way:?}: {said:?}");
            assert!(said.iter().any(|t| t == "/dev/nvme0n1 · NVMe · Windows (BitLocker 400 GB), Recovery, EFI"));
        }
        // the empty disk chosen: the page still says it (Windows is still on this computer), the question does not
        app.choose_disk("/dev/sda");
        assert!(note(&page_says(&mut app, App::disk_page)));
        assert!(!question_says(&mut app).iter().any(|t| t == BITLOCKER_NOTE));
    }

    /// No disk found (YGG-275): the page names the AHCI switch and the step Windows needs before it, and the way out of Safe
    /// Mode again; "Refresh" stays. Not when the list could not be read at all (another fault), and not with a disk listed.
    #[test]
    fn no_disk_found_names_the_ahci_switch_and_what_windows_needs_first() {
        let note = |said: &[(egui::accesskit::Role, String)]| said.iter().any(|(_, t)| t == NO_DISK_NOTE);
        let mut app = App::new();
        app.demo("disk-none");
        assert!(app.disks.is_empty() && app.chosen_disk().is_none());
        let said = page_says(&mut app, App::disk_page);
        assert!(said.iter().any(|(_, t)| t == "No disks found"), "{said:?}");
        assert!(note(&said), "{said:?}");
        assert!(said.iter().any(|(role, t)| *role == egui::accesskit::Role::Button && t == "Refresh"), "{said:?}");
        let (set, switch, unset) = (
            NO_DISK_NOTE.find("bcdedit /set {current} safeboot minimal").expect("the step before"),
            NO_DISK_NOTE.find("switch to AHCI").expect("the switch"),
            NO_DISK_NOTE.find("bcdedit /deletevalue {current} safeboot").expect("the step after"),
        );
        assert!(set < switch && switch < unset, "in the order they are done");
        for words in ["RAID On", "Intel RST", "VMD", "mode to AHCI", "Safe Mode", "recovery key"] {
            assert!(NO_DISK_NOTE.contains(words), "{words}");
        }
        assert!(app.missing(Page::Disk).is_some(), "Next waits: there is nothing to install onto");
        // the list could not be read: that fault's own words, no advice about the firmware
        app.disk_error = Some("Couldn't list the disks".into());
        let said = page_says(&mut app, App::disk_page);
        assert!(said.iter().any(|(_, t)| t == "Couldn't list the disks") && !note(&said), "{said:?}");
        // a disk listed: nothing of it
        let mut app = App::new();
        app.demo("disk");
        assert!(!note(&page_says(&mut app, App::disk_page)));
    }

    /// Every sample page in a whole window as a screen reader finds it (YGG-269; tests/a11y/installer_a11y.sh reads the same
    /// over AT-SPI): the step it is on in words, no field, combo box, dialog or control without a name, no node a reader cannot
    /// tell the kind of, a greyed-out Next or Install that says why, and what is chosen on the page checked or selected.
    #[test]
    fn every_page_says_its_step_names_its_controls_and_what_is_chosen() {
        use crate::readers::tests::{name, tree_after};
        use egui::accesskit::{Action, Node, Role, Toggled};
        let checked = |n: &Node| n.toggled() == Some(Toggled::True);
        let selected = |n: &Node| n.is_selected() == Some(true);
        type Chosen = (Role, &'static str, fn(&Node) -> bool);
        let chosen: [(&str, usize, Option<Chosen>); 29] = [
            ("welcome", 1, Some((Role::ListBoxOption, "English (United States)   (en_US.UTF-8)", selected))),
            ("appearance", 2, Some((Role::RadioButton, "macOS-style", checked))),
            ("network", 3, None),
            ("network-hidden", 3, Some((Role::RadioButton, "WPA/WPA2/WPA3 Personal", checked))),
            ("error-network-password-refused", 3, None),
            ("keyboard", 4, Some((Role::RadioButton, "QWERTY", checked))),
            ("timezone", 5, None),
            ("disk", 6, Some((Role::RadioButton, "Sample NVMe 1TB, 932 GB", checked))),
            ("disk-manual", 6, Some((Role::ListBoxOption, "New partition, 530 GB", selected))),
            ("disk-erase", 6, Some((Role::RadioButton, "Erase the disk", checked))),
            ("disk-erase-battery", 6, Some((Role::RadioButton, "Erase the disk", checked))),
            ("disk-beside", 6, Some((Role::RadioButton, "Install alongside Windows", checked))),
            ("disk-beside-full", 6, Some((Role::RadioButton, "Install alongside Windows", checked))),
            ("disk-two", 6, Some((Role::RadioButton, "Partitions on Sample NVMe 1TB, 932 GB", checked))),
            ("summary-two", 10, None),
            ("disk-manual-full", 6, Some((Role::RadioButton, "Choose partitions", checked))),
            ("disk-manual-shrink", 6, Some((Role::ListBoxOption, "/dev/nvme0n1p3, 600 GB", selected))),
            ("disk-none", 6, None),
            ("account", 7, None),
            ("error-account-passwords-differ", 7, None),
            ("browsers", 8, Some((Role::CheckBox, "Vivaldi", checked))),
            ("extras", 9, Some((Role::CheckBox, "Sarina", checked))),
            ("summary", 10, None),
            ("summary-beside", 10, None),
            ("summary-battery", 10, None),
            ("summary-started", 10, None),
            // no step any more once Install was clicked
            ("installing", 0, None),
            ("done", 0, None),
            ("failed", 0, None),
        ];
        for (page, step, chosen) in chosen {
            let mut app = App::new();
            app.demo(page);
            let mut frame = eframe::Frame::_new_kittest();
            let nodes = tree_after(3, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            let said = nodes.iter().filter(|(_, n)| n.role() == Role::Label).filter_map(|(_, n)| n.value());
            let steps: Vec<_> = said.filter(|t| t.starts_with("Step ")).map(str::to_string).collect();
            let expected: Vec<_> = (step > 0).then(|| format!("Step {step} of 10")).into_iter().collect();
            assert_eq!(steps, expected, "{page}: the step");
            // in the window's top strip, which says nothing else (YGG-792)
            for (_, n) in nodes.iter().filter(|(_, n)| n.value().is_some_and(|t| t.starts_with("Step "))) {
                assert!(n.bounds().is_some_and(|b| b.y1 < 40.0), "{page}: {:?}", n.bounds());
            }
            assert!(!nodes.iter().any(|(_, n)| n.value() == Some("Install Labyrinth OS")), "{page}: the installer's name");
            for (_, n) in &nodes {
                let called = name(&nodes, n).filter(|t| !t.is_empty());
                assert_ne!(n.role(), Role::Unknown, "{page}: a node a reader cannot tell the kind of: {n:?}");
                let must = matches!(n.role(), Role::TextInput | Role::PasswordInput | Role::ComboBox | Role::Dialog)
                    || n.supports_action(Action::Click) && n.role() != Role::ScrollBar;
                assert!(!must || called.is_some(), "{page}: a {:?} without a name", n.role());
                if n.role() == Role::Button && matches!(called.as_deref(), Some("Next" | "Skip" | "Install")) && n.is_disabled() {
                    assert!(n.description().is_some(), "{page}: a greyed-out {called:?} says why");
                }
            }
            if let Some((role, what, state)) = chosen {
                let it = nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some(what));
                assert!(it.is_some_and(|(_, n)| state(n)), "{page}: {what} is a {role:?}, chosen: {it:?}");
            }
        }
    }

    /// The sample pages of an install under way (YGG-277) show what the window shows when the install program writes the same lines
    /// (a stand-in for it, run as the window runs the real one), and nothing starts from them: no program runs, Restart now has
    /// nothing to run, Save the log writes nothing.
    #[test]
    fn the_sample_install_pages_are_what_a_real_install_shows() {
        let step = |n: usize| format!("STEP {n} 10 0 {}", install_system::install::STEPS[n - 1]);
        let no_space = "couldn't copy the system: there isn't enough free space on the disk. unsquashfs said: Write on output file \
                        failed because No space left on device";
        let installed = format!("{} is installed", os_name());
        for (page, lines, says, footer) in [
            ("summary-started", vec![step(5), "INFO copied 40%".into()], "Copying the system (5 of 10)", "Install"),
            (
                "installing",
                vec![step(7), "READY".into(), step(8), "INFO downloading and installing Vivaldi".into()],
                "Setting up your account and apps (8 of 10)",
                "",
            ),
            ("done", vec![step(10), "DONE 81234".into()], installed.as_str(), "Restart now"),
            (
                "failed",
                vec![step(5), "INFO copied 40%".into(), format!("ERROR {no_space}")],
                "Couldn't copy the system: there isn't enough free space on the disk.",
                "Back",
            ),
        ] {
            let mut demo = App::new();
            demo.demo(page);
            // the same choices, on the page where the install is watched, and the lines from a program
            let mut real = App::new();
            real.demo("summary");
            real.way = Way::Erase;
            real.ready = false;
            if page != "summary-started" {
                real.page = Page::Installing;
            }
            let (count, argv) = (lines.len(), ["printf", "%s\\n"].iter().map(|s| s.to_string()).chain(lines).collect::<Vec<_>>());
            let (tx, rx) = channel();
            run_install(&argv, "", None, &tx, &real.install_log, &|_| {});
            // as its last line is said: that it ended comes after
            let (tx, taken) = channel();
            rx.try_iter().take(count).for_each(|r| tx.send(r).unwrap());
            real.reports = Some(taken);
            real.poll();
            let (said, expected) = (window_says(&mut demo), window_says(&mut real));
            assert_eq!(said, expected, "{page}");
            assert!(said.iter().any(|t| t.contains(says)), "{page}: {says:?} in {said:?}");
            assert!(footer.is_empty() || said.iter().any(|t| t == footer), "{page}: {footer:?} in {said:?}");
            assert!(!demo.running && demo.rest_to.is_none() && demo.command.is_none(), "{page}: no program runs");
            assert!(demo.restart_command().is_none(), "{page}: nothing to restart with");
        }
        // why it did not restart is on the page
        let mut done = App::new();
        done.demo("done");
        *done.not_restarted.lock().unwrap() = Some("Couldn't restart. Made-up reason.".into());
        assert!(window_says(&mut done).iter().any(|t| t == "Couldn't restart. Made-up reason."));
        // outside the sample pages it restarts the computer (not run here)
        assert_eq!(App::new().restart_command().map(|c| c.get_program().to_owned()), Some("systemctl".into()));
        // Save the log
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-demo-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new();
        app.demo("failed");
        app.save_log = Some(LogSave::new(vec![]));
        app.start_saving(folder_place(&dir), &egui::Context::default());
        assert!(app.save_log.as_ref().is_some_and(|s| s.saving.is_none() && matches!(s.saved, Some(Err(_)))));
        // (removes the folder only when nothing was written in it)
        std::fs::remove_dir(&dir).unwrap();
    }

    /// The Account and Disk pages' fields and choices (YGG-269): every field named after the label above it (or, with only a hint
    /// to show, after what it is for), what is wrong with a field its description; the disks and the two ways to install radio
    /// buttons, the chosen ones checked, a disk told apart by its description and one too small greyed out saying so.
    #[test]
    fn the_fields_are_named_and_the_choices_say_which_is_chosen() {
        use crate::readers::tests::{name, named, tree};
        use egui::accesskit::{Role, Toggled};
        let pal = theme::palette(true);
        let s = |t: &str| Some(t.to_string());
        let fields = [Role::TextInput, Role::PasswordInput];
        let mut app = App::new();
        app.demo("account");
        let nodes = tree(|ui| app.account_page(ui, &pal));
        assert_eq!(
            named(&nodes, &fields),
            [
                (Role::TextInput, s("Your name")),
                (Role::TextInput, s("Account name")),
                (Role::TextInput, s("Computer name")),
                (Role::PasswordInput, s("Password")),
                (Role::PasswordInput, s("Confirm password")),
            ]
        );
        // a reserved account name: the reason under the field is its description too
        app.login = "sarina".into();
        let why = app.missing(Page::Account).expect("sarina is reserved");
        let nodes = tree(|ui| app.account_page(ui, &pal));
        let login = nodes.iter().find(|(_, n)| name(&nodes, n).as_deref() == Some("Account name") && n.role() == Role::TextInput);
        assert_eq!(login.and_then(|(_, n)| n.description()), Some(why.as_str()));

        let mut app = App::new();
        app.demo("disk");
        app.disks[1].big_enough = false;
        let nodes = tree(|ui| app.disk_page(ui, &pal));
        let radios: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::RadioButton)
            .map(|(_, n)| (n.label().map(str::to_string), n.toggled(), n.is_disabled(), n.description().map(str::to_string)))
            .collect();
        let erase = format!("{} uses the whole disk. Everything on it is erased.", app.os);
        let beside = format!("{} will use the 530 GB of free space. Windows and your files stay as they are.", app.os);
        assert_eq!(
            radios,
            [
                (s("Sample NVMe 1TB, 932 GB"), Some(Toggled::True), false, s("/dev/nvme0n1 · NVMe · Windows (NTFS 400 GB), Recovery, EFI")),
                (
                    s("Sample SSD 512GB, 477 GB"),
                    Some(Toggled::False),
                    true,
                    s("/dev/sda · SATA · empty. Too small. At least 30 GB is needed.")
                ),
                (s("Install alongside Windows"), Some(Toggled::False), false, Some(beside)),
                (s("Erase the disk"), Some(Toggled::False), false, Some(erase)),
                (s("Choose partitions"), Some(Toggled::False), false, s("Create, delete, and choose partitions yourself")),
            ],
            "nothing is chosen for the person on a disk that holds Windows"
        );
        assert_eq!(
            named(&nodes, &fields),
            [(Role::PasswordInput, s("Encryption password")), (Role::PasswordInput, s("Confirm encryption password"))]
        );
        app.choose_way(Way::Manual);
        let nodes = tree(|ui| app.disk_page(ui, &pal));
        let mode = |n: &str| nodes.iter().find(|(_, x)| x.label() == Some(n)).and_then(|(_, x)| x.toggled());
        assert_eq!(
            (mode("Install alongside Windows"), mode("Erase the disk"), mode("Choose partitions")),
            (Some(Toggled::False), Some(Toggled::False), Some(Toggled::True))
        );
    }

    #[test]
    fn the_step_and_why_next_waits_in_words() {
        assert_eq!(step_text(0, 10), "Step 1 of 10");
        assert_eq!(step_text(9, 10), "Step 10 of 10");
        let mut app = App::new();
        app.demo("disk");
        let why = |app: &App| next_waits_for(app.missing(Page::Disk).as_deref(), None, false);
        assert_eq!(why(&app).as_deref(), Some("Choose how to install"));
        app.choose_way(Way::Erase);
        assert_eq!(why(&app), None, "the demo's disk page is complete once a way is chosen");
        assert_eq!(next_waits_for(None, Some("Checking the network…"), false).as_deref(), Some("Checking the network…"));
        assert_eq!(next_waits_for(None, Some("Checking your computer…"), false).as_deref(), Some("Checking your computer…"));
        assert_eq!(next_waits_for(None, None, true).as_deref(), Some("This system has no installer"));
    }

    /// A page as a screen reader finds it: each node's text (its label or value) in the order of the page.
    fn page_says(app: &mut App, page: fn(&mut App, &mut egui::Ui, &Palette)) -> Vec<(egui::accesskit::Role, String)> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let pal = theme::palette(true);
        let mut out = ctx.run_ui(Default::default(), |ui| page(app, ui, &pal));
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("AccessKit is on");
        // depth first from the root, as the page is laid out
        let mut said = vec![];
        let mut todo = vec![tree.tree.as_ref().map(|t| t.root).unwrap_or(tree.focus)];
        while let Some(id) = todo.pop() {
            let Some((_, node)) = tree.nodes.iter().find(|(n, _)| *n == id) else { continue };
            // (a text's runs repeat it)
            if let Some(text) = node.label().or(node.value()).filter(|_| node.role() != egui::accesskit::Role::TextRun) {
                said.push((node.role(), text.to_string()));
            }
            todo.extend(node.children().iter().rev().copied());
        }
        said
    }

    /// The Account page refuses what the install program would refuse after the disk work (YGG-265): with `--demo account`,
    /// "sarina" (the sample OS's reserved name) or "root" holds Next back, the reason right under the account name's field;
    /// likewise an account the system already has. The page and the install program's check of the plan say the same.
    #[test]
    fn the_account_page_refuses_what_the_install_would() {
        use egui::accesskit::Role;
        let mut app = App::new();
        app.reserved_logins.clear();
        app.account_exists = |login| login == "nobody";
        app.demo("account");
        assert_eq!(app.page, Page::Account);
        assert_eq!(app.missing(Page::Account), None, "the demo's own account");
        assert!(!page_says(&mut app, App::account_page).iter().any(|(_, t)| t.contains("taken")), "no note while all is well");
        let taken = "That account name is taken by the system";
        let pattern = "The account name must start with a lowercase letter and can only use lowercase letters, numbers, - and _";
        for (login, why) in
            [("sarina", taken), ("root", taken), ("heimdall", taken), ("live", taken), ("nobody", taken), ("Sarina", pattern)]
        {
            app.login = login.into();
            assert_eq!(app.missing(Page::Account).as_deref(), Some(why), "{login}: Next is held back");
            let said = page_says(&mut app, App::account_page);
            let field = said.iter().position(|(role, t)| *role == Role::TextInput && t == login).expect("the account name's field");
            assert_eq!(said.get(field + 1).map(|(_, t)| t.as_str()), Some(why), "{login}: the reason right under the field: {said:?}");
            // the install program, given the page's plan, refuses it with the same words
            let plan = install_system::read_plan(app.plan().to_string().as_bytes()).unwrap();
            let os = install_system::conf::Os { reserved_extra: app.reserved_logins.clone(), ..Default::default() };
            let mut exists = |l: &str| l == "nobody";
            let mut ask = install_system::plan::Ask { zoneinfo: "/usr/share/zoneinfo", account_exists: &mut exists };
            assert_eq!(install_system::plan::check_plan(&plan, &os, &mut ask).map(|m| sentence(&m)).as_deref(), Some(why), "{login}");
        }
        // the other fields' reasons under them, too
        app.login = "ada".into();
        app.name = "Ada: Lovelace".into();
        assert_eq!(app.missing(Page::Account).as_deref(), Some("The full name can't contain : or a line break"));
        app.name = "Ada Lovelace".into();
        app.hostname = "-pc".into();
        let said = page_says(&mut app, App::account_page);
        let field = said.iter().position(|(role, t)| *role == Role::TextInput && t == "-pc").unwrap();
        assert_eq!(said[field + 1].1, "The computer name can only use letters, numbers, and - (not at the start or end)");
        app.hostname = "ada-pc".into();
        app.pw2 = "something else".into();
        assert_eq!(app.missing(Page::Account).as_deref(), Some(PASSWORDS_DIFFER));
        // the account database is asked once for a name, not every frame
        let mut app = App::new();
        static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        app.account_exists = |_| {
            ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            false
        };
        app.demo("account");
        for _ in 0..5 {
            assert_eq!(app.missing(Page::Account), None);
        }
        assert_eq!(ASKED.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A page as it is drawn, with a screen reader listening: the texts with their colour and place, the outlines (rectangles
    /// with a line and no filling) with theirs, and the accessibility tree.
    struct Drawn {
        texts: Vec<(String, egui::Color32, egui::Rect)>,
        outlines: Vec<(egui::Color32, egui::Rect)>,
        nodes: Vec<egui::accesskit::Node>,
    }

    fn draw(ctx: &egui::Context, app: &mut App, page: fn(&mut App, &mut egui::Ui, &Palette), events: Vec<egui::Event>) -> Drawn {
        let pal = theme::palette(true);
        ctx.enable_accesskit();
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| page(app, ui, &pal));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes.into_iter().map(|(_, n)| n).collect();
        let mut drawn = Drawn { texts: vec![], outlines: vec![], nodes };
        for clipped in out.shapes {
            match clipped.shape {
                egui::Shape::Text(t) => {
                    let color = t.galley.job.sections.first().map_or(t.fallback_color, |s| s.format.color);
                    drawn.texts.push((t.galley.job.text.clone(), color, t.visual_bounding_rect()));
                }
                egui::Shape::Rect(r) if r.fill == egui::Color32::TRANSPARENT => drawn.outlines.push((r.stroke.color, r.rect)),
                _ => {}
            }
        }
        drawn
    }

    impl Drawn {
        /// The fields outlined in amber, by the message under each: the one text in amber that starts right below it, which has
        /// to be the description of the field in that place.
        fn marked(&self) -> Vec<String> {
            let amber = theme::palette(true).amber;
            let fields = self.outlines.iter().filter(|(color, _)| *color == amber);
            let marked: Vec<String> = fields
                .map(|(_, field)| {
                    let under = |r: &egui::Rect| (0.0..12.0).contains(&(r.top() - field.bottom())) && (r.left() - field.left()).abs() < 4.0;
                    let (text, ..) =
                        self.texts.iter().find(|(_, color, r)| *color == amber && under(r)).expect("a message under the marked field");
                    let at = |n: &egui::accesskit::Node| {
                        n.bounds().is_some_and(|b| (b.x0 as f32 - field.left()).abs() < 2.0 && (b.y0 as f32 - field.top()).abs() < 2.0)
                    };
                    let node = self.nodes.iter().find(|n| at(n) && n.description().is_some()).expect("the marked field, described");
                    assert!(node.description().is_some_and(|d| d.starts_with(text.as_str())), "{text}: {node:?}");
                    text.clone()
                })
                .collect();
            marked
        }
    }

    /// An account name typed with capitals gets small letters, and a short password a hint under it, which is no fault (YGG-288):
    /// Next goes on with it.
    #[test]
    fn a_login_gets_small_letters_and_a_short_password_a_hint() {
        let mut app = App::new();
        app.account_exists = |_| false;
        app.demo("account");
        (app.login, app.pw, app.pw2) = (String::new(), "x".into(), "x".into());
        let ctx = egui::Context::default();
        app.keyboard.to(Stop::Field(Field::Login));
        draw(&ctx, &mut app, App::account_page, vec![]);
        let page = draw(&ctx, &mut app, App::account_page, vec![egui::Event::Text("Ada".into())]);
        assert_eq!((app.login.as_str(), app.login_touched), ("ada", true));
        assert!(page.texts.iter().any(|(t, _, _)| t == SHORT_PASSWORD));
        assert_eq!(app.missing(Page::Account), None);
        app.pw = "a longer one".into();
        app.pw2 = app.pw.clone();
        let page = draw(&ctx, &mut app, App::account_page, vec![]);
        assert!(!page.texts.iter().any(|(t, _, _)| t == SHORT_PASSWORD));
    }

    /// The least size a disk needs is the OS's (YGG-286), and the Summary names the disk as the Disk page does (YGG-291).
    #[test]
    fn the_disk_is_described_alike_everywhere() {
        use crate::readers::tests::tree_after;
        let said = |page: &str, min_gb: u64| {
            let mut app = App::new();
            app.demo(page);
            app.min_bytes = min_gb << 30;
            // a stick sold as 32 GB: less than the 30 GB of Windows' that are needed, and its size says so (YGG-784)
            (app.disks[1].size, app.disks[1].big_enough) = (32_000_000_000, false);
            let mut frame = eframe::Frame::_new_kittest();
            let nodes = tree_after(3, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            nodes.iter().flat_map(|(_, n)| [n.label(), n.value(), n.description()]).flatten().map(str::to_string).collect::<Vec<_>>()
        };
        let small = said("disk", 45);
        assert!(small.iter().any(|t| t.ends_with(". Too small. At least 45 GB is needed.")), "{small:?}");
        let small = said("disk", 30);
        assert!(small.iter().any(|t| t == "Sample SSD 512GB, 29.8 GB"), "{small:?}");
        assert!(small.iter().any(|t| t.ends_with(". Too small. At least 30 GB is needed.")), "{small:?}");
        assert!(said("disk", 30).contains(&describe_disk(&demo_disks()[0])));
        let summary = said("summary", 30);
        assert!(summary.contains(&"Sample NVMe 1TB, 932 GB, partitions you chose".to_string()), "{summary:?}");
    }

    /// The Appearance page's two lists of fonts are two groups to screen readers (YGG-305), each with one card checked.
    #[test]
    fn each_list_of_fonts_is_a_group_of_its_own() {
        use crate::readers::tests::tree;
        use egui::accesskit::{NodeId, Role, Toggled};
        use yggdrasil_conf::fonts::{MONO, SANS};
        let found: Vec<_> = [&SANS[0], &SANS[1], &MONO[0], &MONO[1]]
            .map(|choice| yggdrasil_ui::fonts::Found { choice, file: Some("/nonexistent/x.ttf".into()) })
            .into();
        let nodes = tree(|ui| {
            font_page(ui, &theme::palette(true), &found, SANS[1].id, MONO[0].id);
        });
        let node = |id: &NodeId| nodes.iter().find(|(n, _)| n == id).map(|(_, n)| n).expect("a node");
        let groups: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::RadioGroup)
            .map(|(_, g)| {
                let cards = g.children().iter().map(node).filter(|n| n.role() == Role::RadioButton);
                (
                    g.label().unwrap_or_default(),
                    cards.map(|n| (n.label().unwrap_or_default(), n.toggled() == Some(Toggled::True))).collect(),
                )
            })
            .collect::<Vec<(&str, Vec<(&str, bool)>)>>();
        assert_eq!(
            groups,
            [
                ("Text", vec![(SANS[0].name, false), (SANS[1].name, true)]),
                ("Code and terminals", vec![(MONO[0].name, true), (MONO[1].name, false)])
            ]
        );
    }

    /// The message of a field is under it in the warning colour, the field outlined in the same and described by it (YGG-279):
    /// `--demo error-account-passwords-differ`, then every message the Account page and the disk's encryption can give. Two
    /// fields' faults both show; a page just opened marks nothing, and a field left empty is marked once it was left.
    #[test]
    fn what_is_wrong_with_a_field_is_under_it_in_amber_and_the_field_is_marked() {
        let account = |change: fn(&mut App)| {
            let mut app = App::new();
            app.account_exists = |_| false;
            app.demo("account");
            change(&mut app);
            let marked = draw(&egui::Context::default(), &mut app, App::account_page, vec![]).marked();
            assert_eq!(app.missing(Page::Account), marked.first().cloned(), "beside Next, the topmost of them");
            marked
        };
        let mut app = App::new();
        app.demo("error-account-passwords-differ");
        assert_eq!(app.page, Page::Account);
        assert_eq!(draw(&egui::Context::default(), &mut app, App::account_page, vec![]).marked(), [PASSWORDS_DIFFER]);
        assert_eq!(app.missing(Page::Account).as_deref(), Some(PASSWORDS_DIFFER));
        assert_eq!(account(|_| {}), [""; 0], "the demo's own account");
        let pattern = "The account name must start with a lowercase letter and can only use lowercase letters, numbers, - and _";
        let hostname = "The computer name can only use letters, numbers, and - (not at the start or end)";
        assert_eq!(account(|a| a.name = "Ada: Lovelace".into()), ["The full name can't contain : or a line break"]);
        assert_eq!(account(|a| a.login = "Ada".into()), [pattern]);
        assert_eq!(account(|a| a.login = "root".into()), ["That account name is taken by the system"]);
        assert_eq!(account(|a| a.hostname = "-pc".into()), [hostname]);
        assert_eq!(
            account(|a| a.pw = "two\nlines".into()).first().map(String::as_str),
            Some("The account's password can't contain a line break")
        );
        // a name no account name can be made from: said under the account name, which is empty
        assert_eq!(account(|a| (a.name, a.login) = ("Ада".into(), String::new())), [pattern]);
        // one field's fault does not hide another's
        assert_eq!(
            account(|a| (a.login, a.hostname, a.pw2) = ("Ada".into(), "-pc".into(), "x".into())),
            [pattern, hostname, PASSWORDS_DIFFER]
        );

        // nothing typed yet: Next says what is missing, and nothing is marked until the fields were left empty
        let empty = |a: &mut App| {
            for text in [&mut a.name, &mut a.login, &mut a.hostname, &mut a.pw, &mut a.pw2] {
                text.clear();
            }
        };
        let mut app = App::new();
        empty(&mut app);
        assert_eq!(app.missing(Page::Account).as_deref(), Some("Enter your name"));
        assert_eq!(draw(&egui::Context::default(), &mut app, App::account_page, vec![]).marked(), [""; 0]);
        app.left_fields.extend(ACCOUNT_FIELDS);
        assert_eq!(
            draw(&egui::Context::default(), &mut app, App::account_page, vec![]).marked(),
            ["Enter your name", pattern, hostname, "The account needs a password"]
        );

        // the disk's encryption password
        let disk = |pw: &str, again: &str| {
            let mut app = App::new();
            app.demo("disk-erase");
            (app.crypt_pw, app.crypt_pw2) = (pw.into(), again.into());
            let marked = draw(&egui::Context::default(), &mut app, App::disk_page, vec![]).marked();
            assert_eq!(app.missing(Page::Disk), marked.first().cloned());
            app.encrypt = false;
            assert_eq!(app.missing(Page::Disk), None, "without encryption no password is asked for");
            marked
        };
        let (short, differ) = ("The encryption password needs at least 8 characters", "The encryption passwords don't match");
        assert_eq!(disk("sample-passphrase", "sample-passphrase"), [""; 0]);
        assert_eq!(disk("short", "short"), [short]);
        assert_eq!(disk("sample-passphrase", "sample"), [differ]);
        assert_eq!(disk("short", "other"), [short, differ]);
        // the keyboard warning stays part of the description
        let mut app = App::new();
        app.demo("disk-erase");
        app.crypt_pw = "short".into();
        app.boot_loader = Loader::Grub;
        app.keymap = "de".into();
        let note = boot_layout_note(app.boot_loader, &app.keymap, &app.keymap_variant).expect("GRUB asks in the US layout");
        let drawn = draw(&egui::Context::default(), &mut app, App::disk_page, vec![]);
        let said = format!("{short}. {note}");
        assert!(drawn.nodes.iter().any(|n| n.description() == Some(said.as_str())), "{said}");
    }

    /// Tabbing through and typing (YGG-279): a field left empty is marked when it is left, not before, and what appears above a
    /// field while it is typed in does not take the keyboard away from it.
    #[test]
    fn a_field_is_marked_once_left_and_typing_goes_on_under_a_new_message() {
        let mut app = App::new();
        app.account_exists = |_| false;
        app.demo("account");
        app.hostname = String::new();
        app.pw = String::new();
        let ctx = egui::Context::default();
        let tab = || vec![key(egui::Key::Tab)];
        // Your name, Account name, Computer name
        for _ in 0..3 {
            assert_eq!(draw(&ctx, &mut app, App::account_page, tab()).marked(), [""; 0]);
        }
        // on to the password, and past it
        let hostname = "The computer name can only use letters, numbers, and - (not at the start or end)";
        assert_eq!(draw(&ctx, &mut app, App::account_page, tab()).marked(), [hostname]);
        assert_eq!(draw(&ctx, &mut app, App::account_page, tab()).marked(), [hostname, "The account needs a password"]);

        // typing the disk's password while a message appears further up the page
        let mut app = App::new();
        app.demo("disk-manual");
        app.crypt_pw = String::new();
        let ctx = egui::Context::default();
        let typed = |app: &mut App, events: Vec<egui::Event>| draw(&ctx, app, App::disk_page, events);
        let drawn = typed(&mut app, vec![]);
        let field = drawn.nodes.iter().find(|n| n.label() == Some("Encryption password")).and_then(|n| n.bounds()).expect("the field");
        let pos = egui::pos2(field.x0 as f32 + 20.0, field.y0 as f32 + 8.0);
        let click =
            |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        typed(&mut app, vec![egui::Event::PointerMoved(pos)]);
        typed(&mut app, vec![click(true)]);
        typed(&mut app, vec![click(false)]);
        typed(&mut app, vec![egui::Event::Text("o".into())]);
        app.disk_problem = Some("something about the disk".into());
        typed(&mut app, vec![]);
        typed(&mut app, vec![egui::Event::Text("n".into())]);
        assert_eq!(app.crypt_pw, "on", "the keyboard stayed in the field");
    }

    /// The Network page's form marks its fields as the Account page does (YGG-504): a refused password is said under its field,
    /// which stays open, until another is typed; a hidden network's name and its password once left empty, not when the form
    /// was just opened. What belongs to no field (a network that did not answer, a refusal with no password asked for) stays
    /// at the end of the page. A message that appears above what has the keyboard does not take it away: Tab goes on.
    #[test]
    fn a_refused_password_and_an_empty_hidden_name_are_marked_at_their_fields() {
        use yggdrasil_netjoin::join::{Request, REFUSED};
        fn refuses(r: &Request) -> Result<(), String> {
            Err(if r.password == "slow" { "“Example-5G” didn't respond in time.".into() } else { REFUSED.into() })
        }
        const REFUSED_SAID: &str = "The password wasn't accepted. Nothing was saved. Check it and try again.";
        let (no_name, no_password) = ("Enter the network's name", "Enter the network's password");
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| draw(&ctx, app, |app, ui, pal| network::page(ui, pal, &mut app.net, &mut app.keyboard), events);
        // clicked with the pointer, where it is drawn
        let click = |app: &mut App, name: &str| {
            let drawn = frame(app, vec![]);
            let at = drawn.nodes.iter().find(|n| n.label() == Some(name)).and_then(|n| n.bounds()).unwrap_or_else(|| panic!("{name}"));
            let pos = egui::pos2((at.x0 + at.x1) as f32 / 2.0, (at.y0 + at.y1) as f32 / 2.0);
            let button =
                |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for event in [egui::Event::PointerMoved(pos), button(true), button(false)] {
                frame(app, vec![event]);
            }
        };
        let at_the_end = |drawn: &Drawn| {
            let red = theme::palette(true).red;
            drawn.texts.iter().filter(|(_, color, _)| *color == red).map(|(text, ..)| text.clone()).collect::<Vec<_>>()
        };
        let wait = |app: &mut App| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while app.net.busy() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
                app.net.poll();
            }
            frame(app, vec![]);
            frame(app, vec![])
        };
        let join = |app: &mut App, r: Request| {
            app.net.join(&ctx, r);
            wait(app)
        };
        let mut app = App::new();
        app.demo("network");
        app.net.backend.join = refuses;

        // refused: at the field, which has the keyboard; gone as another password is typed
        click(&mut app, "Example-5G");
        assert_eq!(frame(&mut app, vec![]).marked(), [""; 0], "just opened");
        let drawn = join(&mut app, Request::new("Example-5G", "wrong"));
        assert_eq!(drawn.marked(), [REFUSED_SAID]);
        assert_eq!(at_the_end(&drawn), [""; 0], "said once");
        assert_eq!(frame(&mut app, vec![egui::Event::Text("n".into())]).marked(), [""; 0]);
        assert_eq!(app.net.form.as_ref().map(|f| f.password.as_str()), Some("n"), "typed in the field");
        // Enter joins with it
        frame(&mut app, vec![key(egui::Key::Enter)]);
        assert_eq!(app.net.joining.as_deref(), Some("Example-5G"));
        assert_eq!(wait(&mut app).marked(), [REFUSED_SAID]);
        // and in the empty field asks for a password, as leaving it does; the keyboard stays in it
        frame(&mut app, vec![egui::Event::Text("n".into())]);
        frame(&mut app, vec![key(egui::Key::Backspace)]);
        frame(&mut app, vec![key(egui::Key::Enter)]);
        assert_eq!((app.net.joining.clone(), frame(&mut app, vec![]).marked()), (None, vec![no_password.to_string()]));
        frame(&mut app, vec![egui::Event::Text("n".into())]);
        assert_eq!(app.net.form.as_ref().map(|f| f.password.as_str()), Some("n"));
        // no answer: not the password's fault, and the field the page emptied asks for nothing (left before with Tab)
        frame(&mut app, vec![key(egui::Key::Tab)]);
        frame(&mut app, vec![]);
        let drawn = join(&mut app, Request::new("Example-5G", "slow"));
        assert_eq!(drawn.marked(), [""; 0]);
        assert_eq!(at_the_end(&drawn), ["“Example-5G” didn't respond in time. Nothing was saved. Check it and try again."]);
        // an open network's form has no password to mark
        click(&mut app, "Example-Guest");
        let drawn = join(&mut app, Request::new("Example-Guest", ""));
        assert_eq!((drawn.marked(), at_the_end(&drawn)), (vec![], vec![REFUSED_SAID.to_string()]));

        // the hidden network's form: nothing marked until a field was left empty
        click(&mut app, "Hidden network…");
        assert_eq!(frame(&mut app, vec![]).marked(), [""; 0], "just opened");
        click(&mut app, "WPA/WPA2/WPA3 Personal");
        assert_eq!(frame(&mut app, vec![]).marked(), [""; 0], "the keyboard came back to the name");
        let tab = || vec![key(egui::Key::Tab)];
        frame(&mut app, tab());
        assert_eq!(frame(&mut app, vec![]).marked(), [no_name], "left empty");
        // over the two kinds of security to the password, and past it
        for _ in 0..3 {
            frame(&mut app, tab());
        }
        assert_eq!(frame(&mut app, vec![]).marked(), [no_name, no_password]);
        app.net.form.as_mut().unwrap().ssid = "Example-Hidden".into();
        assert_eq!(frame(&mut app, vec![]).marked(), [no_password]);
        app.net.form.as_mut().unwrap().ssid = "  ".into();
        assert_eq!(frame(&mut app, vec![]).marked(), [no_name, no_password], "spaces are no name");
        let hidden = Request { ssid: "Example-Hidden".into(), password: "wrong".into(), hidden: true, secured: true, real_address: false };
        // refused without a password (joined as an open network): nothing a password's field could say, also when it is there next
        let open = Request { password: String::new(), secured: false, ..hidden.clone() };
        app.net.form = Some(open.clone());
        assert_eq!(join(&mut app, open).marked(), [""; 0]);
        click(&mut app, "WPA/WPA2/WPA3 Personal");
        let drawn = frame(&mut app, vec![]);
        assert_eq!((drawn.marked(), at_the_end(&drawn)), (vec![], vec![REFUSED_SAID.to_string()]));
        app.net.form = Some(hidden.clone());
        assert_eq!(join(&mut app, hidden).marked(), [REFUSED_SAID]);
        // opened again, as new
        click(&mut app, "Hidden network…");
        assert_eq!(frame(&mut app, vec![]).marked(), [""; 0]);
    }

    /// In the window as it opens, the form of a refused join comes back into view with what it says of the password: the hidden
    /// network's is the last thing on the page, and the page had moved up while the form was folded away.
    #[test]
    fn a_refused_hidden_network_shows_its_reason_without_scrolling() {
        use yggdrasil_netjoin::join::{Request, REFUSED};
        let (ctx, mut frame) = (egui::Context::default(), eframe::Frame::_new_kittest());
        let mut app = App::new();
        app.demo("network-hidden");
        // not before the page was drawn without the form
        static DRAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        app.net.backend.join = |_: &Request| {
            while !DRAWN.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(REFUSED.into())
        };
        // where the reason is drawn, and what is seen of the page around it
        let mut seen = |app: &mut App| {
            let mut found = None;
            for _ in 0..40 {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 620.0)));
                let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| eframe::App::ui(app, ui, &mut frame));
                out.textures_delta.clear();
                found = out.shapes.into_iter().find_map(|s| match s.shape {
                    egui::Shape::Text(t) if t.galley.job.text.starts_with(REFUSED) => Some((s.clip_rect, t.visual_bounding_rect())),
                    _ => None,
                });
            }
            found
        };
        assert_eq!(seen(&mut app), None);
        let r = Request { ssid: "Example-Hidden".into(), password: "wrong".into(), hidden: true, secured: true, real_address: false };
        app.net.form = Some(r.clone());
        app.net.join(&egui::Context::default(), r);
        seen(&mut app);
        assert!(app.net.busy(), "drawn while it joins");
        DRAWN.store(true, std::sync::atomic::Ordering::Relaxed);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.net.busy() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.net.poll();
        }
        let (page, reason) = seen(&mut app).expect("the reason is drawn");
        assert!(page.contains_rect(reason), "the reason at {reason:?} is outside of the page's {page:?}");
    }

    #[test]
    fn a_login_from_the_full_name() {
        assert_eq!(login_from("Example User"), "example");
        assert_eq!(login_from("  Zoë-Ann X"), "zoann");
    }

    /// YGG-278: in the window as it opens, with the pointer nowhere near, a page or list with more than fits shows its scroll bar:
    /// the bar's handle is drawn, wide and strong enough to see. A page that fits has none.
    #[test]
    fn a_page_with_more_below_shows_its_scroll_bar() {
        use egui::accesskit::Role;
        // whether the page scrolls (None: that depends on this computer's lists of languages, keyboards and time zones)
        for (page, scrolls) in [
            ("welcome", None),
            ("keyboard", None),
            ("timezone", None),
            ("network-hidden", Some(true)),
            ("disk-manual", Some(true)),
            ("disk-two", Some(true)),
            ("summary-two", Some(true)),
            ("disk-manual-full", Some(true)),
            ("disk-beside-full", Some(false)),
            ("disk-beside-shrink", Some(true)),
            ("disk-beside-refused", Some(true)),
            ("disk-bitlocker", Some(true)),
            ("summary", Some(true)),
            ("summary-beside", Some(true)),
            ("account", Some(false)),
            ("browsers", Some(false)),
        ] {
            let mut app = App::new();
            app.demo(page);
            let mut frame = eframe::Frame::_new_kittest();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut last = None;
            // the bar has come in fully by then
            for _ in 0..40 {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 620.0)));
                let mut out =
                    ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| eframe::App::ui(&mut app, ui, &mut frame));
                out.textures_delta.clear();
                last = Some(out);
            }
            let out = last.unwrap();
            let nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
            let bars: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == Role::ScrollBar).filter_map(|(_, n)| n.bounds()).collect();
            assert!(scrolls.is_none_or(|s| s != bars.is_empty()), "{page}: {} scroll bars", bars.len());
            for bar in bars {
                // (a list further down the page: its bar comes into sight with it)
                if bar.y0 >= 560.0 {
                    continue;
                }
                let bar = egui::Rect::from_min_max(egui::pos2(bar.x0 as f32, bar.y0 as f32), egui::pos2(bar.x1 as f32, bar.y1 as f32));
                let seen = out.shapes.iter().any(|s| match &s.shape {
                    egui::Shape::Rect(r) => bar.expand(1.0).contains_rect(r.rect) && r.rect.width() >= 5.0 && r.fill.a() >= 128,
                    _ => false,
                });
                assert!(seen, "{page}: the scroll bar at {bar:?} is not seen");
            }
        }
    }

    /// The list of partitions has room for three of them also in the window as it opens, where the page goes on below it.
    #[test]
    fn the_list_of_partitions_shows_more_than_one() {
        let mut app = App::new();
        app.demo("disk-manual");
        let (ctx, mut frame, mut list) = (egui::Context::default(), eframe::Frame::_new_kittest(), None);
        for n in 0..6 {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 620.0)));
            let input = egui::RawInput { screen_rect, time: Some(f64::from(n)), ..Default::default() };
            let mut events = vec![];
            if n == 2 {
                // (down to the list)
                events = vec![
                    egui::Event::PointerMoved(egui::pos2(900.0, 400.0)),
                    egui::Event::MouseWheel {
                        source: egui::MouseWheelSource::Wheel,
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -320.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    },
                ];
            }
            let out = ctx.run_ui(egui::RawInput { events, ..input }, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            list = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("/dev/nvme0n1p1") => Some(s.clip_rect),
                _ => None,
            });
            out.drop_without_applying_deltas();
        }
        let list = list.expect("the first partition");
        assert!(list.height() >= 3.0 * 46.0, "{list:?}");
    }

    /// A stop from step 2 on says the disk was already changed (erased, when the whole disk was to be); step 1 only checks.
    #[test]
    fn the_failure_page_says_whether_the_disk_was_already_changed() {
        let mut app = App::new();
        app.page = Page::Installing;
        app.failed = Some("could not format the partition".into());
        for (way, step, says) in [
            (Way::Erase, 1, "Nothing on the disk was changed"),
            (Way::Erase, 2, "The disk may already have been erased. "),
            (Way::Erase, 3, "The disk was already erased. What was on it is gone"),
            (Way::Erase, 7, "The disk was already erased"),
            (Way::Beside, 1, "Nothing on the disk was changed"),
            (Way::Manual, 2, "The disk may already have been changed, and the new system isn't complete"),
            (Way::Beside, 3, "The disk was already changed, and the new system isn't complete"),
            (Way::Manual, 5, "The disk was already changed, and the new system isn't complete"),
        ] {
            app.way = way;
            app.step = (step, 10, "A step".into());
            let said = page_says(&mut app, App::installing_page);
            assert!(said.iter().any(|(_, t)| t.starts_with(says)), "{way:?} step {step}: {said:?}");
            if step >= 2 {
                assert!(!said.iter().any(|(_, t)| t.contains("Nothing on the disk was changed")), "{said:?}");
            }
        }
    }

    /// Every shape in which the install program says why it stopped, as the window shows it: a sentence of its own for a person, and a
    /// program's words apart from it. What no person could read is the step's name instead.
    #[test]
    fn why_it_stopped_is_a_sentence_and_a_programs_words_are_its_details() {
        let step = (4, 10, "Formatting the partitions".to_string());
        let at_step = "Something went wrong at step 4 of 10, “Formatting the partitions”";
        for (error, why, details) in [
            ("the disk is full", "The disk is full.", None),
            (
                "something on /dev/sda is in use (mounted). Close it first",
                "Something on /dev/sda is in use (mounted). Close it first.",
                None,
            ),
            (
                "couldn't copy the system. unsquashfs said: read_block: bad. Giving up",
                "Couldn't copy the system.",
                Some("unsquashfs said: read_block: bad. Giving up"),
            ),
            (
                "couldn't copy the system: the USB stick may be damaged. Write the ISO to the stick again. unsquashfs said: x",
                "Couldn't copy the system: the USB stick may be damaged. Write the ISO to the stick again.",
                Some("unsquashfs said: x"),
            ),
            ("mkfs.btrfs -f /dev/sda2 failed: no space", &format!("{at_step}."), Some("mkfs.btrfs -f /dev/sda2 failed: no space")),
            (
                "the new system can't start after its last checks: bootctl failed: x",
                "The new system can't start after its last checks.",
                Some("the new system can't start after its last checks: bootctl failed: x"),
            ),
            (
                "mkfs.ext4 /dev/sdb1 failed: x (on /dev/sdb; /dev/sda was changed already)",
                &format!("{at_step} (on /dev/sdb; /dev/sda was changed already)."),
                Some("mkfs.ext4 /dev/sdb1 failed: x"),
            ),
            ("unexpected: No such file or directory", &format!("{at_step}."), Some("No such file or directory")),
            (
                "the installer stopped (exit status: 1). It said: disk on fire",
                "The installer stopped (exit status: 1).",
                Some("disk on fire"),
            ),
        ] {
            assert_eq!(reason(error, &step), (why.to_string(), details.map(str::to_string)), "{error}");
        }
        assert_eq!(reason("unexpected: x", &Default::default()).0, "Something went wrong.", "before the first step");
    }

    /// The failure page has one heading and does not go on promising an install under it.
    #[test]
    fn the_failure_page_says_it_once() {
        let mut app = App::new();
        app.demo("failed");
        let said = window_says(&mut app);
        let heading = format!("Couldn't install {}", app.os);
        assert_eq!(
            said.iter().filter(|t| t.contains("Couldn't install") || t.contains("nstalling")).collect::<Vec<_>>(),
            [&heading],
            "{said:?}"
        );
        assert!(!said.iter().any(|t| t.contains("takes a few minutes") || t.contains("of 10)")), "{said:?}");
    }

    /// An install program that prints the plan it was given, passwords and all (YGG-295): none of them is in the saved log, nor one
    /// of an earlier try.
    #[test]
    fn no_password_of_the_plan_is_in_a_saved_log() {
        let argv: Vec<String> = ["sh", "-c", "tee /dev/stderr"].iter().map(|s| s.to_string()).collect();
        let mut app = App::new();
        app.demo("summary");
        app.demo = false;
        let first = "an \"earlier\" disk password".to_string();
        app.encrypt = true;
        let mut typed = vec![];
        for disk in [first, "the-disk-9f3k".to_string()] {
            app.crypt_pw = disk.clone();
            app.pw = format!("ключ for {disk}");
            typed.extend([app.pw.clone(), disk]);
            app.remember_passwords();
            let (tx, _rx) = channel();
            run_install(&argv, &format!("{}\n", app.plan()), None, &tx, &app.install_log, &|_| {});
        }
        assert!(app.install_log.lock().unwrap().text().contains("the-disk-9f3k"), "the stand-in printed the plan");
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-password-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.save_log = Some(LogSave::new(vec![]));
        app.start_saving(folder_place(&dir), &egui::Context::default());
        let saved = app.save_log.as_mut().and_then(|s| s.saving.take()).unwrap().recv_timeout(std::time::Duration::from_secs(10));
        let text = std::fs::read_to_string(saved.unwrap().unwrap().path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        for password in &typed {
            let json = serde_json::Value::from(password.as_str()).to_string();
            assert!(!text.contains(password) && !text.contains(json.trim_matches('"')), "{password} in {text}");
        }
        assert!(text.contains("\"encrypt_password\":\"(password)\""), "{text}");
        assert!(text.contains("\"hostname\""), "the rest of what it said is there: {text}");
    }

    fn folder_place(dir: &std::path::Path) -> install_log::Place {
        install_log::Place { name: "Folder".into(), dir: Some(dir.into()), removable: true, device: "/dev/none".into(), size: 0 }
    }

    /// The disk part draws the window once a second at most while it only says how far it is; a step, a failure and the end are
    /// shown at once.
    #[test]
    fn how_far_the_install_is_draws_the_window_once_a_second() {
        let script = "cat >/dev/null; echo 'STEP 1 10 0 Copying the system'; for i in 1 2 3 4 5; do echo \"INFO copied $i%\"; \
            echo \"PROGRESS 8 $i.5 fetching\"; echo \"UPDATES $i 9 100 900\"; done; echo 'UPDATES READY'; echo DONE";
        let argv: Vec<String> = ["sh", "-c", script].iter().map(|s| s.to_string()).collect();
        let ((tx, rx), woken) = (channel(), std::cell::RefCell::new(vec![]));
        run_install(&argv, "", None, &tx, &Default::default(), &|after| woken.borrow_mut().push(after.as_secs()));
        assert_eq!(rx.try_iter().count(), 19, "every line is taken in");
        // the step; how far it is, 15 times; the updates are in; done; ended
        assert_eq!(woken.into_inner(), [vec![0], vec![1; 15], vec![0; 3]].concat());
    }

    /// The install program panics where nothing catches it (YGG-264): a stand-in for it (a shell reading the plan, saying a
    /// step, writing a panic on standard error, exit 101) is run as the window runs the real one. The failure page shows the
    /// panic's message and offers "Save the log"; the saved file holds standard output, standard error and the window's own
    /// lines, and not the password the plan carried; a second save does not overwrite the first.
    #[test]
    fn a_panic_is_shown_and_the_log_with_standard_error_can_be_saved() {
        use egui::accesskit::Role;
        let script = "cat >/dev/null; echo 'STEP 1 10 0 Checking your computer'; echo 'INFO about to fail'; printf \"thread 'main' \
                      panicked at src/install.rs:120:9:\\nindex out of bounds: the len is 0 but the index is 0\\nnote: run with \
                      \\`RUST_BACKTRACE=1\\` environment variable to display a backtrace\\n\" >&2; exit 101";
        let argv: Vec<String> = ["sh", "-c", script].iter().map(|s| s.to_string()).collect();
        let mut app = App::new();
        app.pw = "sample-password-9f3k".into();
        app.page = Page::Installing;
        let plan = format!("{}\n", app.plan());
        assert!(plan.contains(&app.pw), "the plan carries the password");
        let (tx, rx) = channel();
        run_install(&argv, &plan, None, &tx, &app.install_log, &|_| {});
        app.reports = Some(rx);
        app.poll();
        let why =
            "the installer stopped unexpectedly. It said: index out of bounds: the len is 0 but the index is 0 (src/install.rs:120:9)";
        assert_eq!(app.failed.as_deref(), Some(why));
        assert_eq!(app.step, (1, 10, "Checking your computer".into()));
        let said = page_says(&mut app, App::installing_page);
        let at = said.iter().position(|(_, t)| *t == format!("Couldn't install {}", app.os)).expect("the failure is shown");
        assert_eq!(said[at + 1].1, "The installer stopped unexpectedly.", "{said:?}");
        assert_eq!(said[at + 2].1, format!("Details: {}", why.split_once("It said: ").unwrap().1), "{said:?}");
        assert!(said.contains(&(Role::Button, "Save the log".into())), "{said:?}");
        // it stopped in step 1: nothing on the disk was touched
        assert!(said.iter().any(|(_, t)| t.starts_with("Nothing on the disk was changed")), "{said:?}");
        let text = app.install_log.lock().unwrap().text();
        for line in [
            "installer: yggdrasil-installer ",
            "installer: started sh -c ",
            "STEP 1 10 0 Checking your computer\n",
            "INFO about to fail\n",
            "stderr: thread 'main' panicked at src/install.rs:120:9:\n",
            "stderr: index out of bounds: the len is 0 but the index is 0\n",
            "installer: the install program ended (exit status: 101)\n",
            &format!("installer: {why}\n"),
        ] {
            assert!(text.contains(line), "{line:?} in {text}");
        }
        assert!(!text.contains(&app.pw), "{text}");
        // saved where the person chose, twice
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.save_log = Some(LogSave::new(vec![]));
        let ctx = egui::Context::default();
        for name in ["installer.log", "installer-2.log"] {
            app.start_saving(folder_place(&dir), &ctx);
            let r = app.save_log.as_mut().and_then(|s| s.saving.take()).unwrap().recv_timeout(std::time::Duration::from_secs(10));
            assert_eq!(r, Ok(Ok(install_log::Saved { path: dir.join(name), closed: false })));
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
            app.save_log.as_mut().unwrap().saved = r.unwrap().into();
        }
        let said = page_says(&mut app, App::installing_page);
        assert!(said.iter().any(|(_, t)| *t == format!("Saved as {}", dir.join("installer-2.log").display())), "{said:?}");
        // a drive that is plugged in while the list is open is offered before the home folder, until it is open and listed as that
        let stick =
            install_log::Place { name: "STICK".into(), dir: None, removable: true, device: "/dev/sdx1".into(), size: 32_000_000_000 };
        let s = app.save_log.as_mut().unwrap();
        s.places = vec![install_log::Place { removable: false, name: "Home folder".into(), ..folder_place(&dir) }];
        // (what the looks find, here only once it is `plugged_in`)
        let plugged_in = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (there, seen, home) = (plugged_in.clone(), stick.clone(), s.places.clone());
        let look = move || [home.clone(), if there.load(std::sync::atomic::Ordering::SeqCst) { vec![seen.clone()] } else { vec![] }];
        let often = std::time::Duration::from_millis(5);
        s.looks = Some(watching::Watching::start(&ctx, (often, often), None, look, |a, b| a == b));
        let hint = |said: &[(Role, String)]| said.iter().any(|(_, t)| t.contains("plug the drive in"));
        assert!(hint(&page_says(&mut app, App::installing_page)));
        plugged_in.store(true, std::sync::atomic::Ordering::SeqCst);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !page_says(&mut app, App::installing_page).iter().any(|(_, t)| t == "STICK") {
            assert!(std::time::Instant::now() < until, "waited 10 s for the drive");
            std::thread::sleep(often);
        }
        app.save_log.as_mut().unwrap().saved = Some(Ok(install_log::Saved { path: dir.join("installer.log"), closed: true }));
        let said = page_says(&mut app, App::installing_page);
        let at = |name: &str| said.iter().position(|(r, t)| *r == Role::Button && t == name);
        assert!(at("STICK").is_some() && at("STICK") < at("Home folder") && !hint(&said), "{said:?}");
        assert!(said.iter().any(|(_, t)| t == "Saved to the drive as installer.log. You can remove the drive."), "{said:?}");
        let s = app.save_log.as_mut().unwrap();
        s.places.insert(0, install_log::Place { dir: Some("/run/media/live/STICK".into()), ..stick });
        assert_eq!(s.listed().map(|p| p.dir.is_some()).collect::<Vec<_>>(), [true, true]);
        std::fs::remove_dir_all(&dir).unwrap();
        // pkexec refusing, and a program that says nothing at all
        let status =
            |code: i32| -> std::io::Result<std::process::ExitStatus> { Ok(std::os::unix::process::ExitStatusExt::from_raw(code << 8)) };
        assert_eq!(
            stopped_why(&status(126), &["Error executing command as another user: Not authorized".into()]),
            "administrator permission wasn't given"
        );
        assert_eq!(
            stopped_why(&status(1), &["".into(), "  disk on fire  ".into(), "".into()]),
            "the installer stopped (exit status: 1). It said: disk on fire"
        );
        assert_eq!(stopped_why(&status(1), &[]), "the installer stopped and didn't say why (exit status: 1)");
        // a program that cannot be started
        let (tx, rx) = channel();
        run_install(&["/nonexistent/install-program".to_string()], "", None, &tx, &app.install_log, &|_| {});
        assert!(matches!(rx.try_recv(), Ok(Report::Error(e)) if e.starts_with("the installer couldn't start. The system said: ")));
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    /// One frame as eframe runs it, for what closing the window involves: `App::logic` (the install program's reports, a
    /// close asked for), then the close question as `App::ui` shows it; `close`: the window was asked to close in this frame.
    /// What a screen reader finds (each node's text), the focused node's label, and the commands the window gave.
    fn close_frame(
        ctx: &egui::Context,
        app: &mut App,
        close: bool,
        events: Vec<egui::Event>,
    ) -> (Vec<String>, Option<String>, Vec<egui::ViewportCommand>) {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 620.0))),
            events,
            ..Default::default()
        };
        if close {
            input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        }
        let pal = theme::palette(true);
        let mut frame = eframe::Frame::_new_kittest();
        let mut out = ctx.run_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            if app.close_ask.is_some() {
                app.close_question(ui.ctx(), &pal);
            }
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("AccessKit is on");
        let says = tree.nodes.iter().filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string)).collect();
        let focus = tree.nodes.iter().find(|(id, _)| *id == tree.focus).and_then(|(_, n)| n.label().map(str::to_string));
        (says, focus, out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default())
    }

    /// Frames until `done` (the install program's reports come from another thread), at most 10 s.
    fn frames_until(ctx: &egui::Context, app: &mut App, done: impl Fn(&App) -> bool) -> Vec<egui::ViewportCommand> {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut commands = vec![];
        while !done(app) {
            assert!(std::time::Instant::now() < until, "waited 10 s");
            std::thread::sleep(std::time::Duration::from_millis(10));
            commands.extend(close_frame(ctx, app, false, vec![]).2);
        }
        commands.extend(close_frame(ctx, app, false, vec![]).2);
        commands
    }

    /// YGG-268: the window closed during the disk part. A stand-in for the install program (a shell that reads the first part
    /// of the plan, says steps 1 and 2, then waits for the rest, and stops as the real one does when its standard input
    /// closes first) is run as the window runs the real one. The close is held back and asked about: what is happening, that
    /// stopping leaves the disk half-written, Keep installing first for Tab. Keep installing leaves everything running; Stop
    /// and close closes the program's standard input, it stops, and only once it has ended does the window close.
    #[test]
    fn closing_during_the_disk_part_asks_and_stops_the_install_program_first() {
        let script = "read first; echo 'STEP 1 10 0 Checking your computer'; echo 'STEP 2 10 5 Preparing the disk'; if read rest; then \
                      echo 'DONE 9'; else echo 'ERROR stopped before step 3 (encrypting) because the installer was closed before it got \
                      the rest of your choices'; sleep 0.2; exit 1; fi";
        let argv: Vec<String> = ["sh", "-c", script].iter().map(|s| s.to_string()).collect();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = App::new();
        app.demo("account");
        // the disk part as start_disk_phase starts it
        let held = Arc::new(Mutex::new(None));
        let (tx, rx) = channel();
        app.reports = Some(rx);
        app.running = true;
        app.started = true;
        app.rest_to = Some(held.clone());
        let log = app.install_log.clone();
        let program = std::thread::spawn(move || run_install(&argv, "{\"stage\": \"disk\"}\n", Some(&held), &tx, &log, &|_| {}));
        frames_until(&ctx, &mut app, |a| a.step.0 == 2);
        // closed: held back, and asked
        let (_, _, commands) = close_frame(&ctx, &mut app, true, vec![]);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose), "{commands:?}");
        assert_eq!(app.close_ask, Some(CloseAsk::Ask));
        let (says, _, _) = close_frame(&ctx, &mut app, false, vec![]);
        let (says2, _, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert_eq!(says, says2);
        assert!(says.iter().any(|t| t == "Stop installing?"), "{says:?}");
        let doing = format!("Installing {} on Sample NVMe 1TB (932 GB): preparing the disk (step 2 of 10).", app.os);
        assert!(says.iter().any(|t| t.starts_with(&doing) && t.contains("half-written")), "what stopping does: {says:?}");
        assert!(says.contains(&"Keep installing".to_string()) && says.contains(&"Stop and close".to_string()));
        // Keep installing comes first for Tab, and keeps installing
        close_frame(&ctx, &mut app, false, vec![key(egui::Key::Tab)]);
        let (_, focus, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert_eq!(focus.as_deref(), Some("Keep installing"));
        close_frame(&ctx, &mut app, false, vec![key(egui::Key::Enter)]);
        assert_eq!(app.close_ask, None);
        assert!(app.running && app.can_stop(), "still installing");
        // closed again: Tab on to Stop and close
        close_frame(&ctx, &mut app, true, vec![]);
        assert_eq!(app.close_ask, Some(CloseAsk::Ask));
        let mut focus = None;
        for _ in 0..3 {
            close_frame(&ctx, &mut app, false, vec![key(egui::Key::Tab)]);
            focus = close_frame(&ctx, &mut app, false, vec![]).1;
            if focus.as_deref() == Some("Stop and close") {
                break;
            }
        }
        assert_eq!(focus.as_deref(), Some("Stop and close"));
        let (_, _, commands) = close_frame(&ctx, &mut app, false, vec![key(egui::Key::Enter)]);
        assert_eq!(app.close_ask, Some(CloseAsk::Stopping));
        assert!(!commands.contains(&egui::ViewportCommand::Close), "not before the program has ended");
        let (says, _, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert!(says.iter().any(|t| t == "Stopping installation"), "{says:?}");
        // a close meanwhile is held back too
        let (_, _, commands) = close_frame(&ctx, &mut app, true, vec![]);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        // the program stops (its standard input closed), says why, and ends: then the window closes
        let commands = frames_until(&ctx, &mut app, |a| !a.running);
        program.join().unwrap();
        assert!(commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
        assert_eq!(
            app.failed.as_deref(),
            Some("stopped before step 3 (encrypting) because the installer was closed before it got the rest of your choices")
        );
        let (_, _, commands) = close_frame(&ctx, &mut app, true, vec![]);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose), "closes");
        assert!(app.install_log.lock().unwrap().text().contains("installer: the window was closed during the install"));
    }

    /// Once Install sent the rest of the plan, the install program can no longer be told to stop: closing the window says so,
    /// and the window stays. With no install program running, it closes at once; after a failure, once the program has ended.
    #[test]
    fn closing_after_install_was_clicked_says_it_cannot_be_stopped() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = App::new();
        app.demo("account");
        let (_, _, commands) = close_frame(&ctx, &mut app, true, vec![]);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose), "nothing running: closes");
        app.page = Page::Installing;
        app.running = true;
        app.step = (8, 10, "Setting up your account and apps".into());
        let (_, _, commands) = close_frame(&ctx, &mut app, true, vec![]);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.close_ask, Some(CloseAsk::CannotStop));
        let (says, _, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert!(says.iter().any(|t| t == "Installation can't be stopped now"), "{says:?}");
        assert!(says.iter().any(|t| t.contains("setting up your account and apps (step 8 of 10)") && t.contains("stays open")));
        assert!(!says.contains(&"Stop and close".to_string()));
        close_frame(&ctx, &mut app, false, vec![key(egui::Key::Tab)]);
        close_frame(&ctx, &mut app, false, vec![key(egui::Key::Enter)]);
        assert_eq!(app.close_ask, None);
        assert!(app.running);
        // stopped by a failure, still unmounting: no question, it closes once the program has ended
        app.failed = Some("copying the system failed".into());
        close_frame(&ctx, &mut app, true, vec![]);
        assert_eq!(app.close_ask, Some(CloseAsk::Stopping));
        app.running = false;
        let (_, _, commands) = close_frame(&ctx, &mut app, false, vec![]);
        assert!(commands.contains(&egui::ViewportCommand::Close));
    }

    /// The second installer window (YGG-268): it says the installer is already open; Show it brings the first one to the
    /// front by its process id and closes this one, or says it could not; Close closes it.
    #[test]
    fn a_second_installer_window_offers_the_first_one() {
        let pal = theme::palette(true);
        // each window its own context (the focus is remembered in it)
        let frame = |ctx: &egui::Context, w: &mut AlreadyRunning, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| w.show(ui, &pal));
            out.textures_delta.clear();
            let tree = out.platform_output.accesskit_update.expect("AccessKit is on");
            let says: Vec<String> = tree.nodes.iter().filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string)).collect();
            (says, out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default())
        };
        for (pid, shown) in [(Some(4321), true), (Some(77), false), (None, false)] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut w = AlreadyRunning { pid, raise: |pid| pid == 4321, not_found: false, keyboard: Keyboard::opened() };
            let (says, _) = frame(&ctx, &mut w, vec![]);
            assert!(says.contains(&"The installer is already open".to_string()), "{says:?}");
            assert!(says.iter().any(|t| t.contains("The other window may be in the middle of an installation")));
            let (_, commands) = frame(&ctx, &mut w, vec![key(egui::Key::Enter)]);
            assert_eq!(commands.contains(&egui::ViewportCommand::Close), shown, "{pid:?}");
            let (says, _) = frame(&ctx, &mut w, vec![]);
            assert_eq!(says.iter().any(|t| t.contains("Couldn't bring it to the front")), !shown, "{pid:?}");
        }
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut w = AlreadyRunning { pid: Some(1), raise: |_| unreachable!(), not_found: false, keyboard: Keyboard::opened() };
        frame(&ctx, &mut w, vec![]);
        frame(&ctx, &mut w, vec![key(egui::Key::Tab)]);
        let (_, commands) = frame(&ctx, &mut w, vec![key(egui::Key::Enter)]);
        assert!(commands.contains(&egui::ViewportCommand::Close), "Close");
    }

    /// YGG-276: what the OS's program says of the graphics chips stands on the Summary, its note in full; without such a program,
    /// or when it fails, there is no Graphics line, and the log says why.
    #[test]
    fn the_summary_names_the_graphics_chips_and_their_drivers() {
        let asked = |script: &str| {
            let mut app = App::new();
            app.demo("summary");
            app.ask_graphics(&egui::Context::default(), vec!["/bin/sh".into(), "-c".into(), script.into()]);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !app.install_log.lock().unwrap().text().contains("installer: graphics: ")
                && !app.install_log.lock().unwrap().text().contains("drivers are not known")
            {
                assert!(std::time::Instant::now() < until, "the program ended");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let log = app.install_log.lock().unwrap().text();
            (window_says(&mut app), log)
        };
        let (says, log) = asked("echo 'Intel, driver Mesa'; echo 'NVIDIA, no driver'; echo 'NOTE: This card is too old.'");
        for words in ["Graphics", "Intel, driver Mesa\nNVIDIA, no driver", "This card is too old."] {
            assert!(says.iter().any(|s| s == words), "{words:?} in {says:?}");
        }
        assert!(log.contains("installer: graphics: Intel, driver Mesa; NVIDIA, no driver; This card is too old.\n"), "{log}");
        let (says, log) = asked("echo 'AMD, driver Mesa'; exit 1");
        assert!(!says.iter().any(|s| s == "Graphics"), "{says:?}");
        assert!(log.contains("drivers are not known (/bin/sh -c "), "{log}");
    }

    /// YGG-294: the check of the medium failing (a stand-in that writes on standard error and exits 1, run as the window runs
    /// the real one): what it wrote is in the install's log, and the Summary says why the stick was not checked.
    #[test]
    fn a_failed_check_of_the_medium_keeps_standard_error_and_says_why() {
        let mut app = App::new();
        app.demo("summary");
        let argv: Vec<String> =
            ["sh", "-c", "echo 'INFO reading'; echo 'cannot read /run/archiso/bootmnt: Input/output error' >&2; exit 1"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        app.run_medium_check(&argv);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.medium_problem.lock().unwrap().is_none() {
            assert!(std::time::Instant::now() < until, "the check ended");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let why = "the installer stopped (exit status: 1). It said: cannot read /run/archiso/bootmnt: Input/output error";
        assert_eq!(app.medium_problem.lock().unwrap().as_deref(), Some(why));
        let text = app.install_log.lock().unwrap().text();
        for line in [
            "installer: started sh -c ",
            "check-medium: INFO reading\n",
            "check-medium stderr: cannot read /run/archiso/bootmnt: Input/output error\n",
            &format!("installer: the check of the medium failed: {why}\n"),
        ] {
            assert!(text.contains(line), "{line:?} in {text}");
        }
        let says = window_says(&mut app);
        assert!(says.contains(&medium_problem_line(why)), "{says:?}");
        assert!(
            medium_problem_line(why).starts_with("Couldn't check the USB stick. The installer stopped (exit status: 1). "),
            "no details: the log has them"
        );
        // its own ERROR line is the reason when it says one
        let mut app = App::new();
        app.run_medium_check(&["sh".into(), "-c".into(), "echo 'ERROR the check needs administrator permission'; exit 1".into()]);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.medium_problem.lock().unwrap().is_none() {
            assert!(std::time::Instant::now() < until, "the check ended");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(app.medium_problem.lock().unwrap().as_deref(), Some("the check needs administrator permission"));
        // one that ends well says nothing
        let mut app = App::new();
        app.run_medium_check(&["sh".into(), "-c".into(), "echo 'MEDIUM good'".into()]);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.install_log.lock().unwrap().text().contains("installer: check-medium ended") {
            assert!(std::time::Instant::now() < until, "the check ended");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*app.medium_problem.lock().unwrap(), None);
    }

    /// YGG-302: the stopping note when the install program does not end. A stand-in that says two steps and then ignores its
    /// standard input closing is told to stop: the note shows with no way out at first; after the wait (shortened here) it says
    /// what is left on the disk and offers Close anyway, which a keyboard reaches; that closes the window with the program
    /// still running, and a close is no longer held back.
    #[test]
    fn a_stop_that_hangs_can_be_closed_anyway_after_a_while() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-hang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let release = dir.join("release");
        let script = format!(
            "read first; echo 'STEP 1 10 0 Checking your computer'; echo 'STEP 5 10 9 Copying the system'; while [ ! -e '{}' ]; do \
             sleep 0.05; done",
            release.display()
        );
        let argv: Vec<String> = ["sh", "-c", &script].iter().map(|s| s.to_string()).collect();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = App::new();
        app.demo("account");
        app.stop_patience = std::time::Duration::from_millis(300);
        let held = Arc::new(Mutex::new(None));
        let (tx, rx) = channel();
        app.reports = Some(rx);
        app.running = true;
        app.started = true;
        app.rest_to = Some(held.clone());
        let log = app.install_log.clone();
        let program = std::thread::spawn(move || run_install(&argv, "{\"stage\": \"disk\"}\n", Some(&held), &tx, &log, &|_| {}));
        frames_until(&ctx, &mut app, |a| a.step.0 == 5);
        close_frame(&ctx, &mut app, true, vec![]);
        assert_eq!(app.close_ask, Some(CloseAsk::Ask));
        app.stop_install();
        let (says, _, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert!(says.iter().any(|t| t == "Stopping installation"), "{says:?}");
        assert!(!says.contains(&"Close anyway".to_string()), "not at once: {says:?}");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (says, _, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert!(says.contains(&"Close anyway".to_string()), "{says:?}");
        let body = says.iter().find(|t| t.contains("hasn't stopped after")).expect("why it offers to close");
        assert!(body.contains("The disk is left half-written (it was erased"), "{body}");
        assert!(body.contains("Restart your computer before you install again"), "{body}");
        assert!(app.running, "the program still runs");
        close_frame(&ctx, &mut app, false, vec![key(egui::Key::Tab)]);
        let (_, focus, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert_eq!(focus.as_deref(), Some("Close anyway"));
        let (_, _, commands) = close_frame(&ctx, &mut app, false, vec![key(egui::Key::Enter)]);
        assert!(commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
        let (_, _, commands) = close_frame(&ctx, &mut app, true, vec![]);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose), "the close goes through");
        assert!(app
            .install_log
            .lock()
            .unwrap()
            .text()
            .contains("installer: the install program had not ended: the window was closed anyway"));
        std::fs::write(&release, "").unwrap();
        program.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        // in step 1 nothing on the disk was changed yet
        let mut app = App::new();
        app.demo("account");
        app.stop_patience = std::time::Duration::ZERO;
        app.running = true;
        app.step = (1, 10, "Checking your computer".into());
        app.close_ask = Some(CloseAsk::Stopping);
        let (says, _, _) = close_frame(&ctx, &mut app, false, vec![]);
        assert!(says.iter().any(|t| t.contains("Nothing on the disk has been changed yet")), "{says:?}");
    }

    /// YGG-299: an install program still running without a window (its window was killed): a new installer says so instead of
    /// starting, with its process id; Refresh finds it still there, or ended; Close closes.
    #[test]
    fn an_install_still_running_is_said_instead_of_starting() {
        let pal = theme::palette(true);
        let frame = |ctx: &egui::Context, w: &mut StillInstalling, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| w.show(ui, &pal));
            out.textures_delta.clear();
            let tree = out.platform_output.accesskit_update.expect("AccessKit is on");
            let says: Vec<String> = tree.nodes.iter().filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string)).collect();
            (says, out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default())
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut w = StillInstalling { pid: Some(4242), look: || Some(Some(4243)), ended: false, keyboard: Keyboard::opened() };
        let (says, _) = frame(&ctx, &mut w, vec![]);
        assert!(says.contains(&"An installation is still running".to_string()), "{says:?}");
        assert!(says.iter().any(|t| t.contains("still working on the disk (process 4242)") && t.contains("Wait until it's finished")));
        frame(&ctx, &mut w, vec![key(egui::Key::Enter)]);
        let (says, _) = frame(&ctx, &mut w, vec![]);
        assert!(says.iter().any(|t| t.contains("(process 4243)")), "looked again: {says:?}");
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut w = StillInstalling { pid: None, look: || None, ended: false, keyboard: Keyboard::opened() };
        frame(&ctx, &mut w, vec![]);
        frame(&ctx, &mut w, vec![key(egui::Key::Enter)]);
        let (says, _) = frame(&ctx, &mut w, vec![]);
        assert!(says.iter().any(|t| t.starts_with("It isn't running anymore")), "{says:?}");
        assert!(!says.contains(&"Refresh".to_string()));
        let (_, commands) = frame(&ctx, &mut w, vec![key(egui::Key::Enter)]);
        assert!(commands.contains(&egui::ViewportCommand::Close), "Close");
        // the lock as the install program holds it, read as the window reads it
        let path = std::env::temp_dir().join(format!("yggdrasil-installer-install-lock-{}", std::process::id()));
        let path = path.to_string_lossy().into_owned();
        let _ = std::fs::remove_file(&path);
        let held = install_system::lock::take(&path).unwrap();
        assert_eq!(install_system::lock::holder(&path), Some(Some(std::process::id())));
        drop(held);
        assert_eq!(install_system::lock::holder(&path), None);
        std::fs::remove_file(&path).unwrap();
    }

    /// The Summary with a stand-in for the install program that writes what it gets into `file`, and what it says.
    fn summary_with_a_program(file: &std::path::Path) -> (App, Sender<Report>, std::process::Child) {
        let mut app = App::new();
        app.demo("summary");
        app.demo = false;
        let out = std::fs::File::create(file).unwrap();
        let mut program = Command::new("cat").stdin(Stdio::piped()).stdout(out).spawn().unwrap();
        app.rest_to = Some(Arc::new(Mutex::new(program.stdin.take())));
        let (tx, rx) = channel();
        app.reports = Some(rx);
        (app, tx, program)
    }

    /// LAB-230: with updates still on their way the Install click asks. Waiting holds the rest of the plan back until they are
    /// ready or cannot be had; a failure leaves nothing sent (the two other answers: keyboard.rs). With nothing missing (they
    /// are ready, there are none, an OS that does not ask for them) it installs at once.
    #[test]
    fn the_install_click_waits_for_updates_only_when_it_is_asked_to() {
        let file = std::env::temp_dir().join(format!("yggdrasil-installer-updates-test-{}", std::process::id()));
        let missing = "UPDATES 46 80 310000000 744000000";
        let (wait, now) = ("Wait for updates", "Install now and update later");
        for (before, then, sent, done) in [
            (vec![], None, true, None),
            (vec![missing, "UPDATES READY"], None, true, None),
            (vec!["UPDATES OFF the connection is metered"], None, true, Some("the connection is metered")),
            // they are in already, and a browser chosen since is not: the install fetches it
            (vec!["UPDATES READY", "UPDATES INSTALLED", "UPDATES 1 3 20000000 90000000"], None, true, None),
            (vec!["UPDATES INSTALLED", "UPDATES OFF they couldn't be installed: the disk is full"], None, true, Some("the disk is full")),
            (vec![missing], Some((wait, "UPDATES INSTALLED")), true, None),
            (vec![missing], Some((wait, "UPDATES READY")), true, None),
            (vec![missing], Some((wait, "UPDATES OFF a package could not be fetched")), true, Some("could not be fetched")),
            (vec![missing], Some((wait, "UPDATES 50 80 350000000 744000000")), false, None),
            (vec![missing], Some((wait, "ERROR the disk is full")), false, None),
            (vec![missing], Some(("", "UPDATES READY")), true, None),
        ] {
            let (mut app, tx, mut program) = summary_with_a_program(&file);
            let say = |app: &mut App, line: &str| {
                tx.send(parse_report(line).unwrap()).unwrap();
                app.poll();
            };
            before.iter().for_each(|l| say(&mut app, l));
            app.install_clicked();
            let what = format!("{before:?}, {then:?}");
            if let Some((answer, line)) = then {
                let says = window_says(&mut app);
                assert!(
                    says.iter().any(|t| t == "Wait for updates?") && says.iter().any(|t| t.contains("414 MB left to download")),
                    "{says:?}"
                );
                assert_eq!(app.page, Page::Summary, "{what}");
                if answer == wait {
                    app.updates.ask = Some(updates::Ask::Waiting);
                    let says = window_says(&mut app);
                    assert!(says.iter().any(|t| t == "Waiting for updates") && says.iter().any(|t| t == now), "{says:?}");
                }
                say(&mut app, line);
                window_says(&mut app);
            }
            assert_eq!(app.page == Page::Installing && app.failed.is_none(), sent, "{what}");
            assert_eq!(app.can_stop(), !sent, "{what}");
            assert_eq!(app.updates.ask.is_some(), !sent && app.failed.is_none(), "{what}");
            say(&mut app, "DONE 1");
            if sent {
                let says = window_says(&mut app).join("\n");
                assert_eq!(done.is_some(), says.contains("install them after you restart"), "{what}: {says}");
                assert!(done.is_none_or(|d| says.contains(d)), "{what}: {says}");
            }
            app.rest_to = None;
            program.wait().unwrap();
            let got = std::fs::read_to_string(&file).unwrap();
            // the choices for the download, with nothing else of the person's, and last the whole plan
            let (choices, plan): (Vec<_>, Vec<_>) = got.lines().partition(|l| l.contains(r#""stage":"choices""#));
            assert_eq!((choices.len(), plan.len()), (usize::from(then.is_some()), usize::from(sent)), "{what}: {got}");
            assert!(choices.iter().all(|l| l.contains(r#""browsers":["vivaldi"]"#) && !l.contains("password")), "{got}");
        }
        std::fs::remove_file(&file).unwrap();
    }

    /// Getting ready (`--prefetch`) stops while the install program fetches the choices with the updates, and only then: without
    /// updates it goes on as before.
    #[test]
    fn getting_ready_stops_while_the_updates_are_fetched() {
        let file = std::env::temp_dir().join(format!("yggdrasil-installer-prefetch-test-{}", std::process::id()));
        for (line, goes_on) in [("UPDATES 0 0 0 0", false), ("UPDATES READY", false), ("UPDATES OFF the connection is metered", true)] {
            let (mut app, tx, mut program) = summary_with_a_program(&file);
            app.net.backend.adapters = wired_no_wifi;
            app.net.snap = Some(wired_no_wifi());
            let command = Some(vec!["stand-in".to_string()]);
            app.prefetch = prefetch::Prefetch::new(command, |_, _, _| Err("not in this test".into()), Arc::default());
            let (_says, lines) = channel();
            app.prefetch.running = Some(prefetch::Running { choices: app.choices(), stdin: Some(Box::new(std::io::sink())), lines });
            window_says(&mut app);
            let running = |app: &App| app.prefetch.running.as_ref().is_some_and(|r| r.stdin.is_some());
            assert!(running(&app), "nothing said of updates yet");
            tx.send(parse_report(line).unwrap()).unwrap();
            app.poll();
            window_says(&mut app);
            assert_eq!(running(&app), goes_on, "{line}");
            // and the Summary has one line about the downloads, not two that contradict each other
            app.prefetch.status = prefetch::Status::NotDone("a package could not be downloaded".into());
            assert_eq!(window_says(&mut app).iter().any(|t| t.contains("a package could not be downloaded")), goes_on, "{line}");
            app.rest_to = None;
            program.wait().unwrap();
        }
        std::fs::remove_file(&file).unwrap();
    }

    /// YGG-349: Install sends the rest of the plan to the program the Disk page started; with none to send it to (it already
    /// ended), the failure page says so and nothing new is started. Back after a failure always returns to the Disk page.
    #[test]
    fn install_only_finishes_the_disk_part_and_back_returns_to_the_disk_page() {
        let mut app = App::new();
        app.demo("summary");
        app.demo = false;
        app.command = Some(vec!["/nonexistent/install-program".into()]);
        app.rest_to = Some(Arc::new(Mutex::new(None)));
        app.start_install();
        assert_eq!(app.page, Page::Installing);
        assert_eq!(app.failed.as_deref(), Some("the installer stopped before it got the rest of your choices"));
        assert!(app.reports.is_none() && !app.running, "no install program started");
        let says = window_says(&mut app);
        assert!(says.contains(&"Back".to_string()), "{says:?}");
        // Back: to the Disk page, the disk part to be started again from its confirmation
        app.back_after_failure();
        assert_eq!(app.page, Page::Disk);
        assert!(!app.started && !app.ready && app.rest_to.is_none() && app.failed.is_none());
        assert_eq!(app.prev_page(Page::Account), Some(Page::Disk), "the way back to the Disk page is open again");
    }

    /// YGG-310: a layout across two disks, / on one and /home beside Windows on the other: the install program takes the plan, and the
    /// question names both disks with what is done to each, before anything is changed.
    #[test]
    fn partitions_chosen_on_two_disks_are_installed_and_told() {
        for loader in [Loader::Grub, Loader::SystemdBoot] {
            let mut app = App::new();
            app.boot_loader = loader;
            app.demo("disk-two-ask");
            assert_eq!(app.missing(Page::Disk), None);
            let plan = checked_plan(&app);
            assert_eq!(app.plan()["disk"], "/dev/sda", "the disk of /, not the first of the list");
            assert_eq!(app.plan()["more_disks"][0]["disk"], "/dev/nvme0n1");
            let read: Vec<_> = app.disks_used().into_iter().map(as_root_reads).collect();
            assert_eq!(install_system::install::manual_fits(&plan, &read, loader).unwrap(), None);
            let asked = window_says(&mut app);
            let has = |words: &str| asked.iter().any(|t| t.contains(words));
            for words in [
                &format!("Change 2 disks and install {}?", os_name()),
                "Sample SSD 512GB, 477 GB: /dev/sda",
                "Sample NVMe 1TB, 932 GB: /dev/nvme0n1",
                "as /, formatted as btrfs",
                "as /home, formatted as ext4",
                "If you close the installer after this, the changes to the disks stay",
                &format!("{} needs both disks to start.", os_name()),
            ] {
                assert!(has(words), "{words}: {asked:?}");
            }
        }
    }

    /// The new system needs every disk it is on; one that can be unplugged is named.
    #[test]
    fn a_disk_that_can_be_unplugged_is_named() {
        let mut app = App::new();
        app.demo("disk-two");
        assert_eq!(app.needs_all_disks(), Some((format!("{} needs both disks to start.", os_name()), false)));
        app.disks[0].transport = "usb".into();
        let line = format!("{} needs both disks to start, including Sample NVMe 1TB, 932 GB, which can be unplugged.", os_name());
        assert_eq!(app.needs_all_disks(), Some((line.clone(), true)));
        assert!(window_says(&mut app).contains(&line));
        app.demo("disk-manual");
        assert_eq!(app.needs_all_disks(), None);
    }

    /// What is formatted is encrypted: the page and the Summary say which of the partitions chosen are kept and are not, and nothing of the kind
    /// without them.
    #[test]
    fn what_is_not_encrypted_is_said() {
        let mut app = App::new();
        app.demo("disk-two");
        assert!(app.encrypt);
        assert!(!window_says(&mut app).iter().any(|t| t.contains("n't encrypted")), "a new /home is encrypted too");
        // /home, and then swap as well, on partitions that are kept
        let keep = |app: &mut App, uses: &[(usize, &str)]| {
            let home = &app.disks[0];
            app.manual.show(&home.path);
            let here = app.manual.here();
            here.create.clear();
            for (n, mount) in uses {
                here.set_use(&home.parts[*n].path, Some(partitions::Use { mount: mount.to_string(), format: None }));
            }
        };
        keep(&mut app, &[(1, "/home")]);
        let note = "/home is kept as it is and isn't encrypted";
        let said = window_says(&mut app);
        assert!(said.contains(&format!("{note}. Anyone who has the disk can read it.")));
        assert!(said.iter().any(|t| *t == password_note(&[])), "{said:?}");
        // (one that is encrypted keeps its own password, which opens it)
        app.disks[0].parts[1].fstype = "crypto_LUKS".into();
        let said = window_says(&mut app);
        assert!(said.contains(&format!("{} /home keeps its own password.", password_note(&[]))), "{said:?}");
        assert!(!said.iter().any(|t| t.contains("n't encrypted")), "{said:?}");
        app.disks[0].parts[1].fstype = "ext4".into();
        assert!(password_note(&["/home".into(), "/srv".into()]).ends_with(" /home and /srv keep their own passwords."));
        keep(&mut app, &[(1, "/home"), (2, "swap")]);
        let both = "/home and swap are kept as they are and aren't encrypted. Anyone who has the disk can read them.";
        assert!(window_says(&mut app).contains(&both.to_string()));
        app.encrypt = false;
        assert!(!window_says(&mut app).iter().any(|t| t.contains("n't encrypted")));
        let mut app = App::new();
        app.demo("summary-two");
        let said = window_says(&mut app);
        assert!(said.contains(&"On".to_string()) && said.contains(&"Changes to the disks".to_string()), "{said:?}");
        keep(&mut app, &[(1, "/home")]);
        assert!(window_says(&mut app).contains(&format!("On. {note}.")));
        let mut app = App::new();
        app.demo("disk-manual");
        assert!(app.left_open().is_empty());
        assert!(!window_says(&mut app).iter().any(|t| t.contains("n't encrypted")));
    }

    /// After a failure once the disks were being changed the partitions are chosen anew: those the choices were made on may be gone.
    /// Before that they stay. And the log is not saved onto a disk that is installed onto.
    #[test]
    fn the_partitions_are_chosen_anew_after_a_failure_that_may_have_changed_them() {
        for (step, kept) in [(1, true), (2, false), (6, false)] {
            let mut app = App::new();
            app.demo("disk-two");
            app.step = (step, 10, String::new());
            app.failed = Some("a reason".into());
            assert_eq!(app.disks_used().iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["/dev/sda", "/dev/nvme0n1"]);
            app.back_after_failure();
            assert_eq!((app.page, app.missing(Page::Disk).is_none()), (Page::Disk, kept), "step {step}");
        }
        assert!(failure_note(Way::Manual, 2, true).contains("The disks may already have been changed"));
        assert!(failure_note(Way::Manual, 1, true).starts_with("Nothing on the disk was changed"));
        for (step, several) in [(2, false), (6, false), (2, true), (6, true)] {
            assert!(failure_note(Way::Manual, step, several).contains("Go back to choose the partitions again"));
            assert!(failure_note(Way::Beside, step, false).contains("Go back to try again"));
        }
    }

    /// Erase the disk is one disk, whatever was looked at or chosen by hand before.
    #[test]
    fn erasing_stays_with_the_chosen_disk() {
        let mut app = App::new();
        app.demo("disk-two");
        app.choose_way(Way::Erase);
        assert_eq!(app.disks_used().len(), 1);
        let plan = app.plan();
        assert_eq!((plan["disk"].as_str(), plan["mode"].as_str()), (Some("/dev/sda"), Some("erase")));
        assert!(plan.get("more_disks").is_none());
        assert!(app.disk_changes().is_empty() && app.left_open().is_empty() && app.needs_all_disks().is_none());
    }

    /// The window's list of disks read again as `disks`.
    fn look_again(app: &mut App, disks: &[Disk]) {
        use serde_json::json;
        let part = |p: &partitions::Part| {
            json!({"path": p.path, "number": p.number, "start": p.start, "size": p.size, "fstype": p.fstype, "label": p.label, "efi": p.efi,
                   "mounted": p.mounted})
        };
        let disk = |d: &Disk| {
            json!({"path": d.path, "size": d.size, "model": d.model, "removable": d.removable, "transport": d.transport,
                   "big_enough": d.big_enough, "table": d.table, "fstype": d.fstype, "seen": d.seen,
                   "partitions": d.parts.iter().map(part).collect::<Vec<_>>()})
        };
        let list = json!(disks.iter().map(disk).collect::<Vec<_>>()).to_string();
        app.command = Some(["sh", "-c", "printf %s \"$0\"", &list].map(str::to_string).to_vec());
        app.look_again();
    }

    /// "Refresh" once another disk has the name of the one that partitions were chosen on: they are gone, and the page says so.
    #[test]
    fn choices_do_not_move_to_another_disk_of_the_same_name() {
        let mut app = App::new();
        app.demo("disk-two");
        let same = app.disks.clone();
        look_again(&mut app, &same);
        assert_eq!((app.missing(Page::Disk), app.disks_used().len(), app.disk_lost.clone()), (None, 2, None), "the same disks: all stays");
        app.manual.show("/dev/sda");
        let mut other = same.clone();
        (other[0].model, other[0].size) = ("Family Photos".into(), 2_000_000_000_000);
        look_again(&mut app, &other);
        assert_eq!(app.disks_used().iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["/dev/sda"]);
        let lost = "/dev/nvme0n1 is missing or changed, so your choices for it were cleared";
        assert!(window_says(&mut app).contains(&lost.to_string()));
        app.choose_way(Way::Erase);
        assert!(!window_says(&mut app).contains(&lost.to_string()));
        // a disk only looked at by hand before is not missed when another one is erased
        look_again(&mut app, &other[1..]);
        assert!(app.disk_lost.is_none() && app.disk_problem.is_none() && app.missing(Page::Disk).is_none());
    }

    /// The disk chosen at the top is taken out: by hand the page goes on with the one the system is on, else a disk has to be chosen.
    #[test]
    fn the_chosen_disk_taken_out_leaves_no_page_without_a_choice() {
        let mut app = App::new();
        app.demo("disk-two");
        let left = [app.disks[1].clone()];
        app.disk = Some("/dev/nvme0n1".into());
        look_again(&mut app, &left);
        assert_eq!((app.disk.as_deref(), app.missing(Page::Disk)), (Some("/dev/sda"), None));
        assert!(window_says(&mut app).iter().any(|t| t == "Choose partitions"));
        let mut app = App::new();
        app.demo("disk-two");
        app.choose_way(Way::Erase);
        app.disk = Some("/dev/nvme0n1".into());
        look_again(&mut app, &left);
        assert_eq!((app.disk.as_deref(), app.missing(Page::Disk).as_deref()), (None, Some("Choose a disk")));
    }

    /// The disk whose partitions are shown is taken out while the chosen one has changed as well: the chosen one's are shown then.
    #[test]
    fn the_partitions_shown_are_of_a_disk_that_is_there() {
        let mut app = App::new();
        app.demo("disk-two");
        app.disk = Some("/dev/sda".into());
        app.manual.show("/dev/nvme0n1");
        let mut left = app.disks.iter().find(|d| d.path == "/dev/sda").unwrap().clone();
        left.model = "Other SSD".into();
        look_again(&mut app, &[left]);
        assert_eq!((app.disk.as_deref(), app.manual.shown()), (Some("/dev/sda"), "/dev/sda"));
        assert!(window_says(&mut app).iter().any(|t| t.contains("New partition table")));
    }

    /// An empty disk, for which Erase was chosen by itself, and a full one in its place after "Refresh": nothing is chosen for it.
    #[test]
    fn a_way_to_install_does_not_move_to_another_disk_of_the_same_name() {
        let mut app = App::new();
        app.demo("disk-two");
        let full = app.disks.clone();
        let path = full[0].path.clone();
        app.disks[0].parts.clear();
        app.disk = None;
        app.choose_disk(&path);
        assert!(app.way == Way::Erase && app.mode_chosen);
        look_again(&mut app, &full);
        assert!(!app.mode_chosen && app.missing(Page::Disk).is_some());
        let lost = format!("{path} has changed. Choose again how to install");
        assert!(window_says(&mut app).contains(&lost));
        // the same disk again: what was chosen stays, and what step 1 said of the disks before is gone
        app.choose_way(Way::Erase);
        app.disk_problem = Some(format!("{path} is in use"));
        look_again(&mut app, &full);
        assert_eq!((app.mode_chosen, app.missing(Page::Disk), app.disk_problem.clone()), (true, None, None));
        // an empty one in its place: Erase is chosen by itself again, so there is nothing left to choose
        let mut empty = full.clone();
        empty[0].parts.clear();
        look_again(&mut app, &empty);
        assert_eq!((app.way == Way::Erase, app.missing(Page::Disk)), (true, None));
        assert_eq!(app.disk_lost, Some(format!("{path} has changed")));
    }

    /// A disk with something on it but no partition table (a stick that is one file system, a whole disk with LUKS): the page does not
    /// say that partitions could keep any of it.
    #[test]
    fn a_disk_without_a_table_is_not_said_to_keep_anything() {
        let mut app = App::new();
        app.demo("disk-two");
        let path = app.disks[1].path.clone();
        let says = |app: &mut App| window_says(app).into_iter().find(|t| t.starts_with("This disk contains ")).unwrap();
        app.disk = None;
        app.choose_disk(&path);
        app.mode_chosen = false;
        let photos = partitions::Part { fstype: "ext4".into(), label: "Photos".into(), ..app.disks[0].parts.last().unwrap().clone() };
        (app.disks[1].table, app.disks[1].parts) = ("gpt".into(), vec![photos]);
        let with_a_table = says(&mut app);
        assert!(with_a_table.ends_with(". To keep what's on it, choose partitions."), "{with_a_table}");
        app.disks[1].parts.clear();
        (app.disks[1].table, app.disks[1].fstype) = (String::new(), "crypto_LUKS".into());
        assert!(says(&mut app).ends_with(". It doesn't have a partition table, so you can't keep any of that."), "{}", says(&mut app));
    }

    /// Step 1 refused the install because another disk has the name of the chosen one: Back says so, and Erase is not chosen for it.
    #[test]
    fn back_after_a_refusal_does_not_erase_the_other_disk() {
        use serde_json::json;
        for (step, told) in [(1, true), (2, false)] {
            let mut app = App::new();
            app.demo("disk-two");
            let path = app.disks[0].path.clone();
            app.disk = None;
            app.choose_disk(&path);
            app.choose_way(Way::Erase);
            let other = json!([{"path": path, "size": app.disks[0].size, "big_enough": true, "table": "", "fstype": "crypto_LUKS", "seen": "other",
                                "partitions": []}]);
            app.command = Some(["sh", "-c", "printf %s \"$0\"", &other.to_string()].map(str::to_string).to_vec());
            app.step = (step, 10, String::new());
            app.failed = Some("a reason".into());
            app.back_after_failure();
            assert_eq!((app.page, app.mode_chosen), (Page::Disk, !told), "step {step}");
            assert_eq!(app.disk_lost, told.then(|| format!("{path} has changed. Choose again how to install")), "step {step}");
        }
    }

    /// A disk too small for the system can hold /home, and be left alone in the list so: it is not offered for Erase.
    #[test]
    fn a_disk_that_is_too_small_is_not_erased() {
        let mut app = App::new();
        app.demo("disk-two");
        let mut small = app.disks[0].clone();
        small.big_enough = false;
        look_again(&mut app, &[small]);
        app.choose_way(Way::Erase);
        assert_eq!(app.missing(Page::Disk).as_deref(), Some("This disk is too small for the system"));
    }

    /// Closing the window asks with the disks' devices where their models do not tell them apart.
    #[test]
    fn alike_disks_are_named_by_their_devices_when_the_window_closes() {
        let mut app = App::new();
        app.demo("disk-two");
        assert!(!app.onto().contains("/dev/"), "{}", app.onto());
        (app.disks[1].model, app.disks[1].size) = (app.disks[0].model.clone(), app.disks[0].size);
        assert!(app.disks.iter().all(|d| app.onto().contains(&format!(", {})", d.path))), "{}", app.onto());
    }

    /// Step 1's refusal is about the plan it was asked for, too; and the disks are not read again while it runs.
    #[test]
    fn a_refusal_of_other_partitions_is_not_shown() {
        let ctx = egui::Context::default();
        for changed in [false, true] {
            let mut app = App::new();
            app.demo("disk-two");
            let refuses = "cat > /dev/null; sleep 0.2; echo 'ERROR /dev/nvme0n1 is in use'";
            app.run_disk_check(&ctx, ["sh", "-c", refuses].map(str::to_string).to_vec());
            assert!(!page_enabled(&mut app, "Refresh"));
            if changed {
                app.manual.show("/dev/sda");
                app.manual.here().uses.clear();
            }
            wait_for_checks(&mut app);
            assert_eq!(app.disk_problem.is_some(), !changed);
            assert!(page_enabled(&mut app, "Refresh"));
        }
    }

    /// A refusal is about the way it was asked for: with another one chosen it goes.
    #[test]
    fn a_refusal_goes_with_the_way_it_was_about() {
        let mut app = App::new();
        app.demo("disk-two");
        app.disk_problem = Some("can't make these changes to /dev/sda".into());
        app.choose_way(Way::Manual);
        assert!(app.disk_problem.is_some(), "the same way again");
        app.choose_way(Way::Erase);
        assert!(app.disk_problem.is_none());
    }

    /// The plan names each disk as it was listed, so that the install refuses another one under its name; and two disks of the same model
    /// and size that changed places are not taken for the same.
    #[test]
    fn the_plan_says_which_disks_were_seen() {
        let mut app = App::new();
        app.demo("disk-two");
        app.disks[0].seen = "one".into();
        app.disks[1].seen = "two".into();
        let by_path = |path: &serde_json::Value| app.disks.iter().find(|d| path == &d.path).unwrap().seen.clone();
        let plan = app.plan();
        assert_eq!(plan["seen"], by_path(&plan["disk"]));
        assert_eq!(plan["more_disks"][0]["seen"], by_path(&plan["more_disks"][0]["disk"]));
        assert_ne!(plan["seen"], plan["more_disks"][0]["seen"]);
        let other = Disk { seen: "three".into(), ..app.disks[0].clone() };
        assert!(app.disks[0].same_as(&app.disks[0].clone()) && !app.disks[0].same_as(&other));
        app.choose_way(Way::Erase);
        let seen = app.chosen_disk().unwrap().seen.clone();
        assert_eq!(app.plan()["seen"], seen);
    }

    /// Where an extended partition ends is read as root, once, when partitions are chosen by hand on its disk.
    #[test]
    fn the_end_of_an_extended_partition_is_read_as_root() {
        let mut app = App::new();
        app.demo("disk-two");
        app.manual.show("/dev/sda");
        let at = app.disks.iter().position(|d| d.path == "/dev/sda").unwrap();
        assert_eq!(app.probe_wanted(), None);
        app.disks[at].table = "dos".into();
        app.disks[at].parts = sample_disk("/dev/sda", "", &[(1, 1024, "", "", false)]).parts;
        assert_eq!(app.probe_wanted().as_deref(), Some("/dev/sda"));
        let mut read = app.disks[at].parts.clone();
        read[0].extended_end = Some(50 * GIB);
        merge_probe(&mut app.disks[at], &read);
        assert_eq!((app.disks[at].parts[0].extended_end, app.probe_wanted()), (Some(50 * GIB), None));
        app.disks[at].parts[0].extended_end = None;
        app.probe_failed = Some(("/dev/sda".into(), "it wasn't found when the disk was read".into()));
        assert_eq!(app.probe_wanted(), None);
    }

    /// The new system needs the disks it has partitions on, not one where something is only deleted.
    #[test]
    fn a_disk_that_is_only_changed_is_not_needed_to_start() {
        let mut app = App::new();
        app.demo("disk-two");
        app.manual.show("/dev/nvme0n1");
        let m = app.manual.here();
        m.uses.clear();
        m.create.clear();
        m.delete = vec![4];
        assert_eq!((app.disks_used().len(), app.needs_all_disks()), (2, None));
        // three changed, two needed: these are named
        let mut app = App::new();
        app.demo("disk-two");
        let mut third = app.disks[1].clone();
        (third.path, third.model) = ("/dev/sdb".into(), "Sample HDD 1TB".into());
        app.disks.push(third);
        app.manual.show("/dev/sdb");
        app.manual.here().new_table = true;
        let line = format!("{} needs Sample SSD 512GB, 477 GB and Sample NVMe 1TB, 932 GB to start.", os_name());
        assert_eq!(app.needs_all_disks(), Some((line, false)));
    }

    /// Step 1's answer is about the plan it was asked for: other partitions chosen meanwhile, and it opens no question.
    #[test]
    fn a_check_does_not_answer_for_partitions_chosen_after_it() {
        let ctx = egui::Context::default();
        let slow = || ["sh", "-c", "cat > /dev/null; sleep 0.2; echo DONE"].map(str::to_string).to_vec();
        for (changed, asks) in [(false, true), (true, false)] {
            let mut app = App::new();
            app.demo("disk-two");
            app.run_disk_check(&ctx, slow());
            if changed {
                app.manual.show("/dev/nvme0n1");
                app.manual.here().uses.clear();
            }
            wait_for_checks(&mut app);
            assert_eq!(app.confirm_erase, asks);
        }
    }
}
