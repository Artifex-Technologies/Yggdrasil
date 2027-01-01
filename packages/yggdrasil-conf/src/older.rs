//! The running system may be an older version: a restore point that was started from the boot menu, or once from Settings. Its root is
//! the restore point with a layer in memory over it, so what changes in the system is gone with the session. The panel says so once (its
//! older.rs) and Settings on its Restore points page; both ask here, so they know the same and say the same.
//!
//! All of it is in a few small files that anybody may read, and nothing is started.
//!
//! For a test: YGGDRASIL_OLDER_ROOT names a folder that stands for "/".

use std::path::{Path, PathBuf};

/// What both say of it, above `Older::says`.
pub const TITLE: &str = "You're using a restore point";

/// The mounts as this program sees them, and the kernel's command line.
const MOUNTS: &str = "/proc/self/mountinfo";
const STARTED: &str = "/proc/cmdline";
/// systemd-boot's variables in the firmware, and the vendor in their names.
const VARIABLES: &str = "/sys/firmware/efi/efivars";
const VENDOR: &str = "4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Older {
    /// When the restore point was taken, in seconds since 1970. None: nothing says so.
    pub taken: Option<i64>,
    /// The home folder is on a disk of its own beside the layer, so what is saved there stays.
    pub home_stays: bool,
    /// The next start is known to be the system's own.
    pub normal_next: bool,
}

impl Older {
    /// The running system, when it is one.
    pub fn running() -> Option<Older> {
        let root = std::env::var_os("YGGDRASIL_OLDER_ROOT").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let home = home.canonicalize().unwrap_or(home);
        let word = crate::integrations::first("recovery").and_then(|i| i.get("taken").map(str::to_string));
        Older::read(&|path| std::fs::read(root.join(path.trim_start_matches('/'))).ok(), &home, word.as_deref())
    }

    /// The same from any system's files (`file`). `word`: what stands before the time on the kernel's command line, as the operating
    /// system names it (the `recovery` integration's `taken`).
    pub fn read(file: &dyn Fn(&str) -> Option<Vec<u8>>, home: &Path, word: Option<&str>) -> Option<Older> {
        let text = |path: &str| file(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let (mounts, started) = (text(MOUNTS), text(STARTED));
        running_point(&mounts, &started)?;
        if mounted_at(&mounts, Path::new("/"))?.1 != "overlay" {
            return None; // (without the layer nothing is lost: it can be written to, or not at all)
        }
        let value = |w: &str| seconds(w.strip_prefix(word?)?.strip_prefix('=')?);
        let home_stays = mounted_at(&mounts, home).is_some_and(|(at, kind)| at != "/" && !["overlay", "tmpfs"].contains(&kind));
        Some(Older { taken: started.split_whitespace().find_map(value), home_stays, normal_next: normal_next(file) })
    }

    /// What that means, in a few sentences. What can be lost for good comes first.
    pub fn says(&self) -> String {
        let of = match self.taken {
            Some(t) => format!("This is your system as it was on {}.", date(t)),
            None => "This is an earlier version of your system.".into(),
        };
        let lost = if self.home_stays {
            format!(
                "{of} Apps you install and system settings you change here will be lost when you restart. Your personal files are kept."
            )
        } else {
            format!("Files you save here will be lost when you restart, and so will apps you install and system settings you change. {of}")
        };
        let next = if self.normal_next { " The next restart takes you back to your current system." } else { "" };
        lost + next
    }
}

/// The number of the restore point the computer was started from, when `/` is one. For an older version from the boot menu `/` is
/// put together from it and from memory, so there the kernel's words tell (`rootflags=subvol=@/.snapshots/12/snapshot`).
pub fn running_point(mounts: &str, started: &str) -> Option<u64> {
    let number = |path: &str| path.split_once("/.snapshots/")?.1.split('/').next()?.parse().ok();
    let root = mounts.lines().map(|l| l.split(' ').collect::<Vec<_>>()).rfind(|f| f.get(4) == Some(&"/"));
    let mounted = root.and_then(|f| number(f.get(3)?));
    mounted.or_else(|| started.split_whitespace().filter_map(|w| w.strip_prefix("rootflags=")).find_map(number))
}

/// The mount that `path` is on: where, and the kind of its file system. (mountinfo writes a blank as \040.)
fn mounted_at<'a>(mounts: &'a str, path: &Path) -> Option<(&'a str, &'a str)> {
    let path = path.to_str()?.replace(' ', "\\040");
    let on = |line: &'a str| {
        let (before, after) = line.split_once(" - ")?;
        let at = before.split(' ').nth(4)?;
        Path::new(&path).starts_with(at).then_some((at, after.split(' ').next()?))
    };
    // (the last one of a place is the one that is seen)
    mounts.lines().filter_map(on).max_by_key(|(at, _)| at.len())
}

/// Whether systemd-boot started this computer and has no restore point for the next start, nor for every start. GRUB says neither.
fn normal_next(file: &dyn Fn(&str) -> Option<Vec<u8>>) -> bool {
    let variable = |name: &str| {
        // (four bytes of attributes come first, and the text is UTF-16)
        let raw = file(&format!("{VARIABLES}/{name}-{VENDOR}"))?;
        let units: Vec<u16> = raw.get(4..)?.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_ascii_lowercase())
    };
    let normal = |name: &str| variable(name).is_none_or(|entry| !entry.contains("snapshot") && !entry.starts_with('@'));
    variable("LoaderInfo").is_some_and(|l| l.starts_with("systemd-boot"))
        && ["LoaderEntryOneShot", "LoaderEntryDefault", "LoaderEntryPreferred", "LoaderEntryLastBooted"].into_iter().all(normal)
}

/// The seconds since 1970 of a time in UTC, `2027-01-01T13:38:42Z`. None for any other text.
fn seconds(time: &str) -> Option<i64> {
    let shape = b"0000-00-00T00:00:00Z";
    let like = time.len() == shape.len() && time.bytes().zip(shape).all(|(c, s)| if *s == b'0' { c.is_ascii_digit() } else { c == *s });
    let n = |from: usize, to: usize| time.get(from..to)?.parse::<i64>().ok();
    if !like {
        return None;
    }
    let (year, month, day) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (hour, minute, second) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    if !(1970..).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // (days_from_civil, Howard Hinnant: the year begins in March, so the leap day is its last)
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + day - 1 - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Whether this person's home folder is on a file system of its own, so that an older version of this system has it too.
pub fn home_is_apart() -> bool {
    let mounts = std::fs::read_to_string(MOUNTS).unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    mounted_at(&mounts, &home.canonicalize().unwrap_or(home)).is_some_and(|(at, _)| at != "/")
}

/// The day of `2027-01-01 13:38:42`, a time on this computer's clock as snapper's list has it, as `date` writes it.
pub fn date_of_local(time: &str) -> Option<String> {
    // (the day alone: at noon it is the same one whatever the clock was set to)
    let day = time.split(' ').next()?;
    let noon = seconds(&format!("{day}T12:00:00Z"))?;
    // SAFETY: both only read the numbers they are given, and write the ones of this function
    let local = unsafe {
        let (mut tm, time): (libc::tm, _) = (std::mem::zeroed(), noon as libc::time_t);
        if libc::gmtime_r(&time, &mut tm).is_null() {
            return None;
        }
        tm.tm_isdst = -1;
        libc::mktime(&mut tm)
    };
    Some(date(local as i64))
}

/// The day of a time on this computer's clock, as this person's language and region write it.
pub fn date(seconds: i64) -> String {
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let name = ["LC_ALL", "LC_TIME", "LANG"].into_iter().find_map(set).unwrap_or_default();
    date_in(seconds, &name)
}

fn date_in(seconds: i64, locale: &str) -> String {
    // (the language of programs has a date with two digits for the year)
    let plain = ["", "C", "POSIX"].contains(&locale.split('.').next().unwrap_or_default()) || locale.contains('\0');
    let name = std::ffi::CString::new(if plain { "C" } else { locale }).unwrap_or_default();
    let mut text = [0u8; 128];
    // SAFETY: localtime_r fills `tm`, strftime_l writes no more than it is given room for, and the locale is freed once, when it was made
    let n = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let time = seconds as libc::time_t;
        if libc::localtime_r(&time, &mut tm).is_null() {
            return String::new();
        }
        let (mut of, mut how) = (libc::newlocale(libc::LC_TIME_MASK, name.as_ptr(), std::ptr::null_mut()), c"%x");
        if of.is_null() || plain {
            how = c"%Y-%m-%d";
        }
        if of.is_null() {
            of = libc::newlocale(libc::LC_TIME_MASK, c"C".as_ptr(), std::ptr::null_mut());
        }
        if of.is_null() {
            return String::new();
        }
        let n = libc::strftime_l(text.as_mut_ptr().cast(), text.len(), how.as_ptr(), &tm, of);
        libc::freelocale(of);
        n
    };
    String::from_utf8_lossy(&text[..n]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const LAYER: &str =
        "52 1 0:44 / / rw,relatime shared:1 - overlay overlay rw,lowerdir=/sysroot,upperdir=/run/systemd/overlay-sysroot/upper\n\
                         62 52 0:53 / /tmp rw,nosuid,nodev shared:75 - tmpfs tmpfs rw\n";
    const HOME: &str = "37 52 0:38 /@home /home rw,noatime shared:66 - btrfs /dev/mapper/labyrinth-root rw,subvol=/@home\n";
    const LINE: &str =
        "quiet root=UUID=1 rootflags=subvol=@/.snapshots/3/snapshot ro systemd.volatile=overlay noresume os.taken=2026-12-28T19:05:09Z\n";

    fn variable(name: &str, text: &str) -> (String, Vec<u8>) {
        let bytes = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes);
        (format!("{VARIABLES}/{name}-{VENDOR}"), [6, 0, 0, 0].into_iter().chain(bytes).collect())
    }

    fn older(mounts: &str, line: &str, home: &str, more: &[(String, Vec<u8>)]) -> Option<Older> {
        let mut files: HashMap<String, Vec<u8>> = more.iter().cloned().collect();
        files.insert(MOUNTS.into(), mounts.into());
        files.insert(STARTED.into(), line.into());
        Older::read(&|p| files.get(p).cloned(), Path::new(home), Some("os.taken"))
    }

    #[test]
    fn the_restore_point_that_runs_is_known_from_its_mount() {
        let line = |root: &str| {
            format!("22 1 0:20 / /proc rw - proc proc rw\n30 1 0:25 {root} / ro,relatime shared:1 - btrfs /dev/sda2 rw\n31 30 0:25 /@home /home rw - btrfs /dev/sda2 rw\n")
        };
        assert_eq!(running_point(&line("/@/.snapshots/123/snapshot"), ""), Some(123));
        assert_eq!(running_point(&line("/@"), "quiet rootflags=subvol=/@ rw"), None);
        assert_eq!(running_point("", ""), None);
        // an older version from the boot menu
        let overlay = "30 1 0:40 / / rw,relatime - overlay overlay rw,lowerdir=/sysroot\n";
        let started = "root=UUID=1 rootflags=rw,subvol=@/.snapshots/12/snapshot systemd.volatile=overlay";
        assert_eq!(running_point(overlay, started), Some(12));
    }

    #[test]
    fn an_older_version_is_one_with_the_layer_in_memory() {
        let mounts = [LAYER, HOME].concat();
        let taken = Some(1_798_484_709);
        let is = older(&mounts, LINE, "/home/ada", &[]);
        assert_eq!(is, Some(Older { taken, home_stays: true, normal_next: false }));
        // the system itself, one that came back from a restore point, a live medium (an overlay too), and nothing to read
        let disk = "30 1 0:25 /@ / rw - btrfs /dev/sda2 rw\n";
        assert_eq!(older(disk, "quiet rootflags=subvol=@ rw", "/home/ada", &[]), None);
        assert_eq!(older(LAYER, "archisobasedir=os copytoram=n", "/root", &[]), None);
        assert_eq!(older("", "", "/home/ada", &[]), None);
        // a restore point without the layer: it can be written to, or not at all
        let bare = "30 1 0:25 /@/.snapshots/3/snapshot / ro - btrfs /dev/sda2 ro\n";
        assert_eq!(older(bare, "rootflags=subvol=@/.snapshots/3/snapshot", "/home/ada", &[]), None);
    }

    #[test]
    fn the_time_is_only_what_the_operating_system_wrote() {
        let taken = |word: &str| older(LAYER, &LINE.replace("os.taken=2026-12-28T19:05:09Z", word), "/home/ada", &[]).unwrap().taken;
        for odd in [
            "",
            "os.taken=",
            "os.taken=2026-12-28",
            "os.taken=2026-13-28T19:05:09Z",
            "os.taken=2026-12-28T19:05:09+1",
            "xos.taken=2026-12-28T19:05:09Z",
            "os.takenx=2026-12-28T19:05:09Z",
        ] {
            assert_eq!(taken(odd), None, "{odd}");
        }
        for (time, is) in [("1970-01-01T00:00:00Z", 0), ("2000-02-29T12:00:00Z", 951_825_600), ("2027-01-01T13:38:42Z", 1_798_810_722)] {
            assert_eq!(seconds(time), Some(is), "{time}");
        }
        // an operating system that names no word for it
        let files = |p: &str| (p == MOUNTS).then(|| LAYER.into()).or_else(|| (p == STARTED).then(|| LINE.into()));
        assert_eq!(Older::read(&files, Path::new("/"), None).unwrap().taken, None);
    }

    #[test]
    fn files_are_kept_only_on_a_disk_of_their_own() {
        let stays = |mounts: &str, home: &str| older(mounts, LINE, home, &[]).unwrap().home_stays;
        let all = [LAYER, HOME].concat();
        assert!(stays(&all, "/home/ada") && stays(&all, "/home"));
        assert!(!stays(LAYER, "/home/ada"), "the home folder is in the restore point");
        assert!(!stays(&all, "/root") && !stays(&all, "/homes/ada"), "one that is elsewhere");
        assert!(!stays(&[LAYER, "9 52 0:9 / /home rw - tmpfs tmpfs rw\n"].concat(), "/home/ada"), "one in memory");
        assert!(stays(&[LAYER, "9 52 0:9 / /my\\040home rw - ext4 /dev/sdb1 rw\n"].concat(), "/my home/ada"));
    }

    #[test]
    fn the_next_start_is_called_normal_only_when_it_is_known() {
        let next = |more: &[(&str, &str)]| {
            let more: Vec<_> = more.iter().map(|(n, t)| variable(n, t)).collect();
            older(LAYER, LINE, "/home/ada", &more).unwrap().normal_next
        };
        let here = ("LoaderInfo", "systemd-boot 259.1");
        assert!(next(&[here]));
        assert!(next(&[here, ("LoaderEntryDefault", "os-linux.efi"), ("LoaderEntryOneShot", "")]));
        assert!(!next(&[here, ("LoaderEntryOneShot", "snapshot-3-linux.conf")]));
        assert!(!next(&[here, ("LoaderEntryDefault", "Snapshot-3-linux.conf")]));
        assert!(!next(&[here, ("LoaderEntryDefault", "@saved")]));
        // (`default @saved` in loader.conf: what was started last starts again)
        assert!(!next(&[here, ("LoaderEntryLastBooted", "snapshot-3-linux.conf")]));
        assert!(!next(&[]) && !next(&[("LoaderInfo", "GRUB 2.16")]), "another boot loader says nothing of it");
    }

    #[test]
    fn what_can_be_lost_for_good_is_said_first() {
        let mut is = Older { taken: None, home_stays: true, normal_next: true };
        assert_eq!(
            is.says(),
            "This is an earlier version of your system. Apps you install and system settings you change here will be lost when you \
             restart. Your personal files are kept. The next restart takes you back to your current system."
        );
        (is.home_stays, is.normal_next) = (false, false);
        assert_eq!(
            is.says(),
            "Files you save here will be lost when you restart, and so will apps you install and system settings you change. This is \
             an earlier version of your system."
        );
        is.taken = Some(1_798_484_709);
        assert!(is.says().ends_with(&format!("This is your system as it was on {}.", date(1_798_484_709))));
    }

    #[test]
    fn a_date_reads_as_the_person_writes_it() {
        // noon, so that it is the same day in most places
        let noon = seconds("2026-12-28T12:00:00Z").unwrap();
        for plain in ["", "C", "C.UTF-8", "POSIX", "no_SUCH.UTF-8", "a\0b"] {
            assert_eq!(date_in(noon, plain), "2026-12-28", "{plain}");
        }
        assert_eq!(date_of_local("2026-12-28 23:59:59"), Some(date(noon)));
        assert_eq!((date_of_local(""), date_of_local("yesterday 10:00:00")), (None, None));
        // (only where the system has that language)
        let german = date_in(noon, "de_DE.UTF-8");
        assert!(["28.12.2026", "2026-12-28"].contains(&german.as_str()), "{german}");
        assert!(["12/28/2026", "2026-12-28"].contains(&date_in(noon, "en_US.UTF-8").as_str()));
    }
}
