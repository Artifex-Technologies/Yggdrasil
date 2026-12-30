//! The drawer in Minos's own window, on files in a made-up home.

use super::undo_tests::{apart, Window};
use super::*;

impl Window {
    fn drawn(&self) -> Vec<(String, bool)> {
        self.app.drawer.paths().into_iter().map(|(p, gone)| (p.strip_prefix(&self.home).unwrap().display().to_string(), gone)).collect()
    }

    fn go(&mut self, dir: &str) {
        self.act(vec![Action::Go(0, self.home.join(dir))]);
    }
}

fn start(d: &Path) -> Window {
    let mut w = Window::new(d);
    for f in ["Documents/a.txt", "Documents/b.txt", "Other/c.txt", "Other/trip/in.txt"] {
        w.file(f, f);
    }
    w.go("Documents");
    w.until("the list is there", |w| w.says("a.txt"));
    w
}

const CTRL: egui::Modifiers = egui::Modifiers::CTRL.plus(egui::Modifiers::COMMAND);

#[test]
fn it_collects_from_folders_and_moves_to_one() {
    apart("drawer_tests::it_collects_from_folders_and_moves_to_one", |d| {
        let mut w = start(d);
        assert!(!w.says("Drawer"), "it is out of sight while empty");
        w.press(egui::Key::A, CTRL);
        w.press(egui::Key::D, CTRL);
        w.until("it is there", |w| w.says("Drawer (2)"));
        w.press(egui::Key::D, CTRL);
        assert_eq!(w.drawn().len(), 2, "each once");

        // the second by hand, let go on the bar
        w.go("Other");
        w.until("the list is there", |w| w.says("trip"));
        w.take("trip");
        let bar = w.at("Drawer (2)");
        w.drop_at(bar);
        w.until("three", |w| w.says("Drawer (3)"));
        assert_eq!(w.files().len(), 5, "nothing was moved for it: {:?}", w.files());

        // renamed, deleted and changed by others meanwhile
        w.act(vec![Action::Trash(vec![w.home.join("Documents/b.txt")])]);
        w.until("it is marked", |w| w.drawn().contains(&("Documents/b.txt".into(), true)));
        w.undo();
        w.until("it is back", |w| w.drawn().contains(&("Documents/b.txt".into(), false)));

        w.act(vec![Action::NewFolder(0)]);
        w.until("its name is open", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
        w.press(egui::Key::Escape, Default::default());
        w.go("Other/New folder");
        w.click("Move here");
        w.until("they are here", |w| w.files().contains_key("Other/New folder/trip/in.txt") && w.drawn().is_empty());
        assert_eq!(w.files()["Other/New folder/a.txt"], "Documents/a.txt");
        assert!(!w.says("Drawer"));
        w.undo();
        w.until("one step back", |w| w.files().contains_key("Documents/a.txt") && w.files().contains_key("Other/trip/in.txt"));
    });
}

#[test]
fn copies_stay_in_it_and_names_are_followed() {
    apart("drawer_tests::copies_stay_in_it_and_names_are_followed", |d| {
        let mut w = start(d);
        // while something is in the hand it shows where it is
        w.take("a.txt");
        w.until("the place", |w| w.says("Let go here to put it in the drawer"));
        let at = w.at("Let go here to put it in the drawer");
        w.drop_at(at);
        w.until("it is there", |w| w.says("Drawer (1)"));
        assert!(w.files().contains_key("Documents/a.txt"));

        w.go("Other");
        w.click("Copy here");
        w.until("the copy", |w| w.files().contains_key("Other/a.txt"));
        assert_eq!(w.drawn(), [("Documents/a.txt".to_string(), false)]);

        // taken in the hand and not let go anywhere, it is still followed
        w.go("Other/trip");
        w.until("the list is there", |w| w.says("in.txt"));
        w.take("a.txt");
        w.press(egui::Key::Escape, Default::default());
        w.drop_at(pos2(600.0, 600.0));
        w.go("Documents");
        w.until("the list is there", |w| w.says("b.txt"));
        w.act(vec![Action::Rename(w.home.join("Documents/a.txt"))]);
        w.until("its name is open", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
        w.press(egui::Key::A, CTRL);
        w.draw(Default::default(), vec![egui::Event::Text("d.txt".into())]);
        w.press(egui::Key::Enter, Default::default());
        w.until("it follows", |w| w.drawn() == [("Documents/d.txt".to_string(), false)]);
        w.go("Other");

        // its folder is renamed, then it is taken out by hand
        w.act(vec![Action::IntoDrawer(vec![w.home.join("Other/trip/in.txt")]), Action::Rename(w.home.join("Other/trip"))]);
        w.until("its name is open", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
        w.press(egui::Key::A, CTRL);
        w.draw(Default::default(), vec![egui::Event::Text("Crete".into())]);
        w.press(egui::Key::Enter, Default::default());
        w.until("it follows", |w| w.drawn().contains(&("Other/Crete/in.txt".into(), false)));
        w.until("the list", |w| w.says("Crete"));
        w.take("in.txt");
        assert!(w.app.drawer.paths().len() == 2);
        w.drop_at(pos2(600.0, 600.0));
        w.until("it is in the open folder", |w| w.files().contains_key("Other/in.txt") && w.drawn().len() == 1);

        w.click("Empty");
        w.until("it is gone", |w| !w.says("Drawer"));
        assert!(w.files().contains_key("Documents/d.txt"));
    });
}
