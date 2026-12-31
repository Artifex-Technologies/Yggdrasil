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

    /// The places as these variables name them, each "NAME=folder in the made-up home".
    fn places_as(&self, vars: &[&str]) -> Places {
        let home = self.0.join("home");
        let of = |v: &str| vars.iter().find_map(|s| s.strip_prefix(v)?.strip_prefix('=')).map(|p| format!("{}/{p}", home.display()).into());
        Places::new(&home, of)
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

const CACHED: [&str; 15] = [
    ".cache/vivaldi/Default/Cache/a",
    ".cache/mozilla/firefox/p/cache2/b",
    ".cache/pip/http-v2/c",
    ".cache/yay/app/PKGBUILD",
    ".cache/paru/clone/app/src/x",
    ".cache/paru/clone/repo/mine/app/PKGBUILD",
    ".config/Code/CachedData/d",
    ".config/Code/Code Cache/e",
    ".npm/_cacache/g",
    ".var/app/org.mozilla.firefox/cache/mozilla/firefox/h",
    ".cache/thumbnails/large/i.png",
    ".local/share/Steam/steamapps/shadercache/10/j",
    ".cache/mesa_shader_cache/00/k",
    ".cache/nvidia/GLCache/l",
    ".nv/GLCache/m",
];

/// What lies beside the caches, a good part of it in the same folders.
const KEPT: [&str; 20] = [
    ".cache/some-model/weights",
    ".cache/yay/vcs.json",
    ".cache/yay/app/.git/HEAD",
    ".cache/paru/devel.json",
    ".cache/paru/clone/app/.git/HEAD",
    ".cache/paru/clone/repo/mine/.git/HEAD",
    ".cache/yggdrasil/market/list",
    ".cache/spotify/Data/00/x.file",
    ".cache/spotify/Browser/Cache/f",
    ".cache/spotify/Browser/Cookies",
    ".cache/spotify/offline.bnk",
    ".var/app/com.spotify.Client/cache/spotify/Data/00/x.file",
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
        let parts: Vec<_> = found[0].items.iter().filter(|i| i.parts).map(Item::name).collect();
        assert_eq!(BTreeSet::from_iter(parts), ["VS Code", "npm", "yay", "paru"].map(String::from).into());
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
    let of = |text: &str| named_folder(&user_dirs(text.as_bytes(), home).0, "DOWNLOAD");
    assert_eq!(of("# a comment\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n"), Some(home.join("Téléchargements")));
    assert_eq!(of("XDG_DOWNLOAD_DIR=\"/data/old\"\nXDG_DOWNLOAD_DIR=\"/data/new\"\n"), Some("/data/new".into()));
    assert_eq!(of("XDG_MUSIC_DIR=\"$HOME/Music\"\n"), None);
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
        assert_eq!(rx.iter().filter(|t| matches!(t, Told::Found(_))).count(), Kind::HOME.len());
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
        assert_eq!(found[5].items[0].day.as_deref(), Some(&local(now())[..10]));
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
    // deep in a cache: the rest of it counts; near its top nothing says that there is no profile in it
    let deep = [(".cache/vivaldi/Default/Cache/shut", 0), (".cache/pip/http-v2/a/listed", 0o400)];
    let near = [(".cache/chromium/Default", 0), (".cache/thunderbird/p", 0o100), (".cache/librewolf/p", 0o400)];
    let shut = [(".cache/yay", 0), (".local/share/Trash/files", 0)].into_iter().chain(deep).chain(near);
    let downloads = [("Downloads/a/shut", 0), ("Downloads/b/listed", 0o400)];
    let all = || shut.clone().chain(downloads);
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
        let near =
            |app: &str| format!("~/.cache/{app} is left alone: a folder in it may not be read, so there may be more than a cache in it");
        let yay = "~/.cache/yay is left alone: permission denied".to_string();
        assert_eq!(refused(&found), [near("chromium"), near("librewolf"), near("thunderbird"), yay, trash.into()]);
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

/// Every app and the previews, chosen from a count before the folders were what they are now.
fn all_caches() -> Vec<(Kind, Vec<Item>)> {
    let of = |apps: &[App]| apps.iter().map(|a| Item::new(a.name, 1, "")).collect();
    vec![(Kind::Caches, of(CACHES)), (Kind::Shaders, of(SHADERS)), (Kind::Previews, vec![Item::new("Picture previews", 1, "")])]
}

/// The first guard alone: what is planted has no name the second one knows.
#[test]
fn a_cache_folder_that_holds_something_else_is_no_cache_folder() {
    let settings = "your settings";
    let data = "your apps' data";
    let own = "your own files";
    // the variables, the folder named, and what it holds
    let cases: [(&[&str], &str, &str); 25] = [
        (&["XDG_CACHE_HOME=.config"], ".config", settings),
        (&["XDG_CACHE_HOME=.config/."], ".config", settings),
        (&["XDG_CACHE_HOME=/./.config//"], ".config", settings),
        (&["XDG_CACHE_HOME=made/up/../../.config"], ".config", settings),
        (&["XDG_CONFIG_HOME=.cache"], ".cache", settings),
        (&["XDG_CONFIG_HOME=.cache/set/tings"], ".cache", settings),
        (&["XDG_CACHE_HOME=both", "XDG_CONFIG_HOME=both"], "both", settings),
        (&["XDG_CACHE_HOME=both", "XDG_CONFIG_HOME=other/../both//"], "both", settings),
        // the usual one too, also when the variable names another
        (&["XDG_CACHE_HOME=.config", "XDG_CONFIG_HOME=other"], ".config", settings),
        (&["XDG_CACHE_HOME=dots/config"], "dots/config", settings),
        (&["XDG_CACHE_HOME=dots"], "dots", settings),
        (&["XDG_CACHE_HOME=.local/share"], ".local/share", data),
        (&["XDG_CACHE_HOME=.local/share", "XDG_DATA_HOME=other"], ".local/share", data),
        (&["XDG_CACHE_HOME=.local/state", "XDG_STATE_HOME=other"], ".local/state", data),
        (&["XDG_CACHE_HOME=.local/state"], ".local/state", data),
        (&["XDG_CACHE_HOME=.local"], ".local", data),
        (&["XDG_DATA_HOME=.cache"], ".cache", data),
        (&["XDG_STATE_HOME=.cache/state"], ".cache", data),
        (&["XDG_CACHE_HOME=.var"], ".var", data),
        (&["XDG_CACHE_HOME=.var/app/org.chromium.Chromium/config"], ".var/app/org.chromium.Chromium/config", data),
        (&["XDG_CACHE_HOME=.var/app/org.chromium.Chromium"], ".var/app/org.chromium.Chromium", data),
        (&["XDG_CACHE_HOME=Documents"], "Documents", own),
        (&["XDG_CACHE_HOME=Papiere"], "Papiere", own),
        (&["XDG_CACHE_HOME=files"], "files", own),
        (&["XDG_CACHE_HOME=.config", "XDG_CONFIG_HOME=files/../.config"], ".config", settings),
    ];
    for (i, (vars, folder, what)) in cases.into_iter().enumerate() {
        let m = Made::new(&format!("mixed{i}"));
        for f in
            ["chromium/Default/Extensions/e", "mozilla/firefox/p/extensions/e", "pip/own", "thumbnails/own.png", "mesa_shader_cache/own"]
        {
            m.file(&format!("{folder}/{f}"));
        }
        // a settings folder that is a link to the folder the variable names
        if folder.starts_with("dots") {
            fs::create_dir_all(m.0.join("home/dots/config")).unwrap();
            symlink(m.0.join("home/dots/config"), m.0.join("home/.config")).unwrap();
        }
        m.file(".config/user-dirs.dirs");
        let dirs = "XDG_DOCUMENTS_DIR=\"$HOME/Papiere\"\nXDG_PICTURES_DIR=\"$HOME/files/pictures\"\nXDG_MUSIC_DIR=\"$HOME/\"\n";
        fs::write(m.0.join("home/.config/user-dirs.dirs"), dirs).unwrap();
        let (at, before) = (m.places_as(vars), m.all());
        on(&m, now(), |pc| {
            let found = counted(&at, pc);
            assert!(found.iter().all(|f| f.items.is_empty()), "{vars:?}: {found:?}");
            let line = format!("~/{folder} is left alone: it is the cache folder, but it also holds {what}");
            // the settings folder that is a link is named for itself
            let lines = |all: &[String]| all.iter().filter(|l| !l.contains("it is a link")).cloned().collect::<BTreeSet<_>>();
            assert_eq!(lines(&refused(&found)), [line.clone()].into(), "{vars:?}: one line");
            for o in clean(&at, pc, &all_caches(), &Stop::default()) {
                assert_eq!((o.freed, lines(&o.failed)), (0, [line.clone()].into()), "{vars:?}");
            }
        });
        assert_eq!(m.all(), before, "{vars:?}");
    }
}

#[test]
fn a_cache_folder_of_its_own_is_one_wherever_it_is() {
    for (i, folder) in
        [".cache", "my cache", ".config/cache", "Documents/cache", ".local/cache", ".var/app/org.x/cache", "x/./y//"].iter().enumerate()
    {
        let m = Made::new(&format!("own{i}"));
        let a = m.file(&format!("{folder}/chromium/Default/Cache/a"));
        // the home folder itself, in that file, is a folder there is none of
        m.file(".config/user-dirs.dirs");
        fs::write(m.0.join("home/.config/user-dirs.dirs"), "XDG_MUSIC_DIR=\"$HOME/\"\nXDG_VIDEOS_DIR=\"$HOME\"\n").unwrap();
        let at = m.places_as(&[&format!("XDG_CACHE_HOME={folder}")]);
        on(&m, now(), |pc| {
            let found = counted(&at, pc);
            assert_eq!((names(&found, Kind::Caches), refused(&found)), (vec!["Chromium".into()], vec![]), "{folder}");
            clean(&at, pc, &everything(found), &Stop::default());
        });
        assert!(!a.exists(), "{folder}");
    }
}

/// The settings and the data folder: of them only parts go that an app names after its own caches.
#[test]
fn the_other_folders_give_only_the_named_parts_and_none_among_a_persons_files() {
    let (cache, shaders, keep) = ("Code/GPUCache/a", "Steam/steamapps/shadercache/1/a", "Code/User/settings.json");
    // one folder for settings and data, away from the caches
    let m = Made::new("one-folder");
    [cache, shaders, keep].iter().for_each(|f| drop(m.file(&format!("all/{f}"))));
    let at = m.places_as(&["XDG_CONFIG_HOME=all", "XDG_DATA_HOME=all"]);
    on(&m, now(), |pc| {
        let found = counted(&at, pc);
        assert_eq!((names(&found, Kind::Caches), names(&found, Kind::Shaders)), (vec!["VS Code".into()], vec!["Steam".into()]));
        clean(&at, pc, &everything(found), &Stop::default());
    });
    let there = |m: &Made, f: &str| m.0.join("home").join(f).exists();
    assert!(there(&m, &format!("all/{keep}")) && !there(&m, &format!("all/{cache}")) && !there(&m, &format!("all/{shaders}")));
    // among a person's own files "Code" may be the person's folder, and "GPUCache" in it too
    let cases = [
        ("XDG_CONFIG_HOME=Documents", cache, "it is the settings folder, but it also holds your own files"),
        ("XDG_DATA_HOME=Documents", shaders, "it is the folder for apps' data, but it also holds your own files"),
    ];
    for (i, (var, file, why)) in cases.into_iter().enumerate() {
        let m = Made::new(&format!("own-files{i}"));
        let file = m.file(&format!("Documents/{file}"));
        let at = m.places_as(&[var]);
        on(&m, now(), |pc| {
            let found = counted(&at, pc);
            assert!(found.iter().all(|f| f.items.is_empty()), "{var}: {found:?}");
            assert_eq!(refused(&found), [format!("~/Documents is left alone: {why}")], "{var}");
            assert!(clean(&at, pc, &all_caches(), &Stop::default()).iter().all(|o| o.freed == 0));
        });
        assert!(file.exists());
    }
    // a person's folder in the usual settings folder takes nothing away
    let m = Made::new("templates");
    m.file(&format!(".config/{cache}"));
    fs::write(m.0.join("home/.config/user-dirs.dirs"), "XDG_TEMPLATES_DIR=\"$HOME/.config/templates\"\n").unwrap();
    assert_eq!(names(&on(&m, now(), |pc| counted(&m.places(), pc)), Kind::Caches), ["VS Code"]);
}

/// A Flatpak has its own set of folders, which no variable of the session moves; a variable may point into it all the same.
#[test]
fn a_flatpaks_cache_that_holds_something_else_is_left_alone() {
    let m = Made::new("flatpak");
    let file = m.file(".var/app/org.chromium.Chromium/cache/chromium/Default/Extensions/e");
    assert_eq!(names(&on(&m, now(), |pc| counted(&m.places(), pc)), Kind::Caches), ["Chromium"]);
    let set = "~/.var/app/org.chromium.Chromium/cache";
    for (var, line) in [
        (
            "XDG_CONFIG_HOME=.var/app/org.chromium.Chromium/cache",
            format!("{set} is left alone: it is the cache folder, but it also holds your settings"),
        ),
        (
            "XDG_DATA_HOME=.var/app/org.chromium.Chromium/cache/x",
            format!("{set} is left alone: it is the cache folder, but it also holds your apps' data"),
        ),
    ] {
        let at = m.places_as(&[var]);
        on(&m, now(), |pc| {
            assert_eq!(refused(&counted(&at, pc)), vec![line.clone()], "{var}");
            assert_eq!(clean(&at, pc, &all_caches(), &Stop::default())[0].failed, [line], "{var}");
        });
    }
    // and a folder that is named from the home folder whatever the variables say
    let gl = m.file(".nv/GLCache/a");
    let at = m.places_as(&["XDG_DATA_HOME=.nv/GLCache"]);
    assert_eq!(refused(&on(&m, now(), |pc| counted(&at, pc))), ["~/.nv/GLCache is left alone: it also holds your apps' data"]);
    assert!(file.exists() && gl.exists());
}

/// The second guard alone: the folders are where they always are.
#[test]
fn a_profile_in_a_cache_folder_is_seen_by_what_is_in_it() {
    let line = |app: &str, what: &str| format!("~/.cache/{app} is left alone: it holds {what}, not only a cache");
    let profile = "a browser profile";
    let settings = "settings";
    let mut cases = vec![
        ("pip", "pip.conf", settings),
        ("yay", "config.json", settings),
        ("yay", "init.lua", settings),
        ("paru", "paru.conf", settings),
        ("thumbnails", "p/Default/Cookies", profile),
        ("mozilla/firefox", "profiles.ini", profile),
        // a browser started with its profile put there
        ("chromium", "work/Default/Login Data", profile),
        ("librewolf", "librewolf/p/key4.db", profile),
    ];
    let names = ["Local State", "Login Data", "Cookies", "Bookmarks", "Preferences", "logins.json", "key4.db", "places.sqlite"];
    let names = names.into_iter().chain(["cookies.sqlite", "prefs.js", "profiles.ini"]);
    let places: Vec<String> = names.flat_map(|f| [f.to_string(), format!("a/{f}"), format!("a/b/{f}")]).collect();
    cases.extend(places.iter().map(|p| ("vivaldi", p.as_str(), profile)));
    for (i, (app, file, what)) in cases.into_iter().enumerate() {
        let m = Made::new(&format!("profile{i}"));
        let cached = m.file(&format!(".cache/{app}/Default/Cache/x"));
        let at = m.places();
        on(&m, now(), |pc| {
            // put there between the count and the cleaning
            let shown = everything(counted(&at, pc));
            assert_eq!(shown.iter().flat_map(|s| &s.1).count(), 1, "{app}/{file}");
            let file = m.file(&format!(".cache/{app}/{file}"));
            let done = clean(&at, pc, &shown, &Stop::default());
            assert_eq!((done[0].freed, &done[0].failed), (0, &vec![line(app, what)]), "{file:?}");
            let found = counted(&at, pc);
            assert!(found.iter().all(|f| f.items.is_empty()), "{file:?}: {found:?}");
            assert_eq!(refused(&found), [line(app, what)], "{file:?}");
            assert!(file.exists() && cached.exists());
        });
    }
}

/// What the listed apps really have in their caches, by name.
#[test]
fn an_ordinary_cache_is_not_taken_for_a_profile() {
    let m = Made::new("ordinary");
    let files = [
        ".cache/vivaldi/Default/Cache/Cache_Data/index",
        ".cache/vivaldi/Default/Cache/No_Vary_Search/journal.baj",
        ".cache/vivaldi/Default/Code Cache/js/index",
        ".cache/vivaldi/Default/Storage/ext/x/def/Code Cache/js/index",
        ".cache/mozilla/firefox/p.default/cache2/entries/0A",
        ".cache/mozilla/firefox/p.default/settings/main/x.json",
        ".cache/mozilla/firefox/p.default/startupCache/scriptCache.bin",
        ".cache/mozilla/firefox/p.default/activity-stream.discovery_stream.json",
        ".cache/pip/http-v2/a/b/c",
        ".cache/pip/selfcheck/x.json",
        ".cache/yay/completion.cache",
        ".cache/yay/app/config.json",
        ".cache/yay/app/Preferences/x",
        ".cache/thumbnails/fail/x/y.png",
        ".cache/nvidia/GLCache/x/index",
    ];
    files.iter().for_each(|f| drop(m.file(f)));
    let history = m.file(".cache/yay/app/.git/config");
    // makepkg leaves this one so, to be entered but not listed
    m.file(".cache/yay/app/pkg/app/x");
    let pkg = m.0.join("home/.cache/yay/app/pkg");
    fs::set_permissions(&pkg, fs::Permissions::from_mode(0o111)).unwrap();
    let at = m.places();
    on(&m, now(), |pc| {
        let found = counted(&at, pc);
        assert_eq!(BTreeSet::from_iter(names(&found, Kind::Caches)), ["Firefox", "Vivaldi", "pip", "yay"].map(String::from).into());
        assert!(refused(&found).is_empty(), "{found:?}");
        assert!(clean(&at, pc, &everything(found), &Stop::default()).iter().all(|o| o.failed_count == 0));
    });
    assert!(!files.iter().any(|f| m.0.join("home").join(f).exists()) && !pkg.exists());
    assert!(history.exists());
}

#[test]
fn a_program_is_known_by_every_name_it_goes_under() {
    let m = Made::new("names");
    let runs = |exe: &str, argv: &[&str]| {
        m.process(30, argv);
        symlink(exe, m.0.join("proc/30/exe")).unwrap();
        let names = running::programs(&m.0.join("proc"));
        fs::remove_dir_all(m.0.join("proc/30")).unwrap();
        names
    };
    let (node, python) = ("/usr/bin/node", "/usr/bin/python3.13");
    let seen: [(&str, &str, &[&str]); 25] = [
        // npm gives itself a title, all of it in its first argument
        ("npm", node, &["npm install foo"]),
        ("npm", node, &["npm exec @scope/tool --yes"]),
        ("npm", node, &["npm"]),
        ("npm", node, &["node", "/usr/bin/npm", "install"]),
        ("npx", node, &["node", "--no-warnings", "-r", "./hook.js", "/usr/bin/npx", "foo"]),
        ("pip", python, &["/usr/bin/python3.13", "/usr/bin/pip3.13", "install", "x"]),
        ("pip", python, &["/home/x/my venv/bin/python", "/home/x/my venv/bin/pip3"]),
        ("pip", python, &["python3", "-W", "ignore", "-m", "pip", "install", "x"]),
        ("pip", python, &["python3", "-Wignore", "-X", "dev", "-Im", "pip"]),
        ("pip", python, &["python", "-mpip", "download"]),
        ("pip", python, &["python", "--check-hash-based-pycs", "never", "-m", "pip._internal"]),
        ("pip", python, &["python", "--", "/usr/lib/python3.13/site-packages/pip", "install"]),
        ("pip3", "/usr/bin/python3.13 (deleted)", &["/usr/bin/python3", "-u", "/usr/bin/pip3"]),
        // updated while it runs, and a name with a space in it
        ("vivaldi-bin", "/opt/vivaldi/vivaldi-bin (deleted)", &["/proc/self/exe"]),
        ("my program", "/opt/x/My Program (deleted)", &["x"]),
        ("my program", "/usr/bin/other", &["/opt/some where/My Program", "--flag"]),
        ("my program", "/usr/bin/other", &["My Program"]),
        ("code", "/usr/bin/other", &["/opt/some where/code"]),
        // a helper of Chromium's kin has its whole command line in one argument
        ("chromium", "/usr/bin/other", &["/usr/lib/chromium/chromium --type=renderer --user-data-dir=/home/x/code"]),
        ("obsidian", "/usr/lib/electron43/electron", &["/usr/lib/electron43/electron", "--flag", "/usr/lib/obsidian/app.asar"]),
        ("yay", "/usr/bin/yay", &["yay", "-Syu"]),
        ("steam", "/home/x/.local/share/Steam/ubuntu12_32/steam", &["steam", "-silent"]),
        ("discord", "/opt/discord/Discord", &["/opt/discord/Discord"]),
        ("python3.13", python, &["python3", "-c", "import pip", "pip"]),
        ("python3", python, &["python3"]),
    ];
    for (name, exe, argv) in seen {
        let names = runs(exe, argv);
        assert!(names.contains(name), "{name} of {argv:?}: {names:?}");
    }
    let not: [(&str, &str, &[&str]); 7] = [
        // what a program works on is no program
        ("code", node, &["npm install ./made/code"]),
        ("code", "/usr/bin/other", &["/usr/lib/chromium/chromium --type=renderer --user-data-dir=/home/x/code"]),
        ("pip", python, &["python3", "-c", "import pip", "pip"]),
        ("pip", python, &["python3", "tool.py", "-m", "pip"]),
        ("pip", python, &["python3", "-m", "tool", "pip"]),
        ("pip", "/usr/bin/pipewire", &["pipewire"]),
        ("npm", node, &["node", "server.js", "npm"]),
    ];
    for (name, exe, argv) in not {
        let names = runs(exe, argv);
        assert!(!names.contains(name), "{name} of {argv:?}: {names:?}");
    }
}

/// Two names of one file, both chosen: taking the first away changes the count of names and the ctime of the second.
#[test]
fn hard_links_of_one_file_go_together() {
    let m = Made::new("twins");
    let home = m.0.join("home");
    let twin = |a: &str, b: &str| {
        fs::create_dir_all(home.join(b).parent().unwrap()).unwrap();
        fs::hard_link(m.file(a), home.join(b)).unwrap();
    };
    twin(".local/share/Trash/files/a", ".local/share/Trash/files/b");
    twin("Downloads/one.iso", "Downloads/two.iso");
    twin("Downloads/three.iso", "Downloads/z/deep/three.iso");
    // a name in the trash, which goes first, and one in Downloads
    twin(".local/share/Trash/files/four", "Downloads/four");
    m.file("Downloads/lone");
    let at = m.places();
    // the time at which all that is just old enough, and what the cleaning itself changes is not
    let old = now() + OLD_DAYS * 86_400;
    std::thread::sleep(Duration::from_millis(1200));
    on(&m, old, |pc| {
        let shown = counted(&at, pc);
        // one alone gives nothing back, both do: "at least". From one list, a name in the other gives nothing back
        let one = |i: &Item| (i.name(), i.bytes >= 9000, sum([i]).1);
        let sizes = |k: usize| shown[k].items.iter().map(one).collect::<BTreeSet<_>>();
        let of = |name: &str, bytes, partial| (name.to_string(), bytes, partial);
        assert_eq!(sizes(3), [of("a", false, true), of("b", false, true), of("four", false, false)].into());
        let twins = ["one.iso", "two.iso", "three.iso", "z"].map(|n| of(n, false, true));
        assert_eq!(sizes(5), twins.into_iter().chain([of("four", false, false), of("lone", true, false)]).collect());
        // all of its names together: the sum is known, and it is what comes back
        let (trash, downloads) = (sum(&shown[3].items), sum(&shown[5].items));
        assert!(trash.0 >= 9000 && downloads.0 >= 27_000 && !trash.1 && !downloads.1, "{trash:?} {downloads:?}");
        let but = |k: usize, name: &str| sum(shown[k].items.iter().filter(|i| i.id != name));
        assert_eq!((but(3, "a"), but(3, "four")), ((0, true), trash), "with one of its names left the room does not come back");
        assert_eq!(but(5, "one.iso"), (downloads.0 - trash.0, true));
        let done = clean(&at, pc, &everything(shown.clone()), &Stop::default());
        assert!(done.iter().all(|o| o.failed_count == 0), "{done:?}");
        assert_eq!((done[0].freed, done[0].moved), (trash.0, 0), "the room of a and b comes back with the second");
        assert_eq!((done[1].freed, done[1].moved, done[1].trashed), (0, 6, downloads.0));
    });
    assert_eq!(fs::read_dir(home.join("Downloads")).unwrap().count(), 0);
    let left: BTreeSet<_> = fs::read_dir(home.join(".local/share/Trash/files")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["one.iso", "two.iso", "three.iso", "z", "four", "lone"].map(OsString::from).into());
}

/// Nothing goes for another thing of the same name, and nothing whose content is another, also when it is the same file.
#[test]
fn a_download_that_is_another_one_by_then_stays() {
    let m = Made::new("replaced");
    let home = m.0.join("home/Downloads");
    for f in ["replaced", "folder/f", "first", "other/f"] {
        m.file(&format!("Downloads/{f}"));
    }
    fs::hard_link(home.join("first"), home.join("second")).unwrap();
    // as old as the others
    m.file("another");
    let at = m.places();
    on(&m, later(), |pc| {
        let shown = everything(counted(&at, pc));
        assert_eq!(shown[5].1.len(), 5);
        fs::rename(m.0.join("home/another"), home.join("replaced")).unwrap();
        fs::rename(home.join("other"), m.0.join("home/aside")).unwrap();
        fs::create_dir(home.join("other")).unwrap();
        fs::write(home.join("other/mine"), "x").unwrap();
        // its content changed, long ago by its own date
        let then = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        fs::File::open(home.join("second")).unwrap().set_modified(then).unwrap();
        let done = clean(&at, pc, &shown, &Stop::default());
        let stays = |n: &str| format!("{n}: it changed since it was shown, so it stays");
        assert_eq!(BTreeSet::from_iter(done[0].failed.clone()), ["replaced", "other", "first", "second"].map(stays).into());
    });
    let left: BTreeSet<_> = fs::read_dir(&home).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["replaced", "other", "first", "second"].map(OsString::from).into(), "the folder that is the same went");
}

#[test]
fn why_a_download_stays_is_said_plainly_and_truly() {
    let said = |code| not_trashed(&io::Error::from_raw_os_error(code));
    for code in [libc::EXDEV, libc::ENOSPC, libc::EDQUOT, libc::ENAMETOOLONG, libc::EACCES] {
        assert!(!said(code).contains("os error") && !said(code).contains("another drive"), "{}", said(code));
    }
    assert!(said(libc::EXDEV).contains("separate parts of the drive"));
    assert_eq!(said(libc::ENAMETOOLONG), "its name is too long");
    // the longest name there can be goes to the trash, cut there and whole in its record
    let m = Made::new("long");
    let long = format!("{}.iso", "é".repeat(125));
    m.file(&format!("Downloads/{long}"));
    let at = m.places();
    on(&m, later(), |pc| {
        let done = clean(&at, pc, &everything(counted(&at, pc)), &Stop::default());
        assert_eq!((done[0].failed.clone(), done[0].trashed >= 9000), (vec![], true));
    });
}

/// Runs the test `name` again in a process of its own whose temporary folder is a small drive with these limits. True: this is
/// that process. Where a user may not mount one (some containers), it is left out.
fn on_a_small_drive(name: &str, limits: &str) -> bool {
    if std::env::var_os("YGG_SMALL_DRIVE").is_some() {
        return true;
    }
    let m = Made::new(name);
    let mount = "mount -t tmpfs -o \"$0\" tmpfs \"$TMPDIR\" || exit 77; exec \"$@\"";
    let out = std::process::Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount", "sh", "-c", mount, limits])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", &format!("tests::{name}"), "--nocapture"])
        .envs([("TMPDIR", m.0.as_os_str()), ("YGG_SMALL_DRIVE", OsStr::new("1"))])
        .output();
    match out {
        Ok(o) if o.status.success() => assert!(String::from_utf8_lossy(&o.stdout).contains("1 passed"), "{o:?}"),
        // a test that fails ends with 101
        Ok(o) if o.status.code() == Some(101) => panic!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        other => eprintln!("no small drive here, left out: {other:?}"),
    }
    false
}

/// Not a byte is free: what gives room back works all the same, and what cannot be done leaves nothing behind.
#[test]
fn a_full_drive_can_be_cleaned() {
    if !on_a_small_drive("a_full_drive_can_be_cleaned", "size=300k") {
        return;
    }
    let m = Made::new("full");
    for f in
        [".cache/vivaldi/a", ".cache/thumbnails/a", ".local/share/Trash/files/a", ".local/share/Trash/info/a.trashinfo", "Downloads/old"]
    {
        m.file(f);
    }
    fs::create_dir(m.0.join("home/.cache/vivaldi/locked")).unwrap();
    fs::set_permissions(m.0.join("home/.cache/vivaldi/locked"), fs::Permissions::from_mode(0o500)).unwrap();
    let mut rest = fs::File::create(m.0.join("rest")).unwrap();
    while io::Write::write_all(&mut rest, &[0; 512]).is_ok() {}
    assert_eq!(fs::write(m.0.join("more"), "x").unwrap_err().raw_os_error(), Some(libc::ENOSPC));
    let (at, before) = (m.places(), m.all());
    on(&m, later(), |pc| {
        let shown = everything(counted(&at, pc));
        let (downloads, others): (Vec<_>, Vec<_>) = shown.clone().into_iter().partition(|s| s.0 == Kind::Downloads);
        let done = clean(&at, pc, &downloads, &Stop::default());
        assert_eq!(done[0].failed.len(), 1, "{done:?}");
        assert!(done[0].failed[0].starts_with("old: the drive is full, and the trash needs a little room"), "{done:?}");
        assert_eq!(m.all(), before, "no empty record stays");
        let done = clean(&at, pc, &others, &Stop::default());
        assert!(done.len() == 3 && done.iter().all(|o| o.failed_count == 0 && o.freed >= 9000), "{done:?}");
        // room is back: now it goes, also in one cleaning with the others, as it is the last
        let done = clean(&at, pc, &shown, &Stop::default());
        assert!(done.iter().all(|o| o.failed_count == 0) && done[3].trashed >= 9000, "{done:?}");
    });
}

#[test]
fn a_drive_without_room_for_the_trash_itself_says_so() {
    if !on_a_small_drive("a_drive_without_room_for_the_trash_itself_says_so", "nr_inodes=60") {
        return;
    }
    let m = Made::new("no-room");
    m.file(".cache/vivaldi/a");
    let old = m.file("Downloads/old");
    fs::create_dir_all(m.0.join("home/.local/share")).unwrap();
    let full = (0..100).find_map(|i| fs::write(m.0.join(format!("{i}")), "").err()).unwrap();
    assert_eq!(full.raw_os_error(), Some(libc::ENOSPC));
    let at = m.places();
    on(&m, later(), |pc| {
        let mut shown = everything(counted(&at, pc));
        let done = clean(&at, pc, &shown.split_off(4), &Stop::default());
        let line = "The trash cannot be used, so nothing was moved to it. ~/.local/share/Trash is left alone: the drive is full";
        assert_eq!(done[0].failed, [line]);
        assert!(old.exists());
        assert!(clean(&at, pc, &shown, &Stop::default())[0].freed >= 9000);
    });
}

/// yay merges each update into what the person committed in a clone, and paru commits it there itself.
#[test]
fn a_persons_own_commit_in_a_clone_brings_the_changed_pkgbuild_back() {
    let git = |dir: &Path, args: &[&str]| {
        let mut git = std::process::Command::new("git");
        git.args(["-c", "user.name=x", "-c", "user.email=x@example.com"]).args(args).current_dir(dir);
        git.envs([("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_SYSTEM", "/dev/null")]).env("GIT_CEILING_DIRECTORIES", dir).output()
    };
    if git(Path::new("/"), &["--version"]).is_err() {
        eprintln!("no git here, left out");
        return;
    }
    let m = Made::new("commit");
    let clones = [".cache/yay/app", ".cache/paru/clone/app", ".cache/paru/clone/repo/mine"];
    let at = |clone: &str, file: &str| m.0.join("home").join(clone).join(file);
    for clone in clones {
        m.file(&format!("{clone}/src/built"));
        let run = |args: &[&str]| assert!(git(&at(clone, ""), args).unwrap().status.success(), "{args:?}");
        run(&["init", "-q"]);
        for text in ["pkgver=1", "pkgver=1 # with my change"] {
            fs::write(at(clone, "PKGBUILD"), text).unwrap();
            run(&["add", "PKGBUILD"]);
            run(&["commit", "-q", "-m", text]);
        }
    }
    on(&m, now(), |pc| {
        let done = clean(&m.places(), pc, &everything(counted(&m.places(), pc)), &Stop::default());
        assert!(done[0].failed_count == 0 && done[0].freed >= 9000, "{done:?}");
    });
    for clone in clones {
        assert!(at(clone, ".git").exists() && !at(clone, "PKGBUILD").exists() && !at(clone, "src").exists(), "{clone}");
        assert!(git(&at(clone, ""), &["reset", "--hard"]).unwrap().status.success(), "{clone}");
        assert_eq!(fs::read_to_string(at(clone, "PKGBUILD")).unwrap(), "pkgver=1 # with my change", "{clone}");
    }
}

/// The list has one form. A line in another may name a folder too, so it is told and not passed over.
#[test]
fn every_line_of_the_list_of_the_persons_folders_is_read_or_told() {
    let home = Path::new("/home/x");
    let text = b"# XDG_MUSIC_DIR=\"$HOME/no\"\n\
        XDG_A_DIR=\"$HOME/caf\xe9\"\n\
        XDG_B_DIR=\"$HOME/Papiere\" # my \"papers\"\n\
        \tXDG_C_DIR = \"${HOME}/files\"\r\n \t\n\
        XDG_D_DIR=\"/data/a b\"\n\
        XDG_E_DIR=\"$HOME/a \\\"b\\\" \\$c \\\\ \\`d\\`\"\n\
        XDG_F_DIR=\"${HOME}\"\n\
        XDG_G_DIR=\"$HOME/last\"";
    let in_home = |rel: &[u8]| home.join(OsStr::from_bytes(rel));
    let want = [
        ("A", in_home(b"caf\xe9")),
        ("B", in_home(b"Papiere")),
        ("C", in_home(b"files")),
        ("D", "/data/a b".into()),
        ("E", in_home(b"a \"b\" $c \\ `d`")),
        ("F", home.into()),
        ("G", in_home(b"last")),
    ];
    assert_eq!(user_dirs(text, home), (want.map(|(name, path)| (name.to_string(), path)).into(), None));
    // the shell finds a folder in most of these
    for odd in [
        "XDG_A_DIR=\"$HOME\"/Papiere",
        "XDG_A_DIR=\"$HOME\"\"/Papiere\"",
        "XDG_A_DIR=\"$HOME/Pap\"iere",
        "XDG_A_DIR=\"$HOME/Pap\"#iere",
        "XDG_A_DIR=~/Papiere",
        "XDG_A_DIR=$HOME/Papiere",
        "XDG_A_DIR='/home/x/Papiere'",
        "export XDG_A_DIR=\"$HOME/Papiere\"",
        "XDG_A_DIR=\"$HOME/a\" XDG_B_DIR=\"$HOME/Papiere\"",
        "XDG_A_DIR=\"$HOME/a\"; XDG_B_DIR=\"$HOME/Papiere\"",
        "XDG_A_DIR=\"$BASE\"",
        "XDG_A_DIR=\"$HOMES/Papiere\"",
        "XDG_A_DIR=\"/home/$USER/Papiere\"",
        "XDG_A_DIR=\"/home/`id -un`/Papiere\"",
        "XDG_A_DIR=\"$HOME/Pap\\iere\"",
        "XDG_A_DIR=\"$HOME/Pap\\\niere\"",
        "XDG_A_DIR=\"$HOME/Papiere",
        "XDG_A_DIR=\"Papiere\"",
        "XDG_A_DIR=\"\"",
        "XDG_A_DIR=",
        "XDG_A_DIR",
        "XDG_A=\"$HOME/Papiere\"",
        "BASE=\"$HOME/Papiere\"",
        "\0\0\0\0",
    ] {
        let text = format!("XDG_M_DIR=\"$HOME/m\"\n{odd}\nXDG_N_DIR=\"$HOME/n\"\n");
        assert_eq!(user_dirs(text.as_bytes(), home), (vec![("M".into(), home.join("m")), ("N".into(), home.join("n"))], Some(2)), "{odd}");
    }
}

/// What the other lines name is known all the same.
#[test]
fn a_line_that_is_not_understood_takes_nothing_from_the_others() {
    let m = Made::new("odd-line");
    let own = [m.file("Papiere/pip/own"), m.file(".cache/thumbnails/own.png")];
    m.file(".config/user-dirs.dirs");
    let list = |text: &str| fs::write(m.0.join("home/.config/user-dirs.dirs"), text).unwrap();
    for (cache, line) in [("Papiere", ""), ("Papiere", "XDG_MUSIC_DIR=~/Music\n"), (".cache", "XDG_MUSIC_DIR=~/Music\n")] {
        let of = |cache: &str| if cache == "Papiere" { "Papiere" } else { ".cache/thumbnails" };
        list(&format!("{line}XDG_DOWNLOAD_DIR=\"$HOME/neu\"\nXDG_PICTURES_DIR=\"$HOME/{}\" # mine\n", of(cache)));
        let at = m.places_as(&[&format!("XDG_CACHE_HOME={cache}")]);
        // the line may name another folder for them
        assert_eq!(at.downloads, line.is_empty().then(|| m.0.join("home/neu")));
        on(&m, now(), |pc| {
            let told = format!("~/{cache} is left alone: it is the cache folder, but it also holds your own files");
            assert_eq!(refused(&counted(&at, pc))[0], told);
            assert!(clean(&at, pc, &all_caches(), &Stop::default()).iter().all(|o| o.freed == 0));
        });
    }
    assert!(own.iter().all(|f| f.exists()));
}

/// Where the person's own files are is not known then: only the usual folders count.
#[test]
fn an_unreadable_list_of_the_persons_folders_leaves_only_the_usual_cache_folder() {
    type Make = fn(&Made, &Path);
    let folder: Make = |_, config| fs::create_dir_all(config.join("user-dirs.dirs")).unwrap();
    let nowhere: Make = |m, config| {
        fs::create_dir_all(config).unwrap();
        symlink(m.0.join("unplugged/user-dirs.dirs"), config.join("user-dirs.dirs")).unwrap();
    };
    let nowhere_as_a_whole: Make = |m, config| symlink(m.0.join("unplugged"), config).unwrap();
    let itself: Make = |_, config| {
        fs::create_dir_all(config).unwrap();
        symlink("user-dirs.dirs", config.join("user-dirs.dirs")).unwrap();
    };
    let odd: Make = |m, _| fs::write(m.file(".config/user-dirs.dirs"), "# mine\n\nXDG_DOWNLOAD_DIR=~/dl\n").unwrap();
    let locked: Make = |m, _| fs::set_permissions(m.file(".config/user-dirs.dirs"), fs::Permissions::from_mode(0o000)).unwrap();
    let link = "a link on the way to it leads nowhere";
    let mut cases = vec![
        (folder, "it is a folder, not a file"),
        (nowhere, link),
        (nowhere_as_a_whole, link),
        (itself, link),
        (odd, "line 3 is not understood"),
    ];
    // SAFETY: always succeeds
    if unsafe { libc::geteuid() } != 0 {
        cases.push((locked, "permission denied"));
    }
    for (i, (make, why)) in cases.into_iter().enumerate() {
        let m = Made::new(&format!("unread-dirs{i}"));
        make(&m, &m.0.join("home/.config"));
        let flatpak = ".var/app/org.chromium.Chromium";
        let own = ["my cache/pip/own", "Downloads/old", "set/Code/GPUCache/own", &format!("{flatpak}/cache/chromium/x")].map(|f| m.file(f));
        let file = "~/.config/user-dirs.dirs";
        let line = |folder: &str| {
            format!("{folder} is left alone: your own files may be in it, as {file}, which says where they are, cannot be read ({why})")
        };
        let downloads = format!("Old downloads are not looked for: {file}, which says where they are, cannot be read ({why})");
        // the usual one goes on
        for vars in [&[][..], &["XDG_CACHE_HOME=./.cache//"], &["XDG_CACHE_HOME=my cache", "XDG_CONFIG_HOME=set"]] {
            let (cache, npm) = (m.file(".cache/pip/c"), m.file(".npm/_cacache/c"));
            // where the settings folder is one
            let code = m.0.join("home/.config").is_dir().then(|| m.file(".config/Code/GPUCache/c"));
            let at = m.places_as(vars);
            assert_eq!(at.downloads, None, "{why}: not guessed");
            on(&m, later(), |pc| {
                let found = counted(&at, pc);
                let told: BTreeSet<_> =
                    refused(&found).into_iter().filter(|l| !l.contains(".config is left alone: it is a link")).collect();
                let mut want = vec![line(&format!("~/{flatpak}/cache")), downloads.clone()];
                let mut caches = vec!["npm"];
                if vars.len() == 2 {
                    want.extend([line("~/my cache"), line("~/set")]);
                } else {
                    caches.push("pip");
                    caches.splice(0..0, code.as_ref().map(|_| "VS Code"));
                }
                assert_eq!(names(&found, Kind::Caches), caches, "{why}");
                assert!(found[1..].iter().all(|f| f.items.is_empty()), "{why}: {found:?}");
                assert_eq!(told, want.into_iter().collect(), "{why}");
                clean(&at, pc, &all_caches(), &Stop::default());
            });
            assert!(!npm.exists(), "{why}: it is where npm has it, whatever the variables say");
            assert!(code.iter().chain([&cache]).all(|f| f.exists() == (vars.len() == 2)), "{why}");
        }
        assert!(own.iter().all(|f| f.exists()), "{why}");
    }
}

/// `/home` is a link to `/var/home` on some systems: the same folder by two names.
#[test]
fn what_a_folder_holds_is_seen_by_any_path_of_the_home_folder() {
    let settings = "it also holds your settings";
    let own = "it also holds your own files";
    // the folder the variable names as the cache, where the settings are, and where Documents is, by the other path
    let cases = [
        ("both", "both", "Papiere", settings),
        ("both", "both/in/it", "Papiere", settings),
        ("both", "both/gone", "Papiere", settings),
        ("both", "settings", "both", own),
        ("both", "settings", "both/a/b", own),
        ("both", "settings", "link/b", own),
    ];
    for (i, (cache, config, documents, holds)) in cases.into_iter().enumerate() {
        let m = Made::new(&format!("twice{i}"));
        let home = m.0.join("home");
        let kept = m.file("both/mozilla/firefox/p/extensions/e");
        fs::create_dir_all(home.join("both/in/it")).unwrap();
        fs::create_dir_all(home.join("both/a")).unwrap();
        symlink("both/a", home.join("link")).unwrap();
        // the way there: a folder that is a link, as /home is
        fs::create_dir(m.0.join("var")).unwrap();
        symlink("..", m.0.join("var/up")).unwrap();
        let other = m.0.join("var/up/home");
        m.file(".config/user-dirs.dirs");
        fs::write(home.join(".config/user-dirs.dirs"), format!("XDG_DOCUMENTS_DIR=\"{}/{documents}\"\n", other.display())).unwrap();
        let var = |v: &str| match v {
            "XDG_CACHE_HOME" => Some(home.join(cache).into_os_string()),
            "XDG_CONFIG_HOME" => Some(other.join(config).into_os_string()),
            _ => None,
        };
        let at = Places::new(&home, var);
        on(&m, now(), |pc| {
            let found = counted(&at, pc);
            assert!(found.iter().all(|f| f.items.is_empty()), "{i}: {found:?}");
            let line = format!("~/both is left alone: it is the cache folder, but {holds}");
            assert!(refused(&found).contains(&line), "{i}: {:?}", refused(&found));
            assert!(clean(&at, pc, &all_caches(), &Stop::default()).iter().all(|o| o.freed == 0));
        });
        assert!(kept.exists());
    }
}

/// The same folder mounted in a second place has no link on the way that could be followed.
#[test]
fn a_home_folder_mounted_twice_is_one_folder() {
    if !on_a_small_drive("a_home_folder_mounted_twice_is_one_folder", "size=9m") {
        return;
    }
    let m = Made::new("mounted");
    let (home, second) = (m.0.join("home"), m.0.join("second"));
    let kept = m.file("both/mozilla/firefox/p/extensions/e");
    fs::create_dir(&second).unwrap();
    let mount = |from: &Path| std::process::Command::new("mount").arg("--bind").arg(from).arg(&second).status().unwrap().success();
    // the home folder as a whole, and a folder in the cache folder
    for (from, config) in [(home.clone(), "both/settings"), (home.join("both"), "settings")] {
        assert!(mount(&from));
        let var = |v: &str| match v {
            "XDG_CACHE_HOME" => Some(home.join("both").into_os_string()),
            "XDG_CONFIG_HOME" => Some(second.join(config).into_os_string()),
            _ => None,
        };
        on(&m, now(), |pc| {
            let found = counted(&Places::new(&home, var), pc);
            assert!(found.iter().all(|f| f.items.is_empty()), "{found:?}");
            let line = "~/both is left alone: it is the cache folder, but it also holds your settings";
            assert!(refused(&found).iter().any(|l| l == line), "{:?}", refused(&found));
        });
    }
    assert!(kept.exists());
    // a drive in another place than the home's, that would answer over a network, is not looked at
    let ids = way::way(&second, &[]);
    assert_eq!(way::way(&second.join("mozilla/gone"), std::slice::from_ref(&second)), ids[..ids.len() - 1]);
}

#[test]
fn the_way_to_a_folder_is_followed_as_the_system_follows_it() {
    let m = Made::new("way");
    fs::create_dir_all(m.0.join("a/b/c")).unwrap();
    let links = [("to-b", "a/b"), ("a/up", "../a/b/.."), ("whole", m.0.to_str().unwrap()), ("loop", "loop")];
    links.iter().for_each(|(link, to)| symlink(to, m.0.join(link)).unwrap());
    let way = |rel: &str| way::way(&m.0.join(rel), &[]);
    let real = |rel: &str| -> Vec<FileId> {
        let real = m.0.join(rel).canonicalize().unwrap();
        let ids = real.ancestors().map(|p| fs::metadata(p).map(|m| (m.dev(), m.ino())).unwrap());
        ids.collect::<Vec<_>>().into_iter().rev().collect()
    };
    for rel in ["", "a/b/c", "to-b/c", "to-b/../b", "a/up/b", "whole/to-b/c", "./a//b/"] {
        assert_eq!(way(rel), real(rel), "{rel}");
    }
    // as far as it is there
    assert_eq!((way("to-b/gone/x"), way("loop/x")), (real("a/b"), real("")));
    // never into a mount that answers over a network, also when a link leads there
    assert_eq!(way::way(&m.0.join("to-b/c"), &[m.0.join("a/b")]), real("a"));
    let mounts = b"22 1 0:20 / / rw,relatime shared:1 - btrfs /dev/sda1 rw\n\
        30 22 0:40 / /mnt/nas\\040one rw - nfs4 nas:/x rw\n\
        31 22 0:41 / /mnt/ssh rw,nosuid shared:7 master:1 - fuse.sshfs me@there: rw\n\
        32 22 8:1 / /mnt/stick rw - fuseblk /dev/sdb1 rw\n\
        33 22 0:42 / /mnt/auto rw shared:9 - autofs systemd-1 rw\n\
        34 22 0:43 / /home rw - ext4 /dev/sdc1 rw\nnot - nfs\n\n";
    let remote = |home: &str| way::remote_mounts(mounts, Path::new(home));
    assert_eq!(remote("/home/x"), ["/mnt/nas one", "/mnt/ssh", "/mnt/auto"].map(PathBuf::from));
    assert_eq!(remote("/mnt/ssh/x"), ["/mnt/nas one", "/mnt/auto"].map(PathBuf::from), "a home folder on such a drive");
}

/// A thing is told from another of its name by what it is; an app's cache by the app.
#[test]
fn an_item_is_the_same_only_when_the_thing_is() {
    let m = Made::new("same-item");
    let file = m.file(".local/share/Trash/files/a");
    let at = m.places();
    let look = || on(&m, now(), |pc| counted(&at, pc))[3].items[0].clone();
    let was = look();
    fs::write(&file, "changed").unwrap();
    assert!(look().same(&was) && look() != was);
    fs::rename(m.file("another"), &file).unwrap();
    assert!(look().id == was.id && !look().same(&was));
    assert!(Item::new("yay", 1, "").same(&Item::new("yay", 2, "")) && !Item::new("yay", 1, "").same(&Item::new("npm", 1, "")));
    assert!(!Item::new("a", 1, "").same(&was));
}

/// A day on which what was made a moment ago was left alone for `days`.
fn after(days: i64) -> i64 {
    now() + days * 86_400 + 60
}

impl Made {
    fn text(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.file(rel);
        fs::write(&p, text).unwrap();
        p
    }

    /// A file that takes `BIG` of room, with a content of its own.
    fn big(&self, rel: &str) -> PathBuf {
        let p = self.file(rel);
        let own = digest_of(rel);
        fs::write(&p, (0..BIG as usize + 9000).map(|i| (i as u8).wrapping_mul(7) ^ own).collect::<Vec<u8>>()).unwrap();
        p
    }

    fn there(&self, rel: &str) -> bool {
        self.0.join("home").join(rel).symlink_metadata().is_ok()
    }

    /// What is found of a kind on that day, and what is told about each.
    fn found(&self, kind: Kind, day: i64) -> Vec<Item> {
        let found = on(self, day, |pc| counted(&self.places(), pc));
        assert_eq!(refused(&found), [""; 0]);
        found.into_iter().find(|f| f.kind == kind).unwrap().items
    }

    fn ids(&self, kind: Kind, day: i64) -> BTreeSet<String> {
        self.found(kind, day).iter().map(Item::name).collect()
    }

    fn cleaned(&self, kind: Kind, items: Vec<Item>, day: i64) -> Outcome {
        on(self, day, |pc| clean(&self.places(), pc, &[(kind, items)], &Stop::default())).remove(0)
    }
}

fn digest_of(text: &str) -> u8 {
    yggdrasil_trash::dir::digest(text.as_bytes()) as u8
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

const WEEK: i64 = BUILD_DAYS;

#[test]
fn a_build_folder_is_only_one_beside_what_makes_it_again() {
    let m = Made::new("builds");
    for f in [
        "Code/app/Cargo.toml",
        "Code/app/target/CACHEDIR.TAG",
        "Code/app/target/debug/app",
        "Code/app/src/main.rs",
        "Code/web/package.json",
        "Code/web/package-lock.json",
        "Code/web/node_modules/left-pad/index.js",
        "Code/web/node_modules/left-pad/package.json",
        "Code/web/node_modules/left-pad/yarn.lock",
        "Code/web/node_modules/left-pad/node_modules/x/index.js",
        "Code/py/requirements.txt",
        "Code/py/.venv/pyvenv.cfg",
        "Code/c/CMakeLists.txt",
        "Code/c/out/CMakeCache.txt",
        "Code/c/src/x.c",
        "Code/java/pom.xml",
        "Code/java/target/classes/A.class",
        // none: no project file, no mark of the tool, no lock file, in a hidden folder
        "Archery/target/photo.jpg",
        "Archery/target/CACHEDIR.TAG",
        "Code/own/Cargo.toml",
        "Code/own/target/my notes.txt",
        "Apps/unpacked/package.json",
        "Apps/unpacked/node_modules/x/index.js",
        "Code/py2/venv/pyvenv.cfg",
        ".vscode/extensions/x/package.json",
        ".vscode/extensions/x/package-lock.json",
        ".vscode/extensions/x/node_modules/y/index.js",
    ] {
        m.file(f);
    }
    symlink(m.0.join("home/Code/app/target"), m.0.join("home/Code/web/target")).unwrap();
    let all = set(&["Code/app/target", "Code/web/node_modules", "Code/py/.venv", "Code/c/out", "Code/java/target"]);
    assert_eq!(m.ids(Kind::Builds, after(WEEK)), all);
    assert!(m.ids(Kind::Builds, after(WEEK - 1)).is_empty(), "worked in this week");
    let items = m.found(Kind::Builds, after(WEEK));
    let app = items.iter().find(|i| i.id == "Code/app/target").unwrap();
    assert_eq!((app.note.as_str(), app.folder.as_path()), ("Cargo builds it again", m.0.join("home/Code/app").as_path()));
    let before = m.all();
    let o = m.cleaned(Kind::Builds, items.clone(), after(WEEK));
    assert_eq!((o.failed_count, o.moved, o.freed), (0, 0, sum(&items).0), "{o:?}");
    let gone: Vec<PathBuf> = before.difference(&m.all()).cloned().collect();
    let home = m.0.join("home");
    assert!(gone.iter().all(|p| all.iter().any(|a| p.starts_with(home.join(a)))), "{gone:?}");
    assert!(all.iter().all(|a| !m.there(a)) && m.there("Code/app/Cargo.toml") && m.there("Code/web/target"));
    // and what is gone already is no failure
    assert_eq!(m.cleaned(Kind::Builds, items, after(WEEK)).failed_count, 0);
}

/// The way two launchers lost their programs when such folders were cleared by hand.
#[test]
fn a_build_folder_something_is_started_from_stays() {
    let program = "Code/app/target/release/app";
    let home = |m: &Made, rel: &str| m.0.join("home").join(rel).display().to_string();
    type Starts = fn(&Made, &str);
    let cases: [(&str, Starts); 11] = [
        ("menu", |m, p| _ = m.text(".local/share/applications/app.desktop", &format!("[Desktop Entry]\nExec={p} %U\n"))),
        ("menu with blanks", |m, p| _ = m.text(".local/share/applications/Games/app.desktop", &format!("Exec=\"{p}\" --x\n"))),
        ("sign-in", |m, _| _ = m.text(".config/autostart/app.desktop", "Exec=sh -c \"cd ~/Code/app && ./target/release/app\"\n")),
        ("desktop", |m, p| _ = m.text("Desktop/app.desktop", &format!("Exec={p}\n"))),
        ("service", |m, _| _ = m.text(".config/systemd/user/app.service", "ExecStart=%h/Code/app/target/release/app\n")),
        ("drop-in", |m, _| {
            _ = m.text(".config/systemd/user/x.service.d/a.conf", "[Service]\nWorkingDirectory=%h/Code/app\nExecStart=target/release/app\n")
        }),
        ("shell", |m, _| _ = m.text(".bashrc", "export PATH=$PATH:$HOME/Code/app/target/release\n")),
        ("script", |m, _| _ = m.text(".local/bin/app", "#!/bin/sh\nexec \"${HOME}/Code/app/target/release/app\" \"$@\"\n")),
        ("shortcut", |m, p| _ = m.text(".config/yggdrasil/shortcuts.conf", &format!("Super+A = {p}\n"))),
        ("link", |m, p| {
            fs::create_dir_all(m.0.join("home/.local/bin")).unwrap();
            symlink(p, m.0.join("home/.local/bin/app")).unwrap();
        }),
        // the project by another name
        ("other name", |m, _| {
            symlink(m.0.join("home/Code"), m.0.join("home/code")).unwrap();
            m.text(".local/share/applications/app.desktop", &format!("Exec={}/code/app/target/release/app\n", m.0.join("home").display()));
        }),
    ];
    for (i, (what, start)) in cases.into_iter().enumerate() {
        let m = Made::new(&format!("starts{i}"));
        for f in ["Code/app/Cargo.toml", "Code/app/target/CACHEDIR.TAG", program, "Code/two/Cargo.toml", "Code/two/target/CACHEDIR.TAG"] {
            m.file(f);
        }
        let shown = m.found(Kind::Builds, after(WEEK));
        assert_eq!(shown.len(), 2, "{what}");
        start(&m, &home(&m, program));
        assert_eq!(m.ids(Kind::Builds, after(WEEK)), set(&["Code/two/target"]), "{what}");
        // and when it was given its launcher after the count
        let o = m.cleaned(Kind::Builds, shown, after(WEEK));
        assert!(o.failed_count == 1 && o.failed[0].starts_with("Code/app/target: a menu entry"), "{what}: {o:?}");
        assert!(m.there(program) && !m.there("Code/two/target"), "{what}");
    }
}

#[test]
fn a_build_folder_that_is_used_or_changed_or_may_be_started_from_stays() {
    let m = Made::new("used");
    for f in ["a/Cargo.toml", "a/target/CACHEDIR.TAG", "a/target/debug/a", "b/requirements.txt", "b/venv/pyvenv.cfg"] {
        m.file(f);
    }
    let shown = m.found(Kind::Builds, after(WEEK));
    assert_eq!(shown.len(), 2);
    m.process(10, &[&m.0.join("home/b/venv/bin/python").display().to_string(), "app.py"]);
    assert_eq!(m.ids(Kind::Builds, after(WEEK)), set(&["a/target"]));
    fs::remove_file(m.0.join("home/a/Cargo.toml")).unwrap();
    let o = m.cleaned(Kind::Builds, shown.clone(), after(WEEK));
    assert_eq!((o.failed_count, o.freed), (2, 0), "{o:?}");
    // built in again since: too new
    m.file("a/Cargo.toml");
    let o = m.cleaned(Kind::Builds, shown.iter().filter(|i| i.id == "a/target").cloned().collect(), after(WEEK - 2));
    assert!(o.failed_count == 1 && m.there("a/target/debug/a"), "{o:?}");
    // one that cannot be read may start something
    let secret = m.text(".local/bin/run", "#!/bin/sh\n");
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&secret).is_err() {
        let found = on(&m, after(WEEK), |pc| counted(&m.places(), pc));
        assert!(names(&found, Kind::Builds).is_empty());
        assert!(refused(&found)[0].starts_with("Build folders are not looked for: ~/.local/bin/run may start"), "{:?}", refused(&found));
        assert_eq!(m.cleaned(Kind::Builds, shown, after(WEEK)).failed_count, 1);
        assert!(m.there("a/target/debug/a"));
    }
}

#[test]
fn big_old_files_and_what_belongs_to_a_program_is_none() {
    let m = Made::new("big");
    for f in [
        "Videos/film.mkv",
        "Code/os/.git/HEAD",
        "Code/os/out/os.iso",
        "Machines/windows.qcow2",
        "Downloads/setup.iso",
        "Downloads/library.dll",
        ".local/share/libvirt/images/vm.qcow2",
        ".local/share/libvirt/images/pool.dat",
        // a game, Steam's library, Wine, the Android SDK, a cache, a hidden folder
        "Games/Some game/game.x86_64",
        "Games/Some game/data/world.pak",
        "SteamLibrary/steamapps/common/x/world.pak",
        "Wine/drive_c/setup.iso",
        "Android/Sdk/system-images/x/source.properties",
        "Android/Sdk/system-images/x/system.img",
        "scratch/CACHEDIR.TAG",
        "scratch/a.bin",
        ".hidden/film.mkv",
        "Videos/.part/film.mkv",
    ] {
        m.big(f);
    }
    m.file("Videos/small.mkv");
    symlink(m.0.join("home/Videos/film.mkv"), m.0.join("home/Desktop.mkv")).unwrap();
    let images = set(&["Code/os/out/os.iso", "Machines/windows.qcow2", "Downloads/setup.iso", ".local/share/libvirt/images/vm.qcow2"]);
    assert!(m.ids(Kind::Big, after(IMAGE_DAYS - 1)).is_empty());
    assert_eq!(m.ids(Kind::Big, after(IMAGE_DAYS)), images);
    // by then the ones in Downloads are old downloads, told there
    let all = set(&["Videos/film.mkv", "Code/os/out/os.iso", "Machines/windows.qcow2", ".local/share/libvirt/images/vm.qcow2"]);
    let items = m.found(Kind::Big, after(OLD_DAYS));
    assert_eq!(items.iter().map(Item::name).collect::<BTreeSet<_>>(), all);
    let note = |id: &str| items.iter().find(|i| i.id == id).unwrap().note.as_str();
    assert_eq!(
        [note("Videos/film.mkv"), note("Code/os/out/os.iso"), note("Machines/windows.qcow2")],
        ["", "A disc image", "A virtual machine's disk"]
    );
    // one changed since, one is open in a program: these stay, the others are in the trash and can go back
    m.big("Videos/film.mkv");
    let pid = m.0.join("proc/12/fd");
    m.process(12, &["/usr/bin/player"]);
    fs::create_dir(&pid).unwrap();
    symlink(m.0.join("home/Machines/windows.qcow2"), pid.join("3")).unwrap();
    let o = m.cleaned(Kind::Big, items, after(OLD_DAYS));
    assert_eq!((o.moved, o.failed_count, o.freed), (2, 2, 0), "{o:?}");
    assert!(o.failed.iter().any(|f| f.starts_with("Machines/windows.qcow2: a program that runs now")), "{o:?}");
    assert!(m.there("Videos/film.mkv") && m.there("Machines/windows.qcow2") && !m.there("Code/os/out/os.iso"));
    let record = fs::read_to_string(m.0.join("home/.local/share/Trash/info/os.iso.trashinfo")).unwrap();
    assert!(record.contains(&format!("Path={}\n", m.0.join("home/Code/os/out/os.iso").display())), "{record}");
}

#[test]
fn a_disk_that_another_disk_is_built_on_is_not_offered() {
    let m = Made::new("backing");
    m.big("vm/base.img");
    m.big("vm/alone.img");
    let mut disk = b"QFI\xfb\0\0\0\x03".to_vec();
    disk.extend(104u64.to_be_bytes());
    disk.extend(8u32.to_be_bytes());
    disk.resize(104, 0);
    disk.extend(b"base.img");
    fs::write(m.file("vm/top.qcow2"), disk).unwrap();
    assert_eq!(m.ids(Kind::Big, after(IMAGE_DAYS)), set(&["vm/alone.img"]));
}

#[test]
fn of_files_with_one_content_one_always_stays() {
    let m = Made::new("twice");
    let copy = |to: &str, of: &str| fs::write(m.file(to), fs::read(m.0.join("home").join(of)).unwrap()).unwrap();
    m.big("Pictures/tree.jpg");
    copy("Pictures/tree (1).jpg", "Pictures/tree.jpg");
    copy("Downloads/tree.jpg", "Pictures/tree.jpg");
    copy("Desktop/other name.png", "Pictures/tree.jpg");
    // as long, and other from the last byte on
    copy("Pictures/almost.jpg", "Pictures/tree.jpg");
    let mut almost = fs::read(m.0.join("home/Pictures/almost.jpg")).unwrap();
    *almost.last_mut().unwrap() ^= 1;
    fs::write(m.0.join("home/Pictures/almost.jpg"), almost).unwrap();
    // in a project, in a program and outside of the person's own folders it has its reason; small ones, and two names of one file, are no gain
    copy("Documents/Code/app/Cargo.toml", "Pictures/tree.jpg");
    copy("Documents/Code/app/assets/tree.jpg", "Pictures/tree.jpg");
    copy("Documents/Games/x/lib.so", "Pictures/tree.jpg");
    copy("Documents/Games/x/tree.jpg", "Pictures/tree.jpg");
    copy("Saved/tree.jpg", "Pictures/tree.jpg");
    fs::write(m.file("Documents/a.txt"), vec![1; 9000]).unwrap();
    fs::write(m.file("Documents/b.txt"), vec![1; 9000]).unwrap();
    m.big("Music/song.flac");
    fs::hard_link(m.0.join("home/Music/song.flac"), m.0.join("home/Music/again.flac")).unwrap();

    let items = m.found(Kind::Duplicates, now());
    let copies = set(&["Pictures/tree (1).jpg", "Downloads/tree.jpg", "Desktop/other name.png"]);
    assert_eq!(items.iter().map(Item::name).collect::<BTreeSet<_>>(), copies);
    assert!(items.iter().all(|i| i.note == "The same as Pictures/tree.jpg, which stays"), "{items:?}");
    let o = m.cleaned(Kind::Duplicates, items, now());
    assert_eq!((o.moved, o.failed_count), (3, 0), "{o:?}");
    assert!(m.there("Pictures/tree.jpg") && copies.iter().all(|c| !m.there(c)));
}

#[test]
fn a_copy_stays_when_the_other_one_changed_or_is_gone() {
    for gone in [false, true] {
        let m = Made::new(&format!("twin{gone}"));
        let first = m.big("Music/a.flac");
        fs::copy(&first, m.file("Music/a (1).flac")).unwrap();
        // (a copy that shares its room, as btrfs makes them, is none)
        fs::write(m.0.join("home/Music/a (1).flac"), fs::read(&first).unwrap()).unwrap();
        let items = m.found(Kind::Duplicates, now());
        assert_eq!(items.iter().map(Item::name).collect::<Vec<_>>(), ["Music/a (1).flac"]);
        if gone {
            fs::remove_file(&first).unwrap();
        } else {
            let mut other = fs::read(&first).unwrap();
            other[5] ^= 1;
            fs::write(&first, other).unwrap();
        }
        let o = m.cleaned(Kind::Duplicates, items, now());
        assert_eq!((o.moved, o.failed_count), (0, 1), "{o:?}");
        assert!(o.failed[0].contains("the other one with this content changed or is gone"), "{o:?}");
        assert!(m.there("Music/a (1).flac"));
    }
}

/// Both of a pair can be ticked, one as a big old file and one as a duplicate: then one of them stays all the same.
#[test]
fn two_lists_together_do_not_take_both_of_a_pair() {
    let m = Made::new("both");
    let first = m.big("Videos/film.mkv");
    let (big, day) = (m.found(Kind::Big, after(OLD_DAYS)), after(OLD_DAYS));
    let copy = m.file("Videos/film (1).mkv");
    fs::write(&copy, fs::read(&first).unwrap()).unwrap();
    let twice = m.found(Kind::Duplicates, now());
    assert_eq!((big.len(), twice.len()), (1, 1));
    let o = on(&m, day, |pc| clean(&m.places(), pc, &[(Kind::Duplicates, twice), (Kind::Big, big)], &Stop::default()));
    assert_eq!((o[0].kind, o[0].moved, o[1].moved, o[1].failed_count), (Kind::Big, 1, 0, 1), "{o:?}");
    assert!(copy.exists() && !first.exists());
    // counted together, the pair is told once
    let m = Made::new("once");
    let first = m.big("Videos/film.mkv");
    fs::write(m.file("Videos/film (1).mkv"), fs::read(&first).unwrap()).unwrap();
    assert_eq!((m.found(Kind::Big, day).len(), m.found(Kind::Duplicates, day).len()), (2, 0));
}
