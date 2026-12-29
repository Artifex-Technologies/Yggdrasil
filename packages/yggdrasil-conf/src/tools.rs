//! ~/.config/yggdrasil/tools.conf: the small built-in helpers in the spirit of PowerToys (Find my mouse, ...), written by Settings and
//! read by the panel. Plain `key = value` lines; the color picker keeps its own there too, so only the line that changed is written.

use std::path::PathBuf;

use crate::conffile::{self, Setting};

const HEAD: &str = "# Yggdrasil's tools (Settings > Peripherals > Mouse)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolsConf {
    /// Find my mouse: pressing Ctrl twice puts a spotlight on the pointer.
    pub find_mouse: bool,
}

impl Default for ToolsConf {
    fn default() -> Self {
        ToolsConf { find_mouse: true }
    }
}

fn yes(v: &str) -> bool {
    !matches!(v, "no" | "false" | "off" | "0")
}

impl ToolsConf {
    pub fn path() -> PathBuf {
        crate::dirs::config().join("tools.conf")
    }

    pub fn parse(text: &str) -> ToolsConf {
        let mut c = ToolsConf::default();
        for line in text.lines() {
            let t = line.split('#').next().unwrap_or("").trim();
            if let Some(("find_mouse", v)) = t.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                c.find_mouse = yes(v);
            }
        }
        c
    }

    pub fn load() -> ToolsConf {
        Self::parse(&conffile::text(&Self::path()))
    }

    fn setting(&self) -> Setting {
        ("find_mouse", if self.find_mouse { "yes" } else { "no" }.into())
    }

    pub fn save(&self) -> std::io::Result<()> {
        set(self.setting())
    }
}

/// Writes one tool's setting: all other lines of the file stay (conffile.rs).
pub fn set(setting: Setting) -> std::io::Result<()> {
    conffile::change(&ToolsConf::path(), |old| with(old, &setting))
}

fn with(old: &[u8], setting: &Setting) -> Vec<u8> {
    conffile::set(old, HEAD, std::slice::from_ref(setting), |k| k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_by_default_and_other_lines_are_kept() {
        assert!(ToolsConf::parse("").find_mouse);
        let old = "# a note\nfind_mouse = no\n\nzones = 3 # mine\n";
        assert!(!ToolsConf::parse(old).find_mouse);
        let new = with(old.as_bytes(), &ToolsConf { find_mouse: true }.setting());
        assert_eq!(String::from_utf8(new).unwrap(), old.replace("= no", "= yes"));
        let new = String::from_utf8(with(b"", &ToolsConf { find_mouse: false }.setting())).unwrap();
        assert!(new.starts_with(HEAD) && !ToolsConf::parse(&new).find_mouse, "{new}");
    }
}
