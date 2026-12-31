//! The desktop around the processes: the compositor's windows (yggdrasil-wm: its control socket, no program per
//! question) and the apps' names and icons from their menu entries.

use crate::procs::Window;
use std::collections::HashMap;
use std::path::PathBuf;

/// The windows that are shown and belong to a process.
pub fn from_wm(windows: Vec<yggdrasil_wm::Window>) -> Vec<Window> {
    windows
        .into_iter()
        .filter(|w| w.mapped)
        .filter_map(|w| Some(Window { address: w.id, pid: w.pid?, class: w.class, title: w.title }))
        .collect()
}

pub fn windows() -> Vec<Window> {
    yggdrasil_wm::Desk::detect().map(|d| from_wm(d.windows())).unwrap_or_default()
}

/// Asks a window to close, as its close button would (the app may ask to save first).
pub fn close_window(addr: &str) -> bool {
    yggdrasil_wm::Desk::detect().is_some_and(|d| d.close_window(addr))
}

/// Brings a window to the front.
pub fn focus_window(addr: &str) -> bool {
    yggdrasil_wm::Desk::detect().is_some_and(|d| d.focus_window(addr))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppInfo {
    pub name: String,
    pub icon: String,
}

/// Menu entries by every name a window class may match: the file's name, StartupWMClass and the program's name.
#[derive(Default)]
pub struct Apps {
    by_key: HashMap<String, AppInfo>,
}

/// The names a menu entry is known by, each with whether it is sure: the file's name and its window class are; so is a Steam
/// game's window class (`steam_app_N`, from its shortcut's `steam://rungameid/N`). The program's name only fills a gap: every
/// Steam game's shortcut runs `steam`, and must not take Steam's own entry's place.
fn entry_keys(id: &str, m: &HashMap<String, String>) -> Vec<(String, bool)> {
    let mut keys = vec![(id.to_lowercase(), true)];
    if let Some(w) = m.get("StartupWMClass") {
        keys.push((w.to_lowercase(), true));
    }
    if let Some(exec) = m.get("Exec") {
        let game = exec.split_whitespace().find_map(|w| w.trim_matches('"').strip_prefix("steam://rungameid/").map(str::to_string));
        match game {
            Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => keys.push((format!("steam_app_{n}"), true)),
            _ => {
                if let Some(prog) = exec.split_whitespace().find(|w| !w.contains('=') && *w != "env") {
                    keys.push((prog.rsplit('/').next().unwrap_or(prog).to_lowercase(), false));
                }
            }
        }
    }
    if let Some(last) = id.rsplit('.').next() {
        keys.push((last.to_lowercase(), false));
    }
    keys
}

impl Apps {
    pub fn load() -> Apps {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
        let mut dirs = vec![
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/var/lib/flatpak/exports/share/applications"),
            data.join("flatpak/exports/share/applications"),
            data.join("applications"),
        ];
        dirs.dedup();
        let mut a = Apps::default();
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let Some(id) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".desktop")) else { continue };
                let Ok(t) = std::fs::read_to_string(&p) else { continue };
                a.add(id, &t);
            }
        }
        a
    }

    /// Later entries (yours) win over earlier ones (the system's) of the same key.
    pub fn add(&mut self, id: &str, text: &str) {
        let m = crate::startup::parse_desktop(text);
        if m.get("Type").is_some_and(|t| t != "Application") {
            return;
        }
        let Some(name) = m.get("Name").cloned() else { return };
        let info = AppInfo { name, icon: m.get("Icon").cloned().unwrap_or_default() };
        for (k, sure) in entry_keys(id, &m) {
            if sure || !self.by_key.contains_key(&k) {
                self.by_key.insert(k, info.clone());
            }
        }
    }

    pub fn find(&self, class: &str) -> Option<&AppInfo> {
        if class.is_empty() {
            return None;
        }
        let c = class.to_lowercase();
        self.by_key
            .get(&c)
            .or_else(|| self.by_key.get(c.rsplit('.').next().unwrap_or(&c)))
            .or_else(|| self.by_key.get(c.trim_end_matches("-stable")))
    }

    /// The menu entry for a window class, or else for the program's file name.
    pub fn find_for(&self, class: &str, exe: &str) -> Option<&AppInfo> {
        self.find(class).or_else(|| self.find(exe.rsplit('/').next().unwrap_or(exe)))
    }

    /// The app of this name.
    pub fn named(&self, name: &str) -> Option<&AppInfo> {
        self.by_key.values().find(|a| a.name == name)
    }

    /// An app's name for its window class or program, where a menu entry knows either.
    pub fn known(&self, class: &str, exe: &str) -> Option<String> {
        match yggdrasil_conf::guest::of(class) {
            Some((guest, _)) => Some(format!("{guest} (Limbo guest)")),
            None => self.find_for(class, exe).map(|a| a.name.clone()),
        }
    }

    /// The same, or the class itself, tidied, when no menu entry knows either.
    pub fn name(&self, class: &str, title: &str, exe: &str) -> String {
        if let Some(name) = self.known(class, exe) {
            return name;
        }
        let last = class.rsplit('.').next().unwrap_or(class);
        if last.is_empty() {
            return title.to_string();
        }
        let mut c = last.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steam_games_shortcut_names_its_game_and_leaves_steam_alone() {
        let mut a = Apps::default();
        a.add("steam", "[Desktop Entry]\nType=Application\nName=Steam\nExec=/usr/bin/steam %U\nIcon=steam\n");
        // yours, read after the system's: each runs the steam program
        a.add(
            "Plague Inc Evolved",
            "[Desktop Entry]\nType=Application\nName=Plague Inc: Evolved\nExec=steam steam://rungameid/246620\nIcon=steam_icon_246620\n",
        );
        a.add(
            "Fallout 4",
            "[Desktop Entry]\nType=Application\nName=Fallout 4\nExec=steam steam://rungameid/377160\nIcon=steam_icon_377160\n",
        );
        assert_eq!(a.name("steam", "Steam", "/usr/lib/steam/steam"), "Steam");
        assert_eq!(a.name("steam_app_377160", "Fallout4", "/x/Fallout4.exe"), "Fallout 4");
        assert_eq!(a.find("steam_app_377160").map(|i| i.icon.as_str()), Some("steam_icon_377160"));
        assert_eq!(a.name("steam_app_246620", "", ""), "Plague Inc: Evolved");
        // a guest of Limbo's: whichever program shows its windows here
        assert_eq!(a.name("guest/lab/green", "lab: Steam", "/usr/bin/steam"), "lab (Limbo guest)");
    }

    #[test]
    fn clients() {
        // the compositor's `clients` lines: id, app id, title, place, size, workspace, states, output, process id (0: not known)
        let lines = ["21\tcode\tmain.rs\t0,0\t800x600\t1\t-\tDP-1\t1234", "22\ty\t\t0,0\t800x600\t1\t-\tDP-1\t0", "nope"];
        let w = from_wm(lines.iter().filter_map(|l| yggdrasil_wm::own::parse_client(l)).collect());
        assert_eq!(w.len(), 1, "a window whose process is not known is none of a process's");
        assert_eq!((w[0].pid, w[0].class.as_str(), w[0].address.as_str()), (1234, "code", "21"));
    }

    #[test]
    fn names_from_menu_entries() {
        let mut a = Apps::default();
        a.add(
            "code",
            "[Desktop Entry]\nType=Application\nName=Visual Studio Code\nExec=/usr/bin/code %F\nIcon=vscode\nStartupWMClass=Code\n",
        );
        a.add("com.mitchellh.ghostty", "[Desktop Entry]\nType=Application\nName=Ghostty\nExec=ghostty\nIcon=com.mitchellh.ghostty\n");
        a.add("vivaldi-stable", "[Desktop Entry]\nType=Application\nName=Vivaldi\nExec=/usr/bin/vivaldi-stable %U\n");
        a.add("link", "[Desktop Entry]\nType=Link\nName=Web\n");
        assert_eq!(a.name("Code", "", ""), "Visual Studio Code");
        assert_eq!(
            a.name("com.microsoft.VSCode", "", "/usr/share/code/code"),
            "Visual Studio Code",
            "by the program when the class is unknown"
        );
        assert_eq!(a.name("com.mitchellh.ghostty", "", ""), "Ghostty");
        assert_eq!(a.name("vivaldi-stable", "", ""), "Vivaldi");
        // a web app's window has a class made from its address: a list may show it, the record takes only a name that is known
        let (web, exe) = ("vivaldi-docs.example.com__document_d_ID-Default", "/opt/vivaldi/vivaldi-bin");
        assert_eq!((a.name(web, "", exe).as_str(), a.known(web, exe)), ("Com__document_d_ID-Default", None));
        assert_eq!(a.known("Code", "").as_deref(), Some("Visual Studio Code"));
        assert_eq!(a.find("Code").unwrap().icon, "vscode");
        assert_eq!(a.name("org.example.thing", "", ""), "Thing");
        assert_eq!(a.name("", "A title", ""), "A title");
        assert!(a.find("link").is_none(), "only applications");
    }
}
