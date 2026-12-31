//! The system's part of Free up space: old packages, old logs, crash reports and old restore points. They belong to the
//! administrator, so there are two halves. [`count`] runs as the person and changes nothing; [`clean`] runs in the helper
//! (`cleanup-system`, bin/), once for everything that was ticked, after the password.
//!
//! The helper is told kinds by a fixed word each ([`Kind::word`]) and never a path or a number: what goes is found again there, by
//! the rules here. Settings shows by the same rules what will go.
//!
//! - Packages go through paccache (pacman-contrib), which knows which version is the newest. Not while pacman works.
//! - Logs: the journal's closed files whose last line is older than [`LOG_DAYS`]. `journalctl --vacuum-time` goes by a file's first
//!   line, so it would also take a file that began before that and ended yesterday.
//! - Crash reports: the core files systemd-coredump keeps, of the person's own programs and the system's.
//! - Restore points: only those that snapper made to tidy away by itself some day. The newest [`POINTS`] stay, as many again from
//!   before a change of the packages (the boot menu's older versions) with what each change was, the one that "Undo the last update"
//!   goes back to, however many programs were installed since, and the one that is running.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yggdrasil_trash::dir::{Dir, Meta, Sweep};

use crate::{Found, Item, Kind, Outcome, Stop, Told};

/// The logs of this many days stay.
pub const LOG_DAYS: i64 = 14;
/// This many of the newest restore points stay, and this many of the newest from before a change of the packages.
pub const POINTS: usize = 5;

/// A program run (its name, its arguments): what it printed, or why it failed.
pub type Run<'a> = &'a dyn Fn(&str, &[&str]) -> Result<String, String>;

/// Where the system keeps these things, and how its programs are run: a test brings both.
pub struct Machine<'a> {
    pub journal: PathBuf,
    pub crashes: PathBuf,
    /// Is there while pacman works.
    pub lock: PathBuf,
    pub mounts: PathBuf,
    /// The words the kernel was started with.
    pub started: PathBuf,
    /// The time now, in seconds since 1970.
    pub now: i64,
    pub run: Run<'a>,
}

impl Machine<'_> {
    /// This computer.
    pub fn here() -> Machine<'static> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        Machine {
            journal: "/var/log/journal".into(),
            crashes: "/var/lib/systemd/coredump".into(),
            lock: "/var/lib/pacman/db.lck".into(),
            mounts: "/proc/self/mountinfo".into(),
            started: "/proc/cmdline".into(),
            now,
            run: &run,
        }
    }

    /// The package files in pacman's cache folders, each with its room.
    fn packages(&self) -> Vec<(PathBuf, u64)> {
        let folders = (self.run)("pacman-conf", &["CacheDir"]).unwrap_or_default();
        let files = folders.lines().filter(|l| l.starts_with('/')).filter_map(|l| std::fs::read_dir(l).ok()).flatten().flatten();
        let is = |name: &str| name.contains(".pkg.tar") && !name.ends_with(".part");
        files.filter(|f| f.file_name().to_str().is_some_and(is)).map(|f| (f.path(), room(&f.path()))).collect()
    }

    /// The packages of which a newer version is there too, as paccache finds them, and their signatures.
    fn old_packages(&self) -> Option<Vec<PathBuf>> {
        let said = (self.run)("paccache", &["--dryrun", "--keep", "1", "-vv", "--nocolor"]).ok()?;
        Some(said.lines().filter(|l| l.starts_with('/')).map(PathBuf::from).collect())
    }

    fn points(&self) -> Result<Vec<u64>, String> {
        let list = (self.run)("snapper", &["--jsonout", "-c", "root", "list"])?;
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let running = running_point(&read(&self.mounts), &read(&self.started));
        old_points(&list, running).ok_or_else(|| "snapper's list is not understood".into())
    }
}

/// A program of the system, with nothing from this one's surroundings.
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let mut c = std::process::Command::new(Path::new("/usr/bin").join(program));
    c.args(args).env_clear().env("PATH", "/usr/bin").env("LC_ALL", "C.UTF-8").current_dir("/").stdin(std::process::Stdio::null());
    let o = c.output().map_err(|e| format!("{program}: {e}"))?;
    if o.status.success() {
        return Ok(String::from_utf8_lossy(&o.stdout).into_owned());
    }
    let said = [&o.stderr, &o.stdout].map(|s| String::from_utf8_lossy(s).trim().to_string());
    let line = said.iter().find_map(|s| s.lines().last()).unwrap_or("it failed and did not say why");
    Err(format!("{program}: {line}"))
}

/// The room a file takes on the disk.
fn room(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).map_or(0, |m| m.blocks() * 512)
}

/// The number of the restore point the computer was started from, when `/` is one. For an older version from the boot menu `/` is
/// put together from it and from memory, so there the kernel's words tell (`rootflags=subvol=@/.snapshots/12/snapshot`).
fn running_point(mounts: &str, started: &str) -> Option<u64> {
    let number = |path: &str| path.split_once("/.snapshots/")?.1.split('/').next()?.parse().ok();
    let root = mounts.lines().map(|l| l.split(' ').collect::<Vec<_>>()).rfind(|f| f.get(4) == Some(&"/"));
    let mounted = root.and_then(|f| number(f.get(3)?));
    mounted.or_else(|| started.split_whitespace().filter_map(|w| w.strip_prefix("rootflags=")).find_map(number))
}

/// Whether a restore point's description, pacman's command line, is an update of the whole system: -S with -u, in one word or
/// several, or their long names. None: it is cut off (after 72 characters) before it could say so.
///
/// The rule of `labyrinth-rollback last-update` (Labyrinth_OS, packages/tools/src/rollback.rs, `updates_all`), word for word: the
/// point it goes back to is the one that has to stay.
fn updates_all(command: &str) -> Option<bool> {
    let is = |word: &str, long: &str, least: &str| word.starts_with(least) && long.starts_with(word);
    let mut words = command.split_whitespace().skip(1).peekable();
    let (mut sync, mut all, mut only_options) = (false, false, true);
    while let Some(word) = words.next_if(|w| *w != "--") {
        let short = word.starts_with('-') && !word.starts_with("--");
        sync |= short && word.contains('S') || is(word, "--sync", "--syn");
        all |= short && word.contains('u') || is(word, "--sysupgrade", "--sysu");
        // the word after a long option can be its value
        if word.starts_with("--") {
            words.next_if(|w| !w.starts_with('-'));
        }
        only_options &= word.starts_with('-');
    }
    // a "--" at the very end can be the beginning of an option
    let cut = command.chars().count() >= 72 && words.nth(1).is_none();
    if sync && !all && only_options && cut {
        None
    } else {
        Some(sync && all)
    }
}

/// The restore points in snapper's list (`--jsonout`) that may go, the oldest first. None when the list is not understood.
fn old_points(list: &str, running: Option<u64>) -> Option<Vec<u64>> {
    let list: Value = serde_json::from_str(list).ok()?;
    let mut all: Vec<(u64, &Value)> = list.get("root")?.as_array()?.iter().filter_map(|s| Some((s.get("number")?.as_u64()?, s))).collect();
    // number 0 is the system as it is now
    all.retain(|(n, _)| *n != 0);
    all.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    let word = |s: &Value, key: &str| s.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let newest = all.iter().take(POINTS);
    let before: Vec<&(u64, &Value)> = all.iter().filter(|(_, s)| word(s, "type") == "pre").collect();
    // the last update of the whole system, and a newer one that may be it
    let says = |is: fn(Option<bool>) -> bool| before.iter().find(|(_, s)| is(updates_all(&word(s, "description"))));
    let update = [says(|u| u == Some(true)), says(|u| u != Some(false))];
    let before: Vec<u64> = before.iter().take(POINTS).chain(update.into_iter().flatten()).map(|(n, _)| *n).collect();
    // the one from after the same change has the packages' names, which the boot menu shows
    let after = all.iter().filter(|(_, s)| s.get("pre-number").and_then(Value::as_u64).is_some_and(|n| before.contains(&n)));
    let stay: Vec<u64> = newest.chain(after).map(|(n, _)| *n).chain(running).chain(before.iter().copied()).collect();
    let may = |s: &Value| {
        let on = |key| s.get(key).and_then(Value::as_bool) == Some(true);
        let important = s.get("userdata").map(|u| word(u, "important")).is_some_and(|i| i == "yes");
        // one without a rule for tidying it away was made by somebody, to be kept
        !word(s, "cleanup").is_empty() && !important && !on("active") && !on("default")
    };
    Some(all.iter().rev().filter(|(n, s)| !stay.contains(n) && may(s)).map(|(n, _)| *n).collect())
}

/// A closed file of the journal, which nothing is written to any more: `system@....journal`, or `....journal~` after a crash.
fn closed_log(name: &str) -> bool {
    name.ends_with(".journal~") || name.contains('@') && name.ends_with(".journal")
}

/// The folders with the journal's files, one for each computer that wrote here.
fn log_folders(journal: &Path) -> Vec<Dir> {
    let Ok(top) = Dir::root(journal) else { return Vec::new() };
    let is = |n: &OsStr| n.to_str().is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()));
    let names = top.names().unwrap_or_default();
    names.iter().filter(|n| is(n)).filter_map(|n| top.open(Path::new(n)).ok()).collect()
}

/// The plain files in a folder that `which` picks.
fn files(dir: &Dir, which: impl Fn(&str, &Meta) -> bool) -> Vec<(std::ffi::OsString, Meta)> {
    let names = dir.names().unwrap_or_default().into_iter();
    let all = names.filter_map(|n| dir.meta(&n).ok().map(|m| (n, m)));
    all.filter(|(n, m)| m.file && n.to_str().is_some_and(|n| which(n, m))).collect()
}

/// The files of the logs or the crash reports that go, folder by folder.
fn plain_files(pc: &Machine, kind: Kind) -> Vec<(Dir, Vec<(std::ffi::OsString, Meta)>)> {
    let last = pc.now - LOG_DAYS * 86_400;
    let logs = kind == Kind::Logs;
    let dirs = if logs { log_folders(&pc.journal) } else { Dir::root(&pc.crashes).into_iter().collect() };
    let which = |n: &str, m: &Meta| if logs { closed_log(n) && m.changed < last } else { n.starts_with("core.") };
    dirs.into_iter().map(|d| (files(&d, which), d)).map(|(f, d)| (d, f)).collect()
}

/// What a kind has now: one item, or none.
fn item(pc: &Machine, kind: Kind) -> Result<Option<Item>, String> {
    let one = |id: String, bytes, folder: &Path| Some(Item::new(id, bytes, folder));
    Ok(match kind {
        Kind::OldPackages | Kind::CurrentPackages => {
            let Some(old) = pc.old_packages() else { return Ok(None) };
            let all = pc.packages();
            let these = all.iter().filter(|(p, _)| old.contains(p) == (kind == Kind::OldPackages));
            let (count, bytes) = these.fold((0, 0), |(n, sum), (p, b)| (n + u64::from(p.extension() != Some(OsStr::new("sig"))), sum + b));
            let folder = all.first().and_then(|(p, _)| p.parent()).unwrap_or(Path::new("/"));
            if count > 0 {
                one(format!("{count}"), bytes, folder)
            } else {
                None
            }
        }
        Kind::Logs | Kind::Crashes => {
            let all = plain_files(pc, kind);
            let (count, bytes) = all.iter().flat_map(|(_, f)| f).fold((0, 0), |(n, sum), (_, m)| (n + 1, sum + m.bytes));
            if count > 0 {
                one(format!("{count}"), bytes, if kind == Kind::Logs { &pc.journal } else { &pc.crashes })
            } else {
                None
            }
        }
        Kind::RestorePoints => match pc.points() {
            Ok(p) if p.is_empty() => None,
            // btrfs shares what did not change, and knows what a point alone holds only after a long count
            Ok(p) => Some(Item { partial: true, ..Item::new(p.len().to_string(), 0, "/.snapshots") }),
            Err(e) if e.contains("No permissions") => {
                return Err(
                    "Old restore points are not counted: snapper does not show them to you. General > Restore points can ask for that"
                        .into(),
                )
            }
            // not there, or not set up
            Err(_) => None,
        },
        _ => None,
    })
}

/// Counts what each of the system's kinds has, and tells it kind by kind. Changes nothing.
pub fn count(pc: &Machine, stop: &Stop, tell: &dyn Fn(Told)) {
    for kind in Kind::SYSTEM {
        if stop.asked() {
            return;
        }
        let (items, refused) = match item(pc, kind) {
            Ok(i) => (i.into_iter().collect(), Vec::new()),
            Err(line) => (Vec::new(), vec![line]),
        };
        tell(Told::Found(Found { kind, items, refused }));
    }
}

/// Removes what these kinds have now, and says how it went. As the administrator.
pub fn clean(pc: &Machine, kinds: &[Kind]) -> Vec<Outcome> {
    Kind::SYSTEM.into_iter().filter(|k| kinds.contains(k)).map(|k| clean_one(pc, k)).collect()
}

fn clean_one(pc: &Machine, kind: Kind) -> Outcome {
    let mut o = Outcome::new(kind);
    match kind {
        Kind::OldPackages | Kind::CurrentPackages => {
            if pc.lock.symlink_metadata().is_ok() {
                o.fail("The packages stay: the system is being updated, or a program is being installed".into());
                return o;
            }
            let sum = || pc.packages().iter().map(|(_, b)| b).sum::<u64>();
            let (before, keep) = (sum(), if kind == Kind::OldPackages { "1" } else { "0" });
            if let Err(e) = (pc.run)("paccache", &["--remove", "--keep", keep, "--nocolor"]) {
                o.fail(e);
            }
            o.freed = before.saturating_sub(sum());
        }
        Kind::Logs | Kind::Crashes => {
            let mut go = || true;
            for (dir, files) in plain_files(pc, kind) {
                let mut s = Sweep::new(&mut go);
                files.iter().for_each(|(name, _)| _ = s.remove(&dir, name));
                o.took(&s, "");
            }
        }
        Kind::RestorePoints => match pc.points() {
            Ok(old) if old.is_empty() => {}
            Ok(old) => {
                let numbers: Vec<String> = old.iter().map(u64::to_string).collect();
                let args: Vec<&str> = ["-c", "root", "delete"].into_iter().chain(numbers.iter().map(String::as_str)).collect();
                let failed = (pc.run)("snapper", &args).err();
                // what is still there did not go, whatever it said
                let left = pc.points().unwrap_or_else(|_| old.clone());
                let left = left.iter().filter(|n| old.contains(n)).count();
                o.points = (old.len() - left) as u64;
                if left > 0 {
                    let why = failed.unwrap_or_else(|| "snapper left them there".into());
                    o.fail(format!("{left} restore point{}: {why}", if left == 1 { "" } else { "s" }));
                }
            }
            Err(e) => o.fail(e),
        },
        _ => {}
    }
    o
}

/// The helper: `cleanup WORD...`, each a kind's word. It prints how it went as JSON ([`read`]). A word that is none: nothing is done
/// (2).
pub fn main(args: &[String], pc: &Machine) -> i32 {
    let kinds: Option<Vec<Kind>> = args.iter().map(|a| Kind::SYSTEM.into_iter().find(|k| k.word() == a)).collect();
    let Some(kinds) = kinds.filter(|k| !k.is_empty()) else {
        let words: Vec<&str> = Kind::SYSTEM.iter().map(|k| k.word()).collect();
        eprintln!("usage: cleanup KIND...   (of: {})", words.join(", "));
        return 2;
    };
    let said = |o: &Outcome| serde_json::json!({"kind": o.kind.word(), "freed": o.freed, "points": o.points, "failed": o.failed, "failed_count": o.failed_count});
    println!("{}", Value::Array(clean(pc, &kinds).iter().map(said).collect()));
    0
}

/// What the helper printed.
pub fn read(said: &str) -> Option<Vec<Outcome>> {
    let one = |v: &Value| {
        let word = v.get("kind")?.as_str()?;
        let number = |key: &str| v.get(key).and_then(Value::as_u64);
        let mut o = Outcome::new(Kind::SYSTEM.into_iter().find(|k| k.word() == word)?);
        (o.freed, o.points, o.failed_count) = (number("freed")?, number("points")?, number("failed_count")?);
        o.failed = v.get("failed")?.as_array()?.iter().filter_map(|l| l.as_str().map(str::to_string)).collect();
        Some(o)
    };
    serde_json::from_str::<Value>(said).ok()?.as_array()?.iter().map(one).collect()
}

/// Why nothing of the system's was cleaned: how pkexec ended.
pub fn refused(code: Option<i32>, said: &str) -> String {
    match code {
        Some(126) => "The system files stay: the password was not given.".into(),
        Some(127) => "The system files stay: you may not clean them up.".into(),
        _ => format!("The system files stay: {}", said.trim().lines().last().unwrap_or("the helper did not answer")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;

    const DAY: i64 = 86_400;

    /// A made-up system in a folder of its own, removed at the end.
    struct Made(PathBuf);

    impl Made {
        fn new(tag: &str) -> Made {
            let p = std::env::temp_dir().join(format!("ygg-cleanup-system-{tag}-{}", std::process::id()));
            for d in ["pkg", "crashes", "journal"] {
                fs::create_dir_all(p.join(d)).unwrap();
            }
            Made(p)
        }

        fn file(&self, rel: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, vec![b'x'; 9000]).unwrap();
        }

        fn there(&self, rel: &str) -> bool {
            self.0.join(rel).symlink_metadata().is_ok()
        }

        /// The system `days` from now, with these programs.
        fn machine<'a>(&self, days: i64, run: Run<'a>) -> Machine<'a> {
            let at = |p: &str| self.0.join(p);
            Machine {
                journal: at("journal"),
                crashes: at("crashes"),
                lock: at("db.lck"),
                mounts: at("mountinfo"),
                started: at("cmdline"),
                now: Machine::here().now + days * DAY,
                run,
            }
        }

        /// paccache and pacman-conf as they answer about `pkg`: of each package the file with the highest name is the newest.
        fn pacman(&self, program: &str, args: &[&str]) -> Result<String, String> {
            let dir = self.0.join("pkg");
            if program == "pacman-conf" {
                return Ok(format!("{}/\n", dir.display()));
            }
            if program != "paccache" {
                return Err("not there".into());
            }
            let keep: usize = args[args.iter().position(|a| *a == "--keep").unwrap() + 1].parse().unwrap();
            let mut names: Vec<String> = fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
            names.retain(|n| n.ends_with(".zst"));
            names.sort();
            names.reverse();
            let mut seen: Vec<&str> = Vec::new();
            let mut goes = Vec::new();
            for n in &names {
                let package = n.split('-').next().unwrap();
                if seen.iter().filter(|s| **s == package).count() >= keep {
                    goes.push(dir.join(n));
                    goes.extend(Some(dir.join(format!("{n}.sig"))).filter(|p| p.exists()));
                }
                seen.push(package);
            }
            if args[0] == "--remove" {
                goes.iter().for_each(|p| fs::remove_file(p).unwrap());
                return Ok(String::new());
            }
            assert_eq!(args[0], "--dryrun");
            let list: String = goes.iter().map(|p| format!("{}\n", p.display())).collect();
            Ok(format!("==> Candidate packages:\n{list}\n==> finished dry run: {} candidates (disk space saved: 1 KiB)\n", goes.len()))
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn counted(pc: &Machine) -> Vec<Found> {
        let out = RefCell::new(Vec::new());
        count(pc, &Stop::default(), &|t| {
            if let Told::Found(f) = t {
                out.borrow_mut().push(f);
            }
        });
        out.into_inner()
    }

    /// How many things a kind has, and their room.
    fn of(found: &[Found], kind: Kind) -> Option<(String, u64)> {
        found.iter().find(|f| f.kind == kind)?.items.first().map(|i| (i.name(), i.bytes))
    }

    fn nothing(_: &str, _: &[&str]) -> Result<String, String> {
        Err("not there".into())
    }

    #[test]
    fn old_packages_go_and_the_newest_of_each_stays() {
        let m = Made::new("packages");
        for f in ["foo-1.pkg.tar.zst", "foo-1.pkg.tar.zst.sig", "foo-2.pkg.tar.zst", "bar-7.pkg.tar.zst", "baz-1.pkg.tar.zst.part"] {
            m.file(&format!("pkg/{f}"));
        }
        let run = |p: &str, a: &[&str]| m.pacman(p, a);
        let pc = m.machine(0, &run);
        let found = counted(&pc);
        let (old, bytes) = of(&found, Kind::OldPackages).unwrap();
        let (current, rest) = of(&found, Kind::CurrentPackages).unwrap();
        assert_eq!((old.as_str(), current.as_str()), ("1", "2"));
        assert_eq!(bytes, rest, "two files each");
        assert!(m.there("pkg/foo-1.pkg.tar.zst"), "counting removes nothing");

        // not while pacman works
        m.file("db.lck");
        let o = clean(&pc, &[Kind::OldPackages]);
        assert_eq!((o[0].freed, o[0].failed_count), (0, 1));
        assert!(m.there("pkg/foo-1.pkg.tar.zst"));
        fs::remove_file(m.0.join("db.lck")).unwrap();

        let o = clean(&pc, &[Kind::OldPackages]);
        assert_eq!((o.len(), o[0].freed, o[0].failed_count), (1, bytes, 0));
        assert!(!m.there("pkg/foo-1.pkg.tar.zst") && !m.there("pkg/foo-1.pkg.tar.zst.sig"));
        assert!(m.there("pkg/foo-2.pkg.tar.zst") && m.there("pkg/bar-7.pkg.tar.zst"));
        assert_eq!(of(&counted(&pc), Kind::OldPackages), None);

        assert_eq!(clean(&pc, &[Kind::CurrentPackages])[0].freed, rest);
        assert!(!m.there("pkg/foo-2.pkg.tar.zst") && !m.there("pkg/bar-7.pkg.tar.zst"));
        assert!(m.there("pkg/baz-1.pkg.tar.zst.part"), "not a package yet");
    }

    #[test]
    fn a_system_without_these_programs_has_none_of_their_kinds() {
        let m = Made::new("without");
        let found = counted(&m.machine(0, &nothing));
        assert!(found.iter().all(|f| f.items.is_empty() && f.refused.is_empty()), "{found:?}");
    }

    #[test]
    fn closed_logs_go_once_their_last_line_is_old_enough() {
        let m = Made::new("logs");
        let computer = "journal/0123456789abcdef0123456789abcdef";
        let goes = ["system@1-2-3.journal", "user-1000@1-2-3.journal", "system@4-5.journal~"];
        let stays = ["system.journal", "user-1000.journal", "notes.txt"];
        goes.iter().chain(&stays).for_each(|f| m.file(&format!("{computer}/{f}")));
        m.file("journal/remote/system@1-2-3.journal");
        std::os::unix::fs::symlink(m.0.join(computer).join("notes.txt"), m.0.join(computer).join("link@1.journal")).unwrap();

        assert_eq!(of(&counted(&m.machine(LOG_DAYS - 1, &nothing)), Kind::Logs), None);
        let pc = m.machine(LOG_DAYS + 1, &nothing);
        let (count, bytes) = of(&counted(&pc), Kind::Logs).unwrap();
        assert_eq!(count, "3");
        let o = clean(&pc, &[Kind::Logs]);
        assert_eq!((o[0].freed, o[0].failed_count), (bytes, 0));
        assert!(goes.iter().all(|f| !m.there(&format!("{computer}/{f}"))));
        assert!(stays.iter().chain(&["link@1.journal"]).all(|f| m.there(&format!("{computer}/{f}"))));
        assert!(m.there("journal/remote/system@1-2-3.journal"), "not a folder of this kind");
    }

    #[test]
    fn crash_reports_go_and_nothing_beside_them() {
        let m = Made::new("crashes");
        let goes = ["core.minos.1000.aa.12.34.zst", "core.systemd.0.bb.1.2.zst"];
        goes.iter().chain(&[".#core.new", "mine.txt"]).for_each(|f| m.file(&format!("crashes/{f}")));
        fs::create_dir(m.0.join("crashes/core.folder")).unwrap();
        let pc = m.machine(0, &nothing);
        assert_eq!(of(&counted(&pc), Kind::Crashes).unwrap().0, "2");
        let o = clean(&pc, &[Kind::Crashes]);
        assert!(o[0].freed > 0 && o[0].failed_count == 0);
        assert!(goes.iter().all(|f| !m.there(&format!("crashes/{f}"))));
        assert!(["crashes/.#core.new", "crashes/mine.txt", "crashes/core.folder"].iter().all(|f| m.there(f)));
    }

    /// Restore points 1 (the install's) to 40: before and after a change of the packages at 10, 11, 20, 21, 30, 31, one made by hand
    /// at 15, an important one at 16, the rest hourly.
    fn points() -> Vec<Value> {
        let point = |n: u64| {
            let (kind, cleanup) = match n {
                10 | 20 | 30 => ("pre", "number"),
                11 | 21 | 31 => ("post", "number"),
                1 | 15 => ("single", ""),
                _ => ("single", "timeline"),
            };
            let userdata = if n == 16 { serde_json::json!({"important": "yes"}) } else { Value::Null };
            let pre = if kind == "post" { (n - 1).into() } else { Value::Null };
            serde_json::json!({
                "number": n, "type": kind, "pre-number": pre, "cleanup": cleanup, "userdata": userdata, "active": false, "default": n == 0
            })
        };
        (0..=40).map(point).collect()
    }

    fn list(points: &[Value]) -> String {
        serde_json::json!({ "root": points }).to_string()
    }

    #[test]
    fn restore_points_that_somebody_may_need_stay() {
        let mut all = points();
        let old = old_points(&list(&all), Some(7)).unwrap();
        let stays: Vec<u64> = (1..=40).filter(|n| !old.contains(n)).collect();
        // 1, 15 and 16 were made to stay, 7 runs, 10, 20 and 30 are from before a change with 11, 21 and 31 after it, and the newest five
        assert_eq!(stays, [1, 7, 10, 11, 15, 16, 20, 21, 30, 31, 36, 37, 38, 39, 40]);
        assert!(old.is_sorted());
        // snapper says itself which one the computer starts with
        all[8]["default"] = true.into();
        all[9]["active"] = true.into();
        let old = old_points(&list(&all), None).unwrap();
        assert!(!old.contains(&8) && !old.contains(&9) && old.contains(&7));
        assert_eq!(old_points("no list", None), None);
        assert_eq!(old_points(r#"{"root":[]}"#, None), Some(vec![]));
    }

    /// However many programs were installed since the last update, the point it can be undone to stays.
    #[test]
    fn the_point_that_undo_the_last_update_goes_back_to_stays() {
        let stays = |lines: &[&str]| -> Vec<u64> {
            let mut all = vec![serde_json::json!({"number": 0, "type": "single", "cleanup": ""})];
            for (i, line) in lines.iter().enumerate() {
                let n = i as u64 * 2 + 1;
                all.push(serde_json::json!({"number": n, "type": "pre", "pre-number": null, "cleanup": "number", "description": line}));
                all.push(serde_json::json!({"number": n + 1, "type": "post", "pre-number": n, "cleanup": "number", "description": "x"}));
            }
            let old = old_points(&list(&all), None).unwrap();
            (1..=lines.len() as u64 * 2).filter(|n| !old.contains(n)).collect()
        };
        let install = "pacman -S x";
        let since = [install; 6];
        let after = |first: &[&'static str]| stays(&[first, &since[..]].concat());
        // of the six installs the first goes, the update before them does not
        assert_eq!(after(&["pacman -Syu"]), [1, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        assert_eq!(after(&["pacman -Syu", "pacman -Syu --noconfirm"])[..2], [3, 4], "the newest update alone");
        let cut = format!("pacman --sync --noconfirm --ignore {}", "a".repeat(37));
        assert_eq!(cut.len(), 72);
        // one that is cut off before it says so can be an update: it stays, and so does the last one that is one for sure
        let all = [&["pacman -Syu", &cut][..], &since].concat();
        assert_eq!(stays(&all)[..4], [1, 2, 3, 4]);
        for (line, is) in [
            ("pacman -Syu", Some(true)),
            ("yay -S -y -u", Some(true)),
            ("pacman --sync --sysupgrade", Some(true)),
            ("pacman -S lua", Some(false)),
            ("pacman -Rsu x", Some(false)),
            ("pacman -S -- --sysupgrade", Some(false)),
            ("", Some(false)),
            (&cut, None),
        ] {
            assert_eq!(updates_all(line), is, "{line}");
        }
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
    fn restore_points_go_through_snapper_and_what_is_left_is_said() {
        let m = Made::new("points");
        let all = RefCell::new(points());
        // 2 cannot be deleted
        let run = |p: &str, a: &[&str]| {
            if p != "snapper" {
                return Err("not there".to_string());
            }
            if a == ["--jsonout", "-c", "root", "list"] {
                return Ok(list(&all.borrow()));
            }
            assert_eq!(a[..3], ["-c", "root", "delete"]);
            let gone: Vec<u64> = a[3..].iter().map(|n| n.parse().unwrap()).collect();
            all.borrow_mut().retain(|s| s["number"] == 2 || !gone.contains(&s["number"].as_u64().unwrap()));
            Err("Deleting snapshot failed.".into())
        };
        let pc = m.machine(0, &run);
        let found = counted(&pc);
        let item = &found.iter().find(|f| f.kind == Kind::RestorePoints).unwrap().items[0];
        assert_eq!((item.name().as_str(), item.bytes, item.partial), ("26", 0, true));
        let o = clean(&pc, &[Kind::RestorePoints]);
        assert_eq!((o[0].points, o[0].freed, o[0].failed_count), (25, 0, 1));
        assert_eq!(o[0].failed, ["1 restore point: Deleting snapshot failed."]);
        assert_eq!(all.borrow().len(), 16);
    }

    #[test]
    fn a_person_whom_snapper_refuses_is_told_and_only_then() {
        let m = Made::new("refused");
        let run = |p: &str, _: &[&str]| Err(if p == "snapper" { "snapper: No permissions." } else { "not there" }.to_string());
        let found = counted(&m.machine(0, &run));
        assert_eq!(found.iter().map(|f| f.refused.len()).sum::<usize>(), 1);
        assert!(found.iter().all(|f| f.items.is_empty()));
    }

    #[test]
    fn the_helper_takes_its_words_and_nothing_else() {
        let m = Made::new("words");
        m.file("crashes/core.a.zst");
        let pc = m.machine(0, &nothing);
        for bad in [&[][..], &["crash-reports", "/etc"], &["trash"], &["Crash-Reports"], &["--all"], &["crash-reports", ""]] {
            assert_eq!(main(&bad.iter().map(|a| a.to_string()).collect::<Vec<_>>(), &pc), 2, "{bad:?}");
        }
        assert!(m.there("crashes/core.a.zst"));
        assert_eq!(main(&["crash-reports".to_string()], &pc), 0);
        assert!(!m.there("crashes/core.a.zst"));
    }

    #[test]
    fn what_the_helper_says_is_read_back() {
        let said = r#"[{"kind":"logs","freed":7,"points":0,"failed":["a: b"],"failed_count":3},{"kind":"restore-points","freed":0,"points":4,"failed":[],"failed_count":0}]"#;
        let o = read(said).unwrap();
        assert_eq!((o[0].kind, o[0].freed, o[0].failed_count, o[0].failed.len()), (Kind::Logs, 7, 3, 1));
        assert_eq!((o[1].kind, o[1].points), (Kind::RestorePoints, 4));
        assert_eq!(read("Error"), None);
        assert_eq!(read(r#"[{"kind":"trash","freed":7,"points":0,"failed":[],"failed_count":0}]"#), None);
    }
}
