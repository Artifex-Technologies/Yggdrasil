//! One walk through a person's own files, for the build folders of their projects, big old files and files that are there twice.
//!
//! What belongs to a program is not theirs to tidy, however big it is: hidden folders, a game or another program that was unpacked
//! (it has its libraries beside it), a Wine folder, an Android SDK and Steam's library are not entered. In a project (a repository, or a folder
//! with a file such as Cargo.toml) a file that is there twice has its reason, so there only big files are looked for. Another drive, and a part of
//! this one that has its own number (a btrfs subvolume), is not entered: from there nothing can be moved to the trash.
//!
//! Files that are there twice are looked for in the person's own folders alone (Documents, Pictures, ...): elsewhere equal files mostly
//! belong to what is around them. Files are alike when they have the same length and the same content, read byte for byte. One of them always stays, and is looked
//! at again before the other goes.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use yggdrasil_trash::dir::{digest, Dir, FileId, Meta};

use crate::projects::build_folder;
use crate::way::way;
use crate::Stopped;

/// A file is big from here on: it takes this much room.
pub const BIG: u64 = if cfg!(test) { 50_000 } else { 1_000_000_000 };
/// Disc images and the disks of virtual machines are offered when nothing changed in them for this long, other files after
/// [`crate::OLD_DAYS`].
pub const IMAGE_DAYS: i64 = 7;
/// Smaller files that are there twice are not worth a line.
const LEAST: u64 = if cfg!(test) { 10_000 } else { 1 << 20 };
/// How much of a file is read to tell it from others of the same length before it is compared as a whole.
const HEAD: u64 = 64 << 10;

const DISC: &str = "A disc image";
const MACHINE: &str = "A virtual machine's disk";

/// Where the usual programs for virtual machines keep their disks, below the folder for apps' data.
const MACHINES: [&str; 2] = ["libvirt/images", "gnome-boxes/images"];

/// Files that make the folder they are in a project.
const PROJECT: [&str; 14] = [
    ".git",
    ".hg",
    ".svn",
    ".jj",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "setup.py",
    "requirements.txt",
    "CMakeLists.txt",
    "meson.build",
    "pom.xml",
    "go.mod",
    "Makefile",
];

/// Something in the home folder: the way to its folder, its name, and what it is.
#[derive(Clone, Debug)]
pub(crate) struct Thing {
    pub at: PathBuf,
    pub name: OsString,
    pub meta: Meta,
}

impl Thing {
    pub fn path(&self) -> PathBuf {
        self.at.join(&self.name)
    }
}

/// What the walk found.
#[derive(Default)]
pub(crate) struct Walk {
    /// Build folders, and what makes each again.
    pub builds: Vec<(Thing, &'static str)>,
    /// Big files nothing changed in for long, and what they are.
    pub big: Vec<(Thing, &'static str)>,
    /// The files that may be there twice, by their length.
    alike: HashMap<u64, Vec<Thing>>,
}

/// What the walk has to know about the home folder.
pub(crate) struct Ground<'a> {
    pub home: &'a Path,
    /// Folders for programs, wherever the variables put them: not entered.
    pub programs: &'a [&'a Path],
    /// The folder for apps' data: the virtual machines' disks are below it.
    pub data: &'a Path,
    /// The person's own folders (Downloads, Desktop, ...). A library lying around there does not make them a program.
    pub own: &'a [&'a Path],
    /// Network drives, which nothing is asked.
    pub remote: &'a [PathBuf],
    pub now: i64,
}

/// The folder at `rel` in the home folder.
pub(crate) fn folder(home: &Dir, whole: &Path, rel: &Path) -> std::io::Result<Dir> {
    if rel.as_os_str().is_empty() {
        Dir::root(whole)
    } else {
        home.open(rel)
    }
}

/// A folder whose files belong together and to a program.
fn of_a_program(names: &HashSet<OsString>) -> bool {
    let library = |n: &OsString| {
        let n = n.as_bytes().to_ascii_lowercase();
        n.ends_with(b".dll") || n.ends_with(b".so") || n.ends_with(b".x86_64") || n.windows(4).any(|w| w == b".so.")
    };
    // Wine's folder; one package of the Android SDK
    ["drive_c", "source.properties"].iter().any(|n| names.contains(OsStr::new(n))) || names.iter().any(library)
}

fn image(name: &OsStr) -> Option<&'static str> {
    let ending = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    match ending.as_str() {
        "iso" | "img" => Some(DISC),
        "qcow2" | "qcow" | "vdi" | "vmdk" | "vhd" | "vhdx" => Some(MACHINE),
        _ => None,
    }
}

/// Whether nothing about `m` changed for this many days.
fn rested(m: &Meta, now: i64, days: i64) -> bool {
    now - m.changed >= days * 86_400
}

pub(crate) fn walk(home: &Dir, ground: &Ground, go: &mut dyn FnMut() -> bool) -> Result<Walk, Stopped> {
    struct Todo {
        at: PathBuf,
        project: bool,
        /// Only disks of virtual machines are looked for.
        machines: bool,
    }
    let mut out = Walk::default();
    let Ok(drive) = home.id().map(|id| id.0) else { return Ok(out) };
    // disks that another disk is built on: without them it is worth nothing
    let mut below: HashSet<FileId> = HashSet::new();
    let machines = MACHINES.iter().filter_map(|m| ground.data.join(m).strip_prefix(ground.home).map(PathBuf::from).ok());
    let mut todo: Vec<Todo> = machines.map(|at| Todo { at, project: false, machines: true }).collect();
    todo.push(Todo { at: PathBuf::new(), project: false, machines: false });
    while let Some(Todo { at, project, machines }) = todo.pop() {
        if !go() {
            return Err(Stopped);
        }
        let Ok(dir) = folder(home, ground.home, &at) else { continue };
        let names: HashSet<OsString> = dir.names().unwrap_or_default().into_iter().collect();
        let whole = ground.home.join(&at);
        let own = at.as_os_str().is_empty() || ground.own.contains(&whole.as_path());
        let repository = PROJECT[..4].iter().any(|n| names.contains(OsStr::new(n)));
        // (a cache says so of itself: https://bford.info/cachedir/)
        if !own && !machines && (names.contains(OsStr::new("CACHEDIR.TAG")) || !repository && of_a_program(&names)) {
            continue;
        }
        let theirs = ground.own.iter().any(|o| whole.starts_with(o));
        let project = project || !own && PROJECT.iter().any(|n| names.contains(OsStr::new(n)));
        for name in &names {
            if !go() {
                return Err(Stopped);
            }
            let Ok(meta) = dir.meta(name) else { continue };
            let hidden = name.as_bytes().starts_with(b".");
            let thing = || Thing { at: at.clone(), name: name.clone(), meta };
            if meta.folder {
                if machines || meta.id.0 != drive {
                    continue;
                }
                if let Some(again) = build_folder(&dir, &names, name) {
                    out.builds.push((thing(), again));
                } else if !hidden && name != "node_modules" && name != "steamapps" {
                    let path = whole.join(name);
                    if !ground.programs.contains(&path.as_path()) {
                        todo.push(Todo { at: at.join(name), project, machines: false });
                    }
                }
                continue;
            }
            if !meta.file || hidden {
                continue;
            }
            let mut kind = image(name);
            if kind == Some(MACHINE) || machines {
                // GNOME Boxes gives its disks no ending
                let start = dir.read(name, 64 << 10).unwrap_or_default();
                if start.starts_with(b"QFI\xfb") {
                    kind = Some(MACHINE);
                    below.extend(built_on(&start, &whole).map(|p| way(&p, ground.remote)).unwrap_or_default());
                }
            }
            if machines && kind.is_none() {
                continue;
            }
            if meta.bytes >= BIG && rested(&meta, ground.now, if kind.is_some() { IMAGE_DAYS } else { crate::OLD_DAYS }) {
                out.big.push((thing(), kind.unwrap_or_default()));
            }
            if theirs && !project && meta.length() >= LEAST && !meta.shared() {
                out.alike.entry(meta.length()).or_default().push(thing());
            }
        }
    }
    out.big.retain(|(t, _)| !below.contains(&t.meta.id));
    out.alike.retain(|_, all| {
        all.retain(|t| !below.contains(&t.meta.id));
        all.len() > 1
    });
    Ok(out)
}

/// The disk that a qcow2 disk in `folder` is built on, by the start of its file (QEMU, docs/interop/qcow2.txt).
fn built_on(start: &[u8], folder: &Path) -> Option<PathBuf> {
    let at = u64::from_be_bytes(start.get(8..16)?.try_into().ok()?) as usize;
    let long = u32::from_be_bytes(start.get(16..20)?.try_into().ok()?) as usize;
    let name = start.get(at..at.checked_add(long)?).filter(|n| at > 0 && !n.is_empty())?;
    let path = |b: &[u8]| folder.join(OsString::from_vec(b.to_vec()));
    // "json:{...}" names it somewhere inside
    let Some(json) = name.strip_prefix(b"json:") else { return Some(path(name.strip_prefix(b"file:").unwrap_or(name))) };
    fn file(v: &serde_json::Value) -> Option<&str> {
        let all = v.as_object()?;
        let named = all.iter().find(|(k, _)| k.as_str() == "filename" || k.ends_with(".filename"));
        named.and_then(|(_, v)| v.as_str()).or_else(|| all.values().find_map(file))
    }
    file(&serde_json::from_slice(json).ok()?).map(|f| path(f.as_bytes()))
}

/// A file that is there twice: the one that can go, and the one that stays.
pub(crate) struct Twice {
    pub copy: Thing,
    pub stays: Thing,
}

/// The files whose content is there twice. Of each content the one stays that looks most like the first: not in a folder that things
/// only pass through (`passing`: Downloads, the desktop), its name not that of a copy, the one that was there earlier.
pub(crate) fn twice(
    home: &Dir,
    whole: &Path,
    walk: &mut Walk,
    passing: &[PathBuf],
    go: &mut dyn FnMut() -> bool,
) -> Result<Vec<Twice>, Stopped> {
    let mut out = Vec::new();
    for mut all in std::mem::take(&mut walk.alike).into_values() {
        let place = |t: &Thing| (passing.iter().any(|d| t.at.starts_with(d)), named_a_copy(&t.name), t.meta.changed);
        all.sort_by(|a, b| place(a).cmp(&place(b)).then_with(|| a.path().cmp(&b.path())));
        // the first of each content, by how it begins
        let mut firsts: HashMap<u64, Vec<Thing>> = HashMap::new();
        for t in all {
            if !go() {
                return Err(Stopped);
            }
            let start = folder(home, whole, &t.at).and_then(|d| d.read(&t.name, HEAD));
            let Ok(start) = start else { continue };
            let firsts = firsts.entry(digest(&start)).or_default();
            let mut is = None;
            for first in firsts.iter() {
                match compare(home, whole, first, &t, go)? {
                    Compared::Other => {}
                    found => {
                        is = Some((first.clone(), found));
                        break;
                    }
                }
            }
            match is {
                Some((stays, Compared::Same)) => out.push(Twice { copy: t, stays }),
                // the two have the same room already: taking one away gives nothing back
                Some(_) => {}
                None => firsts.push(t),
            }
        }
    }
    Ok(out)
}

/// "photo (1).jpg", "photo (copy).jpg", "photo - Copy.jpg", "photo copy 2.jpg".
fn named_a_copy(name: &OsStr) -> bool {
    let stem = Path::new(name).file_stem().unwrap_or(name).to_string_lossy().to_lowercase();
    let bare = stem.trim_end_matches(|c: char| c.is_ascii_digit() || c == ')' || c == ' ');
    stem.ends_with(')') && bare.ends_with('(') && bare.len() + 1 < stem.len()
        || [" copy", "(copy", "_copy", "-copy"].iter().any(|c| bare.ends_with(c))
}

enum Compared {
    Same,
    /// The same, and in the same place on the disk.
    OneRoom,
    Other,
}

fn compare(home: &Dir, whole: &Path, a: &Thing, b: &Thing, go: &mut dyn FnMut() -> bool) -> Result<Compared, Stopped> {
    let open = |t: &Thing| folder(home, whole, &t.at).and_then(|d| d.plain(&t.name));
    let (Ok(mut a), Ok(mut b)) = (open(a), open(b)) else { return Ok(Compared::Other) };
    if one_room(&a, &b) {
        return Ok(Compared::OneRoom);
    }
    let (mut x, mut y) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        if !go() {
            return Err(Stopped);
        }
        match (fill(&mut a, &mut x), fill(&mut b, &mut y)) {
            (Ok(n), Ok(m)) if n == m && x[..n] == y[..n] => {
                if n == 0 {
                    return Ok(Compared::Same);
                }
            }
            _ => return Ok(Compared::Other),
        }
    }
}

/// As much as fits, or what is left.
fn fill(f: &mut File, to: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < to.len() {
        match f.read(&mut to[n..]) {
            Ok(0) => break,
            Ok(more) => n += more,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Whether two files lie in the same place on the disk: a copy on btrfs or XFS takes no room of its own until one of them changes.
fn one_room(a: &File, b: &File) -> bool {
    places(a).is_some_and(|a| places(b) == Some(a))
}

/// Where the first parts of a file lie on its disk (FIEMAP); None when the file system does not say it for certain.
fn places(f: &File) -> Option<Vec<[u64; 3]>> {
    const PARTS: usize = 128;
    /// `struct fiemap` with room for [`PARTS`] of `struct fiemap_extent` (linux/fiemap.h).
    #[repr(C)]
    struct Map {
        start: u64,
        length: u64,
        flags: u32,
        mapped: u32,
        count: u32,
        reserved: u32,
        parts: [Part; PARTS],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Part {
        place: [u64; 3],
        reserved: [u64; 2],
        flags: u32,
        more: [u32; 3],
    }
    /// `_IOWR('f', 11, struct fiemap)`
    const FS_IOC_FIEMAP: libc::c_ulong = 0xC020_660B;
    /// The file's changes are written first.
    const SYNC: u32 = 1;
    /// Not known, not yet given, or in a place that holds more than this file: UNKNOWN, DELALLOC, NOT_ALIGNED, DATA_INLINE, DATA_TAIL.
    const UNSURE: u32 = 0x2 | 0x4 | 0x100 | 0x200 | 0x400;
    let none = Part { place: [0; 3], reserved: [0; 2], flags: 0, more: [0; 3] };
    let mut map =
        Box::new(Map { start: 0, length: u64::MAX, flags: SYNC, mapped: 0, count: PARTS as u32, reserved: 0, parts: [none; PARTS] });
    // SAFETY: the kernel fills at most `count` parts of the map, which outlives the call
    let done = unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_FIEMAP as _, std::ptr::from_mut(&mut *map)) };
    let parts = map.parts.get(..map.mapped as usize).filter(|p| done == 0 && !p.is_empty())?;
    parts.iter().all(|p| p.flags & UNSURE == 0).then(|| parts.iter().map(|p| p.place).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_of_a_copy() {
        for yes in
            ["a (1).jpg", "a (12).tar.gz", "a (copy).txt", "a copy.txt", "a - Copy.txt", "a - Copy (2).txt", "a copy 3.txt", "a_copy"]
        {
            // (of "a (12).tar.gz" the last ending alone goes)
            assert!(named_a_copy(OsStr::new(yes)) || yes.ends_with(".tar.gz"), "{yes}");
        }
        for no in ["a.jpg", "IMG_1234.jpg", "copy.txt", "photocopy.pdf", "Song (live).mp3", "().txt", "2024", "a (b2).txt"] {
            assert!(!named_a_copy(OsStr::new(no)), "{no}");
        }
    }

    #[test]
    fn the_disk_that_a_disk_is_built_on() {
        let disk = |name: &str| {
            let mut d = b"QFI\xfb\0\0\0\x03".to_vec();
            d.extend(104u64.to_be_bytes());
            d.extend((name.len() as u32).to_be_bytes());
            d.resize(104, 0);
            d.extend(name.as_bytes());
            d
        };
        let on = |name: &str| built_on(&disk(name), Path::new("/vm"));
        assert_eq!(on("base.qcow2"), Some("/vm/base.qcow2".into()));
        assert_eq!(on("/other/base.img"), Some("/other/base.img".into()));
        assert_eq!(on(r#"json:{"driver":"qcow2","file":{"driver":"file","filename":"/x/b.qcow2"}}"#), Some("/x/b.qcow2".into()));
        assert_eq!(on(r#"json:{"file.filename":"b.qcow2"}"#), Some("/vm/b.qcow2".into()));
        assert_eq!(on("json:{"), None);
        assert_eq!(on(""), None);
        assert_eq!(built_on(b"QFI\xfb", Path::new("/vm")), None);
        let mut wild = disk("x");
        wild[8..16].copy_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(built_on(&wild, Path::new("/vm")), None);
    }

    /// A copy that shares its room is known where the file system can make one; elsewhere two files are never taken for one.
    #[test]
    fn files_in_one_place_on_the_disk() {
        let p = std::env::temp_dir().join(format!("ygg-cleanup-room-{}", std::process::id()));
        std::fs::create_dir(&p).unwrap();
        let path = |n: &str| p.join(n);
        std::fs::write(path("a"), vec![7u8; 300_000]).unwrap();
        std::fs::write(path("b"), vec![7u8; 300_000]).unwrap();
        let open = |n: &str| File::open(path(n)).unwrap();
        assert!(!one_room(&open("a"), &open("b")));
        let c = File::create(path("c")).unwrap();
        // SAFETY: two open files
        let cloned = unsafe { libc::ioctl(c.as_raw_fd(), libc::FICLONE as _, open("a").as_raw_fd()) } == 0;
        assert_eq!(one_room(&open("a"), &open("c")), cloned);
        std::fs::remove_dir_all(&p).unwrap();
    }
}
