//! On made-up folders in the temporary folder only. Links and folders are swapped while a removal runs through its `go`, which
//! is asked before every entry.

use super::dir::{leads_down, remove_tree, Dir, Sweep, Tally};
use super::*;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

/// A made-up folder, removed when the test ends.
struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("ygg-trash-{tag}-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        Tmp(p)
    }

    fn file(&self, rel: &str, bytes: usize) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![b'x'; bytes]).unwrap();
        p
    }

    fn dir(&self, rel: &str) -> Dir {
        Dir::root(&self.0.join(rel)).unwrap()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn blocks(p: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(p).unwrap().blocks() * 512
}

fn n(s: &str) -> &OsStr {
    OsStr::new(s)
}

#[test]
fn a_folder_below_is_opened_by_real_folders_only() {
    let t = Tmp::new("open");
    t.file("home/a/b/f", 1);
    t.file("outside/f", 1);
    symlink(t.0.join("outside"), t.0.join("home/link")).unwrap();
    symlink(t.0.join("outside"), t.0.join("home/a/link")).unwrap();
    let home = t.dir("home");
    assert!(home.open(Path::new("a/b")).is_ok());
    let code = |rel: &str| home.open(Path::new(rel)).unwrap_err().raw_os_error();
    assert_eq!(code("link"), Some(libc::ELOOP));
    assert_eq!(code("a/link"), Some(libc::ELOOP));
    assert_eq!(code("link/f"), Some(libc::ELOOP), "a link on the way");
    assert_eq!(code("a/b/f"), Some(libc::ENOTDIR));
    assert_eq!(code("gone"), Some(libc::ENOENT));
    for climbs in ["..", "a/../../outside", "/", "", "."] {
        assert!(!leads_down(Path::new(climbs)), "{climbs}");
        assert!(home.open(Path::new(climbs)).is_err() && home.make(Path::new(climbs)).is_err(), "{climbs}");
    }
}

/// Opening is the only way into a folder, for measuring and for removing. Only opened here, on a mount every Linux has.
#[test]
fn a_mount_point_is_not_entered() {
    let top = Dir::root(Path::new("/")).unwrap();
    for rel in ["proc", "proc/self"] {
        let e = top.open(Path::new(rel)).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EXDEV), "{rel}");
        assert_eq!(dir::why(&e), "another drive is mounted there");
    }
    let mut c = Tally::default();
    assert!(c.add(&top, n("proc"), &mut || true));
    assert!(c.partial && c.bytes == 0);
}

#[test]
fn removing_never_follows_a_link_and_gives_the_blocks_back() {
    let t = Tmp::new("links");
    let big = t.file("cache/app/deep/big", 100_000);
    t.file("outside/keep", 10);
    symlink(t.0.join("outside"), t.0.join("cache/app/deep/out")).unwrap();
    symlink(t.0.join("outside/keep"), t.0.join("cache/app/file-link")).unwrap();
    symlink("/nowhere/at/all", t.0.join("cache/app/broken")).unwrap();
    let room = blocks(&big);
    assert!(room >= 100_000);
    let mut go = || true;
    let mut s = Sweep::new(&mut go);
    assert!(s.remove(&t.dir("cache"), n("app")));
    assert!(s.freed >= room, "{} of {room}", s.freed);
    assert!(!t.0.join("cache/app").exists());
    assert!(t.0.join("outside/keep").exists());
}

/// While a folder is being emptied, someone moves it away and puts a link to another folder in its place.
#[test]
fn a_folder_swapped_for_a_link_while_it_is_emptied_leads_nowhere() {
    let t = Tmp::new("swap");
    for f in ["1", "2", "3"] {
        t.file(&format!("cache/app/{f}"), 10);
        t.file(&format!("outside/{f}"), 10);
    }
    let (cache, aside, outside) = (t.0.join("cache/app"), t.0.join("aside"), t.0.join("outside"));
    let mut asked = 0;
    let mut go = || {
        asked += 1;
        // the first question is about the folder, the second about the first file in it
        if asked == 2 {
            fs::rename(&cache, &aside).unwrap();
            symlink(&outside, &cache).unwrap();
        }
        true
    };
    let mut s = Sweep::new(&mut go);
    assert!(!s.remove(&t.dir("cache"), n("app")), "the name is not the folder that was emptied");
    assert_eq!(s.left_count, 1);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 3, "the folder the link leads to is whole");
    assert_eq!(fs::read_dir(&aside).unwrap().count(), 0, "the folder that was held is the one that was emptied");
}

/// The names of a folder are listed first; by the time each has its turn it may be something else.
#[test]
fn a_name_that_vanishes_or_becomes_something_else_is_taken_as_it_is_then() {
    let t = Tmp::new("change");
    t.file("cache/1-file", 10);
    t.file("cache/2-dir/f", 10);
    t.file("cache/3-gone", 10);
    t.file("outside/keep", 10);
    let c = t.0.join("cache");
    let outside = t.0.join("outside");
    let mut first = true;
    let mut go = || {
        if std::mem::take(&mut first) {
            fs::remove_file(c.join("1-file")).unwrap();
            fs::create_dir(c.join("1-file")).unwrap();
            fs::write(c.join("1-file/new"), "x").unwrap();
            fs::remove_dir_all(c.join("2-dir")).unwrap();
            symlink(&outside, c.join("2-dir")).unwrap();
            fs::remove_file(c.join("3-gone")).unwrap();
        }
        true
    };
    let mut s = Sweep::new(&mut go);
    s.empty(&t.dir("cache"));
    assert_eq!(s.left_count, 0, "{:?}", s.left);
    assert_eq!(fs::read_dir(&c).unwrap().count(), 0);
    assert!(outside.join("keep").exists());
}

#[test]
fn a_removal_that_is_stopped_leaves_the_rest() {
    let t = Tmp::new("stop");
    for i in 0..10 {
        t.file(&format!("cache/{i}"), 10);
    }
    let mut left = 4;
    let mut go = || {
        left -= 1;
        left >= 0
    };
    let mut s = Sweep::new(&mut go);
    s.empty(&t.dir("cache"));
    assert_eq!(s.left_count, 0, "what was not reached is not a failure");
    assert_eq!(fs::read_dir(t.0.join("cache")).unwrap().count(), 6);
}

#[test]
fn locked_folders_of_this_user_are_opened_up_and_what_stays_is_named() {
    let t = Tmp::new("locked");
    t.file("cache/a/b/f", 10);
    let mode = |rel: &str, m| fs::set_permissions(t.0.join(rel), fs::Permissions::from_mode(m)).unwrap();
    mode("cache/a/b", 0o000);
    mode("cache/a", 0o555);
    let mut tally = Tally::default();
    assert!(tally.add(&t.dir("cache"), n("a"), &mut || true));
    // root reads every folder (CI's container)
    if unsafe { libc::geteuid() } != 0 {
        assert!(tally.partial, "measuring changes no rights: it says that it could not look");
    }
    assert_eq!(fs::metadata(t.0.join("cache/a/b")).unwrap().permissions().mode() & 0o777, 0);
    let mut go = || true;
    let mut s = Sweep::new(&mut go);
    assert!(s.remove(&t.dir("cache"), n("a")), "{:?}", s.left);
    // a folder that keeps getting something new stays, and so does the one it is in: told as one thing
    t.file("cache/x/busy/f", 10);
    t.file("cache/x/z", 10);
    let busy = t.0.join("cache/x/busy");
    let mut i = 0;
    let mut go = || {
        i += 1;
        if busy.exists() {
            let _ = fs::write(busy.join(format!("new{i}")), "x");
        }
        true
    };
    let mut s = Sweep::new(&mut go);
    assert!(!s.remove(&t.dir("cache"), n("x")));
    assert_eq!(s.left_count, 1, "{:?}", s.left);
    assert_eq!((s.left[0].path.as_path(), s.left[0].why.as_str()), (Path::new("x/busy"), "something new was added to it in the meantime"));
}

#[test]
fn names_that_are_not_utf8_are_put_in_the_trash_and_removed() {
    let t = Tmp::new("bytes");
    let odd = OsStr::from_bytes(b"caf\xe9\xff.txt");
    fs::create_dir_all(t.0.join("home/Downloads")).unwrap();
    fs::write(t.0.join("home/Downloads").join(odd), "x").unwrap();
    let bin = Bin::make(t.dir("home").make(Path::new("data/Trash")).unwrap()).unwrap();
    bin.put(&t.dir("home/Downloads"), odd, &t.0.join("home/Downloads").join(odd)).unwrap();
    assert_eq!(bin.names(), [odd]);
    let record = fs::read_to_string(t.0.join("home/data/Trash/info").join(record_name(odd))).unwrap();
    assert!(record.contains("/home/Downloads/caf%E9%FF.txt\n"), "{record}");
    let mut go = || true;
    assert!(bin.remove(odd, &mut Sweep::new(&mut go)));
    assert_eq!(fs::read_dir(t.0.join("home/data/Trash/info")).unwrap().count(), 0, "its record goes with it");
}

#[test]
fn a_file_with_several_names_counts_once_and_only_when_all_are_there() {
    let t = Tmp::new("hard");
    let a = t.file("cache/a", 50_000);
    fs::hard_link(&a, t.0.join("cache/b")).unwrap();
    let room = blocks(&a);
    let count = || {
        let mut c = Tally::default();
        assert!(c.add_contents(&t.dir("cache"), &mut || true));
        c.bytes
    };
    assert_eq!(count(), room);
    // a third name outside: removing the two here gives nothing back
    fs::hard_link(&a, t.0.join("outside")).unwrap();
    assert_eq!(count(), 0);
    let empty = || {
        let mut go = || true;
        let mut s = Sweep::new(&mut go);
        s.empty(&t.dir("cache"));
        s.freed
    };
    assert_eq!(empty(), 0);
    fs::hard_link(t.0.join("outside"), t.0.join("cache/a")).unwrap();
    fs::rename(t.0.join("outside"), t.0.join("cache/b")).unwrap();
    assert_eq!(empty(), room, "given back with the last name");
}

#[test]
fn measuring_counts_blocks_and_the_newest_change_and_can_be_stopped() {
    let t = Tmp::new("measure");
    let f = t.file("cache/a/f", 5000);
    // a file with a hole: long, but it takes no room
    fs::File::create(t.0.join("cache/a/hole")).unwrap().set_len(1 << 40).unwrap();
    symlink(&f, t.0.join("cache/a/link")).unwrap();
    let mut c = Tally::default();
    assert!(c.add(&t.dir("cache"), n("a"), &mut || true));
    let rest = blocks(&t.0.join("cache/a/link")) + blocks(&t.0.join("cache/a")) + blocks(&t.0.join("cache/a/hole"));
    assert_eq!(c.bytes, blocks(&f) + rest);
    assert!(!c.partial && (now() - c.newest).abs() < 60);
    // an old mtime does not make a file that just arrived an old one
    fs::File::open(&f).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    let mut c = Tally::default();
    c.add(&t.dir("cache/a"), n("f"), &mut || true);
    assert!((now() - c.newest).abs() < 60);
    // the newest thing counts, however deep it is
    fs::File::open(&f).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1 << 33)).unwrap();
    let mut c = Tally::default();
    c.add(&t.dir("cache"), n("a"), &mut || true);
    assert_eq!(c.newest, 1 << 33);
    assert!(!Tally::default().add(&t.dir("cache"), n("a"), &mut || false));
}

#[test]
fn putting_in_the_trash_keeps_names_apart_and_never_replaces() {
    let t = Tmp::new("put");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    // an item without a record, and a record without an item: neither name is free
    t.file("Trash/files/notes.txt", 1);
    t.file("Trash/info/notes.2.txt.trashinfo", 1);
    for text in ["one", "two"] {
        fs::write(t.0.join("notes.txt"), text).unwrap();
        bin.put(&t.dir(""), n("notes.txt"), &t.0.join("notes.txt")).unwrap();
        assert!(!t.0.join("notes.txt").exists());
    }
    let read = |name: &str| fs::read_to_string(t.0.join("Trash/files").join(name)).unwrap();
    assert_eq!((read("notes.3.txt"), read("notes.4.txt"), read("notes.txt")), ("one".into(), "two".into(), "x".into()));
    assert!(!t.0.join("Trash/info/notes.txt.trashinfo").exists(), "a record that found no place for its item goes");
    assert_eq!(bin.day(n("notes.3.txt")).unwrap(), &local(now())[..10]);
    // what is not there leaves no record
    assert!(bin.put(&t.dir(""), n("gone"), &t.0.join("gone")).is_err());
    assert!(!t.0.join("Trash/info/gone.trashinfo").exists());
    assert_eq!(numbered(n(".hidden"), 2), n(".hidden.2"));
}

/// OneDrive, Dropbox and Box have one file for both names, and rclone's folder shows them as two.
#[test]
fn in_a_cloud_without_regard_to_capitals_no_item_takes_the_name_of_another() {
    let t = Tmp::new("capitals");
    let put = |bin: &Bin, name: &str| {
        t.file(name, 1);
        bin.put(&t.dir(""), n(name), &t.0.join(name)).unwrap().into_string().unwrap()
    };
    let mut bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    assert_eq!(["Notes.txt", "notes.txt"].map(|name| put(&bin, name)), ["Notes.txt", "notes.txt"], "two files on any other drive");
    bin.any_case = true;
    // an item without a record, and a record without an item
    t.file("Trash/files/Ärger.txt", 1);
    t.file("Trash/info/PLAN.txt.trashinfo", 1);
    let names = ["NOTES.txt", "Notes.TXT", "ärger.txt", "plan.txt", "new.txt"].map(|name| put(&bin, name));
    assert_eq!(names, ["NOTES.2.txt", "Notes.3.TXT", "ärger.2.txt", "plan.2.txt", "new.txt"]);
    for dir in ["files", "info"] {
        let all: Vec<String> = t.dir(&format!("Trash/{dir}")).names().unwrap().iter().map(|n| n.to_string_lossy().to_lowercase()).collect();
        let twice = all.iter().filter(|n| all.iter().filter(|o| o == n).count() > 1).count();
        assert_eq!(twice, 2, "only the two from before: {all:?}");
    }
    assert!(bin.record(n("NOTES.2.txt")).unwrap().contains("/NOTES.txt\n"), "it goes back under its own name");
}

#[test]
fn a_trash_whose_folders_are_links_is_not_used() {
    let t = Tmp::new("bin-links");
    t.file("outside/keep", 1);
    fs::create_dir_all(t.0.join("Trash")).unwrap();
    symlink(t.0.join("outside"), t.0.join("Trash/files")).unwrap();
    symlink(t.0.join("outside"), t.0.join("Trash/info")).unwrap();
    let bin = Bin::open(t.dir("Trash"));
    assert_eq!((bin.names().len(), bin.refused.len()), (0, 2));
    assert!(Bin::make(t.dir("Trash")).is_err());
    assert!(bin.put(&t.dir("outside"), n("keep"), Path::new("/x")).is_err());
    let mut go = || true;
    assert!(!bin.remove(n("keep"), &mut Sweep::new(&mut go)));
    bin.tidy();
    assert!(t.0.join("outside/keep").exists());
}

#[test]
fn a_records_day_is_a_day_or_nothing() {
    let t = Tmp::new("day");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    let day = |text: &str| {
        fs::write(t.0.join("Trash/info/a.trashinfo"), text).unwrap();
        bin.day(n("a"))
    };
    assert_eq!(day("[Trash Info]\nPath=/x\nDeletionDate=2026-12-03T10:00:00\n").as_deref(), Some("2026-12-03"));
    assert_eq!(day("[Trash Info]\nPath=/x\nDeletionDate=yesterday, I think\n"), None);
    assert_eq!(day("[Trash Info]\nPath=/x\nDeletionDate=é2026-12\n"), None);
    assert_eq!(day(""), None);
    // a pipe in place of the record is not waited for
    fs::remove_file(t.0.join("Trash/info/a.trashinfo")).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(t.0.join("Trash/info/a.trashinfo")).status().unwrap().success());
    assert_eq!(bin.day(n("a")), None);
}

#[test]
fn removing_a_path_names_what_is_not_there() {
    let t = Tmp::new("tree");
    t.file("a/b/c", 1);
    remove_tree(&t.0.join("a")).unwrap();
    assert!(!t.0.join("a").exists());
    assert_eq!(remove_tree(&t.0.join("a")).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert!(!dir::owner_name(0).is_empty(), "what is someone else's is named by its owner");
}

#[test]
fn a_name_is_never_a_path() {
    let t = Tmp::new("name");
    t.file("a/keep", 1);
    t.file("keep", 1);
    let a = t.dir("a");
    for path in ["../keep", "..", ".", "", "/etc", "b/../keep"] {
        assert_eq!(a.meta(n(path)).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{path}");
        let mut go = || true;
        assert!(!Sweep::new(&mut go).remove(&a, n(path)), "{path}");
        assert!(a.move_to(n(path), &a, n("x")).is_err() && a.move_to(n("keep"), &a, n(path)).is_err(), "{path}");
        assert!(a.write_new(n(path), b"").is_err() && a.read(n(path), 9).is_err(), "{path}");
    }
    assert!(t.0.join("keep").exists() && t.0.join("a/keep").exists());
}

/// A drive with not a byte free still makes the record's file. Run again in a process of its own, which may write no byte to a
/// file, as a full drive would have it.
#[test]
fn a_record_that_cannot_be_written_does_not_stay() {
    const AGAIN: &str = "YGG_TRASH_NO_ROOM";
    if std::env::var_os(AGAIN).is_none() {
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        again.args(["--exact", "tests::a_record_that_cannot_be_written_does_not_stay", "--nocapture"]).env(AGAIN, "1");
        let out = again.output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{out:?}");
        return;
    }
    let t = Tmp::new("no-room");
    t.file("a.txt", 1);
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    // SAFETY: about this process alone, which ends after this test
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 }), 0);
    }
    let e = bin.put(&t.dir(""), n("a.txt"), &t.0.join("a.txt")).unwrap_err();
    assert_eq!(e.raw_os_error(), Some(libc::EFBIG));
    assert!(t.0.join("a.txt").exists() && bin.names().is_empty());
    assert_eq!(fs::read_dir(t.0.join("Trash/info")).unwrap().count(), 0, "no empty record");
    assert_eq!(dir::why(&io::Error::from_raw_os_error(libc::ENOSPC)), "the drive is full");
}

#[test]
fn a_name_too_long_for_its_record_is_cut_in_the_trash_only() {
    let t = Tmp::new("long");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    // 255 bytes each: with an ending, with letters of two bytes, without an ending, with one that is nearly all of it, in no encoding
    let odd = OsString::from_vec([&[0xe9u8; 251][..], b".iso"].concat());
    let names =
        [format!("{}.iso", "a".repeat(251)), format!("{}x.iso", "é".repeat(125)), "b".repeat(255), format!("c.{}", "d".repeat(253))];
    for name in names.iter().map(OsString::from).chain([odd]) {
        assert_eq!(name.len(), 255);
        for i in 1..=2 {
            fs::write(t.0.join(&name), format!("{i}")).unwrap();
            bin.put(&t.dir(""), &name, &t.0.join(&name)).unwrap();
        }
        let mut items = bin.names();
        items.sort_by_key(|n| fs::read(t.0.join("Trash/files").join(n)).unwrap());
        assert!(items.len() == 2 && items.iter().all(|i| (1..=LONGEST).contains(&i.len())), "{items:?}");
        assert!(name.to_str().is_none() || items.iter().all(|i| i.to_str().is_some()), "no letter is cut in two: {items:?}");
        if name.as_bytes().ends_with(b".iso") {
            assert!(items[0].as_bytes().ends_with(b".iso") && items[1].as_bytes().ends_with(b".2.iso"), "{items:?}");
        }
        for item in &items {
            let record = fs::read(t.0.join("Trash/info").join(record_name(item))).unwrap();
            let whole = super::record(&t.0.join(&name), 0);
            assert_eq!(String::from_utf8_lossy(&record).lines().nth(1), whole.lines().nth(1), "the record has the whole path");
            assert!(bin.remove(item, &mut Sweep::new(&mut || true)));
        }
        assert_eq!(fs::read_dir(t.0.join("Trash/info")).unwrap().count(), 0);
    }
    assert_eq!(numbered(n("notes.tar.gz"), 3), n("notes.tar.3.gz"));
}

#[test]
fn the_record_of_what_could_not_be_removed_stays() {
    let t = Tmp::new("record");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    for f in ["busy/f", "gone/f"] {
        t.file(&format!("Trash/files/{f}"), 1);
    }
    let old = fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH);
    for i in ["busy", "gone"] {
        fs::File::open(t.file(&format!("Trash/info/{i}.trashinfo"), 1)).unwrap().set_times(old).unwrap();
    }
    // something new comes into it while it is removed
    let busy = t.0.join("Trash/files/busy");
    let mut i = 0;
    let mut go = || {
        i += 1;
        fs::write(busy.join(format!("new{i}")), "x").unwrap();
        true
    };
    assert!(!bin.remove(n("busy"), &mut Sweep::new(&mut go)));
    assert!(bin.remove(n("gone"), &mut Sweep::new(&mut || true)));
    bin.tidy();
    let left: Vec<_> = fs::read_dir(t.0.join("Trash/info")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["busy.trashinfo"], "without it Minos could not put the rest back");
}

/// Whoever trashes something writes the record first and moves the item after it.
#[test]
fn a_young_record_without_an_item_stays() {
    let t = Tmp::new("young");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    t.file("Trash/files/there", 1);
    for (name, age) in [("now", 0), ("moment", 30), ("old", 90), ("there", 90), ("none", 90)] {
        let f = t.file(&format!("Trash/info/{name}.trashinfo"), 1);
        fs::File::open(f).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(age)).unwrap();
    }
    t.file("Trash/info/.trashinfo", 1);
    bin.tidy();
    let mut left: Vec<_> = fs::read_dir(t.0.join("Trash/info")).unwrap().flatten().map(|e| e.file_name()).collect();
    left.sort();
    assert_eq!(left, [".trashinfo", "moment.trashinfo", "now.trashinfo", "there.trashinfo"]);
}

#[test]
fn what_is_kept_stays_with_the_folders_it_is_in_and_does_not_count() {
    let t = Tmp::new("keep");
    for f in ["list", "a/list", "a/.git/x/y", "a/src/z", "b/.git", "b/c/.git/x", "d/e"] {
        t.file(&format!("cache/{f}"), 5000);
    }
    let keep: dir::Keep = &["list", "*/.git"];
    let mut tally = Tally::default();
    tally.keep = keep;
    assert!(tally.add_contents(&t.dir("cache"), &mut || true));
    let mut go = || true;
    let mut s = Sweep::new(&mut go);
    s.keep = keep;
    s.empty(&t.dir("cache"));
    assert_eq!((s.left_count, s.freed), (0, tally.bytes), "nothing failed, and what was counted is what went");
    let there = |f: &str| t.0.join("cache").join(f).exists();
    assert!(there("list") && there("a/.git/x/y") && there("b/.git"));
    assert!(!there("a/list") && !there("a/src") && !there("b/c") && !there("d"));
}

/// The number of a file that is gone may be given to the next one: a thing is told by when it was made, too.
#[test]
fn the_same_thing_is_told_from_another_of_its_name() {
    let t = Tmp::new("same");
    let at = t.dir("");
    let f = t.file("f", 9000);
    let was = at.meta(n("f")).unwrap();
    fs::hard_link(&f, t.0.join("g")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o400)).unwrap();
    let is = at.meta(n("f")).unwrap();
    assert!(is.same(&was) && is.same_content(&was) && is != was, "a second name is no other thing");
    assert!(is.same(&at.meta(n("g")).unwrap()) && is.shared() && !was.shared());
    fs::File::open(&f).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    let is = at.meta(n("f")).unwrap();
    assert!(is.same(&was) && !is.same_content(&was));
    fs::remove_file(t.0.join("g")).unwrap();
    t.file("g", 9000);
    assert!(!at.meta(n("g")).unwrap().same(&was));
    let mut reused = was;
    reused.born.1 += 1;
    assert!(!was.same(&reused) && was.id == reused.id);
    let real = fs::metadata(&f).unwrap();
    let is = at.meta(n("f")).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!((is.id, is.bytes, is.changed), ((real.dev(), real.ino()), real.blocks() * 512, real.mtime().max(real.ctime())));
    // a folder is the same by its own handle and by its name in the one above it
    fs::create_dir(t.0.join("sub")).unwrap();
    assert_eq!(t.dir("sub").id().unwrap(), at.meta(n("sub")).unwrap().id);
}

/// 400 folders in each other go; what is in a folder deeper than that stays, and is named.
#[test]
fn folders_nested_too_deep_stay_and_are_named() {
    let t = Tmp::new("deep");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    for (item, levels) in [("fits", 400), ("deep", 401)] {
        let mut at = t.dir("Trash/files").make(Path::new(item)).unwrap();
        for _ in 1..levels {
            at = at.make(n("d").as_ref()).unwrap();
        }
        at.write_new(n("f"), b"x").unwrap();
        let mut go = || true;
        let mut s = Sweep::new(&mut go);
        assert_eq!(bin.remove(n(item), &mut s), item == "fits");
        assert_eq!(
            s.left.iter().map(|l| l.why.as_str()).collect::<Vec<_>>(),
            if item == "fits" { vec![] } else { vec!["its folders are nested too deeply"] }
        );
    }
    let mut c = Tally::default();
    assert!(c.add(&t.dir("Trash/files"), n("deep"), &mut || true) && c.partial, "the size says that there is more");
    assert_eq!(bin.names(), [n("deep")]);
}

/// The names this user's trash has on a drive.
fn own() -> String {
    format!(".Trash-{}", uid())
}

fn mode(p: &Path, mode: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

/// A trash at the top of a drive with one item in it.
fn on_a_drive(t: &Tmp, root: &str) -> PathBuf {
    t.file(&format!("{root}/files/a.txt"), 1);
    t.file(&format!("{root}/info/a.txt.trashinfo"), 1);
    let root = t.0.join(root);
    mode(&root, 0o700);
    root
}

/// YGG-361: a stick can carry a trash that is a link into the home folder, or one that others may write to. Such a trash is not
/// listed, and nothing of it is deleted.
#[test]
fn a_drives_trash_that_is_a_link_or_open_to_others_is_left_alone() {
    let t = Tmp::new("drive-refused");
    let left_alone = |root: &Path, why: &str| {
        assert!(trash_items(root).is_empty(), "{why}: {:?}", trash_items(root));
        let item = root.join("files/a.txt");
        let asked = [Asked::about(item.clone())];
        for r in [empty_trash(root, &asked), delete_from_trash(root, &asked)] {
            assert_eq!((r.removed, r.failed), (0, vec![format!("The trash: {why}")]));
        }
        assert!(item.exists(), "{why}");
    };
    // a link
    let outside = on_a_drive(&t, "outside");
    fs::create_dir(t.0.join("stick")).unwrap();
    symlink(&outside, t.0.join("stick").join(own())).unwrap();
    left_alone(&t.0.join("stick").join(own()), "it's a link to somewhere else");
    // open to others, though the drive is not
    let open = on_a_drive(&t, &format!("disk/{}", own()));
    mode(&open, 0o777);
    left_alone(&open, "other users can change what's in it");
    mode(&open, 0o720);
    left_alone(&open, "other users can change what's in it");
    mode(&open, 0o755);
    assert_eq!(trash_items(&open).len(), 1);
    // the one for everybody: only as a real folder where nobody can take another's folder away
    let mine = on_a_drive(&t, &format!("shared/.Trash/{}", uid()));
    mode(&t.0.join("shared/.Trash"), 0o777);
    left_alone(&mine, "the .Trash folder it's in has no sticky bit");
    mode(&t.0.join("shared/.Trash"), 0o1777);
    assert_eq!(trash_items(&mine).len(), 1);
    fs::create_dir(t.0.join("other")).unwrap();
    symlink(t.0.join("shared/.Trash"), t.0.join("other/.Trash")).unwrap();
    left_alone(&t.0.join("other/.Trash").join(uid().to_string()), "it's a link to somewhere else");
    // the checked ones are emptied as any other
    assert_eq!(empty_trash(&open, &trash_items(&open)), Emptied { removed: 1, failed: vec![] });
    assert!(!open.join("info/a.txt.trashinfo").exists());
}

/// Another user's folder: `/usr` here, or as root (who owns that) one given away.
#[test]
fn a_drives_trash_that_is_someone_elses_is_left_alone() {
    use std::os::unix::fs::MetadataExt;
    let t = Tmp::new("drive-foreign");
    let theirs = someone_elses(&t);
    let e = Dir::root(&theirs).unwrap().mine(&t.dir("")).unwrap_err();
    assert!(e.to_string().starts_with("owned by ") && e.to_string().contains(", not by you"), "{e}");
    // nor does it get the rights that are missing for what is in it
    let before = fs::metadata(&theirs).unwrap().mode();
    let e = Dir::root(&theirs).unwrap().own().unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
    assert!(e.to_string().starts_with("owned by ") && e.to_string().ends_with(", not by you, so it can't be changed"), "{e}");
    assert_eq!(fs::metadata(&theirs).unwrap().mode(), before);
}

fn someone_elses(t: &Tmp) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    if fs::metadata("/usr").unwrap().uid() == uid() {
        let p = t.0.join("theirs");
        fs::create_dir(&p).unwrap();
        std::os::unix::fs::chown(&p, Some(uid() + 1), None).unwrap();
        p
    } else {
        "/usr".into()
    }
}

/// YGG-376: a home trash whose `files` is a link has nothing to empty, and says why.
#[test]
fn a_trash_that_is_not_used_says_why() {
    let t = Tmp::new("refused");
    let root = t.0.join("Trash");
    assert_eq!(refused(&root), Vec::<String>::new(), "none at all is nothing to say");
    t.file("Trash/info/a.txt.trashinfo", 1);
    t.file("elsewhere/a.txt", 1);
    symlink(t.0.join("elsewhere"), root.join("files")).unwrap();
    assert!(trash_items(&root).is_empty());
    assert_eq!(refused(&root), ["The trash's \"files\" folder was left alone: it's a link to somewhere else"]);
    fs::remove_file(root.join("files")).unwrap();
    assert_eq!(refused(&root), Vec::<String>::new());
}

/// YGG-376: how far it is can be seen meanwhile.
#[test]
fn emptying_tells_how_far_it_is() {
    let t = Tmp::new("work");
    let root = t.0.join("Trash");
    for i in 0..3 {
        (0..4).for_each(|f| _ = t.file(&format!("Trash/files/d{i}/{f}"), 1));
    }
    let (asked, work) = (trash_items(&root), Work::default());
    assert_eq!(empty_trash_seen(&root, &asked, &work), Emptied { removed: 3, failed: vec![] });
    assert_eq!((work.items.into_inner(), work.entries.into_inner()), (3, 3 * 5), "each folder and what was in it");
}

/// A drive whose file system knows no rights (NTFS, FAT) can show everything on it as open to all. Its trash is no more open
/// than the rest of it, so it is used: else nothing on such a drive could ever be put back.
#[test]
fn on_a_drive_without_rights_its_trash_is_used() {
    let t = Tmp::new("drive-no-rights");
    let root = on_a_drive(&t, &format!("windows/{}", own()));
    mode(&root, 0o777);
    assert!(trash_items(&root).is_empty());
    mode(&t.0.join("windows"), 0o777);
    assert_eq!(trash_items(&root).len(), 1);
}

#[test]
fn only_this_users_names_are_a_drives_trash() {
    let me = uid();
    let top = |root: String| drive_top(Path::new(&root)).map(Path::to_path_buf);
    assert_eq!(top(format!("/mnt/disk/.Trash-{me}")), Some("/mnt/disk".into()));
    assert_eq!(top(format!("/mnt/disk/.Trash/{me}")), Some("/mnt/disk".into()));
    for other in [format!("/mnt/disk/.Trash-{}", me + 1), format!("/mnt/disk/.Trash/{}", me + 1), format!("/mnt/disk/x/{me}")] {
        assert_eq!(top(other.clone()), None, "{other}");
    }
    assert_eq!(top("/home/u/.local/share/Trash".into()), None);
    assert_eq!(top("/".into()), None);
}

/// Where the freedesktop specification has it, and with a way from the drive's top in its record: the drive can be mounted
/// somewhere else tomorrow.
#[test]
fn what_is_trashed_on_a_drive_stays_on_it_and_is_recorded_from_its_top() {
    let t = Tmp::new("drive-put");
    let place = |root: &Path| root.strip_prefix(&t.0).unwrap().to_path_buf();
    let mut n_put = 0;
    let mut put = |drive: &str| {
        n_put += 1;
        let name = format!("ä {n_put}.txt");
        t.file(&format!("{drive}/docs/{name}"), 1);
        let (root, bin) = Bin::on_drive(&t.0.join(drive)).unwrap();
        bin.put(&t.dir(&format!("{drive}/docs")), n(&name), &Path::new("docs").join(&name)).unwrap();
        let record = bin.record(n(&name)).unwrap();
        assert_eq!(record.lines().nth(1).unwrap(), format!("Path=docs/%C3%A4%20{n_put}.txt"));
        assert!(root.join("files").join(&name).exists());
        place(&root)
    };
    assert_eq!(put("disk"), Path::new("disk").join(own()));
    assert_eq!(fs::metadata(t.0.join("disk").join(own())).unwrap().permissions().mode() & 0o777, 0o700);
    // one for everybody is there: used when it is as it should be, else passed by
    t.file("shared/x", 1);
    fs::create_dir(t.0.join("shared/.Trash")).unwrap();
    mode(&t.0.join("shared/.Trash"), 0o1777);
    assert_eq!(put("shared"), Path::new("shared/.Trash").join(uid().to_string()));
    mode(&t.0.join("shared/.Trash"), 0o777);
    assert_eq!(put("shared"), Path::new("shared").join(own()));
    // not to be used: nothing is made, and the reason is said
    fs::create_dir(t.0.join("bad")).unwrap();
    symlink(t.0.join("shared"), t.0.join("bad").join(own())).unwrap();
    assert_eq!(dir::why(&Bin::on_drive(&t.0.join("bad")).unwrap_err()), "it's a link to somewhere else");
    fs::create_dir(t.0.join("locked")).unwrap();
    mode(&t.0.join("locked"), 0o555);
    if uid() != 0 {
        assert_eq!(dir::why(&Bin::on_drive(&t.0.join("locked")).unwrap_err()), "permission denied");
    }
}

/// How it goes on NTFS, network and cloud folders, whose rename knows no such step.
#[test]
fn a_move_that_looks_first_never_replaces_anything() {
    let t = Tmp::new("look-first");
    t.file("from/a", 3);
    t.file("from/dir/in", 3);
    t.file("to/there", 1);
    fs::create_dir(t.0.join("to/empty")).unwrap();
    symlink("nowhere", t.0.join("to/link")).unwrap();
    let (from, to) = (t.dir("from"), t.dir("to"));
    for (name, there) in [("a", "there"), ("dir", "there"), ("a", "empty"), ("dir", "empty"), ("a", "link")] {
        assert_eq!(from.look_and_move(n(name), &to, n(there)).unwrap_err().kind(), io::ErrorKind::AlreadyExists, "{name} {there}");
    }
    assert_eq!(fs::read(t.0.join("to/there")).unwrap().len(), 1);
    assert_eq!(from.look_and_move(n("gone"), &to, n("new")).unwrap_err().kind(), io::ErrorKind::NotFound);
    // what cannot be looked at is not free
    assert_eq!(from.look_and_move(n("a"), &to, n(&"n".repeat(256))).unwrap_err().kind(), io::ErrorKind::InvalidFilename);
    from.look_and_move(n("a"), &to, n("new")).unwrap();
    from.look_and_move(n("dir"), &to, n("new-dir")).unwrap();
    assert_eq!(fs::read(t.0.join("to/new")).unwrap().len(), 3);
    assert!(t.0.join("to/new-dir/in").exists() && from.names().unwrap().is_empty());
}

/// Between the record and the item of one that goes into the trash another Minos could take the record for one that was left.
#[test]
fn what_goes_into_the_trash_and_out_of_it_waits_for_its_turn() {
    use std::sync::mpsc::{channel, RecvTimeoutError};
    let t = Tmp::new("trash-turns");
    t.file("new.txt", 1);
    t.file("Trash/files/old.txt", 1);
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    for i in ["old", "left"] {
        t.file(&format!("Trash/info/{i}.txt.trashinfo"), 1);
    }
    let ways: [(&str, &(dyn Fn() + Sync)); 4] = [
        ("put", &|| drop(bin.put(&t.dir(""), n("new.txt"), &t.0.join("new.txt")).unwrap())),
        ("forget", &|| forget(&t.dir("").turn().unwrap(), &t.0.join("Trash"), n("left.txt"))),
        ("put back", &|| bin.put_back(n("old.txt"), &t.dir(""), Path::new("old.txt")).unwrap()),
        ("delete", &|| assert_eq!(delete_from_trash(&t.0.join("Trash"), &[Asked::about(t.0.join("Trash/files/new.txt"))]).removed, 1)),
    ];
    let there = || ["files", "info"].map(|d| fs::read_dir(t.0.join("Trash").join(d)).unwrap().count());
    for ((what, act), after) in ways.into_iter().zip([[2, 3], [2, 2], [1, 1], [0, 0]]) {
        let (before, (end, ended)) = (there(), channel());
        let turn = t.dir("").turn().unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                act();
                end.send(()).unwrap();
            });
            assert_eq!(ended.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout), "{what} did not wait");
            assert_eq!(there(), before, "{what}");
            drop(turn);
        });
        assert_eq!(there(), after, "{what}");
    }
}

/// Some drives say that a move failed although they made it (a cloud folder whose answer came too late). An item without its record
/// could not be put back.
#[test]
fn a_move_that_was_made_although_it_failed_keeps_its_record() {
    let t = Tmp::new("lies");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    let from = t.file("a.txt", 3);
    dir::LIES.set(true);
    let put = bin.put(&t.dir(""), n("a.txt"), &from);
    dir::LIES.set(false);
    assert!(put.is_ok(), "{put:?}");
    assert!(!from.exists() && t.0.join("Trash/files/a.txt").exists());
    assert!(bin.record(n("a.txt")).unwrap().contains("a.txt"));
    // one that was not made leaves none, and what is in the trash without a record gets none by it
    fs::write(t.0.join("Trash/files/b.txt"), "whose is it").unwrap();
    assert_eq!(bin.put(&t.dir(""), n("b.txt"), &t.0.join("b.txt")).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(fs::read_dir(t.0.join("Trash/info")).unwrap().count(), 1);
}

/// Another window puts items back while this one empties the trash or deletes some of it: as long as that goes on they stay.
#[test]
fn what_is_being_restored_is_not_deleted() {
    let t = Tmp::new("claimed");
    let root = t.0.join("Trash");
    for i in ["a.txt", "dir/f", "no-record"] {
        t.file(&format!("Trash/files/{i}"), 1);
    }
    let restores = ["a.txt", "dir"].map(|i| fs::File::create(t.file(&format!("Trash/info/{i}.trashinfo"), 1)).unwrap());
    restores.iter().for_each(|r| r.try_lock().unwrap());
    let stays = |i: &str| format!("{i}: it's being restored right now, in this window or another, so it was kept");
    let r = empty_trash(&root, &trash_items(&root));
    assert_eq!((r.removed, r.failed.iter().collect::<HashSet<_>>()), (1, [stays("a.txt"), stays("dir")].iter().collect()));
    let r = delete_from_trash(&root, &["a.txt", "dir/f"].map(|i| Asked::about(root.join("files").join(i))));
    assert_eq!((r.removed, r.failed), (0, vec![stays("a.txt"), stays("dir")]));
    let bin = Bin::at(&root).unwrap();
    let mut go = || true;
    let mut s = Sweep::new(&mut go);
    assert!(!bin.remove(n("a.txt"), &mut s) && s.left_count == 1, "Free up space in Settings");
    assert!(root.join("files/a.txt").exists() && root.join("files/dir/f").exists());
    // two that delete are not in each other's way, and a restore waits for neither of them
    restores.iter().for_each(|r| r.unlock().and_then(|()| r.lock_shared()).unwrap());
    let why = |r: io::Result<Claim>| r.map(drop).map_err(|e| dir::why(&e));
    let busy = "it's being restored, moved, or deleted right now, in this window or another, so nothing was done with it";
    assert_eq!(why(bin.restores(n("dir"))), Err(busy.into()));
    assert_eq!(empty_trash(&root, &trash_items(&root)), Emptied { removed: 2, failed: vec![] });
    assert_eq!(why(bin.restores(n("dir"))), Err("it's no longer there".into()));
}

/// Whoever opened a record right before the other one was done with it had the lock on one that is gone, which keeps nobody away.
#[test]
fn a_claim_is_on_the_record_that_is_there() {
    let t = Tmp::new("claim-race");
    let bin = Bin::make(t.dir("").make(Path::new("Trash")).unwrap()).unwrap();
    let record = t.0.join("Trash/info/a.trashinfo");
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                for _ in 0..5000 {
                    let _ = fs::File::create_new(&record);
                    if let Ok(claim) = bin.restores(n("a")) {
                        assert_eq!(claim.0.metadata().unwrap().nlink(), 1);
                        fs::remove_file(&record).unwrap();
                    }
                }
            });
        }
    });
}

/// NTFS, network and cloud folders do not know when a file was made: another one with the length and the time of the first.
#[test]
fn without_a_birth_time_a_small_file_is_told_by_what_is_in_it() {
    let t = Tmp::new("unborn");
    dir::UNBORN.set(true);
    let at = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let write = |name: &str, bytes: &[u8]| {
        let _ = fs::remove_file(t.0.join(name));
        fs::write(t.0.join(name), bytes).unwrap();
        fs::File::options().write(true).open(t.0.join(name)).unwrap().set_modified(at).unwrap();
    };
    let ask = || ["small", "folder", "same"].map(|f| Asked::about(t.0.join(f)));
    for len in [13, 64 << 10] {
        write("small", &vec![b'3'; len]);
        write("same", b"same");
        t.file("folder/a", 1);
        let asked = ask();
        write("small", &vec![b'4'; len]);
        write("same", b"same");
        // it is still the folder that was asked about
        t.file("folder/b", 1);
        let r = delete_for_good(&asked);
        assert_eq!((r.removed, r.failed), (2, vec!["small: it's now a different item, so it was kept".to_string()]), "{len} bytes");
        assert_eq!(fs::read(t.0.join("small")).unwrap(), vec![b'4'; len]);
    }
    dir::UNBORN.set(false);
}

/// rclone makes the number of a folder from its path: the last copy of a folder went for the one that was asked about.
#[test]
fn a_folder_is_not_told_by_a_number_made_from_its_path() {
    let t = Tmp::new("by-path");
    dir::UNBORN.set(true);
    dir::BY_PATH.set(true);
    t.file("docs/a", 1);
    t.file("same/a", 1);
    let asked = Asked::all(["docs", "same"].map(|f| t.0.join(f)));
    fs::rename(t.0.join("docs"), t.0.join("put back")).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    t.file("docs/thesis", 1);
    let r = delete_for_good(&asked);
    assert_eq!((r.removed, r.failed), (1, vec!["docs: it's now a different item, so it was kept".to_string()]));
    assert!(t.0.join("docs/thesis").exists() && !t.0.join("same").exists());
    dir::BY_PATH.set(false);
    dir::UNBORN.set(false);
}

/// The question about 200 small files in a cloud folder came after 50 seconds, each fetched for it.
#[test]
fn contents_are_read_for_a_second_and_the_rest_told_by_length_and_time() {
    let t = Tmp::new("reads");
    dir::UNBORN.set(true);
    let mut reads = dir::Reads::default();
    let slow = || {
        std::thread::sleep(Duration::from_millis(600));
        Some(1)
    };
    assert_eq!([reads.read(slow), reads.read(slow), reads.read(slow)], [Some(1), Some(1), None]);
    let files = ["same", "longer"].map(|f| t.file(f, 3));
    let [same, longer] = files.map(|p| Asked::one_of(p, &mut reads));
    t.file("longer", 4);
    let r = delete_for_good(&[same, longer]);
    assert_eq!((r.removed, r.failed), (1, vec!["longer: it's now a different item, so it was kept".to_string()]));
    dir::UNBORN.set(false);
}

/// While the question is open another window puts an item back, and something else gets its name.
#[test]
fn only_what_was_asked_about_is_deleted_for_good() {
    let t = Tmp::new("asked");
    let root = t.0.join("Trash");
    let names = ["a.txt", "dir", "same.txt", "in/b.txt"];
    let fill = |bytes| ["a.txt", "dir/f", "in/b.txt"].map(|f| t.file(&format!("Trash/files/{f}"), bytes));
    let ask = || names.map(|f| Asked::about(root.join("files").join(f)));
    for (round, delete) in [&empty_trash as &dyn Fn(&Path, &[Asked]) -> Emptied, &delete_from_trash, &|_, items| delete_for_good(items)]
        .into_iter()
        .enumerate()
    {
        fill(1);
        t.file("Trash/files/same.txt", 1);
        let asked = ask();
        for f in ["a.txt", "dir", "in/b.txt"] {
            fs::rename(root.join("files").join(f), t.0.join(format!("back-{round}-{}", f.replace('/', "-")))).unwrap();
        }
        fill(2);
        let r = delete(&root, &asked);
        let stays = |n: &str| format!("{n}: it's now a different item, so it was kept");
        assert_eq!((r.removed, r.failed), (1, ["a.txt", "dir", "b.txt"].map(stays).to_vec()), "round {round}");
        assert!(["a.txt", "dir/f", "in/b.txt"].iter().all(|f| fs::read(root.join("files").join(f)).unwrap().len() == 2));
        // as it is now they go
        assert_eq!(delete(&root, &ask()[..2]).removed, 2);
        fs::remove_dir_all(root.join("files/in")).unwrap();
    }
}

/// A stick can carry a trash with a record that leads through a link on it into the home folder.
#[test]
fn putting_back_on_a_drive_never_leaves_it_and_never_replaces() {
    let t = Tmp::new("drive-back");
    fs::create_dir_all(t.0.join("home")).unwrap();
    let root = on_a_drive(&t, &format!("stick/{}", own()));
    symlink(t.0.join("home"), t.0.join("stick/link")).unwrap();
    t.file("stick/taken.txt", 7);
    let (bin, top) = (Bin::at(&root).unwrap(), t.dir("stick"));
    let back = |to: &str| bin.put_back(n("a.txt"), &top, Path::new(to));
    assert_eq!(back("link/a.txt").unwrap_err().raw_os_error(), Some(libc::ELOOP));
    assert!(back("../home/a.txt").is_err() && back("/home/a.txt").is_err() && back("").is_err());
    assert_eq!(back("taken.txt").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(t.0.join("stick/taken.txt")).unwrap().len(), 7);
    assert_eq!(fs::read_dir(t.0.join("home")).unwrap().count(), 0);
    assert!(root.join("files/a.txt").exists() && root.join("info/a.txt.trashinfo").exists(), "it stays with its record");
    // folders that are gone are made as the person would make them, not for this user alone as the trash's own
    back("new/deeper/a.txt").unwrap();
    assert!(t.0.join("stick/new/deeper/a.txt").exists() && !root.join("info/a.txt.trashinfo").exists());
    fs::create_dir(t.0.join("plain")).unwrap();
    let rights = |p: &str| fs::metadata(t.0.join(p)).unwrap().permissions().mode() & 0o777;
    assert_eq!(rights("stick/new/deeper"), rights("plain"));
}

/// YGG-368: something dragged out of the trash leaves its record behind; the next item of that name would not get it.
#[test]
fn a_record_goes_once_its_item_has_left() {
    let t = Tmp::new("forget");
    let root = on_a_drive(&t, "Trash");
    let record = root.join("info/a.txt.trashinfo");
    let forget = |root: &Path| forget(&t.dir("").turn().unwrap(), root, n("a.txt"));
    forget(&root);
    assert!(record.exists(), "the item is still there");
    fs::rename(root.join("files/a.txt"), t.0.join("a.txt")).unwrap();
    forget(&root);
    assert!(!record.exists());
    forget(&root);
    forget(&t.0.join("no trash"));
}

/// YGG-361: on a stick there is no trash, so what is deleted there goes for good, once the user said so.
#[test]
fn what_no_trash_takes_goes_where_it_lies() {
    let t = Tmp::new("no-trash");
    t.file("outside/keep", 1);
    t.file("stick/a.txt", 1);
    t.file("stick/dir/sub/b.txt", 1);
    t.file("stick/stays.txt", 1);
    symlink(t.0.join("outside"), t.0.join("stick/dir/link")).unwrap();
    let stick = |name: &str| t.0.join("stick").join(name);
    let r = delete_for_good(&[stick("a.txt"), stick("dir"), stick("gone"), "/".into()].map(Asked::about));
    assert_eq!(r.removed, 2);
    assert_eq!(r.failed, ["gone: it's no longer there", "/: not a file or folder"]);
    assert!(t.0.join("outside/keep").exists(), "a link goes as a link");
    assert_eq!(fs::read_dir(t.0.join("stick")).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>(), ["stays.txt"]);
}
