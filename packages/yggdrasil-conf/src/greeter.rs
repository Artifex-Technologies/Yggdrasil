//! The login screen's accessibility settings (YGG-34): its own copy of the text size and high contrast of Settings >
//! Accessibility.
//!
//! The login screen runs as the `greeter` account and cannot read anyone's home folder, so nobody's panel.conf reaches it.
//! When someone ticks "Use these at the login screen too" there, Settings has the root helper write their text size and
//! high contrast here (`pkexec /usr/lib/yggdrasil/greeter-display --accessibility SIZE on|off`; the same helper and polkit
//! action as the main display: yes without a password for an account signed in at this computer, no for anyone else), again
//! whenever either changes while it is ticked, and unticking removes the file (`--accessibility off`). The latest one wins.
//! Without the file the login screen looks as it always did.
//!
//! The login screen treats it as untrusted, as the display copy: root's, nobody else may write it, at most 256 bytes, only
//! comments, blank lines and the two keys once each with values from the short lists below, else the whole file is ignored.
//! It holds two values that change how big the text is and which colours are used; nothing in it names a program or a path.

use crate::{PanelConf, TEXT_SCALE_MAX, TEXT_SCALE_MIN};

/// Where the copy is kept (beside the main display's; the folder root's 0755, the file 0644).
pub const SYSTEM_PATH: &str = "/var/lib/yggdrasil/greeter/accessibility.conf";
/// The most bytes the copy may have.
pub const SYSTEM_MAX: usize = 256;

/// What the login screen takes from Settings > Accessibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    /// Text and control size in percent (100 to 250, as panel.conf's `text_scale`).
    pub text_scale: u16,
    pub high_contrast: bool,
}

impl Default for Access {
    fn default() -> Self {
        Access { text_scale: 100, high_contrast: false }
    }
}

impl Access {
    /// An account's own choice (its panel.conf).
    pub fn of(c: &PanelConf) -> Access {
        Access { text_scale: c.text_scale.clamp(TEXT_SCALE_MIN, TEXT_SCALE_MAX), high_contrast: c.high_contrast }
    }
}

/// Reads the copy strictly: `text_scale = 100..250` and `high_contrast = yes|no`, each at most once (one left out keeps its
/// default), comment and blank lines. Anything else, and the whole file is ignored (None).
pub fn parse(text: &str) -> Option<Access> {
    if text.len() > SYSTEM_MAX {
        return None;
    }
    let mut a = Access::default();
    let mut seen = [false; 2];
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim_matches(' ').is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line.split_once('=')?;
        let (k, v) = (k.trim_matches(' '), v.trim_matches(' '));
        let i = ["text_scale", "high_contrast"].iter().position(|x| *x == k)?;
        if std::mem::replace(&mut seen[i], true) {
            return None;
        }
        match i {
            0 => {
                // digits only: no sign, no spaces inside, no percent sign
                if v.is_empty() || v.len() > 3 || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                a.text_scale = v.parse().ok().filter(|n| (TEXT_SCALE_MIN..=TEXT_SCALE_MAX).contains(n))?;
            }
            _ => {
                a.high_contrast = match v {
                    "yes" => true,
                    "no" => false,
                    _ => return None,
                }
            }
        }
    }
    Some(a)
}

/// The copy's text; None for values `parse` would not read back (they are not written).
pub fn text(a: &Access) -> Option<String> {
    let t = format!(
        "# The login screen's text size and contrast, from Settings > Accessibility (written by /usr/lib/yggdrasil/greeter-display)\n\
         text_scale = {}\nhigh_contrast = {}\n",
        a.text_scale,
        if a.high_contrast { "yes" } else { "no" }
    );
    (parse(&t).as_ref() == Some(a)).then_some(t)
}

/// Reads the copy at `path` when it can be trusted (owned by `owner`, root for the real one; see display::load_system).
pub fn load(path: &std::path::Path, owner: u32) -> Option<Access> {
    parse(&crate::display::read_trusted(path, owner, SYSTEM_MAX)?)
}

/// The helper's arguments (after pkexec and its path): this account's choice for the login screen, or None to stop sharing.
pub fn helper_args(a: Option<&Access>) -> Vec<String> {
    match a {
        Some(a) => vec!["--accessibility".into(), a.text_scale.to_string(), if a.high_contrast { "on" } else { "off" }.into()],
        None => vec!["--accessibility".into(), "off".into()],
    }
}

/// The helper's arguments read back (what greeter-display accepts): Some(Some(choice)) to write, Some(None) to remove the
/// copy, None for anything else.
pub fn from_helper_args(args: &[String]) -> Option<Option<Access>> {
    match args {
        [flag, off] if flag == "--accessibility" && off == "off" => Some(None),
        [flag, size, contrast] if flag == "--accessibility" => {
            let high_contrast = match contrast.as_str() {
                "on" => true,
                "off" => false,
                _ => return None,
            };
            let a = parse(&format!("text_scale = {size}\n"))?;
            Some(Some(Access { high_contrast, ..a }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_reads_back_what_was_written() {
        for a in [Access::default(), Access { text_scale: 150, high_contrast: true }, Access { text_scale: 250, high_contrast: false }] {
            assert_eq!(parse(&text(&a).unwrap()), Some(a));
            assert_eq!(from_helper_args(&helper_args(Some(&a))), Some(Some(a)));
        }
        assert_eq!(from_helper_args(&helper_args(None)), Some(None));
        assert_eq!(parse("# nothing chosen\n\n"), Some(Access::default()));
        assert_eq!(parse("high_contrast = yes\r\n"), Some(Access { text_scale: 100, high_contrast: true }));
        assert_eq!(text(&Access { text_scale: 90, high_contrast: false }), None, "never written: it would not be read");
    }

    #[test]
    fn anything_odd_and_the_whole_copy_is_ignored() {
        for bad in [
            "text_scale = 125%\n",
            "text_scale = +125\n",
            "text_scale = 1 25\n",
            "text_scale = 99\n",
            "text_scale = 251\n",
            "text_scale = 0125\n",
            "text_scale =\n",
            "high_contrast = true\n",
            "high_contrast = Yes\n",
            "text_scale = 125\ntext_scale = 150\n",
            "text_scale = 125\nwallpaper = /tmp/x.png\n",
            "text_scale 125\n",
            "\ttext_scale = 125\n",
            "text_scale = 125 # big\n",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        assert_eq!(parse(&format!("#{}\n", "x".repeat(SYSTEM_MAX))), None, "too long");
        for bad in
            [&["--accessibility", "150"][..], &["--accessibility", "150", "yes"], &["--accessibility", "150%", "on"], &["--display", "off"]]
        {
            let args: Vec<String> = bad.iter().map(|s| s.to_string()).collect();
            assert_eq!(from_helper_args(&args), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_copy_nobody_else_may_change_is_read() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("ygg-greeter-access-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("accessibility.conf");
        let a = Access { text_scale: 200, high_contrast: true };
        std::fs::write(&f, text(&a).unwrap()).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let me = unsafe { libc::geteuid() };
        assert_eq!(load(&f, me), Some(a));
        assert_eq!(load(&f, me.wrapping_add(1)), None, "another owner");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o664)).unwrap();
        assert_eq!(load(&f, me), None, "others may write it");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link = d.join("link.conf");
        std::os::unix::fs::symlink(&f, &link).unwrap();
        assert_eq!(load(&link, me), None, "never through a link");
        assert_eq!(load(&d.join("missing.conf"), me), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
