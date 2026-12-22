//! A folder held open, and what is in it measured or removed for good.
//!
//! Every step starts from the handle of the folder it happens in, never from a path looked at before: `openat2` opens what is
//! below it and refuses a link and a mount point anywhere on the way (`RESOLVE_NO_SYMLINKS`, `RESOLVE_NO_XDEV`), and `unlinkat`
//! removes a name from the folder that is held. So a folder swapped for a link, or a drive mounted meanwhile, leads nowhere.

use std::collections::HashMap;
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

/// Folders nested deeper than this are left alone: every level holds a handle and a part of the stack.
const DEPTH: usize = 400;

/// How many entries that could not be removed are named; the rest are counted.
const NAMED: usize = 50;

/// A real folder, held open (`O_PATH`: no permission on it is needed for that).
#[derive(Debug)]
pub struct Dir(OwnedFd);

/// What an entry of a folder is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub folder: bool,
    /// A plain file (not a link, a socket or a device).
    pub file: bool,
    /// The room it takes on the disk (its blocks, not its length).
    pub bytes: u64,
    links: u64,
    id: (u64, u64),
    /// When it last changed here, in seconds: its contents, or its name, place or rights (the later of mtime and ctime; a
    /// download can carry its server's old mtime, never an old ctime).
    pub changed: i64,
    pub(crate) modified: i64,
}

/// One name in a folder, for the calls below: never a path, and never the folder itself or the one above it.
fn c(name: &OsStr) -> io::Result<CString> {
    let b = name.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a name in a folder"));
    }
    text(name)
}

fn text(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name with a NUL in it"))
}

fn done(r: libc::c_int) -> io::Result<()> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Whether `rel` only leads down: at least one name, no `..`, not absolute.
pub fn leads_down(rel: &Path) -> bool {
    !rel.as_os_str().is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Why a step failed, in words for the person.
pub fn why(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::ELOOP) => "it is a link to somewhere else".into(),
        Some(libc::EXDEV) => "another drive is mounted there".into(),
        Some(libc::ENOTDIR) => "it is not a folder".into(),
        Some(libc::EACCES | libc::EPERM) => "permission denied".into(),
        Some(libc::EBUSY) => "it is in use".into(),
        Some(libc::EROFS) => "the drive can only be read".into(),
        Some(libc::ENOENT) => "it is not there any more".into(),
        Some(libc::ENOTEMPTY) => "something new was put in it meanwhile".into(),
        _ => e.to_string(),
    }
}

impl Dir {
    /// The folder at `path`. Links in `path` are followed: this is only for a starting point the caller trusts (a home folder).
    pub fn root(path: &Path) -> io::Result<Dir> {
        let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY).open(path)?;
        Ok(Dir(f.into()))
    }

    /// The folder `rel` below this one. A link or a mount point anywhere on the way is an error (`ELOOP`, `EXDEV`).
    pub fn open(&self, rel: &Path) -> io::Result<Dir> {
        if !leads_down(rel) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder below this one"));
        }
        let path = text(rel.as_os_str())?;
        // SAFETY: open_how is plain numbers, for which zero is valid
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = (libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64;
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS | libc::RESOLVE_NO_XDEV;
        // SAFETY: the path is NUL-terminated and `how` as long as said; both outlive the call
        let fd = unsafe {
            libc::syscall(libc::SYS_openat2, self.0.as_raw_fd(), path.as_ptr(), std::ptr::from_ref(&how), std::mem::size_of_val(&how))
        };
        done(fd as libc::c_int)?;
        // SAFETY: a new descriptor that nothing else owns
        Ok(Dir(unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) }))
    }

    /// The same, making the folders that are missing (for this user only).
    pub fn make(&self, rel: &Path) -> io::Result<Dir> {
        if !leads_down(rel) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder below this one"));
        }
        let mut at: Option<Dir> = None;
        for part in rel.components() {
            let here = at.as_ref().unwrap_or(self);
            let name = part.as_os_str();
            let next = match here.open(Path::new(name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let n = c(name)?;
                    // SAFETY: a NUL-terminated name in a folder that is held open
                    match done(unsafe { libc::mkdirat(here.0.as_raw_fd(), n.as_ptr(), 0o700) }) {
                        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                        _ => here.open(Path::new(name))?,
                    }
                }
                r => r?,
            };
            at = Some(next);
        }
        at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
    }

    /// The folder itself by its handle, for the calls that only take a path.
    fn me(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }

    /// The same folder, or an error when this user may not list it.
    pub fn readable(self) -> io::Result<Dir> {
        std::fs::read_dir(self.me())?;
        Ok(self)
    }

    /// The names in it, byte for byte.
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        std::fs::read_dir(self.me())?.map(|e| e.map(|e| e.file_name())).collect()
    }

    /// What `name` in it is; a link is the link.
    pub fn meta(&self, name: &OsStr) -> io::Result<Meta> {
        let n = c(name)?;
        // SAFETY: stat is plain numbers; the name is NUL-terminated
        let mut s: libc::stat = unsafe { std::mem::zeroed() };
        done(unsafe { libc::fstatat(self.0.as_raw_fd(), n.as_ptr(), &mut s, libc::AT_SYMLINK_NOFOLLOW | libc::AT_NO_AUTOMOUNT) })?;
        let kind = s.st_mode & libc::S_IFMT;
        Ok(Meta {
            folder: kind == libc::S_IFDIR,
            file: kind == libc::S_IFREG,
            bytes: s.st_blocks.max(0) as u64 * 512,
            links: s.st_nlink as u64,
            id: (s.st_dev, s.st_ino),
            changed: s.st_mtime.max(s.st_ctime),
            modified: s.st_mtime,
        })
    }

    /// The start (at most `cap` bytes) of the plain file `name`.
    pub fn read(&self, name: &OsStr, cap: u64) -> io::Result<Vec<u8>> {
        // not blocking: a pipe of that name would wait for a writer
        let f = self.file(name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        if !f.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain file"));
        }
        let mut out = Vec::new();
        f.take(cap).read_to_end(&mut out)?;
        Ok(out)
    }

    /// A new file `name` with `text`; an error when something of that name is there.
    pub fn write_new(&self, name: &OsStr, text: &[u8]) -> io::Result<()> {
        self.file(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?.write_all(text)
    }

    fn file(&self, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
        let n = c(name)?;
        // SAFETY: a NUL-terminated name in a folder that is held open
        let fd = unsafe { libc::openat(self.0.as_raw_fd(), n.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_uint) };
        done(fd)?;
        // SAFETY: a new descriptor that nothing else owns
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// Moves `name` into the folder `to` as `new`, never over anything there (`RENAME_NOREPLACE`).
    pub fn move_to(&self, name: &OsStr, to: &Dir, new: &OsStr) -> io::Result<()> {
        let (a, b) = (c(name)?, c(new)?);
        // SAFETY: NUL-terminated names in folders that are held open
        done(unsafe { libc::renameat2(self.0.as_raw_fd(), a.as_ptr(), to.0.as_raw_fd(), b.as_ptr(), libc::RENAME_NOREPLACE) })
    }

    /// Takes the name of a file, or with `AT_REMOVEDIR` of an empty folder, out of it.
    pub(crate) fn unlink(&self, name: &OsStr, flags: libc::c_int) -> io::Result<()> {
        let n = c(name)?;
        // SAFETY: a NUL-terminated name in a folder that is held open
        done(unsafe { libc::unlinkat(self.0.as_raw_fd(), n.as_ptr(), flags) })
    }

    /// Gives the owner's rights on this folder back, when it is this user's: Windows does so for read-only items too.
    fn own(&self) -> io::Result<()> {
        let m = std::fs::metadata(self.me())?;
        let owner = std::os::unix::fs::MetadataExt::uid(&m);
        // SAFETY: always succeeds
        if owner != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("owned by {}, not by you, so it cannot be changed", owner_name(owner)),
            ));
        }
        std::fs::set_permissions(self.me(), std::fs::Permissions::from_mode(m.permissions().mode() & 0o7777 | 0o700))
    }
}

/// The account name of `uid`, or the number when the system does not know it.
pub fn owner_name(uid: u32) -> String {
    let mut buf = vec![0u8; 4096];
    // SAFETY: getpwuid_r fills the struct and the buffer it is given, no further than its length
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr().cast(), buf.len(), &mut res) };
    if rc == 0 && !res.is_null() {
        unsafe { std::ffi::CStr::from_ptr(pw.pw_name) }.to_string_lossy().into_owned()
    } else {
        format!("user {uid}")
    }
}

/// An entry that could not be removed: where it is (from the folder the removal started in) and why.
#[derive(Debug)]
pub struct Left {
    pub path: PathBuf,
    pub why: String,
    kind: io::ErrorKind,
}

/// A removal: what it gave back, and what it had to leave.
pub struct Sweep<'a> {
    /// The room given back: a file with other names elsewhere gives back nothing until its last name goes.
    pub freed: u64,
    /// The first entries that could not be removed ([`NAMED`] of them).
    pub left: Vec<Left>,
    /// How many could not be removed in all.
    pub left_count: u64,
    stopped: bool,
    at: PathBuf,
    go: &'a mut dyn FnMut() -> bool,
}

impl<'a> Sweep<'a> {
    /// `go` is asked before every entry; false ends the removal there.
    pub fn new(go: &'a mut dyn FnMut() -> bool) -> Self {
        Sweep { freed: 0, left: Vec::new(), left_count: 0, stopped: false, at: PathBuf::new(), go }
    }

    fn leave(&mut self, path: PathBuf, e: &io::Error) {
        self.left_count += 1;
        if self.left.len() < NAMED {
            self.left.push(Left { path, why: why(e), kind: e.kind() });
        }
    }

    /// `name` in `dir` for good: a file or a link as itself, a folder with everything in it. A folder of this user's without the
    /// rights for that gets them back first. What is gone already is no error. True when nothing of it is left.
    pub fn remove(&mut self, dir: &Dir, name: &OsStr) -> bool {
        let before = self.left_count;
        if let Err(e) = self.entry(dir, name, 0) {
            self.leave(self.at.join(name), &e);
        }
        !self.stopped && self.left_count == before
    }

    /// Everything in `dir`; the folder itself stays.
    pub fn empty(&mut self, dir: &Dir) {
        self.contents(dir, 0);
    }

    /// An error is about this entry in this folder: the caller, who holds the folder, may add the missing rights and try again.
    fn entry(&mut self, dir: &Dir, name: &OsStr, depth: usize) -> io::Result<()> {
        if self.stopped || !(self.go)() {
            self.stopped = true;
            return Ok(());
        }
        // a name can become something else between the look and the step (a file a folder, a folder a link): looked at again
        for _ in 0..5 {
            let meta = match dir.meta(name) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                r => r?,
            };
            if !meta.folder {
                match dir.unlink(name, 0) {
                    Ok(()) if meta.links <= 1 => self.freed += meta.bytes,
                    Err(e) if e.raw_os_error() == Some(libc::EISDIR) => continue,
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                return Ok(());
            }
            let sub = match dir.open(Path::new(name)) {
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)) => continue,
                r => r?,
            };
            if depth == DEPTH {
                return Err(io::Error::other("its folders are nested too deep"));
            }
            let before = self.left_count;
            self.at.push(name);
            self.contents(&sub, depth + 1);
            self.at.pop();
            // something in it stays, so the folder does, and that something is named already
            if self.stopped || self.left_count != before {
                return Ok(());
            }
            return match dir.unlink(name, libc::AT_REMOVEDIR) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                r => {
                    if r.is_ok() {
                        self.freed += meta.bytes;
                    }
                    Ok(())
                }
            };
        }
        Err(io::Error::other("it kept changing"))
    }

    fn contents(&mut self, dir: &Dir, depth: usize) {
        let denied = |e: &io::Error| e.kind() == io::ErrorKind::PermissionDenied;
        let mut owned = false;
        let mut names = dir.names();
        if names.as_ref().is_err_and(denied) {
            owned = true;
            names = dir.own().and_then(|()| dir.names());
        }
        let names = match names {
            Ok(n) => n,
            Err(e) => return self.leave(self.at.clone(), &e),
        };
        for name in names {
            let mut r = self.entry(dir, &name, depth);
            if r.as_ref().is_err_and(denied) && !owned {
                owned = true;
                r = dir.own().and_then(|()| self.entry(dir, &name, depth));
            }
            if let Err(e) = r {
                self.leave(self.at.join(&name), &e);
            }
            if self.stopped {
                return;
            }
        }
    }
}

/// Removes `path` for good, as [`Sweep::remove`]; the first thing that could not be removed is the error.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file or folder"))?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let dir = Dir::root(parent)?;
    dir.meta(name)?;
    let mut go = || true;
    let mut s = Sweep::new(&mut go);
    s.remove(&dir, name);
    match s.left.first() {
        None => Ok(()),
        Some(l) => Err(io::Error::new(l.kind, format!("{}: {}", l.path.display(), l.why))),
    }
}

/// How much room something takes, as the disk would give it back.
#[derive(Debug, Default)]
pub struct Tally {
    pub bytes: u64,
    /// When anything in it last changed ([`Meta::changed`]).
    pub newest: i64,
    /// A folder in it could not be looked into (no permission, another drive, nested too deep): the sum is too small.
    pub partial: bool,
    /// Files with several names, and how many of those names were met.
    links: HashMap<(u64, u64), u64>,
}

impl Tally {
    /// Adds `name` in `dir` with everything in it. `go` is asked before every entry; false ends it, and the answer is false.
    pub fn add(&mut self, dir: &Dir, name: &OsStr, go: &mut dyn FnMut() -> bool) -> bool {
        self.entry(dir, name, go, 0)
    }

    /// Adds everything in `dir`, not the folder itself.
    pub fn add_contents(&mut self, dir: &Dir, go: &mut dyn FnMut() -> bool) -> bool {
        self.contents(dir, go, 0)
    }

    fn entry(&mut self, dir: &Dir, name: &OsStr, go: &mut dyn FnMut() -> bool, depth: usize) -> bool {
        if !go() {
            return false;
        }
        let m = match dir.meta(name) {
            Ok(m) => m,
            Err(e) => {
                // gone since the folder was listed: nothing to add
                self.partial |= e.kind() != io::ErrorKind::NotFound;
                return true;
            }
        };
        self.newest = self.newest.max(m.changed);
        if !m.folder {
            if m.links > 1 {
                // counted once, and only when all its names are in here: else removing this gives nothing back
                let seen = self.links.entry(m.id).or_insert(0);
                *seen += 1;
                if *seen != m.links {
                    return true;
                }
            }
            self.bytes += m.bytes;
            return true;
        }
        match dir.open(Path::new(name)) {
            Ok(sub) if depth < DEPTH => {
                self.bytes += m.bytes;
                self.contents(&sub, go, depth + 1)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            _ => {
                self.partial = true;
                true
            }
        }
    }

    fn contents(&mut self, dir: &Dir, go: &mut dyn FnMut() -> bool, depth: usize) -> bool {
        match dir.names() {
            Ok(names) => names.iter().all(|n| self.entry(dir, n, go, depth)),
            Err(_) => {
                self.partial = true;
                true
            }
        }
    }
}
