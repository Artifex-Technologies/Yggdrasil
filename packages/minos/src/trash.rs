//! Which trash takes what is deleted, and the trashes this user has on other drives than the home folder's.
//!
//! What lies on the home folder's drive goes to the home trash. Another drive that stays in the computer keeps what is deleted on
//! it, in a trash at its top (where the freedesktop specification has it; yggdrasil-trash checks and fills it). One that can be
//! pulled out has none, as on Windows: what is deleted there goes for good, and the window asks first. It asks as well where a
//! trash cannot be used, as on a full drive. Nothing is copied into a trash on another drive.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use yggdrasil_trash::dir::{why, Dir, Reads};
use yggdrasil_trash::{drive_roots, drive_top, Asked, Bin};

use crate::fileops::{self, items_word};
use crate::flush::{self, Kind};
use crate::places;
use crate::undo::Binned;

/// What became of things that were to go to the trash.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Trashed {
    /// The trashes they went to, and how many each took.
    pub taken: Vec<(PathBuf, usize)>,
    /// What went there, to put it back ([`crate::undo`]).
    pub items: Vec<Binned>,
    /// What no trash takes, by the reason. It is still where it was: the user is asked whether it is to go for good.
    pub refused: Vec<(NoTrash, Vec<Asked>)>,
    /// What stays, and why.
    pub failed: Vec<String>,
}

/// Why no trash takes something.
#[derive(Debug, PartialEq, Eq)]
pub enum NoTrash {
    /// The drive with this top has none, as it can be pulled out.
    Removable(PathBuf),
    /// The trash on the drive with this top cannot be used, or the home trash (None): why.
    Unusable(Option<PathBuf>, String),
}

/// What is asked about the computer's drives. The tests have made-up ones.
trait Drives {
    /// Where the drive that a folder is on is mounted.
    fn top(&self, dir: &Path) -> PathBuf;
    fn removable(&self, dir: &Path) -> bool;
}

/// The drives as they are now.
struct Now {
    mounts: String,
    /// Asked for once, and only when something is not on the home folder's drive.
    disks: OnceCell<Vec<places::Disk>>,
}

impl Drives for Now {
    fn top(&self, dir: &Path) -> PathBuf {
        places::mount_of(&self.mounts, dir).map_or_else(|| "/".into(), |m| m.point)
    }

    fn removable(&self, dir: &Path) -> bool {
        flush::kind_in(&self.mounts, dir, &|| self.disks.get_or_init(places::disks).clone()) == Kind::Removable
    }
}

/// The home trash at `home` with its folders, made for this user alone where nothing was trashed yet.
pub fn make_home(home: &Path) -> io::Result<Bin> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(home)?;
    Bin::make(Dir::root(home)?)
}

/// What is let go on the folder `dest` when that is a trash, or a link into one: these are to be deleted instead of moved there. None
/// for any other folder. What is in a trash already stays where it is.
pub fn dropped(items: &[PathBuf], dest: &Path) -> Option<Vec<PathBuf>> {
    fileops::leads_into_trash(dest).then(|| items.iter().filter(|p| fileops::trash_of(p).is_none()).cloned().collect())
}

/// Sends `items` to the trash of their drive; `home` is where the home trash is. What is gone already is passed over.
pub fn to_trash(items: &[PathBuf], home: &Path) -> Trashed {
    to_trash_on(&Now { mounts: places::mountinfo(), disks: OnceCell::new() }, items, home)
}

fn to_trash_on(drives: &dyn Drives, items: &[PathBuf], home: &Path) -> Trashed {
    let (mut out, mut reads) = (Trashed::default(), Reads::default());
    // what is chosen mostly lies in one folder: where its things go is looked up once
    for group in items.chunk_by(|a, b| a.parent() == b.parent()) {
        if let Err(e) = out.folder(drives, group, home, &mut reads) {
            out.failed.extend(group.iter().map(|i| line(i, &why(&e))));
        }
    }
    out
}

impl Trashed {
    /// All of `items` lie in one folder. The error is why none of them can go.
    fn folder(&mut self, drives: &dyn Drives, items: &[PathBuf], home: &Path, reads: &mut Reads) -> io::Result<()> {
        let folder = items[0].parent().ok_or_else(|| io::Error::other("it is a whole drive"))?.canonicalize()?;
        // nobody is asked about what cannot be deleted anyway
        changeable(&folder)?;
        let from = Dir::root(&folder)?;
        let way = match Way::find(drives, &folder, home) {
            Ok(way) => way,
            Err(no) => {
                self.refuse(no, items, reads);
                return Ok(());
            }
        };
        let missing = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
        let mut taken = 0;
        for item in items {
            let Some(name) = item.file_name() else {
                self.failed.push(line(item, "not a file or folder"));
                continue;
            };
            let place = folder.join(name);
            if place.starts_with(&way.root) || way.root.starts_with(&place) {
                self.failed.push(line(item, "it is the trash, or a part of it"));
                continue;
            }
            match way.bin.put(&from, name, &way.recorded.join(name)) {
                Ok(item) => {
                    taken += 1;
                    let record = way.bin.record(&item).unwrap_or_default();
                    let item = way.root.join("files").join(item);
                    crate::tagged::moved(&place, &item);
                    self.items.push(Binned { item, record, place, out: false });
                }
                Err(e) if missing(&e) && from.meta(name).is_err_and(|e| missing(&e)) => {}
                // the record needs a little room; deleting for good needs none
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)) => {
                    self.refuse(NoTrash::Unusable(drive_top(&way.root).map(PathBuf::from), why(&e)), std::slice::from_ref(item), reads)
                }
                Err(e) => self.failed.push(line(item, &why(&e))),
            }
        }
        if taken > 0 {
            match self.taken.iter_mut().find(|(root, _)| *root == way.root) {
                Some((_, n)) => *n += taken,
                None => self.taken.push((way.root, taken)),
            }
        }
        Ok(())
    }

    fn refuse(&mut self, no: NoTrash, items: &[PathBuf], reads: &mut Reads) {
        let asked = items.iter().map(|p| Asked::one_of(p.clone(), reads));
        match self.refused.iter_mut().find(|(r, _)| *r == no) {
            Some((_, all)) => all.extend(asked),
            None => self.refused.push((no, asked.collect())),
        }
    }
}

/// Where the things in one folder go.
struct Way {
    root: PathBuf,
    bin: Bin,
    /// The folder as a record names it: whole in the home trash, from the top of the drive in another.
    recorded: PathBuf,
}

impl Way {
    fn find(drives: &dyn Drives, folder: &Path, home: &Path) -> Result<Way, NoTrash> {
        let top = drives.top(folder);
        // a btrfs subvolume has a number of its own: nothing can be moved out of it in one step
        let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        // where the home trash is, or will be once it is made
        let near = home.ancestors().find_map(|a| a.canonicalize().ok());
        if near.is_some_and(|n| drives.top(&n) == top && dev(&n) == dev(folder)) {
            return make_home(home)
                .and_then(|bin| Ok(Way { root: home.canonicalize()?, bin, recorded: folder.into() }))
                .map_err(|e| NoTrash::Unusable(None, why(&e)));
        }
        if drives.removable(folder) {
            return Err(NoTrash::Removable(top));
        }
        if dev(&top) != dev(folder) {
            return Err(NoTrash::Unusable(Some(top), "this folder is a separate part of the drive (such as a btrfs subvolume)".into()));
        }
        let recorded = folder.strip_prefix(&top).unwrap_or(folder).to_path_buf();
        match Bin::on_drive(&top) {
            Ok((root, mut bin)) => {
                bin.any_case = fileops::folds(&top);
                Ok(Way { root, bin, recorded })
            }
            Err(e) => Err(NoTrash::Unusable(Some(top), why(&e))),
        }
    }
}

/// An error when nothing can be taken out of the folder: it is another user's, or the drive can only be read.
fn changeable(dir: &Path) -> io::Result<()> {
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
    // SAFETY: a NUL-terminated path
    match unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn line(item: &Path, why: &str) -> String {
    format!("{}: {why}", item.file_name().unwrap_or(item.as_os_str()).to_string_lossy())
}

/// A trash of this user on another drive than the home folder's, with something in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    pub root: PathBuf,
    pub items: usize,
}

impl Elsewhere {
    /// "Also on DATA: 12 items"
    pub fn line(&self) -> String {
        format!("Also on {}: {}", drive_top(&self.root).map(places::drive_name).unwrap_or_default(), items_word(self.items))
    }
}

/// Those on the drives mounted at `tops`. One that must not be used is passed over ([`Bin::at`]), and of a drive that is mounted
/// at two places one is told.
pub fn elsewhere(tops: &[PathBuf]) -> Vec<Elsewhere> {
    let mut seen = HashSet::new();
    let mut new = |root: &Path| std::fs::metadata(root).is_ok_and(|m| seen.insert((m.dev(), m.ino())));
    let found = tops
        .iter()
        .flat_map(|top| drive_roots(top))
        .map(|root| Elsewhere { items: Bin::at(&root).map_or(0, |bin| bin.names().len()), root });
    found.filter(|e| e.items > 0 && new(&e.root)).collect()
}

/// Where to look for them, by a copy of /proc/self/mountinfo: the drives in this computer, and the network and cloud folders, each
/// of which can take its time.
pub fn tops(mountinfo: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (far, near): (Vec<_>, Vec<_>) =
        places::mounts(mountinfo).filter(|m| !places::pseudo_fs(m.fstype)).partition(|m| places::slow_fs(m.fstype));
    let points = |mounts: Vec<places::Mount>| mounts.into_iter().map(|m| m.point).collect();
    (points(near), points(far))
}

/// What the trash at `root` is called, given the layout's word for a trash: "Trash", or "Trash on STICK".
pub fn name(root: &Path, trash: &str) -> String {
    match drive_top(root) {
        Some(top) => format!("{trash} on {}", places::drive_name(top)),
        None => trash.into(),
    }
}

/// The status line after things went to the trash; empty when nothing did.
pub fn status(t: &Trashed, trash: &str) -> String {
    let taken: Vec<String> = t.taken.iter().map(|(root, n)| format!("{} to the {}", items_word(*n), name(root, trash))).collect();
    let mut parts = vec![];
    if !taken.is_empty() {
        parts.push(format!("Moved {}", taken.join(" and ")));
    }
    if !t.failed.is_empty() {
        parts.push(format!("{} could not be deleted: {}", t.failed.len(), t.failed.join("; ")));
    }
    parts.join("; ")
}

/// Why the user is asked about what no trash took: "STICK has no Trash."
pub fn why_asked(refused: &[(NoTrash, Vec<Asked>)], trash: &str) -> String {
    let one = |(no, _): &(NoTrash, Vec<Asked>)| match no {
        NoTrash::Removable(top) => format!("{} has no {trash}.", places::drive_name(top)),
        NoTrash::Unusable(None, why) => format!("The {trash} cannot be used: {why}."),
        NoTrash::Unusable(Some(top), why) => format!("The {trash} on {} cannot be used: {why}.", places::drive_name(top)),
    };
    refused.iter().map(one).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fileops::{is_trash_folder, restore_from_trash};
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let d = std::env::temp_dir().join(format!("minos-trash-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Tmp(d.canonicalize().unwrap())
        }

        /// A file with its own path in it.
        fn file(&self, at: &str) -> PathBuf {
            let p = self.0.join(at);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, at).unwrap();
            p
        }

        fn home(&self) -> PathBuf {
            self.0.join("home/data/Trash")
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Every folder directly in the test's own is a drive; "stick" can be pulled out.
    impl Drives for Tmp {
        fn top(&self, dir: &Path) -> PathBuf {
            self.0.join(dir.strip_prefix(&self.0).unwrap().iter().next().unwrap_or_default())
        }
        fn removable(&self, dir: &Path) -> bool {
            self.top(dir).ends_with("stick")
        }
    }

    fn uid() -> u32 {
        // SAFETY: always succeeds
        unsafe { libc::geteuid() }
    }

    fn mode(p: &Path, mode: u32) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(dir).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    fn place_in(root: &Path, item: &str) -> String {
        let text = std::fs::read_to_string(root.join("info").join(format!("{item}.trashinfo"))).unwrap();
        crate::fileops::trashinfo_path(&text).unwrap().to_str().unwrap().into()
    }

    #[test]
    fn at_home_it_goes_to_the_home_trash_and_comes_back() {
        let t = Tmp::new("home");
        let (a, b) = (t.file("home/docs/a.txt"), t.file("home/docs/b.txt"));
        // the same folder by a link: put back where it is, not where the link led
        symlink(t.0.join("home/docs"), t.0.join("home/link")).unwrap();
        let r = to_trash_on(&t, &[a.clone(), t.0.join("home/link/b.txt")], &t.home());
        let places: Vec<_> = r.items.iter().map(|b| (b.item.clone(), b.place.clone())).collect();
        let files = t.home().join("files");
        assert_eq!(places, [(files.join("a.txt"), a.clone()), (files.join("b.txt"), b.clone())], "where each lies and came from");
        assert_eq!(Trashed { items: vec![], ..r }, Trashed { taken: vec![(t.home(), 2)], ..Default::default() });
        assert!(!a.exists() && !b.exists());
        assert_eq!(std::fs::metadata(t.home()).unwrap().permissions().mode() & 0o777, 0o700, "made for this user alone");
        assert_eq!(place_in(&t.home(), "b.txt"), b.to_str().unwrap());
        let back = restore_from_trash(&t.home(), &[t.home().join("files/a.txt"), t.home().join("files/b.txt")]);
        assert_eq!((back.restored, back.failed), (2, vec![]));
        assert_eq!(std::fs::read_to_string(b).unwrap(), "home/docs/b.txt");
    }

    /// YGG-361: Trash neither showed nor restored it. The record names the way from the drive's top, so it also comes back when
    /// the drive is mounted somewhere else.
    #[test]
    fn a_second_drive_keeps_what_is_deleted_on_it_and_gives_it_back() {
        let t = Tmp::new("second");
        let items = [t.file("disk/docs/a.txt"), t.file("disk/b.txt")];
        let root = t.0.join("disk").join(format!(".Trash-{}", uid()));
        let r = to_trash_on(&t, &items, &t.home());
        let places: Vec<_> = r.items.iter().map(|b| (b.item.clone(), b.place.clone())).collect();
        assert_eq!(places, [(root.join("files/a.txt"), items[0].clone()), (root.join("files/b.txt"), items[1].clone())]);
        assert_eq!(Trashed { items: vec![], ..r }, Trashed { taken: vec![(root.clone(), 2)], ..Default::default() });
        assert!(names(&t.0.join("home")).is_empty(), "nothing is put on the home folder's drive");
        assert_eq!((place_in(&root, "a.txt"), place_in(&root, "b.txt")), ("docs/a.txt".into(), "b.txt".into()));
        assert_eq!(elsewhere(&[t.0.join("disk")]), [Elsewhere { root: root.clone(), items: 2 }]);
        std::fs::remove_dir(t.0.join("disk/docs")).unwrap();
        std::fs::rename(t.0.join("disk"), t.0.join("moved")).unwrap();
        let root = t.0.join("moved").join(root.file_name().unwrap());
        assert!(is_trash_folder(&root.join("files")));
        let back = restore_from_trash(&root, &[root.join("files/a.txt"), root.join("files/b.txt")]);
        assert_eq!((back.restored, back.failed), (2, vec![]));
        assert_eq!(std::fs::read_to_string(t.0.join("moved/docs/a.txt")).unwrap(), "disk/docs/a.txt");
        assert!(t.0.join("moved/b.txt").exists() && names(&root.join("info")).is_empty());
    }

    /// OneDrive, Dropbox and Box have one file for both names.
    #[test]
    fn in_a_cloud_without_regard_to_capitals_both_items_are_kept() {
        let t = Tmp::new("capitals");
        let items = ["disk/Notes.txt", "disk/docs/notes.txt"].map(|f| t.file(f));
        crate::fileops::tests::FOLDS.set(true);
        let r = to_trash_on(&t, &items, &t.home());
        let kept: Vec<_> = r.items.iter().map(|b| b.item.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(kept, ["Notes.txt", "notes.2.txt"]);
        // (back in two folders, where nothing is in their way)
        let back = restore_from_trash(&r.taken[0].0, &r.items.iter().map(|b| b.item.clone()).collect::<Vec<_>>());
        assert_eq!((back.restored, back.failed, items.iter().all(|p| p.exists())), (2, vec![], true));
    }

    /// YGG-361: it went into a hidden folder on the stick, which stayed full.
    #[test]
    fn a_stick_has_no_trash_and_what_is_on_it_waits_for_an_answer() {
        let t = Tmp::new("stick");
        let items = [t.file("stick/a.txt"), t.file("stick/docs/b.txt")];
        let r = to_trash_on(&t, &items, &t.home());
        assert_eq!(r.refused, [(NoTrash::Removable(t.0.join("stick")), items.map(Asked::about).to_vec())]);
        assert!(r.taken.is_empty() && r.failed.is_empty());
        assert_eq!(names(&t.0.join("stick")), ["a.txt", "docs"], "nothing is made there");
        assert_eq!(why_asked(&r.refused, "Trash"), "stick has no Trash.");
    }

    #[test]
    fn what_no_trash_can_take_is_neither_copied_nor_lost() {
        let t = Tmp::new("unusable");
        let own = format!(".Trash-{}", uid());
        // the name of the trash leads somewhere else
        let a = t.file("linked/a.txt");
        t.file("home/other/keep");
        symlink(t.0.join("home/other"), t.0.join("linked").join(&own)).unwrap();
        let r = to_trash_on(&t, std::slice::from_ref(&a), &t.home());
        let why = "it is a link to somewhere else".to_string();
        assert_eq!(r.refused, [(NoTrash::Unusable(Some(t.0.join("linked")), why), vec![Asked::about(a.clone())])]);
        assert_eq!(why_asked(&r.refused, "Recycle Bin"), "The Recycle Bin on linked cannot be used: it is a link to somewhere else.");
        assert!(a.exists() && names(&t.0.join("home/other")) == ["keep"] && !t.home().exists());
        if uid() != 0 {
            // the top is someone else's, a folder on it is not
            let b = t.file("data/mine/b.txt");
            mode(&t.0.join("data"), 0o555);
            let r = to_trash_on(&t, std::slice::from_ref(&b), &t.home());
            mode(&t.0.join("data"), 0o755);
            assert_eq!(r.refused, [(NoTrash::Unusable(Some(t.0.join("data")), "permission denied".into()), vec![Asked::about(b.clone())])]);
            assert!(b.exists() && !t.home().exists());
            // what cannot be deleted at all is no question
            let c = t.file("stick/locked/c.txt");
            mode(c.parent().unwrap(), 0o555);
            let r = to_trash_on(&t, std::slice::from_ref(&c), &t.home());
            mode(c.parent().unwrap(), 0o755);
            assert_eq!(r, Trashed { failed: vec!["c.txt: permission denied".into()], ..Default::default() });
        }
    }

    #[test]
    fn the_trash_itself_a_drive_and_what_is_gone_are_not_trashed() {
        let t = Tmp::new("itself");
        let a = t.file("home/a.txt");
        t.file("home/data/Trash/files/old");
        let all = ["/".into(), "".into(), a.clone(), t.0.join("home/gone"), t.0.join("home/data"), t.home().join("files")];
        let r = to_trash_on(&t, &all, &t.home());
        assert_eq!(r.taken, [(t.home(), 1)]);
        assert_eq!(
            r.failed,
            [
                "/: it is a whole drive",
                ": it is a whole drive",
                "data: it is the trash, or a part of it",
                "files: it is the trash, or a part of it"
            ]
        );
        assert_eq!(names(&t.home().join("files")), ["a.txt", "old"]);
        assert_eq!(names(&t.home().join("info")), ["a.txt.trashinfo"]);
        assert_eq!(to_trash_on(&t, std::slice::from_ref(&a), &t.home()), Trashed::default(), "Delete pressed twice");
        if uid() != 0 {
            // that it is not there does not hide why the trash failed
            mode(&t.home().join("info"), 0o555);
            let r = to_trash_on(&t, &[a], &t.home());
            mode(&t.home().join("info"), 0o755);
            assert_eq!(r, Trashed { failed: vec!["a.txt: permission denied".into()], ..Default::default() });
        }
    }

    /// YGG-368: what was dropped on a trash was moved into it without a record, over what had the same name there.
    #[test]
    fn what_is_dropped_on_a_trash_is_deleted_instead_and_a_part_of_one_stays() {
        let t = Tmp::new("dropped");
        let root = t.0.join("disk").join(format!(".Trash-{}", uid()));
        let old = t.file(&format!("disk/.Trash-{}/files/old/x.txt", uid()));
        let a = t.file("disk/a.txt");
        symlink(root.join("files"), t.0.join("disk/bin")).unwrap();
        for dest in [root.clone(), root.join("files"), root.join("files/old"), root.join("info"), t.0.join("disk/bin")] {
            assert_eq!(dropped(&[a.clone(), old.clone()], &dest), Some(vec![a.clone()]), "{}", dest.display());
        }
        assert_eq!(dropped(&[a, old], &t.0.join("disk")), None, "out of the trash it is a move");
    }

    #[test]
    fn trashes_on_other_drives_are_found_when_they_are_ours_and_hold_something() {
        let t = Tmp::new("found");
        let own = |drive: &str| t.0.join(drive).join(format!(".Trash-{}", uid()));
        let fill = |root: &Path, n: usize| {
            for d in ["files", "info"] {
                std::fs::create_dir_all(root.join(d)).unwrap();
            }
            (0..n).for_each(|i| std::fs::write(root.join("files").join(i.to_string()), "x").unwrap());
            mode(root, 0o700);
        };
        fill(&own("disk"), 3);
        fill(&own("empty"), 0);
        fill(&t.0.join("shared/.Trash").join(uid().to_string()), 1);
        mode(&t.0.join("shared/.Trash"), 0o1777);
        fill(&own("open"), 2);
        mode(&own("open"), 0o777);
        std::fs::create_dir(t.0.join("linked")).unwrap();
        symlink(own("disk"), own("linked")).unwrap();
        fill(&t.0.join("other").join(format!(".Trash-{}", uid() + 1)), 4);
        // the same drive mounted at a second place
        symlink(t.0.join("disk"), t.0.join("again")).unwrap();
        let tops: Vec<PathBuf> =
            ["disk", "empty", "none", "shared", "open", "linked", "other", "again"].iter().map(|d| t.0.join(d)).collect();
        let found = elsewhere(&tops);
        assert_eq!(
            found,
            [Elsewhere { root: own("disk"), items: 3 }, Elsewhere { root: t.0.join("shared/.Trash").join(uid().to_string()), items: 1 }]
        );
    }

    #[test]
    fn network_and_cloud_folders_are_looked_at_apart() {
        let mounts = "\
22 1 0:21 / / rw - btrfs /dev/nvme0n1p2 rw\n\
23 22 0:5 / /proc rw - proc proc rw\n\
24 22 0:40 / /home/u/ProtonDrive rw - fuse.rclone proton: rw\n\
25 22 8:17 / /run/media/u/MY\\040STICK rw - vfat /dev/sdb1 rw\n\
26 22 0:44 / /mnt/later rw - autofs systemd-1 rw\n\
27 22 0:41 / /mnt/server rw - nfs4 server:/x rw\n";
        let paths = |p: &[&str]| p.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(tops(mounts), (paths(&["/", "/run/media/u/MY STICK"]), paths(&["/home/u/ProtonDrive", "/mnt/server"])));
    }

    #[test]
    fn the_texts_say_which_trash_and_what_failed() {
        let own = |top: &str| PathBuf::from(top).join(format!(".Trash-{}", uid()));
        let home = PathBuf::from("/home/u/.local/share/Trash");
        assert_eq!(Elsewhere { root: own("/run/media/u/DATA"), items: 12 }.line(), "Also on DATA: 12 items");
        assert_eq!(Elsewhere { root: own("/"), items: 1 }.line(), "Also on the system drive: 1 item");
        assert_eq!(name(&home, "Recycle Bin"), "Recycle Bin");
        assert_eq!(name(&own("/run/media/u/DATA"), "Trash"), "Trash on DATA");
        assert_eq!(name(&own("/"), "Trash"), "Trash on the system drive");
        let mut t = Trashed { taken: vec![(home, 1)], ..Default::default() };
        assert_eq!(status(&t, "Trash"), "Moved 1 item to the Trash");
        t.taken.push((own("/mnt/data"), 3));
        assert_eq!(status(&t, "Trash"), "Moved 1 item to the Trash and 3 items to the Trash on data");
        t.failed = vec!["a: permission denied".into()];
        assert!(status(&t, "Trash").ends_with("on data; 1 could not be deleted: a: permission denied"));
        t.taken.clear();
        assert_eq!(status(&t, "Trash"), "1 could not be deleted: a: permission denied");
        assert_eq!(status(&Trashed::default(), "Trash"), "", "nothing was there any more: nothing to say");
        let full = NoTrash::Unusable(None, "the drive is full".into());
        assert_eq!(why_asked(&[(full, vec![])], "Trash"), "The Trash cannot be used: the drive is full.");
    }
}
