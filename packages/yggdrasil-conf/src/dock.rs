//! The dock's pinned apps: `~/.config/yggdrasil/dock` (one desktop id per line, `#` remarks), else the operating system's or the
//! administrator's default, else the desktop's own. The panel shows them and reads the file again when it changes (it watches the
//! folder); Agora pins and unpins an app from its page.
//!
//! A list that names no app counts as no list, and the next one is taken: a missing file, and an empty one as well (until
//! 2026-12-25 taking the last app off left one, and so did a write that was cut off; the default list was shown for it, and still
//! is). A dock that is empty on purpose has the line `EMPTY` in its file.

use std::path::{Path, PathBuf};

use crate::conffile;

const EMPTY: &str = "# empty on purpose: no app is pinned";

pub fn path() -> PathBuf {
    crate::dirs::config().join("dock")
}

/// The app a line names, by its present id: Minos was called finder once.
fn app(line: &str) -> Option<&str> {
    let id = line.trim().trim_end_matches(".desktop");
    (!id.is_empty() && !id.starts_with('#')).then_some(if id == "finder" { "minos" } else { id })
}

/// The apps of a list; None when it names none and is not empty on purpose.
fn parse(text: &str) -> Option<Vec<String>> {
    let ids: Vec<String> = text.lines().filter_map(app).map(String::from).collect();
    (!ids.is_empty() || text.lines().any(|l| l.trim() == EMPTY)).then_some(ids)
}

/// The pinned apps of a user whose own list this is, in order.
fn pinned_with(own: &str) -> Vec<String> {
    let default =
        || [crate::dirs::system_config(), crate::dirs::system_data()].iter().find_map(|d| parse(&conffile::text(&d.join("dock"))));
    parse(own).or_else(default).unwrap_or_default()
}

/// The pinned apps, in order.
pub fn pinned() -> Vec<String> {
    pinned_with(&conffile::text(&path()))
}

/// The list with `id` pinned at the end (`on`) or taken out; unchanged when it already is so.
pub fn with(mut ids: Vec<String>, id: &str, on: bool) -> Vec<String> {
    let id = id.trim_end_matches(".desktop");
    let has = ids.iter().any(|x| x == id);
    if on && !has {
        ids.push(id.to_string());
    } else if !on {
        ids.retain(|x| x != id);
    }
    ids
}

/// Pins or unpins `id` (the default list becomes the user's own on the first change).
pub fn set_pinned(id: &str, on: bool) -> std::io::Result<()> {
    change(&path(), |ids| with(ids, id, on))
}

/// Puts the pinned apps in this order. Only the order: an app another program pinned meanwhile stays (at the end), and one it
/// took off stays off.
pub fn reorder(order: &[String]) -> std::io::Result<()> {
    change(&path(), |ids| in_order(ids, order))
}

/// Pins `id` where it stands in this order (`reorder`), in one write.
pub fn pin_among(id: &str, order: &[String]) -> std::io::Result<()> {
    change(&path(), |ids| in_order(with(ids, id, true), order))
}

fn in_order(mut ids: Vec<String>, order: &[String]) -> Vec<String> {
    ids.sort_by_key(|id| order.iter().position(|o| o == id).unwrap_or(order.len()));
    ids
}

fn change(p: &Path, f: impl Fn(Vec<String>) -> Vec<String>) -> std::io::Result<()> {
    conffile::change(p, |old| {
        let ids = pinned_with(&String::from_utf8_lossy(old));
        let new = f(ids.clone());
        if new == ids {
            old.to_vec()
        } else {
            render(old, &new)
        }
    })
}

/// The file's text for these apps: a line whose app is gone goes, the others take the apps in the new order, further apps come at
/// the end, and remarks stay where they are.
fn render(old: &[u8], ids: &[String]) -> Vec<u8> {
    let (mut out, end) = (vec![], conffile::end_of(old));
    let mut left = ids.iter();
    for line in conffile::lines(old) {
        let text = String::from_utf8_lossy(line);
        match app(&text) {
            Some(id) if !ids.iter().any(|x| x == id) => {}
            Some(_) => left.next().into_iter().for_each(|id| conffile::add(&mut out, id, end)),
            None if text.trim() == EMPTY => {}
            None => out.extend(line),
        }
    }
    for id in left {
        conffile::add(&mut out, id, end);
    }
    if ids.is_empty() {
        conffile::add(&mut out, EMPTY, end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conffile::tests::Folder;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn pinning_adds_once_at_the_end_and_unpinning_takes_out() {
        assert_eq!(with(ids(&["minos", "vivaldi-stable"]), "code.desktop", true), ids(&["minos", "vivaldi-stable", "code"]));
        assert_eq!(with(ids(&["minos", "code"]), "code", true), ids(&["minos", "code"]));
        assert_eq!(with(ids(&["minos", "code"]), "code", false), ids(&["minos"]));
        assert_eq!(parse("# mine\nfinder.desktop\n\n code \n"), Some(ids(&["minos", "code"])));
    }

    #[test]
    fn only_the_old_name_alone_means_minos() {
        assert_eq!(parse("finder\nfinder.desktop\n"), Some(ids(&["minos", "minos"])));
        let d = Folder::new("dock-pathfinder");
        let p = d.file("dock", "minos\n");
        change(&p, |l| with(l, "org.example.pathfinder", true)).unwrap();
        assert_eq!(parse(&conffile::text(&p)), Some(ids(&["minos", "org.example.pathfinder"])));
        change(&p, |l| with(l, "org.example.pathfinder", false)).unwrap();
        assert_eq!(conffile::text(&p), "minos\n");
    }

    /// Nothing pinned on purpose is a list of its own; a file that is missing, or empty for whatever reason, is none.
    #[test]
    fn an_emptied_list_stays_empty() {
        for none in ["", "\n", "\r\n \n", "# a remark\n"] {
            assert_eq!(parse(none), None, "{none:?}: the default list counts");
        }
        let d = Folder::new("dock-empty");
        let p = d.file("dock", "# mine\ncode\n");
        change(&p, |l| with(l, "code", false)).unwrap();
        assert_eq!(conffile::text(&p), format!("# mine\n{EMPTY}\n"));
        assert_eq!(pinned_with(&conffile::text(&p)), ids(&[]), "also where there is a default list");
        change(&p, |l| with(l, "code", false)).unwrap();
        change(&p, |l| with(l, "steam", true)).unwrap();
        assert_eq!(conffile::text(&p), "# mine\nsteam\n", "and it can be filled again");
    }

    #[test]
    fn remarks_stay_and_only_the_lines_that_change_do() {
        let old = b"# w\xf6rk\r\nfinder\r\ncode.desktop\r\n\r\n# play\r\nsteam";
        let list = |f: &dyn Fn(Vec<String>) -> Vec<String>| render(old, &f(pinned_with(&String::from_utf8_lossy(old))));
        assert_eq!(list(&|l| with(l, "code", false)), b"# w\xf6rk\r\nminos\r\n\r\n# play\r\nsteam\r\n");
        assert_eq!(list(&|l| with(l, "agora", true)), b"# w\xf6rk\r\nminos\r\ncode\r\n\r\n# play\r\nsteam\r\nagora\r\n");
        assert_eq!(list(&|l| in_order(l, &ids(&["steam", "minos", "code"]))), b"# w\xf6rk\r\nsteam\r\nminos\r\n\r\n# play\r\ncode\r\n");
    }

    /// The panel drags an app while Agora has pinned one and taken another off that the panel does not know of yet.
    #[test]
    fn a_new_order_keeps_what_another_program_pinned_or_took_off() {
        let d = Folder::new("dock-order");
        let p = d.file("dock", "minos\nsteam\nagora\n");
        change(&p, |l| in_order(l, &ids(&["code", "steam", "minos"]))).unwrap();
        assert_eq!(conffile::text(&p), "steam\nminos\nagora\n");
    }

    #[test]
    fn an_app_is_pinned_where_it_was_let_go() {
        let d = Folder::new("dock-among");
        let p = d.file("dock", "minos\nsteam\nagora\n");
        let order = ids(&["minos", "code", "steam"]);
        change(&p, |l| in_order(with(l, "code", true), &order)).unwrap();
        assert_eq!(conffile::text(&p), "minos\ncode\nsteam\nagora\n");
    }

    /// The list is replaced, never written over: who has the old file open reads all of it, so there is no moment at which a
    /// write that is cut off leaves less (conffile's tests cut one off).
    #[test]
    fn the_old_list_is_whole_until_the_new_one_takes_its_place() {
        use std::io::Read;
        let d = Folder::new("dock-whole");
        let p = d.file("dock", "minos\nsteam\n");
        let mut old = std::fs::File::open(&p).unwrap();
        change(&p, |l| with(l, "code", true)).unwrap();
        let mut text = String::new();
        old.read_to_string(&mut text).unwrap();
        assert_eq!((text.as_str(), conffile::text(&p).as_str()), ("minos\nsteam\n", "minos\nsteam\ncode\n"));
    }
}
