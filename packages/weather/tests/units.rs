//! The timers run only in people's accounts (YGG-487). Labyrinth enables them for every account (systemctl --global: its
//! finishing program the recording, its weather component both), the login screen's greeter too, a system account whose home
//! is /: there a run would fetch a forecast for no one and fail to write under /.local/share.

use std::process::Command;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/systemd/");

/// Every unit here that can be enabled (it has an [Install] section).
const GUARDED: &[&str] = &["yggdrasil-weather-nowcast.timer", "yggdrasil-weather-record.timer"];

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("{DIR}{name}")).unwrap()
}

/// The condition lines of a unit's `[Unit]` section.
fn conditions(unit: &str) -> Vec<String> {
    let mut section = "";
    let mut out = vec![];
    for l in unit.lines().map(str::trim) {
        if l.starts_with('[') {
            section = l;
        } else if section == "[Unit]" && l.starts_with("Condition") {
            out.push(l.to_string());
        }
    }
    out
}

#[test]
fn every_unit_enabled_for_every_account_starts_only_for_people() {
    let mut enabled: Vec<String> = std::fs::read_dir(DIR)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|n| read(n).lines().any(|l| l.trim() == "[Install]"))
        .collect();
    enabled.sort();
    assert_eq!(enabled, GUARDED);
    for u in GUARDED {
        assert_eq!(conditions(&read(u)), ["ConditionUser=!@system"], "{u}");
    }
}

/// systemd's own answer to the condition as `uid` (a user namespace maps this test's account to it), or None where that cannot
/// be asked here (no systemd-analyze, or no user namespaces).
fn holds_as(uid: u32) -> Option<bool> {
    let mut args = vec![format!("--map-user={uid}"), format!("--map-group={uid}"), "systemd-analyze".into(), "condition".into()];
    let asked = conditions(&read(GUARDED[0]));
    // with no condition systemd-analyze would only say "Too few arguments", which reads as skipped below
    assert!(!asked.is_empty(), "{} has no condition to ask systemd about", GUARDED[0]);
    args.extend(asked);
    let o = Command::new("unshare").args(&args).output().ok()?;
    let said = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    if said.contains("Conditions succeeded.") {
        Some(true)
    } else if said.contains("Conditions failed.") {
        Some(false)
    } else {
        None
    }
}

#[test]
fn systemd_skips_them_for_a_system_account_and_starts_them_for_a_person() {
    // 955: greetd's greeter on a Labyrinth install (a 2026-12-18 VM run); 1000 and 60000: the first account and one near the
    // top of the range
    match (holds_as(955), holds_as(1000), holds_as(60000)) {
        (Some(greeter), Some(first), Some(high)) => assert_eq!((greeter, first, high), (false, true, true)),
        _ => eprintln!("skipped: systemd-analyze in a user namespace is not available here"),
    }
}
