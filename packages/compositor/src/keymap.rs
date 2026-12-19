//! The keyboard layout the system was set up with (`yggdrasil_conf::keyboard`: `/etc/X11/xorg.conf.d/00-keyboard.conf`, else
//! `/etc/vconsole.conf`, else US; the login screen's start reads the same).
//!
//! Read at start and again when either file changes (the config files' watch, configs.rs); a layout set from outside with the
//! control socket's `keyboard` (the installer's try-out) stays until the system's file changes.
//! `YGGDRASIL_COMPOSITOR_ETC` names another folder in place of /etc (the tests' own).

use std::path::PathBuf;

use yggdrasil_conf::keyboard::{self, Layout};

fn etc() -> PathBuf {
    std::env::var_os("YGGDRASIL_COMPOSITOR_ETC").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/etc"))
}

/// The two files, X11's first.
pub fn files() -> [PathBuf; 2] {
    keyboard::files(&etc())
}

/// The system's layout (US when there is none).
pub fn system() -> Layout {
    keyboard::system(&etc())
}

/// The layout as Smithay's keyboard takes it.
pub fn xkb(l: &Layout) -> smithay::input::keyboard::XkbConfig<'_> {
    smithay::input::keyboard::XkbConfig {
        layout: &l.layout,
        variant: &l.variant,
        options: (!l.options.is_empty()).then(|| l.options.clone()),
        ..Default::default()
    }
}
