//! Files held over folders in Minos's own window, on files in a made-up home.

use super::undo_tests::{apart, Window};
use super::*;

impl Window {
    pub fn moves(&mut self, at: egui::Pos2) {
        self.draw(Default::default(), vec![egui::Event::PointerMoved(at)]);
    }

    /// The same with a finger, as egui-winit tells it: there is no pointer once the finger is up.
    fn finger(&mut self, pos: egui::Pos2, phase: egui::TouchPhase) {
        let button =
            |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut events = vec![egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: None }];
        events.extend(match phase {
            egui::TouchPhase::Start => vec![egui::Event::PointerMoved(pos), button(true)],
            egui::TouchPhase::Move => vec![egui::Event::PointerMoved(pos)],
            _ => vec![button(false), egui::Event::PointerGone],
        });
        self.draw(Default::default(), events);
    }

    fn button(&mut self, pos: egui::Pos2, pressed: bool) {
        self.draw(
            Default::default(),
            vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }],
        );
    }

    /// Takes this file, by its name in the list, into the hand.
    pub fn take(&mut self, name: &str) {
        let at = self.at(name);
        self.moves(at);
        self.button(at, true);
        self.moves(at + vec2(4.0, 9.0));
        self.moves(at + vec2(8.0, 18.0));
        assert!(egui::DragAndDrop::has_payload_of_type::<DragPaths>(&self.ctx), "{name} is not in the hand");
    }

    /// Holds it over these words until the folder `opens`, and says how long that took.
    fn hold(&mut self, words: &str, opens: &Path) -> Duration {
        self.hold_at(self.at(words), opens)
    }

    fn hold_at(&mut self, at: egui::Pos2, opens: &Path) -> Duration {
        self.moves(at + vec2(0.0, 1.0));
        let t = Instant::now();
        self.until(&format!("{} opens", opens.display()), |w| w.dir() == opens);
        t.elapsed()
    }

    fn dir(&self) -> PathBuf {
        let p = &self.app.panes[self.app.focus];
        p.tabs[p.active].dir()
    }

    pub fn drop_at(&mut self, at: egui::Pos2) {
        self.moves(at);
        self.button(at, false);
    }
}

/// Below every row of the list.
const BELOW: egui::Pos2 = pos2(600.0, 600.0);

fn start(d: &Path) -> (Window, PathBuf) {
    let mut w = Window::new(d);
    let docs = w.home.join("Documents");
    w.file("Documents/a.txt", "a");
    w.file("Documents/trip/deep/in.txt", "in");
    w.act(vec![Action::Go(0, w.home.join("Other")), Action::Go(0, docs.clone())]);
    w.until("the list is there", |w| w.says("a.txt") && w.says("trip"));
    (w, docs)
}

#[test]
fn folders_open_as_deep_as_wanted_and_take_the_file() {
    apart("spring_tests::folders_open_as_deep_as_wanted_and_take_the_file", |d| {
        let (mut w, docs) = start(d);
        w.take("a.txt");
        assert!(w.hold("trip", &docs.join("trip")) > Duration::from_millis(700), "not at once");
        w.until("what is in it", |w| w.says("deep"));
        // the pointer rests where it was, over the folder in there: that one waits until it moves
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1100) {
            w.draw(Default::default(), vec![]);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(w.dir(), docs.join("trip"));
        w.moves(BELOW);
        w.hold("deep", &docs.join("trip/deep"));
        w.drop_at(BELOW);
        w.until("it is there", |w| w.files().contains_key("Documents/trip/deep/a.txt"));
        assert_eq!(w.dir(), docs.join("trip/deep"), "it stays where the file is");
        w.undo();
        w.until("and back", |w| w.files().contains_key("Documents/a.txt"));
    });
}

#[test]
fn a_finger_does_the_same() {
    apart("spring_tests::a_finger_does_the_same", |d| {
        let (mut w, docs) = start(d);
        let at = w.at("a.txt");
        w.finger(at, egui::TouchPhase::Start);
        for y in [9.0, 18.0] {
            w.finger(at + vec2(4.0, y), egui::TouchPhase::Move);
        }
        assert!(egui::DragAndDrop::has_payload_of_type::<DragPaths>(&w.ctx), "it is not in the hand");
        let trip = w.at("trip");
        w.finger(trip, egui::TouchPhase::Move);
        w.until("it opens", |w| w.dir() == docs.join("trip"));
        w.finger(BELOW, egui::TouchPhase::Move);
        w.finger(BELOW, egui::TouchPhase::End);
        w.until("it is there", |w| w.files().contains_key("Documents/trip/a.txt"));
    });
}

/// Files that another program drags over the window: what they are is not known, and when they leave it is as before.
#[test]
fn from_another_window() {
    apart("spring_tests::from_another_window", |d| {
        let (mut w, docs) = start(d);
        let at = w.at("trip");
        w.app.ext_hover = Some((at.x, at.y));
        w.until("it opens", |w| w.dir() == docs.join("trip"));
        w.app.ext_hover = None;
        w.until("the first one is back", |w| w.dir() == docs && w.says("a.txt"));
    });
}

#[test]
fn escape_and_letting_go_elsewhere_bring_the_first_folder_back() {
    apart("spring_tests::escape_and_letting_go_elsewhere_bring_the_first_folder_back", |d| {
        let (mut w, docs) = start(d);
        let files = w.files();
        let top = docs.parent().unwrap().to_path_buf();
        for escape in [true, false] {
            w.take("a.txt");
            // a part of the path bar, then two folders down
            let part = top.file_name().unwrap().to_str().unwrap().to_string();
            w.hold_at(w.highest(&part), &top);
            w.until("what is in it", |w| w.says("Other"));
            w.hold("Other", &top.join("Other"));
            if escape {
                w.press(egui::Key::Escape, Default::default());
            } else {
                // the bottom bar takes nothing
                w.drop_at(pos2(600.0, 755.0));
            }
            w.until("the first one is back", |w| w.dir() == docs && w.says("a.txt"));
            let t = &w.app.panes[0].tabs[0];
            assert!(t.selected.contains(&docs.join("a.txt")), "still chosen");
            assert!(t.tab.history.can_back() && !t.tab.history.can_forward(), "its history is the old one");
            w.button(BELOW, false);
            assert_eq!(w.files(), files);
        }
    });
}

#[test]
fn a_tab_held_and_the_list_of_a_search() {
    apart("spring_tests::a_tab_held_and_the_list_of_a_search", |d| {
        let (mut w, docs) = start(d);
        let other = w.home.join("Other");
        w.act(vec![Action::OpenTab(0, other.clone()), Action::SelectTab(0, 0)]);
        w.until("the list is there", |w| w.says("a.txt"));
        w.take("a.txt");
        w.hold("Other", &other);
        // on the empty space of a folder that is empty
        w.drop_at(BELOW);
        w.until("it is there", |w| w.files().contains_key("Other/a.txt"));

        // what a search found is let go on the list: it stays in its folder
        w.act(vec![Action::SelectTab(0, 0)]);
        let found = docs.join("trip/deep/in.txt");
        let e = listing::read_dir(&docs.join("trip/deep")).unwrap();
        w.app.panes[0].tabs[0].results = Some(e);
        w.draw(Default::default(), vec![]);
        w.take("in.txt");
        w.drop_at(BELOW);
        w.draw(Default::default(), vec![]);
        assert!(found.exists() && w.app.journal.steps().len() == 1);

        // a folder does not open under itself
        w.app.panes[0].tabs[0].results = None;
        w.draw(Default::default(), vec![]);
        w.take("trip");
        let t = Instant::now();
        let at = w.at("trip");
        while t.elapsed() < Duration::from_millis(1100) {
            w.moves(at);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(w.dir(), docs);
        w.press(egui::Key::Escape, Default::default());
    });
}
