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
            "the EFI partition {part} has {} MB free, but installing next to what's on it needs {} MB free ({} MB for the {what}, and \
             {} MB so the system already there can update its own startup files)",
            free.max(0) / MIB,
            KEPT_NEEDS / MIB,
            LOADER / MIB,
            LEFT_FREE / MIB
        )),
        None if size < FORMATTED_MIN => Some(format!(
            "couldn't read the free space on the EFI partition {part}. An EFI partition under {} MB can only be kept if its free space \
             can be read",
            FORMATTED_MIN / MIB
        )),
        _ => None,
    }
}

/// What stops a partition from being formatted (or made) as the EFI partition, or None.
pub fn formatted_problem(size: i128) -> Option<String> {
    (size < FORMATTED_MIN).then(|| format!("a new or newly formatted EFI partition needs at least {} MB", FORMATTED_MIN / MIB))
}

/// What stops a partition from holding /boot with systemd-boot (`esp`: the EFI partition formatted for the install, else the
/// boot partition), or None.
pub fn boot_problem(size: i128, esp: bool) -> Option<String> {
    let what = if esp { "an EFI partition that also contains /boot" } else { "the boot partition (/boot)" };
    (size < BOOT_MIN).then(|| format!("{what} needs at least {} GB", BOOT_MIN / GIB))
}

/// The free bytes on a device's FAT file system, None when it cannot be read (no such device, no permission: the window runs
/// as the live user, who cannot read disks) or holds no FAT this reads.
pub fn read_free(dev: &str) -> Option<i128> {
    let mut f = std::fs::File::open(dev).ok()?;
    free_bytes(&mut f).ok()
}

/// Whether the file at `path` ("/EFI/...", each name compared without case) is on a device's FAT file system; None as for
/// `read_free`.
pub fn read_holds(dev: &str, path: &str) -> Option<bool> {
    let mut f = std::fs::File::open(dev).ok()?;
    holds(&mut f, path).ok()
}

/// How a FAT file system lies on its device, from its boot sector. The FAT type follows from the count of clusters, as
/// Microsoft's FAT specification says.
struct Fat {
    sector: u64,
    per_cluster: u64,
    /// Where its first FAT and its clusters begin, in bytes; between them, but for FAT32, its root folder of `root_len` bytes.
    fat: u64,
    data: u64,
    root_len: u64,
    /// FAT32: the first cluster of its root folder.
    root: u64,
    clusters: u64,
    bits: u64,
}

fn layout(dev: &mut (impl Read + Seek)) -> Result<Fat, &'static str> {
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
    if ((clusters + 2) * bits).div_ceil(8) > fat_sectors * sector {
        return Err("a FAT shorter than its clusters");
    }
    let root = if bits == 32 { u32_at(44) } else { 0 };
    Ok(Fat { sector, per_cluster, fat: reserved * sector, data: meta * sector, root_len: root_entries * 32, root, clusters, bits })
}

/// The largest folder read: 65,536 entries of 32 bytes, the most FAT allows.
const MOST_FOLDER: usize = 1 << 21;

impl Fat {
    /// The cluster after `n` in its chain, None at the end.
    fn next(&self, dev: &mut (impl Read + Seek), n: u64) -> Result<Option<u64>, &'static str> {
        let len = if self.bits == 32 { 4 } else { 2 };
        let mut e = [0u8; 4];
        dev.seek(SeekFrom::Start(self.fat + n * self.bits / 8))
            .and_then(|_| dev.read_exact(&mut e[..len]))
            .map_err(|_| "its FAT could not be read")?;
        let e = u64::from(u32::from_le_bytes(e));
        let (e, last) = match self.bits {
            12 if n.is_multiple_of(2) => (e & 0x0fff, 0x0ff8),
            12 => (e >> 4, 0x0ff8),
            16 => (e, 0xfff8),
            _ => (e & 0x0fff_ffff, 0x0fff_fff8),
        };
        if e >= last {
            return Ok(None);
        }
        if e < 2 || e >= self.clusters + 2 {
            return Err("a folder whose clusters lead nowhere");
        }
        Ok(Some(e))
    }

    /// A folder's entries as they lie on the disk: the one that starts at cluster `at`, or the root folder (None).
    fn folder(&self, dev: &mut (impl Read + Seek), at: Option<u64>) -> Result<Vec<u8>, &'static str> {
        let unread = "a folder could not be read";
        let mut out = Vec::new();
        let Some(mut n) = at.or((self.bits == 32).then_some(self.root)) else {
            out.resize(self.root_len as usize, 0);
            dev.seek(SeekFrom::Start(self.data - self.root_len.next_multiple_of(self.sector)))
                .and_then(|_| dev.read_exact(&mut out))
                .map_err(|_| unread)?;
            return Ok(out);
        };
        let cluster = self.per_cluster * self.sector;
        loop {
            if n < 2 || n >= self.clusters + 2 {
                return Err("a folder whose clusters lead nowhere");
            }
            let from = out.len();
            if from + cluster as usize > MOST_FOLDER {
                return Err("a folder larger than FAT allows");
            }
            out.resize(from + cluster as usize, 0);
            dev.seek(SeekFrom::Start(self.data + (n - 2) * cluster)).and_then(|_| dev.read_exact(&mut out[from..])).map_err(|_| unread)?;
            match self.next(dev, n)? {
                Some(next) => n = next,
                None => return Ok(out),
            }
        }
    }
}

/// The entry `name` (compared without case) in a folder's entries: whether it is a folder, and its first cluster. Its long name
/// counts, which lies in the entries before it, last part first, and its short one.
fn find(folder: &[u8], name: &str) -> Option<(bool, u64)> {
    const LONG: u8 = 0x0f;
    let mut long: Vec<u16> = Vec::new();
    for e in folder.as_chunks::<32>().0 {
        match e[0] {
            0 => return None,
            0xe5 => {
                long.clear();
                continue;
            }
            _ => {}
        }
        if e[11] & 0x3f == LONG {
            if e[0] & 0x40 != 0 {
                long.clear();
            }
            let part = [&e[1..11], &e[14..26], &e[28..32]].concat();
            let part = part.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0);
            long.splice(0..0, part);
            continue;
        }
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim_end().to_string();
        let (stem, ending) = (text(&e[..8]), text(&e[8..11]));
        let short = if ending.is_empty() { stem } else { format!("{stem}.{ending}") };
        let long = String::from_utf16_lossy(&std::mem::take(&mut long));
        // (0x08: the volume's label)
        if e[11] & 0x08 == 0 && (long.eq_ignore_ascii_case(name) || short.eq_ignore_ascii_case(name)) {
            let half = |o: usize| u64::from(u16::from_le_bytes([e[o], e[o + 1]]));
            return Some((e[11] & 0x10 != 0, (half(20) << 16) | half(26)));
        }
    }
    None
}

/// Whether the file at `path` is on a FAT file system; only the folders on the way to it are read.
pub fn holds(dev: &mut (impl Read + Seek), path: &str) -> Result<bool, &'static str> {
    let fat = layout(dev)?;
    let mut at = None;
    let mut names = path.split('/').filter(|n| !n.is_empty()).peekable();
    while let Some(name) = names.next() {
        let Some((folder, first)) = find(&fat.folder(dev, at)?, name) else { return Ok(false) };
        if names.peek().is_none() {
            return Ok(!folder);
        }
        if !folder {
            return Ok(false);
        }
        // (FAT12 and FAT16 know no upper half)
        at = Some(if fat.bits == 32 { first } else { first & 0xffff });
    }
    Ok(false)
}

/// The free bytes on a FAT12, FAT16 or FAT32 file system: its free clusters, counted in the first FAT, times the cluster's size.
/// Only the boot sector and that FAT are read. (FAT32's FSInfo sector also holds a free count, but only as a hint that need
/// not be up to date.)
pub fn free_bytes(dev: &mut (impl Read + Seek)) -> Result<i128, &'static str> {
    let Fat { sector, per_cluster, fat: start, clusters, bits, .. } = layout(dev)?;
    let entries = clusters + 2;
    let fat_len = (entries * bits).div_ceil(8);
    dev.seek(SeekFrom::Start(start)).map_err(|_| "its FAT could not be read")?;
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

    /// An entry of a folder, its long name's entries before it when it has one.
    fn entry(name: &str, folder: bool, first: u64) -> Vec<u8> {
        let (stem, ending) = name.rsplit_once('.').unwrap_or((name, ""));
        let mut out = Vec::new();
        let short = if stem.len() > 8 {
            let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let parts: Vec<&[u16]> = units.chunks(13).collect();
            for (n, part) in parts.iter().enumerate().rev() {
                let mut part: Vec<u8> = part.iter().flat_map(|c| c.to_le_bytes()).collect();
                part.resize(26, 0xff);
                let mut e = vec![(n as u8 + 1) | if n + 1 == parts.len() { 0x40 } else { 0 }];
                e.extend(&part[..10]);
                e.extend([0x0f, 0, 0]);
                e.extend(&part[10..22]);
                e.extend([0, 0]);
                e.extend(&part[22..]);
                out.extend(e);
            }
            format!("{}~1", &stem[..6])
        } else {
            stem.to_string()
        };
        out.extend(format!("{short:<8}{ending:<3}").to_uppercase().bytes());
        out.push(if folder { 0x10 } else { 0x20 });
        out.extend([0; 8]);
        out.extend(((first >> 16) as u16).to_le_bytes());
        out.extend([0; 4]);
        out.extend((first as u16).to_le_bytes());
        out.extend([0; 4]);
        out
    }

    /// Windows' boot manager looked for on each kind of FAT: folders with long and short names, one of them longer than a
    /// cluster, a deleted entry, a label and a folder of the file's name.
    #[test]
    fn a_file_is_found_by_its_path() {
        let mib = MIB as u64;
        let path = crate::beside::BOOT_MANAGER;
        for (bytes, sector, per_cluster, bits) in
            [(100 * mib, 512, 2, 32), (300 * mib, 4096, 1, 32), (32 * mib, 512, 4, 16), (4 * mib, 512, 4, 12)]
        {
            let cluster = sector * per_cluster;
            // the chains: EFI, Microsoft (three clusters long), Boot, the file
            let (mut img, _) = fat_image(bytes, sector, per_cluster, bits, &[1, 3 * cluster, 1, 5000]);
            let l = layout(&mut Cursor::new(&img)).unwrap();
            let first = if bits == 32 { 3 } else { 2 };
            let [efi, microsoft, boot, file] = [first, first + 1, first + 4, first + 5];
            let mut put = |at: Option<u64>, entries: &[Vec<u8>]| {
                let at = at.map_or(l.data - l.root_len, |n| l.data + (n - 2) * cluster) as usize;
                let entries = entries.concat();
                img.resize(img.len().max(at + entries.len()).max((l.data + 12 * cluster) as usize), 0);
                img[at..at + entries.len()].copy_from_slice(&entries);
            };
            let mut label = entry("EFI", false, 0);
            label[11] = 0x08;
            let mut deleted = entry("EFI", true, 9);
            deleted[0] = 0xe5;
            put((bits == 32).then_some(2), &[label, deleted, entry("EFI", true, efi)]);
            put(Some(efi), &[entry("Boot", true, 9), entry("Microsoft", true, microsoft)]);
            // (its Boot is in its last cluster)
            let many = (2 * cluster / 32) as usize;
            let recovery: Vec<Vec<u8>> = (0..many).map(|n| entry(&format!("F{n}"), true, 9)).collect();
            put(Some(microsoft), &[recovery.concat(), entry("Boot", true, boot)]);
            put(Some(boot), &[entry("BCD", false, 9), entry("bootmgfw.efi.mui", false, 9), entry("bootmgfw.efi", false, file)]);
            let holds = |path: &str| holds(&mut Cursor::new(&img), path);
            assert_eq!(holds(path), Ok(true), "FAT{bits}");
            assert_eq!(holds("/efi/MICROSOFT/boot/BOOTMGFW.EFI"), Ok(true));
            assert_eq!(holds("/EFI/Microsoft/Boot/bootmgfw.efi.mui"), Ok(true), "a long name in two parts");
            for no in ["/EFI/Microsoft/Boot", "/EFI/Microsoft/bootmgfw.efi", "/EFI/Microsoft/Boot/BCD/x", "/EFI/Linux/x.efi", "/"] {
                assert_eq!(holds(no), Ok(false), "FAT{bits}: {no}");
            }
        }
        // nothing on it; a root folder that leads in a circle, one that leads nowhere
        let (mut img, _) = fat_image(100 * mib, 512, 2, 32, &[]);
        img.resize(2 * mib as usize, 0);
        assert_eq!(holds(&mut Cursor::new(&img), path), Ok(false));
        let next = 32 * 512 + 4 * 2;
        img[next..next + 4].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(holds(&mut Cursor::new(&img), path), Err("a folder larger than FAT allows"));
        img[next..next + 4].copy_from_slice(&0x0fff_fff0u32.to_le_bytes());
        assert_eq!(holds(&mut Cursor::new(&img), path), Err("a folder whose clusters lead nowhere"));
        assert_eq!(read_holds("/nonexistent/esp", path), None);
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
                "the EFI partition /dev/vda1 has 17 MB free, but installing next to what's on it needs 18 MB free (2 MB for the boot \
                 menu, and 16 MB so the system already there can update its own startup files)"
            )
        );
        assert_eq!(
            kept_problem("/dev/vda1", 100 * MIB, None, grub).as_deref(),
            Some(
                "couldn't read the free space on the EFI partition /dev/vda1. An EFI partition under 260 MB can only be kept if its \
                 free space can be read"
            )
        );
        assert_eq!(kept_problem("/dev/vda1", 300 * MIB, None, grub), None, "as big as a formatted one: used, as before");
        // systemd-boot needs the same room there, for its program alone (YGG-443)
        assert_eq!(
            kept_problem("/dev/vda1", 100 * MIB, Some(KEPT_NEEDS - 1), Loader::SystemdBoot).as_deref(),
            Some(
                "the EFI partition /dev/vda1 has 17 MB free, but installing next to what's on it needs 18 MB free (2 MB for the boot \
                 loader, and 16 MB so the system already there can update its own startup files)"
            )
        );
        assert_eq!(formatted_problem(260 * MIB), None);
        assert_eq!(formatted_problem(100 * MIB).as_deref(), Some("a new or newly formatted EFI partition needs at least 260 MB"));
    }

    #[test]
    fn a_boot_partition_or_an_efi_partition_holding_boot_needs_a_gigabyte() {
        assert_eq!(boot_problem(BOOT_MIN, false), None);
        assert_eq!(boot_problem(BOOT_MIN, true), None);
        assert_eq!(boot_problem(BOOT_MIN - 1, false).as_deref(), Some("the boot partition (/boot) needs at least 1 GB"));
        assert_eq!(boot_problem(BOOT_MIN - 1, true).as_deref(), Some("an EFI partition that also contains /boot needs at least 1 GB"));
        assert_eq!(boot_problem(FORMATTED_MIN, true).as_deref(), Some("an EFI partition that also contains /boot needs at least 1 GB"));
    }
}
