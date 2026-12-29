//! How the desktop's settings files in ~/.config/yggdrasil are changed (panel.conf, idle.conf, wallpapers.conf, the dock's list and
//! the others). Several programs write them, also programs of two versions while an update is under way, so a save is a change to the file as it is now and never the
//! whole file as one program knows it: a line that program does not know stays as it is.
//!
//! - The programs take turns: a save holds a lock (flock) on the settings folder itself, so no lock file is left lying about.
//!   One that hangs with the lock holds up the others for `WAIT`; then they go on without it.
//! - Whoever goes on without the lock, an editor or an older Yggdrasil may still write in between. So the file is looked at once
//!   more just before it is replaced, and the change is made again on what is there then.
//! - The new file is written beside the old one and renamed over it: whoever reads finds the old one or the new one, never half
//!   of one, and a full disk or a power cut leaves the old one.
//! - A link (a dotfiles manager's) stays a link, and the file it leads to is changed.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Error, ErrorKind, Read, Write};
use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a save waits for another program's: a save takes a few milliseconds, and the panel stands still meanwhile.
const WAIT: Duration = Duration::from_millis(500);

/// The file's text, empty when there is none. What is not UTF-8 costs the line it is on, not all the others.
pub fn text(p: &Path) -> String {
    bytes(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

/// What an ordinary file holds. Anything else in its place is an error: a pipe would keep the reader waiting, the lock screen too.
fn bytes(p: &Path) -> io::Result<Vec<u8>> {
    let mut f = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(p)?;
    if !f.metadata()?.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not an ordinary file"));
    }
    let mut b = vec![];
    f.read_to_end(&mut b)?;
    Ok(b)
}

/// Changes the file: `edit` makes the new content from the one there is (empty when there is no file). It may be called more than
/// once. Nothing is written when it changes nothing.
pub fn change(p: &Path, edit: impl Fn(&[u8]) -> Vec<u8>) -> io::Result<()> {
    change_within(p, WAIT, edit)
}

fn change_within(p: &Path, wait: Duration, edit: impl Fn(&[u8]) -> Vec<u8>) -> io::Result<()> {
    let dir = p.parent().ok_or(ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let _lock = lock(dir, wait);
    let file = led_to(p)?;
    // each further round means that somebody else wrote the file: 100 in a row are not people saving settings
    for _ in 0..100 {
        let old = read(&file)?;
        let new = edit(old.as_deref().unwrap_or_default());
        if new == old.as_deref().unwrap_or_default() {
            return Ok(());
        }
        if replace(&file, &old, &new)? {
            if file != p {
                // the programs that follow the file watch the folder the link is in: the link is made anew for them to see
                let _ = fs::read_link(p).and_then(|to| beside(p, |tmp| symlink(&to, tmp).and_then(|()| fs::rename(tmp, p))));
            }
            return Ok(());
        }
    }
    Err(Error::new(ErrorKind::ResourceBusy, "another program keeps writing the file"))
}

/// The lock on `dir`, held until it is dropped; None when it was not free within `wait`, or the file system has no locks.
pub fn lock(dir: &Path, wait: Duration) -> Option<File> {
    let f = File::open(dir).ok()?;
    let until = Instant::now() + wait;
    loop {
        match f.try_lock() {
            Ok(()) => return Some(f),
            Err(TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(2)),
            Err(_) => return None,
        }
    }
}

/// Where `p` leads: itself, or the end of the links it is the start of (also when there is no file there yet).
fn led_to(p: &Path) -> io::Result<PathBuf> {
    let mut p = p.to_path_buf();
    for _ in 0..40 {
        match fs::read_link(&p) {
            Ok(to) => p = p.parent().unwrap_or(Path::new("/")).join(to),
            Err(_) => return Ok(p),
        }
    }
    Err(Error::from_raw_os_error(libc::ELOOP))
}

/// The file's content; None when there is no file. A file that is there and cannot be read is an error: written anew, what it
/// holds would be lost.
pub(crate) fn read(file: &Path) -> io::Result<Option<Vec<u8>>> {
    match bytes(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        r => r.map(Some),
    }
}

/// Puts `new` in the place of `file`, with its permissions; false, and nothing done, when the file does not hold `old` any more.
fn replace(file: &Path, old: &Option<Vec<u8>>, new: &[u8]) -> io::Result<bool> {
    let mode = fs::metadata(file).ok().map(|m| m.permissions());
    beside(file, |tmp| {
        let mut f = OpenOptions::new().write(true).create_new(true).mode(mode.as_ref().map_or(0o666, |m| m.mode())).open(tmp)?;
        if let Some(m) = mode {
            f.set_permissions(m)?; // what the umask took away
        }
        f.write_all(new)?;
        f.sync_all()?;
        let same = read(file)? == *old;
        if same {
            fs::rename(tmp, file)?;
        }
        Ok(same)
    })
}

/// Lets `make` use a name in `p`'s folder that is this thread's own; what is left there afterwards is removed.
fn beside<T>(p: &Path, make: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let name = p.file_name().ok_or(ErrorKind::InvalidInput)?.to_string_lossy();
    // SAFETY: takes nothing and cannot fail
    let tmp = p.with_file_name(format!(".{name}.{}.tmp", unsafe { libc::gettid() }));
    let _ = fs::remove_file(&tmp); // from a program that was killed here and had the same number
    let r = make(&tmp);
    let _ = fs::remove_file(&tmp);
    r
}

/// The file's lines with their line ends.
pub(crate) fn lines(b: &[u8]) -> impl Iterator<Item = &[u8]> {
    b.split_inclusive(|c| *c == b'\n')
}

/// How the file's lines end: as Windows ends them when one does.
pub(crate) fn end_of(b: &[u8]) -> &'static str {
    if b.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// Adds a line, on a line of its own also when the last one has no end.
pub(crate) fn add(b: &mut Vec<u8>, line: &str, end: &str) {
    if !b.is_empty() && !b.ends_with(b"\n") {
        b.extend(end.as_bytes());
    }
    b.extend(line.as_bytes());
    b.extend(end.as_bytes());
}

/// A setting as its line has it: the key and the value.
pub type Setting = (&'static str, String);

/// `old` with these keys set (`key = value` lines): each on the line it was on, at the end when it had none. A key that was there
/// more than once is there once then, so that every reader finds the new value. All other lines stay as they are. `now` gives the
/// present name of a key an older version named otherwise. A new file starts with the remark `head`.
pub fn set(old: &[u8], head: &str, keys: &[Setting], now: fn(&str) -> &str) -> Vec<u8> {
    let keys = keys.iter().map(|k| ((k.0.to_string(), String::new()), Some(k))).collect();
    edit(old, head, keys, |k, _| (now(k).to_string(), String::new()))
}

/// `old` with what a program changed: `was` are its settings as it read them, `now` as they are to be. Only what differs between
/// the two is written, so a line it does not know, a remark and what another program changed meanwhile stay. A key that may have
/// several lines (a list of folders) has `entry` say which entry a value is, "" for all other keys; a new entry comes after the others.
pub fn merge(old: &[u8], head: &str, was: &[Setting], now: &[Setting], entry: fn(&str, &str) -> String) -> Vec<u8> {
    let name = |k: &str, v: &str| (k.to_string(), entry(k, v));
    let changed = now.iter().filter(|s| !was.contains(s)).map(|s| (name(s.0, &s.1), Some(s)));
    let kept: Vec<Name> = now.iter().map(|s| name(s.0, &s.1)).collect();
    let gone = was.iter().map(|s| name(s.0, &s.1)).filter(|n| !kept.contains(n)).map(|n| (n, None));
    edit(old, head, changed.chain(gone).collect(), name)
}

/// What a line is known by: its key, and which entry it is when the key has several.
type Name = (String, String);

/// Writes the lines that `changes` names: with a setting the line is that, without one it goes.
fn edit(old: &[u8], head: &str, mut changes: Vec<(Name, Option<&Setting>)>, name: impl Fn(&str, &str) -> Name) -> Vec<u8> {
    if changes.iter().all(|(_, new)| new.is_none()) && old.is_empty() || changes.is_empty() {
        return old.to_vec();
    }
    let named = |line: &[u8]| {
        let line = String::from_utf8_lossy(line);
        let (k, v) = line.trim().split_once('=').filter(|(k, _)| !k.starts_with('#'))?;
        Some(name(k.trim(), v.trim()))
    };
    let (mut out, end): (Vec<Vec<u8>>, _) = (vec![], end_of(old));
    let ended = |text: &str| [text, end].concat().into_bytes();
    if old.is_empty() {
        out.push(ended(head));
    }
    // (true: written, and another line of that name goes)
    let mut done = vec![false; changes.len()];
    for line in lines(old) {
        match named(line).and_then(|n| changes.iter().position(|(c, _)| *c == n)) {
            Some(i) => {
                if let Some((k, v)) = changes[i].1.filter(|_| !std::mem::replace(&mut done[i], true)) {
                    out.push(ended(&format!("{k} = {v}")));
                }
            }
            None => out.push(line.to_vec()),
        }
    }
    for (i, (n, new)) in changes.drain(..).enumerate() {
        let Some((k, v)) = new.filter(|_| !done[i]) else { continue };
        if let Some(last) = out.last_mut().filter(|l| !l.ends_with(b"\n")) {
            last.extend(end.as_bytes());
        }
        let beside = out.iter().rposition(|l| !n.1.is_empty() && named(l).is_some_and(|(key, _)| key == n.0));
        out.insert(beside.map_or(out.len(), |at| at + 1), ended(&format!("{k} = {v}")));
    }
    out.concat()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::fs::MetadataExt;

    /// A folder of its own for each test, gone with it.
    pub(crate) struct Folder(pub PathBuf);
    impl Folder {
        pub fn new(name: &str) -> Folder {
            let d = std::env::temp_dir().join(format!("ygg-conffile-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Folder(d)
        }
        /// A file in it with this in it.
        pub fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, text).unwrap();
            p
        }
        pub fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn put(k: &'static str, v: &str) -> impl Fn(&[u8]) -> Vec<u8> {
        let v = v.to_string();
        move |old| set(old, "# head", &[(k, v.clone())], |k| k)
    }

    #[test]
    fn a_key_is_set_where_it_stands_and_every_other_byte_stays() {
        for (old, new) in [
            ("", "# head\na = 2\n"),
            ("# mine\n\n  a=1 # x\nb = 7\n", "# mine\n\na = 2\nb = 7\n"),
            ("b = 7", "b = 7\na = 2\n"),
            ("a = 1", "a = 2\n"),
            ("b = 7\r\na = 1\r\n", "b = 7\r\na = 2\r\n"),
            ("a = 1\r\nb = 7", "a = 2\r\nb = 7"),
            ("b = 7\r\nc", "b = 7\r\nc\r\na = 2\r\n"),
            ("a = 1\nb = 7\na = 3\n", "a = 2\nb = 7\n"),
            ("#a = 1\n# a = 1\naa = 1\nno key\n= a\n", "#a = 1\n# a = 1\naa = 1\nno key\n= a\na = 2\n"),
        ] {
            assert_eq!(String::from_utf8(put("a", "2")(old.as_bytes())).unwrap(), new, "{old:?}");
        }
        assert_eq!(put("a", "2")(b"# caf\xe9\nb = \xff\xfe\na = 1\n"), b"# caf\xe9\nb = \xff\xfe\na = 2\n", "not UTF-8");
    }

    /// Eight programs change a file as fast as they can, each its own key and one they share: every change is in it at the end,
    /// and whoever reads meanwhile finds a whole file each time. (To the lock, a thread that opens the folder is a program.)
    #[test]
    fn programs_that_save_at_the_same_moment_lose_nothing() {
        const EACH: u32 = 50;
        const KEYS: [&str; 8] = ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7"];
        let d = Folder::new("together");
        let p = d.file("a.conf", "all = 0\nlast = line\n");
        let number = |b: &[u8], key: &str| -> u32 {
            let t = String::from_utf8_lossy(b);
            t.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(" = ")?.parse().ok()).unwrap_or(0)
        };
        std::thread::scope(|s| {
            let saving: Vec<_> = KEYS
                .iter()
                .map(|k| {
                    let p = &p;
                    s.spawn(move || {
                        for _ in 0..EACH {
                            // as long as it takes: on a busy machine seven others may well need longer than a save waits
                            change_within(p, Duration::from_secs(600), |old| {
                                let more = |key: &'static str| (key, (number(old, key) + 1).to_string());
                                set(old, "", &[more("all"), more(k)], |k| k)
                            })
                            .unwrap();
                        }
                    })
                })
                .collect();
            let mut seen = 0;
            while saving.iter().any(|t| !t.is_finished()) {
                let now = fs::read(&p).unwrap();
                assert!(String::from_utf8_lossy(&now).contains("last = line\n"), "half a file");
                assert!(number(&now, "all") >= seen, "a change was taken back");
                seen = number(&now, "all");
            }
        });
        let end = fs::read(&p).unwrap();
        assert!(KEYS.iter().all(|k| number(&end, k) == EACH), "{}", text(&p));
        assert_eq!(number(&end, "all"), EACH * KEYS.len() as u32);
        assert_eq!(d.names(), ["a.conf"], "nothing left lying about");
    }

    #[test]
    fn a_program_that_hangs_with_the_lock_does_not_hold_up_the_others_for_good() {
        let d = Folder::new("hangs");
        let p = d.file("a.conf", "a = 1\n");
        let hangs = lock(&d.0, WAIT).expect("the lock is free");
        assert!(File::open(&d.0).unwrap().try_lock().is_err(), "taken");
        let (tx, rx) = std::sync::mpsc::channel();
        let p2 = p.clone();
        std::thread::spawn(move || tx.send(change(&p2, put("a", "2")).is_ok()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(60)), Ok(true), "still waiting");
        assert_eq!(text(&p), "a = 2\n");
        drop(hangs);
        assert!(lock(&d.0, Duration::ZERO).is_some(), "free again");
    }

    /// An editor, an older Yggdrasil, a program that did not get the lock in time: whatever is written between the reading and
    /// the renaming is changed too, not written over.
    #[test]
    fn what_is_written_in_between_without_the_lock_stays() {
        let d = Folder::new("between");
        let p = d.file("a.conf", "a = 1\nb = 1\n");
        let rounds = Cell::new(0);
        change(&p, |old| {
            if rounds.replace(rounds.get() + 1) == 0 {
                fs::write(&p, "a = 1\nb = 2\n# new\n").unwrap();
            }
            put("a", "2")(old)
        })
        .unwrap();
        assert_eq!((text(&p).as_str(), rounds.get()), ("a = 2\nb = 2\n# new\n", 2));
        // one that never stops writing: an error, not a wait without end
        let e = change(&p, |old| {
            rounds.set(rounds.get() + 1);
            fs::write(&p, format!("n = {}\n", rounds.get())).unwrap();
            put("a", "3")(old)
        });
        assert_eq!(e.unwrap_err().kind(), ErrorKind::ResourceBusy);
        assert_eq!((text(&p), d.names()), (format!("n = {}\n", rounds.get()), vec!["a.conf".to_string()]));
    }

    #[test]
    fn a_link_stays_a_link_and_what_it_leads_to_is_changed() {
        let (d, dots) = (Folder::new("link"), Folder::new("dots"));
        let real = dots.file("real.conf", "a = 1\n");
        symlink("real.conf", dots.0.join("again.conf")).unwrap();
        let p = d.0.join("a.conf");
        symlink(dots.0.join("again.conf"), &p).unwrap();
        let before = fs::symlink_metadata(&p).unwrap().ino();
        change(&p, put("a", "2")).unwrap();
        assert_eq!(fs::read_link(&p).unwrap(), dots.0.join("again.conf"));
        assert_eq!((text(&real).as_str(), fs::symlink_metadata(&real).unwrap().is_file()), ("a = 2\n", true));
        assert_ne!(fs::symlink_metadata(&p).unwrap().ino(), before, "made anew: the panel watches this folder, not the other");
        assert_eq!((d.names(), dots.names()), (vec!["a.conf".to_string()], vec!["again.conf".to_string(), "real.conf".to_string()]));
        // it leads to nothing yet: the file is made there
        fs::remove_file(&real).unwrap();
        change(&p, put("a", "3")).unwrap();
        assert_eq!(text(&real), "# head\na = 3\n");
        // to nowhere at all: an error, and the link is left
        let round = d.0.join("round.conf");
        symlink("round.conf", &round).unwrap();
        assert_eq!(change(&round, put("a", "4")).unwrap_err().raw_os_error(), Some(libc::ELOOP));
        assert!(fs::read_link(&round).is_ok());
    }

    #[test]
    fn a_file_keeps_its_permissions_and_is_not_written_for_nothing() {
        let d = Folder::new("mode");
        let p = d.file("a.conf", "a = 1\n");
        for mode in [0o600, 0o666, 0o444] {
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
            change(&p, put("a", &mode.to_string())).unwrap();
            assert_eq!(fs::metadata(&p).unwrap().mode() & 0o7777, mode);
        }
        let before = fs::metadata(&p).unwrap().ino();
        change(&p, |old| old.to_vec()).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().ino(), before);
        // a file that cannot be read (root can read it all the same): an error, never a new file with one line in it
        fs::set_permissions(&p, fs::Permissions::from_mode(0o200)).unwrap();
        if fs::read(&p).is_err() {
            assert_eq!(change(&p, put("a", "1")).unwrap_err().kind(), ErrorKind::PermissionDenied);
            fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(text(&p), "a = 292\n");
        }
        // the settings folder of a new account is made
        change(&d.0.join("new/yggdrasil/a.conf"), put("a", "1")).unwrap();
        assert_eq!(text(&d.0.join("new/yggdrasil/a.conf")), "# head\na = 1\n");
    }

    /// A pipe or a folder in the file's place: nobody waits for it, a save says so and leaves it.
    #[test]
    fn only_an_ordinary_file_is_read_or_changed() {
        let d = Folder::new("pipe");
        let p = d.0.join("a.conf");
        let name = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
        // SAFETY: a path that ends in a NUL
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let p2 = p.clone();
        std::thread::spawn(move || tx.send((text(&p2), change(&p2, put("a", "1")).map_err(|e| e.kind()))));
        let got = rx.recv_timeout(Duration::from_secs(20)).expect("waiting for the pipe");
        assert_eq!(got, (String::new(), Err(ErrorKind::InvalidInput)));
        assert!(std::os::unix::fs::FileTypeExt::is_fifo(&fs::symlink_metadata(&p).unwrap().file_type()));
        assert_eq!(change(&d.0, put("a", "1")).unwrap_err().kind(), ErrorKind::InvalidInput);
        assert_eq!(d.names(), ["a.conf"]);
    }

    /// The disk is full, or the program is killed in the middle of writing: the old file is there, whole. (A program of its own
    /// that may write 1 KiB to a file; past that the kernel gives an error, or kills it when it does not take the signal.)
    #[test]
    fn a_write_that_is_cut_off_leaves_the_old_file() {
        const CHILD: &str = "YGG_CONFFILE_CUT_OFF";
        let long = |_: &[u8]| "a = 2\n".repeat(20_000).into_bytes();
        if let Some(p) = std::env::var_os(CHILD) {
            let e = change(Path::new(&p), long).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::FileTooLarge);
            return;
        }
        let d = Folder::new("cut");
        let p = d.file("a.conf", "a = 1\n");
        let run = |trap: &str| {
            std::process::Command::new("sh")
                .args([
                    "-c",
                    &format!(
                        "ulimit -c 0; ulimit -f 2; {trap} exec \"$0\" --exact conffile::tests::a_write_that_is_cut_off_leaves_the_old_file"
                    ),
                ])
                .arg(std::env::current_exe().unwrap())
                .env(CHILD, &p)
                .output()
                .unwrap()
        };
        let full = run("trap '' XFSZ;");
        assert!(full.status.success(), "{full:?}");
        assert_eq!((text(&p).as_str(), d.names()), ("a = 1\n", vec!["a.conf".to_string()]), "an error, and nothing left behind");
        let killed = run("");
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&killed.status), Some(libc::SIGXFSZ), "{killed:?}");
        assert_eq!(text(&p), "a = 1\n");
    }
}
