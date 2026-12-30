//! The updates fetched while the install goes on (src/updates.rs) on a made-up computer (tests/fake): what `--updates` fetches
//! and in which order, why it stops, and when the install starts it, tells it and ends it. Nothing is downloaded.

mod fake;

use fake::{first_part, manual_plan, plain, plan_with, sd_beside_windows, Disk, Fake, Live, GB};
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
const SU: [&str; 5] = ["unshare", "--net", "--pid", "--fork", "pacman"];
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
    ] {
        let once = {
            let (live, mut f) = ready(systemd_boot);
            if windows {
                f.disks[0] = Disk::windows("/dev/vdz");
            }
            f.during.push((argv(&SU), new_kernel_and_image));
            assert_eq!(live.run(&mut f, &[], &plan), 0, "{:?}", f.out);
            f
        };
        let (live, mut f) = ready(systemd_boot);
        if windows {
            f.disks[0] = Disk::windows("/dev/vdz");
        }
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
        for name in ["mkfs.btrfs", "mkfs.vfat", "unsquashfs"] {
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
