//! Whether the system disk is encrypted, as the running kernel shows it: nothing on it can then be read or changed while the computer is
//! switched off. The fingerprint reader's trust check and what the OS offers for this computer read it here. Needs no root.

use std::path::Path;

/// Whether / is on an encrypted (LUKS, dm-crypt) device, by the kernel's files under `system` (/ but in tests). What cannot be read
/// counts as not encrypted.
pub fn root_encrypted(system: &Path) -> bool {
    let mounts = std::fs::read_to_string(system.join("proc/self/mountinfo"));
    let Some(src) = mounts.ok().and_then(|m| root_source(&m)) else { return false };
    // /dev/mapper/root is a link to /dev/dm-0; its last part is the name /sys/class/block uses
    let real = std::fs::canonicalize(&src).unwrap_or_else(|_| src.clone().into());
    let Some(name) = real.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
    encrypted_in(&system.join("sys/class/block"), &name, 0)
}

/// The block device the root file system is on (`/dev/nvme0n1p2`, `/dev/mapper/root`), from mountinfo's source field.
fn root_source(mountinfo: &str) -> Option<String> {
    mountinfo.lines().find_map(|l| {
        let (left, right) = l.split_once(" - ")?;
        (left.split_whitespace().nth(4)? == "/").then(|| right.split_whitespace().nth(1).map(str::to_string)).flatten()
    })
}

/// Whether block device `name` (as /sys/class/block lists it: nvme0n1p2, dm-0) is, or sits on, an encrypted (LUKS, dm-crypt)
/// device: a device-mapper device whose uuid starts with CRYPT-, here or below it (LVM on LUKS, and so on).
fn encrypted_in(sys_block: &Path, name: &str, depth: u8) -> bool {
    let dir = sys_block.join(name);
    if std::fs::read_to_string(dir.join("dm/uuid")).is_ok_and(|u| u.starts_with("CRYPT-")) {
        return true;
    }
    depth < 8
        && std::fs::read_dir(dir.join("slaves"))
            .map(|rd| rd.flatten().any(|e| encrypted_in(sys_block, &e.file_name().to_string_lossy(), depth + 1)))
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disk_under_the_root_is_asked_and_what_cannot_be_read_is_not_encrypted() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-conf-encryption-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (proc, block) = (dir.join("proc/self"), dir.join("sys/class/block"));
        std::fs::create_dir_all(block.join("made-up-crypt/dm")).unwrap();
        std::fs::write(block.join("made-up-crypt/dm/uuid"), "CRYPT-LUKS2-xyz").unwrap();
        std::fs::create_dir_all(block.join("made-up-plain/slaves")).unwrap();
        // LVM on LUKS: the volume group is no crypt device itself, but sits on one
        std::fs::create_dir_all(block.join("made-up-lvm/dm")).unwrap();
        std::fs::write(block.join("made-up-lvm/dm/uuid"), "LVM-abc").unwrap();
        std::fs::create_dir_all(block.join("made-up-lvm/slaves/made-up-crypt")).unwrap();
        assert!(!root_encrypted(&dir), "no list of what is mounted");
        std::fs::create_dir_all(&proc).unwrap();
        // the disk of another folder says nothing of the root's
        let on = |root: &str, home: &str| {
            let line = |at: &str, dev: &str| format!("24 1 0:22 / {at} rw shared:1 - btrfs /dev/{dev} rw\n");
            std::fs::write(proc.join("mountinfo"), line("/home", home) + &line("/", root)).unwrap();
            root_encrypted(&dir)
        };
        assert!(
            on("made-up-crypt", "made-up-plain")
                && on("made-up-lvm", "made-up-plain")
                && !on("made-up-plain", "made-up-crypt")
                && !on("made-up-gone", "made-up-crypt")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
