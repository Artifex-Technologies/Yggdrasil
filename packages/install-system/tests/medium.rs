//! --check-medium on a made-up computer (tests/fake): the image read at the lowest priority and checked against the checksum
//! beside it, only when memory holds it; its verdict; and the install's first step, which waits for a check under way and
//! refuses a damaged medium before any program runs.

mod fake;

use fake::{plain, plan, Live};
use sha2::{Digest, Sha512};

fn sum(data: &[u8]) -> String {
    Sha512::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// The made-up medium's image (`squashfs\n`) with mkarchiso's checksum line beside it.
fn with_checksum(live: &Live, of: &[u8]) {
    live.dir.write("medium/airootfs.sha512", &format!("{}  airootfs.sfs\n", sum(of)));
}

/// Nothing ran but what every stop does (unmount the new system, which was never mounted):
/// no lsblk, no disk tool.
fn only_the_stops_cleanup(live: &Live, f: &fake::Fake) -> Result<(), String> {
    let calls: Vec<String> = f.calls.iter().map(|(a, _)| a.join(" ")).collect();
    if calls == [format!("umount -R {}", live.target())] {
        Ok(())
    } else {
        Err(format!("{calls:?}"))
    }
}

fn verdict(live: &Live) -> String {
    std::fs::read_to_string(live.dir.path("run-install/medium")).unwrap_or_default()
}

#[test]
fn a_whole_medium_is_good_and_read_at_the_lowest_priority() {
    let live = Live::new();
    with_checksum(&live, b"squashfs\n");
    let mut f = live.fake();
    assert_eq!(live.check_medium(&mut f, &|| false), 0, "{:?}", f.out);
    assert_eq!(f.out, ["MEDIUM good"]);
    assert_eq!(verdict(&live), "good\n");
    assert!(f.lowered, "nice 19 and the idle I/O class");
    assert!(f.calls.is_empty(), "no program: the image is read by the program itself");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(live.dir.path("run-install")).unwrap().permissions().mode() & 0o777, 0o700);
}

#[test]
fn a_damaged_medium_is_bad() {
    let live = Live::new();
    with_checksum(&live, b"what the image was\n");
    let mut f = live.fake();
    assert_eq!(live.check_medium(&mut f, &|| false), 0);
    assert_eq!(f.out, ["MEDIUM bad"]);
    assert_eq!(verdict(&live), "bad\n");
}

#[test]
fn skipped_without_room_or_checksum_and_stopped_by_the_window() {
    // not enough free memory for the image and 2 GiB: nothing is read
    let live = Live::new();
    with_checksum(&live, b"squashfs\n");
    live.dir.write("meminfo", "MemTotal: 4000000 kB\nMemAvailable:    2097152 kB\n");
    let mut f = live.fake();
    assert_eq!(live.check_medium(&mut f, &|| false), 0);
    assert_eq!(verdict(&live), "skipped (not enough free memory to keep the image)\n");
    assert!(!f.lowered);
    // no checksum beside the image
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.check_medium(&mut f, &|| false), 0);
    assert_eq!(verdict(&live), "skipped (no checksum beside the image)\n");
    // the window closed: stopped, no verdict on the medium
    let live = Live::new();
    with_checksum(&live, b"squashfs\n");
    let mut f = live.fake();
    assert_eq!(live.check_medium(&mut f, &|| true), 0);
    assert_eq!(f.out, ["STOPPED"]);
    assert_eq!(verdict(&live), "stopped\n");
    // as a user
    let live = Live::new();
    let mut f = live.fake();
    f.euid = 1000;
    assert_eq!(live.check_medium(&mut f, &|| false), 1);
    assert_eq!(f.out, ["ERROR the check needs administrator permission"]);
}

#[test]
fn the_install_refuses_a_damaged_medium_before_anything_runs() {
    let live = Live::new();
    live.dir.write("run-install/medium", "bad\n");
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(
        plain(&f.out),
        [
            "STEP 1 10 Checking your computer",
            "ERROR the system image on this USB stick is damaged (it doesn't match its checksum). Write the Example ISO to the stick \
             again and start over"
        ]
    );
    assert_eq!(only_the_stops_cleanup(&live, &f), Ok(()));
    // a whole one is said and the install goes on; no check (or a skipped one) changes nothing
    for (said, line) in [("good\n", Some("INFO the USB stick was checked, and its system image is intact")), ("skipped (x)\n", None)] {
        let live = Live::new();
        live.dir.write("run-install/medium", said);
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
        assert_eq!(f.out.iter().any(|l| l.contains("was checked")), line.is_some());
        if let Some(l) = line {
            assert_eq!(f.out[1], l);
        }
    }
}

/// A check still reading when the Disk page is confirmed: the install waits for its verdict, then acts on it.
#[test]
fn the_install_waits_for_a_check_under_way() {
    use std::os::unix::io::AsRawFd;
    let live = Live::new();
    live.dir.write("run-install/medium", "running\n");
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(live.dir.path("run-install/medium.lock")).unwrap();
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
    let verdict_path = live.dir.path("run-install/medium");
    let checker = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::write(verdict_path, "bad\n").unwrap();
        drop(lock);
    });
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    checker.join().unwrap();
    assert_eq!(f.out[1], "INFO waiting for the check of the USB stick to finish");
    assert!(f.out.last().unwrap().starts_with("ERROR the system image on this USB stick is damaged"));
    assert_eq!(only_the_stops_cleanup(&live, &f), Ok(()));
}

/// YGG-281: the copy (unsquashfs) failing on a medium that was not found whole says in plain words that the USB stick may be
/// damaged, what to do, and unsquashfs's own words after it; when the check was skipped for lack of memory it says why the
/// stick was not checked. A medium checked whole keeps the plain failure.
#[test]
fn a_failed_copy_from_an_unchecked_stick_says_it_may_be_damaged() {
    for (verdict, damaged, memory) in
        [(Some("skipped (not enough free memory to keep the image)\n"), true, true), (None, true, false), (Some("good\n"), false, false)]
    {
        let live = Live::new();
        if let Some(v) = verdict {
            live.dir.write("run-install/medium", v);
        }
        let mut f = live.fake();
        f.fail.push(vec!["unsquashfs".into()]);
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1, "{:?}", f.out);
        let error = f.out.last().unwrap();
        assert!(error.starts_with("ERROR couldn't copy the system"), "{error}");
        assert!(error.ends_with(" unsquashfs said: unsquashfs: failed (made up)"), "the details last: {error}");
        assert_eq!(error.contains("the USB stick may be damaged"), damaged, "{verdict:?}: {error}");
        assert_eq!(error.contains("too little") || error.contains("free memory"), memory, "{verdict:?}: {error}");
        if damaged {
            assert!(error.contains("write the Example ISO to the stick again"), "{error}");
            assert!(error.contains("checksum"), "how to check it: {error}");
        }
        assert!(f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"]), "unmounted");
    }
}

/// A full disk is no fault of the stick's: the error says so, also when the stick was not checked.
#[test]
fn a_copy_that_fills_the_disk_says_so() {
    for verdict in [None, Some("good\n")] {
        let live = Live::new();
        if let Some(v) = verdict {
            live.dir.write("run-install/medium", v);
        }
        let mut f = live.fake();
        let said = "Write on output file failed because No space left on device";
        f.fail_saying.push((vec!["unsquashfs".into()], "", said));
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1, "{:?}", f.out);
        let error = format!("ERROR couldn't copy the system: there isn't enough free space on the disk. unsquashfs said: {said}");
        assert_eq!(f.out.last(), Some(&error), "{verdict:?}");
    }
}
