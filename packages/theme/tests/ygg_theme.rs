//! ygg-theme as Settings and the panel run it, on a scratch home: the Python script's Settings tests (tests/test_ygg_theme.py)
//! carried over, and the pointer.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_ygg-theme");

struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn home() -> Home {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let d =
        std::env::temp_dir().join(format!("ygg-theme-home-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    Home(d)
}

impl Home {
    fn run(&self, args: &[&str], kde: &str) -> std::process::Output {
        self.run_on(args, kde, Path::new("/nonexistent"))
    }
    /// With `path` as the only folder of programs (stand-ins).
    fn run_on(&self, args: &[&str], kde: &str, path: &Path) -> std::process::Output {
        Command::new(BIN)
            .args(args)
            .env_clear()
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join(".config"))
            .env("XDG_DATA_HOME", self.0.join(".local/share"))
            .env("PATH", path)
            .env("YGG_THEME_KDE", kde)
            .output()
            .unwrap()
    }
    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).unwrap()
    }
    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
}

fn section(text: &str, name: &str, key: &str) -> Option<String> {
    let mut cur = String::new();
    let mut found = None;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            cur = l.to_string();
        } else if let Some((k, v)) = l.split_once('=') {
            if cur == name && k == key {
                found = Some(v.to_string());
            }
        }
    }
    found
}

#[test]
fn test_apply_writes_everything_and_keeps_the_users_own_css() {
    let h = home();
    h.write(".config/gtk-4.0/gtk.css", "@import 'colors.css';\nwindow { border-radius: 3px; }\n");
    let r = h.run(&["apply", "--dark", "--accent", "12,34,56"], "1");
    assert_eq!(r.status.code(), Some(0), "{}", String::from_utf8_lossy(&r.stderr));
    let k = h.read(".config/kdeglobals");
    assert_eq!(section(&k, "[General]", "ColorScheme").as_deref(), Some("YggdrasilDark"));
    assert_eq!(section(&k, "[General]", "AccentColor").as_deref(), Some("12,34,56"));
    assert_eq!(section(&k, "[KDE]", "widgetStyle").as_deref(), Some("Fusion"));
    assert_eq!(section(&k, "[Icons]", "Theme").as_deref(), Some("Liki"));
    assert!(h.0.join(".local/share/color-schemes/YggdrasilDark.colors").is_file());
    let g3 = h.read(".config/gtk-3.0/settings.ini");
    let g = |k: &str| section(&g3, "[Settings]", k).unwrap();
    assert_eq!(
        (g("gtk-theme-name"), g("gtk-icon-theme-name"), g("gtk-cursor-theme-name")),
        ("Yggdrasil-dark".into(), "Liki".into(), "Yggdrasil".into()),
        "dark mode is a GTK theme of its own"
    );
    let css = h.read(".config/gtk-4.0/gtk.css");
    assert!(css.contains("rgb(12,34,56)"));
    assert!(css.contains("border-radius: 3px"));
    assert!(!css.contains("colors.css"));
    // applying again does not pile things up
    h.run(&["apply", "--light"], "1");
    let css2 = h.read(".config/gtk-4.0/gtk.css");
    assert_eq!(css2.matches("border-radius: 3px").count(), 1);
    assert_eq!(section(&h.read(".config/kdeglobals"), "[General]", "ColorScheme").as_deref(), Some("YggdrasilLight"));
}

#[test]
fn test_no_kde_files_without_kde_programs() {
    let h = home();
    h.write(".config/yggdrasil/appearance.conf", "style = dark\naccent = 1,2,3\nicons = Papirus\n");
    let r = h.run(&["apply", "--light"], "0");
    assert_eq!(r.status.code(), Some(0), "{}", String::from_utf8_lossy(&r.stderr));
    for kde in [".config/kdeglobals", ".config/kcminputrc", ".local/share/color-schemes"] {
        assert!(!h.0.join(kde).exists(), "{kde}");
    }
    assert_eq!(h.read(".config/yggdrasil/appearance.conf"), "style = light\naccent = 1,2,3\nicons = Papirus\n", "the icon pack is kept");
    assert_eq!(section(&h.read(".config/gtk-3.0/settings.ini"), "[Settings]", "gtk-icon-theme-name").as_deref(), Some("Papirus"));
    assert_eq!(String::from_utf8_lossy(&r.stdout), "Yggdrasil light, accent 1,2,3\n");
}

#[test]
fn a_settings_folder_it_cannot_write_in_stops_it_with_the_error_after_its_name() {
    // it added "the Python script stopped here with a traceback" (YGG-487): there is no script
    let h = home();
    h.write(".config", "");
    let r = h.run(&["apply", "--dark"], "0");
    assert_eq!(r.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&r.stderr),
        format!("ygg-theme: unexpected error: {}/.config/yggdrasil: Not a directory (os error 20)\n", h.0.display())
    );
}

/// A scheme brings its own accent, another one can be chosen after it, and what else is noted in the file stays.
#[test]
fn a_scheme_is_chosen_with_its_own_accent() {
    let h = home();
    let conf = ".config/yggdrasil/appearance.conf";
    h.write(conf, "style = dark\naccent = 1,2,3\nicons = Papirus\nfont = lexend\ncursor_size = 32\n");
    let said = |args: &[&str]| {
        let r = h.run(args, "1");
        (r.status.code(), String::from_utf8_lossy(&r.stdout).into_owned() + &String::from_utf8_lossy(&r.stderr))
    };
    assert_eq!(said(&["apply", "--scheme", "aizome"]), (Some(0), "Yggdrasil dark, scheme Aizome, accent 0,163,175\n".into()));
    let rest = "icons = Papirus\nfont = lexend\ncursor_size = 32\n";
    assert_eq!(h.read(conf), format!("style = dark\nscheme = aizome\naccent = 0,163,175\n{rest}"), "the accent in use, for every reader");
    let css = h.read(".config/gtk-4.0/gtk.css");
    assert!(css.contains("window_bg_color rgb(8,19,44)") && css.contains("accent_bg_color rgb(0,163,175)"));
    assert_eq!(section(&h.read(".config/kdeglobals"), "[Colors:Window]", "BackgroundNormal").as_deref(), Some("8,19,44"));
    // the light style has the scheme's other accent
    assert_eq!(said(&["apply", "--light"]).1, "Yggdrasil light, scheme Aizome, accent 22,94,131\n");
    assert_eq!(section(&h.read(".config/kdeglobals"), "[Colors:Window]", "BackgroundNormal").as_deref(), Some("251,250,245"));
    assert_eq!(said(&["apply", "--accent", "9,8,7"]).1, "Yggdrasil light, scheme Aizome, accent 9,8,7\n");
    assert_eq!(said(&["cursor-size", "48"]).0, Some(0));
    assert_eq!(h.read(conf), "style = light\nscheme = aizome\naccent = 9,8,7\nicons = Papirus\nfont = lexend\ncursor_size = 48\n");
    assert_eq!(said(&["apply", "--scheme", "momiji", "--accent", "4,5,6"]).1, "Yggdrasil light, scheme Momiji, accent 4,5,6\n");
    // a name that is none changes nothing
    let before = h.read(conf);
    let (code, words) = said(&["apply", "--scheme", "sakura", "--dark"]);
    assert_eq!((code, h.read(conf)), (Some(1), before));
    assert_eq!(words, "ygg-theme: no colour scheme is called 'sakura'; there are yggdrasil, aizome, urushi, momiji\n");
    // the usual colours again: no line for them
    said(&["apply", "--scheme", "yggdrasil", "--dark"]);
    assert_eq!(h.read(conf), "style = dark\nicons = Papirus\nfont = lexend\ncursor_size = 48\n");
    assert!(h.read(".config/gtk-4.0/gtk.css").contains("window_bg_color rgb(16,17,22)"));
}

/// What goes with the wallpaper stays so until something is chosen by hand, and the panel's `--wallpaper` changes nothing else.
#[test]
fn a_choice_by_hand_ends_what_goes_with_the_wallpaper() {
    let h = home();
    h.write(".local/share/icons/Mine/cursors/left_ptr", "x");
    let conf = ".config/yggdrasil/appearance.conf";
    let (style, accent) = ("style_from = wallpaper\n", "accent_from = wallpaper\n");
    let both = format!("style = dark\naccent = 1,2,3\n{style}{accent}icons = Papirus\n");
    let after = |old: &str, args: &[&str]| {
        h.write(conf, old);
        let r = h.run(args, "0");
        assert_eq!(r.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&r.stderr));
        h.read(conf)
    };
    // by hand: that one's line goes, also when it changes nothing else
    assert_eq!(after(&both, &["apply", "--light"]), format!("style = light\naccent = 1,2,3\n{accent}icons = Papirus\n"));
    assert_eq!(after(&both, &["apply", "--dark"]), format!("style = dark\naccent = 1,2,3\n{accent}icons = Papirus\n"));
    assert_eq!(after(&both, &["apply", "--accent", "1,2,3"]), format!("style = dark\naccent = 1,2,3\n{style}icons = Papirus\n"));
    let momiji = after(&both, &["apply", "--scheme", "momiji"]);
    assert!(momiji.contains("scheme = momiji\n") && momiji.contains(style) && !momiji.contains("accent_from"), "{momiji}");
    // what is no choice of either leaves both
    for args in [&["apply"][..], &["cursor", "Mine"], &["cursor-size", "48"], &["fonts"], &["buttons"], &["apply", "--accent", "red"]] {
        let now = after(&both, args);
        assert!(now.starts_with(both.strip_suffix("icons = Papirus\n").unwrap()), "{args:?}: {now}");
    }
    // the panel, while both go with the wallpaper, and with a scheme, whose other colours stay
    let panel = ["apply", "--wallpaper", "--light", "--accent", "9,8,7"];
    assert_eq!(after(&both, &panel), format!("style = light\naccent = 9,8,7\n{style}{accent}icons = Papirus\n"));
    assert!(h.read(".config/gtk-4.0/gtk.css").contains("rgb(9,8,7)"));
    let ai = format!("scheme = aizome\naccent = 1,2,3\n{accent}");
    assert_eq!(after(&ai, &panel), format!("style = dark\nscheme = aizome\naccent = 9,8,7\n{accent}"));
    assert_eq!(
        after(&ai, &["apply", "--wallpaper", "--accent", "usual"]),
        format!("style = dark\nscheme = aizome\naccent = 0,163,175\n{accent}")
    );
    assert_eq!(after(&both, &["apply", "--wallpaper", "--accent", "usual"]), format!("style = dark\n{style}{accent}icons = Papirus\n"));
    // neither does any more: not a byte is written, here or for other programs
    std::fs::remove_dir_all(h.0.join(".config/gtk-4.0")).unwrap();
    let hand = "# mine\n\nstyle=dark\naccent = 1,2,3";
    assert_eq!(after(hand, &panel), hand);
    assert!(!h.0.join(".config/gtk-4.0").exists());
}

/// The panel's change and a click come at the same moment: whichever is first, the click stands.
#[test]
fn a_click_beside_the_panels_change_is_not_lost() {
    let h = home();
    let conf = ".config/yggdrasil/appearance.conf";
    for round in 0..40 {
        h.write(conf, "style = dark\nstyle_from = wallpaper\n");
        std::thread::scope(|s| {
            s.spawn(|| h.run(&["apply", "--wallpaper", "--light"], "0"));
            s.spawn(|| h.run(&["apply", "--dark"], "0"));
        });
        assert_eq!(h.read(conf), "style = dark\n", "round {round}");
        for ini in [".config/gtk-3.0/settings.ini", ".config/gtk-4.0/settings.ini"] {
            assert_eq!(section(&h.read(ini), "[Settings]", "gtk-theme-name").as_deref(), Some("Yggdrasil-dark"), "round {round}: {ini}");
        }
    }
}

/// The same with the moments chosen: a program that waits for its turn writes nothing meanwhile, and then what was chosen last.
#[test]
fn who_waits_for_its_turn_applies_what_was_chosen_last() {
    let h = home();
    let (conf, ini) = (".config/yggdrasil/appearance.conf", ".config/gtk-3.0/settings.ini");
    h.write(conf, "style = dark\nstyle_from = wallpaper\n");
    std::thread::scope(|s| {
        let turn = yggdrasil_conf::conffile::lock(&h.0.join(".config"), std::time::Duration::ZERO).unwrap();
        let panel = s.spawn(|| h.run(&["apply", "--wallpaper", "--light"], "0"));
        while !h.read(conf).contains("style = light") {
            assert!(!panel.is_finished());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!h.0.join(ini).exists(), "it writes although it is not its turn");
        h.write(conf, "style = dark\n");
        drop(turn);
        panel.join().unwrap();
    });
    assert_eq!(h.read(conf), "style = dark\n");
    assert_eq!(section(&h.read(ini), "[Settings]", "gtk-theme-name").as_deref(), Some("Yggdrasil-dark"));
}

// ---- the pointer

#[test]
fn a_pointer_theme_is_chosen_only_when_installed() {
    let h = home();
    h.write(".local/share/icons/Mine/cursors/left_ptr", "x");
    h.write(".icons/NoCursors/index.theme", "x");
    for bad in ["NoCursors", "../Mine", ".Mine", "", "Mine/cursors"] {
        let r = h.run(&["cursor", bad], "0");
        assert_eq!(r.status.code(), Some(1), "{bad}");
    }
    assert!(String::from_utf8_lossy(&h.run(&["cursor", "it's"], "0").stderr).contains("no cursor theme called \"it's\" is installed"));
    let r = h.run(&["cursor", "Mine"], "1");
    assert_eq!(String::from_utf8_lossy(&r.stdout), "Pointer: Mine\n");
    assert_eq!(h.read(".config/environment.d/50-yggdrasil-cursor.conf"), "XCURSOR_THEME=Mine\nXCURSOR_SIZE=24\n");
    assert_eq!(section(&h.read(".config/kcminputrc"), "[Mouse]", "cursorTheme").as_deref(), Some("Mine"));
    assert!(h.read(".config/yggdrasil/appearance.conf").contains("cursor = Mine\n"));
    assert_eq!(String::from_utf8_lossy(&h.run(&["cursor"], "0").stdout), "Mine\n");
    // the default is not written down
    h.write(".local/share/icons/Yggdrasil/cursors/left_ptr", "x");
    h.run(&["cursor", "Yggdrasil"], "0");
    assert!(!h.read(".config/yggdrasil/appearance.conf").contains("cursor"));
    // the chosen one went away: Yggdrasil's own
    h.write(".config/yggdrasil/appearance.conf", "cursor = Gone\n");
    assert_eq!(String::from_utf8_lossy(&h.run(&["cursor"], "0").stdout), "Yggdrasil\n");
    assert!(!Path::new("/nonexistent").exists());
}

#[test]
fn the_pointer_size_is_kept_and_given_to_every_program() {
    let h = home();
    h.write(".local/share/icons/Mine/cursors/left_ptr", "x");
    h.run(&["cursor", "Mine"], "0");
    for bad in ["0", "25", "big", "-48"] {
        assert_eq!(h.run(&["cursor-size", bad], "0").status.code(), Some(1), "{bad}");
    }
    let r = h.run(&["cursor-size", "48"], "0");
    assert_eq!(String::from_utf8_lossy(&r.stdout), "Pointer size: 48\n");
    assert_eq!(h.read(".config/environment.d/50-yggdrasil-cursor.conf"), "XCURSOR_THEME=Mine\nXCURSOR_SIZE=48\n");
    assert_eq!(section(&h.read(".config/gtk-3.0/settings.ini"), "[Settings]", "gtk-cursor-theme-size").as_deref(), Some("48"));
    let conf = h.read(".config/yggdrasil/appearance.conf");
    assert!(conf.contains("cursor = Mine\n") && conf.contains("cursor_size = 48\n"), "{conf}");
    assert_eq!(String::from_utf8_lossy(&h.run(&["cursor-size"], "0").stdout), "48\n");
    // a later change of theme or style keeps the size
    h.run(&["apply", "--light"], "0");
    assert!(h.read(".config/yggdrasil/appearance.conf").contains("cursor_size = 48\n"));
    // back to the default size: not written down
    h.run(&["cursor-size", "24"], "0");
    assert!(!h.read(".config/yggdrasil/appearance.conf").contains("cursor_size"));
    assert_eq!(h.read(".config/environment.d/50-yggdrasil-cursor.conf"), "XCURSOR_THEME=Mine\nXCURSOR_SIZE=24\n");
}

// ---- the system font

/// A stand-in for gsettings in the scratch home's bin folder: it writes each call's arguments to gsettings.log, and `get`
/// prints what a computer that had KDE's fonts before answers (Noto Sans and Hack in size 10; GNOME's document font in 11).
fn gsettings_standin(h: &Home) -> PathBuf {
    let log = h.0.join("gsettings.log");
    h.write(
        "bin/gsettings",
        &format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '[%s] ' \"$a\"; done >> '{0}'\necho >> '{0}'\ncase \"$1 $3\" in\n\
             'get font-name') echo \"'Noto Sans 10'\";;\n'get monospace-font-name') echo \"'Hack 10'\";;\n\
             'get document-font-name') echo \"'Cantarell 11'\";;\nesac\n",
            log.display()
        ),
    );
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(h.0.join("bin/gsettings"), fs::Permissions::from_mode(0o755)).unwrap();
    h.0.join("bin")
}

#[test]
fn fonts_gives_the_system_font_to_gtk_and_gnomes_settings() {
    use yggdrasil_conf::fonts::{render, Prefs, FILE};
    let h = home();
    // the choice, your own fontconfig file as Settings writes it: Lexend for text, OpenDyslexic Mono for code
    h.write(
        &format!(".config/fontconfig/conf.d/{FILE}"),
        &render(&Prefs { sans: Some("lexend"), mono: Some("opendyslexic-mono") }).unwrap(),
    );
    // GTK 3's file from before (KDE's way of writing a font, other settings around it), none for GTK 4, xsettingsd's file
    h.write(
        ".config/gtk-3.0/settings.ini",
        "[Settings]\ngtk-theme-name=Yggdrasil\ngtk-font-name=Noto Sans,  10\ngtk-icon-theme-name=Liki\n",
    );
    h.write(".config/xsettingsd/xsettingsd.conf", "Net/ThemeName \"Yggdrasil\"\nGtk/FontName \"Noto Sans,  10\"\n");
    let bin = gsettings_standin(&h);
    let r = h.run_on(&["fonts"], "0", &bin);
    assert_eq!(r.status.code(), Some(0), "{}", String::from_utf8_lossy(&r.stderr));
    assert_eq!(String::from_utf8_lossy(&r.stdout), "Fonts: Lexend, OpenDyslexicMono\n");
    // both settings.ini: the family chosen, in the size each had (11 where there was none), the rest kept
    let g3 = h.read(".config/gtk-3.0/settings.ini");
    assert_eq!(section(&g3, "[Settings]", "gtk-font-name").as_deref(), Some("Lexend 10"));
    assert_eq!(section(&g3, "[Settings]", "gtk-theme-name").as_deref(), Some("Yggdrasil"));
    assert_eq!(section(&g3, "[Settings]", "gtk-icon-theme-name").as_deref(), Some("Liki"));
    assert_eq!(section(&h.read(".config/gtk-4.0/settings.ini"), "[Settings]", "gtk-font-name").as_deref(), Some("Lexend 11"));
    assert_eq!(h.read(".config/xsettingsd/xsettingsd.conf"), "Net/ThemeName \"Yggdrasil\"\nGtk/FontName \"Lexend 10\"\n");
    // GNOME's three (which the desktop portal's GTK backend serves): each read, then set in the size it had
    let get = |key: &str| format!("[get] [org.gnome.desktop.interface] [{key}] \n");
    let set = |key: &str, name: &str| format!("[set] [org.gnome.desktop.interface] [{key}] [{name}] \n");
    let gets = [get("font-name"), get("document-font-name"), get("monospace-font-name")].concat();
    let sets = [set("font-name", "Lexend 10"), set("document-font-name", "Lexend 11"), set("monospace-font-name", "OpenDyslexicMono 10")];
    let want = gets.clone() + &sets.concat();
    assert_eq!(h.read("gsettings.log"), want);
    // the check reads the same places and writes nothing: here GNOME's stand-in still answers KDE's fonts
    fs::remove_file(h.0.join("gsettings.log")).unwrap();
    let r = h.run_on(&["fonts", "--check"], "0", &bin);
    assert_eq!(r.status.code(), Some(0), "{}", String::from_utf8_lossy(&r.stderr));
    assert_eq!(String::from_utf8_lossy(&r.stdout), "Noto Sans\nCantarell\nHack\n");
    assert_eq!(h.read("gsettings.log"), gets);
    // again: the same, nothing piled up
    fs::remove_file(h.0.join("gsettings.log")).unwrap();
    h.run_on(&["fonts"], "0", &bin);
    assert_eq!(h.read(".config/gtk-3.0/settings.ini").matches("gtk-font-name").count(), 1);
    assert_eq!(h.read("gsettings.log"), want);
    // without gsettings (and without xsettingsd's file) GTK's two files are still written, and then nothing is kept
    let h = home();
    h.write(
        &format!(".config/fontconfig/conf.d/{FILE}"),
        &render(&Prefs { sans: Some("noto-sans"), mono: Some("noto-sans-mono") }).unwrap(),
    );
    h.write(".config/gtk-4.0/settings.ini", "[Settings]\ngtk-font-name=Cantarell 11\n");
    assert_eq!(String::from_utf8_lossy(&h.run(&["fonts", "--check"], "0").stdout), "Cantarell\n");
    let r = h.run(&["fonts"], "0");
    assert_eq!(r.status.code(), Some(0), "{}", String::from_utf8_lossy(&r.stderr));
    for ver in ["gtk-3.0", "gtk-4.0"] {
        let ini = h.read(&format!(".config/{ver}/settings.ini"));
        assert_eq!(section(&ini, "[Settings]", "gtk-font-name").as_deref(), Some("Noto Sans 11"), "{ver}");
    }
    assert!(!h.0.join(".config/xsettingsd").exists());
    assert_eq!(String::from_utf8_lossy(&h.run(&["fonts", "--check"], "0").stdout), "");
    assert_eq!(h.run(&["fonts", "--now"], "0").status.code(), Some(2), "an unknown word is refused");
}

/// YGG-749: the side of the window buttons (panel.conf) reaches GTK's and GNOME's own settings, both ways, and is written only
/// where it says something else.
#[test]
fn buttons_gives_the_side_to_gtk_and_gnomes_settings() {
    let h = home();
    let (g3, g4) = (".config/gtk-3.0/settings.ini", ".config/gtk-4.0/settings.ini");
    h.write(g3, "[Settings]\ngtk-theme-name=Yggdrasil\ngtk-decoration-layout=:minimize,maximize,close\n");
    h.write(".config/xsettingsd/xsettingsd.conf", "Net/ThemeName \"Yggdrasil\"\n");
    // GNOME's setting as this desktop's override has it, kept in a file by the stand-in
    let kept = h.0.join("button-layout");
    fs::write(&kept, "'appmenu:minimize,maximize,close'\n").unwrap();
    let k = kept.display();
    h.write(
        "bin/gsettings",
        &format!("#!/bin/sh\n[ \"$2 $3\" = 'org.gnome.desktop.wm.preferences button-layout' ] || exit 1\nif [ $1 = get ]; then read -r v < '{k}'; echo \"$v\"; else echo \"'$4'\" > '{k}'; echo set >> '{k}.sets'; fi\n"),
    );
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(h.0.join("bin/gsettings"), fs::Permissions::from_mode(0o755)).unwrap();
    let sets = || fs::read_to_string(h.0.join("button-layout.sets")).unwrap_or_default().lines().count();
    let run = |conf: &str| {
        h.write(".config/yggdrasil/panel.conf", conf);
        let r = h.run_on(&["buttons"], "0", &h.0.join("bin"));
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        let ini = |f: &str| section(&h.read(f), "[Settings]", "gtk-decoration-layout");
        (ini(g3), ini(g4), fs::read_to_string(&kept).unwrap())
    };
    let (left, right) = ("close,minimize,maximize:", ":minimize,maximize,close");
    let all = |ini: &str, gnome: &str| (Some(ini.to_string()), Some(ini.to_string()), format!("'{gnome}'\n"));
    assert_eq!(run("layout = macos\n"), all(left, "close,minimize,maximize:appmenu"));
    assert!(h.read(".config/xsettingsd/xsettingsd.conf").contains("Gtk/DecorationLayout \"close,minimize,maximize:\""));
    run("layout = macos\n");
    assert_eq!(sets(), 1, "the same again is not written");
    assert_eq!(run("layout = windows\n"), all(right, "appmenu:minimize,maximize,close"));
    assert_eq!(run("layout = windows\nwindow_buttons = left\n"), all(left, "close,minimize,maximize:appmenu"));
    // an arrangement of the person's own
    h.write(g3, "[Settings]\ngtk-decoration-layout=:close\n");
    fs::write(&kept, "'close:'\n").unwrap();
    assert_eq!(run("window_buttons = right\n"), (Some(":close".into()), Some(right.into()), "'close:'\n".into()));
}

/// What `fonts` gives gsettings (a font's name with a space, no quotes) is taken as a string: gsettings itself, on its
/// in-memory backend (nothing of the computer's settings is read or written), where it and GNOME's schema are installed.
#[test]
fn gsettings_takes_a_font_name_as_fonts_gives_it() {
    let h = home();
    let gsettings = |args: &[&str]| {
        Command::new("gsettings")
            .args(args)
            .env_clear()
            .env("HOME", &h.0)
            .env("XDG_CONFIG_HOME", h.0.join(".config"))
            .env("GSETTINGS_BACKEND", "memory")
            .env("GIO_USE_VFS", "local")
            .output()
    };
    let Ok(o) = gsettings(&["list-keys", "org.gnome.desktop.interface"]) else { return };
    if !o.status.success() {
        return;
    }
    for (key, _) in ygg_theme::files::GNOME_FONTS {
        assert!(String::from_utf8_lossy(&o.stdout).lines().any(|k| k == key), "{key} is not one of GNOME's settings");
        let name = ygg_theme::files::font_name("Atkinson Hyperlegible Mono", Some("Hack 10"));
        let r = gsettings(&["set", "org.gnome.desktop.interface", key, &name]).unwrap();
        assert!(r.status.success(), "{key}: {}", String::from_utf8_lossy(&r.stderr));
    }
    assert_eq!(fs::read_dir(&h.0).unwrap().count(), 0, "nothing written");
}

/// Where the window buttons' part of a GTK stylesheet begins and ends (src/buttons.rs).
const BEGIN: &str = "/* --- window buttons, written by ygg-theme --- */\n";
const END: &str = "/* --- end of the window buttons --- */\n";

impl Home {
    fn layout(&self, conf: &str) {
        self.write(".config/yggdrasil/panel.conf", conf);
    }
    fn css(&self) -> [String; 2] {
        ["gtk-3.0", "gtk-4.0"].map(|v| self.read(&format!(".config/{v}/gtk.css")))
    }
}

/// YGG-499: the buttons GTK programs draw follow Settings > Appearance > Layout, both ways, and high contrast.
#[test]
fn the_window_buttons_follow_the_layout() {
    let h = home();
    // an account that never chose: macOS-style, in files that were not there
    assert!(h.run(&["buttons"], "0").status.success());
    for css in h.css() {
        assert!(css.starts_with(BEGIN) && css.ends_with(END), "{css}");
        assert!(css.contains("#febc2e") && !css.contains("46px"), "{css}");
    }
    h.layout("layout = windows\n");
    assert!(h.run(&["buttons"], "0").status.success());
    for css in h.css() {
        assert_eq!((css.matches(BEGIN).count(), css.matches(END).count()), (1, 1), "{css}");
        assert!(css.contains("46px") && css.contains("#c42b1c") && !css.contains("#febc2e"), "{css}");
    }
    let plain = h.css();
    h.layout("layout = windows\nhigh_contrast = yes\n");
    assert!(h.run(&["buttons"], "0").status.success());
    for (more, less) in h.css().iter().zip(&plain) {
        assert!(more.len() > less.len(), "high contrast adds its rules");
    }
    h.layout("layout = macos\n");
    assert!(h.run(&["buttons"], "0").status.success());
    for css in h.css() {
        assert!(css.contains("#febc2e") && !css.contains("46px"), "{css}");
    }
}

/// The rest of the file stays byte for byte: the colours above, the person's own rules below, bytes that are no UTF-8, line ends.
#[test]
fn the_window_buttons_leave_the_rest_of_the_file_alone() {
    let marker = "/* --- yours below this line --- */";
    let h = home();
    let at = h.0.join(".config/gtk-4.0/gtk.css");
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    let (above, below) = (&b"@define-color a red;\r\n"[..], &b"\nwindow { margin: 0; } /* \xff\xfe */\r\n\r\n"[..]);
    fs::write(&at, [above, marker.as_bytes(), below].concat()).unwrap();
    for layout in ["windows", "macos", "windows"] {
        h.layout(&format!("layout = {layout}\n"));
        assert!(h.run(&["buttons"], "0").status.success());
        let now = fs::read(&at).unwrap();
        assert!(now.starts_with(&[above, BEGIN.as_bytes()].concat()), "the buttons come after the colours");
        assert!(now.ends_with(&[END.as_bytes(), marker.as_bytes(), below].concat()), "and before the person's own rules, which win");
    }
    // a file of the person's own, with no mark of ours: the buttons are added at its end
    let own = b"window { color: \xff; }";
    fs::write(&at, own).unwrap();
    assert!(h.run(&["buttons"], "0").status.success());
    let now = fs::read(&at).unwrap();
    assert!(now.starts_with(&[&own[..], b"\n", BEGIN.as_bytes()].concat()) && now.ends_with(END.as_bytes()));
    // half of our marks (a file cut short, or edited): the half stays, one whole part is added, and later runs replace that one
    let half = [&b"a {}\n"[..], BEGIN.as_bytes(), b"b {}\n"].concat();
    fs::write(&at, &half).unwrap();
    h.run(&["buttons"], "0");
    let once = fs::read(&at).unwrap();
    h.layout("layout = macos\n");
    h.run(&["buttons"], "0");
    h.layout("layout = windows\n");
    h.run(&["buttons"], "0");
    assert!(once.starts_with(&half) && fs::read(&at).unwrap() == once);
}

/// The same choice again writes nothing (it runs at every sign-in), and a write keeps the file's permissions and leaves no other
/// file behind.
#[test]
fn the_window_buttons_are_written_only_when_they_change() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let h = home();
    h.write(".config/gtk-3.0/gtk.css", "a {}\n");
    let at = h.0.join(".config/gtk-3.0/gtk.css");
    fs::set_permissions(&at, fs::Permissions::from_mode(0o600)).unwrap();
    h.run(&["buttons"], "0");
    let m = fs::metadata(&at).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o600);
    h.run(&["buttons"], "0");
    let again = fs::metadata(&at).unwrap();
    assert_eq!((m.ino(), m.mtime_nsec()), (again.ino(), again.mtime_nsec()), "not written again");
    let mut files: Vec<_> = fs::read_dir(at.parent().unwrap()).unwrap().map(|f| f.unwrap().file_name()).collect();
    files.sort();
    assert_eq!(files, ["gtk.css", "settings.ini"], "no temporary file left");
}

/// A link that leads out of the settings folder is left alone, and so is what it leads to; one inside it is written through.
#[test]
fn the_window_buttons_never_follow_a_link_out_of_the_settings_folder() {
    use std::os::unix::fs::symlink;
    let h = home();
    h.write("elsewhere/gtk.css", "mine {}\n");
    h.write("elsewhere/four/gtk.css", "mine {}\n");
    fs::create_dir_all(h.0.join(".config/gtk-3.0")).unwrap();
    symlink(h.0.join("elsewhere/gtk.css"), h.0.join(".config/gtk-3.0/gtk.css")).unwrap();
    symlink(h.0.join("elsewhere/four"), h.0.join(".config/gtk-4.0")).unwrap();
    let r = h.run(&["buttons"], "0");
    assert_eq!(r.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&r.stderr).contains("gtk-3.0/gtk.css"), "it says which");
    assert_eq!((h.read("elsewhere/gtk.css"), h.read("elsewhere/four/gtk.css")), ("mine {}\n".into(), "mine {}\n".into()));
    assert!(h.0.join(".config/gtk-3.0/gtk.css").is_symlink());
    // the colours still go through such links, as they always did, without the buttons
    assert!(h.run(&["apply", "--dark"], "0").status.success());
    let css = h.read("elsewhere/gtk.css");
    assert!(css.contains("accent_bg_color") && css.contains("mine {}") && !css.contains(BEGIN), "{css}");

    let h = home();
    h.write(".config/dotfiles/gtk.css", "mine {}\n");
    fs::create_dir_all(h.0.join(".config/gtk-3.0")).unwrap();
    symlink("../dotfiles/gtk.css", h.0.join(".config/gtk-3.0/gtk.css")).unwrap();
    // a link to nothing, and something that is no file: left alone, and the other version is still done
    fs::create_dir_all(h.0.join(".config/gtk-4.0")).unwrap();
    symlink("../nowhere.css", h.0.join(".config/gtk-4.0/gtk.css")).unwrap();
    assert_eq!(h.run(&["buttons"], "0").status.code(), Some(1));
    assert!(h.0.join(".config/gtk-3.0/gtk.css").is_symlink(), "the link stays a link");
    assert!(h.read(".config/dotfiles/gtk.css").contains(BEGIN));
    assert!(!h.0.join(".config/nowhere.css").exists());
}

/// Dark, light or a new accent writes the whole file: the buttons are in it once, whichever of the two ran first.
#[test]
fn new_colours_keep_the_window_buttons() {
    let h = home();
    h.layout("layout = windows\n");
    h.write(".config/gtk-4.0/gtk.css", "mine { border-radius: 3px; }\n");
    for step in [&["buttons"][..], &["apply", "--dark"], &["buttons"], &["apply", "--light", "--accent", "1,2,3"]] {
        assert!(h.run(step, "0").status.success());
        for css in h.css() {
            assert_eq!(css.matches(BEGIN).count(), 1, "{css}");
            assert!(css.contains("46px"));
        }
        assert_eq!(h.css()[1].matches("border-radius: 3px; }").count(), 1);
    }
    let css = h.css()[1].clone();
    let at = |what: &str| css.find(what).unwrap_or_else(|| panic!("{what}: {css}"));
    assert!(at("rgb(1,2,3)") < at(BEGIN) && at(END) < at("yours below") && at("yours below") < at("mine {"));
}
