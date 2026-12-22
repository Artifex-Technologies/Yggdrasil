//! A made-up home folder and a made-up /proc in the temporary folder. The places are always given: nothing here, and nothing in
//! the crate, can find the real ones.

use super::*;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::sync::mpsc::channel;

struct Made(PathBuf);

impl Made {
    fn new(tag: &str) -> Made {
        let p = std::env::temp_dir().join(format!("ygg-cleanup-{tag}-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        fs::create_dir(p.join("home")).unwrap();
        fs::create_dir(p.join("proc")).unwrap();
        Made(p)
    }

    /// A file in the made-up home (or beside it, with "../").
    fn file(&self, rel: &str) -> PathBuf {
        let p = self.0.join("home").join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![b'x'; 9000]).unwrap();
        p
    }

    fn places(&self) -> Places {
        Places::new(&self.0.join("home"), |_| None)
    }

    fn places_with(&self, var: &str, value: &Path) -> Places {
        Places::new(&self.0.join("home"), |v| (v == var).then(|| value.as_os_str().to_os_string()))
    }

    fn process(&self, pid: u32, argv: &[&str]) {
        let d = self.0.join("proc").join(pid.to_string());
        fs::create_dir(&d).unwrap();
        fs::write(d.join("cmdline"), argv.join("\0") + "\0").unwrap();
        fs::write(d.join("comm"), "x\n").unwrap();
    }

    /// Every file and folder of the made-up home and beside it.
    fn all(&self) -> BTreeSet<PathBuf> {
        fn walk(d: &Path, out: &mut BTreeSet<PathBuf>) {
            for e in fs::read_dir(d).unwrap().flatten() {
                out.insert(e.path());
                if e.file_type().unwrap().is_dir() {
                    walk(&e.path(), out);
                }
            }
        }
        let mut out = BTreeSet::new();
        walk(&self.0, &mut out);
        out
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Stops a count when the test ends, also by a failure: its thread would wait on.
struct Ends<'a>(&'a Stop);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// The time at which what was made a moment ago is an old download.
fn later() -> i64 {
    now() + (OLD_DAYS + 1) * 86_400
}

/// Runs `f` with a computer that has every app, no scopes, the made-up /proc, and this time.
fn on<T>(m: &Made, now: i64, f: impl FnOnce(&Computer) -> T) -> T {
    let proc = m.0.join("proc");
    f(&Computer { proc: &proc, games: &[], installed: &|_| true, scopes: &Vec::new, in_scope: &|_, _| false, now })
}

fn counted(at: &Places, pc: &Computer) -> Vec<Found> {
    let out = std::cell::RefCell::new(Vec::new());
    count(at, pc, &Stop::default(), &|t| {
        if let Told::Found(f) = t {
            out.borrow_mut().push(f);
        }
    });
    out.into_inner()
}

fn names(found: &[Found], kind: Kind) -> Vec<String> {
    found.iter().filter(|f| f.kind == kind).flat_map(|f| f.items.iter().map(Item::name)).collect()
}

/// Everything that was found, chosen.
fn everything(found: Vec<Found>) -> Vec<(Kind, Vec<Item>)> {
    found.into_iter().map(|f| (f.kind, f.items)).collect()
}

fn refused(found: &[Found]) -> Vec<String> {
    found.iter().flat_map(|f| f.refused.clone()).collect()
}

const CACHED: [&str; 14] = [
    ".cache/vivaldi/Default/Cache/a",
    ".cache/mozilla/firefox/p/cache2/b",
    ".cache/pip/http-v2/c",
    ".cache/yay/app/PKGBUILD",
    ".config/Code/CachedData/d",
    ".config/Code/Code Cache/e",
    ".cache/spotify/Browser/Cache/f",
    ".npm/_cacache/g",
    ".var/app/org.mozilla.firefox/cache/mozilla/firefox/h",
    ".cache/thumbnails/large/i.png",
    ".local/share/Steam/steamapps/shadercache/10/j",
    ".cache/mesa_shader_cache/00/k",
    ".cache/nvidia/GLCache/l",
    ".nv/GLCache/m",
];

/// What lies beside the caches, a good part of it in the same folders.
const KEPT: [&str; 13] = [
    ".cache/some-model/weights",
    ".cache/yggdrasil/market/list",
    ".cache/spotify/Storage/song",
    ".cache/spotify/Browser/Cookies",
    ".cache/spotify/offline.bnk",
    ".cache/nvidia/other",
    ".cache/mozilla/other",
    ".config/Code/User/settings.json",
    ".config/obsidian/obsidian.json",
    ".npm/_logs/x",
    ".local/share/Steam/steamapps/common/game",
    ".var/app/org.mozilla.firefox/data/x",
    "Documents/thumbnails/x",
];

#[test]
fn only_what_is_in_the_list_goes_and_the_folders_themselves_stay() {
    let m = Made::new("list");
    for f in CACHED.iter().chain(&KEPT) {
        m.file(f);
    }
    let before = m.all();
    let at = m.places();
    on(&m, now(), |pc| {
        let found = counted(&at, pc);
        assert_eq!(names(&found, Kind::Caches).len(), 7, "{found:?}");
        assert_eq!(names(&found, Kind::Shaders).len(), 3);
        assert_eq!(names(&found, Kind::Previews), ["Picture previews"]);
        assert!(refused(&found).is_empty());
        assert_eq!(m.all(), before, "counting changes nothing");
        let told: u64 = found.iter().flat_map(|f| &f.items).map(|i| i.bytes).sum();
        let done = clean(&at, pc, &everything(found), &Stop::default());
        assert!(done.iter().all(|o| o.failed_count == 0 && o.left_out.is_empty()), "{done:?}");
        assert_eq!(done.iter().map(|o| o.freed).sum::<u64>(), told, "what was told is what came back");
        assert!(told >= 9000 * CACHED.len() as u64);
    });
    let after = m.all();
    let home = m.0.join("home");
    for f in CACHED {
        assert!(!after.contains(&home.join(f)), "{f}");
    }
    for f in KEPT {
        assert!(after.contains(&home.join(f)), "{f}");
    }
    for d in [".cache/vivaldi", ".cache/thumbnails", ".config/Code/CachedData", ".nv/GLCache"] {
        assert!(after.contains(&home.join(d)), "{d} stays, empty");
    }
    assert!(names(&on(&m, now(), |pc| counted(&at, pc)), Kind::Caches).is_empty(), "a kind with nothing in it has no items");
}

#[test]
fn an_apps_line_opens_the_folder_its_cache_is_in() {
    let m = Made::new("view");
    m.file(".config/Code/CachedData/d");
    m.file(".var/app/org.mozilla.firefox/cache/mozilla/firefox/h");
    let found = on(&m, now(), |pc| counted(&m.places(), pc));
    let folder = |app: &str| found[0].items.iter().find(|i| i.id == app).unwrap().folder.strip_prefix(m.0.join("home")).unwrap().to_owned();
    assert_eq!(folder("VS Code"), Path::new(".config/Code"));
    assert_eq!(folder("Firefox"), Path::new(".var/app/org.mozilla.firefox/cache/mozilla/firefox"));
    let parts: Vec<_> = found[0].items.iter().map(|i| (i.name(), i.parts)).collect();
    assert_eq!(parts, [("Firefox".into(), false), ("VS Code".into(), true)], "of VS Code's folder only the caches in it");
}

/// Every folder on the way to a kind, and the kind's own, as a link to a folder that looks just like it: planted before the count,
/// and planted between the count and the cleaning.
#[test]
fn a_link_anywhere_on_the_way_is_refused_and_named() {
    let cases = [
        (".cache", ".cache/vivaldi/a"),
        (".cache/vivaldi", ".cache/vivaldi/a"),
        (".cache/thumbnails", ".cache/thumbnails/a"),
        (".cache/mozilla", ".cache/mozilla/firefox/a"),
        (".config/Code", ".config/Code/Cache/a"),
        (".local", ".local/share/Trash/files/a"),
        (".local/share/Trash", ".local/share/Trash/files/a"),
        (".local/share/Trash/files", ".local/share/Trash/files/a"),
        (".local/share/Steam", ".local/share/Steam/steamapps/shadercache/a"),
        ("Downloads", "Downloads/a"),
    ];
    for (i, (link, file)) in cases.into_iter().enumerate() {
        let m = Made::new(&format!("link{i}"));
        m.file(file);
        let at = m.places();
        let (inside, outside) = (m.0.join("home").join(link), m.0.join("elsewhere"));
        on(&m, later(), |pc| {
            let shown = everything(counted(&at, pc));
            assert!(shown.iter().any(|(_, items)| !items.is_empty()), "{link}: found while it is a real folder");
            fs::rename(&inside, &outside).unwrap();
            symlink(&outside, &inside).unwrap();
            let before = m.all();
            let found = counted(&at, pc);
            assert!(found.iter().all(|f| f.items.is_empty()), "{link}: {found:?}");
            let told = refused(&found);
            assert!(told.iter().any(|l| l.contains("it is a link to somewhere else")), "{link}: {told:?}");
            let done = clean(&at, pc, &shown, &Stop::default());
            assert!(done.iter().all(|o| o.freed == 0 && o.trashed == 0), "{link}: {done:?}");
            assert!(done.iter().any(|o| o.failed.iter().any(|l| l.contains("link"))), "{link}: {done:?}");
            assert!(m.all().is_superset(&before), "{link}: nothing gone");
        });
    }
}

#[test]
fn the_xdg_variables_move_the_folders_but_never_out_of_the_home() {
    let m = Made::new("xdg");
    m.file("my cache/vivaldi/a");
    m.file("../elsewhere/vivaldi/a");
    let home = m.0.join("home");
    let caches = |at: &Places| on(&m, now(), |pc| counted(at, pc));
    assert_eq!(names(&caches(&m.places_with("XDG_CACHE_HOME", &home.join("my cache"))), Kind::Caches), ["Vivaldi"]);
    for no in [Path::new("relative"), &home, &home.join(".")] {
        assert_eq!(m.places_with("XDG_CACHE_HOME", no).cache, home.join(".cache"), "{no:?} does not count");
    }
    // outside the home folder, by its path, by a way up, or by a link
    symlink(m.0.join("elsewhere"), home.join("cache-link")).unwrap();
    m.file("vivaldi/a");
    for out in [m.0.join("elsewhere"), home.join("../elsewhere"), home.join("cache-link"), PathBuf::from("/")] {
        let at = m.places_with("XDG_CACHE_HOME", &out);
        let found = caches(&at);
        assert!(found.iter().all(|f| f.items.is_empty()), "{out:?}: {found:?}");
        let told: BTreeSet<_> = refused(&found).into_iter().collect();
        let why = if out.ends_with("cache-link") { "it is a link to somewhere else" } else { "it is not a folder inside your home folder" };
        assert!(told.len() == 1 && told.iter().all(|l| l.ends_with(why)), "{out:?}, named once: {told:?}");
        let item = Item::new("Vivaldi", 1, &out);
        let done = on(&m, now(), |pc| clean(&at, pc, &[(Kind::Caches, vec![item])], &Stop::default()));
        assert!(done[0].failed_count > 0 && done[0].freed == 0, "{out:?}: {done:?}");
    }
    assert!(m.0.join("elsewhere/vivaldi/a").exists());
}

#[test]
fn the_downloads_folder_is_the_one_the_person_has() {
    let home = Path::new("/home/x");
    let of = |text: &str| downloads_of(text, home);
    assert_eq!(of("# a comment\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n"), Some(home.join("Téléchargements")));
    assert_eq!(of("XDG_DOWNLOAD_DIR=\"/data/new\"\n"), Some("/data/new".into()));
    assert_eq!(of("XDG_MUSIC_DIR=\"$HOME/Music\"\n"), None);
    assert_eq!(of("XDG_DOWNLOAD_DIR=\"somewhere\"\n"), None);
    // the home folder itself means that there is none: nothing in it is an old download
    let m = Made::new("no-downloads");
    m.file("thesis.txt");
    fs::create_dir_all(m.0.join("home/.config")).unwrap();
    for none in ["$HOME/", "$HOME", "$HOME/."] {
        fs::write(m.0.join("home/.config/user-dirs.dirs"), format!("XDG_DOWNLOAD_DIR=\"{none}\"\n")).unwrap();
        let at = m.places();
        assert_eq!(at.downloads, None, "{none}");
        assert!(names(&on(&m, later(), |pc| counted(&at, pc)), Kind::Downloads).is_empty());
    }
}

#[test]
fn an_app_that_runs_is_left_out_and_named() {
    let m = Made::new("open");
    for f in [".cache/vivaldi/a", ".config/obsidian/Cache/a", ".cache/pip/a", ".cache/yay/a", ".local/share/Steam/steamapps/shadercache/a"]
    {
        m.file(f);
    }
    m.process(10, &["/opt/vivaldi/vivaldi-bin", "--type=browser"]);
    let at = m.places();
    on(&m, now(), |pc| {
        let found = counted(&at, pc);
        let open = |found: &[Found]| -> Vec<String> { found.iter().flat_map(|f| &f.items).filter(|i| i.open).map(Item::name).collect() };
        assert_eq!(open(&found), ["Vivaldi"]);
        // after the count, three more are started
        m.process(11, &["/usr/lib/electron43/electron", "--flag", "/usr/lib/obsidian/app.asar"]);
        m.process(12, &["/usr/bin/python3", "/usr/bin/pip", "install", "x"]);
        assert_eq!(pc.open_apps().into_iter().collect::<Vec<_>>(), ["Obsidian", "Vivaldi", "pip"]);
        let done = clean(&at, pc, &everything(found), &Stop::default());
        assert_eq!(done[0].left_out, ["Vivaldi", "Obsidian", "pip"]);
        assert!(done.iter().all(|o| o.failed_count == 0), "{done:?}");
    });
    let there = |rel: &str| m.0.join("home").join(rel).exists();
    assert!(there(".cache/vivaldi/a") && there(".config/obsidian/Cache/a") && there(".cache/pip/a"));
    assert!(!there(".cache/yay/a") && !there(".local/share/Steam/steamapps/shadercache/a"));
}

#[test]
fn a_scope_tells_that_an_app_runs_and_an_app_not_installed_is_not_there() {
    let m = Made::new("scope");
    m.file(".cache/vivaldi/a");
    m.file(".cache/yay/a");
    let (at, proc) = (m.places(), m.0.join("proc"));
    let pc = Computer {
        proc: &proc,
        games: &[],
        installed: &|a| a.name != "yay",
        scopes: &|| vec!["app-vivaldi-stable-7.scope".into()],
        in_scope: &|id, units| units.iter().any(|u| u.starts_with(&format!("app-{id}-"))),
        now: now(),
    };
    let found = counted(&at, &pc);
    assert_eq!(names(&found, Kind::Caches), ["Vivaldi"]);
    assert!(found[0].items[0].open);
    let done = clean(&at, &pc, &everything(found), &Stop::default());
    assert_eq!(done[0].left_out, ["Vivaldi"]);
    assert!(m.0.join("home/.cache/vivaldi/a").exists());
}

#[test]
fn counting_waits_while_a_game_runs_and_shaders_in_use_stay() {
    let m = Made::new("game");
    m.file(".cache/mesa_shader_cache/00/a");
    m.process(20, &["/home/x/.local/share/Steam/ubuntu12_32/reaper", "SteamLaunch", "AppId=10", "--", "game"]);
    let (at, stop) = (m.places(), Stop::default());
    std::thread::scope(|s| {
        let (tx, rx) = channel();
        let (m, at, stop, _ends) = (&m, &at, &stop, Ends(&stop));
        s.spawn(move || on(m, now(), |pc| count(at, pc, stop, &|t| tx.send(t).unwrap())));
        assert_eq!(rx.recv(), Ok(Told::Waits(true)));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "nothing is counted meanwhile");
        // started by hand while a game runs, the driver's shaders are left out
        let item = Item::new("Graphics driver (Mesa)", 1, "");
        let done = on(m, now(), |pc| clean(at, pc, &[(Kind::Shaders, vec![item])], &Stop::default()));
        assert_eq!(done[0].left_out, ["Graphics driver (Mesa)"]);
        fs::remove_dir_all(m.0.join("proc/20")).unwrap();
        assert_eq!(rx.recv(), Ok(Told::Waits(false)), "the game ended");
        assert_eq!(rx.iter().filter(|t| matches!(t, Told::Found(_))).count(), Kind::ALL.len());
    });
}

#[test]
fn a_count_that_is_stopped_ends_also_while_it_waits() {
    let m = Made::new("stopped");
    for i in 0..50 {
        m.file(&format!(".cache/vivaldi/{i}"));
    }
    let (at, stop) = (m.places(), Stop::default());
    stop.stop();
    on(&m, now(), |pc| count(&at, pc, &stop, &|t| panic!("told {t:?} after the stop")));
    m.process(20, &["gamescope"]);
    let stop = Stop::default();
    std::thread::scope(|s| {
        let (tx, rx) = channel();
        let (m, at, stop, _ends) = (&m, &at, &stop, Ends(&stop));
        s.spawn(move || on(m, now(), |pc| count(at, pc, stop, &|t| tx.send(t).unwrap())));
        assert_eq!(rx.recv(), Ok(Told::Waits(true)));
        stop.stop();
        assert!(rx.recv().is_err(), "ended without a word");
    });
    // stopped in the middle of a folder: nothing is told of a sum that is not whole
    let (m, stop, seen) = (Made::new("middle"), Stop::default(), std::cell::Cell::new(0));
    m.file(".cache/vivaldi/a");
    m.file(".cache/thumbnails/a");
    count(
        &m.places(),
        &Computer {
            scopes: &|| {
                stop.stop();
                vec![]
            },
            ..on_parts(&m.0.join("proc"))
        },
        &stop,
        &|_| seen.set(seen.get() + 1),
    );
    assert_eq!(seen.get(), 0);
}

fn on_parts(proc: &Path) -> Computer<'_> {
    Computer { proc, games: &[], installed: &|_| true, scopes: &Vec::new, in_scope: &|_, _| false, now: now() }
}

#[test]
fn old_downloads_go_to_the_trash_and_are_not_deleted() {
    let m = Made::new("downloads");
    m.file("Downloads/old.iso");
    m.file("Downloads/folder/deep/f");
    m.file("Downloads/.hidden");
    symlink("/etc/hostname", m.0.join("home/Downloads/link")).unwrap();
    let odd = OsStr::from_bytes(b"\xff\xfe.bin");
    fs::write(m.0.join("home/Downloads").join(odd), "x").unwrap();
    // lies in the trash already, and is chosen in the same cleaning
    m.file(".local/share/Trash/files/before");
    let at = m.places();
    assert!(names(&on(&m, now(), |pc| counted(&at, pc)), Kind::Downloads).is_empty(), "nothing is old yet");
    assert!(names(&on(&m, now() + (OLD_DAYS - 1) * 86_400, |pc| counted(&at, pc)), Kind::Downloads).is_empty());
    on(&m, later(), |pc| {
        let found = counted(&at, pc);
        let mut shown = names(&found, Kind::Downloads);
        shown.sort();
        assert_eq!(shown, ["folder", "old.iso", &odd.to_string_lossy()], "no hidden file, no link");
        assert_eq!(found[4].items[0].day.as_deref(), Some(&local(now())[..10]));
        let done = clean(&at, pc, &everything(found), &Stop::default());
        assert_eq!(done.iter().map(|o| o.kind).collect::<Vec<_>>(), [Kind::Trash, Kind::Downloads]);
        assert!(done.iter().all(|o| o.failed_count == 0), "{done:?}");
        assert!(done[0].freed >= 9000 && done[0].trashed == 0);
        assert!(done[1].freed == 0 && done[1].trashed >= 18_000, "{done:?}");
    });
    let trash = m.0.join("home/.local/share/Trash");
    assert!(trash.join("files/old.iso").exists() && trash.join("files/folder/deep/f").exists() && trash.join("files").join(odd).exists());
    assert!(!trash.join("files/before").exists(), "what lay in it before is gone, what came now is not");
    let record = fs::read_to_string(trash.join("info/old.iso.trashinfo")).unwrap();
    assert!(record.contains(&format!("Path={}/Downloads/old.iso\n", at.home.display())), "{record}");
    let left: BTreeSet<_> = fs::read_dir(m.0.join("home/Downloads")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, [".hidden", "link"].map(OsString::from).into());
}

#[test]
fn a_download_is_as_old_as_the_newest_thing_in_it() {
    let m = Made::new("newest");
    let inside = m.file("Downloads/project/src/f");
    let at = m.places();
    let shown = on(&m, later(), |pc| counted(&at, pc));
    assert_eq!(names(&shown, Kind::Downloads), ["project"]);
    // the folder itself is as old, but a file deep in it changed since
    let date = |t: std::time::SystemTime| fs::File::open(&inside).unwrap().set_modified(t).unwrap();
    date(std::time::SystemTime::now() + Duration::from_secs(50 * 86_400));
    assert!(names(&on(&m, later(), |pc| counted(&at, pc)), Kind::Downloads).is_empty());
    // looked at from today, with a file whose own date is years back: it arrived here today
    date(std::time::UNIX_EPOCH);
    assert!(names(&on(&m, now(), |pc| counted(&at, pc)), Kind::Downloads).is_empty());
    // a deep file that changed after it was shown: by then the folder is not old any more
    let done = on(&m, now(), |pc| clean(&at, pc, &everything(shown), &Stop::default()));
    assert_eq!(done[0].failed, ["project: it changed since it was shown, so it stays"]);
    assert!(inside.exists());
}

#[test]
fn the_trash_has_its_items_with_their_day_and_only_the_chosen_go() {
    let m = Made::new("trash");
    for i in ["a", "b", "c", "d"] {
        m.file(&format!(".local/share/Trash/files/{i}"));
        m.file(&format!(".local/share/Trash/info/{i}.trashinfo"));
    }
    let trash = m.0.join("home/.local/share/Trash");
    fs::write(trash.join("info/a.trashinfo"), "[Trash Info]\nPath=/x\nDeletionDate=2026-12-03T10:00:00\n").unwrap();
    let at = m.places();
    on(&m, now(), |pc| {
        let mut found = counted(&at, pc);
        let f = &mut found[3];
        assert_eq!(names(std::slice::from_ref(f), Kind::Trash), ["a", "b", "c", "d"]);
        assert_eq!((f.items[0].day.as_deref(), f.items[1].day.as_deref()), (Some("2026-12-03"), None));
        assert_eq!(f.items[0].folder, trash.join("files"));
        // d is not chosen; b is restored meanwhile; another thing gets c's name
        f.items.pop();
        fs::remove_file(trash.join("files/b")).unwrap();
        fs::write(trash.join("files/c-new"), "another").unwrap();
        fs::rename(trash.join("files/c-new"), trash.join("files/c")).unwrap();
        let done = clean(&at, pc, &everything(found), &Stop::default());
        assert_eq!(done[0].failed, ["c: it changed since it was shown, so it stays"]);
        assert!(done[0].freed >= 9000);
    });
    let left: BTreeSet<_> = fs::read_dir(trash.join("files")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["c", "d"].map(OsString::from).into());
    assert!(!trash.join("info/a.trashinfo").exists() && trash.join("info/d.trashinfo").exists());
}

#[test]
fn hard_links_count_once_and_only_what_comes_back() {
    let m = Made::new("hard");
    let a = m.file(".cache/vivaldi/a");
    fs::hard_link(&a, m.0.join("home/.cache/vivaldi/b")).unwrap();
    let shared = m.file(".cache/vivaldi/shared");
    fs::hard_link(&shared, m.0.join("home/keep")).unwrap();
    let at = m.places();
    on(&m, now(), |pc| {
        let found = counted(&at, pc);
        assert_eq!(found[0].items[0].bytes, fs::metadata(&a).unwrap().blocks() * 512);
        let told = found[0].items[0].bytes;
        assert_eq!(clean(&at, pc, &everything(found), &Stop::default())[0].freed, told);
    });
    assert!(m.0.join("home/keep").exists());
}

#[test]
fn what_cannot_be_removed_is_named_with_its_reason_and_the_rest_goes_on() {
    let m = Made::new("failed");
    m.file(".cache/thumbnails/a");
    m.file(".cache/thumbnails/z");
    m.file(".cache/vivaldi/Default/busy/f");
    let at = m.places();
    // the folder is replaced by a link after the count, in the middle of the list
    on(&m, now(), |pc| {
        let shown = everything(counted(&at, pc));
        let home = m.0.join("home");
        fs::rename(home.join(".cache/vivaldi"), m.0.join("elsewhere")).unwrap();
        symlink(m.0.join("elsewhere"), home.join(".cache/vivaldi")).unwrap();
        let done = clean(&at, pc, &shown, &Stop::default());
        assert_eq!(done[0].failed, ["~/.cache/vivaldi is left alone: it is a link to somewhere else"]);
        assert_eq!((done[1].kind, done[1].failed_count), (Kind::Previews, 0));
        assert_eq!(fs::read_dir(home.join(".cache/thumbnails")).unwrap().count(), 0);
    });
    let mut go = || true;
    let mut s = Sweep::new(&mut go);
    s.left_count = 1;
    let mut o = Outcome::new(Kind::Previews);
    o.took(&s, "~/.cache");
    assert_eq!(o.failed_count, 1);
}

#[test]
fn a_folder_that_may_not_be_read_is_named_and_left_as_it_is() {
    // SAFETY: always succeeds
    if unsafe { libc::geteuid() } == 0 {
        return; // root reads every folder (CI's container)
    }
    let m = Made::new("unread");
    let home = m.0.join("home");
    // one that cannot be listed as a whole; one with a folder in it that cannot be entered, or whose files cannot be looked at
    let shut = [(".cache/yay", 0), (".local/share/Trash/files", 0), (".cache/vivaldi/shut", 0), (".cache/pip/listed", 0o400)];
    let downloads = [("Downloads/a/shut", 0), ("Downloads/b/listed", 0o400)];
    let all = || shut.into_iter().chain(downloads);
    let mode = |rel: &str, to| fs::set_permissions(home.join(rel), fs::Permissions::from_mode(to)).unwrap();
    for (folder, to) in all() {
        m.file(&format!("{folder}/f"));
        mode(folder, to);
    }
    for f in [".cache/vivaldi/f", ".cache/pip/f", "Downloads/old"] {
        m.file(f);
    }
    let at = m.places();
    on(&m, later(), |pc| {
        let found = counted(&at, pc);
        let caches: Vec<_> = found[0].items.iter().map(|i| (i.name(), i.partial)).collect();
        assert_eq!(caches, [("Vivaldi".to_string(), true), ("pip".into(), true)]);
        assert_eq!(names(&found, Kind::Downloads), ["old"], "something new may be in the others");
        let trash = "The trash's \"files\" folder is left alone: permission denied";
        assert_eq!(refused(&found), ["~/.cache/yay is left alone: permission denied", trash]);
        // chosen all the same, from a count before that
        let done =
            clean(&at, pc, &[(Kind::Caches, vec![Item::new("yay", 1, "")]), (Kind::Trash, vec![Item::new("f", 1, "")])], &Stop::default());
        assert_eq!(done[0].failed, ["~/.cache/yay is left alone: permission denied"]);
        assert_eq!(done[1].failed, [trash]);
    });
    for (folder, _) in all() {
        mode(folder, 0o700);
        assert!(home.join(folder).join("f").exists());
    }
}

#[test]
fn a_name_reads_as_what_it_is() {
    assert_eq!(Item::new("a\nb \u{202e}gpj.exe", 0, "").name(), "a\u{fffd}b \u{fffd}gpj.exe");
    assert_eq!(Item::new("Téléchargé 日本.iso", 0, "").name(), "Téléchargé 日本.iso");
}

#[test]
fn the_list_is_plain() {
    let mut seen = BTreeSet::new();
    for app in CACHES.iter().chain(SHADERS) {
        assert!(seen.insert(app.name), "{} is there twice", app.name);
        assert!(app.programs.iter().all(|p| *p == p.to_lowercase()), "{}: names are compared in lower case", app.name);
        assert!(!app.places.is_empty());
        for p in app.places {
            assert!(leads_down(Path::new(p.root)) && p.parts.iter().all(|x| leads_down(Path::new(x))), "{}", app.name);
            // a settings or home folder is never a cache as a whole
            assert!(
                p.base == Base::Cache || !p.parts.is_empty() || p.root.ends_with("shadercache") || p.root.ends_with("GLCache"),
                "{}",
                app.name
            );
        }
    }
}
