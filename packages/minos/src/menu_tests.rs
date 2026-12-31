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

/// YGG-61
#[test]
fn a_file_says_which_programs_have_it_open() {
    apart("menu_tests::a_file_says_which_programs_have_it_open", |d| {
        let mut w = Window::new(d);
        let file = w.file("Documents/report.odt", "1");
        w.file("Documents/other.odt", "1");
        w.until("the list is there", |w| w.says("report.odt"));
        let mut writes =
            std::process::Command::new("/usr/bin/sleep").arg("100").stdin(std::fs::File::open(&file).unwrap()).spawn().unwrap();
        for (name, words) in [("report.odt", "Has report.odt open"), ("other.odt", "None of your programs uses it.")] {
            menu_of(&mut w, name);
            w.click("Programs using it");
            w.until("it has looked", |w| w.tells(words));
            assert_eq!(w.tells("sleep"), name == "report.odt");
            w.tap(egui::Key::Escape, Default::default());
            assert!(!w.tells(words), "closed");
        }
        writes.kill().unwrap();
        writes.wait().unwrap();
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

#[test]
fn a_strangers_file_opens_in_a_throwaway_guest() {
    apart("menu_tests::a_strangers_file_opens_in_a_throwaway_guest", |d| {
        const ENTRY: &str = "Open in a throwaway guest";
        const COPY: &str = "Make a harmless copy";
        const TEXT: &str = "Make a harmless copy with text";
        let (says, limbo) = (d.join("viewer.json"), d.join("bin/limbo"));
        // SAFETY: nothing else runs in this process yet
        unsafe { std::env::set_var("MINOS_LIMBO_VIEWER", &says) };
        std::fs::create_dir_all(d.join("home/.local/share/mime")).unwrap();
        std::fs::write(d.join("home/.local/share/mime/globs2"), "90:a/bill:*.bill\n90:a/other:*.other\n").unwrap();
        std::fs::write(&limbo, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", d.join("asked").display())).unwrap();
        std::fs::set_permissions(&limbo, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut w = Window::new(d);
        for name in ["my $(a).bill", "b.other"] {
            w.file(&format!("Documents/{name}"), "1");
        }
        w.until("the list is there", |w| w.says("my $(a).bill") && w.says("b.other"));
        menu_of(&mut w, "my $(a).bill");
        assert!(!w.tells(ENTRY), "Limbo has no such guest");
        w.tap(egui::Key::Escape, Default::default());

        std::fs::write(&says, r#"{"format": 1, "types": ["A/Bill"]}"#).unwrap();
        menu_of(&mut w, "b.other");
        assert!(!w.tells(ENTRY), "nothing in the guest shows it");
        w.tap(egui::Key::Escape, Default::default());
        // (an image from before there were harmless copies)
        menu_of(&mut w, "my $(a).bill");
        assert!(w.tells(ENTRY) && !w.tells(COPY));
        w.tap(egui::Key::Escape, Default::default());
        // (one from before they could have text)
        std::fs::write(&says, r#"{"format": 1, "types": ["A/Bill"], "copies": ["A/Bill"], "made": "later"}"#).unwrap();
        menu_of(&mut w, "my $(a).bill");
        assert!(w.tells(COPY) && !w.tells(TEXT));
        w.tap(egui::Key::Escape, Default::default());
        std::fs::write(&says, r#"{"format": 1, "types": ["A/Bill"], "copies": ["A/Bill"], "texts": ["A/Bill"], "made": "last"}"#).unwrap();
        for (entry, asks) in [
            (ENTRY, "view\n"),
            ("Open in a throwaway guest with internet", "view\n--internet\n"),
            (COPY, "harmless\n"),
            (TEXT, "harmless\n--text\n"),
        ] {
            menu_of(&mut w, "my $(a).bill");
            w.click(entry);
            w.until("limbo is asked", |_| d.join("asked").exists());
            let want = format!("{asks}--\n{}\n", w.home.join("Documents/my $(a).bill").display());
            w.until("with the file as one word", |_| std::fs::read_to_string(d.join("asked")).unwrap() == want);
            std::fs::remove_file(d.join("asked")).unwrap();
        }
    });
}

#[test]
fn files_of_one_kind_get_another_format() {
    apart("menu_tests::files_of_one_kind_get_another_format", |d| {
        let mut w = Window::new(d);
        for name in ["one.heic", "two.png", "words.txt"] {
            w.file(&format!("Documents/{name}"), name);
        }
        w.until("the list is there", |w| w.says("one.heic") && w.says("words.txt"));
        menu_of(&mut w, "one.heic");
        assert!(!w.says("Convert to"), "no program here can do it");
        w.tap(egui::Key::Escape, Default::default());

        // (one that only copies, and never over anything)
        let viewer = d.join("bin/yggdrasil-pictures");
        std::fs::write(&viewer, "#!/bin/sh\n[ \"$1\" = --save-as ] && ! [ -e \"$2\" ] && /usr/bin/cp \"$3\" \"$2\"\n").unwrap();
        std::fs::set_permissions(&viewer, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        menu_of(&mut w, "words.txt");
        assert!(!w.says("Convert to"));
        w.tap(egui::Key::Escape, Default::default());
        menu_of(&mut w, "one.heic");
        assert!(w.says("Convert to"));
        write(&mut w, "convert");
        assert!(w.tells("Convert to: JPEG") && w.tells("Convert to: PNG"));
        assert!(!w.says("WebP") && !w.says("MP4"), "ffmpeg is not here");
        w.tap(egui::Key::Enter, Default::default());
        w.until("it is there", |w| w.home.join("Documents/one.jpg").exists() && w.tells("Converted one.heic to one.jpg"));

        // two at once, of which one has the format already; and back
        let two = ["one.heic", "two.png"].map(|n| w.home.join("Documents").join(n)).to_vec();
        w.act(vec![Action::Convert(convert::Spec { files: two, to: convert::To::Png })]);
        w.until("both are done", |w| w.tells("Converted 1 file to PNG. 1 file already PNG"));
        assert_eq!(w.files()["Documents/one.png"], "one.heic");
        w.undo();
        w.until("the new one is gone", |w| !w.home.join("Documents/one.png").exists());
        let names: Vec<_> = w.files().into_keys().collect();
        assert_eq!(names, ["Documents/one.heic", "Documents/one.jpg", "Documents/two.png", "Documents/words.txt"]);
    });
}
