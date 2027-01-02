//! The install on a made-up computer (tests/fake): the steps it says, the programs it runs, the files it leaves in the new
//! system, and where the passwords go.

mod fake;

use fake::{first_part, manual_plan, plain, plan, plan_with, sd_beside_windows, two_disks, Disk, Live, ACCOUNT_PW, DISK_PW, GB};

const DISK_TOOLS: [&str; 11] =
    ["wipefs", "sfdisk", "blkdiscard", "mkfs.btrfs", "mkfs.ext4", "mkfs.xfs", "mkfs.vfat", "mkswap", "cryptsetup", "mount", "ntfsresize"];

/// Every device a disk tool was given: only the chosen disk, its partitions and the encrypted system's mapper.
fn devices_touched(f: &fake::Fake) -> Vec<String> {
    f.calls
        .iter()
        // (`sfdisk -J` only reads the table)
        .filter(|(a, _)| DISK_TOOLS.contains(&a[0].as_str()) && a.get(1).is_none_or(|x| x != "-J"))
        .flat_map(|(a, _)| a.iter().filter(|x| x.starts_with("/dev/") && *x != "/dev").cloned().collect::<Vec<_>>())
        .collect()
}

#[test]
fn the_whole_disk_unencrypted() {
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let out = plain(&f.out);
    let steps: Vec<&String> = out.iter().filter(|l| l.starts_with("STEP")).collect();
    assert_eq!(steps.len(), 10);
    assert_eq!(steps[0], "STEP 1 10 Checking your computer");
    assert_eq!(out.last().unwrap(), "DONE");
    assert!(f.out.contains(&"INFO not encrypted (as chosen)".to_string()));
    assert!(f.out.contains(&"INFO copied 55%".to_string()));
    for d in devices_touched(&f) {
        assert!(d == "/dev/vdz" || d.starts_with("/dev/vdz"), "{d}");
    }
    assert_eq!(f.program_calls("wipefs")[0].0, ["wipefs", "-a", "/dev/vdz"]);
    let fstab = live.read("etc/fstab");
    assert!(fstab.starts_with("# Written by yggdrasil-install-system."));
    assert!(fstab.contains("UUID=UUID-OF-_dev_vdz2 / btrfs compress=zstd:1,noatime,subvol=/@ 0 0"));
    assert!(fstab.contains("UUID=UUID-OF-_dev_vdz2 /home btrfs compress=zstd:1,noatime,subvol=/@home 0 0"));
    assert!(fstab.contains("UUID=UUID-OF-_dev_vdz1 /boot/efi vfat umask=0077 0 2"));
    assert_eq!(live.read("etc/hostname"), "test-pc\n");
    assert_eq!(live.read("etc/hosts"), "127.0.0.1 localhost\n::1 localhost\n127.0.1.1 test-pc.localdomain test-pc\n");
    assert_eq!(live.read("etc/locale.conf"), "LANG=en_US.UTF-8\n");
    assert_eq!(live.read("etc/locale.gen"), "en_US.UTF-8 UTF-8\n#de_DE.UTF-8 UTF-8\n");
    assert_eq!(live.read("etc/vconsole.conf"), "KEYMAP=us\nXKBLAYOUT=us\n");
    assert!(live.read("etc/X11/xorg.conf.d/00-keyboard.conf").contains("Option \"XkbLayout\" \"us\""));
    assert_eq!(live.read("etc/machine-id"), "");
    assert_eq!(std::fs::read_link(format!("{}/etc/localtime", live.target())).unwrap().to_str(), Some("/usr/share/zoneinfo/Europe/Lisbon"));
    let sudoers = format!("{}/etc/sudoers.d/10-example-wheel", live.target());
    assert!(std::fs::read_to_string(&sudoers).unwrap().contains("%wheel ALL=(ALL:ALL) ALL"));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&sudoers).unwrap().permissions().mode() & 0o777, 0o440);
    let grub = live.read("etc/default/grub");
    assert!(grub.contains("GRUB_DEFAULT=0\nGRUB_TIMEOUT=2\n"));
    assert!(grub.contains("GRUB_CMDLINE_LINUX_DEFAULT='quiet'\n"));
    assert!(grub.contains("GRUB_DISTRIBUTOR=Example\n"));
    assert!(!grub.lines().any(|l| l == "GRUB_ENABLE_CRYPTODISK=y"), "the commented line stays as it was");
    let useradd = &f.program_calls("useradd")[0].0;
    assert_eq!(&useradd[4..], ["useradd", "-m", "-G", "users,wheel,audio", "-s", "/bin/bash", "-c", "Ada Example", "-u", "1000", "ada"]);
    assert!(
        f.program_calls("grub-install").iter().any(|(a, _)| a.contains(&"--removable".to_string())),
        "a fallback copy on an EFI partition made now"
    );
    assert_eq!(f.calls.last().unwrap().0, ["umount", "-R", &live.target()]);
    assert!(f.program_calls("cryptsetup").is_empty(), "nothing is encrypted, and nothing of that name is the install's to close");
}

#[test]
fn passwords_only_on_standard_input() {
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(
        live.run(&mut f, &[], &plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))])),
        0,
        "{:?}",
        f.out
    );
    let mut seen = vec![];
    for (argv, stdin) in &f.calls {
        for pw in [ACCOUNT_PW, DISK_PW] {
            assert!(!argv.iter().any(|a| a.contains(pw)), "{pw} in {argv:?}");
        }
        if let Some(text) = stdin {
            let prog = if argv[0] == "chroot" { argv[4].as_str() } else { argv[0].as_str() };
            if text.contains(ACCOUNT_PW) {
                assert_eq!(prog, "chpasswd");
                assert_eq!(text, &format!("ada:{ACCOUNT_PW}\n"));
                seen.push("chpasswd".to_string());
            }
            if text.contains(DISK_PW) {
                assert_eq!(prog, "cryptsetup");
                assert_eq!(text, DISK_PW, "exactly the password, no line break (a key file read whole)");
                seen.push(argv[1].clone());
            }
        }
    }
    // what is on the opened disk goes by its name, never by a UUID that a USB stick can have too
    let fstab = live.read("etc/fstab");
    assert!(fstab.contains("\n/dev/mapper/example-root / btrfs compress=zstd:1,noatime,subvol=/@ 0 0\n"), "{fstab}");
    assert!(fstab.contains("\n/dev/mapper/example-root /home btrfs compress=zstd:1,noatime,subvol=/@home 0 0\n"), "{fstab}");
    assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz1 /boot/efi vfat umask=0077 0 2\n"), "{fstab}");
    assert_eq!(fstab.matches("UUID=").count(), 1, "{fstab}");
    // the password only for its own key slot (before the copy, steps 1 to 7 need only the Disk page and those before it),
    // then the account (step 8)
    assert_eq!(seen, ["luksAddKey", "chpasswd"]);
    // the key file's slot first (PBKDF2 at 1000 rounds), then the password's (Argon2id on one thread, at most 512 MiB,
    // calibrated to 2 s: GRUB runs Argon2 on one thread; Labyrinth LAB-68), opened with the key file
    let key = format!("{}/crypto_keyfile.bin", live.host.keys);
    let crypt: Vec<&Vec<String>> = f.program_calls("cryptsetup").into_iter().map(|(a, _)| a).collect();
    assert_eq!(
        crypt[0].join(" "),
        format!(
            "cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --label Example-crypt --key-file {key} /dev/vdz2"
        )
    );
    assert_eq!(
        crypt[1].join(" "),
        format!(
            "cryptsetup luksAddKey --batch-mode --pbkdf argon2id --pbkdf-parallel 1 --pbkdf-memory 524288 --iter-time 2000 --key-file {key} /dev/vdz2 -"
        )
    );
    assert_eq!(crypt[2].join(" "), format!("cryptsetup open --key-file {key} /dev/vdz2 example-root"));
    assert!(!crypt.iter().skip(3).any(|a| a[1] == "luksAddKey"), "no key slot added later: {crypt:?}");
    assert!(!std::path::Path::new(&live.host.keys).exists(), "the live system's copy of the key is gone");
    // the partition's old contents are discarded right before it is encrypted (LAB-67), only that partition
    let discard = f.calls.iter().position(|(a, _)| a[0] == "blkdiscard").expect("blkdiscard");
    assert_eq!(f.calls[discard].0, ["blkdiscard", "-f", "/dev/vdz2"]);
    assert_eq!(f.calls[discard + 1].0[..2], ["cryptsetup", "luksFormat"]);
    assert!(f.out.contains(&"INFO the old contents of /dev/vdz2 were discarded before encrypting".to_string()));
    for line in f.out.iter().chain(f.err.iter()) {
        assert!(!line.contains(ACCOUNT_PW) && !line.contains(DISK_PW), "{line}");
    }
    // the install's log in the new system (YGG-264): what the program printed up to the timing record, without the copy's
    // progress, readable by all; the walk below finds no password in it either
    use std::os::unix::fs::PermissionsExt;
    let log = format!("{}{}", live.target(), install_system::install::LOG_FILE);
    let printed: Vec<&str> =
        f.out.iter().map(String::as_str).filter(|l| !l.starts_with("INFO copied ") && !l.starts_with("PROGRESS ")).collect();
    let upto = printed.iter().position(|l| l.starts_with("TIMING ")).expect("a TIMING line");
    let written = std::fs::read_to_string(&log).expect("the install's log");
    assert_eq!(written.lines().collect::<Vec<_>>(), printed[..=upto]);
    assert!(written.starts_with("STEP 1 10 "), "{written}");
    assert_eq!(std::fs::metadata(&log).unwrap().permissions().mode() & 0o777, 0o644);
    let mut files = vec![std::path::PathBuf::from(live.target())];
    while let Some(p) = files.pop() {
        if p.is_dir() && !p.is_symlink() {
            files.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
        } else if let Ok(bytes) = std::fs::read(&p) {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(ACCOUNT_PW) && !text.contains(DISK_PW), "{}", p.display());
        }
    }
    // the key file: random bytes, readable by no one
    let key = format!("{}/crypto_keyfile.bin", live.target());
    assert_eq!(std::fs::metadata(&key).unwrap().len(), 4096);
    assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0);
    assert_eq!(f.random_calls, 1);
    let grub = live.read("etc/default/grub");
    assert!(grub.contains(
        "rd.luks.name=UUID-OF-_dev_vdz2=example-root rd.luks.key=UUID-OF-_dev_vdz2=/crypto_keyfile.bin root=/dev/mapper/example-root"
    ));
    assert!(grub.contains("GRUB_ENABLE_CRYPTODISK=y\n"));
    assert!(live.read("etc/mkinitcpio.conf.d/example-encrypt.conf").contains("\"sd-encrypt\" opens it"));
}

/// LAB-186: with a file system without subvolumes everything is on the opened disk's one line, and that has its name as well.
#[test]
fn an_encrypted_disk_goes_by_its_opened_name_with_any_file_system() {
    for (kind, encrypted, root) in [
        ("ext4", "true", "/dev/mapper/example-root"),
        ("xfs", "true", "/dev/mapper/example-root"),
        ("ext4", "false", "UUID=UUID-OF-_dev_vdz4"),
    ] {
        let live = Live::new();
        let mut f = live.fake();
        f.disks[0] = Disk::windows("/dev/vdz");
        let using = format!(
            r#"[{{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}}, {{"part": "new:r", "mount": "/", "format": "{kind}"}}]"#
        );
        let password = format!("\"{DISK_PW}\"");
        let p = manual_plan(&[("use", &using), ("encrypt", encrypted), ("encrypt_password", &password)]);
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        let fstab = live.read("etc/fstab");
        assert!(fstab.contains(&format!("\n{root} / {kind} noatime 0 1\n")), "{fstab}");
        assert!(!fstab.contains(" /home "), "{fstab}");
        assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz1 /boot/efi vfat umask=0077 0 2\n"), "{fstab}");
    }
}

/// An encrypted install that stops (here at formatting) leaves no copy of the disk's key file on the live system.
#[test]
fn a_stopped_encrypted_install_forgets_the_key_file() {
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["mkfs.btrfs".into()]);
    let p = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    assert_ne!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert!(f.program_calls("cryptsetup").iter().any(|(a, _)| a[1] == "open"), "it stopped after the disk was opened");
    assert!(!std::path::Path::new(&live.host.keys).exists());
}

/// A hard disk has no discard: the encrypted install goes on and says so (LAB-67).
#[test]
fn a_drive_without_discard_still_installs_encrypted() {
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["blkdiscard".into()]);
    let p = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert!(f
        .out
        .contains(&"INFO the drive doesn't support discarding, so the old contents of /dev/vdz2 stay under the encryption".to_string()));
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

#[test]
fn beside_windows_nothing_else_is_touched() {
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows("/dev/vdz");
    assert_eq!(live.run(&mut f, &[], &manual_plan(&[])), 0, "{:?}", f.out);
    assert!(f.program_calls("wipefs").is_empty(), "the table is kept");
    let sfdisk: Vec<&Vec<String>> = f.program_calls("sfdisk").iter().map(|(a, _)| a).collect();
    assert!(sfdisk.iter().all(|a| a[1] == "-J" || a[1] == "--append"), "{sfdisk:?}");
    assert!(f.program_calls("mkfs.vfat").is_empty(), "Windows' EFI partition is used as it is");
    let mkfs = f.program_calls("mkfs.btrfs");
    assert_eq!(mkfs.len(), 1);
    assert_eq!(mkfs[0].0.last().unwrap(), "/dev/vdz4");
    assert!(
        !f.program_calls("grub-install").iter().any(|(a, _)| a.contains(&"--removable".to_string())),
        "Windows' fallback is not replaced"
    );
    assert_eq!(f.disks[0].parts.iter().map(|q| q.n).collect::<Vec<_>>(), [1, 2, 3, 4]);
    for d in devices_touched(&f) {
        assert!(d.starts_with("/dev/vdz"), "{d}");
    }
}

/// The boot menu's script for Windows as grub-mkconfig runs it (`sh SCRIPT`, its settings in the environment), with only
/// `cat` on the search path, and os-prober too when `prober`: what it gives the menu.
fn menu_from(live: &Live, script: &str, disable_os_prober: Option<&str>, prober: bool) -> String {
    let bin = live.dir.path(if prober { "bin-prober" } else { "bin" });
    std::fs::create_dir_all(&bin).unwrap();
    let cat = ["/usr/bin/cat", "/bin/cat"].into_iter().find(|c| std::path::Path::new(c).exists()).expect("cat");
    let _ = std::os::unix::fs::symlink(cat, format!("{bin}/cat"));
    if prober {
        use std::os::unix::fs::PermissionsExt;
        let p = format!("{bin}/os-prober");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut sh = std::process::Command::new("/bin/sh");
    sh.arg(script).env_clear().env("PATH", &bin);
    if let Some(v) = disable_os_prober {
        sh.env("GRUB_DISABLE_OS_PROBER", v);
    }
    let out = sh.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// YGG-66: the install beside Windows (the window's "Install beside Windows" sends this plan) makes only the new partition,
/// uses Windows' EFI partition as it is and adds only GRUB there, and gives GRUB's menu an entry that starts Windows' boot
/// manager from that EFI partition, found by its file system's UUID; the entry is in place before the menu is written, and
/// it gives way to os-prober where an OS turns that on (Labyrinth does).
#[test]
fn beside_windows_the_boot_menu_starts_windows_from_its_efi_partition() {
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows("/dev/vdz");
    f.watch.push(("grub-mkconfig".into(), "etc/grub.d/26_windows".into()));
    assert_eq!(
        live.run(&mut f, &[], &manual_plan(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))])),
        0,
        "{:?}",
        f.out
    );
    let script = live.read("etc/grub.d/26_windows");
    assert!(
        script.contains(
            "menuentry 'Windows' --class windows --class os {\n\tinsmod part_gpt\n\tinsmod fat\n\tsearch --no-floppy --fs-uuid --set=root UUID-OF-_dev_vdz1\n\tchainloader /EFI/Microsoft/Boot/bootmgfw.efi\n}\n"
        ),
        "{script}"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(format!("{}/etc/grub.d/26_windows", live.target())).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755, "grub-mkconfig runs only the scripts it can execute");
    assert_eq!(f.seen, [("grub-mkconfig".to_string(), Some(script.clone()))], "in place when the menu is written");
    assert!(f.out.contains(&"INFO Windows' boot manager is on the EFI partition /dev/vdz1, so Windows is in the boot menu".to_string()));
    // the UUID is the EFI partition's, read from it
    assert!(f.calls.iter().any(|(a, _)| *a == ["blkid", "-s", "UUID", "-o", "value", "/dev/vdz1"]));
    // only the new partition is made and formatted (and encrypted, as chosen)
    let made: Vec<&Vec<String>> = f.program_calls("sfdisk").into_iter().map(|(a, _)| a).filter(|a| a[1] != "-J").collect();
    assert_eq!(made, [&["sfdisk", "--append", "/dev/vdz"].map(String::from).to_vec()]);
    assert!(f.program_calls("mkfs.vfat").is_empty() && f.program_calls("wipefs").is_empty());
    assert_eq!(f.program_calls("cryptsetup")[0].0.last().map(String::as_str), Some("/dev/vdz4"));
    // Windows' own partitions are named by no program; its EFI partition is only read and mounted, and only grub-install
    // writes on it (GRUB's folder, no fallback copy over Windows' own); the cleanup's sync -f only finishes those writes
    for (a, _) in &f.calls {
        assert!(!a.iter().any(|x| x == "/dev/vdz2" || x == "/dev/vdz3"), "{a:?}");
        if a.iter().any(|x| x == "/dev/vdz1") {
            assert!(
                a[0] == "blkid"
                    || a[..2] == ["fsck.fat", "-a"]
                    || (a[0] == "timeout" && a[2..4] == ["fsck.fat", "-n"])
                    || (a[0] == "mount" && a.len() == 3),
                "{a:?}"
            );
        }
        let own = if a[0] == "chroot" { &a[4..] } else { &a[..] };
        if own.iter().any(|x| x.contains("boot/efi")) && own[0] != "mount" && own[..2] != ["sync", "-f"] {
            assert_eq!(own[0], "grub-install", "{a:?}");
            assert!(own.contains(&"--efi-directory=/boot/efi".to_string()) && !own.contains(&"--removable".to_string()), "{a:?}");
        }
    }
    let mut on_esp: Vec<String> = vec![];
    let mut todo = vec![std::path::PathBuf::from(format!("{}/boot/efi", live.target()))];
    while let Some(p) = todo.pop() {
        if p.is_dir() {
            todo.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
        } else {
            on_esp.push(p.strip_prefix(format!("{}/boot/efi/", live.target())).unwrap().display().to_string());
        }
    }
    on_esp.sort();
    let mut windows: Vec<String> = fake::windows_esp_files().into_iter().map(|(p, _)| p).collect();
    windows.sort();
    assert_eq!(on_esp, windows, "Windows' files on its EFI partition as they were");
    // what grub-mkconfig gets from the script: the entry, unless os-prober is on and lists Windows itself
    let path = format!("{}/etc/grub.d/26_windows", live.target());
    let entry = &script[script.find("menuentry").unwrap()..script.find("EOF\n").unwrap()];
    assert_eq!(menu_from(&live, &path, None, false), entry, "GRUB's default: os-prober off");
    assert_eq!(menu_from(&live, &path, Some("true"), true), entry, "os-prober off, though installed");
    assert_eq!(menu_from(&live, &path, Some("false"), false), entry, "os-prober on, but not installed");
    assert_eq!(menu_from(&live, &path, Some("false"), true), "", "os-prober on and installed: it lists Windows");
}

/// No Windows entry without Windows' boot manager on the EFI partition used: the whole disk erased, an EFI partition kept that
/// holds another system's files only, or Windows' EFI partition formatted for the install.
#[test]
fn no_windows_entry_without_windows_boot_manager() {
    let kept_linux = {
        let mut d = Disk::windows("/dev/vdz");
        d.parts[0].files = vec![("EFI/BOOT/BOOTX64.EFI".into(), "MZ".into()), ("EFI/other/grubx64.efi".into(), "MZ".into())];
        d
    };
    for (disk, p) in [
        (None, plan().dumps()),
        (Some(kept_linux), manual_plan(&[])),
        (
            Some(Disk::windows("/dev/vdz")),
            manual_plan(&[(
                "use",
                r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:r", "mount": "/", "format": "btrfs"}]"#,
            )]),
        ),
    ] {
        let live = Live::new();
        let mut f = live.fake();
        if let Some(d) = disk {
            f.disks[0] = d;
        }
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        assert!(!std::path::Path::new(&format!("{}/etc/grub.d/26_windows", live.target())).exists(), "{p}");
        assert!(!f.out.iter().any(|l| l.contains("Windows is in the boot menu")), "{p}");
    }
}

/// YGG-267: Windows' own 100 MB EFI partition is used as it is when root's read of its FAT finds room for GRUB and for
/// Windows' own updates after it; one too full stops in step 1, before anything on the disk changes, and says why.
#[test]
fn windows_own_100_mb_efi_partition_is_used_when_it_has_room() {
    for (free, installs) in [(60 * fake::MIB, true), (5 * fake::MIB, false)] {
        let live = Live::new();
        let mut f = live.fake();
        f.disks[0] = Disk::windows("/dev/vdz");
        f.disks[0].parts[0].sectors = 100 * 2048;
        f.disks[0].parts[0].fat_free = Some(free);
        let code = live.run(&mut f, &[], &manual_plan(&[]));
        if installs {
            assert_eq!(code, 0, "{:?}", f.out);
            assert!(f.program_calls("mkfs.vfat").is_empty(), "used as it is");
            assert!(!f.program_calls("grub-install").is_empty());
        } else {
            assert_ne!(code, 0);
            let out = plain(&f.out);
            assert_eq!(
                out.last().map(String::as_str),
                Some(
                    "ERROR the EFI partition /dev/vdz1 has 5 MB free, but installing next to what's on it needs 18 MB free (2 MB for \
                     the boot menu, and 16 MB so the system already there can update its own startup files)"
                )
            );
            assert!(out.iter().all(|l| !l.starts_with("STEP 2")), "{out:?}");
            // only looked at the disks, then the clean-up every stop runs
            let looks = |a: &[String]| a[..2] == ["sfdisk", "-J"] || a[..2] == ["cryptsetup", "close"];
            let changed = |a: &[String]| !matches!(a[0].as_str(), "lsblk" | "findmnt" | "umount") && !looks(a);
            assert!(!f.calls.iter().any(|(a, _)| changed(a)), "{:?}", f.calls);
        }
    }
}

#[test]
fn a_refused_plan_runs_nothing() {
    let live = Live::new();
    for (p, said) in [
        ("{not json", "ERROR the plan is not JSON"),
        ("[]", "ERROR the plan is not a JSON object"),
        (
            &plan_with(&[("hostname", "\"-x\"")]) as &str,
            "ERROR the computer name can only use letters, numbers, and - (not at the start or end)",
        ),
        (&plan_with(&[("user", r#"{"name": "A", "login": "taken", "password": "x"}"#)]), "ERROR that account name is taken by the system"),
        (
            &plan_with(&[("user", r#"{"name": "A", "login": "ada", "password": "x\nroot:y"}"#)]),
            "ERROR the account's password can't contain a line break",
        ),
        (&plan_with(&[("timezone", "\"/etc/hostname\"")]), "ERROR unknown time zone"),
        (&manual_plan(&[("new_table", "\"false\"")]), "ERROR a new partition table is chosen with true or false"),
        (&manual_plan(&[("delete", "[true]")]), "ERROR a partition to delete is not a number"),
        (&plan_with(&[("browsers", r#"["no-such-browser"]"#)]), "ERROR unknown browser chosen"),
        (&plan_with(&[("font", "\"Comic Sans MS\"")]), "ERROR unknown font chosen"),
        (&plan_with(&[("font", "\"opendyslexic-mono\"")]), "ERROR unknown font chosen"),
        (&plan_with(&[("font_mono", "\"lexend\"")]), "ERROR unknown font chosen"),
        (&plan_with(&[("font", "1")]), "ERROR unknown font chosen"),
        (&plan_with(&[("layout", "\"amiga\"")]), "ERROR unknown desktop layout chosen"),
        (&plan_with(&[("layout", "true")]), "ERROR unknown desktop layout chosen"),
        (&manual_plan(&[("shrink", "\"/dev/vdz3\"")]), "ERROR the partition to shrink is not described properly"),
        (&manual_plan(&[("shrink", r#"{"part": "/dev/vdz3", "size": 5}"#)]), "ERROR the partition to shrink is not described properly"),
        (
            &manual_plan(&[("shrink", r#"{"part": "vdz3", "size": 107374182400}"#)]),
            "ERROR the partition to shrink is not described properly",
        ),
        (
            &manual_plan(&[("new_table", "true"), ("shrink", r#"{"part": "/dev/vdz3", "size": 107374182400}"#)]),
            "ERROR a partition can't be shrunk on a new partition table",
        ),
    ] {
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, &[], p), 2, "{p}");
        assert_eq!(f.out, [said], "{p}");
        assert!(f.calls.is_empty(), "{p}: {:?}", f.calls);
    }
}

#[test]
fn check_and_not_root_run_nothing() {
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &["--check"], &plan().dumps()), 0);
    assert_eq!(f.out, ["DONE"]);
    assert!(f.calls.is_empty());
    let mut f = live.fake();
    f.euid = 1000;
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out, ["ERROR yggdrasil-install-system needs root"]);
    assert!(f.calls.is_empty());
}

/// `--preflight` is step 1 alone (YGG-272): the window asks it before the question that starts the disk work, so legacy boot, a
/// damaged medium, a mounted disk, a disk too small and a layout that does not fit are found before anything is agreed. It changes
/// nothing: no disk tool runs and no step is announced.
#[test]
fn preflight_finds_what_step_1_finds_and_changes_nothing() {
    // the computer alone, as the window asks it when it opens: no root, no plan
    let live = Live::new();
    let mut f = live.fake();
    f.euid = 1000;
    assert_eq!(live.run(&mut f, &["--preflight"], ""), 0);
    assert_eq!(f.out, ["DONE"]);
    std::fs::remove_dir_all(live.dir.path("firmware/efi")).unwrap();
    let mut f = live.fake();
    f.euid = 1000;
    assert_eq!(live.run(&mut f, &["--preflight"], ""), 2);
    assert_eq!(f.out.len(), 1);
    assert!(
        f.out[0].starts_with("ERROR your computer started without UEFI, and Example can only be installed on UEFI computers"),
        "{:?}",
        f.out
    );
    assert!(f.calls.is_empty());
    // with the plan: root is needed, and a legacy boot is found there too
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &["--preflight"], &plan().dumps()), 1);
    assert!(f.out[0].starts_with("ERROR your computer started without UEFI"), "{:?}", f.out);
    let mut f = live.fake();
    f.euid = 1000;
    assert_eq!(live.run(&mut f, &["--preflight"], &plan().dumps()), 1);
    assert_eq!(f.out, ["ERROR yggdrasil-install-system needs root"]);

    // a plan that passes
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &["--preflight"], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(f.out.last().unwrap(), "DONE");
    assert!(!f.out.iter().any(|l| l.starts_with("STEP")), "{:?}", f.out);
    assert!(devices_touched(&f).is_empty(), "{:?}", f.calls);
    assert!(f.calls.iter().all(|(a, _)| a[0] == "lsblk" || a[0] == "findmnt"), "reads only: {:?}", f.calls);

    // what it refuses
    let live = Live::new();
    live.dir.write("run-install/medium", "bad\n");
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &["--preflight"], &plan().dumps()), 1);
    assert_eq!(f.out.len(), 1, "{:?}", f.out);
    assert!(f.out[0].starts_with("ERROR the system image on this USB stick is damaged"), "{:?}", f.out);
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows("/dev/vdz");
    f.disks[0].parts[0].mounted = true;
    assert_eq!(live.run(&mut f, &["--preflight"], &plan().dumps()), 1);
    assert_eq!(f.out, ["ERROR something on /dev/vdz is in use (mounted). Close it first"]);
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::empty("/dev/vdz", fake::GB);
    assert_eq!(live.run(&mut f, &["--preflight"], &plan().dumps()), 1);
    assert!(f.out[0].starts_with("ERROR /dev/vdz is too small. Example needs at least"), "{:?}", f.out);
    // a manual layout whose partition does not fit in the free space
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows("/dev/vdz");
    let big = manual_plan(&[("create", r#"[{"id": "r", "start": 322122547200, "size": 900000000000000, "kind": "linux"}]"#)]);
    assert_eq!(live.run(&mut f, &["--preflight"], &big), 1, "{:?}", f.out);
    assert!(f.out.last().unwrap().starts_with("ERROR "), "{:?}", f.out);
    assert!(devices_touched(&f).is_empty());
    // the first line of a two-part plan, as the window sends it
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &["--preflight"], &first_part(&plan().dumps())), 0, "{:?}", f.out);
}

/// A recovery partition is told by its type, on GPT and on MBR; nothing is said of a partition whose type lsblk does not give.
#[test]
fn a_recovery_partition_is_told_by_its_type() {
    use install_system::pyjson::Py;
    let live = Live::new();
    let mut f = live.fake();
    f.disks.push(Disk::windows("/dev/vdx"));
    let mut told = |types: [&str; 3]| -> Vec<(Py, Py)> {
        f.types = (1..).map(|n| format!("/dev/vdx{n}")).zip(types.map(str::to_string)).collect();
        f.out.clear();
        assert_eq!(live.run(&mut f, &["--disks"], ""), 0);
        let v = install_system::pyjson::loads(&f.out[0], 20).unwrap();
        v.as_list().unwrap()[1]
            .at("partitions")
            .as_list()
            .unwrap()
            .iter()
            .map(|q| (q.at("efi").clone(), q.at("recovery").clone()))
            .collect()
    };
    let (yes, no) = (Py::Bool(true), Py::Bool(false));
    let gpt = ["C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7", "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC"];
    assert_eq!(told(gpt), [(yes.clone(), no.clone()), (no.clone(), no.clone()), (no.clone(), yes.clone())]);
    assert_eq!(told(["0xef", "0x7", "0x27"]), [(yes, no.clone()), (no.clone(), no.clone()), (no.clone(), Py::Bool(true))]);
    assert_eq!(told(["", "", ""]), [(no.clone(), Py::None), (no.clone(), Py::None), (no, Py::None)]);
}

#[test]
fn the_disks_it_offers() {
    let live = Live::new();
    let mut f = live.fake();
    f.disks.push(Disk::windows("/dev/vdx"));
    f.disks.push(Disk::empty("/dev/vdw", 10 * fake::GB));
    assert_eq!(live.run(&mut f, &["--disks"], ""), 0);
    let v = install_system::pyjson::loads(&f.out[0], 20).unwrap();
    let list = v.as_list().unwrap();
    let paths: Vec<&str> = list.iter().map(|d| d.at("path").as_str().unwrap()).collect();
    assert_eq!(paths, ["/dev/vdz", "/dev/vdx", "/dev/vdw"], "never the live USB");
    assert_eq!(list[2].at("big_enough"), &install_system::pyjson::Py::Bool(false));
    let win = &list[1];
    assert_eq!(win.at("table").as_str(), Some("gpt"));
    assert_eq!(win.at("partitions").as_list().unwrap().len(), 3);
    assert_eq!(win.at("partitions").as_list().unwrap()[0].at("efi"), &install_system::pyjson::Py::Bool(true));
    // the free space on its FAT (YGG-267), none on the others
    let fs_free: Vec<Option<i128>> = win.at("partitions").as_list().unwrap().iter().map(|q| q.at("fs_free").whole()).collect();
    assert_eq!(fs_free, [Some(270 * fake::MIB), None, None]);
    // Windows' NTFS is never read for --disks (the live user cannot; --probe does as root)
    assert!(win.at("partitions").as_list().unwrap().iter().all(|q| *q.at("ntfs") == install_system::pyjson::Py::None));
    assert!(!f.calls.iter().any(|(a, _)| a[0].starts_with("ntfs")));
    let free = win.at("free").as_list().unwrap();
    assert_eq!(free.len(), 1);
    assert!(f.out[0].starts_with("[{\"path\": \"/dev/vdz\", \"size\": 536870912000, \"model\": \"TEST DISK 0001\""), "{}", f.out[0]);
}

#[test]
fn an_unexpected_error_outside_the_install_is_one_line_after_its_name() {
    // it added "the Python script stopped here with a traceback" (YGG-487): there is no script
    let live = Live::new();
    let conf = live.dir.path("share/integrations/example-installer.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, format!("{text}min_size_gb = \u{b2}\n")).unwrap();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &["--disks"], ""), 1);
    assert!(f.out.is_empty() && f.calls.is_empty(), "{:?} {:?}", f.out, f.calls);
    assert_eq!(f.err, ["yggdrasil-install-system: unexpected error: invalid literal for int() with base 10: '\u{b2}'"]);
}

/// archiso's copytoram (by itself for an image under 4 GiB when memory allows): the image in /run/archiso/copytoram and the
/// stick unmounted, so its path on the stick is gone (LAB-63).
fn copied_into_memory() -> (Live, fake::Fake) {
    let mut live = Live::new();
    live.env.sfs = Some("/run/archiso/bootmnt/example/x86_64/airootfs.sfs".into());
    live.dir.write("copytoram/airootfs.sfs", "squashfs\n");
    live.dir.write("cmdline", &format!("BOOT_IMAGE=/arch/boot/x86_64/vmlinuz archisosearchuuid={} quiet\n", fake::STICK_UUID));
    let mut f = live.fake();
    f.in_ram = true;
    (live, f)
}

#[test]
fn the_image_copied_into_memory_at_boot_is_installed() {
    let (live, mut f) = copied_into_memory();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
    assert_eq!(f.program_calls("unsquashfs")[0].0.last(), Some(&live.dir.path("copytoram/airootfs.sfs")));
}

#[test]
fn the_stick_stays_off_the_list_when_the_image_is_in_memory() {
    let (live, mut f) = copied_into_memory();
    assert_eq!(live.run(&mut f, &["--disks"], ""), 0);
    let v = install_system::pyjson::loads(&f.out[0], 20).unwrap();
    let paths: Vec<&str> = v.as_list().unwrap().iter().map(|d| d.at("path").as_str().unwrap()).collect();
    assert_eq!(paths, ["/dev/vdz"], "found by its UUID although it is not mounted");
}

#[test]
fn an_image_named_by_the_os_is_never_swapped_for_the_copy_in_memory() {
    let (mut live, mut f) = copied_into_memory();
    live.env.sfs = Some(live.dir.path("medium/gone.sfs"));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert!(f.out.iter().any(|l| l.starts_with("ERROR couldn't find the system to copy")), "{:?}", f.out);
}

/// Step 1 says Secure Boot's state, read from the firmware's variables (here the made-up efivars folder), in plain words; the
/// install runs the same programs whatever it is (YGG-266: reported only).
#[test]
fn step_one_says_secure_boots_state_and_installs_the_same_either_way() {
    let guid = yggdrasil_conf::secure_boot::GLOBAL;
    let mut runs = vec![];
    for (secure, setup, said) in [
        (Some(1u8), Some(0u8), "INFO Secure Boot is on"),
        (Some(0), Some(0), "INFO Secure Boot is off"),
        (Some(0), Some(1), "INFO Secure Boot is in setup mode (no keys are enrolled, so nothing is checked at startup)"),
        (None, None, "INFO this computer doesn't support Secure Boot"),
    ] {
        let live = Live::new();
        for (var, value) in [("SecureBoot", secure), ("SetupMode", setup)] {
            if let Some(v) = value {
                std::fs::write(live.dir.path(&format!("firmware/efi/efivars/{var}-{guid}")), [6, 0, 0, 0, v]).unwrap();
            }
        }
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
        let out = plain(&f.out);
        let at = out.iter().position(|l| l == said).unwrap_or_else(|| panic!("{said}: {out:?}"));
        assert!(out[..at].contains(&"STEP 1 10 Checking your computer".to_string()) && out[at + 1] == "STEP 2 10 Preparing the disk");
        // the programs and their arguments, with the scratch folder's name taken out
        runs.push(f.calls.iter().map(|(a, _)| a.join(" ").replace(&live.dir.path(""), "LIVE/")).collect::<Vec<_>>());
    }
    assert!(runs.windows(2).all(|w| w[0] == w[1]), "the same install whatever Secure Boot's state");
}

#[test]
fn a_two_part_plan_prepares_the_disk_before_the_account_comes() {
    let live = Live::new();
    let mut f = live.fake();
    let full = plan().dumps();
    assert_eq!(live.run(&mut f, &[], &format!("{}\n{full}\n", first_part(&full))), 0, "{:?}", f.out);
    let out = plain(&f.out);
    let ready = out.iter().position(|l| l == "READY").expect("READY");
    assert_eq!(
        out[ready - 1..ready + 3],
        ["STEP 7 10 Creating the startup image", "READY", "PROGRESS 8 0.0000", "STEP 8 10 Setting up your account and apps"]
    );
    assert_eq!(out.last().unwrap(), "DONE");
    let unsquash = f.calls.iter().position(|(a, _)| a[0] == "unsquashfs").unwrap();
    let useradd = f.calls.iter().position(|(a, _)| a.get(4).map(String::as_str) == Some("useradd")).unwrap();
    assert!(unsquash < useradd);
    assert_eq!(live.read("etc/hostname"), "test-pc\n");
}

/// A two-part plan's first part on standard input, which closes once READY is said (the window closed while READY waited for
/// the Install click).
fn first_part_then_closed_at_ready(live: &Live, f: &mut fake::Fake) -> i32 {
    use std::io::Write;
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    f.on_ready = Some(ready_tx);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    window.write_all(format!("{}\n", first_part(&plan().dumps())).as_bytes()).unwrap();
    let closer = std::thread::spawn(move || {
        ready_rx.recv().unwrap();
        drop(window);
    });
    let code = live.run_from(f, Box::new(ours));
    closer.join().unwrap();
    code
}

#[test]
fn the_first_part_alone_stops_after_the_copy_and_unmounts() {
    // the window closed at READY: standard input ends without the rest
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(first_part_then_closed_at_ready(&live, &mut f), 1, "{:?}", f.out);
    assert!(f.out.iter().any(|l| l.starts_with("ERROR stopped before the installer got the rest of your choices")), "{:?}", f.out);
    assert!(f.program_calls("useradd").is_empty());
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"]), "unmounted");
}

/// YGG-268: the window closed during the disk part (here while / is formatted, in step 4), its standard input with it. The
/// install stops before the next step, not after the copy and the start-up image: nothing is copied, it says why, unmounts
/// and closes the encrypted disk, and the firmware's boot entries stay as they were.
#[test]
fn a_window_closed_during_the_disk_part_stops_the_install_before_its_next_step() {
    use std::io::Write;
    let live = Live::new();
    let mut f = live.fake();
    let before = f.nvram.clone();
    let full = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    window.write_all(format!("{}\n", first_part(&full)).as_bytes()).unwrap();
    f.hang_up = Some(("mkfs.btrfs".into(), window));
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 1, "{:?}", f.out);
    let out = plain(&f.out);
    assert_eq!(
        out[out.len() - 2..],
        [
            "STEP 4 10 Formatting",
            "ERROR stopped before step 5 (copying the system) because the installer was closed before it got the rest of your choices"
        ],
        "{out:?}"
    );
    assert!(!out.contains(&"READY".to_string()));
    assert!(f.program_calls("unsquashfs").is_empty(), "nothing copied");
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"]), "unmounted");
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["cryptsetup", "close"]), "the encrypted disk closed");
    assert_eq!(f.nvram, before);
    assert!(f.program_calls("efibootmgr").is_empty() && f.program_calls("grub-install").is_empty());
}

/// YGG-301: the window closed during the copy, which can take minutes: it ends there and not with the step, says why, unmounts
/// and closes the encrypted disk.
#[test]
fn a_window_closed_during_the_copy_ends_the_copy() {
    use std::io::Write;
    let live = Live::new();
    let mut f = live.fake();
    let full = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    window.write_all(format!("{}\n", first_part(&full)).as_bytes()).unwrap();
    f.hang_up = Some(("unsquashfs".into(), window));
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 1, "{:?}", f.out);
    let out = plain(&f.out);
    assert_eq!(
        out[out.len() - 2..],
        [
            "INFO copied 10%",
            "ERROR stopped while copying the system because the installer was closed before it got the rest of your \
                             choices"
        ],
        "{out:?}"
    );
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"]), "unmounted");
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["cryptsetup", "close"]), "the encrypted disk closed");
}

#[test]
fn the_rest_may_not_change_the_disks_choices() {
    let live = Live::new();
    let mut f = live.fake();
    let full = plan().dumps();
    let other = plan_with(&[("timezone", "\"UTC\"")]);
    assert_eq!(live.run(&mut f, &[], &format!("{}\n{other}\n", first_part(&full))), 1);
    assert!(f.out.contains(&"ERROR your choices for the disk changed after it was prepared".to_string()), "{:?}", f.out);
    assert!(f.program_calls("useradd").is_empty());
}

#[test]
fn the_first_part_is_checked_without_the_account() {
    let live = Live::new();
    let mut f = live.fake();
    let first = first_part(&plan().dumps());
    assert_eq!(live.run(&mut f, &["--check"], &first), 0, "{:?}", f.out);
    assert_eq!(f.out, ["DONE"]);
}

#[test]
fn a_failure_stops_and_unmounts() {
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["mkfs.btrfs".into()]);
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR mkfs.btrfs -f -L failed: failed (made up)");
    assert_eq!(f.calls.last().unwrap().0, ["umount", "-R", &live.target()]);
}

#[test]
fn the_chosen_font_is_the_computers() {
    let live = Live::new();
    let mut f = live.fake();
    let p = plan_with(&[("font", "\"atkinson-hyperlegible-next\""), ("font_mono", "\"opendyslexic-mono\"")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let conf = live.read("etc/fonts/conf.d/56-yggdrasil-font.conf");
    assert!(conf.contains("<family>sans-serif</family>\n    <prefer><family>Atkinson Hyperlegible Next</family></prefer>"), "{conf}");
    assert!(conf.contains("<prefer><family>OpenDyslexicMono</family></prefer>"));
    assert!(f.out.contains(&"INFO system font: Atkinson Hyperlegible Next, OpenDyslexic Mono".to_string()));
    use std::os::unix::fs::PermissionsExt;
    let path = format!("{}/etc/fonts/conf.d/56-yggdrasil-font.conf", live.target());
    assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o644);
    // nothing chosen: no file (the default, Atkinson Hyperlegible: yggdrasil-theme's file)
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/etc/fonts/conf.d/56-yggdrasil-font.conf", live.target())).exists());
}

/// The Windows-style layout chosen on the Appearance page: the new account's panel.conf says so (the rest of it the defaults),
/// and the account owns its settings folder; the macOS-style one, the default, leaves no file.
#[test]
fn the_windows_style_layout_goes_into_the_new_accounts_panel_conf() {
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan_with(&[("layout", "\"windows\"")])), 0, "{:?}", f.out);
    let conf = live.read("home/ada/.config/yggdrasil/panel.conf");
    let read = yggdrasil_conf::PanelConf::parse(&conf);
    assert_eq!(read, yggdrasil_conf::PanelConf { layout: yggdrasil_conf::DesktopLayout::Windows, ..Default::default() }, "{conf}");
    assert!(conf.lines().any(|l| l == "layout = windows"), "{conf}");
    let chown = f.program_calls("chown");
    assert!(chown.iter().any(|(a, _)| a.ends_with(&["chown".into(), "-R".into(), "ada:".into(), "/home/ada/.config".into()])), "{chown:?}");
    assert!(f.out.contains(&"INFO desktop layout: Windows-style".to_string()));
    for p in [plan_with(&[("layout", "\"macos\"")]), plan().dumps()] {
        let live = Live::new();
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        assert!(!std::path::Path::new(&format!("{}/home/ada/.config/yggdrasil/panel.conf", live.target())).exists(), "{p}");
        assert!(f.program_calls("chown").iter().all(|(a, _)| !a.contains(&"ada:".to_string())), "{p}");
    }
}

/// The layout goes to the home the new system's /etc/passwd gives the account, wherever that system's useradd puts homes. With
/// no line for the account there, or a link on the way to its settings folder, nothing is written and the install goes on.
#[test]
fn the_layout_goes_to_the_home_the_new_systems_passwd_names() {
    let elsewhere = ("etc/default/useradd".to_string(), "GROUP=users\nHOME=/srv/people\nSHELL=/bin/bash\n".to_string());
    let windows = plan_with(&[("layout", "\"windows\"")]);
    let live = Live::new();
    let mut f = live.fake();
    f.medium.push(elsewhere.clone());
    assert_eq!(live.run(&mut f, &[], &windows), 0, "{:?}", f.out);
    assert!(live.read("srv/people/ada/.config/yggdrasil/panel.conf").lines().any(|l| l == "layout = windows"));
    assert!(!std::path::Path::new(&format!("{}/home/ada", live.target())).exists());
    let chown = f.program_calls("chown");
    assert!(chown.iter().any(|(a, _)| a.ends_with(&["ada:".into(), "/srv/people/ada/.config".into()])), "{chown:?}");
    assert!(f.out.contains(&"INFO desktop layout: Windows-style".to_string()));

    let not_written = |live: &Live, f: &fake::Fake, why: &str| {
        assert!(f.out.contains(&format!("WARN {why}, so the desktop layout wasn't changed")), "{:?}", f.out);
        assert_eq!(plain(&f.out).last().map(String::as_str), Some("DONE"));
        assert!(f.program_calls("chown").iter().all(|(a, _)| !a.contains(&"ada:".to_string())));
        for home in ["home/ada", "srv/people/ada", "elsewhere/people/ada"] {
            assert!(!std::path::Path::new(&format!("{}/{home}/.config", live.target())).exists(), "{home}");
        }
    };
    // useradd said yes but the account has no line in the new system's /etc/passwd
    let live = Live::new();
    let mut f = live.fake();
    f.answers.push((vec!["useradd".into()], String::new()));
    assert_eq!(live.run(&mut f, &[], &windows), 0, "{:?}", f.out);
    not_written(&live, &f, "the new account doesn't have a home folder in the new system's /etc/passwd");
    // /srv in the new system is a link: never followed
    let live = Live::new();
    let mut f = live.fake();
    f.medium.push(elsewhere);
    std::fs::create_dir_all(format!("{}/elsewhere", live.target())).unwrap();
    std::os::unix::fs::symlink(format!("{}/elsewhere", live.target()), format!("{}/srv", live.target())).unwrap();
    assert_eq!(live.run(&mut f, &[], &windows), 0, "{:?}", f.out);
    not_written(&live, &f, "the new account's settings folder is a link");
}

#[test]
fn browsers_and_extras() {
    let live = Live::new();
    let mut f = live.fake();
    f.installed.push("monitor-git".into());
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert!(f.out.contains(&"INFO removing browsers you didn't choose: vivaldi".to_string()));
    assert!(f.out.contains(&"INFO default browser: firefox.desktop".to_string()));
    assert!(f.out.contains(&"INFO removing what you didn't choose: monitor-git".to_string()));
    assert!(live.read("etc/xdg/mimeapps.list").contains("text/html=firefox.desktop"));
    assert_eq!(f.installed, ["firefox"]);
}

/// Everything in the new system's /var/lib/pacman/sync, by name (nothing when the folder is not there).
fn sync_folder(live: &Live) -> Vec<(String, String)> {
    let dir = format!("{}/var/lib/pacman/sync", live.target());
    let mut found: Vec<(String, String)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

const LISTS_REMOVED: &str = "INFO package lists: removed again (the new system fetches its own)";

/// A browser the medium lacks (LAB-64): the new system's pacman gets the medium's package lists and the live system's keyring
/// (modes kept, never the agent's socket) before it downloads, so `pacman -S` alone installs it. The lists go again after the
/// install's last pacman (the optional parts' at the end of step 8) and before the OS's last checks (YGG-494): the installed
/// system has none, as a system that never fetched its own.
#[test]
fn a_download_gets_the_package_lists_and_the_live_keyring() {
    use std::os::unix::fs::PermissionsExt;
    let live = Live::new();
    let _agent = std::os::unix::net::UnixListener::bind(live.dir.path("gnupg/S.gpg-agent")).unwrap();
    let mut f = live.fake();
    f.installed = vec!["vivaldi".into()];
    f.live_keyring = true;
    f.watch.push(("pacman".into(), "var/lib/pacman/sync/core.db".into()));
    f.watch.push(("/usr/local/bin/example-install-finish".into(), "var/lib/pacman/sync/core.db".into()));
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert_eq!(live.read("etc/pacman.d/gnupg/pubring.gpg"), "the live keys");
    let key = format!("{}/etc/pacman.d/gnupg/private-keys-v1.d", live.target());
    assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(format!("{key}/local.key")).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!std::path::Path::new(&format!("{}/etc/pacman.d/gnupg/S.gpg-agent", live.target())).exists());
    assert!(f.program_calls("pacman-key").is_empty());
    let pacman: Vec<&[String]> = f.program_calls("pacman").iter().map(|(a, _)| &a[5..]).collect();
    assert!(pacman.contains(&&["-S".to_string(), "--needed".into(), "--noconfirm".into(), "firefox".into()][..]), "{pacman:?}");
    assert!(pacman.iter().all(|a| a[0] != "-Syu"), "no full upgrade");
    // the lists: there for the download and the install's last pacman, gone before the OS's last checks and afterwards
    let seen = |prog: &str| f.seen.iter().filter(|(p, _)| p == prog).map(|(_, s)| s.as_deref()).collect::<Vec<_>>();
    let by_pacman = seen("pacman");
    let download = pacman.iter().position(|a| a[0] == "-S").unwrap();
    assert_eq!(by_pacman[download], Some("the medium's core list"));
    assert_eq!(by_pacman.last(), Some(&Some("the medium's core list")), "{pacman:?}");
    assert_eq!(seen("/usr/local/bin/example-install-finish"), [None]);
    assert_eq!(sync_folder(&live), []);
    let out = plain(&f.out);
    let at = |line: &str| out.iter().position(|l| l == line).unwrap_or_else(|| panic!("{line}: {out:?}"));
    assert!(at("INFO package lists: the medium's") < at(LISTS_REMOVED) && at(LISTS_REMOVED) < at("STEP 9 10 Installing the boot menu"));
}

/// The medium's lists older than the mirrors (`pacman -S` fails): the `pacman -Syu` fallback fetches the new system's own,
/// as the copies keep the times of the live system's lists, the medium's build (a copy dated now would be newer than every
/// mirror's list, and pacman would find each "up to date"). It worked, so the new system has synced and is up to date, and its
/// lists stay: the one it fetched and the one the mirrors had nothing newer of (YGG-494).
#[test]
fn the_lists_of_a_pacman_syu_fallback_that_worked_stay() {
    let live = Live::new();
    fake::set_time(&live.dir.path("pacman/sync/extra.db"), fake::mirror_lists_time());
    let mut f = live.fake();
    f.installed = vec!["vivaldi".into()];
    f.fail.push(vec!["pacman".into(), "-S".into()]);
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let pacman: Vec<&[String]> = f.program_calls("pacman").iter().map(|(a, _)| &a[5..]).collect();
    assert!(pacman.contains(&&["-Syu".to_string(), "--needed".into(), "--noconfirm".into(), "firefox".into()][..]), "{pacman:?}");
    let lists: Vec<(String, String)> =
        [("core.db", "the mirror's core list"), ("extra.db", "the medium's extra list")].map(|(a, b)| (a.into(), b.into())).to_vec();
    assert_eq!(sync_folder(&live), lists);
    assert!(f.out.contains(&"INFO package lists: the new system's own, fetched during the install".to_string()), "{:?}", f.out);
    assert!(!f.out.contains(&LISTS_REMOVED.to_string()), "{:?}", f.out);
    assert!(!f.out.iter().any(|l| l.starts_with("WARN")), "{:?}", f.out);
    // the window's last page says that the updates are in, whatever became of their download
    assert!(f.out.contains(&"UPDATES INSTALLED".to_string()), "{:?}", f.out);
}

/// One browser never brings all the updates over a metered connection, or when the person chose to install without them: it is
/// left out, and the warning says why and when it can be had. A plan that asks for the updates in so many words gets them.
#[test]
fn a_browser_never_brings_updates_that_are_not_wanted() {
    let old = "error: failed retrieving file 'firefox-1-1-any.pkg.tar.zst' from mirror.invalid : The requested URL returned error: 404
warning: failed to retrieve some files
error: failed to commit transaction (failed to retrieve some files)
";
    let left_out = |why: &str| {
        format!(
            "WARN couldn't install firefox: the download failed. It may need the updates, which aren't installed ({why}). Get it from \
             Agora after the first update"
        )
    };
    let metered = Some("the connection is metered");
    for (updates, answer, why) in [
        (None, "u 1\n", metered),
        (None, "u 3\n", metered),
        (Some("false"), "u 4\n", Some("as chosen")),
        (None, "u 4\n", None),
        (Some("true"), "u 1\n", None),
    ] {
        let live = Live::new();
        live.dir.write(
            "os/browsers.json",
            r#"{"browsers": [{"id": "firefox", "packages": ["firefox"], "desktop": ["firefox.desktop"]}, {"id": "app", "flatpak": "org.example.App", "desktop": ["org.example.App.desktop"]}]}"#,
        );
        let mut f = live.fake();
        f.installed = vec![];
        f.answers.push((vec!["busctl".into()], answer.into()));
        f.fail_saying = vec![failing(&["pacman", "-S"], "", old)];
        let mut chosen = vec![("browsers", r#"["firefox", "app"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")];
        chosen.extend(updates.map(|u| ("updates", u)));
        assert_eq!(live.run(&mut f, &[], &plan_with(&chosen)), 0, "{:?}", f.out);
        let all = f.program_calls("pacman").iter().any(|(a, _)| a[5] == "-Syu");
        assert_eq!(all, why.is_none(), "{updates:?} {answer:?}");
        assert!(f.program_calls("flatpak").iter().any(|(a, _)| a.contains(&"org.example.App".to_string())), "the other one comes");
        assert_eq!(f.out.contains(&"UPDATES INSTALLED".to_string()), why.is_none(), "{updates:?} {answer:?}: {:?}", f.out);
        assert_eq!(warnings(&f), why.map(left_out).into_iter().collect::<Vec<_>>(), "{updates:?} {answer:?}");
    }
}

/// A `pacman -Syu` fallback that fetched lists and then failed (a conflict, a download, a signature from a key newer than the
/// medium's keyring): the new system's packages are as old as the medium, and `pacman -S` from those lists would be a partial
/// upgrade, so the lists at the copies' places go, the one it fetched and the one it found up to date alike (YGG-494).
#[test]
fn the_lists_of_a_pacman_syu_fallback_that_failed_go() {
    let live = Live::new();
    fake::set_time(&live.dir.path("pacman/sync/extra.db"), fake::mirror_lists_time());
    let mut f = live.fake();
    f.installed = vec!["vivaldi".into()];
    f.fail.push(vec!["pacman".into(), "-S".into()]);
    f.fail.push(vec!["pacman".into(), "-Syu".into()]);
    f.during.push((vec!["pacman".into(), "-Syu".into()], fake::sync_lists));
    f.watch.push(("pacman".into(), "var/lib/pacman/sync/core.db".into()));
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let pacman: Vec<&[String]> = f.program_calls("pacman").iter().map(|(a, _)| &a[5..]).collect();
    let syu = pacman.iter().position(|a| a[0] == "-Syu").unwrap_or_else(|| panic!("{pacman:?}"));
    // the install's pacman after the failed -Syu saw the list it fetched
    let seen: Vec<Option<&str>> = f.seen.iter().filter(|(p, _)| p == "pacman").map(|(_, s)| s.as_deref()).collect();
    assert!(seen.len() > syu + 1, "{pacman:?}");
    assert_eq!(seen.last(), Some(&Some("the mirror's core list")), "{pacman:?}");
    // the made-up failure's words are none pacman says: nothing is guessed from them (YGG-507)
    assert_eq!(
        warnings(&f),
        ["WARN couldn't install firefox: pacman stopped with an error (see the installer's log). You can try again from Agora"]
    );
    assert_eq!(sync_folder(&live), []);
    assert!(f.out.contains(&LISTS_REMOVED.to_string()), "{:?}", f.out);
    assert!(!f.out.iter().any(|l| l.contains("the new system's own")), "{:?}", f.out);
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

/// A list that cannot be removed (made up: by then the folder of lists is a file) is one warning that says what to do, never a
/// reason to stop.
#[test]
fn package_lists_that_cannot_be_removed_are_a_warning() {
    let live = Live::new();
    let mut f = live.fake();
    f.installed = vec!["vivaldi".into()];
    f.during.push((vec!["pacman".into(), "-S".into()], |target| {
        let sync = format!("{target}/var/lib/pacman/sync");
        std::fs::rename(&sync, format!("{sync}.elsewhere")).unwrap();
        std::fs::write(&sync, "not a folder").unwrap();
    }));
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let warns: Vec<&String> = f.out.iter().filter(|l| l.starts_with("WARN")).collect();
    assert_eq!(warns.len(), 1, "{:?}", f.out);
    assert!(
        warns[0].starts_with("WARN couldn't remove all of the package lists that were copied to the new system (")
            && warns[0].ends_with("). Update it once (sudo pacman -Syu) before you install anything"),
        "{warns:?}"
    );
    assert!(!f.out.contains(&LISTS_REMOVED.to_string()), "{:?}", f.out);
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

#[test]
fn without_the_live_keyring_one_is_made_in_the_new_system() {
    let live = Live::new();
    let mut f = live.fake();
    f.installed = vec!["vivaldi".into()];
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let keys: Vec<&[String]> = f.program_calls("pacman-key").iter().map(|(a, _)| &a[4..]).collect();
    assert_eq!(keys, [&["pacman-key", "--init"][..], &["pacman-key", "--populate"]]);
    let at = |what: &[&str]| f.calls.iter().position(|(a, _)| a.len() >= 4 + what.len() && a[4..4 + what.len()] == *what).unwrap();
    assert!(at(&["pacman-key", "--populate"]) < at(&["pacman", "-S"]), "the keyring before the download");
}

#[test]
fn nothing_to_download_leaves_pacman_as_the_image_has_it() {
    let live = Live::new();
    let mut f = live.fake();
    f.live_keyring = true;
    let p = plan_with(&[("browsers", r#"["vivaldi"]"#), ("default_browser", "\"vivaldi\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/var/lib/pacman/sync", live.target())).exists());
    assert!(!std::path::Path::new(&format!("{}/etc/pacman.d/gnupg", live.target())).exists());
    assert!(!f.out.iter().any(|l| l.contains("package lists")), "{:?}", f.out);
}

/// A program that fails (tests/fake) with these words on standard output and on standard error.
fn failing(argv: &[&str], stdout: &'static str, stderr: &'static str) -> (Vec<String>, &'static str, &'static str) {
    (argv.iter().map(|s| s.to_string()).collect(), stdout, stderr)
}

/// The warnings the person reads.
fn warnings(f: &fake::Fake) -> Vec<&str> {
    f.out.iter().filter(|l| l.starts_with("WARN ")).map(String::as_str).collect()
}

/// pacman 7.1.0 where no server's name can be looked up: a package's download, and the lists'.
const NO_HOST_PACKAGE: &str =
    "error: failed retrieving file 'firefox-1-1-any.pkg.tar.zst' from mirror.invalid : Could not resolve host: mirror.invalid
warning: fatal error from mirror.invalid, skipping for the remainder of this transaction
warning: failed to retrieve some files
error: failed to commit transaction (invalid url for server)
";
const NO_HOST_LIST: &str = "error: failed retrieving file 'core.db' from mirror.invalid : Could not resolve host: mirror.invalid
warning: fatal error from mirror.invalid, skipping for the remainder of this transaction
error: failed to synchronize all databases (invalid url for server)
";
const NOT_REACHED: &str = "WARN couldn't install firefox: couldn't reach the download server mirror.invalid. You can try again from Agora";

/// YGG-507: a browser that cannot be installed is one warning that says why, from pacman's last run (the `-Syu` fallback), or
/// that the reason is not known. A server that was not reached is named, with no word about the internet: pacman does not say
/// whether another one answered. Both runs' own last lines are in the install's log in the new system, and the install goes on
/// to its end.
#[test]
fn a_failed_pacman_says_why_and_the_log_has_its_words() {
    // the lists the medium has are older than the mirrors: another failure than the fallback's
    let gone = "error: failed retrieving file 'firefox-1-1-any.pkg.tar.zst' from mirror.invalid : The requested URL returned error: 404
warning: failed to retrieve some files
error: failed to commit transaction (failed to retrieve some files)
";
    for (stdout, stderr, why, logged) in [
        (
            "",
            "error: Partition / too full: 7938 blocks needed, 5117 blocks free\nerror: failed to commit transaction (not enough free disk space)\n",
            "there isn't enough free space on the disk",
            "error: Partition / too full: 7938 blocks needed, 5117 blocks free",
        ),
        (
            ":: File /var/cache/pacman/pkg/firefox-2-1-any.pkg.tar.zst is corrupted (invalid or corrupted package (PGP signature)).\n",
            "error: firefox: signature from \"Made Up <a@x.invalid>\" is invalid\nerror: failed to commit transaction (invalid or corrupted package (PGP signature))\n",
            "the signature check failed",
            "error: firefox: signature from \"Made Up <a@x.invalid>\" is invalid",
        ),
        (
            ":: nss-2-1 and nss-git-1-1 are in conflict\n",
            "error: unresolvable package conflicts detected\nerror: failed to prepare transaction (conflicting dependencies)\n",
            "some packages conflict with each other",
            ":: nss-2-1 and nss-git-1-1 are in conflict",
        ),
        (
            "",
            NO_HOST_LIST,
            "couldn't reach the download server mirror.invalid",
            "error: failed retrieving file 'core.db' from mirror.invalid : Could not resolve host: mirror.invalid",
        ),
        (
            "",
            "error: target not found: firefox\n",
            "pacman stopped with an error (see the installer's log)",
            "error: target not found: firefox",
        ),
    ] {
        let live = Live::new();
        let mut f = live.fake();
        f.installed = vec!["vivaldi".into()];
        f.fail_saying = vec![failing(&["pacman", "-S"], "", gone), failing(&["pacman", "-Syu"], stdout, stderr)];
        let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        assert_eq!(warnings(&f), [format!("WARN couldn't install firefox: {why}. You can try again from Agora")]);
        assert_eq!(plain(&f.out).last().unwrap(), "DONE");
        let log = live.read(install_system::install::LOG_FILE.trim_start_matches('/'));
        let said: Vec<&str> = log.lines().filter_map(|l| l.strip_prefix("SAID ")).collect();
        let first: Vec<String> = gone.lines().map(|l| format!("pacman -S: {l}")).collect();
        assert_eq!(said[0], "pacman -S failed (exit code 1)");
        assert_eq!(said[1..4], first);
        assert_eq!(said[4], "pacman -Syu failed (exit code 1)");
        assert!(said.contains(&format!("pacman -Syu: {logged}").as_str()), "{said:?}");
        let end = stderr.lines().last().unwrap();
        assert_eq!(*said.last().unwrap(), format!("pacman -Syu: {end}"));
    }
}

/// YGG-507: the same for an app from Flathub. When Flathub could not even be added, the install after it only says that the
/// remote is not there: the reason is what adding it said.
#[test]
fn a_failed_flatpak_says_why_and_the_log_has_its_words() {
    let add_failed = "error: Can't load uri https://dl.flathub.org/repo/flathub.flatpakrepo: While fetching https://dl.flathub.org/repo/flathub.flatpakrepo: [6] Could not resolve hostname\n\n";
    let no_key = "error: Unable to load summary from remote flathub: Signature made Tue Dec 22 13:09:46 2026 using EdDSA key ID 15C5983ADB60C162\nCan't check signature: public key not found\n";
    let full = "Error: Failed to install org.example.Platform: Not enough disk space to complete this operation\n";
    for (added, install, why) in [
        (Some(add_failed), "error: No remote refs found for ‘flathub’\n", "couldn't reach the download server dl.flathub.org"),
        (None, full, "there isn't enough free space on the disk"),
        (None, no_key, "the signature check failed"),
        // the remote was there already, and the internet came back between the two
        (Some(add_failed), full, "there isn't enough free space on the disk"),
        (None, "error: Nothing matches org.example.App in remote flathub\n", "flatpak stopped with an error (see the installer's log)"),
    ] {
        let live = Live::new();
        live.dir.write(
            "os/browsers.json",
            r#"{"browsers": [{"id": "firefox", "packages": ["firefox"], "desktop": ["firefox.desktop"]}, {"id": "app", "flatpak": "org.example.App", "desktop": ["org.example.App.desktop"]}]}"#,
        );
        let mut f = live.fake();
        f.installed = vec!["firefox".into()];
        f.fail_saying = vec![failing(&["flatpak", "install"], "", install)];
        f.fail_saying.extend(added.map(|said| failing(&["flatpak", "remote-add"], "", said)));
        let p = plan_with(&[("browsers", r#"["firefox", "app"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        assert_eq!(warnings(&f), [format!("WARN couldn't install org.example.App from Flathub: {why}. You can try again from Agora")]);
        assert_eq!(plain(&f.out).last().unwrap(), "DONE");
        let log = live.read(install_system::install::LOG_FILE.trim_start_matches('/'));
        let said: Vec<&str> = log.lines().filter_map(|l| l.strip_prefix("SAID ")).collect();
        let lines = |program: &str, stderr: &str| {
            let words = stderr.lines().filter(|l| !l.is_empty()).map(|l| format!("{program}: {l}"));
            std::iter::once(format!("{program} failed (exit code 1)")).chain(words).collect::<Vec<_>>()
        };
        let mut expected = added.map(|said| lines("flatpak remote-add", said)).unwrap_or_default();
        expected.extend(lines("flatpak install", install));
        assert_eq!(said, expected);
    }
}

/// No internet at all (every download fails): the install still finishes from the medium alone. A browser that is not on it is
/// left for Agora with a warning; device software that is not on it waits in the first-login list for the new user, who gets it
/// once online (Labyrinth's labyrinth-first-components, Yggdrasil's yggdrasil-device-offers). The `pacman -Syu` fallback failed,
/// so the medium's lists go again (YGG-494).
#[test]
fn no_internet_never_stops_the_install() {
    let live = Live::new();
    let conf = live.dir.path("share/integrations/example-installer.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, format!("{text}first_login = /var/lib/example/first-login.json\n")).unwrap();
    live.dir.write(
        "os/extras.json",
        r#"{"extras": [{"id": "monitor", "components": ["monitor"]}, {"id": "razer", "group": "Devices", "components": ["razer"], "chosen_if_usb": ["1532"]}]}"#,
    );
    live.dir.write(
        "os/components.json",
        r#"{"components": [{"id": "monitor", "packages": ["monitor-git"]}, {"id": "razer", "packages": ["openrazer-daemon"]}]}"#,
    );
    let mut f = live.fake();
    f.installed = vec!["vivaldi".into()];
    f.fail_saying = vec![failing(&["pacman", "-S"], "", NO_HOST_PACKAGE), failing(&["pacman", "-Syu"], "", NO_HOST_LIST)];
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", r#"["razer"]"#)]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
    assert_eq!(warnings(&f), [NOT_REACHED]);
    assert!(
        f.out.contains(
            &"INFO not included with the installer, installed when you first sign in (needs an internet connection): razer".to_string()
        ),
        "{:?}",
        f.out
    );
    assert_eq!(live.read("var/lib/example/first-login.json"), r#"{"user": "ada", "components": ["razer"]}"#);
    assert!(f.failed.iter().filter(|x| **x).count() >= 2, "the downloads were tried and failed");
    assert_eq!(sync_folder(&live), []);
    assert!(f.out.contains(&LISTS_REMOVED.to_string()), "{:?}", f.out);
}

/// What may never happen to the live system's mounts in one run: a bind of its /dev or /run/udev that is not made a slave in
/// the same call, or umount -R of the new system after such a bind without a successful `mount --make-rslave TARGET` first
/// (umount -R would carry over to the live system's /dev/pts, /dev/shm ... through a shared bind).
fn live_mounts_safe(f: &fake::Fake, target: &str) -> Result<(), String> {
    let (mut bound, mut slave) = (false, false);
    for ((argv, _), failed) in f.calls.iter().zip(&f.failed) {
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        if a[0] == "mount" && (a.contains(&"--rbind") || a.contains(&"--bind")) {
            if !a.contains(&"--make-rslave") {
                return Err(format!("a bind without --make-rslave: {a:?}"));
            }
            bound = true;
        }
        if a == ["mount", "--make-rslave", target] && !failed {
            slave = true;
        }
        if a.starts_with(&["umount", "-R"]) && bound && !slave {
            return Err(format!("umount -R after a bind of the live /dev, with no successful mount --make-rslave first: {a:?}"));
        }
    }
    Ok(())
}

#[test]
fn a_failure_anywhere_never_unmounts_the_live_dev() {
    let encrypted = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    let live = Live::new();
    let mut whole = live.fake();
    assert_eq!(live.run(&mut whole, &[], &encrypted), 0);
    live_mounts_safe(&whole, &live.target()).unwrap();
    let binds = whole.calls.iter().filter(|(a, _)| a[0] == "mount" && a.iter().any(|x| x == "--rbind" || x == "--bind")).count();
    assert_eq!(binds, 2, "/dev and /run/udev");
    assert!(
        !whole.calls.iter().any(|(a, _)| a.len() == 3 && a[..2] == ["mount", "--make-rslave"] && a[2] != live.target()),
        "no separate call"
    );
    // each call of the install fails in turn, with the cleanup's own `mount --make-rslave TARGET` working or failing too
    for (k, (call, _)) in whole.calls.iter().enumerate() {
        for slave_fails in [false, true] {
            let live = Live::new();
            let mut f = live.fake();
            f.fail_at = Some(k);
            if slave_fails {
                f.fail.push(vec!["mount".into(), "--make-rslave".into()]);
            }
            let code = live.run(&mut f, &[], &encrypted);
            live_mounts_safe(&f, &live.target())
                .unwrap_or_else(|e| panic!("call {k} failing ({call:?}), make-rslave failing {slave_fails}: {e}"));
            assert!(code == 1 || (code == 0 && plain(&f.out).last().unwrap() == "DONE"), "call {k}: {code} {:?}", f.out.last());
        }
    }
}

#[test]
fn left_mounted_rather_than_unmounted_unsafely() {
    // nothing is unmounted or closed then; the new system's mounts go when the install ends (its own mount namespace with
    // them), and what stays until a restart is an encryption it opened
    let encrypted = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    let open = "WARN the new system's encrypted disk (example-root) stays unlocked until your computer restarts".to_string();
    for (p, said) in [(plan().dumps(), vec!["DONE".to_string()]), (encrypted, vec![open, "DONE".to_string()])] {
        let live = Live::new();
        let mut f = live.fake();
        f.fail.push(vec!["mount".into(), "--make-rslave".into()]);
        assert_eq!(live.run(&mut f, &[], &p), 0);
        let out = plain(&f.out);
        let warns = out.iter().filter(|l| l.starts_with("WARN")).count();
        assert_eq!(out[out.len() - said.len()..], said, "{out:?}");
        assert_eq!(warns, said.len() - 1, "{out:?}");
        assert!(
            !f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"] || a[..2] == ["cryptsetup", "close"]),
            "nothing unmounted, nothing closed"
        );
    }
    // a failure before the live /dev is bound: nothing to make a slave
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["mkfs.btrfs".into()]);
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert!(!f.calls.iter().any(|(a, _)| a[..2] == ["mount", "--make-rslave"]));
}

/// YGG-468: every mount of the new system is made in a mount namespace of the program's own, taken after step 1's checks and
/// before anything on the disk changes, so no service of the live system, started before the install or during it, gets a
/// copy that keeps the new system mounted and its encryption open. The cleanup writes the new system's own file systems to
/// the disks first (sync -f), then unmounts and closes.
#[test]
fn the_install_mounts_in_a_namespace_of_its_own() {
    let encrypted = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    for (p, crypt) in [(plan().dumps(), false), (encrypted, true)] {
        let live = Live::new();
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, &[], &p), 0);
        let target = live.target();
        let taken = f.own_mounts_at.expect("a mount namespace of its own");
        let changes = |a: &[String]| matches!(a[0].as_str(), "wipefs" | "sfdisk" | "cryptsetup" | "mount") || a[0].starts_with("mkfs");
        let first = f.calls.iter().position(|(a, _)| changes(a)).unwrap();
        assert!(taken <= first, "taken only after {:?}", f.calls[first].0);
        let at = |want: &[&str]| f.calls.iter().rposition(|(a, _)| a.len() >= want.len() && a[..want.len()] == *want).unwrap();
        let sync = at(&["sync", "-f"]);
        assert_eq!(f.calls[sync].0[2..], [target.clone(), format!("{target}/boot/efi")], "its / and its EFI partition");
        assert!(f.calls.iter().rposition(|(a, _)| a[0] == "chroot").unwrap() < sync, "after the new system's last program");
        assert!(sync < at(&["mount", "--make-rslave", &target]));
        assert!(at(&["mount", "--make-rslave", &target]) < at(&["umount", "-R", &target]));
        assert!(!crypt || at(&["umount", "-R", &target]) < at(&["cryptsetup", "close"]));
        let out = plain(&f.out);
        assert_eq!(out.last().unwrap(), "DONE");
        assert!(!out.iter().any(|l| l.starts_with("WARN the new system")), "{out:?}");
    }
    // a manual plan beside Windows: an ext4 /, an xfs /home, Windows' EFI partition kept; each of its file systems once, / first
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows("/dev/vdz");
    let p = manual_plan(&[
        (
            "create",
            r#"[{"id": "r", "start": 322122547200, "size": 64424509440, "kind": "linux"},
                {"id": "h", "start": 386547056640, "size": 64424509440, "kind": "linux"}]"#,
        ),
        (
            "use",
            r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}, {"part": "new:r", "mount": "/", "format": "ext4"},
                {"part": "new:h", "mount": "/home", "format": "xfs"}]"#,
        ),
    ]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let target = live.target();
    let synced = f.program_calls("sync");
    assert_eq!(synced.len(), 1, "{synced:?}");
    assert_eq!(synced[0].0[..3], ["sync".to_string(), "-f".to_string(), target.clone()]);
    let mut rest = synced[0].0[3..].to_vec();
    rest.sort();
    assert_eq!(rest, [format!("{target}/boot/efi"), format!("{target}/home")]);
}

/// LAB-143: a FAT partition that is kept gets the file check before it is mounted, whatever the check says; one that was just
/// formatted gets none, and no other file system does.
#[test]
fn a_kept_fat_partition_is_checked_before_it_is_mounted() {
    for code in [0, 1] {
        let live = Live::new();
        let mut f = live.fake();
        f.disks[0] = Disk::windows("/dev/vdz");
        f.disks[0].parts[2].fstype = "ext4".into();
        if code == 1 {
            f.fail.push(vec!["fsck.fat".into()]);
            f.fail.push(vec!["timeout".into()]);
        }
        let p = manual_plan(&[(
            "use",
            r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}, {"part": "/dev/vdz3", "mount": "/home", "format": null},
                {"part": "new:r", "mount": "/", "format": "btrfs"}]"#,
        )]);
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        let on = |dev: &str| {
            let calls = f.calls.iter().map(|(a, _)| a).filter(|a| a.iter().any(|x| x == dev));
            calls.map(|a| a[0].as_str()).filter(|a| *a != "blkid").collect::<Vec<_>>()
        };
        assert_eq!(on("/dev/vdz1"), ["timeout", "fsck.fat", "mount"]);
        assert_eq!(on("/dev/vdz3"), ["mount"]);
        let fstab = live.read("etc/fstab");
        assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz1 /boot/efi vfat umask=0077 0 2\n"), "{fstab}");
        assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz3 /home ext4 noatime 0 2\n"), "{fstab}");
    }
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(f.program_calls("fsck.fat").is_empty() && f.program_calls("timeout").is_empty(), "made now");
}

/// YGG-721: where the file check of a kept FAT partition would not come to its end, the install stops in step 1, before anything on the
/// disk changes, and the check that repairs is not begun. `--preflight` says the same before the window asks its question.
#[test]
fn a_kept_fat_partition_whose_check_does_not_end_stops_before_the_disk_changes() {
    let live = Live::new();
    let keep = |format: &str| {
        let uses = format!(
            r#"[{{"part": "/dev/vdz1", "mount": "/boot/efi", "format": {format}}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}}]"#
        );
        manual_plan(&[("use", &uses)])
    };
    let damaged = || {
        let mut f = live.fake();
        f.disks[0] = Disk::windows("/dev/vdz");
        f.ends = vec![(["timeout", "60", "fsck.fat", "-n", "/dev/vdz1"].map(String::from).to_vec(), 124)];
        f
    };
    for args in [&[][..], &["--preflight"]] {
        let mut f = damaged();
        assert_eq!(live.run(&mut f, args, &keep("null")), 1, "{args:?}");
        let said = f.out.last().unwrap();
        assert!(said.contains("/dev/vdz1 didn't finish within a minute") && said.contains("Nothing has been changed"), "{said}");
        for program in ["fsck.fat", "mount", "sfdisk", "wipefs", "mkfs.btrfs", "mkfs.vfat"] {
            assert!(f.program_calls(program).iter().all(|(a, _)| a[..2] == ["sfdisk", "-J"]), "{args:?} {program}");
        }
    }
    // one that is formatted gets no check at all
    let mut f = damaged();
    assert_eq!(live.run(&mut f, &[], &keep("\"vfat\"")), 0, "{:?}", f.out);
}

/// YGG-468: without a mount namespace of its own the install stops at step 1, before anything on the disk changes.
#[test]
fn no_namespace_of_its_own_stops_before_the_disk_changes() {
    let live = Live::new();
    let mut f = live.fake();
    f.own_mounts_fail = true;
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    let out = plain(&f.out);
    assert!(out.last().unwrap().starts_with("ERROR couldn't create a separate mount namespace for the installation: "), "{out:?}");
    assert!(out.iter().all(|l| !l.starts_with("STEP 2")), "{out:?}");
    // only looked at the disks, then the clean-up every stop runs (nothing mounted, so nothing to sync)
    let changed = |a: &[String]| !matches!(a[0].as_str(), "lsblk" | "findmnt" | "umount") && a[..2] != ["cryptsetup", "close"];
    assert!(!f.calls.iter().any(|(a, _)| changed(a)), "{:?}", f.calls);
}

/// YGG-468: an encryption the install opened and could not close is said, after an install and after a stop; without
/// encryption nothing was opened, and the cleanup's close (which then finds nothing) says nothing. A sync that fails stops
/// nothing that follows it.
#[test]
fn an_encryption_left_open_is_said() {
    let encrypted = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    let open = "WARN the new system's encrypted disk (example-root) stays unlocked until your computer restarts".to_string();
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["cryptsetup".into(), "close".into()]);
    f.fail.push(vec!["sync".into()]);
    assert_eq!(live.run(&mut f, &[], &encrypted), 0);
    let out = plain(&f.out);
    assert_eq!(out[out.len() - 2..], [open.clone(), "DONE".to_string()]);
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"]), "unmounted after the failed sync");
    // a stop once the encryption was open
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["cryptsetup".into(), "close".into()]);
    f.fail.push(vec!["mkfs.btrfs".into()]);
    assert_eq!(live.run(&mut f, &[], &encrypted), 1);
    let out = plain(&f.out);
    assert!(out[out.len() - 2].starts_with("ERROR mkfs.btrfs"), "{out:?}");
    assert_eq!(out[out.len() - 1], open);
    // not encrypted
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["cryptsetup".into(), "close".into()]);
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0);
    let out = plain(&f.out);
    assert!(!out.iter().any(|l| l.starts_with("WARN") && l.contains("encryption")), "{out:?}");
    assert_eq!(out.last().unwrap(), "DONE");
}

const WIFI_PW: &str = "pw-WIFI-3";

/// The live session's saved networks in Live's scratch folder: two plain profiles (one only the live account may use), and a
/// link, a folder, a pipe and a file of another kind that must all stay behind.
fn live_networks(live: &Live) -> String {
    use std::os::unix::fs::PermissionsExt;
    let home = format!(
        "[connection]\nid=Home Net\ntype=wifi\npermissions=user:live:;\n\n[wifi]\nssid=Home Net\n\n[wifi-security]\nkey-mgmt=wpa-psk\npsk={WIFI_PW}\n"
    );
    live.dir.write("nm/system-connections/Home Net.nmconnection", &home);
    live.dir.write("nm/system-connections/Cafe.nmconnection", "[connection]\nid=Cafe\ntype=wifi\n\n[wifi]\nssid=Cafe\n");
    live.dir.write("nm/system-connections/notes.txt", "not a profile\n");
    live.dir.write("outside/Elsewhere.nmconnection", "[connection]\nid=Elsewhere\n");
    std::os::unix::fs::symlink(live.dir.path("outside/Elsewhere.nmconnection"), live.dir.path("nm/system-connections/Link.nmconnection"))
        .unwrap();
    std::fs::create_dir(live.dir.path("nm/system-connections/Folder.nmconnection")).unwrap();
    let fifo = std::ffi::CString::new(live.dir.path("nm/system-connections/Pipe.nmconnection")).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    std::fs::set_permissions(live.dir.path("nm/system-connections"), std::fs::Permissions::from_mode(0o700)).unwrap();
    home
}

#[test]
fn the_live_sessions_networks_are_carried_over() {
    use std::os::unix::fs::PermissionsExt;
    let live = Live::new();
    let home = live_networks(&live);
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(f.out.contains(&"INFO networks copied to the new system: 2".to_string()), "{:?}", f.out);
    assert!(f.out.contains(&"WARN 3 of the networks saved in the installer weren't copied because they aren't regular files".to_string()));
    for line in &f.out {
        assert!(!line.contains("Home Net") && !line.contains("Cafe") && !line.contains(WIFI_PW), "a network named: {line}");
    }
    let dir = format!("{}/etc/NetworkManager/system-connections", live.target());
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o7777, 0o700);
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["Cafe.nmconnection", "Home Net.nmconnection"], "plain .nmconnection files only");
    for n in &names {
        let m = std::fs::symlink_metadata(format!("{dir}/{n}")).unwrap();
        assert!(m.file_type().is_file());
        assert_eq!(m.permissions().mode() & 0o7777, 0o600, "{n}");
    }
    assert_eq!(live.read("etc/NetworkManager/system-connections/Home Net.nmconnection"), home.replace("user:live:", "user:ada:"));
    assert_eq!(
        live.read("etc/NetworkManager/system-connections/Cafe.nmconnection"),
        "[connection]\nid=Cafe\ntype=wifi\n\n[wifi]\nssid=Cafe\n"
    );
    // the password went from file to file: never into a program's arguments or standard input
    for (argv, stdin) in &f.calls {
        assert!(!argv.iter().any(|a| a.contains(WIFI_PW)) && !stdin.as_deref().unwrap_or("").contains(WIFI_PW), "{argv:?}");
    }
}

#[test]
fn no_saved_networks_nothing_to_do() {
    // no folder at all (a live system without NetworkManager), an empty one, and a link in its place: nothing said, nothing made
    for how in ["missing", "empty", "link"] {
        let live = Live::new();
        match how {
            "empty" => std::fs::create_dir_all(live.dir.path("nm/system-connections")).unwrap(),
            "link" => {
                live.dir.write("elsewhere/Home.nmconnection", "[connection]\nid=Home\n");
                std::fs::create_dir_all(live.dir.path("nm")).unwrap();
                std::os::unix::fs::symlink(live.dir.path("elsewhere"), live.dir.path("nm/system-connections")).unwrap();
            }
            _ => {}
        }
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{how}: {:?}", f.out);
        assert!(!f.out.iter().any(|l| l.contains("saved network")), "{how}: {:?}", f.out);
        assert!(!std::path::Path::new(&format!("{}/etc/NetworkManager", live.target())).exists(), "{how}");
    }
}

#[test]
fn a_link_in_the_new_system_is_not_written_through() {
    let live = Live::new();
    live_networks(&live);
    let mut f = live.fake();
    // the medium (made by the fake unsquashfs) with its saved-networks folder a link out of the new system
    live.dir.write("victim/keep", "");
    std::fs::create_dir_all(format!("{}/etc/NetworkManager", live.target())).unwrap();
    std::os::unix::fs::symlink(live.dir.path("victim"), format!("{}/etc/NetworkManager/system-connections", live.target())).unwrap();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(f.out.contains(&"WARN the new system's folder for saved networks is a link, so none were copied".to_string()));
    assert_eq!(std::fs::read_dir(live.dir.path("victim")).unwrap().count(), 1, "nothing written through the link");
}

#[test]
fn only_the_live_accounts_permission_changes_hands() {
    use install_system::install::network_for;
    let f = |t: &str| String::from_utf8(network_for(t.as_bytes(), "ada")).unwrap();
    assert_eq!(f("[connection]\npermissions=user:live:;\n"), "[connection]\npermissions=user:ada:;\n");
    assert_eq!(f("[connection]\npermissions=user:live;\n"), "[connection]\npermissions=user:ada;\n");
    assert_eq!(f("[connection]\npermissions=user:bob:;user:live:;\n"), "[connection]\npermissions=user:bob:;user:ada:;\n");
    assert_eq!(f("[connection]\r\npermissions = user:live\r\n"), "[connection]\r\npermissions = user:ada\r\n");
    // another account, a name that only starts with "live", another part of the file, other keys: as they were
    for same in [
        "[connection]\npermissions=user:bob:;\n",
        "[connection]\npermissions=user:livewire:;\n",
        "[connection]\npermissions=group:live:;\n",
        "[wifi]\npermissions=user:live:;\n",
        "[connection]\nid=user:live\nuuid=x\n",
        "permissions=user:live:;\n",
        "",
        "[connection]\n\n[vpn]\npermissions=user:live:;",
    ] {
        assert_eq!(f(same), same);
    }
    // bytes that are not UTF-8 (an SSID can be anything) stay as they were
    let odd = b"[connection]\nid=\xff\xfe\npermissions=user:live:;\n";
    assert_eq!(network_for(odd, "ada"), b"[connection]\nid=\xff\xfe\npermissions=user:ada:;\n");
}

/// The timing record (LAB-65): `/var/log/yggdrasil-install-timing.json` in the new system, the same as the TIMING line.
fn timing_of(live: &Live, f: &fake::Fake) -> install_system::pyjson::Py {
    let file = live.read("var/log/yggdrasil-install-timing.json");
    let line = f.out.iter().find_map(|l| l.strip_prefix("TIMING ")).expect("a TIMING line");
    assert_eq!(file.trim_end(), line);
    install_system::pyjson::loads(line, 20).unwrap()
}

#[test]
fn the_install_is_timed_from_its_start_to_done() {
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    // STEP n N ms text: the milliseconds since the program started, never going back; DONE ms at the end
    let mut last = 0;
    for l in f.out.iter().filter(|l| l.starts_with("STEP ")) {
        let ms: u64 = l.split(' ').nth(3).unwrap().parse().unwrap();
        assert!(ms >= last, "{l}");
        last = ms;
    }
    assert!(f.out[0].starts_with("STEP 1 10 0 "), "{}", f.out[0]);
    let done: u64 = f.out.last().unwrap().strip_prefix("DONE ").unwrap().parse().unwrap();
    assert!(done > last && done > fake::COPY_MS);
    let t = timing_of(&live, &f);
    let steps = t.at("steps").as_list().unwrap();
    assert_eq!(steps.len(), 10);
    assert_eq!(steps[4].at("name").as_str(), Some("Copying the system"));
    assert!(steps[4].at("ms").whole().unwrap() >= fake::COPY_MS as i128, "the copy took the made-up 15 s");
    let sum: i128 = steps.iter().map(|s| s.at("ms").whole().unwrap()).sum();
    assert_eq!(sum, t.at("total_ms").whole().unwrap(), "the steps add up to the whole");
    assert_eq!(t.at("waiting_ms").whole(), Some(0));
    assert_eq!(t.at("install_to_done_ms"), t.at("total_ms"), "a whole plan: its start is the Install click");
    assert!(done as i128 >= t.at("total_ms").whole().unwrap(), "DONE comes after the record (the unmount)");
    let parts: Vec<&str> = t.at("parts").as_list().unwrap().iter().map(|p| p.at("name").as_str().unwrap()).collect();
    assert!(parts.contains(&"start-up images (mkinitcpio)") && parts.contains(&"the system's last checks"), "{parts:?}");
    // step names and milliseconds only: nothing of the disk, the account, the computer's name or the OS
    let text = live.read("var/log/yggdrasil-install-timing.json");
    for word in ["/dev", "vdz", "ada", "Ada", "test-pc", "Lisbon", "en_US", "Example", "UUID", ACCOUNT_PW] {
        assert!(!text.contains(word), "{word} in {text}");
    }
    let keys = |p: &install_system::pyjson::Py| p.as_dict().unwrap().iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
    assert_eq!(keys(&t), ["steps", "parts", "waiting_ms", "install_to_done_ms", "total_ms"]);
    assert_eq!(keys(&steps[0]), ["step", "name", "ms"]);
}

/// With a two-part plan the program starts at the Disk page; the person then answers the later pages. The time from READY
/// to the rest of the plan (the Install click) is waiting, in no step, and the Install click to the end is timed on its own.
#[test]
fn a_two_part_plan_times_the_wait_and_the_install_click() {
    use std::io::Write;
    let live = Live::new();
    let mut f = live.fake();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    f.on_ready = Some(ready_tx);
    let clock = f.clock.clone();
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    let full = plan().dumps();
    let first = first_part(&full);
    let sender = std::thread::spawn(move || {
        window.write_all(format!("{first}\n").as_bytes()).unwrap();
        ready_rx.recv().unwrap();
        // the person spends 30 s on the later pages, then clicks Install
        clock.fetch_add(30_000, std::sync::atomic::Ordering::SeqCst);
        window.write_all(format!("{full}\n").as_bytes()).unwrap();
    });
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 0, "{:?}", f.out);
    sender.join().unwrap();
    let t = timing_of(&live, &f);
    assert_eq!(t.at("waiting_ms").whole(), Some(30_000));
    let total = t.at("total_ms").whole().unwrap();
    let steps = t.at("steps").as_list().unwrap();
    let sum: i128 = steps.iter().map(|s| s.at("ms").whole().unwrap()).sum();
    assert_eq!(sum + 30_000, total, "the wait is in no step");
    assert!(steps[6].at("ms").whole().unwrap() < 30_000, "not in step 7's time either");
    // from the Install click: steps 8 to 10 (and the check of the rest)
    let after: i128 = steps[7..].iter().map(|s| s.at("ms").whole().unwrap()).sum();
    let click = t.at("install_to_done_ms").whole().unwrap();
    assert!(click >= after && click < after + 100, "{click} {after}");
}

/// The package queries (LAB-66 step 4): one `pacman -Q a b c` for each question instead of one call per name, and never
/// `pacman -Q` alone (it would list every package).
fn queries(f: &fake::Fake) -> Vec<Vec<String>> {
    f.program_calls("pacman").iter().map(|(a, _)| a[4..].to_vec()).filter(|a| a[1] == "-Q").collect()
}

#[test]
fn one_package_query_for_many_names() {
    let live = Live::new();
    live.dir.write(
        "os/components.json",
        r#"{"components": [{"id": "monitor", "packages": ["monitor-git", "monitor-rules"]}, {"id": "mice", "packages": ["ratd"], "aur": ["ratd-gui"]}]}"#,
    );
    live.dir
        .write("os/extras.json", r#"{"extras": [{"id": "monitor", "components": ["monitor"]}, {"id": "mice", "components": ["mice"]}]}"#);
    let mut f = live.fake();
    f.installed.extend(["monitor-git", "monitor-rules", "ratd"].map(String::from));
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", r#"["mice"]"#)]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let q = queries(&f);
    assert_eq!(
        q,
        [
            vec!["pacman", "-Q", "vivaldi"],
            vec!["pacman", "-Q", "firefox"],
            vec!["pacman", "-Q", "monitor-git", "monitor-rules", "ratd", "ratd-gui"],
        ],
        "the browsers to remove, then (after the removal) the ones to install, then every optional part's packages"
    );
    // the same answers as one call per name gave
    assert!(f.out.contains(&"INFO removing browsers you didn't choose: vivaldi".to_string()));
    assert!(f.out.contains(&"INFO removing what you didn't choose: monitor-git, monitor-rules".to_string()), "{:?}", f.out);
    assert!(
        f.out.iter().any(|l| l.starts_with("INFO not included with the installer") && l.ends_with("mice")),
        "ratd-gui is missing: {:?}",
        f.out
    );
    // nothing to ask: no query at all
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0);
    assert!(queries(&f).is_empty(), "{:?}", queries(&f));
}

/// When removing a list at once fails, each round asks once which are still installed, then removes them one by one.
#[test]
fn a_removal_one_by_one_asks_once_a_round() {
    let live = Live::new();
    live.dir.write("os/components.json", r#"{"components": [{"id": "monitor", "packages": ["monitor-git", "monitor-rules"]}]}"#);
    let mut f = live.fake();
    f.installed.extend(["monitor-git", "monitor-rules"].map(String::from));
    f.fail.push(["pacman", "-Rns", "--noconfirm", "monitor-git", "monitor-rules"].map(String::from).to_vec());
    let p = plan_with(&[("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let q = queries(&f);
    assert_eq!(q.last().unwrap(), &["pacman", "-Q", "monitor-git", "monitor-rules"]);
    let removals: Vec<Vec<String>> = f.program_calls("pacman").iter().map(|(a, _)| a[4..].to_vec()).filter(|a| a[1] == "-Rns").collect();
    assert_eq!(removals.len(), 3, "together (failed), then each: {removals:?}");
    assert!(!f.installed.iter().any(|i| i.starts_with("monitor")));
}

/// A part not chosen never takes a package of the OS's base system (`base_packages`; Labyrinth's LAB-91, where a component
/// listed tools every install has): its own packages go, the base ones stay, and nothing more is asked of pacman for them.
#[test]
fn a_part_not_chosen_leaves_the_base_system() {
    let live = Live::new();
    let conf = live.dir.path("share/integrations/example-installer.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, format!("{text}base_packages = {}\n", live.dir.path("os/packages.base"))).unwrap();
    live.dir.write("os/packages.base", "# every install has these\nmonitor-rules\nbash\n");
    live.dir.write("os/components.json", r#"{"components": [{"id": "monitor", "packages": ["monitor-git", "monitor-rules"]}]}"#);
    let mut f = live.fake();
    f.installed.extend(["monitor-git", "monitor-rules"].map(String::from));
    let p = plan_with(&[("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert!(f.out.contains(&"INFO removing what you didn't choose: monitor-git".to_string()), "{:?}", f.out);
    let removals: Vec<Vec<String>> = f.program_calls("pacman").iter().map(|(a, _)| a[4..].to_vec()).filter(|a| a[1] == "-Rns").collect();
    assert_eq!(removals, [["pacman", "-Rns", "--noconfirm", "monitor-git"]]);
    assert!(f.installed.contains(&"monitor-rules".to_string()) && !f.installed.contains(&"monitor-git".to_string()));
}

/// An OS's own files, for the tests below (`an_os_s_...`), which an OS's own tests run on its real files (Labyrinth OS's
/// tests/test_install_system.py does): YGGDRASIL_INSTALL_OS_CONF, its installer integration file, and
/// YGGDRASIL_INSTALL_OS_ROOT, the root of its system image, where the lists that file names and the image's own files
/// (os-release, sysusers.d, mimeapps.list, the dock) are found. None without both, and then those tests pass at once.
struct OsFiles {
    conf: install_system::conf::Conf,
    root: String,
}

/// The lists an integration file names that the install program reads on the live system (in the image here); the first-login
/// list is written into the new system instead.
const OS_LISTS: [&str; 4] = ["browsers", "extras", "components", "base_packages"];

impl OsFiles {
    fn from_env() -> Option<OsFiles> {
        let (Some(conf), Some(root)) = (std::env::var("YGGDRASIL_INSTALL_OS_CONF").ok(), std::env::var("YGGDRASIL_INSTALL_OS_ROOT").ok())
        else {
            return None;
        };
        let text = std::fs::read_to_string(&conf).unwrap_or_else(|e| panic!("{conf}: {e}"));
        Some(OsFiles { conf: install_system::conf::parse_conf(&text), root })
    }

    /// A file of the image, by its absolute path there.
    fn file(&self, path: &str) -> String {
        format!("{}{path}", self.root)
    }

    /// The text of a file of the image; the test fails without it.
    fn read(&self, path: &str) -> String {
        let p = self.file(path);
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"))
    }

    /// The list the integration file names under `key`, in the image; the test fails when it names none.
    fn list(&self, key: &str) -> String {
        self.file(self.conf.get(key).unwrap_or_else(|| panic!("the integration file names no {key}")))
    }

    /// The integration file with its lists' paths in the image.
    fn rooted(&self) -> install_system::conf::Conf {
        let mut c = self.conf.clone();
        for k in OS_LISTS {
            if let Some(v) = self.conf.get(k) {
                c.set(k, &self.file(v));
            }
        }
        c
    }

    fn release(&self) -> install_system::conf::Conf {
        self.read("/etc/os-release");
        install_system::conf::os_release(&self.file("/etc/os-release"))
    }

    /// The OS's values as the install program takes them from its integration file and the image's os-release.
    fn configured(&self) -> install_system::conf::Os {
        install_system::conf::configure(&self.rooted(), &self.release(), None, None).unwrap()
    }

    /// The made-up computer with the OS's live system: its integration file (its lists in the image) and os-release, and on
    /// the medium its default applications, its dock and the clean-up and finishing programs it names; its groups exist; on
    /// systemd-boot its start-up presets name unified kernel images.
    fn live(&self) -> (Live, fake::Fake) {
        let live = Live::new();
        let conf: String = self.rooted().0.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        live.dir.write("share/integrations/example-installer.conf", &conf);
        live.dir.write("os-release", &self.read("/etc/os-release"));
        let mut f = live.fake();
        for path in ["/etc/xdg/mimeapps.list", "/etc/yggdrasil/dock"] {
            if let Ok(text) = std::fs::read_to_string(self.file(path)) {
                f.medium.retain(|(p, _)| p != &path[1..]);
                f.medium.push((path[1..].to_string(), text));
            }
        }
        for key in ["cleanup", "finish"] {
            if let Some(p) = self.conf.get(key).filter(|p| p.starts_with('/')) {
                f.medium.push((p[1..].to_string(), "#!/bin/sh\n".into()));
            }
        }
        let os = self.configured();
        for g in &os.groups {
            if !f.groups.contains(g) {
                f.groups.push(g.clone());
            }
        }
        // on systemd-boot the start-up presets the OS's clean-up writes, made up as in the other tests
        if os.boot_loader == install_system::conf::Loader::SystemdBoot {
            f.uki_presets(&os.id);
        }
        (live, f)
    }
}

/// check_plan on the made-up computer's plan with these values changed (JSON text for each), for the OS.
fn os_check(os: &install_system::conf::Os, zoneinfo: &str, changes: &[(&str, &str)]) -> Option<String> {
    let p = install_system::pyjson::loads(&plan_with(changes), 20).unwrap();
    let mut exists = |_: &str| false;
    install_system::plan::check_plan(&p, os, &mut install_system::plan::Ask { zoneinfo, account_exists: &mut exists })
}

/// A list of texts as JSON.
fn json_list(items: &[String]) -> String {
    install_system::pyjson::Py::List(items.iter().map(|i| install_system::pyjson::s(i)).collect()).dumps()
}

/// How many entries a list file has under `key`, whatever they are (the install program reads only those with an id).
fn listed(path: &str, key: &str) -> usize {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let data = install_system::pyjson::loads(&text, install_system::pyjson::OTHER_NESTING).unwrap_or_else(|_| panic!("{path} is not JSON"));
    data.at(key).as_list().unwrap_or_else(|| panic!("{path} has no {key} list")).len()
}

/// An OS's own lists (OsFiles): every optional part left off, with all of their packages and every package of the base list
/// installed, takes the parts' own packages and none of the base list (Labyrinth's LAB-92).
#[test]
fn an_os_s_own_lists_never_take_its_base_system() {
    let Some(os) = OsFiles::from_env() else {
        return;
    };
    let base: Vec<String> = os
        .read(os.conf.get("base_packages").expect("the integration file names no base_packages"))
        .lines()
        .map(|l| l.split('#').next().unwrap().trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let comps = install_system::catalog::components(Some(&os.list("components")));
    assert!(!comps.is_empty(), "{} has no components", os.list("components"));
    let parts: Vec<String> = comps.values().flat_map(install_system::catalog::component_packages).collect();
    let (live, mut f) = os.live();
    f.installed.extend(parts.iter().chain(&base).cloned());
    assert_eq!(live.run(&mut f, &[], &plan_with(&[("extras", "[]")])), 0, "{:?}", f.out);
    let removed: Vec<String> = f
        .calls
        .iter()
        .filter(|(a, _)| a[0] == "chroot" && a.get(4..7).is_some_and(|p| p == ["pacman", "-Rns", "--noconfirm"]))
        .flat_map(|(a, _)| a[7..].to_vec())
        .collect();
    assert!(!removed.is_empty(), "the parts left off are removed: {:?}", f.out);
    for b in &base {
        assert!(!removed.contains(b) && f.installed.contains(b), "{b} is in the base list: {removed:?}");
    }
}

/// An OS's settings make its install (OsFiles): its name, system image, target and encrypted system's name follow its
/// integration file and os-release (docs/INSTALLER.md); its reserved accounts and the live medium's own account (the person's
/// account its sysusers.d makes, whose saved networks the install hands to the new account) are refused for the new account;
/// and an install on the made-up computer starts the kernel with its options and gives the new account its groups: an
/// encrypted one, which on GRUB names the boot menu after it and opens the disk under that name, and on systemd-boot puts its
/// options first on the line every start-up image carries, with / by that name, and the disk in /etc/crypttab under it.
#[test]
fn an_os_s_settings_make_its_install() {
    let Some(files) = OsFiles::from_env() else {
        return;
    };
    let os = files.configured();
    let release = files.release();
    let id = release.text("ID");
    assert!(!id.is_empty() && os.id == id, "os-release's ID is used as it is: {id:?} became {:?}", os.id);
    if let Some(name) = files.conf.get("name") {
        assert_eq!(os.name, name, "the name is used as it is");
    }
    let image = files.conf.get("medium").map_or_else(|| format!("/run/archiso/bootmnt/{id}/x86_64/airootfs.sfs"), str::to_string);
    assert_eq!(os.sfs, image, "the system image: the one the OS names, else archiso's place for its ID");
    assert_eq!((os.target.clone(), os.mapper.clone()), (format!("/mnt/{id}-install"), format!("{id}-root")));
    let words = |k: &str| files.conf.text(k).split_whitespace().map(str::to_string).collect::<Vec<_>>();
    if !words("groups").is_empty() {
        assert_eq!(os.groups, words("groups"));
    }
    if !words("kernel_options").is_empty() {
        assert_eq!(os.kernel_options, words("kernel_options"));
    }
    // the live medium's own account: the person's account (uid 1000 or more) its sysusers.d makes
    let mut accounts = vec![];
    let dir = files.file("/etc/sysusers.d");
    for e in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{dir}: {e}")) {
        let p = e.unwrap().path();
        if p.extension().and_then(|x| x.to_str()) != Some("conf") {
            continue;
        }
        for l in std::fs::read_to_string(&p).unwrap().lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            let uid = w.get(2).and_then(|u| u.split(':').next()).and_then(|u| u.parse::<u32>().ok());
            if w.first() == Some(&"u") && uid.is_some_and(|u| u >= 1000) {
                accounts.push(w[1].to_string());
            }
        }
    }
    assert_eq!(accounts, [install_system::plan::LIVE_USER], "the live account the install knows");
    let live = Live::new();
    for login in words("reserved_logins").iter().map(String::as_str).chain([install_system::plan::LIVE_USER]) {
        let user = format!(r#"{{"name": "Ada Example", "login": "{login}", "password": "{ACCOUNT_PW}"}}"#);
        assert_eq!(
            os_check(&os, &live.host.zoneinfo, &[("user", &user)]).as_deref(),
            Some("that account name is taken by the system"),
            "{login}"
        );
    }
    let (live, mut f) = files.live();
    match os.boot_loader {
        install_system::conf::Loader::Grub => {
            let p = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
            assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
            let grub = live.read("etc/default/grub");
            assert!(grub.lines().any(|l| l == format!("GRUB_DISTRIBUTOR={}", os.name)), "{grub}");
            let cmdline = grub.lines().find_map(|l| l.strip_prefix("GRUB_CMDLINE_LINUX_DEFAULT=")).unwrap_or_else(|| panic!("{grub}"));
            let cmdline = cmdline.trim_matches('\'');
            assert!(cmdline.starts_with(&(os.kernel_options.join(" ") + " ")), "{cmdline}");
            assert!(cmdline.split(' ').any(|w| w == format!("root=/dev/mapper/{}", os.mapper)), "{cmdline}");
            let cryptsetup = f.program_calls("cryptsetup");
            assert!(cryptsetup.iter().any(|(a, _)| a[1] == "open" && a.last() == Some(&os.mapper)), "{cryptsetup:?}");
        }
        // systemd-boot (YGG-443, YGG-454): encrypted, opened with the password alone
        install_system::conf::Loader::SystemdBoot => {
            assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 0, "{:?}", f.out);
            let cmdline = live.read("etc/kernel/cmdline");
            assert!(cmdline.starts_with(&(os.kernel_options.join(" ") + " ")), "{cmdline}");
            assert!(cmdline.split(' ').any(|w| w == format!("root=/dev/mapper/{}", os.mapper)), "{cmdline}");
            assert!(cmdline.ends_with(" rw\n"), "{cmdline}");
            let crypttab = live.read("etc/crypttab");
            assert!(
                crypttab.lines().any(|l| l.starts_with(&format!("{} UUID=", os.mapper)) && l.ends_with(" none x-initrd.attach")),
                "{crypttab}"
            );
            assert_eq!(live.read("boot/loader/loader.conf"), format!("timeout 2\neditor no\ndefault {}-*.efi\n", os.id));
        }
    }
    let useradd = &f.program_calls("useradd")[0].0;
    let groups = useradd.iter().position(|a| a == "-G").map(|i| useradd[i + 1].clone());
    assert_eq!(groups, Some(os.groups.join(",")), "{useradd:?}");
}

/// An OS's browsers (OsFiles): every entry of its list is read, with packages or a Flathub app and a launcher; choosing some
/// removes the others' packages and installs their own; the plan names only browsers on the list, the default among those
/// chosen; and an install on the made-up computer with each one chosen makes it open web links (the OS's mimeapps.list, the
/// rest of it as it was) and puts it in the dock in place of the browser pinned there.
#[test]
fn an_os_s_browsers_are_offered_and_chosen_as_listed() {
    use install_system::catalog::{browser_plan, entries, id, texts, BROWSER_MIME};
    let Some(files) = OsFiles::from_env() else {
        return;
    };
    let file = files.list("browsers");
    let cat = entries(Some(&file), "browsers");
    assert!(!cat.is_empty(), "{file} offers no browser");
    assert_eq!(cat.len(), listed(&file, "browsers"), "every entry has an id the install program reads");
    let ids: Vec<String> = cat.iter().map(id).collect();
    assert!(ids.iter().all(|i| ids.iter().filter(|j| *j == i).count() == 1), "{ids:?}");
    let packages = |b: &install_system::pyjson::Py| texts(b.at("packages"));
    let flatpak = |b: &install_system::pyjson::Py| b.at("flatpak").as_str().filter(|f| !f.is_empty()).map(str::to_string);
    let desktops = |b: &install_system::pyjson::Py| texts(b.at("desktop"));
    let every: Vec<String> = cat.iter().flat_map(packages).collect();
    for b in &cat {
        assert!(!packages(b).is_empty() || flatpak(b).is_some(), "{}: packages or a Flathub app", id(b));
        assert!(!desktops(b).is_empty() && desktops(b).iter().all(|d| d.ends_with(".desktop")), "{}: its launchers", id(b));
        let p = browser_plan(&cat, &[id(b)]);
        let own = packages(b);
        assert_eq!((&p.install, &p.flatpaks), (&own, &flatpak(b).into_iter().collect::<Vec<_>>()), "{}", id(b));
        let others: Vec<String> = cat.iter().filter(|o| id(o) != id(b)).flat_map(packages).filter(|x| !own.contains(x)).collect();
        assert_eq!(p.remove, others, "{}: the others' packages go", id(b));
    }
    let none = browser_plan(&cat, &[]);
    assert!(none.install.is_empty() && none.flatpaks.is_empty() && none.remove == every);
    assert!(browser_plan(&cat, &ids).remove.is_empty());
    // the plan
    let os = files.configured();
    let scratch = Live::new();
    let check = |changes: &[(&str, &str)]| os_check(&os, &scratch.host.zoneinfo, changes);
    assert_eq!(check(&[]), None, "no browsers: the medium's stay");
    assert_eq!(check(&[("browsers", "[]")]), None);
    assert_eq!(check(&[("browsers", &json_list(&ids)), ("default_browser", &format!("\"{}\"", ids[ids.len() - 1]))]), None);
    for i in &ids {
        assert_eq!(check(&[("browsers", &json_list(std::slice::from_ref(i))), ("default_browser", &format!("\"{i}\""))]), None, "{i}");
        assert_eq!(check(&[("browsers", &format!("\"{i}\""))]).as_deref(), Some("unknown browser chosen"), "{i} as text");
    }
    let unknown = format!("{}-not-offered", ids.join("-"));
    assert_eq!(check(&[("browsers", &json_list(&[unknown]))]).as_deref(), Some("unknown browser chosen"));
    if ids.len() > 1 {
        let (a, b) = (&ids[0], &ids[1]);
        assert_eq!(
            check(&[("browsers", &json_list(std::slice::from_ref(a))), ("default_browser", &format!("\"{b}\""))]).as_deref(),
            Some("the default browser must be one of those chosen")
        );
    }
    // each one chosen on the made-up computer, every browser's launchers there once installed
    let pinned_ids: std::collections::HashSet<String> =
        cat.iter().flat_map(desktops).map(|d| d.trim_end_matches(".desktop").to_string()).collect();
    let mime_line =
        |l: &str| l.contains('=') && !l.trim_start().starts_with('#') && BROWSER_MIME.contains(&l.split('=').next().unwrap().trim());
    let pin_line = |l: &str| !l.trim_start().starts_with('#') && pinned_ids.contains(l.trim());
    let without = |text: &str, line: &dyn Fn(&str) -> bool| text.lines().filter(|l| !line(l)).map(str::to_string).collect::<Vec<_>>();
    let os_mime = std::fs::read_to_string(files.file("/etc/xdg/mimeapps.list")).ok();
    let os_dock = std::fs::read_to_string(files.file("/etc/yggdrasil/dock")).ok();
    for b in &cat {
        let (live, mut f) = files.live();
        for d in cat.iter().flat_map(desktops) {
            f.medium.push((format!("usr/share/applications/{d}"), "[Desktop Entry]\n".into()));
        }
        let p = plan_with(&[("browsers", &json_list(&[id(b)])), ("default_browser", &format!("\"{}\"", id(b)))]);
        assert_eq!(live.run(&mut f, &[], &p), 0, "{}: {:?}", id(b), f.out);
        let desktop = desktops(b)[0].clone();
        assert!(f.out.contains(&format!("INFO default browser: {desktop}")), "{}: {:?}", id(b), f.out);
        let mime = live.read("etc/xdg/mimeapps.list");
        for k in BROWSER_MIME {
            assert!(mime.lines().any(|l| l == format!("{k}={desktop}")), "{k}: {mime}");
        }
        assert!(mime.lines().filter(|l| mime_line(l)).all(|l| l.ends_with(&format!("={desktop}"))), "{mime}");
        if let Some(os_mime) = &os_mime {
            assert_eq!(without(&mime, &mime_line), without(os_mime, &mime_line), "the rest of mimeapps.list as it was");
        }
        if let Some(os_dock) = &os_dock {
            let dock = live.read("etc/yggdrasil/dock");
            assert_eq!(without(&dock, &pin_line), without(os_dock, &pin_line), "the rest of the dock as it was");
            let own = desktop.trim_end_matches(".desktop");
            match os_dock.lines().position(&pin_line) {
                Some(at) => {
                    assert_eq!(dock.lines().filter(|l| pin_line(l)).collect::<Vec<_>>(), [own], "{dock}");
                    assert_eq!(dock.lines().nth(at), Some(own), "in the place of the browser pinned there: {dock}");
                }
                None => assert!(!dock.lines().any(&pin_line), "{dock}"),
            }
        }
    }
}

/// An OS's optional parts (OsFiles): every entry of its lists is read, each part names components that are on the list and
/// install something; a part chosen is kept when the medium has it and left for the first login when it does not; a part not
/// chosen takes its packages along, never one a chosen part needs or the base system has; the plan names only parts on the
/// list; and an install on the made-up computer with every part chosen and none on the medium writes the first-login list, with
/// the parts that need Secure Boot or encryption only where the new system gets it.
#[test]
fn an_os_s_optional_parts_are_offered_and_planned_as_listed() {
    use install_system::catalog::{base_packages, component_packages, components, entries, extras_plan, id, needs, texts};
    use install_system::pyjson::Py;
    use std::collections::HashSet;
    use yggdrasil_conf::needs::Need;
    let Some(files) = OsFiles::from_env() else {
        return;
    };
    let (file, comps_file) = (files.list("extras"), files.list("components"));
    let cat = entries(Some(&file), "extras");
    let comps = components(Some(&comps_file));
    assert!(!cat.is_empty(), "{file} offers no part");
    assert_eq!(cat.len(), listed(&file, "extras"), "every part has an id the install program reads");
    assert_eq!(comps.len(), listed(&comps_file, "components"), "every component has an id of its own the install program reads");
    let ids: Vec<String> = cat.iter().map(id).collect();
    assert!(ids.iter().all(|i| ids.iter().filter(|j| *j == i).count() == 1), "{ids:?}");
    for e in &cat {
        let cs = texts(e.at("components"));
        assert!(!cs.is_empty(), "{}: names its components", id(e));
        for c in &cs {
            let comp = comps.get(c).unwrap_or_else(|| panic!("{}: {c} is not on {comps_file}", id(e)));
            assert!(!component_packages(comp).is_empty(), "{c}: installs something");
        }
    }
    let base = base_packages(files.conf.get("base_packages").map(|p| files.file(p)).as_deref());
    let parts = |chosen: &[String]| {
        let mut out: Vec<String> = vec![];
        for e in cat.iter().filter(|e| chosen.contains(&id(e))) {
            for c in texts(e.at("components")) {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
        out
    };
    let packages = |cids: &[String]| cids.iter().flat_map(|c| component_packages(comps.get(c).unwrap())).collect::<HashSet<_>>();
    let set = |v: &[String]| v.iter().cloned().collect::<HashSet<_>>();
    let medium: HashSet<String> = packages(&parts(&ids));
    for e in &ids {
        let alone = std::slice::from_ref(e);
        let others: Vec<String> = ids.iter().filter(|i| *i != e).cloned().collect();
        let p = extras_plan(&cat, alone, &comps, &HashSet::new(), &base);
        assert_eq!((p.remove, p.keep, p.queue), (vec![], vec![], parts(alone)), "{e}: not on the medium, left for the first login");
        let p = extras_plan(&cat, alone, &comps, &medium, &base);
        assert_eq!((set(&p.keep), p.queue), (set(&parts(alone)), vec![]), "{e}: on the medium, kept");
        let gone: HashSet<String> = &(&packages(&parts(&others)) - &packages(&parts(alone))) - &base;
        assert_eq!(set(&p.remove), gone, "{e} alone: the others' packages go, never one it needs or the base system has");
        let p = extras_plan(&cat, &others, &comps, &medium, &base);
        let gone: HashSet<String> = &(&packages(&parts(alone)) - &packages(&parts(&others))) - &base;
        assert_eq!(set(&p.remove), gone, "{e} left off: its packages go, never one a chosen part needs or the base system has");
    }
    let p = extras_plan(&cat, &ids, &comps, &medium, &base);
    assert_eq!((p.remove, set(&p.keep), p.queue), (vec![], set(&parts(&ids)), vec![]));
    assert_eq!(set(&extras_plan(&cat, &[], &comps, &medium, &base).remove), &medium - &base);
    // the plan
    let os = files.configured();
    let scratch = Live::new();
    let check = |changes: &[(&str, &str)]| os_check(&os, &scratch.host.zoneinfo, changes);
    assert_eq!(check(&[("extras", "[]")]), None);
    assert_eq!(check(&[("extras", &json_list(&ids))]), None);
    for e in &ids {
        assert_eq!(check(&[("extras", &json_list(std::slice::from_ref(e)))]), None, "{e}");
        assert_eq!(check(&[("extras", &format!("\"{e}\""))]).as_deref(), Some("unknown optional part chosen"), "{e} as text");
    }
    let unknown = format!("{}-not-offered", ids.join("-"));
    assert_eq!(check(&[("extras", &json_list(&[unknown]))]).as_deref(), Some("unknown optional part chosen"));
    // every part chosen, none of it on the medium: all of it at the first login, but what needs something the new system does not
    // get, which the install says. Once with nothing a part may need, once encrypted on a computer ready for Secure Boot.
    for ready in [false, true] {
        let (live, mut f) = files.live();
        f.installed.retain(|p| !medium.contains(p));
        let mut p = plan_with(&[("extras", &json_list(&ids))]);
        if ready {
            let setup_mode = format!("firmware/efi/efivars/SetupMode-{}", yggdrasil_conf::secure_boot::GLOBAL);
            std::fs::write(live.dir.path(&setup_mode), [6, 0, 0, 0, 1]).unwrap();
            f.medium.push(("usr/bin/sbctl".into(), "#!/bin/sh\n".into()));
            p = encrypted(&p);
        }
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        let met = |need: &Need| ready && (*need == Need::Encryption || os.secure_boot);
        let (of_use, useless): (Vec<&Py>, Vec<&Py>) =
            cat.iter().partition(|e| needs(e).unwrap_or_else(|| panic!("{}: needs something not known here", id(e))).iter().all(met));
        let warned: Vec<&String> = f.out.iter().filter(|l| l.contains(" wasn't installed. It needs ")).collect();
        assert_eq!(warned.len(), useless.len(), "{warned:?}");
        for (said, e) in warned.iter().zip(&useless) {
            let name = e.at("name").as_str().map_or_else(|| id(e), str::to_string);
            assert!(said.starts_with(&format!("WARN {name} wasn't installed. It needs ")), "{said}");
        }
        let queue = parts(&of_use.into_iter().map(id).collect::<Vec<_>>());
        match files.conf.get("first_login") {
            Some(list) => {
                let written = install_system::pyjson::loads(&live.read(&list[1..]), 20).unwrap();
                assert_eq!(written.at("user").as_str(), Some("ada"));
                assert_eq!(texts(written.at("components")), queue, "{list}, ready for Secure Boot and encrypted: {ready}");
                assert!(
                    f.program_calls("chown").iter().any(|(a, _)| a.ends_with(&["ada".to_string(), list.to_string()])),
                    "the new account's"
                );
            }
            None => {
                assert!(f.out.iter().any(|l| l.starts_with("INFO not included with the installer, available in Agora: ")), "{:?}", f.out)
            }
        }
    }
}

/// Every kernel's start-up image at the same time (LAB-66 step 5): one `mkinitcpio -p PRESET` per preset, side by side, each
/// exit code checked, the images root's alone afterwards.
#[test]
fn the_start_up_images_are_built_together() {
    use std::os::unix::fs::PermissionsExt;
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let jobs: Vec<Vec<String>> = f.together[0].iter().map(|job| job.iter().map(|a| a[4..].join(" ")).collect()).collect();
    assert_eq!(jobs[..2], [vec!["mkinitcpio -p linux"], vec!["mkinitcpio -p linux-lts"]], "one job per image, side by side");
    assert!(!f.program_calls("mkinitcpio").iter().any(|(a, _)| a.contains(&"-P".to_string())), "no mkinitcpio -P");
    for img in ["initramfs-linux.img", "initramfs-linux-lts.img"] {
        let mode = std::fs::metadata(format!("{}/boot/{img}", live.target())).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{img}");
    }
    // no preset to name (another system): mkinitcpio -P as before
    let live = Live::new();
    let mut f = live.fake();
    f.medium.retain(|(path, _)| !path.starts_with("etc/mkinitcpio.d/"));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(
        f.together[0][0],
        [["chroot", &live.target(), "/usr/bin/env", fake::INSIDE_PATH, "mkinitcpio", "-P"].map(String::from).to_vec()]
    );
}

/// One image that cannot be built stops the install, after every build has ended; nothing of step 8 or later runs.
#[test]
fn a_failed_image_build_stops_the_install() {
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(["mkinitcpio", "-p", "linux"].map(String::from).to_vec());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR mkinitcpio -p linux failed: failed (made up)");
    assert_eq!(f.program_calls("mkinitcpio").len(), 2, "the other build still ran to its end");
    for later in ["useradd", "grub-mkconfig"] {
        assert!(f.program_calls(later).is_empty(), "{later}");
    }
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"]), "unmounted");
}

/// LAB-66 step 6: while the OS's clean-up runs (Labyrinth removes the drivers this computer does not need there), the start-up
/// image's pacman hook is masked in the new system's /run; the mask is gone before the images are built and before any
/// later pacman; the kernels in /boot follow their packages before the images are built.
#[test]
fn the_image_hook_is_masked_only_while_the_cleanup_runs() {
    let live = Live::new();
    let mut f = live.fake();
    let hook = "run/yggdrasil-install/hooks/90-mkinitcpio-install.hook";
    for prog in ["/usr/local/bin/example-install-cleanup", "mkinitcpio", "pacman", "/usr/local/bin/example-install-finish"] {
        f.watch.push((prog.into(), hook.into()));
    }
    f.watch.push(("mkinitcpio".into(), "boot/vmlinuz-linux".into()));
    // the clean-up updated the kernel package while the hook was masked: /boot still has the old one
    f.medium.retain(|(p, _)| p != "boot/vmlinuz-linux");
    f.medium.push(("boot/vmlinuz-linux".into(), "the old kernel\n".into()));
    f.installed.push("monitor-git".into());
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let seen = |prog: &str, what: Option<&str>| f.seen.iter().filter(|(p, s)| p == prog && s.as_deref() == what).count();
    assert_eq!(seen("/usr/local/bin/example-install-cleanup", Some("/dev/null")), 1, "{:?}", f.seen);
    assert_eq!(seen("mkinitcpio", Some("/dev/null")), 0, "{:?}", f.seen);
    assert_eq!(seen("pacman", Some("/dev/null")), 0, "step 8's pacman keeps the hook: {:?}", f.seen);
    assert_eq!(seen("/usr/local/bin/example-install-finish", None), 1, "{:?}", f.seen);
    assert_eq!(seen("mkinitcpio", Some("the kernel\n")), 2, "both builds saw the package's kernel: {:?}", f.seen);
    assert_eq!(live.read("boot/vmlinuz-linux"), "the kernel\n");
    assert!(f.out.contains(&"INFO the kernel copy /boot/vmlinuz-linux follows its package".to_string()), "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/run/yggdrasil-install", live.target())).join("hooks").exists());
    // a kernel already in place is left alone, and one with an odd package base is passed over
    let live = Live::new();
    let mut f = live.fake();
    f.medium.push(("usr/lib/modules/6.99-2-odd/pkgbase".into(), "../x\n".into()));
    f.medium.push(("usr/lib/modules/6.99-2-odd/vmlinuz".into(), "odd\n".into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(!f.out.iter().any(|l| l.contains("follows its package")), "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/boot/vmlinuz-../x", live.target())).exists());
}

/// The clean-up's WARNING lines are notes, as the finishing program's are; a failing clean-up still stops the install, and
/// its mask goes with it.
#[test]
fn the_cleanup_warns_or_stops() {
    let live = Live::new();
    let mut f = live.fake();
    f.answers.push((
        vec!["/usr/local/bin/example-install-cleanup".into()],
        "example-install-cleanup: restored kernels\nexample-install-cleanup: WARNING: hardware setup did not finish\n".into(),
    ));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(f.out.contains(&"WARN hardware setup did not finish".to_string()), "{:?}", f.out);
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["/usr/local/bin/example-install-cleanup".into()]);
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR /usr/local/bin/example-install-cleanup failed: failed (made up)");
    assert!(!std::path::Path::new(&format!("{}/run/yggdrasil-install/hooks", live.target())).exists());
    assert!(f.program_calls("mkinitcpio").is_empty());
}

/// LAB-66 step 8: no fixed wait after the partition table changes; the partitions about to be used are looked for (every
/// 50 ms, 10 s at most), and one that never appears stops the install before anything is formatted.
#[test]
fn the_partitions_are_looked_for_not_waited_for() {
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(f.polled, ["/dev/vdz1", "/dev/vdz2"]);
    assert_eq!(f.slept_ms, 0, "no sleep when the nodes are there");
    let settle = f.calls.iter().position(|(a, _)| a[..2] == ["udevadm", "settle"]).unwrap();
    assert_eq!(f.calls[settle + 1].0[0], "mkfs.vfat", "formatting right after udev is done");
    // beside Windows: the new partition once made, then every partition the plan uses (its EFI partition is kept)
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows("/dev/vdz");
    assert_eq!(live.run(&mut f, &[], &manual_plan(&[])), 0, "{:?}", f.out);
    assert_eq!(f.polled, ["/dev/vdz4", "/dev/vdz1", "/dev/vdz4"]);
    // a partition that never appears
    let live = Live::new();
    let mut f = live.fake();
    f.missing_nodes.push("/dev/vdz2".into());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR partition /dev/vdz2 didn't show up (its device wasn't created within 10 seconds)");
    assert!((10_000..10_100).contains(&f.slept_ms), "looked for every 50 ms for 10 s: {}", f.slept_ms);
    assert!(f.calls.iter().all(|(a, _)| !a[0].starts_with("mkfs")), "nothing formatted");
}

/// LAB-66 step 8: the chosen language is built only when the image does not have it, and then only that one.
#[test]
fn only_a_missing_language_is_built() {
    let inside = |f: &fake::Fake, prog: &str| f.program_calls(prog).iter().map(|(a, _)| a[4..].join(" ")).collect::<Vec<_>>();
    // the image's own (en_US.UTF-8, built when the image was made): nothing to build
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(inside(&f, "localedef"), ["localedef --list-archive"]);
    assert!(f.program_calls("locale-gen").is_empty());
    assert_eq!(live.read("etc/locale.gen"), "en_US.UTF-8 UTF-8\n#de_DE.UTF-8 UTF-8\n", "still listed for glibc's updates");
    // another language: that one alone, as locale-gen would build it
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan_with(&[("locale", "\"de_DE.UTF-8\"")])), 0, "{:?}", f.out);
    assert_eq!(
        inside(&f, "localedef"),
        ["localedef --list-archive", "localedef -i de_DE -c -f UTF-8 -A /usr/share/locale/locale.alias de_DE.UTF-8"]
    );
    assert!(f.program_calls("locale-gen").is_empty());
    assert_eq!(live.read("etc/locale.gen"), "#en_US.UTF-8 UTF-8\nde_DE.UTF-8 UTF-8\n");
    assert_eq!(live.read("etc/locale.conf"), "LANG=de_DE.UTF-8\n");
}

/// LAB-66 step 9: GRUB goes onto the EFI partition while the images build (its two calls one after the other: they share
/// /boot/grub/x86_64-efi), after GRUB's settings are written (grub-install reads GRUB_ENABLE_CRYPTODISK); the menu waits
/// for both. No --modules on an encrypted install: grub-install builds luks2 into the image, and luks2 brings argon2 for
/// the password slot (LAB-68).
#[test]
fn grub_is_installed_while_the_images_build() {
    let live = Live::new();
    let mut f = live.fake();
    f.watch.push(("grub-install".into(), "etc/default/grub".into()));
    let p = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let jobs: Vec<Vec<String>> = f.together[0].iter().map(|job| job.iter().map(|a| a[4..].join(" ")).collect()).collect();
    assert_eq!(
        jobs,
        [
            vec!["mkinitcpio -p linux".to_string()],
            vec!["mkinitcpio -p linux-lts".to_string()],
            vec![
                "grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=Example --recheck --no-nvram".to_string(),
                "grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable".to_string()
            ],
        ]
    );
    assert!(f.seen.iter().all(|(_, s)| s.as_deref().is_some_and(|g| g.contains("GRUB_ENABLE_CRYPTODISK=y\n"))), "{:?}", f.seen);
    let out = plain(&f.out);
    let step = |n: &str| f.calls.iter().position(|(a, _)| a.get(4).map(String::as_str) == Some(n)).unwrap();
    let last_grub = f.calls.iter().rposition(|(a, _)| a.get(4).map(String::as_str) == Some("grub-install")).unwrap();
    assert!(last_grub < step("useradd") && step("useradd") < step("grub-mkconfig"), "GRUB in step 7, the menu in step 9");
    assert!(out.iter().position(|l| l == "STEP 7 10 Creating the startup image") < out.iter().position(|l| l.starts_with("STEP 8")));
    let t = timing_of(&live, &f);
    let parts: Vec<&str> = t.at("parts").as_list().unwrap().iter().map(|p| p.at("name").as_str().unwrap()).collect();
    for part in ["start-up images and boot loader, together", "start-up images (mkinitcpio)", "boot loader (grub-install)"] {
        assert!(parts.contains(&part), "{part}: {parts:?}");
    }
}

/// GRUB that cannot be installed stops the install once the images are built (its fallback copy is not tried); a fallback copy
/// that fails is no reason to stop.
#[test]
fn a_failed_grub_install_stops_but_its_fallback_never_does() {
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(["grub-install", "--target=x86_64-efi", "--efi-directory=/boot/efi", "--bootloader-id=Example"].map(String::from).to_vec());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR grub-install --target=x86_64-efi --efi-directory=/boot/efi failed: failed (made up)");
    assert_eq!(f.program_calls("mkinitcpio").len(), 2, "the images were built");
    assert_eq!(f.program_calls("grub-install").len(), 1, "no fallback copy after a failure");
    assert!(f.program_calls("grub-mkconfig").is_empty() && f.program_calls("useradd").is_empty());
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(["grub-install", "--target=x86_64-efi", "--efi-directory=/boot/efi", "--removable"].map(String::from).to_vec());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

/// LAB-66: grub-install runs in step 7, before the Install click, so it leaves the firmware's boot entries alone
/// (--no-nvram); GRUB's entry is written once, in step 9, after the click. The made-up firmware keeps its entries, and a
/// grub-install without --no-nvram would add one there as GRUB does.
#[test]
fn the_firmware_boot_entry_waits_for_the_install_click() {
    use std::io::Write;
    let live = Live::new();
    let mut f = live.fake();
    let before = f.nvram.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    f.on_ready = Some(ready_tx);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    let full = plan().dumps();
    let first = first_part(&full);
    let sender = std::thread::spawn(move || {
        window.write_all(format!("{first}\n").as_bytes()).unwrap();
        ready_rx.recv().unwrap();
        // the person answers the later pages, then clicks Install
        window.write_all(format!("{full}\n").as_bytes()).unwrap();
    });
    assert_eq!(live.run_from(&mut f, Box::new(ours)), 0, "{:?}", f.out);
    sender.join().unwrap();
    let (click, at_ready) = f.at_ready.clone().expect("READY");
    assert_eq!(at_ready, before, "nothing written to the firmware before the Install click");
    let early: Vec<&Vec<String>> =
        f.calls[..click].iter().map(|(a, _)| a).filter(|a| a.get(4).map(String::as_str) == Some("grub-install")).collect();
    assert_eq!(early.len(), 2, "GRUB and its fallback copy, both before the click");
    for a in early {
        assert!(a.iter().any(|x| x == "--no-nvram" || x == "--removable"), "{a:?}");
    }
    assert!(!f.calls[..click].iter().any(|(a, _)| a.get(4).map(String::as_str) == Some("efibootmgr")), "efibootmgr only after the click");
    let writes = f.nvram_writes();
    assert_eq!(writes.len(), 1, "exactly one entry written");
    assert_eq!(
        &writes[0].0[4..],
        ["efibootmgr", "-q", "-c", "-d", "/dev/vdz", "-p", "1", "-w", "-L", "Example", "-l", "\\EFI\\Example\\grubx64.efi"],
        "the label and file grub-install itself used, on the new EFI partition"
    );
    let write =
        f.calls.iter().position(|(a, _)| a.get(4).map(String::as_str) == Some("efibootmgr") && a.contains(&"-c".to_string())).unwrap();
    assert!(write > click, "after the click");
    let menu = f.calls.iter().position(|(a, _)| a.get(4).map(String::as_str) == Some("grub-mkconfig")).unwrap();
    assert!(menu < write, "after the menu, in step 9");
    assert_eq!(f.nvram.len(), before.len() + 1);
    assert_eq!(f.nvram[..before.len()], before[..], "the other entries as they were");
    assert!(f.nvram.last().unwrap().ends_with("/\\EFI\\Example\\grubx64.efi"));
    let t = timing_of(&live, &f);
    let parts: Vec<&str> = t.at("parts").as_list().unwrap().iter().map(|p| p.at("name").as_str().unwrap()).collect();
    assert!(parts.contains(&"firmware boot entry (efibootmgr)"), "{parts:?}");
}

/// An install stopped at READY (the window closed before Install) leaves the firmware's boot entries as they were.
#[test]
fn an_install_stopped_before_the_click_leaves_the_firmware_alone() {
    let live = Live::new();
    let mut f = live.fake();
    let before = f.nvram.clone();
    assert_eq!(first_part_then_closed_at_ready(&live, &mut f), 1, "{:?}", f.out);
    assert!(f.out.iter().any(|l| l.starts_with("ERROR stopped before the installer got the rest of your choices")), "{:?}", f.out);
    assert!(!f.program_calls("grub-install").is_empty(), "GRUB itself went onto the EFI partition");
    assert!(f.program_calls("efibootmgr").is_empty());
    assert_eq!(f.nvram, before);
}

/// No second entry when one already names GRUB's file on this EFI partition (compared without case, as the firmware may have changed
/// it), and the entries stay as they are. One that names the same path on another EFI partition starts another system, or nothing.
#[test]
fn an_entry_already_naming_grubs_file_is_left_as_it_is() {
    let live = Live::new();
    let mut f = live.fake();
    f.nvram.push(format!("Boot0001* Example\tHD(1,GPT,{})/\\EFI\\EXAMPLE\\GRUBX64.EFI", fake::partuuid_of("/dev/vdz1")));
    let before = f.nvram.clone();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(f.nvram_writes().is_empty());
    assert_eq!(f.nvram, before);
    assert!(
        f.out.contains(&"INFO the firmware already has a boot entry for \\EFI\\Example\\grubx64.efi, so it's kept as it is".to_string()),
        "{:?}",
        f.out
    );
    // "Boot" with no number after it is not an entry, and another system's file is not GRUB's
    let live = Live::new();
    let mut f = live.fake();
    f.nvram.push("BootNext-ish \\EFI\\Example\\grubx64.efi".into());
    f.nvram.push("Boot0002* Other\tHD(1,GPT,x)/\\EFI\\Example\\shimx64.efi".into());
    f.nvram.push("Boot0003* Example\tHD(1,GPT,an-old-one)/\\EFI\\Example\\grubx64.efi".into());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(f.nvram_writes().len(), 1);
}

/// A manual plan's EFI partition: the entry names its disk and partition number (here a new one, partition 4 beside Windows'
/// three).
#[test]
fn the_entry_names_a_manual_plans_efi_partition() {
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows("/dev/vdz");
    let p = manual_plan(&[
        (
            "create",
            r#"[{"id": "e", "start": 322122547200, "size": 1073741824, "kind": "efi"},
                {"id": "r", "start": 323196289024, "size": 161061273600, "kind": "linux"}]"#,
        ),
        ("use", r#"[{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:r", "mount": "/", "format": "btrfs"}]"#),
    ]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let writes = f.nvram_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0[4..10], ["efibootmgr", "-q", "-c", "-d", "/dev/vdz", "-p"]);
    assert_eq!(writes[0].0[10], "4");
}

/// The entry that cannot be written stops the install, as grub-install's own failure to register did.
#[test]
fn a_boot_entry_that_cannot_be_written_stops_the_install() {
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(["efibootmgr", "-q", "-c"].map(String::from).to_vec());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR efibootmgr -q -c failed: failed (made up)");
    assert!(f.calls.iter().any(|(a, _)| a[..2] == ["umount", "-R"]), "unmounted");
}

// ------------------------------------------------ a manual layout across two disks (YGG-310)

/// The disk tools' calls that change a disk, in their order, each as its words.
fn changes_made(f: &fake::Fake) -> Vec<String> {
    let calls = f.calls.iter().map(|(a, _)| a).filter(|a| DISK_TOOLS.contains(&a[0].as_str()));
    let looks = |a: &Vec<String>| a[0] == "mount" || ["-J", "--info", "--no-action", "close"].contains(&a[1].as_str());
    calls.filter(|a| !looks(a)).map(|a| a.join(" ")).collect()
}

/// A computer with /dev/vdz and /dev/vdy (`second`), and the live USB.
fn with_second(second: Disk) -> (Live, fake::Fake) {
    let live = Live::new();
    let mut f = live.fake();
    f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), second, Disk::empty("/dev/sdy", 16 * GB)];
    (live, f)
}

/// The system on one disk and /home on another: each gets its own partition table and partitions, /home is mounted from the
/// other disk (and @home is not made), and the firmware's entry names the disk of the EFI partition. A two-part plan does the same.
#[test]
fn the_system_on_one_disk_and_home_on_another() {
    let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
    assert_eq!(live.run(&mut f, &[], &two_disks(&[])), 0, "{:?}", f.out);
    assert!(f.out.contains(&"INFO installing on the partitions you chose on /dev/vdz and /dev/vdy".to_string()), "{:?}", f.out);
    let made: Vec<String> = changes_made(&f).into_iter().filter(|c| c.starts_with("wipefs") || c.starts_with("sfdisk")).collect();
    assert_eq!(
        made,
        [
            "wipefs -a /dev/vdz",
            "sfdisk --wipe always /dev/vdz",
            "sfdisk --append /dev/vdz",
            "sfdisk --append /dev/vdz",
            "wipefs -a /dev/vdy",
            "sfdisk --wipe always /dev/vdy",
            "sfdisk --append /dev/vdy",
        ]
    );
    assert_eq!(f.disks[1].parts.iter().map(|q| (q.n, q.start, q.sectors)).collect::<Vec<_>>(), [(1, 2048, 100 * GB / 512)]);
    let fstab = live.read("etc/fstab");
    assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdy1 /home ext4 noatime 0 2\n"), "{fstab}");
    assert!(fstab.contains("UUID=UUID-OF-_dev_vdz2 / btrfs ") && !fstab.contains("@home"), "{fstab}");
    assert_eq!(f.nvram_writes()[0].0[4..11], ["efibootmgr", "-q", "-c", "-d", "/dev/vdz", "-p", "1"]);
    let (live, mut parted) = with_second(Disk::empty("/dev/vdy", 300 * GB));
    let whole = two_disks(&[]);
    let lines = format!("{}\n{whole}\n", first_part(&whole));
    assert_eq!(live.run(&mut parted, &[], &lines), 0, "{:?}", parted.out);
    assert_eq!(changes_made(&parted), changes_made(&f));
}

/// /home kept on the other disk, which holds other things too: nothing on that disk is written, its partition is mounted as it is.
#[test]
fn a_home_kept_on_another_disk_changes_nothing_there() {
    let mut other = Disk::windows("/dev/vdy");
    other.parts[1].fstype = "ext4".into();
    let (live, mut f) = with_second(other);
    let p = two_disks(&[
        ("more_disks", r#"[{"disk": "/dev/vdy"}]"#),
        (
            "use",
            r#"[{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:r", "mount": "/", "format": "btrfs"},
                {"part": "/dev/vdy2", "mount": "/home", "format": null}]"#,
        ),
    ]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    assert!(changes_made(&f).iter().all(|c| !c.contains("/dev/vdy")), "{:?}", changes_made(&f));
    assert!(live.read("etc/fstab").contains("\nUUID=UUID-OF-_dev_vdy2 /home ext4 noatime 0 2\n"));
}

/// The EFI partition may be on another disk than /: kept (Windows' own) or made there. The firmware's entry names its disk and its
/// number there, and an existing one that is formatted gets its type there.
#[test]
fn the_efi_partition_on_another_disk_than_the_system() {
    let create = r#"[{"id": "r", "start": 1048576, "size": 107374182400, "kind": "linux"}]"#;
    let more = r#"[{"disk": "/dev/vdy"}]"#;
    for (format, typed) in [("null", vec![]), (r#""vfat""#, vec!["sfdisk --part-type /dev/vdy 1 uefi"])] {
        let (live, mut f) = with_second(Disk::windows("/dev/vdy"));
        let using = format!(
            r#"[{{"part": "/dev/vdy1", "mount": "/boot/efi", "format": {format}}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}}]"#
        );
        let p = two_disks(&[("create", create), ("more_disks", more), ("use", &using)]);
        assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
        assert_eq!(f.nvram_writes()[0].0[4..11], ["efibootmgr", "-q", "-c", "-d", "/dev/vdy", "-p", "1"]);
        let table: Vec<String> = changes_made(&f).into_iter().filter(|c| c.starts_with("sfdisk") && c.contains("/dev/vdy")).collect();
        assert_eq!(table, typed);
    }
}

/// A plan with several disks that is not described properly, or that erases, is refused before anything runs.
#[test]
fn plans_with_more_disks_that_are_refused() {
    let twice =
        r#"[{"disk": "/dev/vdy", "create": [{"id": "h", "start": 1048576, "size": 107374182400, "kind": "linux"}]}, {"disk": "/dev/vdy"}]"#;
    for (changes, said) in [
        (vec![("mode", r#""erase""#)], "only one disk can be erased completely. To use more than one, choose partitions yourself"),
        (vec![("more_disks", r#""/dev/vdy""#)], "the other disks are not described properly"),
        (vec![("more_disks", "{}")], "the other disks are not described properly"),
        (vec![("more_disks", r#"[{"disk": "vdy"}]"#)], "the other disks are not described properly"),
        (vec![("more_disks", r#"[{"disk": "/dev/vdz"}]"#)], "a disk is chosen twice"),
        (vec![("more_disks", twice)], "a disk is chosen twice"),
        (vec![("more_disks", r#"[{"disk": "/dev/vdy", "new_table": "false"}]"#)], "a new partition table is chosen with true or false"),
        (
            // the id of one on the first disk
            vec![(
                "more_disks",
                r#"[{"disk": "/dev/vdy", "create": [{"id": "r", "start": 1048576, "size": 107374182400, "kind": "linux"}]}]"#,
            )],
            "a new partition has no proper id",
        ),
        (vec![("more_disks", r#"[{"disk": "/dev/vdy", "delete": [0]}]"#)], "a partition to delete is not a number"),
        (vec![("more_disks", r#"[{"disk": "/dev/vdy", "shrink": 1}]"#)], "the partition to shrink is not described properly"),
    ] {
        let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
        assert_eq!(live.run(&mut f, &[], &two_disks(&changes)), 2, "{changes:?}: {:?}", f.out);
        assert_eq!(f.out, [format!("ERROR {said}")]);
        assert!(f.calls.is_empty(), "{:?}", f.calls);
    }
}

/// What is wrong with the second disk is found in step 1, before the first one is changed: it is not there, it is the live USB,
/// something on it is in use or holds it, or the layout does not fit there. Only the disk of / needs the space of an install.
#[test]
fn the_second_disk_is_checked_before_the_first_is_changed() {
    let used = |change: fn(&mut fake::Fake)| {
        let (live, mut f) = with_second(Disk::windows("/dev/vdy"));
        change(&mut f);
        (live, f)
    };
    let to = |more: &str| two_disks(&[("more_disks", more)]);
    let sdy = to(r#"[{"disk": "/dev/sdy", "create": [{"id": "h", "start": 1048576, "size": 1073741824, "kind": "linux"}]}]"#);
    let big = to(
        r#"[{"disk": "/dev/vdy", "new_table": true, "create": [{"id": "h", "start": 1048576, "size": 1073741824000, "kind": "linux"}]}]"#,
    );
    let nine =
        to(r#"[{"disk": "/dev/vdy", "delete": [9], "create": [{"id": "h", "start": 322122547200, "size": 1073741824, "kind": "linux"}]}]"#);
    for ((live, mut f), plan, said) in [
        (
            used(|f| drop(f.disks.remove(1))),
            two_disks(&[]),
            "can't install on /dev/vdy (it's missing, isn't a disk, is read-only, or is the Example USB stick itself)",
        ),
        (
            used(|f| f.live = Some(("/dev/sdy1".into(), "sdy".into()))),
            sdy,
            "can't install on /dev/sdy (it's missing, isn't a disk, is read-only, or is the Example USB stick itself)",
        ),
        (used(|f| f.disks[1].parts[2].mounted = true), two_disks(&[]), "/dev/vdy3 is in use (mounted)"),
        (
            used(|f| f.held.push("/dev/vdy".into())),
            two_disks(&[]),
            "/dev/vdy is in use (something on it is open, such as an encrypted partition, an LVM, or a RAID). Nothing was changed. \
             Close it, or restart your computer, then install again",
        ),
        (used(|_| {}), big, "a new partition doesn't fit in the free space on /dev/vdy"),
        (used(|_| {}), nine, "there's no partition 9 to delete on /dev/vdy"),
    ] {
        for args in [&["--preflight"][..], &[]] {
            f.out.clear();
            assert_eq!(live.run(&mut f, args, &plan), 1, "{said}: {:?}", f.out);
            assert_eq!(f.out.last().unwrap(), &format!("ERROR {said}"));
            assert!(changes_made(&f).is_empty(), "{said}: {:?}", changes_made(&f));
        }
    }
    let (live, mut f) = with_second(Disk::empty("/dev/vdy", 2 * GB));
    let small =
        to(r#"[{"disk": "/dev/vdy", "new_table": true, "create": [{"id": "h", "start": 1048576, "size": 1073741824, "kind": "linux"}]}]"#);
    assert_eq!(live.run(&mut f, &[], &small), 0, "{:?}", f.out);
}

/// A disk that fails in step 2 ends the install there: the message names it, and the disks that had been changed by then.
#[test]
fn a_disk_that_fails_after_another_was_changed_is_named() {
    for (disk, said) in [
        ("/dev/vdy", "wipefs -a /dev/vdy failed: failed (made up) (on /dev/vdy; /dev/vdz had already been changed)"),
        ("/dev/vdz", "wipefs -a /dev/vdz failed: failed (made up) (on /dev/vdz; nothing on the other disk was changed)"),
    ] {
        let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
        f.fail.push(vec!["wipefs".into(), "-a".into(), disk.into()]);
        assert_eq!(live.run(&mut f, &[], &two_disks(&[])), 1);
        assert_eq!(f.out.last().unwrap(), &format!("ERROR {said}"));
        assert!(!changes_made(&f).iter().any(|c| c.starts_with("mkfs")), "nothing formatted");
    }
}

/// Windows' partition on the second disk is shrunk before any partition table changes: when ntfsresize refuses, both disks are as they were.
#[test]
fn a_shrink_on_the_second_disk_comes_before_any_table_changes() {
    let more = r#"[{"disk": "/dev/vdy", "shrink": {"part": "/dev/vdy3", "size": 214748364800},
                    "create": [{"id": "h", "start": 215080763392, "size": 107374182400, "kind": "linux"}]}]"#;
    let p = two_disks(&[("more_disks", more)]);
    let (live, mut f) = with_second(Disk::windows_full("/dev/vdy"));
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let made = changes_made(&f);
    let at = |start: &str| made.iter().position(|c| c.starts_with(start)).unwrap_or_else(|| panic!("no {start} in {made:?}"));
    assert!(at("ntfsresize --no-progress-bar") < at("sfdisk --wipe never") && at("sfdisk --wipe never") < at("wipefs -a /dev/vdz"));
    let (live, mut f) = with_second(Disk::windows_full("/dev/vdy"));
    f.fail.push(["ntfsresize", "--no-action"].map(String::from).to_vec());
    assert_eq!(live.run(&mut f, &[], &p), 1);
    assert!(f.out.last().unwrap().ends_with("(on /dev/vdy; nothing on the other disk was changed)"), "{:?}", f.out.last());
    assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
}

/// Windows shrunk on both disks: a dry run that refuses on the second leaves the first as it was, too.
#[test]
fn every_dry_run_comes_before_the_first_shrink() {
    let shrink = r#"{"part": "/dev/vdz3", "size": 214748364800}"#;
    let create = r#"[{"id": "r", "start": 215080763392, "size": 107374182400, "kind": "linux"}]"#;
    let more = r#"[{"disk": "/dev/vdy", "shrink": {"part": "/dev/vdy3", "size": 214748364800}}]"#;
    let using = r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}, {"part": "new:r", "mount": "/", "format": "btrfs"}]"#;
    let p = two_disks(&[("new_table", "false"), ("shrink", shrink), ("create", create), ("more_disks", more), ("use", using)]);
    let (live, mut f) = with_second(Disk::windows_full("/dev/vdy"));
    f.disks[0] = Disk::windows_full("/dev/vdz");
    f.fail.push(["ntfsresize", "--no-action", "--no-progress-bar", "--size", "214748364800", "/dev/vdy3"].map(String::from).to_vec());
    assert_eq!(live.run(&mut f, &[], &p), 1);
    assert!(f.out.last().unwrap().ends_with("(on /dev/vdy; nothing on the other disk was changed)"), "{:?}", f.out.last());
    assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
    f.fail.clear();
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
}

/// What holds a partition that is deleted, formatted or mounted stops the install in step 1; a disk that keeps its table may have
/// something else open on it.
#[test]
fn a_partition_that_something_holds_is_found_in_step_1() {
    let using = |format: &str| {
        format!(
            r#"[{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}},
                {{"part": "/dev/vdy3", "mount": "/home", "format": {format}}}]"#
        )
    };
    let formatted = two_disks(&[("more_disks", r#"[{"disk": "/dev/vdy"}]"#), ("use", &using(r#""ext4""#))]);
    let kept = two_disks(&[("more_disks", r#"[{"disk": "/dev/vdy"}]"#), ("use", &using("null"))]);
    let deleting = two_disks(&[("more_disks", r#"[{"disk": "/dev/vdy", "delete": [2]}]"#), ("use", &using("null"))]);
    for (plan, held, stops) in [
        (&formatted, "/dev/vdy3", true),
        (&kept, "/dev/vdy3", true),
        (&deleting, "/dev/vdy2", true),
        (&kept, "/dev/vdy2", false),
        (&kept, "/dev/vdy", false),
    ] {
        let (live, mut f) = with_second(Disk::windows("/dev/vdy"));
        f.disks[1].parts[2].fstype = "ext4".into();
        f.held.push(held.into());
        assert_eq!(live.run(&mut f, &[], plan), i32::from(stops), "{held}: {:?}", f.out);
        if stops {
            assert!(f.out.last().unwrap().starts_with(&format!("ERROR {held} is in use (something on it is open")), "{:?}", f.out);
            assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
        }
    }
}

/// A partition kept as it is has a file system the new system can use there; what cannot be mounted, or keeps no owner of a file, is
/// refused before the disk of / is erased.
#[test]
fn a_kept_partition_that_cannot_serve_is_found_in_step_1() {
    for (fstype, mount, said) in [
        ("crypto_LUKS", "/srv", "/dev/vdy3 is encrypted. Enter its password to keep it as /srv"),
        (
            "LVM2_member",
            "/home",
            "/dev/vdy3 has a file system that can't be used as /home (LVM2_member). Format it, or choose another partition",
        ),
        (
            "BitLocker",
            "/home",
            "/dev/vdy3 has a file system that can't be used as /home (BitLocker). Format it, or choose another partition",
        ),
        // no driver for it in the new system's kernel
        (
            "bcachefs",
            "/home",
            "/dev/vdy3 has a file system that can't be used as /home (bcachefs). Format it, or choose another \
                               partition",
        ),
        ("apfs", "/srv", "/dev/vdy3 has a file system that can't be used as /srv (apfs). Format it, or choose another partition"),
        // /srv/ftp is not root's group's, which these refuse
        ("exfat", "/srv", "/dev/vdy3 has a file system that can't be used as /srv (exfat). Format it, or choose another partition"),
        ("vfat", "/srv", "/dev/vdy3 has a file system that can't be used as /srv (vfat). Format it, or choose another partition"),
        ("ntfs", "/home", "/dev/vdy3 has ntfs, but /home needs a Linux file system. Format it, or choose another partition"),
        ("ext4", "swap", "/dev/vdy3 isn't a swap partition. Format it, or choose another partition"),
        ("ntfs", "/srv", ""),
        ("xfs", "/home", ""),
        ("swap", "swap", ""),
    ] {
        let using = format!(
            r#"[{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}},
                {{"part": "/dev/vdy3", "mount": "{mount}", "format": null}}]"#
        );
        let (live, mut f) = with_second(Disk::windows("/dev/vdy"));
        f.disks[1].parts[2].fstype = fstype.into();
        let code = live.run(&mut f, &[], &two_disks(&[("more_disks", r#"[{"disk": "/dev/vdy"}]"#), ("use", &using)]));
        assert_eq!(code, i32::from(!said.is_empty()), "{fstype} as {mount}: {:?}", f.out);
        if !said.is_empty() {
            assert_eq!(f.out.last().unwrap(), &format!("ERROR {said}"));
            assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
        }
    }
}

/// An old (MBR) partition table numbers its logical partitions by their order: with 5 deleted, sfdisk makes the old 6 the new 5, and the
/// partition chosen as /dev/vdy6 would be the one after it. Such a plan is refused, on one disk as on two, before anything changes.
#[test]
fn a_deletion_that_would_renumber_other_partitions_is_refused() {
    let logical = |dev: &str| {
        let mut d = Disk::windows(dev);
        d.table = "dos".into();
        let mut last = d.parts[2].clone();
        d.parts[2].sectors /= 2;
        (last.start, last.sectors) = (last.start + last.sectors / 2, last.sectors / 2);
        d.parts.push(last);
        for (q, n) in d.parts.iter_mut().zip([1, 5, 6, 7]) {
            (q.n, q.fstype) = (n, "ext4".into());
        }
        d
    };
    let using = |part: &str| {
        format!(
            r#"[{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}},
                {{"part": "{part}", "mount": "/home", "format": "ext4"}}]"#
        )
    };
    for (delete, part, stops) in [("[5]", "/dev/vdy6", true), ("[7]", "/dev/vdy6", false), ("[5, 6, 7]", "/dev/vdy1", false)] {
        let more = format!(r#"[{{"disk": "/dev/vdy", "delete": {delete}}}]"#);
        let (live, mut f) = with_second(logical("/dev/vdy"));
        let code = live.run(&mut f, &[], &two_disks(&[("more_disks", &more), ("use", &using(part))]));
        assert_eq!(code, i32::from(stops), "{delete}: {:?}", f.out);
        if stops {
            assert!(f.out.last().unwrap().contains("would remove or renumber others you're keeping"), "{:?}", f.out);
            assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
        }
    }
    let one = manual_plan(&[
        ("delete", "[5]"),
        ("create", "[]"),
        (
            "use",
            r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": "vfat"}, {"part": "/dev/vdz6", "mount": "/", "format": "btrfs"}]"#,
        ),
    ]);
    let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
    f.disks[0] = logical("/dev/vdz");
    assert_eq!(live.run(&mut f, &[], &one), 1);
    assert!(f.out.last().unwrap().contains("would remove or renumber others you're keeping"), "{:?}", f.out);
    assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
}

/// On an MBR disk with an extended partition new partitions go where sfdisk makes them, a primary one beside it and a logical one in it;
/// what it would refuse is refused before the first change. Where the extended partition ends only root sees (lsblk says 1 KiB).
#[test]
fn new_partitions_beside_and_in_an_extended_one() {
    let gib = 2048 * 1024;
    let disk = || {
        let mut d = Disk::windows("/dev/vdz");
        d.table = "dos".into();
        let of = d.parts[2].clone();
        let part = |n: u32, start: i128, sectors: i128, fs: &str| {
            let mut q = of.clone();
            (q.n, q.start, q.sectors, q.fstype) = (n, start, sectors, fs.into());
            q
        };
        d.parts.truncate(1);
        d.parts.push(part(2, gib, 99 * gib, "ext4"));
        d.parts.push(part(3, 100 * gib, 200 * gib, fake::EXTENDED));
        d.parts.push(part(5, 100 * gib + 2048, 50 * gib, "ext4"));
        d
    };
    let plan = |delete: &str, start: i128, size: i128| {
        manual_plan(&[
            ("delete", delete),
            ("create", &format!(r#"[{{"id": "r", "start": {}, "size": {}, "kind": "linux"}}]"#, start * 512, size * 512)),
            (
                "use",
                r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:r", "mount": "/", "format": "btrfs"}]"#,
            ),
        ])
    };
    for (what, delete, start, size, root) in [
        ("where 2 was", "[2]", gib, 99 * gib, "/dev/vdz2"),
        ("behind the extended one", "[]", 300 * gib, 100 * gib, "/dev/vdz4"),
        ("behind 5, in the extended one", "[]", 151 * gib, 149 * gib, "/dev/vdz6"),
        ("the only logical one again", "[5]", 100 * gib + 2048, 100 * gib, "/dev/vdz5"),
        ("over the end of the extended one", "[]", 200 * gib, 200 * gib, ""),
        ("up to 5, over the 1 MiB before it", "[2]", gib, 99 * gib + 2048, ""),
        ("straight behind 5", "[]", 150 * gib + 2048, 50 * gib, ""),
    ] {
        let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
        f.disks[0] = disk();
        let code = live.run(&mut f, &[], &plan(delete, start, size));
        assert_eq!(code, i32::from(root.is_empty()), "{what}: {:?}", f.out);
        if root.is_empty() {
            let said = if what.starts_with("over the end") { "ends 100 GB after the start" } else { "" };
            assert!(f.out.last().unwrap().contains(said), "{what}: {:?}", f.out);
            assert!(changes_made(&f).is_empty(), "{what}: {:?}", changes_made(&f));
        } else {
            assert!(changes_made(&f).iter().any(|c| c.starts_with("mkfs.btrfs") && c.ends_with(root)), "{what}: {:?}", changes_made(&f));
        }
    }
}

/// The disk as `--disks` tells the window of it.
fn as_listed(live: &Live, f: &mut fake::Fake, path: &str) -> install_system::pyjson::Py {
    f.out.clear();
    assert_eq!(live.run(f, &["--disks"], ""), 0, "{:?}", f.out);
    let all = install_system::read_plan(f.out.last().unwrap().as_bytes()).unwrap();
    f.out.clear();
    f.calls.clear();
    all.as_list().unwrap().iter().find(|d| d.at("path").as_str() == Some(path)).unwrap().clone()
}

/// Between the window's list and the install another disk can take the name of the one chosen, or its partitions can change: nothing is
/// written then, on the first disk or a further one, by hand or with Erase. Unchanged, it is installed.
#[test]
fn a_disk_that_is_not_the_one_chosen_is_not_touched() {
    let seen = |live: &Live, f: &mut fake::Fake, path: &str| as_listed(live, f, path).at("seen").as_str().unwrap().to_string();
    type Swap = fn(&mut fake::Fake);
    let swaps: [(&str, Swap); 5] = [
        ("", |_| {}),
        ("another disk of the same kind", |f| f.disk_seq = [("/dev/vdy".to_string(), 2)].into()),
        ("a larger one", |f| f.disks[1].size += GB),
        ("a file system made on it", |f| drop(f.fs.insert("/dev/vdy".into(), "ext4".into()))),
        ("Windows' disk", |f| f.disks[1] = Disk { size: f.disks[1].size, ..Disk::windows("/dev/vdy") }),
    ];
    for (what, swap) in swaps {
        let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
        let (one, two) = (seen(&live, &mut f, "/dev/vdz"), seen(&live, &mut f, "/dev/vdy"));
        swap(&mut f);
        let more = format!(
            r#"[{{"disk": "/dev/vdy", "seen": "{two}", "new_table": true, "create": [{{"id": "h", "start": 1048576, "size": 107374182400, "kind": "linux"}}]}}]"#
        );
        let code = live.run(&mut f, &[], &two_disks(&[("seen", &format!("{one:?}")), ("more_disks", &more)]));
        assert_eq!(code, i32::from(!what.is_empty()), "{what}: {:?}", f.out);
        if !what.is_empty() {
            assert!(f.out.last().unwrap().contains("ERROR /dev/vdy isn't the same as when you chose it"), "{what}: {:?}", f.out);
            assert!(changes_made(&f).is_empty(), "{what}: {:?}", changes_made(&f));
        }
    }
    let live = Live::new();
    let mut f = live.fake();
    let was = seen(&live, &mut f, "/dev/vdz");
    f.disk_seq.insert("/dev/vdz".into(), 2);
    assert_eq!(live.run(&mut f, &[], &plan_with(&[("seen", &format!("{was:?}"))])), 1);
    assert!(f.out.last().unwrap().contains("ERROR /dev/vdz isn't the same as when you chose it"), "{:?}", f.out);
    assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
    // (a plan that is typed by hand need not say it; one that says it wrongly is no plan)
    assert_eq!(live.run(&mut f, &[], &plan_with(&[("seen", "7")])), 2);
}

/// A file system, LUKS or LVM can lie on the disk itself: it is told, so that the disk is not called empty.
#[test]
fn what_lies_on_a_disk_without_a_partition_table_is_told() {
    let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
    assert_eq!(as_listed(&live, &mut f, "/dev/vdy").at("fstype").as_str(), Some(""));
    f.fs.insert("/dev/vdy".into(), "crypto_LUKS".into());
    let d = as_listed(&live, &mut f, "/dev/vdy");
    assert_eq!((d.at("fstype").as_str(), d.at("table").as_str()), (Some("crypto_LUKS"), Some("")));
    // with a table its partitions say what is there (the image of an ISO has both)
    f.disks[1] = Disk::windows("/dev/vdy");
    assert_eq!(as_listed(&live, &mut f, "/dev/vdy").at("fstype").as_str(), Some(""));
}

/// What sfdisk would refuse on the second disk is found before the first one is changed: a table it does not know, and a new partition in
/// front of what a GPT table gives to partitions (sfdisk 2.42.4 on an image whose table begins at sector 65535: "already used").
#[test]
fn a_table_that_cannot_take_the_change_is_found_in_step_1() {
    let create = r#""create": [{"id": "h", "start": 1048576, "size": 107374182400, "kind": "linux"}]"#;
    for (table, first, change, said) in [
        ("mac", 2048, format!(r#""delete": [2, 3], {create}"#), "a type of partition table that the installer can't change (mac)"),
        ("mac", 2048, format!(r#""new_table": true, {create}"#), ""),
        ("gpt", 65535, format!(r#""delete": [1, 2, 3], {create}"#), "keeps the first 32 MB free"),
        ("gpt", 2048, format!(r#""delete": [1, 2, 3], {create}"#), ""),
        ("gpt", 65535, format!(r#""new_table": true, {create}"#), ""),
    ] {
        let (live, mut f) = with_second(Disk { table: table.into(), ..Disk::windows("/dev/vdy") });
        f.first_lba.insert("/dev/vdy".into(), first);
        let code = live.run(&mut f, &[], &two_disks(&[("more_disks", &format!(r#"[{{"disk": "/dev/vdy", {change}}}]"#))]));
        assert_eq!(code, i32::from(!said.is_empty()), "{table} {change}: {:?}", f.out);
        if !said.is_empty() {
            assert!(f.out.last().unwrap().contains(said), "{:?}", f.out);
            assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
        }
    }
}

/// Root's look at a disk says where the extended partition ends, which lsblk does not: the window offers the room in it and behind it apart.
#[test]
fn the_probe_says_where_the_extended_partition_ends() {
    let (live, mut f) = with_second(Disk { table: "dos".into(), ..Disk::windows("/dev/vdy") });
    f.disks[1].parts[2].fstype = fake::EXTENDED.into();
    let q = f.disks[1].parts[2].clone();
    assert_eq!(live.run(&mut f, &["--probe", "/dev/vdy"], ""), 0, "{:?}", f.out);
    let d = install_system::read_plan(f.out.last().unwrap().as_bytes()).unwrap();
    let ends: Vec<Option<i128>> = d.at("partitions").as_list().unwrap().iter().map(|p| p.at("extended_end").whole()).collect();
    assert_eq!(ends, [None, None, Some((q.start + q.sectors) * 512)]);
}

/// An extended partition only holds others: nothing is made on it, or kept.
#[test]
fn the_extended_partition_itself_is_not_used() {
    for format in [r#""ext4""#, "null"] {
        let using = format!(
            r#"[{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}},
                {{"part": "/dev/vdy2", "mount": "/home", "format": {format}}}]"#
        );
        let (live, mut f) = with_second(Disk::windows("/dev/vdy"));
        f.disks[1].table = "dos".into();
        f.disks[1].parts[1].fstype = fake::EXTENDED.into();
        assert_eq!(live.run(&mut f, &[], &two_disks(&[("more_disks", r#"[{"disk": "/dev/vdy"}]"#), ("use", &using)])), 1);
        let said = "ERROR /dev/vdy2 is an extended partition, which only contains other partitions. Choose another partition";
        assert_eq!(f.out.last().unwrap(), said);
        assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
    }
}

/// bootctl takes an EFI partition and a /boot on GPT only: on an MBR disk neither is for systemd-boot, new or not. GRUB takes one there.
#[test]
fn a_boot_partition_on_an_mbr_disk_is_refused_in_step_1() {
    let root = r#"{"part": "new:r", "mount": "/", "format": "btrfs"}"#;
    let efi = r#"{"part": "/dev/vdy1", "mount": "/boot/efi", "format": "vfat"}"#;
    let boot = r#"{"part": "/dev/vdy3", "mount": "/boot", "format": "vfat"}"#;
    let create = r#"[{"id": "r", "start": 1048576, "size": 107374182400, "kind": "linux"}]"#;
    let with_boot = format!("[{efi}, {boot}, {root}]");
    let without = format!("[{efi}, {root}]");
    for (using, table, grub, code) in [
        (&with_boot, "dos", false, 1),
        (&without, "dos", false, 1),
        (&with_boot, "gpt", false, 0),
        (&without, "gpt", false, 0),
        (&without, "dos", true, 0),
    ] {
        let p = two_disks(&[("create", create), ("more_disks", r#"[{"disk": "/dev/vdy"}]"#), ("use", using)]);
        let (live, mut f) = if grub { with_second(Disk::empty("/dev/vdy", GB)) } else { on_systemd_boot("") };
        f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::windows("/dev/vdy")];
        f.disks[1].table = table.into();
        // (room for the start-up images on both)
        f.disks[1].parts[0].sectors = 2 * GB / 512;
        f.disks[1].parts[2].start = 3 * GB / 512;
        f.disks[1].parts.remove(1);
        assert_eq!(live.run(&mut f, &[], &p), code, "{using} {table} {grub}: {:?}", f.out);
        if code == 1 {
            assert!(f.out.last().unwrap().contains("where systemd-boot can't be installed"), "{:?}", f.out);
            assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
        }
    }
}

/// A partition that was formatted counts as a change to its disk, in the words of a failure on the other one.
#[test]
fn a_formatted_partition_is_a_change_to_its_disk() {
    let using = r#"[{"part": "/dev/vdy3", "mount": "/home", "format": "ext4"}, {"part": "new:e", "mount": "/boot/efi", "format": "vfat"},
        {"part": "new:r", "mount": "/", "format": "btrfs"}]"#;
    let (live, mut f) = with_second(Disk::windows("/dev/vdy"));
    f.fail.push(vec!["mkfs.btrfs".into()]);
    assert_eq!(live.run(&mut f, &[], &two_disks(&[("more_disks", r#"[{"disk": "/dev/vdy"}]"#), ("use", using)])), 1);
    assert!(f.out.last().unwrap().ends_with("(on /dev/vdz; /dev/vdy had already been changed)"), "{:?}", f.out.last());
}

/// A failure after the tables were written names its disk and the ones that were changed, too.
#[test]
fn a_file_system_that_fails_names_its_disk() {
    let encrypted = two_disks(&[("encrypt", "true"), ("encrypt_password", r#""disk-password""#)]);
    let of_root = "(on /dev/vdz; /dev/vdy had already been changed)";
    for (fails, plan) in [
        (&["cryptsetup", "luksFormat"][..], &encrypted),
        (&["btrfs", "subvolume", "create"], &encrypted),
        (&["mount", "/dev/vdz2"], &two_disks(&[])),
    ] {
        let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
        f.fail.push(fails.iter().map(|w| w.to_string()).collect());
        assert_eq!(live.run(&mut f, &[], plan), 1);
        assert!(f.out.last().unwrap().ends_with(of_root), "{fails:?}: {:?}", f.out.last());
    }
    for (fails, said) in [
        (&["mkfs.ext4"][..], "(on /dev/vdy; /dev/vdz had already been changed)"),
        (&["mkfs.btrfs"], "(on /dev/vdz; /dev/vdy had already been changed)"),
        (&["mount", "/dev/vdy1"], "(on /dev/vdy; /dev/vdz had already been changed)"),
    ] {
        let (live, mut f) = with_second(Disk::empty("/dev/vdy", 300 * GB));
        f.fail.push(fails.iter().map(|w| w.to_string()).collect());
        assert_eq!(live.run(&mut f, &[], &two_disks(&[])), 1);
        let last = f.out.iter().rfind(|l| l.starts_with("ERROR")).unwrap();
        assert!(last.ends_with(said), "{last}");
    }
}

/// systemd-boot looks for the boot partition on the EFI partition's disk only: the two on different disks are refused in step 1.
#[test]
fn the_boot_partition_is_on_the_efi_partitions_disk() {
    let boot = r#"{"id": "b", "start": 107375230976, "size": 1073741824, "kind": "xbootldr"}"#;
    let home = r#"{"id": "h", "start": 1048576, "size": 107374182400, "kind": "linux"}"#;
    let create = |boot: &str| {
        format!(
            r#"[{{"id": "e", "start": 1048576, "size": 536870912, "kind": "efi"}},
                {{"id": "r", "start": 537919488, "size": 53687091200, "kind": "linux"}}{boot}]"#
        )
    };
    let beside = format!(", {}", boot.replace("107375230976", "54225010688"));
    let using = r#"[{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:b", "mount": "/boot", "format": "vfat"},
                    {"part": "new:r", "mount": "/", "format": "btrfs"}, {"part": "new:h", "mount": "/home", "format": "ext4"}]"#;
    let more = |parts: &str| format!(r#"[{{"disk": "/dev/vdy", "new_table": true, "create": [{parts}]}}]"#);
    for (create, more, said) in [
        (create(&beside), more(home), None),
        (
            create(""),
            more(&format!("{home}, {boot}")),
            Some(
                "ERROR the boot partition (/boot) must be on the same disk as the EFI partition, because systemd-boot only looks for \
                  it there",
            ),
        ),
    ] {
        let (live, mut f) = on_systemd_boot("");
        f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/vdy", 300 * GB)];
        let code = live.run(&mut f, &[], &two_disks(&[("create", &create), ("use", using), ("more_disks", &more)]));
        assert_eq!(code, i32::from(said.is_some()), "{:?}", f.out);
        if let Some(said) = said {
            assert_eq!(f.out.last().unwrap(), said);
            assert!(changes_made(&f).is_empty());
        }
    }
}

// ------------------------------------------------ a package's files in /boot from the install medium (Labyrinth LAB-82)

const MEMTEST_X64: &str = "boot/memtest86+/memtest86x64.efi";
const MEMTEST_IA32: &str = "boot/memtest86+/memtest86ia32.efi";
const MEMTEST_TIME: u64 = 1792253187;

fn memtest_file(path: &str) -> String {
    format!("the {path} image\n")
}

/// A live system whose installer integration says `boot_files_from_medium = NAMES`, and whose image has memtest86+-efi's
/// record (its desc, and its mtree as pacman keeps it, gzip) for its two .efi files, owned by whoever runs the test, but not the
/// files (mkarchiso empties the image's /boot). What the medium has is up to each test (`live.dir`'s `bootmnt`).
fn with_memtest(names: &str) -> Live {
    use sha2::Digest;
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;
    let live = Live::new();
    let conf = std::fs::read_to_string(live.dir.path("share/integrations/example-installer.conf")).unwrap();
    live.dir.write("share/integrations/example-installer.conf", &format!("{conf}boot_files_from_medium = {names}\n"));
    let me = std::fs::metadata(live.target()).unwrap();
    let mut mtree = format!(
        "#mtree\n/set type=file uid={} gid={} mode=644\n./.PKGINFO time={MEMTEST_TIME}.0 size=1 sha256digest={}\n./boot time={MEMTEST_TIME}.0 mode=755 type=dir\n./boot/memtest86+ time={MEMTEST_TIME}.0 mode=755 type=dir\n",
        me.uid(),
        me.gid(),
        "0".repeat(64)
    );
    for path in [MEMTEST_IA32, MEMTEST_X64] {
        let data = memtest_file(path);
        mtree.push_str(&format!(
            "./{path} time={MEMTEST_TIME}.0 size={} sha256digest={:x}\n",
            data.len(),
            sha2::Sha256::digest(data.as_bytes())
        ));
    }
    mtree.push_str(&format!("./etc/grub.d/60_memtest86+-efi time={MEMTEST_TIME}.0 mode=755 size=1 sha256digest={}\n", "0".repeat(64)));
    let record = format!("{}/var/lib/pacman/local/memtest86+-efi-9.00-1", live.target());
    std::fs::create_dir_all(&record).unwrap();
    std::fs::write(
        format!("{record}/desc"),
        "%NAME%\nmemtest86+-efi\n\n%VERSION%\n9.00-1\n\n%DESC%\nAdvanced memory diagnostic tool EFI version\n",
    )
    .unwrap();
    let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(format!("{record}/mtree")).unwrap(), flate2::Compression::default());
    gz.write_all(mtree.as_bytes()).unwrap();
    gz.finish().unwrap();
    live
}

/// The medium's copy of these files (archiso's boot mount, `Host::boot_medium`).
fn on_the_medium(live: &Live, paths: &[&str]) {
    for p in paths {
        live.dir.write(&format!("bootmnt/{p}"), &memtest_file(p));
    }
}

fn memtest_lines(f: &fake::Fake) -> Vec<String> {
    f.out.iter().filter(|l| l.contains("memtest")).cloned().collect()
}

const MEMTEST_LATER: &str = "memtest86+-efi's next update adds them, or you can add them now with: sudo pacman -S memtest86+-efi";

/// The files the image lacks come from the medium, checked against the package's record and with its mode and time (as
/// `pacman -Qkk` checks them), before the boot menu is written: GRUB's memtest86+ entry is there from the first start.
#[test]
fn a_packages_boot_files_come_from_the_medium_checked_against_its_record() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let live = with_memtest("memtest86+-efi");
    on_the_medium(&live, &[MEMTEST_IA32, MEMTEST_X64]);
    let mut f = live.fake();
    f.watch.push(("grub-mkconfig".into(), MEMTEST_X64.into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    for p in [MEMTEST_IA32, MEMTEST_X64] {
        assert_eq!(live.read(p), memtest_file(p));
        let m = std::fs::metadata(format!("{}/{p}", live.target())).unwrap();
        assert_eq!((m.permissions().mode() & 0o7777, m.mtime()), (0o644, MEMTEST_TIME as i64), "{p}: the record's mode and time");
    }
    let dir = std::fs::metadata(format!("{}/boot/memtest86+", live.target())).unwrap();
    assert_eq!(dir.permissions().mode() & 0o7777, 0o755, "the folder as the record has it");
    assert!(!std::path::Path::new(&format!("{}/{MEMTEST_X64}.part", live.target())).exists());
    assert_eq!(f.seen, [("grub-mkconfig".to_string(), Some(memtest_file(MEMTEST_X64)))], "in place when the menu is written");
    assert_eq!(
        memtest_lines(&f),
        ["INFO memtest86+-efi: /boot/memtest86+/memtest86ia32.efi, /boot/memtest86+/memtest86x64.efi copied from the USB stick and \
          checked against the package's record (size, SHA-256, mode, owner, time)"]
    );
    assert!(live.read("var/log/yggdrasil-install-timing.json").contains("boot files from the install medium"));
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

/// A file the medium does not have is left out with a note that says how it comes later; the rest is copied and the
/// install goes on.
#[test]
fn a_boot_file_the_medium_lacks_is_a_note_and_the_install_goes_on() {
    let live = with_memtest("memtest86+-efi");
    on_the_medium(&live, &[MEMTEST_X64]);
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(live.read(MEMTEST_X64), memtest_file(MEMTEST_X64));
    assert!(!std::path::Path::new(&format!("{}/{MEMTEST_IA32}", live.target())).exists());
    assert_eq!(
        memtest_lines(&f),
        [
            "INFO memtest86+-efi: /boot/memtest86+/memtest86x64.efi copied from the USB stick and checked against the package's record \
             (size, SHA-256, mode, owner, time)"
                .to_string(),
            format!(
                "WARN memtest86+-efi (Advanced memory diagnostic tool EFI version): /boot/memtest86+/memtest86ia32.efi not copied, \
                     because the USB stick doesn't have them. {MEMTEST_LATER}"
            ),
        ]
    );
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

/// Started from memory (archiso's copytoram), the medium is not mounted: nothing is copied, and the note says so and how the
/// files come.
#[test]
fn started_from_memory_the_note_says_how_the_boot_files_come() {
    let live = with_memtest("memtest86+-efi");
    std::fs::create_dir_all(&live.host.copytoram).unwrap();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/boot/memtest86+", live.target())).exists(), "no folder without its files");
    assert_eq!(
        memtest_lines(&f),
        [format!(
            "WARN memtest86+-efi (Advanced memory diagnostic tool EFI version): /boot/memtest86+/memtest86ia32.efi, \
                  /boot/memtest86+/memtest86x64.efi not copied, because the installer is running from memory, so the USB stick isn't \
                  mounted. {MEMTEST_LATER}"
        )]
    );
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

/// A file on the medium that is not the record's (another content, or another size) keeps none of the package's files: the
/// one already copied and the folder made for it go too.
#[test]
fn a_boot_file_that_is_not_the_records_keeps_none() {
    let good = memtest_file(MEMTEST_X64);
    let longer = format!("{good}more");
    for (x64, why) in [
        (good.replace("image", "IMAGE"), "its SHA-256 is not the record's".to_string()),
        (longer.clone(), format!("its size is {} bytes, the record's {}", longer.len(), good.len())),
    ] {
        let live = with_memtest("memtest86+-efi");
        on_the_medium(&live, &[MEMTEST_IA32]);
        live.dir.write(&format!("bootmnt/{MEMTEST_X64}"), &x64);
        let mut f = live.fake();
        f.watch.push(("grub-mkconfig".into(), MEMTEST_IA32.into()));
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
        assert!(!std::path::Path::new(&format!("{}/boot/memtest86+", live.target())).exists(), "{why}: nothing of it stays");
        assert_eq!(f.seen, [("grub-mkconfig".to_string(), None)]);
        assert_eq!(
            memtest_lines(&f),
            [format!(
                "WARN memtest86+-efi (Advanced memory diagnostic tool EFI version): /boot/memtest86+/memtest86x64.efi on the USB \
                      stick doesn't match the package's record ({why}), so none of its files were kept in /boot. {MEMTEST_LATER}"
            )]
        );
        assert_eq!(plain(&f.out).last().unwrap(), "DONE");
    }
}

/// Only the packages the OS names, and only those installed in the new system: one that is not is said.
#[test]
fn only_the_packages_the_os_names_and_has() {
    let live = with_memtest("");
    on_the_medium(&live, &[MEMTEST_IA32, MEMTEST_X64]);
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/boot/memtest86+", live.target())).exists(), "not named: not copied");
    assert!(memtest_lines(&f).is_empty(), "{:?}", f.out);
    assert!(!live.read("var/log/yggdrasil-install-timing.json").contains("boot files"));
    let live = with_memtest("edk2-shell");
    on_the_medium(&live, &[MEMTEST_IA32, MEMTEST_X64]);
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(f
        .out
        .contains(&"INFO edk2-shell isn't installed in the new system, so none of its files are copied from the USB stick".to_string()));
    assert!(!std::path::Path::new(&format!("{}/boot/memtest86+", live.target())).exists());
}

/// A record that cannot be read copies nothing, with a note.
#[test]
fn a_record_that_cannot_be_read_copies_nothing() {
    let live = with_memtest("memtest86+-efi");
    on_the_medium(&live, &[MEMTEST_IA32, MEMTEST_X64]);
    // plain text, not the gzip pacman keeps
    std::fs::write(format!("{}/var/lib/pacman/local/memtest86+-efi-9.00-1/mtree", live.target()), "#mtree\n/set type=file mode=644\n")
        .unwrap();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/boot/memtest86+", live.target())).exists());
    assert_eq!(
        memtest_lines(&f),
        [format!(
            "WARN memtest86+-efi (Advanced memory diagnostic tool EFI version): couldn't read its package record (invalid gzip \
                  header), so nothing was copied to /boot. {MEMTEST_LATER}"
        )]
    );
}

/// A plan beside Windows on `Disk::windows_full` (/dev/vdz) as the window makes it when Windows' partition is shrunk so that
/// `gib` GiB follow it (install_system::ntfs::room): the shrink, and the new / in the room made. (plan, Windows' new size, the
/// new partition's start)
fn shrink_plan(gib: i128, extra: &[(&str, &str)]) -> (String, i128, i128) {
    use install_system::ntfs;
    let d = Disk::windows_full("/dev/vdz");
    let c = &d.parts[2];
    let used: Vec<(i128, i128)> = d.parts.iter().map(|q| (q.start * 512, q.sectors * 512)).collect();
    let n = c.ntfs.as_ref().unwrap();
    let room = ntfs::room(&used, d.size, (c.start * 512, c.sectors * 512), ntfs::smallest(n.used, n.min));
    let wanted = gib * fake::GB;
    assert!(wanted <= room.most, "{gib} GiB fits");
    let (size, start) = (room.shrunk(wanted), room.new_start(wanted));
    let create = format!(r#"[{{"id": "r", "start": {start}, "size": {wanted}, "kind": "linux"}}]"#);
    let shrink = format!(r#"{{"part": "/dev/vdz3", "size": {size}}}"#);
    let mut changes: Vec<(&str, &str)> = vec![("create", &create), ("shrink", &shrink)];
    changes.extend_from_slice(extra);
    (manual_plan(&changes), size, start)
}

fn ntfsresize_resizes(a: &[String]) -> bool {
    a[0] == "ntfsresize" && a.iter().any(|x| x == "--size")
}

/// YGG-309: Windows' partition shrunk to make room beside it: step 1 reads it again (ntfsresize --info, hiberfil.sys, the
/// journal), then step 2 runs ntfsresize's dry run, the shrink of the file system (its question answered, never --force), the
/// partition's new end (sfdisk -N: its start and the rest kept), and only then makes the new partition in the room made.
#[test]
fn shrinking_windows_the_file_system_first_then_its_partition_then_the_new_one() {
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows_full("/dev/vdz");
    let start_before = f.disks[0].parts[2].start;
    let (p, size, start) = shrink_plan(100, &[]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let at = |what: &str, found: &dyn Fn(&[String], Option<&str>) -> bool| {
        f.calls.iter().position(|(a, i)| found(a, i.as_deref())).unwrap_or_else(|| panic!("no {what}: {:?}", f.calls))
    };
    let size_text = size.to_string();
    let info = at("info", &|a, _| a == ["ntfsresize", "--info", "--no-progress-bar", "/dev/vdz3"]);
    let hiberfil = at("hiberfil.sys", &|a, _| a == ["ntfscat", "/dev/vdz3", "hiberfil.sys"]);
    let journal = at("journal", &|a, _| a == ["ntfscat", "-i", "2", "/dev/vdz3"]);
    let dry =
        at("dry run", &|a, i| a == ["ntfsresize", "--no-action", "--no-progress-bar", "--size", &size_text, "/dev/vdz3"] && i == Some(""));
    let real = at("shrink", &|a, i| a == ["ntfsresize", "--no-progress-bar", "--size", &size_text, "/dev/vdz3"] && i == Some("y\n"));
    let end = at("the partition's end", &|a, i| {
        a == ["sfdisk", "--wipe", "never", "--wipe-partitions", "never", "-N", "3", "/dev/vdz"] && i == Some(&format!(", {}\n", size / 512))
    });
    let new = at("the new partition", &|a, _| a.len() > 1 && a[..2] == ["sfdisk", "--append"]);
    assert!(info < hiberfil && hiberfil < journal && journal < dry && dry < real && real < end && end < new, "{:?}", f.calls);
    assert!(!f.calls.iter().any(|(a, _)| a[0] == "ntfsresize" && a.iter().any(|x| x == "--force" || x == "-f")), "never forced");
    // the partition: its start kept, its end where the plan put it, the file system as big; marked to be checked
    let c = f.disks[0].parts.iter().find(|q| q.n == 3).unwrap();
    assert_eq!((c.start, c.sectors * 512), (start_before, size));
    let n = c.ntfs.as_ref().unwrap();
    assert_eq!(n.size, size);
    assert!(n.dirty, "chkdsk runs at Windows' next start");
    // the new / right after it, in the room made
    let r = f.disks[0].parts.iter().find(|q| q.n == 4).unwrap();
    assert_eq!((r.start * 512, r.sectors * 512), (start, 100 * fake::GB));
    assert_eq!(start_before * 512 + size, start, "Windows ends where the new partition starts");
    let out = plain(&f.out);
    let step = |n: &str| out.iter().position(|l| l.starts_with(&format!("STEP {n} "))).unwrap();
    let said = |text: &str| out.iter().position(|l| l.contains(text)).unwrap_or_else(|| panic!("{text}: {out:?}"));
    assert!(said("checking Windows' partition /dev/vdz3 before shrinking it") < step("2"));
    assert!(step("2") < said("shrinking Windows' partition /dev/vdz3"));
    assert!(said("Windows checks its disk the next time it starts") < step("3"));
    assert_eq!(out.last().unwrap(), "DONE");
}

/// A dry run that fails, or a shrink that fails, stops the install with ntfsresize's words before the partition table is
/// touched: nothing but sfdisk's reading of the table, no partition made, Windows' partition as it was.
#[test]
fn a_failing_dry_run_or_shrink_leaves_the_partition_table_untouched() {
    for (failing, said) in [
        (&["ntfsresize", "--no-action"][..], "Nothing on the disk was changed. ntfsresize's dry run said: failed (made up)"),
        (&["ntfsresize", "--no-progress-bar", "--size"][..], "The partition table wasn't changed. ntfsresize said: failed (made up)"),
    ] {
        let live = Live::new();
        let mut f = live.fake();
        f.disks[0] = Disk::windows_full("/dev/vdz");
        f.fail.push(failing.iter().map(|x| x.to_string()).collect());
        let before = format!("{:?}", f.disks[0]);
        let (p, _, _) = shrink_plan(100, &[]);
        assert_eq!(live.run(&mut f, &[], &p), 1, "{:?}", f.out);
        let error = f.out.iter().find(|l| l.starts_with("ERROR")).unwrap();
        assert!(error.contains(" shrink Windows' partition /dev/vdz3. ") && error.ends_with(said), "{error}");
        assert!(f.calls.iter().all(|(a, _)| a[0] != "sfdisk" || a[1] == "-J"), "{:?}", f.calls);
        // (the clean-up after a failure closes what might be open: cryptsetup close changes no disk)
        let made = |a: &[String]| a[0] == "wipefs" || a[0].starts_with("mkfs") || (a[0] == "cryptsetup" && a[1] != "close");
        assert!(!f.calls.iter().any(|(a, _)| made(a)), "{:?}", f.calls);
        assert_eq!(format!("{:?}", f.disks[0]), before, "Windows' partition and the table as they were");
        if failing[1] == "--no-action" {
            assert!(!f.calls.iter().any(|(a, _)| ntfsresize_resizes(a) && a[1] != "--no-action"), "no shrink after a failed dry run");
        }
    }
}

/// A Windows hibernated or shut down with Fast Startup on, its journal unclean or kept for a fast start, its volume marked to
/// be checked, or its partition mounted: step 1 refuses with the reason, and ntfsresize is never asked to resize.
#[test]
fn a_volume_windows_left_in_use_is_refused_before_anything_changes() {
    let mut hibr = b"HIBR".to_vec();
    hibr.resize(64 * 1024, 0);
    // what Windows left, how, and the reason given
    type Case = (&'static str, Box<dyn Fn(&mut fake::Partition)>, &'static str);
    let cases: [Case; 6] = [
        (
            "hibernated",
            Box::new(move |c| c.ntfs.as_mut().unwrap().hiberfil = Some(hibr.clone())),
            "Windows is hibernated or was shut down with Fast Startup on",
        ),
        (
            "fast start",
            Box::new(|c| c.ntfs.as_mut().unwrap().journal = fake::journal(140_000, (2, 0), true)),
            "Windows kept its disk open for a fast start",
        ),
        (
            "unclean",
            Box::new(|c| c.ntfs.as_mut().unwrap().journal = fake::journal(140_000, (1, 1), false)),
            "Windows wasn't shut down properly",
        ),
        ("dirty", Box::new(|c| c.ntfs.as_mut().unwrap().dirty = true), "Windows has marked it to be checked"),
        ("short hiberfil.sys", Box::new(|c| c.ntfs.as_mut().unwrap().hiberfil = Some(vec![0; 100])), "Windows is hibernated"),
        ("mounted", Box::new(|c| c.mounted = true), "/dev/vdz3 is in use (mounted)"),
    ];
    for (what, make, reason) in cases {
        let live = Live::new();
        let mut f = live.fake();
        f.disks[0] = Disk::windows_full("/dev/vdz");
        make(&mut f.disks[0].parts[2]);
        let (p, _, _) = shrink_plan(100, &[]);
        assert_eq!(live.run(&mut f, &[], &p), 1, "{what}: {:?}", f.out);
        let out = plain(&f.out);
        let error = out.iter().find(|l| l.starts_with("ERROR")).unwrap();
        assert!(error.contains(reason), "{what}: {error}");
        if what != "mounted" {
            assert!(error.starts_with("ERROR can't shrink Windows' partition /dev/vdz3 right now: "), "{what}: {error}");
        }
        assert!(!out.iter().any(|l| l.starts_with("STEP 2 ")), "{what}: stopped in step 1");
        assert!(!f.calls.iter().any(|(a, _)| ntfsresize_resizes(a)), "{what}: {:?}", f.calls);
        assert!(f.calls.iter().all(|(a, _)| a[0] != "sfdisk" || a[1] == "-J"), "{what}");
    }
    // a working Windows: shrunk (the same plan, nothing changed in it)
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows_full("/dev/vdz");
    assert_eq!(live.run(&mut f, &[], &shrink_plan(100, &[]).0), 0, "{:?}", f.out);
}

/// Windows keeps its used space and 20 GB (or a tenth) free: a plan that shrinks it further is refused in step 1 with the
/// numbers; one at exactly the smallest size goes through.
#[test]
fn windows_is_never_shrunk_below_what_it_keeps() {
    use install_system::ntfs;
    let d = Disk::windows_full("/dev/vdz");
    let c = &d.parts[2];
    let n = c.ntfs.as_ref().unwrap();
    // as the probe reads it: its used space in whole MB of 1,000,000
    let used = (n.used + 999_999) / 1_000_000 * 1_000_000;
    let smallest = ntfs::smallest(used, n.min);
    let used_all: Vec<(i128, i128)> = d.parts.iter().map(|q| (q.start * 512, q.sectors * 512)).collect();
    let room = ntfs::room(&used_all, d.size, (c.start * 512, c.sectors * 512), smallest);
    let most = room.most;
    // a MiB more for the new system than Windows can give
    let too_far = room.shrunk(most + fake::MIB);
    let create =
        format!(r#"[{{"id": "r", "start": {}, "size": {}, "kind": "linux"}}]"#, room.new_start(most + fake::MIB), most + fake::MIB);
    let shrink = format!(r#"{{"part": "/dev/vdz3", "size": {too_far}}}"#);
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = d.clone();
    assert_eq!(live.run(&mut f, &[], &manual_plan(&[("create", &create), ("shrink", &shrink)])), 1);
    assert!(
        f.out.contains(&format!(
            "ERROR Windows' partition /dev/vdz3 can't be shrunk below {} MB. Windows uses {} MB of it, and 20 GB or 10% of it stays free",
            smallest / fake::MIB,
            used / fake::MIB
        )),
        "{:?}",
        f.out
    );
    assert!(!f.calls.iter().any(|(a, _)| ntfsresize_resizes(a)));
    // all the room there is: Windows at its smallest
    let create = format!(r#"[{{"id": "r", "start": {}, "size": {most}, "kind": "linux"}}]"#, room.new_start(most));
    let shrink = format!(r#"{{"part": "/dev/vdz3", "size": {}}}"#, room.shrunk(most));
    let mut f = live.fake();
    f.disks[0] = d;
    assert_eq!(live.run(&mut f, &[], &manual_plan(&[("create", &create), ("shrink", &shrink)])), 0, "{:?}", f.out);
    assert_eq!(f.disks[0].parts[2].sectors * 512, room.shrunk(most));
    assert!(room.shrunk(most) >= smallest);
}

/// `--probe DISK`: the disk read as root (a FAT's free space, each NTFS partition's state), reading only; never as the live
/// user, and only a disk it could install onto.
#[test]
fn the_probe_reads_windows_partition_and_changes_nothing() {
    let live = Live::new();
    let mut f = live.fake();
    f.disks[0] = Disk::windows_full("/dev/vdz");
    assert_eq!(live.run(&mut f, &["--probe", "/dev/vdz"], ""), 0, "{:?}", f.out);
    let d = install_system::pyjson::loads(&f.out[0], 20).unwrap();
    assert_eq!(d.at("path").as_str(), Some("/dev/vdz"));
    let parts = d.at("partitions").as_list().unwrap();
    assert_eq!(parts[0].at("fs_free").whole(), Some(270 * fake::MIB), "the EFI partition's free space, read as root");
    assert_eq!(*parts[0].at("ntfs"), install_system::pyjson::Py::None);
    assert_eq!(*parts[0].at("windows_boot"), install_system::pyjson::Py::Bool(true), "Windows' boot manager on it (YGG-311)");
    assert_eq!(*parts[2].at("windows_boot"), install_system::pyjson::Py::None);
    let n = parts[2].at("ntfs");
    assert_eq!(n.at("used").whole(), Some((150 * fake::GB + 999_999) / 1_000_000 * 1_000_000));
    assert_eq!(n.at("min").whole(), Some(140 * fake::GB));
    assert_eq!(n.at("windows"), &install_system::pyjson::Py::Bool(true));
    assert_eq!(*n.at("refused"), install_system::pyjson::Py::None);
    // reading only: lsblk, and ntfsresize --info, ntfscat and ntfsls on Windows' partition
    for (a, _) in &f.calls {
        assert!(matches!(a[0].as_str(), "lsblk" | "findmnt" | "ntfsresize" | "ntfscat" | "ntfsls"), "{a:?}");
        assert!(a[0] != "ntfsresize" || a[1..] == ["--info", "--no-progress-bar", "/dev/vdz3"], "{a:?}");
    }
    // an EFI partition without Windows' boot manager, and one that cannot be read
    for (free, said) in [(Some(270 * fake::MIB), install_system::pyjson::Py::Bool(false)), (None, install_system::pyjson::Py::None)] {
        let mut f = live.fake();
        f.disks[0] = Disk::windows("/dev/vdz");
        f.disks[0].parts[0].files.retain(|(at, _)| !at.contains("Microsoft"));
        f.disks[0].parts[0].fat_free = free;
        assert_eq!(live.run(&mut f, &["--probe", "/dev/vdz"], ""), 0, "{:?}", f.out);
        let d = install_system::pyjson::loads(&f.out[0], 20).unwrap();
        assert_eq!(*d.at("partitions").as_list().unwrap()[0].at("windows_boot"), said);
    }
    // a hibernated Windows: the reason, in words
    let mut f = live.fake();
    f.disks[0] = Disk::windows_full("/dev/vdz");
    f.disks[0].parts[2].ntfs.as_mut().unwrap().hiberfil = Some(b"HIBR".repeat(1024));
    assert_eq!(live.run(&mut f, &["--probe", "/dev/vdz"], ""), 0);
    let d = install_system::pyjson::loads(&f.out[0], 20).unwrap();
    let refused = d.at("partitions").as_list().unwrap()[2].at("ntfs").at("refused").as_str().unwrap().to_string();
    assert!(refused.starts_with("Windows is hibernated or was shut down with Fast Startup on"), "{refused}");
    // as the live user: nothing run
    let mut f = live.fake();
    f.euid = 1000;
    assert_eq!(live.run(&mut f, &["--probe", "/dev/vdz"], ""), 1);
    assert_eq!(f.out, ["ERROR yggdrasil-install-system --probe needs root"]);
    assert!(f.calls.is_empty());
    // the live USB, or no disk at all
    for disk in ["/dev/sdy", "/dev/nope"] {
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, &["--probe", disk], ""), 2);
        assert_eq!(f.out, [format!("ERROR {disk} isn't a disk you can install on")]);
        assert!(!f.calls.iter().any(|(a, _)| a[0].starts_with("ntfs")));
    }
}

/// YGG-298: the window killed during the disk part. Its end of standard input closes, and so does its end of standard
/// output: every line the program writes from then on fails as a write to a closed pipe does. The install still stops before
/// its next step and cleans up: the new system unmounted and its encryption closed, nothing copied.
#[test]
fn a_window_killed_during_the_disk_part_still_leaves_the_disk_unmounted() {
    use std::io::Write;
    let live = Live::new();
    let mut f = live.fake();
    let full = plan_with(&[("encrypt", "true"), ("encrypt_password", &format!("\"{DISK_PW}\""))]);
    let (ours, mut window) = std::os::unix::net::UnixStream::pair().unwrap();
    window.write_all(format!("{}\n", first_part(&full)).as_bytes()).unwrap();
    f.hang_up = Some(("mkfs.btrfs".into(), window));
    f.output_closes_with_hang_up = true;
    let code = live.run_from(&mut f, Box::new(ours));
    assert!(f.output_closed, "the output was closed mid-step");
    assert_eq!(code, 1, "{:?} {:?}", f.out, f.err);
    assert!(f.program_calls("unsquashfs").is_empty(), "nothing copied, no unsquashfs started");
    let tail: Vec<&Vec<String>> = f.calls.iter().rev().take(2).map(|(a, _)| a).collect();
    assert_eq!(tail[1], &["umount", "-R", &live.target()], "unmounted last");
    assert_eq!(tail[0], &["cryptsetup", "close", "example-root"]);
}

/// YGG-299: one install at a time, with two processes. Another install (this test program again, running only the holder
/// below) holds the install's lock: a second install refuses with a plain message before any program runs, and so does the
/// window's check before the disk work (--preflight). Once the holder is killed, as a crash would end it, the lock is free at
/// once and the install runs.
#[test]
fn a_second_install_refuses_while_the_first_runs() {
    use std::io::BufRead;
    let live = Live::new();
    let mut holder = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "an_install_lock_holder_for_the_test_beside_it", "--nocapture", "--test-threads=1"])
        .env("YGGDRASIL_INSTALL_LOCK_HOLDER", &live.host.install_lock)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = std::io::BufReader::new(holder.stdout.take().unwrap());
    let mut line = String::new();
    while line.trim() != "lock held" {
        line.clear();
        assert!(said.read_line(&mut line).unwrap() > 0, "the holder ended without taking the lock");
    }
    let refusal = install_system::lock::already_running(Some(holder.id()));
    for args in [&[][..], &["--preflight"][..]] {
        let mut f = live.fake();
        assert_eq!(live.run(&mut f, args, &plan().dumps()), 1, "{args:?}");
        assert_eq!(f.out, [format!("ERROR {refusal}")], "{args:?}");
        assert!(f.calls.is_empty(), "{args:?}: nothing ran: {:?}", f.calls);
    }
    holder.kill().unwrap();
    holder.wait().unwrap();
    let mut f = live.fake();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    // (a process this test binary starts meanwhile may hold a copy of the lock until its exec: a moment)
    while install_system::lock::holder(&live.host.install_lock).is_some() {
        assert!(std::time::Instant::now() < until, "the lock went with its holder");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(install_system::lock::holder(&live.host.install_lock).is_none(), "let go when the install ended");
}

/// The other process of the test above: takes the install's lock, says so, and holds it until killed. Run alone it does
/// nothing.
#[test]
fn an_install_lock_holder_for_the_test_beside_it() {
    use std::io::{Read, Write};
    let Some(path) = std::env::var_os("YGGDRASIL_INSTALL_LOCK_HOLDER") else { return };
    let install_system::lock::Taken::Ours(_held) = install_system::lock::take(&path.to_string_lossy()).unwrap() else {
        panic!("the lock was taken already")
    };
    println!("\nlock held");
    std::io::stdout().flush().unwrap();
    let _ = std::io::stdin().read_to_end(&mut vec![]);
}

// ------------------------------------------------ systemd-boot (YGG-443)

/// An OS that starts through systemd-boot (`boot_loader = systemd-boot`, and the integration file's `more` lines): its image's
/// presets make UKIs where the menu finds them, and it has systemd-boot's program (fake::Fake::uki_presets).
fn on_systemd_boot(more: &str) -> (Live, fake::Fake) {
    let live = Live::new();
    let conf = live.dir.path("share/integrations/example-installer.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, format!("{text}boot_loader = systemd-boot\n{more}")).unwrap();
    let mut f = live.fake();
    f.uki_presets("example");
    (live, f)
}

/// The made-up OS as it is, which starts through GRUB.
fn on_grub() -> (Live, fake::Fake) {
    let live = Live::new();
    let f = live.fake();
    (live, f)
}

/// The programs run inside the new system, from the program's own name on (the chroot and search path left out).
fn run_inside(f: &fake::Fake) -> Vec<String> {
    f.calls.iter().filter(|(a, _)| a[0] == "chroot").map(|(a, _)| a[4..].join(" ")).collect()
}

/// Every file under a folder of the new system (its path below that folder) and its text.
fn files_under(live: &Live, dir: &str) -> Vec<(String, String)> {
    let root = format!("{}/{dir}/", live.target());
    let mut found = vec![];
    let mut todo = vec![std::path::PathBuf::from(&root)];
    while let Some(p) = todo.pop() {
        if p.is_dir() {
            todo.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
        } else {
            found.push((p.strip_prefix(&root).unwrap().display().to_string(), std::fs::read_to_string(&p).unwrap()));
        }
    }
    found.sort();
    found
}

/// The line every start-up image of the made-up install carries: the OS's options, / by its file system's UUID, btrfs's @.
const SD_CMDLINE: &str = "quiet root=UUID=UUID-OF-_dev_vdz2 rootflags=subvol=@ rw\n";
const SD_LOADER_CONF: &str = "timeout 2\neditor no\ndefault example-*.efi\n";
const SD_ENTRY: &str = "\\EFI\\systemd\\systemd-bootx64.efi";

/// The whole disk: a 2 GiB EFI partition that is /boot, bootctl before the image builds (no firmware variable before the
/// click), the menu's settings, the update unit, and systemd-boot's firmware entry; nothing of GRUB's.
#[test]
fn with_systemd_boot_the_whole_disk_starts_from_a_2_gib_efi_partition() {
    use std::os::unix::fs::PermissionsExt;
    let (live, mut f) = on_systemd_boot("");
    let grub_before = fake::medium().into_iter().find(|(p, _)| p == "etc/default/grub").unwrap().1;
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let layout = f.program_calls("sfdisk").iter().find(|(a, _)| a[1] == "--wipe").and_then(|(_, stdin)| stdin.clone()).unwrap();
    assert_eq!(layout, "label: gpt\nsize=2GiB, type=uefi, name=EFI\ntype=linux, name=Example\n");
    let fstab = live.read("etc/fstab");
    assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz1 /boot vfat umask=0077 0 2\n"), "{fstab}");
    assert!(!fstab.contains("/boot/efi"), "{fstab}");
    assert!(f.calls.iter().any(|(a, _)| *a == ["mount".to_string(), "/dev/vdz1".into(), format!("{}/boot", live.target())]));
    assert_eq!(live.read("etc/kernel/cmdline"), SD_CMDLINE);
    let mode = std::fs::metadata(format!("{}/etc/kernel/cmdline", live.target())).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);
    // bootctl inside the new system, with no firmware variable, and the menu's settings; then the images, together
    let jobs: Vec<Vec<String>> = f.together[0].iter().map(|job| job.iter().map(|a| a[4..].join(" ")).collect()).collect();
    assert_eq!(jobs, [["mkinitcpio -p linux"], ["mkinitcpio -p linux-lts"]]);
    let inside = run_inside(&f);
    let first = inside.iter().position(|c| c.starts_with("bootctl")).unwrap();
    assert_eq!(
        inside[first..first + 4],
        [
            "bootctl install --esp-path=/boot --variables=no --random-seed=no --make-entry-directory=no",
            "systemctl enable systemd-boot-update.service",
            "mkinitcpio -p linux",
            "mkinitcpio -p linux-lts"
        ]
    );
    for grub in ["grub-install", "grub-mkconfig"] {
        assert!(!inside.iter().any(|c| c.starts_with(grub)), "{grub}: {inside:?}");
    }
    assert_eq!(live.read("etc/default/grub"), grub_before, "GRUB's settings as the image has them");
    assert_eq!(live.read("boot/loader/loader.conf"), SD_LOADER_CONF);
    assert_eq!(live.read("boot/EFI/systemd/systemd-bootx64.efi"), fake::SYSTEMD_BOOT_TEXT);
    assert_eq!(live.read("boot/EFI/Linux/example-linux.efi"), "MZ linux's unified kernel image\n");
    assert!(inside.contains(&"systemctl enable systemd-boot-update.service".to_string()), "{inside:?}");
    let parts: Vec<String> =
        timing_of(&live, &f).at("parts").as_list().unwrap().iter().map(|p| p.at("name").as_str().unwrap().into()).collect();
    for part in ["boot loader (bootctl)", "start-up images", "start-up images (mkinitcpio)"] {
        assert!(parts.iter().any(|p| p == part), "{part}: {parts:?}");
    }
    // the firmware's entry for systemd-boot on the new EFI partition, after the click
    let writes = f.nvram_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(&writes[0].0[4..], ["efibootmgr", "-q", "-c", "-d", "/dev/vdz", "-p", "1", "-w", "-L", "Example", "-l", SD_ENTRY]);
    assert!(f.nvram.last().unwrap().ends_with(&format!("HD(1,GPT,PARTUUID-OF-_dev_vdz1)/{SD_ENTRY}")), "{:?}", f.nvram);
    assert!(!std::path::Path::new(&format!("{}/etc/grub.d/26_windows", live.target())).exists());
    assert!(!f.out.iter().any(|l| l.contains("Windows")), "{:?}", f.out);
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
}

/// The command line is in place before anything in the new system can build an image (the OS's clean-up may), and for every
/// image built in step 7; a word of the live medium's in the OS's options stops the install before either. GRUB's installs
/// get no such file.
#[test]
fn the_command_line_comes_before_any_image() {
    let (live, mut f) = on_systemd_boot("");
    f.watch.push(("/usr/local/bin/example-install-cleanup".into(), "etc/kernel/cmdline".into()));
    f.watch.push(("mkinitcpio".into(), "etc/kernel/cmdline".into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let line = Some(SD_CMDLINE.to_string());
    assert_eq!(
        f.seen,
        [
            ("/usr/local/bin/example-install-cleanup".to_string(), line.clone()),
            ("mkinitcpio".to_string(), line.clone()),
            ("mkinitcpio".to_string(), line)
        ]
    );
    for word in ["archisobasedir=x", "archisolabel=EXAMPLE", "copytoram", "copytoram=y"] {
        let (live, mut f) = on_systemd_boot(&format!("kernel_options = quiet {word}\n"));
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1, "{word}");
        assert_eq!(
            f.out.last().unwrap(),
            &format!(
                "ERROR the kernel options contain {word}, which belongs to the installer. The installed system would look for the USB \
                 stick every time it starts"
            )
        );
        assert!(f.program_calls("/usr/local/bin/example-install-cleanup").is_empty() && f.program_calls("mkinitcpio").is_empty());
        assert!(!std::path::Path::new(&format!("{}/etc/kernel/cmdline", live.target())).exists());
    }
    let live = Live::new();
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(!std::path::Path::new(&format!("{}/etc/kernel/cmdline", live.target())).exists(), "GRUB's line is its own");
}

/// Presets that make no UKI where loader.conf's default finds it, or whose image has no folder to go in, stop the install
/// before any image is built.
#[test]
fn presets_that_make_no_uki_stop_before_any_build() {
    let none = "ERROR the system's startup presets don't create a unified kernel image";
    let uki_needed = format!("{none}: linux.preset doesn't have a default_uki at /boot/EFI/Linux/example-<kernel>.efi");
    let image = "default_image=\"/var/lib/example/boot/initramfs-linux.img\"\n";
    for (preset, said) in [
        (Some("PRESETS=('default')\n".into()), uki_needed.clone()),
        (Some("PRESETS=('default')\n#default_uki=\"/boot/EFI/Linux/example-linux.efi\"\n".into()), uki_needed.clone()),
        (Some(format!("PRESETS=('default')\n#{image}")), uki_needed.clone()),
        (Some(format!("{image}default_uki=\"/boot/EFI/Linux/arch-linux.efi\"\n")), uki_needed.clone()),
        (Some(format!("{image}default_uki=\"/efi/EFI/Linux/example-linux.efi\"\n")), uki_needed.clone()),
        (Some(format!("{image}default_uki=\"/boot/EFI/Linux/example-linux.img\"\n")), uki_needed.clone()),
        (Some(format!("{image}default_uki=\"/boot/EFI/Linux/example-x/linux.efi\"\n")), uki_needed.clone()),
        (
            Some("default_image=\"/var/lib/nowhere/initramfs-linux.img\"\ndefault_uki=\"/boot/EFI/Linux/example-linux.efi\"\n".into()),
            "ERROR the startup preset linux.preset puts its image in /var/lib/nowhere, which doesn't exist".into(),
        ),
        (
            Some("default_image=\"/var/lib/nowhere/initramfs-linux.img\"\n".into()),
            "ERROR the startup preset linux.preset puts its image in /var/lib/nowhere, which doesn't exist".into(),
        ),
        (None, format!("{none}: /etc/mkinitcpio.d doesn't have any")),
    ] {
        let (live, mut f) = on_systemd_boot("");
        f.medium.retain(|(p, _)| p != "etc/mkinitcpio.d/linux.preset" && (preset.is_some() || !p.starts_with("etc/mkinitcpio.d/")));
        if let Some(text) = &preset {
            f.medium.push(("etc/mkinitcpio.d/linux.preset".into(), text.clone()));
        }
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1, "{preset:?}");
        assert_eq!(f.out.last().unwrap(), &said, "{preset:?}");
        let inside = run_inside(&f);
        assert!(!inside.iter().any(|c| c.starts_with("mkinitcpio") || c.starts_with("bootctl")), "{preset:?}: {inside:?}");
    }
}

/// bootctl in a chroot may exit 0 having done nothing (--graceful): systemd-boot's program must be on the EFI partition and
/// be the new system's (not one that was there before), or the install stops before the account; a bootctl that fails stops
/// it too.
#[test]
fn a_bootctl_that_put_nothing_there_stops_the_install() {
    for older in [None, Some("MZ an older systemd-boot\n")] {
        let (live, mut f) = on_systemd_boot("");
        f.answers.push((vec!["bootctl".into()], String::new()));
        if let Some(older) = older {
            f.medium.push(("boot/EFI/systemd/systemd-bootx64.efi".into(), older.into()));
        }
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
        assert_eq!(
            f.out.last().unwrap(),
            "ERROR systemd-boot isn't on the EFI partition (EFI/systemd/systemd-bootx64.efi is missing or isn't the new system's)",
            "{older:?}"
        );
        assert!(f.program_calls("useradd").is_empty() && f.program_calls("efibootmgr").is_empty());
        assert!(!std::path::Path::new(&format!("{}/boot/loader/loader.conf", live.target())).exists());
    }
    let (live, mut f) = on_systemd_boot("");
    f.fail.push(vec!["bootctl".into()]);
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR bootctl install --esp-path=/boot failed: failed (made up)");
    assert!(f.program_calls("mkinitcpio").is_empty() && f.program_calls("useradd").is_empty());
}

/// As with GRUB: systemd-boot goes onto the EFI partition before the Install click, and the firmware's entries change only
/// after it.
#[test]
fn with_systemd_boot_the_firmware_entry_waits_for_the_install_click() {
    let (live, mut f) = on_systemd_boot("");
    let before = f.nvram.clone();
    let full = plan().dumps();
    assert_eq!(live.run(&mut f, &[], &format!("{}\n{full}\n", first_part(&full))), 0, "{:?}", f.out);
    let (click, at_ready) = f.at_ready.clone().expect("READY");
    assert_eq!(at_ready, before, "nothing written to the firmware before the Install click");
    let early: Vec<String> = f.calls[..click].iter().filter(|(a, _)| a[0] == "chroot").map(|(a, _)| a[4].clone()).collect();
    assert!(early.contains(&"bootctl".to_string()) && !early.contains(&"efibootmgr".to_string()), "{early:?}");
    let write = f.calls.iter().position(|(a, _)| a.get(4).map(String::as_str) == Some("efibootmgr") && a.contains(&"-c".to_string()));
    assert!(write.unwrap() > click);
    assert_eq!(f.nvram.len(), before.len() + 1);
    assert_eq!(f.nvram[..before.len()], before[..], "the other entries as they were");
}

/// systemd-boot's file has the same path on every EFI partition: only an entry that names this one (its PARTUUID) is ours.
#[test]
fn only_an_entry_on_our_efi_partition_is_left_as_it_is() {
    // another disk's systemd-boot: ours is written all the same
    let (live, mut f) = on_systemd_boot("");
    f.nvram.push(format!("Boot0001* Linux Boot Manager\tHD(1,GPT,PARTUUID-OF-_dev_sdx1)/{SD_ENTRY}"));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(f.nvram_writes().len(), 1);
    assert!(f.calls.iter().any(|(a, _)| *a == ["blkid", "-s", "PARTUUID", "-o", "value", "/dev/vdz1"]));
    // one on this EFI partition (its case changed by the firmware): left as it is
    let (live, mut f) = on_systemd_boot("");
    f.nvram.push("Boot0001* Example\tHD(1,GPT,partuuid-of-_dev_vdz1)/\\EFI\\SYSTEMD\\SYSTEMD-BOOTX64.EFI".into());
    let before = f.nvram.clone();
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert!(f.nvram_writes().is_empty());
    assert_eq!(f.nvram, before);
    assert!(f.out.contains(&format!("INFO the firmware already has a boot entry for {SD_ENTRY}, so it's kept as it is")), "{:?}", f.out);
}

/// Beside Windows: the boot partition (XBOOTLDR) and / are the only partitions made; Windows' EFI partition is /efi and gets
/// only systemd-boot's program, its marker and its settings (no bootctl, which would replace Windows' fallback copy), every
/// file of Windows' as it was; systemd-boot lists Windows by itself, so there is no GRUB script, and one line says so.
#[test]
fn with_systemd_boot_beside_windows_a_boot_partition_and_windows_efi_partition_as_it_is() {
    let (live, mut f) = on_systemd_boot("");
    f.disks[0] = Disk::windows("/dev/vdz");
    assert_eq!(live.run(&mut f, &[], &sd_beside_windows()), 0, "{:?}", f.out);
    let made: Vec<String> = f.program_calls("sfdisk").iter().filter(|(a, _)| a[1] == "--append").map(|(_, i)| i.clone().unwrap()).collect();
    assert_eq!(made.len(), 2, "{made:?}");
    assert!(made[0].contains("type=BC13C2FF-59E6-4262-A352-B275FD6F7172"), "the boot partition first, XBOOTLDR's type: {made:?}");
    assert!(made[1].contains("type=linux"), "{made:?}");
    assert!(f.program_calls("wipefs").is_empty() && f.program_calls("sfdisk").iter().all(|(a, _)| a[1] != "--part-type"));
    let fstab = live.read("etc/fstab");
    assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz1 /efi vfat umask=0077 0 2\n"), "{fstab}");
    assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz4 /boot vfat umask=0077 0 2\n"), "{fstab}");
    assert!(fstab.contains("UUID=UUID-OF-_dev_vdz5 / btrfs"), "{fstab}");
    assert_eq!(live.read("etc/kernel/cmdline"), "quiet root=UUID=UUID-OF-_dev_vdz5 rootflags=subvol=@ rw\n");
    assert_eq!(f.program_calls("mkfs.vfat").iter().map(|(a, _)| a.last().unwrap().as_str()).collect::<Vec<_>>(), ["/dev/vdz4"]);
    assert!(f.program_calls("bootctl").is_empty(), "no bootctl install on Windows' EFI partition");
    // Windows' EFI partition: its files as they were, and systemd-boot's program, its marker and its settings beside them
    let mut expected: Vec<(String, String)> = fake::windows_esp_files();
    expected.extend([
        ("EFI/systemd/systemd-bootx64.efi".to_string(), fake::SYSTEMD_BOOT_TEXT.to_string()),
        ("loader/entries.srel".into(), "type1\n".into()),
        ("loader/loader.conf".into(), SD_LOADER_CONF.into()),
    ]);
    expected.sort();
    assert_eq!(files_under(&live, "efi"), expected);
    for (a, _) in &f.calls {
        assert!(!a.iter().any(|x| x == "/dev/vdz2" || x == "/dev/vdz3"), "{a:?}");
        if a.iter().any(|x| x == "/dev/vdz1") {
            assert!(
                a[0] == "blkid"
                    || a[..2] == ["fsck.fat", "-a"]
                    || (a[0] == "timeout" && a[2..4] == ["fsck.fat", "-n"])
                    || (a[0] == "mount" && a.len() == 3),
                "{a:?}"
            );
        }
    }
    let windows: Vec<&String> = f.out.iter().filter(|l| l.contains("Windows")).collect();
    assert_eq!(
        windows,
        ["INFO Windows' boot manager is on the EFI partition /dev/vdz1, so Windows is in the boot menu (hold the space bar while your \
          computer starts)"]
    );
    assert!(!std::path::Path::new(&format!("{}/etc/grub.d/26_windows", live.target())).exists());
    let writes = f.nvram_writes();
    assert_eq!(&writes[0].0[4..], ["efibootmgr", "-q", "-c", "-d", "/dev/vdz", "-p", "1", "-w", "-L", "Example", "-l", SD_ENTRY]);
}

/// An EFI partition kept that an earlier install of the same OS used: its UKIs, its snapshot entries (their sort-key is the
/// OS's) and the files they name go (one line says which), after the Install click: until then the EFI partition is as it
/// was, since another system may start from it. Another system's files stay, its snapshot entries and their files too; its
/// loader.conf is kept once beside ours, and systemd-boot's program is the new system's.
#[test]
fn an_earlier_install_s_start_up_files_go_from_a_kept_efi_partition() {
    let (live, mut f) = on_systemd_boot("");
    f.disks[0] = Disk::windows("/dev/vdz");
    let earlier = [
        ("EFI/Linux/example-linux.efi", "MZ an earlier Example"),
        ("EFI/Linux/example-linux-lts.efi", "MZ an earlier Example"),
        ("EFI/Linux/arch-linux.efi", "MZ another system"),
        ("loader/entries/snapshot-3-linux.conf", "title an earlier snapshot\nsort-key example-snapshot-3\nuki /snapshots/3/linux.efi\n"),
        (
            "loader/entries/snapshot-7-otheros.conf",
            "title another system's snapshot\nsort-key otheros-snapshot-7\nuki /snapshots/7/otheros.efi\n",
        ),
        // out of the menu: both were hibernated last
        (
            "loader/entries/snapshot-4-linux.conf.hibernated",
            "title an earlier snapshot\nsort-key example-snapshot-older\nversion 4\nuki /snapshots/4-linux.efi\n",
        ),
        (
            "loader/entries/snapshot-8-linux.conf.hibernated",
            "title another system's snapshot\nsort-key otheros-snapshot-older\nversion 8\nuki /snapshots/8-linux.efi\n",
        ),
        ("snapshots/4-linux.efi", "MZ an earlier snapshot"),
        ("snapshots/8-linux.efi", "MZ another system's snapshot"),
        ("loader/entries/arch.conf", "title another system\n"),
        ("snapshots/3/linux.efi", "MZ an earlier snapshot"),
        ("snapshots/7/otheros.efi", "MZ another system's snapshot"),
        ("loader/loader.conf", "default arch-*.efi\n"),
        ("EFI/systemd/systemd-bootx64.efi", "MZ an older systemd-boot"),
    ];
    f.disks[0].parts[0].files.extend(earlier.iter().map(|(p, t)| (p.to_string(), t.to_string())));
    // during the image builds and after the click (the account), before step 9: as they were
    for program in ["mkinitcpio", "useradd"] {
        for path in ["efi/EFI/Linux/example-linux.efi", "efi/loader/entries/snapshot-3-linux.conf", "efi/loader/loader.conf"] {
            f.watch.push((program.into(), path.into()));
        }
    }
    let full = sd_beside_windows();
    assert_eq!(live.run(&mut f, &[], &format!("{}\n{full}\n", first_part(&full))), 0, "{:?}", f.out);
    assert!(f.at_ready.is_some(), "a two-part plan");
    assert_eq!(f.seen.len(), 9, "{:?}", f.seen);
    assert!(f.seen.iter().all(|(_, s)| s.is_some()), "nothing there changed before step 9: {:?}", f.seen);
    assert!(f.seen.iter().any(|(_, s)| s.as_deref() == Some("default arch-*.efi\n")));
    let on_esp: Vec<String> = files_under(&live, "efi").into_iter().map(|(p, _)| p).collect();
    for gone in [
        "EFI/Linux/example-linux.efi",
        "EFI/Linux/example-linux-lts.efi",
        "loader/entries/snapshot-3-linux.conf",
        "loader/entries/snapshot-4-linux.conf.hibernated",
        "snapshots/4-linux.efi",
    ] {
        assert!(!on_esp.iter().any(|p| p == gone), "{gone}: {on_esp:?}");
    }
    assert!(!std::path::Path::new(&format!("{}/efi/snapshots/3", live.target())).exists(), "its emptied folder too");
    for stays in [
        "EFI/Linux/arch-linux.efi",
        "loader/entries/arch.conf",
        "loader/entries/snapshot-7-otheros.conf",
        "snapshots/7/otheros.efi",
        "loader/entries/snapshot-8-linux.conf.hibernated",
        "snapshots/8-linux.efi",
    ] {
        assert!(on_esp.iter().any(|p| p == stays), "{stays}: {on_esp:?}");
    }
    assert!(
        f.out.contains(
            &"INFO removing an earlier Example installation's startup files from the EFI partition: EFI/Linux/example-linux-lts.efi, \
          EFI/Linux/example-linux.efi, loader/entries/snapshot-3-linux.conf, loader/entries/snapshot-4-linux.conf.hibernated, \
          snapshots/3/linux.efi, snapshots/4-linux.efi"
                .to_string()
        ),
        "{:?}",
        f.out
    );
    assert_eq!(live.read("efi/loader/loader.conf"), SD_LOADER_CONF);
    assert_eq!(live.read("efi/loader/loader.conf.before-example"), "default arch-*.efi\n");
    assert!(f.out.contains(
        &"INFO the EFI partition's loader.conf is replaced. The old one is kept as loader/loader.conf.before-example".to_string()
    ));
    assert_eq!(live.read("efi/EFI/systemd/systemd-bootx64.efi"), fake::SYSTEMD_BOOT_TEXT);
    assert!(!on_esp.iter().any(|p| p.ends_with(".part")), "{on_esp:?}");
    // a second install keeps the first copy of the other system's settings
    let (live, mut f) = on_systemd_boot("");
    f.disks[0] = Disk::windows("/dev/vdz");
    f.disks[0].parts[0].files.push(("loader/loader.conf".into(), SD_LOADER_CONF.into()));
    f.disks[0].parts[0].files.push(("loader/loader.conf.before-example".into(), "default arch-*.efi\n".into()));
    assert_eq!(live.run(&mut f, &[], &sd_beside_windows()), 0, "{:?}", f.out);
    assert_eq!(live.read("efi/loader/loader.conf.before-example"), "default arch-*.efi\n");
    assert!(!f.out.iter().any(|l| l.contains("loader.conf is replaced") || l.contains("an earlier")), "{:?}", f.out);
}

/// An existing partition chosen as the boot partition and formatted gets XBOOTLDR's type, as one chosen as the EFI partition
/// gets the EFI type: systemd-boot and bootctl find it by its type, so a failure to set it stops the install.
#[test]
fn an_existing_partition_formatted_as_boot_gets_xbootldrs_type() {
    let (live, mut f) = on_systemd_boot("");
    f.disks[0] = Disk::windows("/dev/vdz");
    f.disks[0].parts.push(fake::Partition {
        n: 4,
        start: 322122547200 / 512,
        sectors: 1073741824 / 512,
        fstype: "vfat".into(),
        efi: false,
        mounted: false,
        fat_free: None,
        files: vec![],
        ntfs: None,
    });
    let p = manual_plan(&[
        ("create", r#"[{"id": "r", "start": 323196289024, "size": 161061273600, "kind": "linux"}]"#),
        (
            "use",
            r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}, {"part": "/dev/vdz4", "mount": "/boot", "format": "vfat"},
                {"part": "new:r", "mount": "/", "format": "btrfs"}]"#,
        ),
    ]);
    let disk = f.disks.clone();
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let typed: Vec<&Vec<String>> = f.program_calls("sfdisk").into_iter().map(|(a, _)| a).filter(|a| a[1] == "--part-type").collect();
    assert_eq!(typed, [&["sfdisk", "--part-type", "/dev/vdz", "4", "BC13C2FF-59E6-4262-A352-B275FD6F7172"].map(String::from).to_vec()]);
    let (live, mut f) = on_systemd_boot("");
    f.disks = disk;
    f.fail.push(vec!["sfdisk".into(), "--part-type".into()]);
    assert_eq!(live.run(&mut f, &[], &p), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR sfdisk --part-type /dev/vdz failed: failed (made up)");
    assert!(f.program_calls("mkfs.vfat").is_empty(), "nothing formatted");
}

/// An EFI partition and a boot partition both made now (chosen by hand): the EFI partition is /efi and bootctl installs onto it
/// with /boot as the boot partition, the fallback copy too; the UKIs are on the boot partition, and nothing is said of an
/// earlier install. A hand-written plan whose new /boot is of another kind is refused before anything changes.
#[test]
fn an_efi_partition_and_a_boot_partition_both_made_now() {
    let creates = |boot_kind: &str| {
        format!(
            r#"[{{"id": "e", "start": 1048576, "size": 536870912, "kind": "efi"}},
                {{"id": "b", "start": 537919488, "size": 1073741824, "kind": "{boot_kind}"}},
                {{"id": "r", "start": 1611661312, "size": 107374182400, "kind": "linux"}}]"#
        )
    };
    let uses = r#"[{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:b", "mount": "/boot", "format": "vfat"},
                   {"part": "new:r", "mount": "/", "format": "btrfs"}]"#;
    let p = manual_plan(&[("new_table", "true"), ("create", &creates("xbootldr")), ("use", uses)]);
    let (live, mut f) = on_systemd_boot("");
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let made: Vec<String> = f.program_calls("sfdisk").iter().filter(|(a, _)| a[1] == "--append").map(|(_, i)| i.clone().unwrap()).collect();
    assert!(made[0].ends_with("type=uefi\n") && made[1].ends_with("type=BC13C2FF-59E6-4262-A352-B275FD6F7172\n"), "{made:?}");
    assert_eq!(
        run_inside(&f).iter().find(|c| c.starts_with("bootctl")).unwrap(),
        "bootctl install --esp-path=/efi --boot-path=/boot --variables=no --random-seed=no --make-entry-directory=no"
    );
    let fstab = live.read("etc/fstab");
    assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz1 /efi vfat umask=0077 0 2\n"), "{fstab}");
    assert!(fstab.contains("\nUUID=UUID-OF-_dev_vdz2 /boot vfat umask=0077 0 2\n"), "{fstab}");
    assert_eq!(live.read("efi/loader/loader.conf"), SD_LOADER_CONF);
    assert_eq!(live.read("efi/EFI/systemd/systemd-bootx64.efi"), fake::SYSTEMD_BOOT_TEXT);
    assert_eq!(live.read("efi/EFI/BOOT/BOOTX64.EFI"), fake::SYSTEMD_BOOT_TEXT);
    assert_eq!(live.read("boot/EFI/Linux/example-linux.efi"), "MZ linux's unified kernel image\n");
    assert!(!std::path::Path::new(&format!("{}/boot/loader/loader.conf", live.target())).exists(), "loader.conf is the EFI partition's");
    assert!(!f.out.iter().any(|l| l.contains("an earlier") || l.contains("loader.conf is replaced")), "{:?}", f.out);
    assert_eq!(&f.nvram_writes()[0].0[4..], ["efibootmgr", "-q", "-c", "-d", "/dev/vdz", "-p", "1", "-w", "-L", "Example", "-l", SD_ENTRY]);
    // its /boot made as a plain Linux partition: systemd-boot would not find it
    let (live, mut f) = on_systemd_boot("");
    let p = manual_plan(&[("new_table", "true"), ("create", &creates("linux")), ("use", uses)]);
    assert_eq!(live.run(&mut f, &[], &p), 2);
    assert_eq!(f.out.last().unwrap(), "ERROR a new partition for /boot has to be of kind xbootldr, and one of that kind is only for /boot");
    assert!(devices_touched(&f).is_empty(), "{:?}", f.calls);
}

/// A preset whose PRESETS leave out `default` builds no UKI, and mkinitcpio exits 0 all the same: the install stops before the
/// account, as the new system would not be in the menu.
#[test]
fn a_preset_that_builds_no_uki_stops_the_install() {
    let (live, mut f) = on_systemd_boot("");
    for (path, text) in f.medium.iter_mut() {
        if path == "etc/mkinitcpio.d/linux-lts.preset" {
            *text = text.replace("PRESETS=('default')", "PRESETS=('fallback')");
        }
    }
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(
        f.out.last().unwrap(),
        "ERROR the startup preset linux-lts.preset didn't create a unified kernel image at /boot/EFI/Linux/example-linux-lts.efi"
    );
    assert_eq!(f.program_calls("mkinitcpio").len(), 2, "after the builds");
    assert!(f.program_calls("useradd").is_empty() && f.nvram_writes().is_empty());
}

/// Presets that name only the start-up image, for an OS whose own hook after mkinitcpio's image makes the UKI (Labyrinth OS's
/// snapshot keeper): the images are looked for where the menu finds them, and the kernel's copy goes where the preset reads
/// it, on / and not in /boot. systemd-boot and the menu's settings are on the EFI
/// partition before the first build, since that hook asks the file system of /boot whether it is sound before it writes.
#[test]
fn the_os_s_own_hook_may_make_the_ukis() {
    let (live, mut f) = on_systemd_boot("");
    f.hook_presets("example");
    let copy = "var/lib/example/boot/vmlinuz-linux";
    for path in [copy, "boot/EFI/systemd/systemd-bootx64.efi", "boot/loader/loader.conf"] {
        f.watch.push(("mkinitcpio".into(), path.into()));
    }
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    let seen: Vec<&str> = f.seen.iter().map(|(_, s)| s.as_deref().unwrap_or("missing")).collect();
    assert_eq!(seen, ["the kernel\n", fake::SYSTEMD_BOOT_TEXT, SD_LOADER_CONF, "the kernel\n", fake::SYSTEMD_BOOT_TEXT, SD_LOADER_CONF]);
    assert!(f.out.contains(&format!("INFO the kernel copy /{copy} follows its package")), "{:?}", f.out);
    let boot: Vec<String> = files_under(&live, "boot").into_iter().map(|(p, _)| p).collect();
    assert!(!boot.iter().any(|p| p.contains("vmlinuz")), "{boot:?}");
    assert!(boot.contains(&"EFI/Linux/example-linux.efi".into()) && boot.contains(&"EFI/Linux/example-linux-lts.efi".into()), "{boot:?}");
    // beside Windows too: its EFI partition gets nothing before the Install click
    let (live, mut f) = on_systemd_boot("");
    f.hook_presets("example");
    f.disks[0] = Disk::windows("/dev/vdz");
    f.watch.push(("mkinitcpio".into(), "efi/EFI/systemd/systemd-bootx64.efi".into()));
    assert_eq!(live.run(&mut f, &[], &sd_beside_windows()), 0, "{:?}", f.out);
    assert!(f.seen.len() == 2 && f.seen.iter().all(|(_, s)| s.is_none()), "{:?}", f.seen);
    assert_eq!(live.read("boot/EFI/Linux/example-linux.efi"), "MZ linux's unified kernel image\n");
}

/// The same presets on an OS whose hook made nothing (it is not there), or failed and said why: the install stops before the
/// account, as the new system would not be in the menu.
#[test]
fn a_hook_that_made_no_uki_stops_the_install() {
    let (live, mut f) = on_systemd_boot("");
    f.hook_presets("example");
    f.uki_hook = None;
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(
        f.out.last().unwrap(),
        "ERROR the startup preset linux-lts.preset didn't create a unified kernel image at /boot/EFI/Linux/example-linux-lts.efi"
    );
    assert!(f.program_calls("useradd").is_empty() && f.nvram_writes().is_empty());
    let (live, mut f) = on_systemd_boot("");
    f.hook_presets("example");
    let says = "labyrinth-boot-keeper: /boot is not sound: nothing written\n";
    f.fail_saying.push((["mkinitcpio", "-p", "linux"].map(String::from).to_vec(), "==> Image generation successful\n", says));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(f.out.last().unwrap(), &format!("ERROR mkinitcpio -p linux failed: {}", says.trim_end()));
    assert!(f.program_calls("useradd").is_empty() && f.nvram_writes().is_empty());
}

/// Where a kernel's copy goes: where its preset reads it on systemd-boot (`default_kver` before `ALL_kver`, as mkinitcpio takes
/// them), and to /boot when the preset names a version, the package's own file, a path with `..` in it or nothing, or when
/// there is no preset; to /boot with GRUB whatever the preset says.
#[test]
fn a_kernel_s_copy_goes_where_its_preset_reads_it() {
    let own = "/var/lib/example/boot/k";
    let boot = "/boot/vmlinuz-linux";
    for (kver, place) in [
        (format!("ALL_kver='{own}'\n"), own),
        (format!("ALL_kver={boot}\ndefault_kver=\"{own}\"\n"), own),
        (format!("ALL_kver={own}\ndefault_kver={boot}\n"), boot),
        (format!("ALL_kver={own}\nfallback_kver={boot}\n"), own),
        ("ALL_kver=6.99-1-example\n".into(), boot),
        ("ALL_kver=/usr/lib/modules/6.99-1-example/vmlinuz\n".into(), boot),
        (format!("ALL_kver={own}/../../../../../k\n"), boot),
        (format!("#ALL_kver={own}\n"), boot),
    ] {
        let (live, mut f) = on_systemd_boot("");
        f.hook_presets("example");
        for (path, text) in f.medium.iter_mut().filter(|(p, _)| p == "etc/mkinitcpio.d/linux.preset") {
            let rest: String = text.lines().filter(|l| !l.starts_with("ALL_kver=")).map(|l| format!("{l}\n")).collect();
            *text = format!("{kver}{rest}");
            assert!(path.ends_with("linux.preset") && text.contains("default_image="));
        }
        assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{kver}: {:?}", f.out);
        let copied: Vec<&String> = f.out.iter().filter(|l| l.contains("follows its package")).collect();
        assert_eq!(copied, [&format!("INFO the kernel copy {place} follows its package")], "{kver}");
        assert_eq!(live.read(&place[1..]), "the kernel\n", "{kver}");
    }
    let live = Live::new();
    let mut f = live.fake();
    f.medium.retain(|(p, _)| p != "etc/mkinitcpio.d/linux.preset" && p != "boot/vmlinuz-linux");
    f.medium.push(("etc/mkinitcpio.d/linux.preset".into(), format!("ALL_kver={own}\nPRESETS=('default')\n")));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(live.read(&boot[1..]), "the kernel\n", "GRUB starts the kernel in /boot");
    assert!(!std::path::Path::new(&format!("{}{own}", live.target())).exists());
}

/// A kernel's copy on / may be read by all, as the package has it, whatever mode a new file of the program's gets; on FAT,
/// which refuses a mode of a file's own, none is set: on systemd-boot's /boot and on an EFI partition at /efi. GRUB's /boot is
/// on /. The test runs itself again in a process whose new files are its own only.
#[test]
fn a_kernel_s_copy_gets_a_mode_on_the_root_only() {
    use std::os::unix::fs::PermissionsExt;
    const AGAIN: &str = "INSTALL_SYSTEM_TEST_UMASK";
    if std::env::var_os(AGAIN).is_none() {
        let own = std::env::current_exe().unwrap();
        let r = std::process::Command::new("sh")
            .args(["-c", "umask 077; exec \"$0\" --exact a_kernel_s_copy_gets_a_mode_on_the_root_only"])
            .arg(own)
            .env(AGAIN, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&r.stdout);
        assert!(r.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    for (systemd_boot, place, plan, mode) in [
        (true, "/var/lib/example/boot/vmlinuz-linux", plan().dumps(), 0o644),
        (true, "/boot/vmlinuz-linux", plan().dumps(), 0o600),
        (true, "/boot/vmlinuz-linux", sd_beside_windows(), 0o600),
        (true, "/efi/vmlinuz-linux", sd_beside_windows(), 0o600),
        (false, "/boot/vmlinuz-linux", plan().dumps(), 0o644),
    ] {
        let (live, mut f) = if systemd_boot { on_systemd_boot("") } else { on_grub() };
        if plan == sd_beside_windows() {
            f.disks[0] = Disk::windows("/dev/vdz");
        }
        f.medium.retain(|(p, _)| p != "boot/vmlinuz-linux");
        for (_, text) in f.medium.iter_mut().filter(|(p, _)| p == "etc/mkinitcpio.d/linux.preset") {
            *text = text.replace("/boot/vmlinuz-linux", place);
        }
        assert_eq!(live.run(&mut f, &[], &plan), 0, "{place}: {:?}", f.out);
        assert_eq!(live.read(&place[1..]), "the kernel\n", "{place}");
        let is = std::fs::metadata(format!("{}{place}", live.target())).unwrap().permissions().mode() & 0o777;
        assert_eq!(is, mode, "{place}, systemd-boot: {systemd_boot}");
    }
}

// ------------------------------------------------ an encrypted disk on systemd-boot (YGG-454)

/// A plan (JSON text) with the disk encrypted, its password DISK_PW.
fn encrypted(full: &str) -> String {
    let mut p = install_system::pyjson::loads(full, 20).unwrap();
    if let install_system::pyjson::Py::Dict(d) = &mut p {
        d.insert("encrypt".into(), install_system::pyjson::loads("true", 20).unwrap());
        d.insert("encrypt_password".into(), install_system::pyjson::loads(&format!("\"{DISK_PW}\""), 20).unwrap());
    }
    p.dumps()
}

/// The install key's bytes, as the made-up computer makes them (System::random).
const INSTALL_KEY: u8 = 0x5a;
/// The install key's file as a watch reads it: from the new system's folder, beside which the live system's key folder is.
const KEY_SEEN_FROM_TARGET: &str = "../keys/crypto_keyfile.bin";

/// Every file of the new system that holds the install key's bytes.
fn files_with_the_key(live: &Live) -> Vec<String> {
    files_with(live, &[INSTALL_KEY; 4096])
}

/// Every file of the new system that holds these bytes, in order.
fn files_with(live: &Live, key: &[u8]) -> Vec<String> {
    let mut found = vec![];
    let mut todo = vec![std::path::PathBuf::from(live.target())];
    while let Some(p) = todo.pop() {
        if p.is_dir() && !p.is_symlink() {
            todo.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
        } else if std::fs::read(&p).is_ok_and(|b| b.windows(key.len()).any(|w| w == key)) {
            found.push(p.display().to_string());
        }
    }
    found.sort();
    found
}

/// The cryptsetup calls, each as its words, with "KEYS" for the folder in memory that has the key files.
fn crypt_calls(live: &Live, f: &fake::Fake) -> Vec<String> {
    f.program_calls("cryptsetup").iter().map(|(a, _)| a.join(" ").replace(&live.host.keys, "KEYS")).collect()
}

/// The system on /dev/vdz with a swap partition, and on /dev/vdy /home, /var and a second swap partition; encrypted.
fn encrypted_on_two_disks() -> String {
    encrypted(&two_disks(&[
        (
            "create",
            r#"[{"id": "e", "start": 1048576, "size": 2147483648, "kind": "efi"},
                {"id": "r", "start": 2148532224, "size": 107374182400, "kind": "linux"},
                {"id": "s", "start": 109522714624, "size": 4294967296, "kind": "swap"}]"#,
        ),
        (
            "more_disks",
            r#"[{"disk": "/dev/vdy", "new_table": true, "delete": [],
                 "create": [{"id": "h", "start": 1048576, "size": 107374182400, "kind": "linux"},
                            {"id": "v", "start": 107375230976, "size": 21474836480, "kind": "linux"},
                            {"id": "t", "start": 128850067456, "size": 4294967296, "kind": "swap"}]}]"#,
        ),
        (
            "use",
            r#"[{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:s", "mount": "swap", "format": "swap"},
                {"part": "new:h", "mount": "/home", "format": "ext4"}, {"part": "new:r", "mount": "/", "format": "btrfs"},
                {"part": "new:v", "mount": "/var", "format": "btrfs"}, {"part": "new:t", "mount": "swap", "format": "swap"}]"#,
        ),
    ]))
}

/// YGG-785: every partition that is formatted for an encrypted system is encrypted, whatever its disk, but for the EFI partition. Each has a
/// key file of its own that opens it from the opened / at each start, and the disk's password as a second way in; swap has the key alone.
/// Neither the lines in /etc/crypttab nor the key files are marked for the start-up image.
#[test]
fn every_partition_of_an_encrypted_system_is_encrypted() {
    use std::os::unix::fs::PermissionsExt;
    for grub in [true, false] {
        let (live, mut f) = if grub { on_grub() } else { on_systemd_boot("") };
        f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/vdy", 300 * GB)];
        assert_eq!(live.run(&mut f, &[], &encrypted_on_two_disks()), 0, "{:?}", f.out);
        let made = |name: &str, label: &str, key: &str, dev: &str| {
            let limits = if grub && name == "root" { "--pbkdf-parallel 1 --pbkdf-memory 524288 " } else { "" };
            let mut calls = vec![format!("cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --label {label} --key-file KEYS/{key} {dev}")];
            if name != "root" {
                calls.push(format!("cryptsetup luksDump --dump-json-metadata {dev}"));
                calls.push(format!("cryptsetup token import {dev}"));
            }
            if !name.starts_with("swap") {
                calls.push(format!(
                    "cryptsetup luksAddKey --batch-mode --pbkdf argon2id {limits}--iter-time 2000 --key-file KEYS/{key} {dev} -"
                ));
            }
            calls.push(format!("cryptsetup open --key-file KEYS/{key} {dev} example-{name}"));
            calls
        };
        let mut want = [
            made("swap", "Example-swap-crypt", "example-swap.key", "/dev/vdz3"),
            made("home", "Example-home-crypt", "example-home.key", "/dev/vdy1"),
            made("root", "Example-crypt", "crypto_keyfile.bin", "/dev/vdz2"),
            made("var", "Example-var-crypt", "example-var.key", "/dev/vdy2"),
            made("swap2", "Example-swap2-crypt", "example-swap2.key", "/dev/vdy3"),
        ]
        .concat();
        if !grub {
            want.push("cryptsetup luksRemoveKey --batch-mode --key-file KEYS/crypto_keyfile.bin /dev/vdz2".into());
        }
        want.extend(["swap2", "var", "root", "home", "swap"].map(|name| format!("cryptsetup close example-{name}")));
        assert_eq!(crypt_calls(&live, &f), want);
        // the slot of each key file that stays is marked as the installer's, so that a later install can tell it from a person's own
        let marks: Vec<_> = f.program_calls("cryptsetup").iter().filter(|(a, _)| a[1] == "token").map(|(_, stdin)| stdin.clone()).collect();
        let mark =
            |dev: &&str| Some(format!(r#"{{"type":"yggdrasil-keyfile","keyslots":["0"],"salt":"{}"}}"#, fake::salt_of(dev.as_bytes())));
        assert_eq!(marks, ["/dev/vdz3", "/dev/vdy1", "/dev/vdy2", "/dev/vdy3"].iter().map(mark).collect::<Vec<_>>());
        // none has a type by which systemd would open it by itself
        let typed: Vec<_> =
            f.program_calls("sfdisk").iter().filter_map(|(_, stdin)| stdin.clone()).filter(|s| s.contains("type=swap")).collect();
        assert!(typed.is_empty(), "{typed:?}");
        // each partition's old contents go first
        let discarded: Vec<_> = f.program_calls("blkdiscard").iter().map(|(a, _)| a[2].clone()).collect();
        assert_eq!(discarded, ["/dev/vdz3", "/dev/vdy1", "/dev/vdz2", "/dev/vdy2", "/dev/vdy3"]);
        // the password: on standard input alone, in no line that is printed and in no file of the new system
        for (argv, stdin) in &f.calls {
            assert!(!argv.iter().any(|a| a.contains(DISK_PW)), "{argv:?}");
            assert!(
                !stdin.as_deref().is_some_and(|s| s.contains(DISK_PW)) || (argv[1] == "luksAddKey" && stdin.as_deref() == Some(DISK_PW))
            );
        }
        assert!(!f.out.iter().chain(&f.err).any(|l| l.contains(DISK_PW)));
        assert_eq!(files_with(&live, DISK_PW.as_bytes()), Vec::<String>::new());
        // file systems and swap are made inside, and named by what they are opened as
        let inside = |dev: &str| f.calls.iter().any(|(a, _)| (a[0].starts_with("mkfs") || a[0] == "mkswap") && a.last().unwrap() == dev);
        assert!(["root", "home", "var", "swap", "swap2"].iter().all(|name| inside(&format!("/dev/mapper/example-{name}"))));
        let fstab = live.read("etc/fstab");
        for line in [
            "/dev/mapper/example-home /home ext4 noatime 0 2",
            "/dev/mapper/example-var /var btrfs compress=zstd:1,noatime 0 0",
            "/dev/mapper/example-swap none swap defaults 0 0",
            "/dev/mapper/example-swap2 none swap defaults 0 0",
        ] {
            assert!(fstab.lines().any(|l| l == line), "{line}: {fstab}");
        }
        assert_eq!(fstab.matches("UUID=").count(), 1, "the EFI partition's alone: {fstab}");
        // /etc/crypttab, and the keys that root alone reads
        let root = if grub { "" } else { "example-root UUID=UUID-OF-_dev_vdz2 none x-initrd.attach\n" };
        assert_eq!(
            live.read("etc/crypttab"),
            format!(
                "# Written by yggdrasil-install-system. <name> <device> <key file> <options>
{root}example-swap UUID=UUID-OF-_dev_vdz3 /etc/cryptsetup-keys.d/example-swap.key headless
example-home UUID=UUID-OF-_dev_vdy1 /etc/cryptsetup-keys.d/example-home.key
example-var UUID=UUID-OF-_dev_vdy2 /etc/cryptsetup-keys.d/example-var.key
example-swap2 UUID=UUID-OF-_dev_vdy3 /etc/cryptsetup-keys.d/example-swap2.key headless
"
            )
        );
        let mode = |p: &str| std::fs::metadata(format!("{}/{p}", live.target())).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode("etc/crypttab"), mode("etc/cryptsetup-keys.d")), (0o600, 0o700));
        let keys = ["home", "swap", "swap2", "var"].map(|name| format!("etc/cryptsetup-keys.d/example-{name}.key"));
        assert!(keys.iter().all(|key| mode(key) == 0o400));
        assert_eq!(f.random_calls, 5, "a key of its own for each");
        assert!(!std::path::Path::new(&live.host.keys).exists(), "and none stays in memory");
        // no start-up image gets one of them, and with GRUB nothing hibernates into a swap that no start-up image opens (elsewhere the
        // OS's own finishing program decides that)
        let dropin = live.read("etc/mkinitcpio.conf.d/example-encrypt.conf");
        assert!(!dropin.contains("cryptsetup-keys.d"), "{dropin}");
        if grub {
            assert!(live.read("etc/default/grub").contains("root=/dev/mapper/example-root noresume'"), "{}", live.read("etc/default/grub"));
        } else {
            assert_eq!(files_with_the_key(&live), keys.map(|key| format!("{}/{key}", live.target())), "the install key is not among them");
            assert_eq!(live.read("etc/kernel/cmdline"), "quiet root=/dev/mapper/example-root rootflags=subvol=@ rw\n");
        }
    }
}

/// YGG-808: what the OS keeps on / (`on_root`) gets no partition of its own, kept or made: the plan is refused before anything runs, also
/// as the first part of a two-part plan. The rest is as for an OS that says nothing.
#[test]
fn what_the_os_keeps_on_its_root_gets_no_partition() {
    let refused = "ERROR /var can't have its own partition, because Example's snapshots and package database need it to be part of /";
    for (more, home_is, code) in [("on_root = /opt /var\n", "/var", 2), ("on_root = /opt /var\n", "/home", 0), ("", "/var", 0)] {
        for first in [false, true] {
            let (live, mut f) = on_systemd_boot(more);
            f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/vdy", 300 * GB)];
            let plan = two_disks(&[]).replace(r#""/home""#, &format!(r#""{home_is}""#));
            let input = if first { format!("{}\n{plan}\n", first_part(&plan)) } else { plan };
            assert_eq!(live.run(&mut f, &[], &input), code, "{more}{home_is}: {:?}", f.out);
            if code == 2 {
                assert_eq!((f.out.last().unwrap().as_str(), f.calls.len()), (refused, 0));
            }
        }
    }
}

/// What is kept stays as it is, and is named; an existing partition that is formatted loses a type by which systemd would open it by itself.
#[test]
fn a_kept_partition_is_not_encrypted_and_a_formatted_one_gets_the_plain_type() {
    let use_ = |home: &str| {
        format!(
            r#"[{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}},
                {{"part": "/dev/vdy3", "mount": "/home", "format": {home}}}]"#
        )
    };
    // (sfdisk knows no Apple partition map, and systemd looks at the types of a GPT only)
    for (format, kept, table) in
        [("null", true, "gpt"), (r#""ext4""#, false, "gpt"), (r#""ext4""#, false, "dos"), (r#""ext4""#, false, "mac")]
    {
        for crypt in [true, false] {
            let mut other = Disk { table: table.into(), ..Disk::windows("/dev/vdy") };
            other.parts[2].fstype = "ext4".into();
            let (live, mut f) = with_second(other);
            let p = two_disks(&[("more_disks", r#"[{"disk": "/dev/vdy"}]"#), ("use", &use_(format))]);
            assert_eq!(live.run(&mut f, &[], &if crypt { encrypted(&p) } else { p }), 0, "{:?}", f.out);
            let changed =
                changes_made(&f).into_iter().filter(|c| c.contains("/dev/vdy")).map(|c| c.split(" --").next().unwrap().to_string());
            let changed: Vec<String> = changed.collect();
            match (kept, crypt) {
                (true, _) => assert_eq!(changed, Vec::<String>::new()),
                (false, false) => assert_eq!(changed, ["mkfs.ext4 -F -L Home /dev/vdy3"]),
                (false, true) => {
                    let typed: Vec<String> =
                        changes_made(&f).into_iter().filter(|c| c.starts_with("sfdisk --part-type /dev/vdy")).collect();
                    let plain = ["sfdisk --part-type /dev/vdy 3 linux"];
                    assert_eq!(typed, &plain[usize::from(table != "gpt")..], "{table}: {changed:?}")
                }
            }
            let named = f.out.contains(&"INFO /home (/dev/vdy3) is kept as it is and isn't encrypted".to_string());
            assert_eq!(named, kept && crypt, "{:?}", f.out);
            let fstab = live.read("etc/fstab");
            let home = if crypt && !kept { "/dev/mapper/example-home" } else { "UUID=UUID-OF-_dev_vdy3" };
            assert!(fstab.contains(&format!("\n{home} /home ext4 noatime 0 2\n")), "{fstab}");
        }
    }
}

/// An install that stops at a later partition closes what it had opened by then, forgets every key, and names the disk.
#[test]
fn an_encrypted_install_that_stops_at_a_later_partition_closes_them_all() {
    for (program, words, closes) in [
        ("cryptsetup", vec!["luksFormat"], vec![]),
        ("cryptsetup", vec!["token", "import", "/dev/vdy1"], vec!["swap"]),
        ("cryptsetup", vec!["open", "--key-file", "KEYS/example-home.key"], vec!["swap"]),
        ("cryptsetup", vec!["open", "--key-file", "KEYS/example-swap2.key"], vec!["var", "root", "home", "swap"]),
        ("mkfs.ext4", vec!["-F", "-L", "Home"], vec!["swap2", "var", "root", "home", "swap"]),
    ] {
        let (live, mut f) = on_systemd_boot("");
        f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/vdy", 300 * GB)];
        let words = words.iter().map(|w| w.replace("KEYS", &live.host.keys));
        f.fail.push([program.to_string()].into_iter().chain(words).collect());
        assert_eq!(live.run(&mut f, &[], &encrypted_on_two_disks()), 1, "{:?}", f.out);
        let closed: Vec<String> = crypt_calls(&live, &f).into_iter().filter(|c| c.starts_with("cryptsetup close")).collect();
        assert_eq!(closed, closes.iter().map(|name| format!("cryptsetup close example-{name}")).collect::<Vec<_>>(), "{program}");
        assert!(!std::path::Path::new(&live.host.keys).exists(), "{program}: the keys are forgotten");
        let on = if closes.is_empty() { "/dev/vdz" } else { "/dev/vdy" };
        let said = f.out.iter().find(|l| l.starts_with("ERROR ")).unwrap();
        assert!(said.contains(&format!("(on {on}; ")), "{said}");
    }
    // what cannot be closed is named
    let (live, mut f) = on_systemd_boot("");
    f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/vdy", 300 * GB)];
    f.fail.extend(["home", "var"].map(|name| ["cryptsetup", "close", &format!("example-{name}")].map(String::from).to_vec()));
    assert_eq!(live.run(&mut f, &[], &encrypted_on_two_disks()), 0, "{:?}", f.out);
    let left = "WARN the new system's encrypted disk (example-var, example-home) stays unlocked until your computer restarts";
    assert!(f.out.contains(&left.to_string()), "{:?}", f.out);
}

/// A name that an earlier try left open is closed in step 1; one that is in use stops the install there, before any disk is changed.
#[test]
fn a_name_that_is_still_open_is_closed_first_or_stops_the_install() {
    for (left, plan, needed) in [
        ("example-root", encrypted(&plan().dumps()), true),
        ("example-swap2", encrypted_on_two_disks(), true),
        // not a name of this plan, but it could hold a disk that the plan changes
        ("example-srv", encrypted_on_two_disks(), false),
        ("example-home", encrypted(&plan().dumps()), false),
        ("example-root", plan().dumps(), false),
    ] {
        for in_use in [false, true] {
            let (live, mut f) = on_systemd_boot("");
            f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/vdy", 300 * GB)];
            live.dir.write(&format!("dev/mapper/{left}"), "");
            if in_use {
                f.fail.push(["cryptsetup", "close", left].map(String::from).to_vec());
            }
            let code = live.run(&mut f, &[], &plan);
            let first = crypt_calls(&live, &f).first().cloned().unwrap_or_default();
            assert_eq!(first, format!("cryptsetup close {left}"));
            assert_eq!(f.out.contains(&format!("INFO closed {left}, an encrypted partition that was still open")), !in_use, "{:?}", f.out);
            assert_eq!(code, i32::from(needed && in_use), "{left}: {:?}", f.out);
            if code == 1 {
                assert_eq!(
                    f.out.last().unwrap(),
                    &format!(
                        "ERROR an encrypted partition is open and in use as {left}, a name the new \
                                                            system needs. Nothing was changed. Close whatever is using it, or restart \
                                                            your computer, then install again"
                    )
                );
                assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
            }
        }
    }
    // somebody else's stays as it is; and what still holds the disk that is erased stops the install before that
    let (live, mut f) = on_systemd_boot("");
    for name in ["control", "luks-1234", "example-data", "example-swapfile", "examplehome"] {
        live.dir.write(&format!("dev/mapper/{name}"), "");
    }
    f.held.push("/dev/vdz".into());
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1, "{:?}", f.out);
    let said = "ERROR /dev/vdz is in use (something on it is open, such as an encrypted partition, an LVM, or a RAID). Nothing was \
                changed. Close it, or restart your computer, then install again";
    assert_eq!(f.out.last().unwrap(), said);
    assert!(crypt_calls(&live, &f).is_empty() && changes_made(&f).is_empty(), "{:?}", f.calls);
}

/// What a file system needs at least, and the encryption's header with it, is looked at before anything is changed.
#[test]
fn a_partition_too_small_for_its_file_system_is_found_in_step_1() {
    let mb = 1i64 << 20;
    for (mount, format, crypt, least) in [
        ("/home", "xfs", false, 300),
        ("/home", "xfs", true, 316),
        ("/srv", "btrfs", true, 125),
        ("/srv", "ext4", true, 17),
        ("swap", "swap", true, 17),
    ] {
        for short in [0, 1] {
            let (live, mut f) = on_systemd_boot("");
            f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/vdy", 300 * GB)];
            let kind = if mount == "swap" { "swap" } else { "linux" };
            let size = (least - short) * mb;
            let more = format!(
                r#"[{{"disk": "/dev/vdy", "new_table": true, "create": [{{"id": "h", "start": 1048576, "size": {size}, "kind": "{kind}"}}]}}]"#
            );
            let using = format!(
                r#"[{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}},
                    {{"part": "new:h", "mount": "{mount}", "format": "{format}"}}]"#
            );
            let p = two_disks(&[("more_disks", &more), ("use", &using)]);
            assert_eq!(live.run(&mut f, &[], &if crypt { encrypted(&p) } else { p }), short as i32, "{:?}", f.out);
            if short == 1 {
                let what = if crypt { "encrypted and formatted" } else { "formatted" };
                let said = format!("ERROR the partition for {mount} is too small to be {what} as {format}. It needs at least {least} MB");
                assert_eq!(f.out.last().unwrap(), &said);
                assert!(changes_made(&f).is_empty(), "{:?}", changes_made(&f));
            }
        }
    }
}

/// An encrypted disk on systemd-boot: the install key's slot made first and the password's without GRUB's limits (cryptsetup's
/// own threads and memory), /etc/crypttab's line for the disk in place when the images are built, the drop-in with sd-encrypt
/// and no key file, / by its mapper on the command line. The key opens the disk until the end of step 9: its slot is removed
/// after the Install click and the boot entry, before the OS's last checks, and the key is forgotten then; no copy of it is in
/// the new system. GRUB's install of the same plan keeps its calls (`passwords_only_on_standard_input`).
#[test]
fn an_encrypted_disk_on_systemd_boot_opens_with_the_password_alone() {
    use std::os::unix::fs::PermissionsExt;
    let (live, mut f) = on_systemd_boot("");
    let key = format!("{}/crypto_keyfile.bin", live.host.keys);
    f.watch.push(("mkinitcpio".into(), "etc/crypttab".into()));
    for program in ["efibootmgr", "/usr/local/bin/example-install-finish"] {
        f.watch.push((program.into(), KEY_SEEN_FROM_TARGET.into()));
    }
    let full = encrypted(&plan().dumps());
    assert_eq!(live.run(&mut f, &[], &format!("{}\n{full}\n", first_part(&full))), 0, "{:?}", f.out);
    let crypt: Vec<String> = f.program_calls("cryptsetup").iter().map(|(a, _)| a.join(" ")).collect();
    assert_eq!(
        crypt,
        [
            format!(
                "cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --label Example-crypt --key-file {key} /dev/vdz2"
            ),
            format!("cryptsetup luksAddKey --batch-mode --pbkdf argon2id --iter-time 2000 --key-file {key} /dev/vdz2 -"),
            format!("cryptsetup open --key-file {key} /dev/vdz2 example-root"),
            format!("cryptsetup luksRemoveKey --batch-mode --key-file {key} /dev/vdz2"),
            "cryptsetup close example-root".to_string(),
        ]
    );
    // the password only on the standard input of its own slot's luksAddKey, exactly
    for (argv, stdin) in &f.calls {
        assert!(!argv.iter().any(|a| a.contains(DISK_PW)), "{argv:?}");
        if stdin.as_deref().is_some_and(|s| s.contains(DISK_PW)) {
            assert_eq!((argv[1].as_str(), stdin.as_deref()), ("luksAddKey", Some(DISK_PW)));
        }
    }
    // the key's slot goes after the click and the boot entry, before the OS's last checks
    let (click, _) = f.at_ready.clone().expect("READY");
    let at = |want: &dyn Fn(&[String]) -> bool| f.calls.iter().position(|(a, _)| want(a)).unwrap();
    let entry = at(&|a| a.get(4).map(String::as_str) == Some("efibootmgr") && a.contains(&"-c".to_string()));
    let removed = at(&|a| a[..2] == ["cryptsetup", "luksRemoveKey"]);
    let finish = at(&|a| a.get(4).map(String::as_str) == Some("/usr/local/bin/example-install-finish"));
    assert!(click < entry && entry < removed && removed < finish, "{click} {entry} {removed} {finish}");
    // what the start-up images are built with, and when the key was there
    let crypttab = "# Written by yggdrasil-install-system. <name> <device> <key file> <options>\nexample-root UUID=UUID-OF-_dev_vdz2 none x-initrd.attach\n";
    let the_key = Some(String::from_utf8(vec![INSTALL_KEY; 4096]).unwrap());
    let seen = |prog: &str| f.seen.iter().filter(|(p, _)| p == prog).map(|(_, s)| s.clone()).collect::<Vec<_>>();
    assert_eq!(seen("mkinitcpio"), [Some(crypttab.to_string()), Some(crypttab.to_string())], "sd-encrypt copies its line");
    assert_eq!(seen("efibootmgr"), [the_key.clone(), the_key], "the key while the boot entry is written");
    assert_eq!(seen("/usr/local/bin/example-install-finish"), [None], "and gone before the last checks");
    assert!(!std::path::Path::new(&live.host.keys).exists(), "the key is forgotten");
    assert!(f.out.contains(&"INFO the installer's own key was removed from the encrypted disk. Only the password unlocks it".to_string()));
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
    // the new system: crypttab (root's, as its package makes it), / by its mapper and no rd.luks words, sd-encrypt without a key
    // file, and no copy of the key anywhere
    assert_eq!(live.read("etc/crypttab"), crypttab);
    let mode = std::fs::metadata(format!("{}/etc/crypttab", live.target())).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(live.read("etc/kernel/cmdline"), "quiet root=/dev/mapper/example-root rootflags=subvol=@ rw\n");
    let dropin = live.read("etc/mkinitcpio.conf.d/example-encrypt.conf");
    assert!(dropin.contains("\"sd-encrypt\" opens it") && dropin.contains("_ly+=(sd-encrypt)"), "{dropin}");
    assert!(!dropin.contains("FILES") && !dropin.contains("crypto_keyfile"), "{dropin}");
    assert!(!std::path::Path::new(&format!("{}/crypto_keyfile.bin", live.target())).exists());
    assert_eq!(files_with_the_key(&live), Vec::<String>::new());
    assert_eq!(f.random_calls, 1);
    assert!(!live.read("etc/default/grub").contains("rd.luks"), "GRUB's settings as the image has them");
}

/// An encrypted install on systemd-boot that stops forgets the install key, wherever it stops: before the copy, at the account,
/// at the boot entry (its slot still on the disk, the key gone with the live system's copy), and when the slot cannot be
/// removed, which stops the install before the OS's last checks.
#[test]
fn a_stopped_encrypted_systemd_boot_install_forgets_the_install_key() {
    for failing in [&["mkfs.btrfs"][..], &["useradd"], &["efibootmgr", "-q"], &["cryptsetup", "luksRemoveKey"]] {
        let (live, mut f) = on_systemd_boot("");
        f.fail.push(failing.iter().map(|s| s.to_string()).collect());
        assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 1, "{failing:?}: {:?}", f.out);
        assert!(f.program_calls("cryptsetup").iter().any(|(a, _)| a[1] == "open"), "{failing:?}: stopped after the disk was opened");
        assert!(!std::path::Path::new(&live.host.keys).exists(), "{failing:?}: the key is forgotten");
        assert!(f.program_calls("/usr/local/bin/example-install-finish").is_empty(), "{failing:?}");
        assert_eq!(f.calls.last().unwrap().0, ["cryptsetup", "close", "example-root"], "{failing:?}");
        let removals = f.program_calls("cryptsetup").iter().filter(|(a, _)| a[1] == "luksRemoveKey").count();
        assert_eq!(removals, usize::from(failing[0] == "cryptsetup"), "{failing:?}");
    }
    let (live, mut f) = on_systemd_boot("");
    f.fail.push(vec!["cryptsetup".into(), "luksRemoveKey".into()]);
    assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 1);
    assert!(
        f.out.contains(
            &"ERROR couldn't remove the installer's own key from the encrypted disk /dev/vdz2. cryptsetup said: failed (made up)"
                .to_string()
        ),
        "{:?}",
        f.out
    );
}

/// sd-encrypt needs start-up images built with systemd: an encrypted plan on systemd-boot whose medium's mkinitcpio.conf has
/// no `systemd` hook is refused in step 1 (and by --preflight, before the window's disk question), before anything changes.
/// Unencrypted, or on GRUB, the same medium installs.
#[test]
fn an_encrypted_disk_on_systemd_boot_needs_images_built_with_systemd() {
    let busybox = "HOOKS=(base udev autodetect microcode modconf kms keyboard keymap consolefont block encrypt filesystems fsck)\n";
    let refused = "ERROR encryption with systemd-boot needs startup images built with systemd, but this installer's \
                   /etc/mkinitcpio.conf doesn't have the systemd hook. Install without encrypting the disk";
    let (live, mut f) = on_systemd_boot("");
    live.dir.write("mkinitcpio.conf", busybox);
    assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 1);
    assert_eq!(f.out.last().unwrap(), refused);
    assert!(devices_touched(&f).is_empty(), "{:?}", f.calls);
    assert!(!std::path::Path::new(&live.host.keys).exists());
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &["--preflight"], &first_part(&encrypted(&plan().dumps()))), 1);
    assert_eq!(f.out, [refused]);
    let mut f = live.fake();
    f.uki_presets("example");
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "unencrypted: {:?}", f.out);
    let live = Live::new();
    live.dir.write("mkinitcpio.conf", busybox);
    let mut f = live.fake();
    assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 0, "GRUB: {:?}", f.out);
}

/// Beside Windows (the layout systemd-boot's boot partition is for), encrypted: / is the new partition after the boot partition,
/// opened by its mapper; the install key's slot goes at the end of step 9, after systemd-boot reached Windows' EFI partition;
/// nothing of the key is on the boot partition or on Windows' EFI partition.
#[test]
fn an_encrypted_disk_on_systemd_boot_beside_windows() {
    let (live, mut f) = on_systemd_boot("");
    f.disks[0] = Disk::windows("/dev/vdz");
    f.watch.push(("efibootmgr".into(), "efi/EFI/systemd/systemd-bootx64.efi".into()));
    assert_eq!(live.run(&mut f, &[], &encrypted(&sd_beside_windows())), 0, "{:?}", f.out);
    let key = format!("{}/crypto_keyfile.bin", live.host.keys);
    let crypt: Vec<String> = f.program_calls("cryptsetup").iter().map(|(a, _)| a.join(" ")).collect();
    assert_eq!(crypt[1], format!("cryptsetup luksAddKey --batch-mode --pbkdf argon2id --iter-time 2000 --key-file {key} /dev/vdz5 -"));
    assert_eq!(crypt[3], format!("cryptsetup luksRemoveKey --batch-mode --key-file {key} /dev/vdz5"));
    assert_eq!(
        live.read("etc/crypttab"),
        "# Written by yggdrasil-install-system. <name> <device> <key file> <options>\nexample-root UUID=UUID-OF-_dev_vdz5 none x-initrd.attach\n"
    );
    assert_eq!(live.read("etc/kernel/cmdline"), "quiet root=/dev/mapper/example-root rootflags=subvol=@ rw\n");
    assert!(
        f.seen.iter().all(|(_, s)| s.as_deref() == Some(fake::SYSTEMD_BOOT_TEXT)),
        "systemd-boot on Windows' EFI partition first: {:?}",
        f.seen
    );
    let entry = f.calls.iter().position(|(a, _)| a.get(4).map(String::as_str) == Some("efibootmgr") && a.contains(&"-c".to_string()));
    let removed = f.calls.iter().position(|(a, _)| a[..2] == ["cryptsetup", "luksRemoveKey"]);
    assert!(entry.unwrap() < removed.unwrap());
    assert_eq!(files_with_the_key(&live), Vec::<String>::new());
    assert!(!std::path::Path::new(&live.host.keys).exists());
}

/// Step 1 reads the medium's mkinitcpio.conf as mkinitcpio does (bash sources it): a comment that names systemd or an earlier
/// HOOKS line that a later one replaces does not pass for systemd's, and an array over several lines, with tabs and quotes, or
/// one that grows with `HOOKS+=` does.
#[test]
fn the_medium_s_hooks_are_read_as_mkinitcpio_reads_them() {
    let refused = "ERROR encryption with systemd-boot needs startup images built with systemd, but this installer's \
                   /etc/mkinitcpio.conf doesn't have the systemd hook. Install without encrypting the disk";
    for busybox in [
        "HOOKS=(base udev autodetect modconf kms keyboard block filesystems fsck) # sd-encrypt needs systemd\n",
        "HOOKS=(base systemd autodetect modconf kms keyboard block filesystems fsck)\nHOOKS=(base udev autodetect modconf kms keyboard block filesystems fsck)\n",
    ] {
        let (live, mut f) = on_systemd_boot("");
        live.dir.write("mkinitcpio.conf", busybox);
        assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 1, "{busybox}: {:?}", f.out);
        assert_eq!(f.out.last().unwrap(), refused, "{busybox}");
        assert!(devices_touched(&f).is_empty(), "{busybox}: {:?}", f.calls);
    }
    for systemd in [
        "HOOKS=(\n  base\n\tsystemd\n  \"autodetect\" 'modconf'\n  block filesystems fsck\n)\n",
        "HOOKS=(base)\nHOOKS+=(systemd autodetect modconf block filesystems fsck)\n",
    ] {
        // the image's own file is the medium's
        let (live, mut f) = on_systemd_boot("");
        live.dir.write("mkinitcpio.conf", systemd);
        f.medium.retain(|(p, _)| p != "etc/mkinitcpio.conf");
        f.medium.push(("etc/mkinitcpio.conf".into(), systemd.into()));
        assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 0, "{systemd}: {:?}", f.out);
    }
}

/// Before the images are built (step 7) the new system's own settings are read as mkinitcpio reads them for each preset
/// (bash, inside the new system): its mkinitcpio.conf and the drop-ins in /etc/mkinitcpio.conf.d in mkinitcpio's order, ours
/// included, or the preset's own configuration file, without them. An image without the systemd and sd-encrypt hooks could
/// not ask for the password, so the install stops there, before any image is built and with the install key's slot still on
/// the disk (and the key forgotten). An OS's drop-ins that keep both, conditions and all, pass.
#[test]
fn an_encrypted_disk_on_systemd_boot_stops_before_images_that_would_not_open_it() {
    let busybox = "HOOKS=(base udev autodetect modconf kms keyboard keymap block filesystems fsck)\n";
    let preset = "ALL_config=\"/etc/mkinitcpio.conf\"\nALL_kver=\"/boot/vmlinuz-linux\"\nPRESETS=('default')\ndefault_image=\"/var/lib/example/boot/initramfs-linux.img\"\ndefault_uki=\"/boot/EFI/Linux/example-linux.efi\"\n";
    let plain_busybox = "base udev autodetect modconf kms keyboard keymap block filesystems fsck";
    let busybox_with = "base udev autodetect modconf kms keyboard keymap block sd-encrypt filesystems fsck";
    let without = "base systemd autodetect modconf kms keyboard sd-vconsole block filesystems fsck";
    let later = format!("HOOKS=({without})\n");
    // the file the new system gets, and each preset's hooks that the install names (linux-lts's first; None: it has both)
    let cases: [(&str, &str, Option<&str>, &str); 5] = [
        // a drop-in after ours: busybox, and no sd-encrypt either
        ("etc/mkinitcpio.conf.d/zz-busybox.conf", busybox, Some(plain_busybox), plain_busybox),
        // one before ours: sd-encrypt placed, in a busybox image
        ("etc/mkinitcpio.conf.d/00-busybox.conf", busybox, Some(busybox_with), busybox_with),
        // the new system's own mkinitcpio.conf (its clean-up changed it; the medium's still has systemd's)
        ("etc/mkinitcpio.conf", busybox, Some(busybox_with), busybox_with),
        // a later drop-in that sets every hook, sd-encrypt left out
        ("etc/mkinitcpio.conf.d/zz-hooks.conf", &later, Some(without), without),
        // a preset with its own configuration file: mkinitcpio reads no drop-in for it, ours neither
        ("etc/mkinitcpio.d/linux.preset", preset, None, without),
    ];
    for (path, text, lts, linux) in cases {
        let (live, mut f) = on_systemd_boot("");
        f.medium.retain(|(p, _)| p != path);
        f.medium.push((path.into(), text.into()));
        assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 1, "{path}: {:?}", f.out);
        let mut named: Vec<String> = lts.map(|h| format!("linux-lts.preset (default): HOOKS=({h})")).into_iter().collect();
        named.push(format!("linux.preset (default): HOOKS=({linux})"));
        assert_eq!(
            f.out.last().unwrap(),
            &format!(
                "ERROR the new system's startup images wouldn't unlock the encrypted disk, which needs the systemd and sd-encrypt hooks \
                 (set in its /etc/mkinitcpio.conf, the drop-ins in /etc/mkinitcpio.conf.d, and its presets): {}",
                named.join("; ")
            ),
            "{path}"
        );
        assert!(f.program_calls("mkinitcpio").is_empty(), "{path}: no image built");
        assert!(!f.program_calls("cryptsetup").iter().any(|(a, _)| a[1] == "luksRemoveKey"), "{path}: the key's slot stays");
        assert!(!std::path::Path::new(&live.host.keys).exists(), "{path}: the key is forgotten");
        assert!(f.nvram_writes().is_empty(), "{path}");
    }
    // a preset whose PRESETS leaves out its default image: what was not read counts as an image that cannot open the disk
    let (live, mut f) = on_systemd_boot("");
    f.medium.retain(|(p, _)| p != "etc/mkinitcpio.d/linux.preset");
    f.medium.push((
        "etc/mkinitcpio.d/linux.preset".into(),
        "ALL_kver=\"/boot/vmlinuz-linux\"\nPRESETS=('other')\nother_image=\"/var/lib/example/boot/other.img\"\ndefault_uki=\"/boot/EFI/Linux/example-linux.efi\"\n".into(),
    ));
    assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 1, "{:?}", f.out);
    assert!(f.out.last().unwrap().ends_with(": linux.preset (default): couldn't read its settings"), "{:?}", f.out);
    assert!(f.program_calls("mkinitcpio").is_empty());
    // an OS's drop-ins that add hooks, or replace one, only where the image is not the live medium's: both hooks stay
    let (live, mut f) = on_systemd_boot("");
    for (name, text) in [
        ("example-firmware.conf", "[[ \" ${HOOKS[*]} \" == *\" archiso \"* || \" ${HOOKS[*]} \" == *\" example-firmware \"* ]] || HOOKS+=(example-firmware)\n"),
        ("zz-example-kms.conf", "[[ \" ${HOOKS[*]} \" == *\" archiso \"* ]] || for _h in \"${!HOOKS[@]}\"; do [[ ${HOOKS[_h]} == kms ]] && HOOKS[_h]=example-kms; done; unset _h\n"),
    ] {
        f.medium.push((format!("etc/mkinitcpio.conf.d/{name}"), text.into()));
    }
    assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 0, "{:?}", f.out);
    assert_eq!(f.program_calls("bash").len(), 2, "step 1's check on the medium, step 7's in the new system");
    assert_eq!(f.program_calls("mkinitcpio").len(), 2);
}

/// GRUB's drop-in for an encrypted disk is as it was before systemd-boot could encrypt (YGG-454 changed the code that writes
/// it): the hook its image is built with, and the key file inside the image (rd.luks.key and cryptkey name it there).
#[test]
fn grub_s_encrypt_drop_in_is_as_before() {
    for (conf, hook) in [
        (fake::MKINITCPIO_CONF, "sd-encrypt"),
        ("HOOKS=(base udev autodetect microcode modconf kms keyboard keymap consolefont block filesystems fsck)\n", "encrypt"),
    ] {
        let live = Live::new();
        let mut f = live.fake();
        f.medium.retain(|(p, _)| p != "etc/mkinitcpio.conf");
        f.medium.push(("etc/mkinitcpio.conf".into(), conf.into()));
        assert_eq!(live.run(&mut f, &[], &encrypted(&plan().dumps())), 0, "{hook}: {:?}", f.out);
        assert_eq!(
            live.read("etc/mkinitcpio.conf.d/example-encrypt.conf"),
            format!(
                "# Written by yggdrasil-install-system: the system disk is encrypted. \"{hook}\" opens it (before resume and filesystems)
# with the key file inside this image, so the password is asked once, by GRUB.
if [[ \" ${{HOOKS[*]}} \" != *\" encrypt \"* && \" ${{HOOKS[*]}} \" != *\" sd-encrypt \"* ]]; then
  _ly=()
  for _h in \"${{HOOKS[@]}}\"; do
    [[ $_h == resume || $_h == filesystems ]] && [[ \" ${{_ly[*]}} \" != *\" {hook} \"* ]] && _ly+=({hook})
    _ly+=(\"$_h\")
  done
  HOOKS=(\"${{_ly[@]}}\")
  unset _ly _h
fi
FILES+=(/crypto_keyfile.bin)
"
            )
        );
        assert!(f.program_calls("bash").is_empty(), "{hook}: GRUB reads no settings through bash");
    }
}

/// The new system's signed copy of systemd-boot (`.efi.signed`) is what bootctl copies whenever it is there (bootctl(1), "SIGNED
/// .EFI FILES"), and what the installer copies onto a kept EFI partition: the program on the EFI partition is checked against it.
/// A signed program there passes; the unsigned one a bootctl that did nothing left there does not.
#[test]
fn systemd_boot_s_signed_copy_is_what_the_efi_partition_gets_and_is_checked_against() {
    let signed = format!("{}signed by the OS's own keys\n", fake::SYSTEMD_BOOT_TEXT);
    let signed = signed.as_str();
    let with_signed_copy = |f: &mut fake::Fake| f.medium.push((format!("{}.signed", fake::SYSTEMD_BOOT), signed.into()));
    // an EFI partition made now: bootctl's copies, both signed
    let (live, mut f) = on_systemd_boot("");
    with_signed_copy(&mut f);
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    assert_eq!(live.read("boot/EFI/systemd/systemd-bootx64.efi"), signed);
    assert_eq!(live.read("boot/EFI/BOOT/BOOTX64.EFI"), signed);
    assert_eq!(plain(&f.out).last().unwrap(), "DONE");
    // Windows' EFI partition, kept: the installer's copy, the signed one too
    let (live, mut f) = on_systemd_boot("");
    f.disks[0] = Disk::windows("/dev/vdz");
    with_signed_copy(&mut f);
    assert_eq!(live.run(&mut f, &[], &sd_beside_windows()), 0, "{:?}", f.out);
    assert_eq!(live.read("efi/EFI/systemd/systemd-bootx64.efi"), signed);
    assert_eq!(live.read("efi/EFI/Boot/bootx64.efi"), "MZ Windows Boot Manager", "Windows' fallback copy as it was");
    // a bootctl that did nothing, over the unsigned program an earlier install left: the install stops
    let (live, mut f) = on_systemd_boot("");
    with_signed_copy(&mut f);
    f.answers.push((vec!["bootctl".into()], String::new()));
    f.medium.push(("boot/EFI/systemd/systemd-bootx64.efi".into(), fake::SYSTEMD_BOOT_TEXT.into()));
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 1);
    assert_eq!(
        f.out.last().unwrap(),
        "ERROR systemd-boot isn't on the EFI partition (EFI/systemd/systemd-bootx64.efi is missing or isn't the new system's)"
    );
    assert!(f.program_calls("useradd").is_empty() && f.program_calls("efibootmgr").is_empty());
}

/// boot_files_from_medium on systemd-boot's FAT /boot: the files are checked by their size and SHA-256.
#[test]
fn on_systemd_boot_a_packages_boot_files_are_checked_by_size_and_sha256() {
    let live = with_memtest("memtest86+-efi");
    on_the_medium(&live, &[MEMTEST_IA32, MEMTEST_X64]);
    let conf = live.dir.path("share/integrations/example-installer.conf");
    std::fs::write(&conf, std::fs::read_to_string(&conf).unwrap() + "boot_loader = systemd-boot\n").unwrap();
    let mut f = live.fake();
    f.uki_presets("example");
    assert_eq!(live.run(&mut f, &[], &plan().dumps()), 0, "{:?}", f.out);
    for p in [MEMTEST_IA32, MEMTEST_X64] {
        assert_eq!(live.read(p), memtest_file(p));
    }
    assert_eq!(
        memtest_lines(&f),
        ["INFO memtest86+-efi: /boot/memtest86+/memtest86ia32.efi, /boot/memtest86+/memtest86x64.efi copied from the USB stick and \
          checked against the package's record (size, SHA-256)"]
    );
}

/// What a program prints, as Fake::prints takes it: each line with the seconds of silence before it.
fn printed(program: &[&str], lines: &[(u64, &str)]) -> fake::Printed {
    (program.iter().map(|s| s.to_string()).collect(), lines.iter().map(|(s, l)| (s * 1000, format!("{l}\n"))).collect())
}

/// YGG-280: the longest step 8 there is, on a slow line. A browser the medium lacks: `pacman -S` finds its download gone, the
/// `-Syu` fallback fetches and installs a system's worth of updates; another from Flathub, whose runtime comes first. The
/// programs print what they really do into a pipe (src/progress.rs), with minutes of silence between. The window's bar moves
/// at least every 10 seconds, forwards only and inside the step, with a line for each package; what the program said before
/// is all still said, and the install's log is not filled with it.
#[test]
fn step_8_moves_at_least_every_ten_seconds() {
    let live = Live::new();
    live.dir.write(
        "os/browsers.json",
        r#"{"browsers": [{"id": "vivaldi", "packages": ["vivaldi"], "desktop": ["vivaldi-stable.desktop"]}, {"id": "firefox", "packages": ["firefox"], "desktop": ["firefox.desktop"]}, {"id": "app", "flatpak": "org.example.App", "desktop": ["org.example.App.desktop"]}]}"#,
    );
    let mut f = live.fake();
    f.installed = vec!["vivaldi".into(), "monitor-git".into()];
    f.fail.push(["pacman", "-S", "--needed"].iter().map(|s| s.to_string()).collect());
    f.prints = vec![
        printed(&["pacman", "-Rns"], &[(3, "Packages (1) vivaldi-1-1"), (15, "removing vivaldi..."), (30, "")]),
        printed(&["pacman-key", "--init"], &[(45, "gpg: /etc/pacman.d/gnupg/trustdb.gpg: trustdb created")]),
        printed(&["pacman-key", "--populate"], &[(9, "==> Appending keys from archlinux.gpg..."), (50, "")]),
        printed(&["pacman", "-S"], &[(1, "Packages (2) nss-1-1  firefox-1-1"), (0, " firefox-1-1-any downloading..."), (100, "")]),
        printed(
            &["pacman", "-Syu"],
            &[
                (12, " core downloading..."),
                (9, ":: Starting full system upgrade..."),
                (2, "Packages (3) nss-2-1  linux-2-1  firefox-2-1"),
                (0, " firefox-2-1-any downloading..."),
                (0, " linux-2-1-any downloading..."),
                (40, " nss-2-1-any downloading..."),
                (1500, "checking package integrity..."),
                (25, ":: Processing package changes..."),
                (0, "upgrading nss..."),
                (11, "upgrading linux..."),
                (70, "installing firefox..."),
                (2, ":: Running post-transaction hooks..."),
                (0, "(1/2) Updating linux initcpios..."),
                (90, "(2/2) Arming ConditionNeedsUpdate..."),
            ],
        ),
        printed(&["flatpak", "remote-add"], &[(35, "")]),
        printed(
            &["flatpak", "install"],
            &[(20, "Installing runtime/org.example.Platform/x86_64/1"), (400, "Installing app/org.example.App/x86_64/stable"), (200, "")],
        ),
    ];
    let p = plan_with(&[("browsers", r#"["firefox", "app"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);

    let step = |n: usize| f.out.iter().position(|l| l.starts_with(&format!("STEP {n} "))).unwrap();
    let during: Vec<(u64, &str)> = f.out.iter().zip(&f.out_at).take(step(9) + 1).skip(step(8)).map(|(l, at)| (*at, l.as_str())).collect();
    // the bar starts at the step's beginning: said before the STEP line
    assert_eq!(f.out[step(8) - 1], "PROGRESS 8 0.0000");
    let (from, to) = (during[0].0, during.last().unwrap().0);
    assert!(to - from > 2_600_000, "the made-up programs took their time: {}", to - from);
    let (mut bar, mut moved) = (0.0, from);
    for (at, line) in &during {
        if let Some(rest) = line.strip_prefix("PROGRESS ") {
            let mut w = rest.splitn(3, ' ');
            assert_eq!(w.next(), Some("8"), "{line}");
            let share: f64 = w.next().unwrap().parse().unwrap();
            assert!(share >= bar && share < 100.0, "{line} after {bar}");
            assert!(w.next().is_some_and(|text| !text.is_empty()), "{line}");
            if share > bar {
                (bar, moved) = (share, *at);
            }
        }
        assert!(at - moved <= 10_000, "the bar stood still for {} ms at {line}", at - moved);
    }
    assert!(!f.out[step(9)..].iter().chain(&f.out[..step(8) - 1]).any(|l| l.starts_with("PROGRESS ")), "only step 8");
    // a line per package, and none that looks hung
    let shows = |text: &str| assert!(during.iter().any(|(_, l)| l.starts_with("PROGRESS") && l.contains(text)), "{text}: {during:?}");
    for text in [
        "removing vivaldi (1 of 1)",
        "making the package keyring, still working (44 s)",
        "downloading firefox-1-1-any (download 1, 2 packages in all), still working",
        "downloading the package list core",
        "downloading nss-2-1-any (download 3, 3 packages in all), still working (25 min 0 s)",
        "upgrading nss (1 of 3)",
        "upgrading linux (2 of 3)",
        "installing firefox (3 of 3)",
        "Updating linux initcpios (1 of 2), still working",
        "installing org.example.App from Flathub, still working",
        "installing org.example.Platform from Flathub (part 1), still working (6 min 40 s)",
        "installing org.example.App from Flathub (part 2)",
    ] {
        shows(text);
    }
    // everything else as it was said before (and the failed -S's own words, YGG-507), and only that in the installed system's log
    let others: Vec<&str> = during.iter().map(|(_, l)| *l).filter(|l| !l.starts_with("PROGRESS ")).skip(1).collect();
    assert_eq!(
        others[..others.len() - 1],
        [
            "INFO removing browsers you didn't choose: vivaldi",
            "INFO downloading and installing firefox",
            "INFO package lists: the medium's",
            "INFO making the package keyring",
            "SAID pacman -S failed (exit code 1)",
            "SAID pacman -S: failed (made up)",
            "UPDATES INSTALLED",
            "INFO installing org.example.App from Flathub",
            "INFO default browser: firefox.desktop",
            "INFO removing what you didn't choose: monitor-git",
            "INFO package lists: the new system's own, fetched during the install",
        ]
    );
    let log = live.read(install_system::install::LOG_FILE.trim_start_matches('/'));
    assert!(log.contains("INFO making the package keyring\n") && !log.contains("PROGRESS"), "{log}");
}

/// YGG-280: packages that cannot be removed together (one of them is needed) are removed one at a time, each moving the bar.
#[test]
fn packages_removed_one_at_a_time_each_move_the_bar() {
    let live = Live::new();
    let names: Vec<String> = (1..=8).map(|i| format!("browser{i}")).collect();
    let entry = |n: &String| format!(r#"{{"id": "{n}", "packages": ["{n}"], "desktop": ["{n}.desktop"]}}"#);
    let all: Vec<String> = names.iter().chain([&"firefox".to_string()]).map(entry).collect();
    live.dir.write("os/browsers.json", &format!(r#"{{"browsers": [{}]}}"#, all.join(", ")));
    let mut f = live.fake();
    f.installed = names.iter().cloned().chain(["firefox".to_string()]).collect();
    let together: Vec<&str> = ["pacman", "-Rns", "--noconfirm"].into_iter().chain(names.iter().map(String::as_str)).collect();
    f.fail.push(together.iter().map(|s| s.to_string()).collect());
    f.prints = vec![
        // refused before it says what it would remove
        printed(&together, &[(2, "checking dependencies...")]),
        printed(
            &["pacman", "-Rns", "--noconfirm"],
            &[
                (1, "Packages (1) browser-1-1"),
                (1, "removing browser..."),
                (1, ":: Running post-transaction hooks..."),
                (1, "(1/1) Arming ConditionNeedsUpdate..."),
            ],
        ),
    ];
    let p = plan_with(&[("browsers", r#"["firefox"]"#), ("default_browser", "\"firefox\""), ("extras", "[]")]);
    assert_eq!(live.run(&mut f, &[], &p), 0, "{:?}", f.out);
    let at = |l: &String| l.strip_prefix("PROGRESS 8 ")?.split(' ').next()?.parse::<f64>().ok();
    let hooks: Vec<f64> = f.out.iter().filter(|l| l.contains("Arming ConditionNeedsUpdate")).filter_map(at).collect();
    assert_eq!(hooks.len(), 8, "{:?}", f.out);
    // the browsers' removal is the stretch from 5 to 15 %
    assert!(hooks.windows(2).all(|w| w[1] - w[0] > 0.5) && hooks[0] < 7.0 && hooks[7] < 15.0, "{hooks:?}");
}

/// YGG-280: a program that fails in step 8 stops the install with its own words, as before, though it is followed; nothing is
/// said about the progress after that.
#[test]
fn a_failure_in_step_8_keeps_its_words() {
    let live = Live::new();
    let mut f = live.fake();
    f.fail.push(vec!["useradd".into()]);
    f.prints = vec![printed(&["useradd"], &[(30, "a line on standard output")]), printed(&["umount"], &[(30, "")])];
    assert_eq!(live.run(&mut f, &[], &plan_with(&[])), 1);
    let error = f.out.iter().position(|l| l.starts_with("ERROR ")).unwrap();
    assert_eq!(f.out[error], "ERROR useradd -m -G failed: failed (made up)");
    assert!(f.out[error - 1].starts_with("PROGRESS 8 ") && f.out[error - 1].contains("setting up your account, still working (28 s)"));
    assert!(!f.out[error..].iter().any(|l| l.starts_with("PROGRESS ")), "{:?}", f.out);
}
