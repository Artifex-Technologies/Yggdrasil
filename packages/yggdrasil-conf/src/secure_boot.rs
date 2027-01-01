//! Secure Boot's state as the firmware gives it (YGG-266): UEFI's global variables `SecureBoot` and `SetupMode`, read through
//! efivarfs (`/sys/firmware/efi/efivars`). Each file there is 4 bytes of the variable's attributes, then its data: one byte, 0
//! or 1, for these two. The installer (what it says about Secure Boot and whether it sets it up), the fingerprint reader's
//! trust check and the graphics card unlock's refusal all read it here. And the system's own keys: whether sbctl made any
//! (`own_keys`, for the installer) and whether the firmware holds this install's (`keys_enrolled`, for the fingerprint reader).

use std::path::Path;

/// Where the kernel shows the firmware's variables.
pub const EFIVARS: &str = "/sys/firmware/efi/efivars";

/// The EFI global variables' GUID (EFI_GLOBAL_VARIABLE), the second half of their efivarfs names.
pub const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// Where sbctl keeps its keys (its own check for "installed" is the first one), and where older sbctl versions did. The folder
/// above them, /var/lib/sbctl, is no sign of keys: sbctl's package hook makes it, with empty lists, in every image that has it.
const KEYS_DIRS: [&str; 2] = ["/var/lib/sbctl/keys", "/usr/share/secureboot/keys"];

/// Whether sbctl made Secure Boot keys in the system under `root`. No sign that the system starts with Secure Boot on: the keys are
/// there too when a signature failed or the firmware never took them (`keys_enrolled`).
pub fn own_keys(root: &Path) -> bool {
    KEYS_DIRS.iter().any(|d| root.join(d.trim_start_matches('/')).symlink_metadata().is_ok())
}

/// The certificate of the key sbctl signs with (PEM; only root can read it there).
pub const SBCTL_CERTIFICATE: &str = "/var/lib/sbctl/keys/db/db.pem";

/// That certificate as the install left it for every account. Not there when the install did not set Secure Boot up, or found a file
/// that the system starts with not signed with it (it looks after it has left this, and takes it away again then).
pub const SIGNED_WITH: &str = "/var/lib/yggdrasil-install/secure-boot.pem";

/// The firmware's list of the certificates that may sign what it starts (UEFI's `db`, with EFI_IMAGE_SECURITY_DATABASE_GUID).
pub const DB: &str = "db-d719b2cb-3d3a-4596-a3bc-dad00e67656f";

/// The kind of a list of X.509 certificates in it (EFI_CERT_X509_GUID, a5c059a1-94e4-4aa7-87b5-ab155c2bf072, as UEFI stores it).
const X509: [u8; 16] = [0xa1, 0x59, 0xc0, 0xa5, 0xe4, 0x94, 0xa7, 0x4a, 0x87, 0xb5, 0xab, 0x15, 0x5c, 0x2b, 0xf0, 0x72];

/// Whether Secure Boot can be switched on for the system under `root`: its install signed what it starts with (`SIGNED_WITH`), and
/// the firmware (`efivars`) holds that very certificate now and is not in setup mode. The firmware is asked each time: it may never
/// have taken the keys, they can be cleared, changed or put back to the factory's later, and the disk can be moved to another
/// computer. None: not known, as the firmware cannot be asked (no efivarfs, a variable that is not there or cannot be read, a `db`
/// that does not add up). What it cannot see is a file that was changed or built unsigned after the install, and a TPM switched off
/// under GRUB (which needs one under Secure Boot). Needs no root.
pub fn keys_enrolled(root: &Path, efivars: &Path) -> Option<bool> {
    let signed_with = std::fs::read_to_string(root.join(SIGNED_WITH.trim_start_matches('/'))).ok().and_then(|t| certificate(&t));
    let Some(signed_with) = signed_with else { return Some(false) };
    match state(efivars) {
        State::SetupMode => Some(false),
        State::Absent | State::Unknown => None,
        // the first 4 bytes are the variable's attributes
        State::On | State::Off => has_certificate(std::fs::read(efivars.join(DB)).ok()?.get(4..)?, &signed_with),
    }
}

/// The first certificate in a PEM text, as the firmware stores it (DER). None: there is none.
pub fn certificate(pem: &str) -> Option<Vec<u8>> {
    let (_, rest) = pem.split_once("-----BEGIN CERTIFICATE-----")?;
    let (text, _) = rest.split_once("-----END CERTIFICATE-----")?;
    crate::base64::decode(text).filter(|der| !der.is_empty())
}

/// Whether `lists` (EFI_SIGNATURE_LISTs, one after the other: the kind, the list's, its header's and one entry's size, the header,
/// the entries, each its owner and then its data) has this certificate. None: a list before it does not add up.
fn has_certificate(mut lists: &[u8], certificate: &[u8]) -> Option<bool> {
    let size = |at: usize, b: &[u8]| b.get(at..at + 4).map(|n| u32::from_le_bytes([n[0], n[1], n[2], n[3]]) as usize);
    while !lists.is_empty() {
        let (list, header, entry) = (size(16, lists)?, size(20, lists)?, size(24, lists)?);
        let entries = lists.get(header.checked_add(28)?..list)?;
        // an entry has data after its owner's 16 bytes
        if entry <= 16 || entries.len() % entry != 0 {
            return None;
        }
        if lists[..16] == X509 && entries.chunks_exact(entry).any(|e| &e[16..] == certificate) {
            return Some(true);
        }
        lists = &lists[list..];
    }
    Some(false)
}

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
            State::SetupMode => "Secure Boot is in setup mode (no keys are enrolled, so nothing is checked at startup)",
            State::Absent => "this computer doesn't support Secure Boot",
            State::Unknown => "couldn't read the state of Secure Boot",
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
/// own variable says. Without the folder (a BIOS start; an unmounted efivarfs leaves an empty folder, which reads as Absent)
/// nothing can be told.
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

/// Whether Secure Boot is on, from the efivarfs folder `efivars`: true only for `State::On`. A check that needs Secure Boot on
/// fails closed with it (setup mode, an unreadable variable and a missing one all read as not on). A check that refuses while
/// Secure Boot is on must not use it alone: it would refuse less; it matches on `state` and decides what an unreadable one means.
pub fn on(efivars: &Path) -> bool {
    state(efivars) == State::On
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::slice::from_ref;

    /// A made-up efivars folder: each variable as efivarfs shows it (attributes NV+BS+RT, then its byte), None: not there.
    fn efivars(name: &str, secure: Option<&[u8]>, setup: Option<&[u8]>) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yggdrasil-conf-efivars-{}-{name}", std::process::id()));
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
                "Secure Boot is in setup mode (no keys are enrolled, so nothing is checked at startup)",
            ),
            // older firmware without SetupMode still says SecureBoot
            ("on-no-setup", Some(&[1][..]), None, State::On, "Secure Boot is on"),
            ("absent", None, None, State::Absent, "this computer doesn't support Secure Boot"),
            ("bad-value", Some(&[2][..]), Some(&[0][..]), State::Unknown, "couldn't read the state of Secure Boot"),
            ("bad-setup", Some(&[1][..]), Some(&[7][..]), State::Unknown, "couldn't read the state of Secure Boot"),
            ("too-long", Some(&[1, 0][..]), Some(&[0][..]), State::Unknown, "couldn't read the state of Secure Boot"),
            ("empty", Some(&[][..]), Some(&[0][..]), State::Unknown, "couldn't read the state of Secure Boot"),
        ] {
            let dir = efivars(name, secure, setup);
            assert_eq!(state(&dir), want, "{name}");
            assert_eq!(state(&dir).words(), words, "{name}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        // no folder (a BIOS start): not "no Secure Boot", but nothing known
        assert_eq!(state(Path::new("/nonexistent/efivars")), State::Unknown);
    }

    #[test]
    fn the_systems_own_keys_are_sbctls_key_folder() {
        let root = std::env::temp_dir().join(format!("yggdrasil-conf-keys-{}", std::process::id()));
        for keys in KEYS_DIRS {
            let _ = std::fs::remove_dir_all(&root);
            // sbctl's package hook makes the folder above, with empty lists, in every image
            std::fs::create_dir_all(root.join("var/lib/sbctl")).unwrap();
            std::fs::write(root.join("var/lib/sbctl/files.json"), "").unwrap();
            assert!(!own_keys(&root), "sbctl installed, no keys made");
            std::fs::create_dir_all(root.join(keys.trim_start_matches('/'))).unwrap();
            assert!(own_keys(&root), "{keys}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A made-up certificate of `n` bytes. `OURS` is `cert(0x30, 41)` as PEM text.
    fn cert(first: u8, n: usize) -> Vec<u8> {
        [vec![first], vec![0x30; n - 1]].concat()
    }
    const OURS: &str =
        "-----BEGIN CERTIFICATE-----\nMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAw\nMDAwMDAwMDAwMDAwMDAwMDA=\n-----END CERTIFICATE-----\n";

    /// One signature list as UEFI stores it: its kind, a header of `header` bytes, and an entry for each certificate (all of one
    /// length), with sbctl's owner on every one: the owner does not tell whose key it is, as sbctl keeps it when it makes new keys.
    fn list(kind: &str, header: usize, certs: &[Vec<u8>]) -> Vec<u8> {
        let kind: Vec<u8> = (0..32).step_by(2).map(|i| u8::from_str_radix(&kind[i..i + 2], 16).unwrap()).collect();
        let entries: Vec<u8> = certs.iter().flat_map(|c| [&[0xaa; 16][..], c].concat()).collect();
        let size = |n: usize| (n as u32).to_le_bytes();
        let sizes = [size(28 + header + entries.len()), size(header), size(16 + certs[0].len())].concat();
        [kind, sizes, vec![0xee; header], entries].concat()
    }
    /// EFI_CERT_X509_GUID and EFI_CERT_SHA256_GUID (one file's checksum), written out here and not taken from the code.
    const CERTIFICATES: &str = "a159c0a5e494a74a87b5ab155c2bf072";
    const CHECKSUMS: &str = "2616c4c14c509240aca941f936934328";

    #[test]
    fn a_certificate_is_read_from_its_pem_text() {
        assert_eq!(certificate(OURS), Some(cert(0x30, 41)));
        assert_eq!(certificate(&format!("Subject: made up\n{OURS}{OURS}")), Some(cert(0x30, 41)), "the first one");
        for text in ["", "MDAw", "-----BEGIN CERTIFICATE-----\nMDAw\n", "-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n"] {
            assert_eq!(certificate(text), None, "{text}");
        }
        assert_eq!(certificate(&OURS.replace("MDA=", "M*A=")), None);
    }

    #[test]
    fn the_keys_are_enrolled_while_the_firmware_holds_the_certificate_the_files_are_signed_with() {
        let (ours, other) = (cert(0x30, 41), cert(0x31, 41));
        let microsoft = [list(CERTIFICATES, 0, &[cert(1, 60)]), list(CERTIFICATES, 0, &[cert(2, 70)])].concat();
        let sbctl = list(CERTIFICATES, 0, from_ref(&ours));
        let both = [microsoft.clone(), sbctl.clone()].concat();
        let changed = |at: usize, n: u32| [&both[..at], &n.to_le_bytes(), &both[at + 4..]].concat();
        let note = Some(OURS);
        let one = |n: u8| Some(vec![n]);
        let (on, off, setup) = ((one(1), one(0)), (one(0), one(0)), (one(0), one(1)));
        let (yes, no, not_known) = (Some(true), Some(false), None);
        for (name, note, db, (secure, setup), want) in [
            ("switched off", note, Some(both.clone()), off.clone(), yes),
            ("on", note, Some(both.clone()), on, yes),
            ("ours alone", note, Some(sbctl.clone()), off.clone(), yes),
            ("second in its list", note, Some(list(CERTIFICATES, 0, &[other.clone(), ours.clone()])), off.clone(), yes),
            ("in a list with a header", note, Some(list(CERTIFICATES, 12, from_ref(&ours))), off.clone(), yes),
            ("after a list with a header", note, Some([list(CHECKSUMS, 12, &[cert(3, 32)]), sbctl.clone()].concat()), off.clone(), yes),
            ("before a list that does not add up", note, Some([&sbctl[..], &both[..40]].concat()), off.clone(), yes),
            ("a file was not signed", None, Some(both.clone()), off.clone(), no),
            ("signed, never enrolled", note, Some(microsoft.clone()), off.clone(), no),
            ("signed, the firmware has no keys", note, None, setup.clone(), no),
            ("setup mode with the list left", note, Some(both.clone()), setup, no),
            ("new keys of the same owner enrolled", note, Some(list(CERTIFICATES, 0, &[other])), off.clone(), no),
            ("the start of ours", note, Some(list(CERTIFICATES, 0, &[cert(0x30, 40)])), off.clone(), no),
            ("more than ours", note, Some(list(CERTIFICATES, 0, &[cert(0x30, 42)])), off.clone(), no),
            ("a note that is not one", Some(""), Some(both.clone()), off.clone(), no),
            ("ours as a checksum", note, Some(list(CHECKSUMS, 0, &[ours])), off.clone(), no),
            ("no list", note, Some(vec![]), off.clone(), no),
            ("no db", note, None, off.clone(), not_known),
            ("a size past the end", note, Some(changed(16, u32::MAX)), off.clone(), not_known),
            ("a size shorter than a list's start", note, Some(changed(16, 27)), off.clone(), not_known),
            ("a header past its list", note, Some(changed(20, u32::MAX)), off.clone(), not_known),
            ("entries of no size", note, Some(changed(24, 0)), off.clone(), not_known),
            ("entries shorter than an owner", note, Some(changed(24, 4)), off.clone(), not_known),
            ("entries that do not fill their list", note, Some(changed(24, 75)), off.clone(), not_known),
            ("cut short", note, Some(sbctl[..60].to_vec()), off, not_known),
            ("Secure Boot's state unreadable", note, Some(both.clone()), (Some(vec![]), one(0)), not_known),
            ("a firmware without Secure Boot", note, Some(both.clone()), (None, None), not_known),
        ] {
            let vars = efivars("enrolled", secure.as_deref(), setup.as_deref());
            if let Some(db) = db {
                std::fs::write(vars.join("db-d719b2cb-3d3a-4596-a3bc-dad00e67656f"), [&[0x27, 0, 0, 0][..], &db].concat()).unwrap();
            }
            let root = vars.join("root");
            // sbctl's keys are there in every case: they are no sign
            std::fs::create_dir_all(root.join("var/lib/sbctl/keys")).unwrap();
            if let Some(note) = note {
                let file = root.join(SIGNED_WITH.trim_start_matches('/'));
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, note).unwrap();
            }
            assert_eq!(keys_enrolled(&root, &vars), want, "{name}");
            if note == Some(OURS) {
                assert_eq!(keys_enrolled(&root, &vars.join("none")), None, "{name}, without efivarfs");
            }
            std::fs::remove_dir_all(&vars).unwrap();
        }
        assert_eq!(keys_enrolled(Path::new("/nonexistent"), Path::new("/nonexistent/efivars")), Some(false), "a BIOS start");
    }

    #[test]
    fn only_a_checked_secure_boot_is_on() {
        for (name, secure, setup, want) in [
            ("is-on", Some(&[1u8][..]), Some(&[0u8][..]), true),
            ("is-on-no-setup", Some(&[1][..]), None, true),
            ("is-off", Some(&[0][..]), Some(&[0][..]), false),
            ("is-setup", Some(&[1][..]), Some(&[1][..]), false),
            ("is-absent", None, None, false),
            ("is-unreadable", Some(&[][..]), None, false),
        ] {
            let dir = efivars(name, secure, setup);
            assert_eq!(on(&dir), want, "{name}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert!(!on(Path::new("/nonexistent/efivars")));
    }
}
