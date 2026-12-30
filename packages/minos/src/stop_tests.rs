//! Minos with the keyboard alone: where Tab goes, what the ring is around, and whose the keys are. What decides it: stop.rs.

use super::undo_tests::apart;
use super::*;
use egui::{Key, Modifiers};
use yggdrasil_ui::testing::Window;

const LEFT: &str = "Documents";
const RIGHT: &str = "Other";

/// The window with a.txt, b.txt, c.txt and a folder "deep" in Documents.
fn open(d: &Path) -> Window<App> {
    let home = d.join("home");
    for (name, text) in [("a.txt", "a"), ("b.txt", "bb"), ("c.txt", "ccc")] {
        std::fs::write(home.join(LEFT).join(name), text).unwrap();
        std::fs::write(home.join(RIGHT).join(format!("other-{name}")), text).unwrap();
    }
    std::fs::create_dir_all(home.join(LEFT).join("deep")).unwrap();
    let mut w = Window::open(App::new(), vec2(1200.0, 760.0));
    go(&mut w, 0, &home.join(LEFT), "a.txt");
    w
}

fn go(w: &mut Window<App>, pi: usize, dir: &Path, has: &str) {
    let ctx = w.ctx.clone();
    w.app.apply(&ctx, vec![Action::Go(pi, dir.into())]);
    let since = Instant::now();
    while !w.nodes().any(|n| n.label() == Some(has)) {
        assert!(since.elapsed() < Duration::from_secs(10), "{has} is not shown");
        std::thread::sleep(Duration::from_millis(20));
        w.rest();
    }
}

fn chosen(w: &Window<App>, pi: usize) -> Vec<String> {
    let p = &w.app.panes[pi];
    p.tabs[p.active].selected.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

/// Where Tab goes, once around, from where the keyboard is.
fn around(w: &mut Window<App>, key: Modifiers) -> Vec<String> {
    let mut seen: Vec<String> = vec![];
    for _ in 0..120 {
        w.press_with(key, Key::Tab);
        let at = w.at();
        if seen.first() == Some(&at) {
            return seen;
        }
        seen.push(at);
    }
    panic!("Tab does not come around: {seen:?}");
}

/// The menus over the files, too (YGG-554).
#[test]
fn an_open_menu_closes_when_tab_leaves_it() {
    apart("stop_tests::an_open_menu_closes_when_tab_leaves_it", |d| {
        let mut w = open(d);
        for name in ["Sort", "Group by", "New folder or file"] {
            w.drop_down_closes(name);
        }
    });
}

/// The files are one stop, in both layouts; it is the file that the arrow keys are on.
#[test]
fn the_files_are_one_stop_for_tab() {
    apart("stop_tests::the_files_are_one_stop_for_tab", |d| {
        let mut w = open(d);
        for view in [ViewMode::Details, ViewMode::Gallery] {
            let ctx = w.ctx.clone();
            w.app.apply(&ctx, vec![Action::SetView(0, view)]);
            w.rest();
            w.press(Key::Home);
            w.press(if view == ViewMode::Details { Key::ArrowDown } else { Key::ArrowRight });
            assert_eq!((w.at().as_str(), chosen(&w, 0)), ("a.txt", vec!["a.txt".to_string()]), "after the folder");
            let on = around(&mut w, Modifiers::NONE);
            let files: Vec<_> = on.iter().filter(|n| n.ends_with(".txt") || *n == "deep" || *n == "Files").collect();
            assert_eq!(files, ["a.txt"], "{on:?}");
            let others = ["New folder or file", "Menu", "Type a location", "My User Home"]
                .iter()
                .chain(["Name", "Size"].iter().filter(|_| view == ViewMode::Details));
            for other in others {
                assert!(on.iter().any(|n| n == other), "{other} is a stop: {on:?}");
            }
            assert!(on.iter().all(|n| !n.starts_with("Right edge") && n != "something without a name"), "{on:?}");
            // back the same way, without staying anywhere
            let mut back = around(&mut w, Modifiers::SHIFT);
            back.reverse();
            let first = back.iter().position(|n| *n == on[0]).expect("the same stops");
            back.rotate_left(first);
            assert_eq!(back, on);
        }
    });
}

/// What Tab came to has the keys, and the files have them again once it is on them.
#[test]
fn the_keys_are_for_what_tab_came_to() {
    apart("stop_tests::the_keys_are_for_what_tab_came_to", |d| {
        let mut w = open(d);
        w.press(Key::End);
        assert_eq!(chosen(&w, 0), ["c.txt"]);
        // the heading of a column: Enter sorts by it, and opens no file
        w.tab_to("Size");
        w.press(Key::Enter);
        assert!(w.app.panes[0].sort.key == SortKey::Size && w.at() == "Size", "{}", w.at());
        assert_eq!(w.node("Size").sort_direction(), Some(egui::accesskit::SortDirection::Ascending));
        w.press(Key::Space);
        assert!(w.app.look.is_none(), "Space was for the heading");
        assert_eq!(chosen(&w, 0), ["c.txt"]);
        w.tab_to("c.txt");
        w.press(Key::Space);
        assert!(w.app.look.is_some(), "Space is for the file");
        w.press(Key::Space);
        assert!(w.app.look.is_none());
    });
}

#[test]
fn shift_with_the_arrows_takes_more_and_alt_goes_up() {
    apart("stop_tests::shift_with_the_arrows_takes_more_and_alt_goes_up", |d| {
        let mut w = open(d);
        w.press(Key::Home);
        w.press(Key::ArrowDown);
        w.press_with(Modifiers::SHIFT, Key::ArrowDown);
        assert_eq!((chosen(&w, 0), w.at().as_str()), (vec!["a.txt".to_string(), "b.txt".into()], "b.txt"));
        w.press_with(Modifiers::SHIFT, Key::End);
        assert_eq!(chosen(&w, 0), ["a.txt", "b.txt", "c.txt"]);
        w.press_with(Modifiers::ALT, Key::ArrowUp);
        assert_eq!(w.app.panes[0].cur().dir(), d.join("home"));
    });
}

/// With two panes Tab goes from one's files to the other's, and Shift+Tab to what stands before them.
#[test]
fn tab_goes_to_the_other_pane() {
    apart("stop_tests::tab_goes_to_the_other_pane", |d| {
        let mut w = open(d);
        let ctx = w.ctx.clone();
        w.app.apply(&ctx, vec![Action::ToggleSplit]);
        go(&mut w, 1, &d.join("home").join(RIGHT), "other-a.txt");
        w.app.focus = 0;
        w.rest();
        w.press(Key::End);
        assert_eq!((w.app.focus, w.at().as_str()), (0, "c.txt"));
        w.press(Key::Tab);
        assert_eq!((w.app.focus, w.at().as_str()), (1, "Files"), "nothing is chosen there yet");
        w.press(Key::ArrowDown);
        assert_eq!((w.at().as_str(), chosen(&w, 0)), ("other-a.txt", vec!["c.txt".to_string()]));
        w.press(Key::Tab);
        assert_eq!((w.app.focus, w.at().as_str()), (0, "c.txt"));
        w.press_with(Modifiers::SHIFT, Key::Tab);
        assert_eq!((w.app.focus, w.at().as_str()), (0, "Size"));
        w.press(Key::Tab);
        assert_eq!((w.app.focus, w.at().as_str()), (0, "c.txt"));
    });
}
