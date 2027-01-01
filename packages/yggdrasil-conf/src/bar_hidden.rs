//! Top bar add-ons the user hid (Settings > Appearance > Top bar and dock, "Top bar add-ons"): their pills are not drawn and
//! their programs are not run. The add-on stays installed; switching it back on shows it again.
//!
//! The list: `~/.config/yggdrasil/bar-hidden`, one add-on id (its integration file's name without `.conf`) per line, `#` comments.
//! Proton VPN's state, which the panel shows by itself, is in it as `proton-vpn` (proton.rs). No file: nothing
//! hidden. The signs (signs.rs) show also when the list names them.

use crate::conffile;

/// The file's name in the config folder (the panel watches that folder and reads the list again when it changes).
pub const FILE: &str = "bar-hidden";

const HEAD: &str = "# Top bar add-ons that are hidden (Settings > Appearance > Top bar and dock), one id per line";

/// The id on a line, without its comment.
fn id_of(line: &str) -> Option<&str> {
    let id = line.split('#').next().unwrap_or("").trim();
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some(id)
}

/// The ids in the file.
pub fn parse(text: &str) -> Vec<String> {
    text.lines().filter_map(id_of).map(String::from).collect()
}

/// The hidden add-ons now (one small file read; none when it is missing).
pub fn load() -> Vec<String> {
    parse(&conffile::text(&crate::dirs::config().join(FILE)))
}

/// Shows (`hidden` false) or hides one add-on; all other lines of the file stay (conffile.rs).
pub fn set(id: &str, hidden: bool) -> Result<(), String> {
    conffile::change(&crate::dirs::config().join(FILE), |old| with(old, id, hidden)).map_err(|e| e.to_string())
}

fn with(old: &[u8], id: &str, hidden: bool) -> Vec<u8> {
    let is = |line: &[u8]| id_of(&String::from_utf8_lossy(line)) == Some(id);
    if hidden == conffile::lines(old).any(is) {
        return old.to_vec();
    }
    let (mut out, end) = (vec![], conffile::end_of(old));
    if old.is_empty() {
        conffile::add(&mut out, HEAD, end);
    }
    conffile::lines(old).filter(|l| !is(l)).for_each(|l| out.extend(l));
    if hidden {
        conffile::add(&mut out, id, end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hidden_list() {
        assert_eq!(parse("# hidden\nagents\n  weather  # mine\n\nnot an id\n"), ["agents", "weather"]);
        assert!(parse("").is_empty());
        let set = |old: &str, id, hidden| String::from_utf8(with(old.as_bytes(), id, hidden)).unwrap();
        let old = "# mine\nagents\nweather  # too long\nnot an id";
        assert_eq!(set(old, "agents", false), "# mine\nweather  # too long\nnot an id");
        assert_eq!(set(old, "tea", true), format!("{old}\ntea\n"));
        assert_eq!((set(old, "weather", true).as_str(), set(old, "tea", false).as_str()), (old, old), "nothing to change");
        assert_eq!(set("", "tea", true), format!("{HEAD}\ntea\n"));
        assert_eq!(set("", "tea", false), "", "no file for nothing");
    }
}
