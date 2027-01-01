//! When a copy is safe on the drive it went to.
//!
//! A program that writes a file only hands it to the kernel, which puts it on the drive some time in the next half minute. Until
//! then it is gone when the power fails or the drive is pulled out. A flush comes back once everything written before it is on
//! the drive, or with the error that kept it from getting there; a transfer (fileops.rs) deletes no original before that.
//!
//! A flush cannot be interrupted, and a drive that hangs never answers one, so it runs on a thread of its own ([`wait`]).

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use yggdrasil_trash::turn::Turn;

use crate::{cloud, fileops, places, tagged, trash};

/// What a copy goes to, which says when it is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A disk that stays in the computer: a copy is done when it is made. Only what deletes something waits for the disk: a move,
    /// and a copy over another file. A folder that a program keeps on the computer's disks (gocryptfs, mergerfs) is one too.
    Fixed,
    /// A stick, a card or another drive with an Eject button: nothing is done before it is on it.
    Removable,
    /// A network or cloud folder. A flush there waits for the network, so there is none: the server has a file when closing it
    /// went well.
    Far,
}

/// Where things are put.
pub struct Place {
    pub kind: Kind,
    /// Open on the file system to flush, from before the first write on it, so that a flush tells of every failure since. None
    /// for a [`Kind::Far`] place, which has none to flush, and where no folder may be read.
    pub at: Option<Arc<File>>,
}

/// What a flush is to put on the drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The one open file; of a folder the names in it.
    This,
    /// Everything on its file system.
    All,
}

/// What a transfer asks of the drives. The tests have stand-ins: no test can pull out a stick.
pub trait Drive: Send + Sync {
    fn place(&self, dir: &Path) -> Place;
    /// Moves a file or folder in one step, in the turn on the drive it goes to, over a file that is there only when `over`. An error
    /// when that cannot be done, such as between two drives.
    fn rename(&self, turn: &Turn, from: &Path, to: &Path, over: bool) -> io::Result<()>;
    fn flush(&self, what: What, at: &File) -> io::Result<()>;
}

/// The computer's own drives.
pub struct Drives;

impl Drive for Drives {
    fn place(&self, dir: &Path) -> Place {
        let mountinfo = places::mountinfo();
        let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let kind = kind_in(&mountinfo, &real, &places::disks);
        // rclone answers at once and keeps a file on this computer until it is uploaded: that copy is the one to be sure of
        let rclone = kind == Kind::Far && places::mount_of(&mountinfo, &real).is_some_and(|m| m.fstype == "fuse.rclone");
        let at = match kind {
            Kind::Far if rclone => cloud::cache_root().and_then(|c| File::open(c).ok()),
            Kind::Far => None,
            // one that may be written to but not listed cannot be opened; one above it on the same file system does as well
            _ => {
                let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
                let own = dev(&real);
                real.ancestors().take_while(|p| dev(p) == own).find_map(|p| File::open(p).ok())
            }
        };
        Place { kind, at: at.map(Arc::new) }
    }

    fn rename(&self, turn: &Turn, from: &Path, to: &Path, over: bool) -> io::Result<()> {
        if over {
            std::fs::rename(from, to)?;
            tagged::moved(from, to);
            Ok(())
        } else {
            fileops::rename_in(turn, from, to)
        }
    }

    fn flush(&self, what: What, at: &File) -> io::Result<()> {
        sync(what, at)?;
        if kept_by_a_program(at)? {
            let mountinfo = std::fs::read_to_string("/proc/self/mountinfo")?;
            // SAFETY: both always succeed
            let (user, all) = (unsafe { libc::geteuid() }, || unsafe { libc::sync() });
            flush_below(&trash::tops(&mountinfo).0, keeper(&mountinfo, at.metadata()?.dev()) == Some(user), &all)?;
        }
        Ok(())
    }
}

pub(crate) fn sync(what: What, at: &File) -> io::Result<()> {
    if what == What::All {
        // SAFETY: a descriptor that is held open
        if unsafe { libc::syncfs(at.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // after syncfs too: a FAT drive is told to empty its own memory only here
    match at.sync_all() {
        // a file system that cannot do this for a folder; syncfs did
        Err(e) if what == What::All && e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        r => r,
    }
}

/// What kind of file system an open file is on.
fn file_system(at: &File) -> io::Result<libc::__fsword_t> {
    let mut s = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: a descriptor that is held open; `s` is read only when fstatfs has filled it
    unsafe {
        if libc::fstatfs(at.as_raw_fd(), s.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(s.assume_init().f_type)
    }
}

/// Whether an open file is in a folder that a program keeps (FUSE), and not on a drive of its own (NTFS through ntfs-3g).
pub(crate) fn kept_by_a_program(at: &File) -> io::Result<bool> {
    Ok(file_system(at)? == libc::FUSE_SUPER_MAGIC && libc::major(at.metadata()?.dev()) == 0)
}

/// Whether the drive that an open file or folder is on keeps rights. On a stick from Windows everything has the same ones.
pub(crate) fn keeps_rights(at: &File) -> bool {
    const EXFAT: libc::__fsword_t = 0x2011_bab0;
    const NTFS3: libc::__fsword_t = 0x7366_746e;
    match file_system(at) {
        Ok(libc::MSDOS_SUPER_MAGIC | EXFAT | NTFS3) | Err(_) => false,
        // ntfs-3g has a drive of its own
        Ok(libc::FUSE_SUPER_MAGIC) => kept_by_a_program(at).unwrap_or(false),
        Ok(_) => true,
    }
}

/// Gives the new file `to` what is in `from` without copying it: both then stand on the same place on the drive until one of them is
/// changed (btrfs, XFS). False where that cannot be, and nothing has happened.
pub(crate) fn share(from: &File, to: &File) -> bool {
    // SAFETY: two descriptors that are held open
    unsafe { libc::ioctl(to.as_raw_fd(), libc::FICLONE as _, from.as_raw_fd()) == 0 }
}

/// Has the disks at `tops` write out, for a folder that a program keeps: it has everything now, and wrote it to one of them, of which
/// the kernel knows nothing here. `own`: this user runs it.
///
/// A disk whose top folder this user may not list cannot be asked. The program can still have written there: it may be another
/// user's, or know a folder further down. Then `all` is called, which is sync(2) for every disk there is. That one tells of no
/// error, so that a disk which fails in this very moment is not heard of; and it waits for a network folder that does not answer, as
/// long as that takes or until Cancel ([`wait`]), when the originals stay. Without it they would go while their copies are in memory.
fn flush_below(tops: &[PathBuf], own: bool, all: &dyn Fn()) -> io::Result<()> {
    let mut unasked = false;
    for top in tops {
        match File::open(top) {
            Ok(disk) => sync(What::All, &disk)?,
            // unmounted by now, or this user's program cannot get there either
            Err(e) if e.kind() == io::ErrorKind::NotFound || (own && !may_pass(top)) => {}
            Err(_) => unasked = true,
        }
    }
    if unasked {
        all();
    }
    Ok(())
}

/// Whether this user may go through the folder `dir` to one that is in it.
fn may_pass(dir: &Path) -> bool {
    // SAFETY: a NUL-terminated string that outlives the call
    CString::new(dir.as_os_str().as_bytes()).is_ok_and(|dir| unsafe { libc::access(dir.as_ptr(), libc::X_OK) } == 0)
}

/// Who runs the program that keeps the folder with the device number `dev`.
fn keeper(mountinfo: &str, dev: u64) -> Option<u32> {
    let dev = format!("{}:{}", libc::major(dev), libc::minor(dev));
    places::mounts(mountinfo).find(|m| m.dev == dev)?.user
}

/// What kind of place `dir` is on: Far by its file system, Removable when it is mounted from a drive that the sidebar shows with an
/// Eject button.
pub(crate) fn kind_in(mountinfo: &str, dir: &Path, disks: &dyn Fn() -> Vec<places::Disk>) -> Kind {
    let Some(mount) = places::mount_of(mountinfo, dir) else { return Kind::Fixed };
    if places::network_fs(mount.fstype) {
        return Kind::Far;
    }
    let holds = |d: &places::Disk| d.parts.iter().any(|p| p.mounts.contains(&mount.point));
    if mount.source.starts_with("/dev/") && disks().iter().any(|d| d.ejectable() && holds(d)) {
        return Kind::Removable;
    }
    // an encrypted folder (gocryptfs, CryFS) goes with the drive that its files are on
    let kept_at = places::unescape_mount(mount.source.strip_prefix("cryfs@").unwrap_or(mount.source));
    if !mount.fstype.starts_with("fuse.") || !kept_at.starts_with('/') {
        return Kind::Fixed;
    }
    // without its own line, so that this comes to an end
    let others: Vec<&str> = mountinfo.lines().filter(|l| places::mounts(l).all(|m| m.point != mount.point)).collect();
    match kind_in(&others.join("\n"), Path::new(&kept_at), disks) {
        Kind::Removable => Kind::Removable,
        _ => Kind::Fixed,
    }
}

/// Runs `flush` on a thread of its own and waits for it. None when `gave_up` says so before it is done: that thread then stays
/// until the drive answers, and nothing else does.
pub fn wait(gave_up: impl Fn() -> bool, flush: impl FnOnce() -> io::Result<()> + Send + 'static) -> Option<io::Result<()>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(flush());
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(r) => return Some(r),
            Err(RecvTimeoutError::Disconnected) => return Some(Err(io::Error::other("the drive couldn't be checked"))),
            Err(RecvTimeoutError::Timeout) if gave_up() => return None,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = "\
22 1 0:21 / / rw shared:1 - btrfs /dev/nvme0n1p2 rw\n\
23 22 0:21 / /home rw shared:1 - btrfs /dev/nvme0n1p2 rw\n\
40 23 0:40 / /home/u/ProtonDrive rw shared:20 - fuse.rclone proton: rw\n\
41 23 0:41 / /home/u/Server rw shared:21 - nfs4 server:/x rw\n\
42 22 8:17 / /run/media/u/MY\\040STICK rw shared:22 - vfat /dev/sdb1 rw\n\
43 22 8:33 / /run/media/u/Backup rw shared:23 - fuseblk /dev/sdc1 rw\n\
44 22 8:1 / /mnt/data rw shared:24 - ext4 /dev/sda1 rw\n\
45 22 0:50 / /tmp rw shared:25 - tmpfs tmpfs rw\n\
46 23 0:51 / /home/u/Vault rw shared:26 - fuse.gocryptfs /home/u/.vault rw\n\
47 23 0:52 / /home/u/Pool rw shared:27 - fuse.mergerfs a:b rw\n\
48 23 0:53 / /home/u/Odd rw shared:28 - fuse odd rw\n\
49 23 0:54 / /home/u/Host rw shared:29 - fuse.sshfs host:/x rw\n";

    /// YGG-575: an encrypted folder is as safe as the drive its files are on.
    #[test]
    fn an_encrypted_folder_on_a_stick_goes_with_the_stick() {
        let disks = || places::parse_lsblk(LSBLK, &|_| None);
        let kind = |line: &str, p: &str| kind_in(&format!("{MOUNTS}{line}\n"), Path::new(p), &disks);
        let gocryptfs = "60 22 0:60 / /home/u/Open rw shared:30 - fuse.gocryptfs /run/media/u/MY\\040STICK/safe rw";
        let cryfs = "60 22 0:60 / /home/u/Open rw shared:30 - fuse.cryfs cryfs@/run/media/u/MY\\040STICK/safe rw";
        assert_eq!(kind(gocryptfs, "/home/u/Open/letters"), Kind::Removable);
        assert_eq!(kind(cryfs, "/home/u/Open"), Kind::Removable);
        // a folder that is said to be in itself, and one on a server
        assert_eq!(kind("60 22 0:60 / /home/u/Open rw - fuse.gocryptfs /home/u/Open/x rw", "/home/u/Open"), Kind::Fixed);
        assert_eq!(kind("60 22 0:60 / /home/u/Open rw - fuse.gocryptfs /home/u/Server/x rw", "/home/u/Open"), Kind::Fixed);
    }

    const LSBLK: &str = r#"{"blockdevices":[
      {"name":"nvme0n1","type":"disk","size":9,"rm":false,"children":[{"name":"nvme0n1p2","size":9,"mountpoints":["/home","/"]}]},
      {"name":"sda","type":"disk","size":9,"rm":false,"tran":"sata","children":[{"name":"sda1","size":9,"mountpoints":["/mnt/data"]}]},
      {"name":"sdb","type":"disk","size":9,"rm":true,"tran":"usb","children":[{"name":"sdb1","size":9,"mountpoints":["/run/media/u/MY STICK"]}]},
      {"name":"sdc","type":"disk","size":9,"rm":false,"tran":"usb","children":[{"name":"sdc1","size":9,"mountpoints":["/run/media/u/Backup"]}]}]}"#;

    #[test]
    fn a_drive_with_an_eject_button_is_removable_and_a_network_folder_is_far() {
        let disks = || places::parse_lsblk(LSBLK, &|_| None);
        let kind = |p: &str| kind_in(MOUNTS, Path::new(p), &disks);
        assert_eq!(kind("/run/media/u/MY STICK/photos"), Kind::Removable);
        assert_eq!(kind("/run/media/u/Backup"), Kind::Removable, "a USB hard disk, NTFS by a FUSE program");
        for fixed in ["/", "/home/u/Documents", "/mnt/data/films", "/tmp/x"] {
            assert_eq!(kind(fixed), Kind::Fixed, "{fixed}");
        }
        // no disk is asked for these: lsblk is not needed to know
        let no_disks = || -> Vec<places::Disk> { panic!("asked for the disks") };
        for far in ["/home/u/ProtonDrive/a", "/home/u/Server", "/home/u/Host"] {
            assert_eq!(kind_in(MOUNTS, Path::new(far), &no_disks), Kind::Far, "{far}");
        }
        // kept by a program, but on this computer: a move there deletes too
        assert_eq!(kind("/home/u/Vault/letters"), Kind::Fixed);
        for local in ["/home/u/Pool", "/home/u/Odd"] {
            assert_eq!(kind_in(MOUNTS, Path::new(local), &no_disks), Kind::Fixed, "{local}");
        }
        assert_eq!(kind_in(MOUNTS, Path::new("/tmp"), &no_disks), Kind::Fixed);
        // a computer that runs from a USB drive: its own drive is not one to pull out
        let usb_system = || places::parse_lsblk(&LSBLK.replace("\"rm\":false,\"children\"", "\"tran\":\"usb\",\"children\""), &|_| None);
        assert_eq!(kind_in(MOUNTS, Path::new("/home/u"), &usb_system), Kind::Fixed);
    }

    #[test]
    fn a_flush_on_this_computer_works_for_a_file_and_a_folder() {
        let d = std::env::temp_dir().join(format!("minos-flush-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = File::create_new(d.join("f")).unwrap();
        let place = Drives.place(&d);
        assert_eq!(place.kind, Kind::Fixed);
        for what in [What::This, What::All] {
            Drives.flush(what, &f).unwrap();
            Drives.flush(what, place.at.as_ref().unwrap()).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A folder that things may be put into but not listed (a drop box): the drive is asked through one above it.
    #[test]
    fn a_folder_that_cannot_be_opened_is_flushed_by_one_above_it() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("minos-flush-drop-{}", std::process::id()));
        std::fs::create_dir_all(d.join("drop")).unwrap();
        let mode = |m| std::fs::set_permissions(d.join("drop"), std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o300);
        let at = Drives.place(&d.join("drop")).at;
        mode(0o700);
        std::fs::remove_dir_all(&d).unwrap();
        let at = at.expect("nothing to flush through").metadata().unwrap();
        assert_eq!(at.dev(), std::fs::metadata(std::env::temp_dir()).unwrap().dev());
    }

    /// Such a disk below a folder that a program keeps was passed over in silence, and the original of a move went.
    #[test]
    fn a_disk_that_cannot_be_asked_has_all_of_them_write_out() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("minos-flush-below-{}", std::process::id()));
        let (pass, shut, inside) = (d.join("pass"), d.join("shut"), d.join("shut/inside"));
        for dir in [&pass, &inside] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        mode(&pass, 0o311);
        mode(&shut, 0o600);
        let root = File::open(&pass).is_ok();
        let all = |tops: &[&PathBuf], own| {
            let n = std::cell::Cell::new(0);
            let tops: Vec<PathBuf> = tops.iter().map(|p| p.to_path_buf()).collect();
            flush_below(&tops, own, &|| n.set(n.get() + 1)).unwrap();
            n.get()
        };
        let (open, gone) = (d.clone(), d.join("gone"));
        let got = [
            all(&[&open, &gone], true),
            all(&[&open, &gone], false),
            all(&[&open, &pass, &open], true),
            // as /boot often is: this user's program cannot have written there, another one can
            all(&[&open, &shut, &inside], true),
            all(&[&open, &shut, &inside], false),
        ];
        mode(&pass, 0o700);
        mode(&shut, 0o700);
        std::fs::remove_dir_all(&d).unwrap();
        if root {
            return eprintln!("skipped: root may open every folder");
        }
        assert_eq!(got, [0, 0, 1, 0, 1]);
        let vault = "46 23 0:51 / /home/u/Vault rw shared:26 - fuse.gocryptfs /home/u/.vault rw,user_id=1000,group_id=1000\n";
        assert_eq!((keeper(vault, libc::makedev(0, 51)), keeper(vault, libc::makedev(0, 5))), (Some(1000), None));
        assert_eq!(keeper(MOUNTS, libc::makedev(0, 51)), None);
    }

    #[test]
    fn a_drive_that_does_not_answer_is_not_waited_for_any_longer() {
        assert!(wait(|| true, || Ok(())).is_some_and(|r| r.is_ok()), "an answer that is there counts");
        let (tx, rx) = channel::<()>();
        let start = std::time::Instant::now();
        let gave_up = wait(
            || start.elapsed() > Duration::from_millis(100),
            move || {
                let _ = rx.recv();
                Ok(())
            },
        );
        assert!(gave_up.is_none() && start.elapsed() < Duration::from_secs(10));
        drop(tx);
        assert_eq!(wait(|| false, || Err(io::Error::from_raw_os_error(libc::EIO))).unwrap().unwrap_err().raw_os_error(), Some(libc::EIO));
    }
}
