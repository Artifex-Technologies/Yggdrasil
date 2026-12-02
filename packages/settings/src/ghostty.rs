//! Ghostty's font. Ghostty uses its own built-in font unless its settings name one (`font-family`), so the system's code font
//! reaches it only when you choose so on Settings > Appearance > Fonts > Code and terminals ("Use in Ghostty"); nothing is
//! written otherwise.
//!
//! Ghostty reads `config` and then `config.ghostty` in `$XDG_CONFIG_HOME/ghostty` (both when both are there). `font-family` may
//! be given more than once: the first is the font, the others fall-backs for letters it lacks; an empty value
//! (`font-family = ""`) clears the list. Setting the font changes one line only: the one that names the font in use, else a
//! new line at the end of the last file read (config.ghostty, made when neither file is there). Every other line, the files'
//! permissions and a link to a file elsewhere (dotfiles) stay as they were.

use std::io;
use std::path::{Path, PathBuf};

/// Ghostty's folder: `$XDG_CONFIG_HOME/ghostty`.
pub fn dir() -> PathBuf {
    crate::sys::config_dir().join("ghostty")
}

/// Its settings files, in the order Ghostty reads them.
pub fn files(dir: &Path) -> [PathBuf; 2] {
    [dir.join("config"), dir.join("config.ghostty")]
}

/// A line's key and value when it sets something (not a comment or an empty line); quotes around the value taken off.
fn setting(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let (k, v) = t.split_once('=')?;
    let v = v.trim();
    Some((k.trim(), v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v)))
}

/// Where the font Ghostty uses is named: the file (an index into `files`), the line's index (`split_inclusive('\n')`) and the
/// family. None: no font is named, so Ghostty uses its own.
fn named(texts: &[Option<String>]) -> Option<(usize, usize, String)> {
    let mut first = None;
    for (f, text) in texts.iter().enumerate() {
        for (i, line) in text.iter().flat_map(|t| t.split_inclusive('\n')).enumerate() {
            match setting(line) {
                Some(("font-family", "")) => first = None,
                Some(("font-family", v)) if first.is_none() => first = Some((f, i, v.to_string())),
                _ => {}
            }
        }
    }
    first
}

fn read(dir: &Path) -> io::Result<Vec<Option<String>>> {
    files(dir)
        .iter()
        .map(|p| match std::fs::read_to_string(p) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        })
        .collect()
}

/// The font Ghostty's settings name (None: its own built-in font).
pub fn font(dir: &Path) -> Option<String> {
    named(&read(dir).ok()?).map(|(_, _, family)| family)
}

/// `text` with Ghostty's font set to `family`: line `at` replaced (its line ending kept), or a line added at the end.
fn with_font(text: &str, at: Option<usize>, family: &str) -> String {
    let line = format!("font-family = {family}");
    let Some(at) = at else {
        let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
        return format!("{text}{gap}{line}\n");
    };
    text.split_inclusive('\n')
        .enumerate()
        .map(|(i, l)| {
            if i != at {
                return l.to_string();
            }
            let ending = &l[l.trim_end_matches(['\r', '\n']).len()..];
            format!("{line}{ending}")
        })
        .collect()
}

/// Writes `text` to `path` whole: a new file renamed over the old one, with the old one's permissions; through a link, the
/// file it points to (so the link stays).
fn write(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let real = if path.is_symlink() { std::fs::canonicalize(path)? } else { path.to_path_buf() };
    let mode = std::fs::metadata(&real).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o644);
    let folder = real.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no folder"))?;
    std::fs::create_dir_all(folder)?;
    let name = real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = folder.join(format!(".{name}.yggdrasil-{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let written = f
        .write_all(text.as_bytes())
        .and_then(|_| f.set_permissions(std::fs::Permissions::from_mode(mode)))
        .and_then(|_| f.sync_all())
        .and_then(|_| std::fs::rename(&tmp, &real));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Sets Ghostty's font to `family` (one of the code fonts); returns the file written.
pub fn set_font(dir: &Path, family: &str) -> io::Result<PathBuf> {
    if family.trim().is_empty() || family.contains(['\n', '\r', '"']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a font's name"));
    }
    let texts = read(dir)?;
    let paths = files(dir);
    let (f, at) = match named(&texts) {
        Some((f, at, _)) => (f, Some(at)),
        // after everything Ghostty reads, so no later empty value clears it
        None => (texts.iter().rposition(Option::is_some).unwrap_or(1), None),
    };
    write(&paths[f], &with_font(texts[f].as_deref().unwrap_or(""), at, family))?;
    Ok(paths[f].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ygg-ghostty-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn at(d: &Path, name: &str) -> String {
        std::fs::read_to_string(d.join(name)).unwrap()
    }

    #[test]
    fn no_file_is_ghosttys_own_font_and_setting_it_makes_config_ghostty() {
        let d = scratch("none");
        let g = d.join("ghostty");
        assert_eq!(font(&g), None);
        assert_eq!(set_font(&g, "Atkinson Hyperlegible Mono").unwrap(), g.join("config.ghostty"));
        assert_eq!(at(&g, "config.ghostty"), "font-family = Atkinson Hyperlegible Mono\n");
        assert!(!g.join("config").exists());
        assert_eq!(font(&g).as_deref(), Some("Atkinson Hyperlegible Mono"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(g.join("config.ghostty")).unwrap().permissions().mode() & 0o777, 0o644);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_the_font_family_line_changes() {
        let d = scratch("replace");
        let before =
            "# my terminal\ntheme = Yggdrasil\nfont-family-bold = Hack Bold\n  font-family = \"Hack\"\nfont-family = Noto Color Emoji\n\
                      # font-family = Old\nfont-size = 13\nkeybind = ctrl+z=close_surface\n";
        std::fs::write(d.join("config.ghostty"), before).unwrap();
        assert_eq!(font(&d).as_deref(), Some("Hack"));
        set_font(&d, "OpenDyslexicMono").unwrap();
        // the first font-family line only: the fall-back after it, the bold font, the comment and the rest as they were
        assert_eq!(at(&d, "config.ghostty"), before.replace("  font-family = \"Hack\"\n", "font-family = OpenDyslexicMono\n"));
        assert_eq!(font(&d).as_deref(), Some("OpenDyslexicMono"));
        // again: the same line, nothing added
        set_font(&d, "Noto Sans Mono").unwrap();
        assert_eq!(at(&d, "config.ghostty").lines().filter(|l| l.starts_with("font-family =")).count(), 2);
        assert_eq!(font(&d).as_deref(), Some("Noto Sans Mono"));
        // Windows line endings and no ending at the end are kept
        std::fs::write(d.join("config.ghostty"), "a = 1\r\nfont-family = Hack\r\nb = 2").unwrap();
        set_font(&d, "Lexend Mono").unwrap();
        assert_eq!(at(&d, "config.ghostty"), "a = 1\r\nfont-family = Lexend Mono\r\nb = 2");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_without_a_font_gets_one_line_at_its_end() {
        let d = scratch("append");
        std::fs::write(d.join("config"), "theme = Yggdrasil\nfont-size = 13").unwrap();
        assert_eq!(font(&d), None);
        assert_eq!(set_font(&d, "Atkinson Hyperlegible Mono").unwrap(), d.join("config"));
        assert_eq!(at(&d, "config"), "theme = Yggdrasil\nfont-size = 13\nfont-family = Atkinson Hyperlegible Mono\n");
        assert!(!d.join("config.ghostty").exists(), "the file that is there, not a new one");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn both_files_are_read_in_ghosttys_order() {
        let d = scratch("both");
        // the older name is read first, so its font is the font; config.ghostty's is a fall-back
        std::fs::write(d.join("config"), "font-family = Hack\n").unwrap();
        std::fs::write(d.join("config.ghostty"), "font-family = JetBrains Mono\n").unwrap();
        assert_eq!(font(&d).as_deref(), Some("Hack"));
        assert_eq!(set_font(&d, "Atkinson Hyperlegible Mono").unwrap(), d.join("config"));
        assert_eq!(at(&d, "config.ghostty"), "font-family = JetBrains Mono\n");
        // an empty value clears what came before: the font is the one named after it
        std::fs::write(d.join("config.ghostty"), "font-family = \"\"\nfont-family = JetBrains Mono\n").unwrap();
        assert_eq!(font(&d).as_deref(), Some("JetBrains Mono"));
        assert_eq!(set_font(&d, "Noto Sans Mono").unwrap(), d.join("config.ghostty"));
        assert_eq!(at(&d, "config.ghostty"), "font-family = \"\"\nfont-family = Noto Sans Mono\n");
        assert_eq!(at(&d, "config"), "font-family = Atkinson Hyperlegible Mono\n");
        // cleared and nothing named after it: a line after the clearing one, in the last file
        std::fs::write(d.join("config.ghostty"), "font-family =\n").unwrap();
        assert_eq!(font(&d), None);
        set_font(&d, "Noto Sans Mono").unwrap();
        assert_eq!(at(&d, "config.ghostty"), "font-family =\nfont-family = Noto Sans Mono\n");
        assert_eq!(font(&d).as_deref(), Some("Noto Sans Mono"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_linked_file_is_written_where_it_is() {
        let d = scratch("link");
        let (dotfiles, g) = (d.join("dotfiles"), d.join("ghostty"));
        std::fs::create_dir_all(&dotfiles).unwrap();
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(dotfiles.join("ghostty.conf"), "font-family = Hack\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dotfiles.join("ghostty.conf"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(dotfiles.join("ghostty.conf"), g.join("config.ghostty")).unwrap();
        set_font(&g, "Atkinson Hyperlegible Mono").unwrap();
        assert!(std::fs::symlink_metadata(g.join("config.ghostty")).unwrap().file_type().is_symlink(), "the link stays");
        assert_eq!(at(&dotfiles, "ghostty.conf"), "font-family = Atkinson Hyperlegible Mono\n");
        assert_eq!(std::fs::metadata(dotfiles.join("ghostty.conf")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&dotfiles).unwrap().count(), 1, "no temporary file left");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_a_fonts_name_is_written() {
        let d = scratch("bad");
        for bad in ["", "  ", "A\nkeybind = x", "A\"B", "A\rB"] {
            assert!(set_font(&d, bad).is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
