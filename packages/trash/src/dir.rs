//! A folder held open, and what is in it measured or removed for good.
//!
//! Every step starts from the handle of the folder it happens in, never from a path looked at before: `openat2` opens what is
//! below it and refuses a link and a mount point anywhere on the way (`RESOLVE_NO_SYMLINKS`, `RESOLVE_NO_XDEV`), and `unlinkat`
//! removes a name from the folder that is held. So a folder swapped for a link, or a drive mounted meanwhile, leads nowhere.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::turn::Turn;

/// Folders nested deeper than this are left alone: every level holds a handle and a part of the stack.
const DEPTH: usize = 400;

/// How many entries that could not be removed are named; the rest are counted.
const NAMED: usize = 50;

#[cfg(test)]
thread_local! {
    /// A drive that does not know when a file was made.
    pub(crate) static UNBORN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A folder that a program keeps, which makes the number of a file or folder from its path, as rclone does.
    pub(crate) static BY_PATH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A drive that says of a move it made that it failed, and whose names are looked up in what was remembered before.
    pub(crate) static LIES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A file or folder whatever its names are: its drive and its number on it, as `MetadataExt` has them (`dev`, `ino`).
pub type FileId = (u64, u64);

/// What stays when a folder is emptied or measured: paths in it, `*` for any one name.
pub type Keep = &'static [&'static str];

/// Whether `name` in the folder `at` is one of `keep`.
fn kept(keep: Keep, at: &Path, name: &OsStr) -> bool {
    keep.iter().any(|path| {
        let mut parts = path.split('/');
        let mut is = |name: &OsStr| parts.next().is_some_and(|p| p == "*" || name == p);
        at.iter().all(&mut is) && is(name) && parts.next().is_none()
    })
}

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
    pub id: FileId,
    /// When it was made: the number of a file that is gone can be given to a new one. Zero where the drive does not know it.
    pub(crate) born: (i64, u32),
    /// When it last changed here, in seconds: its contents, or its name, place or rights (the later of mtime and ctime; a
    /// download can carry its server's old mtime, never an old ctime).
    pub changed: i64,
    pub(crate) modified: i64,
    /// Its length, and what its content's time has beyond the second.
    fine: (u64, u32),
}

/// What something was when somebody was asked about it, or before a step that takes long ([`Dir::look`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    meta: Meta,
    /// What is in it ([`digest`]), where nothing else tells it from another and there was time to read it ([`Reads`]).
    text: Option<u64>,
    /// Its number is its own, and not made from its path: then whatever has the name has it.
    numbered: bool,
}

/// The longest file whose content is a part of what it is known by, on a drive that does not know when a file was made.
pub const SMALL: u64 = 64 << 10;

/// The time that reading such contents takes for one question or one transfer. In a cloud folder each file has to be fetched for it,
/// one by one: past about a second the rest are known by their length and time alone.
#[derive(Debug, Default)]
pub struct Reads(Duration);

impl Reads {
    pub fn read<T>(&mut self, content: impl FnOnce() -> Option<T>) -> Option<T> {
        if self.0 >= Duration::from_secs(1) {
            return None;
        }
        let start = Instant::now();
        let read = content();
        self.0 += start.elapsed();
        read
    }
}

/// Tells one content from another.
pub fn digest(content: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(content);
    h.finish()
}

impl Meta {
    /// Whether this is the same file, folder or link as `other`, whatever has changed in it.
    pub fn same(&self, other: &Meta) -> bool {
        let what = |m: &Meta| (m.id, m.born, m.folder, m.file);
        what(self) == what(other)
    }

    /// Whether it is `other` and holds the same, though another name of it was moved or removed (which changes its ctime).
    pub fn same_content(&self, other: &Meta) -> bool {
        self.same(other) && (self.bytes, self.modified) == (other.bytes, other.modified)
    }

    /// How long it is (its room on the disk can be less, or more).
    pub fn length(&self) -> u64 {
        self.fine.0
    }

    /// It has other names, here or elsewhere.
    pub fn shared(&self) -> bool {
        !self.folder && self.links > 1
    }
}

impl Seen {
    /// What it is, when that is still what it was then. FAT and cloud folders give a file a new number at will, and some drives do not
    /// know when it was made: there its length and time tell, and what is in a small one. A folder's time changes with what is put in
    /// it, so its number tells there too, where it is its own.
    fn still(self, was: &Seen) -> io::Result<Meta> {
        let made = |m: &Meta| (m.born, m.folder, m.file);
        let content = |s: &Seen| (s.meta.modified, s.meta.fine, s.text);
        let (now, then) = (&self.meta, &was.meta);
        let id_tells = now.born != (0, 0) || now.folder && self.numbered;
        if made(now) == made(then) && (id_tells && now.id == then.id || content(&self) == content(was)) {
            return Ok(self.meta);
        }
        Err(io::Error::other("it's now a different item, so it was kept"))
    }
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
    CString::new(s.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name with a NUL character in it"))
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

/// Whether an error says that the drive does not know the step, and not that something is in its way.
pub fn no_such_step(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP))
}

/// Why a step failed, in words for the person.
pub fn why(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::ELOOP) => "it's a link to somewhere else".into(),
        Some(libc::EXDEV) => "another drive is mounted there".into(),
        Some(libc::ENOTDIR) => "it isn't a folder".into(),
        Some(libc::EISDIR) => "it's a folder, not a file".into(),
        Some(libc::EACCES | libc::EPERM) => "permission denied".into(),
        Some(libc::EBUSY) => "it's in use".into(),
        Some(libc::EROFS) => "the drive is read-only".into(),
        Some(libc::ENOENT) => "it's no longer there".into(),
        Some(libc::ENOTEMPTY) => "something new was added to it in the meantime".into(),
        Some(libc::ENOSPC | libc::EDQUOT) => "the drive is full".into(),
        Some(libc::ENAMETOOLONG) => "its name is too long".into(),
        Some(libc::ENOTSUP | libc::ENOSYS | libc::ENOLCK) => "the drive doesn't support that".into(),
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
        self.make_as(rel, 0o700)
    }

    /// The same, with the rights the folders made get (less what the user's umask takes away).
    pub(crate) fn make_as(&self, rel: &Path, mode: libc::mode_t) -> io::Result<Dir> {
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
                    match done(unsafe { libc::mkdirat(here.0.as_raw_fd(), n.as_ptr(), mode) }) {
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

    /// Whether only the owner of something in it can take it away or give it another name (the sticky bit).
    pub(crate) fn sticky(&self) -> io::Result<bool> {
        Ok(std::fs::metadata(self.me())?.mode() & libc::S_ISVTX != 0)
    }

    /// The same folder, unless it is another user's or one that others may change. On a drive whose file system knows no rights
    /// (NTFS, FAT) all of it can look open to everybody: there it is as private as the `top` of the drive.
    pub(crate) fn mine(self, top: &Dir) -> io::Result<Dir> {
        let (m, top) = (std::fs::metadata(self.me())?, std::fs::metadata(top.me())?);
        if m.uid() != uid() {
            return Err(io::Error::other(format!("owned by {}, not by you", owner_name(m.uid()))));
        }
        if m.mode() & 0o022 != 0 && (m.uid(), m.mode()) != (top.uid(), top.mode()) {
            return Err(io::Error::other("other users can change what's in it"));
        }
        Ok(self)
    }

    /// What the folder itself is.
    pub fn id(&self) -> io::Result<FileId> {
        std::fs::metadata(self.me()).map(|m| (m.dev(), m.ino()))
    }

    /// The names in it, byte for byte.
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        std::fs::read_dir(self.me())?.map(|e| e.map(|e| e.file_name())).collect()
    }

    /// The names of the folders in it (a link to one is none).
    pub fn folders(&self) -> io::Result<Vec<OsString>> {
        let folder = |e: &io::Result<std::fs::DirEntry>| e.as_ref().map_or(true, |e| e.file_type().map_or(true, |t| t.is_dir()));
        std::fs::read_dir(self.me())?.filter(folder).map(|e| e.map(|e| e.file_name())).collect()
    }

    /// What `name` in it is; a link is the link.
    pub fn meta(&self, name: &OsStr) -> io::Result<Meta> {
        #[cfg(test)]
        if LIES.get() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let n = c(name)?;
        // SAFETY: statx is plain numbers; the name is NUL-terminated
        let mut s: libc::statx = unsafe { std::mem::zeroed() };
        let (flags, want) = (libc::AT_SYMLINK_NOFOLLOW | libc::AT_NO_AUTOMOUNT, libc::STATX_BASIC_STATS | libc::STATX_BTIME);
        done(unsafe { libc::statx(self.0.as_raw_fd(), n.as_ptr(), flags, want, &mut s) })?;
        let kind = libc::mode_t::from(s.stx_mode) & libc::S_IFMT;
        let born = s.stx_mask & libc::STATX_BTIME != 0;
        #[cfg(test)]
        let born = born && !UNBORN.get();
        Ok(Meta {
            folder: kind == libc::S_IFDIR,
            file: kind == libc::S_IFREG,
            bytes: s.stx_blocks * 512,
            links: s.stx_nlink.into(),
            #[cfg(test)]
            id: if BY_PATH.get() { (0, digest(name.as_bytes())) } else { (libc::makedev(s.stx_dev_major, s.stx_dev_minor), s.stx_ino) },
            #[cfg(not(test))]
            id: (libc::makedev(s.stx_dev_major, s.stx_dev_minor), s.stx_ino),
            born: if born { (s.stx_btime.tv_sec, s.stx_btime.tv_nsec) } else { (0, 0) },
            changed: s.stx_mtime.tv_sec.max(s.stx_ctime.tv_sec),
            modified: s.stx_mtime.tv_sec,
            fine: (s.stx_size, s.stx_mtime.tv_nsec),
        })
    }

    /// The same with what is in it, where [`Seen::still`] needs that: a small file on a drive that does not know when it was made.
    pub fn look(&self, name: &OsStr) -> io::Result<Seen> {
        self.look_in(name, &mut Reads::default())
    }

    /// The same as one of many, for which there are these `reads`.
    pub fn look_in(&self, name: &OsStr, reads: &mut Reads) -> io::Result<Seen> {
        let seen = self.seen(name)?;
        Ok(Seen { text: reads.read(|| self.content(name, &seen.meta)), ..seen })
    }

    /// `name`, when it still is what it `was`. What was not read then is not read now either.
    fn still(&self, name: &OsStr, was: &Seen) -> io::Result<Meta> {
        let seen = self.seen(name)?;
        Seen { text: was.text.and_then(|_| self.content(name, &seen.meta)), ..seen }.still(was)
    }

    fn seen(&self, name: &OsStr) -> io::Result<Seen> {
        let meta = self.meta(name)?;
        Ok(Seen { meta, text: None, numbered: meta.folder && !self.kept_by_a_program(&meta) })
    }

    fn content(&self, name: &OsStr, meta: &Meta) -> Option<u64> {
        let tells = meta.file && meta.born == (0, 0) && meta.fine.0 <= SMALL;
        tells.then(|| self.read(name, SMALL).ok()).flatten().map(|text| digest(&text))
    }

    /// Whether it is in a folder that a program keeps (FUSE), and not on a drive of its own (NTFS through ntfs-3g), or nobody knows.
    fn kept_by_a_program(&self, meta: &Meta) -> bool {
        #[cfg(test)]
        if BY_PATH.get() {
            return true;
        }
        // SAFETY: statfs is plain numbers, and is looked at only when the call has filled it
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        let known = unsafe { libc::fstatfs(self.0.as_raw_fd(), &mut s) } == 0;
        !known || s.f_type == libc::FUSE_SUPER_MAGIC && libc::major(meta.id.0) == 0
    }

    /// The plain file `name`, open for reading.
    pub fn plain(&self, name: &OsStr) -> io::Result<File> {
        // not blocking: a pipe of that name would wait for a writer
        let f = self.file(name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        if !f.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
        }
        Ok(f)
    }

    /// The start (at most `cap` bytes) of the plain file `name`.
    pub fn read(&self, name: &OsStr, cap: u64) -> io::Result<Vec<u8>> {
        let f = self.plain(name)?;
        let mut out = Vec::new();
        f.take(cap).read_to_end(&mut out)?;
        Ok(out)
    }

    /// A new file `name` with `text`; an error when something of that name is there. One that cannot be written as a whole (a full
    /// drive still makes the empty file) does not stay.
    pub fn write_new(&self, name: &OsStr, text: &[u8]) -> io::Result<()> {
        let mut f = self.file(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
        f.write_all(text).inspect_err(|_| {
            let _ = self.unlink(name, 0);
        })
    }

    pub(crate) fn file(&self, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
        let n = c(name)?;
        // SAFETY: a NUL-terminated name in a folder that is held open
        let fd = unsafe { libc::openat(self.0.as_raw_fd(), n.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_uint) };
        done(fd)?;
        // SAFETY: a new descriptor that nothing else owns
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// Moves `name` into the folder `to` as `new`, never over anything there.
    pub fn move_to(&self, name: &OsStr, to: &Dir, new: &OsStr) -> io::Result<()> {
        self.move_in(&to.turn()?, name, to, new)
    }

    /// The same in a turn on the drive of `to` that somebody has. The kernel does it in one step (`RENAME_NOREPLACE`) on the disks'
    /// own file systems, FAT and exFAT among them. NTFS through ntfs-3g, network folders and most that a program keeps do not know
    /// that step, which does not mean that the name is free: there the turn keeps every other Minos out between the look and the
    /// rename. What another program or another computer puts there in that moment is replaced, of folders only an empty one.
    pub fn move_in(&self, _turn: &Turn, name: &OsStr, to: &Dir, new: &OsStr) -> io::Result<()> {
        match self.rename(name, to, new, libc::RENAME_NOREPLACE) {
            Err(e) if no_such_step(&e) => self.look_and_move(name, to, new),
            r => r,
        }
    }

    pub(crate) fn look_and_move(&self, name: &OsStr, to: &Dir, new: &OsStr) -> io::Result<()> {
        match to.meta(new) {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.rename(name, to, new, 0),
            Err(e) => Err(e),
        }
    }

    /// The turn on the drive that this folder is on.
    pub fn turn(&self) -> io::Result<Turn> {
        Turn::at(&self.me())
    }

    fn rename(&self, name: &OsStr, to: &Dir, new: &OsStr, flags: libc::c_uint) -> io::Result<()> {
        let (a, b) = (c(name)?, c(new)?);
        // SAFETY: NUL-terminated names in folders that are held open
        let moved = done(unsafe { libc::renameat2(self.0.as_raw_fd(), a.as_ptr(), to.0.as_raw_fd(), b.as_ptr(), flags) });
        #[cfg(test)]
        if LIES.get() {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        moved
    }

    /// Takes the name of a file, or with `AT_REMOVEDIR` of an empty folder, out of it.
    pub(crate) fn unlink(&self, name: &OsStr, flags: libc::c_int) -> io::Result<()> {
        let n = c(name)?;
        // SAFETY: a NUL-terminated name in a folder that is held open
        done(unsafe { libc::unlinkat(self.0.as_raw_fd(), n.as_ptr(), flags) })
    }

    /// Removes `name` for good, as [`Sweep::remove`], when it still is what it `was`; the first thing that could not be removed is
    /// the error.
    pub fn remove(&self, name: &OsStr, was: Option<Seen>) -> io::Result<()> {
        let mut go = || true;
        let mut s = Sweep { was, ..Sweep::new(&mut go) };
        s.remove(self, name);
        match s.left.first() {
            None => Ok(()),
            Some(l) => Err(io::Error::new(l.kind, format!("{}: {}", l.path.display(), l.why))),
        }
    }

    /// Gives the owner's rights on this folder back, when it is this user's: Windows does so for read-only items too.
    pub(crate) fn own(&self) -> io::Result<()> {
        let m = std::fs::metadata(self.me())?;
        let owner = m.uid();
        if owner != uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("owned by {}, not by you, so it can't be changed", owner_name(owner)),
            ));
        }
        std::fs::set_permissions(self.me(), std::fs::Permissions::from_mode(m.permissions().mode() & 0o7777 | 0o700))
    }
}

/// This user's number.
pub(crate) fn uid() -> u32 {
    // SAFETY: always succeeds
    unsafe { libc::geteuid() }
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
    /// What stays on purpose, by its path from where the removal starts.
    pub keep: Keep,
    /// The files that lost a name here and have others: that alone made them "changed".
    pub shared: HashSet<FileId>,
    /// What the next [`Sweep::remove`] is about: another one that has the name by now stays.
    pub was: Option<Seen>,
    /// How many entries stay, for whichever reason: a folder with one in it stays too.
    stays: u64,
    stopped: bool,
    at: PathBuf,
    go: &'a mut dyn FnMut() -> bool,
}

impl<'a> Sweep<'a> {
    /// `go` is asked before every entry; false ends the removal there.
    pub fn new(go: &'a mut dyn FnMut() -> bool) -> Self {
        Sweep {
            freed: 0,
            left: Vec::new(),
            left_count: 0,
            keep: &[],
            shared: HashSet::new(),
            was: None,
            stays: 0,
            stopped: false,
            at: PathBuf::new(),
            go,
        }
    }

    pub(crate) fn leave(&mut self, path: PathBuf, e: &io::Error) {
        self.left_count += 1;
        self.stays += 1;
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
        if kept(self.keep, &self.at, name) {
            self.stays += 1;
            return Ok(());
        }
        let was = self.was.take();
        let turn = was.map(|_| dir.turn()).transpose()?;
        // a name can become something else between the look and the step (a file a folder, a folder a link): looked at again
        for _ in 0..5 {
            let meta = match was.map_or_else(|| dir.meta(name), |was| dir.still(name, &was)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                r => r?,
            };
            if !meta.folder {
                match dir.unlink(name, 0) {
                    Ok(()) if meta.shared() => {
                        self.shared.insert(meta.id);
                    }
                    Ok(()) => self.freed += meta.bytes,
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
            // from here on it is the folder that is held open, whatever gets its name; and it can take long
            drop(turn);
            if depth == DEPTH {
                return Err(io::Error::other("its folders are nested too deeply"));
            }
            let before = self.stays;
            self.at.push(name);
            self.contents(&sub, depth + 1);
            self.at.pop();
            // something in it stays, so the folder does; what could not be removed is named already
            if self.stopped || self.stays != before {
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
    dir.remove(name, None)
}

/// How much room something takes, as the disk would give it back.
#[derive(Debug, Default)]
pub struct Tally {
    pub bytes: u64,
    /// When anything in it last changed ([`Meta::changed`]).
    pub newest: i64,
    /// A folder in it could not be looked into (no permission, another drive, nested too deep): the sum is too small.
    pub partial: bool,
    /// What does not count because it stays, as [`Sweep::keep`].
    pub keep: Keep,
    /// The files that are "changed" only because another name of theirs was moved or removed just now: their content's time counts.
    pub shared: HashSet<FileId>,
    /// Files with several names, and how many of those names were met.
    links: HashMap<FileId, Names>,
    stays: u64,
    at: PathBuf,
}

/// The names of a file: how many were met, of how many it has, and the room that comes back with the last of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Names {
    pub met: u64,
    pub all: u64,
    pub bytes: u64,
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

    /// The files that did not count, as they have names outside of what was measured.
    pub fn elsewhere(&self) -> impl Iterator<Item = (FileId, Names)> + '_ {
        self.links.iter().filter(|(_, n)| n.met < n.all).map(|(id, n)| (*id, *n))
    }

    fn entry(&mut self, dir: &Dir, name: &OsStr, go: &mut dyn FnMut() -> bool, depth: usize) -> bool {
        if !go() {
            return false;
        }
        if kept(self.keep, &self.at, name) {
            self.stays += 1;
            return true;
        }
        let m = match dir.meta(name) {
            Ok(m) => m,
            Err(e) => {
                // gone since the folder was listed: nothing to add
                self.partial |= e.kind() != io::ErrorKind::NotFound;
                return true;
            }
        };
        self.newest = self.newest.max(if self.shared.contains(&m.id) { m.modified } else { m.changed });
        if !m.folder {
            if m.shared() {
                // counted once, and only when all its names are in here: else removing this gives nothing back
                let names = self.links.entry(m.id).or_default();
                *names = Names { met: names.met + 1, all: m.links, bytes: m.bytes };
                if names.met != names.all {
                    return true;
                }
            }
            self.bytes += m.bytes;
            return true;
        }
        match dir.open(Path::new(name)) {
            Ok(sub) if depth < DEPTH => {
                let before = self.stays;
                self.at.push(name);
                let all = self.contents(&sub, go, depth + 1);
                self.at.pop();
                if self.stays == before {
                    self.bytes += m.bytes;
                }
                all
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
