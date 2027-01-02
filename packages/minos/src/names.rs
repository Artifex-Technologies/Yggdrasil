//! New names for several files and folders at once (YGG-704): what each is called by one rule, what is wrong with a name before
//! anything is renamed, and the renaming itself, which replaces nothing, also when names change places among themselves.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::fileops;
use crate::fmt;
use crate::notes;
use crate::undo::Pair;

/// What the form of a name has instead of these. No name has them already: a file with `<` in its name cannot be on most drives.
pub const NAME: &str = "<name>";
pub const NUMBER: &str = "<number>";
pub const DATE: &str = "<date>";

/// The longest name that Linux's file systems take, in bytes.
const LONGEST: usize = 255;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Letters {
    #[default]
    AsTheyAre,
    Small,
    Capital,
    /// The First Of Each Word.
    Words,
}

impl Letters {
    pub const ALL: [Letters; 4] = [Letters::AsTheyAre, Letters::Small, Letters::Capital, Letters::Words];

    pub fn label(self) -> &'static str {
        match self {
            Letters::AsTheyAre => "No change",
            Letters::Small => "all lowercase",
            Letters::Capital => "ALL UPPERCASE",
            Letters::Words => "Capitalize Each Word",
        }
    }

    fn of(self, text: &str) -> String {
        match self {
            Letters::AsTheyAre => text.into(),
            Letters::Small => text.to_lowercase(),
            Letters::Capital => text.to_uppercase(),
            Letters::Words => {
                let (mut out, mut inside) = (String::with_capacity(text.len()), false);
                for c in text.chars() {
                    if inside {
                        out.extend(c.to_lowercase());
                    } else {
                        out.extend(c.to_uppercase());
                    }
                    // "don't" is one word
                    inside = c.is_alphanumeric() || (inside && c == '\'');
                }
                out
            }
        }
    }
}

/// How the names are made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Every one of these goes, and `with` comes in its place. Nothing when empty.
    pub find: String,
    pub with: String,
    /// "a" is not "A" when looking for it.
    pub exact: bool,
    pub letters: Letters,
    /// The name from its parts: text with [`NAME`], [`NUMBER`] and [`DATE`].
    pub form: String,
    /// The first number.
    pub from: u32,
    /// The extension is changed as the name is. Otherwise it stays.
    pub extension: bool,
}

impl Default for Rule {
    fn default() -> Self {
        let (find, with) = Default::default();
        Self { find, with, exact: false, letters: Letters::AsTheyAre, form: NAME.into(), from: 1, extension: false }
    }
}

/// Something that is to be renamed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
    pub modified: Option<SystemTime>,
}

impl Item {
    /// Its name now. None when that is no text: nothing can be made of it.
    pub fn name(&self) -> Option<&str> {
        self.path.file_name()?.to_str()
    }
}

/// `text` with `with` for each `find`.
fn replaced(text: &str, find: &str, with: &str, exact: bool) -> String {
    if find.is_empty() {
        return text.into();
    }
    if exact {
        return text.replace(find, with);
    }
    let small: Vec<char> = find.chars().flat_map(char::to_lowercase).collect();
    // where it ends when it is at the start of `rest`; a small letter can be longer than its capital
    let at = |rest: &str| {
        let mut left = &small[..];
        for (i, c) in rest.char_indices() {
            for l in c.to_lowercase() {
                left = left.strip_prefix(&[l])?;
            }
            if left.is_empty() {
                return Some(i + c.len_utf8());
            }
        }
        None
    };
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(c) = rest.chars().next() {
        if let Some(end) = at(rest) {
            out.push_str(with);
            rest = &rest[end..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

impl Rule {
    /// The new name of each of `items`, in their order, which is what they are numbered by. A name that is no text stays.
    pub fn names(&self, items: &[Item]) -> Vec<String> {
        let last = u64::from(self.from) + items.len().saturating_sub(1) as u64;
        let wide = last.to_string().len();
        let change = |text: &str| self.letters.of(&replaced(text, &self.find, &self.with, self.exact));
        items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let Some(name) = item.name() else {
                    return item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                };
                // ".profile" is a name, not an extension
                let (stem, ext) = match name.rfind('.') {
                    Some(dot) if dot > 0 && !item.is_dir => name.split_at(dot),
                    _ => (name, ""),
                };
                let number = format!("{:0wide$}", u64::from(self.from) + i as u64);
                let date = item.modified.map(|t| fmt::stamp(t)[..10].to_string()).unwrap_or_default();
                // the name last: what it has in it is not looked through again
                let new = self.form.replace(NUMBER, &number).replace(DATE, &date).replace(NAME, &change(stem));
                new + &if self.extension { change(ext) } else { ext.into() }
            })
            .collect()
    }
}

/// What is wrong with a new name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The old one is no text.
    NoText,
    Empty,
    Letter,
    Long,
    /// Two of them get it.
    Twice,
    /// Something else has it.
    Taken,
}

impl Fault {
    pub fn said(self) -> &'static str {
        match self {
            Fault::NoText => "its name can't be read as text",
            Fault::Empty => "no name",
            Fault::Letter => "/ and \\ can't be used in a name",
            Fault::Long => "too long",
            Fault::Twice => "more than one item would have this name",
            Fault::Taken => "already exists",
        }
    }
}

/// What is wrong with each of the `new` names, when `there` is all that is in the folders of `items`.
pub fn faults(items: &[Item], new: &[String], there: &HashSet<PathBuf>) -> Vec<Option<Fault>> {
    let to: Vec<PathBuf> = items.iter().zip(new).map(|(i, n)| i.path.with_file_name(n)).collect();
    let mut times: HashMap<&Path, usize> = HashMap::new();
    to.iter().for_each(|p| *times.entry(p).or_default() += 1);
    let ours: HashSet<&Path> = items.iter().map(|i| i.path.as_path()).collect();
    let fault = |((item, new), to): ((&Item, &String), &PathBuf)| match new.trim() {
        _ if item.name().is_none() => Some(Fault::NoText),
        "" | "." | ".." => Some(Fault::Empty),
        _ if new.contains(['/', '\\', '\0']) => Some(Fault::Letter),
        _ if new.len() > LONGEST => Some(Fault::Long),
        _ if times[to.as_path()] > 1 => Some(Fault::Twice),
        // one of them has it now, and gets another or keeps it
        _ if ours.contains(to.as_path()) => None,
        _ => there.contains(to).then_some(Fault::Taken),
    };
    items.iter().zip(new).zip(&to).map(fault).collect()
}

/// Everything in the folders that `items` are in. A folder that cannot be read adds nothing: the renaming finds out.
pub fn all_there(items: &[Item]) -> HashSet<PathBuf> {
    let folders: HashSet<&Path> = items.iter().filter_map(|i| i.path.parent()).collect();
    folders.into_iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path()).collect()
}

/// What to rename to what, in the order that [`rename_all`] needs: what is deeper goes first, or its way would be another by then.
pub fn ways(items: &[Item], new: &[String]) -> Vec<Pair> {
    let mut by_folder: BTreeMap<(std::cmp::Reverse<usize>, PathBuf), Vec<Pair>> = BTreeMap::new();
    for (item, new) in items.iter().zip(new) {
        let to = item.path.with_file_name(new);
        if to != item.path {
            let folder = item.path.parent().unwrap_or(Path::new("/")).to_path_buf();
            let deep = std::cmp::Reverse(folder.components().count());
            by_folder.entry((deep, folder)).or_default().push(Pair { from: item.path.clone(), to });
        }
    }
    by_folder.into_values().flatten().collect()
}

/// What became of them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Renamed {
    pub done: Vec<Pair>,
    /// Something else has the place of these.
    pub taken: Vec<Pair>,
    /// How many are not there any more.
    pub gone: usize,
    /// Why the others kept their name.
    pub failed: Vec<String>,
}

/// Renames each of `ways` within its folder. Those in one folder can take each other's names, in a circle too; nothing is replaced.
/// The folders come one after the other as they are given.
pub fn rename_all(ways: &[Pair]) -> Renamed {
    let mut out = Renamed::default();
    for folder in ways.chunk_by(|a, b| a.from.parent() == b.from.parent()) {
        in_one_folder(folder, &mut out);
    }
    out
}

/// The same, and the drawing of each note among them gets its note's new name (notes.rs): these are `done` after all the others.
pub fn rename_with_drawings(ways: &[Pair]) -> Renamed {
    let drawings = notes::drawings(ways);
    let mut out = rename_all(ways);
    out.drawings(drawings);
    out
}

/// One file or folder, and its drawing when it is a note.
pub fn rename_one(path: &Path, name: &str) -> io::Result<Renamed> {
    let way = Pair { from: path.into(), to: path.with_file_name(name) };
    let drawings = notes::drawings(std::slice::from_ref(&way));
    fileops::rename(path, name)?;
    let mut out = Renamed { done: vec![way], ..Default::default() };
    out.drawings(drawings);
    Ok(out)
}

fn in_one_folder(ways: &[Pair], out: &mut Renamed) {
    // who waits for the name that this one has
    let waits: HashMap<&Path, usize> = ways.iter().enumerate().map(|(i, w)| (w.to.as_path(), i)).collect();
    let has: HashSet<&Path> = ways.iter().map(|w| w.from.as_path()).collect();
    let mut left: Vec<bool> = vec![true; ways.len()];
    let mut ready: VecDeque<usize> = (0..ways.len()).filter(|i| !has.contains(ways[*i].to.as_path())).collect();
    // a circle has nobody to begin with: one of it steps aside
    let mut aside: Option<(usize, PathBuf)> = None;
    let mut next = 0;
    loop {
        while let Some(i) = ready.pop_front() {
            left[i] = false;
            let w = &ways[i];
            let from = aside.take_if(|(who, _)| *who == i).map(|(_, at)| at);
            match rename(from.as_deref().unwrap_or(&w.from), &w.to) {
                Ok(()) => out.done.push(w.clone()),
                Err(e) => out.failed(w, from, e),
            }
            // the name is free now, or never will be: that one is told by the drive
            ready.extend(waits.get(w.from.as_path()).filter(|i| left[**i]));
        }
        let Some(i) = (next..ways.len()).find(|i| left[*i]) else { return };
        next = i;
        let w = &ways[i];
        // (its own name in other letters, on a drive that has one name for both, is nobody's: `rename` knows how)
        match fileops::step_aside(&w.from) {
            Ok(at) => {
                aside = Some((i, at));
                ready.extend(waits.get(w.from.as_path()).filter(|i| left[**i]));
            }
            Err(e) => {
                left[i] = false;
                out.failed(w, None, e);
                ready.extend(waits.get(w.from.as_path()).filter(|i| left[**i]));
            }
        }
    }
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let name = to.file_name().map(OsString::from).and_then(|n| n.into_string().ok());
    let name = name.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid name"))?;
    fileops::rename(from, &name).map(drop)
}

impl Renamed {
    /// The `drawings` whose notes were renamed.
    fn drawings(&mut self, mut drawings: Vec<(Pair, Pair)>) {
        let done: HashSet<&Path> = self.done.iter().map(|w| w.from.as_path()).collect();
        drawings.retain(|(note, _)| done.contains(note.from.as_path()));
        let r = rename_all(&drawings.into_iter().map(|(_, w)| w).collect::<Vec<_>>());
        self.done.extend(r.done);
        self.taken.extend(r.taken);
        self.failed.extend(r.failed);
    }

    /// `w` was not renamed, and is `aside` if it went there.
    fn failed(&mut self, w: &Pair, aside: Option<PathBuf>, e: io::Error) {
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let now = aside.filter(|at| rename(at, &w.from).is_err());
        match (now, e.kind()) {
            (Some(at), _) => self.failed.push(format!("{}: {e}. It's now called {}", name(&w.from), name(&at))),
            (None, io::ErrorKind::AlreadyExists) => self.taken.push(w.clone()),
            (None, io::ErrorKind::NotFound) => {
                self.gone += 1;
                self.failed.push(format!("{} is no longer there", name(&w.from)));
            }
            _ => self.failed.push(format!("{}: {e}", name(&w.from))),
        }
    }

    /// What to say about those that kept their name.
    pub fn problems(&self) -> Vec<String> {
        let taken = |w: &Pair| format!("something else is now called {}", w.to.file_name().unwrap_or_default().to_string_lossy());
        self.taken.iter().map(taken).chain(self.failed.iter().cloned()).collect()
    }

    /// The way back: the folders the other way round, so that each is found by the name it has then.
    pub fn back(done: &[Pair]) -> Vec<Pair> {
        done.iter().rev().map(|w| Pair { from: w.to.clone(), to: w.from.clone() }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn items(names: &[&str]) -> Vec<Item> {
        let modified = Some(UNIX_EPOCH + Duration::from_secs(1_800_000_000));
        names.iter().map(|n| Item { path: Path::new("/d").join(n.trim_end_matches('/')), is_dir: n.ends_with('/'), modified }).collect()
    }

    fn named(rule: Rule, names: &[&str]) -> Vec<String> {
        rule.names(&items(names))
    }

    fn rule(form: &str) -> Rule {
        Rule { form: form.into(), ..Default::default() }
    }

    /// Two notes that change places keep each its own drawing, and one that keeps its name keeps its drawing's too.
    #[test]
    fn the_drawings_go_with_the_notes_that_were_renamed() {
        let t = Tmp::new("drawings", &["a.md", "a.mtzy", "b.md", "b.md.mtzy", "c.md", "c.mtzy"]);
        let r = t.rename_notes(&[("a.md", "b.md"), ("b.md", "a.md")]);
        assert_eq!((r.done.len(), r.problems()), (4, vec![]));
        let swapped = ["a.md.mtzy=b.md.mtzy", "a.md=b.md", "b.md.mtzy=a.mtzy", "b.md=a.md", "c.md=c.md", "c.mtzy=c.mtzy"];
        assert_eq!(t.files(), swapped);
        assert_eq!(rename_all(&Renamed::back(&r.done)).problems(), [""; 0]);
        assert_eq!(t.files(), ["a.md=a.md", "a.mtzy=a.mtzy", "b.md.mtzy=b.md.mtzy", "b.md=b.md", "c.md=c.md", "c.mtzy=c.mtzy"]);
        // the note's new name is taken: both stay
        let r = t.rename_notes(&[("c.md", "a.md")]);
        assert_eq!((r.done.len(), r.taken.len()), (0, 1));
        assert!(t.0.join("c.mtzy").exists());
        // only the drawing's is: that is said
        let r = rename_one(&t.0.join("b.md"), "d.md").unwrap();
        assert_eq!(r.done.len(), 2);
        std::fs::write(t.0.join("e.md.mtzy"), "left over").unwrap();
        let r = rename_one(&t.0.join("d.md"), "e.md").unwrap();
        assert_eq!((r.done.len(), r.problems()), (1, vec!["something else is now called e.md.mtzy".to_string()]));
        assert!(t.0.join("d.md.mtzy").exists());
    }

    #[test]
    fn a_name_is_made_by_the_rule() {
        let all = ["IMG_2031.JPG", "img_2032.jpg", ".profile", "Trip 2026.old/", "archive.tar.gz"];
        assert_eq!(named(Rule::default(), &all), ["IMG_2031.JPG", "img_2032.jpg", ".profile", "Trip 2026.old", "archive.tar.gz"]);
        let find = |find: &str, with: &str, exact| Rule { find: find.into(), with: with.into(), exact, ..Default::default() };
        assert_eq!(named(find("img_", "Crete ", false), &all)[..2], ["Crete 2031.JPG", "Crete 2032.jpg"]);
        assert_eq!(named(find("img_", "Crete ", true), &all)[..2], ["IMG_2031.JPG", "Crete 2032.jpg"]);
        assert_eq!(named(find("jpg", "x", false), &all)[..2], ["IMG_2031.JPG", "img_2032.jpg"], "the extension stays");
        assert_eq!(named(Rule { extension: true, ..find("jpg", "png", false) }, &all)[..2], ["IMG_2031.png", "img_2032.png"]);

        assert_eq!(named(rule("Crete <number>"), &all[..2]), ["Crete 1.JPG", "Crete 2.jpg"]);
        assert_eq!(
            named(Rule { from: 99, ..rule("<date> <number> <name>") }, &all[..2]),
            ["2027-01-15 099 IMG_2031.JPG", "2027-01-15 100 img_2032.jpg"]
        );
        let letters = |letters| Rule { letters, extension: true, ..Default::default() };
        assert_eq!(named(letters(Letters::Small), &all)[0], "img_2031.jpg");
        assert_eq!(named(letters(Letters::Capital), &all)[4], "ARCHIVE.TAR.GZ");
        assert_eq!(
            named(Rule { extension: false, ..letters(Letters::Words) }, &["don't STOP the-music.MP3"]),
            ["Don't Stop The-Music.MP3"]
        );
        // what is in a name is not a part of the form
        assert_eq!(named(rule("<name> <number>"), &["<number>.txt"]), ["<number> 1.txt"]);
        assert_eq!(named(rule("<number> <date>"), &["a"].map(|a| a))[0].len(), "1 2027-01-15".len());
    }

    #[test]
    fn letters_that_change_their_length_are_found() {
        assert_eq!(replaced("İstanbul und STRASSE", "i̇s", "x", false), "xtanbul und STRASSE");
        assert_eq!(replaced("ÄÄÄ", "ää", "o", false), "oÄ");
        assert_eq!(replaced("aaa", "", "b", false), "aaa");
        assert_eq!(replaced("日本語", "本", "", false), "日語");
    }

    #[test]
    fn what_cannot_be_is_said_before() {
        let all = items(&["a", "b", "c", "d", "e", "f"]);
        let there: HashSet<PathBuf> = ["a", "b", "c", "d", "e", "f", "other"].iter().map(|n| Path::new("/d").join(n)).collect();
        let long = "x".repeat(256);
        let new = |n: [&str; 6]| faults(&all, &n.map(String::from), &there);
        assert_eq!(
            new(["", " ", "x/y", &long, "other", "f"]),
            [Fault::Empty, Fault::Empty, Fault::Letter, Fault::Long, Fault::Taken, Fault::Twice]
                .into_iter()
                .take(5)
                .map(Some)
                .chain([None])
                .collect::<Vec<_>>()
        );
        assert_eq!(
            new(["b", "c", "a", "d", "x", "x"]),
            [None, None, None, None, Some(Fault::Twice), Some(Fault::Twice)],
            "places are changed"
        );
        assert_eq!(new(["b", "b", "c", "d", "e", "f"])[..2], [Some(Fault::Twice); 2], "one that keeps its name counts too");
        use std::os::unix::ffi::OsStrExt;
        let odd = Item { path: Path::new("/d").join(std::ffi::OsStr::from_bytes(b"\xe9")), is_dir: false, modified: None };
        assert_eq!(faults(std::slice::from_ref(&odd), &Rule::default().names(std::slice::from_ref(&odd)), &there), [Some(Fault::NoText)]);
    }

    struct Tmp(PathBuf);

    impl Tmp {
        /// Each file has its own name in it.
        fn new(tag: &str, files: &[&str]) -> Self {
            let d = std::env::temp_dir().join(format!("minos-names-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let t = Self(d);
            for f in files {
                std::fs::create_dir_all(t.0.join(f).parent().unwrap()).unwrap();
                std::fs::write(t.0.join(f), f).unwrap();
            }
            t
        }

        fn items(&self, all: &[&str]) -> Vec<Item> {
            all.iter().map(|n| self.0.join(n)).map(|path| Item { is_dir: path.is_dir(), path, modified: None }).collect()
        }

        fn rename(&self, all: &[(&str, &str)]) -> (Vec<Pair>, Renamed) {
            let (from, new): (Vec<_>, Vec<_>) = all.iter().map(|(a, b)| (*a, b.to_string())).unzip();
            let ways = ways(&self.items(&from), &new);
            let r = rename_all(&ways);
            (ways, r)
        }

        /// The same as the window does it.
        fn rename_notes(&self, all: &[(&str, &str)]) -> Renamed {
            let (from, new): (Vec<_>, Vec<_>) = all.iter().map(|(a, b)| (*a, b.to_string())).unzip();
            rename_with_drawings(&ways(&self.items(&from), &new))
        }

        /// Every file, and the name it had at first.
        fn files(&self) -> Vec<String> {
            fn look(top: &Path, dir: &Path, all: &mut Vec<String>) {
                for e in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
                    if e.is_dir() {
                        look(top, &e, all);
                    } else {
                        all.push(format!("{}={}", e.strip_prefix(top).unwrap().display(), std::fs::read_to_string(&e).unwrap()));
                    }
                }
            }
            let mut all = vec![];
            look(&self.0, &self.0, &mut all);
            all.sort();
            all
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn names_change_places_and_come_back() {
        let t = Tmp::new("circle", &["1", "2", "3", "a", "b", "x", "1 (2)"]);
        let was = t.files();
        // a circle, a chain, a pair, and one whose name is where a circle would step aside to
        let (ways, r) = t.rename(&[("1", "2"), ("2", "3"), ("3", "1"), ("a", "b"), ("b", "c"), ("x", "x"), ("1 (2)", "1 (3)")]);
        assert_eq!((ways.len(), r.done.len(), r.failed.as_slice(), r.taken.len()), (6, 6, &[][..], 0));
        assert_eq!(t.files(), ["1 (3)=1 (2)", "1=3", "2=1", "3=2", "b=a", "c=b", "x=x"]);
        let back = rename_all(&Renamed::back(&r.done));
        assert_eq!((back.done.len(), t.files()), (6, was));
    }

    #[test]
    fn a_folder_and_what_is_in_it_at_once() {
        let t = Tmp::new("deep", &["trip/a", "trip/deep/b", "c"]);
        let was = t.files();
        let (_, r) = t.rename(&[("trip", "Crete"), ("trip/a", "a1"), ("trip/deep", "inside"), ("trip/deep/b", "b1"), ("c", "c1")]);
        assert_eq!((r.done.len(), r.failed.as_slice()), (5, &[][..]));
        assert_eq!(t.files(), ["Crete/a1=trip/a", "Crete/inside/b1=trip/deep/b", "c1=c"]);
        let back = rename_all(&Renamed::back(&r.done));
        assert_eq!((back.failed.as_slice(), t.files()), (&[][..], was));
    }

    /// Something came to one of the places meanwhile, and something else went.
    #[test]
    fn nothing_is_replaced_and_nothing_is_lost() {
        let t = Tmp::new("taken", &["1", "2", "3", "new", "gone", "a", "b"]);
        let from = ["1", "2", "3", "gone", "a", "b"];
        let ways = ways(&t.items(&from), &["2", "3", "new", "x", "b", "a"].map(String::from));
        std::fs::remove_file(t.0.join("gone")).unwrap();
        let r = rename_all(&ways);
        // (3 cannot go, so 2 cannot, so 1 cannot; the others can)
        assert_eq!((r.done.len(), r.taken.len(), r.gone, r.failed.as_slice()), (2, 3, 1, &["gone is no longer there".to_string()][..]));
        assert_eq!(r.taken[0].from, t.0.join("3"), "the one that is in the way of the others comes first");
        assert_eq!(t.files(), ["1=1", "2=2", "3=3", "a=b", "b=a", "new=new"]);
    }

    #[test]
    fn a_folder_nothing_can_be_changed_in_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let t = Tmp::new("shut", &["d/1", "d/2"]);
        let mode = |m| std::fs::set_permissions(t.0.join("d"), std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let (_, r) = t.rename(&[("d/1", "2"), ("d/2", "1")]);
        mode(0o755);
        // SAFETY: always succeeds
        if unsafe { libc::geteuid() } == 0 {
            // (nothing is shut for root, which CI runs as)
            assert_eq!(t.files(), ["d/1=d/2", "d/2=d/1"]);
        } else {
            assert_eq!((r.done.len(), r.failed.len(), r.taken.len()), (0, 1, 1), "{r:?}");
            assert_eq!(t.files(), ["d/1=d/1", "d/2=d/2"]);
        }
    }
}
