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

#[test]
fn every_small_window_is_ours() {
    only_in("yggdrasil-ui/src/smallwin.rs", &["egui::Window::new("], "yggdrasil_ui::smallwin::window");
}
