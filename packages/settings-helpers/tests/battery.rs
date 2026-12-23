//! `battery watch` as it runs at login, on a made-up laptop: its power supplies are put over /sys/class/power_supply in a user
//! and mount namespace of the test's own (`unshare -rm`), and busctl, the only program it can find, is a stand-in that writes
//! down what it is asked. Skips itself where such a namespace is not allowed.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::{Duration, Instant};

/// The watcher looks for the charger where the kernel lists it: a wrong root would find none and never set a mode (YGG-506).
#[test]
fn the_watcher_sets_the_mode_for_a_usb_c_charger_at_login() {
    let world = std::env::temp_dir().join(format!("ygg-battery-watch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&world);
    let supplies = world.join("supplies");
    let put = |supply: &str, files: &[(&str, &str)]| {
        fs::create_dir_all(supplies.join(supply)).unwrap();
        for (name, value) in files {
            fs::write(supplies.join(supply).join(name), format!("{value}\n")).unwrap();
        }
    };
    put("AC", &[("type", "Mains"), ("online", "0")]);
    put("ucsi-source-psy-1", &[("type", "USB"), ("scope", "System"), ("online", "1")]);
    put("BAT0", &[("type", "Battery"), ("status", "Not charging"), ("energy_now", "38000000"), ("energy_full", "50000000")]);

    let over = "/sys/class/power_supply";
    let allowed = Command::new("/usr/bin/unshare").args(["-rm", "/usr/bin/mount", "--bind"]).arg(&supplies).arg(over).output();
    if !allowed.is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: a namespace with power supplies of its own is not allowed here");
        fs::remove_dir_all(&world).unwrap();
        return;
    }

    let (bin, calls) = (world.join("bin"), world.join("calls"));
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("busctl"), format!("#!/bin/sh\necho \"$*\" >> {}\n", calls.display())).unwrap();
    fs::set_permissions(bin.join("busctl"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut watcher = Command::new("/usr/bin/unshare")
        .args(["-rm", "/bin/sh", "-c", "/usr/bin/mount --bind \"$1\" \"$2\" && exec \"$3\" watch", "sh"])
        .arg(&supplies)
        .args([over, env!("CARGO_BIN_EXE_battery")])
        .env_clear()
        .env("PATH", &bin)
        .env("HOME", &world)
        .spawn()
        .unwrap();
    let started = Instant::now();
    let mut asked = String::new();
    while !asked.contains("ActiveProfile s ") && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
        asked = fs::read_to_string(&calls).unwrap_or_default();
    }
    watcher.kill().unwrap();
    watcher.wait().unwrap();
    let _ = fs::remove_dir_all(&world); // a stand-in busctl may still be writing there
    assert!(asked.contains("ActiveProfile s performance"), "plugged in is Performance unless set otherwise: {asked:?}");
}
