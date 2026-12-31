//! Choosing partitions by hand (as Calamares's manual partitioning): what is on the disk, what is to be deleted and made, and
//! which partition becomes /, /boot/efi, /home or swap (and /boot, a boot partition, for an OS on systemd-boot). Nothing
//! changes on the disk here: the choices go into the plan the operating system's install program carries out
//! (docs/INSTALLER.md, mode "manual").

use eframe::egui::{self, pos2, vec2, Color32, Rect, RichText, Sense, Stroke, StrokeKind};
use install_system::conf::Loader;
use install_system::esp;
use install_system::plan::BOOT_ROLE;
use yggdrasil_ui::focus;
use yggdrasil_ui::theme::Palette;

use crate::keyboard::{entered, steady};

const MIB: u64 = 1024 * 1024;
const GB: u64 = 1024 * 1024 * 1024;
/// Smaller gaps are alignment, not space to install into.
const MIN_GAP: u64 = 16 * MIB;
pub const MIN_ROOT: u64 = 20 * GB;

/// What a partition can be used for, and the file systems each may be formatted as (the first is the suggestion). /boot (a boot
/// partition, XBOOTLDR: systemd-boot's start-up files beside an EFI partition) only for an OS on systemd-boot (`uses_for`).
pub const USES: [(&str, &str, &[&str]); 8] = [
    ("", "Not used", &[]),
    ("/", "/  (the system)", &["btrfs", "ext4", "xfs"]),
    ("/home", "/home  (your files)", &["btrfs", "ext4", "xfs"]),
    ("/boot/efi", "/boot/efi  (EFI system partition)", &["vfat"]),
    (BOOT_ROLE, "/boot  (boot partition)", &["vfat"]),
    ("swap", "Swap", &["swap"]),
    ("/var", "/var", &["btrfs", "ext4", "xfs"]),
    ("/srv", "/srv", &["btrfs", "ext4", "xfs"]),
];

/// The uses offered for an OS on `loader`: /boot only with systemd-boot, as GRUB's /boot is a folder of /.
fn uses_for(loader: Loader) -> impl Iterator<Item = (&'static str, &'static str, &'static [&'static str])> {
    USES.into_iter().filter(move |(m, _, _)| *m != BOOT_ROLE || loader == Loader::SystemdBoot)
}

fn fs_options(mount: &str) -> &'static [&'static str] {
    USES.iter().find(|(m, _, _)| *m == mount).map(|(_, _, f)| *f).unwrap_or(&[])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub path: String,
    pub number: u32,
    pub start: u64,
    pub size: u64,
    pub fstype: String,
    pub label: String,
    pub efi: bool,
    /// Whether its type says that it is a recovery partition; None when its type is not known.
    pub recovery: Option<bool>,
    pub mounted: bool,
    /// The free bytes on its FAT file system, when the install program could read them (`--disks` runs as the live user, who
    /// cannot read disks: then None, and the install's step 1 reads them as root).
    pub fs_free: Option<u64>,
    /// An NTFS partition's state as root reads it (the install program's `--probe`, YGG-309): how far it can be shrunk, or why
    /// not now. None until it was read, and for other file systems.
    pub ntfs: Option<install_system::ntfs::Ntfs>,
    /// Whether Windows' boot manager is on an EFI partition, as root reads it (`--probe`, YGG-311). None until it was read, and
    /// for other partitions.
    pub windows_boot: Option<bool>,
}

/// A partition to be made.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPart {
    pub id: String,
    pub start: u64,
    pub size: u64,
}

/// What a partition is used for: its mount point and the file system to make (None: kept as it is).
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub mount: String,
    pub format: Option<String>,
}

/// One piece of the disk as it will be.
#[derive(Clone, Debug, PartialEq)]
pub enum Seg {
    Existing(Part),
    New(NewPart),
    Free { start: u64, size: u64 },
}

impl Seg {
    pub fn start(&self) -> u64 {
        match self {
            Seg::Existing(p) => p.start,
            Seg::New(n) => n.start,
            Seg::Free { start, .. } => *start,
        }
    }
    pub fn size(&self) -> u64 {
        match self {
            Seg::Existing(p) => p.size,
            Seg::New(n) => n.size,
            Seg::Free { size, .. } => *size,
        }
    }
    /// How the plan names it: the device, "new:id", or "free:start".
    pub fn key(&self) -> String {
        match self {
            Seg::Existing(p) => p.path.clone(),
            Seg::New(n) => format!("new:{}", n.id),
            Seg::Free { start, .. } => format!("free:{start}"),
        }
    }
}

/// The choices made so far, for one disk.
#[derive(Clone, Debug, Default)]
pub struct Manual {
    pub new_table: bool,
    pub delete: Vec<u32>,
    pub create: Vec<NewPart>,
    /// By key (device or "new:id").
    pub uses: Vec<(String, Use)>,
    pub selected: Option<String>,
    /// Windows' partition shrunk first, and its new size: by "Install beside Windows" (`beside`, YGG-309) or here (YGG-314). Read
    /// it through `shrunk`.
    pub shrink: Option<(String, u64)>,
    /// The OS's boot loader: with systemd-boot a boot partition (/boot) can be chosen, and its start-up files need room.
    pub loader: Loader,
    next_id: u32,
    /// The form for a new partition: size in GB, use, file system.
    form_size: f64,
    form_use: String,
    form_fs: String,
}

impl Manual {
    /// Nothing chosen yet, for an OS on `loader`.
    pub fn new(loader: Loader) -> Manual {
        Manual { loader, ..Manual::default() }
    }

    pub fn use_of(&self, key: &str) -> Option<&Use> {
        self.uses.iter().find(|(k, _)| k == key).map(|(_, u)| u)
    }

    fn set_use(&mut self, key: &str, u: Option<Use>) {
        self.uses.retain(|(k, _)| k != key);
        if let Some(u) = u {
            // a mount point belongs to one partition (swap may be several): the one chosen last keeps it
            if u.mount != "swap" {
                self.uses.retain(|(_, x)| x.mount != u.mount);
            }
            self.uses.push((key.to_string(), u));
        }
    }

    /// Windows' partition as it is now, and the size it is shrunk to. None once it is deleted, or as small as that already (an
    /// installation that stopped after the shrink).
    pub fn shrunk<'a>(&self, parts: &'a [Part]) -> Option<(&'a Part, u64)> {
        let (path, to) = self.shrink.as_ref().filter(|_| !self.new_table)?;
        let p = parts.iter().find(|p| p.path == *path && !self.delete.contains(&p.number))?;
        (*to < p.size).then_some((p, *to))
    }

    /// The sizes Windows' partition can be shrunk to, in whole GB: what it uses and has to keep free at the least, and at the most
    /// what ends before the first partition made in the room it gave. None: it has nothing to give.
    fn shrink_range(&self, c: &Part, smallest: u64) -> Option<std::ops::RangeInclusive<u64>> {
        let made = self.create.iter().map(|n| n.start).filter(|s| (c.start..c.start + c.size).contains(s)).min();
        let most = made.map_or(c.size.saturating_sub(MIB), |s| s - c.start) / GB;
        let least = smallest.div_ceil(GB);
        (least <= most).then_some(least..=most)
    }

    /// Windows' partition shrunk to about `gib` GB: to end on a whole MiB, as the install program wants it.
    fn shrink_to(&mut self, c: &Part, gib: u64) {
        self.shrink = Some((c.path.clone(), (c.start + gib * GB).div_ceil(MIB) * MIB - c.start));
    }

    /// The new partitions that lie where a partition is again (its deletion or its shrink undone) go.
    fn drop_covered(&mut self, parts: &[Part]) {
        let shrunk = self.shrunk(parts).map(|(p, to)| (p.path.clone(), to));
        let end = |p: &Part| p.start + shrunk.as_ref().filter(|(path, _)| *path == p.path).map_or(p.size, |(_, to)| *to);
        let kept: Vec<(u64, u64)> = parts.iter().filter(|p| !self.delete.contains(&p.number)).map(|p| (p.start, end(p))).collect();
        self.create.retain(|n| !kept.iter().any(|(start, end)| n.start < *end && *start < n.start + n.size));
        let ids: Vec<String> = self.create.iter().map(|n| format!("new:{}", n.id)).collect();
        self.uses.retain(|(k, _)| !k.starts_with("new:") || ids.contains(k));
    }

    /// The disk as it will be: what is kept, what is new, and the free space in between.
    pub fn segments(&self, disk_size: u64, parts: &[Part]) -> Vec<Seg> {
        let mut used: Vec<Seg> = vec![];
        let shrunk = self.shrunk(parts);
        if !self.new_table {
            used.extend(parts.iter().filter(|p| !self.delete.contains(&p.number)).cloned().map(|mut p| {
                // Windows' partition at its size once shrunk
                if let Some((_, size)) = shrunk.filter(|(c, _)| c.path == p.path) {
                    p.size = size;
                }
                Seg::Existing(p)
            }));
        }
        used.extend(self.create.iter().cloned().map(Seg::New));
        used.sort_by_key(Seg::start);
        let mut out = vec![];
        let (first, last) = (MIB, disk_size.saturating_sub(MIB));
        let mut at = first;
        for s in used {
            gap(&mut out, at, s.start());
            at = at.max(s.start() + s.size());
            out.push(s);
        }
        gap(&mut out, at, last);
        out
    }

    /// The file system that / gets.
    pub fn root_format(&self) -> Option<&str> {
        self.uses.iter().find(|(_, u)| u.mount == "/").and_then(|(_, u)| u.format.as_deref())
    }

    /// The parts of the install plan that describe the disk (mode "manual").
    pub fn plan(&self, parts: &[Part]) -> serde_json::Value {
        let kind = |key: &str| match self.use_of(key).map(|u| u.mount.as_str()) {
            Some("/boot/efi") => "efi",
            Some(BOOT_ROLE) => "xbootldr",
            Some("swap") => "swap",
            _ => "linux",
        };
        let deleted: Vec<u32> = if self.new_table { vec![] } else { self.delete.clone() };
        let alive = |key: &str| {
            key.starts_with("new:") || parts.iter().any(|p| p.path == key && !self.new_table && !self.delete.contains(&p.number))
        };
        let mut plan = serde_json::json!({
            "mode": "manual",
            "new_table": self.new_table,
            "delete": deleted,
            "create": self.create.iter().map(|n| serde_json::json!({"id": n.id, "start": n.start, "size": n.size, "kind": kind(&format!("new:{}", n.id))})).collect::<Vec<_>>(),
            "use": self.uses.iter().filter(|(k, u)| !u.mount.is_empty() && alive(k)).map(|(k, u)| serde_json::json!({"part": k, "mount": u.mount, "format": u.format})).collect::<Vec<_>>(),
        });
        if let (Some((p, size)), Some(obj)) = (self.shrunk(parts), plan.as_object_mut()) {
            obj.insert("shrink".into(), serde_json::json!({"part": p.path, "size": size}));
        }
        plan
    }

    /// What is still missing before it can be installed (None: ready).
    pub fn problem(&self, disk_size: u64, parts: &[Part], table: &str) -> Option<String> {
        if !self.new_table && table.is_empty() {
            return Some("The disk has no partition table yet: make a new one".into());
        }
        // (the disk may have been read again since the shrink was chosen)
        if let Some(why) = self.shrunk(parts).and_then(|(p, to)| {
            let n = p.ntfs.as_ref()?;
            let small = (i128::from(to) < n.smallest()).then(|| "it uses more than before".to_string());
            n.refused.clone().or(small)
        }) {
            return Some(format!("Windows' C: cannot be shrunk now: {why}"));
        }
        let segs = self.segments(disk_size, parts);
        let size_of = |key: &str| segs.iter().find(|s| s.key() == key).map(Seg::size);
        let find = |mount: &str| self.uses.iter().find(|(k, u)| u.mount == mount && size_of(k).is_some());
        let Some((rk, ru)) = find("/") else { return Some("Choose a partition for /, the system".into()) };
        if ru.format.is_none() {
            return Some("The partition for / has to be formatted".into());
        }
        if size_of(rk).unwrap_or(0) < MIN_ROOT {
            return Some(format!("/ needs at least {} GB", MIN_ROOT / GB));
        }
        let Some((ek, eu)) = find("/boot/efi") else { return Some("Choose the EFI partition for /boot/efi".into()) };
        // the install program's own checks (install_system::esp): free space on one kept as it is, size on one formatted
        match (eu.format.is_none(), segs.iter().find(|s| s.key() == *ek)) {
            (true, Some(Seg::Existing(p))) => {
                if p.fstype != "vfat" {
                    return Some("The EFI partition chosen has no FAT file system: format it".into());
                }
                // unknown here, its free space is checked in the install's step 1, before anything on the disk changes
                if let Some(free) = p.fs_free {
                    if let Some(why) = esp::kept_problem(&p.path, p.size as i128, Some(free as i128), self.loader) {
                        return Some(sentence(why));
                    }
                }
            }
            _ => {
                if let Some(why) = esp::formatted_problem(size_of(ek).unwrap_or(0) as i128) {
                    return Some(sentence(why));
                }
            }
        }
        // systemd-boot: /boot holds the start-up images, on a boot partition always made new or on the EFI partition itself
        if self.loader == Loader::SystemdBoot {
            let boot = find(BOOT_ROLE);
            let (key, holds_esp) = match boot {
                Some((_, bu)) if bu.format.is_none() => return Some("The boot partition (/boot) has to be formatted".into()),
                Some((bk, _)) => (bk, false),
                None if eu.format.is_none() => {
                    return Some("An EFI partition kept as it is needs a boot partition (/boot) beside it, for the start-up files".into())
                }
                None => (ek, true),
            };
            if let Some(why) = esp::boot_problem(size_of(key).unwrap_or(0) as i128, holds_esp) {
                return Some(sentence(why));
            }
        }
        for (k, u) in &self.uses {
            if let Some(Seg::Existing(p)) = segs.iter().find(|s| s.key() == *k) {
                if p.mounted && !u.mount.is_empty() {
                    return Some(format!("{} is in use (mounted)", p.path));
                }
            }
        }
        None
    }

    /// Lines for the summary: what will be done to the disk.
    pub fn describe(&self, disk_size: u64, parts: &[Part]) -> Vec<String> {
        let mut out = vec![];
        if self.new_table {
            out.push("New partition table: everything on the disk is erased".into());
        }
        for n in &self.delete {
            if let Some(p) = parts.iter().find(|p| p.number == *n) {
                out.push(format!(
                    "Delete {} ({}{})",
                    p.path,
                    size_text(p.size),
                    if p.label.is_empty() { String::new() } else { format!(", {}", p.label) }
                ));
            }
        }
        for s in self.segments(disk_size, parts) {
            let Some(u) = self.use_of(&s.key()).filter(|u| !u.mount.is_empty()) else { continue };
            let what = match &u.format {
                Some(f) => format!("formatted as {}", fs_name(f)),
                None => "kept as it is".into(),
            };
            let name = match &s {
                Seg::Existing(p) => p.path.clone(),
                Seg::New(_) => format!("new {} partition", size_text(s.size())),
                Seg::Free { .. } => continue,
            };
            out.push(format!("{} as {}, {}", name, u.mount, what));
        }
        out
    }
}

fn gap(out: &mut Vec<Seg>, from: u64, to: u64) {
    let a = from.div_ceil(MIB) * MIB;
    if to > a && to - a >= MIN_GAP {
        out.push(Seg::Free { start: a, size: (to - a) / MIB * MIB });
    }
}

impl Manual {
    /// Beside what is on the disk: the free space from `free_start` as the new system's / (btrfs, as Erase makes it), the
    /// (first) EFI partition kept as it is and used. With systemd-boot (`loader`) the first 1 GiB of that space is a boot
    /// partition (XBOOTLDR, /boot, FAT) before /: an EFI partition kept as it is has no room for the start-up images.
    /// "Install beside Windows" is this layout (`beside`); `--demo disk-manual` shows it chosen by hand.
    pub fn beside(parts: &[Part], free_start: u64, free_size: u64, loader: Loader) -> Manual {
        let mut m = Manual { next_id: 1, loader, ..Manual::default() };
        if let Some(efi) = parts.iter().find(|p| p.efi) {
            m.uses.push((efi.path.clone(), Use { mount: "/boot/efi".into(), format: None }));
        }
        let mut root = NewPart { id: "1".into(), start: free_start, size: free_size };
        if loader == Loader::SystemdBoot {
            let boot = esp::BOOT_MIN as u64;
            m.create.push(NewPart { id: "1".into(), start: free_start, size: boot });
            m.uses.push(("new:1".into(), Use { mount: BOOT_ROLE.into(), format: Some("vfat".into()) }));
            root = NewPart { id: "2".into(), start: free_start + boot, size: free_size.saturating_sub(boot) };
        }
        let key = format!("new:{}", root.id);
        m.create.push(root);
        m.uses.push((key.clone(), Use { mount: "/".into(), format: Some("btrfs".into()) }));
        m.selected = Some(key);
        m
    }
}

/// A partition of Windows' own: NTFS (not its small recovery partition) or BitLocker.
fn windows_part(p: &Part) -> bool {
    matches!(p.fstype.as_str(), "ntfs" | "BitLocker") && matches!(holds(p), Holds::Named(..)) && !named_recovery(p)
}

/// Whether the disk holds Windows (YGG-66), as lsblk shows it to the live user, who cannot look inside a partition: a GPT disk
/// with an EFI system partition and a partition of Windows' own (NTFS, not its recovery partition, or BitLocker). A Windows
/// started the old way (BIOS, an MBR disk, no EFI partition) is not one GRUB can start, so it does not count. Nor does an NTFS
/// partition of data beside an EFI partition that root found to be without Windows' boot manager (`--probe`, YGG-311).
pub fn holds_windows(parts: &[Part], table: &str) -> bool {
    table == "gpt" && parts.iter().any(|p| p.efi) && parts.iter().any(windows_part) && !no_boot_manager(parts)
}

/// Whether every EFI partition was read as root and has no boot manager of Windows.
fn no_boot_manager(parts: &[Part]) -> bool {
    parts.iter().any(|p| p.efi) && parts.iter().filter(|p| p.efi).all(|p| p.windows_boot == Some(false))
}

/// "Install beside Windows" on a disk (YGG-66).
#[derive(Clone, Debug)]
pub enum Beside {
    /// It fits: the new system's partitions (the layout `Manual::beside`, so the plan is a manual one), the size of the free
    /// space it takes, and whether that lies after Windows (else before it).
    Fits { manual: Manual, size: u64, after: bool },
    /// Too little free space, and Windows' NTFS partition (`windows`) can be shrunk to make room (YGG-309): the layout (the
    /// shrink, then the new system in the room made), Windows' size `from` and `to`, the room for the new system (`size`), and
    /// the least and most it can be.
    Shrink { manual: Manual, windows: String, from: u64, to: u64, size: u64, least: u64, most: u64 },
    /// Too little free space: the most there is in one piece (0: none), what is needed, and why Windows' partition cannot be
    /// shrunk to make room, when the install program read it and said so (None: not read, or BitLocker).
    TooSmall { largest: u64, needs: u64, refused: Option<String> },
}

/// Where "Install beside Windows" puts the new system: the largest free space on the disk, when it holds as much as Erase
/// needs of a whole disk (`min_bytes`, the OS's `min_size_gb`, and never less than / needs; with systemd-boot the boot
/// partition too): the install program's own choice (install_system::beside::place), so the plan's partitions fit its check
/// exactly. Without that much, Windows' NTFS partition shrunk to make room (`shrink`) when the install program read it as root
/// and found nothing against it.
pub fn beside(disk_size: u64, parts: &[Part], min_bytes: u64, wanted: Option<u64>, loader: Loader) -> Beside {
    let used: Vec<(i128, i128)> = parts.iter().map(|p| (i128::from(p.start), i128::from(p.size))).collect();
    let windows_end = parts.iter().filter(|p| windows_part(p)).max_by_key(|p| p.size).map_or(0, |p| p.start + p.size);
    match install_system::beside::place(&used, i128::from(disk_size), i128::from(min_bytes), loader) {
        Ok((start, size)) => {
            let (start, size) = (start as u64, size as u64);
            Beside::Fits { manual: Manual::beside(parts, start, size, loader), size, after: start >= windows_end }
        }
        Err(short) => shrink(disk_size, parts, short.largest.max(0) as u64, short.needs as u64, wanted, loader),
    }
}

/// Windows' own NTFS partition, the one "Install beside Windows" may shrink: the one with a Windows folder at its root when the
/// install program could tell (`--probe`), else the largest.
pub fn windows_ntfs(parts: &[Part]) -> Option<&Part> {
    let ntfs: Vec<&Part> = parts.iter().filter(|p| p.fstype == "ntfs" && windows_part(p)).collect();
    ntfs.iter().find(|p| p.ntfs.as_ref().is_some_and(|n| n.windows)).or_else(|| ntfs.iter().max_by_key(|p| p.size)).copied()
}

/// Too little free space beside Windows (`largest`, `needs`): Windows' NTFS partition shrunk so that the new system gets
/// `wanted` bytes (None: half of what Windows can give, at least what it needs; whole GB, kept within what it can be), the room
/// made between its new end and the next partition (install_system::ntfs::room: Windows keeps its used space and 20 GB or a
/// tenth of it free). Not when the partition was not read as root yet, is BitLocker (no NTFS to read), was refused, or cannot
/// give enough.
fn shrink(disk_size: u64, parts: &[Part], largest: u64, needs: u64, wanted: Option<u64>, loader: Loader) -> Beside {
    let too_small = |refused: Option<String>| Beside::TooSmall { largest, needs, refused };
    let Some((c, n)) = windows_ntfs(parts).and_then(|c| c.ntfs.as_ref().map(|n| (c, n))) else {
        return too_small(None);
    };
    if let Some(why) = &n.refused {
        return too_small(Some(format!("Windows' C: cannot be shrunk now: {why}")));
    }
    let used: Vec<(i128, i128)> = parts.iter().map(|p| (i128::from(p.start), i128::from(p.size))).collect();
    let room = install_system::ntfs::room(&used, i128::from(disk_size), (i128::from(c.start), i128::from(c.size)), n.smallest());
    let (least, most) = (needs.div_ceil(GB) * GB, room.most.max(0) as u64 / GB * GB);
    if most < least {
        let can = if room.most > 0 { format!("can give at most {}", size_text(room.most as u64)) } else { "has no room to give".into() };
        return too_small(Some(format!(
            "Windows' C: {can}: Windows uses {} of it and keeps 20 GB or a tenth of it free",
            size_text(n.used.max(0) as u64)
        )));
    }
    let size = wanted.unwrap_or((most / 2).max(least)).clamp(least, most) / GB * GB;
    let (start, to) = (room.new_start(i128::from(size)) as u64, room.shrunk(i128::from(size)) as u64);
    let mut manual = Manual::beside(parts, start, size, loader);
    manual.shrink = Some((c.path.clone(), to));
    Beside::Shrink { manual, windows: c.path.clone(), from: c.size, to, size, least, most }
}

/// What shrinking Windows to install beside it does, in the words the Disk page, the question before the disk work and the
/// Summary use ("Windows' C: shrinks from 925 GB to 600 GB, Labyrinth OS goes into the 325 GB made; Windows checks its disk at
/// its next start").
pub fn shrink_line(os: &str, from: u64, to: u64, size: u64) -> String {
    format!("{}, {os} goes into the {} made; {CHECKS_ITS_DISK}", shrinks(from, to), size_text(size))
}

const CHECKS_ITS_DISK: &str = "Windows checks its disk at its next start";

fn shrinks(from: u64, to: u64) -> String {
    format!("Windows' C: shrinks from {} to {}", size_text(from), size_text(to))
}

/// The same for a shrink chosen among the partitions (YGG-314), where what goes into the room made is chosen too.
pub fn shrink_alone(from: u64, to: u64) -> String {
    format!("{}; {CHECKS_ITS_DISK}", shrinks(from, to))
}

/// A size in whole GB on a slider as wide as the page, and in a field beside it that sets the same (YGG-317). To screen readers both
/// have this name, their value and range, and `says` as their description. The arrow keys step 1 GB in both, Page Up and Page
/// Down 10.
pub fn gb_slider(ui: &mut egui::Ui, name: &str, says: &str, gib: &mut u64, range: std::ops::RangeInclusive<u64>) {
    const FIELD: f32 = 90.0;
    let both = ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - FIELD - 2.0 * ui.spacing().item_spacing.x).max(100.0);
        let slider = ui.add(egui::Slider::new(gib, range.clone()).show_value(false).step_by(1.0));
        let field = egui::DragValue::new(gib).range(range.clone()).speed(1.0).suffix(" GB");
        [slider, ui.add_sized([FIELD, ui.spacing().interact_size.y], field)]
    });
    for r in &both.inner {
        r.ctx.accesskit_node_builder(r.id, |node| node.set_label(name));
        crate::readers::describe(r, says);
    }
    if both.inner.iter().any(|r| r.has_focus()) {
        let pages = |key| ui.input_mut(|i| i.count_and_consume_key(egui::Modifiers::NONE, key)) as u64 * 10;
        *gib = (*gib + pages(egui::Key::PageUp)).saturating_sub(pages(egui::Key::PageDown)).clamp(*range.start(), *range.end());
    }
}

/// For Windows' partition `c` among the partitions (YGG-314): "Shrink Windows", then how large it is to be, and the way back. Until
/// root read it, `unread` says so; what stands against it is said instead. True: a button that goes away was clicked.
fn shrink_ui(ui: &mut egui::Ui, pal: &Palette, m: &mut Manual, c: &Part, parts: &[Part], unread: Option<&str>) -> bool {
    let Some(n) = &c.ntfs else {
        if let Some(unread) = unread {
            ui.add(egui::Label::new(RichText::new(unread).color(pal.dim)).wrap());
        }
        return false;
    };
    let uses = size_text(n.used.max(0) as u64);
    let range = match (&n.refused, m.shrink_range(c, n.smallest().max(0) as u64)) {
        (None, Some(range)) => range,
        (refused, _) => {
            let why = refused.clone().unwrap_or_else(|| format!("it uses {uses} and keeps 20 GB or a tenth of it free"));
            ui.add(egui::Label::new(RichText::new(format!("Windows' C: cannot be shrunk now: {why}")).color(pal.dim)).wrap());
            return false;
        }
    };
    let Some((_, to)) = m.shrunk(parts) else {
        let shrink = ui.button("Shrink Windows");
        let says = format!("Makes room after it. Windows keeps its files: it uses {uses}");
        crate::readers::describe(&shrink, &says);
        ui.label(RichText::new(says).color(pal.dim));
        // half of what it can give at first
        if shrink.clicked() {
            m.shrink_to(c, range.start() + (range.end() - range.start()) / 2);
            return true;
        }
        return false;
    };
    let line = shrink_alone(c.size, to);
    ui.label("Size of Windows");
    let before = to / GB;
    let mut gib = before;
    gb_slider(ui, "Size of Windows", &line, &mut gib, range.clone());
    if gib != before {
        m.shrink_to(c, gib);
    }
    ui.label(
        RichText::new(format!(
            "From {} to {}. It uses {uses}, and keeps 20 GB or a tenth of it free.",
            size_text(range.start() * GB),
            size_text(range.end() * GB)
        ))
        .color(pal.dim),
    );
    ui.add(egui::Label::new(line).wrap());
    if ui.button("Leave Windows as large as it is").clicked() {
        m.shrink = None;
        m.drop_covered(parts);
        return true;
    }
    false
}

/// What "Install beside Windows" does, in the words the Disk page, the question before the disk work and the Summary use
/// ("Labyrinth OS goes into the 530 GB of free space after Windows; Windows and its files are kept").
pub fn beside_line(os: &str, size: u64, after: bool) -> String {
    format!(
        "{os} goes into the {} of free space {} Windows; Windows and its files are kept",
        size_text(size),
        if after { "after" } else { "before" }
    )
}

/// Why Next waits when the disk has too little free space beside Windows.
pub fn too_small_line(needs: u64) -> String {
    format!("Installing beside Windows needs {} of free space: make room in Windows first", size_text(needs))
}

/// How to make room in Windows first (YGG-274): on the Disk page when the chosen disk holds Windows and has too little free
/// space in one piece for installing beside it. Shrinking is Windows' own Disk Management's (it asks in MB, its MB a MiB);
/// Fast Startup and hibernation off first, so Windows closes its disk fully rather than leaving it half-open for the next start.
pub fn make_room_hint(needs: u64, largest: u64) -> String {
    room_hint(
        "Make room in Windows first",
        needs,
        largest,
        "In Windows, turn off Fast Startup (Control Panel > Power Options > Choose what the power buttons do) and hibernation \
         (powercfg /h off, as administrator), so Windows closes its disk fully. Then open",
    )
}

/// The Disk page's panel when Windows' C: cannot be shrunk from here (YGG-309): the reason, then how to make room in Windows
/// instead; its Fast Startup steps not a second time when the reason (hibernated, Fast Startup) has just given them.
pub fn refused_hint(why: &str, needs: u64, largest: u64) -> String {
    if why.contains("turn off Fast Startup") {
        format!("{why}. {}", room_hint("Or make room in Windows yourself", needs, largest, "After those steps, open"))
    } else {
        format!("{why}. {}", make_room_hint(needs, largest))
    }
}

fn room_hint(lead: &str, needs: u64, largest: u64, open: &str) -> String {
    let has = if largest == 0 {
        "This disk has no free space".to_string()
    } else {
        format!("The largest free space on this disk is {}", size_text(largest))
    };
    format!(
        "{lead}. {has}, and installing beside Windows needs {} in one piece. {open} Disk Management, right-click C:, choose \
         Shrink Volume and enter at least {} MB. Start from this USB stick again afterwards.",
        size_text(needs),
        needs.div_ceil(MIB)
    )
}

/// A message of the install program's ("the EFI partition ...") as the window's sentences start.
fn sentence(m: String) -> String {
    let mut c = m.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A size in words, of a disk or a partition, in the GB that Windows and Minos count in (1024 MB each).
pub fn size_text(b: u64) -> String {
    if b >= 1000 * GB {
        format!("{:.1} TB", b as f64 / (1024.0 * GB as f64))
    } else if b >= GB {
        format!("{:.0} GB", b as f64 / GB as f64)
    } else {
        format!("{} MB", b / MIB)
    }
}

fn fs_name(f: &str) -> &str {
    match f {
        "vfat" => "FAT32",
        "swap" => "swap",
        x => x,
    }
}

/// What a partition holds, in words ("Windows (NTFS)", "EFI (FAT32)").
fn content(p: &Part) -> String {
    let fs = match p.fstype.as_str() {
        "" => "no file system".to_string(),
        "ntfs" => "NTFS".into(),
        "vfat" => "FAT32".into(),
        "BitLocker" => "BitLocker (encrypted)".into(),
        "crypto_LUKS" => "LUKS (encrypted)".into(),
        x => x.to_string(),
    };
    let kind = if p.efi { "EFI system partition".to_string() } else { p.label.clone() };
    if kind.is_empty() {
        fs
    } else {
        format!("{kind} ({fs})")
    }
}

/// A file system's name as people know it ("NTFS", "FAT32"); the others as lsblk names them (btrfs, ext4).
fn fs_known_as(fstype: &str) -> &str {
    match fstype {
        "ntfs" => "NTFS",
        "vfat" => "FAT32",
        "exfat" => "exFAT",
        "crypto_LUKS" => "LUKS",
        "apfs" => "APFS",
        "hfsplus" => "HFS+",
        x => x,
    }
}

/// What one partition holds, for a disk's description: its name with the file system and size ("Windows (NTFS 400 GB)"), a
/// short name for the small system partitions, or nothing worth naming (the reserved partition Windows makes, alignment).
#[derive(Debug, PartialEq)]
enum Holds {
    Named(String, u64),
    Short(&'static str),
    Nothing,
}

/// Whether its name says that it is a recovery partition: a maker's own can have the type of any other.
fn named_recovery(p: &Part) -> bool {
    p.label.to_lowercase().contains("recovery")
}

fn holds(p: &Part) -> Holds {
    let label = p.label.trim();
    if p.efi {
        return Holds::Short("EFI");
    }
    if p.recovery == Some(true) {
        return Holds::Short("Recovery");
    }
    match p.fstype.as_str() {
        "swap" => Holds::Short("swap"),
        // of no known type: named so, or a small unnamed NTFS partition beside Windows
        "ntfs" if p.recovery.is_none() && (named_recovery(p) || (label.is_empty() && p.size < 2 * GB)) => Holds::Short("Recovery"),
        // the 16 MB reserved partition Windows makes, BIOS boot partitions: no file system, small
        "" if p.size < GB => Holds::Nothing,
        "" => Holds::Named(format!("unknown data ({})", size_text(p.size)), p.size),
        fs => {
            let name = if !label.is_empty() {
                label
            } else {
                match fs {
                    "ntfs" | "BitLocker" => "Windows",
                    "crypto_LUKS" => "Encrypted",
                    "apfs" | "hfsplus" | "hfs" => "macOS",
                    "vfat" | "exfat" => "Data",
                    "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs" | "jfs" | "reiserfs" | "bcachefs" | "LVM2_member" => "Linux",
                    other => other,
                }
            };
            Holds::Named(format!("{name} ({} {})", fs_known_as(fs), size_text(p.size)), p.size)
        }
    }
}

/// What is on a disk, in words, for its row on the Disk page and the erase question: the partitions that hold something, the
/// biggest first, then the small system ones ("Windows (NTFS 400 GB), Recovery, EFI"), or "empty".
pub fn contents(parts: &[Part]) -> String {
    let mut named: Vec<(String, u64)> = vec![];
    let mut short: Vec<&str> = vec![];
    let data = no_boot_manager(parts);
    for p in parts {
        match holds(p) {
            // (an NTFS partition without a name is taken for Windows only while Windows can be there)
            Holds::Named(text, size) if data && p.fstype == "ntfs" && p.label.trim().is_empty() => {
                named.push((text.replacen("Windows", "Data", 1), size))
            }
            Holds::Named(text, size) => named.push((text, size)),
            Holds::Short(s) if !short.contains(&s) => short.push(s),
            _ => {}
        }
    }
    named.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    let order = ["Recovery", "swap", "EFI"];
    short.sort_by_key(|s| order.iter().position(|o| o == s));
    let all: Vec<String> = named.into_iter().map(|(t, _)| t).chain(short.into_iter().map(str::to_string)).collect();
    if all.is_empty() {
        "empty".into()
    } else {
        all.join(", ")
    }
}

/// Whether a disk holds anything (Windows, BitLocker, another system, an EFI partition, data, a partition of unknown content):
/// then the installer chooses no way to install for the person. Only a disk with nothing on it is erased unless they say
/// otherwise.
pub fn holds_something(parts: &[Part]) -> bool {
    parts.iter().any(|p| holds(p) != Holds::Nothing)
}

/// Whether a disk has a BitLocker partition (lsblk's file system "BitLocker": Windows' encryption, Device Encryption too).
pub fn has_bitlocker(parts: &[Part]) -> bool {
    parts.iter().any(|p| p.fstype == "BitLocker")
}

/// The note under an EFI partition kept as it is: what happens to it, and the free space it needs (install_system::esp); with
/// systemd-boot, that the start-up files need a boot partition.
pub fn kept_esp_note(p: &Part, loader: Loader) -> String {
    let needs = esp::KEPT_NEEDS as u64 / MIB;
    let room = match p.fs_free {
        Some(free) => format!("It has {} MB free; {needs} MB is needed.", free / MIB),
        None => format!("It needs {needs} MB free, which is checked as the install starts, before anything on the disk changes."),
    };
    match loader {
        Loader::Grub => {
            format!("Kept as it is: the new system's boot menu is added beside what is there (another system keeps its own). {room}")
        }
        Loader::SystemdBoot => format!(
            "Kept as it is: the new system's boot loader is added beside what is there (another system keeps its own), and its \
             start-up files go onto a boot partition (/boot, at least {} GB). {room}",
            esp::BOOT_MIN as u64 / GB
        ),
    }
}

/// The manual partitioning editor for one disk. What is still missing (`Manual::problem`) shows right under the list of the
/// disk's pieces, in amber, and is the list's description to screen readers (YGG-279). `unread`: why Windows' partition was not
/// read as root (yet), when that is so.
pub fn ui(ui: &mut egui::Ui, pal: &Palette, m: &mut Manual, (disk_size, parts, table): (u64, &[Part], &str), unread: Option<&str>) {
    let loader = m.loader;
    let segs = m.segments(disk_size, parts);
    if m.selected.as_ref().map(|k| !segs.iter().any(|s| &s.key() == k)).unwrap_or(false) {
        m.selected = None;
    }

    let problem = m.problem(disk_size, parts, table);
    let shrunk = m.shrunk(parts);

    // the disk as a bar: each piece as wide as its share
    let w = ui.available_width().min(620.0);
    let (bar, drawn) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
    let pieces: Vec<String> = segs
        .iter()
        .map(|s| match s {
            Seg::Existing(p) => format!("{}, {}, {}", p.path, content(p), size_text(p.size)),
            Seg::New(n) => format!("new partition, {}", size_text(n.size)),
            Seg::Free { size, .. } => format!("free space, {}", size_text(*size)),
        })
        .collect();
    crate::readers::picture(&drawn, "The disk from start to end", &pieces.join("; "));
    let total = disk_size.max(1) as f32;
    let mut x = bar.left();
    for s in &segs {
        let sw = (s.size() as f32 / total * bar.width()).max(3.0);
        let r = Rect::from_min_size(pos2(x, bar.top()), vec2(sw, bar.height())).shrink2(vec2(1.0, 0.0));
        let used = m.use_of(&s.key()).map(|u| !u.mount.is_empty()).unwrap_or(false);
        let fill = match s {
            Seg::Free { .. } => Color32::TRANSPARENT,
            _ if used => pal.accent,
            Seg::New(_) => pal.accent.gamma_multiply(0.55),
            Seg::Existing(_) => pal.field,
        };
        ui.painter().rect_filled(r, 4.0, fill);
        let sel = m.selected.as_deref() == Some(&s.key());
        ui.painter().rect_stroke(
            r,
            4.0,
            Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { pal.text } else { pal.border }),
            StrokeKind::Inside,
        );
        x += sw;
    }
    ui.add_space(8.0);

    // the pieces as rows, to choose one: to screen readers the items of a list "Partitions", each named after its device (or
    // "New partition", "Free space") and size, what is on it and what it is used as the description, the one chosen selected
    // (each with an id after what it is: pieces come and go above it, and the keyboard stays with the piece)
    let list = ui.scope_id();
    let row = |key: &str| list.with(("piece", key));
    focus::list(ui, egui::ScrollArea::vertical().id_salt("parts").max_height(170.0), |ui, _| {
        crate::readers::list(ui, "Partitions");
        if let Some(p) = &problem {
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| node.set_description(p.as_str()));
        }
        for s in &segs {
            let key = s.key();
            let (what, size, sub) = match s {
                Seg::Existing(p) => {
                    let more = match shrunk.filter(|(c, _)| c.path == p.path) {
                        Some((c, _)) => format!(" · shrunk from {}", size_text(c.size)),
                        None if p.mounted => " · in use".into(),
                        None => String::new(),
                    };
                    (p.path.clone(), p.size, content(p) + &more)
                }
                Seg::New(n) => ("New partition".to_string(), n.size, "made when installing".to_string()),
                Seg::Free { size, .. } => ("Free space".to_string(), *size, "select to make a partition here".to_string()),
            };
            let title = format!("{what}   {}", size_text(size));
            let role = m
                .use_of(&key)
                .filter(|u| !u.mount.is_empty())
                .map(|u| format!("as {}{}", u.mount, if u.format.is_some() { ", formatted" } else { ", kept" }))
                .unwrap_or_default();
            let on = m.selected.as_deref() == Some(&key);
            let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
            let resp = ui.interact(r, row(&key), Sense::click());
            crate::readers::item(&resp, &format!("{what}, {}", size_text(size)), on);
            crate::readers::describe(&resp, &if role.is_empty() { sub.clone() } else { format!("{sub}, {role}") });
            if on {
                ui.painter().rect_filled(r, 6.0, pal.select);
            } else if resp.hovered() {
                ui.painter().rect_filled(r, 6.0, pal.hover);
            }
            ui.painter().text(
                pos2(r.left() + 10.0, r.top() + 13.0),
                egui::Align2::LEFT_CENTER,
                title,
                egui::FontId::proportional(14.0),
                pal.text,
            );
            ui.painter().text(
                pos2(r.left() + 10.0, r.top() + 29.0),
                egui::Align2::LEFT_CENTER,
                sub,
                egui::FontId::proportional(12.0),
                pal.dim,
            );
            ui.painter().text(
                pos2(r.right() - 10.0, r.center().y),
                egui::Align2::RIGHT_CENTER,
                role,
                egui::FontId::proportional(13.0),
                pal.accent,
            );
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                m.selected = Some(key.clone());
                if let Seg::Free { size, .. } = s {
                    m.form_size = *size as f64 / GB as f64;
                    m.form_use = if m.uses.iter().any(|(_, u)| u.mount == "/") { "/home".into() } else { "/".into() };
                    m.form_fs = fs_options(&m.form_use).first().unwrap_or(&"").to_string();
                }
            }
        }
        None
    });
    if let Some(p) = problem {
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(p).color(pal.amber)).wrap());
    }
    ui.add_space(8.0);

    // the place on the disk of a button that goes away with what it did
    let mut gone: Option<u64> = None;
    // what can be done to the one selected
    match segs.iter().find(|s| Some(s.key()) == m.selected) {
        Some(Seg::Free { start, size }) => {
            let (start, size) = (*start, *size);
            ui.label(RichText::new("New partition in this free space").strong());
            let mut sized = false;
            ui.horizontal(|ui| {
                let label = ui.label("Size");
                // the exact size of the gap is the most: "All of it" really takes all of it (not the whole GB below it)
                let max = (size as f64 / GB as f64).max(0.3);
                let field = ui.add(egui::DragValue::new(&mut m.form_size).range(0.3..=max).speed(1.0).suffix(" GB").max_decimals(1));
                sized = entered(&field.labelled_by(label.id));
                if ui.small_button("All of it").clicked() {
                    m.form_size = size as f64 / GB as f64;
                }
            });
            let uses = use_choice(ui, "new-use", &mut m.form_use, &mut m.form_fs, true, loader);
            if sized {
                uses.request_focus();
            }
            if ui.button("Add this partition").clicked() {
                let all = m.form_size >= size as f64 / GB as f64 - 0.05;
                let bytes = if all { size } else { ((m.form_size * GB as f64) as u64 / MIB * MIB).min(size) };
                m.next_id += 1;
                let id = format!("p{}", m.next_id);
                m.create.push(NewPart { id: id.clone(), start, size: bytes });
                let u = (!m.form_use.is_empty()).then(|| Use { mount: m.form_use.clone(), format: Some(m.form_fs.clone()) });
                m.set_use(&format!("new:{id}"), u);
                m.selected = Some(format!("new:{id}"));
                gone = Some(start);
            }
        }
        Some(Seg::New(n)) => {
            let key = format!("new:{}", n.id);
            ui.label(RichText::new(format!("New {} partition", size_text(n.size))).strong());
            let cur = m.use_of(&key).cloned().unwrap_or(Use { mount: String::new(), format: None });
            let (mut mount, mut fs) = (cur.mount.clone(), cur.format.clone().unwrap_or_default());
            use_choice(ui, &format!("use-{key}"), &mut mount, &mut fs, true, loader);
            if mount != cur.mount || Some(fs.clone()) != cur.format {
                m.set_use(&key, (!mount.is_empty()).then_some(Use { mount, format: Some(fs) }));
            }
            if ui.button("Remove this new partition").clicked() {
                let id = n.id.clone();
                m.create.retain(|c| c.id != id);
                m.set_use(&key, None);
                gone = Some(n.start);
            }
        }
        Some(Seg::Existing(p)) => {
            ui.label(RichText::new(format!("{}  ·  {}", p.path, content(p))).strong());
            if p.mounted {
                ui.label(RichText::new("In use by the running system: it cannot be changed").color(pal.amber));
            } else {
                let cur = m.use_of(&p.path).cloned().unwrap_or(Use { mount: String::new(), format: None });
                let (mut mount, mut fs) = (cur.mount.clone(), cur.format.clone().unwrap_or_default());
                let mut format = cur.format.is_some();
                // Windows' own partition as it is now (`p` has its new size): shrunk, it cannot be used for the new system as well
                let windows = windows_ntfs(parts).filter(|c| c.path == p.path && holds_windows(parts, table));
                if let Some(c) = windows.filter(|_| mount.is_empty()) {
                    if shrink_ui(ui, pal, m, c, parts, unread) {
                        gone = Some(p.start);
                    }
                    ui.add_space(6.0);
                }
                if m.shrunk(parts).is_none_or(|(c, _)| c.path != p.path) {
                    use_choice(ui, &format!("use-{}", p.path), &mut mount, &mut fs, false, loader);
                }
                if !mount.is_empty() {
                    // / and a boot partition are always made new; the EFI partition and /home may be kept as they are (Windows' EFI
                    // partition, your files)
                    let must = mount == "/" || mount == BOOT_ROLE || mount == "swap" && p.fstype != "swap";
                    if must {
                        format = true;
                    }
                    ui.add_enabled(!must, egui::Checkbox::new(&mut format, "Format it (erases what is on it)"));
                    if format && fs.is_empty() {
                        fs = fs_options(&mount).first().unwrap_or(&"").to_string();
                    }
                    if !format && mount == "/boot/efi" {
                        ui.label(RichText::new(kept_esp_note(p, loader)).color(pal.dim));
                    }
                }
                let new_use = (!mount.is_empty()).then(|| Use { mount: mount.clone(), format: format.then(|| fs.clone()) });
                if new_use.as_ref() != m.use_of(&p.path) {
                    m.set_use(&p.path, new_use);
                }
                if ui.button(RichText::new("Delete this partition").color(pal.red)).clicked() {
                    m.delete.push(p.number);
                    m.set_use(&p.path, None);
                    if m.shrink.as_ref().is_some_and(|(path, _)| *path == p.path) {
                        m.shrink = None;
                    }
                    m.selected = None;
                    gone = Some(p.start);
                }
            }
        }
        None => {
            ui.label(
                RichText::new("Choose a piece of the disk above to use it, delete it, or make a partition in free space.").color(pal.dim),
            );
        }
    }
    ui.add_space(10.0);
    steady(ui, "table", |ui| {
        ui.horizontal_wrapped(|ui| {
            let label = if m.new_table { "Keep the partition table" } else { "New partition table (erases the whole disk)" };
            if ui.button(label).clicked() {
                m.new_table = !m.new_table;
                m.delete.clear();
                m.create.clear();
                m.uses.clear();
                m.shrink = None;
                m.selected = None;
            }
            let deleted: Vec<String> =
                m.delete.iter().filter_map(|n| parts.iter().find(|p| p.number == *n).map(|p| p.path.clone())).collect();
            if !deleted.is_empty() && ui.button(format!("Undo deleting {}", deleted.join(", "))).clicked() {
                m.delete.clear();
                m.drop_covered(parts);
                gone = Some(0);
            }
        })
    });
    // the keyboard goes to the piece that is in that place now
    if let Some(at) = gone {
        let segs = m.segments(disk_size, parts);
        if let Some(s) = segs.iter().rfind(|s| s.start() <= at).or(segs.first()) {
            ui.memory_mut(|mem| mem.request_focus(row(&s.key())));
        }
    }
}

/// A drop-down of the form's. Closed, it has the keyboard again, which egui leaves with the line that was picked. (A line picked
/// closes it with `Ui::close`: by itself it closes only after a click of the mouse.)
fn drop_down(ui: &mut egui::Ui, id: impl egui::AsIdSalt, width: f32, shown: &str, lines: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let list = egui::ComboBox::from_id_salt(id).selected_text(shown).width(width).show_ui(ui, lines);
    let button = list.response;
    if list.inner.is_some() && !egui::ComboBox::is_open(ui.ctx(), button.id) {
        button.request_focus();
    }
    button
}

/// "Use as" and, when it is made new, the file system. To screen readers the drop-downs are combo boxes named after the label
/// before them ("Use as", "File system if formatted") or, beside "Use as", "File system". The uses are those for the OS's
/// boot loader (`uses_for`). "Use as" is returned.
fn use_choice(ui: &mut egui::Ui, id: &str, mount: &mut String, fs: &mut String, formatting: bool, loader: Loader) -> egui::Response {
    let uses = ui.horizontal_wrapped(|ui| {
        let label = ui.label("Use as");
        let shown = USES.iter().find(|(m, _, _)| m == mount).map(|(_, l, _)| *l).unwrap_or("Not used");
        let uses = drop_down(ui, id, 260.0, shown, |ui| {
            for (m, label, opts) in uses_for(loader) {
                if ui.selectable_label(*mount == m, label).clicked() {
                    *mount = m.to_string();
                    if !opts.contains(&fs.as_str()) {
                        *fs = opts.first().unwrap_or(&"").to_string();
                    }
                    ui.close();
                }
            }
        });
        let opts = fs_options(mount);
        if formatting && opts.len() > 1 {
            if ui.available_width() < ui.spacing().combo_width {
                ui.end_row();
            }
            let combo = drop_down(ui, (id, "fs"), ui.spacing().combo_width, fs_name(&fs.clone()), |ui| {
                for o in opts {
                    if ui.selectable_label(fs == o, fs_name(o)).clicked() {
                        *fs = o.to_string();
                        ui.close();
                    }
                }
            });
            combo.accessible_name("File system");
        }
        uses.labelled_by(label.id)
    });
    if !formatting && fs_options(mount).len() > 1 {
        ui.horizontal(|ui| {
            let label = ui.label("File system if formatted");
            let combo = drop_down(ui, (id, "fs2"), ui.spacing().combo_width, fs_name(&fs.clone()), |ui| {
                for o in fs_options(mount) {
                    if ui.selectable_label(fs == o, fs_name(o)).clicked() {
                        *fs = o.to_string();
                        ui.close();
                    }
                }
            });
            combo.labelled_by(label.id);
        });
    }
    uses.inner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows_disk() -> (u64, Vec<Part>) {
        let p = |n: u32, start: u64, size: u64, fs: &str, efi: bool| Part {
            path: format!("/dev/vda{n}"),
            number: n,
            start,
            size,
            fstype: fs.into(),
            label: String::new(),
            efi,
            mounted: false,
            recovery: None,
            fs_free: None,
            ntfs: None,
            windows_boot: None,
        };
        (500 * GB, vec![p(1, MIB, 300 * MIB, "vfat", true), p(2, 301 * MIB, 299 * GB, "ntfs", false)])
    }

    #[test]
    fn the_disk_as_it_will_be_has_free_space_where_nothing_is() {
        let (size, parts) = windows_disk();
        let mut m = Manual::default();
        let segs = m.segments(size, &parts);
        assert_eq!(segs.len(), 3);
        assert!(matches!(segs[2], Seg::Free { .. }));
        m.delete.push(2);
        let segs = m.segments(size, &parts);
        assert_eq!(segs.len(), 2, "Windows' space joins the free space");
        m.new_table = true;
        assert_eq!(m.segments(size, &parts).len(), 1, "a new table: all of it is free");
    }

    /// YGG-309: too little free space beside Windows, and Windows' NTFS partition read as root: shrunk to make room, by as much
    /// as asked within what Windows can give (its used space and 20 GB or a tenth of it kept free), the new system in the room
    /// made before Windows' recovery partition; not before it was read, not BitLocker, not when it was refused or cannot give
    /// enough.
    #[test]
    fn beside_windows_shrinks_it_when_there_is_too_little_room() {
        use install_system::ntfs::{Ntfs, Refusal};
        let p = |n: u32, start: u64, size: u64, fs: &str, label: &str, efi: bool| Part {
            path: format!("/dev/vda{n}"),
            number: n,
            start,
            size,
            fstype: fs.into(),
            label: label.into(),
            efi,
            mounted: false,
            recovery: None,
            fs_free: None,
            ntfs: None,
            windows_boot: None,
        };
        // 500 GB: the EFI partition, Windows' C: (498 GB), its recovery partition; under 1 GB free at the end
        let (disk, c_start, c_size) = (500 * GB, 301 * MIB, 498 * GB);
        let parts = vec![
            p(1, MIB, 300 * MIB, "vfat", "", true),
            p(2, c_start, c_size, "ntfs", "", false),
            p(3, c_start + c_size, 750 * MIB, "ntfs", "Recovery", false),
        ];
        let read = |n: Ntfs| {
            let mut parts = parts.clone();
            parts[1].ntfs = Some(n);
            parts
        };
        let fine = Ntfs { used: 100 * GB as i128, min: 90 * GB as i128, windows: true, refused: None };
        // not read yet: what there is and what is needed only
        assert!(
            matches!(beside(disk, &parts, 30 * GB, None, Loader::Grub), Beside::TooSmall { needs, refused: None, .. } if needs == 30 * GB)
        );
        // 100 GB used: Windows keeps 120 GB (100 and 20 free), so up to 378 GB for the new system; half of that by default
        let Beside::Shrink { manual, windows, from, to, size, least, most } =
            beside(disk, &read(fine.clone()), 30 * GB, None, Loader::Grub)
        else {
            panic!("{:?}", beside(disk, &read(fine.clone()), 30 * GB, None, Loader::Grub))
        };
        assert_eq!((windows.as_str(), from, least, most, size, to), ("/dev/vda2", c_size, 30 * GB, 378 * GB, 189 * GB, 309 * GB));
        assert_eq!(manual.create, [NewPart { id: "1".into(), start: c_start + to, size }], "right after Windows' new end");
        assert_eq!(manual.shrink, Some(("/dev/vda2".to_string(), to)));
        assert_eq!(manual.problem(disk, &read(fine.clone()), "gpt"), None, "the new partition fits beside the shrunk Windows");
        // the disk as it will be: Windows at its new size, the new partition right after it, then the recovery partition
        let segs: Vec<(String, u64, u64)> = manual.segments(disk, &parts).iter().map(|s| (s.key(), s.start(), s.size())).collect();
        assert_eq!(
            segs[1..4],
            [("/dev/vda2".into(), c_start, to), ("new:1".into(), c_start + to, size), ("/dev/vda3".into(), c_start + c_size, 750 * MIB)]
        );
        let plan = manual.plan(&parts);
        assert_eq!(plan["shrink"], serde_json::json!({"part": "/dev/vda2", "size": to}));
        assert_eq!(plan["create"][0]["start"], serde_json::json!(c_start + to));
        // as much as asked, within what it can be
        for (wanted, got) in [(Some(325 * GB), 325 * GB), (Some(GB), 30 * GB), (Some(900 * GB), 378 * GB), (Some(100 * GB + MIB), 100 * GB)]
        {
            let Beside::Shrink { size, to, .. } = beside(disk, &read(fine.clone()), 30 * GB, wanted, Loader::Grub) else { panic!() };
            assert_eq!((size, to), (got, c_size - got), "{wanted:?}");
        }
        // refused, with the install program's reason
        let hibernated = Ntfs { refused: Some(Refusal::Hibernated.words()), ..fine.clone() };
        let Beside::TooSmall { refused: Some(why), .. } = beside(disk, &read(hibernated), 30 * GB, None, Loader::Grub) else { panic!() };
        assert!(why.starts_with("Windows' C: cannot be shrunk now: Windows is hibernated or was shut down with Fast Startup on"), "{why}");
        // its steps once: the reason gives the Fast Startup ones, making room in Windows the rest
        let panel = refused_hint(&why, 30 * GB, 5 * GB);
        assert_eq!(panel.matches("turn off Fast Startup").count(), 1, "{panel}");
        assert!(panel.contains(". Or make room in Windows yourself. The largest free space on this disk is 5 GB"), "{panel}");
        assert!(
            panel.ends_with(
                "After those steps, open Disk Management, right-click C:, choose Shrink Volume and enter at least \
                 30720 MB. Start from this USB stick again afterwards."
            ),
            "{panel}"
        );
        let dirty = format!("Windows' C: cannot be shrunk now: {}", Refusal::Dirty.words());
        assert_eq!(refused_hint(&dirty, 30 * GB, 5 * GB), format!("{dirty}. {}", make_room_hint(30 * GB, 5 * GB)));
        // too full to give 30 GB: 460 GB used, 20 GB kept free (a tenth would be 51 GB: 460 is nine tenths of 511)
        let full = Ntfs { used: 460 * GB as i128, min: 450 * GB as i128, ..fine.clone() };
        let Beside::TooSmall { refused: Some(why), .. } = beside(disk, &read(full), 30 * GB, None, Loader::Grub) else { panic!() };
        assert_eq!(why, "Windows' C: has no room to give: Windows uses 460 GB of it and keeps 20 GB or a tenth of it free");
        let tight = Ntfs { used: 440 * GB as i128, min: 430 * GB as i128, ..fine.clone() };
        let Beside::TooSmall { refused: Some(why), .. } = beside(disk, &read(tight), 30 * GB, None, Loader::Grub) else { panic!() };
        assert_eq!(why, "Windows' C: can give at most 9 GB: Windows uses 440 GB of it and keeps 20 GB or a tenth of it free");
        // BitLocker: nothing to read, the steps in Windows instead
        let mut bitlocker = read(fine.clone());
        bitlocker[1].fstype = "BitLocker".into();
        assert!(matches!(beside(disk, &bitlocker, 30 * GB, None, Loader::Grub), Beside::TooSmall { refused: None, .. }));
        // enough free space: nothing shrunk
        let mut roomy = read(fine);
        roomy[1].size = 400 * GB;
        roomy[2].start = c_start + 400 * GB;
        assert!(matches!(beside(disk, &roomy, 30 * GB, None, Loader::Grub), Beside::Fits { .. }));
        assert_eq!(
            shrink_line("Labyrinth OS", 925 * GB, 600 * GB, 325 * GB),
            "Windows' C: shrinks from 925 GB to 600 GB, Labyrinth OS goes into the 325 GB made; Windows checks its disk at its \
             next start"
        );
    }

    #[test]
    fn beside_windows_with_its_efi_partition_kept() {
        let (size, parts) = windows_disk();
        let mut m = Manual::default();
        let Seg::Free { start, size: free } = m.segments(size, &parts)[2].clone() else { panic!() };
        assert!(m.problem(size, &parts, "gpt").unwrap().contains("/"));
        m.create.push(NewPart { id: "p1".into(), start, size: free });
        m.set_use("new:p1", Some(Use { mount: "/".into(), format: Some("btrfs".into()) }));
        assert!(m.problem(size, &parts, "gpt").unwrap().contains("EFI"));
        m.set_use("/dev/vda1", Some(Use { mount: "/boot/efi".into(), format: None }));
        assert_eq!(m.problem(size, &parts, "gpt"), None);
        let plan = m.plan(&parts);
        assert_eq!(plan["create"][0]["kind"], "linux");
        assert_eq!(plan["use"].as_array().unwrap().len(), 2);
        assert!(m.describe(size, &parts).iter().any(|l| l.contains("/dev/vda1 as /boot/efi, kept as it is")));
    }

    /// Installing beside Windows (YGG-66): Windows as the live user sees it, the largest free space when it is big enough, and
    /// the words for each case.
    #[test]
    fn beside_windows_takes_the_largest_free_space_when_it_is_enough() {
        let (size, parts) = windows_disk();
        assert!(holds_windows(&parts, "gpt"));
        assert!(!holds_windows(&parts, "dos"), "no GRUB to start it from: an MBR disk");
        assert!(!holds_windows(&parts[1..], "gpt"), "no EFI partition");
        assert!(!holds_windows(&parts[..1], "gpt"), "only the EFI partition");
        let mut recovery = parts.clone();
        recovery[1].size = 700 * MIB;
        assert!(!holds_windows(&recovery, "gpt"), "only a small unnamed NTFS partition: Windows' recovery partition");
        let mut bitlocker = parts.clone();
        bitlocker[1].fstype = "BitLocker".into();
        assert!(holds_windows(&bitlocker, "gpt"));
        // the free space after Windows (500 GB disk, 300 MiB + 299 GB used)
        let Beside::Fits { manual, size: free, after } = beside(size, &parts, 30 << 30, None, Loader::Grub) else { panic!() };
        let start = (MIB + 300 * MIB + 299 * GB).div_ceil(MIB) * MIB;
        assert_eq!((free, after), ((size - MIB) / MIB * MIB - start, true));
        assert_eq!(manual.create, [NewPart { id: "1".into(), start, size: free }]);
        assert_eq!(manual.problem(size, &parts, "gpt"), None);
        assert_eq!(
            beside_line("Labyrinth OS", 120 << 30, true),
            "Labyrinth OS goes into the 120 GB of free space after Windows; Windows and its files are kept"
        );
        assert!(beside_line("Labyrinth OS", 120 << 30, false).contains("free space before Windows"));
        // not enough: what is needed and what there is, the OS's minimum or what / needs, whichever is more
        let Beside::TooSmall { largest, needs, refused: None } = beside(size, &parts, free + MIB, None, Loader::Grub) else { panic!() };
        assert_eq!((largest, needs), (free, free + MIB));
        let Beside::TooSmall { needs, .. } = beside(315 * GB, &parts, 10 << 30, None, Loader::Grub) else { panic!() };
        assert_eq!(needs, 20 << 30, "/ needs 20 GB whatever the OS says");
        assert_eq!(too_small_line(30 << 30), "Installing beside Windows needs 30 GB of free space: make room in Windows first");
        // no free space at all
        let Beside::TooSmall { largest: 0, needs, .. } = beside(300 * MIB + 299 * GB + 2 * MIB, &parts, 30 << 30, None, Loader::Grub)
        else {
            panic!()
        };
        let hint = make_room_hint(needs, 0);
        assert!(
            hint.starts_with(
                "Make room in Windows first. This disk has no free space, and installing beside Windows needs 30 GB in one piece."
            ),
            "{hint}"
        );
        assert!(hint.contains("enter at least 30720 MB"), "{hint}");
        assert!(make_room_hint(40 << 30, 3 << 30)
            .contains("The largest free space on this disk is 3 GB, and installing beside Windows needs 40 GB"));
    }

    #[test]
    fn a_mount_point_belongs_to_one_partition() {
        let mut m = Manual::default();
        m.set_use("a", Some(Use { mount: "/".into(), format: Some("btrfs".into()) }));
        m.set_use("b", Some(Use { mount: "/".into(), format: Some("ext4".into()) }));
        assert_eq!(m.uses.len(), 1);
        assert_eq!(m.uses[0].0, "b");
        m.set_use("c", Some(Use { mount: "swap".into(), format: Some("swap".into()) }));
        m.set_use("d", Some(Use { mount: "swap".into(), format: Some("swap".into()) }));
        assert_eq!(m.uses.len(), 3, "swap may be on several");
    }

    #[test]
    fn small_roots_and_missing_tables_are_caught() {
        let (size, parts) = windows_disk();
        let mut m = Manual::default();
        let Seg::Free { start, .. } = m.segments(size, &parts)[2].clone() else { panic!() };
        m.create.push(NewPart { id: "p1".into(), start, size: 10 * GB });
        m.set_use("new:p1", Some(Use { mount: "/".into(), format: Some("btrfs".into()) }));
        assert!(m.problem(size, &parts, "gpt").unwrap().contains("at least"));
        assert!(Manual::default().problem(size, &[], "").unwrap().contains("partition table"));
    }

    /// YGG-267: Windows' own 100 MB EFI partition kept as it is: refused only when the install program read too little free
    /// space on it; unread (the live user cannot read disks) it is left to the install's step 1. Formatted, its size counts.
    #[test]
    fn a_small_efi_partition_kept_by_its_free_space() {
        let (size, mut parts) = windows_disk();
        parts[0].size = 100 * MIB;
        parts[1].start = 101 * MIB;
        let mut m = Manual::default();
        let Seg::Free { start, size: free } = m.segments(size, &parts)[2].clone() else { panic!() };
        m.create.push(NewPart { id: "p1".into(), start, size: free });
        m.set_use("new:p1", Some(Use { mount: "/".into(), format: Some("btrfs".into()) }));
        m.set_use("/dev/vda1", Some(Use { mount: "/boot/efi".into(), format: None }));
        for (free, problem) in [
            (None, None),
            (Some(66 * MIB), None),
            (
                Some(17 * MIB),
                Some(
                    "The EFI partition /dev/vda1 has 17 MB free; installing beside what is on it needs 18 MB free (2 MB for the boot \
                     menu, and 16 MB left for the system already there to update its own start-up files)",
                ),
            ),
        ] {
            parts[0].fs_free = free;
            assert_eq!(m.problem(size, &parts, "gpt").as_deref(), problem, "{free:?}");
        }
        parts[0].fs_free = Some(66 * MIB);
        assert!(kept_esp_note(&parts[0], Loader::Grub).ends_with("It has 66 MB free; 18 MB is needed."));
        parts[0].fs_free = None;
        assert!(kept_esp_note(&parts[0], Loader::Grub).contains("checked as the install starts"));
        m.set_use("/dev/vda1", Some(Use { mount: "/boot/efi".into(), format: Some("vfat".into()) }));
        assert_eq!(m.problem(size, &parts, "gpt").as_deref(), Some("An EFI partition formatted for the install needs at least 260 MB"));
    }

    /// YGG-314: Windows shrunk among the partitions: never below what it needs, never over a partition made in the room it gave; its
    /// undoing, and that of a deletion, takes the new partitions with it that lay there.
    #[test]
    fn a_shrink_by_hand_keeps_its_limits_and_its_undoing_leaves_no_overlap() {
        let (size, mut parts) = windows_disk();
        let read = |used: u64| install_system::ntfs::Ntfs { used: (used * GB).into(), min: 0, windows: true, refused: None };
        parts[1].ntfs = Some(read(100));
        let c = parts[1].clone();
        let smallest = |c: &Part| c.ntfs.as_ref().unwrap().smallest() as u64;
        let mut m = Manual::new(Loader::Grub);
        assert_eq!(m.shrink_range(&c, smallest(&c)), Some(120..=298));
        m.shrink_to(&c, 200);
        let (_, to) = m.shrunk(&parts).expect("shrunk");
        assert_eq!((to, (c.start + to) % MIB), (200 * GB, 0));
        let free = |m: &Manual| {
            let segs = m.segments(size, &parts);
            segs.iter().filter(|s| matches!(s, Seg::Free { .. })).map(|s| (s.start(), s.size() / GB)).collect::<Vec<_>>()
        };
        assert_eq!(free(&m), [(c.start + to, 299)]);
        assert_eq!(m.plan(&parts)["shrink"], serde_json::json!({"part": "/dev/vda2", "size": to}));
        // a partition in the room made is the limit now
        let made = |id: &str, start: u64| NewPart { id: id.into(), start, size: 40 * GB };
        m.create = vec![made("p1", c.start + 210 * GB), made("p2", c.start + 300 * GB)];
        m.set_use("new:p1", Some(Use { mount: "/".into(), format: Some("btrfs".into()) }));
        m.set_use("new:p2", Some(Use { mount: "/home".into(), format: Some("btrfs".into()) }));
        assert_eq!(m.shrink_range(&c, smallest(&c)), Some(120..=210));
        // undone: that one goes, the one in the space that was free before stays
        m.shrink = None;
        m.drop_covered(&parts);
        assert_eq!(m.create, [made("p2", c.start + 300 * GB)]);
        assert!(m.use_of("new:p1").is_none() && m.use_of("new:p2").is_some());
        // a deletion undone does the same
        m.delete = vec![2];
        m.create.push(made("p3", c.start));
        m.delete.clear();
        m.drop_covered(&parts);
        assert_eq!(m.create.len(), 1);
        // the disk read again: Windows is that small already, uses more, or was hibernated
        m.shrink_to(&c, 200);
        let mut now = parts.clone();
        now[1].size = 200 * GB;
        assert!(m.shrunk(&now).is_none() && m.plan(&now).get("shrink").is_none());
        for (n, why) in [
            (read(190), "it uses more than before"),
            (install_system::ntfs::Ntfs { refused: Some("it is hibernated".into()), ..read(100) }, "it is hibernated"),
        ] {
            now = parts.clone();
            now[1].ntfs = Some(n);
            assert_eq!(m.problem(size, &now, "gpt"), Some(format!("Windows' C: cannot be shrunk now: {why}")));
        }
        // full: nothing to give
        assert_eq!(m.shrink_range(&c, 299 * GB), None);
    }

    /// The partitions to screen readers (YGG-269): a list "Partitions" whose items are named after the device (or "New
    /// partition", "Free space") and size, what is on each and its use the description, the one chosen selected; the "Use as"
    /// and file system drop-downs are combo boxes by name, and a new partition's size field is named after its label.
    #[test]
    fn the_partitions_are_a_list_and_the_drop_downs_are_named() {
        use crate::readers::tests::{name, named, tree};
        use egui::accesskit::Role;
        let (size, parts) = windows_disk();
        let pal = yggdrasil_ui::theme::palette(true);
        let end = parts.iter().map(|p| p.start + p.size).max().unwrap();
        let mut m = Manual::beside(&parts, end, size - end - MIB, Loader::Grub);
        let nodes = tree(|u| ui(u, &pal, &mut m, (size, &parts, "gpt"), None));
        let list = nodes.iter().find(|(_, n)| n.role() == Role::ListBox).expect("a list");
        assert_eq!(list.1.label(), Some("Partitions"));
        let items: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ListBoxOption)
            .map(|(_, n)| (n.label().unwrap_or_default(), n.description().unwrap_or_default(), n.is_selected() == Some(true)))
            .collect();
        assert_eq!(
            items,
            [
                ("/dev/vda1, 300 MB", "EFI system partition (FAT32), as /boot/efi, kept", false),
                ("/dev/vda2, 299 GB", "NTFS", false),
                ("New partition, 201 GB", "made when installing, as /, formatted", true),
            ]
        );
        // the bar over the list is a picture, its pieces in words
        let pictures = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)]| {
            let found = nodes.iter().filter(|(_, n)| n.role() == Role::Image);
            found.map(|(_, n)| [n.label(), n.description()].map(|t| t.unwrap_or_default().to_string())).collect::<Vec<_>>()
        };
        let before = "/dev/vda1, EFI system partition (FAT32), 300 MB; /dev/vda2, NTFS, 299 GB";
        assert_eq!(pictures(&nodes), [["The disk from start to end".to_string(), format!("{before}; new partition, 201 GB")]]);
        let s = |t: &str| Some(t.to_string());
        assert_eq!(named(&nodes, &[Role::ComboBox]), [(Role::ComboBox, s("Use as")), (Role::ComboBox, s("File system"))]);
        // free space chosen: the size field is named after its label
        m.create.clear();
        m.selected = m.segments(size, &parts).last().map(Seg::key);
        let nodes = tree(|u| ui(u, &pal, &mut m, (size, &parts, "gpt"), None));
        assert_eq!(pictures(&nodes)[0][1], format!("{before}; free space, 201 GB"));
        let sized = nodes.iter().find(|(_, n)| n.role() == Role::SpinButton).map(|(_, n)| name(&nodes, n));
        assert_eq!(sized, Some(s("Size")));
    }

    /// What the partitions still miss is right under their list, in amber, and the list's description (YGG-279); nothing once
    /// they are complete.
    #[test]
    fn what_the_partitions_miss_is_under_their_list() {
        use crate::readers::tests::tree;
        use egui::accesskit::Role;
        let (size, parts) = windows_disk();
        let pal = yggdrasil_ui::theme::palette(true);
        let mut m = Manual::new(Loader::Grub);
        let said = |m: &mut Manual| {
            let nodes = tree(|u| ui(u, &pal, m, (size, &parts, "gpt"), None));
            let list = nodes.iter().find(|(_, n)| n.role() == Role::ListBox).expect("a list");
            let after = nodes.iter().skip_while(|(_, n)| n.role() != Role::ListBoxOption);
            let after = after.skip_while(|(_, n)| n.role() == Role::ListBoxOption).find(|(_, n)| n.role() == Role::Label);
            (list.1.description().map(str::to_string), after.and_then(|(_, n)| n.value()).map(str::to_string))
        };
        let root = Some("Choose a partition for /, the system".to_string());
        assert_eq!(said(&mut m), (root.clone(), root));
        m.set_use("/dev/vda2", Some(Use { mount: "/".into(), format: Some("btrfs".into()) }));
        let efi = Some("Choose the EFI partition for /boot/efi".to_string());
        assert_eq!(said(&mut m), (efi.clone(), efi));
        m.set_use("/dev/vda1", Some(Use { mount: "/boot/efi".into(), format: None }));
        assert_eq!(m.problem(size, &parts, "gpt"), None);
        let (description, after) = said(&mut m);
        assert_eq!(description, None);
        assert!(after.is_some_and(|t| t.starts_with("Choose a piece of the disk above")), "the next line follows the list");
    }

    /// YGG-443: with systemd-boot the layout beside Windows starts with a 1 GiB boot partition, the free space it needs grows
    /// by as much, /boot is offered (only then) and an existing partition chosen for it is formatted, and the Disk page's
    /// checks follow the install program's.
    #[test]
    fn with_systemd_boot_a_boot_partition() {
        let (size, parts) = windows_disk();
        let sd = Loader::SystemdBoot;
        let offered = |loader| uses_for(loader).map(|(m, _, _)| m).collect::<Vec<_>>();
        assert_eq!(offered(sd), ["", "/", "/home", "/boot/efi", "/boot", "swap", "/var", "/srv"]);
        assert_eq!(offered(Loader::Grub), ["", "/", "/home", "/boot/efi", "swap", "/var", "/srv"]);
        // an existing partition chosen as /boot: its Format box is ticked and cannot be unticked
        let pal = yggdrasil_ui::theme::palette(true);
        let mut m = Manual::new(sd);
        m.set_use("/dev/vda2", Some(Use { mount: BOOT_ROLE.into(), format: None }));
        m.selected = Some("/dev/vda2".into());
        crate::readers::tests::tree(|u| ui(u, &pal, &mut m, (size, &parts, "gpt"), None));
        assert_eq!(m.use_of("/dev/vda2"), Some(&Use { mount: BOOT_ROLE.into(), format: Some("vfat".into()) }));
        let Beside::Fits { manual, size: free, .. } = beside(size, &parts, 30 << 30, None, sd) else { panic!() };
        assert_eq!(manual.loader, sd);
        assert_eq!(manual.create.len(), 2);
        assert_eq!((manual.create[0].size, manual.create[1].start), (GB, manual.create[0].start + GB));
        assert_eq!(manual.create[0].size + manual.create[1].size, free, "together the free space taken");
        let plan = manual.plan(&parts);
        assert_eq!(plan["create"][0]["kind"], "xbootldr");
        assert_eq!(plan["create"][1]["kind"], "linux");
        assert_eq!(manual.problem(size, &parts, "gpt"), None);
        // the free space needed: what Grub needs and the boot partition
        let Beside::TooSmall { needs: grub, .. } = beside(size, &parts, free + MIB, None, Loader::Grub) else { panic!() };
        let Beside::TooSmall { needs, .. } = beside(size, &parts, free + MIB, None, sd) else { panic!() };
        assert_eq!(needs, grub + GB);
        // by hand: a kept EFI partition needs a boot partition, which is made new and at least 1 GiB
        let mut m = manual.clone();
        m.set_use("new:1", None);
        assert_eq!(
            m.problem(size, &parts, "gpt").as_deref(),
            Some("An EFI partition kept as it is needs a boot partition (/boot) beside it, for the start-up files")
        );
        m.set_use("new:1", Some(Use { mount: "/boot".into(), format: None }));
        assert_eq!(m.problem(size, &parts, "gpt").as_deref(), Some("The boot partition (/boot) has to be formatted"));
        let mut small = manual.clone();
        small.create[0].size = GB - MIB;
        assert_eq!(small.problem(size, &parts, "gpt").as_deref(), Some("The boot partition (/boot) needs at least 1 GB"));
        // the EFI partition formatted and holding /boot: 1 GiB at least (Windows' is 300 MB)
        let mut esp = manual.clone();
        esp.set_use("new:1", None);
        esp.set_use(&parts[0].path, Some(Use { mount: "/boot/efi".into(), format: Some("vfat".into()) }));
        assert_eq!(esp.problem(size, &parts, "gpt").as_deref(), Some("An EFI partition that also holds /boot needs at least 1 GB"));
        // with GRUB none of it
        let mut grub = esp.clone();
        grub.loader = Loader::Grub;
        assert_eq!(grub.problem(size, &parts, "gpt"), None);
        assert!(kept_esp_note(&parts[0], sd).contains("a boot partition (/boot, at least 1 GB)"));
        assert!(!kept_esp_note(&parts[0], Loader::Grub).contains("/boot"));
    }
}
