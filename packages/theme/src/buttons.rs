//! The minimize, maximize and close buttons that GTK 3, GTK 4 and libadwaita programs draw themselves, in the look of the
//! desktop's layout (Settings > Appearance > Layout): traffic lights in the macOS-style one, Windows 11's glyphs in the
//! Windows-style one, both as Yggdrasil's own apps draw them (yggdrasil-ui's `chrome`). Only a stylesheet can say it, so the
//! rules (buttons/*.css) are a part of its own in ~/.config/gtk-3.0/gtk.css and gtk-4.0/gtk.css, between two marks. High
//! contrast (Settings > Accessibility) adds its own rules.
//!
//! `ygg-theme buttons` writes that part and nothing else: Settings runs it when the layout or high contrast changes, the
//! session before it starts any program (so an account from before this gets it at its first sign-in). A program reads its
//! stylesheet once, when it starts.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use yggdrasil_conf::{DesktopLayout, PanelConf};

const BEGIN: &str = "/* --- window buttons, written by ygg-theme --- */\n";
const END: &str = "/* --- end of the window buttons --- */\n";
/// What stands above it in a stylesheet is Yggdrasil's, what stands below it the person's.
pub const YOURS: &str = "/* --- yours below this line --- */";

/// GTK's versions, as their folders in ~/.config are named.
pub const VERSIONS: [&str; 2] = ["gtk-3.0", "gtk-4.0"];

/// The buttons' part for GTK `ver`, with its marks.
pub fn part(ver: &str, layout: DesktopLayout, high_contrast: bool) -> String {
    let (rules, contrast) = match (ver, layout) {
        ("gtk-3.0", DesktopLayout::MacOs) => (include_str!("buttons/gtk3_macos.css"), include_str!("buttons/gtk3_macos_contrast.css")),
        ("gtk-3.0", DesktopLayout::Windows) => {
            (include_str!("buttons/gtk3_windows.css"), include_str!("buttons/gtk3_windows_contrast.css"))
        }
        (_, DesktopLayout::MacOs) => (include_str!("buttons/gtk4_macos.css"), include_str!("buttons/gtk4_macos_contrast.css")),
        (_, DesktopLayout::Windows) => (include_str!("buttons/gtk4_windows.css"), include_str!("buttons/gtk4_windows_contrast.css")),
    };
    format!("{BEGIN}{rules}{}{END}", if high_contrast { contrast } else { "" })
}

/// The part for GTK `ver` in the layout and contrast chosen (panel.conf).
pub fn chosen(ver: &str) -> String {
    let c = PanelConf::load();
    part(ver, c.layout, c.high_contrast)
}

fn find(text: &[u8], what: &str) -> Option<usize> {
    text.windows(what.len()).position(|w| w == what.as_bytes())
}

/// Where the part is in a stylesheet: from its first mark to the end of its second. A mark without its other one is none.
fn place(text: &[u8]) -> Option<std::ops::Range<usize>> {
    let end = find(text, END)?;
    let begin = text[..end].windows(BEGIN.len()).rposition(|w| w == BEGIN.as_bytes())?;
    Some(begin..end + END.len())
}

/// `text` with `part` in place of the one it has; without one, above the person's own rules (which come later, so they win),
/// or at the end of a file that is all the person's. Every other byte stays.
pub fn with_part(text: &[u8], part: &str) -> Vec<u8> {
    let (before, after) = match (place(text), find(text, YOURS)) {
        (Some(r), _) => (&text[..r.start], &text[r.end..]),
        (None, Some(i)) => text.split_at(i),
        (None, None) => (text, &[][..]),
    };
    let newline: &[u8] = if before.is_empty() || before.ends_with(b"\n") { b"" } else { b"\n" };
    [before, newline, part.as_bytes(), after].concat()
}

/// A stylesheet's text without the part.
pub fn without_part(text: &str) -> String {
    match place(text.as_bytes()) {
        Some(r) => format!("{}{}", &text[..r.start], &text[r.end..]),
        None => text.to_string(),
    }
}

/// The file `path` is, its links followed, when it lies in the settings folder `config` (one that is not there yet too); None
/// when a link leads out of it or to nothing, or when it is no plain file.
pub fn inside(config: &Path, path: &Path) -> Option<PathBuf> {
    let config = config.canonicalize().ok()?;
    let real = match fs::symlink_metadata(path) {
        Ok(_) => path.canonicalize().ok().filter(|p| p.is_file())?,
        Err(_) => path.parent()?.canonicalize().ok()?.join(path.file_name()?),
    };
    real.starts_with(&config).then_some(real)
}

/// Writes `path` in one step (a file beside it, renamed over it), with the permissions it had.
pub fn replace(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".ygg-{}", std::process::id()));
    let new = path.with_file_name(name);
    let done = (|| {
        let mut f = fs::File::create_new(&new)?;
        if let Ok(m) = fs::metadata(path) {
            f.set_permissions(m.permissions())?;
        }
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&new, path)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done
}

/// Writes the part into both stylesheets where it is not there already as it should be; the files it left alone, and why.
pub fn write(config: &Path) -> Vec<String> {
    let mut left = vec![];
    for ver in VERSIONS {
        let path = config.join(ver).join("gtk.css");
        let _ = fs::create_dir_all(config.join(ver));
        let Some(real) = inside(config, &path) else {
            left.push(format!("{}: left alone, it is not a file in the settings folder", path.display()));
            continue;
        };
        let old = match fs::read(&real) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => {
                left.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        let new = with_part(&old, &chosen(ver));
        if new != old {
            if let Err(e) = replace(&real, &new) {
                left.push(format!("{}: {e}", path.display()));
            }
        }
    }
    left
}
