//! The trash and the settings at the foot of the left pane (foot.rs), in Minos's own window.

use super::undo_tests::{apart, Window};
use super::*;

fn bin(w: &Window) -> PathBuf {
    w.home.join(".local/share/Trash/files")
}

fn full(w: &Window) -> bool {
    w.app.foot.is_full()
}

#[test]
fn the_trash_is_opened_filled_and_emptied_from_the_left_pane() {
    apart("foot_tests::the_trash_is_opened_filled_and_emptied_from_the_left_pane", |d| {
        let mut w = Window::new(d);
        let name = w.app.st.layout.trash_name();
        w.file("Documents/a.txt", "a");
        w.file("Documents/b.txt", "b");
        w.until("the list is there", |w| w.says("a.txt") && w.says("b.txt"));
        assert!(!bin(&w).exists() && !full(&w), "looking makes no trash");

        // let go on it before there is one: as Delete, with a way back
        w.take("a.txt");
        let at = w.at(name);
        w.drop_at(at);
        w.until("a.txt is in it", |w| bin(w).join("a.txt").exists() && full(w));
        assert!(w.home.join(".local/share/Trash/info/a.txt.trashinfo").exists(), "it has a record");
        w.undo();
        w.until("a.txt is back", |w| w.files().contains_key("Documents/a.txt") && !full(w));

        // another program puts something in, and takes it out
        std::fs::write(bin(&w).join("theirs"), "t").unwrap();
        w.until("theirs is seen", full);
        std::fs::remove_file(bin(&w).join("theirs")).unwrap();
        w.until("and that it is gone", |w| !full(w));

        w.click(name);
        w.until("it is open", |w| w.app.panes[0].tabs[0].dir() == bin(w));
        w.click("Settings");
        assert!(w.app.settings_win.is_some());
    });
}

#[test]
fn a_trash_that_is_not_there_yet_is_made_when_it_is_opened() {
    apart("foot_tests::a_trash_that_is_not_there_yet_is_made_when_it_is_opened", |d| {
        use std::os::unix::fs::PermissionsExt;
        let mut w = Window::new(d);
        w.act(vec![Action::OpenTrash { in_tab: true }]);
        w.until("it is open in a tab of its own", |w| w.app.panes[0].tabs.len() == 2 && w.app.panes[0].tabs[1].dir() == bin(w));
        let mode = std::fs::metadata(bin(&w).parent().unwrap()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "for this user alone");
    });
}

/// However many places there are and however low the window is, both rows are whole and the places end above them.
#[test]
fn both_stay_in_sight_while_the_places_scroll() {
    apart("foot_tests::both_stay_in_sight_while_the_places_scroll", |d| {
        for height in [760.0, 420.0, 300.0] {
            let mut app = App::new();
            app.st.favorites = (0..40).map(|i| d.join(format!("home/Documents/place {i}"))).collect();
            let name = app.st.layout.trash_name();
            let mut w = yggdrasil_ui::testing::Window::open(app, vec2(1000.0, height));
            w.rest();
            let of = |label: &str| {
                let n = w.nodes().find(|n| n.label() == Some(label) && n.role() == egui::Role::Button);
                n.unwrap_or_else(|| panic!("no {label} at {height}")).bounds().unwrap()
            };
            let (trash, settings) = (of(name), of("Settings"));
            assert!(trash.y1 <= settings.y0 && settings.y1 <= height as f64, "{trash:?} {settings:?} in {height}");
            assert!(settings.y1 - trash.y0 > 55.0, "whole");
        }
    });
}
