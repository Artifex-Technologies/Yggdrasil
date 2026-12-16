//! Secure Boot: its state as the firmware gives it (YGG-266) and, for an OS that asks for it (`secure_boot = yes` in its
//! installer integration file, YGG-296), what the install does to set it up: its own keys (sbctl), a GRUB built for it, the
//! boot files signed, and the keys enrolled at the new system's first start.
//!
//! The state is UEFI's global variables `SecureBoot` and `SetupMode`, read through efivarfs (`/sys/firmware/efi/efivars`,
//! `Host::efi` + `/efivars`). Each file there is 4 bytes of the variable's attributes, then its data: one byte, 0 or 1, for
//! these two.
//!
//! The rest of this file is pure: what is decided from what was read (`decide`), the files to sign (`files`), what sbctl said
//! (`unsigned`) and the enrollment's command line (`enroll_argv`). The install's steps that use them are in install.rs; the
//! first start's enrollment is `enroll_main` below.

use std::path::Path;

/// The EFI global variables' GUID (EFI_GLOBAL_VARIABLE), the second half of their efivarfs names.
pub const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The firmware starts only boot loaders signed with a key it holds.
    On,
    Off,
    /// No platform key enrolled: nothing is checked, and keys can be enrolled.
    SetupMode,
    /// The firmware has no SecureBoot variable: it has no Secure Boot at all.
    Absent,
    /// A variable could not be read, or held something else than 0 or 1.
    Unknown,
}

impl State {
    /// The state in plain words, for the install's INFO line.
    pub fn words(self) -> &'static str {
        match self {
            State::On => "Secure Boot is on",
            State::Off => "Secure Boot is off",
            State::SetupMode => "Secure Boot is in setup mode (no keys enrolled, so nothing is checked at start-up)",
            State::Absent => "this computer's firmware has no Secure Boot",
            State::Unknown => "Secure Boot's state could not be read",
        }
    }
}

/// One variable's byte: None when the firmware has no such variable, Err when it cannot be read or is not one byte.
fn byte(efivars: &Path, name: &str) -> Result<Option<u8>, ()> {
    match std::fs::read(efivars.join(format!("{name}-{GLOBAL}"))) {
        Ok(b) if b.len() == 5 => Ok(Some(b[4])),
        Ok(_) => Err(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Secure Boot's state from the efivarfs folder `efivars`. Setup mode first: then Secure Boot checks nothing, whatever its
/// own variable says. Without the folder (efivarfs not mounted) nothing can be told.
pub fn state(efivars: &Path) -> State {
    if !efivars.is_dir() {
        return State::Unknown;
    }
    let (Ok(secure), Ok(setup)) = (byte(efivars, "SecureBoot"), byte(efivars, "SetupMode")) else {
        return State::Unknown;
    };
    match (secure, setup) {
        (_, Some(1)) => State::SetupMode,
        (_, Some(v)) if v != 0 => State::Unknown,
        (Some(1), _) => State::On,
        (Some(0), _) => State::Off,
        (None, _) => State::Absent,
        _ => State::Unknown,
    }
}

/// What GRUB is installed with under Secure Boot, both for its named copy and the fallback copy (GRUB 2.16). The firmware
/// checks GRUB's own file; GRUB then checks everything it loads (lockdown), and it refuses all of it ("verification requested
/// but nobody cares") unless a verifier takes the file. Without shim, the verifiers that can are the `tpm` module (it takes
/// and measures every file, command and the kernel command line, and needs no signature file for each: the only one with
/// that property) and the `pgp` one (a detached .sig for every file). `--disable-shim-lock` keeps GRUB from asking a shim
/// that is not there to verify the kernel; the kernel itself is then checked by the firmware, against the keys enrolled
/// (loader/efi/linux.c hands a modern kernel to LoadImage).
pub const GRUB_OPTIONS: [&str; 2] = ["--disable-shim-lock", "--modules=tpm"];

/// Where the first start's enrollment is waiting for its one try (root only): present only when the install signed
/// everything and the check passed.
pub const MARKER: &str = "/var/lib/yggdrasil-install/secure-boot-pending";
/// The unit that runs `yggdrasil-install-system --secure-boot-enroll` once, after the new system reached its graphical target.
pub const UNIT: &str = "yggdrasil-secure-boot-enroll.service";
/// What sbctl keeps of the files it signs (one object, a file's path to where it came from and went to).
pub const FILES_DB: &str = "/var/lib/sbctl/files.json";
/// Where sbctl keeps its keys (its own check for "installed" is the first one), and where older sbctl versions did. The folder
/// above them, /var/lib/sbctl, is no sign of keys: sbctl's package hook makes it, with empty lists, in every image that has it.
pub const KEYS_DIRS: [&str; 2] = ["/var/lib/sbctl/keys", "/usr/share/secureboot/keys"];
/// What makes sbctl use another layout than the one this install sets up (sbctl 0.18): its own configuration file (key folder and list
/// of signed files named in it), or the old /usr/share/secureboot folder where it keeps them without one.
pub const SBCTL_CONFIG: [&str; 2] = ["/etc/sbctl/sbctl.conf", "/usr/share/secureboot"];
/// sbctl asks lsblk for the EFI partition, which does not work in a chroot; it is told. On the new system the same place.
pub const ESP_PATH: &str = "ESP_PATH=/boot/efi";

/// Whether the computer has a TPM 2.0: the kernel's first TPM (`dir`/tpm0, /sys/class/tpm) says its version.
pub fn tpm2(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("tpm0/tpm_version_major")).is_ok_and(|v| v.trim() == "2")
}

/// The names under the EFI partition's EFI folder that are neither the fallback folder (BOOT), Windows' (Microsoft) nor `ours`,
/// compared without case, sorted: other systems' boot loaders, which may stop starting once Secure Boot checks them (nothing of
/// theirs is signed with our keys).
pub fn other_loaders(esp_efi: &Path, ours: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(esp_efi) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let n = n.to_ascii_lowercase();
            n != "boot" && n != "microsoft" && n != ours.to_ascii_lowercase()
        })
        .collect();
    names.sort();
    names
}

/// What the install does about Secure Boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Keys, a GRUB built for it, every boot file signed, the keys enrolled at the first start.
    SetUp,
    /// Left as it is, and why (one INFO line).
    Not(String),
    /// Left as it is because the system image itself is wrong (one WARN line).
    Refused(String),
}

/// Whether Secure Boot is set up, from what the install found (all of it read once, at the start of step 7, before GRUB is
/// installed: its options depend on this), for an OS that asked for it.
pub fn decide(state: State, tpm2: bool, sbctl_present: bool, keys_in_image: bool, sbctl_configured: bool, others: &[String]) -> Decision {
    let not = |why: &str| Decision::Not(why.to_string());
    match state {
        State::SetupMode => {}
        State::On | State::Off => {
            return Decision::Not(format!(
                "the firmware is not in setup mode ({}); clear its Secure Boot keys before installing to have it set up",
                state.words().to_lowercase()
            ))
        }
        State::Absent => return not("this computer's firmware has no Secure Boot"),
        State::Unknown => return not("Secure Boot's state could not be read"),
    }
    if !tpm2 {
        return not("this computer has no TPM 2.0, which GRUB needs under Secure Boot");
    }
    if !sbctl_present {
        return not("the system has no sbctl to make and use the keys");
    }
    if keys_in_image {
        return Decision::Refused("Secure Boot keys came with the system image: they are never reused".to_string());
    }
    if sbctl_configured {
        return Decision::Refused("the system image configures sbctl itself".to_string());
    }
    if !others.is_empty() {
        return Decision::Not(format!(
            "another system's boot loader is on the EFI partition ({}) and may stop starting unless Microsoft signed it",
            others.join(", ")
        ));
    }
    Decision::SetUp
}

/// The boot files to sign, as paths inside the new system, in the order they are signed: GRUB's own file (`loader_id`'s
/// folder on the EFI partition), the fallback copy when one was written, every kernel, and memtest when it is there. Never
/// anything of Windows' or of another system's.
pub fn files(loader_id: &str, fallback: bool, memtest: bool, kernels: &[String]) -> Vec<String> {
    let mut list = vec![format!("/boot/efi/EFI/{loader_id}/grubx64.efi")];
    if fallback {
        list.push("/boot/efi/EFI/BOOT/BOOTX64.EFI".to_string());
    }
    let mut kernels: Vec<&String> = kernels.iter().collect();
    kernels.sort();
    list.extend(kernels.into_iter().map(|k| format!("/boot/{k}")));
    if memtest {
        list.push("/boot/memtest86+/memtest86x64.efi".to_string());
    }
    list
}

/// Which of the `wanted` files `sbctl verify --json` did not report as signed: every one it names with an `is_signed` other
/// than 1 and every one it does not name at all. Err when what it printed is not JSON, is empty or is not a list: sbctl exits
/// 0 for unsigned files and prints nothing for a file that is not a program, so only what parses counts.
pub fn unsigned(json: &str, wanted: &[String]) -> Result<Vec<String>, String> {
    let Ok(parsed) = crate::pyjson::loads(json.trim(), 8) else {
        return Err("sbctl verify did not print JSON".to_string());
    };
    let Some(list) = parsed.as_list() else {
        return Err("sbctl verify did not print a list".to_string());
    };
    let signed: Vec<&str> =
        list.iter().filter(|e| e.at("is_signed").whole() == Some(1)).filter_map(|e| e.at("file_name").as_str()).collect();
    Ok(wanted.iter().filter(|w| !signed.contains(&w.as_str())).cloned().collect())
}

/// `sbctl verify --json FILES`, as `Ctx::inside` runs it (after `env`, so the first word sets a variable): the ESP is named,
/// since sbctl cannot find it in a chroot. On the new system itself the caller puts `env` first.
pub fn verify_argv(files: &[String]) -> Vec<String> {
    let mut argv: Vec<String> = [ESP_PATH, "sbctl", "verify", "--json"].iter().map(|s| s.to_string()).collect();
    argv.extend_from_slice(files);
    argv
}

/// `sbctl enroll-keys`: ours and Microsoft's (`--microsoft`: Windows' boot manager and graphics cards' firmware are signed by
/// them; with it, as with `-t`, `-a` or `--yolo`, sbctl skips its check of the firmware's event log for option ROMs, since
/// Microsoft's Option ROM CA is then in db), `--ignore-immutable` (skips only sbctl's check of efivarfs' immutable flag on the keys: sbctl clears it where it writes),
/// and with the firmware's own default keys for db and KEK when `builtin` (its vendor's option ROMs). Never `--yolo` or
/// `--yes-this-might-brick-my-machine`, `-t`/`--tpm-eventlog`, nor `-a`/`--append`.
pub fn enroll_argv(builtin: bool) -> Vec<String> {
    let mut argv: Vec<String> = ["sbctl", "enroll-keys", "--microsoft", "--ignore-immutable"].iter().map(|s| s.to_string()).collect();
    if builtin {
        argv.push("--firmware-builtin=db,KEK".to_string());
    }
    argv
}

/// What the first start's enrollment says when it worked.
pub const ENROLLED: &str = "Secure Boot keys enrolled (ours and Microsoft's, for Windows and graphics cards' firmware); Secure Boot \
checks start at the next start when the firmware's Secure Boot option is on; the install USB stick then starts only with \
Secure Boot off";

/// What a program said, for the end of a WARN: the end of its error output (its output when that is empty), as the install says a
/// failed program.
pub fn said(r: &crate::py::R<crate::sys::Output>) -> String {
    match r {
        Ok(o) => crate::py::tail_chars(pycompat::strip(if o.stderr.is_empty() { &o.stdout } else { &o.stderr }), 400).to_string(),
        Err(crate::py::Fail::Stop(m) | crate::py::Fail::Crash(m)) => m.clone(),
    }
}

/// `what`, then ": " and what the program said when it said anything.
pub fn with_said(what: &str, r: &crate::py::R<crate::sys::Output>) -> String {
    let said = said(r);
    if said.is_empty() {
        what.to_string()
    } else {
        format!("{what}: {said}")
    }
}

/// The files `sbctl verify` must find signed, from sbctl's own list (`/var/lib/sbctl/files.json`, text): an object of each signed
/// file's input path to `{"file", "output_file"}`, where the output is the file that is signed (`sbctl sign -o` makes it another
/// than the input) and the one `sbctl verify` checks. None when the list is not that shape, is empty, or an entry has no output.
pub fn signed_outputs(text: &str) -> Option<Vec<String>> {
    let parsed = crate::pyjson::loads(text, 8).ok()?;
    let list = parsed.as_dict().filter(|d| !d.is_empty())?;
    let mut out: Vec<String> = vec![];
    for (_, entry) in list.iter() {
        let file = entry.at("output_file").as_str().filter(|f| !f.is_empty())?;
        if !out.iter().any(|o| o == file) {
            out.push(file.to_string());
        }
    }
    Some(out)
}

/// `--secure-boot-enroll`, run once by `UNIT` after the new system reached its graphical target (the trial: the signed GRUB
/// with its TPM module and the signed kernel started on this computer, still in setup mode). `root` is "" on the new system.
/// One try: the marker is removed, and that made durable, before anything that touches the firmware, and every check is made
/// again, since the computer may have changed since the install. Says INFO or WARN lines; exit code 0 enrolled or nothing to
/// do, 1 not enrolled.
pub fn enroll_main(root: &str, host: &crate::install::Host, sys: &mut dyn crate::sys::System) -> i32 {
    let marker = format!("{root}{MARKER}");
    if !Path::new(&marker).exists() {
        return 0;
    }
    let say = |sys: &mut dyn crate::sys::System, kind: &str, text: &str| {
        let _ = sys.out(&format!("{kind} {text}"));
    };
    let warn = |sys: &mut dyn crate::sys::System, why: &str| {
        say(sys, "WARN", &format!("Secure Boot keys not enrolled: {why}"));
        1
    };
    if sys.euid() != 0 {
        say(sys, "ERROR", "yggdrasil-install-system --secure-boot-enroll needs root");
        return 1;
    }
    // one try: the marker goes first and for good (the folder written out), since the firmware is written right after and
    // a power cut or a crash must never make it a second one; nothing is run when it cannot be done
    match std::fs::remove_file(&marker) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(_) => return warn(sys, "the marker could not be removed"),
    }
    let parent = Path::new(&marker).parent().unwrap_or(Path::new("/"));
    if std::fs::File::open(parent).and_then(|d| d.sync_all()).is_err() {
        return warn(sys, "the marker's removal could not be written out");
    }
    let state = state(Path::new(&format!("{}/efivars", host.efi)));
    if state != State::SetupMode {
        return warn(sys, &format!("the firmware is no longer in setup mode ({})", state.words().to_lowercase()));
    }
    if !tpm2(Path::new(&host.tpm)) {
        return warn(sys, "this computer has no TPM 2.0 now, which GRUB needs under Secure Boot");
    }
    // what sbctl signed, read from its own list: the files it checks, which are each entry's output
    let Some(wanted) = std::fs::read_to_string(format!("{root}{FILES_DB}")).ok().and_then(|t| signed_outputs(&t)) else {
        return warn(sys, "sbctl's list of signed files is missing or not as sbctl writes it");
    };
    let mut verify = vec!["env".to_string()];
    verify.extend(verify_argv(&wanted));
    let ran = sys.run(&verify, None);
    let verified = match &ran {
        Ok(r) => unsigned(&r.stdout, &wanted),
        Err(_) => Err("sbctl verify could not be run".to_string()),
    };
    match verified {
        Ok(missing) if missing.is_empty() => {}
        Ok(missing) => return warn(sys, &format!("not signed: {}", missing.join(", "))),
        Err(why) => return warn(sys, &with_said(&why, &ran)),
    }
    // the firmware's own keys too, and once more without them when that fails, for whatever cause (nothing is written before every
    // list is built)
    let mut last = sys.run(&enroll_argv(true), None);
    if matches!(&last, Ok(r) if r.code == 0) {
        say(sys, "INFO", ENROLLED);
        return 0;
    }
    say(sys, "INFO", &with_said("enrolling with the firmware's own keys failed; trying once more without them", &last));
    last = sys.run(&enroll_argv(false), None);
    if matches!(&last, Ok(r) if r.code == 0) {
        say(sys, "INFO", ENROLLED);
        return 0;
    }
    warn(sys, &with_said("sbctl enroll-keys failed; the system starts as before", &last))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up efivars folder: each variable as efivarfs shows it (attributes NV+BS+RT, then its byte), None: not there.
    fn efivars(name: &str, secure: Option<&[u8]>, setup: Option<&[u8]>) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("install-system-efivars-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (var, data) in [("SecureBoot", secure), ("SetupMode", setup)] {
            if let Some(data) = data {
                std::fs::write(dir.join(format!("{var}-{GLOBAL}")), [&[0x06, 0, 0, 0][..], data].concat()).unwrap();
            }
        }
        dir
    }

    #[test]
    fn secure_boot_on_off_and_setup_mode_from_the_firmwares_variables() {
        for (name, secure, setup, want, words) in [
            ("on", Some(&[1u8][..]), Some(&[0u8][..]), State::On, "Secure Boot is on"),
            ("off", Some(&[0][..]), Some(&[0][..]), State::Off, "Secure Boot is off"),
            (
                "setup",
                Some(&[0][..]),
                Some(&[1][..]),
                State::SetupMode,
                "Secure Boot is in setup mode (no keys enrolled, so nothing is checked at start-up)",
            ),
            // older firmware without SetupMode still says SecureBoot
            ("on-no-setup", Some(&[1][..]), None, State::On, "Secure Boot is on"),
            ("absent", None, None, State::Absent, "this computer's firmware has no Secure Boot"),
            ("bad-value", Some(&[2][..]), Some(&[0][..]), State::Unknown, "Secure Boot's state could not be read"),
            ("bad-setup", Some(&[1][..]), Some(&[7][..]), State::Unknown, "Secure Boot's state could not be read"),
            ("too-long", Some(&[1, 0][..]), Some(&[0][..]), State::Unknown, "Secure Boot's state could not be read"),
            ("empty", Some(&[][..]), Some(&[0][..]), State::Unknown, "Secure Boot's state could not be read"),
        ] {
            let dir = efivars(name, secure, setup);
            assert_eq!(state(&dir), want, "{name}");
            assert_eq!(state(&dir).words(), words, "{name}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        // no folder (efivarfs not mounted): not "no Secure Boot", but nothing known
        assert_eq!(state(Path::new("/nonexistent/efivars")), State::Unknown);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("install-system-sb-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_tpm_2_is_told_by_the_kernels_version_file() {
        for (name, text, want) in
            [("two", Some("2\n"), true), ("one", Some("1\n"), false), ("empty", Some(""), false), ("none", None, false)]
        {
            let dir = scratch(name);
            if let Some(text) = text {
                std::fs::create_dir_all(dir.join("tpm0")).unwrap();
                std::fs::write(dir.join("tpm0/tpm_version_major"), text).unwrap();
            }
            assert_eq!(tpm2(&dir), want, "{name}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert!(!tpm2(Path::new("/nonexistent/tpm")));
    }

    #[test]
    fn other_systems_boot_loaders_are_the_names_besides_ours_windows_and_the_fallback() {
        let dir = scratch("loaders");
        for n in ["BOOT", "Microsoft", "example", "systemd", "Fedora"] {
            std::fs::create_dir_all(dir.join(n)).unwrap();
        }
        assert_eq!(other_loaders(&dir, "Example"), ["Fedora", "systemd"], "without case, sorted");
        assert_eq!(other_loaders(&dir, "systemd"), ["Fedora", "example"], "ours is ignored");
        assert!(other_loaders(Path::new("/nonexistent/EFI"), "x").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn no(why: &str) -> Decision {
        Decision::Not(why.to_string())
    }

    #[test]
    fn secure_boot_is_set_up_only_from_setup_mode_with_everything_in_place() {
        let none: &[String] = &[];
        assert_eq!(decide(State::SetupMode, true, true, false, false, none), Decision::SetUp);
        // on and off: the keys cannot be enrolled, and the way to have it set up is said
        for state in [State::On, State::Off] {
            let Decision::Not(why) = decide(state, true, true, false, false, none) else { panic!("{state:?}") };
            assert!(why.starts_with("the firmware is not in setup mode ("), "{why}");
            assert!(why.ends_with("clear its Secure Boot keys before installing to have it set up"), "{why}");
        }
        // no Secure Boot at all, or a state that could not be read: no advice about clearing keys
        assert_eq!(decide(State::Absent, true, true, false, false, none), no("this computer's firmware has no Secure Boot"));
        assert_eq!(decide(State::Unknown, true, true, false, false, none), no("Secure Boot's state could not be read"));
        assert_eq!(
            decide(State::SetupMode, false, true, false, false, none),
            no("this computer has no TPM 2.0, which GRUB needs under Secure Boot")
        );
        assert_eq!(decide(State::SetupMode, true, false, false, false, none), no("the system has no sbctl to make and use the keys"));
        assert_eq!(
            decide(State::SetupMode, true, true, true, false, none),
            Decision::Refused("Secure Boot keys came with the system image: they are never reused".into())
        );
        assert_eq!(
            decide(State::SetupMode, true, true, false, false, &["Fedora".to_string(), "systemd".to_string()]),
            no("another system's boot loader is on the EFI partition (Fedora, systemd) and may stop starting unless Microsoft signed it")
        );
        assert_eq!(
            decide(State::SetupMode, true, true, false, true, none),
            Decision::Refused("the system image configures sbctl itself".into())
        );
        // every combination: only the one all-clear row sets it up
        for bits in 0..32u8 {
            let (tpm, sbctl, keys, others, configured) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0, bits & 16 != 0);
            let o: Vec<String> = if others { vec!["x".into()] } else { vec![] };
            for state in [State::On, State::Off, State::SetupMode, State::Absent, State::Unknown] {
                let want = state == State::SetupMode && tpm && sbctl && !keys && !configured && !others;
                assert_eq!(decide(state, tpm, sbctl, keys, configured, &o) == Decision::SetUp, want, "{bits} {state:?}");
            }
        }
    }

    #[test]
    fn sbctls_list_of_signed_files_gives_the_outputs_it_checks() {
        let real = r#"{"/boot/vmlinuz-linux": {"file": "/boot/vmlinuz-linux", "output_file": "/boot/vmlinuz-linux"},
                       "/usr/lib/fwupd/efi/fwupdx64.efi": {"file": "/usr/lib/fwupd/efi/fwupdx64.efi", "output_file": "/usr/lib/fwupd/efi/fwupdx64.efi.signed"}}"#;
        assert_eq!(
            signed_outputs(real),
            Some(vec!["/boot/vmlinuz-linux".to_string(), "/usr/lib/fwupd/efi/fwupdx64.efi.signed".to_string()]),
            "the output, not the input"
        );
        let same = r#"{"/a": {"file": "/a", "output_file": "/x"}, "/b": {"file": "/b", "output_file": "/x"}}"#;
        assert_eq!(signed_outputs(same), Some(vec!["/x".to_string()]), "each output once");
        for bad in [
            "",
            "{}",
            "[]",
            "not json",
            r#"{"/a": {}}"#,
            r#"{"/a": {"file": "/a"}}"#,
            r#"{"/a": {"output_file": ""}}"#,
            r#"{"/a": "/a"}"#,
            r#"{"/a": {"output_file": 1}}"#,
        ] {
            assert_eq!(signed_outputs(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_files_to_sign_are_ours_only_and_never_windows() {
        let kernels = ["vmlinuz-linux-lts".to_string(), "vmlinuz-linux".to_string()];
        assert_eq!(
            files("Example", true, true, &kernels),
            [
                "/boot/efi/EFI/Example/grubx64.efi",
                "/boot/efi/EFI/BOOT/BOOTX64.EFI",
                "/boot/vmlinuz-linux",
                "/boot/vmlinuz-linux-lts",
                "/boot/memtest86+/memtest86x64.efi"
            ]
        );
        // an EFI partition kept beside Windows: no fallback copy, so nothing of EFI/BOOT or EFI/Microsoft
        let kept = files("Example", false, false, &kernels[1..]);
        assert_eq!(kept, ["/boot/efi/EFI/Example/grubx64.efi", "/boot/vmlinuz-linux"]);
        for f in files("Example", true, true, &kernels).iter().chain(kept.iter()) {
            assert!(!f.contains("Microsoft") && !f.contains("fwupd"), "{f}");
        }
    }

    #[test]
    fn only_json_that_says_every_file_is_signed_counts() {
        let wanted = ["/a".to_string(), "/b".to_string()];
        let ok = r#"[{"file_name": "/a", "is_signed": 1}, {"file_name": "/b", "is_signed": 1}]"#;
        assert_eq!(unsigned(ok, &wanted), Ok(vec![]));
        assert_eq!(unsigned(&format!(" {ok}\n"), &wanted), Ok(vec![]), "whitespace around it");
        let bad = r#"[{"file_name": "/a", "is_signed": 0}, {"file_name": "/b", "is_signed": -1}]"#;
        assert_eq!(unsigned(bad, &wanted), Ok(vec!["/a".to_string(), "/b".to_string()]), "0 and -1 are named");
        // a wanted file missing from the JSON counts as unsigned; a file it was not asked about is ignored
        let some = r#"[{"file_name": "/a", "is_signed": 1}, {"file_name": "/zzz", "is_signed": 0}]"#;
        assert_eq!(unsigned(some, &wanted), Ok(vec!["/b".to_string()]));
        assert_eq!(unsigned("[]", &wanted), Ok(wanted.to_vec()));
        for broken in ["", "   ", "not json", "{\"a\": 1}", "\"a\"", "[{"] {
            assert!(unsigned(broken, &wanted).is_err(), "{broken:?}");
        }
    }

    #[test]
    fn enrollment_keeps_microsofts_keys_and_never_skips_sbctls_checks() {
        let with = enroll_argv(true);
        assert_eq!(with, ["sbctl", "enroll-keys", "--microsoft", "--ignore-immutable", "--firmware-builtin=db,KEK"]);
        assert_eq!(enroll_argv(false), ["sbctl", "enroll-keys", "--microsoft", "--ignore-immutable"]);
        for argv in [enroll_argv(true), enroll_argv(false)] {
            for banned in ["--yolo", "--yes-this-might-brick-my-machine", "-t", "--tpm-eventlog", "--append", "-a"] {
                assert!(!argv.iter().any(|a| a == banned), "{banned}");
            }
        }
        assert_eq!(verify_argv(&["/a".to_string()]), ["ESP_PATH=/boot/efi", "sbctl", "verify", "--json", "/a"]);
    }
}
