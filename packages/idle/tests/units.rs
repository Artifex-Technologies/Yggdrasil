//! yggdrasil-idle's unit: systemd makes it from the autostart entry the recipe writes (packages/pkgbuilds/yggdrasil-idle), and the
//! drop-in (yggdrasil-idle-autostart.conf) has it started again after a crash and leaves the lock screen, which runs in the same
//! unit, alone. systemd reads both here in its test mode, which starts nothing: what it does as the unit runs is not tried.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const DIR: &str = env!("CARGO_MANIFEST_DIR");
/// The unit systemd's generator makes of the entry.
const UNIT: &str = r"app-yggdrasil\x2didle@autostart.service";
/// Where systemd's manager is on Arch (and so in CI's container).
const SYSTEMD: &str = "/usr/lib/systemd/systemd";

fn read(path: String) -> String {
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// What the recipe installs from `from` (a file here, or the text that follows): the path after `$pkgdir`, quotes taken off, and
/// the lines after that.
fn installed(from: &str) -> (String, String) {
    let recipe = read(format!("{DIR}/../pkgbuilds/yggdrasil-idle/PKGBUILD"));
    let start = recipe.find(&format!("install -Dm644 {from} ")).unwrap_or_else(|| panic!("the recipe does not install {from}"));
    let (line, rest) = recipe[start..].split_once('\n').unwrap();
    let to = line.split_whitespace().nth(3).unwrap().replace(['"', '\''], "");
    (to.strip_prefix("$pkgdir").unwrap_or_else(|| panic!("{line}")).to_string(), rest.to_string())
}

#[test]
fn a_crash_brings_it_back_and_leaves_the_lock_screen_alone() {
    // where the recipe puts them: the entry where the generator looks, the drop-in in the folder of the unit it makes
    let (entry, text) = installed("/dev/stdin");
    let entry = entry.strip_prefix("/etc/xdg/").unwrap_or_else(|| panic!("{entry} is not in /etc/xdg"));
    let (drop_in, _) = installed("\"$_src/yggdrasil-idle-autostart.conf\"");
    let drop_in = drop_in.strip_prefix("/usr/lib/systemd/user/").unwrap_or_else(|| panic!("{drop_in} is not a user unit's"));
    // what systemd's test mode does not print
    let conf = read(format!("{DIR}/yggdrasil-idle-autostart.conf"));
    for l in ["ExitType=main", "RestartPreventExitStatus=2"] {
        assert!(conf.lines().any(|c| c == l), "{l}");
    }
    if !Path::new(SYSTEMD).exists() {
        assert!(std::env::var_os("YGGDRASIL_TEST_SYSTEMD_REQUIRED").is_none(), "{SYSTEMD} is not installed");
        eprintln!("skipped: no systemd here ({SYSTEMD})");
        return;
    }

    let root = std::env::temp_dir().join(format!("idle-units-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let at = |p: String| -> PathBuf {
        let p = root.join(p);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    };
    // the generator makes no unit for an entry whose program is not installed (it is not, in CI), so the entry names `true`
    let lines = text.lines().take_while(|l| *l != "EOT");
    let text: Vec<&str> = lines.map(|l| if l.starts_with("Exec=") { "Exec=/usr/bin/true" } else { l }).collect();
    std::fs::write(at(format!("xdg/{entry}")), text.join("\n") + "\n").unwrap();
    std::fs::write(at(format!("units/{drop_in}")), conf).unwrap();
    let runtime = root.join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();

    let mut cmd = Command::new(SYSTEMD);
    cmd.args(["--test", "--user", &format!("--unit={UNIT}"), "--log-level=warning"])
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
    let errors = String::from_utf8_lossy(&out.stderr);
    // (a unit it cannot find or load ends the test mode with an error, and a setting it does not know is warned about)
    assert!(out.status.success() && !errors.contains("yggdrasil"), "systemd's test mode: {}\n{errors}", out.status);
    let unit = printed.split_once(&format!(" Unit {UNIT}:\n")).unwrap_or_else(|| panic!("no {UNIT}")).1;
    let settings: Vec<&str> = unit.lines().map(str::trim).take_while(|l| !l.contains(" Unit ")).collect();
    for l in ["Restart: on-failure", "RestartSec: 1s", "KillMode: process", "OOMPolicy: continue"] {
        assert!(settings.contains(&l), "{l}: {settings:#?}");
    }
}
