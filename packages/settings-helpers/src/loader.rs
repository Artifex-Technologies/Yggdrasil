//! Which boot loader the system starts through, for bootscreen and gpuunlock: systemd-boot exactly when /etc/kernel/cmdline
//! exists, GRUB otherwise (docs/CONTRACTS.md, "systemd-boot installs").

use std::path::Path;

/// The kernel options a systemd-boot install's start-up images are built with. Only the installer writes it; anything else
/// that adds words writes its own drop-in in /etc/cmdline.d.
pub const CMDLINE: &str = "/etc/kernel/cmdline";

/// Whether the system whose root folder is `root` starts through systemd-boot. `root` is put in front of the path as it is:
/// "" for this computer, a test's folder otherwise.
pub fn systemd_boot(root: &str) -> bool {
    Path::new(&format!("{root}{CMDLINE}")).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn systemd_boot_is_told_by_the_kernel_options_file() {
        let d = TempDir::new();
        let root = d.p("root");
        assert!(!systemd_boot(&root), "no file: GRUB");
        std::fs::create_dir_all(d.0.join("root/etc/default")).unwrap();
        std::fs::write(d.0.join("root/etc/default/grub"), "GRUB_TIMEOUT=2\n").unwrap();
        assert!(!systemd_boot(&root), "GRUB's settings alone: still GRUB");
        std::fs::create_dir_all(d.0.join("root/etc/kernel")).unwrap();
        std::fs::write(d.0.join("root/etc/kernel/cmdline"), "root=UUID=3118e509 rw\n").unwrap();
        assert!(systemd_boot(&root), "the file: systemd-boot, whatever else is there");
    }
}
