//! A colour scheme chosen in Settings reaches a program that is running (YGG-603). A test program of its own: the scheme in use, and the
//! folder of the settings, are the whole program's.

use eframe::egui;
use std::time::{Duration, Instant};
use yggdrasil_ui::theme;

#[test]
fn a_scheme_chosen_in_settings_reaches_an_open_window() {
    let dir = std::env::temp_dir().join(format!("ygg-ui-scheme-{}", std::process::id()));
    let conf = dir.join("yggdrasil");
    std::fs::create_dir_all(&conf).unwrap();
    // SAFETY: the only test of this program, before any other thread is there
    unsafe { std::env::set_var("XDG_CONFIG_HOME", &dir) };
    let ctx = egui::Context::default();
    // the look is applied once, as Minos does, and followed from then on
    theme::apply(&ctx, true, theme::system_accent());
    let ground = |c: &egui::Context| {
        let mut out = c.run_ui(egui::RawInput::default(), |ui| theme::apply_accessibility(ui.ctx()));
        out.textures_delta.clear();
        c.global_style().visuals.panel_fill
    };
    let usual = ground(&ctx);
    assert_eq!((usual, theme::scheme().id), (theme::palette(true).bg, "yggdrasil"));
    let becomes = |text: &str, want: egui::Color32| {
        std::fs::write(conf.join("appearance.conf"), text).unwrap();
        let start = Instant::now();
        while ground(&ctx) != want {
            assert!(start.elapsed() < Duration::from_secs(10), "{text:?} was not taken up: {:?}", ground(&ctx));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    becomes("style = dark\nscheme = aizome\n", egui::Color32::from_rgb(8, 19, 44));
    assert_eq!(theme::system_accent(), None, "nobody chose one");
    // the scheme's own accent is the one for the style that an app draws, whatever the desktop's is
    let accent = |dark| theme::palette_for(dark, theme::system_accent()).accent;
    let (on_dark, on_light) = (egui::Color32::from_rgb(0, 163, 175), egui::Color32::from_rgb(22, 94, 131));
    assert_eq!((accent(true), accent(false)), (on_dark, on_light));
    assert_eq!(theme::palette_for(false, None).bg, egui::Color32::from_rgb(251, 250, 245));
    // high contrast goes before it, and the scheme is back after it
    std::fs::write(conf.join("panel.conf"), "high_contrast = yes\n").unwrap();
    becomes("style = dark\nscheme = aizome\n", egui::Color32::BLACK);
    assert_eq!(accent(true), theme::palette_with(true, Some([0, 163, 175]), true).accent, "in the scheme's accent, made to read");
    std::fs::write(conf.join("panel.conf"), "high_contrast = no\n").unwrap();
    becomes("style = dark\nscheme = aizome\naccent = 1,2,3\n", egui::Color32::from_rgb(8, 19, 44));
    assert_eq!(theme::system_accent(), Some([1, 2, 3]), "a chosen one goes before the scheme's");
    becomes("style = dark\n", usual);
    assert_eq!(theme::system_accent(), None);
    // a name that is none is the usual one
    theme::set_scheme("aizome");
    assert!(theme::set_scheme("sakura") && theme::scheme().id == "yggdrasil");
    std::fs::remove_dir_all(&dir).unwrap();
}
