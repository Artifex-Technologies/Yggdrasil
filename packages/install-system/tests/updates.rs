//! The updates fetched while the install goes on (src/updates.rs) on a made-up computer (tests/fake): what `--updates` fetches
//! and in which order, why it stops, and when the install starts it, tells it and ends it. Nothing is downloaded.

mod fake;

use fake::{first_part, manual_plan, plain, plan_with, sd_beside_windows, two_disks, Disk, Fake, Live, GB};
use install_system::updates::News;
use std::sync::mpsc;

const CHOICES: &str = r#"{"browsers": ["vivaldi"], "extras": ["monitor"]}"#;

/// `--updates`, the new system whole when it says `whole`; without that, the install ends once the first list is worked through.
fn updates(live: &Live, f: &mut Fake, whole: Option<&str>) -> i32 {
    std::fs::create_dir_all(format!("{}/var/lib/pacman/local", live.target())).unwrap();
    let (tell, system) = mpsc::channel();
    f.on_line = whole.map(|line| (line.to_string(), tell, vec![News::Whole])).into_iter().collect();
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
    // without a network that is known at once: the Install click would ask whether to wait for the tries
    let nm = "org.freedesktop.NetworkManager";
    let state = |answer: &str| {
        let argv = ["busctl", "get-property", nm, "/org/freedesktop/NetworkManager", nm, "State"];
        (argv.map(String::from).to_vec(), answer.to_string())
    };
    for answer in ["u 10\n", "u 20\n", "u 30\n"] {
        let (why, f) = off(&|f| {
            f.mirror.offline = true;
            f.answers.push(state(answer));
        });
        assert_eq!((why.as_str(), asked(&f).len(), f.slept_ms), ("UPDATES OFF the computer is offline", 0, 0), "{answer:?}");
    }
    // one that is still connecting is tried
    let (why, _) = off(&|f| {
        f.mirror.offline = true;
        f.answers.push(state("u 40\n"));
    });
    assert_eq!(why, "UPDATES OFF the package mirrors could not be reached");
    let (why, f) = off(&|f| f.answers.push((vec!["busctl".into()], "u 3\n".into())));
    assert_eq!((why.as_str(), asked(&f).len()), ("UPDATES OFF the connection is metered", 0));
    let (why, f) = off(&|f| f.mirror.avail = 2 * GB);
    assert_eq!((why.as_str(), fetched(&f)), ("UPDATES OFF there is not enough room on the disk", false));
    let (why, f) = off(&|f| f.euid = 1000);
    assert_eq!((why.as_str(), f.calls.len()), ("UPDATES OFF it needs root", 0));
}

/// The browsers and optional parts are chosen after the Disk page, so after the download began: what they need more is fetched
/// when they change, and only that; what was fetched while the first pages were answered is not fetched again.
#[test]
fn choices_made_later_are_fetched_too() {
    let choices = |extras: &str| News::Choices(format!(r#"{{"browsers": ["vivaldi"], "extras": [{extras}]}}"#));
    for prefetched in [false, true] {
        let live = Live::new();
        if prefetched {
            let package = live.dir.path("prefetch/pkg/monitor-git-1-1-x86_64.pkg.tar.zst");
            live.dir.write("prefetch/pkg/monitor-git-1-1-x86_64.pkg.tar.zst", "package");
            live.dir.write("prefetch/pkg/half-1-1-x86_64.pkg.tar.zst.part", "pack");
            // its copy is read-only, too: written a second time (the install may begin meanwhile) it would fail
            let mut only_read = std::fs::metadata(&package).unwrap().permissions();
            only_read.set_readonly(true);
            std::fs::set_permissions(&package, only_read).unwrap();
        }
        std::fs::create_dir_all(format!("{}/var/lib/pacman/local", live.target())).unwrap();
        let mut f = live.fake();
        f.mirror.avail = 100 * GB;
        let (tell, news) = mpsc::channel();
        f.on_line.push(("UPDATES 4 4 416000000 416000000".into(), tell.clone(), vec![News::Whole]));
        // the same choices again change nothing; then a part more, and a line that is no choices
        f.on_line.push(("UPDATES READY".into(), tell, vec![choices(""), choices(r#""monitor""#), News::of("nonsense")]));
        assert_eq!(install_system::updates_with("{}", &live.env, live.host.clone(), &mut f, &news), 0, "{:?}", f.out);
        let asked = asked(&f);
        let ready = asked.iter().position(|a| a == "-Suw").expect("the updates alone are ready first");
        let fetched: Vec<&String> = asked[ready..].iter().filter(|a| a.starts_with("-Swdd")).collect();
        assert_eq!(fetched, if prefetched { vec![] } else { vec!["-Swdd extra/monitor-git"] }, "{asked:?}");
        let last = asked.iter().rfind(|a| a.starts_with("-S")).unwrap();
        assert_eq!(last, "-Suw monitor-git", "all of them checked once more: {asked:?}");
        assert_eq!(f.out.iter().filter(|l| *l == "UPDATES READY").count(), 2);
        assert_eq!(live.read(&format!("{FOLDER}/ready")), "monitor-git\n");
        assert!(
            there(&live, &format!("{FOLDER}/pkg/monitor-git-1-1-x86_64.pkg.tar.zst"))
                && !there(&live, &format!("{FOLDER}/pkg/half-1-1-x86_64.pkg.tar.zst.part"))
        );
    }
}

/// The copy of the system comes first: what was fetched beforehand waits in memory when the disk has no room for it, too.
#[test]
fn what_was_fetched_beforehand_does_not_fill_the_disk() {
    for (avail, there_too) in [(3, false), (5, true)] {
        let live = Live::new();
        live.dir.write("prefetch/pkg/something-1-1-x86_64.pkg.tar.zst", "");
        let package = live.dir.path("prefetch/pkg/something-1-1-x86_64.pkg.tar.zst");
        std::fs::File::options().write(true).open(package).unwrap().set_len(2 * GB as u64).unwrap();
        let mut f = live.fake();
        f.mirror.avail = avail * GB;
        updates(&live, &mut f, None);
        assert_eq!(there(&live, &format!("{FOLDER}/pkg/something-1-1-x86_64.pkg.tar.zst")), there_too, "{avail} GB: {:?}", f.out);
    }
}

/// The window's lines before the Install click: new choices go to the download, the whole plan to the install; without a
/// download such a line is no reason to stop.
#[test]
fn the_window_s_choices_reach_the_download() {
    use std::io::Write;
    for keyring in [true, false] {
        let live = Live::new();
        wants_updates(&live);
        let mut f = live.fake();
        f.live_keyring = keyring;
        let (ready_tx, ready_rx) = mpsc::channel();
        f.on_ready = Some(ready_tx);
        let full = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\"")]);
        let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
        window.write_all(format!("{}\n", first_part(&full)).as_bytes()).unwrap();
        let person = std::thread::spawn(move || {
            ready_rx.recv().unwrap();
            for line in [r#"{"stage": "choices", "browsers": ["vivaldi"], "password": "x"}"#, &full] {
                window.write_all(format!("{line}\n").as_bytes()).unwrap();
            }
            window
        });
        assert_eq!(live.run_from(&mut f, Box::new(ours)), 0, "{:?}", f.out);
        drop(person.join().unwrap());
        let told: Vec<String> = beside(&f).into_iter().filter(|e| e.starts_with("told")).collect();
        let expected = [r#"told {"browsers": ["firefox"]}"#, "told whole", r#"told {"browsers": ["vivaldi"]}"#];
        assert_eq!(told, if keyring { expected.to_vec() } else { vec![] });
    }
}

/// "updates": true in a plan is a word for a metered connection, too; it reaches `--updates` with the choices.
#[test]
fn a_plan_that_asks_for_them_gets_them_on_a_metered_connection() {
    for (choices, code) in [(r#"{"updates": true}"#, 0), (r#"{"browsers": []}"#, 3)] {
        let live = Live::new();
        std::fs::create_dir_all(format!("{}/var/lib/pacman/local", live.target())).unwrap();
        let mut f = live.fake();
        f.mirror.avail = 100 * GB;
        f.answers.push((vec!["busctl".into()], "u 1\n".into()));
        let (_, closed) = mpsc::channel();
        assert_eq!(install_system::updates_with(choices, &live.env, live.host.clone(), &mut f, &closed), code, "{choices}: {:?}", f.out);
    }
}

/// Nobody clicks Install in an unattended install: it waits until the updates are ready or cannot be had, and no longer than
/// 30 minutes. A plan without them has none fetched. A two-part plan never waits here: the window asks.
#[test]
fn an_unattended_install_waits_for_the_updates_but_not_forever() {
    const HOUR: u64 = 3_600_000;
    let late = "UPDATES OFF they were not ready after 30 minutes";
    // when what happens: ready, or `--updates` ends without them
    for (after, ready, slept, installed) in
        [(0, true, 0, true), (300_000, true, 300_000, true), (300_000, false, 300_000, false), (HOUR, true, 1_800_000, false)]
    {
        let (live, mut f) = self::ready(false);
        f.beside_runs.store(true, std::sync::atomic::Ordering::SeqCst);
        let file = format!("{}/{FOLDER}/ready", live.target());
        std::fs::rename(&file, format!("{file}.later")).unwrap();
        let then = move |runs: &std::sync::Arc<std::sync::atomic::AtomicBool>| {
            if ready {
                std::fs::rename(format!("{file}.later"), &file).unwrap();
            } else {
                runs.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        };
        if after == 0 {
            then(&f.beside_runs);
        } else {
            f.after_sleep = Some((after, Box::new(then)));
        }
        let what = format!("{after} {ready}");
        assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{what}: {:?}", f.out);
        assert_eq!(f.slept_ms, slept, "{what}");
        assert_eq!(said(&f, "INFO waiting for the updates").len(), usize::from(slept > 0), "{what}");
        assert_eq!(f.out.contains(&"UPDATES INSTALLED".to_string()), installed, "{what}: {:?}", f.out);
        assert_eq!(f.out.contains(&late.to_string()), after == HOUR, "{what}");
        assert_eq!(live.read("var/log/yggdrasil-install-timing.json").contains("waiting for the updates"), slept > 0, "{what}");
        assert_eq!(plain(&f.out).last().unwrap(), "DONE");
        assert!(!there(&live, FOLDER), "{what}: nothing of it is left");
    }
    let (live, mut f) = self::ready(false);
    std::fs::remove_file(format!("{}/{FOLDER}/ready", live.target())).unwrap();
    f.beside_runs.store(true, std::sync::atomic::Ordering::SeqCst);
    let full = plan_with(&[]);
    assert_eq!(live.run(&mut f, &[], &format!("{}\n{full}\n", first_part(&full))), 0, "{:?}", f.out);
    assert_eq!((f.slept_ms, said(&f, "INFO waiting").len()), (0, 0), "the window asked already");
}

#[test]
fn a_plan_says_whether_an_unattended_install_gets_updates() {
    let off = |why: &str| format!("UPDATES OFF {why}");
    for (os_wants, value, started, line) in [
        (true, "false", false, Some(off("the plan leaves them out"))),
        (true, "true", true, None),
        (false, "true", false, Some(off("this medium's installer does not fetch any"))),
        (false, "false", false, None),
    ] {
        let live = Live::new();
        if os_wants {
            wants_updates(&live);
        }
        let mut f = live.fake();
        f.live_keyring = true;
        assert_eq!(live.run(&mut f, &[], &plan_with(&[("updates", value)])), 0, "{:?}", f.out);
        let events = beside(&f);
        assert_eq!(events.iter().any(|e| e.starts_with("unshare")), started, "{os_wants} {value}: {events:?}");
        assert_eq!(events.iter().any(|e| e.starts_with("told") && e.contains(r#""updates": true"#)), started, "{events:?}");
        let got: Vec<String> = said(&f, "UPDATES OFF").into_iter().cloned().collect();
        assert_eq!(got, line.into_iter().collect::<Vec<_>>(), "{os_wants} {value}");
    }
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan_with(&[("updates", "\"yes\"")])), 2);
    assert_eq!(f.out, ["ERROR the updates are neither chosen nor left out (true or false)"]);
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

// ------------------------------------------------ after the Install click: the updates into the new system

const FOLDER: &str = "var/cache/yggdrasil-install-updates";
const SU: [&str; 6] = ["unshare", "--net", "--pid", "--fork", "--kill-child", "pacman"];
const UKI: &str = "boot/EFI/Linux/example-linux.efi";

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|x| x.to_string()).collect()
}

/// An install whose updates are all in and checked when the person clicks Install, on systemd-boot or GRUB.
fn ready(systemd_boot: bool) -> (Live, Fake) {
    let live = Live::new();
    wants_updates(&live);
    let mut f = live.fake();
    if systemd_boot {
        let path = "share/integrations/example-installer.conf";
        let conf = std::fs::read_to_string(live.dir.path(path)).unwrap();
        live.dir.write(path, &(conf + "boot_loader = systemd-boot\n"));
        f.uki_presets("example");
    }
    f.live_keyring = true;
    live.dir.write(&format!("target/{FOLDER}/ready"), "firefox\nmonitor-git\n");
    live.dir.write(&format!("target/{FOLDER}/db/sync/core.db"), "today's core list");
    live.dir.write(&format!("target/{FOLDER}/pkg/a.pkg.tar.zst"), "package");
    live.dir.write("updates/gnupg/pubring.gpg", "the live keys and a new one");
    (live, f)
}

fn write(target: &str, rest: &str, text: &str) {
    let p = std::path::Path::new(target).join(rest);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// pacman's first change: after this line there is no simple way back.
fn started(target: &str) {
    write(target, "var/log/pacman.log", "[ALPM] running 'x.hook'...\n[ALPM] transaction started\n");
}

/// A new kernel is installed; its image is still the old one.
fn new_kernel(target: &str) {
    started(target);
    std::fs::remove_dir_all(format!("{target}/usr/lib/modules/6.99-1-example")).unwrap();
    write(target, "usr/lib/modules/7.0-1-example/pkgbase", "linux\n");
    write(target, "usr/lib/modules/7.0-1-example/vmlinuz", "the new kernel\n");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    for image in [UKI, "boot/initramfs-linux.img"] {
        if std::path::Path::new(target).join(image).exists() {
            fake::set_time(&format!("{target}/{image}"), old);
        }
    }
}

/// The same with its hooks' work done.
fn new_kernel_and_image(target: &str) {
    new_kernel(target);
    write(target, "boot/vmlinuz-linux", "the new kernel\n");
    write(target, UKI, "MZ the new image\n");
    write(target, "boot/initramfs-linux.img", "a new image\n");
}

/// How often a program ran.
fn count(f: &Fake, name: &str) -> usize {
    f.program_calls(name).len()
}

fn said<'a>(f: &'a Fake, start: &str) -> Vec<&'a String> {
    f.out.iter().filter(|l| l.starts_with(start)).collect()
}

fn there(live: &Live, rest: &str) -> bool {
    std::path::Path::new(&live.target()).join(rest).exists()
}

#[test]
fn the_updates_are_one_transaction_without_a_network_after_what_was_not_chosen_is_gone() {
    let (live, mut f) = ready(true);
    f.installed.retain(|x| x != "firefox");
    f.during.push((argv(&SU), new_kernel_and_image));
    f.answers.push((argv(&SU), "Packages (19) a-1 b-1\n".into()));
    f.watch.push(("unshare".into(), "etc/pacman.d/gnupg/pubring.gpg".into()));
    f.watch.push(("unshare".into(), "var/lib/pacman/sync/core.db".into()));
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\"")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let inside: Vec<String> = f.calls.iter().filter(|(a, _)| a[0] == "chroot").map(|(a, _)| a[4..].join(" ")).collect();
    let at = |start: &str| inside.iter().position(|l| l.starts_with(start)).unwrap_or_else(|| panic!("{start}: {inside:?}"));
    let update = at("unshare");
    assert_eq!(inside[update], format!("{} -Su --noconfirm --cachedir /{FOLDER}/pkg firefox", SU.join(" ")));
    assert!(at("pacman -Rns --noconfirm vivaldi") < update && update < at("useradd"));
    let seen: Vec<Option<&str>> = f.seen.iter().map(|(_, s)| s.as_deref()).collect();
    assert_eq!(seen, [Some("the live keys and a new one"), Some("today's core list")]);
    assert!(f.out.contains(&"INFO the updates are installed (19 packages)".to_string()), "{:?}", f.out);
    assert_eq!((count(&f, "mkfs.btrfs"), f.program_calls("mkinitcpio").len()), (1, 2), "made once, in step 7");
    assert_eq!(live.read("var/lib/pacman/sync/core.db"), "today's core list", "the system is as new as its lists");
    assert!(!there(&live, FOLDER) && !std::path::Path::new(&live.dir.path("updates")).exists());
    assert!(said(&f, "WARN").is_empty(), "{:?}", f.out);
}

/// What was fetched beforehand and went in with the updates is not copied into the new system's package cache as well; what
/// they did not bring still is. When they did not go in, all of it is.
#[test]
fn what_went_in_is_not_left_in_the_package_cache() {
    for works in [true, false] {
        let (live, mut f) = ready(true);
        live.dir.write("prefetch/pkg/a.pkg.tar.zst", "package");
        live.dir.write("prefetch/pkg/b.pkg.tar.zst", "another");
        if works {
            f.during.push((argv(&SU), new_kernel_and_image));
        } else {
            f.fail.push(argv(&SU));
        }
        assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
        assert_eq!(f.out.contains(&"UPDATES INSTALLED".to_string()), works, "{:?}", f.out);
        let cached = |name: &str| there(&live, &format!("var/cache/pacman/pkg/{name}.pkg.tar.zst"));
        assert_eq!((cached("a"), cached("b")), (!works, true), "{works}");
    }
}

/// pacman had nothing to do: no start-up image is made again for it.
#[test]
fn a_medium_without_anything_newer_is_left_alone() {
    let (live, mut f) = ready(true);
    f.answers.push((argv(&SU), " there is nothing to do\n".into()));
    f.during.push((argv(&SU), |target| {
        fake::set_time(&format!("{target}/{UKI}"), std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
    }));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
    assert_eq!((count(&f, "mkinitcpio"), said(&f, "WARN").len()), (2, 0), "{:?}", f.out);
    assert!(f.out.contains(&"UPDATES INSTALLED".to_string()));
}

#[test]
fn an_optional_part_s_packages_wait_for_the_first_login() {
    let (live, mut f) = ready(true);
    f.during.push((argv(&SU), new_kernel_and_image));
    live.dir.write(&format!("target/{FOLDER}/pkg/monitor-git-2-1-any.pkg.tar.zst"), "the monitor");
    live.dir.write(&format!("target/{FOLDER}/pkg/monitor-git-2-1-any.pkg.tar.zst.sig"), "its signature");
    f.answers.push((argv(&["pacman", "-Sp", "--print-format", "%f", "monitor-git"]), "monitor-git-2-1-any.pkg.tar.zst\n".into()));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[("extras", r#"["monitor"]"#)])), 0, "{:?}", f.out);
    let kept = "var/cache/pacman/pkg/monitor-git-2-1-any.pkg.tar.zst";
    assert_eq!((live.read(kept), live.read(&format!("{kept}.sig"))), ("the monitor".into(), "its signature".into()));
    assert!(!there(&live, "var/cache/pacman/pkg/a.pkg.tar.zst") && !there(&live, FOLDER));
}

/// pacman ends with 0 when a hook fails: the old image is still there.
#[test]
fn a_hook_that_failed_leaves_an_old_image_which_the_install_makes_again() {
    for systemd_boot in [true, false] {
        let (live, mut f) = ready(systemd_boot);
        f.during.push((argv(&SU), new_kernel));
        if !systemd_boot {
            // mkinitcpio's images, as it makes them
            f.during.push((argv(&["mkinitcpio"]), |target| write(target, "boot/initramfs-linux.img", "a new image\n")));
        }
        assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
        let again = said(&f, "INFO making the start-up files again: ");
        assert_eq!(again.len(), 1, "{:?}", f.out);
        assert_eq!(count(&f, "mkinitcpio"), 4, "both presets, twice");
        assert_eq!((count(&f, "mkfs.btrfs"), said(&f, "WARN").len()), (1, 0), "{:?}", f.out);
        assert_eq!(live.read("boot/vmlinuz-linux"), "the new kernel\n");
    }
}

/// An old image by its time alone, everything else right.
#[test]
fn an_image_from_before_the_update_is_noticed() {
    let (live, mut f) = ready(true);
    f.during.push((argv(&SU), |target| {
        new_kernel(target);
        write(target, "boot/vmlinuz-linux", "the new kernel\n");
    }));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
    assert_eq!(
        said(&f, "INFO making the start-up files again: "),
        [&format!("INFO making the start-up files again: /{UKI} was not made after the update")]
    );
}

#[test]
fn an_image_for_another_kernel_is_noticed() {
    let (live, mut f) = ready(true);
    f.during.push((argv(&SU), |target| {
        new_kernel_and_image(target);
        std::fs::write(format!("{target}/{UKI}"), uki("6.99-1-example")).unwrap();
    }));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
    assert_eq!(
        said(&f, "INFO making the start-up files again: "),
        [&format!("INFO making the start-up files again: /{UKI} is not for the kernel 7.0-1-example")]
    );
    let (live, mut f) = ready(true);
    f.during.push((argv(&SU), |target| {
        new_kernel_and_image(target);
        std::fs::write(format!("{target}/{UKI}"), uki("7.0-1-example")).unwrap();
    }));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
    assert!(said(&f, "INFO making the start-up files again").is_empty());
}

/// The headers of a UKI with the one section that names its kernel, padded as in a real file.
fn uki(version: &str) -> Vec<u8> {
    let mut b = vec![0; 1024];
    b[..2].copy_from_slice(b"MZ");
    b[0x3c] = 0x80;
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    (b[0x86], b[0x94]) = (1, 0xf0);
    let s = 0x80 + 24 + 0xf0;
    b[s..s + 6].copy_from_slice(b".uname");
    b[s + 8] = version.len() as u8;
    b[s + 17] = 2;
    b[s + 21] = 2;
    b[512..512 + version.len()].copy_from_slice(version.as_bytes());
    b
}

#[test]
fn systemd_boot_s_older_program_is_replaced() {
    let (live, mut f) = ready(true);
    f.during.push((argv(&SU), |target| {
        new_kernel_and_image(target);
        write(target, fake::SYSTEMD_BOOT, "MZ a newer systemd-boot\n");
    }));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
    assert_eq!(live.read("boot/EFI/systemd/systemd-bootx64.efi"), "MZ a newer systemd-boot\n");
    assert_eq!((count(&f, "bootctl"), count(&f, "mkfs.btrfs")), (2, 1));
}

#[test]
fn a_pacman_that_changed_nothing_leaves_the_system_as_it_is() {
    let (live, mut f) = ready(true);
    live.dir.write("target/var/lib/pacman/db.lck", "");
    f.fail_saying.push((argv(&SU), "", "error: failed to prepare transaction (could not satisfy dependencies)\n"));
    // right after it: today's lists would make the next `pacman -S` a partial upgrade
    f.watch.push(("useradd".into(), "var/lib/pacman/sync/core.db".into()));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
    assert_eq!((count(&f, "mkfs.btrfs"), count(&f, "unsquashfs"), count(&f, "mkinitcpio")), (1, 1, 2));
    let warned = said(&f, "WARN the updates could not be installed: ");
    assert!(
        warned.len() == 1 && warned[0].ends_with("; the system is as on the install medium, update it after the first start"),
        "{:?}",
        f.out
    );
    assert_eq!(f.seen, [("useradd".to_string(), None)]);
    assert!(!there(&live, "var/lib/pacman/db.lck") && !there(&live, FOLDER));
}

/// The browsers that were not chosen are removed right before the updates, and pacman's log says that too.
#[test]
fn a_removal_before_the_updates_is_not_their_first_change() {
    let (live, mut f) = ready(true);
    let removal = argv(&["pacman", "-Rns", "--noconfirm", "vivaldi"]);
    f.during.push((removal.clone(), started));
    f.fail_saying.push((argv(&SU), "", "error: failed to commit transaction (invalid or corrupted package)\n"));
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\"")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert!(f.calls.iter().any(|(a, _)| a.ends_with(&removal)), "{:?}", f.calls);
    assert!(live.read("var/log/pacman.log").contains("transaction started"));
    assert_eq!((count(&f, "mkfs.btrfs"), count(&f, "unsquashfs")), (1, 1), "the system is not made again");
    assert_eq!(said(&f, "WARN the updates could not be installed: ").len(), 1, "{:?}", f.out);
}

/// The second time is the first time's plan: the same partitions, the encryption still open, a kept EFI partition kept, nothing
/// in the firmware twice, and the window's steps go on.
#[test]
fn a_pacman_that_broke_off_has_the_system_made_again_without_the_updates() {
    let password = "\"a made-up disk password\"";
    let encrypted = [("encrypt", "true"), ("encrypt_password", password)];
    for (systemd_boot, windows, plan) in [
        (true, false, plan_with(&[])),
        (true, false, plan_with(&encrypted)),
        (false, false, plan_with(&encrypted)),
        (true, true, sd_beside_windows()),
        (false, true, manual_plan(&encrypted)),
        (true, false, two_disks(&encrypted)),
        (false, false, two_disks(&encrypted)),
    ] {
        let second = |f: &mut Fake| {
            if plan.contains("/dev/vdy") {
                f.disks.push(Disk::empty("/dev/vdy", 300_000_000_000));
            }
        };
        let once = {
            let (live, mut f) = ready(systemd_boot);
            if windows {
                f.disks[0] = Disk::windows("/dev/vdz");
            }
            second(&mut f);
            f.during.push((argv(&SU), new_kernel_and_image));
            assert_eq!(live.run(&mut f, &[], &plan), 0, "{:?}", f.out);
            f
        };
        let (live, mut f) = ready(systemd_boot);
        if windows {
            f.disks[0] = Disk::windows("/dev/vdz");
        }
        second(&mut f);
        f.during.push((argv(&SU), started));
        // root reads the key file whatever its mode is; who runs this test does not
        f.during.push((argv(&SU), |target| {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(format!("{target}/crypto_keyfile.bin"), std::fs::Permissions::from_mode(0o600));
        }));
        f.fail_saying.push((argv(&SU), "", "error: could not extract /usr/lib/x (Input/output error)\n"));
        assert_eq!(live.run(&mut f, &[], &plan), 0, "{:?}", f.out);
        // the second copy moves the bar of the step the window shows
        assert!(f.out.contains(&"PROGRESS 8 58.7000 setting up the system without the updates (55 % copied)".to_string()), "{:?}", f.out);
        let what = format!("systemd-boot {systemd_boot}, Windows {windows}: {:?}", f.out);
        // without the folder made up for this run
        let calls = |f: &Fake, name: &str| {
            let own = f.target.trim_end_matches("target");
            f.program_calls(name).into_iter().map(|(a, _)| a.join(" ").replace(own, "")).collect::<Vec<_>>()
        };
        for name in ["mkfs.btrfs", "mkfs.ext4", "mkfs.vfat", "unsquashfs"] {
            let first = calls(&once, name);
            assert_eq!(calls(&f, name), [first.clone(), first].concat(), "{name}, {what}");
        }
        for name in ["sfdisk", "wipefs", "efibootmgr", "blkdiscard", "cryptsetup"] {
            assert_eq!(calls(&f, name), calls(&once, name), "{name}, {what}");
        }
        assert_eq!(f.nvram.len(), once.nvram.len(), "{what}");
        if windows {
            assert!(!calls(&f, "mkfs.vfat").iter().any(|a| a.contains("/dev/vdz1")), "{what}");
        }
        // the steps' numbers, without the times beside them
        let steps = |f: &Fake| said(f, "STEP").iter().map(|l| l.split(' ').nth(1).unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(steps(&f), steps(&once), "{what}");
        // everything is off the disk between the update and the second formatting
        let at = |name: &str, from: usize| from + f.calls[from..].iter().position(|(a, _)| a.iter().any(|x| x == name)).unwrap();
        let update = at("unshare", f.calls.iter().position(|(a, _)| a[0] == "chroot" && a[4] == "unshare").unwrap());
        assert!(at("umount", update) < at("mkfs.btrfs", update), "{what}");
        assert_eq!(said(&f, "WARN the updates could not be installed: ").len(), 1, "{what}");
        assert!(!std::path::Path::new(&live.dir.path("keys")).exists(), "{what}");
        let key = std::path::Path::new(&f.target).join("etc/cryptsetup-keys.d/example-home.key");
        assert_eq!(key.exists(), plan.contains("/dev/vdy"), "the second system has the key too: {what}");
        assert!(f.out.iter().any(|l| l.contains("the updates could not be installed; setting up the system without them")), "{what}");
    }
}

/// The images are wrong even after the install made them itself: the way back, too.
#[test]
fn start_up_files_that_stay_wrong_have_the_system_made_again() {
    let (live, mut f) = ready(true);
    f.during.push((argv(&SU), |target| {
        new_kernel(target);
        write(target, "etc/mkinitcpio.d/linux.preset", "PRESETS=()\ndefault_uki=\"/boot/EFI/Linux/example-linux.efi\"\n");
    }));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 0, "{:?}", f.out);
    assert_eq!((count(&f, "mkfs.btrfs"), said(&f, "WARN the updates could not be installed: ").len()), (2, 1), "{:?}", f.out);
}

#[test]
fn a_disk_still_in_use_is_never_formatted() {
    // umount refuses; one mount is left; what is mounted cannot be told
    for (fails, mounted) in [(Some("umount"), "/dev/sdy1\n"), (None, "/dev/vdz2[/@log]\n"), (Some("findmnt"), "")] {
        let (live, mut f) = ready(true);
        f.during.push((argv(&SU), started));
        f.fail_saying.push((argv(&SU), "", "error: x\n"));
        f.fail.extend(fails.map(|p| argv(&[p, if p == "umount" { "-R" } else { "-rno" }])));
        f.answers.push((argv(&["findmnt", "-rno"]), mounted.into()));
        assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 1);
        assert_eq!(count(&f, "mkfs.btrfs"), 1);
        assert!(f.out.iter().any(|l| l.contains("the unfinished system is still in use")), "{:?}", f.out);
    }
}

#[test]
fn a_medium_that_is_gone_is_said_before_the_disk_is_formatted() {
    let (live, mut f) = ready(true);
    f.during.push((argv(&SU), |target| {
        started(target);
        std::fs::remove_file(format!("{target}/../medium/airootfs.sfs")).unwrap();
    }));
    f.fail_saying.push((argv(&SU), "", "error: x\n"));
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 1);
    assert_eq!(count(&f, "mkfs.btrfs"), 1);
    assert!(f.out.iter().any(|l| l.contains("the install medium can no longer be read")), "{:?}", f.out);
}

// ------------------------------------------------ before the Install click: the updates go in while the person is at the pages

/// The person clicks Install once a line beginning with `after` was said; the exit code.
fn click_after(live: &Live, f: &mut Fake, full: &str, after: &str) -> i32 {
    use std::io::Write;
    let (said_tx, said_rx) = mpsc::channel();
    f.on_said = Some((after.into(), said_tx));
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    window.write_all(format!("{}\n", first_part(full)).as_bytes()).unwrap();
    let line = format!("{full}\n");
    let person = std::thread::spawn(move || {
        let said = said_rx.recv_timeout(std::time::Duration::from_secs(20)).is_ok();
        window.write_all(line.as_bytes()).unwrap();
        said
    });
    let code = live.run_from(f, Box::new(ours));
    assert!(person.join().unwrap(), "{after} was never said: {:?}", f.out);
    code
}

fn at(f: &Fake, start: &str) -> usize {
    f.out.iter().position(|l| l.starts_with(start)).unwrap_or_else(|| panic!("{start}: {:?}", f.out))
}

/// The calls of the updates' own pacman, from its operation on.
fn updates_calls(f: &Fake) -> Vec<Vec<String>> {
    f.program_calls("unshare").iter().map(|(a, _)| a[4 + SU.len()..].to_vec()).collect()
}

const FIREFOX: [(&str, &str); 2] = [("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\"")];

/// They go in without anything of the person's choices, while `--updates` holds still; it goes on afterwards for what is chosen.
/// The click then finds them in: no step 8 before it, and no second time.
#[test]
fn the_updates_go_in_before_the_click() {
    for runs in [true, false] {
        let (live, mut f) = ready(true);
        f.beside_runs.store(runs, std::sync::atomic::Ordering::SeqCst);
        f.during.push((argv(&SU), new_kernel_and_image));
        assert_eq!(click_after(&live, &mut f, &plan_with(&FIREFOX), "UPDATES INSTALLED"), 0, "{:?}", f.out);
        let calls = updates_calls(&f);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(!calls[0].iter().any(|a| a == "firefox"), "nothing chosen: {calls:?}");
        assert!(at(&f, "READY") < at(&f, "UPDATES INSTALLED") && at(&f, "UPDATES INSTALLED") < at(&f, "STEP 8"), "{:?}", f.out);
        // (the bar's beginning comes right before the step)
        assert!(f.out[at(&f, "READY")..at(&f, "STEP 8") - 1].iter().all(|l| !l.starts_with("PROGRESS")), "{:?}", f.out);
        assert!(!f.out.iter().any(|l| l.starts_with("PROGRESS") && l.contains("installing the updates")), "{:?}", f.out);
        assert!(f.out.iter().any(|l| l.starts_with("PROGRESS") && l.ends_with("removing what was not chosen")), "{:?}", f.out);
        assert_eq!(said(&f, "STEP 8").len(), 1);
        // what was not chosen goes after the click only
        let (update, removal) = (
            f.calls.iter().position(|(a, _)| a.iter().any(|x| x == "-Su")).unwrap(),
            f.calls.iter().position(|(a, _)| a.iter().any(|x| x == "-Rns")).unwrap(),
        );
        assert!(update < removal);
        let told: Vec<String> = beside(&f).into_iter().filter(|e| ["told hold", "told go on"].contains(&e.as_str())).collect();
        assert_eq!(told, if runs { vec!["told hold", "told go on"] } else { vec!["told go on"] });
        assert!(!there(&live, FOLDER) && said(&f, "WARN").is_empty(), "{:?}", f.out);
    }
}

/// The updates go in; the second time a browser alone, a while later: the images stay as the updates made them.
fn updates_then_a_browser(target: &str) {
    if !std::path::Path::new(target).join("usr/lib/modules/7.0-1-example").exists() {
        return new_kernel_and_image(target);
    }
    // (should the system be made again, its folder of lists is a new one)
    std::fs::remove_dir_all(format!("{target}/var/lib/pacman/sync")).unwrap();
    let log = std::fs::read_to_string(format!("{target}/var/log/pacman.log")).unwrap();
    write(target, "var/log/pacman.log", &format!("{log}[ALPM] transaction started\n"));
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    [UKI, "boot/initramfs-linux.img"].iter().for_each(|image| fake::set_time(&format!("{target}/{image}"), earlier));
}

/// What was chosen after they went in, and has been fetched since, goes in after the click. When that fails before the first
/// change, the updates are in all the same, and the browser is fetched as ever; after it, the system is made again without
/// them, and the window, which was told that they are in, hears of it.
#[test]
fn what_is_chosen_later_goes_in_after_the_click() {
    for (fails, changed) in [(false, true), (true, false), (true, true)] {
        let (live, mut f) = ready(true);
        f.installed.retain(|p| p != "firefox");
        if changed {
            f.during.push((argv(&SU), updates_then_a_browser));
        }
        if fails {
            let mut second = argv(&SU);
            second.extend(argv(&["-Su", "--noconfirm", "--cachedir", &format!("/{FOLDER}/pkg"), "firefox"]));
            f.fail_saying.push((second, "", "error: failed to commit transaction (conflicting files)\n"));
        }
        assert_eq!(click_after(&live, &mut f, &plan_with(&FIREFOX), "UPDATES INSTALLED"), 0, "{:?}", f.out);
        let calls = updates_calls(&f);
        assert_eq!(calls.iter().map(|c| c.iter().any(|a| a == "firefox")).collect::<Vec<_>>(), [false, true], "{calls:?}");
        assert_eq!((said(&f, "UPDATES INSTALLED").len(), said(&f, "WARN").len()), (1, 0), "{:?}", f.out);
        assert_eq!(said(&f, "UPDATES OFF they could not be installed: ").len(), usize::from(fails && changed), "{:?}", f.out);
        assert_eq!(said(&f, "SAID what was chosen did not go in").len(), usize::from(fails && !changed), "{:?}", f.out);
        let alone = f.program_calls("pacman").iter().any(|(a, _)| a.contains(&"-S".to_string()) && a.contains(&"firefox".to_string()));
        assert_eq!(alone, fails);
        let own_lists = f.out.contains(&"INFO package lists: the new system's own, fetched during the install".to_string());
        assert_eq!(own_lists, !(fails && changed), "{:?}", f.out);
        if !fails {
            assert_eq!((count(&f, "mkfs.btrfs"), f.program_calls("mkinitcpio").len()), (1, 2), "made once, in step 7");
        }
        assert!(!there(&live, FOLDER));
    }
}

/// A browser that the mirrors no longer have as the lists know it: the updates that did not go in do not come back with it
/// unchecked, and once they are in, newer ones do not come over a metered connection.
#[test]
fn a_browser_does_not_bring_updates_after_they_were_tried() {
    let old = "error: failed retrieving file 'firefox-1-1-any.pkg.tar.zst' from mirror.invalid : The requested URL returned error: 404\nerror: failed to commit transaction (failed to retrieve some files)\n";
    for (went_in, metered) in [(true, true), (true, false), (false, false)] {
        let (live, mut f) = ready(true);
        live.dir.write(&format!("target/{FOLDER}/ready"), "monitor-git\n");
        f.installed.retain(|p| p != "firefox");
        f.answers.push((argv(&["busctl"]), if metered { "u 1\n" } else { "u 4\n" }.into()));
        f.fail_saying.push((argv(&["pacman", "-S"]), "", old));
        if !went_in {
            f.during.push((argv(&SU), started));
            f.fail_saying.push((argv(&SU), "", "error: failed to commit transaction (conflicting files)\n"));
        }
        let after = if went_in { "UPDATES INSTALLED" } else { "UPDATES OFF" };
        assert_eq!(click_after(&live, &mut f, &plan_with(&FIREFOX), after), 0, "{:?}", f.out);
        let brings = went_in && !metered;
        assert_eq!(f.program_calls("pacman").iter().any(|(a, _)| a[5] == "-Syu"), brings, "{went_in} {metered}");
        let why = if went_in {
            "it may need newer updates, which are not installed (the connection is metered)"
        } else {
            "it may need the updates, which are not installed (they could not be installed)"
        };
        assert_eq!(
            said(&f, "WARN could not install firefox: the download failed; ").iter().any(|l| l.contains(why)),
            !brings,
            "{:?}",
            f.out
        );
        assert_eq!(said(&f, "UPDATES INSTALLED").is_empty(), !went_in, "{:?}", f.out);
    }
}

/// The click while they go in: from then on it is step 8, with how far they are.
#[test]
fn a_click_while_they_go_in_shows_how_far_they_are() {
    use std::io::Write;
    let (live, mut f) = ready(true);
    let full = plan_with(&FIREFOX);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    window.write_all(format!("{}\n", first_part(&full)).as_bytes()).unwrap();
    f.clicks = Some(("unshare".into(), window, full));
    f.prints.push((
        argv(&SU),
        vec![(0, "Packages (2) a-2-1  b-2-1\n".into()), (0, "upgrading a...\n".into()), (9_000, "upgrading b...\n".into())],
    ));
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 0, "{:?}", f.out);
    assert_eq!((said(&f, "STEP 8").len(), updates_calls(&f).len()), (1, 1), "{:?}", f.out);
    let (step, installed) = (at(&f, "STEP 8"), at(&f, "UPDATES INSTALLED"));
    // the bar's place comes first: the window shows a step it knows no more of half done
    assert!(f.out[step - 1].starts_with("PROGRESS 8 "), "{:?}", f.out);
    assert!(step < installed && f.out[step..installed].iter().any(|l| l.contains("upgrading b (2 of 2)")), "{:?}", f.out);
    // the bar never goes back
    let bar: Vec<f64> = said(&f, "PROGRESS 8 ").iter().map(|l| l.split(' ').nth(2).unwrap().parse().unwrap()).collect();
    assert!(bar.windows(2).all(|w| w[0] <= w[1]), "{bar:?}");
}

/// The click, or the window closing, while the system is made again without them: step 8 begins there, or the install stops.
#[test]
fn a_click_or_a_closed_window_while_the_system_is_made_again() {
    use std::io::Write;
    for clicks in [true, false] {
        let (live, mut f) = ready(true);
        let full = plan_with(&FIREFOX);
        let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
        window.write_all(format!("{}\n", first_part(&full)).as_bytes()).unwrap();
        f.during.push((argv(&SU), started));
        f.fail_saying.push((argv(&SU), "", "error: failed to commit transaction (conflicting files)\n"));
        // (without the click: an empty line, as a closed window gives)
        f.clicks = Some(("mkfs.btrfs".into(), window, if clicks { full } else { String::new() }));
        assert_eq!(live.run_from(&mut f, Box::new(ours)), i32::from(!clicks), "{:?}", f.out);
        assert_eq!(count(&f, "mkfs.btrfs"), 2);
        assert_eq!((said(&f, "STEP 8").len(), said(&f, "UPDATES OFF").len()), if clicks { (1, 1) } else { (0, 0) }, "{:?}", f.out);
        if clicks {
            assert!(at(&f, "STEP 8") < at(&f, "UPDATES OFF"), "{:?}", f.out);
            let bar: Vec<f64> = said(&f, "PROGRESS 8 ").iter().map(|l| l.split(' ').nth(2).unwrap().parse().unwrap()).collect();
            assert!(bar[0] > 0.0 && bar.windows(2).all(|w| w[0] <= w[1]), "{bar:?}");
        } else {
            assert!(f.out.last().unwrap().starts_with("ERROR stopped before the rest of the choices came"), "{:?}", f.out);
        }
    }
}

/// The window closed while they go in: pacman is ended, and nothing is set up a second time.
#[test]
fn closing_the_window_while_they_go_in_stops_the_install() {
    use std::io::Write;
    let (live, mut f) = ready(true);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    window.write_all(format!("{}\n", first_part(&plan_with(&[]))).as_bytes()).unwrap();
    f.hang_up = Some(("unshare".into(), window));
    f.during.push((argv(&SU), started));
    f.prints.push((argv(&SU), vec![(60_000, "upgrading a...\n".into())]));
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 1, "{:?}", f.out);
    assert!(said(&f, "ERROR stopped before the rest of the choices came").len() == 1, "{:?}", f.out);
    assert_eq!((count(&f, "mkfs.btrfs"), said(&f, "STEP 8").len(), said(&f, "UPDATES INSTALLED").len()), (1, 0, 0));
    assert!(f.out_at.last().unwrap() - f.out_at[at(&f, "READY")] < 2_000, "pacman was not waited for: {:?}", f.out_at);
    let events = beside(&f);
    let (ended, off) = (events.iter().position(|e| e == "ended"), events.iter().rposition(|e| e == "umount"));
    assert!(ended.is_some() && ended < off, "{events:?}");
}

/// Nothing of the updates goes onto an EFI partition that is kept as it is before the click.
#[test]
fn a_kept_efi_partition_has_them_wait_for_the_click() {
    let (live, mut f) = ready(true);
    f.disks[0] = Disk::windows("/dev/vdz");
    let plan = sd_beside_windows();
    let (tx, rx) = mpsc::channel();
    f.on_ready = Some(tx);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    use std::io::Write;
    window.write_all(format!("{}\n", first_part(&plan)).as_bytes()).unwrap();
    let person = std::thread::spawn(move || {
        rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(900));
        window.write_all(format!("{plan}\n").as_bytes()).unwrap();
    });
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 0, "{:?}", f.out);
    person.join().unwrap();
    assert!(at(&f, "STEP 8") < at(&f, "UPDATES INSTALLED"), "{:?}", f.out);
}

/// They cannot be installed: before the first change the system stays, after it the system is made again, both before the click.
/// The window hears why, `--updates` has ended before the disk is touched, and the install goes on after the click.
#[test]
fn updates_that_fail_before_the_click() {
    for changed in [false, true] {
        let (live, mut f) = ready(true);
        f.beside_runs.store(true, std::sync::atomic::Ordering::SeqCst);
        if changed {
            f.during.push((argv(&SU), started));
        }
        f.fail_saying.push((argv(&SU), "", "error: failed to commit transaction (invalid or corrupted package (PGP signature))\n"));
        assert_eq!(click_after(&live, &mut f, &plan_with(&FIREFOX), "UPDATES OFF"), 0, "{:?}", f.out);
        assert_eq!(said(&f, "UPDATES OFF"), ["UPDATES OFF they could not be installed: the signature check failed"]);
        assert!(at(&f, "UPDATES OFF") < at(&f, "STEP 8") && said(&f, "WARN").is_empty(), "{:?}", f.out);
        assert_eq!(count(&f, "mkfs.btrfs"), if changed { 2 } else { 1 });
        assert_eq!((updates_calls(&f).len(), said(&f, "UPDATES INSTALLED").len()), (1, 0));
        let events = beside(&f);
        assert!(!events.contains(&"told go on".to_string()), "{events:?}");
        let after = &events[events.iter().position(|e| e == "STEP 7").unwrap()..];
        assert!(after.iter().position(|e| e == "ended") < after.iter().position(|e| e == "umount"), "{events:?}");
        assert!(!there(&live, FOLDER));
    }
}

/// `--updates` holds still when it is told to, between two batches or with all of them in, and goes on with what is chosen by
/// then. Whatever becomes of that, the updates are in.
#[test]
fn it_holds_still_while_they_go_in() {
    let monitor = || News::Choices(r#"{"browsers": ["vivaldi"], "extras": ["monitor"]}"#.into());
    for (loading, fails) in [(false, false), (false, true), (true, false)] {
        let live = Live::new();
        std::fs::create_dir_all(format!("{}/var/lib/pacman/local", live.target())).unwrap();
        let mut f = live.fake();
        f.mirror.avail = 100 * GB;
        let (tell, news) = mpsc::channel();
        f.on_line.push(("UPDATES 4 4 416000000 416000000".into(), tell.clone(), vec![News::Whole]));
        f.on_line.push(("UPDATES READY".into(), tell.clone(), vec![if loading { monitor() } else { News::Hold }]));
        if loading {
            // the browser or part chosen last is on its way
            f.on_line.push(("UPDATES 3 4 21 30000021".into(), tell.clone(), vec![News::Hold]));
        }
        let held = format!("{}/{FOLDER}/held", live.target());
        let gone = live.dir.path("target/mirrors-gone");
        let install = std::thread::spawn(move || {
            let from = std::time::Instant::now();
            while !std::path::Path::new(&held).exists() {
                assert!(from.elapsed().as_secs() < 20, "it never held still");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            tell.send(monitor()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
            std::fs::remove_file(&held).unwrap();
            if fails {
                std::fs::write(gone, "").unwrap();
            }
            tell.send(News::GoOn).unwrap();
        });
        let code = install_system::updates_with("{}", &live.env, live.host.clone(), &mut f, &news);
        install.join().unwrap();
        assert_eq!(code, if fails { 3 } else { 0 }, "{:?}", f.out);
        assert_eq!(f.out.last().unwrap(), if fails { "UPDATES INSTALLED" } else { "UPDATES READY" }, "{:?}", f.out);
        assert!(said(&f, "UPDATES OFF").is_empty(), "{:?}", f.out);
        if !fails {
            assert_eq!(live.read(&format!("{FOLDER}/ready")), "monitor-git\n");
        }
    }
}
