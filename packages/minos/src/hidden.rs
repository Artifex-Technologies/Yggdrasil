//! Minos's own hidden files and folders: what is written beside another file, to take the place of that one or a free name once it is
//! whole.
//!
//! Each has a name that no other run of Minos gives, so none writes to, deletes or puts in place what is another's. The name says
//! whose it is as well: `.minos-tmp-COMPUTER-START-ROOM-PROCESS-SINCE-NUMBER`. By that alone is what a killed Minos left told from
//! what is still being written ([`clean`]). A lock would be no help: on a network folder and most folders that a program keeps (FUSE)
//! another computer does not see it, and thousands of these files can wait for one flush, more than may be held open.

use std::ffi::OsStr;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::fileops;

const HIDDEN: &str = ".minos-tmp-";

/// The run of Minos that a hidden file is of.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Maker {
    /// The installed system, by its machine id.
    computer: u64,
    /// The time it was started, by the boot id.
    boot: u64,
    /// The user and the processes that this one can see (its PID namespace): in a container the numbers are others.
    room: u64,
    pid: u64,
    /// When the process began, in the kernel's ticks: its number is given again after it.
    since: u64,
}

/// A short number for a text (FNV-1a): the machine id is not to be told to whoever gets the drive.
fn digest(text: &str) -> u64 {
    text.trim().bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// When the process `pid` began; None when there is none.
fn since(pid: u64) -> io::Result<Option<u64>> {
    let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => return Ok(None),
        r => r?,
    };
    // the program's name in front, in brackets, can have spaces in it
    let field = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(19)?.parse().ok());
    field.map(Some).ok_or_else(|| io::Error::other("what the kernel says of a process cannot be read"))
}

impl Maker {
    /// This run.
    fn me() -> io::Result<&'static Self> {
        static ME: OnceLock<Maker> = OnceLock::new();
        if let Some(me) = ME.get() {
            return Ok(me);
        }
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        // a system without an id: only what was left since it was started is known to be its own
        let computer = std::fs::read_to_string("/etc/machine-id").ok().filter(|id| !id.trim().is_empty()).unwrap_or_else(|| boot.clone());
        let pid = u64::from(std::process::id());
        // SAFETY: always succeeds
        let user = unsafe { libc::geteuid() };
        let me = Maker {
            computer: digest(&computer),
            boot: digest(&boot),
            room: digest(&format!("{user} {}", std::fs::metadata("/proc/self/ns/pid")?.ino())),
            pid,
            since: since(pid)?.ok_or(io::ErrorKind::NotFound)?,
        };
        Ok(ME.get_or_init(|| me))
    }

    fn name(&self, n: u64) -> String {
        let Maker { computer, boot, room, pid, since } = self;
        format!("{HIDDEN}{computer:x}-{boot:x}-{room:x}-{pid:x}-{since:x}-{n:x}")
    }

    /// Whose file has this name (the ending of its kind may follow); None when it is none of these.
    fn of(name: &str) -> Option<Self> {
        let name = name.split_at_checked(1)?.1.split('.').next()?;
        let mut parts = name.strip_prefix(&HIDDEN[1..])?.split('-').map(|p| u64::from_str_radix(p, 16).ok());
        let mut next = || parts.next().flatten();
        let maker = Maker { computer: next()?, boot: next()?, room: next()?, pid: next()?, since: next()? };
        (maker.name(next()?)[1..] == *name).then_some(maker)
    }

    /// Whether this run is surely over. Of another computer, which may be at work in the same network folder, and of a process that
    /// `me` cannot see, nothing is known: what they left goes when they come here again, or this computer was started again.
    fn over(&self, me: &Self) -> bool {
        let ended = || matches!(since(self.pid), Ok(began) if began != Some(self.since));
        self.computer == me.computer && (self.boot != me.boot || (self.room == me.room && ended()))
    }
}

/// A name in `dir` for a hidden file of this run, ending in `.ext` when there is one.
pub(crate) fn path(dir: &Path, ext: Option<&OsStr>) -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = std::ffi::OsString::from(Maker::me()?.name(NEXT.fetch_add(1, Ordering::Relaxed)));
    if let Some(ext) = ext {
        name.push(".");
        name.push(ext);
    }
    Ok(dir.join(name))
}

/// Whether `p` is a hidden file of this run or in a hidden folder of it: nobody else comes there.
pub(crate) fn mine(p: &Path) -> bool {
    let of = |name: &OsStr| Maker::of(name.to_str()?);
    p.iter().filter_map(of).any(|maker| Maker::me().is_ok_and(|me| maker == *me))
}

/// Deletes what runs of Minos left hidden in `dir` which are over: they were killed, or the drive was pulled out.
pub(crate) fn clean(dir: &Path) {
    let (Ok(me), Ok(entries)) = (Maker::me(), std::fs::read_dir(dir)) else { return };
    for e in entries.flatten() {
        if e.file_name().to_str().and_then(Maker::of).is_some_and(|maker| maker.over(me)) {
            let _ = fileops::remove_tree(&e.path());
        }
    }
}

/// Writes `text` to `path`, whose folder is made if it is not there: the old file stays until the new one is whole, and of two windows
/// that write at once the last has it.
pub(crate) fn write_whole(path: &Path, text: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(dir)?;
    clean(dir);
    let new = self::path(dir, None)?;
    std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, path)).inspect_err(|_| drop(std::fs::remove_file(&new)))
}

/// A new file that another program writes for Minos: it has a hidden name until it is whole. Dropped before that it is deleted, and
/// nothing else is.
pub struct Draft(PathBuf);

impl Draft {
    /// One beside the first of `names` that is free now, with the ending of that, which programs go by. The program is to make it. A
    /// name that the drive cannot have is an error here, and not when all the work is done.
    pub fn new(names: impl Iterator<Item = PathBuf>) -> io::Result<Self> {
        let name = fileops::free_now(names)?;
        let dir = name.parent().unwrap_or(Path::new("/"));
        clean(dir);
        path(dir, name.extension()).map(Self)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// What a program said of it, for a person: nobody knows it by its hidden name.
    pub fn unnamed(&self, said: String) -> String {
        said.replace(&*self.0.to_string_lossy(), "the new file")
    }

    /// It is whole, and gets the first of `names` that is free: which one.
    pub fn place(self, names: impl Iterator<Item = PathBuf>) -> io::Result<PathBuf> {
        fileops::move_to_first_free(&self.0, names)
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A hidden file in `dir` that a Minos left before this computer was started again.
    pub(crate) fn left_behind(dir: &Path) {
        std::fs::write(dir.join(Maker { boot: 1, ..Maker::me().unwrap().clone() }.name(0)), "half").unwrap();
    }

    /// Two windows that are closed together: both wrote to one name, so one put the other's half file in place, or found none.
    #[test]
    fn what_several_write_at_once_is_whole() {
        let d = std::env::temp_dir().join(format!("minos-whole-{}", std::process::id()));
        let file = d.join("made/state.json");
        write_whole(&file, b"").unwrap();
        left_behind(&d.join("made"));
        std::thread::scope(|s| {
            for n in 0..8 {
                let (file, text) = (&file, vec![b'a' + n; 200_000]);
                s.spawn(move || {
                    for _ in 0..40 {
                        write_whole(file, &text).unwrap();
                        let now = std::fs::read(file).unwrap();
                        assert!(now.len() == text.len() && now.iter().all(|b| *b == now[0]), "a half one, or of two");
                    }
                });
            }
        });
        assert_eq!(std::fs::read_dir(d.join("made")).unwrap().count(), 1, "nothing is left beside it");
        // where it cannot go
        std::fs::create_dir_all(d.join("folder/in it")).unwrap();
        assert!(write_whole(&d.join("folder"), b"x").is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_hidden_file_goes_once_the_run_that_made_it_is_surely_over() {
        let me = Maker::me().unwrap();
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = u64::from(child.id());
        let other = Maker { pid, since: since(pid).unwrap().unwrap(), ..me.clone() };
        assert!(!other.over(me) && !me.over(me), "both run");
        // the number of one that is over was given again
        assert!(Maker { since: other.since - 1, ..other.clone() }.over(me));
        for (what, maker, over) in [
            ("before this computer was started again", Maker { boot: 1, ..other.clone() }, true),
            ("another computer", Maker { computer: 1, ..other.clone() }, false),
            ("another computer, some other day", Maker { computer: 1, boot: 1, ..other.clone() }, false),
            ("a container, or another user", Maker { room: 1, pid: 1, ..other.clone() }, false),
        ] {
            assert_eq!(maker.over(me), over, "{what}");
        }

        let d = std::env::temp_dir().join(format!("minos-hidden-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mine = path(&d, None).unwrap();
        let theirs = [other.name(0), format!("{}.zip", other.name(0x1f)), format!("{}.7z.tmp", other.name(2))].map(|n| d.join(n));
        let no = [".minos-tmp-", ".minos-tmp-notes.txt", ".a.txt.minos-tmp", "a.txt"].map(|n| d.join(n));
        let odd = [format!("{}-1", other.name(3)), format!("{}+1", &other.name(4)[..12]), other.name(5)[1..].into()].map(|n| d.join(n));
        for p in [&mine].into_iter().chain(&theirs).chain(&no).chain(&odd) {
            std::fs::write(p, "x").unwrap();
        }
        // what was unpacked, or restored onto another drive: one of this run, one at work on another computer in the same folder
        let folders = [other.clone(), Maker { computer: 1, ..other.clone() }].map(|m| d.join(m.name(6)));
        folders.iter().for_each(|f| std::fs::create_dir_all(f.join("deep/er")).unwrap());
        // a link is only a link
        std::os::unix::fs::symlink(&folders[1], d.join(other.name(7))).unwrap();
        let there = || std::fs::read_dir(&d).unwrap().count();
        clean(&d);
        assert_eq!(there(), 14, "nothing of a run that goes on");
        child.kill().unwrap();
        child.wait().unwrap();
        clean(&d);
        assert_eq!(there(), 9);
        assert!(!theirs.iter().any(|p| p.exists()));
        assert_eq!(folders.map(|f| f.join("deep/er").exists()), [false, true]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_draft_takes_a_free_name_or_goes() {
        let d = std::env::temp_dir().join(format!("minos-draft-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.zip"), "theirs").unwrap();
        let names = || fileops::candidates(&d, "a.zip");
        let (one, two) = (Draft::new(names()).unwrap(), Draft::new(names()).unwrap());
        assert!(one.path() != two.path() && one.path().parent() == Some(&d) && one.path().extension() == Some(OsStr::new("zip")));
        std::fs::write(one.path(), "one").unwrap();
        std::fs::write(two.path(), "two").unwrap();
        assert_eq!(one.unnamed(format!("{}: No space left", one.path().display())), "the new file: No space left");
        assert_eq!(one.place(names()).unwrap(), d.join("a (2).zip"));
        drop(two);
        // it was heard of when a big archive had been made for nothing
        let long = format!("{}.zip", "n".repeat(252));
        assert_eq!(Draft::new(fileops::candidates(&d, &long)).err().map(|e| e.kind()), Some(io::ErrorKind::InvalidFilename));
        let mut there: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
        there.sort();
        assert_eq!(there, ["one", "theirs"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
