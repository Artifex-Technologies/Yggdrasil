//! Settings > Security > Remote-access holds: Heimdall's holds on a remote-access tool I have not approved (Heimdall's
//! docs/REMOTE_ACCESS.md, "Phase 4: holds (HEI-14)", and its docs/CONTRACTS.md, "Remote-access holds"). Off unless switched
//! on; on, a critical alert about such a tool, or about a command-and-control implant, makes Heimdall's root unit stop and
//! disable the tool's system services, pause a copy of it started outside any service or running as a user service, cut its
//! connections and move its program into quarantine. Nothing is deleted.
//!
//! - **Read**, by any account, when the Security page opens and after each change made here (nothing polls): the switch
//!   `/etc/heimdall/remote-access-holds.json` (on when it says `{"auto_hold": true}`; missing, unreadable or anything else is
//!   off, as Heimdall reads it), whether the root unit `heimdall-respond.path` runs (`systemctl is-active`), and the records
//!   `/var/lib/heimdall-holds/holds.json` (root's, readable by all). `heimdalld respond list` says the same as text only, so
//!   the records are read instead.
//! - **Switch**: `pkexec /usr/bin/heimdalld respond on|off` (Heimdall's docs/REMOTE_ACCESS.md, "Switching it on and off"):
//!   one password box, with the message of Heimdall's polkit action `org.heimdall.respond`; on also enables and starts
//!   `heimdall-respond.path` where it is not. A Heimdall from before that command (no
//!   `/usr/share/polkit-1/actions/org.heimdall.respond.policy`) gets the two generic steps it documented, each through pkexec:
//!   on, `systemctl enable --now heimdall-respond.path` first when that unit does not run, then `tee
//!   /etc/heimdall/remote-access-holds.json` with `{ "auto_hold": true }` on its input; off, the same `tee` with `false`.
//!   Argv, never a shell.
//! - **Release**: `pkexec /usr/bin/heimdalld respond release ID|all`: exit 0 released (or already), 1 a step could not be
//!   undone (the hold stays; releasing again tries the rest), 2 no such hold.
//!
//! Without Heimdall (no `/usr/bin/heimdalld`) the group says so and offers nothing; a Heimdall from before holds (no
//! `heimdall-respond.path` unit) likewise. A made-up system (fixture) has Heimdall when its `tools` list `heimdalld`, reads
//! the switch, the records and the unit from its `files`, whether the unit runs from its `run`, and changes nothing.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui::{self, RichText};
use yggdrasil_ui::theme::Palette;

use crate::security::{ago, parse_time, plain_text};
use crate::ui;

/// Heimdall's daemon program, which has the `respond` commands.
pub const HEIMDALLD: &str = "/usr/bin/heimdalld";
/// The switch (root's).
pub const SWITCH: &str = "/etc/heimdall/remote-access-holds.json";
/// The holds and what each did (root's, readable by all).
pub const RECORDS: &str = "/var/lib/heimdall-holds/holds.json";
/// The root unit that carries out the daemon's requests to hold.
pub const UNIT: &str = "heimdall-respond.path";
/// Where Heimdall's package puts the unit (an administrator's own copy would be in /etc).
const UNIT_DIRS: [&str; 2] = ["/usr/lib/systemd/system", "/etc/systemd/system"];
/// Heimdall's polkit action for `pkexec /usr/bin/heimdalld respond ...`: its package installs it with `respond on|off`
/// (Heimdall's docs/CONTRACTS.md, "Remote-access holds"), so it tells a Heimdall that switches holds itself.
pub const POLICY: &str = "/usr/share/polkit-1/actions/org.heimdall.respond.policy";
/// What the switch is written as.
pub const SWITCH_ON: &str = "{ \"auto_hold\": true }\n";
pub const SWITCH_OFF: &str = "{ \"auto_hold\": false }\n";

pub const TITLE: &str = "Remote-access holds";
pub const SWITCH_TITLE: &str = "Hold unapproved remote-access tools";
pub const SWITCH_ABOUT: &str = "On a critical alert about a remote-access tool you have not approved, or an implant, Heimdall \
     stops its services, pauses a copy started outside them, cuts its connections and moves its program into quarantine. \
     Nothing is deleted";
/// Said before holds are turned on.
pub const CONFIRM: &str = "When Heimdall raises a critical alert about a remote-access tool you have not approved (AnyDesk, \
     TeamViewer, RustDesk, Sunshine, Tailscale, a tunnel such as ngrok, and the others in its list), or about a \
     command-and-control implant, it holds the tool at once: its services are stopped and disabled, a copy started outside \
     them (from a terminal, say) is paused, its connections are cut and its program is moved into quarantine. Nothing is \
     deleted, and Release here puts back what was stopped, paused and moved.";
pub const APPROVE_FIRST: &str = "Approve the tools you use yourself first, or they are held too: sudo heimdalld remote \
     approve ID in a terminal (heimdalld remote list shows each tool's ID). An implant can never be approved.";
/// Said under the group.
pub const FOOTNOTE: &str = "A tool you approve is never held: sudo heimdalld remote approve ID (heimdalld remote list shows \
     the IDs). Approving a held tool releases nothing by itself. Each hold is also said in a notification.";
/// The most released holds listed (the newest); `heimdalld respond list` shows them all.
const RELEASED_SHOWN: usize = 5;

// ---- the state

/// One step of a hold, as Heimdall recorded it before taking it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// "unit", "process", "connections" or "program"
    pub what: String,
    pub unit: String,
    /// The unit's `systemctl is-enabled` and `is-active` before the hold.
    pub enabled: String,
    pub active: String,
    pub stop: bool,
    pub disable: bool,
    /// The program (for connections: the process's program).
    pub path: String,
    pub pid: i64,
    /// How many connections and listening sockets were cut.
    pub sockets: usize,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub done: bool,
    pub error: String,
}

/// A hold: one tool, every step taken on it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hold {
    pub id: String,
    pub provider: String,
    pub name: String,
    pub kind: String,
    pub reason: String,
    /// Seconds since 1970 (0: not known).
    pub held: i64,
    /// "holding" while the steps are taken, "held", or "released".
    pub status: String,
    pub released: i64,
    pub steps: Vec<Step>,
}

impl Hold {
    pub fn is_released(&self) -> bool {
        self.status == "released"
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Heimdall is installed.
    pub heimdall: bool,
    /// It has holds (its root unit is installed).
    pub has_holds: bool,
    /// Holds are switched on.
    pub on: bool,
    /// The switch is there but this account could not read it (Heimdall's root unit may still read it as on).
    pub switch_error: Option<String>,
    /// `heimdall-respond.path` runs.
    pub unit_running: bool,
    /// Heimdall switches holds itself (`heimdalld respond on|off`: its polkit action is installed).
    pub own_switch: bool,
    pub holds: Vec<Hold>,
    /// The records are there but could not be read.
    pub records_error: Option<String>,
}

/// Whether the switch's text turns holds on, as Heimdall reads it (Go's rules, its `holds::switched_on`): a JSON object whose
/// `auto_hold` (that name, else one that differs only in case) is `true`. Anything else is off.
pub fn switch_on(text: &str) -> bool {
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(text) else { return false };
    let v = m.get("auto_hold").or_else(|| m.iter().find(|(k, _)| k.eq_ignore_ascii_case("auto_hold")).map(|(_, v)| v));
    v == Some(&serde_json::Value::Bool(true))
}

/// The records (`{"holds": [...]}`, Heimdall's docs/CONTRACTS.md). A file that is not that is an error, never "no holds".
pub fn parse_records(text: &str) -> Result<Vec<Hold>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("{RECORDS}: {e}"))?;
    let Some(file) = v.as_object() else { return Err(format!("{RECORDS}: not a list of holds")) };
    let list = match file.get("holds") {
        None | Some(serde_json::Value::Null) => return Ok(vec![]),
        Some(serde_json::Value::Array(a)) => a,
        Some(_) => return Err(format!("{RECORDS}: not a list of holds")),
    };
    let s = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let n = |v: &serde_json::Value, k: &str| v[k].as_u64().and_then(|x| u32::try_from(x).ok()).unwrap_or(0);
    let time = |v: &serde_json::Value, k: &str| v[k].as_str().and_then(parse_time).filter(|t| *t > 0).unwrap_or(0);
    Ok(list
        .iter()
        .filter(|h| h.is_object())
        .map(|h| Hold {
            id: s(h, "id"),
            provider: s(h, "provider"),
            name: s(h, "name"),
            kind: s(h, "kind"),
            reason: s(h, "reason"),
            held: time(h, "held"),
            status: s(h, "status"),
            released: time(h, "released"),
            steps: h["steps"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|st| st.is_object())
                        .map(|st| Step {
                            what: s(st, "what"),
                            unit: s(st, "unit"),
                            enabled: s(st, "enabled"),
                            active: s(st, "active"),
                            stop: st["stop"].as_bool().unwrap_or(false),
                            disable: st["disable"].as_bool().unwrap_or(false),
                            path: s(st, "path"),
                            pid: st["pid"].as_i64().unwrap_or(0),
                            sockets: st["sockets"].as_array().map_or(0, Vec::len),
                            mode: n(st, "mode"),
                            uid: n(st, "uid"),
                            gid: n(st, "gid"),
                            done: st["done"].as_bool().unwrap_or(false),
                            error: s(st, "error"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect())
}

/// A file's text: None when it is not there. A made-up system reads its fixture's `files`.
fn read_file(path: &str) -> Result<Option<String>, String> {
    if let Some(f) = crate::fixture::get() {
        return Ok(f.file(path));
    }
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{path}: {e}")),
    }
}

/// Heimdall is installed: Security shows its holds only then.
pub fn heimdall_installed() -> bool {
    match crate::fixture::get() {
        Some(f) => f.tools.iter().any(|t| t == "heimdalld"),
        None => std::path::Path::new(HEIMDALLD).is_file(),
    }
}

fn unit_installed() -> bool {
    UNIT_DIRS.iter().any(|d| {
        let p = format!("{d}/{UNIT}");
        match crate::fixture::get() {
            Some(f) => f.file(&p).is_some(),
            None => std::path::Path::new(&p).is_file(),
        }
    })
}

fn policy_installed() -> bool {
    match crate::fixture::get() {
        Some(f) => f.file(POLICY).is_some(),
        None => std::path::Path::new(POLICY).is_file(),
    }
}

/// Everything the group shows (on a thread of its own: it starts systemctl).
pub fn load() -> State {
    if !heimdall_installed() {
        return State::default();
    }
    if !unit_installed() {
        return State { heimdall: true, ..State::default() };
    }
    let (on, switch_error) = match read_file(SWITCH) {
        Ok(t) => (t.is_some_and(|t| switch_on(&t)), None),
        Err(e) => (false, Some(e)),
    };
    let (holds, records_error) = match read_file(RECORDS).and_then(|t| t.map_or(Ok(vec![]), |t| parse_records(&t))) {
        Ok(h) => (h, None),
        Err(e) => (vec![], Some(e)),
    };
    State {
        heimdall: true,
        has_holds: true,
        on,
        switch_error,
        unit_running: crate::sys::run("systemctl", &["is-active", UNIT]).is_some(),
        own_switch: policy_installed(),
        holds,
        records_error,
    }
}

// ---- what the group says

/// When there is nothing to switch, a Heimdall from before the holds: the row's title and line.
pub fn unavailable(st: &State) -> Option<(&'static str, &'static str)> {
    (!st.has_holds).then_some(("This Heimdall has no holds", "They came with a later version of Heimdall; an update brings them"))
}

/// A tool's kind as Heimdall's catalog names it, in words.
pub fn kind_words(kind: &str) -> String {
    match kind {
        "remote-desktop" => "remote desktop".into(),
        "mesh-vpn" => "mesh VPN".into(),
        "rmm" => "remote management agent".into(),
        "c2" => "command-and-control implant".into(),
        other => plain_text(other, 40),
    }
}

/// The hold's title: the tool's name.
pub fn hold_title(h: &Hold) -> String {
    let name = plain_text(if h.name.is_empty() { &h.provider } else { &h.name }, 80);
    if name.is_empty() {
        format!("Hold {}", plain_text(&h.id, 20))
    } else {
        name
    }
}

/// One step in plain words.
pub fn step_text(s: &Step) -> String {
    let failed = if s.error.is_empty() { String::new() } else { format!(" (failed: {})", plain_text(&s.error, 200)) };
    let or = |v: &str| if v.is_empty() { "unknown".to_string() } else { plain_text(v, 40) };
    let path = plain_text(&s.path, 200);
    match s.what.as_str() {
        "unit" => {
            let did = match (s.stop, s.disable) {
                (true, true) => "stopped and disabled",
                (true, false) => "stopped",
                (false, true) => "disabled",
                (false, false) => "left as it was",
            };
            // recorded before it is done: a step that did not finish says what it was to do
            let did = if s.done || !(s.stop || s.disable) { did.to_string() } else { format!("not {did}") };
            format!("Service {}: {did} (it was {} and {}){failed}", plain_text(&s.unit, 120), or(&s.enabled), or(&s.active))
        }
        "process" => {
            let at = if s.unit.is_empty() { String::new() } else { format!(" in {}", plain_text(&s.unit, 120)) };
            // Heimdall pauses a copy outside any service (a scope, or no unit) or in a user service (HEI-94), so a paused
            // copy's unit that is a service is a user service
            let place = if s.unit.ends_with(".service") { "a user service" } else { "outside any service" };
            let did = if s.done { "paused; Release lets it run again" } else { "not paused" };
            format!("Program {path} (process {}{at}, {place}): {did}{failed}", s.pid)
        }
        "connections" => {
            let n = s.sockets;
            let what =
                if n == 1 { "1 connection or listening socket".to_string() } else { format!("{n} connections and listening sockets") };
            let did = if s.done { "cut; they cannot be put back, it makes new ones when it runs again" } else { "not cut" };
            format!("{what} of {path} (process {}): {did}{failed}", s.pid)
        }
        "program" if s.done => {
            format!("Program {path}: moved into quarantine (mode {:04o}, owner {}:{}){failed}", s.mode, s.uid, s.gid)
        }
        "program" => format!("Program {path}: not moved{failed}"),
        other => format!("{}{failed}", plain_text(other, 40)),
    }
}

/// The lines under a hold's title: its kind and when, why, and each step.
pub fn hold_lines(h: &Hold, now: i64) -> String {
    let when = |t: i64| if t > 0 { ago(t, now) } else { "at a time not recorded".into() };
    let state = match h.status.as_str() {
        "released" => format!("held {}, released {}", when(h.held), when(h.released)),
        "holding" => format!("being held now, since {}", when(h.held)),
        _ => format!("held {}", when(h.held)),
    };
    let mut first = vec![];
    if !h.kind.is_empty() {
        first.push(kind_words(&h.kind));
    }
    first.push(state);
    let mut lines = vec![first.join(" · ")];
    if !h.reason.is_empty() {
        lines.push(format!("Why: {}", plain_text(&h.reason, 300)));
    }
    lines.extend(h.steps.iter().map(|s| format!("• {}", step_text(s))));
    lines.join("\n")
}

/// The holds in the order shown: those still held (newest first), then the newest released ones; and how many released
/// holds are left out.
pub fn shown(holds: &[Hold]) -> (Vec<&Hold>, usize) {
    let mut held: Vec<&Hold> = holds.iter().filter(|h| !h.is_released()).collect();
    held.sort_by_key(|h| std::cmp::Reverse(h.held));
    let mut released: Vec<&Hold> = holds.iter().filter(|h| h.is_released()).collect();
    released.sort_by_key(|h| std::cmp::Reverse(h.released.max(h.held)));
    let hidden = released.len().saturating_sub(RELEASED_SHOWN);
    released.truncate(RELEASED_SHOWN);
    held.extend(released);
    (held, hidden)
}

// ---- changes, as root

/// One step run as root: the program and its arguments after pkexec, and what it reads on its input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootStep {
    pub argv: Vec<String>,
    pub input: Option<String>,
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// `heimdalld respond on|off`: Heimdall's own switch (on enables and starts heimdall-respond.path where it is not).
pub fn respond_step(on: bool) -> RootStep {
    RootStep { argv: argv(&[HEIMDALLD, "respond", if on { "on" } else { "off" }]), input: None }
}

/// The unit started (while holds are on and it does not run): `heimdalld respond on`, which starts it and leaves the switch
/// on; for a Heimdall from before that command, `systemctl enable --now heimdall-respond.path`.
pub fn start_step(own_switch: bool) -> RootStep {
    if own_switch {
        return respond_step(true);
    }
    RootStep { argv: argv(&["/usr/bin/systemctl", "enable", "--now", UNIT]), input: None }
}

/// Holds on or off: `heimdalld respond on|off`, one step. For a Heimdall from before that command, the unit started first
/// when turning on and it does not run, then the switch written.
pub fn switch_steps(on: bool, unit_running: bool, own_switch: bool) -> Vec<RootStep> {
    if own_switch {
        return vec![respond_step(on)];
    }
    // A Heimdall from before `heimdalld respond on|off` (2026-12-02) has neither the command nor its polkit action, so the
    // two generic programs it documented stay for it (the password box names them, and asks twice when the unit does not
    // run). This branch, the systemctl step in `start_step` and `State::own_switch` go once every machine has a Heimdall
    // from 2026-12-02 or later.
    let mut steps = vec![];
    if on && !unit_running {
        steps.push(start_step(false));
    }
    steps.push(RootStep { argv: argv(&["/usr/bin/tee", SWITCH]), input: Some(if on { SWITCH_ON } else { SWITCH_OFF }.into()) });
    steps
}

/// A hold's id as Heimdall makes them (a number), or "all"; nothing else is handed to root.
pub fn release_target_ok(which: &str) -> bool {
    which == "all" || (!which.is_empty() && which.len() <= 20 && which.bytes().all(|c| c.is_ascii_digit()))
}

/// `heimdalld respond release ID|all`.
pub fn release_step(which: &str) -> Option<RootStep> {
    release_target_ok(which).then(|| RootStep { argv: argv(&[HEIMDALLD, "respond", "release", which]), input: None })
}

/// How a step ended: its exit code (None when it was killed) and its output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ran {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// How root steps are run: pkexec (tests give a stand-in).
#[derive(Clone)]
pub struct Root {
    pub pkexec: Vec<String>,
}

impl Root {
    pub fn pkexec() -> Root {
        Root { pkexec: vec!["pkexec".into()] }
    }

    pub fn run(&self, step: &RootStep) -> Result<Ran, String> {
        let (prog, pre) = self.pkexec.split_first().ok_or("no pkexec")?;
        let mut child = Command::new(prog)
            .args(pre)
            .args(&step.argv)
            .stdin(if step.input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{prog}: {e}"))?;
        if let (Some(text), Some(mut stdin)) = (&step.input, child.stdin.take()) {
            // a step that ends without reading (the password box closed) closes its end first: that is no error here
            let _ = stdin.write_all(text.as_bytes());
        }
        let o = child.wait_with_output().map_err(|e| format!("{prog}: {e}"))?;
        Ok(Ran {
            code: o.status.code(),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        })
    }
}

/// What a change did, said under the group.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    pub text: String,
    /// Heimdall's own lines (what it put back), made safe to show.
    pub lines: Vec<String>,
}

/// The first line of an error output, made safe to show.
fn first_line(err: &str) -> String {
    plain_text(err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(""), 200)
}

/// Why a root step failed: its first error line, else its exit code.
pub(crate) fn why(r: &Ran) -> String {
    match (first_line(&r.err), r.code) {
        (l, _) if !l.is_empty() => l,
        (_, Some(c)) => format!("exit code {c}"),
        (_, None) => "it was stopped before it finished".into(),
    }
}

/// Output lines made safe to show: no blank ones, at most 8.
fn safe_lines(out: &str) -> Vec<String> {
    out.lines().map(|l| plain_text(l, 200)).filter(|l| !l.is_empty()).take(8).collect()
}

/// pkexec's own answers: 126 when the password box was closed (nothing to explain: nothing is said), 127 when no password
/// was accepted.
pub(crate) fn not_allowed(code: Option<i32>) -> Option<Outcome> {
    match code {
        Some(126) => Some(Outcome::default()),
        Some(127) => {
            Some(Outcome { ok: false, text: "Nothing was changed: the administrator's password was not accepted.".into(), lines: vec![] })
        }
        _ => None,
    }
}

/// What a release's exit code means (Heimdall's docs/CONTRACTS.md).
pub fn release_outcome(which: &str, r: &Ran) -> Outcome {
    if let Some(o) = not_allowed(r.code) {
        return o;
    }
    let which_hold = if which == "all" { "every hold".to_string() } else { format!("hold {which}") };
    let (ok, text) = match r.code {
        Some(0) if which == "all" => {
            (true, "Released: what the holds stopped and disabled runs again, and their programs are back.".into())
        }
        Some(0) => (true, format!("Hold {which} is released: what it stopped and disabled runs again, and its program is back.")),
        Some(1) => {
            let why = first_line(&r.err);
            let why = if why.is_empty() { String::new() } else { format!(" ({why})") };
            (
                false,
                format!(
                    "Not fully released: a step of {which_hold} could not be undone, so it stays held{why}. Release again tries the rest."
                ),
            )
        }
        Some(2) if which == "all" => (false, format!("Heimdall did not take the release: {}", first_line(&r.err))),
        Some(2) => (false, format!("Heimdall has no hold {which}: it was released or removed meanwhile.")),
        Some(c) => (false, format!("Release did not run (exit code {c}): {}", first_line(&r.err))),
        None => (false, "Release was stopped before it finished; release again to finish it.".into()),
    };
    Outcome { ok, text, lines: safe_lines(&r.out) }
}

/// Runs the switch's steps in order, stopping at the first that does not end well.
pub fn set_switch(root: &Root, on: bool, unit_running: bool, own_switch: bool) -> Outcome {
    for step in switch_steps(on, unit_running, own_switch) {
        let r = match root.run(&step) {
            Ok(r) => r,
            Err(e) => return Outcome { ok: false, text: format!("Nothing was changed: {e}"), lines: vec![] },
        };
        if let Some(o) = not_allowed(r.code) {
            return o;
        }
        if r.code != Some(0) {
            let what = if step.argv[0] == HEIMDALLD {
                // Heimdall's first error line says which part failed, its unit or the switch (on leaves the switch as it
                // was when the unit cannot be started)
                if on {
                    "Holds could not be turned on"
                } else {
                    "Holds could not be turned off"
                }
            } else if step.argv.iter().any(|a| a == "enable") {
                "Heimdall's unit that holds could not be started"
            } else {
                "The switch could not be written"
            };
            return Outcome { ok: false, text: format!("{what}: {}", why(&r)), lines: vec![] };
        }
    }
    let text = if on {
        "Holds are on: Heimdall holds an unapproved remote-access tool as soon as it raises a critical alert about it."
    } else {
        "Holds are off: Heimdall only alerts now. What it holds stays held until you release it."
    };
    Outcome { ok: true, text: text.into(), lines: vec![] }
}

/// Starts the unit that holds (while holds are on and it does not run).
pub fn start_unit(root: &Root, own_switch: bool) -> Outcome {
    match root.run(&start_step(own_switch)) {
        Err(e) => Outcome { ok: false, text: format!("Nothing was changed: {e}"), lines: vec![] },
        Ok(r) => not_allowed(r.code).unwrap_or_else(|| match r.code {
            Some(0) => Outcome { ok: true, text: "Heimdall's unit that holds runs now.".into(), lines: vec![] },
            _ => Outcome { ok: false, text: format!("Heimdall's unit that holds could not be started: {}", why(&r)), lines: vec![] },
        }),
    }
}

/// Releases a hold (or "all").
pub fn release(root: &Root, which: &str) -> Outcome {
    let Some(step) = release_step(which) else {
        return Outcome { ok: false, text: format!("\"{}\" is not a hold.", plain_text(which, 20)), lines: vec![] };
    };
    match root.run(&step) {
        Ok(r) => release_outcome(which, &r),
        Err(e) => Outcome { ok: false, text: format!("Nothing was changed: {e}"), lines: vec![] },
    }
}

/// A made-up system changes nothing.
pub(crate) fn refused() -> Option<Outcome> {
    crate::fixture::get().map(|_| Outcome { ok: false, text: "A made-up system (a fixture): nothing is changed.".into(), lines: vec![] })
}

// ---- the group

enum Msg {
    Loaded(State),
    Done(Outcome),
}

/// The group on the Security page; it reads when made (the page opened) and after each change.
pub struct Panel {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    state: Option<State>,
    busy: bool,
    /// Turning on was asked: the explanation is shown with Turn on and Cancel.
    pub confirming: bool,
    outcome: Option<Outcome>,
    /// pkexec (a test's panel has a stand-in that refuses everything).
    root: Root,
}

enum Want {
    Switch(bool),
    Start,
    Release(String),
}

impl Panel {
    pub fn new(ctx: &egui::Context) -> Panel {
        let (tx, rx) = channel();
        let p = Panel { tx, rx, state: None, busy: false, confirming: false, outcome: None, root: Root::pkexec() };
        let (tx, ctx) = (p.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Loaded(load()));
            ctx.request_repaint();
        });
        p
    }

    fn act(&mut self, ctx: &egui::Context, want: Want, st: &State) {
        self.busy = true;
        self.outcome = None;
        let (tx, ctx, root) = (self.tx.clone(), ctx.clone(), self.root.clone());
        let (unit_running, own_switch) = (st.unit_running, st.own_switch);
        std::thread::spawn(move || {
            let o = refused().unwrap_or_else(|| match &want {
                Want::Switch(on) => set_switch(&root, *on, unit_running, own_switch),
                Want::Start => start_unit(&root, own_switch),
                Want::Release(which) => release(&root, which),
            });
            let _ = tx.send(Msg::Done(o));
            let _ = tx.send(Msg::Loaded(load()));
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Loaded(s) => self.state = Some(s),
                Msg::Done(o) => {
                    self.busy = false;
                    self.outcome = Some(o);
                }
            }
        }
        let Some(st) = self.state.clone() else {
            ui::group(ui, pal, Some(TITLE), |ui| ui::row(ui, pal, true, "Reading Heimdall's holds…", None, |_| {}));
            return;
        };
        // Heimdall went while the page was open: nothing of it is drawn
        if !st.heimdall {
            return;
        }
        if let Some((title, line)) = unavailable(&st) {
            ui::group(ui, pal, Some(TITLE), |ui| ui::row(ui, pal, true, title, Some(line), |_| {}));
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let busy = self.busy;
        let mut want: Option<Want> = None;
        let mut ask = false;
        ui::group(ui, pal, Some(TITLE), |ui| {
            let about = match &st.switch_error {
                Some(e) => format!("{SWITCH_ABOUT}. The switch could not be read here ({}), so it shows off", plain_text(e, 160)),
                None => SWITCH_ABOUT.to_string(),
            };
            ui::row(ui, pal, true, SWITCH_TITLE, Some(&about), |ui| {
                let mut on = st.on || self.confirming;
                if ui.add_enabled_ui(!busy, |ui| ui::switch(ui, pal, &mut on)).inner.changed() {
                    if on {
                        ask = true;
                    } else if self.confirming {
                        self.confirming = false;
                    } else {
                        want = Some(Want::Switch(false));
                    }
                }
            });
            if st.on && !st.unit_running {
                ui::row(
                    ui,
                    pal,
                    false,
                    "Not holding: Heimdall's unit is not running",
                    Some("The switch is on, but heimdall-respond.path, which carries out the holds, is not running, so nothing is held"),
                    |ui| {
                        if ui.add_enabled(!busy, egui::Button::new("Start it")).clicked() {
                            want = Some(Want::Start);
                        }
                    },
                );
            }
            if let Some(e) = &st.records_error {
                ui::row(ui, pal, false, "The holds could not be read", Some(&plain_text(e, 200)), |_| {});
            }
            let (list, hidden) = shown(&st.holds);
            if list.is_empty() && st.records_error.is_none() {
                ui::row(
                    ui,
                    pal,
                    false,
                    "Nothing is held",
                    Some("A hold shows here with what it stopped, paused, cut and moved, and Release"),
                    |_| {},
                );
            }
            for h in &list {
                let title = if h.is_released() { format!("{} (released)", hold_title(h)) } else { hold_title(h) };
                ui::row(ui, pal, false, &title, Some(&hold_lines(h, now)), |ui| {
                    if !h.is_released() && release_target_ok(&h.id) && ui.add_enabled(!busy, egui::Button::new("Release")).clicked() {
                        want = Some(Want::Release(h.id.clone()));
                    }
                });
            }
            if list.iter().filter(|h| !h.is_released()).count() > 1 {
                ui::row(ui, pal, false, "Release every hold", Some("Puts back what each hold stopped, disabled, paused and moved"), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new("Release all")).clicked() {
                        want = Some(Want::Release("all".into()));
                    }
                });
            }
            if hidden > 0 {
                let s = if hidden == 1 { "" } else { "s" };
                ui::row(ui, pal, false, &format!("{hidden} older released hold{s}"), Some("heimdalld respond list shows them all"), |_| {});
            }
        });
        if ask {
            self.confirming = true;
            self.outcome = None;
        }
        if self.confirming {
            ui::group(ui, pal, Some("Turn on remote-access holds?"), |ui| {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(CONFIRM).size(12.5)).wrap());
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(APPROVE_FIRST).size(12.5).strong()).wrap());
                ui.add_space(6.0);
                let password = if st.unit_running || st.own_switch {
                    "Turning on asks for your password."
                } else {
                    "Turning on asks for your password, and once more to start Heimdall's unit that holds (heimdall-respond.path), which does not run yet."
                };
                ui.add(egui::Label::new(RichText::new(password).size(12.5).color(pal.dim)).wrap());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled_ui(!busy, |ui| ui::action(ui, pal, "Turn on")).inner.clicked() {
                        self.confirming = false;
                        want = Some(Want::Switch(true));
                    }
                    if ui::quiet(ui, pal, "Cancel").clicked() {
                        self.confirming = false;
                    }
                });
                ui.add_space(6.0);
            });
        }
        if busy {
            ui::footnote(ui, pal, "Working… the password box may be open.");
        } else if let Some(o) = self.outcome.as_ref().filter(|o| !o.text.is_empty()) {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.add(egui::Label::new(RichText::new(&o.text).size(12.5).color(if o.ok { pal.green } else { pal.red })).wrap());
            });
            for l in &o.lines {
                ui::footnote(ui, pal, l);
            }
        }
        ui::footnote(ui, pal, FOOTNOTE);
        if let Some(w) = want {
            self.act(ctx, w, &st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The made-up system with holds (tests/fixtures/holds.json).
    fn fixture() -> crate::fixture::Fixture {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/holds.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn records() -> Vec<Hold> {
        parse_records(&fixture().file(RECORDS).unwrap()).unwrap()
    }

    #[test]
    fn the_switch_reads_as_heimdall_reads_it() {
        for on in [SWITCH_ON, r#"{"auto_hold":true}"#, r#"{"auto_hold": true, "note": "mine"}"#, r#"{"Auto_Hold": true}"#] {
            assert!(switch_on(on), "{on:?}");
        }
        for off in [
            SWITCH_OFF,
            "",
            "{",
            "null",
            "[true]",
            "{}",
            r#"{"auto_hold": "true"}"#,
            r#"{"auto_hold": 1}"#,
            r#"{"auto_hold": true} and more"#,
            r#"{"autohold": true}"#,
        ] {
            assert!(!switch_on(off), "{off:?}");
        }
    }

    #[test]
    fn the_made_up_holds_read() {
        let f = fixture();
        assert!(f.tools.iter().any(|t| t == "heimdalld"));
        assert!(f.file(&format!("/usr/lib/systemd/system/{UNIT}")).is_some(), "the unit is installed");
        assert!(f.file(POLICY).is_some(), "a Heimdall that switches holds itself");
        assert!(switch_on(&f.file(SWITCH).unwrap()));
        assert!(f.answer("systemctl", &["is-active", UNIT]).is_some(), "and runs");
        let h = records();
        assert_eq!(
            h.iter().map(|h| (h.id.as_str(), h.status.as_str())).collect::<Vec<_>>(),
            [("1", "released"), ("2", "held"), ("3", "held")]
        );
        let anydesk = &h[2];
        assert_eq!((anydesk.provider.as_str(), anydesk.name.as_str(), anydesk.kind.as_str()), ("anydesk", "AnyDesk", "remote-desktop"));
        assert_eq!(anydesk.held, parse_time("2026-12-01T22:15:04.5Z").unwrap());
        assert_eq!(anydesk.released, 0);
        assert_eq!(anydesk.steps.iter().map(|s| s.what.as_str()).collect::<Vec<_>>(), ["unit", "connections", "program"]);
        let unit = &anydesk.steps[0];
        assert!(unit.stop && unit.disable && unit.done && unit.enabled == "enabled" && unit.active == "active");
        assert_eq!((anydesk.steps[1].pid, anydesk.steps[1].sockets), (4242, 2));
        let program = &anydesk.steps[2];
        assert_eq!(
            (program.path.as_str(), program.mode, program.uid, program.gid, program.done),
            ("/opt/anydesk/anydesk", 0o755, 0, 0, true)
        );
        assert!(h[1].steps[1].error.contains("busy"), "the failed step keeps its error");
        assert!(h[0].released > h[0].held);
    }

    #[test]
    fn damaged_records_are_an_error_never_no_holds() {
        assert_eq!(parse_records("{}"), Ok(vec![]));
        assert_eq!(parse_records(r#"{"holds": null}"#), Ok(vec![]));
        for bad in ["", "{", "[]", r#"{"holds": {}}"#, "true"] {
            assert!(parse_records(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn each_step_is_said_in_plain_words() {
        let h = records();
        let anydesk: Vec<String> = h[2].steps.iter().map(step_text).collect();
        assert_eq!(
            anydesk,
            [
                "Service anydesk.service: stopped and disabled (it was enabled and active)",
                "2 connections and listening sockets of /opt/anydesk/anydesk (process 4242): cut; they cannot be put back, it makes new ones when it runs again",
                "Program /opt/anydesk/anydesk: moved into quarantine (mode 0755, owner 0:0)",
            ]
        );
        let ngrok: Vec<String> = h[1].steps.iter().map(step_text).collect();
        assert_eq!(
            ngrok[1],
            "Program /home/example/.local/bin/ngrok: not moved (failed: rename /home/example/.local/bin/ngrok: device or resource busy)"
        );
        let unit = Step { what: "unit".into(), unit: "x.service".into(), stop: true, error: "timed out".into(), ..Step::default() };
        assert_eq!(step_text(&unit), "Service x.service: not stopped (it was unknown and unknown) (failed: timed out)");
        let one = Step { what: "connections".into(), path: "/opt/x".into(), pid: 7, sockets: 1, done: true, ..Step::default() };
        assert!(step_text(&one).starts_with("1 connection or listening socket of /opt/x (process 7): cut"));
        let paused = Step {
            what: "process".into(),
            path: "/home/example/.local/bin/ngrok".into(),
            pid: 31,
            unit: "app-ghostty-1.scope".into(),
            done: true,
            ..Step::default()
        };
        assert_eq!(
            step_text(&paused),
            "Program /home/example/.local/bin/ngrok (process 31 in app-ghostty-1.scope, outside any service): paused; Release lets it run again"
        );
        let not = Step { what: "process".into(), path: "/opt/x".into(), pid: 9, error: "no such process".into(), ..Step::default() };
        assert_eq!(step_text(&not), "Program /opt/x (process 9, outside any service): not paused (failed: no such process)");
        let user =
            Step { what: "process".into(), path: "/opt/x".into(), pid: 12, unit: "run-u42.service".into(), done: true, ..Step::default() };
        assert_eq!(step_text(&user), "Program /opt/x (process 12 in run-u42.service, a user service): paused; Release lets it run again");
        assert_eq!(step_text(&Step { what: "later".into(), ..Step::default() }), "later", "a step of a newer Heimdall is named");
    }

    #[test]
    fn a_hold_says_what_when_and_why() {
        let h = records();
        let now = h[2].held + 2 * 3600;
        let lines = hold_lines(&h[2], now);
        let mut l = lines.lines();
        assert_eq!(l.next(), Some("remote desktop · held 2 h ago"));
        assert_eq!(l.next(), Some("Why: AnyDesk is installed and running, and it is not approved"));
        assert_eq!(l.clone().count(), 3, "a line per step");
        assert!(l.all(|s| s.starts_with("• ")));
        assert_eq!(hold_title(&h[2]), "AnyDesk");
        let released = hold_lines(&h[0], h[0].released + 86_400 * 2);
        assert!(released.starts_with("tunnel · held 2 d ago, released 2 d ago"), "{released}");
        let holding = Hold { status: "holding".into(), held: now - 60, ..Hold::default() };
        assert_eq!(hold_lines(&holding, now), "being held now, since 1 min ago");
        assert_eq!(hold_title(&Hold { provider: "frp".into(), ..Hold::default() }), "frp");
        assert_eq!(hold_title(&Hold { id: "9".into(), ..Hold::default() }), "Hold 9");
        assert_eq!(kind_words("c2"), "command-and-control implant");
    }

    #[test]
    fn names_from_the_records_are_shown_as_plain_text() {
        let h = Hold {
            name: "Any\u{202e}ksed\u{0007}".into(),
            reason: "line one\nline two".into(),
            steps: vec![Step { what: "program".into(), path: "/opt/\u{2066}x".into(), ..Step::default() }],
            ..Hold::default()
        };
        assert_eq!(hold_title(&h), "Anyksed");
        let lines = hold_lines(&h, 0);
        assert!(lines.contains("Why: line oneline two") && lines.contains("Program /opt/x: not moved"), "{lines}");
    }

    #[test]
    fn held_ones_come_first_and_released_ones_are_cut_short() {
        let h = records();
        let (list, hidden) = shown(&h);
        assert_eq!(list.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["3", "2", "1"]);
        assert_eq!(hidden, 0);
        let many: Vec<Hold> =
            (1..=8).map(|i| Hold { id: i.to_string(), status: "released".into(), released: i, ..Hold::default() }).collect();
        let (list, hidden) = shown(&many);
        assert_eq!(list.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["8", "7", "6", "5", "4"]);
        assert_eq!(hidden, 3);
    }

    #[test]
    fn without_heimdall_or_its_holds_nothing_is_offered() {
        assert_eq!(unavailable(&State { heimdall: true, ..State::default() }).unwrap().0, "This Heimdall has no holds");
        assert_eq!(unavailable(&State { heimdall: true, has_holds: true, ..State::default() }), None);
    }

    #[test]
    fn the_switch_is_heimdalls_own_command() {
        // Heimdall's docs/CONTRACTS.md: sudo heimdalld respond on|off (on starts heimdall-respond.path where it is not)
        let respond = |w: &str| RootStep { argv: argv(&["/usr/bin/heimdalld", "respond", w]), input: None };
        for running in [false, true] {
            assert_eq!(switch_steps(true, running, true), [respond("on")], "one step, one password");
            assert_eq!(switch_steps(false, running, true), [respond("off")]);
        }
        assert_eq!(start_step(true), respond("on"), "on starts the unit and leaves the switch on");
    }

    #[test]
    fn a_heimdall_from_before_its_own_switch_gets_the_two_steps_it_documented() {
        let tee =
            |input: &str| RootStep { argv: argv(&["/usr/bin/tee", "/etc/heimdall/remote-access-holds.json"]), input: Some(input.into()) };
        let start = RootStep { argv: argv(&["/usr/bin/systemctl", "enable", "--now", "heimdall-respond.path"]), input: None };
        // that Heimdall's docs/REMOTE_ACCESS.md: echo '{ "auto_hold": true }' | sudo tee ...; sudo systemctl enable --now heimdall-respond.path
        assert_eq!(switch_steps(true, false, false), [start.clone(), tee("{ \"auto_hold\": true }\n")]);
        assert_eq!(switch_steps(true, true, false), [tee("{ \"auto_hold\": true }\n")]);
        assert_eq!(switch_steps(false, true, false), [tee("{ \"auto_hold\": false }\n")]);
        assert_eq!(switch_steps(false, false, false), [tee("{ \"auto_hold\": false }\n")], "off never starts the unit");
        assert!(switch_on(SWITCH_ON) && !switch_on(SWITCH_OFF));
        assert_eq!(start_step(false), start);
    }

    #[test]
    fn release_takes_only_a_hold_id_or_all() {
        assert_eq!(release_step("3").unwrap().argv, ["/usr/bin/heimdalld", "respond", "release", "3"]);
        assert_eq!(release_step("all").unwrap().argv, ["/usr/bin/heimdalld", "respond", "release", "all"]);
        for bad in ["", "-3", "--now", "3 4", "x", "all3", "123456789012345678901"] {
            assert_eq!(release_step(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_release_says_what_its_exit_code_means() {
        let ran = |code: Option<i32>, out: &str, err: &str| Ran { code, out: out.into(), err: err.into() };
        let ok = release_outcome("3", &ran(Some(0), "anydesk.service: enabled and started again\n\nreleased hold 3: AnyDesk\n", ""));
        assert!(ok.ok && ok.text.starts_with("Hold 3 is released"));
        assert_eq!(ok.lines, ["anydesk.service: enabled and started again", "released hold 3: AnyDesk"]);
        assert!(release_outcome("all", &ran(Some(0), "nothing is held\n", "")).text.starts_with("Released:"));
        let partly = release_outcome("2", &ran(Some(1), "", "heimdalld respond: /opt/x: a file is there now\n"));
        assert!(!partly.ok);
        assert_eq!(
            partly.text,
            "Not fully released: a step of hold 2 could not be undone, so it stays held (heimdalld respond: /opt/x: a file is there now). Release again tries the rest."
        );
        let gone = release_outcome("9", &ran(Some(2), "", "heimdalld respond: no hold \"9\"\n"));
        assert_eq!((gone.ok, gone.text.as_str()), (false, "Heimdall has no hold 9: it was released or removed meanwhile."));
        assert_eq!(release_outcome("3", &ran(Some(126), "", "")), Outcome::default(), "the password box closed: nothing to say");
        assert_eq!(
            release_outcome("3", &ran(Some(127), "", "")).text,
            "Nothing was changed: the administrator's password was not accepted."
        );
        assert!(release_outcome("3", &ran(None, "", "")).text.contains("stopped before it finished"));
        assert!(release_outcome("3", &ran(Some(5), "", "odd\n")).text.ends_with("(exit code 5): odd"));
    }

    /// A scratch folder with a stand-in pkexec that writes down each command line and what it read, then answers `codes` in
    /// turn (the last one from then on).
    fn stand_in(tag: &str, codes: &[i32]) -> (std::path::PathBuf, Root) {
        let dir = std::env::temp_dir().join(format!("ygg-holds-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls.log");
        let list = codes.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" ");
        let script = format!(
            "#!/bin/sh\n{{ printf '%s\\n' \"$*\"; cat; echo '--'; }} >> '{log}'\nn=$(grep -c -- '^--$' '{log}')\nset -- {list}\nshift $(( n > $# ? $# - 1 : n - 1 ))\necho 'stand-in says no' >&2\nexit $1\n",
            log = log.display()
        );
        let path = dir.join("pkexec");
        std::fs::write(&path, script).unwrap();
        (dir, Root { pkexec: vec!["/bin/sh".into(), path.display().to_string()] })
    }

    fn calls(dir: &std::path::Path) -> String {
        std::fs::read_to_string(dir.join("calls.log")).unwrap_or_default()
    }

    #[test]
    fn turning_on_and_off_runs_heimdalld_respond_through_pkexec_once() {
        for running in [false, true] {
            let (dir, root) = stand_in("own-on", &[0]);
            let o = set_switch(&root, true, running, true);
            assert!(o.ok && o.text.starts_with("Holds are on"), "{o:?}");
            assert_eq!(calls(&dir), "/usr/bin/heimdalld respond on\n--\n", "one password, also when the unit does not run");
            std::fs::remove_dir_all(&dir).unwrap();

            let (dir, root) = stand_in("own-off", &[0]);
            let o = set_switch(&root, false, running, true);
            assert!(o.ok && o.text.starts_with("Holds are off"), "{o:?}");
            assert_eq!(calls(&dir), "/usr/bin/heimdalld respond off\n--\n");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn turning_on_an_older_heimdall_runs_the_contracts_command_lines_through_pkexec() {
        let (dir, root) = stand_in("on", &[0]);
        let o = set_switch(&root, true, false, false);
        assert!(o.ok, "{o:?}");
        assert_eq!(
            calls(&dir),
            "/usr/bin/systemctl enable --now heimdall-respond.path\n--\n/usr/bin/tee /etc/heimdall/remote-access-holds.json\n{ \"auto_hold\": true }\n--\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();

        let (dir, root) = stand_in("off", &[0]);
        assert!(set_switch(&root, false, true, false).ok);
        assert_eq!(calls(&dir), "/usr/bin/tee /etc/heimdall/remote-access-holds.json\n{ \"auto_hold\": false }\n--\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_step_that_fails_stops_the_rest() {
        // Heimdall's own switch: its first error line is said (on: the unit or the switch, nothing changed)
        let (dir, root) = stand_in("own-fails", &[1]);
        assert_eq!(set_switch(&root, true, false, true).text, "Holds could not be turned on: stand-in says no");
        assert_eq!(set_switch(&root, false, true, true).text, "Holds could not be turned off: stand-in says no");
        assert_eq!(calls(&dir).matches("--\n").count(), 2, "one call each");
        std::fs::remove_dir_all(&dir).unwrap();
        let (dir, root) = stand_in("own-closed", &[126]);
        assert_eq!(set_switch(&root, true, false, true), Outcome::default(), "the password box closed: nothing to say");
        std::fs::remove_dir_all(&dir).unwrap();
        // the unit could not be started: the switch is not written
        let (dir, root) = stand_in("unit-fails", &[1]);
        let o = set_switch(&root, true, false, false);
        assert_eq!((o.ok, o.text.as_str()), (false, "Heimdall's unit that holds could not be started: stand-in says no"));
        assert_eq!(calls(&dir).matches("--\n").count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
        // the password box closed at the second step
        let (dir, root) = stand_in("closed", &[0, 126]);
        let o = set_switch(&root, true, false, false);
        assert_eq!(o, Outcome::default());
        assert_eq!(calls(&dir).matches("--\n").count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
        // the switch could not be written
        let (dir, root) = stand_in("tee-fails", &[1]);
        assert_eq!(set_switch(&root, false, true, false).text, "The switch could not be written: stand-in says no");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failure_without_words_says_its_exit_code() {
        let ran = |code: Option<i32>| Ran { code, out: String::new(), err: " \n".into() };
        assert_eq!(why(&ran(Some(3))), "exit code 3");
        assert_eq!(why(&ran(None)), "it was stopped before it finished");
        assert_eq!(why(&Ran { code: Some(1), out: String::new(), err: "\nheimdalld respond: no\nmore\n".into() }), "heimdalld respond: no");
    }

    #[test]
    fn release_and_start_run_through_pkexec() {
        let (dir, root) = stand_in("release", &[0, 2, 0]);
        assert!(release(&root, "3").ok);
        assert_eq!(release(&root, "all").text, "Heimdall did not take the release: stand-in says no");
        assert!(start_unit(&root, true).ok);
        assert!(start_unit(&root, false).ok);
        assert!(!release(&root, "--help").ok, "never handed to root");
        assert_eq!(
            calls(&dir),
            "/usr/bin/heimdalld respond release 3\n--\n/usr/bin/heimdalld respond release all\n--\n/usr/bin/heimdalld respond on\n--\n/usr/bin/systemctl enable --now heimdall-respond.path\n--\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        let missing = Root { pkexec: vec!["/nonexistent/pkexec".into()] };
        assert!(release(&missing, "3").text.starts_with("Nothing was changed: /nonexistent/pkexec"));
    }

    /// A group with this state, whose root steps go to a stand-in that refuses everything (nothing is clicked that would run
    /// one, and pkexec could not be reached anyway).
    fn panel(state: State) -> Panel {
        let (tx, rx) = channel();
        Panel {
            tx,
            rx,
            state: Some(state),
            busy: false,
            confirming: false,
            outcome: None,
            root: Root { pkexec: vec!["/bin/false".into()] },
        }
    }

    fn draw(p: &mut Panel, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<String> {
        let pal = yggdrasil_ui::theme::palette(true);
        let drawn = ui::headless::frame(ctx, events, |ui| {
            let ctx = ui.ctx().clone();
            p.show(ui, &pal, &ctx)
        });
        drawn.into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn the_group_shows_the_switch_each_hold_and_release() {
        let ctx = egui::Context::default();
        let state = State { heimdall: true, has_holds: true, on: true, unit_running: true, holds: records(), ..State::default() };
        let texts = draw(&mut panel(state.clone()), &ctx, vec![]);
        for t in [TITLE, SWITCH_TITLE, "AnyDesk", "ngrok", "Cloudflare Tunnel (released)", "Release every hold", "Release all", FOOTNOTE] {
            assert!(texts.iter().any(|x| x == t), "{t:?} not drawn: {texts:?}");
        }
        assert_eq!(texts.iter().filter(|t| *t == "Release").count(), 2, "one per hold still held");
        assert!(!texts.iter().any(|t| t.starts_with("Not holding")), "the unit runs");
        // on, but the unit that holds does not run: said, with Start it
        let texts = draw(&mut panel(State { unit_running: false, ..state }), &ctx, vec![]);
        assert!(texts.iter().any(|t| t == "Not holding: Heimdall's unit is not running") && texts.iter().any(|t| t == "Start it"));
    }

    #[test]
    fn turning_on_first_says_what_it_does_and_cancel_leaves_it_off() {
        let ctx = egui::Context::default();
        let mut p = panel(State { heimdall: true, has_holds: true, unit_running: true, ..State::default() });
        let texts = draw(&mut p, &ctx, vec![]);
        assert!(texts.iter().any(|t| t == "Nothing is held"));
        assert!(!texts.iter().any(|t| t == CONFIRM));
        p.confirming = true;
        let drawn = ui::headless::frame(&ctx, vec![], |ui| {
            let ctx = ui.ctx().clone();
            p.show(ui, &yggdrasil_ui::theme::palette(true), &ctx)
        });
        for t in [CONFIRM, APPROVE_FIRST, "Turning on asks for your password.", "Turn on", "Cancel"] {
            assert!(drawn.iter().any(|(x, _)| x == t), "{t:?} not drawn");
        }
        let cancel = ui::headless::at(&drawn, "Cancel");
        for events in ui::headless::click(cancel) {
            draw(&mut p, &ctx, events);
        }
        assert!(!p.confirming && !p.busy, "cancelled, and nothing was run");
        assert!(!draw(&mut p, &ctx, vec![]).iter().any(|t| t == CONFIRM));
    }

    #[test]
    fn the_password_is_asked_twice_only_of_an_older_heimdall_whose_unit_does_not_run() {
        let ctx = egui::Context::default();
        let once = "Turning on asks for your password.";
        for (own_switch, unit_running, said) in [
            (true, false, once),
            (true, true, once),
            (false, true, once),
            (false, false, "Turning on asks for your password, and once more to start Heimdall's unit that holds (heimdall-respond.path), which does not run yet."),
        ] {
            let mut p = panel(State { heimdall: true, has_holds: true, unit_running, own_switch, ..State::default() });
            p.confirming = true;
            let texts = draw(&mut p, &ctx, vec![]);
            assert!(texts.iter().any(|t| t == said), "{own_switch} {unit_running}: {texts:?}");
        }
    }

    /// The desktop fixture (screenshots) has Heimdall with holds, off, and nothing held.
    #[test]
    fn the_desktop_fixture_has_holds_off() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/system.json")).unwrap();
        let f: crate::fixture::Fixture = serde_json::from_str(&text).unwrap();
        assert!(f.tools.iter().any(|t| t == "heimdalld"));
        assert!(f.file(&format!("/usr/lib/systemd/system/{UNIT}")).is_some());
        assert!(f.file(POLICY).is_some(), "a Heimdall that switches holds itself");
        assert_eq!((f.file(SWITCH), f.file(RECORDS)), (None, None), "off, nothing held");
        assert!(f.answer("systemctl", &["is-active", UNIT]).is_some());
    }

    #[test]
    fn without_heimdall_the_group_is_not_there() {
        let ctx = egui::Context::default();
        assert_eq!(draw(&mut panel(State::default()), &ctx, vec![]), Vec::<String>::new(), "not even its title");
        // an older Heimdall: installed, without the holds, which it says
        let texts = draw(&mut panel(State { heimdall: true, ..State::default() }), &ctx, vec![]);
        assert!(texts.iter().any(|t| t == "This Heimdall has no holds"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == SWITCH_TITLE || t == "Release"), "{texts:?}");
    }
}
