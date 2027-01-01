//! The system font: which family the desktop and every program use for ordinary text (`sans-serif`) and for code and terminals
//! (`monospace`). Chosen in the installer and in Settings > Appearance > Fonts; Atkinson Hyperlegible and Atkinson Hyperlegible
//! Mono when nothing is chosen. It is a fontconfig file, so every program that asks fontconfig for "sans-serif" follows it
//! (GTK, Qt, browsers, Yggdrasil's own panel, lock screen and apps):
//!
//! ```text
//! ~/.config/fontconfig/conf.d/56-yggdrasil-font.conf    yours (Settings writes it)
//! /etc/fonts/conf.d/56-yggdrasil-font.conf              the computer's: the login screen and anyone without their own
//!                                                       (the installer writes it; Settings through pkexec and `fontconf`)
//! /etc/fonts/conf.d/58-yggdrasil-default-font.conf      the default, the first of SANS and of MONO: yggdrasil-theme's
//!                                                       (packages/theme/data, in /usr/share/fontconfig/conf.avail and
//!                                                       conf.default, linked here by fontconfig's own pacman hook)
//! ```
//!
//! Each holds one `<alias>` per generic family it sets, preferring the chosen family. Fontconfig reads the user's files at
//! 50-user.conf, before the system file at 56, the default at 58 and the distribution's defaults at 60-latin.conf (Noto Sans
//! and DejaVu), and the first preference read wins: so your own choice beats the computer's, and either beats the default.
//! Only the families listed here are ever written, so the file never carries text from anywhere else.
//!
//! GTK's settings.ini and GNOME's settings (org.gnome.desktop.interface) keep a font name of their own, which GTK 4, Electron
//! programs and the desktop portal read instead of the generic names: Settings writes the choice there too (`ygg-theme
//! fonts`), and yggdrasil-theme's 90_yggdrasil.gschema.override names the default there.

use std::path::{Path, PathBuf};

/// One font to choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// What the plan, the helper and the settings use (stable).
    pub id: &'static str,
    /// The family name fontconfig knows it by.
    pub family: &'static str,
    /// What a person reads.
    pub name: &'static str,
    /// A short, plain description (modest: what it was made for, not what it does for anyone).
    pub note: &'static str,
    /// Its regular face where its package puts it (Labyrinth's and Arch's packages): Settings looks for it there when fontconfig
    /// does not list the family, which means fontconfig's cache is stale (APPS_SETTINGS.md, "a stale font cache").
    pub file: &'static str,
}

/// Fonts for ordinary text, the default first.
pub const SANS: &[Choice] = &[
    Choice {
        id: "atkinson-hyperlegible",
        family: "Atkinson Hyperlegible",
        name: "Atkinson Hyperlegible",
        note:
            "The default. Designed by the Braille Institute for low-vision readers, with letters that are hard to mix up, like I, l, and 1",
        file: "/usr/share/fonts/TTF/AtkinsonHyperlegible-Regular.ttf",
    },
    Choice {
        id: "atkinson-hyperlegible-next",
        family: "Atkinson Hyperlegible Next",
        name: "Atkinson Hyperlegible Next",
        note: "The newer Atkinson Hyperlegible (2024), with more weights and languages, for low-vision readers",
        file: "/usr/share/fonts/TTF/AtkinsonHyperlegibleNext-VF.ttf",
    },
    Choice {
        id: "lexend",
        family: "Lexend",
        name: "Lexend",
        note: "Wide letters with even spacing, designed to make reading less tiring",
        file: "/usr/share/fonts/TTF/Lexend-VF.ttf",
    },
    Choice {
        id: "opendyslexic",
        family: "OpenDyslexic",
        name: "OpenDyslexic",
        note: "Designed to make reading easier with dyslexia: heavier letter bottoms. Some people find it helps, others don't",
        file: "/usr/share/fonts/OTF/OpenDyslexic-Regular.otf",
    },
    Choice {
        id: "noto-sans",
        family: "Noto Sans",
        name: "Noto Sans",
        note: "Clear and plain, with letters for almost every language",
        file: "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    },
];

/// Fonts for code and terminals, the default first.
pub const MONO: &[Choice] = &[
    Choice {
        id: "atkinson-hyperlegible-mono",
        family: "Atkinson Hyperlegible Mono",
        name: "Atkinson Hyperlegible Mono",
        note: "The default, matching Atkinson Hyperlegible: the Braille Institute's monospaced font for low-vision readers",
        file: "/usr/share/fonts/TTF/AtkinsonHyperlegibleMono-VF.ttf",
    },
    Choice {
        id: "opendyslexic-mono",
        family: "OpenDyslexicMono",
        name: "OpenDyslexic Mono",
        note: "The monospaced OpenDyslexic (an older design, from 2016)",
        file: "/usr/share/fonts/OTF/OpenDyslexicMono-Regular.otf",
    },
    Choice {
        id: "noto-sans-mono",
        family: "Noto Sans Mono",
        name: "Noto Sans Mono",
        note: "Plain, matching Noto Sans, with letters for many languages",
        file: "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
    },
];

/// The file's name, in both folders.
pub const FILE: &str = "56-yggdrasil-font.conf";
/// The computer's file.
pub const SYSTEM_PATH: &str = "/etc/fonts/conf.d/56-yggdrasil-font.conf";

pub fn sans(id: &str) -> Option<&'static Choice> {
    SANS.iter().find(|c| c.id == id)
}

pub fn mono(id: &str) -> Option<&'static Choice> {
    MONO.iter().find(|c| c.id == id)
}

/// What one file sets: a choice's id per generic family, None where it sets nothing (the other file, or the default, decides).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub sans: Option<&'static str>,
    pub mono: Option<&'static str>,
}

impl Prefs {
    /// From the ids the plan or the helper's arguments give ("" or "-": nothing); None when an id is not one of ours.
    pub fn from_ids(sans_id: &str, mono_id: &str) -> Option<Prefs> {
        let pick = |id: &str, list: &'static [Choice]| -> Option<Option<&'static str>> {
            if id.is_empty() || id == "-" {
                return Some(None);
            }
            list.iter().find(|c| c.id == id).map(|c| Some(c.id))
        };
        Some(Prefs { sans: pick(sans_id, SANS)?, mono: pick(mono_id, MONO)? })
    }

    /// `self`, with the other file's settings where this one sets nothing.
    pub fn over(self, below: Prefs) -> Prefs {
        Prefs { sans: self.sans.or(below.sans), mono: self.mono.or(below.mono) }
    }

    /// The choices in effect (the defaults where nothing is set).
    pub fn sans_choice(&self) -> &'static Choice {
        self.sans.and_then(sans).unwrap_or(&SANS[0])
    }

    pub fn mono_choice(&self) -> &'static Choice {
        self.mono.and_then(mono).unwrap_or(&MONO[0])
    }
}

/// The `<family>` names in `block`, in order.
fn families(block: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut rest = block;
    while let Some(i) = rest.find("<family>") {
        rest = &rest[i + "<family>".len()..];
        let Some(j) = rest.find("</family>") else { break };
        out.push(rest[..j].trim());
        rest = &rest[j..];
    }
    out
}

/// Reads one of our files: each `<alias>` whose generic family is sans-serif or monospace, and the first family it prefers,
/// when that is one of the choices. Anything else (another file's rules, a family not listed) is not ours and reads as unset.
pub fn parse(text: &str) -> Prefs {
    let mut p = Prefs::default();
    let mut rest = text;
    while let Some(i) = rest.find("<alias") {
        rest = &rest[i..];
        let end = rest.find("</alias>").map(|j| j + "</alias>".len()).unwrap_or(rest.len());
        let block = &rest[..end];
        rest = &rest[end..];
        let Some(generic) = families(block.split("<prefer>").next().unwrap_or("")).first().copied() else { continue };
        let Some(chosen) = block.split_once("<prefer>").and_then(|(_, b)| families(b).first().copied()) else { continue };
        match generic {
            "sans-serif" => p.sans = SANS.iter().find(|c| c.family == chosen).map(|c| c.id).or(p.sans),
            "monospace" => p.mono = MONO.iter().find(|c| c.family == chosen).map(|c| c.id).or(p.mono),
            _ => {}
        }
    }
    p
}

/// The file for these settings; None when it sets nothing (then there is no file).
pub fn render(p: &Prefs) -> Option<String> {
    let sans = p.sans.and_then(sans);
    let mono = p.mono.and_then(mono);
    if sans.is_none() && mono.is_none() {
        return None;
    }
    let mut t = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
         <!-- Written by Yggdrasil (the installer, Settings > Appearance > Fonts): the system font. Change it there. -->\n\
         <fontconfig>\n  <description>Yggdrasil: the chosen system font</description>\n",
    );
    // "sans" and "system-ui" are what some programs ask for instead of "sans-serif"
    if let Some(c) = sans {
        for generic in ["sans-serif", "sans", "system-ui"] {
            t.push_str(&format!(
                "  <alias binding=\"same\">\n    <family>{generic}</family>\n    <prefer><family>{}</family></prefer>\n  </alias>\n",
                c.family
            ));
        }
    }
    if let Some(c) = mono {
        t.push_str(&format!(
            "  <alias binding=\"same\">\n    <family>monospace</family>\n    <prefer><family>{}</family></prefer>\n  </alias>\n",
            c.family
        ));
    }
    t.push_str("</fontconfig>\n");
    Some(t)
}

/// Your own file: `$XDG_CONFIG_HOME/fontconfig/conf.d/56-yggdrasil-font.conf`.
pub fn user_path() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or(home.join(".config"));
    base.join("fontconfig").join("conf.d").join(FILE)
}

pub fn load_from(path: &Path) -> Prefs {
    std::fs::read_to_string(path).map(|t| parse(&t)).unwrap_or_default()
}

/// What you see: your own file over the computer's.
pub fn load() -> Prefs {
    load_from(&user_path()).over(load_from(Path::new(SYSTEM_PATH)))
}

/// Writes `p` to `path` whole (a new file renamed over the old one; the folder is made when missing), or removes the file when
/// `p` sets nothing. Never writes through a link: the rename replaces the name itself.
#[cfg(unix)]
pub fn save_to(path: &Path, p: &Prefs) -> std::io::Result<()> {
    match render(p) {
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
        Some(text) => {
            let dir = path.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no folder"))?;
            std::fs::create_dir_all(dir)?;
            let tmp = dir.join(format!(".{FILE}.{}.tmp", std::process::id()));
            let _ = std::fs::remove_file(&tmp);
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
                f.write_all(text.as_bytes())?;
                f.sync_all()?;
            }
            std::fs::rename(&tmp, path).inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
        }
    }
}

/// Your own choice (Settings > Appearance > Fonts).
#[cfg(unix)]
pub fn save_user(p: &Prefs) -> std::io::Result<()> {
    save_to(&user_path(), p)
}

/// The computer's list of its fonts (fontconfig's cache): the package manager has it made again at the end of every installation or
/// removal of a font, so a file renamed into this folder means that the new fonts can be found.
pub const INSTALLED: &str = "/var/cache/fontconfig";

/// Something that changes whenever either file is written, replaced or removed (their sizes and times) or a font package is
/// installed or removed, so a program can notice a new choice or a new font by looking at the metadata of three paths.
pub fn signature() -> u64 {
    signature_of(&[user_path(), PathBuf::from(SYSTEM_PATH), PathBuf::from(INSTALLED)])
}

pub fn signature_of(paths: &[PathBuf]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in paths {
        match std::fs::metadata(p) {
            #[cfg(unix)]
            Ok(m) => (m.len(), m.modified().ok(), std::os::unix::fs::MetadataExt::ino(&m)).hash(&mut h),
            #[cfg(not(unix))]
            Ok(m) => (m.len(), m.modified().ok()).hash(&mut h),
            Err(_) => 0u8.hash(&mut h),
        }
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_choice_says_where_its_package_puts_it() {
        let all: Vec<&Choice> = SANS.iter().chain(MONO).collect();
        for c in &all {
            assert!(c.file.starts_with("/usr/share/fonts/") && !c.file.contains(".."), "{}", c.id);
            assert!([".ttf", ".otf"].iter().any(|e| c.file.ends_with(e)), "{}", c.id);
        }
        let mut ids: Vec<&str> = all.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
    }

    #[test]
    fn nothing_chosen_is_no_file_and_the_defaults() {
        assert_eq!(render(&Prefs::default()), None);
        let p = parse("");
        assert_eq!(p, Prefs::default());
        assert_eq!(p.sans_choice().family, "Atkinson Hyperlegible");
        assert_eq!(p.mono_choice().family, "Atkinson Hyperlegible Mono");
    }

    /// yggdrasil-theme's default file (58-yggdrasil-default-font.conf, in the module's table): well-formed, and it prefers exactly the defaults, the first of SANS and of
    /// MONO, for the generic names the chosen font's file sets (so a computer with no file of its own shows what Settings says).
    #[test]
    fn the_default_file_names_the_defaults() {
        let text = include_str!("../../theme/data/58-yggdrasil-default-font.conf");
        assert!(text.starts_with("<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n"));
        // the generic names and what each prefers, in order: what render() writes for the defaults, nothing else
        let mut aliases = vec![];
        let mut rest = text;
        while let Some(i) = rest.find("<alias") {
            let end = rest[i..].find("</alias>").expect("a closed alias") + i + "</alias>".len();
            let fams = families(&rest[i..end]);
            assert_eq!(fams.len(), 2, "one generic name and one family: {fams:?}");
            aliases.push((fams[0].to_string(), fams[1].to_string()));
            rest = &rest[end..];
        }
        let (sans, mono) = (SANS[0].family.to_string(), MONO[0].family.to_string());
        let want = ["sans-serif", "sans", "system-ui"].map(|g| (g.to_string(), sans.clone()));
        assert_eq!(aliases, [want.to_vec(), vec![("monospace".to_string(), mono)]].concat());
        assert_eq!(text.matches("<family>").count(), 8, "no family outside the aliases");
        assert_eq!(parse(text), Prefs { sans: Some(SANS[0].id), mono: Some(MONO[0].id) });
        // fontconfig itself reads it without a complaint, after a chosen font's file and before the distribution's defaults
        // (where its tools are installed; a configuration of its own in a scratch folder, nothing of the computer's)
        let dir = std::env::temp_dir().join(format!("ygg-fonts-default-{}", std::process::id()));
        let confd = dir.join("conf.d");
        std::fs::create_dir_all(&confd).unwrap();
        std::fs::write(confd.join("58-yggdrasil-default-font.conf"), text).unwrap();
        let latin =
            "<?xml version=\"1.0\"?>\n<fontconfig><alias><family>sans-serif</family><prefer><family>Noto Sans</family></prefer></alias>\
                     <alias><family>monospace</family><prefer><family>Noto Sans Mono</family></prefer></alias></fontconfig>\n";
        std::fs::write(confd.join("60-latin.conf"), latin).unwrap();
        let conf = dir.join("fonts.conf");
        let main = format!(
            "<?xml version=\"1.0\"?>\n<fontconfig><cachedir>{0}</cachedir><include>{0}/conf.d</include></fontconfig>\n",
            dir.display()
        );
        std::fs::write(&conf, main).unwrap();
        // the families fontconfig tries for a generic name, in order ("sans\-serif": a bare hyphen starts a size in a pattern)
        let tried = |generic: &str| -> Option<Vec<String>> {
            let out = std::process::Command::new("fc-pattern")
                .args(["-c", &generic.replace('-', "\\-"), "family"])
                .env("FONTCONFIG_FILE", &conf)
                .env_remove("FONTCONFIG_PATH")
                .output()
                .ok()?;
            assert!(out.status.success() && out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let line = stdout.lines().find_map(|l| l.trim().strip_prefix("family:"))?.to_string();
            Some(line.split('"').skip(1).step_by(2).map(str::to_string).collect())
        };
        let before = |l: &[String], a: &str, b: &str| {
            let at = |n: &str| l.iter().position(|f| f == n).unwrap_or_else(|| panic!("{n} not in {l:?}"));
            at(a) < at(b)
        };
        if let Some(l) = tried("sans-serif") {
            assert!(before(&l, SANS[0].family, "Noto Sans"), "{l:?}");
            let l = tried("monospace").unwrap();
            assert!(before(&l, MONO[0].family, "Noto Sans Mono"), "{l:?}");
            // a chosen font (the file render() writes, at 56) still wins
            let chosen = render(&Prefs { sans: Some("lexend"), mono: Some("opendyslexic-mono") }).unwrap();
            std::fs::write(confd.join(FILE), chosen).unwrap();
            for g in ["sans-serif", "sans", "system-ui"] {
                let l = tried(g).unwrap();
                assert!(before(&l, "Lexend", SANS[0].family), "{g}: {l:?}");
            }
            let l = tried("monospace").unwrap();
            assert!(before(&l, "OpenDyslexicMono", MONO[0].family), "{l:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// yggdrasil-theme's defaults for GNOME's settings (90_yggdrasil.gschema.override) name the same defaults, the first of SANS
    /// and of MONO, for GNOME's three font names (ygg-theme's GNOME_FONTS); glib-compile-schemas takes the file with --strict
    /// (where it and GNOME's schemas are installed; a scratch folder, nothing of the computer's compiled).
    #[test]
    fn the_gnome_defaults_name_the_defaults() {
        let text = include_str!("../../theme/data/90_yggdrasil.gschema.override");
        let mut group = "";
        let mut fonts = vec![];
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some(g) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                group = g;
            } else if let Some((k, v)) = line.split_once('=').filter(|_| group == "org.gnome.desktop.interface") {
                fonts.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        let (sans, mono) = (format!("'{} 11'", SANS[0].family), format!("'{} 11'", MONO[0].family));
        let want = [("font-name", &sans), ("document-font-name", &sans), ("monospace-font-name", &mono)];
        assert_eq!(fonts, want.map(|(k, v)| (k.to_string(), v.clone())));
        let schemas = Path::new("/usr/share/glib-2.0/schemas");
        let needed =
            ["org.gnome.desktop.interface.gschema.xml", "org.gnome.desktop.wm.preferences.gschema.xml", "org.gnome.desktop.enums.xml"];
        if !needed.iter().all(|f| schemas.join(f).is_file()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("ygg-fonts-gschema-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in needed {
            std::fs::copy(schemas.join(f), dir.join(f)).unwrap();
        }
        std::fs::write(dir.join("90_yggdrasil.gschema.override"), text).unwrap();
        let out = std::process::Command::new("glib-compile-schemas").args(["--strict", "--dry-run"]).arg(&dir).output();
        std::fs::remove_dir_all(&dir).unwrap();
        if let Ok(o) = out {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    }

    #[test]
    fn what_is_written_reads_back() {
        for s in SANS.iter().map(|c| Some(c.id)).chain([None]) {
            for m in MONO.iter().map(|c| Some(c.id)).chain([None]) {
                let p = Prefs { sans: s, mono: m };
                assert_eq!(render(&p).map(|t| parse(&t)).unwrap_or_default(), p, "{p:?}");
            }
        }
    }

    #[test]
    fn the_file_prefers_the_family_for_every_generic_name() {
        let t = render(&Prefs { sans: Some("atkinson-hyperlegible-next"), mono: Some("opendyslexic-mono") }).unwrap();
        assert!(t.starts_with("<?xml"));
        for g in ["sans-serif", "sans", "system-ui"] {
            assert!(t.contains(&format!("<family>{g}</family>\n    <prefer><family>Atkinson Hyperlegible Next</family></prefer>")), "{g}");
        }
        assert!(t.contains("<family>monospace</family>\n    <prefer><family>OpenDyslexicMono</family></prefer>"));
        // only the sans block when only sans is chosen
        let t = render(&Prefs { sans: Some("lexend"), mono: None }).unwrap();
        assert!(!t.contains("monospace"));
    }

    #[test]
    fn a_family_that_is_not_ours_reads_as_unset() {
        let t = "<fontconfig><alias><family>sans-serif</family><prefer><family>Comic Sans MS</family></prefer></alias>\
                 <alias><family>monospace</family><prefer><family>Atkinson Hyperlegible Mono</family><family>X</family></prefer></alias>\
                 <alias><family>serif</family><prefer><family>Lexend</family></prefer></alias></fontconfig>";
        assert_eq!(parse(t), Prefs { sans: None, mono: Some("atkinson-hyperlegible-mono") });
        // half a file
        assert_eq!(parse("<alias><family>sans-serif</family><prefer><family>Lexend"), Prefs::default());
    }

    #[test]
    fn ids_from_outside_are_checked() {
        assert_eq!(Prefs::from_ids("lexend", "-"), Some(Prefs { sans: Some("lexend"), mono: None }));
        assert_eq!(Prefs::from_ids("", "opendyslexic-mono"), Some(Prefs { sans: None, mono: Some("opendyslexic-mono") }));
        assert_eq!(Prefs::from_ids("opendyslexic-mono", "-"), None, "a monospace font is not a choice for text");
        assert_eq!(Prefs::from_ids("lexend", "lexend"), None);
        assert_eq!(Prefs::from_ids("../../etc/passwd", "-"), None);
        assert_eq!(Prefs::from_ids("Lexend", "-"), None, "ids, not family names");
    }

    #[test]
    fn your_own_choice_wins_field_by_field() {
        let mine = Prefs { sans: Some("noto-sans"), mono: None };
        let computer = Prefs { sans: Some("opendyslexic"), mono: Some("atkinson-hyperlegible-mono") };
        assert_eq!(mine.over(computer), Prefs { sans: Some("noto-sans"), mono: Some("atkinson-hyperlegible-mono") });
    }

    #[test]
    fn saving_writes_whole_files_and_removes_an_empty_one() {
        let dir = std::env::temp_dir().join(format!("ygg-fonts-{}", std::process::id()));
        let path = dir.join("conf.d").join(FILE);
        let before = signature_of(std::slice::from_ref(&path));
        save_to(&path, &Prefs { sans: Some("lexend"), mono: None }).unwrap();
        assert_eq!(load_from(&path).sans, Some("lexend"));
        let after = signature_of(std::slice::from_ref(&path));
        assert_ne!(before, after);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o644);
        // a link where the file goes is replaced, not written through
        let target = dir.join("elsewhere");
        std::fs::write(&target, "keep").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        save_to(&path, &Prefs { sans: Some("opendyslexic"), mono: None }).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert!(!std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        save_to(&path, &Prefs::default()).unwrap();
        assert!(!path.exists());
        save_to(&path, &Prefs::default()).unwrap();
        assert_eq!(std::fs::read_dir(dir.join("conf.d")).unwrap().count(), 0, "no temporary file left");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
