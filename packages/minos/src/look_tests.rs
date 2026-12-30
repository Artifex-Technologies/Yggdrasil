//! The large look at a file, in Minos's own window, on files in a made-up home.

use super::undo_tests::{apart, Window};
use super::*;

impl Window {
    fn looks_at(&mut self, words: &str) {
        self.until(words, |w| w.app.look.is_some() && w.says(words));
    }

    fn choose(&mut self, names: &[&str]) {
        let t = self.app.panes[0].cur();
        t.selected = t.shown().iter().filter(|e| names.contains(&e.name.as_str())).map(|e| e.path.clone()).collect();
        assert_eq!(t.selected.len(), names.len());
    }
}

const NO: egui::Modifiers = egui::Modifiers::NONE;

#[test]
fn space_shows_a_file_and_the_arrows_the_next() {
    apart("look_tests::space_shows_a_file_and_the_arrows_the_next", |d| {
        let mut w = Window::new(d);
        for (f, text) in [("a.txt", "alpha"), ("b.txt", "beta"), ("c d.txt", "gamma"), ("e.txt", "delta")] {
            w.file(&format!("Documents/{f}"), text);
        }
        w.app.st.preview = false;
        w.act(vec![Action::Go(0, w.home.join("Documents"))]);
        w.until("the list is there", |w| w.says("a.txt"));
        w.tap(egui::Key::Space, NO);
        assert!(w.app.look.is_none(), "nothing is chosen");

        w.choose(&["a.txt"]);
        w.tap(egui::Key::Space, NO);
        w.looks_at("alpha");
        // held down it stays open
        let held = egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: true, repeat: true, modifiers: NO };
        let up = egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: false, repeat: false, modifiers: NO };
        w.tap(egui::Key::Space, NO);
        assert!(w.app.look.is_none());
        w.press(egui::Key::Space, NO);
        w.draw(NO, vec![held.clone(), held]);
        w.draw(NO, vec![up]);
        w.looks_at("alpha");
        w.press(egui::Key::ArrowRight, NO);
        w.looks_at("beta");
        w.press(egui::Key::ArrowDown, NO);
        w.looks_at("gamma");
        assert_eq!(w.app.selected_in_focus(), [w.home.join("Documents/c d.txt")], "the list goes along");
        // keys for the files do nothing meanwhile
        w.press(egui::Key::Delete, NO);
        w.press(egui::Key::F2, NO);
        assert!(w.app.rename.is_none() && w.files().len() == 4);
        w.press(egui::Key::Escape, NO);
        assert!(w.app.look.is_none() && w.app.selected_in_focus().len() == 1);

        // several: through those, and they stay chosen
        w.choose(&["a.txt", "e.txt"]);
        w.tap(egui::Key::Space, NO);
        w.looks_at("alpha");
        assert!(w.says("1 of 2"));
        w.press(egui::Key::ArrowRight, NO);
        w.looks_at("delta");
        w.press(egui::Key::ArrowRight, NO);
        assert!(w.says("2 of 2"));
        w.tap(egui::Key::Space, NO);
        assert!(w.app.look.is_none() && w.app.selected_in_focus().len() == 2);

        // a space in a name that is typed finds the file
        w.draw(NO, vec![egui::Event::Text("c".into())]);
        let space = egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: true, repeat: false, modifiers: NO };
        w.draw(NO, vec![space, egui::Event::Text(" ".into())]);
        assert!(w.app.look.is_none());
        assert_eq!(w.app.selected_in_focus(), [w.home.join("Documents/c d.txt")]);
    });
}

#[test]
fn a_picture_in_the_clipboard_becomes_a_file() {
    apart("look_tests::a_picture_in_the_clipboard_becomes_a_file", |d| {
        let mut w = Window::new(d);
        let old = w.file("Documents/a.txt", "a");
        w.act(vec![Action::Copy(vec![old])]);
        let picture = Arc::new(egui::ColorImage::filled([30, 20], egui::Color32::from_rgb(9, 120, 40)));
        w.act(vec![Action::Go(0, w.home.join("Documents"))]);
        w.draw(NO, vec![egui::Event::PasteImage(picture)]);
        w.until("its name can be typed", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
        let made = w.app.rename.as_ref().unwrap().path.clone();
        let read = image::open(&made).unwrap().to_rgb8();
        assert_eq!((read.dimensions(), read.get_pixel(3, 3).0), ((30, 20), [9, 120, 40]));
        assert_eq!(
            std::fs::read_dir(w.home.join("Documents")).unwrap().count(),
            2,
            "the file that was copied before is not pasted as well"
        );
        w.press(egui::Key::A, egui::Modifiers::CTRL | egui::Modifiers::COMMAND);
        w.draw(NO, vec![egui::Event::Text("Leaf.png".into())]);
        w.press(egui::Key::Enter, NO);
        w.until("it has the name", |w| w.home.join("Documents/Leaf.png").exists());
        w.undo();
        w.undo();
        w.until("both steps are back", |w| !w.files().keys().any(|f| f.starts_with("Documents/") && f.ends_with(".png")));
    });
}

#[test]
fn a_picture_is_larger_than_in_the_pane_and_goes_with_its_file() {
    apart("look_tests::a_picture_is_larger_than_in_the_pane_and_goes_with_its_file", |d| {
        let mut w = Window::new(d);
        w.file("Pictures/z.txt", "last");
        image::RgbImage::from_pixel(1600, 800, image::Rgb([90, 20, 160])).save(w.home.join("Pictures/a.png")).unwrap();
        w.act(vec![Action::Go(0, w.home.join("Pictures"))]);
        w.until("the list is there", |w| w.says("a.png"));
        w.choose(&["a.png"]);
        w.act(vec![Action::Look]);
        w.until("the picture", |w| w.app.look.as_ref().is_some_and(|l| l.picture().is_some()));
        let (wide, _) = w.app.look.as_ref().unwrap().picture().unwrap();
        assert!(wide > 640, "{wide}");
        w.act(vec![Action::Trash(vec![w.home.join("Pictures/a.png")])]);
        w.until("it closed", |w| w.app.look.is_none());
    });
}
