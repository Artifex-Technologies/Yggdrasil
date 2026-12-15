//! The tags' own files, in one folder (`~/.local/share/yggdrasil/tags`, mode 0700, every file 0600):
//!
//! - `tags.json`: the known tags in their order, each with its colour or none (`{"version":1,"tags":[{"name":"Red",
//!   "colour":"red"},{"name":"Work"}]}`); missing, the seven colours with their own names.
//! - `fallback.json`: the tags of files on disks without extended attributes, by the file's full path
//!   (`{"version":1,"files":{"/run/media/stick/plan.txt":["Red","Work"]}}`).
//! - `.lock`: held (flock) by whoever changes a tag, so two programs never write over each other's change.
//!
//! Each file is written whole to a temporary file beside it and renamed over it, so a reader never sees half of one and needs no
//! lock. A file that cannot be read as it should be is set aside as `NAME.broken` the next time it is written, not lost.

use crate::{Colour, Tag};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const VERSION: u32 = 1;
pub const REGISTRY: &str = "tags.json";
pub const FALLBACK: &str = "fallback.json";
const LOCK: &str = ".lock";

#[derive(Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    tags: Vec<Tag>,
}

#[derive(Serialize, Deserialize)]
struct FallbackFile {
    version: u32,
    files: BTreeMap<String, Vec<String>>,
}

/// The seven colours under their own names.
pub fn default_tags() -> Vec<Tag> {
    Colour::ALL.iter().map(|&c| Tag { name: c.default_name().to_string(), colour: Some(c) }).collect()
}

/// The known tags; the defaults when the file is missing or broken.
pub fn read_registry(dir: &Path) -> Vec<Tag> {
    read_registry_strict(dir).ok().flatten().unwrap_or_else(default_tags)
}

/// Ok(None): no file yet. Err: there, but not a list of tags.
fn read_registry_strict(dir: &Path) -> io::Result<Option<Vec<Tag>>> {
    match fs::read(dir.join(REGISTRY)) {
        Ok(b) => {
            serde_json::from_slice::<RegistryFile>(&b).map(|f| Some(f.tags)).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The fallback store; empty when the file is missing or broken.
pub fn read_fallback(dir: &Path) -> BTreeMap<String, Vec<String>> {
    read_fallback_strict(dir).ok().flatten().unwrap_or_default()
}

fn read_fallback_strict(dir: &Path) -> io::Result<Option<BTreeMap<String, Vec<String>>>> {
    match fs::read(dir.join(FALLBACK)) {
        Ok(b) => {
            serde_json::from_slice::<FallbackFile>(&b).map(|f| Some(f.files)).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Both files as they are while the lock is held, written back by `save` where they changed.
pub struct Held {
    dir: std::path::PathBuf,
    _lock: File,
    pub tags: Vec<Tag>,
    pub files: BTreeMap<String, Vec<String>>,
    tags_were: Vec<Tag>,
    files_were: BTreeMap<String, Vec<String>>,
    /// A broken file found: set aside before the new one is written.
    broken: Vec<&'static str>,
}

/// Takes the lock (waiting for another program to finish its change) and reads both files.
pub fn hold(dir: &Path) -> io::Result<Held> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let lock = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(dir.join(LOCK))?;
    flock(&lock)?;
    let mut broken = vec![];
    let tags = match read_registry_strict(dir) {
        Ok(t) => t.unwrap_or_else(default_tags),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            broken.push(REGISTRY);
            default_tags()
        }
        Err(e) => return Err(e),
    };
    let files = match read_fallback_strict(dir) {
        Ok(f) => f.unwrap_or_default(),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            broken.push(FALLBACK);
            BTreeMap::new()
        }
        Err(e) => return Err(e),
    };
    Ok(Held { dir: dir.to_path_buf(), _lock: lock, tags_were: tags.clone(), files_were: files.clone(), tags, files, broken })
}

fn flock(f: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: flock on a descriptor the caller owns; closing it releases the lock
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

impl Held {
    /// What changed written back; the lock is let go when this is dropped.
    pub fn save(self) -> io::Result<()> {
        for name in &self.broken {
            let _ = fs::rename(self.dir.join(name), self.dir.join(format!("{name}.broken")));
        }
        if self.tags != self.tags_were || self.broken.contains(&REGISTRY) {
            let f = RegistryFile { version: VERSION, tags: self.tags.clone() };
            write_atomic(&self.dir, REGISTRY, &serde_json::to_vec_pretty(&f).map_err(io::Error::other)?)?;
        }
        if self.files != self.files_were || self.broken.contains(&FALLBACK) {
            let f = FallbackFile { version: VERSION, files: self.files.clone() };
            write_atomic(&self.dir, FALLBACK, &serde_json::to_vec_pretty(&f).map_err(io::Error::other)?)?;
        }
        Ok(())
    }
}

fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let done = (|| {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, dir.join(name))
    })();
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}
