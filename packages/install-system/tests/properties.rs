//! Random plans on the made-up computer (tests/fake): the checks never panic, a refused plan runs no program at all, and an
//! install, whatever the plan, never gives a disk tool anything but the plan's disks, their partitions and the encrypted system's
//! mapper: another disk with Windows on it (/dev/vdy) is never named unless the plan chooses it (as its disk, or among its
//! `more_disks`), and the live USB (/dev/sdy) never is.

mod fake;

use fake::{Disk, Live, MIB};
use install_system::plan::{disk_paths, on_disks};
use install_system::pyjson::{s, Py};
use proptest::prelude::*;

const KEYS: [&str; 30] = [
    "mode",
    "more_disks",
    "disk",
    "user",
    "login",
    "password",
    "name",
    "hostname",
    "timezone",
    "locale",
    "keymap",
    "keymap_variant",
    "font",
    "font_mono",
    "encrypt",
    "encrypt_password",
    "browsers",
    "default_browser",
    "extras",
    "new_table",
    "delete",
    "create",
    "use",
    "id",
    "start",
    "size",
    "kind",
    "part",
    "mount",
    "format",
];
const WORDS: [&str; 31] = [
    "/dev/vdz",
    "/dev/vdy",
    "/dev/vdz1",
    "/dev/vdy1",
    "/dev/sdy",
    "erase",
    "manual",
    "new:a",
    "new:",
    "/",
    "/boot/efi",
    "/boot",
    "/home",
    "swap",
    "btrfs",
    "vfat",
    "ext4",
    "ada",
    "root",
    "UTC",
    "us",
    "dvorak",
    "en_US.UTF-8",
    "firefox",
    "monitor",
    "x\n",
    "a:b",
    "\u{0}",
    "../x",
    "é\u{2028}",
    "true",
];

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::sample::select(WORDS.to_vec()).prop_map(String::from),
        "[ -~]{0,10}",
        any::<String>().prop_map(|t| t.chars().take(8).collect())
    ]
}

/// Any JSON value, as text (some of Python's own: NaN, Infinity, big numbers).
fn json() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        prop::sample::select(vec![
            "null",
            "true",
            "false",
            "0",
            "-0",
            "1",
            "-1",
            "NaN",
            "-Infinity",
            "1e400",
            "1.5",
            "1180591620717411303424"
        ])
        .prop_map(String::from),
        any::<i64>().prop_map(|n| n.to_string()),
        text().prop_map(|t| s(&t).dumps()),
    ];
    leaf.prop_recursive(4, 48, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(|v| format!("[{}]", v.join(", "))),
            prop::collection::vec((prop::sample::select(KEYS.to_vec()), inner), 0..7)
                .prop_map(|kv| format!("{{{}}}", kv.iter().map(|(k, v)| format!("\"{k}\": {v}")).collect::<Vec<_>>().join(", "))),
        ]
    })
}

/// A manual plan for /dev/vdz with Windows on it: mostly the window's kinds of choices (an EFI partition, a /, perhaps a /home
/// or swap, perhaps Windows deleted), with wrong values mixed in.
fn manual() -> impl Strategy<Value = String> {
    let gb = fake::GB;
    let root_start = prop::sample::select(vec![300 * gb, 300 * gb, 300 * gb, 300 * gb, 317 * MIB, 200 * gb, 300 * gb + 512]);
    let root_size = prop::sample::select(vec![30 * gb, 30 * gb, 100 * gb, 100 * gb, 140 * gb, 10 * gb, 300 * gb]);
    let second = prop::option::weighted(
        0.4,
        (
            prop::sample::select(vec![450 * gb, 460 * gb, 301 * MIB]),
            prop::sample::select(vec![16 * gb, 30 * gb, 512 * MIB]),
            prop::sample::select(vec!["linux", "swap", "efi"]),
        ),
    );
    let esp = prop::sample::select(vec![
        ("/dev/vdz1", "null"),
        ("/dev/vdz1", "null"),
        ("/dev/vdz1", "null"),
        ("/dev/vdz1", "\"vfat\""),
        ("/dev/vdz1", "\"vfat\""),
        ("new:b", "\"vfat\""),
        ("/dev/vdz3", "null"),
        ("/dev/vdy1", "null"),
    ]);
    let root = prop::sample::select(vec![
        ("new:a", "\"btrfs\""),
        ("new:a", "\"btrfs\""),
        ("new:a", "\"ext4\""),
        ("new:a", "\"xfs\""),
        ("new:a", "\"btrfs\""),
        ("/dev/vdz3", "\"btrfs\""),
        ("new:a", "null"),
        ("/dev/vdz2", "\"ext4\""),
    ]);
    let extra = prop::option::weighted(
        0.3,
        prop::sample::select(vec![
            ("new:b", "/home", "\"ext4\""),
            ("new:b", "swap", "\"swap\""),
            ("/dev/vdz3", "/srv", "null"),
            ("/dev/vdz2", "/home", "null"),
            ("new:b", "/var", "\"btrfs\""),
            ("new:b", "/boot", "\"vfat\""),
        ]),
    );
    let delete = prop::sample::select(vec![vec![], vec![], vec![], vec![], vec![3], vec![3, 2], vec![2], vec![9], vec![1]]);
    let new_table = prop::sample::select(vec!["false", "false", "false", "false", "false", "true", "null", "\"false\""]);
    // Windows' partition shrunk (YGG-309): far enough, too far (60 GB used), the wrong partition or disk, not described
    let shrink = prop::option::weighted(
        0.25,
        prop::sample::select(vec![
            r#"{"part": "/dev/vdz3", "size": 107374182400}"#.to_string(),
            r#"{"part": "/dev/vdz3", "size": 214748364800}"#.to_string(),
            r#"{"part": "/dev/vdz3", "size": 53687091200}"#.to_string(),
            r#"{"part": "/dev/vdz2", "size": 8388608}"#.to_string(),
            r#"{"part": "/dev/vdy3", "size": 107374182400}"#.to_string(),
            r#"{"part": "vdz3", "size": 1}"#.to_string(),
            "true".to_string(),
        ]),
    );
    // the other disk with Windows (YGG-310): /home made there beside it, in place of it or on a new table, kept there, or something wrong
    let more = prop::option::weighted(
        0.4,
        prop::sample::select(vec![
            (r#"{"disk": "/dev/vdy", "create": [{"id": "h", "start": 322122547200, "size": 32212254720, "kind": "linux"}]}"#, "new:h"),
            (
                r#"{"disk": "/dev/vdy", "delete": [3], "create": [{"id": "h", "start": 332398592, "size": 32212254720, "kind": "linux"}]}"#,
                "new:h",
            ),
            (
                r#"{"disk": "/dev/vdy", "new_table": true, "create": [{"id": "h", "start": 1048576, "size": 32212254720, "kind": "linux"}]}"#,
                "new:h",
            ),
            (r#"{"disk": "/dev/vdy"}"#, "/dev/vdy3"),
            (r#"{"disk": "/dev/vdy", "delete": [1, 2]}"#, "/dev/vdy3"),
            (r#"{"disk": "/dev/vdy", "create": [{"id": "a", "start": 322122547200, "size": 32212254720, "kind": "linux"}]}"#, "new:a"),
            (r#"{"disk": "/dev/vdz"}"#, "/dev/vdz2"),
            (r#"{"disk": "/dev/sdy", "new_table": true}"#, "/dev/vdy3"),
        ]),
    );
    ((root_start, root_size, second, esp, root, extra, delete, new_table, any::<bool>(), shrink), more).prop_map(
        |((rs, rz, second, esp, root, extra, delete, new_table, encrypt, shrink), more)| {
            let mut create = vec![format!(r#"{{"id": "a", "start": {rs}, "size": {rz}, "kind": "linux"}}"#)];
            if let Some((st, sz, k)) = second {
                create.push(format!(r#"{{"id": "b", "start": {st}, "size": {sz}, "kind": "{k}"}}"#));
            }
            let mut uses = vec![
                format!(r#"{{"part": "{}", "mount": "/boot/efi", "format": {}}}"#, esp.0, esp.1),
                format!(r#"{{"part": "{}", "mount": "/", "format": {}}}"#, root.0, root.1),
            ];
            if let Some((p, m, f)) = extra {
                uses.push(format!(r#"{{"part": "{p}", "mount": "{m}", "format": {f}}}"#));
            }
            if let Some((_, home)) = more {
                uses.push(format!(r#"{{"part": "{home}", "mount": "/srv", "format": "ext4"}}"#));
            }
            let mut changes = vec![
                ("mode", "\"manual\"".to_string()),
                ("new_table", new_table.to_string()),
                ("delete", format!("{delete:?}")),
                ("create", format!("[{}]", create.join(", "))),
                ("use", format!("[{}]", uses.join(", "))),
                ("encrypt", if encrypt { "true" } else { "false" }.to_string()),
                ("encrypt_password", "\"pw-DISK-secret-2\"".to_string()),
            ];
            if let Some(shrink) = shrink {
                changes.push(("shrink", shrink));
            }
            if let Some((disk, _)) = more {
                changes.push(("more_disks", format!("[{disk}]")));
            }
            let changes: Vec<(&str, &str)> = changes.iter().map(|(k, v)| (*k, v.as_str())).collect();
            fake::plan_with(&changes)
        },
    )
}

/// The whole-disk plan with one value changed to something random.
fn changed() -> impl Strategy<Value = String> {
    (prop::sample::select(KEYS[..17].to_vec()), json()).prop_map(|(k, v)| fake::plan_with(&[(k, &v)]))
}

const DISK_TOOLS: [&str; 10] =
    ["wipefs", "sfdisk", "mkfs.btrfs", "mkfs.ext4", "mkfs.xfs", "mkfs.vfat", "mkswap", "cryptsetup", "mount", "ntfsresize"];

/// The chosen disk: Windows on it shut down properly, 60 GB of it used, so it can be shrunk to 80 GB.
fn windows(path: &str) -> Disk {
    let mut d = Disk::windows(path);
    let c = &mut d.parts[2];
    c.ntfs = Some(fake::Ntfs::clean(c.sectors * 512, 60 * fake::GB, 55 * fake::GB));
    d
}

/// Runs a plan on a computer with Windows on /dev/vdz (the chosen disk) and on /dev/vdy, and checks what it may and may not do.
/// A plan may choose /dev/vdy instead (a random change of the disk can name it, YGG-466), or both (YGG-310): a disk it does not
/// choose stays as it was.
fn check(plan: &str) -> Result<(), TestCaseError> {
    let live = Live::new();
    let mut f = live.fake();
    f.disks = vec![windows("/dev/vdz"), Disk::windows("/dev/vdy"), Disk::empty("/dev/sdy", 16 * fake::GB)];
    f.live = Some(("/dev/sdy1".into(), "sdy".into()));
    let before: Vec<Vec<u32>> = f.disks.iter().map(|d| d.parts.iter().map(|q| q.n).collect()).collect();
    let code = live.run(&mut f, &[], plan);
    prop_assert!([0, 1, 2].contains(&code));
    prop_assert!(!f.out.is_empty(), "every run says something");
    let last = f.out.last().unwrap();
    prop_assert!(last.starts_with("DONE ") || last.starts_with("ERROR "), "{}", last);
    if code == 2 {
        prop_assert!(f.calls.is_empty(), "a refused plan ran {:?}", f.calls.first());
        return Ok(());
    }
    let p = install_system::read_plan(plan.as_bytes()).unwrap();
    let chosen = if p.at("mode").as_str() == Some("manual") { disk_paths(&p) } else { vec![p.at("disk").as_str().unwrap()] };
    for (argv, _) in &f.calls {
        if !DISK_TOOLS.contains(&argv[0].as_str()) {
            continue;
        }
        for a in argv.iter().filter(|a| a.starts_with("/dev")) {
            // (or what the install itself has opened as that)
            let opened = |name: &str| f.calls.iter().any(|(c, _)| c[..2] == ["cryptsetup", "open"] && c.last().unwrap() == name);
            let fine = a == "/dev" || chosen.iter().any(|disk| a.starts_with(disk)) || a.strip_prefix("/dev/mapper/").is_some_and(opened);
            prop_assert!(fine, "{:?} touched {}", argv, a);
        }
        // an encrypted system writes in the clear to nothing but what the firmware and systemd-boot read (YGG-785)
        let makes = argv[0] == "mkswap" || argv[0].starts_with("mkfs.") && argv[0] != "mkfs.vfat";
        if makes && p.at("encrypt").truthy() {
            prop_assert!(argv.last().unwrap().starts_with("/dev/mapper/"), "{:?} is not encrypted", argv);
        }
    }
    for (d, before) in f.disks.iter().zip(&before) {
        let now: Vec<u32> = d.parts.iter().map(|q| q.n).collect();
        prop_assert!(&now == before || chosen.contains(&d.path.as_str()), "{} is not as it was", d.path);
    }
    // Windows' file system resized only as the plan's shrink names it, after a dry run of the same
    let shrink = p.at("shrink").at("part").as_str();
    let resized: Vec<&Vec<String>> =
        f.calls.iter().map(|(a, _)| a).filter(|a| a[0] == "ntfsresize" && a.contains(&"--size".to_string())).collect();
    for a in &resized {
        prop_assert_eq!(Some(a.last().unwrap().as_str()), shrink, "resized {:?}", a);
    }
    if let Some(real) = resized.iter().position(|a| a[1] != "--no-action") {
        prop_assert!(real > 0 && resized[real - 1][1] == "--no-action", "no dry run before {:?}", resized[real]);
    }
    for changes in on_disks(&p).take(chosen.len()) {
        let path = changes.at("disk").as_str().unwrap();
        let on: Vec<&Vec<String>> = f.calls.iter().map(|(a, _)| a).filter(|a| a.iter().any(|x| x == path)).collect();
        // (a shrink's `sfdisk --wipe never --wipe-partitions never -N` keeps everything)
        let wiped = on.iter().any(|a| a[0] == "wipefs" || (a[0] == "sfdisk" && a[1] == "--wipe" && a[2] != "never"));
        let whole = p.at("mode").as_str() == Some("erase") || changes.at("new_table") == &Py::Bool(true);
        prop_assert!(!wiped || whole, "the table was wiped for a plan that keeps it");
        if !whole {
            // only the partitions the plan names for deletion are gone
            let deleted: Vec<u32> = on.iter().filter(|a| a[0] == "sfdisk" && a[1] == "--delete").map(|a| a[3].parse().unwrap()).collect();
            let named: Vec<i128> = changes.at("delete").as_list().unwrap_or(&[]).iter().filter_map(Py::whole).collect();
            for n in &deleted {
                prop_assert!(named.contains(&(*n as i128)), "deleted {} not named", n);
            }
            let at = f.disks.iter().position(|d| d.path == path);
            for (at, n) in at.iter().flat_map(|at| before[*at].iter().map(move |n| (*at, *n))) {
                prop_assert!(deleted.contains(&n) || f.disks[at].parts.iter().any(|q| q.n == n), "partition {} disappeared", n);
            }
        }
    }
    Ok(())
}

proptest! {
    // 400 cases each, or PROPTEST_CASES
    #![proptest_config(ProptestConfig { cases: std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(400), ..ProptestConfig::default() })]

    #[test]
    fn any_bytes_are_answered(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        let _ = install_system::read_plan(&bytes);
        check(&String::from_utf8_lossy(&bytes))?;
    }

    #[test]
    fn any_json_is_answered(plan in json()) {
        check(&plan)?;
    }

    #[test]
    fn a_whole_disk_plan_changed_in_one_place(plan in changed()) {
        check(&plan)?;
    }

    #[test]
    fn manual_plans_touch_the_chosen_disk_only(plan in manual()) {
        check(&plan)?;
    }
}

/// YGG-466: the whole-disk plan with its disk changed to the other Windows disk, the smallest plan proptest found failing on
/// CI (run 49715211382): that disk is the chosen one, and erasing it is what the plan asks.
#[test]
fn a_plan_that_chooses_the_other_disk_erases_that_one_only() {
    check(&fake::plan_with(&[("disk", "\"/dev/vdy\"")])).unwrap();
    let live = Live::new();
    let mut f = live.fake();
    f.disks = vec![windows("/dev/vdz"), Disk::windows("/dev/vdy")];
    assert_eq!(live.run(&mut f, &[], &fake::plan_with(&[("disk", "\"/dev/vdy\"")])), 0, "{:?}", f.out.last());
    assert!(f.calls.iter().any(|(a, _)| a[..] == ["wipefs", "-a", "/dev/vdy"]), "the chosen disk is erased");
}

#[test]
fn some_random_manual_plans_get_installed() {
    // the property above is only worth something if random plans get past the checks: count them on a fixed sample
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let (mut done, mut both) = (0, 0);
    for _ in 0..1000 {
        let plan = manual().new_tree(&mut runner).unwrap().current();
        let live = Live::new();
        let mut f = live.fake();
        f.disks = vec![windows("/dev/vdz"), Disk::windows("/dev/vdy")];
        if live.run(&mut f, &[], &plan) == 0 {
            done += 1;
            both += usize::from(plan.contains("more_disks"));
        }
    }
    eprintln!("{done} of 1000 random manual plans were installed, {both} of them on two disks");
    assert!(both >= 10, "only {both} of 1000 random manual plans were installed on two disks");
    assert!(done >= 50, "only {done} of 1000 random manual plans were installed");
}

#[test]
#[ignore]
fn why_random_manual_plans_stop() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let mut why: std::collections::BTreeMap<String, usize> = Default::default();
    for _ in 0..400 {
        let plan = manual().new_tree(&mut runner).unwrap().current();
        let live = Live::new();
        let mut f = live.fake();
        f.disks = vec![windows("/dev/vdz"), Disk::windows("/dev/vdy")];
        live.run(&mut f, &[], &plan);
        *why.entry(f.out.last().unwrap().clone()).or_default() += 1;
    }
    for (k, v) in why {
        eprintln!("{v:4} {k}");
    }
}
