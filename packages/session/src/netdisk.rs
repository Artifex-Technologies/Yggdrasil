//! Whether this computer uses a disk that is on the network. Safe Mode leaves the network alone there: NetworkManager's switch
//! takes the disk's address, off and on alike, and the computer freezes.
//!
//! Heimdall's gate asks the same of the system's disks (rust/heimdall/src/cli/netgate/disk.rs, `behind`, and its docs/NET_GATE.md)
//! and then which connection leads to them, because it cuts off everything else: there a wrong yes leaves the computer on a
//! network. Here all stays on or nothing does, and a wrong no is the worse one, so this asks less and says yes sooner: any disk of
//! a server that the kernel has counts, whatever is on it. A disk takes what was not written with it; a folder that a server
//! shares counts only where the system or the account's home folder is in it. A kind of disk or share that the gate learns belongs
//! in the lists here as well.
//!
//! Only files of the kernel are read, as any account may.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// What the system and the session cannot be without.
const SYSTEM: [&str; 6] = ["/", "/usr", "/usr/local", "/var", "/var/lib", "/var/log"];
/// The file systems that are a folder of a server.
const SHARES: [&str; 14] = [
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "ceph",
    "afs",
    "ocfs2",
    "gfs2",
    "lustre",
    "beegfs",
    "pvfs2",
    "fuse.glusterfs",
    "fuse.sshfs",
    "fuse.ceph-fuse",
];
/// How the names of a server's disks start: NBD, Ceph, DRBD, ATA over Ethernet (a slash in a name is a ! in /sys).
const DISKS: [&str; 4] = ["nbd", "rbd", "drbd", "etherd!"];
/// The ways to an NVMe disk that need no network: this computer's own ones, and a Fibre Channel card.
const HERE: [&str; 4] = ["pcie", "loop", "apple-nvme", "fc"];

/// One line of /proc/self/mountinfo.
struct Mount {
    device: String,
    at: PathBuf,
    kind: String,
    source: String,
    share: bool,
}

/// A path as the kernel lists it: a blank is `\040`.
fn plain(text: &[u8]) -> PathBuf {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < text.len() {
        let octal = (text[i] == b'\\').then(|| text.get(i + 1..i + 4)).flatten();
        let octal = octal.and_then(|t| u8::from_str_radix(std::str::from_utf8(t).ok()?, 8).ok());
        out.push(octal.unwrap_or(text[i]));
        i += if octal.is_some() { 4 } else { 1 };
    }
    OsString::from_vec(out).into()
}

fn mounts(text: &[u8]) -> Vec<Mount> {
    let word = |w: Option<&&[u8]>| w.map(|w| String::from_utf8_lossy(w).into_owned());
    let one = |line: &[u8]| {
        let words: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        // (between the options and the "-" there are none, one or several fields)
        let end = 6 + words.get(6..)?.iter().position(|w| *w == b"-")?;
        let (kind, source, options) = (word(words.get(end + 1))?, word(words.get(end + 2))?, word(words.get(end + 3)).unwrap_or_default());
        // (9p is a virtual machine's way to a folder of its host, and goes over a network only when it says so)
        let share = SHARES.contains(&kind.as_str()) || kind == "9p" && options.split(',').any(|o| matches!(o, "trans=tcp" | "trans=rdma"));
        Some(Mount { device: word(words.get(2))?, at: plain(words.get(4)?), kind, source, share })
    };
    text.split(|b| *b == b'\n').filter_map(one).collect()
}

/// The disk or the share on the network that this computer uses, in words for the journal; None when there is none. `root` is / but
/// in tests, and `home` the account's home folder, without links.
pub fn used(root: &Path, home: &Path) -> Option<String> {
    let read = |p: &str| std::fs::read(root.join(p)).unwrap_or_default();
    let list = |p: &str| -> Vec<(String, PathBuf)> {
        let entries = std::fs::read_dir(root.join(p)).into_iter().flatten().flatten();
        entries.map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect()
    };
    let says = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();

    if let Some((name, _)) = list("sys/class/iscsi_session").first() {
        return Some(format!("an iSCSI disk ({name})"));
    }
    for (name, dir) in list("sys/class/nvme") {
        let way = says(dir.join("transport"));
        // (a discovery controller only asks a server for the disks it has)
        if !way.is_empty() && !HERE.contains(&way.as_str()) && says(dir.join("cntrltype")) != "discovery" {
            return Some(format!("{name}, NVMe over {way}"));
        }
    }
    if let Some((name, _)) = list("sys/bus/fcoe/devices").first() {
        return Some(format!("a Fibre Channel over Ethernet disk ({name})"));
    }
    let blocks = list("sys/class/block");
    // (the module for NBD makes sixteen empty ones)
    if let Some((name, _)) =
        blocks.iter().find(|(n, dir)| DISKS.iter().any(|d| n.starts_with(d)) && !matches!(says(dir.join("size")).as_str(), "" | "0"))
    {
        return Some(format!("{name}, a server's disk"));
    }

    let mounts = mounts(&read("proc/self/mountinfo"));
    // the file system a path is in: of two at the same place the later one lies on top
    let holds =
        |path: &Path| (0..mounts.len()).filter(|i| path.starts_with(&mounts[*i].at)).max_by_key(|i| (mounts[*i].at.as_os_str().len(), *i));
    let say = |m: &Mount| format!("{}, {} mounted at {}", m.source, m.kind, m.at.display());
    for path in SYSTEM.iter().map(Path::new).chain([home]) {
        let Some(m) = holds(path).map(|i| &mounts[i]) else { continue };
        if m.share {
            return Some(say(m));
        }
        // a home folder that is encrypted file by file (gocryptfs, eCryptfs) names the folder it is made of
        let below = plain(m.source.as_bytes());
        if let Some(share) = holds(&below).map(|i| &mounts[i]).filter(|s| s.share && below.is_absolute() && !below.starts_with("/dev")) {
            return Some(format!("{}, which is under {}", say(share), m.at.display()));
        }
        // laid over other folders, or in a file (a system that was started from a server): what it lies on is named as it was in the
        // start-up image, so any share may be it
        if m.kind == "overlay" || m.device.starts_with("7:") {
            if let Some(share) = mounts.iter().find(|m| m.share) {
                return Some(format!("{}, which may be under {}", say(share), m.at.display()));
            }
        }
    }
    // files that are disks: what a loop device reads, and a swap file
    let files = blocks
        .iter()
        .filter_map(|(_, dir)| std::fs::read(dir.join("loop/backing_file")).ok())
        .map(|f| PathBuf::from(OsString::from_vec(f.trim_ascii_end().to_vec())));
    let swaps = read("proc/swaps");
    let swaps = swaps.split(|b| *b == b'\n').skip(1).filter_map(|l| {
        let mut words = l.split(|b| b.is_ascii_whitespace()).filter(|w| !w.is_empty());
        let file = plain(words.next()?);
        (words.next()? == b"file").then_some(file)
    });
    files.chain(swaps).find_map(|f| {
        let m = &mounts[holds(&f)?];
        m.share.then(|| format!("{}, on {}", f.display(), say(m)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up computer: its /proc and /sys.
    struct Pc(PathBuf);

    impl Drop for Pc {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const LOCAL: &str = "24 1 0:22 /@ / rw,noatime shared:1 - btrfs /dev/mapper/root rw,subvol=/@\n";

    impl Pc {
        fn new(name: &str, mounts: &str) -> Pc {
            let pc = Pc(std::env::temp_dir().join(format!("netdisk-{name}-{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&pc.0);
            pc.file("proc/self/mountinfo", mounts);
            // what every computer has: a disk of its own, compressed memory, NBD's module loaded, and a loop device with nothing in it
            pc.file("sys/class/nvme/nvme0/transport", "pcie\n");
            for (disk, size) in [("nvme0n1", "1000215216"), ("zram0", "8388608"), ("nbd0", "0"), ("nbd15", "0"), ("loop0", "0")] {
                pc.file(&format!("sys/class/block/{disk}/size"), &format!("{size}\n"));
            }
            pc.file("proc/swaps", "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n/dev/zram0                              partition\t4194300\t\t0\t\t100\n");
            pc
        }

        fn file(&self, path: &str, text: &str) -> &Pc {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
            self
        }

        fn used(&self) -> Option<String> {
            used(&self.0, Path::new("/home/ada"))
        }
    }

    #[test]
    fn a_computer_with_its_own_disks_uses_none() {
        assert_eq!(Pc::new("local", LOCAL).used(), None);
        assert_eq!(Pc::new("nothing", "").used(), None, "what can't be read says nothing");
        // a virtual machine's folder of its host, and containers' overlays
        let guest = "24 1 0:22 / / rw - 9p root rw,trans=virtio,version=9p2000.L\n\
                     90 24 0:50 / /var/lib/containers/storage/overlay/a/merged rw - overlay overlay rw,lowerdir=/l\n";
        assert_eq!(Pc::new("guest", guest).used(), None);
        // a live system from a stick, with nothing of a server
        let live = "24 1 0:22 / / rw - overlay airootfs rw\n25 24 7:0 / /run/airootfs ro - erofs /dev/loop0 ro\n";
        assert_eq!(Pc::new("live", live).used(), None);
    }

    #[test]
    fn a_servers_disk_counts_whatever_is_on_it() {
        for (name, file, text, said) in [
            ("iscsi", "sys/class/iscsi_session/session1/state", "LOGGED_IN\n", "an iSCSI disk (session1)"),
            ("nvme-tcp", "sys/class/nvme/nvme1/transport", "tcp\n", "nvme1, NVMe over tcp"),
            ("nvme-rdma", "sys/class/nvme/nvme1/transport", "rdma\n", "nvme1, NVMe over rdma"),
            ("fcoe", "sys/bus/fcoe/devices/ctlr_0/mode", "Fabric\n", "a Fibre Channel over Ethernet disk (ctlr_0)"),
            ("nbd", "sys/class/block/nbd3/size", "2048\n", "nbd3, a server's disk"),
            ("rbd", "sys/class/block/rbd0/size", "2048\n", "rbd0, a server's disk"),
            ("drbd", "sys/class/block/drbd0/size", "2048\n", "drbd0, a server's disk"),
            ("aoe", "sys/class/block/etherd!e1.1/size", "2048\n", "etherd!e1.1, a server's disk"),
        ] {
            let pc = Pc::new(name, LOCAL);
            assert_eq!(pc.file(file, text).used().as_deref(), Some(said), "{name}");
        }
        // over Fibre Channel it needs no network, and a discovery controller is no disk
        assert_eq!(Pc::new("fc", LOCAL).file("sys/class/nvme/nvme1/transport", "fc\n").used(), None);
        let asks = Pc::new("discovery", LOCAL);
        asks.file("sys/class/nvme/nvme1/transport", "tcp\n").file("sys/class/nvme/nvme1/cntrltype", "discovery\n");
        assert_eq!(asks.used(), None);
    }

    #[test]
    fn a_share_counts_where_the_system_or_the_home_folder_is_in_it() {
        let share = |at: &str, kind: &str| {
            format!("{LOCAL}60 24 0:61 / {at} rw,relatime shared:9 master:2 - {kind} 192.0.2.7:/export rw,addr=192.0.2.7\n")
        };
        for at in ["/", "/usr", "/usr/local", "/var", "/var/lib", "/var/log", "/home", "/home/ada"] {
            let pc = Pc::new("share", &share(at, "nfs4"));
            assert_eq!(pc.used(), Some(format!("192.0.2.7:/export, nfs4 mounted at {at}")));
        }
        for at in ["/mnt/music", "/home/ada/Shared", "/home/bob", "/home/ad", "/srv", "/var/cache/pacman/pkg"] {
            assert_eq!(Pc::new("elsewhere", &share(at, "nfs4")).used(), None, "{at}");
        }
        for kind in SHARES {
            assert!(Pc::new("kinds", &share("/home", kind)).used().is_some(), "{kind}");
        }
        let plan9 = "24 1 0:22 / / rw - 9p 192.0.2.7 rw,trans=tcp,port=564\n";
        assert_eq!(Pc::new("9p", plan9).used().as_deref(), Some("192.0.2.7, 9p mounted at /"));
        // the one on top counts: a folder of this computer's over a share, and the other way round
        let over = share("/home", "nfs") + "61 24 0:22 /@home /home rw - btrfs /dev/mapper/root rw\n";
        assert_eq!(Pc::new("over", &over).used(), None);
        let under = format!("{LOCAL}59 24 0:22 /@home /home rw - btrfs /dev/mapper/root rw\n60 24 0:61 / /home rw - cifs //nas/home rw\n");
        assert_eq!(Pc::new("under", &under).used().as_deref(), Some("//nas/home, cifs mounted at /home"));
    }

    #[test]
    fn an_encrypted_home_folder_counts_by_the_folder_it_is_made_of() {
        let made = |kind: &str| {
            format!("{LOCAL}60 24 0:61 / /home rw - {kind} 192.0.2.7:/home rw\n61 60 0:62 / /home/ada rw - fuse.gocryptfs /home/.ada\\040x rw\n62 24 0:63 / /mnt/music rw - nfs 192.0.2.7:/music rw\n")
        };
        assert_eq!(
            Pc::new("crypt", &made("nfs4")).used().as_deref(),
            Some("192.0.2.7:/home, nfs4 mounted at /home, which is under /home/ada")
        );
        assert_eq!(Pc::new("crypt-here", &made("ext4")).used(), None);
    }

    #[test]
    fn what_lies_on_a_share_counts_too() {
        let share = "60 24 0:61 / /run/start\\040up rw - nfs 192.0.2.7:/export rw\n";
        let said = "192.0.2.7:/export, nfs mounted at /run/start up";
        // a system that was started from a server: its root lies over folders, or is in a file
        for root in ["24 1 0:22 / / rw - overlay airootfs rw\n", "24 1 7:0 / / ro - squashfs /dev/loop0 ro\n"] {
            assert_eq!(Pc::new("started", &format!("{root}{share}")).used(), Some(format!("{said}, which may be under /")));
        }
        // a file that is a disk, and a swap file
        let both = format!("{LOCAL}{share}");
        let pc = Pc::new("loop", &both);
        assert_eq!(pc.used(), None, "a share nobody needs");
        pc.file("sys/class/block/loop1/loop/backing_file", "/home/ada/disk.img\n");
        assert_eq!(pc.used(), None, "a file here");
        pc.file("sys/class/block/loop2/loop/backing_file", "/run/start up/disk.img (deleted)\n");
        assert_eq!(pc.used(), Some(format!("/run/start up/disk.img (deleted), on {said}")));
        let pc = Pc::new("swap", &both);
        pc.file("proc/swaps", "Filename Type Size Used Priority\n/swap/file file 1 0 -2\n/run/start\\040up/swap  file\t\t1\t0\t-2\n");
        assert_eq!(pc.used(), Some(format!("/run/start up/swap, on {said}")));
    }
}
