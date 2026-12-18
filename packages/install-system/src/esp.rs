//! The EFI partition's room (YGG-267), and the boot partition's: what the install writes there, how much free space one kept
//! as it is needs, and that free space read from its FAT file system. The window checks the same (`kept_problem`,
//! `formatted_problem`, `boot_problem`), when it can read the partition; as root, step 1 always does.
//!
//! What the install writes there follows the OS's boot loader (conf.rs, `Loader`). With GRUB: grub-install puts GRUB's EFI
//! program in `EFI/<id>/grubx64.efi` (`install.rs`, `grub_settings`), and only on an EFI partition made or formatted for this
//! install a second copy at the firmware's fallback path `EFI/BOOT/BOOTX64.EFI`. Nothing else: the kernels and start-up images
//! stay in /boot on /, GRUB's modules and settings in /boot/grub. GRUB 2.16's program for x86_64-efi, built as grub-install
//! builds it, is 360 KiB for a plain /, 656 KiB with the LUKS2 modules an encrypted / adds, and 1.14 MiB with every module
//! grub-install could take in; `LOADER` rounds that up.
//!
//! With systemd-boot (systemd_boot.rs): its program (about 160 KiB) in `EFI/systemd/systemd-bootx64.efi`, the fallback copy
//! only on an EFI partition made or formatted now, its settings in `loader/`, and (from the first systemd-boot update on)
//! bootctl's backup of the program it replaced (`EFI/systemd/systemd-boot-fallbackx64.efi`, as large), all within `LOADER`.
//! /boot itself is FAT too and holds the unified kernel images (about 75 MB each: the current kernels and two older versions
//! of each): it is the EFI partition when that is made or formatted for the install and the plan has no /boot (Erase makes it
//! `ERASE_ESP`), else a boot partition of its own (XBOOTLDR), which an EFI partition kept as it is needs. Either needs
//! `BOOT_MIN`.

use std::io::{Read, Seek, SeekFrom};

use crate::conf::{Loader, GIB};
use crate::plan::MIB;

/// Room for the boot loader's EFI program: GRUB's largest measured is 1.14 MiB (systemd-boot's about 160 KiB); 2 MiB also takes
/// a later GRUB's.
pub const LOADER: i128 = 2 * MIB;
/// Left free after it on an EFI partition kept as it is: the system already there updates its own start-up files on it.
/// Windows asks for 13 to 15 MB free there for its feature updates, which fail without it (0xc1900104, 0x800f0922: "We
/// couldn't update the system reserved partition").
pub const LEFT_FREE: i128 = 16 * MIB;
/// Free space an EFI partition kept as it is needs before the install.
pub const KEPT_NEEDS: i128 = LOADER + LEFT_FREE;
/// The smallest EFI partition formatted (or made) for the install: FAT32, UEFI's file system for a disk's EFI partition, needs
/// at least 65,525 clusters, and on a disk with 4 KiB sectors a cluster is at least 4 KiB: 256 MiB, and its FATs (Windows makes
/// such disks' EFI partitions 260 MB for the same reason). Both copies of GRUB fit with room to spare.
pub const FORMATTED_MIN: i128 = 260 * MIB;
/// The smallest /boot with systemd-boot: a boot partition (XBOOTLDR), or an EFI partition formatted (or made) for the install
/// that holds /boot. Two kernels' unified images and two older versions of each come to about 450 MB, and a new image is written
/// beside the old one before it replaces it.
pub const BOOT_MIN: i128 = GIB;
/// The EFI partition Erase makes for systemd-boot: /boot with room to spare (the boot loader trial, 2026-12-16).
pub const ERASE_ESP: i128 = 2 * GIB;
/// A FAT32 with more clusters is not counted (its FAT alone is over 64 MiB): no EFI partition is that big.
const MOST_CLUSTERS: u64 = 1 << 24;

/// What stops an EFI partition kept as it is from being used by an OS on `loader` (`free`: its free bytes, None when they could
/// not be read), or None. One whose free space could not be read is used only when it is at least as big as a formatted one has
/// to be.
pub fn kept_problem(part: &str, size: i128, free: Option<i128>, loader: Loader) -> Option<String> {
    // what goes there: GRUB's whole menu program, or systemd-boot's program (its menu, the images, is on the boot partition)
    let what = match loader {
        Loader::Grub => "boot menu",
        Loader::SystemdBoot => "boot loader",
    };
    match free {
        Some(free) if free < KEPT_NEEDS => Some(format!(
            "the EFI partition {part} has {} MB free; installing beside what is on it needs {} MB free ({} MB for the {what}, \
             and {} MB left for the system already there to update its own start-up files)",
            free.max(0) / MIB,
            KEPT_NEEDS / MIB,
            LOADER / MIB,
            LEFT_FREE / MIB
        )),
        None if size < FORMATTED_MIN => Some(format!(
            "the free space on the EFI partition {part} could not be read: one under {} MB is used as it is only when it can be",
            FORMATTED_MIN / MIB
        )),
        _ => None,
    }
}

/// What stops a partition from being formatted (or made) as the EFI partition, or None.
pub fn formatted_problem(size: i128) -> Option<String> {
    (size < FORMATTED_MIN).then(|| format!("an EFI partition formatted for the install needs at least {} MB", FORMATTED_MIN / MIB))
}

/// What stops a partition from holding /boot with systemd-boot (`esp`: the EFI partition formatted for the install, else the
/// boot partition), or None.
pub fn boot_problem(size: i128, esp: bool) -> Option<String> {
    let what = if esp { "an EFI partition that also holds /boot" } else { "the boot partition (/boot)" };
    (size < BOOT_MIN).then(|| format!("{what} needs at least {} GB", BOOT_MIN / GIB))
}

/// The free bytes on a device's FAT file system, None when it cannot be read (no such device, no permission: the window runs
/// as the live user, who cannot read disks) or holds no FAT this reads.
pub fn read_free(dev: &str) -> Option<i128> {
    let mut f = std::fs::File::open(dev).ok()?;
    free_bytes(&mut f).ok()
}

/// The free bytes on a FAT12, FAT16 or FAT32 file system: its free clusters, counted in the first FAT, times the cluster's size.
/// Only the boot sector and that FAT are read. (FAT32's FSInfo sector also holds a free count, but only as a hint that need
/// not be up to date.) The FAT type follows from the count of clusters, as Microsoft's FAT specification says.
pub fn free_bytes(dev: &mut (impl Read + Seek)) -> Result<i128, &'static str> {
    let mut b = [0u8; 512];
    dev.seek(SeekFrom::Start(0)).and_then(|_| dev.read_exact(&mut b)).map_err(|_| "its boot sector could not be read")?;
    if b[510..512] != [0x55, 0xaa] {
        return Err("no boot sector");
    }
    let u16_at = |o: usize| u64::from(u16::from_le_bytes([b[o], b[o + 1]]));
    let u32_at = |o: usize| u64::from(u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]));
    let sector = u16_at(11);
    let per_cluster = u64::from(b[13]);
    let (reserved, fats, root_entries) = (u16_at(14), u64::from(b[16]), u16_at(17));
    let total = if u16_at(19) != 0 { u16_at(19) } else { u32_at(32) };
    let fat_sectors = if u16_at(22) != 0 { u16_at(22) } else { u32_at(36) };
    if !matches!(sector, 512 | 1024 | 2048 | 4096) || !per_cluster.is_power_of_two() || reserved == 0 || fats == 0 || fat_sectors == 0 {
        return Err("not a FAT boot sector");
    }
    let meta = reserved + fats * fat_sectors + (root_entries * 32).div_ceil(sector);
    let Some(clusters) = total.checked_sub(meta).map(|data| data / per_cluster).filter(|c| *c > 0) else {
        return Err("no room for clusters");
    };
    let bits = match clusters {
        c if c < 4085 => 12,
        c if c < 65525 => 16,
        _ => 32,
    };
    // FAT32 keeps its root folder in clusters, and only FAT32 gives its FAT's size in the 32-bit field
    if (bits == 32) != (root_entries == 0 && u16_at(22) == 0) {
        return Err("a FAT type that does not match its cluster count");
    }
    if clusters > MOST_CLUSTERS {
        return Err("too many clusters to count");
    }
    // entries 0 and 1 are reserved: cluster n's entry is the nth
    let entries = clusters + 2;
    let fat_len = (entries * bits).div_ceil(8);
    if fat_len > fat_sectors * sector {
        return Err("a FAT shorter than its clusters");
    }
    dev.seek(SeekFrom::Start(reserved * sector)).map_err(|_| "its FAT could not be read")?;
    let mut free = 0u64;
    if bits == 32 {
        // read in pieces: a 4 GiB partition's FAT is 4 MiB
        let mut piece = vec![0u8; 1 << 16];
        let mut left = fat_len;
        let mut n = 0u64;
        while left > 0 {
            let len = left.min(piece.len() as u64) as usize;
            dev.read_exact(&mut piece[..len]).map_err(|_| "its FAT could not be read")?;
            for e in piece[..len].as_chunks::<4>().0 {
                if n >= 2 && u32::from_le_bytes(*e) & 0x0fff_ffff == 0 {
                    free += 1;
                }
                n += 1;
            }
            left -= len as u64;
        }
    } else {
        let mut fat = vec![0u8; fat_len as usize];
        dev.read_exact(&mut fat).map_err(|_| "its FAT could not be read")?;
        for n in 2..entries as usize {
            let entry = if bits == 16 {
                u16::from_le_bytes([fat[2 * n], fat[2 * n + 1]])
            } else {
                // FAT12: two entries in three bytes
                let at = n + n / 2;
                let pair = u16::from_le_bytes([fat[at], fat[at + 1]]);
                if n.is_multiple_of(2) {
                    pair & 0x0fff
                } else {
                    pair >> 4
                }
            };
            if entry == 0 {
                free += 1;
            }
        }
    }
    Ok(i128::from(free * per_cluster * sector))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    /// A made-up FAT file system as mkfs.fat lays one out, up to the end of its FATs (all that `free_bytes` reads), and its
    /// count of clusters, by a sum of its own: `files` are the sizes of what is on it, each in a cluster chain of its own; the
    /// root folder (FAT32) takes one cluster more.
    pub(crate) fn fat_image(bytes: u64, sector: u64, per_cluster: u64, bits: u64, files: &[u64]) -> (Vec<u8>, u64) {
        let (reserved, fats, root_entries): (u64, u64, u64) = if bits == 32 { (32, 2, 0) } else { (1, 2, 512) };
        let total = bytes / sector;
        let root_sectors = (root_entries * 32).div_ceil(sector);
        // mkfs.fat's own sum: FATs big enough for the clusters that fit beside them
        let mut fat_sectors = 1;
        let clusters = loop {
            let clusters = (total - reserved - fats * fat_sectors - root_sectors) / per_cluster;
            let need = ((clusters + 2) * bits).div_ceil(8).div_ceil(sector);
            if need <= fat_sectors {
                break clusters;
            }
            fat_sectors = need;
        };
        let mut img = vec![0u8; ((reserved + fats * fat_sectors) * sector) as usize];
        let put16 = |img: &mut Vec<u8>, o: usize, v: u64| img[o..o + 2].copy_from_slice(&(v as u16).to_le_bytes());
        let put32 = |img: &mut Vec<u8>, o: usize, v: u64| img[o..o + 4].copy_from_slice(&(v as u32).to_le_bytes());
        img[0..3].copy_from_slice(&[0xeb, 0x58, 0x90]);
        put16(&mut img, 11, sector);
        img[13] = per_cluster as u8;
        put16(&mut img, 14, reserved);
        img[16] = fats as u8;
        put16(&mut img, 17, root_entries);
        if bits == 32 || total > 0xffff {
            put32(&mut img, 32, total);
        } else {
            put16(&mut img, 19, total);
        }
        if bits == 32 {
            put32(&mut img, 36, fat_sectors);
            put32(&mut img, 44, 2);
        } else {
            put16(&mut img, 22, fat_sectors);
        }
        img[510] = 0x55;
        img[511] = 0xaa;
        // entry n, the same in both FATs
        let fat0 = reserved * sector;
        let set = |img: &mut Vec<u8>, n: u64, v: u64| {
            for copy in 0..fats {
                let base = (fat0 + copy * fat_sectors * sector) as usize;
                match bits {
                    32 => put32(img, base + 4 * n as usize, v),
                    16 => put16(img, base + 2 * n as usize, v),
                    _ => {
                        // FAT12: two entries in three bytes
                        let at = base + (n + n / 2) as usize;
                        let old = u64::from(u16::from_le_bytes([img[at], img[at + 1]]));
                        put16(img, at, if n.is_multiple_of(2) { (old & 0xf000) | v } else { (old & 0x000f) | (v << 4) });
                    }
                }
            }
        };
        // entries 0 and 1 are no clusters: the media byte, and an end mark
        let end = (1u64 << bits.min(28)) - 1;
        set(&mut img, 0, end - 7);
        set(&mut img, 1, end);
        // the chains: the root folder (FAT32) first, then each file
        let cluster = sector * per_cluster;
        let mut chains: Vec<u64> = if bits == 32 { vec![1] } else { vec![] };
        chains.extend(files.iter().map(|f| f.div_ceil(cluster).max(1)));
        let mut next = 2;
        for len in chains {
            for n in next..next + len {
                set(&mut img, n, if n + 1 == next + len { end } else { n + 1 });
            }
            next += len;
        }
        (img, clusters)
    }

    /// What Windows keeps on its EFI partition (EFI/Boot and EFI/Microsoft/Boot): boot managers, the boot fonts, a folder of
    /// messages per language and the boot configuration, about 36 MB in some 200 files.
    pub(crate) fn windows_files() -> Vec<u64> {
        const KB: u64 = 1024;
        let mut files = vec![2_600 * KB, 2_600 * KB, 2_500 * KB, 1_500 * KB, 64 * KB, 32 * KB, 32 * KB, 100 * KB, 12 * KB];
        files.extend([3_900, 3_800, 2_400, 1_900, 170, 170, 160, 160, 90, 90, 40, 40].map(|k| k * KB));
        files.extend([400, 450, 500, 520, 560, 600, 380, 420].map(|k| k * KB));
        for _ in 0..44 {
            files.extend([96 * KB, 88 * KB, 44 * KB, 10 * KB]);
        }
        files
    }

    fn free(img: &[u8]) -> Result<i128, &'static str> {
        free_bytes(&mut Cursor::new(img))
    }

    #[test]
    fn free_space_counted_in_the_fat() {
        let mib = MIB as u64;
        // Windows' own 100 MB EFI partition: FAT32 with 1 KiB clusters, its usual contents on it
        let files = windows_files();
        let used: u64 = files.iter().map(|f| f.div_ceil(1024)).sum::<u64>() + 1;
        let (img, clusters) = fat_image(100 * mib, 512, 2, 32, &files);
        assert_eq!(free(&img), Ok(i128::from((clusters - used) * 1024)));
        assert!((60 * MIB..70 * MIB).contains(&free(&img).unwrap()), "{:?}", free(&img));
        // empty: every cluster but the root folder's
        let (empty, clusters) = fat_image(100 * mib, 512, 2, 32, &[]);
        assert_eq!(free(&empty), Ok(i128::from((clusters - 1) * 1024)));
        // FAT16 and FAT12, with their entries' own widths (FAT12: two in three bytes, odd and even ones); an empty file takes
        // a cluster here
        let (fat16, clusters) = fat_image(32 * mib, 512, 4, 16, &[5000, 1, 70_000]);
        assert_eq!(free(&fat16), Ok(i128::from((clusters - 3 - 1 - 35) * 2048)));
        let (fat12, clusters) = fat_image(4 * mib, 512, 4, 12, &[2048, 4097, 1, 0]);
        assert!(clusters < 4085);
        assert_eq!(free(&fat12), Ok(i128::from((clusters - 1 - 3 - 1 - 1) * 2048)));
        // FAT12's entries by hand: a free even one beside a used odd one (clusters 2 and 3), a used even one beside a free odd
        // one (4 and 5)
        let (mut packed, clusters) = fat_image(4 * mib, 512, 4, 12, &[]);
        packed[512..521].copy_from_slice(&[0xf8, 0xff, 0xff, 0x00, 0xf0, 0xff, 0xff, 0x0f, 0x00]);
        assert_eq!(free(&packed), Ok(i128::from((clusters - 2) * 2048)));
        // FAT32's top four bits are no part of an entry: the last cluster's, with only those set, is free
        let (mut top, clusters) = fat_image(100 * mib, 512, 2, 32, &[]);
        let last = 32 * 512 + 4 * (clusters as usize + 1);
        top[last..last + 4].copy_from_slice(&0xf000_0000u32.to_le_bytes());
        assert_eq!(free(&top), Ok(i128::from((clusters - 1) * 1024)));
        // 4 KiB sectors
        let (big, clusters) = fat_image(300 * mib, 4096, 1, 32, &[mib]);
        assert_eq!(free(&big), Ok(i128::from((clusters - 1 - 256) * 4096)));
    }

    #[test]
    fn what_is_not_a_fat_is_not_read() {
        let (img, _) = fat_image(100 * MIB as u64, 512, 2, 32, &[]);
        let broken = |at: usize, v: &[u8]| {
            let mut b = img.clone();
            b[at..at + v.len()].copy_from_slice(v);
            free(&b)
        };
        assert_eq!(broken(510, &[0, 0]), Err("no boot sector"));
        assert_eq!(broken(11, &[0, 3]), Err("not a FAT boot sector"), "768-byte sectors");
        assert_eq!(broken(13, &[3]), Err("not a FAT boot sector"), "3 sectors a cluster");
        assert_eq!(broken(16, &[0]), Err("not a FAT boot sector"), "no FAT");
        assert_eq!(broken(17, &[0, 2]), Err("a FAT type that does not match its cluster count"));
        assert_eq!(broken(36, &[1, 0, 0, 0]), Err("a FAT shorter than its clusters"));
        assert_eq!(broken(32, &[0, 1, 0, 0]), Err("no room for clusters"));
        assert_eq!(free(&img[..300]), Err("its boot sector could not be read"));
        assert_eq!(free(&img[..32 * 512 + 1000]), Err("its FAT could not be read"), "cut short in its first FAT");
        assert_eq!(free(&[0u8; 4096]), Err("no boot sector"), "zeros");
        assert_eq!(read_free("/nonexistent/esp"), None);
    }

    #[test]
    fn a_kept_efi_partition_needs_room_for_grub_and_for_the_system_already_there() {
        let grub = Loader::Grub;
        assert_eq!(kept_problem("/dev/vda1", 100 * MIB, Some(64 * MIB), grub), None);
        assert_eq!(kept_problem("/dev/vda1", 100 * MIB, Some(KEPT_NEEDS), grub), None);
        assert_eq!(
            kept_problem("/dev/vda1", 100 * MIB, Some(KEPT_NEEDS - 1), grub).as_deref(),
            Some(
                "the EFI partition /dev/vda1 has 17 MB free; installing beside what is on it needs 18 MB free (2 MB for the boot \
                 menu, and 16 MB left for the system already there to update its own start-up files)"
            )
        );
        assert_eq!(
            kept_problem("/dev/vda1", 100 * MIB, None, grub).as_deref(),
            Some("the free space on the EFI partition /dev/vda1 could not be read: one under 260 MB is used as it is only when it can be")
        );
        assert_eq!(kept_problem("/dev/vda1", 300 * MIB, None, grub), None, "as big as a formatted one: used, as before");
        // systemd-boot needs the same room there, for its program alone (YGG-443)
        assert_eq!(
            kept_problem("/dev/vda1", 100 * MIB, Some(KEPT_NEEDS - 1), Loader::SystemdBoot).as_deref(),
            Some(
                "the EFI partition /dev/vda1 has 17 MB free; installing beside what is on it needs 18 MB free (2 MB for the boot \
                 loader, and 16 MB left for the system already there to update its own start-up files)"
            )
        );
        assert_eq!(formatted_problem(260 * MIB), None);
        assert_eq!(formatted_problem(100 * MIB).as_deref(), Some("an EFI partition formatted for the install needs at least 260 MB"));
    }

    #[test]
    fn a_boot_partition_or_an_efi_partition_holding_boot_needs_a_gigabyte() {
        assert_eq!(boot_problem(BOOT_MIN, false), None);
        assert_eq!(boot_problem(BOOT_MIN, true), None);
        assert_eq!(boot_problem(BOOT_MIN - 1, false).as_deref(), Some("the boot partition (/boot) needs at least 1 GB"));
        assert_eq!(boot_problem(BOOT_MIN - 1, true).as_deref(), Some("an EFI partition that also holds /boot needs at least 1 GB"));
        assert_eq!(boot_problem(FORMATTED_MIN, true).as_deref(), Some("an EFI partition that also holds /boot needs at least 1 GB"));
    }
}
