//! How older programs (X11 ones) are drawn on a screen that is scaled: `~/.config/yggdrasil/xwayland.conf`, written by Settings >
//! Displays and read by the compositor.
//!
//! `stretch = false` (or no such file): at the screen's own resolution, sharp; a program that knows nothing of scaling is small.
//! `stretch = true`: at the desktop's size and then enlarged: every program has its usual size, but is soft, and a game is offered
//! only the scaled-down resolution.

use crate::conffile;
use std::path::PathBuf;

const HEAD: &str = "# How older (X11) programs are drawn on a scaled screen. Written by Settings > Displays.";

pub fn path() -> PathBuf {
    crate::dirs::config().join("xwayland.conf")
}

pub fn parse_stretch(text: &str) -> bool {
    let of = |l: &str| l.split('#').next().and_then(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim() == "true"));
    text.lines().filter_map(of).any(|(k, v)| k == "stretch" && v)
}

pub fn stretch() -> bool {
    parse_stretch(&conffile::text(&path()))
}

fn written(old: &[u8], on: bool) -> Vec<u8> {
    conffile::set(old, HEAD, &[("stretch", on.to_string())], |k| k)
}

pub fn set_stretch(on: bool) -> std::io::Result<()> {
    conffile::change(&path(), |old| written(old, on))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretch_is_read_and_written() {
        assert!(parse_stretch("# old way\nstretch = true\n"));
        assert!(!parse_stretch("stretch = false\n# stretch = true\n"));
        assert!(!parse_stretch(""));
        for (old, on) in [("", true), ("stretch = true\n", false), ("# mine\nstretch = false\nstretch = false\nother = 1", true)] {
            let new = String::from_utf8(written(old.as_bytes(), on)).unwrap();
            assert_eq!(parse_stretch(&new), on, "{new}");
            assert!(old.lines().filter(|l| !l.starts_with("stretch")).all(|l| new.contains(l)), "{new}");
            assert_eq!(new.lines().filter(|l| l.starts_with("stretch")).count(), 1, "{new}");
        }
    }
}
