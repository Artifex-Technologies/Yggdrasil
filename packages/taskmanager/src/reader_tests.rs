//! What a screen reader finds in the Task Manager, and where the keyboard goes in it (YGG-239).

use eframe::egui::accesskit::{Action, Node, Role, SortDirection};
use eframe::egui::{Event, Key, Modifiers};

use super::*;
use services::Scope;

const SCREEN: egui::Vec2 = vec2(1300.0, 700.0);

/// Made-up programs: an app of three processes and 60 in the background, with services, startup entries and a disk.
fn data() -> Data {
    let uid = unsafe { libc::getuid() };
    let proc = |pid: u32, name: &str| Proc {
        pid,
        name: name.into(),
        cmd: format!("/usr/bin/{name}"),
        uid,
        user: "me".into(),
        state: 'S',
        threads: 2,
        cpu: 1.5,
        mem: 50 << 20,
        ..Default::default()
    };
    let group = |kind, root: u32, name: &str, pids: &[u32]| Group {
        kind: Some(kind),
        name: name.into(),
        root,
        pids: pids.into(),
        uid,
        cpu: 4.5,
        mem: 150 << 20,
        ..Default::default()
    };
    let mut d = Data {
        procs: vec![proc(100, "paint"), proc(101, "paint-help"), proc(102, "paint-help")],
        groups: vec![group(Kind::App, 100, "Paint", &[100, 101, 102])],
        ..Default::default()
    };
    for i in 0..60 {
        let name = format!("tool-{i:02}");
        d.procs.push(proc(200 + i, &name));
        d.groups.push(group(Kind::Background, 200 + i, &name, &[200 + i]));
    }
    let service = |name: &str, scope| services::Service {
        name: name.into(),
        description: "Does things".into(),
        active: "active".into(),
        sub: "running".into(),
        file_state: "enabled".into(),
        scope: Some(scope),
    };
    d.services = vec![service("box.service", Scope::System), service("box.service", Scope::User), service("clock.service", Scope::User)];
    let item = |id: &str, enabled| startup::Item { id: id.into(), name: format!("Starts {id}"), enabled, ..Default::default() };
    d.startup = vec![item("a", true), item("b", false)];
    (d.services_at, d.startup_at, d.sessions_at) = (Some(Instant::now()), Some(Instant::now()), Some(Instant::now()));
    d.sys.disks = vec![sys::Disk { name: "sda".into(), ..Default::default() }];
    d.sys.mem.total = 16 << 30;
    d
}

struct Window {
    ctx: egui::Context,
    app: App,
    nodes: Vec<Node>,
}

impl Window {
    fn open(tab: Tab) -> Window {
        let app = App::showing(Arc::new(Shared::new(data(), tab, PerfItem::Cpu)), tab, PerfItem::Cpu);
        let mut w = Window { ctx: Default::default(), app, nodes: vec![] };
        w.ctx.enable_accesskit();
        w.frames(&[vec![], vec![], vec![]]);
        w
    }

    fn frames(&mut self, frames: &[Vec<Event>]) {
        for events in frames {
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, SCREEN));
            let input = egui::RawInput { screen_rect, events: events.clone(), focused: true, ..Default::default() };
            let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(&mut self.app, ui, &mut eframe::Frame::_new_kittest()));
            out.textures_delta.clear();
            let update = out.platform_output.accesskit_update.unwrap();
            self.nodes = update.nodes.into_iter().map(|(_, n)| n).collect();
        }
    }

    fn press(&mut self, key: Key) {
        self.press_with(Modifiers::NONE, key);
    }

    fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        let down = vec![Event::ModifiersChanged(modifiers), event(true), event(false), Event::ModifiersChanged(Modifiers::NONE)];
        self.frames(&[down, vec![], vec![], vec![]]);
    }

    /// What has the keyboard, by the name a reader says.
    fn at(&self) -> String {
        let Some(on) = self.ctx.memory(|m| m.focused()).and_then(|id| self.ctx.read_response(id)) else { return "nothing".into() };
        let there = |n: &&Node| {
            n.bounds()
                .is_some_and(|b| pos2(b.x0 as f32, b.y0 as f32).distance(on.rect.min) < 1.5 && (b.y1 as f32 - on.rect.max.y).abs() < 1.5)
        };
        self.nodes
            .iter()
            .filter(there)
            .find_map(|n| n.label())
            .map(String::from)
            .unwrap_or_else(|| format!("something without a name at {:?}", on.rect))
    }

    fn tab_to(&mut self, name: &str) {
        let mut seen = vec![];
        for _ in 0..60 {
            self.press(Key::Tab);
            seen.push(self.at());
            if self.at() == name {
                return;
            }
        }
        panic!("Tab never comes to {name}: {seen:?}");
    }

    fn node(&self, name: &str) -> &Node {
        let names: Vec<_> = self.nodes.iter().filter_map(|n| n.label()).collect();
        self.nodes.iter().find(|n| n.label() == Some(name)).unwrap_or_else(|| panic!("no {name:?} in {names:?}"))
    }

    fn chosen(&self) -> Vec<&str> {
        let line = |n: &&Node| n.role() == Role::ListBoxOption && n.is_selected() == Some(true);
        self.nodes.iter().filter(line).filter_map(|n| n.label()).collect()
    }
}

#[test]
fn every_control_on_every_tab_has_a_name() {
    for (tab, _) in TABS {
        let w = Window::open(tab);
        for n in &w.nodes {
            assert_ne!(n.role(), Role::Unknown, "{tab:?}: {n:?}");
            let typed = matches!(n.role(), Role::TextInput | Role::ComboBox);
            if n.role() == Role::ScrollBar || !(typed || n.supports_action(Action::Click)) {
                continue;
            }
            let name = n.label().unwrap_or_default().trim();
            assert!(name.chars().count() > 1, "{tab:?}: a {:?} called {name:?}: {n:?}", n.role());
        }
        let on: Vec<_> =
            w.nodes.iter().filter(|n| n.role() == Role::Tab && n.is_selected() == Some(true)).filter_map(|n| n.label()).collect();
        let name = TABS.iter().find(|t| t.0 == tab).unwrap().1;
        assert_eq!(on, if tab == Tab::Performance { vec![name, "CPU"] } else { vec![name] });
    }
}

#[test]
fn a_program_is_read_out_as_its_line_shows_it() {
    let w = Window::open(Tab::Processes);
    let paint = w.node("Paint (3)");
    assert_eq!((paint.role(), paint.is_selected(), paint.is_expanded()), (Role::ListBoxOption, Some(false), Some(false)));
    assert_eq!(paint.description(), Some("CPU 4.5%, memory 150.0 MB, disk 0.0 MB/s"));
    assert_eq!(w.node("tool-00").is_expanded(), None);
    assert_eq!(w.node("Name").sort_direction(), Some(SortDirection::Ascending));
    assert_eq!(w.node("CPU").sort_direction(), None);
}

/// The table is one stop for Tab; in it the arrows choose, a heading is passed over and lines out of sight come into it.
#[test]
fn a_table_is_gone_through_with_the_keyboard() {
    let mut w = Window::open(Tab::Processes);
    w.tab_to("Paint (3)");
    assert_eq!(w.app.sel_pid, None);
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), w.chosen()), ("tool-00".into(), vec!["tool-00"]));
    w.press(Key::End);
    assert_eq!((w.at(), w.chosen()), ("tool-59".into(), vec!["tool-59"]));
    w.press(Key::PageUp);
    assert_eq!(w.at(), "tool-49");
    w.press(Key::Home);
    assert_eq!((w.at(), w.chosen()), ("Paint (3)".into(), vec!["Paint (3)"]));
    w.press(Key::Tab);
    assert!(!w.at().starts_with("tool"), "{}", w.at());
}

#[test]
fn a_group_is_opened_out_and_closed_with_the_keyboard() {
    let mut w = Window::open(Tab::Processes);
    w.tab_to("Paint (3)");
    w.press(Key::ArrowRight);
    assert_eq!((w.at(), w.node("Paint (3)").is_expanded()), ("Paint (3)".into(), Some(true)));
    // its first process has the group's number, and is a line of its own all the same
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), w.chosen()), ("paint (100)".into(), vec!["paint (100)"]));
    w.press(Key::ArrowDown);
    assert_eq!(w.at(), "paint-help (101)");
    w.press(Key::ArrowLeft);
    assert_eq!((w.at(), w.chosen()), ("Paint (3)".into(), vec!["Paint (3)"]));
    assert_eq!(w.node("Paint (3)").is_expanded(), Some(false));
}

#[test]
fn a_lines_menu_opens_with_the_keyboard_and_gives_it_back() {
    for (with, key) in [(Modifiers::NONE, Key::Menu), (Modifiers::SHIFT, Key::F10)] {
        let mut w = Window::open(Tab::Details);
        w.tab_to("paint (100)");
        w.press_with(with, key);
        assert_eq!((w.at(), w.app.sel_pid), ("End task".into(), Some(100)));
        w.press(Key::ArrowDown);
        assert_eq!((w.at(), w.app.sel_pid), ("End process tree".into(), Some(100)));
        w.press(Key::Escape);
        assert_eq!(w.at(), "paint (100)");
    }
}

/// The chosen process ends: the keyboard stays in the table, with nothing chosen.
#[test]
fn the_keyboard_stays_in_the_table_when_a_program_ends() {
    let mut w = Window::open(Tab::Details);
    w.tab_to("paint (100)");
    w.press(Key::End);
    assert_eq!(w.at(), "tool-59 (259)");
    w.app.shared.data.lock().unwrap().procs.retain(|p| p.pid != 259);
    w.frames(&[vec![], vec![], vec![], vec![]]);
    assert_eq!((w.at(), w.chosen()), ("paint (100)".into(), vec![]));
}

/// The system's service and one of yours with the same name are two lines, and Stop is about the chosen one.
#[test]
fn services_of_the_same_name_are_told_apart() {
    let mut w = Window::open(Tab::Services);
    w.tab_to("box");
    let mut both: Vec<_> = w.nodes.iter().filter(|n| n.label() == Some("box")).filter_map(|n| n.description()).collect();
    both.sort();
    assert_eq!(both, ["Running, Does things, Automatic, System", "Running, Does things, Automatic, Yours"]);
    w.press(Key::ArrowDown);
    assert_eq!(w.app.sel_service, Some((Scope::User, "box.service".into())));
    assert_eq!(w.chosen(), ["box"]);
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), w.chosen()), ("clock".into(), vec!["clock"]));
}
