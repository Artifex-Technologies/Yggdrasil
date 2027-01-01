//! yggdrasil-spell: the spelling library from a terminal, and `watch`, the small user service that keeps every app's word list in step.
//!
//!   yggdrasil-spell check WORD...     the words no switched-on language knows, with suggestions (exit 1 if any)
//!   yggdrasil-spell text "TEXT"       the misspelled words of a text
//!   yggdrasil-spell languages         installed dictionaries, the switched-on ones marked
//!   yggdrasil-spell words             your word list and the apps each word came from
//!   yggdrasil-spell add WORD | remove WORD
//!   yggdrasil-spell sync              merge every app's list into yours and back (once)
//!   yggdrasil-spell watch             sync whenever an app's list, your list or the settings change (the user service)
//!   yggdrasil-spell electron on|off|status   autocorrect in Electron apps (VS Code, Obsidian): their --enable-wayland-ime flag

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use yggdrasil_spell::{apps, conf::SpellConf, dicts, words, words::WordList, Speller};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = &args[1.min(args.len())..];
    let code = match args.first().map(String::as_str) {
        Some("check") => check(rest),
        Some("text") => text(&rest.join(" ")),
        Some("languages") => languages(),
        Some("words") => list(),
        Some("add") | Some("remove") if !rest.is_empty() => change(args[0] == "add", rest),
        Some("sync") => sync(true),
        Some("watch") => watch(),
        Some("packs") => packs(),
        Some("build-pack") => build_pack(rest),
        Some("global") => global_cmd(rest),
        Some("electron") => electron_cmd(rest),
        _ => {
            eprintln!("usage: yggdrasil-spell check WORD... | text TEXT | languages | packs | words | add WORD | remove WORD | sync | watch | electron on|off|status");
            eprintln!(
                "       yggdrasil-spell global shared | pending | merge | approve WORD... | deny WORD...   (merge, approve, deny: root)"
            );
            eprintln!("       yggdrasil-spell build-pack OUT 'name' 'description' licence 'source' yes|no [--deny MISSPELLINGS] FILE...   (for packaging)");
            2
        }
    };
    std::process::exit(code);
}

/// The Electron apps' input-method flag (electron.rs); they read it when they start.
fn electron_cmd(rest: &[String]) -> i32 {
    use yggdrasil_spell::electron;
    match rest.first().map(String::as_str) {
        Some("status") | None => {
            println!("{}", if electron::is_on() { "on" } else { "off" });
            0
        }
        Some(w @ ("on" | "off")) => match electron::set(w == "on") {
            Ok(()) => {
                println!("{w}: restart VS Code, Obsidian and other Electron apps for it to take effect");
                0
            }
            Err(e) => {
                eprintln!("yggdrasil-spell: {e}");
                1
            }
        },
        _ => {
            eprintln!("usage: yggdrasil-spell electron on|off|status");
            2
        }
    }
}

/// The computer's shared list (global.rs). `merge`, `approve` and `deny` need root (the system unit runs merge; Settings runs approve
/// and deny through pkexec); `pending` needs to be an administrator (the wheel group reads pending.txt).
fn global_cmd(rest: &[String]) -> i32 {
    use yggdrasil_spell::global;
    let root = std::path::Path::new(global::DIR);
    let is_root = unsafe { libc::geteuid() } == 0;
    let need_root = || {
        eprintln!("yggdrasil-spell: this needs root (Settings asks for the password)");
        1
    };
    match rest.first().map(String::as_str) {
        Some("shared") => {
            yggdrasil_spell::words::global().iter().for_each(|w| println!("{w}"));
            0
        }
        Some("pending") => match global::pending(root) {
            Some(ws) => {
                ws.iter().for_each(|w| println!("{w}"));
                0
            }
            None => {
                eprintln!("yggdrasil-spell: the waiting words are for administrators only");
                1
            }
        },
        Some("merge") if is_root => match global::merge(root) {
            Ok(m) => {
                println!("{} shared, {} waiting", m.global.len(), m.pending.len());
                0
            }
            Err(e) => {
                eprintln!("yggdrasil-spell: {e}");
                1
            }
        },
        Some(c @ ("approve" | "deny")) if is_root && rest.len() > 1 => match global::choose(root, c == "approve", &rest[1..]) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("yggdrasil-spell: {e}");
                1
            }
        },
        Some("merge" | "approve" | "deny") => need_root(),
        _ => {
            eprintln!("usage: yggdrasil-spell global shared | pending | merge | approve WORD... | deny WORD...");
            2
        }
    }
}

fn packs() -> i32 {
    let on = SpellConf::load().active_packs();
    for p in yggdrasil_spell::packs::installed() {
        println!("{} {}\t{} words\t{}\t{}", if on.contains(&p.id) { "*" } else { " " }, p.id, p.count, p.name, p.licence);
    }
    0
}

/// Writes a word pack from cspell-style word files (see packs::import): the header, then the words.
fn build_pack(a: &[String]) -> i32 {
    if a.len() < 7 {
        eprintln!("usage: yggdrasil-spell build-pack OUT 'name' 'description' licence 'source' yes|no [--deny MISSPELLINGS] FILE...");
        return 2;
    }
    let mut files = &a[6..];
    let mut bad = std::collections::BTreeSet::new();
    if files.first().is_some_and(|f| f == "--deny") && files.len() >= 2 {
        match std::fs::read_to_string(&files[1]) {
            Ok(t) => bad = yggdrasil_spell::packs::misspellings(&t),
            Err(e) => {
                eprintln!("yggdrasil-spell: {}: {e}", files[1]);
                return 1;
            }
        }
        files = &files[2..];
    }
    let mut words = std::collections::BTreeSet::new();
    for f in files {
        match std::fs::read_to_string(f) {
            Ok(t) => words.extend(yggdrasil_spell::packs::import(&t)),
            Err(e) => {
                eprintln!("yggdrasil-spell: {f}: {e}");
                return 1;
            }
        }
    }
    let (words, dropped) = yggdrasil_spell::packs::without_misspellings(words, &bad);
    if !dropped.is_empty() {
        println!("left out as known misspellings: {}", dropped.join(" "));
    }
    let mut out = format!("# name: {}\n# description: {}\n# licence: {}\n# source: {}\n# default: {}\n", a[1], a[2], a[3], a[4], a[5]);
    for w in &words {
        out.push_str(w);
        out.push('\n');
    }
    if let Err(e) = std::fs::write(&a[0], out) {
        eprintln!("yggdrasil-spell: {}: {e}", a[0]);
        return 1;
    }
    println!("{}: {} words", a[0], words.len());
    0
}

fn speller() -> Speller {
    let s = Speller::load();
    for (code, why) in &s.missing {
        eprintln!("yggdrasil-spell: {} not loaded: {why}", dicts::name(code));
    }
    s
}

fn check(words: &[String]) -> i32 {
    let s = speller();
    let mut bad = 0;
    for w in words {
        if !s.check(w) {
            bad += 1;
            println!("{w}: {}", s.suggest(w).join(", "));
        }
    }
    i32::from(bad > 0)
}

fn text(t: &str) -> i32 {
    let s = speller();
    let bad = s.misspelled(t);
    for (at, w) in &bad {
        println!("{at}\t{w}\t{}", s.suggest(w).join(", "));
    }
    i32::from(!bad.is_empty())
}

fn languages() -> i32 {
    let active = SpellConf::load().active();
    for i in dicts::installed() {
        println!("{} {}\t{}", if active.contains(&i.code) { "*" } else { " " }, i.code, i.name());
    }
    0
}

fn list() -> i32 {
    for (w, from) in WordList::load().entries() {
        println!("{w}\t{}", from.join(", "));
    }
    0
}

fn change(add: bool, words: &[String]) -> i32 {
    for w in words {
        if add && !yggdrasil_spell::words::valid(w) {
            eprintln!("yggdrasil-spell: \"{w}\" is not kept as a word (spaces, a link, an address or a code)");
        }
    }
    let r = apps::edit_words(|l| {
        for w in words {
            if add {
                l.add(w, "")
            } else {
                l.remove(w)
            };
        }
    });
    match r {
        Ok((r, _, _)) => {
            for e in &r.errors {
                eprintln!("yggdrasil-spell: {e}");
            }
            i32::from(!r.errors.is_empty())
        }
        Err(e) => {
            eprintln!("yggdrasil-spell: {e}");
            1
        }
    }
}

fn sync(verbose: bool) -> i32 {
    let (r, words, lists) = match apps::sync_all() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("yggdrasil-spell: {e}");
            return 1;
        }
    };
    for (w, app) in &r.added {
        println!("from {app}: {w}");
    }
    if verbose {
        println!("{words} words; {lists} app lists, {} written", r.written.len());
    }
    for e in &r.errors {
        eprintln!("yggdrasil-spell: {e}");
    }
    i32::from(!r.errors.is_empty())
}

/// The folders to watch and the file names in them that matter.
fn targets() -> (Vec<PathBuf>, BTreeSet<String>) {
    let conf = SpellConf::load();
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let mut names: BTreeSet<String> = ["words.txt", "removed.txt", "spell.conf"].iter().map(|s| s.to_string()).collect();
    for b in apps::bridges(&conf.active()) {
        if let Some(d) = b.path.parent() {
            let _ = std::fs::create_dir_all(d);
            dirs.insert(d.to_path_buf());
        }
        names.insert(b.path.file_name().unwrap_or_default().to_string_lossy().to_string());
    }
    let data = yggdrasil_spell::words::dir();
    let _ = std::fs::create_dir_all(&data);
    dirs.insert(data);
    dirs.insert(yggdrasil_conf::dirs::config());
    (dirs.into_iter().collect(), names)
}

/// The program file and its inode now: an update replaces the file (a new inode), and a watcher still running the old program
/// would treat the new version's files with old rules (2026-11-03: the first word packs were taken for words added in the apps).
fn own_program() -> Option<(PathBuf, u64)> {
    use std::os::unix::fs::MetadataExt;
    let p = std::env::current_exe().ok()?;
    let p = PathBuf::from(p.to_string_lossy().trim_end_matches(" (deleted)").to_string());
    Some((p.clone(), std::fs::metadata(&p).ok()?.ino()))
}

/// The folders the lists are in, watched from now on, and what in them is not news.
struct Watch {
    fd: OwnedFd,
    /// The watch of the program file itself: replacing it changes the old file's link count.
    program: Option<i32>,
    names: BTreeSet<String>,
    /// The latest file that this process put in place (inotify's number for the two halves of a rename).
    own: u32,
}

impl Watch {
    fn start(program: Option<&Path>) -> std::io::Result<Watch> {
        let (dirs, names) = targets();
        // SAFETY: a plain call; the descriptor it returns is nobody else's
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: see above
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let add = |path: &Path, what: u32| {
            let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
            // SAFETY: a descriptor that is open and a string that ends with a zero
            Some(unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), what) }).filter(|wd| *wd >= 0)
        };
        for d in &dirs {
            add(d, libc::IN_CLOSE_WRITE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO);
        }
        let program = program.and_then(|p| add(p, libc::IN_ATTRIB | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF));
        Ok(Watch { fd, program, names, own: 0 })
    }

    /// Waits until one of the lists or the program file changes, or the hour is over (then newly installed apps are looked for). What
    /// was written since `start` counts, but not by this process. True: a list changed.
    fn wait(&mut self) -> bool {
        let end = Instant::now() + Duration::from_secs(3600);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // (a millisecond more: poll takes whole ones, and a part of one left would be a wait of none, over and over)
            // SAFETY: one pollfd, which outlives the call
            let ready = unsafe { libc::poll(&mut pfd, 1, left.as_millis() as i32 + 1) };
            if ready == 0 {
                return false;
            }
            let mut buf = [0u8; 8192];
            // SAFETY: reads no more than the buffer holds
            let n = if ready > 0 { unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } } else { 0 };
            let (mut list, mut program) = (false, false);
            let mut rest = &buf[..n.max(0) as usize];
            while let Some((head, more)) = rest.split_first_chunk::<16>() {
                let field = |i: usize| [head[i], head[i + 1], head[i + 2], head[i + 3]];
                let (wd, what, pair) = (i32::from_ne_bytes(field(0)), u32::from_ne_bytes(field(4)), u32::from_ne_bytes(field(8)));
                let (name, next) = more.split_at((u32::from_ne_bytes(field(12)) as usize).min(more.len()));
                let name = String::from_utf8_lossy(name);
                let name = name.trim_end_matches('\0');
                rest = next;
                if self.program == Some(wd) {
                    program = true;
                } else if what & libc::IN_MOVED_FROM != 0 {
                    if words::is_own_draft(name) {
                        self.own = pair;
                    }
                } else if what & libc::IN_Q_OVERFLOW != 0 {
                    list = true; // (more happened than is kept: one of the lists may be among it)
                } else if what & libc::IN_MOVED_TO == 0 || pair != self.own {
                    list |= self.names.contains(name);
                }
            }
            if list || program {
                return list;
            }
        }
    }
}

fn watch() -> i32 {
    use std::os::unix::fs::MetadataExt;
    let me = own_program();
    // updated: exit with a code that is not 0, so systemd (Restart=on-failure) starts the new program; checked before every sync
    let updated = || me.as_ref().is_some_and(|(path, ino)| std::fs::metadata(path).map(|m| m.ino()).ok() != Some(*ino));
    loop {
        // (before the lists are read: what an app writes from here on is seen)
        let mut watch = match Watch::start(me.as_ref().map(|(path, _)| path.as_path())) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("yggdrasil-spell: the word lists cannot be watched: {e}");
                return 1;
            }
        };
        if updated() {
            eprintln!("yggdrasil-spell: updated; starting again with the new version");
            return 75;
        }
        sync(false);
        if watch.wait() {
            // an app may write several files in a row; one sync after it is done
            std::thread::sleep(Duration::from_millis(1500));
        }
    }
}
