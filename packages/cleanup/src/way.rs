//! What a folder is, whatever path leads to it: its drive and its number on it, and those of every folder above it. A home folder
//! may have several paths (`/home` is a link to `/var/home`, or the folder is mounted in a second place), which no comparison of
//! names sees.

use std::ffi::OsString;
use std::fs::Metadata;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use yggdrasil_trash::dir::FileId;

/// File systems that answer over a network, or when a program does ("fuse.sshfs" is one of "fuse").
const REMOTE: [&str; 9] = ["autofs", "fuse", "nfs", "nfs4", "cifs", "smb3", "9p", "ceph", "afs"];

/// Where such file systems are mounted, by the text of `/proc/self/mountinfo`. Those that `home` is in (a path without links) are
/// not among them: the home folder is open, so they answer.
pub(crate) fn remote_mounts(mountinfo: &[u8], home: &Path) -> Vec<PathBuf> {
    let one = |line: &[u8]| {
        let fields: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        // the fields before the dash are not always as many
        let dash = fields.iter().position(|f| *f == b"-")?;
        let kind = fields.get(dash + 1)?.split(|b| *b == b'.').next()?;
        fields.get(4).filter(|_| REMOTE.iter().any(|r| r.as_bytes() == kind)).map(|at| unescaped(at))
    };
    mountinfo.split(|b| *b == b'\n').filter_map(one).filter(|at| !home.starts_with(at)).collect()
}

/// A path as mountinfo writes it: a blank is `\040`.
pub(crate) fn unescaped(text: &[u8]) -> PathBuf {
    let mut out = Vec::new();
    let mut rest = text;
    while let [first, after @ ..] = rest {
        let code = after.get(..3).filter(|_| *first == b'\\').and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 8).ok());
        out.push(code.unwrap_or(*first));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    OsString::from_vec(out).into()
}

/// What `path` is, and what each folder above it is, as far as it is there. Links are followed as the system follows them, one step
/// at a time, and never into one of the mounts `remote`: one that does not answer would hold the count up.
pub(crate) fn way(path: &Path, remote: &[PathBuf]) -> Vec<FileId> {
    let look = |p: &Path| p.symlink_metadata().ok();
    let id = |m: &Metadata| (m.dev(), m.ino());
    // the names still to go, the next one last
    let steps = |p: &Path| {
        let name = |c: Component| matches!(c, Component::Normal(_) | Component::ParentDir).then(|| c.as_os_str().to_os_string());
        p.components().rev().filter_map(name).collect::<Vec<OsString>>()
    };
    let (mut at, mut ids) = (PathBuf::from("/"), Vec::from_iter(look(Path::new("/")).as_ref().map(id)));
    let mut todo = steps(path);
    let mut links = 0;
    while let Some(name) = todo.pop() {
        if name == ".." {
            if at.pop() {
                ids.pop();
            }
            continue;
        }
        let next = at.join(name);
        if remote.contains(&next) {
            break;
        }
        let Some(is) = look(&next) else { break };
        if !is.is_symlink() {
            ids.push(id(&is));
            at = next;
            continue;
        }
        links += 1;
        // as many links as Linux follows
        let Some(to) = std::fs::read_link(&next).ok().filter(|_| links <= 40) else { break };
        if to.is_absolute() {
            at = PathBuf::from("/");
            ids.truncate(1);
        }
        todo.extend(steps(&to));
    }
    ids
}
