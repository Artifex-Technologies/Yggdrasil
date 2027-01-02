//! Settings > Default apps: which program opens each kind of file (text and Markdown, PDFs, pictures, music, video, archives,
//! the web, folders, mail). The choices are the installed programs that say they can open that kind; the answer is stored the
//! standard way (`xdg-mime default`, which writes ~/.config/mimeapps.list), so every program that asks sees it.

use std::collections::BTreeMap;

use crate::appmgr;

/// One row: a kind of file and the types that go with it. The first type is the one asked about.
pub struct Kind {
    pub name: &'static str,
    /// Which files these are, where the name does not say it.
    pub what: Option<&'static str>,
    pub mimes: &'static [&'static str],
}

pub const KINDS: &[Kind] = &[
    Kind {
        name: "Text and Markdown",
        what: Some("Notes, .md files, and .txt files"),
        mimes: &["text/markdown", "text/x-markdown", "text/plain"],
    },
    Kind {
        name: "Documents",
        what: Some("Word, OpenDocument, and RTF files"),
        mimes: &[
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/msword",
            "application/vnd.oasis.opendocument.text",
            "application/rtf",
        ],
    },
    Kind { name: "PDF", what: None, mimes: &["application/pdf"] },
    Kind {
        name: "Web browser",
        what: Some("Links and web pages"),
        mimes: &["x-scheme-handler/http", "x-scheme-handler/https", "text/html"],
    },
    Kind {
        name: "Pictures",
        what: Some("PNG, JPEG, GIF, WebP, SVG, and other formats the app can open"),
        mimes: &["image/png", "image/jpeg", "image/gif", "image/webp", "image/svg+xml"],
    },
    Kind {
        name: "Music",
        what: Some("MP3, FLAC, Ogg, WAV, and other formats the app can open"),
        mimes: &["audio/mpeg", "audio/flac", "audio/ogg", "audio/x-wav"],
    },
    Kind {
        name: "Video",
        what: Some("MP4, Matroska, WebM, and other formats the app can open"),
        mimes: &["video/mp4", "video/x-matroska", "video/webm"],
    },
    Kind {
        name: "Archives",
        what: Some("ZIP, tar, 7z, and gzip"),
        mimes: &["application/zip", "application/x-tar", "application/x-7z-compressed", "application/gzip"],
    },
    Kind { name: "Folders", what: None, mimes: &["inode/directory"] },
    Kind { name: "Email", what: Some("Email links"), mimes: &["x-scheme-handler/mailto"] },
];

/// A program that can be chosen: its desktop file name and the name shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

/// What the page shows for one kind.
#[derive(Clone, Debug)]
pub struct Row {
    pub kind: usize,
    pub current: String,
    pub choices: Vec<Choice>,
}

/// The installed programs with the types they open (desktop file name, shown name, types).
fn programs() -> Vec<(String, String, Vec<String>)> {
    let mut seen = BTreeMap::new();
    for dir in appmgr::desktop_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if !id.ends_with(".desktop") || seen.contains_key(&id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let d = appmgr::parse_desktop(&text);
            if d.get("NoDisplay").map(|v| v == "true").unwrap_or(false) || d.get("Hidden").map(|v| v == "true").unwrap_or(false) {
                continue;
            }
            let (Some(name), Some(mt)) = (d.get("Name"), d.get("MimeType")) else { continue };
            seen.insert(id, (name.clone(), mt.split(';').filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>()));
        }
    }
    seen.into_iter().map(|(id, (n, m))| (id, n, m)).collect()
}

/// The current answer for a type, as a desktop file name ("" when nothing is set).
fn current(mime: &str) -> String {
    crate::sys::run("xdg-mime", &["query", "default", mime]).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Reads everything the page needs.
pub fn load() -> Vec<Row> {
    let progs = programs();
    KINDS
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let mut choices: Vec<Choice> = progs
                .iter()
                .filter(|(_, _, m)| k.mimes.iter().any(|x| m.iter().any(|y| y == x)))
                .map(|(id, n, _)| Choice { id: id.clone(), name: n.clone() })
                .collect();
            choices.sort_by_key(|a| a.name.to_lowercase());
            Row { kind: i, current: current(k.mimes[0]), choices }
        })
        .collect()
}

/// The types an answer is for: the kind's own and, of pictures, music and video, every other one the program says it opens (HEIC, Opus).
/// A program for something else has types of many kinds, and only those of the row are meant.
fn types<'a>(k: &Kind, opens: &'a [String]) -> Vec<&'a str> {
    let mut all: Vec<&str> = k.mimes.to_vec();
    if let Some(family) = ["image/", "audio/", "video/"].into_iter().find(|f| k.mimes[0].starts_with(f)) {
        all.extend(opens.iter().map(String::as_str).filter(|m| m.starts_with(family) && !k.mimes.contains(m)));
    }
    all
}

/// Makes `app` (a desktop file name) the answer for the types of the kind.
pub fn set(kind: usize, app: &str) -> Result<(), String> {
    let Some(k) = KINDS.get(kind) else { return Err("no such kind".into()) };
    if !app.ends_with(".desktop") || app.contains('/') || app.contains(' ') {
        return Err("That isn't an app".into());
    }
    let opens = programs().into_iter().find(|(id, ..)| id == app).map(|(.., m)| m).unwrap_or_default();
    let mut words = vec!["default", app];
    words.extend(types(k, &opens));
    crate::sys::act("xdg-mime", &words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_odd_names() {
        assert!(set(0, "../evil.desktop").is_err());
        assert!(set(0, "a b.desktop").is_err());
        assert!(set(0, "notadesktopfile").is_err());
        assert!(set(99, "x.desktop").is_err());
    }

    #[test]
    fn a_program_for_pictures_gets_every_kind_of_picture_it_opens() {
        let kind = |name: &str| KINDS.iter().find(|k| k.name == name).unwrap();
        let opens = ["image/heif", "image/png", "video/mp4", "audio/x-opus+ogg", "application/pdf"].map(String::from);
        let more = |name: &str| types(kind(name), &opens).split_off(kind(name).mimes.len());
        assert_eq!(more("Pictures"), ["image/heif"], "and PNG, which the row names, once");
        assert_eq!(more("Music"), ["audio/x-opus+ogg"]);
        assert_eq!(more("Video"), [""; 0]);
        assert_eq!(more("PDF"), [""; 0], "a program that opens much gets no more than the row says");
        assert_eq!(types(kind("PDF"), &opens), ["application/pdf"]);
    }

    #[test]
    fn every_kind_has_types() {
        assert!(KINDS.iter().all(|k| !k.mimes.is_empty()));
    }
}
