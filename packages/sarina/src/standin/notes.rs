//! The stand-in's vault: made-up notes, and the ops `notes`, `note` and `note_save` on them as the host answers them (Sarina's
//! rust/sarina/src/app/notes.rs): a number for every change, parts, `reset` for a list that is not this one, removed paths.

use std::collections::BTreeMap;

use serde_json::{json, Value};

/// The most notes in one answer (the host's).
const PART: usize = 500;

struct Row {
    number: u64,
    title: String,
    tags: Vec<String>,
    modified: i64,
    text: String,
}

pub struct Notes {
    index: String,
    last: u64,
    rows: BTreeMap<String, Row>,
    gone: Vec<(u64, String)>,
}

/// The titles of a made-up vault, by folder; a line's words after `>` are the titles it links to.
const TITLES: &[(&str, &str)] = &[
    ("", "Home > Garden plan, Homework index\nHow I like things > Tea"),
    (
        "Guides",
        "Backups > Second disk, Restore a file\nRestore a file > Backups\nSecond disk\nPrinter > Network at home\nNetwork at home > Router\nRouter\n\
         Screenshots\nUpdates > Backups\nScreen brightness\nBluetooth headphones\nSharing a folder > Network at home",
    ),
    (
        "Lessons",
        "Read before you answer > Say what you do not know\nSay what you do not know\nLook at the file first > Read before you answer\nShort answers\n\
         Units > Short answers\nAsk when two things are meant\nOne step at a time\nNames of folders > Look at the file first\nDates > Units\n\
         Quote the error > Look at the file first\nCheck the sum",
    ),
    ("Lessons/Rust", "Borrowing > Lifetimes\nLifetimes\nError types > Borrowing\nTests first > Check the sum\nIterators > Borrowing\nFeature flags"),
    (
        "Projects/Garden",
        "Garden plan > Tomatoes, Compost, Rain barrel\nTomatoes > Seed list\nCompost\nRain barrel\nSeed list > Garden plan\nFrost dates > Garden plan, Tomatoes\nBeans > Seed list\nHerbs > Tea",
    ),
    (
        "Projects/Music server",
        "Music server > Second disk, Playlists\nPlaylists\nAlbum covers > Music server\nPhone app > Music server, Network at home\nOld records > Album covers",
    ),
    ("Decisions", "Backups go to the second disk > Backups, Second disk\nMetric units > Units\nNotes stay plain text\nOne calendar > Notes stay plain text"),
    ("Talks", "Tea > Herbs\nA trip to the coast > Packing list\nChess > Openings\nPacking list\nOpenings\nBread > Units\nFilms to watch\nThe neighbour's cat"),
    ("Reflections", "What went well in autumn > Tests first, Garden plan\nMistakes with dates > Dates\nQuestions I had to ask twice > Ask when two things are meant"),
    ("Homework", "Homework index > Borrowing, Lifetimes, Dates\nThe sum that was off > Check the sum\nThe wrong folder > Names of folders"),
];

impl Notes {
    /// The made-up vault, with days of a journal; with MORE than it has, plain notes up to that many, linked at random.
    pub fn new(now: i64, more: usize) -> Notes {
        let mut n = Notes { index: format!("standin-{now}"), last: 0, rows: BTreeMap::new(), gone: Vec::new() };
        let mut paths: BTreeMap<&str, String> = BTreeMap::new();
        let all =
            || TITLES.iter().flat_map(|(folder, lines)| lines.split('\n').map(move |l| (*folder, l.split_once(" > ").unwrap_or((l, "")))));
        for (folder, (title, _)) in all() {
            paths.insert(title, if folder.is_empty() { format!("{title}.md") } else { format!("{folder}/{title}.md") });
        }
        for (i, (_, (title, links))) in all().enumerate() {
            let list: String = links.split(", ").filter(|l| !l.is_empty()).map(|l| format!("- [[{l}]]\n")).collect();
            let more = if list.is_empty() { String::new() } else { format!("\n## See also\n\n{list}") };
            let text = format!(
                "---\ntags: [example]\nstatus: active\n---\n\n# {title}\n\nA made-up note about \"{}\". It stands here so that the window has something to show.\n{more}",
                title.to_lowercase()
            );
            n.put(&paths[title], &text, now - ((i * 37 % 150) as i64) * 86_400 - 3600);
        }
        for day in 0..45i64 {
            let to = all().nth((day as usize * 11) % 60).map_or("Tea", |x| x.1 .0);
            let text = format!("# Day {}\n\nWe talked about [[{to}]].\n", 45 - day);
            n.put(&format!("Daily/Day {:03}.md", 45 - day), &text, now - day * 86_400 - 60);
        }
        let folders = ["Archive", "Archive/Older", "Clippings", "Recipes", "Books", "People", "Places"];
        for i in n.rows.len()..more {
            let folder = folders[i * 7919 % 97 % folders.len()];
            let links: String = (1..=i % 4).map(|k| format!("[[Note {}]] ", 200 + i * (k * 31 + 7) % more.max(201))).collect();
            n.put(&format!("{folder}/Note {i}.md"), &format!("# Note {i}\n\n{links}\n"), now - (i as i64 * 7 % 900) * 86_400);
        }
        n
    }

    /// Writes the note PATH.
    pub fn put(&mut self, path: &str, text: &str, modified: i64) {
        self.last += 1;
        self.gone.retain(|g| g.1 != path);
        let title = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md").to_owned();
        let tags = if text.contains("tags: [example]") { vec!["example".to_owned()] } else { vec![] };
        self.rows.insert(path.to_owned(), Row { number: self.last, title, tags, modified, text: text.to_owned() });
    }

    pub fn remove(&mut self, path: &str) {
        if self.rows.remove(path).is_some() {
            self.last += 1;
            self.gone.push((self.last, path.to_owned()));
        }
    }

    pub fn last(&self) -> Value {
        json!({"index": self.index, "last": self.last})
    }

    /// The links of a text as they are written, without heading and alias.
    fn written(text: &str) -> impl Iterator<Item = &str> {
        text.lines().flat_map(crate::links::pieces).filter_map(|p| match p {
            crate::links::Piece::Link { to, .. } => Some(to),
            _ => None,
        })
    }

    fn row(&self, path: &str, r: &Row, by_title: &BTreeMap<&str, &str>) -> Value {
        let mut links: Vec<&str> = Vec::new();
        for to in Notes::written(&r.text).filter_map(|l| by_title.get(l)) {
            if *to != path && !links.contains(to) {
                links.push(to);
            }
        }
        json!({"path": path, "folder": path.rsplit_once('/').map_or("", |x| x.0), "title": r.title, "tags": r.tags,
            "modified_at": r.modified, "links": links})
    }

    fn by_title(&self) -> BTreeMap<&str, &str> {
        self.rows.iter().map(|(p, r)| (r.title.as_str(), p.as_str())).collect()
    }

    pub fn part(&self, index: &str, after: u64) -> Value {
        let known = index == self.index && after <= self.last;
        let after = if known { after } else { 0 };
        let mut all: Vec<(u64, &str, Option<&Row>)> =
            self.rows.iter().filter(|(_, r)| r.number > after).map(|(p, r)| (r.number, p.as_str(), Some(r))).collect();
        if after > 0 {
            all.extend(self.gone.iter().filter(|g| g.0 > after).map(|(n, p)| (*n, p.as_str(), None)));
        }
        all.sort_by_key(|x| x.0);
        let more = all.len() > PART;
        all.truncate(PART);
        let titles = self.by_title();
        let last = if more { all.last().map_or(after, |x| x.0) } else { self.last };
        let notes: Vec<Value> = all.iter().filter_map(|(_, p, r)| Some(self.row(p, (*r)?, &titles))).collect();
        let removed: Vec<&str> = all.iter().filter(|x| x.2.is_none()).map(|x| x.1).collect();
        json!({"index": self.index, "reset": !known, "last": last, "more": more, "total": self.rows.len(), "notes": notes, "removed": removed})
    }

    /// A note changed at the window, as the host takes it (rust/sarina/src/vault/edit.rs).
    pub fn save(&mut self, path: &str, version: &str, text: &str, now: i64) -> Result<Value, (&'static str, String)> {
        let r = self.rows.get(path).ok_or(("not_found", "no such note".to_owned()))?;
        if path == "Home.md" {
            return Err(("refused", "this note is protected: Sarina's programs never change it".into()));
        }
        if text.trim().is_empty() {
            return Err(("refused", "the note would be empty".into()));
        }
        if r.number.to_string() != version {
            return Err(("conflict", "the note was changed meanwhile".into()));
        }
        self.put(path, text, now);
        Ok(self.note(path).expect("just written"))
    }

    pub fn note(&self, path: &str) -> Option<Value> {
        let r = self.rows.get(path)?;
        let titles = self.by_title();
        let mut v = self.row(path, r, &titles);
        let targets: serde_json::Map<String, Value> =
            Notes::written(&r.text).filter_map(|l| Some((l.to_owned(), Value::from(*titles.get(l)?)))).collect();
        let by: Vec<&str> = self
            .rows
            .iter()
            .filter(|(p, r)| p.as_str() != path && Notes::written(&r.text).any(|l| titles.get(l) == Some(&path)))
            .map(|(p, _)| p.as_str())
            .collect();
        v["text"] = r.text.as_str().into();
        v["redacted"] = false.into();
        let protected = path == "Home.md";
        v["protected"] = protected.into();
        v["editable"] = (!protected).into();
        v["version"] = r.number.to_string().into();
        v["file"] = format!("/home/example/Documents/Notes/{path}").into();
        v["targets"] = targets.into();
        v["linked_from"] = by.into();
        Some(v)
    }
}
