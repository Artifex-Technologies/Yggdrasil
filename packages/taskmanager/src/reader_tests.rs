//! What a screen reader finds in the Task Manager, and where the keyboard goes in it (YGG-239).

use eframe::egui::accesskit::{Action, Node, Role, SortDirection};
use eframe::egui::{Key, Modifiers};
use yggdrasil_ui::testing::Window;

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

fn open(tab: Tab) -> Window<App> {
    Window::open(App::showing(Arc::new(Shared::new(data(), tab, PerfItem::Cpu)), tab, PerfItem::Cpu), SCREEN)
}

fn chosen(w: &Window<App>) -> Vec<&str> {
    let line = |n: &&Node| n.role() == Role::ListBoxOption && n.is_selected() == Some(true);
    w.nodes().filter(line).filter_map(|n| n.label()).collect()
}

#[test]
fn every_control_on_every_tab_has_a_name() {
    for (tab, _) in TABS {
        let w = open(tab);
        for n in w.nodes() {
            assert_ne!(n.role(), Role::Unknown, "{tab:?}: {n:?}");
            let typed = matches!(n.role(), Role::TextInput | Role::ComboBox);
            if n.role() == Role::ScrollBar || !(typed || n.supports_action(Action::Click)) {
                continue;
            }
            let name = n.label().unwrap_or_default().trim();
            assert!(name.chars().count() > 1, "{tab:?}: a {:?} called {name:?}: {n:?}", n.role());
        }
        let on: Vec<_> = w.nodes().filter(|n| n.role() == Role::Tab && n.is_selected() == Some(true)).filter_map(|n| n.label()).collect();
        let name = TABS.iter().find(|t| t.0 == tab).unwrap().1;
        assert_eq!(on, if tab == Tab::Performance { vec![name, "CPU"] } else { vec![name] });
    }
}

#[test]
fn an_open_drop_down_closes_when_tab_leaves_it() {
    open(Tab::Processes).drop_down_closes("Update speed");
}

#[test]
fn a_program_is_read_out_as_its_line_shows_it() {
    let w = open(Tab::Processes);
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
    let mut w = open(Tab::Processes);
    w.tab_to("Paint (3)");
    assert_eq!(w.app.sel_pid, None);
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), chosen(&w)), ("tool-00".into(), vec!["tool-00"]));
    w.press(Key::End);
    assert_eq!((w.at(), chosen(&w)), ("tool-59".into(), vec!["tool-59"]));
    w.press(Key::PageUp);
    assert_eq!(w.at(), "tool-49");
    w.press(Key::Home);
    assert_eq!((w.at(), chosen(&w)), ("Paint (3)".into(), vec!["Paint (3)"]));
    w.press(Key::Tab);
    assert!(!w.at().starts_with("tool"), "{}", w.at());
}

#[test]
fn a_group_is_opened_out_and_closed_with_the_keyboard() {
    let mut w = open(Tab::Processes);
    w.tab_to("Paint (3)");
    w.press(Key::ArrowRight);
    assert_eq!((w.at(), w.node("Paint (3)").is_expanded()), ("Paint (3)".into(), Some(true)));
    // its first process has the group's number, and is a line of its own all the same
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), chosen(&w)), ("paint (100)".into(), vec!["paint (100)"]));
    w.press(Key::ArrowDown);
    assert_eq!(w.at(), "paint-help (101)");
    w.press(Key::ArrowLeft);
    assert_eq!((w.at(), chosen(&w)), ("Paint (3)".into(), vec!["Paint (3)"]));
    assert_eq!(w.node("Paint (3)").is_expanded(), Some(false));
}

#[test]
fn a_lines_menu_opens_with_the_keyboard_and_gives_it_back() {
    for (with, key) in [(Modifiers::NONE, Key::Menu), (Modifiers::SHIFT, Key::F10)] {
        let mut w = open(Tab::Details);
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
    let mut w = open(Tab::Details);
    w.tab_to("paint (100)");
    w.press(Key::End);
    assert_eq!(w.at(), "tool-59 (259)");
    w.app.shared.data.lock().unwrap().procs.retain(|p| p.pid != 259);
    w.rest();
    w.rest();
    assert_eq!((w.at(), chosen(&w)), ("paint (100)".into(), vec![]));
}

/// The system's service and one of yours with the same name are two lines, and Stop is about the chosen one.
#[test]
fn services_of_the_same_name_are_told_apart() {
    let mut w = open(Tab::Services);
    w.tab_to("box");
    let mut both: Vec<_> = w.nodes().filter(|n| n.label() == Some("box")).filter_map(|n| n.description()).collect();
    both.sort();
    assert_eq!(both, ["Running, Does things, Automatic, System", "Running, Does things, Automatic, Yours"]);
    w.press(Key::ArrowDown);
    assert_eq!(w.app.sel_service, Some((Scope::User, "box.service".into())));
    assert_eq!(chosen(&w), ["box"]);
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), chosen(&w)), ("clock".into(), vec!["clock"]));
}

/// The front page of a wide window: tiles that open their pages, and the pane that ends the chosen program with its helpers.
#[test]
fn a_tile_opens_its_page_and_the_pane_ends_a_program() {
    let mut w = open(Tab::Processes);
    let tile = w.nodes().find(|n| n.role() == Role::Button && n.label() == Some("Memory")).expect("a tile for the memory");
    assert_eq!(tile.description(), Some("100 %, 16.0 GB of 16.0 GB"));
    assert!(w.nodes().all(|n| n.label() != Some("End task")), "nothing is chosen");
    w.tab_to("Paint (3)");
    w.press(Key::Space);
    assert_eq!(w.app.sel_pid, Some(100));
    assert_eq!(w.nodes().filter(|n| n.label() == Some("End task")).count(), 1, "in the pane, not in the foot as well");

    let mut w = open(Tab::Processes);
    w.tab_to("Disk");
    w.press(Key::Enter);
    assert_eq!((w.app.tab, w.app.perf), (Tab::Performance, PerfItem::Disk(0)));
}

/// In a narrow window the pane goes and "End task" stands in the foot; the search is under the strip, and nothing is lost.
#[test]
fn a_narrow_window_has_everything_too() {
    for wide in [760.0, 900.0, 1100.0] {
        let app = App::showing(Arc::new(Shared::new(data(), Tab::Processes, PerfItem::Cpu)), Tab::Processes, PerfItem::Cpu);
        let w = Window::open(app, vec2(wide, 480.0));
        let end = w.nodes().filter(|n| n.label() == Some("End task")).count();
        assert_eq!(end, usize::from(wide < 1000.0), "{wide}");
        for (name, role) in
            [("Search", Role::TextInput), ("Services", Role::Tab), ("Run new task", Role::Button), ("Update speed", Role::ComboBox)]
        {
            let at = w
                .nodes()
                .find(|n| n.label() == Some(name) && n.role() == role)
                .and_then(|n| n.bounds())
                .unwrap_or_else(|| panic!("{wide}: {name}"));
            assert!(at.x0 >= 0.0 && at.x1 <= wide as f64 && at.x1 - at.x0 > 40.0, "{wide}: {name} at {at:?}");
        }
    }
}

/// `--demo` is for pictures: its processes' numbers may be those of real programs, so it does nothing to them.
#[test]
fn a_made_up_system_ends_nothing() {
    let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    let mut app = demo::app(Tab::Processes, PerfItem::Cpu);
    app.apply(Act::Signal { pids: vec![child.id()], sig: libc::SIGKILL, what: "End sleep".into() });
    std::thread::sleep(std::time::Duration::from_millis(100));
    let runs = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(runs, "a real process was ended");
    let names: Vec<_> = gpu_names(&app.shared.data.lock().unwrap().gpu.devices);
    assert_eq!(names, ["dGPU", "iGPU"]);
}

/// Details as a tree: its switch, the arrows in and out of a branch, what a screen reader hears, and the search.
#[test]
fn details_as_a_tree() {
    let mut d = data();
    for p in d.procs.iter_mut().filter(|p| p.pid == 101 || p.pid == 102) {
        p.ppid = p.pid - 1;
    }
    let mut w = Window::open(App::showing(Arc::new(Shared::new(d, Tab::Details, PerfItem::Cpu)), Tab::Details, PerfItem::Cpu), SCREEN);
    let about = |w: &Window<App>, name: &str| (w.node(name).level(), w.node(name).is_expanded());
    let lines = |w: &Window<App>| w.nodes().filter(|n| n.role() == Role::ListBoxOption).count();
    assert_eq!(about(&w, "paint (100)"), (None, None));
    w.tab_to("Tree");
    w.press(Key::Space);
    assert_eq!(about(&w, "paint (100)"), (Some(1), Some(true)));
    assert_eq!(about(&w, "paint-help (101)"), (Some(2), Some(true)));
    assert_eq!(about(&w, "paint-help (102)"), (Some(3), None));

    w.app.sel_pid = Some(100);
    w.rest();
    w.tab_to("paint (100)");
    for (key, at) in [(Key::ArrowRight, 101), (Key::ArrowRight, 102), (Key::ArrowRight, 102), (Key::ArrowLeft, 101)] {
        w.press(key);
        assert_eq!((w.at(), w.app.sel_pid), (format!("paint-help ({at})"), Some(at)), "{key:?}");
    }
    w.press(Key::ArrowLeft);
    assert_eq!((w.at(), about(&w, "paint-help (101)")), ("paint-help (101)".into(), (Some(2), Some(false))));
    w.press(Key::ArrowLeft);
    assert_eq!(w.at(), "paint (100)");

    // closed over the chosen one
    w.app.sel_pid = Some(101);
    w.app.closed = HashSet::from([100]);
    w.rest();
    assert_eq!(chosen(&w), ["paint (100)"]);

    // the search shows what it finds and what that stands under, closed or not; the chosen one stays chosen
    w.app.search = "102".into();
    w.rest();
    assert_eq!((lines(&w), about(&w, "paint-help (102)")), (3, (Some(3), None)));
    w.app.search = "tool-07".into();
    w.rest();
    assert_eq!((lines(&w), w.app.sel_pid), (1, Some(100)));
}

/// A disk's page: its health and temperature where they are known, what is wrong with it in words, and nothing where nothing is known.
#[test]
fn a_disk_says_how_it_is() {
    let page = |health: Option<sensors::Health>, front: bool| {
        let (tab, perf) = (if front { Tab::Processes } else { Tab::Performance }, PerfItem::Disk(0));
        let mut d = data();
        d.health.extend(health.map(|h| ("sda".to_string(), h)));
        Window::open(App::showing(Arc::new(Shared::new(d, tab, perf)), tab, perf), SCREEN)
    };
    let says = |w: &Window<App>, words: &str| w.nodes().any(|n| n.label().or(n.value()).is_some_and(|l| l.contains(words)));
    let w = page(None, false);
    assert!(says(&w, "Capacity") && !says(&w, "Health") && !says(&w, "Temperature"));
    let fine = sensors::Health { temp: Some(40.6), hours: Some(1708), used: Some(4), ..Default::default() };
    let w = page(Some(fine.clone()), false);
    for words in ["Health", "Good", "Temperature", "41 °C", "Powered on for", "71 days", "Rated life used", "4%"] {
        assert!(says(&w, words), "{words}");
    }
    assert!(!says(&w, "problem") && !says(&w, "Bad sectors"));
    assert!(!says(&page(Some(fine.clone()), true), "problem"));
    let bad = sensors::Health { wrong: vec!["It expects to fail soon."], bad_sectors: Some(8), ..fine };
    let w = page(Some(bad.clone()), false);
    assert!(says(&w, "This disk reports a problem. It expects to fail soon. Back up what is on it.") && says(&w, "Bad sectors"));
    assert!(says(&page(Some(bad), true), "This disk reports a problem: see Performance."));
}
