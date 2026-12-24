//! What the boot screen needs, kept in one place so the installer can share it with Settings: the mkinitcpio drop-ins that put
//! Plymouth in the start-up image (Settings writes them on the boot screen's first use) and the operating system's own
//! animation (`os_theme`). The drop-ins are shell, sourced by mkinitcpio: each adds what it needs
//! once and leaves a list that already has it alone.

use std::io;
use std::path::Path;

pub const DROPIN_TEXT: &str = r#"# Yggdrasil (Settings > Appearance > Boot screen): Plymouth shows the boot screen. Added after "kms" (or "udev").
if [[ " ${HOOKS[*]} " != *" plymouth "* ]]; then
  _ygg_hooks=()
  _ygg_done=0
  for _h in "${HOOKS[@]}"; do
    _ygg_hooks+=("$_h")
    if [[ $_ygg_done == 0 && ( $_h == kms || $_h == sd-vconsole ) ]]; then _ygg_hooks+=(plymouth); _ygg_done=1; fi
  done
  if [[ $_ygg_done == 0 ]]; then
    _ygg_hooks=()
    for _h in "${HOOKS[@]}"; do
      _ygg_hooks+=("$_h")
      if [[ $_ygg_done == 0 && ( $_h == udev || $_h == systemd ) ]]; then _ygg_hooks+=(plymouth); _ygg_done=1; fi
    done
  fi
  HOOKS=("${_ygg_hooks[@]}")
  unset _ygg_hooks _ygg_done _h
fi
"#;

pub const NVIDIA_DROPIN_TEXT: &str = r#"# Yggdrasil (Settings > Appearance > Boot screen): NVIDIA's driver starts inside the start-up image, so the boot screen is drawn
# through it at the screen's own resolution from the first moment (it loaded later and took the screen over mid-animation).
# With the "?" the image of a kernel that has no such module (linux-lts beside the main one) is built without it.
for _m in nvidia nvidia_modeset nvidia_uvm nvidia_drm; do
  [[ " ${MODULES[*]} " == *" $_m "* || " ${MODULES[*]} " == *" $_m? "* ]] || MODULES+=("$_m?")
done
unset _m
"#;

/// The same as it was written until 2026-12-23: a kernel without the modules had errors in every build of its image.
pub const NVIDIA_DROPIN_TEXT_BEFORE: &str = r#"# Yggdrasil (Settings > Appearance > Boot screen): NVIDIA's driver starts inside the start-up image, so the boot screen is drawn
# through it at the screen's own resolution from the first moment (it loaded later and took the screen over mid-animation).
for _m in nvidia nvidia_modeset nvidia_uvm nvidia_drm; do
  [[ " ${MODULES[*]} " == *" $_m "* ]] || MODULES+=("$_m")
done
unset _m
"#;

/// What Python's str.isspace() counts: Unicode white space and the four separators \x1c-\x1f.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python's str.splitlines(): the line ends are \n, \r, \r\n, \v, \f, \x1c-\x1e, \x85, U+2028 and U+2029.
fn lines_of(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0;
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let end = match c {
            '\r' => {
                if let Some((_, '\n')) = it.peek() {
                    it.next();
                    i + 2
                } else {
                    i + 1
                }
            }
            '\n' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}' => i + c.len_utf8(),
            _ => continue,
        };
        out.push(&text[start..i]);
        start = end;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// The operating system's own animation: `boot_theme` in the branding file (a `*.conf` with `kind = branding` in
/// `integrations`, tried in name order; a name starting with a dot does not count), the first one that names a folder in
/// `themes`. The value is taken as written: an absolute one or one with ".." is looked up outside `themes`. None: no branding
/// file names an installed theme, or `integrations` cannot be listed. A file that cannot be read is skipped; one that is not
/// UTF-8 is an `InvalidData` error ("UnicodeDecodeError: PATH: ...").
pub fn os_theme(integrations: &Path, themes: &Path) -> io::Result<Option<String>> {
    let mut names: Vec<String> = match std::fs::read_dir(integrations) {
        Ok(rd) => rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| n.ends_with(".conf") && !n.starts_with('.'))
            .collect(),
        Err(_) => vec![],
    };
    names.sort();
    for name in names {
        let path = integrations.join(&name);
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let text = String::from_utf8(bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("UnicodeDecodeError: {}: {e}", path.display())))?;
        let pairs: Vec<(&str, &str)> = lines_of(&text)
            .into_iter()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim_matches(is_space), v.trim_matches(is_space)))
            .collect();
        if !pairs.iter().any(|&(k, v)| k == "kind" && v == "branding") {
            continue;
        }
        for &(k, v) in &pairs {
            if k == "boot_theme" && !v.is_empty() && themes.join(v).is_dir() {
                return Ok(Some(v.to_string()));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yggdrasil-conf-bootscreen-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bash(script: &str) -> String {
        let out = std::process::Command::new("bash").args(["-c", script]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn the_nvidia_dropin_adds_its_modules_once() {
        for (mods, want) in [
            ("", "nvidia? nvidia_modeset? nvidia_uvm? nvidia_drm?"),
            ("btrfs nvidia", "btrfs nvidia nvidia_modeset? nvidia_uvm? nvidia_drm?"),
            ("'nvidia_drm?' nvidia_uvm", "nvidia_drm? nvidia_uvm nvidia? nvidia_modeset?"),
        ] {
            let script = format!("MODULES=({mods})\n{NVIDIA_DROPIN_TEXT}\n{NVIDIA_DROPIN_TEXT}\necho \"${{MODULES[*]}}\"\n");
            assert_eq!(bash(&script), want);
        }
    }

    /// mkinitcpio's own function for a module, for a kernel that has none.
    #[test]
    fn a_kernel_without_nvidias_modules_has_no_error_in_its_image() {
        let functions = "/usr/lib/initcpio/functions";
        if !Path::new(functions).exists() {
            return eprintln!("skipped: no mkinitcpio here");
        }
        let d = scratch("no-nvidia");
        let build = |dropin: &str| {
            let root = d.display();
            bash(&format!(
                "source {functions}; declare -A _addedmodules _modpaths; KERNELVERSION=1.0-none _optmoduleroot={root}; error() {{ printf \"$1\\n\" \"${{@:2}}\"; }}\n\
                 MODULES=()\n{dropin}\nfor m in \"${{MODULES[@]}}\"; do add_module \"$m\"; done\necho \"${{#MODULES[@]}} asked for\"\n"
            ))
        };
        assert_eq!(build(NVIDIA_DROPIN_TEXT), "4 asked for");
        assert!(build(NVIDIA_DROPIN_TEXT_BEFORE).starts_with("module not found: 'nvidia'\n"), "the file as it was");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_dropin_puts_plymouth_after_kms() {
        for (hooks, want) in [
            (
                "base udev autodetect microcode kms modconf block filesystems",
                "base udev autodetect microcode kms plymouth modconf block filesystems",
            ),
            ("base udev autodetect block filesystems", "base udev plymouth autodetect block filesystems"),
            ("base udev plymouth kms block", "base udev plymouth kms block"),
        ] {
            let script = format!("HOOKS=({hooks})\n{DROPIN_TEXT}\necho \"${{HOOKS[*]}}\"\n");
            assert_eq!(bash(&script), want);
        }
    }

    #[test]
    fn only_a_branding_file_names_the_animation() {
        let d = scratch("theme");
        let (int, themes) = (d.join("int"), d.join("themes"));
        for t in ["rain", "snow"] {
            std::fs::create_dir_all(themes.join(t)).unwrap();
        }
        std::fs::create_dir_all(int.join("z.conf")).unwrap();
        assert_eq!(os_theme(&int, &themes).unwrap(), None, "no branding file");
        std::fs::write(int.join("a.conf"), "kind = assistant\nboot_theme = snow\n").unwrap();
        std::fs::write(int.join(".hidden.conf"), "kind = branding\nboot_theme = snow\n").unwrap();
        std::fs::write(int.join("b.txt"), "kind = branding\nboot_theme = snow\n").unwrap();
        assert_eq!(os_theme(&int, &themes).unwrap(), None, "not branding, hidden, not .conf, a folder");
        std::fs::write(int.join("x.conf"), "kind = branding\nboot_theme = not-installed\n").unwrap();
        assert_eq!(os_theme(&int, &themes).unwrap(), None, "a theme that is not there");
        // the first boot_theme that is installed, in the files' sorted order
        std::fs::write(int.join("m.conf"), "boot_theme =\nboot_theme = gone\nkind=branding\nboot_theme = rain\n").unwrap();
        std::fs::write(int.join("n.conf"), "kind = branding\nboot_theme = snow\n").unwrap();
        assert_eq!(os_theme(&int, &themes).unwrap().as_deref(), Some("rain"));
        // Python's line ends and white space: m.conf (rain) sorts before n.conf (snow), so a misread answers "snow"
        for br in ["\r", "\n", "\r\n", "\u{b}", "\u{c}", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}", "\u{2028}", "\u{2029}"] {
            std::fs::write(int.join("m.conf"), format!("kind = branding{br}boot_theme = rain")).unwrap();
            assert_eq!(os_theme(&int, &themes).unwrap().as_deref(), Some("rain"), "line end {br:?}");
        }
        for sp in ["\t", "\u{1f}", "\u{a0}", "\u{3000}"] {
            std::fs::write(int.join("m.conf"), format!("kind{sp}={sp}branding\nboot_theme{sp}={sp}rain")).unwrap();
            assert_eq!(os_theme(&int, &themes).unwrap().as_deref(), Some("rain"), "white space {sp:?}");
        }
        // a file that is not UTF-8: the Python script stopped there
        std::fs::write(int.join("c.conf"), b"kind = branding\xff\n").unwrap();
        let e = os_theme(&int, &themes).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(e.to_string().starts_with("UnicodeDecodeError: "), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
