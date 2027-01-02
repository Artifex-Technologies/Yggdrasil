//! yggdrasil-safe: Safe Mode, the desktop that still starts when an update broke the installed one.
//!
//! `yggdrasil-safe session [--network]` is what the login screen's two entries start ("Safe-Mode", "Safe-Mode w/ Network").
//! It runs the desktop from the kept copy (`known_good.rs`: the programs that last worked; the installed ones for whatever the
//! copy does not hold, or when there is no copy yet), and little else:
//!
//! - the kept copy's folder comes first in PATH, so the compositor, the panel, the lock and the rest are the proven ones;
//! - settings at their defaults: XDG_CONFIG_HOME is an empty folder in the runtime folder, so nothing in `~/.config` is read
//!   (it is left alone; the menu can set the desktop's settings aside);
//! - no start-up programs: the session target and the autostart folder are not started; the panel, the password box and the
//!   idle watch (so the screen still locks) run as this session's own units;
//! - software drawing: the compositor draws without the graphics driver (YGGDRASIL_COMPOSITOR_RENDERER=pixman) and programs
//!   are pointed at Mesa's software drawing; when the compositor cannot start that way, it is started once more with the driver;
//! - without `--network`, networking is switched off for the session and back on at its end (a note in the state folder
//!   says so, and the next session of any kind switches it back on when a power cut kept this one from doing it). On a computer
//!   that uses a disk on the network (`netdisk.rs`) it is left as it is, and the menu says so.
//!
//! `yggdrasil-safe menu` is the short menu the session opens in a terminal: undo the last update (when the operating system
//! offers it, a `recovery` integration file), the network on or off, a terminal, the desktop's settings set aside, restart
//! normally. `yggdrasil-safe keep [--if-proven]` (root) keeps the installed programs as the copy; the package manager's hook
//! runs it with `--if-proven` right before it replaces one of them. `yggdrasil-safe status` says what is kept.
//!
//! Sign-in is the login screen's, with the same password, and the lock is the desktop's own: Safe Mode never asks less.
//!
//! For a test: YGGDRASIL_SAFE_KEPT (a kept copy elsewhere, owned by the account that runs the test), YGGDRASIL_SAFE_ROOT (where
//! the kernel's /proc and /sys are looked for) and YGGDRASIL_SYSTEMCTL (a stand-in for the system's `systemctl
//! reboot|poweroff`). `keep` takes no such variables.

use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use yggdrasil_conf::hold::{self, Answer, What};

use crate::known_good::{self, How};
use crate::netdisk;
use crate::own_session;
use crate::run;

const ME: &str = "yggdrasil-safe";
/// A compositor that ends badly sooner than this never got going.
const EARLY_SECS: u64 = 15;
/// Mesa's entry for programs' drawing, when Mesa is installed: with it no other graphics driver is asked.
const MESA_EGL: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
/// The session's own programs: the unit, the program, and whether it is started again when it fails.
const PROGRAMS: [(&str, &str); 3] =
    [("yggdrasil-safe-panel", "yggdrasil-panel"), ("yggdrasil-safe-polkit", "yggdrasil-polkit"), ("yggdrasil-safe-idle", "yggdrasil-idle")];
const MENU_UNIT: &str = "yggdrasil-safe-menu";
/// The session's units, as `systemctl stop` takes them: a pattern (it may match nothing). Never a list of names: systemctl
/// stops nothing at all when one unit it is given is not loaded.
const UNITS: &str = "yggdrasil-safe-*.service";
/// The terminals the menu opens in, the first one installed (each takes `-e COMMAND`).
const TERMINALS: [&str; 5] = ["ghostty", "foot", "kitty", "alacritty", "xterm"];
/// What software drawing sets, and the retry with the driver takes back.
const SOFTWARE: [&str; 4] =
    ["YGGDRASIL_COMPOSITOR_RENDERER", "LIBGL_ALWAYS_SOFTWARE", "__GLX_VENDOR_LIBRARY_NAME", "__EGL_VENDOR_LIBRARY_FILENAMES"];
/// What the session's own programs are given beside the display (never handed to the user manager: it outlives the session).
/// XDG_SESSION_ID says which login session they belong to, since a unit of the user manager is in none: the password box
/// registers with polkit for it, and the idle watch locks it. The normal session hands its whole environment on.
const FOR_PROGRAMS: [&str; 8] = [
    "PATH",
    "XDG_SESSION_ID",
    "XDG_CONFIG_HOME",
    "YGGDRASIL_SAFE",
    "YGGDRASIL_SAFE_SETTINGS",
    "LIBGL_ALWAYS_SOFTWARE",
    "__GLX_VENDOR_LIBRARY_NAME",
    "__EGL_VENDOR_LIBRARY_FILENAMES",
];

/// What a Safe Mode session is set up with.
pub struct Setup {
    /// The kept copy's programs, when there is a copy to trust.
    pub kept_bin: Option<PathBuf>,
    /// PATH as the session got it.
    pub path: OsString,
    /// The empty settings folder.
    pub config: PathBuf,
    /// The person's real settings folder (`~/.config`).
    pub settings: PathBuf,
    pub network: bool,
    /// Mesa is installed.
    pub mesa: bool,
}

/// The session's environment: the desktop's own (without a graphics driver's variables), then Safe Mode's.
pub fn environment(s: &Setup) -> Vec<(&'static str, OsString)> {
    let mut v: Vec<(&'static str, OsString)> = own_session::environment(false).into_iter().map(|(k, v)| (k, v.into())).collect();
    let path = match &s.kept_bin {
        Some(bin) => {
            let mut p = bin.as_os_str().to_owned();
            p.push(":");
            p.push(&s.path);
            p
        }
        None => s.path.clone(),
    };
    v.push(("PATH", path));
    v.push(("XDG_CONFIG_HOME", s.config.clone().into()));
    v.push(("YGGDRASIL_SAFE", if s.network { "network" } else { "1" }.into()));
    v.push(("YGGDRASIL_SAFE_SETTINGS", s.settings.clone().into()));
    v.push(("YGGDRASIL_COMPOSITOR_RENDERER", "pixman".into()));
    v.push(("LIBGL_ALWAYS_SOFTWARE", "1".into()));
    v.push(("__GLX_VENDOR_LIBRARY_NAME", "mesa".into()));
    if s.mesa {
        v.push(("__EGL_VENDOR_LIBRARY_FILENAMES", MESA_EGL.into()));
    }
    v
}

/// The autostart, once the compositor's sockets exist, in order: each a command. What an earlier session left is stopped
/// first, each unit in a call of its own (one unit that is not loaded and systemctl stops none of them); the display and the desktop's names are handed to the user manager and D-Bus by name (never everything: the empty
/// settings folder must not stay behind in the user manager); then the session's own programs (`programs`: unit, program)
/// as units with Safe Mode's variables (`env`), and the menu.
pub fn autostart_steps(programs: &[(&str, PathBuf)], env: &[(&str, OsString)], menu: Option<&[OsString]>) -> Vec<Vec<OsString>> {
    let s = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
    let names: Vec<&str> =
        ["WAYLAND_DISPLAY", "DISPLAY"].into_iter().chain(own_session::environment(false).into_iter().map(|(k, _)| k)).collect();
    let mut import = s(&["systemctl", "--user", "import-environment"]);
    import.extend(names.iter().map(OsString::from));
    let mut dbus = s(&["dbus-update-activation-environment", "--systemd"]);
    dbus.extend(names.iter().map(OsString::from));
    let mut steps = vec![
        s(&["systemctl", "--user", "stop", "yggdrasil-session.target"]),
        s(&["systemctl", "--user", "stop", "graphical-session.target"]),
        s(&["systemctl", "--user", "stop", UNITS]),
        s(&["systemctl", "--user", "reset-failed"]),
        import,
        dbus,
    ];
    let unit = |name: &str, again: bool| {
        let mut c = s(&["systemd-run", "--user", "--collect", "--quiet"]);
        c.push(format!("--unit={name}").into());
        if again {
            c.extend(s(&["-p", "Restart=on-failure"]));
        }
        for (k, v) in env {
            let mut e = OsString::from(format!("--setenv={k}="));
            e.push(v);
            c.push(e);
        }
        c
    };
    for (name, program) in programs {
        let mut c = unit(name, true);
        c.push(program.as_os_str().to_owned());
        steps.push(c);
    }
    if let Some(menu) = menu {
        let mut c = unit(MENU_UNIT, false);
        c.extend(menu.iter().cloned());
        steps.push(c);
    }
    steps
}

/// The proven copy of this program runs the session, when there is one and this is not it (nor was started by it).
pub fn hands_over(me: &Path, kept_self: &Path, handed: bool) -> bool {
    !handed && kept_self != me && is_executable(kept_self)
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn var(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

/// A line in the user journal under this program's tag (on standard error when there is no journal).
fn say(msg: &str) {
    let ok = Command::new("systemd-cat")
        .args(["-t", ME, "echo", msg])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("{ME}: {msg}");
    }
}

fn quiet(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The kept copy's place and who must own it: root's in /var/lib, or a test's.
fn kept_place() -> (PathBuf, u32) {
    match var("YGGDRASIL_SAFE_KEPT") {
        // SAFETY: getuid cannot fail
        Some(p) => (PathBuf::from(p), unsafe { libc::getuid() }),
        None => (PathBuf::from(known_good::KEPT), 0),
    }
}

// ---- the network -------------------------------------------------------------------------------------------------------

/// Networking as NetworkManager has it: on, off, or not known (no NetworkManager).
fn networking() -> Option<bool> {
    match run::output(Command::new("nmcli").arg("networking").stdin(Stdio::null())).as_slice() {
        b"enabled" => Some(true),
        b"disabled" => Some(false),
        _ => None,
    }
}

/// The note that Safe Mode switched networking off, so it is switched back on (NetworkManager remembers "off" over a restart).
fn network_note() -> PathBuf {
    run::xdg("XDG_STATE_HOME", ".local/state").join("yggdrasil/safe-network-off")
}

/// Whether Heimdall's sign-in gate says it holds networking off (its `get`: one JSON line with `"gated":true`).
pub fn gate_holds(answer: &[u8]) -> bool {
    String::from_utf8_lossy(answer).split_whitespace().collect::<String>().contains("\"gated\":true")
}

/// Whether the gate found a disk of the system on the network (`"disk":{...}`). It says null too when it never had to look.
pub fn gate_found_disk(answer: &[u8]) -> bool {
    String::from_utf8_lossy(answer).split_whitespace().collect::<String>().contains("\"disk\":{")
}

fn gate_says() -> Vec<u8> {
    run::output(Command::new("heimdall-net-gate").arg("get").stdin(Stdio::null()).stderr(Stdio::null()))
}

/// The disk on the network that this computer uses, in words for the journal. With one, `nmcli networking` is never switched here,
/// off or on: both can take the disk's address, and the computer freezes.
fn network_disk(gate: &[u8]) -> Option<String> {
    let root = var("YGGDRASIL_SAFE_ROOT").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    let home = PathBuf::from(var("HOME").unwrap_or_default());
    let home = home.canonicalize().unwrap_or(home);
    netdisk::used(&root, &home).or_else(|| gate_found_disk(gate).then(|| "found by Heimdall's gate".into()))
}

/// Networking off, when it is on; noted first, so it is switched back on whatever happens to this session.
fn network_off() {
    let mut gate = gate_says();
    if let Some(disk) = network_disk(&gate) {
        say(&format!("the network is left as it is: this computer uses a disk on it ({disk}) and would freeze without it"));
        return;
    }
    // Where Heimdall's gate keeps the network off until someone signs in, it switches networking on a moment after this session's
    // sign-in. Waited for here, three seconds at most, so that it does not undo Safe Mode's own switch right after it.
    for _ in 0..30 {
        if !gate_holds(&gate) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        gate = gate_says();
    }
    if networking() != Some(true) {
        return;
    }
    let note = network_note();
    if let Some(d) = note.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&note, "");
    quiet("nmcli", &["networking", "off"]);
}

/// Networking back on, when Safe Mode switched it off (this session, or one that a power cut ended). True when it did.
pub fn network_back() -> bool {
    let note = network_note();
    if !note.exists() {
        return false;
    }
    if let Some(disk) = network_disk(&gate_says()) {
        // (a disk that was not there, or not seen, when the note was written)
        if networking() == Some(true) {
            let _ = std::fs::remove_file(&note);
        } else {
            say(&format!("networking is not switched back on: this computer uses a disk on the network ({disk}) and could freeze"));
        }
        return false;
    }
    quiet("nmcli", &["networking", "on"]);
    let _ = std::fs::remove_file(&note);
    true
}

// ---- the session -------------------------------------------------------------------------------------------------------

/// The compositor on the hardware with this program's autostart: its exit status and how long it ran.
fn compositor(me: &Path) -> (i32, u64) {
    let start = Instant::now();
    let status = Command::new("systemd-cat")
        .args(["-t", "yggdrasil-compositor", "yggdrasil-compositor", "--drm", "--run"])
        .arg(me)
        .arg("autostart")
        .status()
        .map(run::code)
        .unwrap_or(127);
    (status, start.elapsed().as_secs())
}

fn session(network: bool) -> i32 {
    let (kept_dir, owner) = kept_place();
    let kept = known_good::kept(&kept_dir, owner);
    let kept_bin = kept.as_ref().map(|_| known_good::bin(&kept_dir));
    let me = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(ME));
    if let Some(bin) = &kept_bin {
        let kept_self = bin.join(ME);
        if hands_over(&me, &kept_self, var("YGGDRASIL_SAFE_HANDED").is_some()) {
            // (a copy from before YGG-859 would switch the network off, in the session or from its menu)
            if let Some(disk) = network_disk(&gate_says()) {
                say(&format!("the installed {ME} runs this session: this computer uses a disk on the network ({disk}), which a kept one may not know of"));
            } else {
                let e = Command::new(&kept_self).args(std::env::args_os().skip(1)).env("YGGDRASIL_SAFE_HANDED", "1").exec();
                say(&format!("the kept copy of {ME} could not start ({e}): the installed one goes on"));
            }
        }
    }
    let runtime = run::runtime_dir();
    let mine = runtime.join(ME);
    let _ = std::fs::remove_dir_all(&mine);
    let config = mine.join("config");
    if let Err(e) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&config) {
        say(&format!("no empty settings folder ({e}): the session cannot start"));
        return 1;
    }
    let setup = Setup {
        kept_bin,
        path: var("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin".into()),
        config,
        settings: run::xdg("XDG_CONFIG_HOME", ".config"),
        network,
        mesa: Path::new(MESA_EGL).exists(),
    };
    for (k, v) in environment(&setup) {
        std::env::set_var(k, v);
    }
    if !network {
        network_off();
    }
    let after_file = own_session::begins();
    say(&match &kept {
        Some(k) => format!("Safe Mode with the copy kept {} ({} programs)", when(k.when), k.programs.len()),
        None => "Safe Mode with the installed programs: no copy has been kept yet".into(),
    });

    let (mut status, mut ran) = compositor(&me);
    // (a restart or shut-down that was chosen by then is done below, not after another session)
    if status != 0 && ran < EARLY_SECS && !after_file.exists() {
        say(&format!("the compositor could not start with software drawing (status {status}): once more with the graphics driver"));
        for k in SOFTWARE {
            std::env::remove_var(k);
        }
        (status, ran) = compositor(&me);
    }
    say(&format!("the compositor ended after {ran} s (status {status})"));

    let _ = Command::new("systemctl").args(["--user", "stop", UNITS]).stderr(Stdio::null()).status();
    let _ = Command::new("systemctl").args(["--user", "unset-environment", "WAYLAND_DISPLAY", "DISPLAY"]).stderr(Stdio::null()).status();
    if network_back() {
        say("networking is switched back on");
    }
    let _ = std::fs::remove_dir_all(&mine);

    own_session::ended(&after_file, say);
    0
}

/// `yggdrasil-safe autostart`: run by the compositor as its first program, with the display set.
fn autostart() -> i32 {
    let programs: Vec<(&str, PathBuf)> = PROGRAMS.iter().filter_map(|(unit, program)| Some((*unit, run::which(program)?))).collect();
    let env: Vec<(&str, OsString)> = FOR_PROGRAMS.iter().filter_map(|k| Some((*k, var(k)?))).collect();
    let me = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(ME));
    let menu =
        TERMINALS.iter().find_map(|t| run::which(t)).map(|t| vec![t.into_os_string(), "-e".into(), me.into_os_string(), "menu".into()]);
    if menu.is_none() {
        say("no terminal is installed: the menu is not opened (run `yggdrasil-safe menu` in any terminal)");
    }
    for step in autostart_steps(&programs, &env, menu.as_deref()) {
        let _ = Command::new(&step[0]).args(&step[1..]).stdin(Stdio::null()).status();
    }
    let display = var("WAYLAND_DISPLAY").unwrap_or_default();
    say(&format!("autostart started on {} ({} of {} programs found)", display.to_string_lossy(), programs.len(), PROGRAMS.len()));
    0
}

// ---- the menu ----------------------------------------------------------------------------------------------------------

/// What the menu shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// In a Safe Mode session (the menu also runs outside one, on a console or in any terminal).
    pub safe: bool,
    /// The kept copy: when it was kept (as text) and how.
    pub copy: Option<(String, How)>,
    pub network: Option<bool>,
    /// This computer uses a disk on the network, so the network is not switched here.
    pub network_disk: bool,
    /// The operating system offers a way to undo the last update.
    pub undo: bool,
    /// The person has settings of the desktop to set aside.
    pub settings: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Undo,
    Network,
    Terminal,
    Defaults,
    Restart,
    Close,
}

pub fn menu_text(v: &View) -> String {
    let mut out = String::from(if v.safe { "Yggdrasil: Safe Mode\n\n" } else { "Yggdrasil: Safe Mode menu (you're not in Safe Mode)\n\n" });
    out += &match &v.copy {
        Some((when, How::Proven)) => format!("  Safe Mode uses the last version of the desktop that worked, saved {when}.\n"),
        Some((when, How::ByHand)) => format!("  Safe Mode uses a version of the desktop that was saved manually, {when}.\n"),
        None => "  No version of the desktop has been saved yet, so Safe Mode uses the installed one, with default settings.\n".to_string(),
    };
    if v.safe {
        out += "  Settings are at their defaults and startup apps are off. Your own settings aren't affected.\n";
    }
    out += match v.network {
        Some(true) if v.network_disk => {
            "  The network is on. It can't be turned off here because your computer uses a disk on the network.\n"
        }
        Some(false) if v.network_disk => {
            "  The network is off. It can't be turned on here because your computer uses a disk on the network.\n"
        }
        Some(true) => "  The network is on.\n",
        Some(false) => "  The network is off.\n",
        None => "  Can't tell if the network is on (NetworkManager isn't available).\n",
    };
    out += "\n";
    // without the operating system's way to undo an update (its recovery integration) the entry is not there at all
    if v.undo {
        out += "  1  Undo the last update (restores the system to just before it)\n";
    }
    out += match v.network {
        Some(_) if v.network_disk => "",
        Some(true) => "  2  Turn off the network\n",
        Some(false) => "  2  Turn on the network\n",
        None => "  2  Turn the network on or off (not available)\n",
    };
    out += "  3  Open a terminal\n";
    out += if v.settings {
        "  4  Reset desktop settings (from your next login; your current ones are saved in a dated folder)\n"
    } else {
        "  4  Reset desktop settings (nothing to reset)\n"
    };
    out += "  5  Restart normally\n";
    out += "  q  Close this menu\n";
    out
}

/// What a typed line asks for; nothing for anything else, and for what cannot be done now.
pub fn choice(line: &str, v: &View) -> Option<Choice> {
    match line.trim() {
        "1" if v.undo => Some(Choice::Undo),
        "2" if v.network.is_some() && !v.network_disk => Some(Choice::Network),
        "3" => Some(Choice::Terminal),
        "4" if v.settings => Some(Choice::Defaults),
        "5" => Some(Choice::Restart),
        "q" | "Q" => Some(Choice::Close),
        _ => None,
    }
}

/// A time (seconds since 1970) as local date and time.
fn when(secs: u64) -> String {
    // SAFETY: localtime_r into a zeroed tm, strftime into a buffer of the size given, the format a C string literal
    unsafe {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        let mut buf = [0u8; 64];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c"%Y-%m-%d %H:%M".as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// The operating system's way to undo the last update (a `recovery` integration file's `undo_update`, run with pkexec).
fn undo_command() -> Option<Vec<String>> {
    yggdrasil_conf::integrations::first("recovery")?.command("undo_update")
}

/// The desktop's settings of the person (not Safe Mode's empty ones).
fn settings_folder() -> PathBuf {
    var("YGGDRASIL_SAFE_SETTINGS").map(PathBuf::from).unwrap_or_else(|| run::xdg("XDG_CONFIG_HOME", ".config")).join("yggdrasil")
}

fn view() -> View {
    let (kept_dir, owner) = kept_place();
    View {
        safe: var("YGGDRASIL_SAFE").is_some(),
        copy: known_good::kept(&kept_dir, owner).map(|k| (when(k.when), k.how)),
        network: networking(),
        network_disk: network_disk(&gate_says()).is_some(),
        undo: undo_command().is_some(),
        settings: settings_folder().is_dir(),
    }
}

fn ask(question: &str) -> Option<String> {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(n) if n > 0 => Some(line.trim().to_string()),
        _ => None,
    }
}

/// A program started from the menu in the desktop, as a unit of its own with Safe Mode's variables: the menu runs in a
/// terminal window, and what it starts must not end with that window (the careful log-out closes it, and the user manager
/// then ends everything left in the menu's unit). False when it could not be started that way.
fn detached(cmd: &[OsString]) -> bool {
    let mut c = Command::new("systemd-run");
    c.args(["--user", "--collect", "--quiet"]);
    for k in FOR_PROGRAMS {
        if let Some(v) = var(k) {
            let mut e = OsString::from(format!("--setenv={k}="));
            e.push(v);
            c.arg(e);
        }
    }
    c.args(cmd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Said before the undo asks for the password. The desktop's box asks for one account's; without it (a console) pkexec asks in
/// the terminal, and where there are several administrators for a number first: the first one's is not always the reader's.
const UNDO_WORDS: &str = "This restores your system to just before its last update. Anything\n\
    installed since then is removed too. You need an administrator's\n\
    password. If you see a numbered list of accounts, type the number\n\
    of the one you want to use, then its password.\n";

fn menu() -> i32 {
    let graphical = var("WAYLAND_DISPLAY").is_some();
    loop {
        let v = view();
        println!("\n{}", menu_text(&v));
        let Some(line) = ask("Your choice: ") else { return 0 };
        match choice(&line, &v) {
            Some(Choice::Undo) => {
                if let Some(cmd) = undo_command() {
                    println!("\n{UNDO_WORDS}");
                    let ok = Command::new("pkexec").args(&cmd).status().is_ok_and(|s| s.success());
                    println!("{}", if ok { "Done." } else { "The update wasn't undone." });
                }
            }
            Some(Choice::Network) => {
                if v.network == Some(true) {
                    network_off();
                } else if !network_back() && network_disk(&gate_says()).is_none() {
                    quiet("nmcli", &["networking", "on"]);
                }
            }
            Some(Choice::Terminal) => {
                let terminal = TERMINALS.iter().find_map(|t| run::which(t)).filter(|_| graphical);
                if !terminal.is_some_and(|t| detached(&[t.into_os_string()])) {
                    println!("Type exit to come back to this menu.");
                    let _ = Command::new(var("SHELL").unwrap_or_else(|| "/bin/sh".into())).status();
                }
            }
            Some(Choice::Defaults) => {
                let from = settings_folder();
                let mut name = from.clone().into_os_string();
                name.push(format!(".before-safe-mode-{}", run::local_time("%Y-%m-%d-%H%M%S")));
                if ask("Type yes to reset desktop settings: ").as_deref() == Some("yes") {
                    match std::fs::rename(&from, &name) {
                        Ok(()) => println!("Desktop settings reset. Your old ones are in {}", name.to_string_lossy()),
                        Err(e) => println!("Couldn't reset desktop settings: {e}"),
                    }
                }
            }
            Some(Choice::Restart) => {
                // in the desktop: the careful log-out (every window is asked to close first), then the restart
                let logout = run::which("yggdrasil-logout").filter(|_| graphical);
                if logout.is_some_and(|l| detached(&[l.into_os_string(), "reboot".into()])) {
                    return 0;
                }
                // what the last update left: in the desktop a box asks about it. (While something holds, the restart is refused.)
                if let Some(note) = hold::note().filter(|_| !matches!(hold::ask(What::Shutdown), Answer::Held(_))) {
                    println!("\n{}", note.lines());
                    if ask("Type yes to restart anyway: ").as_deref() != Some("yes") {
                        continue;
                    }
                }
                let systemctl = var("YGGDRASIL_SYSTEMCTL").unwrap_or_else(|| "systemctl".into());
                if Command::new(systemctl).arg("reboot").status().is_ok_and(|s| s.success()) {
                    return 0;
                }
                println!("Couldn't restart. {}", hold::refused(What::Shutdown));
            }
            Some(Choice::Close) => return 0,
            None => println!("Not available: {}", line.trim()),
        }
    }
}

// ---- the kept copy -----------------------------------------------------------------------------------------------------

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `yggdrasil-safe keep [--if-proven]`, as root. The hook's `--if-proven` never fails (an update must not stop for it).
fn keep(if_proven: bool) -> i32 {
    // SAFETY: geteuid cannot fail
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("{ME}: this needs an administrator");
        return if if_proven { 0 } else { 1 };
    }
    let (installed, kept) = (Path::new(known_good::INSTALLED), Path::new(known_good::KEPT));
    if if_proven {
        if known_good::same(installed, kept) {
            return 0;
        }
        let users = known_good::users_in(&std::fs::read_to_string("/etc/passwd").unwrap_or_default());
        if !known_good::proven_by_someone(&known_good::identities(installed), &users) {
            println!("Kept the desktop saved earlier for Safe Mode: nobody has used the installed one for ten minutes yet");
            return 0;
        }
    }
    let made = kept.parent().map_or(Ok(()), |d| std::fs::DirBuilder::new().recursive(true).mode(0o755).create(d));
    match made.and_then(|()| known_good::keep(installed, kept, if if_proven { How::Proven } else { How::ByHand }, now())) {
        Ok(n) => {
            println!("Saved the installed desktop for Safe Mode ({n} programs)");
            0
        }
        Err(e) => {
            eprintln!("{ME}: couldn't save the desktop for Safe Mode: {e}");
            if if_proven {
                0
            } else {
                1
            }
        }
    }
}

fn status() -> i32 {
    let (kept_dir, owner) = kept_place();
    match known_good::kept(&kept_dir, owner) {
        Some(k) => println!(
            "Saved {} ({}): {}",
            when(k.when),
            if k.how == How::Proven { "the last version that worked" } else { "manually" },
            k.programs.join(" ")
        ),
        None => println!("No version of the desktop has been saved, so Safe Mode uses the installed one"),
    }
    0
}

pub fn main() -> ! {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match a.as_slice() {
        ["session"] => session(false),
        ["session", "--network"] => session(true),
        ["autostart"] => autostart(),
        ["menu"] => menu(),
        ["keep"] => keep(false),
        ["keep", "--if-proven"] => keep(true),
        ["status"] => status(),
        _ => {
            eprintln!("usage: {ME} session [--network] | menu | status | keep [--if-proven]");
            2
        }
    };
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gates_answer_says_whether_it_holds_the_network() {
        // Heimdall's own lines (its docs/NET_GATE.md)
        assert!(gate_holds(br#"{"connect_before_signin":false,"source":"setting","signed_in":true,"gated":true}"#));
        assert!(gate_holds(b"{ \"gated\": true }"));
        for free in [
            &br#"{"connect_before_signin":false,"source":"os","signed_in":true,"gated":false}"#[..],
            br#"{"gated":null}"#,
            b"",
            b"heimdalld: unknown command",
        ] {
            assert!(!gate_holds(free), "{}", String::from_utf8_lossy(free));
        }
    }

    #[test]
    fn the_gates_answer_says_whether_it_found_a_disk_on_the_network() {
        let with = br#"{"connect_before_signin":false,"gated":false,"held":null,"disk":{"kept":["eth0"],"limited":true,"unclear":[]}}"#;
        assert!(gate_found_disk(with) && !gate_holds(with));
        for none in [&br#"{"gated":true,"held":{"in":"disk","why":null},"disk":null}"#[..], br#"{"gated":true}"#, b""] {
            assert!(!gate_found_disk(none), "{}", String::from_utf8_lossy(none));
        }
    }

    fn setup(kept: bool, network: bool, mesa: bool) -> Setup {
        Setup {
            kept_bin: kept.then(|| PathBuf::from("/var/lib/yggdrasil/known-good/usr/bin")),
            path: "/usr/local/bin:/usr/bin".into(),
            config: "/run/user/1000/yggdrasil-safe/config".into(),
            settings: "/home/ann/.config".into(),
            network,
            mesa,
        }
    }
    fn get<'a>(env: &'a [(&'static str, OsString)], key: &str) -> Option<&'a str> {
        env.iter().find(|(k, _)| *k == key).and_then(|(_, v)| v.to_str())
    }

    #[test]
    fn the_kept_copy_comes_first_and_settings_are_an_empty_folder() {
        let e = environment(&setup(true, false, true));
        assert_eq!(get(&e, "PATH"), Some("/var/lib/yggdrasil/known-good/usr/bin:/usr/local/bin:/usr/bin"));
        assert_eq!(get(&e, "XDG_CONFIG_HOME"), Some("/run/user/1000/yggdrasil-safe/config"));
        assert_eq!(get(&e, "YGGDRASIL_SAFE_SETTINGS"), Some("/home/ann/.config"));
        assert_eq!(get(&e, "YGGDRASIL_SAFE"), Some("1"));
        assert_eq!(get(&e, "XDG_CURRENT_DESKTOP"), Some("Yggdrasil-Compositor:Yggdrasil"));
        // software drawing, for the compositor and for programs
        assert_eq!(get(&e, "YGGDRASIL_COMPOSITOR_RENDERER"), Some("pixman"));
        assert_eq!(get(&e, "LIBGL_ALWAYS_SOFTWARE"), Some("1"));
        assert_eq!(get(&e, "__EGL_VENDOR_LIBRARY_FILENAMES"), Some(MESA_EGL));
        assert!(e.iter().all(|(k, _)| !k.contains("NVD") && !k.contains("LIBVA")), "no graphics driver's variables");
        for k in SOFTWARE {
            assert!(get(&e, k).is_some(), "{k} is what the retry takes back");
        }
        // no copy: the installed programs; no Mesa: nothing pointed at it; with the network: said so
        let e = environment(&setup(false, true, false));
        assert_eq!(get(&e, "PATH"), Some("/usr/local/bin:/usr/bin"));
        assert_eq!(get(&e, "YGGDRASIL_SAFE"), Some("network"));
        assert_eq!(get(&e, "__EGL_VENDOR_LIBRARY_FILENAMES"), None);
    }

    #[test]
    fn the_autostart_starts_only_the_sessions_own_programs() {
        let env = [("XDG_CONFIG_HOME", OsString::from("/run/x/config")), ("YGGDRASIL_SAFE", OsString::from("1"))];
        let programs = [
            ("yggdrasil-safe-panel", PathBuf::from("/kept/yggdrasil-panel")),
            ("yggdrasil-safe-idle", PathBuf::from("/usr/bin/yggdrasil-idle")),
        ];
        let menu: Vec<OsString> = ["/usr/bin/foot", "-e", "/usr/bin/yggdrasil-safe", "menu"].iter().map(OsString::from).collect();
        let steps = autostart_steps(&programs, &env, Some(&menu));
        let words: Vec<String> = steps.iter().map(|s| s.iter().map(|w| w.to_string_lossy()).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(words[0], "systemctl --user stop yggdrasil-session.target");
        assert_eq!(words[1], "systemctl --user stop graphical-session.target");
        assert_eq!(words[2], "systemctl --user stop yggdrasil-safe-*.service");
        assert_eq!(words[3], "systemctl --user reset-failed");
        assert!(words[4].starts_with("systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP "), "{}", words[4]);
        assert!(
            words[5].starts_with("dbus-update-activation-environment --systemd WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP "),
            "{}",
            words[5]
        );
        // the empty settings folder and the kept copy's PATH never reach the user manager, which outlives the session
        for handed in &words[..6] {
            assert!(!handed.contains("XDG_CONFIG_HOME") && !handed.contains("PATH") && !handed.contains("--all"), "{handed}");
        }
        assert_eq!(
            words[6],
            "systemd-run --user --collect --quiet --unit=yggdrasil-safe-panel -p Restart=on-failure --setenv=XDG_CONFIG_HOME=/run/x/config \
             --setenv=YGGDRASIL_SAFE=1 /kept/yggdrasil-panel"
        );
        assert!(words[7].ends_with(" /usr/bin/yggdrasil-idle"), "{}", words[7]);
        assert_eq!(
            words[8],
            "systemd-run --user --collect --quiet --unit=yggdrasil-safe-menu --setenv=XDG_CONFIG_HOME=/run/x/config --setenv=YGGDRASIL_SAFE=1 \
             /usr/bin/foot -e /usr/bin/yggdrasil-safe menu"
        );
        assert_eq!(words.len(), 9, "no session target, no autostart folder");
        assert!(words.iter().all(|w| !w.contains("start yggdrasil-session.target") && !w.contains("xdg-desktop-autostart")));
        assert_eq!(autostart_steps(&programs, &env, None).len(), 8, "no terminal: no menu");
    }

    #[test]
    fn the_menu_says_what_runs_and_offers_only_what_can_be_done() {
        let mut v = View {
            safe: true,
            copy: Some(("2026-11-29 14:05".into(), How::Proven)),
            network: Some(false),
            network_disk: false,
            undo: true,
            settings: true,
        };
        let t = menu_text(&v);
        assert!(t.starts_with("Yggdrasil: Safe Mode\n"), "{t}");
        assert!(t.contains("the last version of the desktop that worked, saved 2026-11-29 14:05"), "{t}");
        assert!(t.contains("The network is off.") && t.contains("2  Turn on the network\n"), "{t}");
        assert!(
            t.contains("1  Undo the last update (restores the system to just before it)\n") && t.contains("5  Restart normally\n"),
            "{t}"
        );
        assert_eq!(choice("1\n", &v), Some(Choice::Undo));
        assert_eq!(choice(" 2 ", &v), Some(Choice::Network));
        assert_eq!(choice("3", &v), Some(Choice::Terminal));
        assert_eq!(choice("4", &v), Some(Choice::Defaults));
        assert_eq!(choice("5", &v), Some(Choice::Restart));
        assert_eq!(choice("q", &v), Some(Choice::Close));
        assert_eq!(choice("", &v), None);
        assert_eq!(choice("rm -rf /", &v), None);
        // a disk on the network: said, and no entry 2
        v.network_disk = true;
        for (on, words) in [
            (true, "  The network is on. It can't be turned off here because your computer uses a disk on the network.\n"),
            (false, "  The network is off. It can't be turned on here because your computer uses a disk on the network.\n"),
        ] {
            v.network = Some(on);
            let t = menu_text(&v);
            assert!(t.contains(words) && !t.contains("\n  2  ") && t.contains("\n  3  "), "{t}");
            assert_eq!(choice("2", &v), None);
        }
        v = View { safe: false, copy: None, network: None, network_disk: false, undo: false, settings: false };
        let t = menu_text(&v);
        assert!(t.contains("you're not in Safe Mode") && t.contains("No version of the desktop has been saved yet"), "{t}");
        assert!(!t.contains("Undo") && !t.contains("  1  "), "no way to undo an update: no entry 1: {t}");
        assert!(t.contains("(not available)") && t.contains("(nothing to reset)"), "{t}");
        assert_eq!(choice("1", &v), None);
        assert_eq!(choice("2", &v), None);
        assert_eq!(choice("4", &v), None);
        assert_eq!(choice("5", &v), Some(Choice::Restart));
        v.copy = Some(("2026-11-29 14:05".into(), How::ByHand));
        assert!(menu_text(&v).contains("saved manually, 2026-11-29 14:05"));
    }

    #[test]
    fn the_proven_copy_of_this_program_runs_the_session_once() {
        let me = std::env::current_exe().unwrap();
        assert!(hands_over(Path::new("/usr/bin/yggdrasil-safe"), &me, false), "a kept copy that can run");
        assert!(!hands_over(&me, &me, false), "this is the kept copy");
        assert!(!hands_over(Path::new("/usr/bin/yggdrasil-safe"), &me, true), "started by it already");
        assert!(!hands_over(Path::new("/usr/bin/yggdrasil-safe"), Path::new("/nonexistent/yggdrasil-safe"), false));
    }

    #[test]
    fn a_time_is_local_date_and_time() {
        let s = when(1_700_000_000);
        assert_eq!(s.len(), 16, "{s}");
        assert!(s.starts_with("2023-11-1"), "{s}");
    }
}
