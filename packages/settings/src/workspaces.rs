//! Settings > Appearance > Workspaces: which profile windows follow on each workspace. Written to ~/.config/yggdrasil/workspaces.conf,
//! which the compositor reads (and reads again when it changes).

use yggdrasil_conf::conffile::{self, Setting};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Standard,
    Tiling,
}

/// What a new workspace gets when nothing says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Default {
    Fixed(Profile),
    /// Asks whenever an empty workspace is opened.
    Ask,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conf {
    pub default: Default,
    /// Workspaces 1 to 4: Some = always this profile.
    pub per: [Option<Profile>; 4],
}

impl std::default::Default for Conf {
    fn default() -> Self {
        Conf { default: Default::Fixed(Profile::Standard), per: [None; 4] }
    }
}

fn profile(s: &str) -> Option<Profile> {
    match s.trim() {
        "standard" => Some(Profile::Standard),
        "tiling" => Some(Profile::Tiling),
        _ => None,
    }
}

pub fn parse(text: &str) -> Conf {
    let mut c = Conf::default();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k == "default" {
            c.default = if v == "ask" { Default::Ask } else { profile(v).map(Default::Fixed).unwrap_or(c.default) };
        } else if let Ok(n) = k.parse::<usize>() {
            if (1..=4).contains(&n) {
                c.per[n - 1] = profile(v);
            }
        }
    }
    c
}

const HEAD: &str = "# Written by Settings > Appearance > Workspaces. The compositor reads it (and again when it changes).";

fn settings(c: &Conf) -> Vec<Setting> {
    let name = |p: Profile| if p == Profile::Tiling { "tiling" } else { "standard" }.to_string();
    let default = match c.default {
        Default::Ask => "ask".into(),
        Default::Fixed(p) => name(p),
    };
    // (a workspace that follows the default has no line)
    let own = ["1", "2", "3", "4"].into_iter().zip(c.per).filter_map(|(n, p)| Some((n, name(p?))));
    std::iter::once(("default", default)).chain(own).collect()
}

/// The file's new content, with what was changed since `was`.
pub fn written(c: &Conf, was: &Conf, old: &[u8]) -> Vec<u8> {
    conffile::merge(old, HEAD, &settings(was), &settings(c), |_, _| String::new())
}

pub fn path() -> std::path::PathBuf {
    yggdrasil_conf::dirs::config().join("workspaces.conf")
}

pub fn load() -> Conf {
    parse(&conffile::text(&path()))
}

/// Writes what changed since `was`, the choices as Settings read them, into the file as it is now (conffile.rs).
pub fn save(c: &Conf, was: &Conf) -> Result<(), String> {
    conffile::change(&path(), |old| written(c, was, old)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let new = |c: &Conf| parse(&String::from_utf8(written(c, &Conf::default(), b"")).unwrap());
        let c = Conf { default: Default::Ask, per: [Some(Profile::Tiling), None, Some(Profile::Standard), None] };
        assert_eq!(new(&c), c);
        let d = Conf { default: Default::Fixed(Profile::Tiling), per: [None; 4] };
        assert_eq!(new(&d), d);
    }

    #[test]
    fn a_change_leaves_all_other_lines() {
        let old = "# mine\n1 = tiling\n7 = tiling\ndefault = ask\n2 = standard\n";
        let was = parse(old);
        let change = |c: Conf| String::from_utf8(written(&c, &was, old.as_bytes())).unwrap();
        assert_eq!(change(was.clone()), old);
        assert_eq!(change(Conf { per: [None, was.per[1], None, None], ..was.clone() }), old.replace("1 = tiling\n", ""));
        let fixed = Conf { default: Default::Fixed(Profile::Standard), ..was.clone() };
        assert_eq!(change(fixed), old.replace("ask", "standard"));
    }

    #[test]
    fn nothing_means_standard() {
        assert_eq!(parse(""), Conf::default());
    }
}
