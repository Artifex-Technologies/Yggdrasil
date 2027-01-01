//! Sidebar contents: favorites, cloud providers, and mounted drives.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Place {
    pub label: String,
    pub path: PathBuf,
}

/// Where a cloud provider's files appear on disk, and whether that is usable.
///
/// A provider is shown in the sidebar like OneDrive in Windows Explorer: as a
/// normal folder, kept populated by a separate sync/mount process. The explorer
/// never speaks a provider's protocol itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudState {
    /// The folder exists and can be browsed.
    Ready,
    /// The provider is configured but its folder is missing (not mounted/synced yet).
    NotMounted,
}

#[derive(Debug, Clone)]
pub struct CloudPlace {
    pub label: String,
    pub path: PathBuf,
    pub state: CloudState,
}

/// Candidate folders for Proton Drive, first existing one wins; if none exist the
/// first candidate is reported as `NotMounted`.
/// `MINOS_PROTON_DRIVE` overrides everything.
pub fn proton_drive_candidates() -> Vec<PathBuf> {
    if let Ok(p) = std::env::var("MINOS_PROTON_DRIVE") {
        if !p.is_empty() {
            return vec![PathBuf::from(p)];
        }
    }
    let Some(home) = dirs::home_dir() else { return vec![] };
    // "Proton Drive" matches the official Windows client's folder; "ProtonDrive"
    // is what a Linux mount will use.
    vec![home.join("ProtonDrive"), home.join("Proton Drive")]
}

/// Proton Drive's row under Cloud Storage, when it has one: only once Proton Drive was added (`added`: signed in, or in Settings'
/// cloud drive list; `MINOS_PROTON_DRIVE` is listed too) or its folder holds a synced copy. Not added, it is not listed at all,
/// and with nothing else added Cloud Storage is not shown either; Proton Drive is added in Settings > Cloud Storage.
pub fn proton_drive(added: bool) -> Option<CloudPlace> {
    let named = std::env::var_os("MINOS_PROTON_DRIVE").is_some_and(|p| !p.is_empty());
    proton_place(proton_drive_candidates(), added, added || named, &mountinfo())
}

fn proton_place(cands: Vec<PathBuf>, added: bool, listed: bool, mounts: &str) -> Option<CloudPlace> {
    let first = cands.first()?.clone();
    // The mount's folder stays behind when the mount is down (a lapsed sign-in, no network), and what is saved in it then is on
    // this computer only: once Proton Drive was added, only a mount is it. Not added, a folder with files in it is a synced copy
    // that another program keeps.
    let synced = |p: &Path| !added && std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_some());
    let found = cands.into_iter().find(|p| mounted_at(mounts, p).is_some() || synced(p));
    if found.is_none() && !listed {
        return None;
    }
    Some(CloudPlace {
        label: "Proton Drive".into(),
        state: if found.is_some() { CloudState::Ready } else { CloudState::NotMounted },
        path: found.unwrap_or(first),
    })
}

/// The folder rclone has the `proton` remote mounted at, if it has: only files in there have a state in rclone's cache (on this
/// computer, only in Proton Drive, syncing).
pub fn proton_mount() -> Option<PathBuf> {
    let mounts = mountinfo();
    proton_drive_candidates().into_iter().find(|p| mounted_at(&mounts, p).is_some_and(|m| m.is_proton()))
}

/// The favorites Minos starts with, and Reset favorites gives back: the user's own folders that exist. Home is not one: it is
/// in Places already ("My User Home", second from the top); until 2026-11-26 it was the first favorite as well.
pub fn favorites() -> Vec<Place> {
    let items: [(&str, Option<PathBuf>); 6] = [
        ("Desktop", dirs::desktop_dir()),
        ("Documents", dirs::document_dir()),
        ("Downloads", dirs::download_dir()),
        ("Music", dirs::audio_dir()),
        ("Pictures", dirs::picture_dir()),
        ("Videos", dirs::video_dir()),
    ];
    items.into_iter().filter_map(|(label, p)| p.filter(|p| folder(p)).map(|path| Place { label: label.into(), path })).collect()
}

/// Saved favorites that are still exactly the old defaults (home, then `defaults`) become `defaults`: Home leaves a list
/// nobody changed. A list someone changed (Home added back, a folder added, moved or removed) stays as it is.
pub fn without_old_home(saved: &[PathBuf], home: Option<&Path>, defaults: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let (first, rest) = saved.split_first()?;
    (Some(first.as_path()) == home && rest == defaults).then(|| defaults.to_vec())
}

/// The well-known folders that get their own picture in the sidebar (as Windows draws Desktop, Documents, Downloads ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Home,
    Desktop,
    Documents,
    Downloads,
    Music,
    Pictures,
    Videos,
    Objects3D,
}

/// Which well-known folder `path` is, if any: the user's XDG folders, home, and a "3D Objects" folder in home.
pub fn special(path: &Path) -> Option<Special> {
    let known = [
        (Special::Desktop, dirs::desktop_dir()),
        (Special::Documents, dirs::document_dir()),
        (Special::Downloads, dirs::download_dir()),
        (Special::Music, dirs::audio_dir()),
        (Special::Pictures, dirs::picture_dir()),
        (Special::Videos, dirs::video_dir()),
        (Special::Home, dirs::home_dir()),
        (Special::Objects3D, dirs::home_dir().map(|h| h.join("3D Objects"))),
    ];
    known.into_iter().find(|(_, p)| p.as_deref() == Some(path)).map(|(s, _)| s)
}

/// Sidebar label for a path. The well-known user folders get fixed English names
/// even when the folder on disk is localized (e.g. "Documentos"); anything else
/// uses its own folder name.
pub fn label_for(path: &Path) -> String {
    let known: [(&str, Option<PathBuf>); 7] = [
        ("Home", dirs::home_dir()),
        ("Desktop", dirs::desktop_dir()),
        ("Documents", dirs::document_dir()),
        ("Downloads", dirs::download_dir()),
        ("Music", dirs::audio_dir()),
        ("Pictures", dirs::picture_dir()),
        ("Videos", dirs::video_dir()),
    ];
    label_with(path, &known)
}

fn label_with(path: &Path, known: &[(&str, Option<PathBuf>)]) -> String {
    for (name, p) in known {
        if p.as_deref() == Some(path) {
            return (*name).to_string();
        }
    }
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The virtual "This PC" location (a list of drives), not a folder on disk.
pub const THIS_PC: &str = "This PC";

/// What "This PC" is called on screen: the computer's name once it has been given one, else "This PC".
/// (The location itself stays `THIS_PC`; only the label changes.) The names a fresh install or the
/// live session carries ("archiso", "localhost", or the operating system's own ID from /etc/os-release, with or without "-os") do
/// not count as a name.
pub fn pc_name() -> String {
    let host = std::fs::read_to_string("/etc/hostname").ok().or_else(|| std::env::var("HOSTNAME").ok()).unwrap_or_default();
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let id = os.lines().find_map(|l| l.strip_prefix("ID=")).map(|v| v.trim().trim_matches('"').to_lowercase()).unwrap_or_default();
    display_name(host.trim(), &id)
}

fn display_name(host: &str, os_id: &str) -> String {
    let h = host.to_lowercase();
    let generic = ["", "localhost", "localhost.localdomain", "archiso"];
    let os_default = !os_id.is_empty() && (h == os_id || h == format!("{os_id}-os"));
    if generic.contains(&h.as_str()) || os_default {
        THIS_PC.to_string()
    } else {
        host.to_string()
    }
}

pub fn this_pc() -> PathBuf {
    PathBuf::from(THIS_PC)
}

pub fn is_this_pc(p: &Path) -> bool {
    p == Path::new(THIS_PC)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drive {
    pub label: String,
    pub path: PathBuf,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
}

/// One disk as the OS reports it, before filtering.
#[derive(Debug, Clone)]
pub struct RawDisk {
    pub name: String,
    pub mount: PathBuf,
    pub fs: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
}

/// Keep real, user-relevant drives; drop pseudo filesystems and system plumbing mounts.
pub fn filter_drives(raw: Vec<RawDisk>) -> Vec<Drive> {
    const PSEUDO_FS: &[&str] =
        &["tmpfs", "devtmpfs", "squashfs", "overlay", "efivarfs", "proc", "sysfs", "cgroup2", "ramfs", "fuse.portal"];
    const SKIP_PREFIX: &[&str] = &[
        "/boot",
        "/snap",
        "/run/user",
        "/var/lib/docker",
        "/var/lib/containers",
        "/nix/store",
        "/sys",
        "/proc",
        "/dev",
        "/mnt/wsl",
        "/usr/lib/wsl",
    ];
    let mut out: Vec<Drive> = Vec::new();
    for d in raw {
        let m = d.mount.to_string_lossy().replace('\\', "/");
        if d.total == 0 || PSEUDO_FS.contains(&d.fs.as_str()) || SKIP_PREFIX.iter().any(|p| m == *p || m.starts_with(&format!("{p}/"))) {
            continue;
        }
        if out.iter().any(|x| x.path == d.mount) {
            continue;
        }
        let vol = d.name.trim();
        let windows_style = m.len() >= 2 && m.as_bytes()[1] == b':';
        let label = if m == "/" {
            "System (/)".to_string()
        } else if windows_style {
            let shown = m.trim_end_matches('/');
            if vol.is_empty() {
                format!("Local Disk ({shown}\\)")
            } else {
                format!("{vol} ({shown}\\)")
            }
        } else if !vol.is_empty() && !vol.starts_with("/dev/") {
            vol.to_string()
        } else {
            d.mount.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| m.clone())
        };
        out.push(Drive { label, path: d.mount, total: d.total, free: d.free, removable: d.removable });
    }
    // Root first, then by mount path (so C:, D:, E: stay in letter order).
    out.sort_by(|a, b| {
        (a.path != Path::new("/"))
            .cmp(&(b.path != Path::new("/")))
            .then(a.path.to_string_lossy().to_lowercase().cmp(&b.path.to_string_lossy().to_lowercase()))
    });
    out
}

/// Drives mounted right now (sizes and free space included).
pub fn drives() -> Vec<Drive> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    filter_drives(
        disks
            .list()
            .iter()
            .map(|d| RawDisk {
                name: d.name().to_string_lossy().into_owned(),
                mount: d.mount_point().to_path_buf(),
                fs: d.file_system().to_string_lossy().into_owned(),
                total: d.total_space(),
                free: d.available_space(),
                removable: d.is_removable(),
            })
            .collect(),
    )
}

// ---------------------------------------------------------------- physical disks

/// The virtual location of one physical disk (its partitions), `Disk:vda`.
const DISK_PREFIX: &str = "Disk:";
/// An entry for a partition that is not mounted: going there mounts it.
pub const PART_PREFIX: &str = "Part:";

pub fn disk_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{DISK_PREFIX}{name}"))
}

/// The disk's device name if `p` is a disk location.
pub fn disk_name(p: &Path) -> Option<String> {
    p.to_str().and_then(|s| s.strip_prefix(DISK_PREFIX)).map(str::to_string)
}

/// A place that is not a folder on disk: "This PC" or a disk.
pub fn is_virtual(p: &Path) -> bool {
    is_this_pc(p) || disk_name(p).is_some()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Partition {
    pub name: String,
    pub label: String,
    /// The filesystem's own name (its volume label), "" when it has none.
    pub volume: String,
    pub fs: String,
    /// The computer starts from it (an EFI or boot partition): its name says nothing about the drive.
    pub starts: bool,
    /// Size of the partition in bytes.
    pub size: u64,
    /// Where it is mounted, shortest path first.
    pub mounts: Vec<PathBuf>,
    /// (total, free) of the mounted filesystem.
    pub usage: Option<(u64, u64)>,
    /// An encrypted one whose password was given: what is in it, by its name in /dev/mapper. `fs` and `volume` are of that.
    pub unlocked: Option<String>,
}

impl Partition {
    /// What is to be mounted: itself, or what is in it.
    pub fn device(&self) -> &str {
        self.unlocked.as_deref().unwrap_or(&self.name)
    }

    /// It is encrypted, and its password was not given yet.
    pub fn locked(&self) -> bool {
        self.unlocked.is_none() && self.mounts.is_empty() && ENCRYPTED.contains(&self.fs.as_str())
    }
}

/// How lsblk calls what udisks2 opens with a password: Linux's encryption, and that of Windows.
const ENCRYPTED: [&str; 2] = ["crypto_LUKS", BITLOCKER];
pub const BITLOCKER: &str = "BitLocker";

#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub name: String,
    pub label: String,
    pub size: u64,
    pub parts: Vec<Partition>,
    /// A USB stick, card or other drive that can be unplugged.
    pub removable: bool,
    pub model: String,
}

impl Disk {
    /// The name shown for the drive, as Windows does: the volume label, else "USB Drive" or "Local Disk".
    pub fn display_name(&self) -> String {
        // the label of a partition with files on it (not swap, not one to start from), the mounted one first
        let named = |p: &&Partition| !p.volume.is_empty() && p.fs != "swap" && !p.starts;
        if let Some(p) = self.parts.iter().filter(named).find(|p| !p.mounts.is_empty()).or_else(|| self.parts.iter().find(named)) {
            return p.volume.clone();
        }
        if self.removable {
            "USB Drive".into()
        } else {
            "Local Disk".into()
        }
    }

    /// (total, free) of what is mounted on it, or None when nothing is.
    pub fn mounted_usage(&self) -> Option<(u64, u64)> {
        let u: Vec<(u64, u64)> = self.parts.iter().filter_map(|p| p.usage).collect();
        (!u.is_empty()).then(|| u.iter().fold((0, 0), |(t, f), (a, b)| (t + a, f + b)))
    }

    /// The system lives on it (/, /boot or /home): never formatted or ejected from here.
    pub fn holds_system(&self) -> bool {
        self.parts
            .iter()
            .flat_map(|p| &p.mounts)
            .any(|m| m == Path::new("/") || m.starts_with("/boot") || m == Path::new("/home") || m.starts_with("/usr"))
    }

    /// It has an Eject button: it can be pulled out, and the computer does not run from it.
    pub fn ejectable(&self) -> bool {
        self.removable && !self.holds_system()
    }

    /// Where to go when it is clicked: the mount point of its one mounted partition, else the disk's own view, also while there is
    /// another partition to open.
    pub fn open_path(&self) -> PathBuf {
        let mounted: Vec<&PathBuf> = self.parts.iter().filter_map(|p| p.mounts.first()).collect();
        if self.removable && mounted.len() == 1 && crate::devices::closed_parts(self).is_empty() {
            mounted[0].clone()
        } else {
            disk_path(&self.name)
        }
    }

    /// (total, free) for the whole disk: its size, and what the mounted partitions leave free.
    pub fn usage(&self) -> (u64, u64) {
        let used: u64 = self.parts.iter().filter_map(|p| p.usage).map(|(t, f)| t.saturating_sub(f)).sum();
        (self.size, self.size.saturating_sub(used))
    }
}

fn str_of(v: &serde_json::Value) -> String {
    v.as_str().unwrap_or("").trim().to_string()
}

fn num_of(v: &serde_json::Value) -> u64 {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0)
}

fn mounts_of(v: &serde_json::Value, out: &mut Vec<PathBuf>) {
    for m in v["mountpoints"].as_array().into_iter().flatten().chain(v["mountpoint"].as_str().map(|_| &v["mountpoint"])) {
        if let Some(s) = m.as_str() {
            if !s.is_empty() && !s.starts_with('[') {
                out.push(PathBuf::from(s));
            }
        }
    }
    for c in v["children"].as_array().into_iter().flatten() {
        mounts_of(c, out);
    }
}

/// Parse `lsblk -J -b` output into disks with their partitions. `usage` gives (total, free) by mount point.
pub fn parse_lsblk(json: &str, usage: &dyn Fn(&Path) -> Option<(u64, u64)>) -> Vec<Disk> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);
    let mut disks = vec![];
    for d in v["blockdevices"].as_array().into_iter().flatten() {
        // Real disks only: no loop devices, optical drives or compressed RAM.
        if str_of(&d["type"]) != "disk"
            || d["name"].as_str().is_none_or(|n| n.starts_with("zram") || n.starts_with("loop") || n.starts_with("sr"))
        {
            continue;
        }
        let name = str_of(&d["name"]);
        let size = num_of(&d["size"]);
        let model = str_of(&d["model"]);
        let label = if model.is_empty() { format!("Disk ({name})") } else { format!("{model} ({name})") };
        let mut parts = vec![];
        let mut nodes: Vec<&serde_json::Value> = d["children"].as_array().into_iter().flatten().collect();
        if nodes.is_empty() || ENCRYPTED.contains(&str_of(&d["fstype"]).as_str()) {
            nodes = vec![d]; // a disk with a filesystem straight on it, or encrypted as a whole
        }
        for c in nodes {
            let pname = str_of(&c["name"]);
            let mut mounts = vec![];
            mounts_of(c, &mut mounts);
            mounts.sort_by_key(|m| (m.components().count(), m.clone()));
            mounts.dedup();
            let usage = mounts.iter().find_map(|m| usage(m));
            let inside = c["children"].as_array().into_iter().flatten().find(|i| str_of(&i["type"]) == "crypt");
            let shown = inside.filter(|_| ENCRYPTED.contains(&str_of(&c["fstype"]).as_str())).unwrap_or(c);
            let plabel = [str_of(&shown["label"]), str_of(&c["label"]), str_of(&c["partlabel"])]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_else(|| "Partition".to_string());
            // the EFI partition and systemd's extended boot loader partition, on GPT and (0xef) on the old partition table
            let boots = ["c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "bc13c2ff-59e6-4262-a352-b275fd6f7172", "0xef"];
            let starts = boots.contains(&str_of(&c["parttype"]).to_lowercase().as_str())
                || mounts.iter().any(|m| m.starts_with("/boot") || m == Path::new("/efi"));
            parts.push(Partition {
                name: pname.clone(),
                label: format!("{plabel} ({pname})"),
                volume: str_of(&shown["label"]),
                fs: str_of(&shown["fstype"]),
                starts,
                size: num_of(&c["size"]),
                mounts,
                usage,
                unlocked: inside.filter(|i| std::ptr::eq(*i, shown)).map(|i| str_of(&i["name"])),
            });
        }
        let removable = d["rm"].as_bool().unwrap_or(false)
            || d["hotplug"].as_bool().unwrap_or(false)
            || str_of(&d["tran"]) == "usb"
            || num_of(&d["rm"]) == 1;
        disks.push(Disk { name, label, size, parts, removable, model });
    }
    disks
}

/// The disks in this computer, with their partitions and how full the mounted ones are. Only the disks' own mount points are
/// asked for their size: asking every mount (as sysinfo's list does, FUSE mounts too) froze the window for seconds while
/// Proton Drive's mount answered over a slow line (2026-11-22).
pub fn disks() -> Vec<Disk> {
    let out = std::process::Command::new("lsblk")
        .args(["-J", "-b", "-o", "NAME,TYPE,SIZE,MODEL,FSTYPE,LABEL,PARTLABEL,PARTTYPE,MOUNTPOINTS,RM,HOTPLUG,TRAN"])
        .output();
    let Ok(out) = out else { return vec![] };
    parse_lsblk(&String::from_utf8_lossy(&out.stdout), &space)
}

/// A mounted file system's size and free space in bytes (statvfs), as sysinfo counts them.
pub(crate) fn space(m: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(m.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a valid C string and `s` is written by statvfs before it is read (only when it returns 0).
    let s = unsafe {
        if libc::statvfs(path.as_ptr(), s.as_mut_ptr()) != 0 {
            return None;
        }
        s.assume_init()
    };
    let block = s.f_frsize as u64;
    Some((s.f_blocks as u64 * block, s.f_bavail as u64 * block))
}

/// The mount table: /proc/self/mountinfo, or the copy `MINOS_MOUNTINFO` names (the tests' stand-in for one).
pub fn mountinfo() -> String {
    let file = std::env::var_os("MINOS_MOUNTINFO").unwrap_or_else(|| "/proc/self/mountinfo".into());
    // (one name in it that is no UTF-8 does not take the others along)
    std::fs::read(file).map(|t| String::from_utf8_lossy(&t).into_owned()).unwrap_or_default()
}

/// Whether `p` is on a file system that can take seconds to answer, or never when its line is down: FUSE (Proton Drive through
/// rclone, sshfs, the document portal) and network file systems. Read from /proc/self/mountinfo, without touching `p` itself.
pub fn may_stall(p: &Path) -> bool {
    may_stall_in(&mountinfo(), p)
}

/// [`may_stall`] for a given copy of /proc/self/mountinfo (read once for many paths).
pub fn may_stall_in(mountinfo: &str, p: &Path) -> bool {
    drive_in(mountinfo, p).is_some_and(|(_, stalls)| stalls)
}

/// Whether `p` is a folder to go to, without waiting for the answer: on a file system that may stall it is taken for one, and its
/// list says when it is none.
pub fn folder(p: &Path) -> bool {
    may_stall(p) || p.is_dir()
}

/// Where the file system that has `p` is mounted, and whether it may stall. The links on the way to `p` are followed (a folder in
/// home can be one into Proton Drive), and nothing is asked of a file system that may stall: the first one on the way is it.
pub fn drive_of(p: &Path) -> Option<(PathBuf, bool)> {
    drive_in(&mountinfo(), p)
}

/// `p` without links in it, as /proc writes the names of open files. Links on a file system that may stall are not followed: `p`
/// is taken as it is from there on.
pub fn without_links(p: &Path) -> PathBuf {
    way(&mountinfo(), p).map_or_else(|| p.to_path_buf(), |(_, _, to)| to)
}

fn drive_in(mountinfo: &str, p: &Path) -> Option<(PathBuf, bool)> {
    way(mountinfo, p).map(|(point, stalls, _)| (point, stalls))
}

/// Where the file system that has `p` is mounted, whether it may stall, and `p` with the links on the way followed.
fn way(mountinfo: &str, p: &Path) -> Option<(PathBuf, bool, PathBuf)> {
    let mounts: Vec<Mount> = mounts(mountinfo).collect();
    let on = |p: &Path| mounts.iter().filter(|m| p.starts_with(&m.point)).max_by_key(|m| m.point.as_os_str().len());
    let mut path = p.to_path_buf();
    // as many links as the kernel follows
    'links: for _ in 0..40 {
        // from the mount point on: the way to it has no links in it
        let mut at = on(&path)?.point.clone();
        let rest = path.strip_prefix(&at).ok()?.to_path_buf();
        let mut parts = rest.components();
        loop {
            let drive = on(&at)?;
            if slow_fs(drive.fstype) {
                return Some((drive.point.clone(), true, at.join(parts.as_path())));
            }
            if let Ok(to) = std::fs::read_link(&at) {
                at.pop();
                path = at.join(to).join(parts.as_path());
                continue 'links;
            }
            match parts.next() {
                Some(std::path::Component::ParentDir) => _ = at.pop(),
                Some(part) => at.push(part),
                None => return Some((drive.point.clone(), false, at)),
            }
        }
    }
    None
}

/// A mount, from its line in /proc/self/mountinfo.
#[derive(Debug, PartialEq)]
pub struct Mount<'a> {
    pub point: PathBuf,
    /// Which folder of the file system is there: `/`, or a btrfs subvolume, or what was bound.
    pub root: PathBuf,
    pub fstype: &'a str,
    /// What is mounted there: `/dev/sdb1`, `server:/x`, or a name of the file system's own.
    pub source: &'a str,
    /// The device number its files have: `0:45`.
    pub dev: &'a str,
    /// Who runs the program that keeps it, as FUSE says in its options. The table has the mounts of every account of this computer.
    pub user: Option<u32>,
}

impl Mount<'_> {
    /// rclone's mount of the whole `proton` remote (a part of it, `proton:Documents`, keeps its cache under other paths).
    pub fn is_proton(&self) -> bool {
        self.fstype == "fuse.rclone" && self.source == "proton:"
    }

    /// Where rclone has the files of its mount in the cache that all its mounts share: the remote's name, then the folder of it that is
    /// mounted. It calls a mount by these, and a folder of this computer by its path alone.
    pub fn cached_at(&self) -> Option<PathBuf> {
        let source = unescape_mount(self.source);
        let (name, folder) = source.split_once(':').filter(|(name, _)| !name.contains('/')).unwrap_or(("local", &source));
        (self.fstype == "fuse.rclone").then(|| Path::new(name).join(folder.trim_start_matches('/')))
    }
}

/// The mounts in a copy of /proc/self/mountinfo, in its order: of two at the same place, the later one is on top.
pub fn mounts(mountinfo: &str) -> impl Iterator<Item = Mount<'_>> {
    mountinfo.lines().filter_map(|line| {
        let f: Vec<&str> = line.split(' ').collect();
        let sep = f.iter().position(|x| *x == "-")?;
        Some(Mount {
            point: unescape_mount(f.get(4)?).into(),
            root: unescape_mount(f.get(3)?).into(),
            fstype: f.get(sep + 1)?,
            source: f.get(sep + 2).copied().unwrap_or(""),
            dev: f.get(2)?,
            user: f.get(sep + 3).and_then(|o| o.split(',').find_map(|o| o.strip_prefix("user_id="))?.parse().ok()),
        })
    })
}

/// The mount that holds `p`: the deepest one, and of two at the same place the one on top.
pub fn mount_of<'a>(mountinfo: &'a str, p: &Path) -> Option<Mount<'a>> {
    mounts(mountinfo).filter(|m| p.starts_with(&m.point)).max_by_key(|m| m.point.as_os_str().len())
}

/// What the drive mounted at `top` is called: the name of that folder, which is the label of a stick or a card.
pub fn drive_name(top: &Path) -> String {
    top.file_name().map_or_else(|| "the system drive".into(), |n| n.to_string_lossy().into_owned())
}

/// What is mounted at `p` itself, which may be a link. The drive is not asked anything, not even whether it is one: it may not answer.
pub fn mounted_at<'a>(mountinfo: &'a str, p: &Path) -> Option<Mount<'a>> {
    let at = |p: &Path| mount_of(mountinfo, p).filter(|m| m.point == p);
    at(p).or_else(|| at(&p.canonicalize().ok()?))
}

/// The mount points a count of a folder's size must not walk into: file systems that may stall (as [`may_stall`]) and the
/// kernel's own (/proc, /sys and the like, whose files are not on any disk).
pub fn count_skips_in(mountinfo: &str) -> Vec<PathBuf> {
    mounts(mountinfo).filter(|m| slow_fs(m.fstype) || pseudo_fs(m.fstype)).map(|m| m.point).collect()
}

pub(crate) fn pseudo_fs(fstype: &str) -> bool {
    matches!(
        fstype,
        "proc"
            | "sysfs"
            | "devtmpfs"
            | "devpts"
            | "cgroup"
            | "cgroup2"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "pstore"
            | "bpf"
            | "configfs"
            | "efivarfs"
            | "mqueue"
            | "hugetlbfs"
            | "binfmt_misc"
            | "autofs"
            | "fusectl"
            | "nsfs"
    )
}

pub(crate) fn slow_fs(fstype: &str) -> bool {
    // fuseblk is a local disk through FUSE (NTFS with ntfs-3g)
    (fstype.starts_with("fuse") && fstype != "fuseblk" && fstype != "fusectl")
        || network_fs(fstype)
        // mounted once somebody looks into it, which takes as long as that drive does
        || fstype == "autofs"
}

/// Whether the files are on another computer. A FUSE file system that is not known here is taken for one that keeps them on this
/// one, as gocryptfs and mergerfs do.
pub(crate) fn network_fs(fstype: &str) -> bool {
    matches!(
        fstype.strip_prefix("fuse.").unwrap_or(fstype),
        "nfs"
            | "nfs4"
            | "cifs"
            | "smb3"
            | "smbfs"
            | "9p"
            | "davfs"
            | "ceph"
            | "glusterfs"
            | "afs"
            | "sshfs"
            | "rclone"
            | "ceph-fuse"
            | "curlftpfs"
            | "gcsfuse"
            | "google-drive-ocamlfuse"
            | "gvfsd-fuse"
            | "juicefs"
            | "kio-fuse"
            | "onedriver"
            | "s3fs"
            | "smbnetfs"
    )
}

/// mountinfo writes a space, tab, newline and backslash in a path as \040, \011, \012 and \134.
pub(crate) fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let octal = b
            .get(i + 1..i + 4)
            .filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)))
            .and_then(|d| u8::try_from(d.iter().fold(0u32, |n, c| n * 8 + u32::from(c - b'0'))).ok());
        match octal {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSBLK: &str = r#"{"blockdevices":[
      {"name":"vda","type":"disk","size":85899345920,"model":null,"children":[
        {"name":"vda1","type":"part","size":1073741824,"fstype":"vfat","label":null,"partlabel":"EFI system","mountpoints":["/boot/efi"]},
        {"name":"vda2","type":"part","size":84825604096,"fstype":"btrfs","label":"Labyrinth","mountpoints":["/home","/","/var/log"]}]},
      {"name":"zram0","type":"disk","size":8000000000,"mountpoints":["[SWAP]"]},
      {"name":"sr0","type":"rom","size":1000}]}"#;

    #[test]
    fn the_well_known_folders_are_recognised() {
        if let Some(d) = dirs::download_dir() {
            assert_eq!(special(&d), Some(Special::Downloads));
        }
        if let Some(h) = dirs::home_dir() {
            assert_eq!(special(&h), Some(Special::Home));
            assert_eq!(special(&h.join("3D Objects")), Some(Special::Objects3D));
            assert_eq!(special(&h.join("some project")), None);
        }
    }

    #[test]
    fn disks_list_the_device_with_its_partitions() {
        let usage = |m: &Path| match m.to_str() {
            Some("/") => Some((1000, 400)),
            Some("/boot/efi") => Some((100, 90)),
            _ => None,
        };
        let d = parse_lsblk(LSBLK, &usage);
        assert_eq!(d.len(), 1, "zram and optical drives are not disks");
        assert_eq!(d[0].name, "vda");
        assert_eq!(d[0].label, "Disk (vda)");
        assert_eq!(d[0].parts.len(), 2);
        assert_eq!(d[0].parts[0].label, "EFI system (vda1)");
        assert_eq!(d[0].parts[1].label, "Labyrinth (vda2)");
        assert_eq!(d[0].parts[1].mounts[0], PathBuf::from("/"), "the shortest mount comes first");
        assert_eq!(d[0].parts[1].usage, Some((1000, 400)));
        // 600 + 10 used of the 80 GiB disk
        assert_eq!(d[0].usage().1, 85899345920 - 610);
    }

    /// YGG-580: as lsblk lists an encrypted partition, and a stick that is encrypted as a whole, before and after the password.
    #[test]
    fn an_encrypted_disk_is_one_with_what_is_in_it() {
        let listed = |fs: &str, at: &str, open: bool| {
            let inside =
                format!(r#","children":[{{"name":"luks-1","type":"crypt","fstype":"ext4","label":"PHOTOS","mountpoints":[{at}]}}]"#);
            let inside = if open { inside } else { String::new() };
            let part = format!(r#"{{"name":"sdb1","type":"part","size":9,"fstype":"{fs}","label":null,"mountpoints":[null]{inside}}}"#);
            let disks = [
                format!(r#"{{"name":"sdb","type":"disk","size":10,"rm":true,"fstype":null,"mountpoints":[null],"children":[{part}]}}"#),
                format!(r#"{{"name":"sdb","type":"disk","size":10,"rm":true,"fstype":"{fs}","label":null,"mountpoints":[null]{inside}}}"#),
            ];
            disks.map(|d| {
                let mut listed = parse_lsblk(&format!(r#"{{"blockdevices":[{d}]}}"#), &|_| None);
                assert_eq!((listed.len(), listed[0].parts.len()), (1, 1));
                listed.remove(0).parts.remove(0)
            })
        };
        for (p, name) in listed("crypto_LUKS", "null", false).iter().zip(["sdb1", "sdb"]) {
            assert_eq!((p.name.as_str(), p.device(), p.locked()), (name, name, true));
        }
        for (p, name) in listed("BitLocker", "null", true).iter().zip(["sdb1", "sdb"]) {
            assert_eq!((p.name.as_str(), p.device(), p.locked()), (name, "luks-1", false));
            assert_eq!((p.label.clone(), p.fs.as_str()), (format!("PHOTOS ({name})"), "ext4"));
        }
        for p in listed("crypto_LUKS", r#""/run/media/me/PHOTOS""#, true) {
            assert_eq!((p.device(), &p.mounts[..]), ("luks-1", &[PathBuf::from("/run/media/me/PHOTOS")][..]));
        }
        // a disk with a partition that is not encrypted is listed by that partition
        let raid =
            r#"{"blockdevices":[{"name":"sdb","type":"disk","fstype":"ext4","children":[{"name":"sdb1","type":"part","fstype":"ext4"}]}]}"#;
        assert_eq!(parse_lsblk(raid, &|_| None)[0].parts[0].name, "sdb1");
    }

    #[test]
    fn disk_locations_are_virtual() {
        assert_eq!(disk_name(&disk_path("nvme0n1")).as_deref(), Some("nvme0n1"));
        assert!(is_virtual(&disk_path("vda")) && is_virtual(&this_pc()));
        assert!(!is_virtual(Path::new("/home")));
    }

    #[test]
    fn home_leaves_only_an_unchanged_default_list() {
        let p = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
        let defaults = p(&["/u/Desktop", "/u/Documents", "/u/Downloads"]);
        let home = Some(Path::new("/u"));
        assert_eq!(without_old_home(&p(&["/u", "/u/Desktop", "/u/Documents", "/u/Downloads"]), home, &defaults), Some(defaults.clone()));
        assert_eq!(
            without_old_home(&p(&["/u", "/u/Desktop", "/u/Documents", "/u/Downloads", "/u/src"]), home, &defaults),
            None,
            "a folder added"
        );
        assert_eq!(without_old_home(&p(&["/u/Desktop", "/u", "/u/Documents", "/u/Downloads"]), home, &defaults), None, "moved");
        assert_eq!(without_old_home(&p(&["/u", "/u/Documents", "/u/Downloads"]), home, &defaults), None, "one removed");
        assert_eq!(without_old_home(&defaults, home, &defaults), None, "already without Home");
        assert_eq!(without_old_home(&[], home, &defaults), None);
        assert_eq!(without_old_home(&p(&["/u", "/u/Desktop", "/u/Documents", "/u/Downloads"]), None, &defaults), None);
    }

    #[test]
    fn localized_known_folders_get_english_labels() {
        let known = [("Documents", Some(PathBuf::from("/u/Documentos"))), ("Home", Some(PathBuf::from("/u")))];
        assert_eq!(label_with(Path::new("/u/Documentos"), &known), "Documents");
        assert_eq!(label_with(Path::new("/u"), &known), "Home");
        assert_eq!(label_with(Path::new("/u/Projects"), &known), "Projects");
        assert_eq!(label_with(Path::new("/"), &known), "/");
    }

    fn raw(name: &str, mount: &str, fs: &str, total: u64) -> RawDisk {
        RawDisk { name: name.into(), mount: mount.into(), fs: fs.into(), total, free: total / 4, removable: false }
    }

    #[test]
    fn drive_filter_keeps_real_drives_only() {
        let d = filter_drives(vec![
            raw("/dev/nvme0n1p2", "/", "btrfs", 1000),
            raw("tmpfs", "/run/user/1000", "tmpfs", 50),
            raw("/dev/nvme0n1p1", "/boot/efi", "vfat", 1000),
            raw("BACKUP", "/run/media/me/BACKUP", "exfat", 500),
            raw("x", "/snap/core", "squashfs", 100),
            raw("empty", "/mnt/empty", "ext4", 0),
            raw("dup", "/", "btrfs", 1000),
        ]);
        let labels: Vec<_> = d.iter().map(|x| x.label.as_str()).collect();
        assert_eq!(labels, ["System (/)", "BACKUP"]);
    }

    #[test]
    fn windows_style_labels_match_eden() {
        let d = filter_drives(vec![raw("OS", "C:\\", "NTFS", 100), raw("", "E:\\", "NTFS", 100)]);
        assert_eq!(d[0].label, "OS (C:\\)");
        assert_eq!(d[1].label, "Local Disk (E:\\)");
    }

    #[test]
    fn the_computer_name_replaces_this_pc_only_once_it_is_set() {
        assert_eq!(display_name("OptiPlex", "someos"), "OptiPlex");
        assert_eq!(display_name("Annas-PC", "someos"), "Annas-PC");
        for unnamed in ["", "someos", "SomeOS", "someos-os", "archiso", "localhost"] {
            assert_eq!(display_name(unnamed, "someos"), "This PC");
        }
        assert_eq!(display_name("someos", ""), "someos", "with no os-release ID only the generic names count");
    }

    /// An installed system: its own drive was called "EFI", as the start-up partition was the only mounted one with a name.
    #[test]
    fn a_start_up_partition_does_not_name_the_drive() {
        let shown = |disk: &str| parse_lsblk(&format!(r#"{{"blockdevices":[{disk}]}}"#), &|_| None)[0].display_name();
        let efi = |mount: &str| {
            format!(
                r#"{{"name":"vda1","type":"part","fstype":"vfat","label":"EFI","partlabel":"EFI",
                "parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b","mountpoints":[{mount}]}}"#
            )
        };
        let system =
            |label: &str| format!(r#"{{"name":"vda2","type":"part","fstype":"btrfs","label":{label},"mountpoints":["/","/home"]}}"#);
        let disk = |parts: &[String]| format!(r#"{{"name":"vda","type":"disk","children":[{}]}}"#, parts.join(","));
        assert_eq!(shown(&disk(&[efi(r#""/boot""#), system("null")])), "Local Disk");
        assert_eq!(shown(&disk(&[efi(r#""/boot""#), system(r#""Labyrinth""#)])), "Labyrinth");
        assert_eq!(shown(&disk(&[efi("null"), system(r#""Labyrinth""#).replace(r#""/","/home""#, "null")])), "Labyrinth");
        // told by where it is mounted alone, on a computer whose lsblk names no type
        let boot = r#"{"name":"vda1","type":"part","fstype":"ext4","label":"BOOT","mountpoints":["/boot"]}"#;
        assert_eq!(shown(&disk(&[boot.into(), system("null")])), "Local Disk");
        // a stick to install from: the other one, or none
        let stick = |parts: &str| format!(r#"{{"name":"sdb","type":"disk","tran":"usb","children":[{parts}]}}"#);
        let old = r#"{"name":"sdb2","type":"part","fstype":"vfat","label":"ARCHISO_EFI","parttype":"0xef","mountpoints":[null]}"#;
        let files = r#"{"name":"sdb1","type":"part","fstype":"iso9660","label":"LABYRINTH","parttype":"0x0","mountpoints":[null]}"#;
        assert_eq!(shown(&stick(&format!("{old},{files}"))), "LABYRINTH");
        assert_eq!(shown(&stick(old)), "USB Drive");
    }

    #[test]
    fn this_pc_is_virtual() {
        assert!(is_this_pc(&this_pc()));
        assert!(!is_this_pc(Path::new("/")));
    }
}

#[cfg(test)]
mod mount_tests {
    use super::*;

    #[test]
    fn an_empty_left_behind_folder_is_not_a_drive() {
        let d = std::env::temp_dir().join(format!("minos-pd-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::env::set_var("MINOS_PROTON_DRIVE", &d);
        assert_eq!(proton_drive(false).unwrap().state, CloudState::NotMounted);
        std::fs::write(d.join("file.txt"), "x").unwrap();
        assert_eq!(proton_drive(false).unwrap().state, CloudState::Ready);
        std::env::remove_var("MINOS_PROTON_DRIVE");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn proton_drive_is_listed_only_once_added_or_synced() {
        let d = std::env::temp_dir().join(format!("minos-pd-added-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // never added, no folder: no row (and Cloud Storage has nothing from it)
        assert!(proton_place(vec![d.clone()], false, false, "").is_none());
        // added (signed in or in Settings' list) but not mounted: the row to connect it
        assert_eq!(proton_place(vec![d.clone()], true, true, "").unwrap().state, CloudState::NotMounted);
        // an empty folder left behind is still not added
        std::fs::create_dir_all(&d).unwrap();
        assert!(proton_place(vec![d.clone()], false, false, "").is_none());
        // without the remote, a folder with files is a synced copy another program keeps: listed and usable
        std::fs::write(d.join("file.txt"), "x").unwrap();
        assert_eq!(proton_place(vec![d.clone()], false, false, "").unwrap().state, CloudState::Ready);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// /proc/self/mountinfo's line for `source` mounted at `p`.
    fn mounted(p: &Path, fs: &str, source: &str) -> String {
        format!("40 22 0:40 / {} rw,nosuid shared:20 - {fs} {source} rw,user_id=1000\n", p.display())
    }

    #[test]
    fn with_the_remote_set_up_only_a_mount_is_proton_drive() {
        let d = std::env::temp_dir().join(format!("minos-pd-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("ProtonDrive"), d.join("Proton Drive"));
        for p in [&a, &b] {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(p.join("saved while it was off.txt"), "x").unwrap();
        }
        let place = |mounts: &str| proton_place(vec![a.clone(), b.clone()], true, true, mounts).unwrap();
        let off = place("");
        assert_eq!((off.state, off.path), (CloudState::NotMounted, a.clone()), "files in the folder do not make it the drive");
        let on = place(&mounted(&a, "fuse.rclone", "proton:"));
        assert_eq!((on.state, on.path), (CloudState::Ready, a.clone()));
        // the folder the drive really is at, when that is not the first
        let on = place(&mounted(&d.join("Proton\\040Drive"), "fuse.rclone", "proton:"));
        assert_eq!((on.state, on.path), (CloudState::Ready, b.clone()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_mount_at_a_folder_is_told_by_the_mount_table_alone() {
        let d = std::env::temp_dir().join(format!("minos-pd-at-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let real = d.join("ProtonDrive");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        std::os::unix::fs::symlink(&real, d.join("link")).unwrap();
        let proton = mounted(&real, "fuse.rclone", "proton:");
        assert!(mounted_at(&proton, &real).unwrap().is_proton());
        assert!(mounted_at(&proton, &d.join("link")).unwrap().is_proton(), "a link to the folder");
        assert_eq!(mounted_at(&proton, &real.join("sub")), None, "in the drive, not the drive");
        assert_eq!(mounted_at("", &real), None);
        // a mount point is not asked where it leads: a drive whose program hangs would hold up whoever asks
        assert!(mounted_at(&mounted(&d.join("link"), "fuse.rclone", "proton:"), &d.join("link")).is_some());
        // the mount on top counts, and files are marked only in rclone's mount of the whole remote
        let over = format!("{proton}{}", mounted(&real, "ext4", "/dev/sdb1"));
        let top = Mount { point: real.clone(), root: "/".into(), fstype: "ext4", source: "/dev/sdb1", dev: "0:40", user: Some(1000) };
        assert_eq!(mounted_at(&over, &real), Some(top));
        for (fs, source) in [("ext4", "/dev/sdb1"), ("fuse.rclone", "proton:Documents"), ("fuse.rclone", "GoogleDrive:")] {
            assert!(!mounted_at(&mounted(&real, fs, source), &real).unwrap().is_proton(), "{fs} {source}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    const MOUNTINFO: &str = "\
22 1 0:21 / / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw\n\
40 22 0:40 / /home/u/ProtonDrive rw,nosuid shared:20 - fuse.rclone proton: rw,user_id=1000\n\
41 22 0:41 / /home/u/Proton\\040Drive rw shared:21 - nfs4 server:/x rw\n\
42 22 8:17 / /mnt/windows rw shared:22 - fuseblk /dev/sdb1 rw\n\
43 40 0:43 / /home/u/ProtonDrive/local rw shared:23 - ext4 /dev/sdc1 rw\n";

    #[test]
    fn a_folder_on_fuse_or_the_network_may_stall_and_a_disk_does_not() {
        let stalls = |p: &str| may_stall_in(MOUNTINFO, Path::new(p));
        assert!(stalls("/home/u/ProtonDrive"));
        assert!(stalls("/home/u/ProtonDrive/Documents/My Games"));
        assert!(stalls("/home/u/Proton Drive/x"), "a space in the mount point (\\040)");
        assert!(!stalls("/home/u/ProtonDriveX"), "a longer name is not inside the mount");
        assert!(!stalls("/home/u/Documents"));
        assert!(!stalls("/mnt/windows/Games"), "fuseblk is a local disk");
        assert!(!stalls("/home/u/ProtonDrive/local/a"), "a disk mounted inside the FUSE mount");
        assert_eq!(unescape_mount("a\\040b\\134c\\999"), "a b\\c\\999");
    }

    /// YGG-108: a folder in home that is a link into Proton Drive was asked like one on the disk, and the window waited for it.
    #[test]
    fn a_link_into_a_slow_drive_may_stall_too() {
        let d = std::env::temp_dir().join(format!("minos-pd-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let drive = d.join("ProtonDrive");
        std::fs::create_dir_all(d.join("Documents")).unwrap();
        let link = |to: &Path, at: &str| std::os::unix::fs::symlink(to, d.join(at)).unwrap();
        link(&drive.join("letters"), "Letters");
        link(Path::new("../Letters"), "Documents/mine");
        link(&d.join("round"), "round");
        link(&d.join("Documents"), "Docs");
        let table = format!("22 1 0:21 / / rw - btrfs /dev/sda2 rw\n{}", mounted(&drive, "fuse.rclone", "proton:"));
        let on = |p: &str| drive_in(&table, &d.join(p));
        let (disk, slow) = (Some((PathBuf::from("/"), false)), Some((drive.clone(), true)));
        for p in ["ProtonDrive", "ProtonDrive/letters/a.txt", "Letters", "Letters/a.txt", "Documents/mine/a.txt", "Docs/mine"] {
            assert_eq!(on(p), slow, "{p}");
        }
        for p in ["Documents", "Docs/not there.txt", "ProtonDrive2", "Documents/../Docs"] {
            assert_eq!(on(p), disk, "{p}");
        }
        assert_eq!(on("round"), None, "links that go round in circles lead nowhere");
        assert_eq!(drive_in(&table, &this_pc()), None, "no folder on a disk");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_size_count_skips_network_cloud_and_kernel_mounts() {
        let info = format!("{MOUNTINFO}50 22 0:5 / /proc rw - proc proc rw\n51 22 0:6 / /sys rw - sysfs sysfs rw\n");
        let skips = count_skips_in(&info);
        assert_eq!(
            skips,
            ["/home/u/ProtonDrive", "/home/u/Proton Drive", "/proc", "/sys"].map(PathBuf::from).to_vec(),
            "not the root, not fuseblk, not a local disk inside the FUSE mount"
        );
        assert!(may_stall_in(&info, Path::new("/home/u/ProtonDrive/x")));
        assert!(!may_stall_in(&info, Path::new("/home/u")));
    }

    #[test]
    fn a_disks_size_comes_from_statvfs() {
        let (total, free) = space(Path::new("/")).unwrap();
        assert!(total > 0 && free <= total);
        assert!(space(Path::new("/does/not/exist")).is_none());
    }
}
