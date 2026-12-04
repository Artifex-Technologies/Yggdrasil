//! Secure Boot's state as the firmware gives it, for the install's first step to report (YGG-266): UEFI's global variables
//! `SecureBoot` and `SetupMode`, read through efivarfs (`/sys/firmware/efi/efivars`, `Host::efi` + `/efivars`). Each file
//! there is 4 bytes of the variable's attributes, then its data: one byte, 0 or 1, for these two. Only read: what the install
//! does under Secure Boot is not changed here.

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
}
