//! The user unit runs only in people's accounts (YGG-469). default.target.wants starts it in every account's user manager, and
//! in the login screen's greeter (a system account whose home is /) it failed to make //.config and was restarted every 10 s.

use std::process::Command;

const UNIT: &str = include_str!("../yggdrasil-spell.service");

/// The `[Unit]` section's condition lines.
fn conditions() -> Vec<&'static str> {
    UNIT.split("\n[").next().unwrap().lines().map(str::trim).filter(|l| l.starts_with("Condition")).collect()
}

#[test]
fn the_watch_starts_only_for_people() {
    assert_eq!(conditions(), ["ConditionUser=!@system"]);
}

/// systemd's own answer to the unit's conditions as `uid` (a user namespace maps this test's account to it), or None where
/// that cannot be asked here (no systemd-analyze, or no user namespaces).
fn holds_as(uid: u32) -> Option<bool> {
    let mut args = vec![format!("--map-user={uid}"), format!("--map-group={uid}"), "systemd-analyze".into(), "condition".into()];
    args.extend(conditions().into_iter().map(String::from));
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
fn systemd_skips_it_for_a_system_account_and_starts_it_for_a_person() {
    // 947: greetd's greeter on a Labyrinth install; 1000 and 60000: the first account and one near the top of the range
    match (holds_as(947), holds_as(1000), holds_as(60000)) {
        (Some(greeter), Some(first), Some(high)) => assert_eq!((greeter, first, high), (false, true, true)),
        _ => eprintln!("skipped: systemd-analyze in a user namespace is not available here"),
    }
}

/// YGG-776: at systemd's own start limit the merge's service fails, its path unit with it, and no word is shared until a restart.
#[test]
fn no_number_of_offers_stops_the_shared_list() {
    let service = include_str!("../yggdrasil-spell-global.service");
    let (unit, rest) = service.split_once("\n[Service]\n").unwrap();
    assert!(unit.lines().any(|l| l == "StartLimitIntervalSec=0"));
    assert!(rest.lines().any(|l| l == "ExecStartPre=/usr/bin/sleep 1"), "it gathers what comes in a burst");
    assert!(!rest.contains("\nExecStopPost="), "a change during a rest after the run would start nothing");
}
