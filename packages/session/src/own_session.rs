//! yggdrasil-compositor-session: Yggdrasil's session on its own compositor, started by the login screen
//! (yggdrasil-compositor.desktop in /usr/share/wayland-sessions). The compositor drives the screens itself (`--drm`, through
//! logind) and runs `yggdrasil-compositor-session --autostart` as its first program, which hands the environment to systemd and
//! D-Bus and starts yggdrasil-session.target, which starts the autostart folder (the panel, the idle watch and lock, the
//! password box, the battery and tablet watches). When the compositor ends, the session's units are stopped.
//!
//! When the compositor does not start, the session ends and the login screen is back: its Safe Mode entries start the desktop
//! that last worked (safe.rs). Its log: the user journal, `journalctl --user -t yggdrasil-compositor-session -t
//! yggdrasil-compositor`.
//!
//! For a test from inside another desktop: YGGDRASIL_COMPOSITOR (a stand-in for the compositor), YGGDRASIL_SYSTEMCTL (a stand-in for the system's `systemctl reboot|poweroff`),
//! YGGDRASIL_OWN_PANEL (this session's own panel build) and YGGDRASIL_SESSION_TEST=1 (the user manager is left alone: the
//! session's units are not stopped at the end).
//!
//! Safe Mode's part here (known_good.rs, safe.rs): a session that runs the installed programs (no stand-in, no own panel
//! build) marks them good once the desktop has run ten minutes (YGGDRASIL_PROVEN_SECS: another time, for a test), and any
//! session switches networking back on when a Safe Mode session without network could not do it itself (a power cut).
//!
//! It replaces the shell script of the same name (packages/compositor/session), with the same steps in the same order.
//! `--check` lists what it would set and start and starts nothing.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

const ME: &str = "yggdrasil-compositor-session";
const NVIDIA: &str = "/proc/driver/nvidia/version";
/// This session's own panel build, when one is installed (install-session.sh puts it here).
const OWN_PANEL: &str = "/usr/local/lib/yggdrasil-own/yggdrasil-panel";
/// A desktop that has run this long with the installed programs has shown that they work.
const PROVEN_SECS: u64 = 600;

/// The session's environment, in the order the script exported it.
pub fn environment(nvidia: bool) -> Vec<(&'static str, &'static str)> {
    let mut v = vec![
        // Yggdrasil-Compositor first: the portal reads its routing from yggdrasil-compositor-portals.conf (screen sharing is
        // Yggdrasil's own); programs still find Yggdrasil in the list
        ("XDG_CURRENT_DESKTOP", "Yggdrasil-Compositor:Yggdrasil"),
        ("XDG_SESSION_DESKTOP", "yggdrasil"),
        ("XDG_SESSION_TYPE", "wayland"),
        ("QT_QPA_PLATFORM", "wayland;xcb"),
        ("GDK_BACKEND", "wayland,x11"),
        ("MOZ_ENABLE_WAYLAND", "1"),
        ("ELECTRON_OZONE_PLATFORM_HINT", "auto"),
        // Chromium and every Electron app choose their password store by the desktop's name and know no "Yggdrasil", so
        // they kept passwords and sign-ins in plain files (the Claude app: "safeStorage not available"). Their last
        // fallback is this old GNOME variable: with it they use the Secret Service (gnome-keyring), as on GNOME, with no
        // flag per app (YGG-201). xdg-open reads it too and then opens files with `gio open` (the same mimeapps.list);
        // Qt does not choose its theme by it here (QT_QPA_PLATFORMTHEME is set). gnome-session sets the same value.
        ("GNOME_DESKTOP_SESSION_ID", "this-is-deprecated"),
    ];
    // NVIDIA's driver: video decoding through it (VA-API's nvidia driver, its direct backend) and GLX through NVIDIA's library
    if nvidia {
        v.extend([("LIBVA_DRIVER_NAME", "nvidia"), ("__GLX_VENDOR_LIBRARY_NAME", "nvidia"), ("NVD_BACKEND", "direct")]);
    }
    v
}

/// What the session sets only when the person has not set it themselves (a platform theme of their own choice stays).
pub const UNLESS_SET: [(&str, &str); 2] = [
    // Qt programs follow Yggdrasil's dark or light and accent through the desktop portal (Qt's own platform theme, no theme
    // plugin needed); without it they are plain light grey
    ("QT_QPA_PLATFORMTHEME", "xdgdesktopportal"),
    // Java's windows under XWayland stay blank without it on a compositor that does not put windows inside a frame of its own
    ("_JAVA_AWT_WM_NONREPARENTING", "1"),
];

/// MangoHud's variable for its settings file (gamestats.rs).
pub const GAME_STATS: &str = "MANGOHUD_CONFIGFILE";

/// The autostart, once the compositor's sockets exist, in order: each a command. A session that ended without its cleanup
/// (killed, or the login screen restarted) can leave graphical-session.target and yggdrasil-session.target active with their
/// programs gone, and starting an active target starts nothing (no panel: a black screen, YGG-91): so whatever is left is
/// stopped first. With this session's own panel build (a developer's, in /usr/local), the autostart folder's panel (the
/// packaged one) is stopped and the own one runs.
pub fn autostart_steps(nvidia: bool, own_panel: Option<&Path>, game_stats: bool) -> Vec<Vec<OsString>> {
    let s = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
    let mut import = s(&["systemctl", "--user", "import-environment", "WAYLAND_DISPLAY", "DISPLAY"]);
    import.extend(environment(nvidia).into_iter().chain(UNLESS_SET).map(|(k, _)| OsString::from(k)));
    // the game stats' look, when the session or the person named one (gamestats.rs)
    if game_stats {
        import.push(GAME_STATS.into());
    }
    let mut steps = vec![
        s(&["systemctl", "--user", "stop", "graphical-session.target"]),
        s(&["systemctl", "--user", "reset-failed"]),
        import,
        s(&["dbus-update-activation-environment", "--systemd", "--all"]),
        s(&["systemctl", "--user", "start", "yggdrasil-session.target"]),
    ];
    if let Some(p) = own_panel {
        steps.push(s(&["systemctl", "--user", "stop", "app-yggdrasil*panel@autostart.service"]));
        let mut run = s(&[
            "systemd-run",
            "--user",
            "--unit=yggdrasil-own-panel",
            "--collect",
            "-p",
            "PartOf=graphical-session.target",
            "-p",
            "Restart=on-failure",
        ]);
        run.push(p.as_os_str().to_owned());
        steps.push(run);
    }
    steps
}

/// What comes after the compositor ended: a restart or shut-down asked for from the session, or nothing.
#[derive(Debug, PartialEq)]
pub enum After {
    Systemctl(&'static str),
    Nothing,
}

/// `asked`: the after-session note (yggdrasil-logout writes "reboot" or "poweroff"); anything else is no order.
pub fn after(asked: Option<&[u8]>) -> After {
    let asked: Option<Vec<u8>> = asked.map(|a| a.iter().copied().filter(|&b| b != 0 && b != b'\n').collect());
    match asked.as_deref() {
        Some(b"reboot") => After::Systemctl("reboot"),
        Some(b"poweroff") => After::Systemctl("poweroff"),
        _ => After::Nothing,
    }
}

/// This session runs the installed programs, so it may mark them good: no stand-in for the compositor, no own panel build,
/// and the compositor found (`found`, as PATH gives it, links followed) is the installed one.
pub fn runs_installed(stand_in: bool, own_panel: bool, found: Option<&Path>, installed: &Path) -> bool {
    !stand_in && !own_panel && found.is_some_and(|f| f == installed.join(crate::known_good::COMPOSITOR))
}

/// The installed programs as they are now, marked good in `secs` seconds if this session still runs then.
fn mark_when_proven(secs: u64) {
    let Some(home) = var("HOME").map(PathBuf::from) else { return };
    let ids = crate::known_good::identities(Path::new(crate::known_good::INSTALLED));
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        match crate::known_good::write_mark(&home, &ids) {
            Ok(()) => say(&format!("the desktop has run {secs} s: its {} programs are marked good for Safe Mode", ids.len())),
            Err(e) => say(&format!("the programs could not be marked good for Safe Mode: {e}")),
        }
    });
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

/// The runtime folder (where the session's after-session note is left).
fn runtime() -> PathBuf {
    var("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| {
        // SAFETY: getuid cannot fail
        PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() }))
    })
}

/// `yggdrasil-compositor-session --autostart`: run by the compositor as its first program, with WAYLAND_DISPLAY and DISPLAY
/// set. The sign-in animation first: yggdrasil-splash covers the screens
/// until the top bar is up or twelve seconds have passed; Settings > Appearance > Boot screen chooses what it shows, or off.
pub fn autostart() -> i32 {
    let _ = Command::new("systemd-cat").args(["-t", "yggdrasil-splash", "yggdrasil-splash"]).stdin(Stdio::null()).spawn();
    let own = var("YGGDRASIL_OWN_PANEL").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(OWN_PANEL));
    let own = is_executable(&own).then_some(own.as_path());
    for step in autostart_steps(Path::new(NVIDIA).exists(), own, var(GAME_STATS).is_some()) {
        let _ = Command::new(&step[0]).args(&step[1..]).stdin(Stdio::null()).status();
    }
    let desktop = var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let display = var("WAYLAND_DISPLAY").unwrap_or_default();
    say(&format!("autostart started for {} on {}", desktop.to_string_lossy(), display.to_string_lossy()));
    0
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `yggdrasil-compositor-session --check`: what the session would set and start, in order, starting nothing (an installer
/// runs it before it trusts a build with a login).
pub fn check_text(nvidia: bool, own_panel: Option<&Path>, compositor: &str) -> String {
    let mut out = String::from("the environment:\n");
    for (k, v) in environment(nvidia) {
        out += &format!("  {k}={v}\n");
    }
    for (k, v) in UNLESS_SET {
        out += &format!("  {k}={v} (unless it is set already)\n");
    }
    out += &format!("  {GAME_STATS}=$XDG_RUNTIME_DIR/yggdrasil-mangohud.conf (unless it is set already, or you have a MangoHud.conf)\n");
    out += &format!("the compositor:\n  systemd-cat -t yggdrasil-compositor {compositor} --drm --run {ME} --autostart\n");
    out += "its first program (--autostart):\n";
    for step in autostart_steps(nvidia, own_panel, true) {
        let words: Vec<String> = step.iter().map(|w| w.to_string_lossy().into_owned()).collect();
        out += &format!("  {}\n", words.join(" "));
    }
    out
}

/// The session: the compositor with its autostart, then what comes after it.
pub fn main() -> ! {
    let asked = std::env::args().nth(1);
    if asked.as_deref() == Some("--autostart") {
        std::process::exit(autostart());
    }
    let nvidia = Path::new(NVIDIA).exists();
    let compositor = var("YGGDRASIL_COMPOSITOR").unwrap_or_else(|| "yggdrasil-compositor".into());
    if asked.as_deref() == Some("--check") {
        let own = var("YGGDRASIL_OWN_PANEL").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(OWN_PANEL));
        let own = is_executable(&own).then_some(own.as_path());
        print!("{}", check_text(nvidia, own, &compositor.to_string_lossy()));
        std::process::exit(0);
    }
    for (k, v) in environment(nvidia) {
        std::env::set_var(k, v);
    }
    for (k, v) in UNLESS_SET {
        if var(k).is_none() {
            std::env::set_var(k, v);
        }
    }
    // game stats in Yggdrasil's look, unless the person named a settings file for them or has one of their own
    if var(GAME_STATS).is_none() {
        if let Some(file) = crate::gamestats::prepare() {
            std::env::set_var(GAME_STATS, file);
        }
    }
    let test = var("YGGDRASIL_SESSION_TEST").is_some();
    // Restart and Shut down: yggdrasil-logout closes every window, writes "reboot" or "poweroff" here and ends the
    // compositor; this does it once the compositor has let go of the screen. A note
    // left from before (a session that never read it) is no order for this one.
    let after_file = runtime().join("yggdrasil-after-session");
    let _ = std::fs::remove_file(&after_file);
    let me = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(ME));
    if crate::safe::network_back() {
        say("networking is switched back on: a Safe Mode session without network ended before it could");
    }
    let own_panel = is_executable(&var("YGGDRASIL_OWN_PANEL").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(OWN_PANEL)));
    let found = crate::run::which(crate::known_good::COMPOSITOR).and_then(|p| p.canonicalize().ok());
    let installed = Path::new(crate::known_good::INSTALLED).canonicalize().unwrap_or_default();
    if !test && runs_installed(var("YGGDRASIL_COMPOSITOR").is_some(), own_panel, found.as_deref(), &installed) {
        mark_when_proven(var("YGGDRASIL_PROVEN_SECS").and_then(|s| s.to_str()?.parse().ok()).unwrap_or(PROVEN_SECS));
    }

    say(&format!("starting {} --drm", compositor.to_string_lossy()));
    let start = Instant::now();
    // systemd-cat runs the compositor with its output in the journal and returns its exit status
    let status = Command::new("systemd-cat")
        .args(["-t", "yggdrasil-compositor"])
        .arg(&compositor)
        .args(["--drm", "--run"])
        .arg(&me)
        .arg("--autostart")
        .status()
        .map(crate::run::code)
        .unwrap_or(127);
    let ran = start.elapsed().as_secs();
    say(&format!("the compositor ended after {ran} s (status {status})"));

    // the session's programs end with it
    if !test {
        // the own panel's unit in a call of its own: systemctl stops nothing at all when one unit it is given is not loaded,
        // and without an own panel build that unit is not (found 2026-11-29: the targets stayed active after a sign-out)
        for units in [&["yggdrasil-own-panel.service"][..], &["yggdrasil-session.target", "graphical-session.target"]] {
            let _ = Command::new("systemctl").args(["--user", "stop"]).args(units).stderr(Stdio::null()).status();
        }
        let _ =
            Command::new("systemctl").args(["--user", "unset-environment", "WAYLAND_DISPLAY", "DISPLAY"]).stderr(Stdio::null()).status();
    }

    let asked = std::fs::read(&after_file).ok();
    if asked.is_some() {
        let _ = std::fs::remove_file(&after_file);
    }
    if let After::Systemctl(what) = after(asked.as_deref()) {
        say(&format!("{what}, now that the session has ended"));
        let systemctl = var("YGGDRASIL_SYSTEMCTL").unwrap_or_else(|| "systemctl".into());
        let _ = Command::new(systemctl).arg(what).status();
    }
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_is_the_scripts() {
        let e = environment(false);
        assert_eq!(e[0], ("XDG_CURRENT_DESKTOP", "Yggdrasil-Compositor:Yggdrasil"));
        assert!(e.iter().all(|(k, _)| !k.contains("NVD")));
        let n = environment(true);
        assert_eq!(n.len(), e.len() + 3);
        assert!(n.contains(&("LIBVA_DRIVER_NAME", "nvidia")));
        // Chromium and Electron apps find the Secret Service (YGG-201)
        assert!(e.contains(&("GNOME_DESKTOP_SESSION_ID", "this-is-deprecated")));
        // Qt programs take the desktop's dark or light and accent from the portal, and Java's windows show under XWayland:
        // both only where the person has not chosen otherwise
        assert!(UNLESS_SET.contains(&("QT_QPA_PLATFORMTHEME", "xdgdesktopportal")));
        assert!(UNLESS_SET.contains(&("_JAVA_AWT_WM_NONREPARENTING", "1")));
        assert!(e.iter().all(|(k, _)| UNLESS_SET.iter().all(|(u, _)| u != k)), "never both forced and left to the person");
        let import: Vec<String> = autostart_steps(false, None, false)[2].iter().map(|w| w.to_string_lossy().into_owned()).collect();
        assert!(
            import.contains(&"QT_QPA_PLATFORMTHEME".to_string()) && import.contains(&"_JAVA_AWT_WM_NONREPARENTING".to_string()),
            "{import:?}"
        );
    }

    #[test]
    fn the_autostart_stops_what_is_left_first_and_hands_the_environment_on() {
        let steps = autostart_steps(true, None, false);
        let words: Vec<String> = steps.iter().map(|s| s.iter().map(|w| w.to_string_lossy()).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(words[0], "systemctl --user stop graphical-session.target");
        assert_eq!(words[1], "systemctl --user reset-failed");
        assert!(words[2].starts_with("systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP "), "{}", words[2]);
        assert!(words[2].contains(" NVD_BACKEND "), "the NVIDIA variables too: {}", words[2]);
        assert_eq!(words[3], "dbus-update-activation-environment --systemd --all");
        assert_eq!(words[4], "systemctl --user start yggdrasil-session.target");
        assert_eq!(words.len(), 5, "no panel swap without the own panel");
        let with_panel = autostart_steps(false, Some(Path::new("/opt/panel")), false);
        let last: Vec<String> = with_panel[with_panel.len() - 1].iter().map(|w| w.to_string_lossy().into_owned()).collect();
        assert_eq!(last.first().map(String::as_str), Some("systemd-run"));
        assert_eq!(last.last().map(String::as_str), Some("/opt/panel"));
        assert!(!with_panel[2].iter().any(|w| w == "NVD_BACKEND"));
    }

    #[test]
    fn only_a_session_on_the_installed_programs_marks_them_good() {
        let installed = Path::new("/usr/bin");
        let there = Path::new("/usr/bin/yggdrasil-compositor");
        assert!(runs_installed(false, false, Some(there), installed));
        assert!(!runs_installed(true, false, Some(there), installed), "a stand-in compositor");
        assert!(!runs_installed(false, true, Some(there), installed), "an own panel build");
        assert!(
            !runs_installed(false, false, Some(Path::new("/usr/local/lib/yggdrasil-own/yggdrasil-compositor")), installed),
            "a local build"
        );
        assert!(!runs_installed(false, false, None, installed));
    }

    #[test]
    fn what_comes_after_the_compositor() {
        assert_eq!(after(Some(b"reboot\n")), After::Systemctl("reboot"));
        assert_eq!(after(Some(b"poweroff\0")), After::Systemctl("poweroff"));
        assert_eq!(after(Some(b"rm -rf /")), After::Nothing, "anything else is no order");
        assert_eq!(after(None), After::Nothing, "a sign-out, or a compositor that failed: the login screen is back");
    }
}
