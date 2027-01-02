//! The list of all actions and the one of folders, in Minos's own window (palette.rs).

use super::undo_tests::{apart, Window};
use super::*;
use egui::{Key, Modifiers};

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
const CTRL_SHIFT: Modifiers = Modifiers { shift: true, ..CTRL };

fn write(w: &mut Window, text: &str) {
    w.draw(Default::default(), vec![egui::Event::Text(text.into())]);
}

fn wipe(w: &mut Window) {
    w.tap(Key::A, CTRL);
    w.tap(Key::Backspace, Default::default());
}

/// What is open in the first pane.
fn open(w: &Window) -> PathBuf {
    w.app.panes[0].tabs[w.app.panes[0].active].dir()
}

#[test]
fn an_action_is_found_and_done() {
    apart("palette_tests::an_action_is_found_and_done", |d| {
        let mut w = Window::new(d);
        w.file("Documents/a.txt", "1");
        w.file("Documents/b.txt", "1");
        w.until("the list is there", |w| w.says("a.txt") && w.says("b.txt"));

        // nothing is chosen: what files are needed for is listed with its keys, and does nothing
        w.tap(Key::P, CTRL_SHIFT);
        assert!(w.tells("Cut") && w.tells("Ctrl+X") && w.tells("Properties") && w.tells("Alt+Enter"));
        write(&mut w, "trash");
        w.tap(Key::Enter, Default::default());
        assert!(w.app.finder.is_some() && w.home.join("Documents/a.txt").exists());

        // the arrows choose, and the keys are for the list alone
        wipe(&mut w);
        write(&mut w, "view gal");
        assert!(w.tells("Gallery view") && !w.tells("Details view"));
        w.tap(Key::Delete, Default::default());
        w.tap(Key::Enter, Default::default());
        assert!(w.app.finder.is_none() && w.app.st.view_in(&open(&w)) == ViewMode::Gallery);
        w.tap(Key::P, CTRL_SHIFT);
        write(&mut w, "tab");
        let tabs = w.app.panes[0].tabs.len();
        w.tap(Key::ArrowDown, Default::default());
        w.tap(Key::ArrowUp, Default::default());
        w.tap(Key::T, CTRL);
        assert_eq!(w.app.panes[0].tabs.len(), tabs, "no shortcut works behind it");
        w.tap(Key::Enter, Default::default());
        assert_eq!(w.app.panes[0].tabs.len(), tabs + 1, "New tab was first");
        w.act(vec![Action::CloseTab(0, 1)]);

        // with a file chosen, what the right-click menu has for it, its submenus too
        w.act(vec![Action::SetView(0, ViewMode::Details)]);
        w.click("b.txt");
        w.tap(Key::P, CTRL_SHIFT);
        assert!(w.tells("Copy path") || w.app.finder.is_some());
        write(&mut w, "zip");
        assert!(w.tells("Compress to: ZIP"));
        wipe(&mut w);
        write(&mut w, "to trash");
        w.tap(Key::Enter, Default::default());
        w.until("it is in the trash", |w| !w.home.join("Documents/b.txt").exists());
        assert!(w.home.join("Documents/a.txt").exists());

        // Escape closes it and leaves the rest
        w.tap(Key::P, CTRL_SHIFT);
        write(&mut w, "no such thing");
        assert!(w.tells("No matching actions"));
        w.tap(Key::Enter, Default::default());
        w.tap(Key::Escape, Default::default());
        assert!(w.app.finder.is_none());
        w.tap(Key::A, CTRL);
        assert_eq!(w.app.panes[0].cur().selected.len(), 1, "the keys are the files' again");
    });
}

/// Each action on the list whose keys it tells is also found under exactly that name (a renamed one would lose its keys unnoticed).
#[test]
fn what_has_keys_tells_them() {
    apart("palette_tests::what_has_keys_tells_them", |d| {
        let mut w = Window::new(d);
        w.file("Documents/a.txt", "1");
        w.until("the list is there", |w| w.says("a.txt"));
        let source = include_str!("palette.rs");
        let table = source.split("fn keys(").nth(1).unwrap().split("_ => \"\"").next().unwrap();
        let named: Vec<&str> = table
            .lines()
            .filter(|l| !l.contains("starts_with"))
            .filter_map(|l| l.split("=>").next())
            .flat_map(|l| l.split('"').skip(1).step_by(2))
            .collect();
        assert!(named.len() > 25, "{named:?}");
        let mut listed = vec![];
        let mut look = |w: &mut Window| {
            let mut all = vec![];
            let mut ran = false;
            let ctx = w.ctx.clone();
            ctx.run_ui(Default::default(), |ui| {
                if !std::mem::replace(&mut ran, true) {
                    w.app.every_action(&mut menu::Menu::list(ui, &mut all), true, &mut vec![]);
                }
            })
            .textures_delta
            .clear();
            listed.extend(all.into_iter().map(|(name, ..)| name));
        };
        look(&mut w);
        w.click("a.txt");
        w.app.st.split = true;
        w.app.st.preview = !w.app.st.preview;
        look(&mut w);
        // (these are for several files, and for the trash)
        for name in named.iter().filter(|n| !["Rename...", "Delete"].contains(n)) {
            assert!(listed.iter().any(|l| l == name), "{name} is on no list: {listed:?}");
        }
    });
}

#[test]
fn a_folder_is_found_and_opened() {
    apart("palette_tests::a_folder_is_found_and_opened", |d| {
        let mut w = Window::new(d);
        w.file("Documents/Trips/Norway/a.txt", "1");
        w.file("Other/Recipes/b.txt", "1");
        w.file(".hidden/Recipes/b.txt", "1");
        let at = |w: &Window, p: &str| w.home.join(p);

        // one that was never opened, with letters left out
        w.tap(Key::K, CTRL);
        write(&mut w, "nrwy");
        w.until("the thread has found it", |w| w.tells("Norway") && w.tells("~/Documents/Trips"));
        w.tap(Key::Enter, Default::default());
        assert!(w.app.finder.is_none() && open(&w) == at(&w, "Documents/Trips/Norway"));
        w.until("it is open", |w| w.tells("a.txt"));

        // the open one is not among them until it is typed
        w.tap(Key::K, CTRL);
        let of = |w: &Window, p: &str| w.words.iter().filter(|(t, _)| t == p).count();
        let before = of(&w, "Norway");
        write(&mut w, "norway");
        assert_eq!(of(&w, "Norway"), before + 1);
        w.tap(Key::Escape, Default::default());

        // in a new tab
        w.tap(Key::K, CTRL);
        write(&mut w, "oth/rec");
        w.until("the thread has found it", |w| w.tells("Recipes"));
        assert!(!w.says("hidden"));
        w.tap(Key::Enter, CTRL);
        assert!(w.app.panes[0].tabs.len() == 2 && open(&w) == at(&w, "Other/Recipes"));
        w.until("it is open", |w| w.tells("b.txt"));

        // those one was in come first, the latest at the top, without the open one; also in a window that is opened later
        let state = w.app.st_path.clone().unwrap();
        let been = |state: &Path| minos_core::visited::load(state);
        assert_eq!(been(&state), ["Other/Recipes", "Documents/Trips/Norway", "Documents"].map(|p| at(&w, p)));
        w.tap(Key::K, CTRL);
        w.tap(Key::Enter, Default::default());
        assert_eq!(open(&w), at(&w, "Documents/Trips/Norway"));

        // an address
        w.tap(Key::K, CTRL);
        write(&mut w, "~/Other");
        assert!(w.says("Enter opens "));
        w.tap(Key::Enter, Default::default());
        assert_eq!(open(&w), at(&w, "Other"));

        // switched off, nothing is written, and Settings forgets what was
        w.until("it is open", |w| w.tells("Recipes"));
        w.act(vec![Action::OpenSettings]);
        assert!(w.tells("Remember visited folders"));
        let tall = std::mem::replace(&mut w.tall, 420.0);
        w.act(vec![]);
        w.act(vec![]);
        let settings = w.ctx.memory(|m| m.area_rect(egui::Id::unique("minos-settings"))).unwrap();
        assert!(settings.top() >= 0.0 && settings.bottom() <= 420.0, "in a small window it scrolls: {settings:?}");
        w.tall = tall;
        std::fs::create_dir_all(at(&w, ".config/yggdrasil")).unwrap();
        std::fs::write(at(&w, ".config/yggdrasil/panel.conf"), "minos_visited = no\n").unwrap();
        minos_core::visited::forget(&state).unwrap();
        w.app.settings_win = None;
        w.act(vec![Action::Go(0, at(&w, "Documents"))]);
        w.until("it is open", |w| w.tells("Trips"));
        assert!(been(&state).is_empty());
    });
}

/// Liki's folders, not drawn ones of another color: the tab and the list show one icon.
#[test]
fn the_folders_in_the_list_look_like_those_in_the_tabs() {
    apart("palette_tests::the_folders_in_the_list_look_like_those_in_the_tabs", |d| {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#123456"/></svg>"##;
        let theme = d.join("home/.local/share/icons/Liki/places/scalable");
        std::fs::create_dir_all(&theme).unwrap();
        std::fs::write(theme.join("folder.svg"), svg).unwrap();
        let mut w = Window::new(d);
        w.file("Trips/a.txt", "1");
        w.tap(Key::K, CTRL);
        w.until("the folder is listed", |w| w.tells("Trips"));
        let out = w.ctx.clone().run_ui(
            egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 800.0))), ..Default::default() },
            |ui| eframe::App::ui(&mut w.app, ui, &mut eframe::Frame::_new_kittest()),
        );
        let mut pictures = vec![];
        fn look(s: &egui::Shape, out: &mut Vec<Rect>) {
            match s {
                egui::Shape::Vec(all) => all.iter().for_each(|s| look(s, out)),
                s if s.texture_id() != egui::TextureId::default() => out.push(s.visual_bounding_rect()),
                _ => {}
            }
        }
        out.shapes.iter().for_each(|s| look(&s.shape, &mut pictures));
        let trips = w.words.iter().find(|(t, _)| t == "Trips").unwrap().1;
        let beside =
            |r: &Rect| (r.center().y - trips.center().y).abs() < 4.0 && r.right() < trips.left() && r.right() > trips.left() - 20.0;
        assert!(pictures.iter().any(beside), "no icon of the theme beside {trips:?}: {pictures:?}");
    });
}
