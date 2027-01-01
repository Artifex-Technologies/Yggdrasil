//! What a Flatpak app may see, on its page in Settings > Apps (YGG-42): where the computer is, and the other programs.
//!
//! Flatpak runs its apps in a sandbox of its own, and the switches here are Flatpak's: an override in the person's own
//! installation (`flatpak override --user`) and, for the location, the portal's list of answers as well (`flatpak
//! permission-set`), since most apps ask the portal, which an override does not reach. Both are what Flatpak's own programs and
//! GNOME's Settings write, so each finds what the other chose. An override counts from the app's next start.
//!
//! A switch that is turned on again takes back only what turning it off wrote. Flatpak has no command for that (`--talk-name`
//! and `--socket` would give the app more than it asks for itself), so these lines are taken out of the override's file; what
//! else is in it stays.

use std::path::PathBuf;

use yggdrasil_conf::conffile;

/// The location service, without which no app learns anything from either way.
const GEOCLUE: &str = "org.freedesktop.GeoClue2";
/// The service through which an app starts programs outside its sandbox.
const OUTSIDE: &str = "org.freedesktop.Flatpak";
const BUS: &str = "session-bus";
const SESSION: &str = "Session Bus Policy";
const SYSTEM: &str = "System Bus Policy";

/// Where an app stands with the computer's location.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    Off,
    /// not decided: the portal asks the first time
    Asks,
    Allowed,
    /// it talks to the location service itself, which asks nobody
    Direct,
}

/// Whether an app can see the other programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Others {
    /// it does not ask for it: Flatpak hides them
    Hidden,
    /// it asks for it, and it was turned off
    Off,
    On,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    /// None on a computer without a location service
    pub location: Option<Location>,
    pub others: Others,
}

/// The value of `key` in this group of a key file.
fn value<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if let Some(g) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = g == group;
        } else if let Some((k, v)) = l.split_once('=').filter(|_| inside) {
            if k.trim() == key {
                return Some(v.trim());
            }
        }
    }
    None
}

/// Whether `item` is in the list `key` of the group [Context].
fn lists(text: &str, key: &str, item: &str) -> bool {
    value(text, "Context", key).is_some_and(|v| v.split(';').any(|i| i == item))
}

/// Whether an app with these permissions may talk to `name`.
fn talks(permissions: &str, bus: &str, name: &str) -> bool {
    value(permissions, bus, name).is_some_and(|v| v == "talk" || v == "own")
}

/// What it comes to: the app's `permissions` with every override (`flatpak info --show-permissions`), the person's own
/// `overrides` for it, the portal's `answers` (`flatpak permission-show`: table, entry, app, permissions, data) and whether
/// there is a location service.
fn access(permissions: &str, overrides: &str, answers: &str, service: bool) -> Access {
    let answer = answers.lines().find_map(|l| {
        let f: Vec<&str> = l.split('\t').map(str::trim).collect();
        (f.len() >= 4 && f[0] == "location" && f[1] == "location").then(|| f[3].split(',').next().unwrap_or("").to_string())
    });
    let location = match answer.as_deref() {
        _ if talks(permissions, SYSTEM, GEOCLUE) => Location::Direct,
        Some("NONE") => Location::Off,
        Some(a) if !a.is_empty() => Location::Allowed,
        _ => Location::Asks,
    };
    let others = if lists(permissions, "sockets", BUS) || talks(permissions, SESSION, OUTSIDE) {
        Others::On
    } else if lists(overrides, "sockets", &format!("!{BUS}")) || value(overrides, SESSION, OUTSIDE) == Some("none") {
        Others::Off
    } else {
        Others::Hidden
    };
    Access { location: service.then_some(location), others }
}

/// `text` without the lines that turning something off wrote: `off`'s keys in their groups, when they have the value given. In a
/// list only that entry goes.
fn without(text: &str, off: &[(&str, &str, &str)]) -> String {
    let (mut out, mut group) = (String::new(), "");
    for line in text.lines() {
        let l = line.trim();
        if let Some(g) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            group = g;
        }
        let ours = l.split_once('=').and_then(|(k, v)| off.iter().find(|(g, key, _)| *g == group && *key == k.trim()).map(|o| (k, v, o.2)));
        match ours {
            Some((k, v, what)) if v.split(';').any(|i| i.trim() == what) => {
                let left: Vec<&str> = v.split(';').map(str::trim).filter(|i| !i.is_empty() && *i != what).collect();
                if !left.is_empty() {
                    out += &format!("{}={};\n", k.trim(), left.join(";"));
                }
            }
            _ => out += &format!("{line}\n"),
        }
    }
    out
}

/// Flatpak's command and the folder with the person's own overrides.
#[derive(Clone, Debug)]
pub struct Flatpak {
    command: String,
    overrides: PathBuf,
    service: bool,
}

impl Flatpak {
    pub fn here() -> Flatpak {
        let service = std::path::Path::new("/usr/share/dbus-1/system-services").join(format!("{GEOCLUE}.service"));
        Flatpak { command: "flatpak".into(), overrides: crate::appmgr::data_home().join("flatpak/overrides"), service: service.exists() }
    }

    /// None: Flatpak does not know this app (any more).
    pub fn access(&self, app: &str) -> Option<Access> {
        let run = |args: &[&str]| crate::sys::run(&self.command, args);
        let permissions = run(&["info", "--show-permissions", app])?;
        let overrides = run(&["override", "--user", "--show", app]).unwrap_or_default();
        // (the portal's list is asked for only where it says something)
        let answers = if self.service { run(&["permission-show", app]).unwrap_or_default() } else { String::new() };
        Some(access(&permissions, &overrides, &answers, self.service))
    }

    pub fn set_location(&self, app: &str, on: bool) -> Result<(), String> {
        let act = |args: &[&str]| crate::sys::act(&self.command, args);
        if on {
            act(&["permission-remove", "location", "location", app])?;
            return self.take_back(app, &[(SYSTEM, GEOCLUE, "none")]);
        }
        act(&["permission-set", "location", "location", app, "NONE", "0"])?;
        act(&["override", "--user", &format!("--system-no-talk-name={GEOCLUE}"), app])
    }

    pub fn set_others(&self, app: &str, on: bool) -> Result<(), String> {
        if on {
            return self.take_back(app, &[("Context", "sockets", &format!("!{BUS}")), (SESSION, OUTSIDE, "none")]);
        }
        let (socket, name) = (format!("--nosocket={BUS}"), format!("--no-talk-name={OUTSIDE}"));
        crate::sys::act(&self.command, &["override", "--user", &socket, &name, app])
    }

    /// Takes these lines out of the app's override.
    fn take_back(&self, app: &str, off: &[(&str, &str, &str)]) -> Result<(), String> {
        if crate::fixture::get().is_some() {
            return Err("A made-up system (a fixture): nothing is changed.".into());
        }
        let file = self.overrides.join(app);
        if !file.exists() {
            return Ok(());
        }
        let change = |old: &[u8]| match std::str::from_utf8(old) {
            Ok(text) => without(text, off).into_bytes(),
            // (Flatpak reads no such file either)
            Err(_) => old.to_vec(),
        };
        conffile::change(&file, change).map_err(|e| format!("{}: {e}", file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const EDITOR: &str = "[Context]\nshared=network;ipc;\nsockets=x11;wayland;session-bus;\n\n[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n\n[System Bus Policy]\norg.freedesktop.GeoClue2=talk\n";
    const PLAIN: &str = "[Context]\nsockets=wayland;\n";

    #[test]
    fn what_an_app_may_see_is_read_from_flatpaks_own_words() {
        let said = |p, o, a| {
            let x = access(p, o, a, true);
            (x.location.unwrap(), x.others)
        };
        assert_eq!(said(EDITOR, "", ""), (Location::Direct, Others::On));
        assert_eq!(said(PLAIN, "", "location\tlocation\t\t\t0x00\n"), (Location::Asks, Others::Hidden));
        assert_eq!(said(PLAIN, "", "location\tlocation\torg.example.App\tEXACT,0\t0x00\n"), (Location::Allowed, Others::Hidden));
        let none = "notifications\tnotification\torg.example.App\tyes\t0x00\nlocation\tlocation\torg.example.App\tNONE,0\t0x00\n";
        assert_eq!(said(PLAIN, "[Context]\nsockets=!session-bus;\n", none), (Location::Off, Others::Off));
        // the portal says no, but the app goes past it
        assert_eq!(said(EDITOR, "", none).0, Location::Direct);
        // starting programs outside is enough to see them
        assert_eq!(said("[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n", "", "").1, Others::On);
        assert_eq!(access(EDITOR, "", "", false).location, None, "no location service, no row");
    }

    #[test]
    fn only_what_turning_it_off_wrote_is_taken_back() {
        let file = "[Context]\nsockets=!session-bus;!x11;\nfilesystems=~/Work;\n\n[System Bus Policy]\norg.freedesktop.GeoClue2=none\norg.bluez=none\n";
        let bus = [("Context", "sockets", "!session-bus"), (SESSION, OUTSIDE, "none")];
        assert_eq!(without(file, &bus), file.replace("!session-bus;!x11;", "!x11;"));
        assert_eq!(without(file, &[(SYSTEM, GEOCLUE, "none")]), file.replace("org.freedesktop.GeoClue2=none\n", ""));
        assert_eq!(without("[Context]\nsockets=!session-bus;\n", &bus), "[Context]\n");
        // what the person allowed by hand is not ours, nor is the same key in another group
        let own = "[Session Bus Policy]\norg.freedesktop.GeoClue2=none\n\n[System Bus Policy]\norg.freedesktop.GeoClue2=talk\n";
        assert_eq!(without(own, &[(SYSTEM, GEOCLUE, "none")]), own);
    }

    /// With a stand-in for `flatpak` that answers as 1.18.6 does and notes what it was asked.
    #[test]
    fn the_switches_write_an_override_and_take_it_back() {
        let d = std::env::temp_dir().join(format!("yggdrasil-settings-flatpak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("overrides")).unwrap();
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> {0}/asked\ncase \"$1 $2\" in\n'info --show-permissions') [ \"$3\" = org.example.App ] && cat {0}/permissions ;;\n'override --user') [ \"$3\" != --show ] || cat {0}/overrides/$4 2>/dev/null || true ;;\n'permission-show '*) printf 'location\\tlocation\\torg.example.App\\tNONE,0\\t0x00\\n' ;;\nesac\n",
            d.display()
        );
        let command = d.join("flatpak");
        std::fs::write(&command, script).unwrap();
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(d.join("permissions"), PLAIN).unwrap();
        let f = Flatpak { command: command.to_string_lossy().into_owned(), overrides: d.join("overrides"), service: true };
        let asked = || {
            let all = std::fs::read_to_string(d.join("asked")).unwrap_or_default();
            let _ = std::fs::remove_file(d.join("asked"));
            all.lines().map(String::from).collect::<Vec<_>>()
        };
        let app = "org.example.App";
        assert_eq!(f.access("org.example.Gone"), None);
        assert_eq!(f.access(app), Some(Access { location: Some(Location::Off), others: Others::Hidden }));
        asked();
        f.set_location(app, false).unwrap();
        assert_eq!(
            asked(),
            [
                "permission-set location location org.example.App NONE 0",
                "override --user --system-no-talk-name=org.freedesktop.GeoClue2 org.example.App"
            ]
        );
        f.set_others(app, false).unwrap();
        assert_eq!(asked(), ["override --user --nosocket=session-bus --no-talk-name=org.freedesktop.Flatpak org.example.App"]);
        // no override there: nothing to take back, and no file is made
        f.set_others(app, true).unwrap();
        assert!(!d.join("overrides").join(app).exists() && asked().is_empty());
        let file = "[Context]\nsockets=!session-bus;\nshared=!network;\n\n[Session Bus Policy]\norg.freedesktop.Flatpak=none\n\n[System Bus Policy]\norg.freedesktop.GeoClue2=none\n";
        std::fs::write(d.join("overrides").join(app), file).unwrap();
        assert_eq!(f.access(app).unwrap().others, Others::Off);
        asked();
        f.set_others(app, true).unwrap();
        f.set_location(app, true).unwrap();
        assert_eq!(asked(), ["permission-remove location location org.example.App"]);
        let left = std::fs::read_to_string(d.join("overrides").join(app)).unwrap();
        assert_eq!(left, "[Context]\nshared=!network;\n\n[Session Bus Policy]\n\n[System Bus Policy]\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// With the real Flatpak: only in a box with a home folder and a session bus of its own and the app org.example.App in it, whose
    /// manifest asks for the session bus (it changes that app's permissions). `cargo test -- --ignored the_real_flatpak`.
    #[test]
    #[ignore]
    fn the_real_flatpak_understands_it() {
        let (f, app) = (Flatpak { service: true, ..Flatpak::here() }, "org.example.App");
        let now = |l, others| assert_eq!(f.access(app), Some(Access { location: Some(l), others }));
        now(Location::Asks, Others::On);
        f.set_location(app, false).unwrap();
        f.set_others(app, false).unwrap();
        now(Location::Off, Others::Off);
        f.set_others(app, true).unwrap();
        now(Location::Off, Others::On);
        f.set_location(app, true).unwrap();
        now(Location::Asks, Others::On);
        assert_eq!(f.access("org.example.Gone"), None);
    }
}
