//! The panel's unit runs only inside a graphical session (YGG-490). systemd makes the unit from the autostart entry
//! (yggdrasil-panel-autostart.desktop, installed as /etc/xdg/autostart/yggdrasil-panel.desktop) and the session's start
//! (yggdrasil-session.target) starts it with the autostart folder. D-Bus starts it too, for a notification sent while nothing
//! serves org.freedesktop.Notifications, and that happens in a text-only login (a tty): there the panel found no display,
//! ended at once, its restarts ran into systemd's start limit and the unit stayed failed. The drop-in
//! (yggdrasil-panel-autostart.conf) has such a start refused.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const DIR: &str = env!("CARGO_MANIFEST_DIR");
/// The unit systemd's generator makes of the entry.
const UNIT: &str = r"app-yggdrasil\x2dpanel@autostart.service";
/// Where systemd's manager is on Arch (and so in CI's container).
const SYSTEMD: &str = "/usr/lib/systemd/systemd";

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", path.as_ref().display()))
}

/// The settings of one section of a unit file (no comments, no blank lines).
fn section(unit: &str, name: &str) -> Vec<String> {
    let mut current = "";
    let mut out = vec![];
    for l in unit.lines().map(str::trim) {
        if l.starts_with('[') {
            current = l;
        } else if current == name && !l.is_empty() && !l.starts_with('#') {
            out.push(l.to_string());
        }
    }
    out
}

#[test]
fn the_drop_in_has_the_panel_wait_for_a_graphical_session_and_never_start_one() {
    let unit = section(&read(format!("{DIR}/yggdrasil-panel-autostart.conf")), "[Unit]");
    assert_eq!(unit, ["Requisite=graphical-session.target", "After=graphical-session.target"]);
}

/// Where the recipe installs `file` (from packages/panel): the path after `$pkgdir`, quotes taken off.
fn installed_as(file: &str) -> String {
    let recipe = read(format!("{DIR}/../pkgbuilds/yggdrasil-panel/PKGBUILD"));
    let line = recipe
        .lines()
        .find(|l| l.trim_start().starts_with("install ") && l.contains(&format!("\"$_src/{file}\"")))
        .unwrap_or_else(|| panic!("the recipe does not install {file}"));
    let to = line.split_whitespace().last().unwrap().replace(['"', '\''], "");
    to.strip_prefix("$pkgdir").unwrap_or_else(|| panic!("{line}")).to_string()
}

/// The jobs systemd's user manager would queue to start `unit` ("UNIT -> JOB TYPE"), worked out by systemd itself in its
/// test mode (`systemd --test --user`: it loads the units, runs the generators, determines the transaction, prints it and
/// starts nothing). The entry, the drop-in and the session's target lie in a folder of the test's own, as the packages
/// install them, and systemd's own folders follow it; the generator makes the unit from the entry. None where there is no
/// systemd to ask.
fn transaction(name: &str, unit: &str) -> Option<Vec<String>> {
    if !Path::new(SYSTEMD).exists() {
        return None;
    }
    // the entry where the generator looks (XDG_CONFIG_DIRS below), under the name the recipe gives it, and the drop-in under
    // the recipe's name too
    let entry = installed_as("yggdrasil-panel-autostart.desktop");
    let entry = entry.strip_prefix("/etc/xdg/").unwrap_or_else(|| panic!("{entry} is not in /etc/xdg"));
    let drop_in = installed_as("yggdrasil-panel-autostart.conf");
    let drop_in = drop_in.strip_prefix("/usr/lib/systemd/user/").unwrap_or_else(|| panic!("{drop_in} is not a user unit's"));
    assert!(drop_in.starts_with(&format!("{UNIT}.d/")), "{drop_in} is not a drop-in for {UNIT}");

    let root = std::env::temp_dir().join(format!("panel-units-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let at = |p: &str| -> PathBuf {
        let p = root.join(p.trim_start_matches('/'));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    };
    // the generator makes no unit for an entry whose program is not installed (the panel is not, in CI), so the entry names
    // `true`: the unit's name comes from the entry's file name and its dependencies from the generator and the drop-in, not
    // from Exec=
    let text = read(format!("{DIR}/yggdrasil-panel-autostart.desktop"));
    let text: Vec<String> =
        text.lines().map(|l| if l.starts_with("Exec=") { "Exec=/usr/bin/true".into() } else { l.to_string() }).collect();
    std::fs::write(at(&format!("xdg/{entry}")), text.join("\n") + "\n").unwrap();
    std::fs::copy(format!("{DIR}/yggdrasil-panel-autostart.conf"), at(&format!("units/{drop_in}"))).unwrap();
    std::fs::copy(format!("{DIR}/../session/systemd/yggdrasil-session.target"), at("units/yggdrasil-session.target")).unwrap();
    let runtime = root.join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();

    let mut cmd = Command::new(SYSTEMD);
    cmd.args(["--test", "--user", &format!("--unit={unit}"), "--log-level=warning"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home"))
        .env("XDG_CONFIG_DIRS", root.join("xdg"))
        .env("XDG_RUNTIME_DIR", &runtime)
        // the trailing colon: systemd's own folders after this one (the generators' output among them)
        .env("SYSTEMD_UNIT_PATH", format!("{}:", root.join("units").display()));
    // the test mode refuses root (CI runs the tests as root): it runs as nobody, who can read the folder and owns the runtime one
    if unsafe { libc::geteuid() } == 0 {
        std::os::unix::fs::chown(&runtime, Some(65534), Some(65534)).unwrap();
        cmd.uid(65534).gid(65534);
    }
    let out = cmd.output();
    let _ = std::fs::remove_dir_all(&root);
    let out = out.unwrap_or_else(|e| panic!("{SYSTEMD}: {e}"));
    let printed = String::from_utf8_lossy(&out.stdout);
    // a unit systemd cannot find or load (an entry or a drop-in under another name) ends the test mode with an error
    let jobs = match printed.split_once("\n-> By jobs:") {
        Some((_, jobs)) if out.status.success() => jobs,
        _ => panic!("systemd's test mode for {unit}: {}\n{}", out.status, String::from_utf8_lossy(&out.stderr)),
    };
    Some(jobs.lines().filter_map(|l| l.trim().strip_prefix("Action: ")).map(str::to_string).collect())
}

#[test]
fn systemd_refuses_the_panel_outside_a_graphical_session_and_starts_it_with_the_session() {
    let (Some(alone), Some(session)) = (transaction("alone", UNIT), transaction("session", "yggdrasil-session.target")) else {
        assert!(std::env::var_os("YGGDRASIL_TEST_SYSTEMD_REQUIRED").is_none(), "{SYSTEMD} is not installed");
        eprintln!("skipped: no systemd here ({SYSTEMD})");
        return;
    };
    let has = |jobs: &[String], job: &str| jobs.iter().any(|j| j == job);
    // what D-Bus asks for: the panel alone. Its start needs graphical-session.target to be active already (checked when the
    // job runs); in a text-only login it is not, and the start is refused before the panel runs, which leaves the unit
    // inactive, not failed (job result "dependency"). It never starts the graphical session itself.
    assert!(has(&alone, &format!("{UNIT} -> start")), "{alone:?}");
    assert!(has(&alone, "graphical-session.target -> verify-active"), "{alone:?}");
    assert!(!has(&alone, "graphical-session.target -> start"), "{alone:?}");
    // a sign-in: the session's start starts the graphical session, the autostart folder and the panel in one transaction,
    // where the check is the target's own start
    for job in ["yggdrasil-session.target -> start", "graphical-session.target -> start", "xdg-desktop-autostart.target -> start"] {
        assert!(has(&session, job), "{job}: {session:?}");
    }
    assert!(has(&session, &format!("{UNIT} -> start")), "{session:?}");
    assert!(!has(&session, "graphical-session.target -> verify-active"), "{session:?}");
}
