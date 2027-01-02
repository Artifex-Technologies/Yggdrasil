//! What is made in one place in yggdrasil-ui is made there only: no app has its own.

use std::path::{Path, PathBuf};

/// The sources of every package, and where each lies.
fn sources() -> Vec<(PathBuf, String)> {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut todo: Vec<_> = std::fs::read_dir(packages).unwrap().map(|p| p.unwrap().path().join("src")).filter(|p| p.is_dir()).collect();
    let mut all = vec![];
    while let Some(dir) = todo.pop() {
        for file in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
            if file.is_dir() {
                todo.push(file);
            } else if file.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&file).unwrap();
                all.push((file, text));
            }
        }
    }
    assert!(all.len() > 100, "the packages lie beside this one: {}", all.len());
    all
}

/// Nobody but `place` writes one of `words`.
fn only_in(place: &str, words: &[&str], instead: &str) {
    for (file, text) in sources() {
        if !file.ends_with(place) {
            let own = text.lines().find(|l| words.iter().any(|w| l.contains(w)));
            assert_eq!(own, None, "{}: use {instead}", file.display());
        }
    }
}

#[test]
fn every_password_box_is_ours() {
    let words = [".password(true)", ".password(secret)", ".password(!"];
    only_in("yggdrasil-ui/src/widgets.rs", &words, "yggdrasil_ui::widgets::password");
}

/// Egui's own ring cannot be seen on a dark page while it is not chosen.
#[test]
fn every_ring_of_a_choice_is_ours() {
    let words = ["ui.radio(", " .radio(", ".radio_value(", "egui::RadioButton"];
    only_in("yggdrasil-ui/src/theme.rs", &words, "yggdrasil_ui::theme::radio");
}

/// Where `text` names egui's own window: by its path, or brought in by a `use`, under whatever name.
fn own_window(text: &str) -> Option<String> {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let path = |line: &str| line.split("egui::Window").skip(1).any(|after| !after.starts_with(part));
    let code: Vec<_> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
    let named = code.iter().find(|l| path(l) || l.contains("::Window::new(")).map(|l| l.to_string());
    named.or_else(|| {
        let code = code.join("\n");
        let uses = code.split(';').filter_map(|s| s.rsplit_once("use ")).map(|(_, of)| of).filter(|of| !of.contains(['(', '=']));
        let brings = |of: &&str| {
            let words: Vec<_> = of.split(|c| !part(c)).collect();
            words.contains(&"egui") && (words.contains(&"Window") || of.contains("egui::*"))
        };
        uses.into_iter().find(brings).map(String::from)
    })
}

#[test]
fn every_small_window_is_ours() {
    for own in [
        "    let w = egui::Window::new(title);",
        "    let w = ui::Window::new(title);",
        "fn show(w: egui::Window<'_>) {}",
        "use eframe::egui::Window;",
        "mod a {\n    use egui::Window as Small;\n}",
        "use std::fs;\nuse eframe::egui::{\n    self, vec2,\n    Window,\n};",
        "use eframe::{egui::{self, Window}, App};",
        "use eframe::egui::*;",
    ] {
        assert!(own_window(own).is_some(), "{own}");
    }
    for other in [
        "// as egui::Window does",
        "let r = egui::WindowLevel::Normal;",
        "use eframe::egui;\nuse yggdrasil_ui::testing::Window;\nlet w = Window::new(d);",
    ] {
        assert_eq!(own_window(other), None);
    }
    for (file, text) in sources() {
        if !file.ends_with("yggdrasil-ui/src/smallwin.rs") {
            assert_eq!(own_window(&text), None, "{}: use yggdrasil_ui::smallwin::window", file.display());
        }
    }
}
