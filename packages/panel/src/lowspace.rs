//! Low space: a word before one of the computer's drives is full. Every ten minutes, never during a game, the free space of
//! each drive that stays in the computer is read (one statvfs each), and a drive that falls under 10 % free is told once, as an
//! ordinary notification with a button that opens Settings: Storage > Free up space for the drive with the home folder, where that
//! page has something to clean, and Storage for another. It is told again only after more than 15 % of it was free. When hardly
//! anything is left (under 3 %, or 3 GB) a critical one follows, which Do not disturb does not hold back; that one is told again
//! once over 10 % was free in between.
//!
//! What was told is kept in ~/.local/state/yggdrasil/low-space.json, so signing in does not tell it again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use yggdrasil_conf::size::human_size;

use crate::notify::{self, NMsg, Notif};
use crate::{quick, slideshow};

const EVERY: Duration = Duration::from_secs(600);
/// Under this much free a drive is told, and it has room again over `ROOM_PERCENT`.
const LOW_PERCENT: u64 = 10;
const ROOM_PERCENT: u64 = 15;
/// A low drive with less than this is told once more, as critical.
const LAST_PERCENT: u64 = 3;
const LAST_BYTES: u64 = 3 * 1024 * 1024 * 1024;
/// A smaller file system is a part of the system's own (/boot), not a drive to tell about (7.5 GB; a card sold
/// as 8 GB is a drive).
const SMALL: u64 = 8_000_000_000;

/// How little is left on a drive: what it has now, and what was told of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Room,
    Low,
    Last,
}

impl Level {
    fn of(free: u64, total: u64) -> Level {
        let under = |percent| free < total / 100 * percent;
        match under(LOW_PERCENT) {
            true if under(LAST_PERCENT) || free < LAST_BYTES => Level::Last,
            true => Level::Low,
            false => Level::Room,
        }
    }

    /// What is told of a drive once it was seen with this much free: never less than before, until it has room again. In
    /// between, only the critical word can come again.
    fn after(self, free: u64, total: u64) -> Level {
        match Level::of(free, total) {
            Level::Room if free > total / 100 * ROOM_PERCENT => Level::Room,
            Level::Room => self.min(Level::Low),
            low => self.max(low),
        }
    }

    fn word(self) -> &'static str {
        match self {
            Level::Room => "room",
            Level::Low => "low",
            Level::Last => "last",
        }
    }
}

/// What the watch asks of the computer (the tests' stand-in answers with made-up drives).
trait Computer {
    fn game(&self) -> bool;
    /// /proc/self/mountinfo's text.
    fn mountinfo(&self) -> String;
    /// Whether the device a file system is on (`/dev/nvme0n1p2`, `/dev/mapper/root`) stays in the computer.
    fn stays(&self, source: &str) -> bool;
    /// (free, total) bytes of the file system mounted at `point`.
    fn space(&self, point: &Path) -> Option<(u64, u64)>;
}

struct Real;

impl Computer for Real {
    fn game(&self) -> bool {
        slideshow::game_running()
    }

    fn mountinfo(&self) -> String {
        std::fs::read_to_string(slideshow::proc_root().join("self/mountinfo")).unwrap_or_default()
    }

    fn stays(&self, source: &str) -> bool {
        // /dev/mapper/root is a link to /dev/dm-0; its last part is the name /sys/class/block uses
        std::fs::canonicalize(source)
            .ok()
            .and_then(|d| Some(stays_in(Path::new("/sys/class/block"), d.file_name()?.to_str()?, 0)))
            .unwrap_or(false)
    }

    fn space(&self, point: &Path) -> Option<(u64, u64)> {
        if let Some(made_up) = quick::fixture_space(point) {
            return made_up;
        }
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(point.as_os_str().as_bytes()).ok()?;
        // SAFETY: a valid NUL-terminated path and a zeroed struct, which statvfs fills in
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::statvfs(path.as_ptr(), &mut st) } == 0)
            .then(|| (st.f_bavail as u64 * st.f_frsize as u64, st.f_blocks as u64 * st.f_frsize as u64))
    }
}

/// Whether block device `name` (as /sys/class/block lists it) stays in the computer: not on USB, not in a card reader, nor in
/// anything else the kernel calls removable. A device made of others (encryption, LVM, RAID) stays when all of them do; one
/// made of nothing (a mounted disc image, compressed RAM, a network disk) is no drive.
fn stays_in(sys_block: &Path, name: &str, depth: u8) -> bool {
    let Ok(dir) = std::fs::canonicalize(sys_block.join(name)) else { return false };
    let below: Vec<String> = std::fs::read_dir(dir.join("slaves"))
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    if !below.is_empty() {
        return depth < 8 && below.iter().all(|n| stays_in(sys_block, n, depth + 1));
    }
    let path = dir.to_string_lossy();
    if path.contains("/virtual/block/") || path.contains("/usb") {
        return false;
    }
    let says = |d: &Path, file: &str, word: &str| std::fs::read_to_string(d.join(file)).is_ok_and(|t| t.trim() == word);
    // the disk's own flag is "1", a Thunderbolt case's "removable"; an SD card in a built-in reader has neither, only its type
    !dir.ancestors().any(|d| says(d, "removable", "1") || says(d, "removable", "removable") || says(d, "type", "SD"))
}

/// One line of mountinfo.
struct Mount {
    point: PathBuf,
    source: String,
    /// On a drive of this computer (not a network or cloud mount, nor one of the kernel's own), and open for writing.
    ours: bool,
}

/// What is mounted, the one on top where a place has several.
fn mounts(mountinfo: &str) -> Vec<Mount> {
    let mut all: Vec<Mount> = vec![];
    for line in mountinfo.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let Some(dash) = f.iter().position(|x| *x == "-") else { continue };
        let (Some(point), Some(options), Some(fstype), Some(source)) = (f.get(4), f.get(5), f.get(dash + 1), f.get(dash + 2)) else {
            continue;
        };
        let writable = |o: &str| !o.split(',').any(|x| x == "ro");
        // a cloud mount through FUSE may name any source; NTFS through FUSE is fuseblk. ZFS names its dataset, not a device
        let drive = source.starts_with("/dev/") && !fstype.starts_with("fuse.") && *fstype != "fuse" || *fstype == "zfs";
        let m = Mount {
            point: PathBuf::from(unescape(point)),
            source: source.to_string(),
            ours: drive && writable(options) && f.get(dash + 3).is_none_or(|o| writable(o)),
        };
        all.retain(|x| x.point != m.point);
        all.push(m);
    }
    all
}

/// mountinfo writes a space, tab, newline and backslash in a path as \040, \011, \012 and \134.
fn unescape(s: &str) -> String {
    [("\\040", " "), ("\\011", "\t"), ("\\012", "\n"), ("\\134", "\\")].iter().fold(s.to_string(), |s, (code, c)| s.replace(code, c))
}

#[derive(Debug, PartialEq)]
struct Drive {
    /// Where it is looked at, the shortest of its mount points; also its name in the file of what was told (a device's name
    /// can change from one start of the computer to the next).
    point: PathBuf,
    name: String,
    /// The system or the home folder is on it.
    own: bool,
    /// The home folder is.
    home: bool,
}

/// The drives to look at: those with the system and the home folder on them, wherever they are, and every other one that
/// stays in the computer. One mounted several times (btrfs) comes once.
fn drives(mountinfo: &str, home: &Path, stays: &dyn Fn(&str) -> bool) -> Vec<Drive> {
    let all = mounts(mountinfo);
    let holding =
        |p: &Path| all.iter().filter(|m| p.starts_with(&m.point)).max_by_key(|m| m.point.components().count()).map(|m| m.source.as_str());
    let (system, home) = (holding(Path::new("/")), holding(home));
    let mut found: Vec<&Mount> = vec![];
    for m in all.iter().filter(|m| m.ours) {
        let order = |m: &Mount| (m.point.components().count(), m.point.clone());
        match found.iter_mut().find(|x| x.source == m.source) {
            Some(x) if order(m) < order(x) => *x = m,
            Some(_) => {}
            None => found.push(m),
        }
    }
    found
        .into_iter()
        .filter_map(|m| {
            let source = Some(m.source.as_str());
            let own = source == system || source == home;
            let name = if source == system {
                "The system drive".to_string()
            } else if source == home {
                "Your home folder".to_string()
            } else {
                // the folder a drive is opened at is named after its label, or after its number when it has none
                let folder = m.point.file_name()?.to_string_lossy();
                if is_number(&folder) {
                    "Another drive".to_string()
                } else {
                    format!("The drive “{}”", notify::clean(&folder))
                }
            };
            (own || stays(&m.source)).then(|| Drive { point: m.point.clone(), name, own, home: source == home })
        })
        .collect()
}

/// Whether a folder's name is a file system's number (UUID): 3f2a7c1e-9b1d-4c55-8a53-0d7e7a1b2c3d, 01D9A5B6C7D8E9F0 (NTFS) or
/// 1A2B-3C4D (FAT).
fn is_number(name: &str) -> bool {
    let parts: Vec<usize> = name.split('-').map(str::len).collect();
    name.chars().all(|c| c == '-' || c.is_ascii_hexdigit()) && matches!(parts[..], [8, 4, 4, 4, 12] | [16] | [4, 4])
}

fn notice(drive: &Drive, level: Level, free: u64, total: u64) -> Notif {
    let (name, free, total) = (&drive.name, human_size(free), human_size(total));
    let last = level == Level::Last;
    Notif {
        id: notify::next_id(),
        app: "Storage".into(),
        entry: String::new(),
        icon: "drive-harddisk".into(),
        summary: if last { "Running out of space".into() } else { format!("{name} is nearly full") },
        body: if last { format!("{name} has {free} of {total} left.") } else { format!("{free} of {total} left.") },
        urgency: if last { 2 } else { 1 },
        time: notify::now_secs(),
        actions: vec![("storage".into(), "Free up space".into())],
        link: if drive.home { "storage:cleanup" } else { "storage" }.into(),
        image: String::new(),
        sound: String::new(),
        asks: None,
        from: None,
        reply: String::new(),
    }
}

type Told = BTreeMap<String, Level>;

struct Watch {
    told: Told,
    file: PathBuf,
    /// What the file holds: it is written when that differs, and again later when a full drive had no room for it.
    saved: Told,
}

impl Watch {
    fn load(file: PathBuf) -> Watch {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let kept: BTreeMap<String, String> = serde_json::from_str(&text).unwrap_or_default();
        let level = |w: &str| [Level::Low, Level::Last].into_iter().find(|l| l.word() == w);
        let told: Told = kept.into_iter().filter_map(|(point, w)| Some((point, level(&w)?))).collect();
        Watch { saved: told.clone(), told, file }
    }

    fn save(&mut self) {
        let words: BTreeMap<&String, &str> = self.told.iter().map(|(point, l)| (point, l.word())).collect();
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.file.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::json!(words).to_string()).is_ok() && std::fs::rename(&tmp, &self.file).is_ok() {
            self.saved = self.told.clone();
        }
    }

    /// One look at the drives.
    fn look(&mut self, pc: &dyn Computer, home: &Path, tell: &mut dyn FnMut(Notif)) {
        if pc.game() {
            return;
        }
        for d in drives(&pc.mountinfo(), home, &|source| pc.stays(source)) {
            let Some((free, total)) = pc.space(&d.point) else { continue };
            if total < SMALL && !d.own {
                continue;
            }
            let point = d.point.to_string_lossy().into_owned();
            let told = self.told.get(&point).copied().unwrap_or(Level::Room);
            let now = told.after(free, total);
            if now > told {
                tell(notice(&d, now, free, total));
            }
            match now {
                Level::Room => self.told.remove(&point),
                _ => self.told.insert(point, now),
            };
        }
        if self.told != self.saved {
            self.save();
        }
    }
}

pub fn spawn(tx: calloop::channel::Sender<NMsg>) {
    std::thread::spawn(move || {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
        let mut watch = Watch::load(yggdrasil_conf::dirs::state().join("low-space.json"));
        loop {
            watch.look(&Real, &home, &mut |n| {
                let _ = tx.send(NMsg::New(Box::new(n)));
            });
            std::thread::sleep(EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const GB: u64 = 1 << 30;

    /// A made-up computer: what is mounted, the devices that stay in it, and each place's (free, total). It counts the reads.
    #[derive(Default)]
    struct Fake {
        mountinfo: String,
        stays: Vec<&'static str>,
        space: RefCell<BTreeMap<PathBuf, (u64, u64)>>,
        game: Cell<bool>,
        read: RefCell<Vec<PathBuf>>,
    }

    impl Computer for Fake {
        fn game(&self) -> bool {
            self.game.get()
        }
        fn mountinfo(&self) -> String {
            self.mountinfo.clone()
        }
        fn stays(&self, source: &str) -> bool {
            self.stays.contains(&source)
        }
        fn space(&self, point: &Path) -> Option<(u64, u64)> {
            self.read.borrow_mut().push(point.to_path_buf());
            self.space.borrow().get(point).copied()
        }
    }

    impl Fake {
        /// A computer with one btrfs drive (the system and the home folder) of 500 GB and a second drive at /mnt/games.
        fn new() -> Fake {
            let pc = Fake {
                mountinfo: "\
                    22 1 0:20 /@ / rw,noatime shared:1 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@\n\
                    40 22 0:20 /@home /home rw,noatime shared:2 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@home\n\
                    41 22 0:20 /@log /var/log rw,noatime shared:3 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@log\n\
                    42 22 8:1 / /mnt/games rw shared:4 - ext4 /dev/sda1 rw\n"
                    .into(),
                stays: vec!["/dev/nvme0n1p2", "/dev/sda1"],
                ..Default::default()
            };
            pc.set("/", 250, 500);
            pc.set("/mnt/games", 1000, 2000);
            pc
        }
        fn set(&self, point: &str, free_gb: u64, total_gb: u64) {
            self.space.borrow_mut().insert(point.into(), (free_gb * GB, total_gb * GB));
        }
    }

    /// A folder of the test's own for the file of what was told, gone with the test.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("ygg-lowspace-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn watch(&self) -> Watch {
            Watch::load(self.0.join("state/low-space.json"))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One look: what was told, as (title, text, urgency).
    fn look(w: &mut Watch, pc: &Fake) -> Vec<(String, String, u8)> {
        let mut told = vec![];
        w.look(pc, Path::new("/home/user"), &mut |n| told.push((n.summary, n.body, n.urgency)));
        told
    }

    #[test]
    fn a_drive_is_told_once_under_10_percent_until_it_had_over_15_again() {
        let dir = Dir::new("once");
        let (mut w, pc) = (dir.watch(), Fake::new());
        assert_eq!(look(&mut w, &pc), []);
        pc.set("/", 50, 500);
        assert_eq!(look(&mut w, &pc), [], "10 % is not under it");
        pc.set("/", 49, 500);
        assert_eq!(look(&mut w, &pc), [("The system drive is nearly full".into(), "49.0 GB of 500 GB left.".into(), 1)]);
        for free in [49, 40, 60, 48, 75, 45] {
            pc.set("/", free, 500);
            assert_eq!(look(&mut w, &pc), [], "{free} GB: told already, and never over 15 % since");
        }
        pc.set("/", 76, 500);
        assert_eq!(look(&mut w, &pc), [], "room again: nothing to say");
        pc.set("/", 45, 500);
        assert_eq!(look(&mut w, &pc).len(), 1, "under 10 % again after room: told again");
    }

    #[test]
    fn each_drive_is_told_for_itself_by_its_name() {
        let dir = Dir::new("each");
        let (mut w, pc) = (dir.watch(), Fake::new());
        pc.set("/mnt/games", 150, 2000);
        assert_eq!(look(&mut w, &pc), [("The drive “games” is nearly full".into(), "150 GB of 2.0 TB left.".into(), 1)]);
        pc.set("/", 20, 500);
        assert_eq!(look(&mut w, &pc), [("The system drive is nearly full".into(), "20.0 GB of 500 GB left.".into(), 1)]);
    }

    #[test]
    fn what_was_told_is_remembered_across_a_restart() {
        let dir = Dir::new("restart");
        let pc = Fake::new();
        pc.set("/", 40, 500);
        assert_eq!(look(&mut dir.watch(), &pc).len(), 1);
        assert_eq!(look(&mut dir.watch(), &pc), [], "a new start with the drive as low as before");
        // a drive not there for a while is still remembered
        let gone = Fake { mountinfo: String::new(), ..Fake::new() };
        assert_eq!(look(&mut dir.watch(), &gone), []);
        assert_eq!(look(&mut dir.watch(), &pc), []);
        // and so is that it had room
        pc.set("/", 200, 500);
        look(&mut dir.watch(), &pc);
        pc.set("/", 40, 500);
        assert_eq!(look(&mut dir.watch(), &pc).len(), 1);
        // a file that is none counts as nothing told
        std::fs::write(dir.0.join("state/low-space.json"), "{\"/\": 3").unwrap();
        assert_eq!(look(&mut dir.watch(), &pc).len(), 1);
    }

    #[test]
    fn a_file_that_could_not_be_written_is_written_later() {
        let dir = Dir::new("later");
        let (mut w, pc) = (dir.watch(), Fake::new());
        std::fs::write(dir.0.join("state"), "in the folder's way").unwrap();
        pc.set("/", 40, 500);
        assert_eq!(look(&mut w, &pc).len(), 1);
        assert_eq!(look(&mut w, &pc), [], "told once all the same");
        std::fs::remove_file(dir.0.join("state")).unwrap();
        look(&mut w, &pc);
        assert_eq!(look(&mut dir.watch(), &pc), []);
    }

    #[test]
    fn hardly_anything_left_is_told_once_more_as_critical() {
        let dir = Dir::new("last");
        let (mut w, pc) = (dir.watch(), Fake::new());
        pc.set("/", 40, 500);
        assert_eq!(look(&mut w, &pc)[0].2, 1);
        pc.set("/", 14, 500);
        assert_eq!(look(&mut w, &pc), [("Running out of space".into(), "The system drive has 14.0 GB of 500 GB left.".into(), 2)]);
        pc.set("/", 20, 500);
        assert_eq!(look(&mut w, &pc), []);
        pc.set("/", 10, 500);
        assert_eq!(look(&mut w, &pc), [], "once");
        // some room, though not over 15 %: the ordinary one stays away, the critical one does not
        for (free, urgency) in [(50, None), (40, None), (12, Some(2)), (8, None)] {
            pc.set("/", free, 500);
            assert_eq!(look(&mut w, &pc).first().map(|t| t.2), urgency, "{free} GB");
        }
        pc.set("/", 10, 500);
        // one that is there at the first look brings one notification, not two
        let dir = Dir::new("last-first");
        assert_eq!(look(&mut dir.watch(), &pc).len(), 1);
        // 3 GB of a small drive are hardly anything too, though not while they are more than 10 % of it
        assert_eq!(Level::of(2 * GB, 60 * GB), Level::Last);
        assert_eq!(Level::of(3 * GB, 20 * GB), Level::Room);
        assert_eq!(Level::of(0, 0), Level::Room, "no size, no word");
    }

    #[test]
    fn one_read_for_each_drive_and_none_during_a_game() {
        let dir = Dir::new("reads");
        let (mut w, pc) = (dir.watch(), Fake::new());
        pc.set("/", 40, 500);
        pc.game.set(true);
        assert_eq!(look(&mut w, &pc), []);
        assert!(pc.read.borrow().is_empty(), "a game: nothing is read");
        pc.game.set(false);
        assert_eq!(look(&mut w, &pc).len(), 1, "after it, it is told");
        assert_eq!(*pc.read.borrow(), [PathBuf::from("/"), "/mnt/games".into()], "btrfs, mounted three times, is read once");
    }

    #[test]
    fn small_partitions_are_left_out_but_never_the_systems_own_drive() {
        let dir = Dir::new("small");
        let mut pc = Fake::new();
        pc.mountinfo += "50 22 259:1 / /boot rw - vfat /dev/nvme0n1p1 rw\n";
        pc.stays.push("/dev/nvme0n1p1");
        pc.space.borrow_mut().insert("/boot".into(), (GB / 100, 2 * GB));
        assert_eq!(look(&mut dir.watch(), &pc), []);
        pc.set("/boot", 0, 8);
        assert_eq!(look(&mut dir.watch(), &pc).len(), 1, "8 GB is a drive");
        // a system on a 7 GB card
        pc.set("/", 0, 7);
        assert_eq!(look(&mut dir.watch(), &pc).len(), 1);
    }

    #[test]
    fn only_drives_that_stay_in_the_computer_are_looked_at() {
        let text = "\
            22 1 259:2 / / rw - ext4 /dev/mapper/root rw\n\
            23 22 0:5 / /proc rw - proc proc rw\n\
            24 22 0:30 / /tmp rw - tmpfs tmpfs rw\n\
            25 22 8:1 / /mnt/My\\040Games rw - ntfs3 /dev/sda1 rw\n\
            26 22 8:2 / /mnt/old rw - fuseblk /dev/sda2 rw\n\
            27 22 8:3 / /mnt/archive ro - ext4 /dev/sda3 ro\n\
            28 22 8:4 / /mnt/broken rw - ext4 /dev/sda4 ro,errors=remount-ro\n\
            29 22 8:17 / /run/media/user/STICK rw - vfat /dev/sdb1 rw\n\
            30 22 0:50 / /mnt/nas rw - nfs4 server:/share rw\n\
            31 22 0:51 / /mnt/share rw - cifs //server/share rw\n\
            32 22 0:52 / /home/user/Cloud rw - fuse.rclone cloud: rw\n\
            33 22 0:53 / /run/user/1000/doc rw - fuse.portal /dev/fuse rw\n\
            34 22 7:0 / /mnt/image rw - ext4 /dev/loop0 rw\n\
            35 22 8:5 / /mnt/covered rw - ext4 /dev/sda5 rw\n\
            36 35 0:54 / /mnt/covered rw - nfs server:/other rw\n\
            37 22 0:55 / /mnt/cloud rw - fuse /dev/sda6 rw\n";
        // everything on /dev/sda stays; were a rule above it broken, the drive would be in the list
        let stays = |s: &str| s.starts_with("/dev/sda") || s == "/dev/fuse";
        let found = |home: &str| drives(text, Path::new(home), &stays);
        let points: Vec<String> = found("/home/user").iter().map(|d| d.point.display().to_string()).collect();
        assert_eq!(points, ["/", "/mnt/My Games", "/mnt/old"]);
        assert_eq!(found("/home/user")[1].name, "The drive “My Games”");
        // the system and the home folder are looked at wherever they are, a home folder on the network is not
        assert_eq!(
            found("/run/media/user/STICK/home").last().unwrap(),
            &Drive { point: "/run/media/user/STICK".into(), name: "Your home folder".into(), own: true, home: true }
        );
        assert_eq!(found("/mnt/nas/user").len(), 3);
        // ZFS names no device: a home folder on it is found all the same
        let zfs =
            drives("22 1 0:20 / / rw - zfs tank/root rw\n40 22 0:21 / /home rw - zfs tank/home rw\n", Path::new("/home/user"), &|_| false);
        let of = |d: &Drive| (d.name.clone(), d.own, d.home);
        assert_eq!(
            zfs.iter().map(of).collect::<Vec<_>>(),
            [("The system drive".into(), true, false), ("Your home folder".into(), true, true)]
        );
        // a drive without a label is opened at its number, which says nothing
        for (folder, name) in [
            ("3f2a7c1e-9b1d-4c55-8a53-0d7e7a1b2c3d", "Another drive"),
            ("01D9A5B6C7D8E9F0", "Another drive"),
            ("1A2B-3C4D", "Another drive"),
            ("Backup-2024", "The drive “Backup-2024”"),
            ("cafe", "The drive “cafe”"),
        ] {
            let text = format!("22 1 8:7 / /run/media/user/{folder} rw - ext4 /dev/sda7 rw\n");
            assert_eq!(drives(&text, Path::new("/home/user"), &stays)[0].name, name);
        }
        // of a drive mounted for reading in one place and for writing in another, the second is looked at
        let btrfs = "22 1 0:20 /@ / ro - btrfs /dev/vda2 rw\n40 22 0:20 /@home /home rw - btrfs /dev/vda2 rw\n";
        assert_eq!(
            drives(btrfs, Path::new("/home/user"), &stays),
            [Drive { point: "/home".into(), name: "The system drive".into(), own: true, home: true }]
        );
    }

    /// A made-up /sys: the disks where the kernel puts them, and /sys/class/block's links to them.
    #[test]
    fn what_stays_in_the_computer() {
        let dir = Dir::new("sys");
        let class = dir.0.join("class/block");
        std::fs::create_dir_all(&class).unwrap();
        let add = |name: &str, at: &str, files: &[(&str, &str)], slaves: &[&str]| {
            let d = dir.0.join("devices").join(at);
            std::fs::create_dir_all(d.join("slaves")).unwrap();
            for (f, text) in files {
                std::fs::write(d.join(f), format!("{text}\n")).unwrap();
            }
            for s in slaves {
                std::fs::write(d.join("slaves").join(s), "").unwrap();
            }
            std::os::unix::fs::symlink(&d, class.join(name)).unwrap();
        };
        add("nvme0n1", "pci0/nvme/nvme0/nvme0n1", &[("removable", "0")], &[]);
        add("nvme0n1p2", "pci0/nvme/nvme0/nvme0n1/nvme0n1p2", &[], &[]);
        add("nvme1n1", "virtual/nvme-subsystem/nvme-subsys1/nvme1n1", &[("removable", "0")], &[]);
        add("sdb1", "pci0/usb2/2-1/host6/block/sdb/sdb1", &[], &[]);
        add("sdc", "pci0/ata3/host2/block/sdc", &[("removable", "1")], &[]);
        add("sdc1", "pci0/ata3/host2/block/sdc/sdc1", &[], &[]);
        add("mmcblk0", "pci0/mmc0/card/block/mmcblk0", &[("removable", "0")], &[]);
        add("mmcblk1", "pci0/mmc1/card/block/mmcblk1", &[("removable", "0")], &[]);
        std::fs::write(dir.0.join("devices/pci0/mmc0/card/type"), "SD\n").unwrap();
        std::fs::write(dir.0.join("devices/pci0/mmc1/card/type"), "MMC\n").unwrap();
        add("nvme2n1", "pci0/case/nvme/nvme2/nvme2n1", &[("removable", "0")], &[]);
        std::fs::write(dir.0.join("devices/pci0/case/removable"), "removable\n").unwrap();
        add("loop0", "virtual/block/loop0", &[("removable", "0")], &[]);
        add("dm-0", "virtual/block/dm-0", &[], &["nvme0n1p2"]);
        add("dm-1", "virtual/block/dm-1", &[], &["sdb1"]);
        add("dm-2", "virtual/block/dm-2", &[], &["dm-0", "dm-1"]);
        let stays = |n| stays_in(&class, n, 0);
        assert!(stays("nvme0n1p2") && stays("nvme1n1"), "a drive in the computer, and one the kernel lists by its subsystem");
        assert!(stays("mmcblk1"), "a small laptop's built-in eMMC");
        assert!(stays("dm-0"), "an encrypted drive");
        assert!(!stays("sdb1"), "a stick");
        assert!(!stays("sdc1") && !stays("mmcblk0"), "cards");
        assert!(!stays("nvme2n1"), "a drive in a Thunderbolt case");
        assert!(!stays("dm-1") && !stays("dm-2"), "an encrypted stick, and a volume partly on one");
        assert!(!stays("loop0") && !stays("none"), "a disc image, and no device");
    }

    /// It is an ordinary notification: Do not disturb and a muted "Storage" keep it from popping up, the critical one comes
    /// through; the button and a click open the page that can help.
    #[test]
    fn it_follows_do_not_disturb_and_opens_storage() {
        let rules = yggdrasil_conf::notifyrules::NotifyRules::default();
        let muted = yggdrasil_conf::notifyrules::NotifyRules { muted: ["storage".to_string()].into(), ..Default::default() };
        let drive = |home| Drive { point: "/".into(), name: "The system drive".into(), own: true, home };
        let low = notice(&drive(true), Level::Low, 40 * GB, 500 * GB);
        let pops =
            |r: &yggdrasil_conf::notifyrules::NotifyRules, n: &Notif, dnd| r.pops_up(&n.group_key(), n.urgency, n.asks.is_some(), dnd, 0);
        assert!(pops(&rules, &low, false));
        assert!(!pops(&rules, &low, true) && !pops(&muted, &low, false));
        assert!(pops(&rules, &notice(&drive(true), Level::Last, GB, 500 * GB), true));
        assert_eq!(low.link, "storage:cleanup", "the page `yggdrasil-settings storage:cleanup` opens");
        assert_eq!(notice(&drive(false), Level::Low, 40 * GB, 500 * GB).link, "storage", "nothing in the home folder is on it");
        assert_eq!(notify::toast_actions(&low).iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(), ["Free up space"]);
    }
}
