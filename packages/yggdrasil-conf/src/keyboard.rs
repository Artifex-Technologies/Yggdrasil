//! The keyboard layout the system was set up with: `/etc/X11/xorg.conf.d/00-keyboard.conf`, which the installer and
//! `localectl set-x11-keymap` (Settings > Peripherals > Keyboard) write, its `Option "XkbLayout"`, `"XkbVariant"` and
//! `"XkbOptions"` lines; US when there is none. When that file is missing, the `XKBLAYOUT`, `XKBVARIANT` and `XKBOPTIONS`
//! lines of `/etc/vconsole.conf` (the installer writes the same layout there, and systemd-localed keeps both).
//!
//! Read by the compositor (its keymap.rs, at start and when either file changes) and by the login screen's start
//! (packages/lock's greeter_cage.rs, which hands it to cage), so the desktop and the login screen type alike.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub layout: String,
    pub variant: String,
    pub options: String,
}

impl Layout {
    /// US, nothing else: what xkb does without a layout.
    pub fn us() -> Layout {
        Layout { layout: "us".into(), ..Default::default() }
    }
}

/// The two files under `etc` (/etc, or a test's own folder), X11's first.
pub fn files(etc: &Path) -> [PathBuf; 2] {
    [etc.join("X11/xorg.conf.d/00-keyboard.conf"), etc.join("vconsole.conf")]
}

/// `Option "XkbLayout" "de"` lines (as the Lua pattern `^%s*Option%s+"(Xkb%a+)"%s+"([^"]*)"`): an empty layout is no layout.
pub fn parse_x11(text: &str) -> Layout {
    let mut l = Layout::default();
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("Option") else { continue };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let mut quoted = rest.split('"').skip(1).step_by(2);
        let (Some(key), Some(value)) = (quoted.next(), quoted.next()) else { continue };
        match key {
            "XkbLayout" if !value.is_empty() => l.layout = value.to_string(),
            "XkbVariant" => l.variant = value.to_string(),
            "XkbOptions" => l.options = value.to_string(),
            _ => {}
        }
    }
    l
}

/// `XKBLAYOUT=de` lines of vconsole.conf (shell-style, quotes allowed).
pub fn parse_vconsole(text: &str) -> Layout {
    let mut l = Layout::default();
    for line in text.lines() {
        let Some((k, v)) = line.trim().split_once('=') else { continue };
        let v = v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
        match k.trim() {
            "XKBLAYOUT" => l.layout = v,
            "XKBVARIANT" => l.variant = v,
            "XKBOPTIONS" => l.options = v,
            _ => {}
        }
    }
    l
}

/// Letters, digits and `_-,:+()` only, and not too long: what xkb names are made of (an option such as `grp:alt_shift_toggle`).
fn plain(s: &str) -> bool {
    s.len() <= 256 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_-,:+()".contains(c))
}

/// The system's layout under `etc`: X11's file, else vconsole.conf's lines, else US. Anything that is not an xkb name is left
/// out.
pub fn system(etc: &Path) -> Layout {
    let [x11, vconsole] = files(etc);
    let mut l = match std::fs::read_to_string(&x11) {
        Ok(t) => parse_x11(&t),
        Err(_) => std::fs::read_to_string(&vconsole).map(|t| parse_vconsole(&t)).unwrap_or_default(),
    };
    if l.layout.is_empty() || !plain(&l.layout) {
        l.layout = "us".into();
    }
    if !plain(&l.variant) {
        l.variant.clear();
    }
    if !plain(&l.options) {
        l.options.clear();
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installers_x11_file_is_read() {
        // as packages/install-system writes it
        let t = "Section \"InputClass\"\n    Identifier \"system-keyboard\"\n    MatchIsKeyboard \"on\"\n    Option \"XkbLayout\" \"de\"\n    Option \"XkbVariant\" \"nodeadkeys\"\nEndSection\n";
        assert_eq!(parse_x11(t), Layout { layout: "de".into(), variant: "nodeadkeys".into(), options: String::new() });
        // as localectl writes it, with options
        let t = "Section \"InputClass\"\n        Identifier \"system-keyboard\"\n        Option \"XkbLayout\" \"us,ru\"\n        Option \"XkbModel\" \"pc105\"\n        Option \"XkbOptions\" \"grp:alt_shift_toggle\"\nEndSection\n";
        assert_eq!(parse_x11(t), Layout { layout: "us,ru".into(), variant: String::new(), options: "grp:alt_shift_toggle".into() });
        assert_eq!(parse_x11("Option \"XkbLayout\" \"\"\n").layout, "", "an empty layout is none (US then)");
        assert_eq!(parse_x11("Options \"XkbLayout\" \"fr\"\n").layout, "", "only Option lines");
    }

    #[test]
    fn vconsole_conf_is_the_second_choice() {
        let t = "KEYMAP=de-latin1-nodeadkeys\nXKBLAYOUT=de\nXKBVARIANT=nodeadkeys\n";
        assert_eq!(parse_vconsole(t), Layout { layout: "de".into(), variant: "nodeadkeys".into(), options: String::new() });
        assert_eq!(parse_vconsole("XKBLAYOUT=\"fr\"\nXKBOPTIONS='compose:ralt'\n").options, "compose:ralt");
        assert!(plain("grp:alt_shift_toggle,compose:ralt") && !plain("de; rm") && !plain("a\"b"));
    }

    #[test]
    fn the_system_layout_is_x11s_then_vconsoles_then_us() {
        let etc = std::env::temp_dir().join(format!("ygg-keyboard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&etc);
        std::fs::create_dir_all(etc.join("X11/xorg.conf.d")).unwrap();
        let [x11, vconsole] = files(&etc);
        assert_eq!(system(&etc), Layout::us(), "neither file");
        std::fs::write(&vconsole, "KEYMAP=fr\nXKBLAYOUT=fr\nXKBVARIANT=azerty\n").unwrap();
        assert_eq!(system(&etc), Layout { layout: "fr".into(), variant: "azerty".into(), options: String::new() });
        // X11's file wins whenever it is there, also when it names no layout
        std::fs::write(
            &x11,
            "Section \"InputClass\"\n    Option \"XkbLayout\" \"de\"\n    Option \"XkbOptions\" \"compose:ralt\"\nEndSection\n",
        )
        .unwrap();
        assert_eq!(system(&etc), Layout { layout: "de".into(), variant: String::new(), options: "compose:ralt".into() });
        std::fs::write(&x11, "Section \"InputClass\"\nEndSection\n").unwrap();
        assert_eq!(system(&etc), Layout::us());
        // what is not an xkb name is dropped: a bad layout is US, a bad variant or option none
        std::fs::write(&x11, "Option \"XkbLayout\" \"de;x\"\nOption \"XkbVariant\" \"a b\"\nOption \"XkbOptions\" \"$(x)\"\n").unwrap();
        assert_eq!(system(&etc), Layout::us());
        std::fs::write(&x11, "Option \"XkbLayout\" \"de\"\nOption \"XkbVariant\" \"a b\"\n").unwrap();
        assert_eq!(system(&etc), Layout { layout: "de".into(), ..Default::default() });
        std::fs::remove_dir_all(&etc).unwrap();
    }
}
