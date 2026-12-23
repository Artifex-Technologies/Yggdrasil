//! Secure Boot's set-up in the install (YGG-296 on GRUB, YGG-455 on systemd-boot) on the made-up computer: what an OS that asks
//! for it (`secure_boot = yes`) gets, why the others get nothing, and the first start's enrollment.

mod fake;

use fake::{plain, plan, Live};
use install_system::secure_boot;

const EFI: &str = "/boot/efi/EFI";

/// A computer in setup mode with a TPM 2.0, an OS that asks for Secure Boot and has sbctl.
fn set_up() -> (Live, fake::Fake) {
    let live = Live::new();
    let conf = live.dir.path("share/integrations/example-installer.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, text + "secure_boot = yes\n").unwrap();
    firmware(&live, Some(0), Some(1));
    let mut f = live.fake();
    f.medium.push(("usr/bin/sbctl".into(), "#!/bin/sh\n".into()));
    // sbctl's package hook makes its folder with empty lists in every image that has it, and no keys: no reason to refuse
    f.medium.push(("var/lib/sbctl/files.json".into(), "{}\n".into()));
    f.medium.push(("var/lib/sbctl/bundles.json".into(), "{}\n".into()));
    // grub-install leaves its files on the EFI partition, as the real one does
    f.grub_files = true;
    // sbctl's answer to the check: every file the install signs, signed
    f.answers.push((
        verify_prefix(),
        signed(&[&format!("{EFI}/Example/grubx64.efi"), &format!("{EFI}/BOOT/BOOTX64.EFI"), "/boot/vmlinuz-linux"]),
    ));
    (live, f)
}

fn firmware(live: &Live, secure: Option<u8>, setup: Option<u8>) {
    let guid = yggdrasil_conf::secure_boot::GLOBAL;
    for (var, value) in [("SecureBoot", secure), ("SetupMode", setup)] {
        let file = live.dir.path(&format!("firmware/efi/efivars/{var}-{guid}"));
        let _ = std::fs::remove_file(&file);
        if let Some(v) = value {
            std::fs::write(file, [6, 0, 0, 0, v]).unwrap();
        }
    }
}

fn verify_prefix() -> Vec<String> {
    ["ESP_PATH=/boot/efi", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec()
}

fn signed(files: &[&str]) -> String {
    let rows: Vec<String> = files.iter().map(|f| format!(r#"{{"file_name": "{f}", "is_signed": 1}}"#)).collect();
    format!("[{}]", rows.join(", "))
}

/// The programs run inside the new system, from the program's own name on (the chroot and search path left out).
fn inside(f: &fake::Fake) -> Vec<String> {
    f.calls.iter().filter(|(a, _)| a[0] == "chroot").map(|(a, _)| a[4..].join(" ")).collect()
}

fn at(calls: &[String], prefix: &str) -> usize {
    calls.iter().position(|c| c.starts_with(prefix)).unwrap_or_else(|| panic!("{prefix}: {calls:?}"))
}

fn grub_installs(f: &fake::Fake) -> Vec<String> {
    inside(f).into_iter().filter(|c| c.starts_with("grub-install")).collect()
}

/// The certificate the install left for programs without root; None: none, so nobody is told to switch Secure Boot on.
fn signed_with(live: &Live) -> Option<String> {
    std::fs::read_to_string(format!("{}{}", live.target(), yggdrasil_conf::secure_boot::SIGNED_WITH)).ok()
}

/// What an install without Secure Boot's set-up ran (the grub-install lines of the existing tests).
const PLAIN_GRUB: [&str; 2] = [
    "grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=Example --recheck --no-nvram",
    "grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable",
];

#[test]
fn an_os_that_asks_gets_keys_signed_files_and_a_grub_built_for_secure_boot() {
    let (live, mut f) = set_up();
    // what the marker is when each systemctl runs: only the last one, the unit's enabling, finds it there
    f.watch.push(("systemctl".into(), secure_boot::MARKER.trim_start_matches('/').into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let out = plain(&f.out);
    let said: Vec<&String> = out.iter().filter(|l| l.starts_with("INFO Secure Boot")).collect();
    assert_eq!(said.len(), 3, "the state line (step 1), the decision (step 7), the result (step 9): {said:?}");
    assert!(said[0].starts_with("INFO Secure Boot is in setup mode"), "{said:?}");
    assert!(said[1].starts_with("INFO Secure Boot is set up: "), "{said:?}");
    assert!(said[2].starts_with("INFO Secure Boot: keys made and 3 boot files signed"), "{said:?}");
    let step7 = out.iter().position(|l| l == "STEP 7 10 Making the start-up image").unwrap();
    let step8 = out.iter().position(|l| l.starts_with("STEP 8")).unwrap();
    let decision = out.iter().position(|l| l == said[1]).unwrap();
    assert!(step7 < decision && decision < step8, "decided at the start of step 7");
    // GRUB: both copies, with the two options, at the end
    let options = secure_boot::GRUB_OPTIONS.join(" ");
    let grub = grub_installs(&f);
    assert_eq!(grub, PLAIN_GRUB.map(|g| format!("{g} {options}")));
    let calls = inside(&f);
    let create = at(&calls, "sbctl create-keys");
    let signs: Vec<&String> = calls.iter().filter(|c| c.starts_with("sbctl sign")).collect();
    assert_eq!(
        signs,
        [
            "sbctl sign -s /boot/efi/EFI/Example/grubx64.efi",
            "sbctl sign -s /boot/efi/EFI/BOOT/BOOTX64.EFI",
            "sbctl sign -s /boot/vmlinuz-linux",
        ]
    );
    let verify = at(&calls, "ESP_PATH=/boot/efi sbctl --disable-landlock verify --json ");
    assert!(create < at(&calls, "sbctl sign") && calls.iter().rposition(|c| c.starts_with("sbctl sign")).unwrap() < verify);
    assert_eq!(calls.iter().filter(|c| c.contains("sbctl")).count(), 1 + 3 + 1, "keys, three signatures, one check: nothing else");
    assert!(!calls.iter().any(|c| c.contains("enroll-keys")), "the install never enrolls");
    // after the menu and the firmware's boot entry (the click), before the finishing program
    let entry = calls.iter().position(|c| c.starts_with("efibootmgr -q -c")).unwrap();
    let finish = at(&calls, "/usr/local/bin/example-install-finish");
    assert!(entry < create && verify < finish, "{calls:?}");
    // armed only after the OS's last checks passed: finish, then the marker, then the unit's enabling
    let enable = at(&calls, &format!("systemctl enable {}", secure_boot::UNIT));
    assert!(finish < enable, "{calls:?}");
    let (last, earlier) = f.seen.split_last().unwrap();
    assert_eq!(last.1, Some(String::new()), "the marker is there when the unit is enabled");
    assert!(earlier.iter().all(|(_, m)| m.is_none()), "and was not there before: {:?}", f.seen);
    // the one try at the first start
    let marker = format!("{}{}", live.target(), secure_boot::MARKER);
    assert!(std::path::Path::new(&marker).exists());
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&marker).unwrap().permissions().mode() & 0o777, 0o600, "root only");
    }
    assert_eq!(calls.iter().filter(|c| **c == format!("systemctl enable {}", secure_boot::UNIT)).count(), 1);
    assert_eq!(out.last().unwrap(), "DONE");
    // timed as a part of its own
    let t = install_system::pyjson::loads(f.out.iter().find_map(|l| l.strip_prefix("TIMING ")).unwrap(), 20).unwrap();
    let parts: Vec<&str> = t.at("parts").as_list().unwrap().iter().map(|p| p.at("name").as_str().unwrap()).collect();
    assert!(parts.contains(&"Secure Boot: keys and signatures (sbctl)"), "{parts:?}");
}

#[test]
fn an_efi_partition_kept_beside_windows_is_signed_without_the_fallback_copy() {
    let (live, mut f) = set_up();
    f.answers.clear();
    f.answers.push((verify_prefix(), signed(&[&format!("{EFI}/Example/grubx64.efi"), "/boot/vmlinuz-linux"])));
    // Windows' folders are the only other thing there: still set up, and none of Windows' files is signed
    f.disks[0] = fake::Disk::windows("/dev/vdz");
    assert_eq!(live.run(&mut f, &[], &fake::manual_plan(&[])), 0, "{:?}", f.out);
    let calls = inside(&f);
    let signs: Vec<&String> = calls.iter().filter(|c| c.starts_with("sbctl sign")).collect();
    assert_eq!(signs, ["sbctl sign -s /boot/efi/EFI/Example/grubx64.efi", "sbctl sign -s /boot/vmlinuz-linux"]);
    assert_eq!(grub_installs(&f).len(), 1, "no fallback copy on an EFI partition that was there before");
    assert!(grub_installs(&f)[0].ends_with(&secure_boot::GRUB_OPTIONS.join(" ")));
}

/// Every reason that leaves an opted-in OS without Secure Boot's set-up: one line that says why, GRUB installed exactly as
/// before, no sbctl program, no marker, and an install that still ends in DONE.
#[test]
fn every_reason_not_to_set_it_up_says_so_once_and_changes_nothing() {
    type Change = Box<dyn Fn(&Live, &mut fake::Fake)>;
    let cases: Vec<(&str, &str, Change)> = vec![
        ("on", "the firmware is not in setup mode (secure boot is on)", Box::new(|l, _| firmware(l, Some(1), Some(0)))),
        ("off", "the firmware is not in setup mode (secure boot is off)", Box::new(|l, _| firmware(l, Some(0), Some(0)))),
        ("absent", "this computer's firmware has no Secure Boot", Box::new(|l, _| firmware(l, None, None))),
        ("unreadable", "Secure Boot's state could not be read", Box::new(|l, _| firmware(l, Some(2), Some(0)))),
        (
            "no tpm",
            "this computer has no TPM 2.0, which GRUB needs under Secure Boot",
            Box::new(|l, _| std::fs::remove_dir_all(l.dir.path("tpm")).unwrap()),
        ),
        (
            "tpm 1.2",
            "this computer has no TPM 2.0, which GRUB needs under Secure Boot",
            Box::new(|l, _| l.dir.write("tpm/tpm0/tpm_version_major", "1\n")),
        ),
        ("no sbctl", "the system has no sbctl to make and use the keys", Box::new(|_, f| f.medium.retain(|(p, _)| p != "usr/bin/sbctl"))),
        (
            "another system's loader",
            "another system's boot loader is on the EFI partition (Fedora) and may stop starting unless Microsoft signed it",
            Box::new(|_, f| f.medium.push(("boot/efi/EFI/Fedora/shimx64.efi".into(), "MZ".into()))),
        ),
    ];
    for (name, why, change) in cases {
        let (live, mut f) = set_up();
        change(&live, &mut f);
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{name}: {:?}", f.out);
        let reasons: Vec<&String> = f.out.iter().filter(|l| l.starts_with("INFO Secure Boot is not set up")).collect();
        assert_eq!(reasons.len(), 1, "{name}: {:?}", f.out);
        assert!(
            reasons[0].to_lowercase().starts_with(&format!("info secure boot is not set up: {why}").to_lowercase()),
            "{name}: {reasons:?}"
        );
        assert_eq!(grub_installs(&f), PLAIN_GRUB, "{name}: GRUB as before");
        assert!(!inside(&f).iter().any(|c| c.contains("sbctl") || c.contains(secure_boot::UNIT)), "{name}: no sbctl, no unit");
        assert!(!std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists(), "{name}");
        assert_eq!(plain(&f.out).last().unwrap(), "DONE", "{name}");
    }
}

/// Keys that came with the image are never reused: a WARN, and nothing is set up.
#[test]
fn keys_that_came_with_the_image_are_refused_with_a_warning() {
    for key in ["var/lib/sbctl/keys/PK/PK.key", "usr/share/secureboot/keys/PK/PK.key"] {
        let (live, mut f) = set_up();
        f.medium.push((key.into(), "a key".into()));
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{key}: {:?}", f.out);
        let warns: Vec<&String> = f.out.iter().filter(|l| l.starts_with("WARN Secure Boot")).collect();
        assert_eq!(warns, ["WARN Secure Boot is not set up: Secure Boot keys came with the system image: they are never reused"], "{key}");
        assert_eq!(grub_installs(&f), PLAIN_GRUB, "{key}");
        assert!(!inside(&f).iter().any(|c| c.contains("sbctl")), "{key}");
    }
}

/// An image that configures sbctl itself (a configuration file, or the old /usr/share/secureboot folder) is refused with a warning:
/// sbctl would keep its keys and lists elsewhere than this install looks.
#[test]
fn an_image_that_configures_sbctl_itself_is_refused_with_a_warning() {
    for file in ["etc/sbctl/sbctl.conf", "usr/share/secureboot/anything"] {
        let (live, mut f) = set_up();
        f.medium.push((file.into(), "keydir: /elsewhere\n".into()));
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{file}: {:?}", f.out);
        let warns: Vec<&String> = f.out.iter().filter(|l| l.starts_with("WARN Secure Boot")).collect();
        assert_eq!(warns, ["WARN Secure Boot is not set up: the system image configures sbctl itself"], "{file}");
        assert_eq!(grub_installs(&f), PLAIN_GRUB, "{file}");
        assert!(!inside(&f).iter().any(|c| c.contains("sbctl")), "{file}");
    }
}

/// A marker that cannot be written (its folder is a file in the image) is like a unit that cannot be enabled: one warning, nothing
/// armed, and the install is done. The certificate for every account goes into the same folder, which is a warning of its own.
#[test]
fn a_marker_that_cannot_be_written_is_one_warning_and_nothing_armed() {
    let (live, mut f) = set_up();
    f.medium.push(("var/lib/yggdrasil-install".into(), "a file where a folder belongs\n".into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let warns: Vec<&String> = f.out.iter().filter(|l| l.starts_with("WARN")).collect();
    assert_eq!(warns.len(), 2, "{:?}", f.out);
    assert!(warns[0].starts_with("WARN The certificate the boot files are signed with could not be left for Settings: "), "{warns:?}");
    assert!(
        warns[1].starts_with("WARN Secure Boot is not set up: the marker could not be written: ")
            && warns[1].ends_with("; the system starts as before"),
        "{warns:?}"
    );
    assert!(!inside(&f).iter().any(|c| c.contains(secure_boot::UNIT)), "no unit enabled");
    assert!(!std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists());
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
    assert!(f.out.iter().all(|l| !l.starts_with("ERROR")), "{:?}", f.out);
}

/// An OS that does not ask hears nothing about it, whatever the computer is: no new line, no sbctl, GRUB as before.
#[test]
fn an_os_that_does_not_ask_is_installed_as_before() {
    let live = Live::new();
    firmware(&live, Some(0), Some(1));
    let mut f = live.fake();
    f.medium.push(("usr/bin/sbctl".into(), "#!/bin/sh\n".into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(!f.out.iter().any(|l| l.starts_with("INFO Secure Boot") && !l.starts_with("INFO Secure Boot is in setup mode")), "{:?}", f.out);
    assert_eq!(grub_installs(&f), PLAIN_GRUB);
    assert!(!inside(&f).iter().any(|c| c.contains("sbctl")));
    assert!(f.program_calls("sbctl").is_empty());
}

/// Every failure of the set-up is one WARN: the install still ends in DONE and nothing is left to enroll.
#[test]
fn a_failure_of_the_set_up_is_one_warning_and_the_install_still_finishes() {
    type Change = Box<dyn Fn(&mut fake::Fake)>;
    let cases: Vec<(&str, &str, Change)> = vec![
        ("keys", "sbctl could not make the keys: failed (made up)", Box::new(|f| f.fail.push(vec!["sbctl".into(), "create-keys".into()]))),
        (
            "sign",
            "sbctl could not sign /boot/vmlinuz-linux: failed (made up)",
            Box::new(|f| f.fail.push(["sbctl", "sign", "-s", "/boot/vmlinuz-linux"].map(String::from).to_vec())),
        ),
        (
            "one unsigned",
            "not signed: /boot/vmlinuz-linux",
            Box::new(|f| {
                f.answers.clear();
                f.answers.push((verify_prefix(), signed(&[&format!("{EFI}/Example/grubx64.efi"), &format!("{EFI}/BOOT/BOOTX64.EFI")])));
            }),
        ),
        (
            "no json",
            "sbctl verify did not print JSON: File is not a PE binary",
            Box::new(|f| {
                f.answers.clear();
                f.answers.push((verify_prefix(), "File is not a PE binary\n".into()));
            }),
        ),
        ("no check", "sbctl verify did not print JSON", Box::new(|f| f.answers.clear())),
    ];
    for (name, why, change) in cases {
        let (live, mut f) = set_up();
        change(&mut f);
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{name}: {:?}", f.out);
        let warns: Vec<&String> = f.out.iter().filter(|l| l.starts_with("WARN")).collect();
        assert_eq!(warns.len(), 1, "{name}: {:?}", f.out);
        assert_eq!(warns[0], &format!("WARN Secure Boot is not set up: {why}; the system starts as before"), "{name}");
        assert!(!std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists(), "{name}: no enrollment to try");
        assert!(!inside(&f).iter().any(|c| c.contains("enroll-keys") || c.contains(secure_boot::UNIT)), "{name}");
        assert_eq!(signed_with(&live), None, "{name}: sbctl's keys may be there, but not every file is signed with them");
        assert_eq!(plain(&f.out).last().unwrap(), "DONE", "{name}");
        assert!(f.out.iter().all(|l| !l.starts_with("ERROR")), "{name}");
    }
}

/// Settings runs without root: the certificate the boot files are signed with is left where every account can read it, whatever the
/// folder and the file were before, and before the finishing program takes the fresh-install snapshot (a rollback to it keeps it).
#[test]
fn the_certificate_is_left_for_every_account_and_for_the_snapshot() {
    use std::os::unix::fs::PermissionsExt;
    let (live, mut f) = set_up();
    let (finish, note) = ("/usr/local/bin/example-install-finish", yggdrasil_conf::secure_boot::SIGNED_WITH);
    f.watch.push((finish.into(), note.into()));
    f.during.push((vec!["sbctl".into(), "create-keys".into()], |target| {
        let file = format!("{target}{}", yggdrasil_conf::secure_boot::SIGNED_WITH);
        let folder = std::path::Path::new(&file).parent().unwrap();
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(&file, "of before\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    }));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let mode = |p: &str| std::fs::metadata(format!("{}{p}", live.target())).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(note), mode("/var/lib/yggdrasil-install")), (0o644, 0o755));
    assert_eq!(signed_with(&live), Some(fake::CERTIFICATE.to_string()));
    assert!(f.seen.contains(&(finish.into(), Some(fake::CERTIFICATE.into()))), "{:?}", f.seen);
}

/// A certificate that cannot be left there is one WARN: the keys and signatures are as good without it, so they are enrolled.
#[test]
fn a_certificate_that_cannot_be_left_is_one_warning_and_the_set_up_goes_on() {
    let (live, mut f) = set_up();
    f.during.push((["sbctl", "sign"].map(String::from).to_vec(), |target| {
        let certificate = format!("{target}{}", yggdrasil_conf::secure_boot::SBCTL_CERTIFICATE);
        std::fs::remove_file(&certificate).unwrap();
        std::fs::write(&certificate, "").unwrap();
    }));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let warns: Vec<&String> = f.out.iter().filter(|l| l.starts_with("WARN")).collect();
    let why = "/var/lib/sbctl/keys/db/db.pem holds no certificate";
    assert_eq!(warns, [&format!("WARN The certificate the boot files are signed with could not be left for Settings: {why}")]);
    assert_eq!(signed_with(&live), None);
    assert!(std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists(), "still enrolled at the first start");
}

/// The unit that cannot be enabled leaves no marker behind.
#[test]
fn a_unit_that_cannot_be_enabled_leaves_no_marker() {
    let (live, mut f) = set_up();
    f.fail.push(["systemctl", "enable", secure_boot::UNIT].map(String::from).to_vec());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(
        f.out.iter().any(|l| l.starts_with("WARN Secure Boot is not set up: ") && l.contains("could not be enabled: failed (made up)")),
        "{:?}",
        f.out
    );
    assert!(!std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists());
}

/// A finishing program that fails stops the install with nothing armed: no marker and no unit enabled, so the computer's firmware
/// is never changed for an install that did not finish (and the snapshot the program takes holds neither).
#[test]
fn a_failing_finish_program_leaves_nothing_armed() {
    let (live, mut f) = set_up();
    f.fail.push(vec!["/usr/local/bin/example-install-finish".into()]);
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1, "{:?}", f.out);
    assert!(f.out.iter().any(|l| l.starts_with("ERROR the last checks of the new system failed")), "{:?}", f.out);
    assert!(inside(&f).iter().any(|c| c.starts_with("sbctl create-keys")), "the keys and signatures were made");
    assert!(!inside(&f).iter().any(|c| c.contains(secure_boot::UNIT)), "the unit is not enabled");
    assert!(!std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists());
}

/// The fallback copy that failed to be written (never a reason to stop the install) is not signed, and the set-up goes on.
#[test]
fn a_fallback_copy_that_failed_is_not_signed() {
    let (live, mut f) = set_up();
    f.fail.push(["grub-install", "--target=x86_64-efi", "--efi-directory=/boot/efi", "--removable"].map(String::from).to_vec());
    f.answers.clear();
    f.answers.push((verify_prefix(), signed(&[&format!("{EFI}/Example/grubx64.efi"), "/boot/vmlinuz-linux"])));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let signs: Vec<String> = inside(&f).into_iter().filter(|c| c.starts_with("sbctl sign")).collect();
    assert_eq!(signs, ["sbctl sign -s /boot/efi/EFI/Example/grubx64.efi", "sbctl sign -s /boot/vmlinuz-linux"]);
    assert!(f.out.iter().any(|l| l.starts_with("INFO Secure Boot: keys made and 2 boot files signed")), "{:?}", f.out);
    assert!(std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists(), "set up all the same");
}

/// A two-part plan: no sbctl program and no firmware write before the Install click, and the keys come after it.
#[test]
fn nothing_of_the_set_up_happens_before_the_install_click() {
    use std::io::Write;
    let (live, mut f) = set_up();
    let before = f.nvram.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    f.on_ready = Some(ready_tx);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    let full = plan().dumps();
    let first = {
        use install_system::pyjson::{Dict, Py};
        let p = install_system::pyjson::loads(&full, 20).unwrap();
        let mut d = Dict::default();
        for (k, v) in p.as_dict().unwrap().iter().filter(|(k, _)| *k != "user" && *k != "hostname") {
            d.insert(k.clone(), v.clone());
        }
        d.insert("stage".into(), Py::Str("disk".into()));
        Py::Dict(d).dumps()
    };
    let sender = std::thread::spawn(move || {
        window.write_all(format!("{first}\n").as_bytes()).unwrap();
        ready_rx.recv().unwrap();
        window.write_all(format!("{full}\n").as_bytes()).unwrap();
    });
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 0, "{:?}", f.out);
    sender.join().unwrap();
    let (click, at_ready) = f.at_ready.clone().expect("READY");
    assert_eq!(at_ready, before, "nothing written to the firmware before the click");
    let early: Vec<String> = f.calls[..click].iter().map(|(a, _)| a.join(" ")).collect();
    assert!(!early.iter().any(|c| c.contains("sbctl") || c.contains("efibootmgr") || c.contains("enroll")), "{early:?}");
    // GRUB itself is built for Secure Boot before the click (the decision was made then); its keys and signatures after
    assert!(early.iter().any(|c| c.contains("grub-install") && c.contains("--disable-shim-lock --modules=tpm")), "{early:?}");
    assert!(f.calls[click..].iter().any(|(a, _)| a.iter().any(|x| x == "create-keys")), "the keys after the click");
}

// ------------------------------------------------ on systemd-boot (YGG-455)

const SD_PROGRAM: &str = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi";
const SD_SIGNED_COPY: &str = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed";
const SD_MEMTEST: &str = "/boot/memtest86+/memtest86x64.efi";

fn sd_verify_prefix(esp: &str) -> Vec<String> {
    vec![format!("ESP_PATH={esp}"), "sbctl".into(), "--disable-landlock".into(), "verify".into(), "--json".into()]
}

/// An OS on systemd-boot that asks for Secure Boot, on a computer in setup mode, its image with sbctl and memtest, its presets
/// making UKIs (fake::Fake::uki_presets), and sbctl's answer to the check (`esp`: where the EFI partition is): every file the
/// install signs there, signed.
fn sd_set_up(esp: &str, fallback: bool) -> (Live, fake::Fake) {
    let (live, mut f) = set_up();
    let conf = live.dir.path("share/integrations/example-installer.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, text + "boot_loader = systemd-boot\n").unwrap();
    f.uki_presets("example");
    f.medium.push((SD_MEMTEST.trim_start_matches('/').into(), "MZ memtest86+\n".into()));
    let (program, boot) = (format!("{esp}/EFI/systemd/systemd-bootx64.efi"), format!("{esp}/EFI/BOOT/BOOTX64.EFI"));
    let mut files = vec![program.as_str()];
    if fallback {
        files.push(&boot);
    }
    files.extend([SD_SIGNED_COPY, "/boot/EFI/Linux/example-linux-lts.efi", "/boot/EFI/Linux/example-linux.efi", SD_MEMTEST]);
    f.answers.clear();
    f.answers.push((sd_verify_prefix(esp), signed(&files)));
    (live, f)
}

/// The plan the window makes beside Windows for an OS on systemd-boot: Windows' EFI partition kept (at /efi), a new 1 GiB boot
/// partition and / after it.
fn sd_beside_windows() -> String {
    fake::manual_plan(&[
        (
            "create",
            r#"[{"id": "1", "start": 322122547200, "size": 1073741824, "kind": "xbootldr"},
                {"id": "2", "start": 323196289024, "size": 161061273600, "kind": "linux"}]"#,
        ),
        (
            "use",
            r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}, {"part": "new:1", "mount": "/boot", "format": "vfat"},
                {"part": "new:2", "mount": "/", "format": "btrfs"}]"#,
        ),
    ])
}

fn sbctl_signs(f: &fake::Fake) -> Vec<String> {
    inside(f).into_iter().filter(|c| c.starts_with("sbctl sign")).collect()
}

/// On systemd-boot: systemd-boot's program and its fallback copy on the EFI partition signed where they are (`-s`), the new
/// system's program signed to its `.efi.signed` copy (`-s -o`, which bootctl copies from then on), the unified kernel images
/// signed without `-s` (mkinitcpio's hook signs every rebuild), memtest with `-s`, each once; never a /boot/vmlinuz-*. The check
/// names the EFI partition where the layout put it, and the firmware is never handed an unsigned systemd-boot: the program on
/// the EFI partition is the signed copy when the keys are armed. No TPM 2.0 is needed, and the marker names the loader and the
/// EFI partition.
#[test]
fn on_systemd_boot_its_program_its_signed_copy_the_images_and_memtest_are_signed_never_a_kernel() {
    use std::os::unix::fs::PermissionsExt;
    let (live, mut f) = sd_set_up("/boot", true);
    // systemd-boot checks each image by itself: no TPM needed
    std::fs::remove_dir_all(live.dir.path("tpm")).unwrap();
    f.watch.push(("systemctl".into(), secure_boot::MARKER.trim_start_matches('/').into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let out = plain(&f.out);
    let said: Vec<&String> = out.iter().filter(|l| l.starts_with("INFO Secure Boot")).collect();
    assert_eq!(
        said[1..],
        [
            "INFO Secure Boot is set up: its own keys and Microsoft's, systemd-boot, its unified kernel images and the other boot files signed, and the keys enrolled when the new system first starts",
            "INFO Secure Boot: keys made and 6 boot files signed; the keys are enrolled when the new system first starts",
        ],
        "{said:?}"
    );
    assert_eq!(
        sbctl_signs(&f),
        [
            "sbctl sign -s /boot/EFI/systemd/systemd-bootx64.efi",
            "sbctl sign -s /boot/EFI/BOOT/BOOTX64.EFI",
            &format!("sbctl sign -s -o {SD_SIGNED_COPY} {SD_PROGRAM}"),
            "sbctl sign /boot/EFI/Linux/example-linux-lts.efi",
            "sbctl sign /boot/EFI/Linux/example-linux.efi",
            &format!("sbctl sign -s {SD_MEMTEST}"),
        ]
    );
    let calls = inside(&f);
    let verify = at(&calls, "ESP_PATH=/boot sbctl --disable-landlock verify --json ");
    assert_eq!(
        calls[verify],
        format!(
            "ESP_PATH=/boot sbctl --disable-landlock verify --json /boot/EFI/systemd/systemd-bootx64.efi /boot/EFI/BOOT/BOOTX64.EFI {SD_SIGNED_COPY} /boot/EFI/Linux/example-linux-lts.efi /boot/EFI/Linux/example-linux.efi {SD_MEMTEST}"
        )
    );
    assert_eq!(calls.iter().filter(|c| c.contains("sbctl")).count(), 1 + 6 + 1, "keys, six signatures, one check: nothing else");
    assert!(!calls.iter().any(|c| c.contains("sbctl") && c.contains("vmlinuz")), "{calls:?}");
    assert!(!calls.iter().any(|c| c.contains("enroll-keys")), "the install never enrolls");
    // in order: bootctl and the check of its program (step 7), the click, the firmware's entry, the keys and signatures, the OS's
    // last checks, then the marker and the unit
    let bootctl = at(&calls, "bootctl install");
    let entry = calls.iter().position(|c| c.starts_with("efibootmgr -q -c")).unwrap();
    let create = at(&calls, "sbctl create-keys");
    let finish = at(&calls, "/usr/local/bin/example-install-finish");
    let enable = at(&calls, &format!("systemctl enable {}", secure_boot::UNIT));
    assert!(bootctl < entry && entry < create && verify < finish && finish < enable, "{calls:?}");
    // what the firmware starts is signed: the program on the EFI partition, and its signed copy, which bootctl copies from now on,
    // are each the program with one signature (two signings, each with its own signing time: the files need not be the same);
    // the kernels are not signed
    for p in ["boot/EFI/systemd/systemd-bootx64.efi", &SD_SIGNED_COPY[1..]] {
        let signed = live.read(p);
        assert!(signed.strip_prefix("MZ systemd-boot\n").is_some_and(|s| s.lines().count() == 1 && fake::is_signed(s)), "{p}: {signed:?}");
    }
    assert_eq!(live.read(SD_PROGRAM.trim_start_matches('/')), "MZ systemd-boot\n", "the package's own file as it was");
    for p in ["boot/EFI/BOOT/BOOTX64.EFI", "boot/EFI/Linux/example-linux.efi", "boot/EFI/Linux/example-linux-lts.efi", &SD_MEMTEST[1..]] {
        assert!(fake::is_signed(&live.read(p)), "{p}");
    }
    for k in ["boot/vmlinuz-linux", "boot/vmlinuz-linux-lts"] {
        if std::path::Path::new(&format!("{}/{k}", live.target())).exists() {
            assert!(!live.read(k).contains(fake::SIGNATURE), "{k}");
        }
    }
    // the marker: the loader and the EFI partition, root only, there only when the unit is enabled
    let marker = format!("{}{}", live.target(), secure_boot::MARKER);
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "loader=systemd-boot\nesp=/boot\n");
    assert_eq!(std::fs::metadata(&marker).unwrap().permissions().mode() & 0o777, 0o600);
    let (last, earlier) = f.seen.split_last().unwrap();
    assert_eq!(last.1.as_deref(), Some("loader=systemd-boot\nesp=/boot\n"));
    assert!(earlier.iter().all(|(_, m)| m.is_none()), "{:?}", f.seen);
    assert_eq!(out.last().unwrap(), "DONE");
}

/// The OS's one line decides it (YGG-509), on the same computer, one that allows the set-up in every way: `secure_boot = yes`
/// sets it up; `no`, and no line at all, install the same system as each other with no sbctl program run, nothing signed, no
/// keys, no marker, no unit, and nothing said of a set-up, only the firmware's state that every install says.
#[test]
fn on_systemd_boot_the_os_s_one_line_decides_it() {
    let install = |line: &str| {
        let (live, mut f) = sd_set_up("/boot", true);
        let conf = live.dir.path("share/integrations/example-installer.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        assert_eq!(text.matches("secure_boot = yes\n").count(), 1, "{text}");
        std::fs::write(&conf, text.replace("secure_boot = yes\n", line)).unwrap();
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{line:?}: {:?}", f.out);
        let out = plain(&f.out);
        assert_eq!(out.last().unwrap(), "DONE");
        let said: Vec<String> = out.iter().filter(|l| l.contains("Secure Boot") || l.contains("sbctl")).cloned().collect();
        // the programs and their arguments, with the scratch folder's name taken out
        let ran: Vec<String> = f.calls.iter().map(|(a, _)| a.join(" ").replace(&live.dir.path(""), "LIVE/")).collect();
        let signed = ["boot/EFI/systemd/systemd-bootx64.efi", "boot/EFI/BOOT/BOOTX64.EFI", "boot/EFI/Linux/example-linux.efi"]
            .map(|p| live.read(p).contains(fake::SIGNATURE));
        let there = [&SD_SIGNED_COPY[1..], secure_boot::MARKER.trim_start_matches('/')]
            .map(|p| std::path::Path::new(&format!("{}/{p}", live.target())).exists());
        (said, ran, signed, there)
    };
    let state = "INFO Secure Boot is in setup mode (no keys enrolled, so nothing is checked at start-up)";
    let of_it = |ran: &[String]| ran.iter().filter(|c| c.contains("sbctl") || c.contains(secure_boot::UNIT)).count();

    let (said, ran, signed, there) = install("secure_boot = yes\n");
    assert_eq!((said[0].as_str(), said.len()), (state, 4), "the state, the decision, the signatures, the step's time: {said:?}");
    assert_eq!(of_it(&ran), 1 + 6 + 1 + 1, "keys, six signatures, the check, the unit: {ran:?}");
    assert_eq!((signed, there), ([true; 3], [true; 2]));

    let off = install("secure_boot = no\n");
    let (said, ran, signed, there) = &off;
    assert_eq!(said, &[state]);
    assert_eq!(of_it(ran), 0, "{ran:?}");
    assert_eq!((*signed, *there), ([false; 3], [false; 2]));
    assert_eq!(off, install(""), "`no` is the same as no line");
}

/// Beside Windows: systemd-boot's program on Windows' EFI partition (at /efi) signed, no fallback copy (Windows' own is left as
/// it is) and nothing of Windows' signed; the images on the boot partition; the check and the marker name /efi. Windows'
/// fallback copy is there under the name the install looks for too, as FAT finds a name whatever its case (the scratch folder
/// does not), so only the EFI partition's being kept keeps it from being signed.
#[test]
fn on_systemd_boot_beside_windows_nothing_of_windows_is_signed() {
    let (live, mut f) = sd_set_up("/efi", false);
    f.medium.retain(|(p, _)| !p.starts_with("boot/memtest86+"));
    f.answers.clear();
    f.answers.push((
        sd_verify_prefix("/efi"),
        signed(&[
            "/efi/EFI/systemd/systemd-bootx64.efi",
            SD_SIGNED_COPY,
            "/boot/EFI/Linux/example-linux-lts.efi",
            "/boot/EFI/Linux/example-linux.efi",
        ]),
    ));
    // sbctl 0.18 with its sandbox on (the check without --disable-landlock) reads only the EFI partition and its own list's
    // files, so it leaves the images on the boot partition out of its JSON, as in a VM install beside Windows (YGG-483)
    f.answers.push((
        ["ESP_PATH=/efi", "sbctl", "verify", "--json"].map(String::from).to_vec(),
        signed(&["/efi/EFI/systemd/systemd-bootx64.efi", SD_SIGNED_COPY]),
    ));
    f.disks[0] = fake::Disk::windows("/dev/vdz");
    let windows_fallback = ("EFI/BOOT/BOOTX64.EFI".to_string(), "MZ Windows Boot Manager".to_string());
    f.disks[0].parts[0].files.push(windows_fallback.clone());
    assert_eq!(live.run(&mut f, &[], &sd_beside_windows()), 0, "{:?}", f.out);
    assert_eq!(
        sbctl_signs(&f),
        [
            "sbctl sign -s /efi/EFI/systemd/systemd-bootx64.efi",
            &format!("sbctl sign -s -o {SD_SIGNED_COPY} {SD_PROGRAM}"),
            "sbctl sign /boot/EFI/Linux/example-linux-lts.efi",
            "sbctl sign /boot/EFI/Linux/example-linux.efi",
        ]
    );
    assert!(inside(&f)
        .iter()
        .any(|c| c.starts_with("ESP_PATH=/efi sbctl --disable-landlock verify --json /efi/EFI/systemd/systemd-bootx64.efi ")));
    for (path, text) in fake::windows_esp_files().into_iter().chain([windows_fallback]) {
        assert_eq!(live.read(&format!("efi/{path}")), text, "{path}");
    }
    assert!(fake::is_signed(&live.read("efi/EFI/systemd/systemd-bootx64.efi")));
    assert_eq!(live.read(secure_boot::MARKER.trim_start_matches('/')), "loader=systemd-boot\nesp=/efi\n");
    assert!(f.out.iter().any(|l| l.starts_with("INFO Secure Boot: keys made and 4 boot files signed")), "{:?}", f.out);
}

/// An EFI partition kept that already has a boot loader of before: a systemd-boot (another system's, or an earlier install's),
/// or a GRUB in the OS's own folder, which systemd-boot never writes (an earlier install of the same OS on GRUB, whose system
/// may still be there). Either is another system's boot loader, so Secure Boot is not set up there, and nothing of sbctl runs.
#[test]
fn on_systemd_boot_a_boot_loader_of_before_on_a_kept_efi_partition_leaves_it_unset() {
    for (file, name) in [("EFI/systemd/systemd-bootx64.efi", "systemd"), ("EFI/Example/grubx64.efi", "Example")] {
        let (live, mut f) = sd_set_up("/efi", false);
        f.disks[0] = fake::Disk::windows("/dev/vdz");
        f.disks[0].parts[0].files.push((file.into(), "MZ a boot loader of before".into()));
        assert_eq!(live.run(&mut f, &[], &sd_beside_windows()), 0, "{file}: {:?}", f.out);
        let reasons: Vec<&String> = f.out.iter().filter(|l| l.starts_with("INFO Secure Boot is not set up")).collect();
        assert_eq!(
            reasons,
            [&format!("INFO Secure Boot is not set up: another system's boot loader is on the EFI partition ({name}) and may stop starting unless Microsoft signed it")],
            "{file}"
        );
        assert!(!inside(&f).iter().any(|c| c.contains("sbctl") || c.contains(secure_boot::UNIT)), "{file}: {:?}", inside(&f));
        assert!(!std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists(), "{file}");
        assert_eq!(plain(&f.out).last().unwrap(), "DONE", "{file}");
    }
}

/// On systemd-boot as on GRUB: a two-part plan runs nothing of sbctl and writes nothing to the firmware before the Install click;
/// bootctl ran before it, without firmware variables, and the keys come after it.
#[test]
fn on_systemd_boot_nothing_of_the_set_up_happens_before_the_install_click() {
    use install_system::pyjson::{Dict, Py};
    let (live, mut f) = sd_set_up("/boot", true);
    let before = f.nvram.clone();
    let full = plan().dumps();
    let mut first = Dict::default();
    for (k, v) in install_system::pyjson::loads(&full, 20).unwrap().as_dict().unwrap().iter() {
        if k != "user" && k != "hostname" {
            first.insert(k.clone(), v.clone());
        }
    }
    first.insert("stage".into(), Py::Str("disk".into()));
    assert_eq!(live.run(&mut f, &[], &format!("{}\n{full}\n", Py::Dict(first).dumps())), 0, "{:?}", f.out);
    let (click, at_ready) = f.at_ready.clone().expect("READY");
    assert_eq!(at_ready, before, "nothing written to the firmware before the click");
    let early: Vec<String> = f.calls[..click].iter().map(|(a, _)| a.join(" ")).collect();
    assert!(!early.iter().any(|c| c.contains("sbctl") || c.contains("efibootmgr") || c.contains("enroll")), "{early:?}");
    assert!(early.iter().any(|c| c.contains("bootctl install") && c.contains("--variables=no")), "{early:?}");
    assert!(f.out.iter().any(|l| l.starts_with("INFO Secure Boot is set up: ")), "decided before the click: {:?}", f.out);
    let late: Vec<String> = f.calls[click..].iter().map(|(a, _)| a.join(" ")).collect();
    assert!(late.iter().any(|c| c.contains("sbctl create-keys")) && late.iter().any(|c| c.contains("sbctl sign -s -o")), "{late:?}");
}

/// A signing that fails on systemd-boot is one warning, as on GRUB: nothing armed, and the install finishes.
#[test]
fn on_systemd_boot_a_failed_signing_is_one_warning_and_nothing_armed() {
    for (failing, file) in [
        (vec!["sbctl", "sign", "-s", "-o"], SD_PROGRAM),
        (vec!["sbctl", "sign", "/boot/EFI/Linux/example-linux.efi"], "/boot/EFI/Linux/example-linux.efi"),
    ] {
        let (live, mut f) = sd_set_up("/boot", true);
        f.fail.push(failing.iter().map(|s| s.to_string()).collect());
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{failing:?}: {:?}", f.out);
        let warns: Vec<&String> = f.out.iter().filter(|l| l.starts_with("WARN")).collect();
        assert_eq!(
            warns,
            [&format!("WARN Secure Boot is not set up: sbctl could not sign {file}: failed (made up); the system starts as before")],
            "{failing:?}"
        );
        assert!(!std::path::Path::new(&format!("{}{}", live.target(), secure_boot::MARKER)).exists(), "{failing:?}");
        assert!(!inside(&f).iter().any(|c| c.contains(secure_boot::UNIT)), "{failing:?}");
        assert_eq!(plain(&f.out).last().unwrap(), "DONE", "{failing:?}");
    }
}

/// The first start's enrollment: its one try, on the new system's own files.
mod first_start {
    use super::*;

    fn enrolling() -> (Live, fake::Fake, String) {
        let live = Live::new();
        firmware(&live, Some(0), Some(1));
        let root = live.dir.path("newroot");
        live.dir.write("newroot/var/lib/yggdrasil-install/secure-boot-pending", "");
        live.dir.write(
            "newroot/var/lib/sbctl/files.json",
            r#"{"/boot/efi/EFI/Example/grubx64.efi": {"file": "/boot/efi/EFI/Example/grubx64.efi", "output_file": "/boot/efi/EFI/Example/grubx64.efi"},
                "/boot/vmlinuz-linux": {"file": "/boot/vmlinuz-linux", "output_file": "/boot/vmlinuz-linux"}}"#,
        );
        let mut f = live.fake();
        f.answers.push((
            ["env", "ESP_PATH=/boot/efi", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(),
            signed(&["/boot/efi/EFI/Example/grubx64.efi", "/boot/vmlinuz-linux"]),
        ));
        (live, f, root)
    }

    fn marker(root: &str) -> bool {
        std::path::Path::new(&format!("{root}{}", secure_boot::MARKER)).exists()
    }

    fn enrolled(f: &fake::Fake) -> Vec<String> {
        f.calls.iter().map(|(a, _)| a.join(" ")).filter(|c| c.contains("enroll-keys")).collect()
    }

    #[test]
    fn it_enrolls_ours_and_microsofts_once_and_removes_the_marker() {
        let (live, mut f, root) = enrolling();
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 0, "{:?}", f.out);
        assert_eq!(enrolled(&f), ["sbctl enroll-keys --microsoft --ignore-immutable --firmware-builtin=db,KEK"]);
        assert_eq!(f.out, [format!("INFO {}", secure_boot::ENROLLED)]);
        assert!(!marker(&root));
        // run again: the marker is gone, so there is nothing to do and nothing is said
        let mut again = live.fake();
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut again), 0);
        assert!(again.calls.is_empty() && again.out.is_empty());
    }

    #[test]
    fn the_firmwares_own_keys_are_given_up_once_when_they_are_refused() {
        let (live, mut f, root) = enrolling();
        f.fail.push(["sbctl", "enroll-keys", "--microsoft", "--ignore-immutable", "--firmware-builtin=db,KEK"].map(String::from).to_vec());
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 0, "{:?}", f.out);
        assert_eq!(
            enrolled(&f),
            [
                "sbctl enroll-keys --microsoft --ignore-immutable --firmware-builtin=db,KEK",
                "sbctl enroll-keys --microsoft --ignore-immutable"
            ]
        );
        assert_eq!(
            f.out,
            [
                "INFO enrolling with the firmware's own keys failed; trying once more without them: failed (made up)".to_string(),
                format!("INFO {}", secure_boot::ENROLLED)
            ]
        );
        assert!(!marker(&root));
    }

    #[test]
    fn both_refused_is_one_warning_and_no_second_try() {
        let (live, mut f, root) = enrolling();
        f.fail.push(vec!["sbctl".into(), "enroll-keys".into()]);
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert_eq!(enrolled(&f).len(), 2, "with and without the firmware's keys");
        assert_eq!(f.out.len(), 2, "{:?}", f.out);
        assert!(f.out[0].starts_with("INFO enrolling with the firmware's own keys failed; trying once more without them"), "{:?}", f.out);
        assert_eq!(f.out[1], "WARN Secure Boot keys not enrolled: sbctl enroll-keys failed; the system starts as before: failed (made up)");
        assert!(!marker(&root), "one try");
    }

    #[test]
    fn what_changed_since_the_install_stops_it_and_the_marker_goes_all_the_same() {
        // the firmware left setup mode (someone enrolled keys, or turned Secure Boot on)
        let (live, mut f, root) = enrolling();
        firmware(&live, Some(0), Some(0));
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert!(
            enrolled(&f).is_empty() && f.out[0].starts_with("WARN Secure Boot keys not enrolled: the firmware is no longer in setup mode")
        );
        assert!(!marker(&root));
        // the TPM is gone
        let (live, mut f, root) = enrolling();
        std::fs::remove_dir_all(live.dir.path("tpm")).unwrap();
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert!(enrolled(&f).is_empty() && f.out[0].contains("no TPM 2.0 now"), "{:?}", f.out);
        assert!(!marker(&root));
        // a file is no longer signed
        let (live, mut f, root) = enrolling();
        f.answers.clear();
        f.answers.push((
            ["env", "ESP_PATH=/boot/efi", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(),
            signed(&["/boot/vmlinuz-linux"]),
        ));
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert!(enrolled(&f).is_empty());
        assert_eq!(f.out, ["WARN Secure Boot keys not enrolled: not signed: /boot/efi/EFI/Example/grubx64.efi"]);
        assert!(!marker(&root));
        // no JSON from sbctl
        let (live, mut f, root) = enrolling();
        f.answers.clear();
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert!(enrolled(&f).is_empty() && f.out[0].contains("did not print JSON"), "{:?}", f.out);
        // sbctl's list of signed files is missing
        let (live, mut f, root) = enrolling();
        std::fs::remove_file(format!("{root}{}", secure_boot::FILES_DB)).unwrap();
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert!(
            enrolled(&f).is_empty()
                && f.out == ["WARN Secure Boot keys not enrolled: sbctl's list of signed files is missing or not as sbctl writes it"],
            "{:?}",
            f.out
        );
        assert!(!marker(&root));
    }

    /// A file signed to another name (`sbctl sign -o`, as the fwupd step does): sbctl's check is of the output, so is ours.
    #[test]
    fn a_file_signed_to_another_name_is_verified_by_its_output() {
        let (live, mut f, root) = enrolling();
        live.dir.write(
            "newroot/var/lib/sbctl/files.json",
            r#"{"/boot/vmlinuz-linux": {"file": "/boot/vmlinuz-linux", "output_file": "/boot/vmlinuz-linux"},
                "/usr/lib/fwupd/efi/fwupdx64.efi": {"file": "/usr/lib/fwupd/efi/fwupdx64.efi", "output_file": "/usr/lib/fwupd/efi/fwupdx64.efi.signed"}}"#,
        );
        f.answers.clear();
        f.answers.push((
            ["env", "ESP_PATH=/boot/efi", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(),
            signed(&["/boot/vmlinuz-linux", "/usr/lib/fwupd/efi/fwupdx64.efi.signed"]),
        ));
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 0, "{:?}", f.out);
        let verify = f.calls.iter().map(|(a, _)| a.join(" ")).find(|c| c.contains("verify")).unwrap();
        assert_eq!(
            verify,
            "env ESP_PATH=/boot/efi sbctl --disable-landlock verify --json /boot/vmlinuz-linux /usr/lib/fwupd/efi/fwupdx64.efi.signed",
            "the output is named, never the unsigned input"
        );
        assert_eq!(enrolled(&f).len(), 1);
    }

    /// A marker that cannot be removed means no try at all: nothing that touches the firmware runs.
    #[test]
    fn a_marker_that_cannot_be_removed_stops_before_anything_runs() {
        let (live, mut f, root) = enrolling();
        let marker = format!("{root}{}", secure_boot::MARKER);
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir_all(&marker).unwrap(); // remove_file refuses a folder
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert!(f.calls.is_empty(), "no sbctl: {:?}", f.calls);
        assert_eq!(f.out, ["WARN Secure Boot keys not enrolled: the marker could not be removed"]);
    }

    #[test]
    fn it_never_runs_without_root() {
        let (live, mut f, root) = enrolling();
        f.euid = 1000;
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1);
        assert!(f.calls.is_empty() && f.out[0].starts_with("ERROR"), "{:?}", f.out);
        assert!(marker(&root), "not tried, so the marker stays for root's try");
    }
}

/// The first start's enrollment on systemd-boot: the marker names the loader and the EFI partition; no TPM is needed; every
/// unified kernel image the menu may start is checked besides sbctl's list.
mod first_start_on_systemd_boot {
    use super::*;

    const UKIS: [&str; 3] = ["/boot/EFI/Linux/example-linux-lts.efi", "/boot/EFI/Linux/example-linux.efi", "/boot/snapshots/3/linux.efi"];

    /// The new system as the install left it on systemd-boot (the EFI partition at /boot), with a snapshot entry's image, on a
    /// computer in setup mode without a TPM; sbctl's answer: everything signed.
    fn enrolling() -> (Live, fake::Fake, String) {
        let live = Live::new();
        firmware(&live, Some(0), Some(1));
        std::fs::remove_dir_all(live.dir.path("tpm")).unwrap();
        let root = live.dir.path("newroot");
        live.dir.write("newroot/var/lib/yggdrasil-install/secure-boot-pending", "loader=systemd-boot\nesp=/boot\n");
        live.dir.write(
            "newroot/var/lib/sbctl/files.json",
            &format!(
                r#"{{"/boot/EFI/systemd/systemd-bootx64.efi": {{"file": "/boot/EFI/systemd/systemd-bootx64.efi", "output_file": "/boot/EFI/systemd/systemd-bootx64.efi"}},
                    "{SD_PROGRAM}": {{"file": "{SD_PROGRAM}", "output_file": "{SD_SIGNED_COPY}"}}}}"#
            ),
        );
        for uki in UKIS {
            live.dir.write(&format!("newroot{uki}"), "MZ an image\n");
        }
        let mut f = live.fake();
        let mut all = vec!["/boot/EFI/systemd/systemd-bootx64.efi", SD_SIGNED_COPY];
        all.extend(UKIS);
        f.answers
            .push((["env", "ESP_PATH=/boot", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(), signed(&all)));
        (live, f, root)
    }

    fn enrolled(f: &fake::Fake) -> Vec<String> {
        f.calls.iter().map(|(a, _)| a.join(" ")).filter(|c| c.contains("enroll-keys")).collect()
    }

    fn marker(root: &str) -> bool {
        std::path::Path::new(&format!("{root}{}", secure_boot::MARKER)).exists()
    }

    #[test]
    fn it_checks_every_image_and_enrolls_without_a_tpm() {
        let (live, mut f, root) = enrolling();
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 0, "{:?}", f.out);
        let verify = f.calls.iter().map(|(a, _)| a.join(" ")).find(|c| c.contains("verify")).unwrap();
        assert_eq!(
            verify,
            format!(
                "env ESP_PATH=/boot sbctl --disable-landlock verify --json /boot/EFI/systemd/systemd-bootx64.efi {SD_SIGNED_COPY} {}",
                UKIS.join(" ")
            )
        );
        assert_eq!(enrolled(&f), ["sbctl enroll-keys --microsoft --ignore-immutable --firmware-builtin=db,KEK"]);
        assert!(!marker(&root));
    }

    /// Beside Windows (the EFI partition at /efi, the images on the boot partition at /boot): every image is checked, with sbctl's
    /// sandbox off. With it on, sbctl 0.18 left them out of its JSON (its answer here to that form of the check, as in a VM
    /// install, YGG-483), and the one try was spent without enrolling.
    #[test]
    fn beside_windows_the_images_on_the_boot_partition_are_checked_and_it_enrolls() {
        let (live, mut f, root) = enrolling();
        live.dir.write("newroot/var/lib/yggdrasil-install/secure-boot-pending", "loader=systemd-boot\nesp=/efi\n");
        live.dir.write(
            "newroot/var/lib/sbctl/files.json",
            &format!(
                r#"{{"/efi/EFI/systemd/systemd-bootx64.efi": {{"file": "/efi/EFI/systemd/systemd-bootx64.efi", "output_file": "/efi/EFI/systemd/systemd-bootx64.efi"}},
                    "{SD_PROGRAM}": {{"file": "{SD_PROGRAM}", "output_file": "{SD_SIGNED_COPY}"}}}}"#
            ),
        );
        let listed = ["/efi/EFI/systemd/systemd-bootx64.efi", SD_SIGNED_COPY];
        let mut all = listed.to_vec();
        all.extend(UKIS);
        f.answers.clear();
        f.answers.push((["env", "ESP_PATH=/efi", "sbctl", "verify", "--json"].map(String::from).to_vec(), signed(&listed)));
        f.answers
            .push((["env", "ESP_PATH=/efi", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(), signed(&all)));
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 0, "{:?}", f.out);
        let verify = f.calls.iter().map(|(a, _)| a.join(" ")).find(|c| c.contains("verify")).unwrap();
        assert_eq!(verify, format!("env ESP_PATH=/efi sbctl --disable-landlock verify --json {} {}", listed.join(" "), UKIS.join(" ")));
        assert_eq!(enrolled(&f), ["sbctl enroll-keys --microsoft --ignore-immutable --firmware-builtin=db,KEK"]);
        assert!(!marker(&root));
    }

    /// An image the menu may start that sbctl does not report as signed, a main one or a snapshot entry's: no enrollment.
    #[test]
    fn an_unsigned_image_stops_it() {
        for unsigned in [UKIS[1], UKIS[2]] {
            let (live, mut f, root) = enrolling();
            let mut rest = vec!["/boot/EFI/systemd/systemd-bootx64.efi", SD_SIGNED_COPY];
            rest.extend(UKIS.iter().filter(|u| **u != unsigned));
            f.answers.clear();
            f.answers.push((
                ["env", "ESP_PATH=/boot", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(),
                signed(&rest),
            ));
            assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1, "{unsigned}");
            assert_eq!(f.out, [format!("WARN Secure Boot keys not enrolled: not signed: {unsigned}")], "{unsigned}");
            assert!(enrolled(&f).is_empty() && !marker(&root), "{unsigned}");
        }
    }

    /// A marker that is not as the install writes it: nothing runs, and it is gone all the same (one try).
    #[test]
    fn a_marker_it_cannot_read_stops_it() {
        for text in ["loader=systemd-boot\n", "loader=systemd-boot\nesp=/boot\nkeys=/tmp\n", "esp=/boot\n"] {
            let (live, mut f, root) = enrolling();
            live.dir.write("newroot/var/lib/yggdrasil-install/secure-boot-pending", text);
            assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1, "{text:?}");
            assert_eq!(f.out, ["WARN Secure Boot keys not enrolled: the marker is not as the install writes it"], "{text:?}");
            assert!(f.calls.is_empty() && !marker(&root), "{text:?}");
        }
    }

    /// An empty marker is GRUB's. On a system that starts through systemd-boot (it has /etc/kernel/cmdline: docs/CONTRACTS.md)
    /// it is not what the install wrote there (a write cut short, say), so nothing runs: read as GRUB's, only sbctl's list would be
    /// checked, and an unsigned image never seen. With a TPM, and sbctl's list reported signed where GRUB's EFI partition would be.
    #[test]
    fn an_empty_marker_on_systemd_boot_stops_it() {
        let (live, mut f, root) = enrolling();
        live.dir.write("newroot/var/lib/yggdrasil-install/secure-boot-pending", "");
        live.dir.write("newroot/etc/kernel/cmdline", "quiet root=UUID=1234 rootflags=subvol=@ rw\n");
        live.dir.write("tpm/tpm0/tpm_version_major", "2\n");
        f.answers.clear();
        f.answers.push((
            ["env", "ESP_PATH=/boot/efi", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(),
            signed(&["/boot/EFI/systemd/systemd-bootx64.efi", SD_SIGNED_COPY]),
        ));
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1, "{:?}", f.out);
        assert_eq!(f.out, ["WARN Secure Boot keys not enrolled: the marker is not as the install writes it"]);
        assert!(f.calls.is_empty() && !marker(&root), "{:?}", f.calls);
    }

    /// No unified kernel image in /boot/EFI/Linux, as when the boot partition is not mounted beside an EFI partition at /efi
    /// (sbctl's list then names nothing on it): the images the menu starts cannot be checked, so nothing runs.
    #[test]
    fn no_image_to_check_stops_it() {
        let (live, mut f, root) = enrolling();
        live.dir.write("newroot/var/lib/yggdrasil-install/secure-boot-pending", "loader=systemd-boot\nesp=/efi\n");
        live.dir.write(
            "newroot/var/lib/sbctl/files.json",
            &format!(
                r#"{{"/efi/EFI/systemd/systemd-bootx64.efi": {{"file": "/efi/EFI/systemd/systemd-bootx64.efi", "output_file": "/efi/EFI/systemd/systemd-bootx64.efi"}},
                    "{SD_PROGRAM}": {{"file": "{SD_PROGRAM}", "output_file": "{SD_SIGNED_COPY}"}}}}"#
            ),
        );
        std::fs::remove_dir_all(format!("{root}/boot")).unwrap();
        f.answers.clear();
        f.answers.push((
            ["env", "ESP_PATH=/efi", "sbctl", "--disable-landlock", "verify", "--json"].map(String::from).to_vec(),
            signed(&["/efi/EFI/systemd/systemd-bootx64.efi", SD_SIGNED_COPY]),
        ));
        assert_eq!(secure_boot::enroll_main(&root, &live.host, &mut f), 1, "{:?}", f.out);
        assert_eq!(f.out, ["WARN Secure Boot keys not enrolled: no unified kernel image is in /boot/EFI/Linux"]);
        assert!(f.calls.is_empty() && !marker(&root), "{:?}", f.calls);
    }
}
