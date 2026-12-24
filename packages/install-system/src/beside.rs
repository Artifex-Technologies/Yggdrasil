//! Installing beside Windows (YGG-66): where the new system goes, and Windows in its boot menu.
//!
//! The installer window's "Install beside Windows" is a manual plan (lib.rs) made for the person: one new partition for / in
//! the largest free space on the disk (`place`), Windows' EFI partition used as it is (esp.rs checks its free space), nothing
//! deleted or formatted. With GRUB, when the install then finds Windows' boot manager on the EFI partition it kept
//! (`windows_boot_manager`), it gives GRUB a menu entry that starts it (`grub_script`): a script of its own in /etc/grub.d, so
//! every later grub-mkconfig keeps the entry. With systemd-boot (YGG-443) the free space also holds a 1 GiB boot partition
//! (XBOOTLDR, /boot) before /, as Windows' EFI partition has no room for the start-up images, and systemd-boot lists Windows'
//! boot manager by itself: nothing is written for it.

use std::path::Path;

use crate::conf::Loader;
use crate::disks::free_space;
use crate::esp::BOOT_MIN;
use crate::install::MIN_ROOT;
use crate::plan::MIB;

/// Windows' boot manager on its EFI partition: the file Windows' own firmware boot entry starts.
pub const BOOT_MANAGER: &str = "/EFI/Microsoft/Boot/bootmgfw.efi";
/// The menu entry's script in the new system: after the system's own entries (10_linux), before os-prober's and the firmware
/// settings' entry (30_os-prober, 30_uefi-firmware).
pub const GRUB_SCRIPT: &str = "/etc/grub.d/26_windows";

/// Too little free space to install beside what is on a disk: the most there is in one piece (0: none), and what is needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooSmall {
    pub largest: i128,
    pub needs: i128,
}

/// The free space installing beside another system needs: as much as Erase needs of a whole disk (the OS's `min_size_gb`),
/// and never less than / needs; with systemd-boot, the boot partition's too.
pub fn needs(min_bytes: i128, loader: Loader) -> i128 {
    let boot = if loader == Loader::SystemdBoot { BOOT_MIN } else { 0 };
    min_bytes.max(MIN_ROOT) + boot
}

/// Where the new system goes on a disk of `disk_size` bytes whose partitions are `used` (start, size in bytes): the largest
/// piece of free space as `--disks` and the plan's check count it (`free_space`: on MiB boundaries, from the first MiB to one
/// MiB before the end, a piece under 16 MiB left out), the first of equal ones, when it is at least `needs(min_bytes, loader)`.
pub fn place(used: &[(i128, i128)], disk_size: i128, min_bytes: i128, loader: Loader) -> Result<(i128, i128), TooSmall> {
    let mut largest: Option<(i128, i128)> = None;
    for gap in free_space(used, MIB, disk_size - MIB) {
        if largest.is_none_or(|l| gap.1 > l.1) {
            largest = Some(gap);
        }
    }
    let needs = needs(min_bytes, loader);
    match largest {
        Some(gap) if gap.1 >= needs => Ok(gap),
        _ => Err(TooSmall { largest: largest.map_or(0, |g| g.1), needs }),
    }
}

/// Whether the EFI partition mounted at `esp` holds Windows' boot manager (`BOOT_MANAGER`), each name compared without case as
/// FAT compares them; a plain file, not a link.
pub fn windows_boot_manager(esp: &Path) -> bool {
    let mut at = esp.to_path_buf();
    for name in BOOT_MANAGER.split('/').filter(|n| !n.is_empty()) {
        let Ok(entries) = std::fs::read_dir(&at) else {
            return false;
        };
        let found = entries.flatten().find(|e| e.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
        let Some(found) = found else {
            return false;
        };
        at = found.path();
    }
    std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_file())
}

/// The script for `GRUB_SCRIPT`: a menu entry "Windows" that starts Windows' boot manager from the EFI partition whose file
/// system UUID is `uuid`, found with `search --fs-uuid` as os-prober's own entries are (nothing on Windows' partition is read,
/// so GRUB needs no NTFS). It adds nothing when os-prober is on (GRUB_DISABLE_OS_PROBER=false and os-prober installed, as
/// Labyrinth sets it up), which lists Windows itself. None for a UUID of anything but letters, digits, - and _ (a FAT's is
/// XXXX-XXXX): it goes into GRUB's menu as it is.
pub fn grub_script(uuid: &str) -> Option<String> {
    if uuid.is_empty() || !uuid.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        return None;
    }
    Some(format!(
        "#!/bin/sh
# Written by yggdrasil-install-system, which installed this system beside Windows: Windows in the boot menu, its boot manager
# started from the EFI partition both systems use (found by its file system UUID). With os-prober on (GRUB_DISABLE_OS_PROBER=false
# and os-prober installed) os-prober lists Windows instead, and this adds nothing.
if [ \"x${{GRUB_DISABLE_OS_PROBER}}\" = xfalse ] && command -v os-prober > /dev/null 2>&1; then
\texit 0
fi
cat << 'EOF'
menuentry 'Windows' --class windows --class os {{
\tinsmod part_gpt
\tinsmod fat
\tsearch --no-floppy --fs-uuid --set=root {uuid}
\tchainloader {BOOT_MANAGER}
}}
EOF
"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conf::GIB;

    /// The largest piece of free space, on MiB boundaries, and only when it is as big as Erase needs of a whole disk.
    #[test]
    fn the_largest_free_space_on_mib_boundaries_and_big_enough() {
        let disk = 500 * GIB;
        // Windows' EFI partition, its reserved partition, Windows (200 GiB), then 40 GiB free, a recovery partition, and
        // the rest free (about 259 GiB)
        let windows = [(MIB, 100 * MIB), (101 * MIB, 16 * MIB), (117 * MIB, 200 * GIB), (117 * MIB + 240 * GIB, 750 * MIB)];
        let (start, size) = place(&windows, disk, 30 * GIB, Loader::Grub).unwrap();
        assert_eq!(start, 117 * MIB + 240 * GIB + 750 * MIB, "the bigger of the two pieces, after the recovery partition");
        assert_eq!(start + size, disk - MIB, "to one MiB before the end");
        assert_eq!((start % MIB, size % MIB), (0, 0));
        // a partition ending off a MiB boundary: the free space after it starts on the next one, and ends on one
        let odd = [(MIB, 100 * MIB), (101 * MIB, 200 * GIB + 4096)];
        let (start, size) = place(&odd, disk + 512 * 1024, 30 * GIB, Loader::Grub).unwrap();
        assert_eq!(start, 102 * MIB + 200 * GIB);
        assert_eq!((start % MIB, size % MIB), (0, 0));
        assert!(start + size <= disk + 512 * 1024 - MIB);
        // two pieces of the same size: the first
        let twins = [(MIB, 100 * MIB), (101 * MIB + 50 * GIB, 100 * GIB)];
        assert_eq!(place(&twins, 200 * GIB + 101 * MIB + MIB, 30 * GIB, Loader::Grub), Ok((101 * MIB, 50 * GIB)));
        // the minimum: what Erase needs of a whole disk, and never less than / needs
        let full = [(MIB, 100 * MIB), (101 * MIB, disk - 30 * GIB)];
        let largest = disk - MIB - (101 * MIB + disk - 30 * GIB);
        assert_eq!(place(&full, disk, 30 * GIB, Loader::Grub), Err(TooSmall { largest, needs: 30 * GIB }));
        assert_eq!(place(&full, disk, 29 * GIB, Loader::Grub), Ok((101 * MIB + disk - 30 * GIB, largest)));
        assert_eq!(place(&full, disk, 10 * GIB, Loader::Grub).map(|p| p.1), Ok(largest), "an OS that needs 10 GB: / still needs 20");
        assert_eq!(needs(10 * GIB, Loader::Grub), MIN_ROOT);
        assert_eq!(needs(40 * GIB, Loader::Grub), 40 * GIB);
        // no free space at all, or only slivers under 16 MiB
        assert_eq!(place(&[(MIB, disk - 2 * MIB)], disk, 30 * GIB, Loader::Grub), Err(TooSmall { largest: 0, needs: 30 * GIB }));
        assert_eq!(place(&[(MIB, disk - 12 * MIB)], disk, 30 * GIB, Loader::Grub), Err(TooSmall { largest: 0, needs: 30 * GIB }));
    }

    /// With systemd-boot the boot partition comes on top of what / needs.
    #[test]
    fn with_systemd_boot_the_free_space_also_holds_the_boot_partition() {
        let disk = 500 * GIB;
        assert_eq!(needs(10 * GIB, Loader::SystemdBoot), MIN_ROOT + BOOT_MIN);
        assert_eq!(needs(40 * GIB, Loader::SystemdBoot), 40 * GIB + BOOT_MIN);
        let full = [(MIB, 100 * MIB), (101 * MIB, disk - 30 * GIB - 101 * MIB - MIB)];
        let largest = 30 * GIB;
        assert_eq!(place(&full, disk, 30 * GIB, Loader::Grub).map(|p| p.1), Ok(largest));
        assert_eq!(place(&full, disk, 30 * GIB, Loader::SystemdBoot), Err(TooSmall { largest, needs: 31 * GIB }));
        assert_eq!(place(&full, disk, 29 * GIB, Loader::SystemdBoot).map(|p| p.1), Ok(largest));
    }

    #[test]
    fn windows_boot_manager_found_without_case() {
        let dir = std::env::temp_dir().join(format!("ygg-beside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let esp = dir.join("esp");
        std::fs::create_dir_all(esp.join("EFI/Microsoft/Boot")).unwrap();
        assert!(!windows_boot_manager(&esp), "the folders alone");
        std::fs::write(esp.join("EFI/Microsoft/Boot/bootmgfw.efi"), "MZ").unwrap();
        assert!(windows_boot_manager(&esp));
        // as Windows' tools or another system wrote the names
        let other = dir.join("other");
        std::fs::create_dir_all(other.join("efi/MICROSOFT/boot")).unwrap();
        std::fs::write(other.join("efi/MICROSOFT/boot/BOOTMGFW.EFI"), "MZ").unwrap();
        assert!(windows_boot_manager(&other));
        // only GRUB's, or only the firmware's fallback copy: not Windows
        let linux = dir.join("linux");
        std::fs::create_dir_all(linux.join("EFI/BOOT")).unwrap();
        std::fs::write(linux.join("EFI/BOOT/BOOTX64.EFI"), "MZ").unwrap();
        assert!(!windows_boot_manager(&linux));
        assert!(!windows_boot_manager(&dir.join("nothing")));
        // a link where the file should be is not taken for it
        let linked = dir.join("linked");
        std::fs::create_dir_all(linked.join("EFI/Microsoft/Boot")).unwrap();
        std::os::unix::fs::symlink(esp.join("EFI/Microsoft/Boot/bootmgfw.efi"), linked.join("EFI/Microsoft/Boot/bootmgfw.efi")).unwrap();
        assert!(!windows_boot_manager(&linked));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_menu_entry_starts_windows_boot_manager_by_the_efi_partitions_uuid() {
        let script = grub_script("7A3B-19C2").unwrap();
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains("\tsearch --no-floppy --fs-uuid --set=root 7A3B-19C2\n\tchainloader /EFI/Microsoft/Boot/bootmgfw.efi\n"));
        assert!(script.contains("menuentry 'Windows' --class windows --class os {\n"));
        for odd in ["", "7A3B 19C2", "x'; reboot; '", "a\nb", "$(id)"] {
            assert_eq!(grub_script(odd), None, "{odd:?}");
        }
    }
}
