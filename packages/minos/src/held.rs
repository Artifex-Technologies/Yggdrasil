//! Uploads that were still waiting when the Proton Drive mount last stopped.
//!
//! rclone's `--vfs-cache-mode full` keeps every unfinished upload in its cache, and at the next start it looks each one up on
//! the remote before the mount is announced as ready. With many files Proton keeps refusing ("a draft exists") that is hundreds
//! of slow lookups in a row, longer than the unit's start limit, and the mount never came up. `park` sets such a crowd aside
//! before rclone starts (`ExecStartPre`), so the mount is up within seconds; `resume` writes the files back through the mount
//! once it is up (`ExecStartPost`), where rclone queues them in the background like any other upload. Nothing is deleted:
//! a parked file leaves its folder only after its copy went through the mount.

use std::io;
use std::path::{Path, PathBuf};

/// More waiting uploads than this are parked at start; a handful are left to rclone, which checks them quickly.
pub const PARK_ABOVE: usize = 50;

/// Files copied back per round, so the mount's upload queue is never flooded.
const BATCH: usize = 20;
const BATCH_PAUSE: std::time::Duration = std::time::Duration::from_secs(5);

/// Where parked files wait: next to rclone's cache, so moving them is a rename.
pub fn parked_dir() -> Option<PathBuf> {
    Some(crate::cloud::cache_root()?.parent()?.join("minos-parked-uploads"))
}

/// The paths (relative to the remote's root) of the cache records marked as waiting to upload.
fn waiting(meta_dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&p, base, out);
            } else if std::fs::read_to_string(&p).is_ok_and(|t| is_dirty(&t)) {
                if let Ok(rel) = p.strip_prefix(base) {
                    out.push(rel.to_path_buf());
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(meta_dir, meta_dir, &mut out);
    out.sort();
    out
}

fn is_dirty(meta: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(meta).ok().and_then(|v| v.get("Dirty")?.as_bool()) == Some(true)
}

/// How many uploads rclone's cache holds as waiting (for the error shown when the mount is slow to start).
pub fn waiting_count(meta_dir: &Path) -> usize {
    waiting(meta_dir).len()
}

/// Moves every waiting upload's data file from `data_dir` to `parked` when there are more than `limit`, and drops its cache
/// record so rclone no longer looks it up. Returns how many were parked.
pub fn park(data_dir: &Path, meta_dir: &Path, parked: &Path, limit: usize) -> io::Result<usize> {
    let items = waiting(meta_dir);
    if items.len() <= limit {
        return Ok(0);
    }
    let mut n = 0;
    for rel in items {
        let data = data_dir.join(&rel);
        if data.is_file() {
            let to = parked.join(&rel);
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::rename(&data, &to)?;
            n += 1;
        }
        // the record goes after the data: a stop in between leaves a record whose data is simply parked, never data without a trace
        std::fs::remove_file(meta_dir.join(&rel))?;
    }
    Ok(n)
}

/// The parked files, relative to `parked`.
fn parked_files(parked: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&p, base, out);
            } else if let Ok(rel) = p.strip_prefix(base) {
                out.push(rel.to_path_buf());
            }
        }
    }
    let mut out = Vec::new();
    walk(parked, parked, &mut out);
    out.sort();
    out
}

/// Copies up to `count` parked files into the mount at `mount`, removing each parked file once its copy was written.
/// Returns how many were copied; stops at the first failure (the mount went away), leaving the rest parked.
pub fn resume_some(parked: &Path, mount: &Path, count: usize) -> io::Result<usize> {
    let mut n = 0;
    for rel in parked_files(parked).into_iter().take(count) {
        let to = mount.join(&rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(parked.join(&rel), &to)?;
        std::fs::remove_file(parked.join(&rel))?;
        n += 1;
    }
    prune_empty(parked);
    Ok(n)
}

/// Removes the folders left empty below `dir` (not `dir` itself).
fn prune_empty(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            prune_empty(&e.path());
            let _ = std::fs::remove_dir(e.path());
        }
    }
}

/// Writes every parked file back through the mount, a batch at a time. Returns how many were left when it stopped.
pub fn resume(parked: &Path, mount: &Path) -> usize {
    loop {
        match resume_some(parked, mount, BATCH) {
            Ok(0) => return 0,
            Ok(_) => std::thread::sleep(BATCH_PAUSE),
            Err(_) => return parked_files(parked).len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("minos-held-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A cache with `n` waiting uploads in a subfolder and one finished file.
    fn cache(root: &Path, n: usize) -> (PathBuf, PathBuf) {
        let (data, meta) = (root.join("vfs"), root.join("vfsMeta"));
        std::fs::create_dir_all(data.join("Docs")).unwrap();
        std::fs::create_dir_all(meta.join("Docs")).unwrap();
        for i in 0..n {
            std::fs::write(data.join(format!("Docs/f{i}.txt")), format!("file {i}")).unwrap();
            std::fs::write(meta.join(format!("Docs/f{i}.txt")), r#"{"Size":6,"Dirty":true}"#).unwrap();
        }
        std::fs::write(data.join("done.txt"), "done").unwrap();
        std::fs::write(meta.join("done.txt"), r#"{"Size":4,"Dirty":false}"#).unwrap();
        (data, meta)
    }

    #[test]
    fn a_few_waiting_uploads_are_left_alone() {
        let root = tmp("few");
        let (data, meta) = cache(&root, 3);
        assert_eq!(waiting_count(&meta), 3);
        assert_eq!(park(&data, &meta, &root.join("parked"), 5).unwrap(), 0);
        assert!(data.join("Docs/f0.txt").is_file() && meta.join("Docs/f0.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_crowd_is_parked_and_the_finished_files_stay() {
        let root = tmp("crowd");
        let (data, meta) = cache(&root, 8);
        let parked = root.join("parked");
        assert_eq!(park(&data, &meta, &parked, 5).unwrap(), 8);
        assert_eq!(waiting_count(&meta), 0);
        assert!(!data.join("Docs/f3.txt").exists());
        assert_eq!(std::fs::read_to_string(parked.join("Docs/f3.txt")).unwrap(), "file 3");
        // a finished upload is a cache entry for reading, not something to set aside
        assert!(data.join("done.txt").is_file() && meta.join("done.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parked_files_return_through_the_mount_in_batches_and_nothing_is_lost() {
        let root = tmp("resume");
        let (data, meta) = cache(&root, 8);
        let (parked, mount) = (root.join("parked"), root.join("mount"));
        std::fs::create_dir_all(&mount).unwrap();
        park(&data, &meta, &parked, 0).unwrap();
        assert_eq!(resume_some(&parked, &mount, 5).unwrap(), 5);
        assert_eq!(parked_files(&parked).len(), 3);
        assert_eq!(resume_some(&parked, &mount, 5).unwrap(), 3);
        assert_eq!(resume_some(&parked, &mount, 5).unwrap(), 0);
        for i in 0..8 {
            assert_eq!(std::fs::read_to_string(mount.join(format!("Docs/f{i}.txt"))).unwrap(), format!("file {i}"));
        }
        assert!(!parked.join("Docs").exists(), "emptied folders are removed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_copy_keeps_the_file_parked() {
        let root = tmp("fail");
        let (data, meta) = cache(&root, 2);
        let parked = root.join("parked");
        park(&data, &meta, &parked, 0).unwrap();
        // the mount is gone: a file where its folder should be
        let mount = root.join("mount");
        std::fs::write(&mount, "not a folder").unwrap();
        assert!(resume_some(&parked, &mount, 5).is_err());
        assert_eq!(parked_files(&parked).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
