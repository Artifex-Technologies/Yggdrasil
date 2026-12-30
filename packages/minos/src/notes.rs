//! A note is more than one file: `Name.md` can have its pictures in the folder `Name.assets` and its drawing in `Name.mtzy` or
//! `Name.md.mtzy` beside it (Saga's rule, its docs/MTZY.md). What is copied or moved of a note takes them along (YGG-433).

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::path::{Path, PathBuf};

/// The endings of Markdown, whose text can link to pictures. A plain text file can only have a drawing.
const MARKDOWN: [&str; 9] = ["md", "markdown", "mdown", "mkd", "mkdn", "mdwn", "mdtxt", "mdtext", "rmd"];

fn markdown(name: &Path) -> bool {
    name.extension().and_then(OsStr::to_str).is_some_and(|e| MARKDOWN.contains(&e.to_lowercase().as_str()))
}

fn note(name: &Path) -> bool {
    markdown(name) || name.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"))
}

/// `srcs`, and after each note among them its pictures and its drawing, for a transfer to `dest`. A copy into the folder it is in
/// already gets nothing more: its links lead to the pictures that are there. What another note of the same name (`Name.txt` beside
/// `Name.md`) may need too is not moved away from that one.
pub fn with_theirs(srcs: Vec<PathBuf>, dest: &Path, mv: bool) -> Vec<PathBuf> {
    // (each thing goes once, also what two of the notes have together)
    let mut chosen: HashSet<PathBuf> = srcs.iter().cloned().collect();
    // a folder is read once, however many of its notes go: the names in it, none when it is `dest`
    let mut folders: HashMap<PathBuf, HashSet<OsString>> = HashMap::new();
    let names_in = |dir: &Path| {
        let real = std::fs::canonicalize(dir).ok();
        let there = real.is_some() && real == std::fs::canonicalize(dest).ok();
        let read = (!there).then(|| std::fs::read_dir(dir).ok()).flatten();
        read.into_iter().flatten().flatten().map(|e| e.file_name()).collect()
    };
    let mut out = Vec::with_capacity(srcs.len());
    for src in srcs {
        let mut theirs = match (src.parent(), src.file_name().map(Path::new)) {
            (Some(dir), Some(name)) if note(name) => {
                let names = folders.entry(dir.to_path_buf()).or_insert_with(|| names_in(dir));
                beside(dir, name, names, &chosen, mv)
            }
            _ => vec![],
        };
        theirs.retain(|p| chosen.insert(p.clone()));
        out.push(src);
        out.extend(theirs);
    }
    out
}

/// What belongs to the note `name` in `dir`, where `names` are; `chosen` is what goes already.
fn beside(dir: &Path, name: &Path, names: &HashSet<OsString>, chosen: &HashSet<PathBuf>, mv: bool) -> Vec<PathBuf> {
    // (`name` with `end` after it, when that is there and no link)
    let find = |name: &OsStr, end: &str, folder: bool| {
        let mut n = name.to_os_string();
        n.push(end);
        let is = |m: Metadata| if folder { m.is_dir() } else { m.is_file() };
        (names.contains(&n) && std::fs::symlink_metadata(dir.join(&n)).is_ok_and(is)).then_some(n)
    };
    let stem = name.file_stem().unwrap_or_default();
    let pictures = markdown(name).then(|| find(stem, ".assets", true)).flatten();
    let (drawing, own) = (find(stem, ".mtzy", false), find(name.as_os_str(), ".mtzy", false));
    if (pictures.is_none() && drawing.is_none() && own.is_none()) || find(name.as_os_str(), "", false).is_none() {
        return vec![];
    }
    let stays = |n: &OsString| {
        let p = Path::new(n);
        p != name && note(p) && p.file_stem() == Some(stem) && !chosen.contains(&dir.join(p))
    };
    let shared = mv && names.iter().any(stays);
    let theirs = [pictures.filter(|_| !shared), drawing.filter(|_| !shared), own];
    theirs.into_iter().flatten().map(|n| dir.join(n)).collect()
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
        assert_eq!(t.along(&["Trip.md"], "", false), [""; 0], "beside itself its links still lead to the pictures");
        std::os::unix::fs::symlink(&t.0, t.0.join("to/here")).unwrap();
        assert_eq!(t.along(&["Trip.md"], "to/here", false), [""; 0], "the same folder by a link");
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
