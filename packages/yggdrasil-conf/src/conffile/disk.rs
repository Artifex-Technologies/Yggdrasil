//! The disk's side of `conffile`: reading a settings file, and changing it while other programs may do the same. For the desktop's
//! systems only (a lock on a folder, permissions, links).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Error, ErrorKind, Read, Write};
use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a save waits for another program's: a save takes a few milliseconds, and the panel stands still meanwhile.
pub(super) const WAIT: Duration = Duration::from_millis(500);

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

pub(super) fn change_within(p: &Path, wait: Duration, edit: impl Fn(&[u8]) -> Vec<u8>) -> io::Result<()> {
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
