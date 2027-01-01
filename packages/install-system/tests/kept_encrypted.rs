//! YGG-807: an encrypted partition is kept by the next install when its password is typed. On the made-up computer, and once with the real
//! cryptsetup and systemd-cryptenroll on a file (skipped without them).

mod fake;

use fake::{salt_of, Disk, Fake, Live, Luks, Token};

const GB: i128 = 1 << 30;
/// Typed for the partition that is kept, and for the new system's disk.
const OLD_PW: &str = "old home's password";
const DISK_PW: &str = "correct horse battery";
const OLD_KEY: &[u8] = b"the earlier system's key file";
const MARK: &str = "yggdrasil-keyfile";

fn slot(n: &str, opens: &[u8]) -> (String, Vec<u8>) {
    (n.into(), opens.to_vec())
}

fn token(n: &str, kind: &str, slots: &[&str]) -> Token {
    Token { number: n.into(), kind: kind.into(), slots: slots.iter().map(|s| s.to_string()).collect(), salt: None }
}

/// The installer's mark on `slots`, for the key `secret`.
fn mark(n: &str, slots: &[&str], secret: &[u8]) -> Token {
    Token { salt: Some(salt_of(secret)), ..token(n, MARK, slots) }
}

/// A /home as an encrypted install leaves it: the key file's slot with its mark, and the password.
fn home() -> Luks {
    Luks {
        inside: "ext4".into(),
        slots: vec![slot("0", OLD_KEY), slot("1", OLD_PW.as_bytes())],
        tokens: vec![mark("0", &["0"], OLD_KEY)],
        label: "Example-crypt".into(),
        ..Default::default()
    }
}

/// The made-up computer with /dev/vdz to install onto and `luks` on /dev/vdy3, on GRUB or systemd-boot.
fn computer(luks: Luks, systemd_boot: bool) -> (Live, Fake) {
    let live = Live::new();
    if systemd_boot {
        let conf = live.dir.path("share/integrations/example-installer.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        std::fs::write(&conf, format!("{text}boot_loader = systemd-boot\n")).unwrap();
    }
    let mut f = live.fake();
    if systemd_boot {
        f.uki_presets("example");
    }
    f.disks = vec![Disk::empty("/dev/vdz", 500 * GB), Disk::windows("/dev/vdy")];
    f.disks[1].parts[2].fstype = "crypto_LUKS".into();
    f.luks.insert("/dev/vdy3".into(), luks);
    (live, f)
}

/// The plan: the system on /dev/vdz, and /dev/vdy3 kept as `mount` with `more` in its entry.
fn plan(mount: &str, more: &str, encrypt: bool) -> String {
    let full = fake::plan().dumps();
    let mut p = install_system::pyjson::loads(&full, 20).unwrap();
    let install_system::pyjson::Py::Dict(d) = &mut p else { panic!() };
    let using = format!(
        r#"[{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}}, {{"part": "new:r", "mount": "/", "format": "btrfs"}},
            {{"part": "/dev/vdy3", "mount": "{mount}", "format": null{more}}}]"#
    );
    for (key, text) in [
        ("mode", r#""manual""#),
        ("disk", r#""/dev/vdz""#),
        ("new_table", "true"),
        ("delete", "[]"),
        (
            "create",
            r#"[{"id": "e", "start": 1048576, "size": 2147483648, "kind": "efi"},
                {"id": "r", "start": 2148532224, "size": 107374182400, "kind": "linux"}]"#,
        ),
        ("more_disks", r#"[{"disk": "/dev/vdy"}]"#),
        ("use", using.as_str()),
        ("encrypt", if encrypt { "true" } else { "false" }),
        ("encrypt_password", &format!("{DISK_PW:?}")),
    ] {
        d.insert(key.into(), install_system::pyjson::loads(text, 20).unwrap());
    }
    p.dumps()
}

fn typed(password: &str) -> String {
    format!(r#", "password": {password:?}"#)
}

fn said(f: &Fake, line: &str) -> bool {
    f.out.iter().any(|l| l == line)
}

/// What writes to /dev/vdy3, without the calls that only open it or look.
fn written(f: &Fake) -> Vec<String> {
    let looks = |a: &[String]| ["open", "close", "luksDump"].contains(&a[1].as_str());
    f.program_calls("cryptsetup")
        .iter()
        .filter(|(a, _)| !looks(a) && a.iter().any(|x| x == "/dev/vdy3"))
        .map(|(a, _)| a[1..].iter().filter(|x| !x.starts_with('/')).cloned().collect::<Vec<_>>().join(" "))
        .collect()
}

/// Nothing on any disk was changed.
fn untouched(f: &Fake) -> bool {
    let changing = ["wipefs", "sfdisk", "blkdiscard", "mkswap"];
    written(f).is_empty()
        && !f.calls.iter().any(|(a, _)| (changing.contains(&a[0].as_str()) && a[1] != "-J" && a[1] != "--json") || a[0].starts_with("mkfs"))
}

/// The files stay, one password is enough at the start, and the earlier system's key no longer opens it.
#[test]
fn an_encrypted_home_is_kept_by_its_password() {
    for systemd_boot in [false, true] {
        let (live, mut f) = computer(home(), systemd_boot);
        assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{:?}", f.out);
        let after = &f.luks["/dev/vdy3"];
        let opens = |with: &[u8]| after.slots.iter().filter(|(_, s)| s == with).map(|(n, _)| n.as_str()).collect::<Vec<_>>();
        assert_eq!((opens(OLD_KEY), opens(OLD_PW.as_bytes())), (vec![], vec!["1"]));
        let key = std::fs::read(format!("{}/etc/cryptsetup-keys.d/example-home.key", live.target())).unwrap();
        assert_eq!(opens(&key), ["2"]);
        assert_eq!(after.tokens, [mark("1", &["2"], &key)], "the new slot is marked, and the old mark is gone");
        assert!(
            !f.fs.contains_key("/dev/vdy3") && !f.calls.iter().any(|(a, _)| a[0].starts_with("mkfs") && a.last().unwrap().contains("home"))
        );
        let crypttab = live.read("etc/crypttab");
        assert!(crypttab.contains("\nexample-home UUID=UUID-OF-_dev_vdy3 /etc/cryptsetup-keys.d/example-home.key\n"), "{crypttab}");
        let fstab = live.read("etc/fstab");
        assert!(fstab.contains("/dev/mapper/example-home /home ext4 noatime 0 2\n"), "{fstab}");
        // no type by which systemd opens it a second time, and the label that says it is no system
        assert!(f.calls.iter().any(|(a, _)| a.join(" ") == "sfdisk --part-type /dev/vdy 3 linux"));
        assert!(written(&f).contains(&"config --label Example-home-crypt".to_string()));
        assert!(said(&f, "INFO /home (/dev/vdy3): the key that an earlier system had for it was removed"), "{:?}", f.out);
        // the old key goes when all else is done
        let at = |what: &str| f.calls.iter().rposition(|(a, _)| a.iter().any(|x| x.contains(what))).unwrap();
        assert!(at("luksKillSlot") > at("mkinitcpio") && at("luksKillSlot") > at("efibootmgr"));
        // the password is in no command line, no line that is printed and no file, of the new system or of the live one
        let mut files = vec![std::path::PathBuf::from(live.dir.path(""))];
        let mut seen = 0;
        while let Some(p) = files.pop() {
            if p.is_dir() && !p.is_symlink() {
                files.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
            } else if let Ok(bytes) = std::fs::read(&p) {
                seen += 1;
                assert!(!bytes.windows(OLD_PW.len()).any(|w| w == OLD_PW.as_bytes()), "{}", p.display());
            }
        }
        assert!(seen > 20, "{seen}");
        assert!(!f.calls.iter().any(|(a, _)| a.iter().any(|x| x.contains(OLD_PW))));
        assert!(!f.out.iter().chain(&f.err).any(|l| l.contains(OLD_PW)));
        let closed = f.program_calls("cryptsetup").iter().filter(|(a, _)| a[1] == "close" && a[2] == "example-home").count();
        assert_eq!(closed, 2, "after the look in step 1, and at the end");
    }
}

/// In a system that is not encrypted a key file would lie open: the password is asked for at each start.
#[test]
fn without_encryption_its_password_is_asked_for_at_each_start() {
    for systemd_boot in [false, true] {
        let (live, mut f) = computer(home(), systemd_boot);
        assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), false)), 0, "{:?}", f.out);
        let crypttab = live.read("etc/crypttab");
        assert!(crypttab.ends_with("<options>\nexample-home UUID=UUID-OF-_dev_vdy3 none\n"), "{crypttab}");
        assert!(live.read("etc/fstab").contains("/dev/mapper/example-home /home ext4"));
        assert!(!std::path::Path::new(&format!("{}/etc/cryptsetup-keys.d", live.target())).exists());
        assert_eq!(f.luks["/dev/vdy3"].slots, [slot("1", OLD_PW.as_bytes())]);
    }
}

#[test]
fn a_wrong_password_is_said_in_step_1_and_changes_nothing() {
    let (live, mut f) = computer(home(), true);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed("something else"), true)), 1);
    assert_eq!(f.out.last().unwrap(), "ERROR the password typed for /dev/vdy3 (/home) does not open it");
    assert!(untouched(&f), "{:?}", f.calls);
    // the TPM would open it whatever is typed
    let (live, mut tpm) = computer(Luks { tokens: vec![token("0", "systemd-tpm2", &["0"])], ..home() }, true);
    assert_eq!(live.run(&mut tpm, &[], &plan("/home", &typed("something else"), true)), 1);
    assert_eq!(tpm.out.last().unwrap(), "ERROR the password typed for /dev/vdy3 (/home) does not open it");
    // the next try works without a restart
    let (live, mut f) = computer(home(), true);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed("something else"), true)), 1);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{:?}", f.out);
}

const UNFINISHED: &str = "/dev/vdy3 is being encrypted anew, and that is not finished. Nothing has been changed. Finish it first (cryptsetup reencrypt --resume-only /dev/vdy3), and remove none of its keys";

/// In an encryption that is being made anew both keys are needed: it is found out before it is opened, and no advice costs a key.
#[test]
fn an_unfinished_encryption_is_left_alone() {
    for encrypt in [true, false] {
        // (also when its slots take all the room)
        for slots in [home().slots, (0..32).map(|n| slot(&n.to_string(), OLD_PW.as_bytes())).collect()] {
            let (live, mut f) = computer(Luks { unfinished: true, slots, ..home() }, true);
            assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), encrypt)), 1);
            assert!(f.out.last().unwrap().starts_with(&format!("ERROR {UNFINISHED}")), "{:?}", f.out.last());
            assert!(untouched(&f) && !f.program_calls("cryptsetup").iter().any(|(a, _)| a[1] == "open"), "{:?}", f.calls);
        }
    }
}

/// A label that somebody gave the partition stays: another system may find it by that.
#[test]
fn a_label_of_somebody_s_own_stays() {
    for (had, has) in [("", "Example-home-crypt"), ("Other_OS-srv-crypt", "Example-home-crypt"), ("myhome", "myhome")] {
        let (live, mut f) = computer(Luks { label: had.into(), ..home() }, true);
        assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{had}: {:?}", f.out);
        assert_eq!(f.luks["/dev/vdy3"].label, has, "{had}");
    }
    let (live, mut f) = computer(Luks { label: String::new(), first_version: true, tokens: vec![], ..home() }, true);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{:?}", f.out);
    assert!(!written(&f).iter().any(|c| c.starts_with("config")), "LUKS1 has none");
}

/// What is inside is judged as it is on a partition without encryption, and it is closed again.
#[test]
fn what_cannot_be_kept_is_said_in_step_1() {
    let lvm = Luks { inside: "LVM2_member".into(), ..home() };
    let unknown = Luks { inside: String::new(), ..home() };
    let keys = |n: u32| (0..n).map(|n| slot(&n.to_string(), OLD_PW.as_bytes())).collect();
    let first_full = Luks { slots: keys(8), tokens: vec![], first_version: true, ..home() };
    let full = Luks { slots: keys(32), ..home() };
    for (luks, more, mount, words) in [
        (
            lvm,
            typed(OLD_PW),
            "/home",
            "/dev/vdy3 opens, but what is inside cannot be used as /home (LVM2_member): choose another partition",
        ),
        (
            unknown,
            typed(OLD_PW),
            "/home",
            "/dev/vdy3 opens, but what is inside cannot be used as /home (no file system that is known here): ",
        ),
        (first_full, typed(OLD_PW), "/home", "/dev/vdy3 has no room for another key"),
        (full, typed(OLD_PW), "/home", "/dev/vdy3 has no room for another key"),
        (Luks { unfinished: true, ..home() }, typed(OLD_PW), "/home", UNFINISHED),
        (home(), String::new(), "/home", "/dev/vdy3 is encrypted: type its password to keep it as /home"),
        (home(), typed(""), "/home", "the password of the encrypted partition /dev/vdy3 is missing"),
        (home(), typed(OLD_PW), "swap", "an encrypted partition cannot be kept as swap"),
    ] {
        let (live, mut f) = computer(luks, true);
        assert_ne!(live.run(&mut f, &[], &plan(mount, &more, true)), 0, "{words}");
        assert!(f.out.last().unwrap().starts_with(&format!("ERROR {words}")), "{:?}", f.out.last());
        assert!(untouched(&f), "{words}: {:?}", f.calls);
        let count = |what: &str| f.program_calls("cryptsetup").iter().filter(|(a, _)| a[1] == what).count();
        assert_eq!(count("open"), count("close"), "{words}: {:?}", f.program_calls("cryptsetup"));
    }
    let (live, mut f) = computer(home(), true);
    f.disks[1].parts[2].fstype = "ext4".into();
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 1);
    assert!(f.out.last().unwrap().contains("/dev/vdy3 is not encrypted, and a password was typed for it"), "{:?}", f.out.last());
}

/// Only a slot that is the installer's for certain goes. The password's never does, even when a mark names it.
#[test]
fn other_keys_stay() {
    let others = |slots: &[(&str, &[u8])], tokens: &[(&str, &str, &[&str])]| Luks {
        slots: slots.iter().map(|(n, s)| slot(n, s)).collect(),
        // (the installer's with the salt of the first slot that it names)
        tokens: tokens
            .iter()
            .map(|(n, kind, named)| {
                let secret = named.first().and_then(|slot| slots.iter().find(|(n, _)| n == slot)).filter(|_| *kind == MARK);
                Token { salt: secret.map(|(_, s)| salt_of(s)), ..token(n, kind, named) }
            })
            .collect(),
        ..home()
    };
    let pw = OLD_PW.as_bytes();
    for (why, luks, stay) in [
        (
            "a recovery key",
            others(&[("0", OLD_KEY), ("1", pw), ("2", b"recovery")], &[("0", MARK, &["0"]), ("1", "systemd-recovery", &["2"])]),
            vec!["1", "2"],
        ),
        ("no mark", others(&[("0", OLD_KEY), ("1", pw)], &[]), vec!["0", "1"]),
        ("a mark for two slots", others(&[("0", OLD_KEY), ("1", pw)], &[("0", MARK, &["0", "1"])]), vec!["0", "1"]),
        (
            "another program's slot too",
            others(&[("0", OLD_KEY), ("1", pw)], &[("0", MARK, &["0"]), ("1", "clevis", &["0"])]),
            vec!["0", "1"],
        ),
        ("the password's slot marked", others(&[("1", pw)], &[("0", MARK, &["1"])]), vec!["1"]),
        (
            "another key in the marked slot",
            Luks { tokens: vec![mark("0", &["0"], OLD_KEY)], ..others(&[("0", b"a person's own"), ("1", pw)], &[]) },
            vec!["0", "1"],
        ),
        (
            "a mark without the key's salt",
            Luks { tokens: vec![token("0", MARK, &["0"])], ..others(&[("0", OLD_KEY), ("1", pw)], &[]) },
            vec!["0", "1"],
        ),
        ("a mark whose slot is gone", others(&[("1", pw)], &[("0", MARK, &[])]), vec!["1"]),
        ("LUKS1", Luks { first_version: true, ..others(&[("0", OLD_KEY), ("1", pw)], &[]) }, vec!["0", "1"]),
    ] {
        let (live, mut f) = computer(luks, true);
        assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{why}: {:?}", f.out);
        let key = std::fs::read(format!("{}/etc/cryptsetup-keys.d/example-home.key", live.target())).unwrap();
        let left: Vec<&str> = f.luks["/dev/vdy3"].slots.iter().filter(|(_, s)| *s != key).map(|(n, _)| n.as_str()).collect();
        assert_eq!(left, stay, "{why}");
        assert_eq!(f.luks["/dev/vdy3"].slots.len(), stay.len() + 1, "{why}: the new system's key");
        let line = match why {
            "a recovery key" => "the key that an earlier system had for it was removed",
            "the password's slot marked" => "a key that an earlier system had for it may still open it",
            _ => "none of its keys is an earlier system's for certain, so none was removed",
        };
        assert!(said(&f, &format!("INFO /home (/dev/vdy3): {line}")), "{why}: {:?}", f.out);
    }
}

/// What cannot be tried or taken out for another reason than a wrong password stays, and the finished install is not stopped by it.
#[test]
fn an_old_key_that_cannot_be_looked_at_or_removed_stays() {
    for (fails, line) in [
        (["open", "--test-passphrase"], "INFO /home (/dev/vdy3): a key that an earlier system had for it may still open it"),
        (["luksKillSlot", "--batch-mode"], "WARN the key that an earlier system had for /home (/dev/vdy3) could not be removed"),
    ] {
        let (live, mut f) = computer(home(), true);
        f.fail.push(["cryptsetup", fails[0], fails[1]].map(String::from).to_vec());
        assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{:?}", f.out);
        let after = &f.luks["/dev/vdy3"];
        assert!(after.slots.contains(&slot("0", OLD_KEY)) && after.tokens.contains(&mark("0", &["0"], OLD_KEY)), "{after:?}");
        assert!(said(&f, line), "{:?}", f.out);
    }
}

/// On a disk with an old partition table the new key is all that changes there, and a failure afterwards does not say that nothing did.
#[test]
fn a_new_key_counts_as_a_change_of_its_disk() {
    let (live, mut f) = computer(home(), false);
    f.disks[1].table = "dos".into();
    f.fail.push(vec!["mkfs.btrfs".into()]);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 1);
    let last = f.out.last().unwrap();
    assert!(last.ends_with("(on /dev/vdz; /dev/vdy had already been changed)"), "{last}");
}

/// An install that stops leaves the earlier system's way into its /home; one that stops between the new key and its mark takes the key out.
#[test]
fn an_install_that_stops_leaves_the_earlier_system_its_key() {
    for (fails, keys) in [(&["cryptsetup", "token", "import", "/dev/vdy3"][..], 2), (&["mkinitcpio"], 3)] {
        let (live, mut f) = computer(home(), true);
        f.fail.push(fails.iter().map(|s| s.to_string()).collect());
        assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 1, "{fails:?}: {:?}", f.out);
        let after = &f.luks["/dev/vdy3"];
        assert_eq!(after.slots.len(), keys, "{fails:?}");
        assert!(after.slots.contains(&slot("0", OLD_KEY)) && after.slots.contains(&slot("1", OLD_PW.as_bytes())), "{fails:?}");
        // the next try goes through, and then no key is left but the password and the new system's
        f.fail.clear();
        assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{fails:?}: {:?}", f.out);
        let after = &f.luks["/dev/vdy3"];
        assert_eq!((after.slots.len(), after.tokens.len()), (2, 1), "{fails:?}: {after:?}");
    }
}

/// A folder that the account had on the /home that is kept is its own again, encrypted or not: the account gets the folder's number.
#[test]
fn the_account_s_folder_on_a_kept_home_is_its_own_again() {
    use std::os::unix::fs::MetadataExt;
    for taken in [false, true] {
        let (live, mut f) = computer(home(), true);
        f.disks[1].parts[2].fstype = "ext4".into();
        f.disks[1].parts[2].files = vec![("ada/letter".into(), "Dear".into())];
        // (the made-up partition's files are the test's own user's; root's number, as in CI, is no person's)
        let number = std::fs::metadata(live.dir.path("")).unwrap().uid();
        let person = (1000..=60000).contains(&number);
        if taken {
            f.medium.push(("etc/passwd".into(), format!("bob:x:{number}:{number}::/home/bob:/bin/bash\n")));
        }
        assert_eq!(live.run(&mut f, &[], &plan("/home", "", false)), 0, "{:?}", f.out);
        let add = f.program_calls("useradd")[0].0.join(" ");
        assert_eq!(add.contains(&format!(" -u {number} ")), person && !taken, "{add}");
        let warned = f.out.iter().any(|l| {
            l.starts_with(&format!("WARN /home/ada was there already and belongs to account number {number}, "))
                && l.ends_with("as root: chown -R ada: /home/ada")
        });
        assert_eq!(warned, !person || taken, "{:?}", f.out);
    }
}

/// Somebody else's folder on the /home that is kept stays theirs: the new account gets another number, and the log says so.
#[test]
fn another_account_s_folder_on_a_kept_home_stays_theirs() {
    use std::os::unix::fs::MetadataExt;
    let (live, mut f) = computer(home(), true);
    f.disks[1].parts[2].fstype = "ext4".into();
    f.disks[1].parts[2].files = vec![("grace/letter".into(), "Dear".into())];
    let number = std::fs::metadata(live.dir.path("")).unwrap().uid();
    let person = (1000..59999).contains(&number);
    assert_eq!(live.run(&mut f, &[], &plan("/home", "", false)), 0, "{:?}", f.out);
    let add = f.program_calls("useradd")[0].0.join(" ");
    assert!(add.contains(&format!(" -u {} ", if person { number + 1 } else { 1000 })), "{add}");
    let warned = f.out.iter().any(|l| l.starts_with("WARN /home has folders of accounts from before, which do not belong to ada. "));
    assert_eq!(warned, person, "{:?}", f.out);
}

/// The /home that is kept says which numbers the accounts of the earlier system had, also those whose folders are gone.
#[test]
fn a_number_that_an_account_of_the_earlier_system_had_is_not_given_again() {
    let (live, mut f) = computer(home(), true);
    f.disks[1].parts[2].fstype = "ext4".into();
    f.disks[1].parts[2].files = vec![(".account-numbers".into(), "1004\n1004 subuid 800000 65536\n".into())];
    assert_eq!(live.run(&mut f, &[], &plan("/home", "", false)), 0, "{:?}", f.out);
    let add = f.program_calls("useradd")[0].0.join(" ");
    assert!(add.ends_with(" -u 1005 -K SUB_UID_MIN=427680 -K SUB_GID_MIN=427680 ada"), "{add}");
    let record = live.read("home/.account-numbers");
    assert!(record.ends_with("\n1004\n1004 subuid 800000 65536\n1005\n"), "{record}");
}

/// A /var that is kept has their journals, where there is no record.
#[test]
fn a_number_that_the_kept_journal_names_is_not_given_again() {
    let (live, mut f) = computer(home(), true);
    f.disks[1].parts[2].fstype = "ext4".into();
    f.disks[1].parts[2].files = vec![("log/journal/0123456789abcdef0123456789abcdef/user-1004.journal".into(), "".into())];
    assert_eq!(live.run(&mut f, &[], &plan("/var", "", false)), 0, "{:?}", f.out);
    let add = f.program_calls("useradd")[0].0.join(" ");
    assert!(add.contains(" -u 1005 "), "{add}");
    assert!(live.read("home/.account-numbers").contains("\n1004\n"));
}

/// Accounts that had one number after the other have both left a folder there: the log says that the other one goes to the new account too.
#[test]
fn two_folders_of_one_number_on_a_kept_home_are_named() {
    use std::os::unix::fs::MetadataExt;
    let (live, mut f) = computer(home(), true);
    f.disks[1].parts[2].fstype = "ext4".into();
    f.disks[1].parts[2].files = ["ada/letter", "grace/letter"].map(|file| (file.into(), "Dear".into())).to_vec();
    let number = std::fs::metadata(live.dir.path("")).unwrap().uid();
    assert_eq!(live.run(&mut f, &[], &plan("/home", "", false)), 0, "{:?}", f.out);
    let warned =
        f.out.iter().any(|l| l.starts_with("WARN /home has more that belongs to account number ") && l.contains(": \"grace\". If it is"));
    assert_eq!(warned, (1000..60000).contains(&number), "{:?}", f.out);
}

/// A /home that cannot be looked at may be anybody's: the install stops before the account.
#[test]
fn a_home_that_cannot_be_looked_at_stops_the_install() {
    let (live, mut f) = computer(home(), true);
    f.disks[1].parts[2].fstype = "ext4".into();
    f.during.push((vec!["getent".into(), "group".into()], |target| {
        _ = std::fs::remove_dir_all(format!("{target}/home"));
        _ = std::fs::write(format!("{target}/home"), "");
    }));
    assert_eq!(live.run(&mut f, &[], &plan("/home", "", false)), 1, "{:?}", f.out);
    assert!(f.out.iter().any(|l| l.starts_with("ERROR ") && l.contains("cannot be read")), "{:?}", f.out);
    assert!(f.program_calls("useradd").is_empty());
}

/// A link there is not judged by its own number, and one that leads to nothing does not stop the install at the account.
#[test]
fn a_link_in_the_place_of_the_account_s_folder_stays() {
    for (n, link) in [(|target| _ = std::os::unix::fs::symlink("/data/ada", format!("{target}/home/ada"))) as fn(&str), |target| {
        _ = std::fs::create_dir(format!("{target}/home/real"));
        _ = std::os::unix::fs::symlink("real", format!("{target}/home/ada"));
    }]
    .into_iter()
    .enumerate()
    {
        let (live, mut f) = computer(home(), true);
        f.disks[1].parts[2].fstype = "ext4".into();
        // (the first thing that runs in the new system for the account)
        f.during.push((vec!["getent".into(), "group".into()], link));
        assert_eq!(live.run(&mut f, &[], &plan("/home", "", false)), 0, "{n}: {:?}", f.out);
        let add = &f.program_calls("useradd")[0].0;
        assert!(add.contains(&"-M".to_string()) && !add.contains(&"-m".to_string()), "{n}: {add:?}");
        let warned =
            |l: &String| l.starts_with("WARN /home/ada was there already and is a link, ") && l.ends_with("chown -RH ada: /home/ada");
        assert!(f.out.iter().any(warned), "{n}: {:?}", f.out);
    }
}

/// The real programs on a file: a recovery key that systemd-cryptenroll made looks like a key file's slot, and stays.
#[test]
fn with_the_real_cryptsetup_a_recovery_key_stays() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let found = |tool: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()));
    if !found("cryptsetup") || !found("systemd-cryptenroll") {
        eprintln!("skipped: cryptsetup or systemd-cryptenroll not found");
        return;
    }
    let dir = std::env::temp_dir().join(format!("kept-encrypted-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (image, old, new) = (dir.join("home.img"), dir.join("old.key"), dir.join("new.key"));
    std::fs::File::create(&image).unwrap().set_len(64 << 20).unwrap();
    std::fs::write(&old, OLD_KEY).unwrap();
    let run = |program: &str, args: &[&str], stdin: &str| {
        let mut c = Command::new(program);
        let mut child = c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let r = child.wait_with_output().unwrap();
        (r.status.code(), String::from_utf8_lossy(&r.stdout).trim().to_string())
    };
    let (img, key) = (image.to_str().unwrap(), old.to_str().unwrap());
    let fast = ["--batch-mode", "--pbkdf", "pbkdf2", "--pbkdf-force-iterations", "1000", "--key-file", key];
    assert_eq!(run("cryptsetup", &[&["luksFormat", "--type", "luks2"], &fast[..], &[img]].concat(), "").0, Some(0));
    let salt = |image: &str| {
        let dump = install_system::pyjson::loads(&run("cryptsetup", &["luksDump", "--dump-json-metadata", image], "").1, 64).unwrap();
        dump.at("keyslots").at("0").at("kdf").at("salt").as_str().unwrap().to_string()
    };
    let mark = format!(r#"{{"type":"yggdrasil-keyfile","keyslots":["0"],"salt":"{}"}}"#, salt(img));
    assert_eq!(run("cryptsetup", &["token", "import", img], &mark).0, Some(0));
    assert_eq!(run("cryptsetup", &[&["luksAddKey"], &fast[..], &[img, "-"]].concat(), OLD_PW).0, Some(0));
    let (code, recovery) = run("systemd-cryptenroll", &[&format!("--unlock-key-file={key}"), "--recovery-key", img], "");
    assert_eq!(code, Some(0));

    // the same with another key in the marked slot, and with an encryption that was begun anew
    let (changed, begun) = (dir.join("changed.img"), dir.join("begun.img"));
    std::fs::copy(&image, &changed).unwrap();
    std::fs::copy(&image, &begun).unwrap();
    std::fs::write(&new, "a person's own").unwrap();
    let change = [&["luksChangeKey"], &fast[..], &[changed.to_str().unwrap(), new.to_str().unwrap()]].concat();
    assert_eq!(run("cryptsetup", &change, "").0, Some(0));
    assert!(salt(changed.to_str().unwrap()) != salt(img), "the slot's number is the same, its salt is not");
    let (live, mut f) = computer(Luks { inside: "ext4".into(), image: Some(changed.clone()), ..Default::default() }, true);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{:?}", f.out);
    let own = ["open", "--test-passphrase", "--key-file", new.to_str().unwrap(), changed.to_str().unwrap()];
    assert_eq!(run("cryptsetup", &own, "").0, Some(0), "it still opens");
    let init = ["reencrypt", "--init-only", "--force-offline-reencrypt", "--batch-mode", "--pbkdf", "pbkdf2"];
    let init = [&init[..], &["--pbkdf-force-iterations", "1000", "--key-slot", "1", "--key-file", "-", begun.to_str().unwrap()]].concat();
    assert_eq!(run("cryptsetup", &init, OLD_PW).0, Some(0));
    let (live, mut f) = computer(Luks { inside: "ext4".into(), image: Some(begun.clone()), ..Default::default() }, true);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 1, "{:?}", f.out);
    assert!(f.out.last().unwrap().starts_with(&format!("ERROR {UNFINISHED}")), "{:?}", f.out.last());

    let (live, mut f) = computer(Luks { inside: "ext4".into(), image: Some(image.clone()), ..Default::default() }, true);
    assert_eq!(live.run(&mut f, &[], &plan("/home", &typed(OLD_PW), true)), 0, "{:?}", f.out);
    std::fs::copy(format!("{}/etc/cryptsetup-keys.d/example-home.key", live.target()), &new).unwrap();
    let opens = |with: &str, stdin: &str| run("cryptsetup", &["open", "--test-passphrase", "--key-file", with, img], stdin).0;
    assert_eq!(opens(key, ""), Some(2), "the earlier system's key");
    assert_eq!(opens(new.to_str().unwrap(), ""), Some(0), "the new system's key");
    assert_eq!(opens("-", OLD_PW), Some(0), "the password");
    assert_eq!(opens("-", &recovery), Some(0), "the recovery key");
    let dump = run("cryptsetup", &["luksDump", img], "").1;
    assert!(dump.contains("Example-home-crypt") && dump.matches("yggdrasil-keyfile").count() == 1, "{dump}");
    let _ = std::fs::remove_dir_all(&dir);
}
