//! Ctrl+Z and Ctrl+Shift+Z in Minos's own window, on files in a made-up home. How the steps are kept: undo.rs.

use super::*;
use std::collections::BTreeMap;

const APART: &str = "MINOS_UNDO_TEST";

/// Runs `test` in a process of its own, with a home, a trash and a session of its own.
/// (`name`: with its module, when that is another one)
pub fn apart(name: &str, test: impl FnOnce(&Path)) {
    if let Some(d) = std::env::var_os(APART) {
        return test(Path::new(&d));
    }
    let name = if name.contains("::") { name.into() } else { format!("undo_tests::{name}") };
    let d = std::env::temp_dir().join(format!("minos-{}-{}", name.replace(':', ""), std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for dir in ["home/Documents", "home/Other", "home/.config/minos", "run", "tmp", "bin"] {
        std::fs::create_dir_all(d.join(dir)).unwrap();
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&name, "--exact", "--nocapture", "--test-threads=1"])
        .env_clear()
        .env(APART, &d)
        .envs([("HOME", "home"), ("XDG_RUNTIME_DIR", "run"), ("TMPDIR", "tmp"), ("PATH", "bin")].map(|(k, v)| (k, d.join(v))))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
}

/// Minos's window, at the home's Documents.
pub struct Window {
    pub home: PathBuf,
    pub app: App,
    pub ctx: egui::Context,
    /// How tall it is.
    pub tall: f32,
    since: Instant,
    /// The words in it and where they are, as it was drawn last.
    words: Vec<(String, Rect)>,
}

impl Window {
    pub fn new(d: &Path) -> Self {
        let home = d.join("home");
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        let mut w = Window { app: App::new(), ctx, tall: 760.0, since: Instant::now(), words: vec![], home };
        w.act(vec![Action::Go(0, w.home.join("Documents"))]);
        w
    }

    pub fn draw(&mut self, modifiers: egui::Modifiers, events: Vec<egui::Event>) {
        fn read(s: &egui::Shape, words: &mut Vec<(String, Rect)>) {
            match s {
                egui::Shape::Text(t) => words.push((t.galley.text().into(), t.visual_bounding_rect())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| read(s, words)),
                _ => {}
            }
        }
        let held = vec![egui::Event::ModifiersChanged(modifiers)];
        let mut now = Some(held.into_iter().chain(events).collect());
        for _ in 0..4 {
            let events = now.take().unwrap_or_else(|| vec![egui::Event::ModifiersChanged(Default::default())]);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, self.tall))),
                time: Some(self.since.elapsed().as_secs_f64()),
                events,
                ..Default::default()
            };
            let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(&mut self.app, ui, &mut eframe::Frame::_new_kittest()));
            out.textures_delta.clear();
            self.words.clear();
            out.shapes.iter().for_each(|s| read(&s.shape, &mut self.words));
        }
    }

    pub fn act(&mut self, actions: Vec<Action>) {
        self.app.apply(&self.ctx, actions);
        self.draw(Default::default(), vec![]);
    }

    pub fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.draw(modifiers, vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
    }

    pub fn undo(&mut self) {
        self.press(egui::Key::Z, egui::Modifiers::COMMAND | egui::Modifiers::CTRL);
    }

    fn redo(&mut self) {
        self.tap(egui::Key::Z, egui::Modifiers::COMMAND | egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
    }

    /// So quick that all keys are up again before the window is drawn.
    pub fn tap(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.draw(modifiers, vec![event(true), event(false), egui::Event::ModifiersChanged(Default::default())]);
    }

    pub fn says(&self, words: &str) -> bool {
        self.words.iter().any(|(w, _)| w.contains(words))
    }

    /// The bottom bar has this message.
    pub fn tells(&self, message: &str) -> bool {
        self.words.iter().any(|(w, _)| w == message)
    }

    /// Where these words are.
    pub fn at(&self, words: &str) -> egui::Pos2 {
        self.words.iter().rfind(|(w, _)| w == words).unwrap_or_else(|| panic!("no {words}: {:?}", self.words)).1.center()
    }

    /// Where these words are highest up: in the path bar, when a drive in the side bar is called the same.
    pub fn highest(&self, words: &str) -> egui::Pos2 {
        let all = self.words.iter().filter(|(w, _)| w == words).map(|(_, r)| r.center());
        all.min_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or_else(|| panic!("no {words}: {:?}", self.words))
    }

    pub fn click(&mut self, words: &str) {
        let at = self.at(words);
        // a click soon after another one would be a double click
        std::thread::sleep(Duration::from_millis(400));
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.draw(Default::default(), vec![egui::Event::PointerMoved(at), button(true), button(false)]);
    }

    pub fn until(&mut self, what: &str, is: impl Fn(&Self) -> bool) {
        let t = Instant::now();
        while !is(self) {
            let words: Vec<&str> = self.words.iter().map(|(w, _)| w.as_str()).collect();
            assert!(
                t.elapsed() < Duration::from_secs(10),
                "not so: {what}. {:#?} {:#?} The window says: {}",
                self.app.journal.steps(),
                self.files(),
                words.join(" | ")
            );
            std::thread::sleep(Duration::from_millis(20));
            self.draw(Default::default(), vec![]);
        }
    }

    /// Everything in Documents and Other, with the words in it.
    pub fn files(&self) -> BTreeMap<String, String> {
        fn look(top: &Path, dir: &Path, all: &mut BTreeMap<String, String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                all.insert(
                    e.path().strip_prefix(top).unwrap().display().to_string(),
                    std::fs::read_to_string(e.path()).unwrap_or_default(),
                );
                if e.path().is_dir() {
                    look(top, &e.path(), all);
                }
            }
        }
        let mut all = BTreeMap::new();
        ["Documents", "Other"].iter().for_each(|dir| look(&self.home, &self.home.join(dir), &mut all));
        all
    }

    pub fn file(&self, at: &str, text: &str) -> PathBuf {
        let p = self.home.join(at);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p
    }

    /// Does something, takes it back, does it again and takes it back once more: each time all files are as they were then, and
    /// the window says `what` it was.
    fn there_and_back(&mut self, what: &str, does: impl FnOnce(&mut Self)) {
        let before = self.files();
        let said = self.app.journal.steps().iter().map(|s| s.id).max();
        does(self);
        self.until(what, |w| w.app.journal.steps().last().is_some_and(|s| s.what == what && Some(s.id) != said));
        let after = self.files();
        assert_ne!(after, before, "{what}: nothing was done");
        for (redo, word, files) in [(false, "Undone", &before), (true, "Done again", &after), (false, "Undone", &before)] {
            if redo {
                self.redo()
            } else {
                self.undo()
            }
            let line = format!("{word}: {what}");
            self.until(&line, |w| w.words.iter().any(|(t, _)| t.starts_with(&line)));
            assert_eq!(&self.files(), files, "{line}");
        }
    }
}

#[test]
fn each_kind_goes_back_and_forth_with_the_keys() {
    apart("each_kind_goes_back_and_forth_with_the_keys", |d| {
        let mut w = Window::new(d);
        let [docs, other] = ["Documents", "Other"].map(|n| w.home.join(n));
        let (a, b) = (w.file("Documents/a.txt", "a"), w.file("Documents/b.txt", "b"));
        w.file("Documents/trip/in.txt", "in");
        w.file("Other/trip/mine.txt", "mine");
        w.undo();
        w.until("there is nothing yet", |w| w.tells("There is nothing to be undone"));

        w.there_and_back("2 items moved to Other", |w| w.act(vec![Action::Move(vec![a.clone(), b.clone()], other.clone())]));
        // into the folder of that name which is there
        w.there_and_back("trip moved to Other", |w| w.act(vec![Action::Move(vec![docs.join("trip")], other.clone())]));
        w.there_and_back("a.txt copied to Other", |w| {
            w.act(vec![Action::Copy(vec![a.clone()]), Action::Go(0, other.clone()), Action::Paste(0)]);
        });
        w.act(vec![Action::Go(0, docs.clone())]);
        w.there_and_back("a.txt renamed to c.txt", |w| {
            w.act(vec![Action::Rename(a.clone())]);
            w.until("its name is open", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
            let all = egui::Modifiers::COMMAND | egui::Modifiers::CTRL;
            w.press(egui::Key::A, all);
            w.draw(Default::default(), vec![egui::Event::Text("c.txt".into())]);
            w.press(egui::Key::Enter, Default::default());
        });
        w.there_and_back("2 items deleted", |w| w.act(vec![Action::Trash(vec![a.clone(), docs.join("trip")])]));
        w.there_and_back("New folder made", |w| {
            w.tap(egui::Key::N, egui::Modifiers::COMMAND | egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
            w.until("its name is open", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
            w.press(egui::Key::Escape, Default::default());
        });

        // out of the trash
        w.act(vec![Action::Trash(vec![b.clone()])]);
        w.until("it is deleted", |w| w.app.journal.steps().last().is_some_and(|s| s.what == "b.txt deleted"));
        let bin = w.home.join(".local/share/Trash/files");
        w.act(vec![Action::Go(0, bin.clone())]);
        // (its record has another second when it is deleted again)
        std::thread::sleep(Duration::from_millis(1100));
        w.there_and_back("b.txt restored from the Trash", |w| w.act(vec![Action::Restore(vec![bin.join("b.txt")])]));
        w.undo();
        w.until("and the step before that", |w| w.tells("Undone: b.txt deleted") && b.exists());
    });
}

#[test]
fn a_taken_place_is_asked_about_and_nothing_is_lost() {
    apart("a_taken_place_is_asked_about_and_nothing_is_lost", |d| {
        let mut w = Window::new(d);
        let other = w.home.join("Other");
        let a = w.file("Documents/a.txt", "a");
        w.act(vec![Action::Move(vec![a.clone()], other.clone())]);
        w.until("it is moved", |w| w.app.journal.steps().len() == 1);
        w.file("Documents/a.txt", "another one");
        let both = w.files();
        w.undo();
        w.until("it asks", |w| w.says("File already exists"));
        w.click("Skip");
        w.until("nothing came of it", |w| w.tells("Not undone: a.txt moved to Other; 1 item skipped"));
        assert_eq!(w.files(), both);
        w.undo();
        w.until("it asks again", |w| w.says("File already exists"));
        w.click("Keep both");
        w.until("both are there", |w| w.tells("Undone: a.txt moved to Other"));
        assert_eq!(w.files()["Documents/a (2).txt"], "a");
        assert_eq!(w.files()["Documents/a.txt"], "another one");

        // out of the trash, with its place taken
        let b = w.file("Documents/b.txt", "b");
        w.act(vec![Action::Trash(vec![b.clone()])]);
        w.until("it is deleted", |w| w.app.journal.steps().last().is_some_and(|s| s.what == "b.txt deleted"));
        w.file("Documents/b.txt", "another b");
        w.undo();
        w.until("it asks", |w| w.says("File already exists"));
        w.click("Keep both");
        w.until("it is back", |w| w.tells("Undone: b.txt deleted"));
        assert_eq!((w.files()["Documents/b.txt"].as_str(), w.files()["Documents/b (2).txt"].as_str()), ("another b", "b"));
        let trash = w.home.join(".local/share/Trash");
        assert_eq!(std::fs::read_dir(trash.join("info")).unwrap().count(), 0, "its record is gone with it");
        w.redo();
        w.until("it is in the trash again", |w| w.tells("Done again: b.txt deleted"));
        assert_eq!(w.files()["Documents/b.txt"], "another b", "not the other one");
        assert!(!w.files().contains_key("Documents/b (2).txt"));

        // what is not there any more is off the list
        std::fs::remove_dir_all(&trash).unwrap();
        w.undo();
        w.until("it says so", |w| w.tells("Not undone: b.txt deleted; b (2).txt is not in the trash any more"));
        assert!(!w.app.journal.steps().iter().any(|s| s.what == "b.txt deleted"));
    });
}

#[test]
fn another_window_takes_it_back_and_the_list_shows_what_was_done() {
    apart("another_window_takes_it_back_and_the_list_shows_what_was_done", |d| {
        let mut one = Window::new(d);
        let mut two = Window::new(d);
        let (a, b) = (one.file("Documents/a.txt", "a"), one.file("Documents/b.txt", "b"));
        let other = one.home.join("Other");
        two.act(vec![Action::RecentChanges]);
        two.until("the list is empty", |w| w.says("Nothing was moved, renamed, copied or deleted since you signed in."));
        one.act(vec![Action::Move(vec![a.clone()], other.clone())]);
        one.until("it is moved", |w| w.app.journal.steps().len() == 1);
        two.until("the other window has it", |w| w.says("a.txt moved to Other") && w.says("Undo"));
        two.click("Undo");
        two.until("it is back", |w| w.tells("Undone: a.txt moved to Other") && w.says("Redo"));
        assert!(a.exists() && one.app.journal.steps()[0].undone);

        // for good: the list says that it stays so, and before that the question does
        let bin = one.home.join(".local/share/Trash/files");
        one.act(vec![Action::Trash(vec![b.clone()])]);
        one.until("it is deleted", |w| w.app.journal.steps().last().is_some_and(|s| s.what == "b.txt deleted"));
        one.act(vec![Action::Go(0, bin.clone())]);
        one.act(vec![Action::DeleteForGood(vec![bin.join("b.txt")])]);
        one.until("it asks", |w| w.says("for good?"));
        one.click("Delete for good");
        two.until("it cannot be taken back", |w| w.says("1 item deleted for good") && w.says("cannot be undone"));
        assert!(!two.tells("a.txt moved to Other"), "that cannot be done again any more");
        one.undo();
        one.until("nor with the keys", |w| w.tells("1 item deleted for good: it cannot be undone, it was deleted for good"));
        two.until("forgotten", |w| !w.says("1 item deleted for good") && w.says("b.txt deleted"));
        two.click("Forget");
        two.until("the list is empty again", |w| w.says("Nothing was moved, renamed"));
    });
}

/// Ctrl+Z in a text field is the field's own.
#[test]
fn while_a_name_is_typed_the_keys_are_the_fields() {
    apart("while_a_name_is_typed_the_keys_are_the_fields", |d| {
        let mut w = Window::new(d);
        let (a, b) = (w.file("Documents/a.txt", "a"), w.file("Documents/b.txt", "b"));
        w.act(vec![Action::Move(vec![a.clone()], w.home.join("Other"))]);
        w.until("it is moved", |w| w.app.journal.steps().len() == 1);
        w.act(vec![Action::Rename(b)]);
        w.until("its name is open", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
        w.undo();
        std::thread::sleep(Duration::from_millis(300));
        w.draw(Default::default(), vec![]);
        assert!(!a.exists() && !w.app.journal.steps()[0].undone, "the file went back while a name was typed");
    });
}

/// YGG-729: a note with another name keeps its drawing, whatever the container says of itself, and a copy beside it gets one of its own.
/// Its pictures stay, since its text names their folder.
#[test]
fn a_renamed_or_copied_note_has_its_drawing_and_so_it_goes_back() {
    apart("a_renamed_or_copied_note_has_its_drawing_and_so_it_goes_back", |d| {
        let mut w = Window::new(d);
        let docs = w.home.join("Documents");
        let trip = w.file("Documents/Trip.md", "![](Trip.assets/map.png)");
        w.file("Documents/Trip.mtzy", "ink");
        w.file("Documents/Trip.assets/map.png", "map");
        let names =
            |w: &Window| w.files().into_keys().filter(|n| n.starts_with("Documents/")).map(|n| n[10..].to_string()).collect::<Vec<_>>();
        let rename = |w: &mut Window, from: &Path, to: &str| {
            w.act(vec![Action::Rename(from.to_path_buf())]);
            w.until("its name is open", |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
            w.press(egui::Key::A, egui::Modifiers::COMMAND | egui::Modifiers::CTRL);
            w.draw(Default::default(), vec![egui::Event::Text(to.into())]);
            w.press(egui::Key::Enter, Default::default());
        };
        w.there_and_back("Trip.md renamed to Japan.md", |w| {
            rename(w, &trip, "Japan.md");
            w.until("it is renamed", |w| w.tells("Renamed to Japan.md"));
            assert_eq!(names(w), ["Japan.md", "Japan.md.mtzy", "Trip.assets", "Trip.assets/map.png"]);
        });
        w.there_and_back("2 items copied to Documents", |w| {
            w.act(vec![Action::Copy(vec![trip.clone()]), Action::Paste(0)]);
            let all = ["Trip (2).md", "Trip (2).md.mtzy", "Trip.assets", "Trip.assets/map.png", "Trip.md", "Trip.mtzy"];
            w.until("it is copied", |w| names(w) == all);
        });
        // drawn on since it was renamed, and then its old name again
        std::fs::remove_file(docs.join("Trip.mtzy")).unwrap();
        rename(&mut w, &trip, "Japan.md");
        w.until("it is renamed", |w| w.tells("Renamed to Japan.md"));
        w.file("Documents/Japan.mtzy", "new ink");
        w.undo();
        w.until("it is back", |w| w.tells("Undone: Trip.md renamed to Japan.md"));
        assert_eq!(names(&w), ["Trip.assets", "Trip.assets/map.png", "Trip.md", "Trip.md.mtzy"]);
    });
}

#[test]
fn several_are_renamed_by_one_rule_and_back() {
    apart("several_are_renamed_by_one_rule_and_back", |d| {
        let mut w = Window::new(d);
        let docs = w.home.join("Documents");
        for n in ["IMG_1.JPG", "IMG_2.JPG", "IMG_3.JPG", "notes.txt"] {
            w.file(&format!("Documents/{n}"), n);
        }
        let all = egui::Modifiers::COMMAND | egui::Modifiers::CTRL;
        w.act(vec![Action::Go(0, docs.clone())]);
        w.press(egui::Key::A, all);
        let tags = |file: &str| minos_core::tagged::Reader::default().tags(&docs.join(file)).join(",");
        w.act(vec![Action::Tag(vec![docs.join("IMG_1.JPG")], "red".into(), true)]);
        w.until("it has the tag", |_| tags("IMG_1.JPG") == "Red");
        let typed = |w: &mut Window, text: &str| w.draw(Default::default(), vec![egui::Event::Text(text.into())]);

        // the keyboard is in Find at once, and a name that is there already keeps the button shut
        w.press(egui::Key::F2, Default::default());
        w.until("it is open", |w| w.says("Rename 4 items") && w.says("All names stay as they are"));
        typed(&mut w, "img_1");
        w.press(egui::Key::Tab, Default::default());
        typed(&mut w, "IMG_2");
        w.until("two would have it", |w| w.says("2 names cannot be used") && w.says("more than one would have this name"));
        w.click("Rename");
        assert!(w.app.renames.is_some() && w.files().contains_key("Documents/IMG_1.JPG"));
        // Delete is for the text, and with nothing chosen for nothing
        w.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id)
            }
        });
        w.press(egui::Key::Delete, Default::default());
        w.press(egui::Key::Escape, Default::default());
        assert!(w.app.renames.is_none() && w.files().len() == 4 && w.app.journal.steps().is_empty(), "nothing was done");

        w.there_and_back("4 items renamed", |w| {
            w.press(egui::Key::F2, Default::default());
            w.until("it is open", |w| w.says("All names stay as they are"));
            typed(w, "img_");
            w.press(egui::Key::Tab, Default::default());
            typed(w, "Crete ");
            w.click("Add number");
            w.until("it is shown", |w| w.says("Crete 1 1.JPG") && w.says("notes 4.txt"));
            w.click("Rename");
            w.until("they are renamed", |w| w.app.journal.steps().last().is_some_and(|s| s.what == "4 items renamed"));
            assert_eq!(w.files()["Documents/Crete 3 3.JPG"], "IMG_3.JPG");
            assert_eq!(tags("Crete 1 1.JPG"), "Red", "the tag went with it");
            assert_eq!(w.app.selected_in_focus().len(), 4, "they are still chosen");
        });
        assert_eq!(tags("IMG_1.JPG"), "Red");

        // one name was taken meanwhile: the others go back
        w.redo();
        w.until("again", |w| w.tells("Done again: 4 items renamed"));
        w.file("Documents/notes.txt", "another");
        w.undo();
        w.until("all but one", |w| w.tells("Undone: 4 items renamed; something else is called notes.txt by now"));
        assert_eq!((w.files()["Documents/notes.txt"].as_str(), w.files()["Documents/notes 4.txt"].as_str()), ("another", "notes.txt"));
        assert_eq!(w.files().len(), 5);
    });
}
