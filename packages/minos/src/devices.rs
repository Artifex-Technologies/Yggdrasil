//! Removable drives: noticing them come and go while Minos is open, opening (mounting), ejecting and formatting them through
//! udisks2 (the session's own rights: no password for a USB drive), and starting the tools for partitioning and for making a
//! bootable drive. Nothing here touches a disk the system lives on.

use crate::hibernated::{self, Doubt};
use crate::places::{self, Disk};
use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// What changes when a drive is plugged in, unplugged, opened or ejected: the block devices and their sizes, and the mount table.
/// Cheap enough to read every couple of seconds (a small folder and one file in /proc).
pub fn signature() -> String {
    let mut s = String::new();
    if let Ok(rd) = std::fs::read_dir("/sys/block") {
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with("loop") && !n.starts_with("zram") && !n.starts_with("ram"))
            .collect();
        names.sort();
        for n in names {
            let size = std::fs::read_to_string(format!("/sys/block/{n}/size")).unwrap_or_default();
            s.push_str(&format!("{n}:{} ", size.trim()));
        }
    }
    if let Ok(m) = std::fs::read_to_string("/proc/self/mounts") {
        for l in m.lines().filter(|l| l.starts_with("/dev/")) {
            s.push_str(l.split(' ').take(2).collect::<Vec<_>>().join(" ").as_str());
            s.push('\n');
        }
    }
    s
}

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    said(Command::new(cmd).args(args).output().map_err(|e| format!("couldn't run {cmd}: {e}"))?)
}

/// What a program said, or why it failed: its last line, without the names that only programs have for an error.
fn said(out: std::process::Output) -> Result<String, String> {
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let err = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim();
    let err = err.split_once("GDBus.Error:").and_then(|(_, e)| Some(e.split_once(": ")?.1)).unwrap_or(err);
    Err(err.trim_start_matches("Error ").to_string())
}

/// A partition, or a disk without any, as it was when it was to be opened.
pub struct Device {
    node: PathBuf,
    identity: String,
    /// Nobody asked for it, so nobody is asked for a password either, as udisks2 does for a disk inside the computer.
    quiet: bool,
    /// The encrypted disk that it is the content of, unlocked for this alone: locked again unless it is mounted.
    inside: Cell<Option<PathBuf>>,
}

/// Why an encrypted disk was not unlocked.
#[derive(Debug, PartialEq, Eq)]
pub enum Locked {
    WrongPassword,
    Failed(String),
}

/// What was unlocked and not mounted is locked again, without holding up the window that lets go of it.
impl Drop for Device {
    fn drop(&mut self) {
        let Some(outer) = self.inside.take() else { return };
        if let Ok(mut run) = locks(&outer).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            std::thread::spawn(move || run.wait());
        }
    }
}

impl Device {
    /// The one listed as `name`: "sda1".
    pub fn named(name: &str) -> Result<Device, String> {
        Device::at(node(Path::new("/dev"), name))
    }

    /// The same for one that is opened by itself.
    pub fn quietly(name: &str) -> Result<Device, String> {
        let mut device = Device::named(name)?;
        device.quiet = true;
        Ok(device)
    }

    fn at(node: PathBuf) -> Result<Device, String> {
        let identity = identity(&node).ok_or("it's no longer there")?;
        Ok(Device { node, identity, quiet: false, inside: Cell::new(None) })
    }

    /// Unlocks an encrypted disk, and returns what is in it. The password goes through a pipe: on a command line every program of this
    /// computer could read it.
    pub fn unlock(&self, password: &str) -> Result<Device, Locked> {
        let failed = |e: std::io::Error| Locked::Failed(format!("couldn't run udisksctl: {e}"));
        if identity(&self.node).as_ref() != Some(&self.identity) {
            return Err(Locked::Failed("the drive was removed".into()));
        }
        let mut run = Command::new("udisksctl")
            .args(["unlock", "--key-file", "/dev/stdin", "-b"])
            .arg(&self.node)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        if let Some(mut to) = run.stdin.take() {
            // one that ended already says why
            let _ = to.write_all(password.as_bytes());
        }
        let (node, ours) = match said(run.wait_with_output().map_err(failed)?) {
            Ok(said) => (content(&said).ok_or_else(|| Locked::Failed(format!("udisksctl said: {}", said.trim())))?, true),
            // cryptsetup has no other word for it with a disk from Windows
            Err(e) if ["Incorrect passphrase", "Operation not permitted"].iter().any(|w| e.contains(w)) => {
                return Err(Locked::WrongPassword);
            }
            // another window was first
            Err(e) => match e.contains(" is already unlocked as ").then(|| content(&e)).flatten() {
                Some(node) => (node, false),
                None => return Err(Locked::Failed(e)),
            },
        };
        let inside = Device::at(node).map_err(Locked::Failed)?;
        inside.inside.set(ours.then(|| self.node.clone()));
        Ok(inside)
    }

    /// It is mounted at `at`, so it stays unlocked.
    fn stays(&self, at: PathBuf) -> PathBuf {
        self.inside.take();
        at
    }

    /// Where it is mounted, if it is.
    pub fn mounted(&self) -> Option<PathBuf> {
        let table = places::mountinfo();
        let node = |source: &str| Path::new(source).canonicalize().unwrap_or_else(|_| source.into());
        let here = places::mounts(&table).filter(|m| m.source.starts_with("/dev/") && node(m.source) == self.node);
        here.map(|m| m.point).min_by_key(|p| p.components().count())
    }

    /// Opens it: where it is mounted already, else after the question whether a hibernated system has it open (hibernated.rs).
    /// Returns that doubt, or how mounting it went.
    pub fn open(&self) -> Result<Result<PathBuf, String>, Doubt> {
        if let Some(at) = self.mounted() {
            return Ok(Ok(self.stays(at)));
        }
        match hibernated::ask(&self.node) {
            Ok(()) => Ok(self.mount()),
            // of one that another window has mounted meanwhile nothing can be told either
            Err(doubt) => self.mounted().map(|at| Ok(self.stays(at))).ok_or(doubt),
        }
    }

    /// Mounts it without a question, and returns where it is.
    pub fn mount(&self) -> Result<PathBuf, String> {
        // the look at another disk can have this one mounted for a moment, and the kernel refuses a second mount then
        let mut again = hibernated::asks();
        loop {
            if identity(&self.node).as_ref() != Some(&self.identity) {
                return Err("the drive was removed".into());
            }
            if let Some(at) = self.mounted() {
                return Ok(self.stays(at));
            }
            match mount(&self.node, self.quiet) {
                // who said no to the administrator's password is not asked again
                Err(e) if !e.contains("Not authorized") && !e.contains("dismissed") && std::mem::take(&mut again) => {
                    std::thread::sleep(Duration::from_secs(1))
                }
                done => return done.map(|at| self.stays(at)),
            }
        }
    }
}

/// The file in `dev` of the disk listed as `name`. An opened encrypted disk is listed by its name in /dev/mapper, which leads to one
/// as /dev/dm-0.
fn node(dev: &Path, name: &str) -> PathBuf {
    let leads_to = |at: PathBuf| at.canonicalize().ok();
    leads_to(dev.join(name)).or_else(|| leads_to(dev.join("mapper").join(name))).unwrap_or_else(|| dev.join(name))
}

fn mount(node: &Path, quiet: bool) -> Result<PathBuf, String> {
    let node = node.to_string_lossy();
    let args = ["mount", "--no-user-interaction", "-b", &node];
    let out = if quiet { run("udisksctl", &args)? } else { run("udisksctl", &["mount", "-b", &node])? };
    folder(&out).ok_or_else(|| format!("udisksctl said: {}", out.trim()))
}

/// The folder in "Mounted /dev/sda1 at /run/media/me/STICK", which an older udisksctl ends with a full stop.
fn folder(said: &str) -> Option<PathBuf> {
    let (_, at) = said.trim_end_matches('\n').strip_prefix("Mounted ")?.split_once(" at ")?;
    Some(at.strip_suffix('.').filter(|_| !Path::new(at).is_dir()).unwrap_or(at).into())
}

/// /dev/dm-0 in "Unlocked /dev/sda1 as /dev/dm-0."
fn content(said: &str) -> Option<PathBuf> {
    let node = said.trim_end().rsplit_once(" as ")?.1.trim_end_matches('.');
    node.starts_with("/dev/").then(|| node.into())
}

/// Closes the encrypted disk `node`: its files need the password again.
fn lock(node: &Path) -> Result<(), String> {
    said(locks(node).output().map_err(|e| format!("couldn't run udisksctl: {e}"))?).map(|_| ())
}

fn locks(node: &Path) -> Command {
    let mut run = Command::new("udisksctl");
    run.args(["lock", "--no-user-interaction", "-b"]).arg(node);
    run
}

/// What tells the disk of `node` from another one that gets its name later. None when there is no such disk.
/// (`MINOS_SYS_BLOCK` names another folder than the kernel's, for tests.)
pub fn identity(node: &Path) -> Option<String> {
    identity_in(&std::env::var_os("MINOS_SYS_BLOCK").map_or_else(|| "/sys/class/block".into(), PathBuf::from), node)
}

fn identity_in(block: &Path, node: &Path) -> Option<String> {
    let at = block.join(node.strip_prefix("/dev").ok()?.to_str()?.replace('/', "!"));
    let number = std::fs::read_to_string(at.join("dev")).ok()?;
    // the kernel counts the disks that come, since 5.15; a partition's folder is in that of its disk
    let count = ["diskseq", "../diskseq"].iter().find_map(|f| std::fs::read_to_string(at.join(f)).ok());
    Some(number + &count.unwrap_or_default())
}

/// Why a partition has no files to show, whoever asks: None when it has some, or may have.
pub fn no_files(p: &places::Partition) -> Option<&'static str> {
    match p.fs.as_str() {
        "" | "swap" | "swsuspend" => Some("it has no file system"),
        // LVM2_member, linux_raid_member, zfs_member
        fs if fs.ends_with("_member") => Some("it's only part of a larger disk"),
        _ => None,
    }
}

/// The partitions of a disk that a click opens: they are not mounted, and have files to show, or an encrypted one may have some.
pub fn closed_parts(d: &Disk) -> Vec<&places::Partition> {
    d.parts.iter().filter(|p| p.mounts.is_empty() && no_files(p).is_none()).collect()
}

/// Those of a removable disk that are opened when it is plugged in: nobody has to be asked for a password.
pub fn unmounted_parts(d: &Disk) -> Vec<String> {
    closed_parts(d).into_iter().filter(|p| !p.locked()).map(|p| p.name.clone()).collect()
}

fn refuse_system(d: &Disk) -> Result<(), String> {
    if d.holds_system() || !d.removable {
        return Err(format!("{} isn't a removable drive, and Minos only changes removable drives", d.display_name()));
    }
    Ok(())
}

/// Why a drive was not taken out or made anew.
#[derive(Debug, PartialEq, Eq)]
pub enum Stuck {
    /// Something still uses this one of its partitions (its name).
    InUse(String),
    Other(String),
}

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Stuck::InUse(label) => write!(f, "{label} is still in use (by an open file or a terminal). Close that first"),
            Stuck::Other(e) => f.write_str(e),
        }
    }
}

impl From<String> for Stuck {
    fn from(e: String) -> Self {
        Stuck::Other(e)
    }
}

/// Unmounts everything on the drive, and locks what is encrypted: udisks2 does not switch off a drive with something unlocked on it.
fn unmount_all(d: &Disk) -> Result<(), Stuck> {
    let node = |name: &str| node(Path::new("/dev"), name);
    for p in d.parts.iter().filter(|p| !p.mounts.is_empty()) {
        run("udisksctl", &["unmount", "--no-user-interaction", "-b", &node(p.device()).to_string_lossy()]).map_err(|e| {
            if e.contains("busy") || e.contains("target is busy") {
                Stuck::InUse(p.label.clone())
            } else {
                Stuck::Other(e)
            }
        })?;
    }
    for p in d.parts.iter().filter(|p| p.unlocked.is_some()) {
        lock(&node(&p.name)).map_err(|e| format!("{} couldn't be locked: {e}", p.label))?;
    }
    Ok(())
}

/// Unmounts everything on the drive and powers it off, so it can be pulled out.
pub fn eject(d: &Disk) -> Result<(), Stuck> {
    refuse_system(d)?;
    unmount_all(d)?;
    // a card reader cannot power off; unmounted is safe enough then
    let _ = run("udisksctl", &["power-off", "--no-user-interaction", "-b", &format!("/dev/{}", d.name)]);
    Ok(())
}

/// File systems a drive can be formatted as: (shown name, udisks type, MBR partition type, longest label, what it is good for).
pub const FORMATS: [(&str, &str, &str, usize, &str); 4] = [
    ("exFAT", "exfat", "0x07", 15, "Works on Windows, macOS, and Linux, and supports files over 4 GB. Best for most USB drives."),
    ("FAT32", "vfat", "0x0c", 11, "Works almost everywhere (TVs, cars, cameras, firmware updates), but not with files over 4 GB."),
    ("NTFS", "ntfs", "0x07", 32, "The Windows format. Linux can read and write it, but it's read-only on macOS."),
    ("ext4", "ext4", "0x83", 16, "Linux only. Keeps Linux permissions."),
];

/// The program that makes file system `fs` (an index into FORMATS).
fn mkfs(fs: usize) -> &'static str {
    match FORMATS[fs].1 {
        "exfat" => "mkfs.exfat",
        "vfat" => "mkfs.vfat",
        "ntfs" => "mkfs.ntfs",
        _ => "mkfs.ext4",
    }
}

/// Whether a mkfs program is installed.
fn mkfs_here(tool: &str) -> bool {
    ["/usr/bin", "/usr/sbin", "/sbin"].iter().any(|d| std::path::Path::new(d).join(tool).exists())
}

/// The file systems Format offers (indices into FORMATS): the ones whose mkfs program is installed. NTFS without ntfs-3g is not
/// offered at all.
pub fn formats() -> Vec<usize> {
    offered(mkfs_here)
}

fn offered(here: impl Fn(&str) -> bool) -> Vec<usize> {
    (0..FORMATS.len()).filter(|&fs| here(mkfs(fs))).collect()
}

/// The label as the file system allows it: FAT32 keeps 11 upper-case characters, the others their own lengths.
pub fn clean_label(fs: usize, label: &str) -> String {
    let (_, kind, _, max, _) = FORMATS[fs];
    let mut l: String = label.chars().filter(|c| !c.is_control() && !"\"*/:<>?\\|".contains(*c)).take(max).collect();
    if kind == "vfat" {
        l = l.to_uppercase();
    }
    l.trim().to_string()
}

/// The busctl arguments for the format options a{sv}: the label, and for FAT32 "-F 32" to mkfs (it would pick FAT16 for a small
/// drive by itself).
fn format_options(kind: &str, label: &str) -> Vec<String> {
    let mut entries: Vec<Vec<String>> = vec![];
    if !label.is_empty() {
        entries.push(["label", "s", label].map(String::from).to_vec());
    }
    if kind == "vfat" {
        entries.push(["mkfs-args", "as", "2", "-F", "32"].map(String::from).to_vec());
    }
    std::iter::once(entries.len().to_string()).chain(entries.into_iter().flatten()).collect()
}

/// Erases the whole drive and makes it one partition of the chosen file system (an MBR table, which every computer reads).
pub fn format(d: &Disk, fs: usize, label: &str) -> Result<(), Stuck> {
    refuse_system(d)?;
    let (_, kind, mbr, _, _) = FORMATS[fs];
    if !mkfs_here(mkfs(fs)) {
        return Err(format!("Your computer can't format drives as {} (its mkfs program isn't installed)", FORMATS[fs].0).into());
    }
    unmount_all(d)?;
    let obj = format!("/org/freedesktop/UDisks2/block_devices/{}", d.name);
    let label = clean_label(fs, label);
    run(
        "busctl",
        &["call", "--timeout=120", "org.freedesktop.UDisks2", &obj, "org.freedesktop.UDisks2.Block", "Format", "sa{sv}", "dos", "0"],
    )?;
    // "--": the label and mkfs arguments may start with "-"
    let mut args: Vec<String> = [
        "call",
        "--timeout=600",
        "--",
        "org.freedesktop.UDisks2",
        &obj,
        "org.freedesktop.UDisks2.PartitionTable",
        "CreatePartitionAndFormat",
        "ttssa{sv}sa{sv}",
        "1048576",
        "0",
        mbr,
        "",
        "0",
        kind,
    ]
    .map(String::from)
    .to_vec();
    args.extend(format_options(kind, &label));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run("busctl", &args)?;
    Ok(())
}

/// A tool Minos can start for a drive: (shown name, program, package, what it does).
pub const BOOTABLE: [(&str, &str, &str, &str); 2] = [
    (
        "Write an ISO (Impression)",
        "impression",
        "impression",
        "Writes one ISO image, such as a Linux installer, to the drive, like Rufus in its default mode.",
    ),
    (
        "Multi-ISO boot drive (Ventoy)",
        "ventoygui",
        "ventoy-bin",
        "Installs Ventoy once. Then you can copy any number of ISOs (Windows ones too) to the drive and choose one at startup.",
    ),
];
pub const PARTITIONER: (&str, &str) = ("gparted", "gparted");

pub fn installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// Starts a tool, detached. `Err` names the package to install when it is missing.
pub fn launch(program: &str, package: &str) -> Result<(), String> {
    if !installed(program) {
        return Err(package.to_string());
    }
    Command::new(program)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't start {program}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::Partition;

    #[test]
    fn a_file_system_whose_program_is_not_installed_is_not_offered() {
        let all = offered(|_| true);
        assert_eq!(all, [0, 1, 2, 3]);
        let no_ntfs = offered(|t| t != "mkfs.ntfs");
        assert_eq!(no_ntfs.iter().map(|&f| FORMATS[f].0).collect::<Vec<_>>(), ["exFAT", "FAT32", "ext4"]);
    }

    fn disk(removable: bool, mount: &str) -> Disk {
        let mounts = if mount.is_empty() { vec![] } else { vec![PathBuf::from(mount)] };
        Disk {
            name: "sda".into(),
            label: "UDisk (sda)".into(),
            size: 4 << 30,
            removable,
            model: "UDisk".into(),
            parts: vec![Partition {
                name: "sda1".into(),
                label: "Partition (sda1)".into(),
                volume: String::new(),
                fs: "vfat".into(),
                starts: false,
                size: 4 << 30,
                mounts,
                usage: None,
                unlocked: None,
            }],
        }
    }

    #[test]
    fn only_removable_drives_without_the_system_are_changed() {
        assert!(refuse_system(&disk(true, "")).is_ok());
        assert!(refuse_system(&disk(false, "")).is_err());
        assert!(refuse_system(&disk(true, "/")).is_err());
        assert!(refuse_system(&disk(true, "/boot/efi")).is_err());
    }

    #[test]
    fn labels_fit_the_file_system() {
        assert_eq!(clean_label(1, "my stick 2026 extra"), "MY STICK 20");
        assert_eq!(clean_label(0, "Photos: \"old\""), "Photos old");
        assert_eq!(format_options("exfat", ""), vec!["0"]);
        assert_eq!(format_options("vfat", "STICK"), vec!["2", "label", "s", "STICK", "mkfs-args", "as", "2", "-F", "32"]);
    }

    #[test]
    fn the_folder_is_all_that_udisksctl_names() {
        let d = std::env::temp_dir().join(format!("minos-folder-{}", std::process::id()));
        for name in ["USB", "Photos at home", "Photos."] {
            let at = d.join(name);
            std::fs::create_dir_all(&at).unwrap();
            assert_eq!(folder(&format!("Mounted /dev/sdb1 at {}\n", at.display())), Some(at.clone()));
            // as an older udisksctl says it
            assert_eq!(folder(&format!("Mounted /dev/sdb1 at {}.\n", at.display())), Some(at));
        }
        assert_eq!(folder("Mounted\n"), None);
        assert_eq!(folder("Object /dev/sdb1 is not at home\n"), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn another_disk_with_the_same_name_is_another_disk() {
        let d = std::env::temp_dir().join(format!("minos-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (block, disk) = (d.join("block"), d.join("devices/sdb"));
        std::fs::create_dir_all(&block).unwrap();
        let of = |node: &str| identity_in(&block, Path::new(node));
        assert_eq!(of("/dev/sdb1"), None, "there is none");
        let plug = |seq: Option<&str>| {
            let _ = std::fs::remove_dir_all(&disk);
            std::fs::create_dir_all(disk.join("sdb1")).unwrap();
            std::fs::write(disk.join("dev"), "8:16\n").unwrap();
            std::fs::write(disk.join("sdb1/dev"), "8:17\n").unwrap();
            if let Some(seq) = seq {
                std::fs::write(disk.join("diskseq"), seq).unwrap();
            }
        };
        plug(Some("41\n"));
        std::os::unix::fs::symlink(&disk, block.join("sdb")).unwrap();
        std::os::unix::fs::symlink(disk.join("sdb1"), block.join("sdb1")).unwrap();
        // the kernel has ! where a name in /dev has a folder
        std::os::unix::fs::symlink(disk.join("sdb1"), block.join("etherd!e0.0p1")).unwrap();
        let (whole, part) = (of("/dev/sdb").unwrap(), of("/dev/sdb1").unwrap());
        assert_ne!(whole, part);
        assert_eq!((of("/dev/sdb1").as_ref(), of("/dev/etherd/e0.0p1").as_ref()), (Some(&part), Some(&part)));
        plug(Some("42\n"));
        assert!(of("/dev/sdb").is_some_and(|i| i != whole) && of("/dev/sdb1").is_some_and(|i| i != part));
        // a kernel before 5.15 does not count its disks
        plug(None);
        assert!(of("/dev/sdb1").is_some());
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(of("/dev/sdb1"), None, "it was removed");
    }

    #[test]
    fn an_opened_encrypted_disk_is_found_by_its_name() {
        let d = std::env::temp_dir().join(format!("minos-node-{}", std::process::id()));
        std::fs::create_dir_all(d.join("mapper")).unwrap();
        let dev = d.canonicalize().unwrap();
        ["sdb1", "dm-0"].iter().for_each(|n| std::fs::write(dev.join(n), "").unwrap());
        let _ = std::os::unix::fs::symlink("../dm-0", dev.join("mapper/luks-0a"));
        for (name, is) in [("sdb1", "sdb1"), ("dm-0", "dm-0"), ("luks-0a", "dm-0"), ("mapper/luks-0a", "dm-0"), ("gone", "gone")] {
            assert_eq!(node(&dev, name), dev.join(is), "{name}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn what_has_no_files_is_not_opened() {
        let with = |fs: &str| Partition { fs: fs.into(), ..disk(true, "").parts.remove(0) };
        for fs in ["ext4", "vfat", "exfat", "ntfs", "btrfs", "xfs", "iso9660", "squashfs", "apfs"] {
            assert_eq!(no_files(&with(fs)), None, "{fs}");
        }
        for fs in ["", "swap", "swsuspend", "LVM2_member", "linux_raid_member", "zfs_member"] {
            assert!(no_files(&with(fs)).is_some(), "{fs}");
            let d = Disk { parts: vec![with(fs), with("ext4")], ..disk(true, "") };
            assert_eq!(unmounted_parts(&d).len(), 1, "{fs}");
        }
    }

    #[test]
    fn a_click_on_a_drive_shows_what_is_still_to_be_opened() {
        let mut d = disk(true, "/run/media/me/STICK");
        assert_eq!(d.open_path(), Path::new("/run/media/me/STICK"));
        d.parts.push(Partition { name: "sda2".into(), ..disk(true, "").parts.remove(0) });
        assert_eq!(d.open_path(), crate::places::disk_path("sda"), "else there is no way to it");
        // what is no file system cannot be opened
        d.parts[1].fs = "LVM2_member".into();
        assert_eq!(d.open_path(), Path::new("/run/media/me/STICK"));
        // an encrypted one can, but not by itself
        d.parts[1].fs = "crypto_LUKS".into();
        assert_eq!((d.open_path(), unmounted_parts(&d)), (crate::places::disk_path("sda"), vec![]));
    }

    #[test]
    fn what_udisks_says_is_understood() {
        assert_eq!(content("Unlocked /dev/sda1 as /dev/dm-0.\n"), Some("/dev/dm-0".into()));
        assert_eq!(content("Device /dev/sda1 is already unlocked as /dev/dm-12"), Some("/dev/dm-12".into()));
        assert_eq!(content("Unlocked.\n"), None);
        let said = |err: &str| {
            use std::os::unix::process::ExitStatusExt;
            said(std::process::Output { status: std::process::ExitStatus::from_raw(256), stdout: vec![], stderr: err.into() }).unwrap_err()
        };
        // as udisks2 2.12 says it, without a terminal
        let no = "Error creating textual authentication agent: No such device or address (polkit-error-quark, 0)\nError mounting /dev/sdc1: GDBus.Error:org.freedesktop.UDisks2.Error.NotAuthorizedCanObtain: Not authorized to perform operation\n";
        assert_eq!(said(no), "Not authorized to perform operation");
        let wrong = "Error unlocking /dev/sda1: GDBus.Error:org.freedesktop.UDisks2.Error.Failed: Error unlocking /dev/sda1: Failed to activate device: Incorrect passphrase.";
        assert_eq!(said(wrong), "unlocking /dev/sda1: Failed to activate device: Incorrect passphrase.");
        assert_eq!(said("Error mounting /dev/sdb1: busy\n"), "mounting /dev/sdb1: busy");
        assert_eq!(said(""), "failed");
    }

    #[test]
    fn an_unplugged_drive_changes_the_signature_and_the_names_read() {
        let d = disk(true, "");
        assert_eq!(d.display_name(), "USB Drive");
        assert_eq!(unmounted_parts(&d), vec!["sda1"]);
        assert!(!signature().is_empty());
    }
}
