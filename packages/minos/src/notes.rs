//! A note is more than one file: `Name.md` can have its pictures in the folder `Name.assets` and its drawing in `Name.mtzy` or
//! `Name.md.mtzy` beside it (Saga's rule, its docs/MTZY.md). What is copied or moved of a note takes them along (YGG-433). So does it
//! a folder `Other.assets` that the links in its text lead to: the note had that name before (YGG-739).
//!
//! A note that gets another name takes its drawing with it too (YGG-729), always as `Name.md.mtzy`: that one is the note's whatever
//! the container says of itself, while `Name.mtzy` is another note's as long as the one that it names is there. Its pictures stay where
//! they are, since the links in its text name that folder.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::undo::Pair;

/// The endings of Markdown, whose text can link to pictures. A plain text file can only have a drawing.
const MARKDOWN: [&str; 9] = ["md", "markdown", "mdown", "mkd", "mkdn", "mdwn", "mdtxt", "mdtext", "rmd"];

fn markdown(name: &Path) -> bool {
    name.extension().and_then(OsStr::to_str).is_some_and(|e| MARKDOWN.contains(&e.to_lowercase().as_str()))
}

/// A longer text is not read for its links: nobody wrote it by hand.
const LONGEST: u64 = 8 << 20;
/// How long the other notes of a folder are asked for their links. (In a cloud drive's folder each of them may have to come first.)
const PATIENCE: Duration = Duration::from_secs(5);

/// The folders of pictures that the links in the note at `file` lead to, of those in `folders` (names that end in `.assets`, beside
/// it).
fn linked<'a>(file: &Path, folders: &[&'a OsString]) -> Vec<&'a OsString> {
    let short = |m: &Metadata| m.is_file() && m.len() <= LONGEST;
    if folders.is_empty() || !std::fs::symlink_metadata(file).is_ok_and(|m| short(&m)) {
        return vec![];
    }
    links(&decoded(&std::fs::read(file).unwrap_or_default()), folders)
}

/// Those of `folders` that `text` has at the start of a link's address: after its bracket, a quote, a blank or `./`.
fn links<'a>(text: &[u8], folders: &[&'a OsString]) -> Vec<&'a OsString> {
    const END: &[u8] = b".assets/";
    let ends: Vec<usize> = (0..text.len()).filter(|&i| text[i] == b'.' && text[i..].starts_with(END)).map(|i| i + END.len() - 1).collect();
    let starts = |before: &[u8]| {
        let before = before.strip_suffix(b"./").unwrap_or(before);
        before.last().is_none_or(|c| c.is_ascii_whitespace() || b"([<\"'=".contains(c))
    };
    let named = |f: &&&OsString| ends.iter().any(|&e| text[..e].strip_suffix(f.as_bytes()).is_some_and(starts));
    folders.iter().filter(named).copied().collect()
}

/// `text` with each `%20` and its like as the byte that it stands for.
fn decoded(text: &[u8]) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let (mut out, mut i) = (Vec::with_capacity(text.len()), 0);
    while i < text.len() {
        match text[i..] {
            [b'%', a, b, ..] if hex(a).is_some() && hex(b).is_some() => {
                out.extend(hex(a).zip(hex(b)).map(|(a, b)| a * 16 + b));
                i += 3;
            }
            _ => {
                out.push(text[i]);
                i += 1;
            }
        }
    }
    out
}

fn note(name: &Path) -> bool {
    markdown(name) || name.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"))
}

/// `srcs`, and after each note among them its pictures and its drawing, for a transfer to `dest`. A copy into the folder it is in
/// already gets its drawing only: its links lead to the pictures that are there. What another note of the same name (`Name.txt` beside
/// `Name.md`) may need too is not moved away from that one.
pub fn with_theirs(srcs: Vec<PathBuf>, dest: &Path, mv: bool) -> Vec<PathBuf> {
    // (each thing goes once, also what two of the notes have together)
    let mut chosen: HashSet<PathBuf> = srcs.iter().cloned().collect();
    // a folder is read once, however many of its notes go: the names in it, none when it is `dest`
    let mut folders: HashMap<PathBuf, HashSet<OsString>> = HashMap::new();
    let read = |dir: &Path| {
        let real = std::fs::canonicalize(dir).ok();
        let there = real.is_some() && real == std::fs::canonicalize(dest).ok();
        if there && (mv || dir != dest) {
            HashSet::new()
        } else {
            names_in(dir)
        }
    };
    let mut out = Vec::with_capacity(srcs.len());
    for src in srcs {
        let mut theirs = match (src.parent(), src.file_name().map(Path::new)) {
            (Some(dir), Some(name)) if note(name) => {
                let names = folders.entry(dir.to_path_buf()).or_insert_with(|| read(dir));
                if dir == dest {
                    drawing(dir, name, names).into_iter().collect()
                } else {
                    beside(dir, name, names, &chosen, mv)
                }
            }
            _ => vec![],
        };
        theirs.retain(|p| chosen.insert(p.clone()));
        out.push(src);
        out.extend(theirs);
    }
    out
}

fn names_in(dir: &Path) -> HashSet<OsString> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name()).collect()
}

fn with_end(name: &OsStr, end: &str) -> OsString {
    let mut n = name.to_os_string();
    n.push(end);
    n
}

/// `name` with `end` after it, when that is in `dir`, where `names` are, and no link.
fn found(dir: &Path, names: &HashSet<OsString>, name: &OsStr, end: &str, folder: bool) -> Option<OsString> {
    let n = with_end(name, end);
    let is = |m: Metadata| if folder { m.is_dir() } else { m.is_file() };
    (names.contains(&n) && std::fs::symlink_metadata(dir.join(&n)).is_ok_and(is)).then_some(n)
}

/// Another note in the folder with these `names` is called as the note `name` is, but for its ending.
fn has_twin(name: &Path, names: &HashSet<OsString>) -> bool {
    names.iter().map(Path::new).any(|p| p != name && note(p) && p.file_stem() == name.file_stem())
}

/// The drawing that is the note `name`'s and nobody else's, in `dir`, where `names` are. (Whose `Name.mtzy` is when there are two
/// notes of that name, only the container says.)
fn drawing(dir: &Path, name: &Path, names: &HashSet<OsString>) -> Option<PathBuf> {
    found(dir, names, name.as_os_str(), "", false)?;
    let own = found(dir, names, name.as_os_str(), ".mtzy", false);
    let short = || found(dir, names, name.file_stem()?, ".mtzy", false).filter(|_| !has_twin(name, names));
    own.or_else(short).map(|n| dir.join(n))
}

/// The drawings of the notes among `ways`, each with its note's way and its own: to be asked before they are renamed, and renamed
/// after them. One that is renamed itself in `ways` is left out.
pub fn drawings(ways: &[Pair]) -> Vec<(Pair, Pair)> {
    let own: HashSet<&Path> = ways.iter().map(|w| w.from.as_path()).collect();
    let mut folders: HashMap<&Path, HashSet<OsString>> = HashMap::new();
    let one = |w| {
        let w: &Pair = w;
        let (dir, name, to) = (w.from.parent()?, Path::new(w.from.file_name()?), w.to.file_name()?);
        if !note(name) || !note(Path::new(to)) {
            return None;
        }
        let names = folders.entry(dir).or_insert_with(|| names_in(dir));
        let from = drawing(dir, name, names).filter(|d| !own.contains(d.as_path()))?;
        Some((w.clone(), Pair { from, to: w.to.with_file_name(with_end(to, ".mtzy")) }))
    };
    ways.iter().filter_map(one).collect()
}

/// What the drawing `file` is to be called where it goes too: the one of the note `at`, which is called `new` there. None when it is
/// not that note's.
pub fn drawing_beside(file: &Path, at: &Path, new: &OsStr) -> Option<OsString> {
    let (dir, name) = (at.parent()?, Path::new(at.file_name()?));
    if file.parent() != Some(dir) || !note(name) {
        return None;
    }
    let is = |n: &OsStr| file.file_name() == Some(&with_end(n, ".mtzy"));
    (is(name.as_os_str()) || is(name.file_stem()?) && !has_twin(name, &names_in(dir))).then(|| with_end(new, ".mtzy"))
}

/// What belongs to the note `name` in `dir`, where `names` are; `chosen` is what goes already.
fn beside(dir: &Path, name: &Path, names: &HashSet<OsString>, chosen: &HashSet<PathBuf>, mv: bool) -> Vec<PathBuf> {
    let find = |name: &OsStr, end: &str, folder: bool| found(dir, names, name, end, folder);
    let stem = name.file_stem().unwrap_or_default();
    let pictures = markdown(name).then(|| find(stem, ".assets", true)).flatten();
    let (drawing, own) = (find(stem, ".mtzy", false), find(name.as_os_str(), ".mtzy", false));
    let others = if markdown(name) { old_pictures(dir, name, names, chosen, mv) } else { vec![] };
    if (pictures.is_none() && drawing.is_none() && own.is_none() && others.is_empty()) || find(name.as_os_str(), "", false).is_none() {
        return vec![];
    }
    let stays = |n: &OsString| {
        let p = Path::new(n);
        p != name && note(p) && p.file_stem() == Some(stem) && !chosen.contains(&dir.join(p))
    };
    let shared = mv && names.iter().any(stays);
    let theirs = [pictures.filter(|_| !shared), drawing.filter(|_| !shared), own];
    theirs.into_iter().flatten().chain(others).map(|n| dir.join(n)).collect()
}

/// The folders of pictures that the note `name` leads to and that are not called as it is: it was renamed since, or it is a copy. A
/// move takes none away from a note that stays, be it called like the folder or one that leads there too.
fn old_pictures(dir: &Path, name: &Path, names: &HashSet<OsString>, chosen: &HashSet<PathBuf>, mv: bool) -> Vec<OsString> {
    let folder = |n: &&OsString| {
        let p = Path::new(n);
        p.extension().is_some_and(|e| e == "assets") && p.file_stem() != name.file_stem() && !chosen.contains(&dir.join(p))
    };
    let mut to: Vec<&OsString> = names.iter().filter(folder).collect();
    to = linked(&dir.join(name), &to);
    to.retain(|n| std::fs::symlink_metadata(dir.join(n)).is_ok_and(|m| m.is_dir()));
    if mv && !to.is_empty() {
        let stay: Vec<&Path> =
            names.iter().map(Path::new).filter(|p| *p != name && markdown(p) && !chosen.contains(&dir.join(p))).collect();
        to.retain(|n| !stay.iter().any(|p| p.file_stem() == Path::new(n).file_stem()));
        let began = Instant::now();
        for p in stay {
            if to.is_empty() {
                break;
            }
            if began.elapsed() > PATIENCE {
                // (whose they are is not known: they stay, where they were found)
                return vec![];
            }
            let theirs = linked(&dir.join(p), &to);
            to.retain(|n| !theirs.contains(n));
        }
    }
    to.sort();
    to.into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);

    impl Tmp {
        /// A folder of these files (one ending in "/" is a folder with a picture in it).
        fn new(name: &str, files: &[&str]) -> Self {
            let d = std::env::temp_dir().join(format!("minos-notes-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("to")).unwrap();
            for f in files {
                let p = if f.ends_with('/') { d.join(f).join("map.png") } else { d.join(f) };
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, f).unwrap();
            }
            Self(d)
        }

        /// What goes along with `srcs`, by name.
        fn along(&self, srcs: &[&str], dest: &str, mv: bool) -> Vec<String> {
            let all = with_theirs(srcs.iter().map(|s| self.0.join(s)).collect(), &self.0.join(dest), mv);
            assert!(srcs.iter().all(|s| all.iter().filter(|p| **p == self.0.join(s)).count() == 1), "each once: {all:?}");
            let names = all.iter().map(|p| p.strip_prefix(&self.0).unwrap().to_string_lossy().into_owned());
            names.filter(|n| !srcs.contains(&n.as_str())).collect()
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_note_takes_its_pictures_and_its_drawing_along() {
        let t = Tmp::new("along", &["Trip.md", "Trip.assets/", "Trip.mtzy", "Trip.md.mtzy", "Trip 2.md", "Trip 2.assets/", "Trip.png"]);
        for mv in [true, false] {
            assert_eq!(t.along(&["Trip.md"], "to", mv), ["Trip.assets", "Trip.mtzy", "Trip.md.mtzy"]);
            assert_eq!(t.along(&["Trip.md", "Trip.assets", "Trip.mtzy"], "to", mv), ["Trip.md.mtzy"], "what was chosen too goes once");
            assert_eq!(t.along(&["Trip.assets", "Trip.png", "Trip.mtzy"], "to", mv), [""; 0], "only a note takes something along");
        }
        assert_eq!(t.along(&["Trip.md"], "", false), ["Trip.md.mtzy"], "beside itself its links still lead to the pictures");
        assert_eq!(t.along(&["Trip.md"], "", true), [""; 0], "it is there");
        std::os::unix::fs::symlink(&t.0, t.0.join("to/here")).unwrap();
        assert_eq!(t.along(&["Trip.md"], "to/here", false), [""; 0], "the same folder by a link");
    }

    /// YGG-729: under its whole name the drawing is the note's, however the container in it calls it.
    #[test]
    fn a_drawing_follows_the_new_name_of_its_note() {
        let t = Tmp::new(
            "renamed",
            &[
                "Trip.md",
                "Trip.mtzy",
                "Both.md",
                "Both.txt",
                "Both.mtzy",
                "Both.txt.mtzy",
                "Two.md",
                "Two.mtzy",
                "Two.md.mtzy",
                "a.png",
                "a.mtzy",
            ],
        );
        let of = |all: &[(&str, &str)]| -> Vec<(String, String)> {
            let ways: Vec<Pair> = all.iter().map(|(a, b)| Pair { from: t.0.join(a), to: t.0.join(b) }).collect();
            let name = |p: &Path| p.strip_prefix(&t.0).unwrap().to_string_lossy().into_owned();
            drawings(&ways).iter().map(|(_, w)| (name(&w.from), name(&w.to))).collect()
        };
        let one = |a: &str, b: &str| vec![(a.to_string(), b.to_string())];
        assert_eq!(of(&[("Trip.md", "Japan.md")]), one("Trip.mtzy", "Japan.md.mtzy"));
        assert_eq!(of(&[("Trip.md", "Trip.txt")]), one("Trip.mtzy", "Trip.txt.mtzy"));
        assert_eq!(of(&[("Trip.md", "Trip.bak")]), [], "that is no note any more: the drawing waits for it");
        assert_eq!(of(&[("Trip.md", "Japan.md"), ("Trip.mtzy", "ink.mtzy")]), [], "it gets a name of its own");
        assert_eq!(of(&[("Both.md", "One.md")]), [], "it may be the other one's");
        assert_eq!(of(&[("Both.txt", "One.txt")]), one("Both.txt.mtzy", "One.txt.mtzy"));
        assert_eq!(of(&[("Two.md", "One.md")]), one("Two.md.mtzy", "One.md.mtzy"), "its own goes before that of its short name");
        assert_eq!(of(&[("a.png", "b.png"), ("gone.md", "b.md")]), []);

        let beside = |file: &str, note: &str| drawing_beside(&t.0.join(file), &t.0.join(note), OsStr::new("New.md"));
        for (file, note) in [("Trip.mtzy", "Trip.md"), ("Both.txt.mtzy", "Both.txt"), ("Two.mtzy", "Two.md")] {
            assert_eq!(beside(file, note).unwrap(), "New.md.mtzy", "{file}");
        }
        for (file, note) in [("Both.mtzy", "Both.md"), ("Trip.mtzy", "Two.md"), ("a.mtzy", "a.png"), ("to/Trip.mtzy", "Trip.md")] {
            assert_eq!(beside(file, note), None, "{file}");
        }
    }

    /// YGG-739: the links lead to the pictures, whatever the note is called by now.
    #[test]
    fn a_renamed_note_takes_the_pictures_that_its_links_lead_to() {
        let t = Tmp::new("old-name", &["Japan.md", "Trip 1.assets/", "Rome.md", "Rome.assets/", "Else.assets/", "Japan.txt"]);
        let write = |name: &str, text: &str| std::fs::write(t.0.join(name), text).unwrap();
        for text in [
            "![map](Trip%201.assets/map.png)",
            "![map](<./Trip 1.assets/map.png>)",
            "<img src=\"Trip 1.assets/map.png\">",
            "![[Trip 1.assets/map.png]]",
        ] {
            write("Japan.md", text);
            for mv in [true, false] {
                assert_eq!(t.along(&["Japan.md"], "to", mv), ["Trip 1.assets"], "{text}");
            }
        }
        assert_eq!(t.along(&["Japan.md"], "", false), [""; 0], "a copy beside it leads to them where they are");
        assert_eq!(t.along(&["Japan.md", "Trip 1.assets"], "to", true), [""; 0], "once");
        // another place's folder of that name, one whose name only ends so, and the word alone
        for text in ["![](../Trip 1.assets/map.png)", "![](old/Trip 1.assets/map.png)", "![](My Trip 1.assets.png)", "Trip 1.assets"] {
            write("Japan.md", text);
            assert_eq!(t.along(&["Japan.md"], "to", true), [""; 0], "{text}");
        }
        // what a note that stays needs too: the one that is called so, or one that leads there
        write("Japan.md", "![](Rome.assets/map.png) ![](Trip%201.assets/map.png)");
        assert_eq!(t.along(&["Japan.md"], "to", true), ["Trip 1.assets"]);
        assert_eq!(t.along(&["Japan.md"], "to", false), ["Rome.assets", "Trip 1.assets"], "a copy takes nothing away");
        assert_eq!(t.along(&["Japan.md", "Rome.md"], "to", true), ["Rome.assets", "Trip 1.assets"]);
        write("Rome.md", "![](Trip%201.assets/map.png)");
        assert_eq!(t.along(&["Japan.md"], "to", true), [""; 0]);
        assert_eq!(t.along(&["Rome.md", "Japan.md"], "to", true), ["Rome.assets", "Trip 1.assets"]);
        // a plain text has no links
        write("Japan.txt", "![](Else.assets/map.png)");
        assert_eq!(t.along(&["Japan.txt"], "to", true), [""; 0]);
    }

    #[test]
    fn what_another_note_needs_too_is_not_moved_away() {
        let t = Tmp::new("shared", &["Trip.md", "Trip.txt", "Trip.assets/", "Trip.mtzy", "Trip.txt.mtzy"]);
        assert_eq!(t.along(&["Trip.md"], "to", true), [""; 0]);
        assert_eq!(t.along(&["Trip.md"], "to", false), ["Trip.assets", "Trip.mtzy"], "a copy takes nothing away");
        assert_eq!(t.along(&["Trip.txt"], "to", true), ["Trip.txt.mtzy"], "this one is its own by its name");
        assert_eq!(t.along(&["Trip.md", "Trip.txt"], "to", true), ["Trip.assets", "Trip.mtzy", "Trip.txt.mtzy"], "both go, all of it once");
    }

    #[test]
    fn a_link_or_a_folder_with_such_a_name_is_none_of_it() {
        let t = Tmp::new("links", &["Real.assets/", "Trip.md", "Trip.mtzy/", "Dir.md/", "Dir.assets/"]);
        std::os::unix::fs::symlink(t.0.join("Real.assets"), t.0.join("Trip.assets")).unwrap();
        assert_eq!(t.along(&["Trip.md", "Dir.md", "gone.md"], "to", true), [""; 0]);
    }
}
