//! The unit once it is turned on: it starts with Yggdrasil's session. A target waits for what it wants, unless that is ordered after
//! the target itself; with graphical-session.target alone in After= the two waited for each other, and systemd left the watch out.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::Command;

const DIR: &str = env!("CARGO_MANIFEST_DIR");
/// Where systemd's manager is on Arch (and so in CI's container).
const SYSTEMD: &str = "/usr/lib/systemd/systemd";

/// systemd works the jobs out itself in its test mode, which starts nothing, as packages/panel/tests/units.rs has it.
#[test]
fn once_turned_on_it_starts_with_the_session() {
    if !std::path::Path::new(SYSTEMD).exists() {
        assert!(std::env::var_os("YGGDRASIL_TEST_SYSTEMD_REQUIRED").is_none(), "{SYSTEMD} is not installed");
        return eprintln!("skipped: no systemd here ({SYSTEMD})");
    }
    let root = std::env::temp_dir().join(format!("ygg-screenwatch-units-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (units, runtime) = (root.join("units"), root.join("runtime"));
    let wants = units.join("yggdrasil-session.target.wants");
    for d in [&wants, &runtime, &root.join("home")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::copy(format!("{DIR}/systemd/yggdrasil-screenwatch.service"), units.join("yggdrasil-screenwatch.service")).unwrap();
    std::fs::copy(format!("{DIR}/../session/systemd/yggdrasil-session.target"), units.join("yggdrasil-session.target")).unwrap();
    // (what `enable` does)
    std::os::unix::fs::symlink(units.join("yggdrasil-screenwatch.service"), wants.join("yggdrasil-screenwatch.service")).unwrap();
    let mut c = Command::new(SYSTEMD);
    c.args(["--test", "--user", "--unit=yggdrasil-session.target", "--log-level=warning"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home"))
        .env("XDG_CONFIG_DIRS", root.join("home"))
        .env("XDG_RUNTIME_DIR", &runtime)
        // (the colon: systemd's own folders after this one)
        .env("SYSTEMD_UNIT_PATH", format!("{}:", units.display()));
    // the test mode refuses root, as which CI runs the tests
    if unsafe { libc::geteuid() } == 0 {
        std::os::unix::fs::chown(&runtime, Some(65534), Some(65534)).unwrap();
        c.uid(65534).gid(65534);
    }
    let out = c.output().unwrap();
    let _ = std::fs::remove_dir_all(&root);
    let (jobs, said) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{said}");
    assert!(jobs.contains("Action: yggdrasil-screenwatch.service -> start"), "{jobs}\n{said}");
    assert!(!said.contains("ordering cycle"), "{said}");
}
