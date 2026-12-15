//! Extended attributes through libc: read, write, remove and list one file's, following links, and `carry`, which copies a file's
//! `user.` attributes onto another (for a save that writes a new copy and renames it over the file).

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

fn c_path(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path with a NUL byte"))
}

fn c_name(n: &[u8]) -> io::Result<CString> {
    CString::new(n).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "an attribute name with a NUL byte"))
}

/// The disk (or the kind of file) takes no extended attributes: FAT, exFAT, some network and cloud mounts.
pub fn unsupported(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ENOTSUP) | Some(libc::ENOSYS))
}

/// The attribute's value; none when the file has no such attribute.
pub fn get(path: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    get_raw(path, name.as_bytes())
}

fn get_raw(path: &Path, name: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let (p, n) = (c_path(path)?, c_name(name)?);
    loop {
        // SAFETY: both strings end in NUL; a null buffer of size 0 asks only for the value's size
        let size = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), std::ptr::null_mut(), 0) };
        if size < 0 {
            let e = io::Error::last_os_error();
            return if e.raw_os_error() == Some(libc::ENODATA) { Ok(None) } else { Err(e) };
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: the buffer is valid for buf.len() bytes
        let got = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if got < 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                // it grew between the two calls: ask again
                Some(libc::ERANGE) => continue,
                Some(libc::ENODATA) => return Ok(None),
                _ => return Err(e),
            }
        }
        buf.truncate(got as usize);
        return Ok(Some(buf));
    }
}

pub fn set(path: &Path, name: &str, value: &[u8]) -> io::Result<()> {
    set_raw(path, name.as_bytes(), value)
}

fn set_raw(path: &Path, name: &[u8], value: &[u8]) -> io::Result<()> {
    let (p, n) = (c_path(path)?, c_name(name)?);
    // SAFETY: both strings end in NUL; the value is valid for value.len() bytes
    let r = unsafe { libc::setxattr(p.as_ptr(), n.as_ptr(), value.as_ptr().cast(), value.len(), 0) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The attribute taken off; a file without it is fine.
pub fn remove(path: &Path, name: &str) -> io::Result<()> {
    let (p, n) = (c_path(path)?, c_name(name.as_bytes())?);
    // SAFETY: both strings end in NUL
    if unsafe { libc::removexattr(p.as_ptr(), n.as_ptr()) } == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::ENODATA) {
        Ok(())
    } else {
        Err(e)
    }
}

/// The names of the file's attributes.
pub fn list(path: &Path) -> io::Result<Vec<Vec<u8>>> {
    let p = c_path(path)?;
    loop {
        // SAFETY: the path ends in NUL; a null buffer of size 0 asks only for the list's size
        let size = unsafe { libc::listxattr(p.as_ptr(), std::ptr::null_mut(), 0) };
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: the buffer is valid for buf.len() bytes
        let got = unsafe { libc::listxattr(p.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if got < 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::ERANGE) {
                continue;
            }
            return Err(e);
        }
        buf.truncate(got as usize);
        return Ok(buf.split(|b| *b == 0).filter(|n| !n.is_empty()).map(<[u8]>::to_vec).collect());
    }
}

/// Every `user.` attribute of `from` (the tags among them) set on `to`, as a save that writes a new copy and renames it over
/// the file needs before the rename: the copy is made without them. Nothing to do, and no error, where the disk takes none.
/// The system's own attributes (`security.`, `trusted.`, `system.`) are not copied: an ordinary program may not set them.
pub fn carry(from: &Path, to: &Path) -> io::Result<()> {
    let names = match list(from) {
        Ok(n) => n,
        Err(e) if unsupported(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    for n in names.into_iter().filter(|n| n.starts_with(b"user.")) {
        if let Some(v) = get_raw(from, &n)? {
            set_raw(to, &n, &v)?;
        }
    }
    Ok(())
}
