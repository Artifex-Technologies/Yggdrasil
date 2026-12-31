//! /usr/lib/yggdrasil/greeter-cage: the login screen in cage, with the system's keyboard layout (YGG-493) and Yggdrasil's
//! pointer (YGG-57).
//!
//! greetd's config (Labyrinth OS and LykanOS: /etc/greetd/config.toml) runs this as the `greeter` account. cage builds its
//! keymap from libxkbcommon's XKB_DEFAULT_LAYOUT, XKB_DEFAULT_VARIANT and XKB_DEFAULT_OPTIONS (US without them), and the greeter
//! types with the keymap cage sends (greeter.rs, wl_keyboard's Keymap). So this reads the layout the installer and Settings
//! write, as the compositor does (yggdrasil_conf::keyboard: /etc/X11/xorg.conf.d/00-keyboard.conf, else /etc/vconsole.conf,
//! else US), puts it in those three and becomes `cage -s -- /usr/bin/yggdrasil-greeter` (exec: greetd and its sh wrapper see
//! cage's exit status; cage from PATH). Read at each start of the login screen, so a layout changed in Settings reaches it the
//! next time it starts. A layout xkb cannot build would leave cage without a keyboard (it drops a keyboard whose keymap fails),
//! so that one is US instead, as the compositor falls back to xkb's default.
//!
//! cage takes the pointer theme named `default` and no other (wlroots; it does not read XCURSOR_THEME), and that is Arch's
//! Adwaita. wlroots looks for it in XCURSOR_PATH's folders, first come first served, so a folder of ours comes first there: its
//! `default` is only a name for Yggdrasil's pointer (data/pointer.theme, installed by the package).
//!
//! Exit status: cage's; 127 when there is no cage on PATH, 126 when it cannot be started.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use xkbcommon::xkb;
use yggdrasil_conf::keyboard::{self, Layout};

/// cage's arguments: VT switching allowed, then the greeter.
const CAGE_ARGS: [&str; 3] = ["-s", "--", "/usr/bin/yggdrasil-greeter"];

/// Where cage looks for the pointer: our `default` first, then the system's themes (that one among them, and Arch's own `default`
/// should ours be missing).
const POINTERS: &str = "/usr/share/yggdrasil/pointer:/usr/share/icons";

/// The variables cage's keymap is built from, for `l`: the layout always, the variant and the options when there are some;
/// None takes the variable out of cage's environment, so one inherited from the greeter's session (/etc/environment through
/// pam_env, say) cannot mix with the system's layout.
fn environment(l: &Layout) -> [(&'static str, Option<&str>); 3] {
    fn given(s: &str) -> Option<&str> {
        (!s.is_empty()).then_some(s)
    }
    [
        ("XKB_DEFAULT_LAYOUT", Some(l.layout.as_str())),
        ("XKB_DEFAULT_VARIANT", given(&l.variant)),
        ("XKB_DEFAULT_OPTIONS", given(&l.options)),
    ]
}

/// xkb builds a keymap from `l` as cage will (the rules and the model from xkb's defaults or the inherited variables, as
/// cage takes them; the options given, so an inherited XKB_DEFAULT_OPTIONS is not tried in their place).
fn loads(l: &Layout) -> bool {
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    xkb::Keymap::new_from_names(&ctx, "", "", l.layout.as_str(), l.variant.as_str(), Some(l.options.clone()), xkb::KEYMAP_COMPILE_NO_FLAGS)
        .is_some()
}

fn main() {
    let mut l = keyboard::system(Path::new("/etc"));
    if !loads(&l) {
        // tests/greeter_cage.rs expects US from this line (with the layout read from /etc), and the system's layout without it
        eprintln!("greeter-cage: xkb cannot build the system's keyboard layout {l:?}; the login screen types with US");
        l = Layout::us();
    }
    let mut cage = Command::new("cage");
    cage.args(CAGE_ARGS).env("XCURSOR_PATH", POINTERS);
    for (name, value) in environment(&l) {
        match value {
            Some(v) => cage.env(name, v),
            None => cage.env_remove(name),
        };
    }
    let e = cage.exec();
    eprintln!("greeter-cage: cage: {e}");
    std::process::exit(if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_layout_becomes_cages_xkb_variables() {
        let de = Layout { layout: "de".into(), variant: "nodeadkeys".into(), options: "compose:ralt".into() };
        assert_eq!(
            environment(&de),
            [
                ("XKB_DEFAULT_LAYOUT", Some("de")),
                ("XKB_DEFAULT_VARIANT", Some("nodeadkeys")),
                ("XKB_DEFAULT_OPTIONS", Some("compose:ralt"))
            ]
        );
        // no variant and no options: taken out, never left as inherited
        let fr = Layout { layout: "fr".into(), ..Default::default() };
        assert_eq!(environment(&fr), [("XKB_DEFAULT_LAYOUT", Some("fr")), ("XKB_DEFAULT_VARIANT", None), ("XKB_DEFAULT_OPTIONS", None)]);
        assert_eq!(environment(&Layout::us())[0], ("XKB_DEFAULT_LAYOUT", Some("us")), "US is named, not left to an inherited one");
    }

    #[test]
    fn a_layout_xkb_cannot_build_is_found_before_cage_starts() {
        assert!(loads(&Layout::us()));
        assert!(loads(&Layout { layout: "de".into(), variant: "nodeadkeys".into(), options: "compose:ralt".into() }));
        assert!(!loads(&Layout { layout: "no-such-layout".into(), ..Default::default() }));
        assert!(!loads(&Layout { layout: "de".into(), variant: "no-such-variant".into(), ..Default::default() }));
    }
}
