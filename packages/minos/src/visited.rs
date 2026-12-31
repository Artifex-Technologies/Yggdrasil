//! The folders one was in, for the jump to a folder (palette.rs): the latest first, in a file of their own beside Minos's state (each
//! window writes the whole state when it closes, so in there those of another window would be lost). Settings can leave them out.

use std::path::{Path, PathBuf};

const FILE: &str = "visited.json";
/// So many are remembered.
const MOST: usize = 200;

pub fn load(state: &Path) -> Vec<PathBuf> {
    let kept = std::fs::read(state.with_file_name(FILE)).ok();
    kept.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

/// `folder` was opened.
pub fn note(state: &Path, folder: &Path) -> std::io::Result<()> {
    // (JSON has no way to write another name)
    if folder.to_str().is_none() {
        return Ok(());
    }
    let mut all = load(state);
    if all.first().is_some_and(|f| f == folder) {
        return Ok(());
    }
    all.retain(|f| f != folder);
    all.insert(0, folder.to_path_buf());
    all.truncate(MOST);
    crate::hidden::write_whole(&state.with_file_name(FILE), &serde_json::to_vec(&all).map_err(std::io::Error::other)?)
}

pub fn forget(state: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(state.with_file_name(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_comes_first_and_each_once() {
        let d = std::env::temp_dir().join(format!("minos-visited-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let state = d.join("state.json");
        assert!(load(&state).is_empty());
        for f in ["/a", "/b", "/b", "/a", "/c"] {
            note(&state, Path::new(f)).unwrap();
        }
        assert_eq!(load(&state), ["/c", "/a", "/b"].map(PathBuf::from));
        for n in 0..MOST {
            note(&state, &PathBuf::from(format!("/many/{n}"))).unwrap();
        }
        let all = load(&state);
        assert!(all.len() == MOST && all[0] == Path::new("/many/199") && !all.contains(&"/c".into()));
        std::fs::write(d.join(FILE), "{ damaged").unwrap();
        assert!(load(&state).is_empty());
        forget(&state).unwrap();
        forget(&state).unwrap();
        assert!(!d.join(FILE).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
