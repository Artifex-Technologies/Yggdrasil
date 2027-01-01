//! Tags in Minos's own window (tagging.rs), on files in a made-up home.

use super::undo_tests::{apart, Window};
use super::*;

fn tags(file: &Path) -> String {
    tagged::Reader::default().tags(file).join(",")
}

fn names(w: &Window) -> Vec<String> {
    let t = &w.app.panes[0].tabs[w.app.panes[0].active];
    let mut names: Vec<_> = t.shown().iter().map(|e| e.name.clone()).collect();
    names.sort();
    names
}

fn type_in(w: &mut Window, text: &str) {
    w.draw(Default::default(), vec![egui::Event::Text(text.into())]);
}

/// Opens the right-click menu at these words.
fn right_click(w: &mut Window, words: &str) {
    let at = w.at(words);
    let button =
        |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
    w.draw(Default::default(), vec![egui::Event::PointerMoved(at), button(true), button(false)]);
}

/// The tags are the last thing in the left pane that scrolls: below all the drives, of which a computer can have many.
fn window(d: &Path) -> Window {
    let mut w = Window::new(d);
    w.tall = 3000.0;
    w
}

#[test]
fn a_tag_is_on_the_file_and_finds_it() {
    apart("tagging_tests::a_tag_is_on_the_file_and_finds_it", |d| {
        let mut w = window(d);
        let (docs, other) = (w.home.join("Documents"), w.home.join("Other"));
        let plan = w.file("Documents/plan.txt", "plan");
        let bill = w.file("Other/deep/bill.txt", "bill");
        w.file("Other/red list.txt", "no tag");
        w.act(vec![Action::Reload]);
        assert!(!w.tells("Tags"), "the left pane has none before a file has one");

        // by the menu: what is typed finds it there too
        right_click(&mut w, "plan.txt");
        w.until("the menu is open", |w| w.tells("Tags"));
        type_in(&mut w, "tags red");
        w.until("it is found", |w| w.says("Tags: Red"));
        w.press(egui::Key::Enter, Default::default());
        w.until("the file has it, and the left pane", |w| tags(&plan) == "Red" && w.tells("Tags") && w.tells("Red"));
        w.act(vec![Action::Tag(vec![bill.clone(), plan.clone()], "Work".into(), true)]);
        w.until("both have it", |w| tags(&bill) == "Work" && tags(&plan) == "Red,Work" && w.tells("Work"));

        // a click finds every file with it, wherever it is
        w.click("Work");
        w.until("both are found", |w| names(w) == ["Documents/plan.txt", "Other/deep/bill.txt"]);
        w.click("Red");
        w.until("one is", |w| names(w) == ["Documents/plan.txt"]);

        // a copy has them too, and a folder's files, and what comes back out of the trash
        w.act(vec![Action::Copy(vec![plan.clone()]), Action::Go(0, other.clone()), Action::Paste(0)]);
        w.until("a copy", |_| tags(&other.join("plan.txt")) == "Red,Work");
        w.act(vec![Action::Tag(vec![other.join("deep")], "Blue".into(), true)]);
        w.until("a folder has one", |_| tags(&other.join("deep")) == "Blue");
        w.act(vec![Action::Copy(vec![other.join("deep")]), Action::Go(0, docs.clone()), Action::Paste(0)]);
        w.until("its copy", |_| tags(&docs.join("deep")) == "Blue" && tags(&docs.join("deep/bill.txt")) == "Work");
        w.act(vec![Action::Trash(vec![plan.clone()])]);
        w.until("it is gone", |_| !plan.exists());
        w.undo();
        w.until("it is back", |_| tags(&plan) == "Red,Work");

        // one that no file has any more leaves the left pane when it finds nothing
        w.act(vec![Action::Tag(vec![other.join("deep"), docs.join("deep")], "Blue".into(), false)]);
        w.until("it is off", |_| tags(&other.join("deep")).is_empty() && tags(&docs.join("deep")).is_empty());
        w.act(vec![Action::ShowTag("Blue".into())]);
        w.until("it has gone", |w| names(w).is_empty() && !w.tells("Blue") && w.tells("Red"));
        assert!(State::config_path().unwrap().starts_with(&w.home));
    });
}

#[test]
fn a_tag_of_ones_own_is_made_renamed_and_deleted() {
    apart("tagging_tests::a_tag_of_ones_own_is_made_renamed_and_deleted", |d| {
        let mut w = window(d);
        let (a, b) = (w.file("Documents/a.txt", "a"), w.file("Other/b.txt", "b"));
        w.act(vec![Action::NewTag(vec![a.clone(), b.clone()])]);
        // the keyboard is in the name at once
        w.press(egui::Key::Enter, Default::default());
        assert!(w.app.tag_ask.is_some(), "a tag has to have a name");
        type_in(&mut w, "To, do");
        w.until("it says what the name will be", |w| w.says("The comma will be removed"));
        w.press(egui::Key::Enter, Default::default());
        let all = egui::Modifiers::COMMAND | egui::Modifiers::CTRL;
        w.until("both have it", |w| tags(&a) == "To do" && tags(&b) == "To do" && w.app.tag_ask.is_none() && w.tells("To do"));
        w.click("To do");
        w.until("a name of two words is found", |w| names(w) == ["Documents/a.txt", "Other/b.txt"]);

        w.act(vec![Action::ChangeTag("To do".into())]);
        w.press(egui::Key::A, all);
        type_in(&mut w, "Later");
        w.click("Save");
        w.until("all files have the new name", |w| tags(&a) == "Later" && tags(&b) == "Later" && w.tells("Later") && !w.tells("To do"));

        w.act(vec![Action::DeleteTag("Later".into())]);
        w.press(egui::Key::Escape, Default::default());
        assert!(w.app.tag_ask.is_none() && tags(&a) == "Later", "nothing was done");
        w.act(vec![Action::DeleteTag("Later".into())]);
        w.click("Delete");
        w.until("it is gone", |w| tags(&a).is_empty() && tags(&b).is_empty() && !w.tells("Later"));
        assert!(a.exists() && b.exists());
    });
}

#[test]
fn the_tags_of_before_go_onto_the_files_once() {
    apart("tagging_tests::the_tags_of_before_go_onto_the_files_once", |d| {
        let home = d.join("home");
        let a = home.join("Documents/a.txt");
        std::fs::write(&a, "a").unwrap();
        let state = serde_json::json!({ "tags": { a.to_str().unwrap(): ["Red", "Blue"], "/run/media/away/b.txt": ["Green"] } });
        let file = home.join(".config/minos/state.json");
        std::fs::write(&file, state.to_string()).unwrap();
        let mut w = window(d);
        w.until("they are on it", |w| tags(&a) == "Red,Blue" && w.tells("Blue") && w.app.st.old_tags.len() == 1);
        assert!(w.app.st.old_tags.contains_key(Path::new("/run/media/away/b.txt")), "what is not there now waits");
        w.app.save();
        let mut saved = State::load_from(&file);
        saved.used_tags.sort();
        assert_eq!((saved.old_tags.len(), saved.used_tags), (1, vec!["Blue".to_string(), "Red".into()]));
    });
}
