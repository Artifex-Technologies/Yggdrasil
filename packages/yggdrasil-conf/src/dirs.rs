//! Where Yggdrasil keeps its files: `~/.config/yggdrasil`, `~/.local/share/yggdrasil`, `~/.local/state/yggdrasil`, `~/.cache/yggdrasil`
//! for the user (XDG variables respected), `/etc/yggdrasil` and `/usr/share/yggdrasil` for the system. Every program asks here instead
//! of building paths itself, so the desktop has one set of folders whichever operating system it runs on.
//!
//! Before the desktop had its own name its files lived under `labyrinth`. `migrate` moves the desktop's own files from there once (the
//! operating system's files, such as an assistant's settings, stay where they are).

use std::path::{Path, PathBuf};

const NAME: &str = "yggdrasil";

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(fallback))
}

static MIGRATED: std::sync::Once = std::sync::Once::new();

/// The first time any folder is asked for, the old files are moved (see `migrate`); no program has to remember to do it.
fn ready() {
    MIGRATED.call_once(migrate);
}

/// The text of an ordinary file. (The lock screen reads some of them before it locks: opening a pipe would keep it waiting.)
pub fn text(path: &Path) -> std::io::Result<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    std::io::read_to_string(file)
}

pub fn config() -> PathBuf {
    ready();
    raw_config()
}
pub fn data() -> PathBuf {
    ready();
    xdg("XDG_DATA_HOME", ".local/share").join(NAME)
}
pub fn state() -> PathBuf {
    ready();
    xdg("XDG_STATE_HOME", ".local/state").join(NAME)
}
pub fn cache() -> PathBuf {
    ready();
    xdg("XDG_CACHE_HOME", ".cache").join(NAME)
}

fn raw_config() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join(NAME)
}
/// System-wide settings an administrator or the operating system sets.
pub fn system_config() -> PathBuf {
    PathBuf::from("/etc").join(NAME)
}
/// Files the packages ship.
pub fn system_data() -> PathBuf {
    PathBuf::from("/usr/share").join(NAME)
}

/// Where Yggdrasil's compositor keeps X11 windows' own icons (`_NET_WM_ICON`), one PNG for each window class, for the dock's
/// windows that no desktop entry matches: the runtime folder's `yggdrasil-window-icons` (gone at log-out). None without
/// XDG_RUNTIME_DIR.
pub fn window_icons() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).map(|r| r.join("yggdrasil-window-icons"))
}

/// The file name of a window class's icon there (`CLASS.png`); None for a class that is not a plain name (empty, a path,
/// hidden, control characters, longer than 200 bytes): its icon is not kept.
pub fn window_icon_file(class: &str) -> Option<String> {
    let plain = !class.is_empty()
        && class.len() <= 200
        && !class.starts_with('.')
        && !class.contains('/')
        && !class.chars().any(|c| c.is_control());
    plain.then(|| format!("{class}.png"))
}

/// The desktop's own files in the old `labyrinth` folders, by folder: (config, data, state, cache).
const OLD: [(&str, &[&str]); 4] = [
    (
        "XDG_CONFIG_HOME",
        &[
            "panel.conf",
            "idle.conf",
            "lock.conf",
            "dock",
            "wallpaper",
            "workspaces.conf",
            "shortcuts.conf",
            "tools.conf",
            "weather.json",
            "market",
        ],
    ),
    ("XDG_DATA_HOME", &["calculator-history.json", "weather", "market", "fylgja", "wallpapers"]),
    ("XDG_STATE_HOME", &["notifications.json", "idle.log", "colors.txt"]),
    ("XDG_CACHE_HOME", &["lock-previews", "market", "fylgja"]),
];

fn old_and_new(var: &str) -> (PathBuf, PathBuf) {
    let base = match var {
        "XDG_CONFIG_HOME" => xdg(var, ".config"),
        "XDG_DATA_HOME" => xdg(var, ".local/share"),
        "XDG_STATE_HOME" => xdg(var, ".local/state"),
        _ => xdg(var, ".cache"),
    };
    (base.join("labyrinth"), base.join(NAME))
}

/// Which list of old files the marker records: raised when a file is added to `OLD`, so systems that already moved catch up.
const MIGRATION: &str = "2";

/// Moves the desktop's own files from the old folders, once (a marker in the new config folder records it). Safe to call from every
/// program at start: a file already in the new place is never overwritten, and a move is a rename (all or nothing).
pub fn migrate() {
    // renamed apps in the dock: every time (cheap, and harmless when there is nothing to rename), so a run that missed it catches up
    rename_apps_in(&raw_config().join("dock"));
    let marker = raw_config().join(".moved-from-labyrinth");
    if std::fs::read_to_string(&marker).is_ok_and(|t| t.lines().next() == Some(MIGRATION)) {
        return;
    }
    for (var, names) in OLD {
        let (old, new) = old_and_new(var);
        for n in names {
            move_one(&old.join(n), &new.join(n));
        }
    }
    rename_apps_in(&raw_config().join("dock"));
    if std::fs::create_dir_all(raw_config()).is_ok() {
        let _ = std::fs::write(&marker, format!("{MIGRATION}\nThe desktop's own files were moved here from the old labyrinth folders.\n"));
    }
}

/// The desktop's apps got new desktop ids with the rename; a list of pinned apps (one id per line) is updated to them.
const RENAMED_APPS: [(&str, &str); 4] = [
    ("labyrinth-settings", "yggdrasil-settings"),
    ("labyrinth-market", "agora"),
    ("labyrinth-calculator", "yggdrasil-calculator"),
    ("labyrinth-keyring-sync", "yggdrasil-keyring-sync"),
];

fn rename_apps_in(list: &Path) {
    let Ok(text) = std::fs::read_to_string(list) else { return };
    let new: Vec<String> = text
        .lines()
        .map(|l| {
            let id = l.trim().trim_end_matches(".desktop");
            RENAMED_APPS.iter().find(|(old, _)| *old == id).map(|(_, n)| n.to_string()).unwrap_or_else(|| l.to_string())
        })
        .collect();
    let out = new.join("\n") + if text.ends_with('\n') { "\n" } else { "" };
    if out != text {
        let _ = std::fs::write(list, out);
    }
}

fn move_one(from: &Path, to: &Path) {
    if !from.exists() || to.exists() {
        return;
    }
    if let Some(parent) = to.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let _ = std::fs::rename(from, to);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_ordinary_file_is_read() {
        let d = std::env::temp_dir().join(format!("ygg-dirs-text-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("file"), "design = zen\n").unwrap();
        assert_eq!(text(&d.join("file")).unwrap(), "design = zen\n");
        let pipe = std::ffi::CString::new(d.join("pipe").to_str().unwrap()).unwrap();
        // SAFETY: a path that ends in a zero, read only during the call
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        for other in [d.join("pipe"), d.clone(), d.join("nothing")] {
            assert!(text(&other).is_err(), "{other:?}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_window_class_names_its_icon_only_when_it_is_a_plain_name() {
        assert_eq!(window_icon_file("winecfg.exe").as_deref(), Some("winecfg.exe.png"));
        assert_eq!(window_icon_file("Some Program").as_deref(), Some("Some Program.png"));
        for bad in ["", "../x", "a/b", ".hidden", "tab\there", &"x".repeat(201)] {
            assert_eq!(window_icon_file(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn moves_the_desktops_files_once_and_leaves_the_rest() {
        let d = std::env::temp_dir().join(format!("ygg-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (cfg, data, state, cache) = (d.join("c"), d.join("d"), d.join("s"), d.join("k"));
        std::env::set_var("XDG_CONFIG_HOME", &cfg);
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("XDG_STATE_HOME", &state);
        std::env::set_var("XDG_CACHE_HOME", &cache);
        std::fs::create_dir_all(cfg.join("labyrinth/market")).unwrap();
        std::fs::write(cfg.join("labyrinth/panel.conf"), "dock_icon = 50\n").unwrap();
        std::fs::write(cfg.join("labyrinth/dock"), "minos\nlabyrinth-settings.desktop\nvivaldi-stable\nlabyrinth-market\n").unwrap();
        std::fs::write(cfg.join("labyrinth/sarina.env"), "OS file\n").unwrap();
        std::fs::write(cfg.join("labyrinth/market/repos.json"), "[]").unwrap();
        std::fs::create_dir_all(state.join("labyrinth")).unwrap();
        std::fs::write(state.join("labyrinth/notifications.json"), "[]").unwrap();
        // a file already in the new place wins
        std::fs::create_dir_all(cfg.join("yggdrasil")).unwrap();
        std::fs::write(cfg.join("labyrinth/idle.conf"), "old").unwrap();
        std::fs::write(cfg.join("yggdrasil/idle.conf"), "new").unwrap();
        migrate();
        assert_eq!(std::fs::read_to_string(config().join("panel.conf")).unwrap(), "dock_icon = 50\n");
        assert!(config().join("market/repos.json").exists());
        assert_eq!(std::fs::read_to_string(config().join("dock")).unwrap(), "minos\nyggdrasil-settings\nvivaldi-stable\nagora\n");
        assert!(super::state().join("notifications.json").exists());
        assert!(cfg.join("labyrinth/sarina.env").exists(), "the operating system's file stays");
        assert!(!config().join("sarina.env").exists());
        assert_eq!(std::fs::read_to_string(config().join("idle.conf")).unwrap(), "new");
        // once: a file put back in the old place later is left alone
        std::fs::write(cfg.join("labyrinth/workspaces.conf"), "x").unwrap();
        migrate();
        assert!(cfg.join("labyrinth/workspaces.conf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
