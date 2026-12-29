//! The updates fetched while the install goes on (src/updates.rs) on a made-up computer (tests/fake): what `--updates` fetches
//! and in which order, why it stops, and when the install starts it, tells it and ends it. Nothing is downloaded.

mod fake;

use fake::{plan_with, Fake, Live, GB};
use std::sync::mpsc;

const CHOICES: &str = r#"{"browsers": ["vivaldi"], "extras": ["monitor"]}"#;

/// `--updates`, the new system whole when it says `whole`; without that, the install ends once the first list is worked through.
fn updates(live: &Live, f: &mut Fake, whole: Option<&str>) -> i32 {
    std::fs::create_dir_all(format!("{}/var/lib/pacman/local", live.target())).unwrap();
    let (tell, system) = mpsc::channel();
    f.on_line = whole.map(|line| (line.to_string(), tell));
    install_system::updates_with(CHOICES, &live.env, live.host.clone(), f, &system)
}

/// What each pacman call was asked for: its operation, and the packages it names.
fn asked(f: &Fake) -> Vec<String> {
    f.calls
        .iter()
        .filter(|(a, _)| a[0] == "nice" || a[0] == "pacman-key")
        .map(|(a, _)| {
            let own = a.iter().skip_while(|x| !x.starts_with("-S") && *x != "-Q" && *x != "--populate");
            own.filter(|x| *x != "--print-format" && !x.starts_with('%')).cloned().collect::<Vec<_>>().join(" ")
        })
        .collect()
}

#[test]
fn keyrings_first_then_the_smallest_and_again_for_the_new_system() {
    let live = Live::new();
    let mut f = live.fake();
    f.mirror.avail = 100 * GB;
    assert_eq!(updates(&live, &mut f, Some("UPDATES 5 5 446000000 446000000")), 0, "{:?}", f.out);
    assert_eq!(
        asked(&f),
        [
            "-Sy",
            "-Q monitor-git vivaldi",
            "-Sup monitor-git",
            "-Swdd core/example-keyring",
            "--populate example",
            "-Swdd core/libexample core/systemd-update extra/monitor-git",
            "-Swdd core/other-driver",
            "-Q monitor-git vivaldi",
            "-Sup monitor-git",
            "-Suw monitor-git",
        ]
    );
    let dir = live.dir.path("target/var/cache/yggdrasil-install-updates");
    for (a, _) in f.calls.iter().filter(|(a, _)| a[0] == "nice") {
        let line = a.join(" ");
        assert!(line.starts_with("nice -n 19 ionice -c 3 pacman --noconfirm "), "{line}");
        for (option, at) in [("dbpath", "db"), ("cachedir", "pkg"), ("config", "pacman.conf")] {
            assert!(line.contains(&format!("--{option} {dir}/{at} ")), "a private one: {line}");
        }
        assert!(line.contains(&format!("--gpgdir {}/gnupg ", live.dir.path("updates"))), "{line}");
    }
    assert!(std::fs::read_to_string(format!("{dir}/pacman.conf")).unwrap().contains("ParallelDownloads = 5\n"), "as the OS has it");
    assert_eq!(
        std::fs::read_link(format!("{dir}/db/local")).unwrap().to_str(),
        Some(live.dir.path("target/var/lib/pacman/local").as_str())
    );
    // the live system's own keyring is only read
    assert_eq!(std::fs::read_to_string(live.dir.path("updates/gnupg/private-keys-v1.d/local.key")).unwrap(), "the local key");
    // what is in is counted, the second list without the driver this computer does not need
    assert_eq!(f.out[0], "UPDATES 0 5 0 446000000");
    let last: Vec<&String> = f.out.iter().rev().take(2).collect();
    assert_eq!(last, ["UPDATES READY", "UPDATES 4 4 28 28"], "four packages of 7 bytes: {:?}", f.out);
}

/// The copy was faster than the downloads: what is in stays, and the list is made anew before the big ones.
#[test]
fn the_new_system_is_whole_before_the_first_list_is_in() {
    let live = Live::new();
    let mut f = live.fake();
    f.mirror.avail = 100 * GB;
    assert_eq!(updates(&live, &mut f, Some("UPDATES 4 5 46000000 446000000")), 0, "{:?}", f.out);
    let asked = asked(&f);
    assert!(!asked.iter().any(|a| a.contains("other-driver")), "never fetched: {asked:?}");
    assert_eq!(asked[asked.len() - 3..], ["-Q monitor-git vivaldi", "-Sup monitor-git", "-Suw monitor-git"], "nothing twice");
    assert_eq!(f.out.last().unwrap(), "UPDATES READY");
}

#[test]
fn why_nothing_is_fetched() {
    let off = |change: &dyn Fn(&mut Fake)| {
        let live = Live::new();
        let mut f = live.fake();
        f.mirror.avail = 100 * GB;
        change(&mut f);
        assert_eq!(updates(&live, &mut f, None), 3, "{:?}", f.out);
        (f.out.last().unwrap().clone(), f)
    };
    let fetched = |f: &Fake| asked(f).iter().any(|a| a.starts_with("-Swdd"));
    let (why, f) = off(&|f| f.mirror.offline = true);
    assert_eq!(why, "UPDATES OFF the package mirrors could not be reached");
    assert_eq!((asked(&f), f.slept_ms), (vec!["-Sy".to_string(); 3], 20_000), "tried again");
    let (why, f) = off(&|f| f.answers.push((vec!["busctl".into()], "u 3\n".into())));
    assert_eq!((why.as_str(), asked(&f).len()), ("UPDATES OFF the connection is metered", 0));
    let (why, f) = off(&|f| f.mirror.avail = 2 * GB);
    assert_eq!((why.as_str(), fetched(&f)), ("UPDATES OFF there is not enough room on the disk", false));
    let (why, f) = off(&|f| f.euid = 1000);
    assert_eq!((why.as_str(), f.calls.len()), ("UPDATES OFF it needs root", 0));
}

/// The live system's packages, as pacman lists them, take more room than is free: the copy is still going to take it.
#[test]
fn the_room_the_copy_will_take_counts_as_taken() {
    let live = Live::new();
    live.dir.write("pacman/local/big-1-1/desc", &format!("%NAME%\nbig\n\n%SIZE%\n{}\n\n%REASON%\n1\n", 9 * GB));
    let mut f = live.fake();
    f.mirror.avail = 10 * GB;
    assert_eq!(updates(&live, &mut f, None), 3);
    assert_eq!(f.out, ["UPDATES OFF there is not enough room on the disk"]);
    let mut f = live.fake();
    f.mirror.avail = 12 * GB;
    assert_eq!(updates(&live, &mut f, None), 0, "{:?}", f.out);
}

fn wants_updates(live: &Live) {
    let path = "share/integrations/example-installer.conf";
    let conf = std::fs::read_to_string(live.dir.path(path)).unwrap();
    live.dir.write(path, &(conf + "updates = yes\n"));
}

/// The events that matter here, in order.
fn beside(f: &Fake) -> Vec<String> {
    let events = f.beside.lock().unwrap().clone();
    let kept = |e: &String| e.starts_with("STEP") || e.starts_with("unshare") || e.starts_with("told") || e == "ended" || e == "umount";
    events.into_iter().filter(kept).collect()
}

#[test]
fn the_install_starts_it_after_step_4_and_ends_it_before_step_8() {
    let live = Live::new();
    wants_updates(&live);
    let mut f = live.fake();
    f.live_keyring = true;
    live.dir.write("target/var/cache/yggdrasil-install-updates/pkg/a.pkg.tar.zst", "package");
    live.dir.write("updates/gnupg/pubring.gpg", "keys");
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\"")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let expected = [
        "STEP 1",
        "STEP 2",
        "STEP 3",
        "STEP 4",
        // btrfs' own subvolumes are made and mounted
        "umount",
        "unshare --pid --fork --mount-proc PROGRAM --updates",
        r#"told {"browsers": ["firefox"]}"#,
        "STEP 5",
        "STEP 6",
        "told whole",
        "STEP 7",
        "ended",
        "STEP 8",
        "STEP 9",
        "STEP 10",
        "umount",
    ];
    let program = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    let got: Vec<String> = beside(&f).into_iter().map(|e| e.replace(&program, "PROGRAM")).collect();
    assert_eq!(got, expected);
    let there = |p: &str| std::path::Path::new(&live.dir.path(p)).exists();
    assert!(!there("target/var/cache/yggdrasil-install-updates") && !there("updates"), "nothing of it is left");
}

#[test]
fn it_has_ended_before_a_stopped_install_unmounts_the_disk() {
    let live = Live::new();
    wants_updates(&live);
    let mut f = live.fake();
    f.live_keyring = true;
    f.fail.push(vec!["unsquashfs".into()]);
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 1);
    let got = beside(&f);
    assert_eq!(got[got.len() - 3..], ["STEP 5", "ended", "umount"], "{got:?}");
}

/// In its process namespace systemctl gets no answer, so the install asks before it starts it.
#[test]
fn not_before_the_live_system_has_its_keyring() {
    let live = Live::new();
    wants_updates(&live);
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0);
    assert!(f.out.contains(&"UPDATES OFF the live system's package keyring is not made yet".to_string()));
    assert!(!beside(&f).iter().any(|e| e.starts_with("unshare")));
    let mut f = live.fake();
    f.mirror.avail = 100 * GB;
    updates(&live, &mut f, None);
    assert!(f.program_calls("systemctl").is_empty(), "never asked from inside");
}

#[test]
fn an_os_that_does_not_ask_gets_none() {
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0);
    assert!(!beside(&f).iter().any(|e| e.starts_with("unshare")));
}
