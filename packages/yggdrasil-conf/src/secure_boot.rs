//! Secure Boot's state as the firmware gives it (YGG-266): UEFI's global variables `SecureBoot` and `SetupMode`, read through
//! efivarfs (`/sys/firmware/efi/efivars`). Each file there is 4 bytes of the variable's attributes, then its data: one byte, 0
//! or 1, for these two. The installer (what it says about Secure Boot and whether it sets it up), the fingerprint reader's
//! trust check and the graphics card unlock's refusal all read it here. And whether the system has Secure Boot keys of its own
//! (sbctl's), for the installer and the fingerprint reader.

use std::path::Path;

/// Where the kernel shows the firmware's variables.
pub const EFIVARS: &str = "/sys/firmware/efi/efivars";

/// The EFI global variables' GUID (EFI_GLOBAL_VARIABLE), the second half of their efivarfs names.
pub const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// Where sbctl keeps its keys (its own check for "installed" is the first one), and where older sbctl versions did. The folder
/// above them, /var/lib/sbctl, is no sign of keys: sbctl's package hook makes it, with empty lists, in every image that has it.
const KEYS_DIRS: [&str; 2] = ["/var/lib/sbctl/keys", "/usr/share/secureboot/keys"];

/// Whether the system under `root` has Secure Boot keys of its own. Without them it has signed nothing it starts with, and may not
/// start once Secure Boot is switched on. Needs no root: only root can read the keys, but everybody sees their folder.
pub fn own_keys(root: &Path) -> bool {
    KEYS_DIRS.iter().any(|d| root.join(d.trim_start_matches('/')).symlink_metadata().is_ok())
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
