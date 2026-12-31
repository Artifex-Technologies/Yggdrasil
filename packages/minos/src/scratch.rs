//! For the tests of the library and of the program: folders of their own, which go with them.

use std::ops::Deref;
use std::path::{Path, PathBuf};

/// A fresh folder in the temporary one, deleted when dropped, also by a test that fails.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(what: &str) -> Self {
        let d = std::env::temp_dir().join(format!("minos-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.0).is_err() {
            // opened copies are in folders that cannot be written to
            let _ = std::process::Command::new("chmod").args(["-R", "u+w"]).arg(&self.0).stderr(std::process::Stdio::null()).status();
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

impl Deref for Scratch {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

/// Keeps `folder` until this program ends, for what every test in it uses. (Nothing drops a static.)
#[allow(dead_code)] // the program's tests use it, the library's do not
pub fn until_the_end(folder: Scratch) {
    static KEPT: std::sync::Mutex<Vec<Scratch>> = std::sync::Mutex::new(Vec::new());
    extern "C" fn gone() {
        if let Ok(mut all) = KEPT.lock() {
            all.clear();
        }
    }
    KEPT.lock().unwrap().push(folder);
    // SAFETY: `gone` takes nothing, returns nothing and does not unwind out
    unsafe { libc::atexit(gone) };
}
