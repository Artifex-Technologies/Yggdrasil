//! Persistent state: session tabs, favorites, tags, folder colors, view settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::undo::Pair;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedTab {
    pub path: PathBuf,
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Details,
    /// Thumbnail gallery; the number is the thumbnail edge in points.
    Gallery,
}

/// Four gallery thumbnail sizes, as in EdenExplorer.
pub const GALLERY_SIZES: [f32; 4] = [64.0, 96.0, 140.0, 200.0];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Tag {
    pub name: String,
    pub color: [u8; 3],
}

/// The preview pane's narrowest and widest (its whole width, frame included). The narrowest the pane really takes is measured
/// from its text (Minos's preview_min: the details' labels and a date on one line), never under PREVIEW_MIN; a saved width of
/// PREVIEW_MIN means "at the narrowest".
pub const PREVIEW_MIN: f32 = 160.0;
/// The narrowest until 2026-11-26: a pane saved at it was at its narrowest, so it opens at the new narrowest.
const PREVIEW_MIN_BEFORE: f32 = 220.0;
pub const PREVIEW_MAX: f32 = 520.0;

/// The sidebar's width when nothing sensible is saved, and its narrowest and widest.
pub const SIDEBAR_DEFAULT: f32 = 230.0;
pub const SIDEBAR_MIN: f32 = 140.0;
pub const SIDEBAR_MAX: f32 = 480.0;

/// The most of the window one side pane may take when it opens (the rest is the list).
const PANE_SHARE: f32 = 0.4;

/// The width a side pane opens at: `saved` when it is a usable number between `min` and `max` and leaves the list room in a
/// window `window` wide, else `default` (kept inside the same limits). A window of unknown width (0) only checks the limits.
fn pane_width(saved: f32, window: f32, (min, max): (f32, f32), default: f32) -> f32 {
    let max = if window.is_finite() && window > 0.0 { max.min(window * PANE_SHARE).max(min) } else { max };
    if saved.is_finite() && saved >= min && saved <= max {
        saved
    } else {
        default.clamp(min, max)
    }
}

/// The sidebar's width to open at, from the saved one and the window's width.
pub fn sidebar_width_for(saved: f32, window: f32) -> f32 {
    pane_width(saved, window, (SIDEBAR_MIN, SIDEBAR_MAX), SIDEBAR_DEFAULT)
}

/// The preview pane's width to open at, from the saved one, the window's width and the narrowest its text allows (`min`).
pub fn preview_width_for(saved: f32, window: f32, min: f32) -> f32 {
    pane_width(saved, window, (min, PREVIEW_MAX), min)
}

/// A saved pane width read leniently: anything but a number (null, text, a list) is `default`, so one odd value never costs the
/// rest of state.json (a non-finite width is written as null by serde_json). The limits are checked where the pane opens.
fn width_or<'de, D: serde::Deserializer<'de>>(d: D, default: f32) -> Result<f32, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_f64().map(|w| w as f32).filter(|w| w.is_finite()).unwrap_or(default))
}

fn lenient_preview_width<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    width_or(d, PREVIEW_MIN)
}

fn lenient_sidebar_width<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    width_or(d, SIDEBAR_DEFAULT)
}

/// Follows one side pane's width from frame to frame, so that only a width the user dragged the pane's edge to is saved: a pane
/// that opens narrower because the window is narrow (the fallback of `sidebar_width_for` / `preview_width_for`) changes its
/// width with no button held and keeps the remembered width as it was.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PaneDrag {
    last: Option<f32>,
    dragging: bool,
}

impl PaneDrag {
    /// This frame's width and whether a mouse button is held: the width to save once a drag of the edge has ended, else None.
    pub fn frame(&mut self, width: f32, pointer_down: bool) -> Option<f32> {
        let changed = self.last.is_some_and(|l| (l - width).abs() >= 1.0);
        self.last = Some(width);
        if pointer_down {
            self.dragging |= changed;
            None
        } else if std::mem::take(&mut self.dragging) {
            Some(width)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    /// Second pane tabs when split view is on.
    pub split: bool,
    pub right_tabs: Vec<SavedTab>,
    pub right_active: usize,
    #[serde(alias = "favourites")]
    pub favorites: Vec<PathBuf>,
    pub tag_defs: Vec<Tag>,
    /// path -> tag names (multi-tagging).
    pub tags: BTreeMap<PathBuf, Vec<String>>,
    /// Custom folder colors, independent of tags.
    pub folder_colors: BTreeMap<PathBuf, [u8; 3]>,
    /// Folders with a view of their own (folder_views.rs).
    pub folder_views: BTreeMap<PathBuf, crate::folder_views::FolderView>,
    /// One's own entries in the right-click menu; they are kept in a file of their own (own_actions.rs).
    #[serde(skip)]
    pub own_actions: Vec<crate::own_actions::OwnAction>,
    pub show_hidden: bool,
    /// Mark Proton Drive files as on this computer or cloud only (from Settings, not saved here).
    pub drive_status: bool,
    pub dark: bool,
    pub view: ViewMode,
    pub gallery_size: usize,
    /// The right-hand preview pane.
    pub preview: bool,
    /// The preview pane's width as it was last dragged to; it starts at the narrowest (PREVIEW_MIN).
    #[serde(deserialize_with = "lenient_preview_width")]
    pub preview_width: f32,
    /// The sidebar's width as it was last dragged to (SIDEBAR_DEFAULT until then).
    #[serde(deserialize_with = "lenient_sidebar_width")]
    pub sidebar_width: f32,
    /// The command bar's Group menu: the list in groups by type, date or size.
    pub group: crate::grouping::GroupBy,
    /// The details list's columns after Name (the layout menu's Columns, a right-click on the header).
    pub columns: crate::columns::Columns,
    /// The sidebar folded away (the navigation row's sidebar button).
    pub sidebar_hidden: bool,
    /// The transfers' panel as it was last left: open, or only its line in the bottom bar.
    pub transfers_open: bool,
    /// Use the desktop's accent color (Settings > Appearance) for Minos's highlights. On by default.
    pub follow_accent: bool,
    /// The system accent last read; not saved. Set by the app while it runs.
    #[serde(skip)]
    pub system_accent: Option<[u8; 3]>,
    /// How opaque the window is, in percent (from Settings, not saved here); 100 is solid.
    #[serde(skip)]
    pub opacity: u32,
    /// The desktop's layout (Settings > Appearance), which words the trash by (not saved here).
    #[serde(skip)]
    pub layout: yggdrasil_conf::DesktopLayout,
    /// Where rclone has Proton Drive mounted now (not saved here): only the files in there are marked.
    #[serde(skip)]
    pub proton_mount: Option<PathBuf>,
    /// What Ctrl+Z takes back and Ctrl+Shift+Z does again now, for the menus (not saved here).
    #[serde(skip)]
    pub undo: Option<String>,
    #[serde(skip)]
    pub redo: Option<String>,
}

impl State {
    /// The accent to draw with: the system's, if following it and there is one.
    pub fn accent(&self) -> Option<[u8; 3]> {
        if self.follow_accent {
            self.system_accent
        } else {
            None
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            tabs: vec![],
            active: 0,
            split: false,
            right_tabs: vec![],
            right_active: 0,
            favorites: vec![],
            tag_defs: vec![
                Tag { name: "Red".into(), color: [220, 70, 70] },
                Tag { name: "Orange".into(), color: [235, 150, 50] },
                Tag { name: "Green".into(), color: [80, 180, 90] },
                Tag { name: "Blue".into(), color: [80, 140, 230] },
                Tag { name: "Purple".into(), color: [160, 100, 210] },
            ],
            tags: BTreeMap::new(),
            folder_colors: BTreeMap::new(),
            folder_views: BTreeMap::new(),
            own_actions: vec![],
            show_hidden: false,
            drive_status: true,
            dark: true,
            view: ViewMode::Details,
            gallery_size: 1,
            preview: true,
            preview_width: PREVIEW_MIN,
            sidebar_width: SIDEBAR_DEFAULT,
            group: crate::grouping::GroupBy::None,
            columns: crate::columns::Columns::default(),
            sidebar_hidden: false,
            transfers_open: false,
            follow_accent: true,
            system_accent: None,
            opacity: 100,
            layout: yggdrasil_conf::DesktopLayout::MacOs,
            proton_mount: None,
            undo: None,
            redo: None,
        }
    }
}

impl State {
    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("minos").join("state.json"))
    }

    pub fn load_from(path: &Path) -> State {
        let mut s: State = crate::compat::read_to_string(path).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if (s.preview_width - PREVIEW_MIN_BEFORE).abs() < 0.5 {
            s.preview_width = PREVIEW_MIN;
        }
        s
    }

    /// Write atomically (temp file then rename) so a crash cannot leave half a file.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn toggle_favorite(&mut self, p: &Path) {
        if let Some(i) = self.favorites.iter().position(|f| f == p) {
            self.favorites.remove(i);
        } else {
            self.favorites.push(p.to_path_buf());
        }
    }

    /// Drag and drop in the sidebar: the favorite at `from` goes to the gap before the one at `to` (`to` may be the length:
    /// the end). Returns whether anything moved.
    pub fn move_favorite(&mut self, from: usize, to: usize) -> bool {
        if from >= self.favorites.len() || to > self.favorites.len() || to == from || to == from + 1 {
            return false;
        }
        let item = self.favorites.remove(from);
        let to = if to > from { to - 1 } else { to };
        self.favorites.insert(to, item);
        true
    }

    pub fn toggle_tag(&mut self, p: &Path, tag: &str) {
        let v = self.tags.entry(p.to_path_buf()).or_default();
        if let Some(i) = v.iter().position(|t| t == tag) {
            v.remove(i);
        } else {
            v.push(tag.to_string());
        }
        if v.is_empty() {
            self.tags.remove(p);
        }
    }

    /// Color to draw a path in: its first tag's color, else a custom folder color.
    pub fn color_for(&self, p: &Path) -> Option<[u8; 3]> {
        if let Some(names) = self.tags.get(p) {
            for n in names {
                if let Some(t) = self.tag_defs.iter().find(|t| &t.name == n) {
                    return Some(t.color);
                }
            }
        }
        self.folder_colors.get(p).copied()
    }

    /// Re-key tags, colors and favorites after a rename or move.
    pub fn rekey(&mut self, from: &Path, to: &Path) {
        if let Some(v) = self.tags.remove(from) {
            self.tags.insert(to.to_path_buf(), v);
        }
        if let Some(c) = self.folder_colors.remove(from) {
            self.folder_colors.insert(to.to_path_buf(), c);
        }
        if let Some(v) = self.folder_views.remove(from) {
            self.folder_views.insert(to.to_path_buf(), v);
        }
        for f in &mut self.favorites {
            if f == from {
                *f = to.to_path_buf();
            }
        }
    }

    /// The same for several at once, which can have changed places.
    pub fn rekey_all(&mut self, done: &[Pair]) {
        fn moved<T>(all: &mut BTreeMap<PathBuf, T>, done: &[Pair]) {
            let taken: Vec<(PathBuf, T)> = done.iter().filter_map(|w| Some((w.to.clone(), all.remove(&w.from)?))).collect();
            all.extend(taken);
        }
        moved(&mut self.tags, done);
        moved(&mut self.folder_colors, done);
        moved(&mut self.folder_views, done);
        let to: BTreeMap<&PathBuf, &PathBuf> = done.iter().map(|w| (&w.from, &w.to)).collect();
        for f in &mut self.favorites {
            if let Some(to) = to.get(f) {
                *f = (*to).clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_colors_change_places_with_the_names() {
        let pair = |a: &str, b: &str| Pair { from: a.into(), to: b.into() };
        let mut st = State { favorites: vec!["a".into(), "x".into(), "b".into()], ..State::default() };
        st.tags = [("a", "red"), ("b", "blue"), ("x", "stays")].map(|(p, t)| (p.into(), vec![t.into()])).into();
        st.folder_colors = [("b".into(), [1, 2, 3])].into();
        st.rekey_all(&[pair("a", "b"), pair("b", "a"), pair("c", "d")]);
        assert_eq!((&st.tags[Path::new("a")][..], &st.tags[Path::new("b")][..]), (&["blue".into()][..], &["red".into()][..]));
        assert_eq!((st.tags.len(), &st.folder_colors), (3, &[("a".into(), [1, 2, 3])].into()));
        assert_eq!(st.favorites, ["b", "x", "a"].map(PathBuf::from));
    }

    #[test]
    fn a_favorite_dragged_to_a_new_place() {
        let mut st = State { favorites: ["a", "b", "c", "d"].iter().map(PathBuf::from).collect(), ..State::default() };
        let names = |st: &State| st.favorites.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("");
        assert!(st.move_favorite(0, 3), "a to the gap before d");
        assert_eq!(names(&st), "bcad");
        assert!(st.move_favorite(3, 0), "d to the top");
        assert_eq!(names(&st), "dbca");
        assert!(st.move_favorite(1, 4), "b to the end");
        assert_eq!(names(&st), "dcab");
        assert!(!st.move_favorite(2, 2) && !st.move_favorite(2, 3), "dropped where it already is");
        assert!(!st.move_favorite(9, 0) && !st.move_favorite(0, 9));
        assert_eq!(names(&st), "dcab");
    }

    #[test]
    fn roundtrip_and_missing_fields() {
        let dir = std::env::temp_dir().join(format!("lf-state-{}", std::process::id()));
        let file = dir.join("state.json");
        let mut s = State::default();
        s.tabs.push(SavedTab { path: "/a".into(), pinned: true });
        s.toggle_favorite(Path::new("/fav"));
        s.toggle_tag(Path::new("/a"), "Red");
        s.preview_width = 268.0;
        s.save_to(&file).unwrap();
        let l = State::load_from(&file);
        assert_eq!(l.tabs, s.tabs);
        assert_eq!(l.preview_width, 268.0, "the preview pane's width is kept");
        s.preview_width = PREVIEW_MIN_BEFORE;
        s.save_to(&file).unwrap();
        assert_eq!(State::load_from(&file).preview_width, PREVIEW_MIN, "a pane left at the old narrowest opens at the new one");
        assert_eq!(l.favorites, vec![PathBuf::from("/fav")]);
        assert_eq!(l.color_for(Path::new("/a")), Some([220, 70, 70]));

        // Old/partial file still loads, filling defaults.
        std::fs::write(&file, r#"{"dark": false}"#).unwrap();
        let p = State::load_from(&file);
        assert!(!p.dark);
        assert_eq!(p.preview_width, PREVIEW_MIN, "a file from before starts the pane at its narrowest");
        assert!(!p.tag_defs.is_empty());
        // Corrupt file falls back to defaults rather than panicking.
        std::fs::write(&file, "{{{").unwrap();
        assert!(State::load_from(&file).dark);
    }

    #[test]
    fn both_pane_widths_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("lf-widths-{}", std::process::id()));
        let file = dir.join("state.json");
        let mut s = State::default();
        assert_eq!(s.sidebar_width, SIDEBAR_DEFAULT, "nothing saved: the default");
        s.sidebar_width = 310.0;
        s.preview_width = 400.0;
        s.save_to(&file).unwrap();
        let l = State::load_from(&file);
        assert_eq!((l.sidebar_width, l.preview_width), (310.0, 400.0));
        // what the window opens them at: as saved in a window with room, else the defaults
        assert_eq!(sidebar_width_for(l.sidebar_width, 1600.0), 310.0);
        assert_eq!(preview_width_for(l.preview_width, 1600.0, PREVIEW_MIN), 400.0);
        // a file from before has no sidebar width, and a number that is no width falls back
        std::fs::write(&file, r#"{"preview_width": 300.0}"#).unwrap();
        let old = State::load_from(&file);
        assert_eq!((old.sidebar_width, old.preview_width), (SIDEBAR_DEFAULT, 300.0));
        std::fs::write(&file, r#"{"sidebar_width": -5.0, "preview_width": 1e9}"#).unwrap();
        let bad = State::load_from(&file);
        assert_eq!(sidebar_width_for(bad.sidebar_width, 1600.0), SIDEBAR_DEFAULT);
        assert_eq!(preview_width_for(bad.preview_width, 1600.0, 200.0), 200.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_odd_width_value_does_not_cost_the_rest_of_the_state() {
        let dir = std::env::temp_dir().join(format!("lf-lenient-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("state.json");
        for (sidebar, preview) in [("null", "null"), ("\"wide\"", "[1]"), ("{}", "true")] {
            std::fs::write(&file, format!(r#"{{"dark": false, "sidebar_width": {sidebar}, "preview_width": {preview}}}"#)).unwrap();
            let l = State::load_from(&file);
            assert!(!l.dark, "the rest of the file is read ({sidebar}, {preview})");
            assert_eq!((l.sidebar_width, l.preview_width), (SIDEBAR_DEFAULT, PREVIEW_MIN));
        }
        // a width that is no number is written as null, and read back as the default
        let s = State { sidebar_width: f32::NAN, dark: false, ..State::default() };
        s.save_to(&file).unwrap();
        let l = State::load_from(&file);
        assert!(!l.dark);
        assert_eq!(l.sidebar_width, SIDEBAR_DEFAULT);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_dragged_width_is_saved() {
        let mut d = PaneDrag::default();
        assert_eq!(d.frame(310.0, false), None, "the first frame");
        // the window got narrow: the pane opens at its fallback with no button held, and the remembered width stays
        assert_eq!(d.frame(230.0, false), None);
        assert_eq!(d.frame(230.0, false), None);
        // a click somewhere that moves no edge saves nothing
        assert_eq!(d.frame(230.0, true), None);
        assert_eq!(d.frame(230.0, false), None);
        // a drag of the edge: saved once, when the button is let go
        assert_eq!(d.frame(240.0, true), None);
        assert_eq!(d.frame(260.0, true), None);
        assert_eq!(d.frame(260.0, false), Some(260.0));
        assert_eq!(d.frame(260.0, false), None, "only once");
    }

    #[test]
    fn a_saved_width_too_big_for_the_window_falls_back() {
        // 310 and 400 are fine in a wide window, too much for a 600 wide one (40 % of it is 240)
        assert_eq!(sidebar_width_for(310.0, 600.0), SIDEBAR_DEFAULT.min(240.0));
        assert_eq!(preview_width_for(400.0, 600.0, 200.0), 200.0);
        assert_eq!(sidebar_width_for(200.0, 600.0), 200.0, "one that fits is kept");
        // a window so small the default does not fit: the default is held inside the limits
        assert_eq!(sidebar_width_for(300.0, 200.0), SIDEBAR_MIN);
        assert_eq!(preview_width_for(400.0, 200.0, 200.0), 200.0);
        // outside the limits, not a number, or a window of unknown width
        assert_eq!(sidebar_width_for(SIDEBAR_MAX + 1.0, 0.0), SIDEBAR_DEFAULT);
        assert_eq!(sidebar_width_for(SIDEBAR_MIN - 1.0, 0.0), SIDEBAR_DEFAULT);
        assert_eq!(sidebar_width_for(f32::NAN, 1600.0), SIDEBAR_DEFAULT);
        assert_eq!(preview_width_for(f32::INFINITY, 1600.0, 200.0), 200.0);
        assert_eq!(sidebar_width_for(300.0, 0.0), 300.0);
    }

    #[test]
    fn tags_toggle_and_rekey() {
        let mut s = State::default();
        let a = Path::new("/a");
        s.toggle_tag(a, "Blue");
        s.toggle_tag(a, "Green");
        assert_eq!(s.tags[a].len(), 2);
        s.toggle_tag(a, "Blue");
        s.toggle_tag(a, "Green");
        assert!(s.tags.is_empty());
        s.toggle_tag(a, "Blue");
        s.folder_colors.insert(a.into(), [1, 2, 3]);
        s.rekey(a, Path::new("/b"));
        assert!(s.tags.contains_key(Path::new("/b")) && !s.tags.contains_key(a));
        assert_eq!(s.folder_colors[Path::new("/b")], [1, 2, 3]);
    }
}
