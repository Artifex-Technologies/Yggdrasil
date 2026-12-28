//! The pictures of the package yggdrasil-wallpapers (packages/wallpapers): each has a text file that says all there is to say.

use std::collections::BTreeSet;
use std::path::PathBuf;
use yggdrasil_conf::wallfacts::{name, Facts};
use yggdrasil_conf::wallpapers;

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../wallpapers")
}

#[test]
fn every_picture_has_a_complete_text_file() {
    let pictures = wallpapers::pictures_in(&folder());
    let files: Vec<String> = pictures.iter().map(|p| p.file_stem().unwrap().to_str().unwrap().into()).collect();
    assert_eq!(
        files,
        ["fushimi", "hilltown", "himeji", "ine", "kodama", "kurama", "miho", "tatebayashi", "togakushi", "tono", "yakushima", "yuki"]
    );
    // (packages/daylight/tests/daylight/beside.rs reads the day files)
    let mut all: BTreeSet<String> = files.iter().flat_map(|f| [format!("{f}.png"), format!("{f}.txt"), format!("{f}.day")]).collect();
    for file in std::fs::read_dir(folder()).unwrap() {
        let file = file.unwrap().file_name().into_string().unwrap();
        assert!(all.remove(&file), "{file} belongs to no picture");
    }
    assert_eq!(all, BTreeSet::new(), "and none is missing");
    for (picture, file) in pictures.iter().zip(&files) {
        let text = std::fs::read_to_string(picture.with_extension("txt")).unwrap();
        for line in text.lines() {
            let key = line.split(" = ").next().unwrap();
            let known = ["title", "place", "figure", "about", "maker", "license", "source", "enlarge", "middle", "middle_down"];
            assert!(known.contains(&key) || ["tint", "accent", "strong", "day"].contains(&key), "{file}: {line}");
        }
        let facts = Facts::of(picture);
        for (key, said) in [
            ("title", &facts.title),
            ("place", &facts.place),
            ("figure", &facts.figure),
            ("about", &facts.about),
            ("maker", &facts.maker),
            ("license", &facts.license),
        ] {
            assert!(!said.is_empty(), "{file} has no {key}");
            // (nothing is lost on the way, and it is plain text)
            assert!(text.contains(&format!("{key} = {said}\n")), "{file}: {key} reads {said}");
            assert!(said.is_ascii(), "{file}: {key} reads {said}");
        }
        assert_eq!((facts.maker.as_str(), facts.license.as_str()), ("Artifex Technologies", "MPL-2.0"));
        assert!(facts.about.ends_with('.') && facts.about.matches(". ").count() < 4, "{file}: a few sentences");
        assert!(!facts.sources.is_empty() && facts.sources.iter().all(|s| s.starts_with("https://")), "{file}");
        assert!(facts.tint.is_some() && facts.accent.is_some() && facts.strong.is_some(), "{file} has no colours");
        assert_eq!(facts.day, format!("{file}.day"));
        // the size, and few colours: both stand at the head of a PNG
        let png = std::fs::read(picture).unwrap();
        let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        assert_eq!((&png[1..4], number(16), number(20), png[24], png[25]), (&b"PNG"[..], 860, 360, 8, 3), "{file}");
        assert!(facts.whole && facts.middle.unwrap() < 860 && facts.middle_down.unwrap() < 360, "{file}");
        assert!(png.len() < 130_000, "{file} is {} bytes", png.len());
    }
    let names: BTreeSet<String> = pictures.iter().map(|p| name(p)).collect();
    assert_eq!(names.len(), pictures.len(), "no two are called the same");
}

/// Match wallpaper: each picture's accent can be used in both styles of every scheme, with text on it. (Seen with --nocapture: the colours.)
#[test]
fn every_picture_gives_an_accent_that_can_be_used() {
    use yggdrasil_conf::{contrast, scheme::SCHEMES, wallcolours};
    for picture in wallpapers::pictures_in(&folder()) {
        let facts = Facts::of(&picture);
        let accent = wallcolours::said(&facts).unwrap();
        // (on the scheme where it stands out least)
        let on = |dark: bool| {
            let each = SCHEMES.iter().map(|s| contrast::ratio(accent, s.colours(dark).page));
            each.min_by(|a, b| a.total_cmp(b)).unwrap()
        };
        let text = contrast::ratio(contrast::text_on(accent), accent);
        let line = format!(
            "{} {:02x?} from {:02x?}: {:.2} on dark, {:.2} on light, {text:.2} for its text",
            name(&picture),
            accent,
            facts.strong.unwrap(),
            on(true),
            on(false)
        );
        println!("{line}");
        assert!(on(true) >= 3.0 && on(false) >= 3.0 && text >= 4.5, "{line}");
    }
}
