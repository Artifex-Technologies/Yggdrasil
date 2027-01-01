//! The disks it could install onto (--disks, and the check before an install), from lsblk as the script read it: values kept
//! as lsblk gave them where the script passed them on, and the script's exceptions (a Crash) where lsblk's JSON is not what it
//! expected.

use crate::conf::GIB;
use crate::install::Ctx;
use crate::plan::MIB;
use crate::py::{Fail, R};
use crate::pyjson::{dict, int, loads, s, Int, Py, CLAMP, OTHER_NESTING};

/// The EFI system partition's GPT type (and its MBR type), as lsblk gives them.
const ESP_TYPES: [&str; 2] = ["c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "0xef"];
/// The type of a partition with a vendor's or Windows' recovery system: Windows' on GPT, and the hidden NTFS of MBR.
const RECOVERY_TYPES: [&str; 2] = ["de94bba4-06d1-4d40-a16a-bfd50179d6ac", "0x27"];
/// A boot partition's GPT type (XBOOTLDR, the Discoverable Partitions Specification's "Extended Boot Loader Partition"): a
/// /boot beside the EFI partition, which systemd-boot and bootctl find by this type (systemd_boot.rs).
pub const XBOOTLDR: &str = "BC13C2FF-59E6-4262-A352-B275FD6F7172";

/// Whether `t`, a partition's type as lsblk gives it, is that of an EFI system partition.
pub fn is_esp(t: &str) -> bool {
    ESP_TYPES.contains(&t.to_lowercase().as_str())
}

/// A partition as the installer is told of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub path: Py,
    pub number: Int,
    pub start: Int,
    pub size: Int,
    pub fstype: Py,
    pub label: Py,
    pub efi: bool,
    /// Whether its type is that of a recovery partition; None when lsblk gives no type.
    pub recovery: Option<bool>,
    pub mounted: bool,
    /// The free bytes on its FAT file system (an EFI partition kept as it is needs room: esp.rs); None for another file
    /// system, or when it cannot be read (`--disks` runs as the live user, who cannot read disks).
    pub fs_free: Option<i128>,
    /// What an NTFS partition says about being shrunk (ntfs.rs), read as root by `--probe` and by step 1 before a shrink;
    /// None for another file system, and in `--disks` (the live user cannot read disks).
    pub ntfs: Option<crate::ntfs::Ntfs>,
    /// Whether Windows' boot manager is on an EFI partition (beside.rs), read as root by `--probe`; None for another partition,
    /// when it cannot be read, and in `--disks`.
    pub windows_boot: Option<bool>,
    /// Where an MBR table's extended partition really ends, in bytes (lsblk lists it as one of 1 KiB), read as root by `--probe`; None for
    /// another partition, and in `--disks`.
    pub extended_end: Option<i128>,
}

/// A disk it could install onto.
#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    pub path: Py,
    pub size: Int,
    pub model: String,
    pub removable: bool,
    pub transport: Py,
    pub big_enough: bool,
    /// The size of its logical sectors in bytes.
    pub sector: i128,
    pub table: Py,
    /// The file system (or LUKS, LVM, RAID) that lies on the disk itself, without a partition table, and its label; both empty otherwise.
    pub fstype: Py,
    pub label: Py,
    /// Which disk it is and what is on it, in one word (`seen`): a plan that names it is refused when the disk under that name is another.
    pub seen: String,
    pub partitions: Vec<Part>,
    pub free: Vec<(i128, i128)>,
    /// Read by the install's step 1 where new partitions go onto an MBR table (`Ctx::mbr`).
    pub mbr: Option<Mbr>,
    /// Where the first partition of a GPT table can begin, in bytes; read by step 1 where new partitions go onto it.
    pub first_usable: Option<i128>,
}

/// What a disk is known by between the window's list and the install, which may lie minutes apart: another one can take its name, or its
/// partitions can change. The kernel numbers the disks as they come (DISK-SEQ), so no two have one number until the next start, and the
/// live user reads the same as root, which is not sure of a serial number. Only compared with another run's: a short sum will do (FNV-1a).
fn seen(about: &[&dyn std::fmt::Debug], parts: &[Part]) -> String {
    let mut all = format!("{about:?}");
    for q in parts {
        all += &format!("{:?}", (&q.path, q.number.value, q.start.value, q.size.value, &q.fstype, &q.label, q.efi));
    }
    let sum = all.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |sum, b| (sum ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    format!("{sum:016x}")
}

impl Disk {
    /// The disk as json.dumps writes it for the window.
    pub fn to_py(&self) -> Py {
        dict(vec![
            ("path", self.path.clone()),
            ("size", Py::Int(self.size.clone())),
            ("model", s(&self.model)),
            ("removable", Py::Bool(self.removable)),
            ("transport", self.transport.clone()),
            ("big_enough", Py::Bool(self.big_enough)),
            ("sector", int(self.sector)),
            ("table", self.table.clone()),
            ("fstype", self.fstype.clone()),
            ("label", self.label.clone()),
            ("seen", s(&self.seen)),
            (
                "partitions",
                Py::List(
                    self.partitions
                        .iter()
                        .map(|q| {
                            dict(vec![
                                ("path", q.path.clone()),
                                ("number", Py::Int(q.number.clone())),
                                ("start", Py::Int(q.start.clone())),
                                ("size", Py::Int(q.size.clone())),
                                ("fstype", q.fstype.clone()),
                                ("label", q.label.clone()),
                                ("efi", Py::Bool(q.efi)),
                                ("recovery", q.recovery.map_or(Py::None, Py::Bool)),
                                ("mounted", Py::Bool(q.mounted)),
                                ("fs_free", q.fs_free.map_or(Py::None, int)),
                                ("ntfs", q.ntfs.as_ref().map_or(Py::None, crate::ntfs::Ntfs::to_py)),
                                ("windows_boot", q.windows_boot.map_or(Py::None, Py::Bool)),
                                ("extended_end", q.extended_end.map_or(Py::None, int)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("free", Py::List(self.free.iter().map(|(a, b)| dict(vec![("start", int(*a)), ("size", int(*b))])).collect())),
        ])
    }
}

/// A disk's partition table, what lies on it without one (file system, label), partitions and free space.
type Layout = (Py, (Py, Py), Vec<Part>, Vec<(i128, i128)>);

fn crash<T>(m: String) -> R<T> {
    Err(Fail::Crash(m))
}

/// d.get(key) on a value json.loads made: an AttributeError unless it is an object.
pub fn get<'a>(v: &'a Py, key: &str) -> R<Option<&'a Py>> {
    match v {
        Py::Dict(d) => Ok(d.get(key)),
        _ => crash(format!("'{}' object has no attribute 'get'", v.type_name())),
    }
}

/// d.get(key, None) or default (Python's `d.get(key) or x`): the value if it is true, else the default.
fn get_or<'a>(v: &'a Py, key: &str, default: &'a Py) -> R<&'a Py> {
    Ok(get(v, key)?.filter(|x| x.truthy()).unwrap_or(default))
}

/// d[key]: a KeyError unless it is there.
pub fn index<'a>(v: &'a Py, key: &str) -> R<&'a Py> {
    match v {
        Py::Dict(d) => d.get(key).map_or_else(|| crash(pycompat::repr(key)), Ok),
        Py::List(_) => crash("list indices must be integers or slices, not str".into()),
        Py::Str(_) => crash("string indices must be integers, not 'str'".into()),
        _ => crash(format!("'{}' object is not subscriptable", v.type_name())),
    }
}

/// for x in v: a TypeError unless it can be iterated (text gives its characters, an object its keys).
pub fn iterate(v: &Py) -> R<Vec<Py>> {
    match v {
        Py::List(l) => Ok(l.clone()),
        Py::Str(t) => Ok(t.chars().map(|c| Py::Str(c.to_string())).collect()),
        Py::Dict(d) => Ok(d.iter().map(|(k, _)| s(k)).collect()),
        _ => crash(format!("'{}' object is not iterable", v.type_name())),
    }
}

/// int(v)
pub fn to_int(v: &Py) -> R<Int> {
    match v {
        Py::Int(i) => Ok(i.clone()),
        Py::Bool(b) => Ok(Int::new(*b as i128)),
        Py::Float(f) if f.is_nan() => crash("cannot convert float NaN to integer".into()),
        Py::Float(f) if f.is_infinite() => crash("cannot convert float infinity to integer".into()),
        Py::Float(f) => {
            let t = f.trunc();
            Ok(if t.abs() < 1e30 {
                Int::new(t as i128)
            } else {
                Int { text: format!("{t:.0}"), value: if t > 0.0 { CLAMP } else { -CLAMP } }
            })
        }
        Py::Str(t) => match pycompat::int(t) {
            Some(n) => Ok(Int::new(n)),
            None => crash(format!("invalid literal for int() with base 10: {}", pycompat::repr(t))),
        },
        _ => crash(format!("int() argument must be a string, a bytes-like object or a real number, not '{}'", v.type_name())),
    }
}

/// An argument for a program: text (subprocess refused anything else).
pub fn arg(v: &Py) -> R<String> {
    match v {
        Py::Str(t) => Ok(t.clone()),
        _ => crash(format!("expected str, bytes or os.PathLike object, not {}", v.type_name())),
    }
}

/// x.strip() of a value that should be text.
fn strip_text(v: &Py) -> R<String> {
    match v {
        Py::Str(t) => Ok(pycompat::strip(t).to_string()),
        _ => crash(format!("'{}' object has no attribute 'strip'", v.type_name())),
    }
}

/// The gaps between partitions (start, size in bytes), each starting on a MiB; slivers under 16 MiB (alignment) are not offered.
pub fn free_space(used: &[(i128, i128)], first: i128, last: i128) -> Vec<(i128, i128)> {
    let mut gaps = vec![];
    let mut at = first;
    let mut sorted = used.to_vec();
    sorted.sort();
    sorted.push((last, 0));
    for (start, size) in sorted {
        let a = -((-at.max(first)).div_euclid(MIB)) * MIB;
        let b = start.min(last);
        if b - a >= 16 * MIB {
            gaps.push((a, (b - a).div_euclid(MIB) * MIB));
        }
        at = at.max(start + size);
    }
    gaps
}

/// archisosearchuuid= from a kernel command line: the medium's UUID (an ISO's is its build time, 2026-11-26-10-00-00-00).
pub fn search_uuid(cmdline: &str) -> Option<&str> {
    cmdline
        .split_whitespace()
        .find_map(|w| w.strip_prefix("archisosearchuuid="))
        .filter(|u| !u.is_empty() && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// Partition n of a disk: /dev/sda2, /dev/nvme0n1p2, /dev/vda2.
pub fn part(disk: &str, n: u32) -> String {
    if disk.chars().last().is_some_and(|c| c.is_ascii_digit()) {
        format!("{disk}p{n}")
    } else {
        format!("{disk}{n}")
    }
}

/// The number at the end of a partition's name, as it is written there ("2" of /dev/sda2; none of a name without one).
pub fn number_of(dev: &str) -> &str {
    &dev[dev.trim_end_matches(|c: char| c.is_ascii_digit()).len()..]
}

/// Which of `disks` the partition `dev` is on, by its name (/dev/nvme0n1p2 is on /dev/nvme0n1).
pub fn disk_of<'a>(dev: &str, disks: &[&'a str]) -> Option<&'a str> {
    let n = number_of(dev).parse().ok()?;
    disks.iter().copied().find(|d| part(d, n) == dev)
}

/// What an old (MBR) partition table's limits depend on: the size of the disk's sectors, and where the extended partition that is kept ends
/// (in bytes; lsblk lists it as one of 1 KiB, so only root knows it, from sfdisk; None: not known, or there is none).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mbr {
    pub sector: i128,
    pub extended_end: Option<i128>,
}

/// Whether partition N of SIZE bytes is the extended partition of an MBR table: the kernel gives it two sectors at the most. (A GPT disk can
/// have a BIOS boot partition of a little under 1 MiB.)
pub fn is_extended(n: i128, size: i128) -> bool {
    n < 5 && size <= 4096
}

/// Why a disk with a partition table of the kind `table` (as lsblk names it) cannot be changed, or start a system (`boot`), or None. sfdisk
/// changes GPT and MBR tables; an Apple partition map, say, it does not know.
pub fn table_problem(table: &str, changes: bool, boot: bool) -> Option<String> {
    ((changes || boot) && !["", "gpt", "dos"].contains(&table)).then(|| {
        let does = if changes { "the installer can't change" } else { "your computer can't start from" };
        format!("it has a type of partition table that {does} ({table}). Create a new partition table")
    })
}

/// A size in a refusal: whole GB, and MB below ten of them.
fn about(bytes: i128) -> String {
    if bytes < 10 * GIB {
        format!("{} MB", bytes / MIB)
    } else {
        format!("{} GB", bytes / GIB)
    }
}

/// What an old (MBR) partition table does not allow of a layout by hand (YGG-310), or None. `parts`: the number, start and size of each
/// partition there is, `deleted` the numbers that go, `new` where each new partition starts and ends, `boot` whether systemd-boot is to
/// find its EFI partition or /boot there (bootctl takes them on GPT only), `real` what is known of the disk (where the extended partition
/// ends may not be: what depends on it is let through then, and step 1, as root, asks again).
///
/// From 5 on the numbers are the logical partitions' order: when one goes, those after it move up, and a partition chosen by its name would
/// be another. All of them lie in the extended partition; before each is a small table of its own, for which sfdisk keeps 1 MiB, also where
/// that reaches in front of the extended partition (the first logical one of Windows XP's time is 63 sectors into it).
pub fn mbr_problem(parts: &[(i128, i128, i128)], deleted: &[i128], new: &[(i128, i128)], boot: bool, real: Option<Mbr>) -> Option<String> {
    const OLD: &str = "it has an old (MBR) partition table";
    if boot {
        return Some(format!(
            "{OLD}, where systemd-boot can't be installed. Put the EFI partition (and /boot) on a disk with a GPT table, or create a \
             new partition table"
        ));
    }
    let kept: Vec<_> = parts.iter().copied().filter(|(n, ..)| !deleted.contains(n)).collect();
    let extended_goes = parts.iter().any(|(n, _, size)| is_extended(*n, *size) && deleted.contains(n));
    let moves = |n: i128| extended_goes || deleted.iter().any(|d| (5..n).contains(d));
    if kept.iter().any(|(n, ..)| *n >= 5 && moves(*n)) {
        return Some(format!(
            "{OLD}, where deleting this partition would remove or renumber others you're keeping. Delete all of its logical partitions, \
             or create a new partition table"
        ));
    }
    let extended = kept.iter().find(|(n, _, size)| is_extended(*n, *size)).map(|(_, start, _)| *start);
    let extended_end = real.and_then(|r| r.extended_end);
    let mut primary = kept.iter().filter(|(n, ..)| *n < 5).count();
    let mut logical: Vec<(i128, i128)> = kept.iter().filter(|(n, ..)| *n >= 5).map(|(_, start, size)| (*start, start + size)).collect();
    let mut room = extended.is_some() || logical.is_empty();
    for &(start, end) in new {
        // a partition's start and size are numbers of 32 bits, in sectors
        if let Some(limit) = real.map(|r| (1 << 32) * r.sector).filter(|limit| end >= *limit) {
            let reaches = format!("{OLD}, which only covers the first {} of the disk", about(limit));
            return Some(match limit - MIB - start {
                fits if fits >= 16 * MIB => format!("{reaches}. Make the new partition no larger than {}", about(fits)),
                _ => format!("{reaches}. To use the space after that, create a new partition table"),
            });
        }
        room &= logical.iter().all(|(s, _)| start >= *s || end + MIB <= *s);
        match extended {
            Some(first) if start >= first && extended_end.is_none_or(|last| start < last) => {
                room &= start >= first + MIB && logical.iter().all(|(s, e)| start < *s || start >= e + MIB);
                if let Some(last) = extended_end.filter(|last| room && end > *last) {
                    return Some(format!(
                        "{OLD}, and its extended partition ends {} after the start of a new partition. Make the new partition no larger \
                         than that (you can create another one in the space after it)",
                        about(last - start)
                    ));
                }
                logical.push((start, end));
            }
            _ => primary += 1,
        }
    }
    (!new.is_empty() && (primary > 4 || !room))
        .then(|| format!("{OLD}, which can't hold these new partitions. Use the existing partitions, or create a new partition table"))
}

/// Why the existing partition `dev` cannot be used at all, or None: an extended partition only holds others.
pub fn extended_problem(dev: &str, n: i128, size: i128) -> Option<String> {
    is_extended(n, size).then(|| format!("{dev} is an extended partition, which only contains other partitions. Choose another partition"))
}

/// Why a partition of `size` bytes cannot be formatted as `format` for `mount`, or None: mkfs.xfs makes none below 300 MiB, mkfs.btrfs none
/// below 109, and an encrypted partition's first 16 MiB are its header (cryptsetup's own size of it).
pub fn small_problem(mount: &str, format: &str, size: i128, encrypted: bool) -> Option<String> {
    let least = match format {
        "xfs" => 300,
        "btrfs" => 109,
        _ => 1,
    } + if encrypted { 16 } else { 0 };
    (size < least * MIB).then(|| {
        let what = if encrypted { "encrypted and formatted" } else { "formatted" };
        format!("the partition for {mount} is too small to be {what} as {format}. It needs at least {least} MB")
    })
}

/// Why the existing partition `dev`, which holds `fstype`, cannot be used as `mount` without formatting it, or None. (The EFI partition
/// has rules of its own: esp.rs.)
pub fn kept_problem(dev: &str, fstype: &str, mount: &str) -> Option<String> {
    let otherwise = "Format it, or choose another partition";
    if mount == "swap" {
        return (fstype != "swap").then(|| format!("{dev} isn't a swap partition. {otherwise}"));
    }
    // (no advice to format it: its files would be gone)
    if fstype == "crypto_LUKS" {
        return Some(format!("{dev} is encrypted. Enter its password to keep it as {mount}"));
    }
    if fstype.is_empty() {
        return Some(format!("{dev} doesn't have a file system to keep. Format it"));
    }
    // what the new system's kernel mounts and what takes the owners of the files that the install puts there (FAT and exFAT refuse them)
    let linux = ["btrfs", "ext2", "ext3", "ext4", "xfs", "f2fs", "jfs"].contains(&fstype);
    if !linux && fstype != "ntfs" {
        return Some(format!("{dev} has a file system that can't be used as {mount} ({fstype}). {otherwise}"));
    }
    // an account's files need an owner and permissions, which Windows' file systems do not keep
    (["/home", "/var"].contains(&mount) && !linux)
        .then(|| format!("{dev} has {fstype}, but {mount} needs a Linux file system. {otherwise}"))
}

impl Ctx<'_> {
    /// The disk the live system runs from (never offered).
    pub fn live_disk(&mut self) -> R<Option<String>> {
        let mut src = pycompat::strip(&self.capture(&["findmnt", "-no", "SOURCE", "/run/archiso/bootmnt"], false)?).to_string();
        if src.is_empty() {
            // archiso copied the image into memory at boot (copytoram) and unmounted the stick: the stick is the device with
            // the UUID it was started from, as archiso's own boot hook finds it
            if let Some(uuid) = search_uuid(&std::fs::read_to_string(&self.host.cmdline).unwrap_or_default()) {
                let found = self.capture(&["blkid", "-o", "device", "-t", &format!("UUID={uuid}")], false)?;
                src = found.lines().next().map(|l| l.trim().to_string()).unwrap_or_default();
            }
        }
        if src.is_empty() {
            return Ok(None);
        }
        let parent = pycompat::strip(&self.capture(&["lsblk", "-no", "PKNAME", &src], false)?).to_string();
        Ok(Some(if parent.is_empty() { src } else { format!("/dev/{parent}") }))
    }

    /// Whole disks it could install onto: not the live medium, not read-only, not a loop or zram device.
    pub fn disks(&mut self) -> R<Vec<Disk>> {
        let text = self.capture(&["lsblk", "-J", "-b", "-d", "-o", "NAME,PATH,SIZE,MODEL,TRAN,RO,TYPE,RM,LOG-SEC,DISK-SEQ"], true)?;
        // (json's own words for an empty text; other broken output is described in words of our own)
        let out = loads(&text, OTHER_NESTING).or_else(|_| {
            crash(if text.is_empty() { "Expecting value: line 1 column 1 (char 0)".into() } else { "lsblk's output is not JSON".into() })
        })?;
        let live = self.live_disk()?;
        let mut found = vec![];
        let empty_list = Py::List(vec![]);
        for d in iterate(get(&out, "blockdevices")?.unwrap_or(&empty_list))? {
            if get(&d, "type")?.and_then(Py::as_str) != Some("disk") || get(&d, "ro")?.is_some_and(Py::truthy) {
                continue;
            }
            let path = index(&d, "path")?;
            // d["path"] == live (None when there is no live medium: only a null path is equal to it)
            let is_live = match &live {
                Some(l) => path.as_str() == Some(l.as_str()),
                None => *path == Py::None,
            };
            if is_live {
                continue;
            }
            match index(&d, "name")? {
                Py::Str(n) if ["loop", "zram", "sr"].iter().any(|p| n.starts_with(p)) => continue,
                Py::Str(_) => {}
                other => return crash(format!("'{}' object has no attribute 'startswith'", other.type_name())),
            }
            let zero = int(0);
            let size = to_int(get_or(&d, "size", &zero)?)?;
            let empty = s("");
            let model = strip_text(get_or(&d, "model", &empty)?)?;
            let removable = get(&d, "rm")?.is_some_and(Py::truthy);
            let transport = get_or(&d, "tran", &empty)?.clone();
            let big_enough = size.value >= self.os.min_bytes;
            let sector = get(&d, "log-sec")?.and_then(Py::whole).filter(|n| *n > 0).unwrap_or(512);
            let (table, (fstype, label), partitions, free) = self.disk_layout(path, size.value)?;
            let seen = seen(&[&get(&d, "disk-seq")?, &size.value, &table, &fstype, &label], &partitions);
            found.push(Disk {
                path: path.clone(),
                size,
                model,
                removable,
                transport,
                big_enough,
                sector,
                table,
                fstype,
                label,
                seen,
                partitions,
                free,
                mbr: None,
                first_usable: None,
            });
        }
        Ok(found)
    }

    /// What is on a disk: its partition table (gpt, dos or none), its partitions (with what is on them) and its free space, in
    /// bytes. From lsblk, which needs no root (the installer lists the disks as the live user).
    fn disk_layout(&mut self, disk: &Py, size: i128) -> R<Layout> {
        let d = arg(disk)?;
        // output that is not UTF-8 or not JSON is a ValueError, which the script caught: nothing on the disk then
        let text = match self.capture(
            &["lsblk", "-J", "-b", "-o", "PATH,START,SIZE,FSTYPE,LABEL,PARTLABEL,PARTTYPE,PARTN,PTTYPE,MOUNTPOINTS,TYPE", &d],
            false,
        ) {
            Err(Fail::Crash(m)) if m.starts_with("'utf-8' codec can't decode") => Some(String::new()),
            Err(e) => return Err(e),
            Ok(t) if t.is_empty() => Some("{}".to_string()),
            Ok(t) => Some(t),
        };
        let tree = match text.filter(|t| !t.is_empty()).map(|t| loads(&t, OTHER_NESTING)) {
            Some(Ok(v)) => get(&v, "blockdevices")?.cloned().unwrap_or(Py::List(vec![])),
            _ => Py::List(vec![]),
        };
        let mut flat = vec![];
        fn walk(items: &Py, flat: &mut Vec<Py>) -> R<()> {
            for x in iterate(items)? {
                let children = get(&x, "children")?.filter(|c| c.truthy()).cloned().unwrap_or(Py::List(vec![]));
                flat.push(x);
                walk(&children, flat)?;
            }
            Ok(())
        }
        walk(&tree, &mut flat)?;
        let empty = s("");
        let mut table = empty.clone();
        let mut itself = (empty.clone(), empty.clone());
        for x in &flat {
            if get(x, "path")? == Some(disk) {
                table = get_or(x, "pttype", &empty)?.clone();
                // (an ISO's image has a file system and a table both: its partitions say what is there)
                if !table.truthy() {
                    itself = (get_or(x, "fstype", &empty)?.clone(), get_or(x, "label", &empty)?.clone());
                }
                break;
            }
        }
        let mut parts = vec![];
        let zero = int(0);
        for x in &flat {
            if get(x, "type")?.and_then(Py::as_str) != Some("part") || matches!(get(x, "start")?, None | Some(Py::None)) {
                continue;
            }
            let path = index(x, "path")?.clone();
            let number = to_int(get_or(x, "partn", &zero)?)?;
            let start = Int::new(to_int(index(x, "start")?)?.value * 512);
            let size = to_int(get_or(x, "size", &zero)?)?;
            let fstype = get_or(x, "fstype", &empty)?.clone();
            let label = match get_or(x, "label", &Py::None)? {
                Py::None => get_or(x, "partlabel", &empty)?.clone(),
                l => l.clone(),
            };
            let parttype = get_or(x, "parttype", &empty)?;
            let (efi, recovery) = match parttype {
                Py::Str(t) => (is_esp(t), (!t.is_empty()).then(|| RECOVERY_TYPES.contains(&t.to_lowercase().as_str()))),
                other => return crash(format!("'{}' object has no attribute 'lower'", other.type_name())),
            };
            let mut mounted = false;
            for m in iterate(get_or(x, "mountpoints", &Py::List(vec![]))?)? {
                if m.truthy() {
                    mounted = true;
                    break;
                }
            }
            // the free space where it can be counted, on a FAT (the live user cannot read disks: only root's check has it)
            let fs_free = match (&fstype, &path) {
                (Py::Str(t), Py::Str(p)) if t == "vfat" => self.sys.fat_free(p),
                _ => None,
            };
            parts.push(Part {
                path,
                number,
                start,
                size,
                fstype,
                label,
                efi,
                recovery,
                mounted,
                fs_free,
                ntfs: None,
                windows_boot: None,
                extended_end: None,
            });
        }
        parts.sort_by_key(|q| q.start.value);
        let used: Vec<(i128, i128)> = parts.iter().map(|q| (q.start.value, q.size.value)).collect();
        let free = free_space(&used, MIB, size - MIB);
        Ok((table, itself, parts, free))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two primary partitions, the extended one (3, as lsblk lists it) with logical 5, 6 and 7 in it.
    #[test]
    fn what_an_old_partition_table_does_not_allow() {
        let gib = 1 << 30;
        let at = |n: i128, start: i128| (n, start * gib, gib);
        // (the extended one from 3 to 40 GiB, each logical one with its 1 MiB before it)
        let inside = |n: i128, start: i128| (n, start * gib + MIB, gib);
        let parts = [at(1, 1), at(2, 2), (3, 3 * gib, 1024), inside(5, 3), inside(6, 5), inside(7, 7)];
        for (deleted, ok) in [
            (&[][..], true),
            (&[1, 2], true),
            (&[7], true),
            (&[6, 7], true),
            (&[3, 5, 6, 7], true),
            (&[5], false),
            (&[6], false),
            (&[5, 7], false),
            (&[3], false),
            (&[3, 5, 6], false),
        ] {
            assert_eq!(mbr_problem(&parts, deleted, &[], false, None).is_none(), ok, "{deleted:?}");
        }
        // new ones, each as sfdisk 2.42.4 took it or refused it on an image file: four primary ones at most, the extended one counted
        let real = Some(Mbr { sector: 512, extended_end: Some(40 * gib) });
        let fits = |parts: &[_], deleted: &[i128], new: &[(i128, i128)]| mbr_problem(parts, deleted, new, false, real).is_none();
        let four = [at(1, 1), at(2, 2), at(3, 3), at(4, 4)];
        let new = |start: i128, end: i128| (start * gib, end * gib);
        assert!(fits(&four[..3], &[], &[new(10, 20)]));
        assert!(fits(&four, &[4], &[new(10, 20)]));
        assert!(!fits(&four, &[], &[new(10, 20)]));
        assert!(!fits(&four[..3], &[], &[new(10, 20), new(20, 30)]));
        // beside the extended one: where a primary one was, and behind it; not more than four
        assert!(fits(&parts, &[2], &[new(2, 3)]));
        assert!(fits(&parts, &[], &[new(40, 50)]));
        assert!(!fits(&parts, &[], &[new(40, 50), new(50, 60)]));
        assert!(fits(&parts, &[3, 5, 6, 7], &[new(10, 20), new(20, 30)]));
        // in it: with 1 MiB before each logical one, and not over its end
        assert!(fits(&parts, &[], &[new(9, 40)]));
        assert!(fits(&parts, &[], &[new(9, 10), (10 * gib + MIB, 11 * gib)]));
        assert!(!fits(&parts, &[], &[new(9, 10), new(10, 11)]));
        assert!(!fits(&parts, &[], &[(8 * gib + MIB, 9 * gib)]), "straight behind 7");
        assert!(!fits(&parts, &[], &[new(6, 7), (4 * gib + 2 * MIB, 5 * gib + MIB)]), "up to 6");
        assert!(fits(&parts, &[], &[(4 * gib + 2 * MIB, 5 * gib)]), "between 5 and 6");
        assert!(!fits(&parts, &[], &[new(20, 41)]));
        let said = mbr_problem(&parts, &[], &[new(20, 41)], false, real).unwrap();
        assert!(said.contains("and its extended partition ends 20 GB after the start"), "{said}");
        let said = mbr_problem(&parts, &[], &[new(39, 41)], false, real).unwrap();
        assert!(said.contains("and its extended partition ends 1024 MB after the start"), "{said}");
        // Windows XP's layout: 5 begins 63 sectors into the extended one, and sfdisk keeps the 1 MiB before it free
        let xp = [(1, 63 * 512, 64_259_937 * 512), (2, 64_260_000 * 512, 1024), (5, 64_260_063 * 512, gib)];
        let from_1_mib = |sectors: i128| [(MIB, MIB + sectors * 512)];
        assert!(!fits(&xp, &[1], &from_1_mib(64_256_000)));
        assert!(fits(&xp, &[1], &from_1_mib(64_256_000 - 2048)));
        assert!(fits(&parts, &[5, 6, 7], &[(3 * gib + MIB, 5 * gib)]));
        assert!(!fits(&parts, &[5, 6, 7], &[new(3, 5)]), "at the extended one's own start");
        // (the live user cannot see where it ends: the page lets that through)
        assert!(mbr_problem(&parts, &[], &[new(20, 41)], false, None).is_none());
        // up to 2 TiB, or 16 with sectors of 4 KiB; no boot partition, new or not
        assert!(!fits(&four[..1], &[], &[new(10, 3 << 10)]));
        assert!(!fits(&four[..1], &[], &[new(10, 2 << 10)]), "sfdisk stops a sector before it");
        assert!(fits(&four[..1], &[], &[(10 * gib, (2 << 40) - MIB)]));
        let large = Some(Mbr { sector: 4096, extended_end: None });
        assert!(mbr_problem(&four[..1], &[], &[new(10, 3 << 10)], false, large).is_none());
        assert!(mbr_problem(&four[..1], &[], &[], true, real).is_some());
        // and it says what would fit
        let said = |new| mbr_problem(&four[..1], &[], &[new], false, real).unwrap();
        assert!(said(new(1 << 10, 3 << 10))
            .contains("only covers the first 2048 GB of the disk. Make the new partition no larger than 1023 GB"));
        assert!(said(new(2 << 10, 3 << 10)).contains("To use the space after that, create a new partition table"));
        assert!(fits(&four[..1], &[], &[new(1 << 10, (1 << 10) + 1023)]));
    }

    #[test]
    fn a_table_of_another_kind_is_not_changed() {
        for table in ["", "gpt", "dos"] {
            assert_eq!(table_problem(table, true, true), None);
        }
        assert!(table_problem("mac", true, false).unwrap().contains("can't change (mac)"));
        assert!(table_problem("mac", false, true).unwrap().contains("can't start from (mac)"));
        assert_eq!(table_problem("mac", false, false), None, "a partition of it that is only used");
    }

    #[test]
    fn free_space_lies_between_the_partitions() {
        let gb = 1024 * MIB;
        let parts = [(MIB, 300 * MIB), (301 * MIB, 299 * gb)];
        let gaps = free_space(&parts, MIB, 500 * gb - MIB);
        assert_eq!(gaps.len(), 1);
        assert!(gaps[0].0 >= 301 * MIB + 299 * gb);
        assert_eq!(gaps[0].0 % MIB, 0);
        assert_eq!(free_space(&[], MIB, 100 * MIB), vec![(MIB, 99 * MIB)]);
        assert_eq!(free_space(&[(2 * MIB, 10 * MIB)], MIB, 12 * MIB), vec![], "a 1 MiB sliver is not free space");
        assert_eq!(free_space(&[(5 * MIB + 7, 3)], MIB, 100 * MIB), vec![(6 * MIB, 94 * MIB)], "a gap starts on a MiB");
    }

    #[test]
    fn the_sticks_uuid_from_the_command_line() {
        let line = "BOOT_IMAGE=/arch/boot/x86_64/vmlinuz archisobasedir=arch archisosearchuuid=2026-11-26-10-00-00-00 quiet\n";
        assert_eq!(search_uuid(line), Some("2026-11-26-10-00-00-00"));
        assert_eq!(search_uuid("quiet splash"), None);
        assert_eq!(search_uuid("archisosearchuuid="), None);
        assert_eq!(search_uuid("archisosearchuuid=a,b"), None, "only what a UUID is made of");
    }

    #[test]
    fn partition_names() {
        assert_eq!(part("/dev/sda", 2), "/dev/sda2");
        assert_eq!(part("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
        assert_eq!(part("/dev/mmcblk0", 1), "/dev/mmcblk0p1");
        let disks = ["/dev/sda", "/dev/nvme0n1", "/dev/sdaa", "/dev/nvme0n1p1"];
        for (dev, disk) in [
            ("/dev/sda2", Some("/dev/sda")),
            ("/dev/sdaa2", Some("/dev/sdaa")),
            ("/dev/nvme0n1p12", Some("/dev/nvme0n1")),
            ("/dev/sdb1", None),
            ("/dev/sda", None),
            ("/dev/mapper/x", None),
        ] {
            assert_eq!(disk_of(dev, &disks), disk, "{dev}");
        }
    }

    #[test]
    fn values_as_int_made_them() {
        assert_eq!(to_int(&s(" 42 ")).unwrap().value, 42);
        assert_eq!(to_int(&Py::Float(-2.7)).unwrap().value, -2);
        assert_eq!(to_int(&Py::Bool(true)).unwrap().value, 1);
        assert_eq!(to_int(&s("x")), Err(Fail::Crash("invalid literal for int() with base 10: 'x'".into())));
        assert_eq!(
            to_int(&Py::List(vec![])),
            Err(Fail::Crash("int() argument must be a string, a bytes-like object or a real number, not 'list'".into()))
        );
    }
}
