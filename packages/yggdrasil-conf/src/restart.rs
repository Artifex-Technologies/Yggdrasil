//! Whether a restart finishes the last update: the running kernel was replaced, or the NVIDIA driver is another one than the loaded
//! one, whose programs find the graphics card again only after a restart. The panel asks once (its updated.rs), and Agora's Updates
//! page says it until the restart; both ask here, so they know the same, say the same and hold it back for the same reasons.
//!
//! The operating system says the first (docs/CONTRACTS.md, "the running kernel was replaced"); the second is looked up in the files
//! of the driver. A look costs three or four reads of small files and starts nothing.
//!
//! For a test: YGGDRASIL_RESTART_ROOT names a folder that stands for "/".

use std::fs::{File, TryLockError};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::hold::{self, Left};

/// There while the running kernel is not installed any more and another one is there to start: Labyrinth OS's labyrinth-kernel-modules.
const KERNEL: &str = "run/labyrinth-kernel-replaced";
/// The version of the driver that is loaded.
const LOADED: &str = "sys/module/nvidia/version";
/// A link to the library of the installed driver, which has the version in its name.
const INSTALLED: &str = "usr/lib/libnvidia-ml.so.1";

/// There while pacman changes packages.
const PACMAN: &str = "var/lib/pacman/db.lck";

/// How the restart is asked for, everywhere.
pub const TITLE: &str = "Restart to finish the update";

/// What a replaced kernel means for whoever does not restart.
const GOES_ON: &str = "Your computer will keep using the old version until you restart, so you can finish your work first.";

/// What only a restart brings. At least one of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    /// The kernel was replaced: the version of the one that runs, as the operating system wrote it down. Empty when that cannot be read.
    pub kernel: Option<String>,
    /// The NVIDIA driver that is installed and not loaded: its version.
    pub driver: Option<String>,
}

impl Wanted {
    /// Why, in a few sentences. REPAIR: an update has left something to repair too, and this computer may go on with the old kernel until
    /// then.
    pub fn says(&self, repair: bool) -> String {
        let new = match (&self.kernel, &self.driver) {
            (_, None) => "The update replaced the kernel, the core of the system.",
            (None, _) => "A new graphics driver is installed.",
            _ => "The update replaced the kernel, the core of the system, and the graphics driver.",
        };
        let until = "Until you restart, games and other apps that need the graphics card might not start.";
        let first = "The update also left something to repair. Do that first, then restart.";
        let more = [self.driver.as_ref().map(|_| until), repair.then_some(first)];
        let more: Vec<&str> = more.into_iter().flatten().collect();
        format!("{new} {}", if more.is_empty() { GOES_ON.into() } else { more.join(" ") })
    }

    /// A word for each of them, by which it is known again.
    pub fn words(&self) -> Vec<String> {
        let kernel = self.kernel.as_ref().map(|version| format!("kernel:{version}"));
        kernel.into_iter().chain(self.driver.as_ref().map(|version| format!("driver:{version}"))).collect()
    }
}

fn root() -> PathBuf {
    std::env::var_os("YGGDRASIL_RESTART_ROOT").map_or_else(|| "/".into(), PathBuf::from)
}

/// What a restart is wanted for now.
pub fn wanted() -> Option<Wanted> {
    wanted_in(&root())
}

/// The folders where a file comes or goes when that may have changed: the kernel's mark in the first, and in the second the lock that
/// pacman takes away at the end of each transaction.
pub fn folders() -> [PathBuf; 2] {
    ["run", "var/lib/pacman"].map(|d| root().join(d))
}

/// Why nobody proposes a restart now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Not {
    /// This computer may not come back from it.
    Broken,
    /// Pacman changes packages. Its lock goes from one of the `folders` at the end.
    Pacman,
    /// A job of Agora's runs, which can have more steps than pacman's. Its end is nowhere to be watched.
    Agora,
}

/// Whether a restart that is wanted has to wait, and for what. LEFT: the last update's note. CHANGING: `changing`.
pub fn not_now(left: Option<&Left>, changing: impl FnOnce() -> Option<Not>) -> Option<Not> {
    left.filter(|l| !l.may_restart).map(|_| Not::Broken).or_else(changing)
}

/// Whether packages are being changed, or will be again in a moment: nobody knows yet how that ends.
pub fn changing() -> Option<Not> {
    changing_in(&root(), &job_notes(&agora()))
}

/// Agora's folder in the account's state.
pub fn agora() -> PathBuf {
    crate::dirs::state().join("agora")
}

/// Where Agora, with its state in this folder, keeps a note of each job, locked for as long as the job runs (its again.rs).
pub fn job_notes(agora: &Path) -> PathBuf {
    agora.join("running")
}

fn changing_in(root: &Path, notes: &Path) -> Option<Not> {
    if root.join(PACMAN).exists() {
        return Some(Not::Pacman);
    }
    let held = |note: PathBuf| File::open(note).is_ok_and(|f| matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)));
    std::fs::read_dir(notes).into_iter().flatten().flatten().any(|note| held(note.path())).then_some(Not::Agora)
}

fn wanted_in(root: &Path) -> Option<Wanted> {
    let kernel = root.join(KERNEL);
    // (that it is there counts, whatever it is and whatever is in it)
    let version = || hold::text_of(&kernel, 256).unwrap_or_default().trim().to_string();
    let kernel = std::fs::symlink_metadata(&kernel).ok().map(|_| version());
    let driver = new_driver(root);
    (kernel.is_some() || driver.is_some()).then_some(Wanted { kernel, driver })
}

/// The version of the installed NVIDIA driver when another one is loaded and the installed one came after the computer was started.
/// (One that was there at the start already is no update: a kernel without a module of that version was started, and would be again.)
fn new_driver(root: &Path) -> Option<String> {
    let loaded = std::fs::read_to_string(root.join(LOADED)).ok()?;
    let library = root.join(INSTALLED);
    let name = std::fs::read_link(&library).ok()?;
    let installed = name.file_name()?.to_str()?.strip_prefix("libnvidia-ml.so.")?;
    let is_version = |v: &str| v.contains('.') && v.chars().all(|c| c == '.' || c.is_ascii_digit());
    if installed == loaded.trim() || !is_version(installed) || !is_version(loaded.trim()) {
        return None;
    }
    let stat = std::fs::read_to_string(root.join("proc/stat")).ok()?;
    let started: i64 = stat.lines().find_map(|l| l.strip_prefix("btime "))?.trim().parse().ok()?;
    // (when it was put there: its own time is the package's)
    (std::fs::symlink_metadata(&library).ok()?.ctime() >= started).then(|| installed.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up "/".
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Root {
            let dir = std::env::temp_dir().join(format!("yggdrasil-restart-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for d in ["run", "sys/module/nvidia", "usr/lib", "proc"] {
                std::fs::create_dir_all(dir.join(d)).unwrap();
            }
            Root(dir)
        }

        fn write(&self, file: &str, text: &str) {
            std::fs::write(self.0.join(file), text).unwrap();
        }

        /// Driver `loaded` runs, `installed` is in the package, and the computer was started `ago` seconds ago.
        fn driver(&self, loaded: &str, installed: &str, ago: i64) {
            let library = self.0.join(INSTALLED);
            let _ = std::fs::remove_file(&library);
            std::os::unix::fs::symlink(installed, &library).unwrap();
            // (pacman gives it the time that it has in the package)
            let path = std::ffi::CString::new(library.as_os_str().as_encoded_bytes()).unwrap();
            let built = [libc::timespec { tv_sec: 1_000_000_000, tv_nsec: 0 }; 2];
            // SAFETY: a path that ends with a null byte and two times, both alive until it returns
            assert_eq!(unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), built.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) }, 0);
            let now = std::fs::symlink_metadata(&library).unwrap().ctime();
            self.write(LOADED, &format!("{loaded}\n"));
            self.write("proc/stat", &format!("cpu  1 2 3\nbtime {}\nprocesses 5\n", now - ago));
        }

        fn driver_wanted(&self) -> Option<String> {
            wanted_in(&self.0).map(|w| w.driver.expect("only the driver is new"))
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn nothing_new_wants_no_restart() {
        let root = Root::new("nothing");
        assert_eq!(wanted_in(&root.0), None, "no mark and no NVIDIA card");
        root.driver("620.85.02", "libnvidia-ml.so.620.85.02", 1000);
        assert_eq!(wanted_in(&root.0), None, "the loaded driver is the installed one");
    }

    #[test]
    fn a_replaced_kernel_wants_one_and_is_known_by_its_version() {
        let root = Root::new("kernel");
        root.write(KERNEL, "7.3.8-1-made-up\n");
        let first = wanted_in(&root.0).unwrap();
        assert_eq!((first.words(), &first.driver), (vec!["kernel:7.3.8-1-made-up".to_string()], &None));
        // the next change of any kernel's files writes the mark once more
        let file = File::options().write(true).open(root.0.join(KERNEL)).unwrap();
        file.set_modified(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(wanted_in(&root.0).unwrap(), first, "it is still the same kernel");
        // that it is there counts, whatever is in it
        std::fs::remove_file(root.0.join(KERNEL)).unwrap();
        std::fs::create_dir(root.0.join(KERNEL)).unwrap();
        assert_eq!(wanted_in(&root.0).unwrap().words(), ["kernel:"]);
        // a pipe, which a reader could wait for without end; here somebody writes, so that a mistake is seen and does not hang
        std::fs::remove_dir(root.0.join(KERNEL)).unwrap();
        let pipe = root.0.join(KERNEL);
        let path = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a path that ends with a null byte, alive until it returns
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let writer = std::thread::spawn({
            let pipe = pipe.clone();
            move || std::fs::write(pipe, "7.3")
        });
        assert_eq!(wanted_in(&root.0).unwrap().words(), ["kernel:"]);
        assert_eq!(std::fs::read_to_string(&pipe).unwrap(), "7.3", "nobody had read it");
        writer.join().unwrap().unwrap();
        std::fs::remove_file(pipe).unwrap();
        std::os::unix::fs::symlink("nowhere", root.0.join(KERNEL)).unwrap();
        assert_eq!(wanted_in(&root.0).unwrap().words(), ["kernel:"]);
        std::fs::remove_file(root.0.join(KERNEL)).unwrap();
        root.write(KERNEL, &"7".repeat(257));
        assert_eq!(wanted_in(&root.0).unwrap().words(), ["kernel:"]);
    }

    #[test]
    fn packages_are_being_changed_while_pacman_or_a_job_of_agora_s_runs() {
        let root = Root::new("changing");
        let notes = job_notes(&root.0.join("state/agora"));
        assert_eq!(changing_in(&root.0, &notes), None);
        std::fs::create_dir_all(&notes).unwrap();
        // one of an Agora that is gone, which nobody holds
        std::fs::write(notes.join("1.json"), "{}").unwrap();
        let note = File::create(notes.join("2.json")).unwrap();
        // (somebody else looks at the same moment)
        let looks = File::open(notes.join("1.json")).unwrap();
        looks.lock_shared().unwrap();
        assert_eq!(changing_in(&root.0, &notes), None);
        note.lock().unwrap();
        assert_eq!(changing_in(&root.0, &notes), Some(Not::Agora));
        std::fs::create_dir_all(root.0.join("var/lib/pacman")).unwrap();
        root.write(PACMAN, "");
        assert_eq!(changing_in(&root.0, &notes), Some(Not::Pacman), "whose end wakes who waits for it");
        note.unlock().unwrap();
        assert_eq!(changing_in(&root.0, &notes), Some(Not::Pacman));
        std::fs::remove_file(root.0.join(PACMAN)).unwrap();
        assert_eq!(changing_in(&root.0, &notes), None);
    }

    #[test]
    fn a_restart_waits_for_the_repair_and_for_whoever_changes_packages() {
        let left = |may_restart| {
            let note = hold::Note { title: "a".into(), text: "b".into(), command: "c".into() };
            Some(Left { note, may_restart })
        };
        for (left, changing, why) in [
            (None, None, None),
            (None, Some(Not::Pacman), Some(Not::Pacman)),
            (left(true), None, None),
            (left(true), Some(Not::Agora), Some(Not::Agora)),
            (left(false), None, Some(Not::Broken)),
            (left(false), Some(Not::Pacman), Some(Not::Broken)),
        ] {
            assert_eq!(not_now(left.as_ref(), || changing), why, "{left:?} {changing:?}");
        }
    }

    #[test]
    fn the_folders_that_are_watched_are_those_where_the_files_come_and_go() {
        let folder = |file: &str| Path::new(file).parent().unwrap().to_path_buf();
        assert_eq!(folders().map(|f| f.strip_prefix(root()).unwrap().to_path_buf()), [folder(KERNEL), folder(PACMAN)]);
    }

    #[test]
    fn a_driver_that_is_not_the_loaded_one_wants_one() {
        let root = Root::new("driver");
        root.driver("620.85.02", "libnvidia-ml.so.620.90", 1000);
        assert_eq!(root.driver_wanted().as_deref(), Some("620.90"));
        // an older one that was put in its place does as well: programs and driver have to be of one version
        root.driver("620.85.02", "libnvidia-ml.so.610.1", 1000);
        assert_eq!(root.driver_wanted().as_deref(), Some("610.1"));
        root.driver("620.85.02", "/usr/lib/libnvidia-ml.so.620.90", 0);
        assert_eq!(root.driver_wanted().as_deref(), Some("620.90"), "in the very second of the start");
    }

    /// A kernel whose module is of another version than the library was started, and a restart changes nothing about that.
    #[test]
    fn a_driver_that_was_there_at_the_start_wants_none() {
        let root = Root::new("before");
        root.driver("620.85.02", "libnvidia-ml.so.620.90", -5);
        assert_eq!(wanted_in(&root.0), None);
    }

    #[test]
    fn a_driver_that_cannot_be_told_wants_none() {
        let root = Root::new("odd");
        for (loaded, installed) in [
            ("", "libnvidia-ml.so.620.90"),
            ("620.85.02", "libnvidia-ml.so."),
            ("620.85.02", "libnvidia-ml.so.1"),
            ("620.85.02", "libnvidia-ml.so.620.90-beta"),
            ("620.85.02", "something-else"),
            ("NVRM version", "libnvidia-ml.so.620.90"),
        ] {
            root.driver(loaded, installed, 1000);
            assert_eq!(wanted_in(&root.0), None, "{loaded:?} {installed:?}");
        }
        root.driver("620.85.02", "libnvidia-ml.so.620.90", 1000);
        root.write("proc/stat", "cpu  1 2 3\n");
        assert_eq!(wanted_in(&root.0), None, "nobody knows when the computer was started");
        root.driver("620.85.02", "libnvidia-ml.so.620.90", 1000);
        std::fs::remove_file(root.0.join(LOADED)).unwrap();
        assert_eq!(wanted_in(&root.0), None, "no driver is loaded");
    }

    #[test]
    fn each_reason_has_its_words() {
        let wanted =
            |kernel: Option<&str>, driver: Option<&str>| Wanted { kernel: kernel.map(String::from), driver: driver.map(String::from) };
        let (kernel, driver) = (wanted(Some("7.3"), None), wanted(None, Some("620.90")));
        let both = wanted(Some("7.3"), Some("620.90"));
        assert_eq!(kernel.says(false), format!("The update replaced the kernel, the core of the system. {GOES_ON}"));
        assert!(driver.says(false).starts_with("A new graphics driver is installed. Until you restart, games"));
        assert!(!driver.says(false).contains("kernel") && !both.says(false).contains(GOES_ON));
        let both_new = "The update replaced the kernel, the core of the system, and the graphics driver. Until you restart, games";
        assert!(both.says(false).starts_with(both_new), "{}", both.says(false));
        assert_eq!(both.words(), ["kernel:7.3", "driver:620.90"]);
        // the repair decides which kernel starts next
        for wanted in [kernel, driver, both] {
            let says = wanted.says(true);
            assert!(says.ends_with(" The update also left something to repair. Do that first, then restart."), "{says}");
            assert!(!says.contains(GOES_ON), "{says}");
        }
    }
}
