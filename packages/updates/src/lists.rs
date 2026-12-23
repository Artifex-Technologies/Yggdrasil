//! What the package lists say of the installed packages beyond `pacman -Qu`, which knows only a newer version under the same
//! name: which of them a repository's package replaces, an update that waits like any other (YGG-542), and which are in no
//! repository (foreign: from the AUR, or built by hand).
//!
//! `pacman -Su --print` tells the first too, but it compares every installed package with every list, two seconds on a
//! desktop. Here `bsdtar` (libarchive's, which pacman needs itself) prints each list, all at once and beside the check's
//! `pacman -Qu`, and only what names an installed package is kept: a tenth of a second, and no wait of its own.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{c_char, c_int, CStr, CString};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{plain_update, Update};

extern "C" {
    /// The C library's glob match, which libalpm compares IgnorePkg and IgnoreGroup with.
    fn fnmatch(pattern: *const c_char, name: *const c_char, flags: c_int) -> c_int;
}

/// What pacman.conf says, by `pacman-conf`, which follows its Includes.
#[derive(Default)]
struct Conf {
    db: PathBuf,
    ignored: Vec<CString>,
    ignored_groups: Vec<CString>,
    /// the repositories in their order
    repos: Vec<Configured>,
}

/// A repository of pacman.conf, and what its Usage has it for.
struct Configured {
    name: String,
    /// its list is fetched (one that never is has none, and nothing here came from it)
    syncs: bool,
    upgrades: bool,
}

/// The installed packages and what the repositories' lists say of them.
pub(crate) struct Lists {
    conf: Conf,
    /// by name, in pacman's own order, with their versions
    installed: BTreeMap<String, String>,
    /// one for each of the conf's repositories; None: it has no list where it should, or none that can be read
    repos: Vec<Option<Repo>>,
}

/// What one repository's list says of the installed packages.
#[derive(Default)]
struct Repo {
    /// those it has by the same name
    has: HashSet<String>,
    /// its packages that replace one of them
    replacers: Vec<Package>,
}

/// One package of a list.
#[derive(Default)]
struct Package {
    name: String,
    version: String,
    groups: Vec<String>,
    /// what it replaces of what is installed: a name, or one with versions ("flatpak<0.9.10")
    replaces: Vec<String>,
}

/// Whether a repository of the system's pacman.conf has no package list: a system that never fetched them has none, and neither
/// has a repository added since. pacman finds no package of it then, and calls all that came from there foreign.
pub fn lists_missing() -> bool {
    Conf::read("pacman-conf", None).is_some_and(|c| c.repos.iter().any(|r| r.syncs && c.list(r).is_none()))
}

/// The installed packages no repository of the system has, by its own lists; None when a repository has no list: what came
/// from there cannot be told from the rest then.
pub fn foreign() -> Option<Vec<String>> {
    Lists::read("pacman-conf", None)?.foreign()
}

impl Conf {
    /// By the program `pacman_conf`, from the pacman.conf and with the database of the folder `private`, or the system's own.
    fn read(pacman_conf: &str, private: Option<&Path>) -> Option<Conf> {
        let mut ask = Command::new(pacman_conf);
        if let Some(p) = private {
            ask.arg("--config").arg(p.join("pacman.conf"));
        }
        let said = ask.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
        let mut conf = Conf::default();
        for line in String::from_utf8_lossy(&said.stdout).lines() {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                if name != "options" {
                    conf.repos.push(Configured { name: name.into(), syncs: false, upgrades: false });
                }
                continue;
            }
            match (line.split_once(" = "), conf.repos.last_mut()) {
                (Some(("Usage", usage)), Some(repo)) => {
                    repo.syncs |= matches!(usage, "All" | "Sync");
                    repo.upgrades |= matches!(usage, "All" | "Upgrade");
                }
                (Some(("DBPath", path)), None) => conf.db = path.into(),
                (Some(("IgnorePkg", glob)), None) => conf.ignored.extend(CString::new(glob)),
                (Some(("IgnoreGroup", glob)), None) => conf.ignored_groups.extend(CString::new(glob)),
                _ => {}
            }
        }
        if let Some(p) = private {
            conf.db = p.join("db");
        }
        Some(conf)
    }

    /// The list of a repository; None when there is none, or an empty file.
    fn list(&self, repo: &Configured) -> Option<PathBuf> {
        let list = self.db.join("sync").join(format!("{}.db", repo.name));
        std::fs::metadata(&list).is_ok_and(|m| m.is_file() && m.len() > 0).then_some(list)
    }

    /// Whether pacman.conf keeps a package as it is.
    fn ignores(&self, name: &str, groups: &[String]) -> bool {
        let any = |globs: &[CString], word: &str| CString::new(word).is_ok_and(|w| globs.iter().any(|g| glob(g, &w)));
        any(&self.ignored, name) || groups.iter().any(|g| any(&self.ignored_groups, g))
    }
}

fn glob(pattern: &CStr, name: &CStr) -> bool {
    // SAFETY: both end with a zero byte and live through the call, which keeps neither
    unsafe { fnmatch(pattern.as_ptr(), name.as_ptr(), 0) == 0 }
}

impl Lists {
    /// Read with the private pacman.conf and database in the folder `private`, or the system's own; None when pacman.conf
    /// cannot be read.
    pub(crate) fn read(pacman_conf: &str, private: Option<&Path>) -> Option<Lists> {
        let conf = Conf::read(pacman_conf, private)?;
        let installed = installed(&conf.db.join("local"));
        let repos = std::thread::scope(|s| {
            let read = |repo: &Configured| {
                let (list, syncs, installed) = (conf.list(repo), repo.syncs, &installed);
                s.spawn(move || list.map_or((!syncs).then(Repo::default), |l| read_list(&l, installed)))
            };
            let all: Vec<_> = conf.repos.iter().map(read).collect();
            all.into_iter().map(|t| t.join().ok().flatten()).collect()
        });
        Some(Lists { conf, installed, repos })
    }

    /// The installed packages no repository has; None when a repository has no list, or there is no repository.
    pub(crate) fn foreign(&self) -> Option<Vec<String>> {
        let repos: Vec<&Repo> = self.repos.iter().map(Option::as_ref).collect::<Option<_>>()?;
        let nowhere = |name: &&String| !repos.iter().any(|r| r.has.contains(*name));
        (!repos.is_empty()).then(|| self.installed.keys().filter(nowhere).cloned().collect())
    }

    /// Puts the packages that replace an installed one among `updates` (`pacman -Qu`'s), each with what it replaces, and
    /// takes out the update of a package that is replaced. The walk is libalpm's own (alpm_sync_sysupgrade), so that the
    /// answer is what `pacman -Su --noconfirm` does: the installed packages by name, for each the repositories in their
    /// order, and the first one that has something to replace it or has the package itself settles it.
    pub(crate) fn add_replacing(&self, updates: &mut Vec<Update>) {
        // what goes in so far, with its repository
        let mut going: Vec<(usize, &str, Option<&Package>, Vec<&str>)> = vec![];
        for (name, version) in &self.installed {
            if going.iter().any(|(_, n, ..)| n == name) {
                continue;
            }
            for (at, repo) in self.repos.iter().enumerate() {
                let Some(repo) = repo.as_ref().filter(|_| self.conf.repos[at].upgrades) else { continue };
                let mut replaced = false;
                for p in repo.replacers.iter().filter(|p| p.replaces(name, version)) {
                    if self.conf.ignores(&p.name, &p.groups) || self.conf.ignores(name, &self.groups(name, version)) {
                        continue;
                    }
                    match going.iter_mut().find(|(_, n, ..)| *n == p.name) {
                        Some((from, _, package, what)) if *from == at => {
                            *package = Some(p);
                            what.push(name);
                        }
                        // the same package from another repository goes in: pacman "cannot replace X by Y"
                        Some(_) => {}
                        None => {
                            going.push((at, &p.name, Some(p), vec![name]));
                            replaced = true;
                        }
                    }
                }
                if replaced {
                    break;
                }
                if repo.has.contains(name) {
                    if updates.iter().any(|u| u.name == *name) {
                        going.push((at, name, None, vec![]));
                    }
                    break;
                }
            }
        }
        // (one that is replaced by what goes in for another goes in itself too when its repository has a newer one)
        let itself: Vec<&str> = going.iter().map(|(_, name, ..)| *name).collect();
        for (_, name, package, what) in &going {
            let Some(p) = package else { continue };
            updates.retain(|u| !what.contains(&u.name.as_str()) || itself.contains(&u.name.as_str()));
            let old = self.installed.get(*name).or_else(|| self.installed.get(what[0])).cloned().unwrap_or_default();
            let replaces = what.iter().map(|w| w.to_string()).collect();
            let update = Update { name: name.to_string(), old, new: p.version.clone(), aur: false, size: 0, repo: String::new(), replaces };
            match updates.iter_mut().find(|u| u.name == *name) {
                Some(u) => *u = update,
                None => updates.push(update),
            }
        }
    }

    /// An installed package's groups, read only when pacman.conf ignores a group.
    fn groups(&self, name: &str, version: &str) -> Vec<String> {
        if self.conf.ignored_groups.is_empty() {
            return vec![];
        }
        let desc = std::fs::read(self.conf.db.join("local").join(format!("{name}-{version}/desc"))).unwrap_or_default();
        let mut groups = vec![];
        packages(&desc[..], |_| true, |p| groups = p.groups);
        groups
    }
}

impl Package {
    /// Whether it replaces the installed package `name` of the version `installed`, which `vercmp` compares, pacman's own
    /// word on versions. One that names itself replaces nothing.
    fn replaces(&self, name: &str, installed: &str) -> bool {
        self.name != name
            && self.replaces.iter().any(|spec| {
                let (what, versions) = split_spec(spec);
                what == name
                    && versions.is_none_or(|(sign, version)| {
                        let said = Command::new("vercmp").args([installed, version]).stdin(Stdio::null()).output();
                        let said = said.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<i32>().ok());
                        said.is_some_and(|c| match sign {
                            "<=" => c <= 0,
                            ">=" => c >= 0,
                            "<" => c < 0,
                            ">" => c > 0,
                            _ => c == 0,
                        })
                    })
            })
    }
}

/// "flatpak<0.9.10": the name, and the sign with the version when there are any.
fn split_spec(spec: &str) -> (&str, Option<(&str, &str)>) {
    let Some(at) = spec.find(['<', '>', '=']) else { return (spec, None) };
    let (name, rest) = spec.split_at(at);
    (name, Some(rest.split_at(if rest[1..].starts_with('=') { 2 } else { 1 })))
}

/// The installed packages with their versions, from their folders' names (`NAME-VERSION-RELEASE`).
fn installed(local: &Path) -> BTreeMap<String, String> {
    let folders = std::fs::read_dir(local).into_iter().flatten().flatten();
    folders
        .filter_map(|e| {
            let folder = e.file_name().into_string().ok()?;
            let (rest, _) = folder.rsplit_once('-')?;
            let (name, _) = rest.rsplit_once('-')?;
            Some((name.to_string(), folder[name.len() + 1..].to_string()))
        })
        .collect()
}

/// What the list `list` says of the `installed` packages; None when it cannot be read.
fn read_list(list: &Path, installed: &BTreeMap<String, String>) -> Option<Repo> {
    let mut tar = Command::new("bsdtar");
    let mut tar = tar.arg("-xOf").arg(list).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut repo = Repo::default();
    packages(
        BufReader::with_capacity(1 << 16, tar.stdout.take()?),
        |what| installed.contains_key(what),
        |p| {
            if installed.contains_key(&p.name) {
                repo.has.insert(p.name.clone());
            }
            if !p.replaces.is_empty() && plain_update(&p.name, &p.version, "") {
                repo.replacers.push(p);
            }
        },
    );
    tar.wait().ok()?.success().then_some(repo)
}

/// Each package of a list's text (its `desc` files, one after the other) given to `each`; of what one replaces, only what
/// `known` knows.
fn packages(mut text: impl BufRead, known: impl Fn(&str) -> bool, mut each: impl FnMut(Package)) {
    let (mut line, mut field, mut package) = (vec![], vec![], Package::default());
    // a field is its name between percent signs, its lines and an empty line
    loop {
        line.clear();
        if !text.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            break;
        }
        let said = line.trim_ascii_end();
        if said.is_empty() {
            field.clear();
        } else if field.is_empty() {
            if said == b"%NAME%" && !package.name.is_empty() {
                each(std::mem::take(&mut package));
            }
            field.extend_from_slice(said);
        } else {
            let word = || String::from_utf8_lossy(said).into_owned();
            match &field[..] {
                b"%NAME%" => package.name = word(),
                b"%VERSION%" => package.version = word(),
                b"%GROUPS%" => package.groups.push(word()),
                b"%REPLACES%" => package.replaces.extend(Some(word()).filter(|w| known(split_spec(w).0))),
                _ => {}
            }
        }
    }
    if !package.name.is_empty() {
        each(package);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A package in a made-up list or database: its name, its version and more of its `desc`, "FIELD word word" each.
    pub type Made<'a> = (&'a str, &'a str, &'a [&'a str]);

    fn desc((name, version, more): &Made) -> String {
        let mut text = format!("%FILENAME%\n{name}-{version}-any.pkg.tar.zst\n\n%NAME%\n{name}\n\n%VERSION%\n{version}\n\n");
        for field in *more {
            let mut words = field.split(' ');
            text += &format!("%{}%\n", words.next().unwrap());
            words.for_each(|w| text += &format!("{w}\n"));
            text.push('\n');
        }
        text
    }

    /// Each package's `desc` in a folder of its own in `at`.
    fn folders(at: &Path, packages: &[Made]) {
        std::fs::create_dir_all(at).unwrap();
        for p in packages {
            let folder = at.join(format!("{}-{}", p.0, p.1));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("desc"), desc(p)).unwrap();
        }
    }

    /// The installed packages of the database folder `db`.
    pub fn have(db: &Path, packages: &[Made]) {
        folders(&db.join("local"), packages);
        std::fs::write(db.join("local/ALPM_DB_VERSION"), "9\n").unwrap();
    }

    /// The list of the repository `repo` in the database folder `db`, as repo-add packs it.
    pub fn list(db: &Path, repo: &str, packages: &[Made]) {
        let made = db.join(format!("made-{repo}"));
        folders(&made, packages);
        std::fs::create_dir_all(db.join("sync")).unwrap();
        let folders = packages.iter().map(|p| format!("{}-{}", p.0, p.1));
        let mut pack = Command::new("bsdtar");
        pack.arg("-czf").arg(db.join(format!("sync/{repo}.db"))).arg("-C").arg(&made).args(["-T", "/dev/null"]).args(folders);
        assert!(pack.status().unwrap().success());
        std::fs::remove_dir_all(&made).unwrap();
    }

    /// A folder with a pacman.conf (`conf` after its [options]) and an empty database in `db`, as the private one is.
    fn made(test: &str, conf: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yggdrasil-updates-lists-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("db/sync")).unwrap();
        std::fs::write(dir.join("pacman.conf"), format!("[options]\n{conf}")).unwrap();
        dir
    }

    fn read(dir: &Path) -> Lists {
        Lists::read("pacman-conf", Some(dir)).expect("pacman.conf is read")
    }

    /// What waits by the lists of `dir` when `pacman -Qu` says `newer`: "name old -> new" and what it replaces.
    fn waits(dir: &Path, newer: &str) -> Vec<String> {
        let mut updates = crate::parse_updates(newer, false);
        read(dir).add_replacing(&mut updates);
        updates.iter().map(|u| format!("{} {}", u.name, u.change())).collect()
    }

    /// YGG-542: a package that a repository's package replaces waits as an update of the new one, whether that is installed
    /// (it has a line of its own then, and only one) or not; several that one package replaces are one line; and a package that
    /// is replaced has no line, not even when its own repository has a newer one of it.
    #[test]
    fn a_package_that_a_repositorys_one_replaces_is_an_update() {
        let d = made("replaces", "[os]\n[extra]\n");
        have(&d.join("db"), &[("bash", "5-1", &[]), ("notes", "1.0-1", &[]), ("notes-cli", "1.0-1", &[]), ("tool", "1:2.0-1", &[])]);
        list(&d.join("db"), "os", &[("bash", "5-1", &[]), ("saga-git", "1.1-1", &["PROVIDES notes", "REPLACES notes notes-cli"])]);
        list(&d.join("db"), "extra", &[("notes", "3-1", &[]), ("tool", "1:3.0-1", &["REPLACES gone"])]);
        let saga = "saga-git 1.0-1 -> 1.1-1, replaces notes and notes-cli";
        assert_eq!(waits(&d, "notes 1.0-1 -> 3-1\ntool 1:2.0-1 -> 1:3.0-1\n"), ["tool 1:2.0-1 -> 1:3.0-1", saga]);
        have(&d.join("db"), &[("saga-git", "0.9-1", &[])]);
        let saga = "saga-git 0.9-1 -> 1.1-1, replaces notes and notes-cli";
        assert_eq!(waits(&d, "saga-git 0.9-1 -> 1.1-1\n"), [saga], "one line");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// pacman.conf's IgnorePkg and IgnoreGroup keep a package from being replaced, and one of them from replacing it.
    #[test]
    fn what_pacman_conf_ignores_is_not_replaced() {
        for (ignored, waiting) in [
            ("IgnorePkg = other", 1),
            ("IgnorePkg = notes", 0),
            ("IgnorePkg = x no?es*", 0),
            ("IgnorePkg = saga-git", 0),
            ("IgnoreGroup = desk*", 0),
            ("IgnoreGroup = tools", 0),
            ("IgnoreGroup = other", 1),
        ] {
            let d = made("ignored", &format!("{ignored}\n[os]\n"));
            have(&d.join("db"), &[("notes", "1.0-1", &["GROUPS desktop"])]);
            list(&d.join("db"), "os", &[("saga-git", "1.1-1", &["GROUPS apps tools", "REPLACES notes"])]);
            assert_eq!(waits(&d, "").len(), waiting, "{ignored}");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// The first repository that has the package or something that replaces it settles it, as in pacman, one whose Usage has no
    /// upgrades aside; and a package that goes in from one repository replaces nothing for another one's word.
    #[test]
    fn the_first_repository_settles_it() {
        let saga: Made = ("saga-git", "1.1-1", &["REPLACES notes"]);
        let notes: Made = ("notes", "1.0-1", &[]);
        let case = |conf: &str, os: &[Made], extra: &[Made]| {
            let d = made("order", conf);
            have(&d.join("db"), &[notes, ("a-first", "1-1", &[])]);
            list(&d.join("db"), "os", os);
            list(&d.join("db"), "extra", extra);
            let found = waits(&d, "");
            let _ = std::fs::remove_dir_all(&d);
            found
        };
        let replaced = ["saga-git 1.0-1 -> 1.1-1, replaces notes"];
        assert_eq!(case("[os]\n[extra]\n", &[saga], &[notes]), replaced);
        assert_eq!(case("[os]\n[extra]\n", &[notes, saga], &[]), replaced, "what replaces it goes before it in one repository");
        assert_eq!(case("[os]\n[extra]\n", &[notes], &[saga]), [""; 0], "an earlier repository still has it");
        assert_eq!(case("[os]\nUsage = Sync Search Install\n[extra]\n", &[notes], &[saga]), replaced, "no updates come from os");
        assert_eq!(case("[os]\n[extra]\nUsage = Sync\n", &[], &[saga]), [""; 0], "none come from extra");
        let first: Made = ("saga-git", "1.0-1", &["REPLACES a-first"]);
        assert_eq!(case("[os]\n[extra]\n", &[first], &[saga]), ["saga-git 1-1 -> 1.0-1, replaces a-first"], "os's goes in");
    }

    /// Only the versions a package says it replaces, compared as pacman compares them.
    #[test]
    fn only_the_versions_it_names_are_replaced() {
        for (spec, waiting) in [
            ("notes<1.0", 0),
            ("notes<=1.0", 1),
            ("notes=1.0", 1),
            ("notes=1.0-2", 0),
            ("notes>=1:0", 0),
            ("notes<1.10", 1),
            ("notes>0.9", 1),
            ("notes2", 0),
        ] {
            let d = made("versions", "[os]\n");
            have(&d.join("db"), &[("notes", "1.0-1", &[])]);
            list(&d.join("db"), "os", &[("saga-git", "1.1-1", &[&format!("REPLACES {spec}")])]);
            assert_eq!(waits(&d, "").len(), waiting, "{spec}");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// What is in no repository is foreign, but only when every repository has a list that can be read: without one, all that
    /// came from there would be called foreign too, and the AUR asked about it (YGG-542).
    #[test]
    fn what_is_foreign_is_told_only_with_every_list() {
        let d = made("foreign", "[os]\n[extra]\n");
        let db = d.join("db");
        have(&db, &[("bash", "5-1", &[]), ("by-hand", "1-1", &[]), ("notes", "1.0-1", &[])]);
        assert_eq!(read(&d).foreign(), None, "no lists");
        list(&db, "os", &[("bash", "5-2", &[]), ("saga-git", "1.1-1", &["REPLACES notes"])]);
        assert_eq!(read(&d).foreign(), None, "extra has none");
        assert_eq!(waits(&d, "").len(), 1, "what is there is read");
        for broken in ["", "not a list"] {
            std::fs::write(db.join("sync/extra.db"), broken).unwrap();
            assert_eq!(read(&d).foreign(), None, "{broken:?}");
        }
        list(&db, "extra", &[]);
        assert_eq!(read(&d).foreign().unwrap(), ["by-hand", "notes"], "an empty repository is one");
        std::fs::write(d.join("pacman.conf"), "[options]\n[os]\n[extra]\n[never]\nUsage = Search Install\n").unwrap();
        assert_eq!(read(&d).foreign().unwrap(), ["by-hand", "notes"], "pacman never fetches a list of that one");
        std::fs::write(d.join("pacman.conf"), "[options]\n").unwrap();
        assert_eq!(read(&d).foreign(), None, "no repository");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A list's names and versions reach the pages, so one that holds more than theirs ever do is no update.
    #[test]
    fn a_package_that_replaces_has_a_plain_name() {
        let d = made("plain", "[os]\n");
        have(&d.join("db"), &[("notes", "1.0-1", &[])]);
        let text =
            "%NAME%\nevil$(reboot)\n\n%VERSION%\n1\n\n%REPLACES%\nnotes\n\n%NAME%\nevil\n\n%VERSION%\n1;reboot\n\n%REPLACES%\nnotes\n";
        std::fs::create_dir_all(d.join("db/made/x")).unwrap();
        std::fs::write(d.join("db/made/x/desc"), text).unwrap();
        let packed = Command::new("bsdtar").arg("-czf").arg(d.join("db/sync/os.db")).arg("-C").arg(d.join("db/made")).arg(".").status();
        assert!(packed.unwrap().success());
        assert_eq!(waits(&d, ""), [""; 0]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
