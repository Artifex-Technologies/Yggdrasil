//! The wallpapers on offer and the slideshow: `~/.config/yggdrasil/wallpapers.conf`, shared by the notch's Wallpaper section
//! (the panel) and Settings > Appearance > Wallpaper. The picture shown is named in `~/.config/yggdrasil/wallpaper`
//! (`crate::wallpaper`, `crate::set_wallpaper`); this file holds what is offered and how it changes:
//!
//!   folder = /home/me/Pictures/Walls     a folder of my own, listed with the built-in ones (one line each, in the order added)
//!   slideshow = on                       the picture changes by itself
//!   every = 15                           minutes between pictures: 5, 15, 30, 60, or 1440 (once a day)
//!   skip = /home/me/Pictures/Walls       a folder of my own the slideshow leaves out
//!   skip_built_in = yes                  the slideshow leaves out the built-in pictures
//!   light = sunset /home/me/.../a.png    this picture stays at sunrise, day, sunset or night; without a line it follows the day,
//!                                        when it has one (the line "day" of its text file, `crate::wallfacts`)
//!
//! The built-in pictures are the folders `integrations::wallpaper_dirs` names. A folder of my own that is not there (a drive that
//! is not plugged in, a folder moved away) is passed over when the pictures are listed and stays in the file, so its pictures
//! come back with it; it goes only when it is removed. A hand-edited file cannot break anything: lines that are not understood
//! are passed over, and so are folders that are not absolute paths. All of them stay in the file, as remarks do.
//!
//! The panel runs the slideshow (packages/panel/src/slideshow.rs) and keeps where it is in it in the state folder.

use std::path::{Path, PathBuf};

use crate::conffile::{self, Setting};

pub const FILE: &str = "wallpapers.conf";
const HEAD: &str = "# The wallpapers on offer and the slideshow, written by Yggdrasil (the notch or Settings). Change them there.";

/// The slideshow's times, in minutes: every 5, 15 or 30 minutes, every hour, once a day.
pub const EVERY: [u32; 5] = [5, 15, 30, 60, 1440];
const DEFAULT_EVERY: u32 = 30;

/// The picture files offered (Plasma wallpaper packages: their largest picture).
const KINDS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// The light of a picture that has a day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Light {
    /// It goes through the day by itself.
    #[default]
    Follows,
    Sunrise,
    Day,
    Sunset,
    Night,
}

impl Light {
    pub const ALL: [Light; 5] = [Light::Follows, Light::Sunrise, Light::Day, Light::Sunset, Light::Night];

    /// As the file has it.
    fn word(self) -> &'static str {
        match self {
            Light::Follows => "follows",
            Light::Sunrise => "sunrise",
            Light::Day => "day",
            Light::Sunset => "sunset",
            Light::Night => "night",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Folders of my own, in the order they were added.
    pub folders: Vec<PathBuf>,
    /// The picture changes by itself.
    pub slideshow: bool,
    /// Minutes between pictures: one of EVERY.
    pub every: u32,
    /// Folders of my own the slideshow leaves out.
    pub skip: Vec<PathBuf>,
    /// The slideshow leaves out the built-in pictures.
    pub skip_built_in: bool,
    /// The pictures that stay at one hour. One that is gone keeps its line for when it is back.
    pub lights: Vec<(PathBuf, Light)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { folders: vec![], slideshow: false, every: DEFAULT_EVERY, skip: vec![], skip_built_in: false, lights: vec![] }
    }
}

/// "Every 15 minutes", "Every hour", "Once a day".
pub fn every_label(minutes: u32) -> String {
    match minutes {
        60 => "Every hour".into(),
        1440 => "Once a day".into(),
        m => format!("Every {m} minutes"),
    }
}

/// A folder's name as the lists show it: its last part ("Walls"), or the whole path when it has none.
pub fn folder_label(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            if line.trim_start().starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            let folder = || Some(PathBuf::from(v)).filter(|p| p.is_absolute() && !v.contains('\n'));
            match k.trim() {
                "folder" => {
                    if let Some(p) = folder().filter(|p| !s.folders.contains(p)) {
                        s.folders.push(p);
                    }
                }
                "slideshow" => s.slideshow = matches!(v, "on" | "yes"),
                "every" => {
                    if let Ok(m) = v.parse::<u32>() {
                        // the nearest of the times offered
                        s.every = *EVERY.iter().min_by_key(|e| e.abs_diff(m)).unwrap_or(&DEFAULT_EVERY);
                    }
                }
                "skip" => {
                    if let Some(p) = folder().filter(|p| !s.skip.contains(p)) {
                        s.skip.push(p);
                    }
                }
                "skip_built_in" => s.skip_built_in = matches!(v, "on" | "yes"),
                "light" => {
                    let (word, picture) = v.split_once(char::is_whitespace).unwrap_or((v, ""));
                    if let Some(light) = Light::ALL.into_iter().find(|l| l.word() == word) {
                        s.set_light(Path::new(picture.trim_start()), light);
                    }
                }
                _ => {}
            }
        }
        // a folder left out of the slideshow is one of mine
        let folders = s.folders.clone();
        s.skip.retain(|p| folders.contains(p));
        s
    }

    fn settings(&self) -> Vec<Setting> {
        let on = |on| if on { "on" } else { "off" }.to_string();
        let mut all: Vec<Setting> = self.folders.iter().map(|f| ("folder", f.display().to_string())).collect();
        all.extend([("slideshow", on(self.slideshow)), ("every", self.every.to_string())]);
        all.extend(self.skip.iter().map(|f| ("skip", f.display().to_string())));
        all.extend(self.skip_built_in.then(|| ("skip_built_in", "yes".to_string())));
        all.extend(self.lights.iter().map(|(picture, light)| ("light", format!("{} {}", light.word(), picture.display()))));
        all
    }

    /// The file's new content, with what was changed since `was`.
    fn written(&self, was: &Settings, old: &[u8]) -> Vec<u8> {
        // the folders and the pictures have a line each
        let entry = |key: &str, value: &str| match key {
            "folder" | "skip" => value.to_string(),
            "light" => value.split_once(char::is_whitespace).map_or("", |(_, picture)| picture).trim().to_string(),
            _ => String::new(),
        };
        conffile::merge(old, HEAD, &was.settings(), &self.settings(), entry)
    }

    pub fn path() -> PathBuf {
        crate::dirs::config().join(FILE)
    }

    pub fn load() -> Settings {
        Self::parse(&conffile::text(&Self::path()))
    }

    /// Writes what changed since `was`, the settings as this program read them, into the file as it is now (conffile.rs).
    pub fn save(&self, was: &Settings) -> Result<(), String> {
        conffile::change(&Self::path(), |old| self.written(was, old)).map_err(|e| e.to_string())
    }

    /// Adds a folder of my own: an absolute path to a folder that is there now, not one of the built-in folders and not one
    /// already listed. True when it was added.
    pub fn add_folder(&mut self, p: &Path) -> bool {
        self.add_folder_beside(p, &crate::integrations::wallpaper_dirs())
    }

    fn add_folder_beside(&mut self, p: &Path, built_in: &[PathBuf]) -> bool {
        let fine = p.is_absolute() && p.is_dir() && !built_in.iter().any(|b| b == p) && !self.folders.iter().any(|f| f == p);
        if fine {
            self.folders.push(p.to_path_buf());
        }
        fine
    }

    /// Removes a folder of my own (and its place in the slideshow's choice).
    pub fn remove_folder(&mut self, p: &Path) {
        self.folders.retain(|f| f != p);
        self.skip.retain(|f| f != p);
    }

    /// The light this picture is to have, if it has a day.
    pub fn light(&self, picture: &Path) -> Light {
        self.lights.iter().find(|(p, _)| p == picture).map(|(_, light)| *light).unwrap_or_default()
    }

    pub fn set_light(&mut self, picture: &Path, light: Light) {
        self.lights.retain(|(p, _)| p != picture);
        // (a path that a line of the file cannot hold would come back as another one)
        let fits = picture.is_absolute() && picture.to_str().is_some_and(|p| p.trim() == p && !p.contains(['\n', '\r']));
        if light != Light::Follows && fits {
            self.lights.push((picture.to_path_buf(), light));
        }
    }

    /// Whether the slideshow takes its pictures from this folder of mine (None: the built-in pictures).
    pub fn in_slideshow(&self, folder: Option<&Path>) -> bool {
        match folder {
            None => !self.skip_built_in,
            Some(p) => !self.skip.iter().any(|f| f == p),
        }
    }

    /// The slideshow takes this folder's pictures, or leaves them out (None: the built-in pictures).
    pub fn set_in_slideshow(&mut self, folder: Option<&Path>, on: bool) {
        match folder {
            None => self.skip_built_in = !on,
            Some(p) => {
                self.skip.retain(|f| f != p);
                if !on && self.folders.iter().any(|f| f == p) {
                    self.skip.push(p.to_path_buf());
                }
            }
        }
    }
}

/// The pictures in a folder, sorted by name; none when it is not there. A Plasma wallpaper package (a folder with
/// contents/images in it) gives its largest picture.
pub fn pictures_in(dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let p = if p.is_dir() { best_image(&p.join("contents/images")).unwrap_or(p) } else { p };
            if is_picture(&p) {
                v.push(p);
            }
        }
    }
    v.sort();
    v
}

fn is_picture(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|x| KINDS.iter().any(|k| k.eq_ignore_ascii_case(x))) && p.is_file()
}

/// The largest picture in a Plasma wallpaper package's images folder (named like 3840x2160.png).
fn best_image(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let stem = p.file_stem()?.to_string_lossy().to_string();
        let px = stem.split_once('x').and_then(|(w, h)| Some(w.parse::<u64>().ok()? * h.parse::<u64>().ok()?)).unwrap_or(0);
        if best.as_ref().map(|b| px > b.0).unwrap_or(true) {
            best = Some((px, p));
        }
    }
    best.map(|b| b.1)
}

/// The folders the pictures come from, or those of them that the slideshow goes through: the built-in ones, and mine.
pub fn folders(s: &Settings, slideshow: bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let built_in = if slideshow && s.skip_built_in { vec![] } else { crate::integrations::wallpaper_dirs() };
    (built_in, s.folders.iter().filter(|f| !slideshow || s.in_slideshow(Some(f))).cloned().collect())
}

/// [`pictures`], or those of the slideshow, with what `read` says is in a folder.
pub fn pictures_by(s: &Settings, slideshow: bool, read: impl Fn(&Path) -> Vec<PathBuf>) -> Vec<PathBuf> {
    pictures_from(&folders(s, slideshow).0, s, slideshow, read)
}

/// Every picture on offer: the built-in ones (sorted together), then each folder of mine in the order added. Folders that are
/// not there are passed over.
pub fn pictures(s: &Settings) -> Vec<PathBuf> {
    pictures_by(s, false, pictures_in)
}

fn pictures_from(built_in: &[PathBuf], s: &Settings, slideshow: bool, read: impl Fn(&Path) -> Vec<PathBuf>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = vec![];
    if !(slideshow && s.skip_built_in) {
        for d in built_in {
            v.extend(read(d));
        }
        v.sort();
    }
    for f in &s.folders {
        if slideshow && !s.in_slideshow(Some(f)) {
            continue;
        }
        for p in read(f) {
            if !v.contains(&p) {
                v.push(p);
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ygg-wallpapers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn change(old: &str, f: impl Fn(&mut Settings)) -> String {
        let was = Settings::parse(old);
        let mut now = was.clone();
        f(&mut now);
        String::from_utf8(now.written(&was, old.as_bytes())).unwrap()
    }

    fn new_file(s: &Settings) -> String {
        change("", |now| *now = s.clone())
    }

    #[test]
    fn the_file_round_trips_and_junk_is_left_out() {
        let s = Settings {
            folders: vec!["/home/me/Walls".into(), "/mnt/art".into()],
            slideshow: true,
            every: 1440,
            skip: vec!["/mnt/art".into()],
            skip_built_in: true,
            lights: vec![("/mnt/art/A = b.png".into(), Light::Night), ("/mnt/art/two words.png".into(), Light::Day)],
        };
        assert_eq!(Settings::parse(&new_file(&s)), s);
        assert_eq!(Settings::parse(""), Settings::default());
        let odd = Settings::parse(
            "folder = relative/walls\nfolder = /a\nfolder = /a\nevery = 17\nslideshow = maybe\nskip = /not-mine\nnonsense\n# folder = /b\n",
        );
        assert_eq!(odd.folders, [PathBuf::from("/a")], "absolute paths only, each once, comments skipped");
        assert_eq!(odd.every, 15, "the nearest time offered");
        assert!(!odd.slideshow);
        assert!(odd.skip.is_empty(), "only folders of mine are left out");
        assert_eq!(Settings::parse("every = 100000").every, 1440);
    }

    #[test]
    fn every_picture_has_its_own_light() {
        let mut s = Settings::parse(
            "light = sunset /walls/himeji.png\nlight = night  /gone/old walls/ine.png \nlight = purple /walls/miho.png\nlight = day\n\
             light = day walls/tono.png\nlight =\nlight = night /walls/himeji.png\nlight=sunrise /walls/yuki.png\nlight = follows /walls/kodama.png\n",
        );
        let light = |s: &Settings, name: &str| s.light(Path::new(name));
        assert_eq!(light(&s, "/walls/himeji.png"), Light::Night, "the last one counts");
        assert_eq!(light(&s, "/gone/old walls/ine.png"), Light::Night, "a picture that is gone keeps its light for when it is back");
        assert_eq!(light(&s, "/walls/yuki.png"), Light::Sunrise);
        for name in ["/walls/miho.png", "/walls/tono.png", "/walls/kodama.png", "/walls/never seen.png"] {
            assert_eq!(light(&s, name), Light::Follows, "{name}");
        }
        assert_eq!(s.lights.len(), 3, "following the day needs no line, nor do odd ones: {:?}", s.lights);
        s.set_light(Path::new("/walls/himeji.png"), Light::Day);
        s.set_light(Path::new("/walls/yuki.png"), Light::Follows);
        // (one that no line can hold is not written as another one)
        for name in ["walls/x.png", "/walls/a\nslideshow = on", "/walls/end.png "] {
            s.set_light(Path::new(name), Light::Day);
        }
        let text = new_file(&s);
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("light")).collect();
        assert_eq!(lines, ["light = night /gone/old walls/ine.png", "light = day /walls/himeji.png"]);
        assert_eq!(Settings::parse(&text), s);
        for one in Light::ALL {
            assert_eq!(Light::ALL.iter().filter(|l| l.word() == one.word()).count(), 1);
        }
    }

    /// A change writes its own line: remarks, what this version does not know and what is not understood stay, each at its place.
    #[test]
    fn a_change_leaves_all_other_lines() {
        let old = "glow = 3\n# mine\nfolder = /a\nnonsense\nlight = purple /a/b.png\nlight = day /a/c.png\nevery = 17\n";
        assert_eq!(change(old, |_| {}), old);
        assert_eq!(change(old, |s| s.slideshow = true), format!("{old}slideshow = on\n"));
        assert_eq!(change(old, |s| s.every = 60), old.replace("17", "60"));
        assert_eq!(change(old, |s| s.folders.push("/b".into())), old.replace("folder = /a\n", "folder = /a\nfolder = /b\n"));
        assert_eq!(change(old, |s| s.remove_folder(Path::new("/a"))), old.replace("folder = /a\n", ""));
        assert_eq!(change(old, |s| s.set_light(Path::new("/a/c.png"), Light::Night)), old.replace("= day", "= night"));
        assert_eq!(change(old, |s| s.set_light(Path::new("/a/c.png"), Light::Follows)), old.replace("light = day /a/c.png\n", ""));
        assert_eq!(change(old, |s| s.set_light(Path::new("/a/b.png"), Light::Day)), old.replace("purple", "day"));
    }

    /// The panel and Settings each write from what they read a while ago.
    #[test]
    fn two_programs_changes_both_count() {
        let read = Settings::parse("folder = /a\nslideshow = off\n");
        let (mut panel, mut settings) = (read.clone(), read.clone());
        panel.folders.push("/b".into());
        panel.slideshow = true;
        settings.folders.push("/c".into());
        settings.set_light(Path::new("/a/x.png"), Light::Night);
        let first = panel.written(&read, b"folder = /a\nslideshow = off\n");
        let both = Settings::parse(&String::from_utf8(settings.written(&read, &first)).unwrap());
        assert_eq!(both.folders, ["/a", "/b", "/c"].map(PathBuf::from));
        assert!(both.slideshow && both.light(Path::new("/a/x.png")) == Light::Night);
        // the same change twice is there once
        assert_eq!(panel.written(&read, &first), first);
    }

    #[test]
    fn a_folder_is_added_once_and_removed_again() {
        let built = tmp("built");
        let mine = tmp("mine");
        let mut s = Settings::default();
        assert!(s.add_folder_beside(&mine, std::slice::from_ref(&built)));
        assert!(!s.add_folder_beside(&mine, std::slice::from_ref(&built)), "already listed");
        assert!(!s.add_folder_beside(&built, std::slice::from_ref(&built)), "a built-in folder");
        assert!(!s.add_folder_beside(Path::new("relative"), &[]), "not absolute");
        assert!(!s.add_folder_beside(&mine.join("not-there"), &[]), "not a folder");
        s.set_in_slideshow(Some(&mine), false);
        assert!(!s.in_slideshow(Some(&mine)));
        s.remove_folder(&mine);
        assert!(s.folders.is_empty() && s.skip.is_empty(), "removed with its place in the slideshow");
        let _ = std::fs::remove_dir_all(built);
        let _ = std::fs::remove_dir_all(mine);
    }

    #[test]
    fn pictures_come_from_the_built_in_folders_then_mine_and_a_folder_not_there_is_passed_over() {
        let built = tmp("pics-built");
        let mine = tmp("pics-mine");
        for (d, f) in [(&built, "b.png"), (&built, "a.jpg"), (&mine, "z.JPG"), (&mine, "c.webp"), (&mine, "notes.txt")] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        // a Plasma package: its largest picture
        std::fs::create_dir_all(built.join("Pkg/contents/images")).unwrap();
        std::fs::write(built.join("Pkg/contents/images/1920x1080.png"), b"x").unwrap();
        std::fs::write(built.join("Pkg/contents/images/3840x2160.png"), b"x").unwrap();
        let gone = mine.join("unplugged");
        let s = Settings { folders: vec![mine.clone(), gone], ..Default::default() };
        let names: Vec<String> = pictures_from(std::slice::from_ref(&built), &s, false, pictures_in)
            .iter()
            .map(|p| p.strip_prefix(std::env::temp_dir()).unwrap().display().to_string())
            .collect();
        let pid = std::process::id();
        assert_eq!(
            names,
            [
                format!("ygg-wallpapers-pics-built-{pid}/Pkg/contents/images/3840x2160.png"),
                format!("ygg-wallpapers-pics-built-{pid}/a.jpg"),
                format!("ygg-wallpapers-pics-built-{pid}/b.png"),
                format!("ygg-wallpapers-pics-mine-{pid}/c.webp"),
                format!("ygg-wallpapers-pics-mine-{pid}/z.JPG"),
            ]
        );
        // the slideshow without the built-in pictures, or without mine
        let mut s = s;
        s.skip_built_in = true;
        assert_eq!(pictures_from(std::slice::from_ref(&built), &s, true, pictures_in).len(), 2);
        assert_eq!(pictures_from(std::slice::from_ref(&built), &s, false, pictures_in).len(), 5, "the list itself keeps them all");
        s.skip_built_in = false;
        s.set_in_slideshow(Some(&mine), false);
        assert_eq!(pictures_from(std::slice::from_ref(&built), &s, true, pictures_in).len(), 3);
        let _ = std::fs::remove_dir_all(built);
        let _ = std::fs::remove_dir_all(mine);
    }

    #[test]
    fn the_times_read_as_words() {
        assert_eq!(EVERY.map(every_label), ["Every 5 minutes", "Every 15 minutes", "Every 30 minutes", "Every hour", "Once a day"]);
        assert_eq!(folder_label(Path::new("/home/me/Walls")), "Walls");
    }
}
