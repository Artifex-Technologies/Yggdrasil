//! The systemd units Settings installs (data/): the parts that multi-user.target wants are never ordered after a unit outside
//! this folder unless it starts before multi-user.target. (2026-12-01: yggdrasil-power was ordered after power-profiles-daemon,
//! which has `After=multi-user.target`; multi-user.target wants the parts that start yggdrasil-power, so every shutdown found an
//! ordering cycle and systemd dropped multi-user.target's stop job.)

use std::collections::{BTreeMap, BTreeSet};

/// Units of the system that start before multi-user.target, so ours may wait for them.
const EARLY: &[&str] = &["nvidia-persistenced.service", "systemd-modules-load.service", "local-fs.target", "network-online.target"];

/// Each unit in data/ with its `After=` and `Requires=` names, and whether multi-user.target wants it.
fn units() -> BTreeMap<String, (Vec<String>, Vec<String>, bool)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".service") {
            continue;
        }
        let text = std::fs::read_to_string(e.path()).unwrap();
        let values = |key: &str| -> Vec<String> {
            text.lines()
                .filter_map(|l| l.strip_prefix(key))
                .flat_map(|v| v.split_whitespace().map(str::to_string).collect::<Vec<_>>())
                .collect()
        };
        let wanted = values("WantedBy=").iter().any(|t| t == "multi-user.target");
        out.insert(name, (values("After="), values("Requires="), wanted));
    }
    out
}

#[test]
fn what_multi_user_wants_waits_only_for_units_that_start_before_it() {
    let units = units();
    assert!(units.contains_key("yggdrasil-power.service"), "the data folder was read");
    for (name, (_, _, wanted)) in &units {
        if !wanted {
            continue;
        }
        // every unit this one waits for, through ours (After=) and what ours pull in (Requires=)
        let mut seen = BTreeSet::new();
        let mut todo = vec![name.clone()];
        while let Some(u) = todo.pop() {
            if !seen.insert(u.clone()) {
                continue;
            }
            if let Some((after, requires, _)) = units.get(&u) {
                todo.extend(after.iter().chain(requires).cloned());
            }
        }
        for u in seen.iter().filter(|u| !units.contains_key(*u)) {
            assert!(
                EARLY.contains(&u.as_str()),
                "{name} (wanted by multi-user.target) waits for {u}, which is not known to start before multi-user.target: \
                 if it is ordered after it, every shutdown finds an ordering cycle"
            );
        }
    }
}
