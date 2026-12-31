//! Directory listing, sorting and filtering (no GUI types).

use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// When it was made (the file system's birth time), where the file system keeps one.
    pub created: Option<SystemTime>,
    pub hidden: bool,
    /// For a drive: (total bytes, free bytes). None for ordinary files and folders.
    pub usage: Option<(u64, u64)>,
    /// Its tags, in their order (tagged.rs). `read_dir` does not ask for them.
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Created,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self { key: SortKey::Name, descending: false }
    }
}

/// Does `f` to each, very many of them in parts side by side: a folder's files are asked for one by one, and each answer is waited
/// for (YGG-366).
pub(crate) fn side_by_side<T: Send>(items: &mut [T], f: impl Fn(&mut T) + Sync) {
    /// Fewer are done sooner than a thread starts.
    const PART: usize = 256;
    let ways = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(items.len() / PART);
    if ways < 2 {
        return items.iter_mut().for_each(f);
    }
    let part = items.len().div_ceil(ways);
    std::thread::scope(|s| {
        for items in items.chunks_mut(part) {
            s.spawn(|| items.iter_mut().for_each(&f));
        }
    });
}

fn entry(item: &std::fs::DirEntry) -> Option<Entry> {
    let meta = item.metadata().ok()?;
    let name = item.file_name().to_string_lossy().into_owned();
    Some(Entry {
        hidden: name.starts_with('.'),
        name,
        path: item.path(),
        is_dir: meta.is_dir(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: meta.modified().ok(),
        created: meta.created().ok(),
        usage: None,
        tags: vec![],
    })
}

/// Read one directory. Entries that cannot be stat'ed are skipped, not fatal.
pub fn read_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut items: Vec<_> = std::fs::read_dir(dir)?.filter_map(|item| Some((item.ok()?, None))).collect();
    side_by_side(&mut items, |(item, about)| *about = entry(item));
    Ok(items.into_iter().filter_map(|(_, about)| about).collect())
}

/// Folders first, then by `sort`. Name comparison is case-insensitive.
pub fn sort_entries(entries: &mut Vec<Entry>, sort: Sort) {
    let mut all: Vec<(String, Entry)> = entries.drain(..).map(|e| (e.name.to_lowercase(), e)).collect();
    all.sort_by(|(a_name, a), (b_name, b)| {
        let dirs = b.is_dir.cmp(&a.is_dir);
        if dirs != Ordering::Equal {
            return dirs;
        }
        let by_name = a_name.cmp(b_name);
        let ord = match sort.key {
            SortKey::Name => by_name,
            SortKey::Size => a.size.cmp(&b.size).then(by_name),
            SortKey::Modified => a.modified.cmp(&b.modified).then(by_name),
            SortKey::Created => a.created.cmp(&b.created).then(by_name),
        };
        if sort.descending {
            ord.reverse()
        } else {
            ord
        }
    });
    entries.extend(all.into_iter().map(|(_, e)| e));
}

/// Indices of entries that match `query` (a part of the name, `tag:Red`) and the
/// hidden-files setting.
pub fn visible(entries: &[Entry], query: &str, show_hidden: bool) -> Vec<usize> {
    let q = crate::tagged::Query::parse(query);
    entries.iter().enumerate().filter(|(_, e)| (show_hidden || !e.hidden) && q.fits(&e.name, &e.tags)).map(|(i, _)| i).collect()
}

/// "Folder", "PNG file", "File": the Type column.
pub fn type_name(e: &Entry) -> String {
    if e.usage.is_some() {
        return "Drive".into();
    }
    if e.is_dir {
        return "Folder".into();
    }
    match e.path.extension().map(|x| x.to_string_lossy().to_uppercase()) {
        Some(x) if !x.is_empty() && x.len() <= 8 => format!("{x} file"),
        _ => "File".into(),
    }
}

/// The "This PC" listing: one entry per drive, carrying its usage.
pub fn drive_entries(drives: &[crate::places::Drive]) -> Vec<Entry> {
    drives
        .iter()
        .map(|d| Entry {
            name: d.label.clone(),
            path: d.path.clone(),
            is_dir: true,
            size: d.total,
            modified: None,
            created: None,
            hidden: false,
            usage: Some((d.total, d.free)),
            tags: vec![],
        })
        .collect()
}

/// The "This PC" listing: one entry per physical disk, carrying the usage of what is mounted on it.
pub fn disk_entries(disks: &[crate::places::Disk]) -> Vec<Entry> {
    disks
        .iter()
        .map(|d| Entry {
            name: d.display_name(),
            path: d.open_path(),
            is_dir: true,
            size: d.size,
            modified: None,
            created: None,
            hidden: false,
            usage: Some(d.mounted_usage().unwrap_or((d.size, d.size))),
            tags: vec![],
        })
        .collect()
}

/// A disk's partitions. A mounted one opens at its mount point; one that is not mounted is mounted first.
pub fn partition_entries(disk: &crate::places::Disk) -> Vec<Entry> {
    disk.parts
        .iter()
        .map(|p| Entry {
            name: p.label.clone(),
            path: p
                .mounts
                .first()
                .cloned()
                .unwrap_or_else(|| std::path::PathBuf::from(format!("{}{}", crate::places::PART_PREFIX, p.name))),
            is_dir: true,
            size: p.size,
            modified: None,
            created: None,
            hidden: false,
            usage: p.usage,
            tags: vec![],
        })
        .collect()
}

/// Used fraction 0..=1 of a drive.
pub fn used_fraction(total: u64, free: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (total.saturating_sub(free) as f64 / total as f64).clamp(0.0, 1.0) as f32
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry {
            name: name.into(),
            path: name.into(),
            is_dir,
            size,
            modified: None,
            created: None,
            hidden: name.starts_with('.'),
            usage: None,
            tags: vec![],
        }
    }

    #[test]
    fn a_folder_of_very_many_files_is_listed_whole() {
        let d = std::env::temp_dir().join(format!("minos-listing-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a folder")).unwrap();
        for n in 0..1500 {
            std::fs::write(d.join(format!("{n}.txt")), vec![b'x'; n]).unwrap();
        }
        let mut all = read_dir(&d).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        sort_entries(&mut all, Sort { key: SortKey::Size, descending: false });
        assert_eq!(all.len(), 1501);
        assert!(all[0].is_dir);
        assert!(all[1..].iter().enumerate().all(|(n, e)| (e.size, &e.name) == (n as u64, &format!("{n}.txt"))));
    }

    #[test]
    fn folders_first_then_case_insensitive_name() {
        let mut v = vec![e("b.txt", false, 1), e("Zdir", true, 0), e("A.txt", false, 5), e("adir", true, 0)];
        sort_entries(&mut v, Sort::default());
        let names: Vec<_> = v.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["adir", "Zdir", "A.txt", "b.txt"]);
    }

    #[test]
    fn size_descending_keeps_folders_first() {
        let mut v = vec![e("s", false, 1), e("big", false, 9), e("d", true, 0)];
        sort_entries(&mut v, Sort { key: SortKey::Size, descending: true });
        let names: Vec<_> = v.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["d", "big", "s"]);
    }

    #[test]
    fn sort_by_date_created_with_folders_first() {
        let at = |s: u64| Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(s));
        let mut v = vec![
            Entry { created: at(30), ..e("new.txt", false, 1) },
            Entry { created: at(10), ..e("old.txt", false, 1) },
            Entry { created: None, ..e("unknown.txt", false, 1) },
            Entry { created: at(5), ..e("dir", true, 0) },
        ];
        sort_entries(&mut v, Sort { key: SortKey::Created, descending: true });
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["dir", "new.txt", "old.txt", "unknown.txt"], "newest first; no birth time last");
    }

    #[test]
    fn filter_and_hidden() {
        let v = vec![e(".git", true, 0), e("Song.flac", false, 1), e("song.txt", false, 1), e("pic.png", false, 1)];
        assert_eq!(visible(&v, "song", false), vec![1, 2]);
        assert_eq!(visible(&v, "", false), vec![1, 2, 3]);
        assert_eq!(visible(&v, "", true), vec![0, 1, 2, 3]);
    }

    #[test]
    fn type_names_and_usage() {
        assert_eq!(type_name(&e("a.png", false, 1)), "PNG file");
        assert_eq!(type_name(&e("noext", false, 1)), "File");
        assert_eq!(type_name(&e("dir", true, 0)), "Folder");
        assert_eq!(type_name(&e("archive.verylongextension", false, 1)), "File");
        let mut d = e("C", true, 0);
        d.usage = Some((100, 8));
        assert_eq!(type_name(&d), "Drive");
        assert!((used_fraction(100, 8) - 0.92).abs() < 1e-6);
        assert_eq!(used_fraction(0, 0), 0.0);
        assert_eq!(used_fraction(100, 500), 0.0);
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(10), "10 B");
        assert_eq!(human_size(1536), "1.5 KB");
    }
}
