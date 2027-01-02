//! File tags, shared by Notes and Minos: a tag set in one shows in the other, and in other programs that read the same place.
//!
//! - **On the file.** A file's tags are its `user.xdg.tags` extended attribute, the names separated by commas (`Red,Work`), the
//!   freedesktop convention that KDE's Dolphin and other file managers read and write too: `getfattr -n user.xdg.tags FILE`
//!   shows them. A copy made by an ordinary `cp` loses them; a rename keeps them.
//! - **Disks without extended attributes** (FAT and exFAT memory sticks, some network and cloud mounts): the tags go in a
//!   fallback store kept here instead (`store.rs`), by the file's full path. `location` says which one a file uses.
//! - **Colours and names.** Seven colours, each a tag under its own name at first (Red, Orange, Yellow, Green, Blue, Purple,
//!   Gray); a colour's tag can be renamed, and any number of own tags added, with a colour or without. Only names go on files;
//!   the colours are looked up here (`Registry`).
//! - **One writer at a time.** Every change takes a lock first, so Notes and Minos tagging the same file at once both land.
//!
//! A program that copies or moves files tells this crate (`copy`, `moved`, `forget`), so tags follow the file whichever store holds
//! them; a program that saves by writing a new copy and renaming it over the file carries the attributes over first
//! (`xattr::carry`).

mod store;
pub mod xattr;

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The extended attribute that holds a file's tags.
pub const ATTR: &str = "user.xdg.tags";
/// A tag's name is at most this many characters.
pub const NAME_CHARS: usize = 64;
/// A file keeps at most this many tags (the attribute stays well inside what every disk takes).
pub const MAX_TAGS: usize = 32;

/// A tag's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Grey,
}

impl Colour {
    pub const ALL: [Colour; 7] = [Colour::Red, Colour::Orange, Colour::Yellow, Colour::Green, Colour::Blue, Colour::Purple, Colour::Grey];

    /// The name of the colour's own tag until it is renamed, and the colour's name for screen readers.
    pub fn default_name(self) -> &'static str {
        match self {
            Colour::Red => "Red",
            Colour::Orange => "Orange",
            Colour::Yellow => "Yellow",
            Colour::Green => "Green",
            Colour::Blue => "Blue",
            Colour::Purple => "Purple",
            Colour::Grey => "Gray",
        }
    }

    /// The colour as red, green and blue: a dot drawn in it reads on both a dark and a light background.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Colour::Red => [232, 72, 72],
            Colour::Orange => [240, 140, 40],
            Colour::Yellow => [226, 190, 30],
            Colour::Green => [72, 178, 88],
            Colour::Blue => [58, 130, 232],
            Colour::Purple => [160, 100, 220],
            Colour::Grey => [140, 140, 150],
        }
    }
}

/// A known tag: its name and its colour, if it has one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<Colour>,
}

/// The known tags, in their order: the colours' tags first as they come, then own tags as they were made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    pub tags: Vec<Tag>,
}

impl Registry {
    /// The tag of that name, letters in either case.
    pub fn find(&self, name: &str) -> Option<&Tag> {
        let low = name.to_lowercase();
        self.tags.iter().find(|t| t.name.to_lowercase() == low)
    }

    pub fn colour(&self, name: &str) -> Option<Colour> {
        self.find(name).and_then(|t| t.colour)
    }

    /// The known tags, then the names in `in_use` that are not among them (set by another program), each once: what a menu of
    /// tags offers.
    pub fn with<'a>(&self, in_use: impl IntoIterator<Item = &'a str>) -> Vec<Tag> {
        let mut out = self.tags.clone();
        for n in in_use {
            if !out.iter().any(|t| t.name.to_lowercase() == n.to_lowercase()) {
                out.push(Tag { name: n.to_string(), colour: None });
            }
        }
        out
    }
}

/// Where a file's tags are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    /// Its `user.xdg.tags` attribute.
    Attribute,
    /// The fallback store: its disk takes no extended attributes.
    Fallback,
}

/// The names in an attribute's value: split at commas, spaces around a name dropped, empty ones and repeats (letters in
/// either case) left out. Read as UTF-8, a bad byte as U+FFFD.
pub fn parse(value: &[u8]) -> Vec<String> {
    normalise(String::from_utf8_lossy(value).split(',').map(str::to_string))
}

/// The attribute's value for these names: joined by commas, nothing between (`Red,Work`), as Dolphin writes it.
pub fn format(tags: &[String]) -> String {
    tags.join(",")
}

/// A name as it can be a tag: commas (the separator) and control characters taken out, spaces around it dropped, at most
/// `NAME_CHARS` long. None when nothing is left.
pub fn clean(name: &str) -> Option<String> {
    let s: String = name.chars().filter(|c| *c != ',' && !c.is_control()).collect();
    let s: String = s.trim().chars().take(NAME_CHARS).collect();
    let s = s.trim_end().to_string();
    (!s.is_empty()).then_some(s)
}

/// Each name cleaned, repeats (letters in either case) dropped, at most `MAX_TAGS`.
fn normalise(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in names.into_iter().filter_map(|n| clean(&n)) {
        if out.len() < MAX_TAGS && !out.iter().any(|o| o.to_lowercase() == n.to_lowercase()) {
            out.push(n);
        }
    }
    out
}

/// The fallback store's key for a file: its full path with every link resolved (for a file no longer there, its folder
/// resolved). Only names that are UTF-8 can be kept there.
fn key(path: &Path) -> io::Result<String> {
    let real = fs::canonicalize(path).unwrap_or_else(|_| match (path.parent().and_then(|d| fs::canonicalize(d).ok()), path.file_name()) {
        (Some(d), Some(n)) => d.join(n),
        _ => path.to_path_buf(),
    });
    real.into_os_string()
        .into_string()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a file with a name that isn't UTF-8 can't be tagged on this disk"))
}

/// The entries of the fallback store for `k` and everything under it (a folder's files), with what follows `k` in each.
fn under<'a>(files: &'a std::collections::BTreeMap<String, Vec<String>>, k: &'a str) -> impl Iterator<Item = (String, String)> + 'a {
    files.keys().filter_map(move |f| {
        let rest = f.strip_prefix(k)?;
        (rest.is_empty() || rest.starts_with('/')).then(|| (f.clone(), rest.to_string()))
    })
}

/// Reads and writes tags; cheap to make (it holds only where its files are).
#[derive(Clone, Debug)]
pub struct Tags {
    dir: PathBuf,
    xattrs: bool,
}

impl Tags {
    /// The desktop's tags: their files in `~/.local/share/yggdrasil/tags`.
    pub fn open() -> Tags {
        Tags::at(yggdrasil_conf::dirs::data().join("tags"))
    }

    /// Tags whose own files (colours, names, the fallback store, the lock) are in `dir`.
    pub fn at(dir: PathBuf) -> Tags {
        Tags { dir, xattrs: true }
    }

    /// As `at`, but every file is treated as on a disk without extended attributes: the fallback store alone. For tests, and to
    /// try the fallback on a disk that has them.
    pub fn fallback_only(dir: PathBuf) -> Tags {
        Tags { dir, xattrs: false }
    }

    /// The folder of the tags' own files.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file's attribute: Some (maybe empty) when its disk takes extended attributes, None when it does not.
    fn attribute(&self, path: &Path) -> io::Result<Option<Vec<String>>> {
        if !self.xattrs {
            return Ok(None);
        }
        match xattr::get(path, ATTR) {
            Ok(v) => Ok(Some(v.map(|v| parse(&v)).unwrap_or_default())),
            Err(e) if xattr::unsupported(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A file's tags, in their order; none for a file without any.
    pub fn get(&self, path: &Path) -> io::Result<Vec<String>> {
        match self.attribute(path)? {
            Some(t) => Ok(t),
            None => Ok(store::read_fallback(&self.dir).remove(&key(path)?).unwrap_or_default()),
        }
    }

    /// Where the file's tags are kept (its disk decides). For Properties: "kept by the desktop: this disk cannot hold tags".
    pub fn location(&self, path: &Path) -> io::Result<Where> {
        Ok(if self.attribute(path)?.is_some() { Where::Attribute } else { Where::Fallback })
    }

    /// The file's tags made `tags` (cleaned, each once; a known tag keeps its own spelling); none takes the attribute off.
    /// Names not known yet become own tags without a colour.
    pub fn set(&self, path: &Path, tags: &[String]) -> io::Result<Where> {
        let mut h = store::hold(&self.dir)?;
        let w = self.write(&mut h, path, normalise(tags.iter().cloned()), true)?;
        h.save()?;
        Ok(w)
    }

    /// One tag added to the file's (at the end; nothing changes when it has it).
    pub fn add(&self, path: &Path, name: &str) -> io::Result<Where> {
        let name = clean(name).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a tag needs a name"))?;
        self.edit(path, |t| t.push(name))
    }

    /// One tag taken off the file (letters in either case).
    pub fn remove(&self, path: &Path, name: &str) -> io::Result<Where> {
        let low = name.trim().to_lowercase();
        self.edit(path, |t| t.retain(|n| n.to_lowercase() != low))
    }

    /// The file's tags read, changed and written while the lock is held, so a change from another program is not lost.
    fn edit(&self, path: &Path, change: impl FnOnce(&mut Vec<String>)) -> io::Result<Where> {
        let mut h = store::hold(&self.dir)?;
        let mut tags = match self.attribute(path)? {
            Some(t) => t,
            None => h.files.get(&key(path)?).cloned().unwrap_or_default(),
        };
        change(&mut tags);
        let w = self.write(&mut h, path, normalise(tags), true)?;
        h.save()?;
        Ok(w)
    }

    /// With the lock held: the tags on the file's attribute, or where its disk takes none in the fallback store; a known tag in
    /// its own spelling, and (`register`) a new name added to the known tags.
    fn write(&self, h: &mut store::Held, path: &Path, tags: Vec<String>, register: bool) -> io::Result<Where> {
        if !path.exists() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} can't be found", path.display())));
        }
        let reg = Registry { tags: std::mem::take(&mut h.tags) };
        let tags: Vec<String> = tags.into_iter().map(|n| reg.find(&n).map(|t| t.name.clone()).unwrap_or(n)).collect();
        h.tags = if register { reg.with(tags.iter().map(String::as_str)) } else { reg.tags };
        if self.xattrs {
            let r = if tags.is_empty() { xattr::remove(path, ATTR) } else { xattr::set(path, ATTR, format(&tags).as_bytes()) };
            match r {
                Ok(()) => {
                    // a stale entry from before (the file came from a disk without attributes) goes
                    if let Ok(k) = key(path) {
                        h.files.remove(&k);
                    }
                    return Ok(Where::Attribute);
                }
                Err(e) if !xattr::unsupported(&e) => return Err(e),
                Err(_) => {}
            }
        }
        let k = key(path)?;
        if tags.is_empty() {
            h.files.remove(&k);
        } else {
            h.files.insert(k, tags);
        }
        Ok(Where::Fallback)
    }

    /// `to` was made as a copy of `from` (an ordinary copy loses the attribute): `from`'s tags set on it, in whichever store
    /// `to`'s disk uses. Nothing happens when `from` has none. For a folder, call it for each file copied.
    pub fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        let tags = self.get(from)?;
        if tags.is_empty() {
            return Ok(());
        }
        self.set(to, &tags).map(|_| ())
    }

    /// `from` was moved or renamed to `to` (a file or a folder, by a rename or by a copy and a removal): its tags in the fallback
    /// store, and those of everything under it, follow; where the new disk takes attributes they go on the files there. A
    /// rename keeps the attribute itself, so on such disks there is nothing to do.
    pub fn moved(&self, from: &Path, to: &Path) -> io::Result<()> {
        if !self.dir.join(store::FALLBACK).exists() {
            return Ok(());
        }
        let fk = key(from)?;
        let mut h = store::hold(&self.dir)?;
        let moving: Vec<(String, String)> = under(&h.files, &fk).collect();
        if moving.is_empty() {
            return Ok(());
        }
        let tk = key(to)?;
        let mut first_err = None;
        for (old, rest) in moving {
            let Some(tags) = h.files.remove(&old) else { continue };
            let new = PathBuf::from(format!("{tk}{rest}"));
            // a file that already has tags of its own on the new disk keeps them
            let own = self.attribute(&new).ok().flatten().is_some_and(|t| !t.is_empty());
            if !own {
                if let Err(e) = self.write(&mut h, &new, tags, false) {
                    first_err.get_or_insert(e);
                }
            }
        }
        h.save()?;
        first_err.map_or(Ok(()), Err)
    }

    /// `path` was deleted (a file or a folder): its entries in the fallback store, and those of everything under it, go.
    pub fn forget(&self, path: &Path) -> io::Result<()> {
        if !self.dir.join(store::FALLBACK).exists() {
            return Ok(());
        }
        let k = key(path)?;
        let mut h = store::hold(&self.dir)?;
        let gone: Vec<String> = under(&h.files, &k).map(|(f, _)| f).collect();
        for f in gone {
            h.files.remove(&f);
        }
        h.save()
    }

    /// Every file in the fallback store, with its tags (the files on disks without attributes that have tags).
    pub fn fallback_files(&self) -> Vec<(PathBuf, Vec<String>)> {
        store::read_fallback(&self.dir).into_iter().map(|(k, t)| (PathBuf::from(k), t)).collect()
    }

    /// The known tags (the seven colours' under their own names until something is changed).
    pub fn registry(&self) -> Registry {
        Registry { tags: store::read_registry(&self.dir) }
    }

    /// A known tag made (an own tag, with a colour or without): its name as kept. A name already known keeps its spelling, and
    /// takes `colour` when one is given.
    pub fn create(&self, name: &str, colour: Option<Colour>) -> io::Result<String> {
        let name = clean(name).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a tag needs a name"))?;
        let mut h = store::hold(&self.dir)?;
        let low = name.to_lowercase();
        let kept = match h.tags.iter_mut().find(|t| t.name.to_lowercase() == low) {
            Some(t) => {
                if colour.is_some() {
                    t.colour = colour;
                }
                t.name.clone()
            }
            None => {
                h.tags.push(Tag { name: name.clone(), colour });
                name
            }
        };
        h.save()?;
        Ok(kept)
    }

    /// A tag's colour changed (none: no colour); a name not known yet is added.
    pub fn set_colour(&self, name: &str, colour: Option<Colour>) -> io::Result<()> {
        let name = clean(name).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a tag needs a name"))?;
        let mut h = store::hold(&self.dir)?;
        let low = name.to_lowercase();
        match h.tags.iter_mut().find(|t| t.name.to_lowercase() == low) {
            Some(t) => t.colour = colour,
            None => h.tags.push(Tag { name, colour }),
        }
        h.save()
    }

    /// A tag renamed: in the known tags (its colour kept; into a tag that already has the new name, the two become one), in the
    /// fallback store, and on each of `files` (the files the caller knows to have it; a file not given keeps the old name, shown
    /// as an own tag). Every file is tried; the first error is returned. The name as kept.
    pub fn rename(&self, old: &str, new: &str, files: &[PathBuf]) -> io::Result<String> {
        let new = clean(new).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a tag needs a name"))?;
        let (old_low, new_low) = (old.trim().to_lowercase(), new.to_lowercase());
        let mut h = store::hold(&self.dir)?;
        let colour = h.tags.iter().find(|t| t.name.to_lowercase() == old_low).and_then(|t| t.colour);
        let at = h.tags.iter().position(|t| t.name.to_lowercase() == old_low);
        match h.tags.iter().position(|t| t.name.to_lowercase() == new_low && t.name.to_lowercase() != old_low) {
            Some(other) => {
                if h.tags[other].colour.is_none() {
                    h.tags[other].colour = colour;
                }
                if let Some(at) = at {
                    h.tags.remove(at);
                }
            }
            None => match at {
                Some(at) => h.tags[at].name = new.clone(),
                None => h.tags.push(Tag { name: new.clone(), colour: None }),
            },
        }
        let kept = h.tags.iter().find(|t| t.name.to_lowercase() == new_low).map(|t| t.name.clone()).unwrap_or(new);
        let swap = |tags: &[String]| normalise(tags.iter().map(|n| if n.to_lowercase() == old_low { kept.clone() } else { n.clone() }));
        for tags in h.files.values_mut() {
            *tags = swap(tags);
        }
        let mut first_err = None;
        for f in files {
            let r = match self.attribute(f) {
                Ok(Some(t)) => self.write(&mut h, f, swap(&t), false).map(|_| ()),
                Ok(None) => Ok(()), // in the fallback store, done above
                Err(e) => Err(e),
            };
            if let Err(e) = r {
                first_err.get_or_insert(e);
            }
        }
        h.save()?;
        first_err.map_or(Ok(kept), Err)
    }

    /// A tag no longer known, and taken off the fallback store's files and each of `files`. Every file is tried; the first
    /// error is returned.
    pub fn delete(&self, name: &str, files: &[PathBuf]) -> io::Result<()> {
        let low = name.trim().to_lowercase();
        let mut h = store::hold(&self.dir)?;
        h.tags.retain(|t| t.name.to_lowercase() != low);
        for tags in h.files.values_mut() {
            tags.retain(|n| n.to_lowercase() != low);
        }
        h.files.retain(|_, t| !t.is_empty());
        let mut first_err = None;
        for f in files {
            if let Ok(Some(mut t)) = self.attribute(f) {
                let before = t.len();
                t.retain(|n| n.to_lowercase() != low);
                if t.len() != before {
                    if let Err(e) = self.write(&mut h, f, t, false) {
                        first_err.get_or_insert(e);
                    }
                }
            }
        }
        h.save()?;
        first_err.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests;
