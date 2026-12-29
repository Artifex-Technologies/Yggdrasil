//! What takes the room on a drive: every folder with what is in it, and the kinds of files, for Settings' map of a drive.
//!
//! Only looked at, never changed. Links are not followed, and nothing but this drive is entered: a folder that something else is
//! mounted on is left out before anything is asked of it (a network drive that does not answer would hold the count up). What of
//! the same drive is mounted in a second place counts once, and so does a file with several names. The restore points of the
//! system (snapper's `.snapshots`) are left out: they share nearly all they hold with the system itself, so their sizes would say
//! nothing.
//!
//! What is kept stays small, whatever is on the drive: of each folder its [`KEPT`] biggest things, and none under [`SMALL`]; the
//! rest is one number.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::way::unescaped;
use crate::{Computer, Stop};

/// A thing smaller than this has no block of its own.
pub const SMALL: u64 = 1 << 20;
/// How many things a folder keeps, the biggest first.
pub const KEPT: usize = 100;
/// How many endings of file names are told apart.
const ENDINGS: usize = 4096;
/// How often a count says how far it is.
const SAY: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 250 });

/// A folder or a file, and the room it takes on the drive.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thing {
    pub name: OsString,
    pub bytes: u64,
    pub folder: bool,
    /// The biggest things in this folder, the biggest first.
    pub things: Vec<Thing>,
}

impl Thing {
    /// What is in this folder beside its `things`.
    pub fn rest(&self) -> u64 {
        self.bytes.saturating_sub(self.things.iter().map(|t| t.bytes).sum())
    }

    /// The folder these names lead to from here.
    pub fn at(&self, way: &[OsString]) -> Option<&Thing> {
        way.iter().try_fold(self, |t, name| t.things.iter().find(|t| t.folder && t.name == *name))
    }

    /// Adds one thing of this folder.
    fn take(&mut self, thing: Thing) {
        self.bytes += thing.bytes;
        if thing.bytes >= SMALL {
            self.things.push(thing);
            if self.things.len() >= KEPT * 2 {
                self.sort();
            }
        }
    }

    fn sort(&mut self) {
        self.things.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        self.things.truncate(KEPT);
        self.things.shrink_to_fit();
    }
}

/// A drive, counted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map {
    pub top: Thing,
    /// What the files of each kind take, by the ending of their names ("mkv"), the most first. Files without one are not here.
    pub kinds: Vec<(String, u64)>,
    /// How many folders could not be looked into: they belong to the system or to somebody else.
    pub closed: u64,
    /// Restore points were left out.
    pub snapshots: bool,
}

/// What a count says while it goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// A game runs, and the count waits for its end (true); it goes on (false).
    Waits(bool),
    /// This much has been counted so far.
    Bytes(u64),
    Done(Map),
}

/// What is mounted, as far as a count of one drive has to know.
#[derive(Debug, Default, PartialEq)]
struct Mounts {
    all: HashSet<PathBuf>,
    /// More of the same drive, to be entered too.
    same: HashSet<PathBuf>,
}

impl Mounts {
    /// By the text of `/proc/self/mountinfo`, for the drive mounted at `top`. A btrfs drive has several parts, each mounted in its
    /// own place; a part that lies in one already counted (or has it in it) is the same files once more.
    fn new(mountinfo: &[u8], top: &Path) -> Mounts {
        // its drive, which part of it, and where
        let line = |l: &[u8]| {
            let f: Vec<&[u8]> = l.split(|b| *b == b' ').collect();
            Some((f.get(2)?.to_vec(), unescaped(f.get(3)?), unescaped(f.get(4)?)))
        };
        let mut lines: Vec<_> = mountinfo.split(|b| *b == b'\n').filter_map(line).collect();
        let all = lines.iter().map(|(_, _, at)| at.clone()).collect();
        // (of two in one place the later one is seen)
        let Some((drive, part, _)) = lines.iter().rfind(|(_, _, at)| at == top).cloned() else {
            return Mounts { all, ..Default::default() };
        };
        lines.sort_by_key(|(_, _, at)| at.components().count());
        let (mut parts, mut same) = (vec![part], HashSet::new());
        for (_, part, at) in lines.into_iter().filter(|(d, _, at)| *d == drive && at != top && at.starts_with(top)) {
            if !parts.iter().any(|p| p.starts_with(&part) || part.starts_with(p)) {
                parts.push(part);
                same.insert(at);
            }
        }
        Mounts { all, same }
    }
}

/// A thing's name as a person reads it, on one line.
pub fn label(name: &OsStr) -> String {
    crate::plain(&name.to_string_lossy())
}

/// The kind of a file, by its name: the ending in small letters. An ending that is only a number (`libc.so.6`) or long is none.
fn ending(name: &OsString) -> Option<String> {
    let (stem, end) = name.to_str()?.rsplit_once('.')?;
    let good = !stem.is_empty() && (1..=8).contains(&end.len()) && end.bytes().all(|b| b.is_ascii_alphanumeric());
    (good && end.bytes().any(|b| b.is_ascii_alphabetic())).then(|| end.to_ascii_lowercase())
}

/// A folder that is being counted: what is in it so far, and its folders still to go.
struct Open {
    thing: Thing,
    path: PathBuf,
    todo: Vec<(OsString, u64)>,
}

struct Count<'a> {
    mounts: Mounts,
    /// Files with several names that were met.
    met: HashSet<(u64, u64)>,
    kinds: HashMap<String, u64>,
    map: Map,
    bytes: u64,
    go: &'a mut dyn FnMut(u64) -> bool,
}

impl Count<'_> {
    /// Reads one folder: its files are counted, its folders are noted. None: stopped.
    fn open(&mut self, path: PathBuf, name: OsString, own: u64) -> Option<Open> {
        self.bytes += own;
        let mut open = Open { thing: Thing { name, bytes: own, folder: true, things: vec![] }, path, todo: vec![] };
        let Ok(list) = std::fs::read_dir(&open.path) else {
            self.map.closed += 1;
            return Some(open);
        };
        let dev = open.path.symlink_metadata().map(|m| m.dev()).unwrap_or_default();
        for e in list.flatten() {
            if !(self.go)(self.bytes) {
                return None;
            }
            let folder = e.file_type().is_ok_and(|t| t.is_dir());
            let mounted = folder.then(|| open.path.join(e.file_name())).filter(|p| self.mounts.all.contains(p));
            // (before anything is asked of it)
            if mounted.as_ref().is_some_and(|p| !self.mounts.same.contains(p)) {
                continue;
            }
            let (Ok(m), name) = (e.metadata(), e.file_name()) else { continue };
            let bytes = m.blocks() * 512;
            if m.is_dir() {
                // 256: the top of a part of a btrfs drive, which has a device number of its own
                let part = m.ino() == 256;
                if part && name == ".snapshots" {
                    self.map.snapshots = true;
                } else if m.dev() == dev || part || mounted.is_some() {
                    open.todo.push((name, bytes));
                }
                continue;
            }
            if m.nlink() > 1 && !self.met.insert((m.dev(), m.ino())) {
                continue;
            }
            self.bytes += bytes;
            if let Some(end) = ending(&name).filter(|e| self.kinds.len() < ENDINGS || self.kinds.contains_key(e)) {
                *self.kinds.entry(end).or_default() += bytes;
            }
            open.thing.take(Thing { name, bytes, ..Default::default() });
        }
        Some(open)
    }

    fn run(mut self, top: &Path) -> Option<Map> {
        let own = top.symlink_metadata().map_or(0, |m| m.blocks() * 512);
        // a list of its own instead of a function that calls itself: folders may lie very deep
        let mut way = vec![self.open(top.to_path_buf(), top.as_os_str().to_os_string(), own)?];
        loop {
            let last = way.last_mut()?;
            if let Some((name, own)) = last.todo.pop() {
                let path = last.path.join(&name);
                way.push(self.open(path, name, own)?);
                continue;
            }
            let mut done = way.pop()?.thing;
            done.sort();
            match way.last_mut() {
                Some(above) => above.thing.take(done),
                None => {
                    self.map.top = done;
                    self.map.kinds = self.kinds.into_iter().filter(|(_, bytes)| *bytes >= SMALL).collect();
                    self.map.kinds.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    return Some(self.map);
                }
            }
        }
    }
}

/// Counts what is on the drive mounted at `top`; `mountinfo` is the text of `/proc/self/mountinfo`. It waits while a game runs, and
/// ends when it is stopped, without a word. Meant for a thread of its own, after [`crate::background`].
pub fn count(top: &Path, mountinfo: &[u8], pc: &Computer, stop: &Stop, tell: &dyn Fn(Said)) {
    let mut patient = pc.patient(stop, |w| tell(Said::Waits(w)));
    let mut said = Instant::now();
    let mut go = |bytes| {
        if said.elapsed() >= SAY {
            said = Instant::now();
            tell(Said::Bytes(bytes));
        }
        patient()
    };
    let mounts = Mounts::new(mountinfo, top);
    let count = Count { mounts, met: HashSet::new(), kinds: HashMap::new(), map: Map::default(), bytes: 0, go: &mut go };
    if let Some(map) = count.run(top) {
        tell(Said::Done(map));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;

    struct Made(PathBuf);

    impl Made {
        fn new(tag: &str) -> Made {
            let dir = std::env::temp_dir().join(format!("cleanup-map-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("proc")).unwrap();
            fs::create_dir_all(dir.join("drive")).unwrap();
            Made(dir)
        }

        fn drive(&self) -> PathBuf {
            self.0.join("drive")
        }

        fn file(&self, rel: &str, megabytes: usize) {
            let path = self.drive().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![7u8; megabytes << 20]).unwrap();
        }

        fn count(&self, mountinfo: &str, stop: &Stop) -> Vec<Said> {
            let said = RefCell::new(vec![]);
            let proc = self.0.join("proc");
            let pc = Computer { proc: &proc, games: &[], installed: &|_| true, scopes: &Vec::new, in_scope: &|_, _| false, now: 0 };
            count(&self.drive(), mountinfo.as_bytes(), &pc, stop, &|s| said.borrow_mut().push(s));
            said.into_inner()
        }

        fn map(&self, mountinfo: &str) -> Map {
            match self.count(mountinfo, &Stop::default()).pop() {
                Some(Said::Done(m)) => m,
                other => panic!("{other:?}"),
            }
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(t: &Thing) -> Vec<(&str, u64)> {
        t.things.iter().map(|t| (t.name.to_str().unwrap(), t.bytes >> 20)).collect()
    }

    fn way(names: &[&str]) -> Vec<OsString> {
        names.iter().map(OsString::from).collect()
    }

    #[test]
    fn folders_with_what_is_in_them_the_biggest_first() {
        let m = Made::new("tree");
        m.file("Videos/a.mkv", 5);
        m.file("Videos/old/b.MKV", 3);
        m.file("Pictures/c.png", 2);
        m.file("disk.img", 4);
        fs::write(m.drive().join("Pictures/note.txt"), "a word").unwrap();
        std::os::unix::fs::symlink(m.drive().join("Videos"), m.drive().join("Films")).unwrap();
        fs::hard_link(m.drive().join("disk.img"), m.drive().join("Pictures/again.img")).unwrap();
        let map = m.map("");
        // the file with two names is counted at one of them
        assert_eq!(map.top.bytes >> 20, 14);
        assert_eq!(names(map.top.at(&way(&["Videos"])).unwrap()), [("a.mkv", 5), ("old", 3)]);
        assert_eq!(names(map.top.at(&way(&["Videos", "old"])).unwrap()), [("b.MKV", 3)]);
        assert_eq!(map.top.things[0].name, "Videos");
        assert!(map.top.at(&way(&["disk.img"])).is_none() && map.top.at(&way(&["Films"])).is_none(), "a file and a link are no folders");
        let pictures = map.top.at(&way(&["Pictures"])).unwrap();
        assert!(pictures.rest() > 0 && pictures.rest() < SMALL, "the note has no block: {}", pictures.rest());
        let kinds: Vec<(&str, u64)> = map.kinds.iter().map(|(k, b)| (k.as_str(), b >> 20)).collect();
        assert_eq!(kinds, [("mkv", 8), ("img", 4), ("png", 2)]);
        assert_eq!((map.closed, map.snapshots), (0, false));
    }

    /// Another drive is not entered, more of this one is, and the same files in a second place are not counted twice.
    #[test]
    fn only_this_drive_and_all_of_it_once() {
        let m = Made::new("mounts");
        for at in ["home/film.mkv", "usb/film.mkv", "again/film.mkv", "own/film.mkv"] {
            m.file(at, 2);
        }
        let d = m.drive().display().to_string();
        let mountinfo = format!(
            "20 1 0:28 / /proc rw - proc proc rw\n30 1 0:31 /@ {d} rw,noatime shared:1 - btrfs /dev/x rw\n31 30 0:31 /@home {d}/home rw shared:2 - btrfs /dev/x rw\n\
             32 30 8:17 / {d}/usb rw - ext4 /dev/y rw\n33 30 0:31 /@home/films {d}/again rw - btrfs /dev/x rw\n"
        );
        let map = m.map(&mountinfo);
        let mut there: Vec<&str> = names(&map.top).into_iter().map(|(n, _)| n).collect();
        there.sort();
        assert_eq!(there, ["home", "own"]);
    }

    #[test]
    fn what_may_not_be_read_is_told() {
        use std::os::unix::fs::PermissionsExt;
        let m = Made::new("closed");
        m.file("shut/a.bin", 2);
        let shut = m.drive().join("shut");
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
        let open = fs::read_dir(&shut).is_ok(); // (root may)
        let map = m.map("");
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(open || (map.closed == 1 && map.top.bytes < SMALL), "{map:?}");
    }

    #[test]
    fn a_folder_keeps_only_its_biggest() {
        let mut t = Thing::default();
        for n in 0..KEPT as u64 * 5 {
            t.take(Thing { name: n.to_string().into(), bytes: SMALL + n, ..Default::default() });
        }
        t.take(Thing { name: "small".into(), bytes: SMALL - 1, ..Default::default() });
        t.sort();
        assert_eq!((t.things.len(), t.things[0].bytes), (KEPT, SMALL + KEPT as u64 * 5 - 1));
        assert_eq!(t.rest() + t.things.iter().map(|t| t.bytes).sum::<u64>(), t.bytes);
    }

    #[test]
    fn it_says_how_far_it_is_and_ends_when_stopped() {
        let m = Made::new("stop");
        m.file("a", 1);
        m.file("b", 1);
        assert!(m.count("", &Stop::default()).iter().any(|s| matches!(s, Said::Bytes(b) if *b >= SMALL)));
        let stop = Stop::default();
        stop.stop();
        assert!(!m.count("", &stop).iter().any(|s| matches!(s, Said::Done(_))));
    }

    #[test]
    fn endings() {
        let e = |n: &str| ending(&n.into());
        assert_eq!(e("Film.MKV").as_deref(), Some("mkv"));
        assert_eq!(e("song.mp3").as_deref(), Some("mp3"));
        for none in ["libc.so.6", ".bashrc", "README", "a.", "x.averylongend", "x.b c"] {
            assert_eq!(e(none), None, "{none}");
        }
    }
}
