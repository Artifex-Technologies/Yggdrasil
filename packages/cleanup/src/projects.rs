//! Build folders: what a project's tools make from its files, and would make again. Only one that lies beside the file that says how
//! (Cargo.toml), and that is what the tool makes (cargo's `target` has a mark of cargo's in it).
//!
//! A folder that something is started from is none, however easily it is made again: a program built in a project may have a line in
//! the app menu, a link in `~/.local/bin` or a service ([`Starters`]), or may run now ([`InUse`]).

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use yggdrasil_trash::dir::{why, Dir, FileId};

use crate::way::way;
use crate::Places;

/// A build folder is offered when nothing in it changed for this long.
pub const BUILD_DAYS: i64 = 7;

/// What a tool makes in a project.
struct Tool {
    /// Its folder's name; none: any name, the mark tells.
    folder: &'static [&'static str],
    /// The files beside it that it is made from: one of each group.
    beside: &'static [&'static [&'static str]],
    /// What the tool puts into it: one of these is there.
    mark: &'static [&'static str],
    note: &'static str,
}

const TOOLS: [Tool; 5] = [
    Tool { folder: &["target"], beside: &[&["Cargo.toml"]], mark: &["CACHEDIR.TAG", ".rustc_info.json"], note: "Cargo builds it again" },
    Tool {
        folder: &["target"],
        beside: &[&["pom.xml"]],
        mark: &["maven-status", "maven-archiver", "classes"],
        note: "Maven builds it again",
    },
    // without a lock file nobody knows which versions were there; and an app that was only unpacked has none
    Tool {
        folder: &["node_modules"],
        beside: &[&["package.json"], &["package-lock.json", "npm-shrinkwrap.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb"]],
        mark: &[],
        note: "Its packages are downloaded again",
    },
    Tool {
        folder: &[".venv", "venv"],
        beside: &[&["pyproject.toml", "requirements.txt", "Pipfile", "setup.py"]],
        mark: &["pyvenv.cfg"],
        note: "Its Python packages are downloaded again",
    },
    Tool { folder: &[], beside: &[&["CMakeLists.txt"]], mark: &["CMakeCache.txt"], note: "CMake builds it again" },
];

/// What makes the folder `name` in `dir` again, when it is a build folder there; `names` are the names in `dir`.
pub(crate) fn build_folder(dir: &Dir, names: &HashSet<OsString>, name: &OsStr) -> Option<&'static str> {
    let there = |group: &&[&str]| group.iter().any(|n| names.contains(OsStr::new(n)));
    let mut inside = None;
    let tool = TOOLS.iter().find(|t| {
        let named = t.folder.is_empty() || t.folder.iter().any(|f| name == *f);
        // (a folder of any name is opened only in a project of that tool)
        named && t.beside.iter().all(there) && {
            let inside = inside.get_or_insert_with(|| dir.open(Path::new(name)).ok());
            let has = |m: &&str| inside.as_ref().is_some_and(|d| d.meta(OsStr::new(m)).is_ok());
            inside.is_some() && (t.mark.is_empty() || t.mark.iter().any(has))
        }
    })?;
    Some(tool.note)
}

/// How much of a file is read for what it starts. A longer one is a program, not a script.
const SCRIPT: u64 = 256 << 10;

/// What starts programs for this person: the app menu, sign-in, the desktop, the own programs' folders, services, and what a shell
/// reads first.
pub(crate) struct Starters {
    /// The files' texts, once as they are and once without backslashes (`My\ Projects`).
    texts: Vec<Vec<u8>>,
    /// Every folder on the way to something they name, and to what the links there lead to, whatever its path looks like.
    ways: HashSet<FileId>,
    /// One that could not be read, and why: what it starts is not known.
    pub unread: Option<(PathBuf, String)>,
}

impl Starters {
    pub fn look(at: &Places, remote: &[PathBuf]) -> Starters {
        let home = &at.home;
        let mut out = Starters { texts: Vec::new(), ways: HashSet::new(), unread: None };
        // each with how many folders deep: the menu and the services have folders in their folders, the desktop has anything
        let mut folders = vec![(home.join(".local/bin"), 1), (home.join("bin"), 1), (home.join("Desktop"), 0)];
        folders.extend(at.desktop.iter().map(|d| (d.clone(), 0)));
        for (config, data) in [(home.join(".config"), home.join(".local/share")), (at.config.clone(), at.data.clone())] {
            folders.extend([("autostart", 0), ("systemd/user", 2), ("yggdrasil", 2)].map(|(f, deep)| (config.join(f), deep)));
            folders.extend([("applications", 2), ("systemd/user", 2)].map(|(f, deep)| (data.join(f), deep)));
        }
        folders.sort();
        folders.dedup();
        for (f, deep) in &folders {
            out.folder(f, home, remote, *deep);
        }
        let shell = [".profile", ".bash_profile", ".bash_login", ".bashrc", ".bash_aliases", ".zshenv", ".zprofile", ".zshrc", ".xprofile"];
        for f in shell.iter().map(|n| home.join(n)).chain([at.config.join("fish/config.fish")]) {
            out.file(&f, home, remote);
        }
        out
    }

    fn folder(&mut self, dir: &Path, home: &Path, remote: &[PathBuf], deep: u32) {
        let list = match std::fs::read_dir(dir) {
            Ok(l) => l,
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => return,
            Err(e) => return self.shut(dir, &e),
        };
        for e in list {
            match e {
                Ok(e) if e.file_type().is_ok_and(|t| t.is_dir()) => {
                    if deep > 0 {
                        self.folder(&e.path(), home, remote, deep - 1);
                    }
                }
                Ok(e) => self.file(&e.path(), home, remote),
                Err(e) => return self.shut(dir, &e),
            }
        }
    }

    fn shut(&mut self, path: &Path, e: &std::io::Error) {
        self.unread.get_or_insert_with(|| (path.to_path_buf(), why(e)));
    }

    fn file(&mut self, path: &Path, home: &Path, remote: &[PathBuf]) {
        let Ok(link) = path.symlink_metadata() else { return };
        if link.is_symlink() {
            self.ways.extend(way(path, remote));
        }
        // (a link to a folder is on the way already, one that leads nowhere starts nothing)
        let Ok(is) = path.metadata() else { return };
        if !is.is_file() || is.size() > SCRIPT {
            return;
        }
        let mut text = Vec::new();
        if let Err(e) = std::fs::File::open(path).and_then(|f| f.take(SCRIPT).read_to_end(&mut text)) {
            return self.shut(path, &e);
        }
        if text.starts_with(b"\x7fELF") {
            return;
        }
        for word in text.split(|b| b.is_ascii_whitespace() || b"\"'=:;,()<>|&`".contains(b)) {
            if let Some(p) = whole(word, home) {
                self.ways.extend(way(&p, remote));
            }
        }
        let bare: Vec<u8> = text.iter().copied().filter(|b| *b != b'\\').collect();
        if bare.len() != text.len() {
            self.texts.push(bare);
        }
        self.texts.push(text);
    }

    /// Whether something is started from the folder `name` in the project `project` (its way from the home folder): it is on the way to
    /// something, or a text names it. A text that names the project, and the folder in another place, counts too:
    /// `cd ~/Projects/app && ./target/release/app`.
    pub fn start_from(&self, project: &Path, name: &OsStr, id: Option<FileId>) -> bool {
        let names = |t: &[u8], what: &OsStr| holds(t, what.as_bytes());
        id.is_none_or(|id| self.ways.contains(&id))
            || self.texts.iter().any(|t| names(t, name) && (project.as_os_str().is_empty() || names(t, project.as_os_str())))
    }
}

/// The path that a word of a script, a menu entry or a service means, when it begins like one.
fn whole(word: &[u8], home: &Path) -> Option<PathBuf> {
    let below = [&b"~/"[..], b"$HOME/", b"${HOME}/", b"%h/"].iter().find_map(|h| word.strip_prefix(*h));
    let path = |b: &[u8]| PathBuf::from(OsString::from_vec(b.to_vec()));
    match below {
        Some(rel) => Some(home.join(path(rel))),
        None => word.starts_with(b"/").then(|| path(word)),
    }
}

/// Whether `text` has `name` in it as a whole: not as a part of a longer name.
fn holds(text: &[u8], name: &[u8]) -> bool {
    let part = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || b"_-.".contains(b) || *b >= 0x80);
    let at = |i: usize| text[i..].starts_with(name) && !(i > 0 && part(text.get(i - 1))) && !part(text.get(i + name.len()));
    !name.is_empty() && memchr(text, name[0]).any(at)
}

fn memchr(text: &[u8], first: u8) -> impl Iterator<Item = usize> + '_ {
    text.iter().enumerate().filter(move |(_, b)| **b == first).map(|(i, _)| i)
}

/// The paths that this person's processes have to do with now: their programs, their folders, their words and the files they hold open.
pub(crate) struct InUse(Vec<PathBuf>);

impl InUse {
    pub fn look(proc: &Path) -> InUse {
        let mut out = Vec::new();
        // SAFETY: always succeeds
        let me = unsafe { libc::geteuid() };
        for e in std::fs::read_dir(proc).into_iter().flatten().flatten() {
            let dir = e.path();
            let pid = e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
            if !pid || !std::fs::metadata(&dir).is_ok_and(|m| m.uid() == me) {
                continue;
            }
            out.extend(["exe", "cwd"].iter().filter_map(|l| std::fs::read_link(dir.join(l)).ok()));
            let words = std::fs::read(dir.join("cmdline")).unwrap_or_default();
            // "--dir=/home/x" too
            let words = words.split(|b| *b == 0 || *b == b'=').filter(|w| w.starts_with(b"/"));
            out.extend(words.map(|w| PathBuf::from(OsString::from_vec(w.to_vec()))));
            let open = std::fs::read_dir(dir.join("fd")).into_iter().flatten().flatten();
            out.extend(open.filter_map(|f| std::fs::read_link(f.path()).ok()).filter(|p| p.is_absolute()));
        }
        out.retain(|p| p.components().count() > 2);
        out.sort();
        out.dedup();
        InUse(out)
    }

    /// Whether one of them is `path` or in it; `homes`: the home folder as it is named, and where it is.
    pub fn has(&self, homes: &[PathBuf], rel: &Path) -> bool {
        homes.iter().map(|h| h.join(rel)).any(|p| {
            // sorted: what is in a folder comes right behind it
            let at = self.0.partition_point(|u| *u < p);
            self.0.get(at).is_some_and(|u| u.starts_with(&p))
        })
    }
}
