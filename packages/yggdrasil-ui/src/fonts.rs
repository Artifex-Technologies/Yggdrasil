//! The system font in Yggdrasil's egui apps: the files fontconfig names for `sans-serif` (regular and bold) and `monospace`,
//! the same that the panel, the lock screen and every other program use, so a font chosen in Settings > Appearance > Fonts
//! (yggdrasil_conf::fonts) shows here too. egui's own fonts stay behind them for whatever a system font lacks (emoji, symbols).
//!
//! - `install(ctx)` at the app's start (in eframe's creation callback, so the first frame already has them);
//! - `theme::apply_accessibility` calls `refresh` when a font settings folder changes (an inotify watch wakes the window):
//!   when the font settings' files changed, the fonts are loaded anew, so a new choice shows in open windows at once;
//! - `FontFamily::Proportional` is the regular face, `FontFamily::Monospace` the monospace one, and `bold()` a bold family that
//!   always exists: the regular face until an app asks for the real bold one with `want_bold` (no app does yet; loading a bold
//!   face it never draws would cost every app about 1.4 MB);
//! - an app with families of its own (Notes' Markdown page, Settings' previews) adds them with `set_extra`, kept through every reload;
//! - Chinese, Japanese, Korean and Arabic letters, which neither the system font nor egui's have, come from Noto's fonts for
//!   them when those are installed (`Fallback`): looked up through fontconfig the first time such a letter is drawn, and
//!   mapped from their files, not read, so an app that never draws one never touches them, and one that does pages in only
//!   what it draws. eframe's `system_fonts` would scan every installed font at each start instead.
//!
//! A variable font (one file for every weight, like Atkinson Hyperlegible Next or Lexend) is set to weight 400, and 700 for
//! bold: its file's default weight need not be the regular one (Atkinson Hyperlegible Mono's is ExtraLight).

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use eframe::epaint::text::VariationCoords;
// egui named directly, not through eframe: its emoji fonts are a feature of its own (Cargo.toml)
use egui::{self, FontData, FontDefinitions, FontFamily, FontTweak};
use yggdrasil_conf::fonts::Choice;

/// The bold family (see `want_bold`).
pub fn bold() -> FontFamily {
    FontFamily::Name("yggdrasil-bold".into())
}

fn file_ok(p: PathBuf) -> Option<PathBuf> {
    let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    (p.is_file() && matches!(ext.as_str(), "ttf" | "otf")).then_some(p)
}

/// Several patterns at once (one fc-match each, side by side: starting them one after the other would add their times).
pub fn fc_files(patterns: &[&str]) -> Vec<Option<PathBuf>> {
    let children: Vec<_> = patterns
        .iter()
        .map(|p| {
            std::process::Command::new("fc-match")
                .args(["-f", "%{file}", p])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()
        })
        .collect();
    children
        .into_iter()
        .map(|c| {
            let out = c?.wait_with_output().ok()?;
            file_ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
        })
        .collect()
}

/// The system's three faces: regular, bold and monospace (None where fontconfig names nothing egui can read).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Faces {
    pub regular: Option<PathBuf>,
    pub bold: Option<PathBuf>,
    pub mono: Option<PathBuf>,
}

impl Faces {
    /// Through `resolve` (a pattern to a file; `fc_files` outside tests). `families` names the sans and monospace families to
    /// ask for instead of the system's (the installer's preview of a font before it is chosen).
    /// `bold`: look for the bold face too (`want_bold`).
    pub fn find(families: Option<(&str, &str)>, bold: bool, resolve: impl Fn(&[&str]) -> Vec<Option<PathBuf>>) -> Faces {
        let (sans, mono) = families.unwrap_or(("sans-serif", "monospace"));
        let mut pats = vec![format!("{sans}:weight=regular"), format!("{mono}:weight=regular")];
        if bold {
            pats.push(format!("{sans}:weight=bold"));
        }
        let refs: Vec<&str> = pats.iter().map(String::as_str).collect();
        let mut got = resolve(&refs).into_iter();
        Faces { regular: got.next().flatten(), mono: got.next().flatten(), bold: got.next().flatten() }
    }
}

/// A face for egui: the file's bytes, a variable font set to `weight` (100 to 900).
pub fn face(bytes: Vec<u8>, weight: f32) -> FontData {
    weighted(FontData::from_owned(bytes), weight)
}

/// `data`, set to `weight` when it is a variable font.
fn weighted(data: FontData, weight: f32) -> FontData {
    if data.variation_axes().iter().any(|a| a.tag == *b"wght") {
        data.tweak(FontTweak { coords: VariationCoords::new([(b"wght", weight)]), ..Default::default() })
    } else {
        data
    }
}

fn read(p: &Option<PathBuf>) -> Option<Vec<u8>> {
    p.as_deref().and_then(|p| std::fs::read(p).ok())
}

/// egui's own fonts with the system's in front: regular for Proportional, monospace for Monospace, and the bold family
/// (the regular face, then egui's, when there is no bold one). A face that cannot be read leaves egui's own in place.
pub fn definitions(faces: &Faces) -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let prop = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mono = defs.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let regular = read(&faces.regular);
    let bold_bytes = if faces.bold.is_some() && faces.bold == faces.regular { regular.clone() } else { read(&faces.bold) };
    let mut bold_list = prop.clone();
    if let Some(b) = regular.clone() {
        defs.font_data.insert("system-regular".into(), Arc::new(face(b, 400.0)));
        defs.families.insert(FontFamily::Proportional, [vec!["system-regular".to_string()], prop.clone()].concat());
        bold_list.insert(0, "system-regular".into());
    }
    if let Some(b) = bold_bytes {
        defs.font_data.insert("system-bold".into(), Arc::new(face(b, 700.0)));
        bold_list.insert(0, "system-bold".into());
    }
    defs.families.insert(bold(), bold_list);
    if let Some(b) = read(&faces.mono) {
        defs.font_data.insert("system-mono".into(), Arc::new(face(b, 400.0)));
        defs.families.insert(FontFamily::Monospace, [vec!["system-mono".to_string()], mono].concat());
    }
    defs
}

/// Adds a named family to `defs`: the face, then egui's Proportional fallbacks (emoji and symbols).
pub fn add_family(defs: &mut FontDefinitions, name: &str, data: FontData) {
    let fallbacks = FontDefinitions::default().families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    defs.font_data.insert(name.to_string(), Arc::new(data));
    defs.families.insert(FontFamily::Name(name.into()), [vec![name.to_string()], fallbacks].concat());
}

struct State {
    /// The font settings' files when the fonts were last loaded (None: not loaded yet).
    seen: Option<u64>,
    /// The installer's preview: these families instead of the system's.
    families: Option<(String, String)>,
    extra: Option<fn(&mut FontDefinitions)>,
    bold: bool,
}

static STATE: Mutex<State> = Mutex::new(State { seen: None, families: None, extra: None, bold: false });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn load(ctx: &egui::Context, st: &mut State) {
    use_fallback(ctx);
    st.seen = Some(yggdrasil_conf::fonts::signature());
    let faces = Faces::find(st.families.as_ref().map(|(a, b)| (a.as_str(), b.as_str())), st.bold, fc_files);
    let mut defs = definitions(&faces);
    if let Some(f) = st.extra {
        f(&mut defs);
    }
    ctx.set_fonts(defs);
}

/// The system's fonts, now (at the app's start).
pub fn install(ctx: &egui::Context) {
    let mut st = state();
    load(ctx, &mut st);
}

/// Loads the fonts again when the font settings or the installed fonts changed since they were loaded (or were never loaded);
/// cheap otherwise (the metadata of three paths). `theme::apply_accessibility` calls it when one of their folders changed.
pub fn refresh(ctx: &egui::Context) {
    let mut st = state();
    if st.seen != Some(yggdrasil_conf::fonts::signature()) {
        load(ctx, &mut st);
    }
}

/// The real bold face in the `bold()` family (otherwise it is the regular one), now and at every reload.
pub fn want_bold(ctx: &egui::Context) {
    let mut st = state();
    if !st.bold {
        st.bold = true;
        load(ctx, &mut st);
    }
}

/// An app's own families, added now and at every reload (one function per app; a second call replaces the first).
pub fn set_extra(ctx: &egui::Context, f: fn(&mut FontDefinitions)) {
    let mut st = state();
    st.extra = Some(f);
    load(ctx, &mut st);
}

/// The installer: show these families (sans, monospace) instead of the system's, before anything is chosen for the system;
/// None goes back to the system's.
pub fn preview_families(ctx: &egui::Context, families: Option<(&str, &str)>) {
    let mut st = state();
    let want = families.map(|(a, b)| (a.to_string(), b.to_string()));
    if st.families != want || st.seen.is_none() {
        st.families = want;
        load(ctx, &mut st);
    }
}

/// Whether `name` is a family egui has now (a family added with `set_extra` is there from the next frame on; drawing with
/// one egui does not have stops the program).
pub fn has_family(ctx: &egui::Context, name: &str) -> bool {
    ctx.fonts(|f| f.definitions().families.contains_key(&FontFamily::Name(name.into())))
}

/// One of the fonts to choose from (yggdrasil_conf::fonts), as found on this computer: its regular file, None when it is not
/// installed (fontconfig would give another family for its name).
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub choice: &'static Choice,
    pub file: Option<PathBuf>,
}

/// fc-match's `%{family}\t%{file}` for a family asked for by name: the file when the family it found is that one (fontconfig
/// lists a variable font's family with its weight too: "Atkinson Hyperlegible Mono,Atkinson Hyperlegible Mono ExtraLight").
pub fn match_of(out: &str, family: &str) -> Option<PathBuf> {
    let (families, file) = out.trim().split_once('\t')?;
    families.split(',').any(|f| f.trim() == family).then(|| file_ok(PathBuf::from(file.trim()))).flatten()
}

/// Every font to choose from, text ones first, and whether it is here (one fc-match each, side by side).
pub fn find_choices() -> Vec<Found> {
    let all: Vec<&'static Choice> = yggdrasil_conf::fonts::SANS.iter().chain(yggdrasil_conf::fonts::MONO).collect();
    let children: Vec<_> = all
        .iter()
        .map(|c| {
            std::process::Command::new("fc-match")
                .args(["-f", "%{family}\t%{file}", &format!("{}:weight=regular", c.family)])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()
        })
        .collect();
    all.into_iter()
        .zip(children)
        .map(|(choice, child)| {
            let out = child.and_then(|c| c.wait_with_output().ok()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
            Found { choice, file: out.and_then(|o| match_of(&o, choice.family)) }
        })
        .collect()
}

/// The family a choice's preview is drawn in (`show_previews`).
pub fn preview_name(id: &str) -> String {
    format!("preview-{id}")
}

static PREVIEWS: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

fn add_previews(defs: &mut FontDefinitions) {
    for (name, file) in PREVIEWS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if let Ok(bytes) = std::fs::read(file) {
            add_family(defs, name, face(bytes, 400.0));
        }
    }
}

/// Each installed choice as a family of its own (`preview_name`), for a line of text in it (Settings > Appearance > Fonts, the
/// installer's Font page). Drawn only once `has_family` says it is there.
pub fn show_previews(ctx: &egui::Context, found: &[Found]) {
    *PREVIEWS.lock().unwrap_or_else(|e| e.into_inner()) =
        found.iter().filter_map(|f| Some((preview_name(f.choice.id), f.file.clone()?))).collect();
    set_extra(ctx, add_previews);
}

/// The scripts whose fonts are looked for only when a letter of theirs is drawn (`Fallback`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Script {
    /// Chinese, Japanese and Korean: Han, kana, hangul, bopomofo, and their punctuation and full-width forms.
    Cjk,
    Arabic,
}

impl Script {
    /// The script of `c`, when it is one of these.
    fn of(c: char) -> Option<Script> {
        match c as u32 {
            0x1100..=0x11FF
            | 0x2E80..=0x2FDF
            | 0x2FF0..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3134F => Some(Script::Cjk),
            0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => Some(Script::Arabic),
            _ => None,
        }
    }

    /// Its font's name in egui.
    fn font_name(self) -> &'static str {
        match self {
            Script::Cjk => "fallback-cjk",
            Script::Arabic => "fallback-arabic",
        }
    }

    /// The families to look for, the first one installed taken. Every Noto CJK face has all of Chinese, Japanese and Korean;
    /// they differ in how some Han characters are written, so the one of `lang` (the language in use, `ja_JP.UTF-8`) comes
    /// first, Simplified Chinese's for every other language.
    fn families(self, lang: &str) -> Vec<String> {
        match self {
            Script::Arabic => vec!["Noto Sans Arabic".into(), "Noto Naskh Arabic".into()],
            Script::Cjk => {
                let first = match lang.split(['.', '@']).next().unwrap_or_default() {
                    l if l.starts_with("ja") => "JP",
                    l if l.starts_with("ko") => "KR",
                    "zh_TW" | "zh_MO" => "TC",
                    "zh_HK" => "HK",
                    _ => "SC",
                };
                let regions = std::iter::once(first).chain(["SC", "JP", "KR", "TC", "HK"].into_iter().filter(|r| *r != first));
                let regions: Vec<&str> = regions.collect();
                ["Sans", "Serif"].iter().flat_map(|k| regions.iter().map(move |r| format!("Noto {k} CJK {r}"))).collect()
            }
        }
    }
}

/// The language the person reads, as the locale names it.
fn language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty()).unwrap_or_default()
}

/// fc-match's `%{family}\t%{file}\t%{index}` for `families` asked for at once: the file and the face in it when the family
/// found is one of them (for a family it lacks, fontconfig names another font).
fn match_any(out: &str, families: &[String]) -> Option<(PathBuf, u32)> {
    let mut parts = out.trim().split('\t');
    let (found, file, index) = (parts.next()?, parts.next()?, parts.next()?);
    if !found.split(',').any(|f| families.iter().any(|w| w == f.trim())) {
        return None;
    }
    let file = PathBuf::from(file.trim());
    let ext = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    (file.is_file() && matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc")).then_some((file, index.trim().parse().ok()?))
}

/// The installed font for `script`: one fc-match, run the first time a letter of it is drawn.
fn find(script: Script) -> Option<(PathBuf, u32)> {
    let families = script.families(&language());
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{family}\t%{file}\t%{index}", &format!("{}:weight=regular", families.join(","))])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    match_any(&String::from_utf8_lossy(&out.stdout), &families)
}

/// The face `index` of `file`, mapped into memory rather than read: only what is drawn (the character map, the glyphs used)
/// is ever read from the disk, and those pages are the page cache's, shared with every program that uses the font.
fn map(file: &Path, index: u32) -> Option<FontData> {
    let f = std::fs::File::open(file).ok()?;
    // SAFETY: a font file mapped read only. A package update puts a new file under the name, which leaves this mapping as it
    // was; only a file cut short in place would make a read of it fault, as for every program that maps its fonts.
    let m = unsafe { memmap2::Mmap::map(&f) }.ok()?;
    Some(weighted(FontData::from_blob(Arc::new(m), index), 400.0))
}

/// The CJK and Arabic fonts for egui (an `egui::FontProvider`). egui asks it only for a letter that no font it has can draw,
/// once per family and letter. The first letter of a script looks its font up (`find`) and maps it, kept for every later one
/// and every reload; a script without a font is looked up again only after a reload (`forget_missing`: its font may have been
/// installed since). egui then shapes the text with it (harfrust), so Arabic
/// letters join.
struct Fallback {
    find: fn(Script) -> Option<(PathBuf, u32)>,
    /// Per script (`Script as usize`): not looked up yet, or what was found.
    fonts: Mutex<[Option<Option<FontData>>; 2]>,
}

impl Fallback {
    fn new(find: fn(Script) -> Option<(PathBuf, u32)>) -> Self {
        Fallback { find, fonts: Mutex::new([None, None]) }
    }

    /// The scripts no font was found for are looked up again at their next letter; true when there was one.
    fn forget_missing(&self) -> bool {
        let mut fonts = self.fonts.lock().unwrap_or_else(|e| e.into_inner());
        let missing = fonts.iter_mut().filter(|f| matches!(f, Some(None)));
        missing.map(|f| *f = None).count() > 0
    }
}

impl egui::FontProvider for Fallback {
    fn font_for(&self, request: &egui::FallbackRequest<'_>) -> Option<egui::FontInsert> {
        let script = Script::of(request.cluster.chars().next()?)?;
        let mut fonts = self.fonts.lock().unwrap_or_else(|e| e.into_inner());
        let data = fonts[script as usize].get_or_insert_with(|| (self.find)(script).and_then(|(file, index)| map(&file, index)));
        // no families named: egui puts it last in the family that asked
        Some(egui::FontInsert::new(script.font_name(), data.clone()?, Vec::new()))
    }
}

/// One for the app: what it found is kept through every reload of the fonts.
static FALLBACK: LazyLock<Arc<Fallback>> = LazyLock::new(|| Arc::new(Fallback::new(find)));

/// `ctx` asks `FALLBACK` for a letter none of its fonts has, in place of eframe's stand-in for `system_fonts` (which finds
/// nothing and says so once in the log). Set once per context: egui keeps its providers through `set_fonts`, and setting
/// them again makes it build its fonts once more. That is wanted only where a script had no font: egui remembers the boxes it
/// drew, and `set_fonts` with the same fonts as before would keep them.
fn use_fallback(ctx: &egui::Context) {
    let id = egui::Id::unique("yggdrasil-ui-font-fallback");
    if FALLBACK.forget_missing() || !ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) {
        ctx.data_mut(|d| d.insert_temp(id, true));
        let fallback: Arc<dyn egui::FontProvider> = FALLBACK.clone();
        ctx.set_font_providers(vec![fallback]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stand-in system fonts: egui's own files written out (Ubuntu Light as the "regular", Hack as the "monospace").
    fn stand_ins() -> (PathBuf, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ygg-ui-fonts-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let defs = FontDefinitions::default();
        let write = |name: &str, key: &str| {
            let p = dir.join(name);
            std::fs::write(&p, defs.font_data[key].bytes()).unwrap();
            p
        };
        (write("Regular.ttf", "Ubuntu-Light"), write("Mono.ttf", "Hack"), dir)
    }

    #[test]
    fn the_patterns_asked_for() {
        let asked = std::cell::RefCell::new(vec![]);
        let f = Faces::find(None, true, |p| {
            asked.borrow_mut().extend(p.iter().map(|s| s.to_string()));
            vec![None, None, None]
        });
        assert_eq!(f, Faces::default());
        assert_eq!(*asked.borrow(), ["sans-serif:weight=regular", "monospace:weight=regular", "sans-serif:weight=bold"]);
        asked.borrow_mut().clear();
        Faces::find(Some(("Lexend", "OpenDyslexicMono")), false, |p| {
            asked.borrow_mut().extend(p.iter().map(|s| s.to_string()));
            vec![]
        });
        assert_eq!(*asked.borrow(), ["Lexend:weight=regular", "OpenDyslexicMono:weight=regular"], "no bold face unless wanted");
    }

    #[test]
    fn the_system_faces_go_in_front_of_eguis_own() {
        let (regular, mono, dir) = stand_ins();
        let d = definitions(&Faces { regular: Some(regular.clone()), bold: Some(regular.clone()), mono: Some(mono.clone()) });
        let own = FontDefinitions::default();
        let prop = &d.families[&FontFamily::Proportional];
        assert_eq!(prop[0], "system-regular");
        assert_eq!(&prop[1..], &own.families[&FontFamily::Proportional][..], "egui's fonts behind it, for emoji and symbols");
        let m = &d.families[&FontFamily::Monospace];
        assert_eq!(m[0], "system-mono");
        assert_eq!(&m[1..], &own.families[&FontFamily::Monospace][..]);
        assert_eq!(d.families[&bold()][..2], ["system-bold".to_string(), "system-regular".to_string()]);
        assert_eq!(d.font_data["system-regular"].bytes().len(), std::fs::metadata(&regular).unwrap().len() as usize);
        assert!(own.font_data.keys().all(|k| d.font_data.contains_key(k)), "egui's own fonts are all still there");
        // a static font gets no weight setting
        assert_eq!(d.font_data["system-regular"].tweak.coords, VariationCoords::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_found_or_unreadable_keeps_eguis_fonts() {
        let own = FontDefinitions::default();
        let d = definitions(&Faces::default());
        assert_eq!(d.families[&FontFamily::Proportional], own.families[&FontFamily::Proportional]);
        assert_eq!(d.families[&FontFamily::Monospace], own.families[&FontFamily::Monospace]);
        assert_eq!(d.families[&bold()], own.families[&FontFamily::Proportional], "the bold family exists all the same");
        let gone = Faces { regular: Some("/nonexistent/x.ttf".into()), bold: None, mono: Some("/nonexistent/y.otf".into()) };
        let d = definitions(&gone);
        assert_eq!(d.families[&FontFamily::Proportional], own.families[&FontFamily::Proportional]);
    }

    #[test]
    fn only_font_files_are_taken() {
        let (regular, _, dir) = stand_ins();
        assert_eq!(file_ok(regular.clone()), Some(regular));
        let other = dir.join("font.pcf.gz");
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(file_ok(other), None, "bitmap fonts egui cannot read");
        assert_eq!(file_ok(dir.join("missing.ttf")), None);
        assert_eq!(file_ok(PathBuf::new()), None, "fc-match printed nothing");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_choice_is_installed_only_when_fontconfig_finds_that_family() {
        let (regular, _, dir) = stand_ins();
        let f = regular.display().to_string();
        assert_eq!(match_of(&format!("Lexend\t{f}\n"), "Lexend"), Some(regular.clone()));
        let var = format!("Atkinson Hyperlegible Mono,Atkinson Hyperlegible Mono ExtraLight\t{f}");
        assert_eq!(match_of(&var, "Atkinson Hyperlegible Mono"), Some(regular.clone()));
        assert_eq!(match_of(&format!("Noto Sans\t{f}"), "Lexend"), None, "fontconfig's stand-in for a missing family");
        assert_eq!(match_of(&format!("Atkinson Hyperlegible Next\t{f}"), "Atkinson Hyperlegible"), None, "the whole name");
        assert_eq!(match_of("Lexend\t/nonexistent.ttf", "Lexend"), None);
        assert_eq!(match_of("", "Lexend"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_named_family_has_eguis_fallbacks() {
        let (regular, _, dir) = stand_ins();
        let mut d = definitions(&Faces::default());
        add_family(&mut d, "preview-x", face(std::fs::read(&regular).unwrap(), 400.0));
        let l = &d.families[&FontFamily::Name("preview-x".into())];
        assert_eq!(l[0], "preview-x");
        assert!(l.contains(&"NotoEmoji-Regular".to_string()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The fixtures: a few letters of Noto Sans CJK SC and Noto Sans Arabic (tests/fixtures, their licence beside them), standing
    /// in for the installed fonts.
    fn fixtures(script: Script) -> Option<(PathBuf, u32)> {
        let name = match script {
            Script::Cjk => "noto-sans-cjk-sc-subset.otf",
            Script::Arabic => "noto-sans-arabic-subset.ttf",
        };
        Some((Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name), 0))
    }

    type Glyphs = Vec<egui::epaint::text::Glyph>;

    /// `texts` laid out one after the other as an app with egui's own fonts lays them out, with `providers` behind them; and
    /// the fonts those gave. One atlas for them all, and one place in it per glyph (no sub-pixel copies): the same place is the
    /// same glyph.
    fn lay_out_all(texts: &[&str], providers: Vec<Arc<dyn egui::FontProvider>>) -> (Vec<Glyphs>, Vec<String>) {
        let options = egui::epaint::text::TextOptions { subpixel_binning: false, ..Default::default() };
        let mut fonts = egui::epaint::text::Fonts::new(options, definitions(&Faces::default())).with_font_providers(providers);
        let laid = texts
            .iter()
            .map(|t| {
                let font = egui::FontId::proportional(20.0);
                let galley = fonts.with_pixels_per_point(1.0).layout_no_wrap(t.to_string(), font, egui::Color32::WHITE);
                galley.rows.iter().flat_map(|r| r.row.glyphs.clone()).collect()
            })
            .collect();
        (laid, fonts.discovered_fonts().iter().map(|f| f.name.clone()).collect())
    }

    fn lay_out(text: &str, providers: Vec<Arc<dyn egui::FontProvider>>) -> (Glyphs, Vec<String>) {
        let (mut laid, found) = lay_out_all(&[text], providers);
        (laid.remove(0), found)
    }

    fn uv(glyphs: &[egui::epaint::text::Glyph], c: char) -> egui::epaint::text::UvRect {
        glyphs.iter().find(|g| g.chr == c).unwrap_or_else(|| panic!("no glyph for {c}")).uv_rect
    }

    /// Where every glyph drawn for `c` is in the atlas (a letter may be drawn as several: Noto's Arabic puts the dots on as
    /// glyphs of their own).
    fn uvs(glyphs: &[egui::epaint::text::Glyph], c: char) -> Vec<egui::epaint::text::UvRect> {
        glyphs.iter().filter(|g| g.chr == c).map(|g| g.uv_rect).collect()
    }

    #[test]
    fn cjk_and_arabic_letters_draw_with_the_installed_fonts() {
        let text = "报告 한국어 写真.txt صورة";
        let (without, found) = lay_out(text, vec![]);
        assert!(found.is_empty());
        // egui's own fonts have none of them: one and the same box ("tofu") for each
        let tofu = uv(&without, '报');
        assert!(['告', '한', '写', 'ص'].iter().all(|c| uv(&without, *c) == tofu), "drawn as boxes without the fonts");
        let (with, found) = lay_out(text, vec![Arc::new(Fallback::new(fixtures))]);
        assert_eq!(found, ["fallback-cjk", "fallback-arabic"], "each font once, in the order needed");
        // each letter a shape of its own: none is the one box any more
        let letters: Vec<char> = text.chars().filter(|c| Script::of(*c).is_some()).collect();
        let shapes: Vec<_> = letters.iter().map(|c| uvs(&with, *c)).collect();
        for (i, a) in shapes.iter().enumerate() {
            for (j, b) in shapes.iter().enumerate().skip(i + 1) {
                assert!(a != b, "{} and {} drawn alike", letters[i], letters[j]);
            }
        }
        // from the fallback's faces, and the Latin letters still from egui's own (the system font's, in an app)
        let face = |g: &[egui::epaint::text::Glyph], c: char| g.iter().find(|g| g.chr == c).map(|g| g.font_face_ascent);
        assert_eq!(face(&with, 't'), face(&without, 't'));
        assert_ne!(face(&with, '报'), face(&with, 't'));
        assert_ne!(face(&with, 'ص'), face(&with, '报'));
    }

    /// Arabic is shaped (egui 0.38 shapes with harfrust): in a word its letters take their joined forms, and the word reads
    /// right to left.
    #[test]
    fn arabic_letters_join_and_read_right_to_left() {
        let (laid, _) = lay_out_all(&["بيت", "ب", "ي", "ت"], vec![Arc::new(Fallback::new(fixtures))]);
        let word = &laid[0];
        for (c, alone) in ['ب', 'ي', 'ت'].into_iter().zip(&laid[1..]) {
            let joined = uvs(word, c);
            assert!(uvs(alone, c).iter().any(|g| !joined.contains(g)), "{c} joined in the word, not as it stands alone");
        }
        let x = |c: char| word.iter().filter(|g| g.chr == c).map(|g| g.pos.x).fold(f32::MAX, f32::min);
        assert!(x('ب') > x('ي') && x('ي') > x('ت'), "the first letter on the right");
    }

    static CJK_ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static ARABIC_ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// fontconfig as on a computer without the fonts, counting what it is asked.
    fn none_installed(script: Script) -> Option<(PathBuf, u32)> {
        match script {
            Script::Cjk => CJK_ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            Script::Arabic => ARABIC_ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        };
        None
    }

    #[test]
    fn nothing_is_looked_up_until_needed_nor_twice() {
        use std::sync::atomic::Ordering::SeqCst;
        let provider: Arc<dyn egui::FontProvider> = Arc::new(Fallback::new(none_installed));
        lay_out("Settings, Minos: 123 é ß € → ✓ 🙂", vec![provider.clone()]);
        assert_eq!((CJK_ASKED.load(SeqCst), ARABIC_ASKED.load(SeqCst)), (0, 0), "other text asks nothing");
        let (glyphs, found) = lay_out("报告文件写真 日本語 한국어 사진", vec![provider.clone()]);
        lay_out("文件", vec![provider.clone()]);
        assert_eq!(CJK_ASKED.load(SeqCst), 1, "looked up once, for the first letter");
        assert!(found.is_empty());
        assert_eq!(uv(&glyphs, '报'), uv(&glyphs, '사'), "boxes, as before");
        lay_out("ملاحظات", vec![provider]);
        assert_eq!(ARABIC_ASKED.load(SeqCst), 1);
    }

    static INSTALLED_NOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The fonts are installed while the app runs.
    fn installed_later(script: Script) -> Option<(PathBuf, u32)> {
        INSTALLED_NOW.load(std::sync::atomic::Ordering::SeqCst).then(|| fixtures(script)).flatten()
    }

    /// YGG-678: the boxes of an open window become letters when their font has been installed.
    #[test]
    fn a_font_installed_while_the_app_runs_is_used() {
        let ctx = egui::Context::default();
        let provider = Arc::new(Fallback::new(installed_later));
        ctx.set_font_providers(vec![provider.clone()]);
        let frame = || {
            let mut drawn = None;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let font = egui::FontId::proportional(20.0);
                let galley = ui.painter().layout_no_wrap("报告".into(), font, egui::Color32::WHITE);
                let glyphs = &galley.rows[0].row.glyphs;
                drawn = Some(uv(glyphs, '报') != uv(glyphs, '告'));
            });
            out.textures_delta.clear();
            drawn.unwrap()
        };
        assert!(!frame() && !frame(), "one and the same box");
        INSTALLED_NOW.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(!frame(), "not looked for at every frame");
        // what `use_fallback` does at a reload
        assert!(provider.forget_missing());
        ctx.set_font_providers(vec![provider.clone()]);
        frame();
        assert!(frame(), "letters");
        assert!(!provider.forget_missing(), "nothing is missing: the fonts need not be built again");
    }

    #[test]
    fn the_letters_of_each_script() {
        for c in ['报', '語', 'あ', 'カ', '한', 'ㄅ', '。', 'Ａ', '𠀀'] {
            assert_eq!(Script::of(c), Some(Script::Cjk), "{c}");
        }
        for c in ['ب', 'ة', '\u{FEFB}', '\u{0660}'] {
            assert_eq!(Script::of(c), Some(Script::Arabic), "{c}");
        }
        for c in ['A', 'é', 'Ж', 'א', '€', '✓', '🙂', 'ก'] {
            assert_eq!(Script::of(c), None, "{c}");
        }
    }

    #[test]
    fn the_cjk_face_of_the_language_comes_first() {
        let first = |lang: &str| Script::Cjk.families(lang)[0].clone();
        assert_eq!(first("ja_JP.UTF-8"), "Noto Sans CJK JP");
        assert_eq!(first("ko_KR.UTF-8"), "Noto Sans CJK KR");
        assert_eq!(first("zh_TW.UTF-8"), "Noto Sans CJK TC");
        assert_eq!(first("zh_HK.UTF-8"), "Noto Sans CJK HK");
        assert_eq!(first("zh_CN.UTF-8"), "Noto Sans CJK SC");
        assert_eq!(first("de_DE.UTF-8@euro"), "Noto Sans CJK SC");
        assert_eq!(first(""), "Noto Sans CJK SC");
        let all = Script::Cjk.families("ja_JP.UTF-8");
        assert_eq!(all.len(), 10, "five regions, Sans then Serif");
        assert_eq!(all[5], "Noto Serif CJK JP");
        assert!(all.iter().all(|f| all.iter().filter(|g| *g == f).count() == 1), "each once");
        assert_eq!(Script::Arabic.families("ar_EG.UTF-8"), ["Noto Sans Arabic", "Noto Naskh Arabic"]);
    }

    #[test]
    fn a_font_is_taken_only_when_fontconfig_found_one_of_them() {
        let (cjk, _) = fixtures(Script::Cjk).unwrap();
        let f = cjk.display().to_string();
        let want = Script::Cjk.families("");
        assert_eq!(match_any(&format!("Noto Sans CJK SC\t{f}\t2"), &want), Some((cjk.clone(), 2)), "the face in a collection");
        assert_eq!(match_any(&format!("Noto Sans CJK JP,Noto Sans CJK JP Regular\t{f}\t0\n"), &want), Some((cjk.clone(), 0)));
        assert_eq!(match_any(&format!("DejaVu Sans\t{f}\t0"), &want), None, "fontconfig's stand-in");
        assert_eq!(match_any("Noto Sans CJK SC\t/nonexistent/NotoSansCJK-Regular.ttc\t2", &want), None);
        assert_eq!(match_any(&format!("Noto Sans CJK SC\t{f}"), &want), None, "no face index");
        assert_eq!(match_any("", &want), None);
    }

    #[test]
    fn the_fonts_load_into_a_context() {
        let (regular, mono, dir) = stand_ins();
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions(&Faces { regular: Some(regular), bold: None, mono: Some(mono) }));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.label("Text");
            ui.label(egui::RichText::new("Bold").family(bold()));
            ui.label(egui::RichText::new("code ⏻ 🙂").monospace());
        });
        out.textures_delta.clear();
        assert!(ctx.fonts(|f| f.definitions().font_data.contains_key("system-mono")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
