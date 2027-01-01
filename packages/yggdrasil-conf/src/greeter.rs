//! The login screen's accessibility settings (YGG-34): its own copy of the text size, high contrast and sticky, slow and bounce
//! keys (YGG-689) of Settings > Accessibility.
//!
//! The login screen runs as the `greeter` account and cannot read anyone's home folder, so nobody's panel.conf reaches it.
//! When someone ticks "Use these at the login screen too" there, Settings has the root helper write theirs here (`pkexec
//! /usr/lib/yggdrasil/greeter-display --accessibility SIZE on|off [STICKY SLOW BOUNCE]`; the same helper and polkit action as the
//! main display: yes without a password for an account signed in at this computer, no for anyone else), again whenever one of them
//! changes while it is ticked, and unticking removes the file (`--accessibility off`). The latest one wins.
//! Without the file the login screen looks as it always did.
//!
//! The login screen treats it as untrusted, as the display copy: root's, nobody else may write it, at most 256 bytes, only
//! comments, blank lines and the five keys once each with values from the short lists below, else the whole file is ignored.
//! Its values change how big the text is, which colours are used and what is heard of the keyboard; nothing in it names a program
//! or a path. The keyboard's are written only when one of them is on, so a login screen from before them reads the rest.

//!
//! Num Lock there (YGG-371) is a copy of its own beside it, `numlock.conf`, written when Settings > Keyboard > Num Lock at sign-in
//! changes (`--numlock on|off`): every account has that choice, ticked or not. The latest one wins, also over greeter.conf's.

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
    /// Sticky keys, and the milliseconds of slow and of bounce keys (`KEY_WAIT`, None: off), as input.conf has them.
    pub sticky_keys: bool,
    pub slow_keys: Option<u16>,
    pub bounce_keys: Option<u16>,
}

/// The milliseconds slow and bounce keys may wait (as yggdrasil_wm::input::KEY_WAIT).
pub const KEY_WAIT: std::ops::RangeInclusive<u16> = 50..=2000;

impl Default for Access {
    fn default() -> Self {
        Access { text_scale: 100, high_contrast: false, sticky_keys: false, slow_keys: None, bounce_keys: None }
    }
}

impl Access {
    /// An account's own look (its panel.conf); the keys are in its input.conf.
    pub fn of(c: &PanelConf) -> Access {
        Access { text_scale: c.text_scale.clamp(TEXT_SCALE_MIN, TEXT_SCALE_MAX), high_contrast: c.high_contrast, ..Access::default() }
    }

    fn any_keys(&self) -> bool {
        self.sticky_keys || self.slow_keys.is_some() || self.bounce_keys.is_some()
    }
}

/// Digits only (no sign, no spaces inside, no percent sign), at most `most` of them.
fn digits(v: &str, most: usize) -> Option<u16> {
    (!v.is_empty() && v.len() <= most && v.bytes().all(|b| b.is_ascii_digit())).then(|| v.parse().ok())?
}

fn wait(v: &str) -> Option<u16> {
    digits(v, 4).filter(|ms| KEY_WAIT.contains(ms))
}

fn yes_no(v: &str) -> Option<bool> {
    match v {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

const KEYS: [&str; 5] = ["text_scale", "high_contrast", "sticky_keys", "slow_keys", "bounce_keys"];

/// Reads the copy strictly: `text_scale = 100..250`, `high_contrast = yes|no`, `sticky_keys = yes|no`, `slow_keys` and
/// `bounce_keys = 50..2000`, each at most once (one left out keeps its default), comment and blank lines. Anything else, and the
/// whole file is ignored (None).
pub fn parse(text: &str) -> Option<Access> {
    if text.len() > SYSTEM_MAX {
        return None;
    }
    let mut a = Access::default();
    let mut seen = [false; KEYS.len()];
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim_matches(' ').is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line.split_once('=')?;
        let (k, v) = (k.trim_matches(' '), v.trim_matches(' '));
        let i = KEYS.iter().position(|x| *x == k)?;
        if std::mem::replace(&mut seen[i], true) {
            return None;
        }
        match i {
            0 => a.text_scale = digits(v, 3).filter(|n| (TEXT_SCALE_MIN..=TEXT_SCALE_MAX).contains(n))?,
            1 => a.high_contrast = yes_no(v)?,
            2 => a.sticky_keys = yes_no(v)?,
            3 => a.slow_keys = Some(wait(v)?),
            _ => a.bounce_keys = Some(wait(v)?),
        }
    }
    Some(a)
}

/// The copy's text; None for values `parse` would not read back (they are not written).
pub fn text(a: &Access) -> Option<String> {
    let mut t = format!(
        "# From Settings > Accessibility, for the login screen (written by /usr/lib/yggdrasil/greeter-display)\n\
         text_scale = {}\nhigh_contrast = {}\n",
        a.text_scale,
        if a.high_contrast { "yes" } else { "no" }
    );
    if a.sticky_keys {
        t += "sticky_keys = yes\n";
    }
    for (key, ms) in [("slow_keys", a.slow_keys), ("bounce_keys", a.bounce_keys)] {
        if let Some(ms) = ms {
            t += &format!("{key} = {ms}\n");
        }
    }
    (parse(&t).as_ref() == Some(a)).then_some(t)
}

/// Reads the copy at `path` when it can be trusted (owned by `owner`, root for the real one; see display::load_system).
pub fn load(path: &std::path::Path, owner: u32) -> Option<Access> {
    parse(&crate::display::read_trusted(path, owner, SYSTEM_MAX)?)
}

/// The helper's arguments (after pkexec and its path): this account's choice for the login screen, or None to stop sharing.
pub fn helper_args(a: Option<&Access>) -> Vec<String> {
    match a {
        Some(a) => {
            let on = |b: bool| if b { "on" } else { "off" }.to_string();
            let wait = |ms: Option<u16>| ms.map_or("off".into(), |ms| ms.to_string());
            let mut args = vec!["--accessibility".into(), a.text_scale.to_string(), on(a.high_contrast)];
            if a.any_keys() {
                args.extend([on(a.sticky_keys), wait(a.slow_keys), wait(a.bounce_keys)]);
            }
            args
        }
        None => vec!["--accessibility".into(), "off".into()],
    }
}

/// The helper's arguments read back (what greeter-display accepts): Some(Some(choice)) to write, Some(None) to remove the
/// copy, None for anything else.
pub fn from_helper_args(args: &[String]) -> Option<Option<Access>> {
    match args {
        [flag, off] if flag == "--accessibility" && off == "off" => Some(None),
        [flag, size, contrast, keys @ ..] if flag == "--accessibility" => {
            let on = |v: &str| ["off", "on"].iter().position(|x| *x == v).map(|i| i == 1);
            let ms = |v: &str| if v == "off" { Some(None) } else { wait(v).map(Some) };
            let (sticky_keys, slow_keys, bounce_keys) = match keys {
                [] => (false, None, None),
                [sticky, slow, bounce] => (on(sticky)?, ms(slow)?, ms(bounce)?),
                _ => return None,
            };
            let a = parse(&format!("text_scale = {size}\n"))?;
            Some(Some(Access { high_contrast: on(contrast)?, sticky_keys, slow_keys, bounce_keys, ..a }))
        }
        _ => None,
    }
}

/// Where the login screen's Num Lock is kept.
pub const NUMLOCK_PATH: &str = "/var/lib/yggdrasil/greeter/numlock.conf";

/// The text of `NUMLOCK_PATH`.
pub fn numlock_text(on: bool) -> String {
    format!(
        "# From Settings > Keyboard, for the login screen (written by /usr/lib/yggdrasil/greeter-display)\nnumlock = {}\n",
        if on { "on" } else { "off" }
    )
}

/// Reads it back: that text and no other (None: as if it were not there).
pub fn parse_numlock(text: &str) -> Option<bool> {
    [true, false].into_iter().find(|on| numlock_text(*on) == text)
}

/// Reads the file at `path` when it can be trusted, as `load`.
pub fn load_numlock(path: &std::path::Path, owner: u32) -> Option<bool> {
    parse_numlock(&crate::display::read_trusted(path, owner, SYSTEM_MAX)?)
}

/// The helper's arguments for it (after pkexec and its path).
pub fn numlock_args(on: bool) -> [&'static str; 2] {
    ["--numlock", if on { "on" } else { "off" }]
}

/// Those arguments read back; None for anything else.
pub fn numlock_from_args(args: &[String]) -> Option<bool> {
    [true, false].into_iter().find(|on| args == numlock_args(*on))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn num_lock_reads_back_and_anything_else_is_no_choice() {
        for on in [true, false] {
            assert_eq!(parse_numlock(&numlock_text(on)), Some(on));
            assert!(numlock_text(on).len() <= SYSTEM_MAX);
            assert_eq!(numlock_from_args(&numlock_args(on).map(String::from)), Some(on));
        }
        for bad in ["", "numlock = on\n", "numlock = yes\n", &(numlock_text(true) + "numlock = off\n")] {
            assert_eq!(parse_numlock(bad), None, "{bad:?}");
        }
        for bad in [&["--numlock"][..], &["--numlock", "remember"], &["--numlock", "on", "off"], &["--accessibility", "on"]] {
            let args: Vec<String> = bad.iter().map(|s| s.to_string()).collect();
            assert_eq!(numlock_from_args(&args), None, "{bad:?}");
        }
    }

    #[test]
    fn the_copy_reads_back_what_was_written() {
        let keys = Access { sticky_keys: true, slow_keys: Some(2000), bounce_keys: Some(2000), ..Access::default() };
        for a in [
            Access::default(),
            Access { text_scale: 150, high_contrast: true, ..Access::default() },
            Access { text_scale: 250, ..Access::default() },
            Access { bounce_keys: Some(50), ..Access::default() },
            Access { text_scale: 250, high_contrast: true, ..keys },
        ] {
            assert!(text(&a).unwrap().len() <= SYSTEM_MAX);
            assert_eq!(parse(&text(&a).unwrap()), Some(a));
            assert_eq!(from_helper_args(&helper_args(Some(&a))), Some(Some(a)));
        }
        assert_eq!(from_helper_args(&helper_args(None)), Some(None));
        assert_eq!(parse("# nothing chosen\n\n"), Some(Access::default()));
        assert_eq!(parse("high_contrast = yes\r\n"), Some(Access { high_contrast: true, ..Access::default() }));
        assert_eq!(text(&Access { text_scale: 90, ..Access::default() }), None, "never written: it would not be read");
        assert_eq!(text(&Access { slow_keys: Some(5000), ..Access::default() }), None);
        // a helper and a login screen from before the keys know what is written without them
        assert_eq!(helper_args(Some(&Access::default())), ["--accessibility", "100", "off"]);
        assert!(!text(&Access::default()).unwrap().contains("keys"));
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
            "sticky_keys = on\n",
            "slow_keys = 0\n",
            "slow_keys = 49\n",
            "bounce_keys = 2001\n",
            "bounce_keys = 300ms\n",
            "mouse_keys = yes\n",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        assert_eq!(parse(&format!("#{}\n", "x".repeat(SYSTEM_MAX))), None, "too long");
        for bad in [
            &["--accessibility", "150"][..],
            &["--accessibility", "150", "yes"],
            &["--accessibility", "150%", "on"],
            &["--display", "off"],
            &["--accessibility", "150", "on", "on"],
            &["--accessibility", "150", "on", "on", "300"],
            &["--accessibility", "150", "on", "yes", "300", "off"],
            &["--accessibility", "150", "on", "on", "3", "off"],
            &["--accessibility", "150", "on", "on", "300", "off", "off"],
        ] {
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
        let a = Access { text_scale: 200, high_contrast: true, ..Access::default() };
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
