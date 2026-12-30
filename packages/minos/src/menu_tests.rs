//! The right-click menu is searched, and has one's own actions (menu.rs, own_actions.rs), in Minos's own window.

use super::undo_tests::{apart, Window};
use super::*;

fn menu_of(w: &mut Window, name: &str) {
    let at = w.at(name);
    let button =
        |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
    w.draw(Default::default(), vec![egui::Event::PointerMoved(at), button(true), button(false)]);
    assert!(w.tells("Type to find an action"));
}

fn write(w: &mut Window, text: &str) {
    for c in text.chars() {
        w.draw(Default::default(), vec![egui::Event::Text(c.into())]);
    }
}

#[test]
fn what_is_typed_finds_an_action() {
    apart("menu_tests::what_is_typed_finds_an_action", |d| {
        let mut w = Window::new(d);
        w.file("Documents/Trips/a.txt", "1");
        w.file("Documents/b.txt", "1");
        w.until("the list is there", |w| w.says("Trips") && w.says("b.txt"));

        menu_of(&mut w, "Trips");
        write(&mut w, "fav");
        assert!(w.tells("Add to favorites") && !w.tells("Rename") && !w.tells("Type to find an action"));
        w.tap(egui::Key::Enter, Default::default());
        assert!(w.app.st.favorites.contains(&w.home.join("Documents/Trips")));
        assert!(!w.tells("Add to favorites"), "the menu is closed");

        // an entry of a submenu is found by its own name and by the submenu's; the arrows choose
        menu_of(&mut w, "b.txt");
        write(&mut w, "compress");
        assert!(w.tells("Compress to: ZIP") && w.tells("Compress to: 7z"));
        for _ in 0.."compress".len() {
            w.tap(egui::Key::Backspace, Default::default());
        }
        assert!(w.tells("Rename"), "all of them are back");
        write(&mut w, "cop");
        assert!(w.tells("Copy") && w.tells("Copy path"));
        w.tap(egui::Key::ArrowDown, Default::default());
        w.tap(egui::Key::Enter, Default::default());
        assert!(!w.tells("Copy path") && w.app.clipboard.is_none(), "it was the second one, not Copy");

        // what is typed is for the menu alone, and a new one starts empty
        menu_of(&mut w, "b.txt");
        write(&mut w, "no such thing");
        assert!(w.tells("Nothing here is called that"));
        w.tap(egui::Key::Enter, Default::default());
        w.tap(egui::Key::Delete, Default::default());
        assert!(w.home.join("Documents/b.txt").exists());
        w.tap(egui::Key::Escape, Default::default());
        assert!(!w.tells("Nothing here is called that"));
        menu_of(&mut w, "b.txt");
    });
}

#[test]
fn an_action_of_ones_own_gets_the_files() {
    apart("menu_tests::an_action_of_ones_own_gets_the_files", |d| {
        let mut w = Window::new(d);
        w.file("Documents/it's $(a) b.txt", "1");
        w.file("Documents/c.png", "1");
        w.until("the list is there", |w| w.says("b.txt") && w.says("c.png"));

        w.act(vec![Action::OpenSettings]);
        w.click("Your own actions in the right-click menu...");
        w.click("Add an action");
        w.click("Name");
        write(&mut w, "Keep one");
        w.click("Program");
        w.draw(Default::default(), vec![egui::Event::Text("/no/cp %F ../Other".into())]);
        assert!(w.tells("there is no program /no/cp"));
        w.click("Kinds");
        write(&mut w, "txt");
        w.app.settings_win = None;

        // another window has it too, once one goes there
        let mut other = Window::new(d);
        other.app.st.own_actions.clear();
        other.draw(Default::default(), vec![egui::Event::WindowFocused(true)]);
        assert_eq!(other.app.st.own_actions, w.app.st.own_actions);
        assert_eq!(w.app.st.own_actions.len(), 1);

        w.app.st.own_actions[0].command = "/usr/bin/cp %F ../Other".into();
        w.until("it is there", |w| w.says("b.txt"));
        menu_of(&mut w, "c.png");
        assert!(!w.tells("Keep one"));
        w.tap(egui::Key::Escape, Default::default());
        menu_of(&mut w, "it's $(a) b.txt");
        write(&mut w, "keep");
        w.tap(egui::Key::Enter, Default::default());
        w.until("it is copied", |w| w.home.join("Other/it's $(a) b.txt").exists());
    });
}
