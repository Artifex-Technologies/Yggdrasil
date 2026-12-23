//! On made-up folders in the temporary folder only. Links and folders are swapped while a removal runs through its `go`, which
//! is asked before every entry.

use super::dir::{leads_down, remove_tree, Dir, Sweep, Tally};
use super::*;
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
    assert_eq!((s.left[0].path.as_path(), s.left[0].why.as_str()), (Path::new("x/busy"), "something new was put in it meanwhile"));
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
            if item == "fits" { vec![] } else { vec!["its folders are nested too deep"] }
        );
    }
    let mut c = Tally::default();
    assert!(c.add(&t.dir("Trash/files"), n("deep"), &mut || true) && c.partial, "the size says that there is more");
    assert_eq!(bin.names(), [n("deep")]);
}
