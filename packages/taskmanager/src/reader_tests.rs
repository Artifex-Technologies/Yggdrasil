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
    let link = |inode, pid, state, own: &str, far: &str| connections::Link {
        inode,
        uid: if pid == 0 { uid + 1 } else { uid },
        pid: (pid != 0).then_some(pid),
        tcp: true,
        state,
        own: own.parse().unwrap(),
        far: far.parse().unwrap(),
        bytes: Some((3_000_000, 2_000)),
    };
    use connections::State::{Connected, Waiting};
    d.links = Some(vec![
        link(1, 101, Connected, "192.0.2.7:50000", "203.0.113.9:443"),
        link(2, 230, Connected, "192.0.2.7:50001", "198.51.100.4:22"),
        link(3, 230, Waiting, "0.0.0.0:8080", "0.0.0.0:0"),
        link(4, 0, Waiting, "127.0.0.1:631", "0.0.0.0:0"),
    ]);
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
        let on: std::collections::HashSet<_> =
            w.nodes().filter(|n| n.role() == Role::Tab && n.is_selected() == Some(true)).filter_map(|n| n.label()).collect();
        let name = TABS.iter().find(|t| t.0 == tab).unwrap().1;
        let within = match tab {
            Tab::Performance => Some("CPU"),
            Tab::History => Some("Since apps started"),
            _ => None,
        };
        assert_eq!(on, [name].into_iter().chain(within).collect());
    }
}

#[test]
fn an_open_drop_down_closes_when_tab_leaves_it() {
    open(Tab::Processes).drop_down_closes("Update speed");
}

#[test]
fn a_program_is_read_out_as_its_line_shows_it() {
    let w = open(Tab::Processes);
    let apps = w.nodes().find(|n| n.value() == Some("Apps (1)")).expect("the section");
    assert_eq!(apps.description(), Some("CPU 4.5%, memory 150.0 MB, disk 0.0 MB/s"));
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

/// The chosen process ends: the keyboard stays at its place in the table, with nothing chosen (another Delete ends nobody).
#[test]
fn the_keyboard_stays_in_the_table_when_a_program_ends() {
    let mut w = open(Tab::Details);
    w.tab_to("paint (100)");
    w.press(Key::End);
    assert_eq!(w.at(), "tool-59 (259)");
    w.app.shared.data.lock().unwrap().procs.retain(|p| p.pid != 259);
    w.rest();
    w.rest();
    assert_eq!((w.at(), chosen(&w)), ("tool-58 (258)".into(), vec![]));
    w.press(Key::Delete);
    assert!(w.app.confirm.is_none());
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
    assert_eq!(tile.description(), Some("100%, 16.0 GB of 16.0 GB"));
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
    for wide in [600.0, 760.0, 900.0, 1100.0] {
        let app = App::showing(Arc::new(Shared::new(data(), Tab::Processes, PerfItem::Cpu)), Tab::Processes, PerfItem::Cpu);
        let w = Window::open(app, vec2(wide, 480.0));
        let end = w.nodes().filter(|n| n.label() == Some("End task")).count();
        assert_eq!(end, usize::from(wide < 1000.0), "{wide}");
        for (name, role) in
            [("Search", Role::TextInput), ("Processes", Role::Tab), ("Run new task", Role::Button), ("Update speed", Role::ComboBox)]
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

fn narrow() -> Window<App> {
    let app = App::showing(Arc::new(Shared::new(data(), Tab::Processes, PerfItem::Cpu)), Tab::Processes, PerfItem::Cpu);
    Window::open(app, vec2(600.0, 520.0))
}

/// Where a control is; None where there is none.
fn spot(w: &Window<App>, name: &str, role: Role) -> Option<egui::Rect> {
    let b = w.nodes().find(|n| n.label() == Some(name) && n.role() == role)?.bounds()?;
    Some(egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

/// Tiles that do not fit stand in one row that goes sideways: by the wheel, by a drag and with the keyboard.
#[test]
fn the_tiles_of_a_narrow_window_go_sideways() {
    // (the made-up system has two graphics chips: six tiles)
    let many = || Window::open(demo::app(Tab::Processes, PerfItem::Cpu), vec2(600.0, 520.0));
    let left = |w: &Window<App>| spot(w, "Memory", Role::Button).map(|r| r.left());
    let mut w = many();
    let (first, at) = (left(&w).unwrap(), spot(&w, "Memory", Role::Button).unwrap().center());
    let went = |w: &Window<App>| left(w).is_none_or(|x| x < first - 40.0);
    w.frame(vec![egui::Event::PointerMoved(at)]);
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    };
    w.frame(vec![wheel]);
    (0..5).for_each(|_| w.rest());
    assert!(went(&w), "the wheel: {first} {:?}", left(&w));

    let mut w = many();
    w.frame(vec![egui::Event::PointerMoved(at)]);
    w.frame(vec![button(at, true)]);
    for i in 1..=6 {
        w.frame(vec![egui::Event::PointerMoved(at - vec2(20.0 * i as f32, 0.0))]);
    }
    w.frame(vec![button(at - vec2(120.0, 0.0), false)]);
    w.rest();
    assert!(went(&w), "a drag: {first} {:?}", left(&w));
    assert_eq!(w.app.tab, Tab::Processes, "a drag is no click");

    let mut w = many();
    let last = spot(&w, "GPU", Role::Button);
    assert!(last.is_none_or(|r| r.right() > 600.0), "all of them fit: {last:?}");
    w.tab_to("GPU");
    (0..10).for_each(|_| w.rest());
    let r = spot(&w, "GPU", Role::Button).expect("in sight");
    assert!(r.left() >= 0.0 && r.right() <= 600.0, "{r:?}");
}

/// In a narrow window a click on a program brings its pane over the list; Escape and its button put it away.
#[test]
fn the_pane_comes_over_the_list_of_a_narrow_window() {
    let mut w = narrow();
    let shown = |w: &Window<App>| w.nodes().any(|n| n.label() == Some("Suspend"));
    let ends = |w: &Window<App>| w.nodes().filter(|n| n.label() == Some("End task")).count();
    let line = spot(&w, "Paint (3)", Role::ListBoxOption).unwrap();
    assert!(line.width() > 500.0, "the list has the whole width: {line:?}");
    click_at(&mut w, egui::pos2(line.left() + 80.0, line.center().y));
    // (it has slid in, and the time for a double click is over)
    (0..8).for_each(|_| w.rest());
    assert_eq!((w.app.sel_pid, shown(&w), ends(&w)), (Some(100), true, 1));
    assert_eq!(spot(&w, "Paint (3)", Role::ListBoxOption).unwrap().width(), line.width(), "the list does not move");

    // a click on the pane is none on the list below it
    let close = spot(&w, "Close the pane", Role::Button).unwrap();
    for y in [close.bottom() + 6.0, line.center().y + 34.0, line.center().y + 68.0] {
        let at = egui::pos2(close.right() + 6.0, y);
        click_at(&mut w, at);
        assert_eq!((w.app.sel_pid, shown(&w)), (Some(100), true), "at {y}");
    }
    click_at(&mut w, close.center());
    (0..5).for_each(|_| w.rest());
    assert_eq!((w.app.sel_pid, shown(&w), ends(&w)), (Some(100), false, 1));

    // with the keyboard, which is back in the list after it
    w.tab_to("Paint (3)");
    w.press(Key::ArrowDown);
    assert!(!shown(&w), "the arrow keys only choose");
    w.press(Key::Enter);
    assert!(shown(&w));
    let on = w.app.sel_pid;
    w.tab_to("Suspend");
    w.press(Key::Escape);
    (0..5).for_each(|_| w.rest());
    assert_eq!((w.app.sel_pid, shown(&w)), (on, false));
    assert_eq!(vec![w.at().as_str()], chosen(&w));
}

/// Two quick clicks on a program are a double click on it, though the pane has come under the pointer between them.
#[test]
fn a_double_click_does_not_reach_the_pane() {
    let mut w = narrow();
    let line = spot(&w, "Paint (3)", Role::ListBoxOption).unwrap();
    let end = {
        let mut w = narrow();
        click_at(&mut w, egui::pos2(line.left() + 80.0, line.center().y));
        (0..8).for_each(|_| w.rest());
        spot(&w, "End task", Role::Button).unwrap()
    };
    // on that program's line, and on the one that End task will lie on
    let button = egui::pos2(end.center().x, end.top() + 5.0);
    let lines: Vec<_> = w.nodes().filter(|n| n.role() == Role::ListBoxOption).filter_map(|n| n.bounds()).collect();
    assert!(lines.iter().any(|b| (b.y0 as f32..b.y1 as f32).contains(&button.y)), "{button:?} {lines:?}");
    for at in [egui::pos2(end.center().x, line.center().y), button] {
        w = narrow();
        click_at(&mut w, at);
        click_at(&mut w, at);
        assert!(w.app.confirm.is_none() && w.app.note.is_none(), "{:?}", w.app.note);
        assert!(w.nodes().any(|n| n.label() == Some("Suspend")), "the pane is there");
    }
}

/// A program that ends takes the pane with it: the next one chosen with the arrow keys has none.
#[test]
fn the_pane_goes_with_its_program() {
    let mut w = narrow();
    let line = spot(&w, "Paint (3)", Role::ListBoxOption).unwrap();
    click_at(&mut w, egui::pos2(line.left() + 80.0, line.center().y));
    (0..8).for_each(|_| w.rest());
    w.app.shared.data.lock().unwrap().procs.retain(|p| p.pid != 100);
    w.app.shared.data.lock().unwrap().groups.retain(|g| g.root != 100);
    w.rest();
    w.press(Key::ArrowDown);
    (0..8).for_each(|_| w.rest());
    assert!(w.app.sel_pid.is_some());
    assert!(!w.nodes().any(|n| n.label() == Some("Suspend")));
}

/// Details in a narrow window: its last column can be brought into sight.
#[test]
fn details_goes_sideways_to_its_last_column() {
    let app = App::showing(Arc::new(Shared::new(data(), Tab::Details, PerfItem::Cpu)), Tab::Details, PerfItem::Cpu);
    let mut w = Window::open(app, vec2(600.0, 520.0));
    w.tab_to("Command line");
    (0..15).for_each(|_| w.rest());
    let r = place(&w, "Command line");
    assert!(r.x0 >= 0.0 && r.x1 <= 600.0 && r.x1 - r.x0 >= 100.0, "{r:?}");
}

/// `--demo` is for pictures: its processes' numbers may be those of real programs, so it does nothing to them.
#[test]
fn a_made_up_system_ends_nothing() {
    let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    let mut app = demo::app(Tab::Processes, PerfItem::Cpu);
    let started = shown(child.id()).1;
    app.apply(Act::Signal { pids: vec![child.id()], sig: libc::SIGKILL, what: "End sleep".into() }, &[(child.id(), started)]);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let runs = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(runs, "a real process was ended");
    let names: Vec<_> = gpu_names(&app.shared.data.lock().unwrap().gpu.devices);
    assert_eq!(names, ["iGPU", "GPU"]);
}

/// A process of the test's own as the sampler sees it.
fn shown(pid: u32) -> procs::Seen {
    let all = procs::Sampler::default().sample();
    all.iter().find(|p| p.pid == pid).map(|p| (p.pid, p.started)).expect("it runs")
}

fn click_at(w: &mut Window<App>, at: egui::Pos2) {
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    w.frame(vec![egui::Event::PointerMoved(at)]);
    w.frame(vec![press(true)]);
    w.frame(vec![press(false)]);
    w.rest();
}

fn place(w: &Window<App>, name: &str) -> egui::accesskit::Rect {
    w.node(name).bounds().unwrap_or_else(|| panic!("where {name} is"))
}

fn click_triangle(w: &mut Window<App>, line: &str, from_left: f32) {
    let r = place(w, line);
    click_at(w, pos2(r.x0 as f32 + from_left, (r.y0 + r.y1) as f32 / 2.0));
}

/// The button that says what it does, does what was asked about (it was only asked again), Cancel does nothing.
#[test]
fn going_ahead_ends_the_program_and_cancel_does_not() {
    use std::os::unix::process::ExitStatusExt;
    for (button, ends) in [("Cancel", false), ("Force quit", true)] {
        // (in a box of its own its number could be that of a made-up process)
        let sleep = || std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let mut child = sleep();
        while data().procs.iter().any(|p| p.pid == child.id()) {
            let _ = child.kill();
            let _ = child.wait();
            child = sleep();
        }
        let mut d = data();
        let (pid, started) = shown(child.id());
        (d.procs[0].pid, d.procs[0].started) = (pid, started);
        let shared = Arc::new(Shared::new(d, Tab::Details, PerfItem::Cpu));
        let mut w = Window::open(App::showing(shared, Tab::Details, PerfItem::Cpu), SCREEN);
        w.app.sel_pid = Some(pid);
        w.rest();
        w.tab_to(&format!("paint ({pid})"));
        w.press(Key::Menu);
        for _ in 0..2 {
            w.press(Key::ArrowDown);
        }
        assert_eq!(w.at(), "Force quit");
        w.press(Key::Enter);
        w.tab_to(button);
        w.press(Key::Enter);
        w.rest();
        assert!(w.app.confirm.is_none(), "{button}: asked again");
        std::thread::sleep(Duration::from_millis(100));
        let gone = child.try_wait().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(gone.map(|s| s.signal()), ends.then_some(Some(libc::SIGKILL)), "{button}");
    }
}

/// A process that has ended needs no password to end, and one that has its number now is left alone.
#[test]
fn only_the_process_that_was_shown_is_ended() {
    let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    let (pid, started) = shown(child.id());
    assert!(procs::signal(&[(pid, started - 5.0)], libc::SIGKILL).is_empty());
    std::thread::sleep(Duration::from_millis(100));
    assert!(child.try_wait().unwrap().is_none(), "another one with its number was ended");
    assert!(procs::signal(&[(pid, started)], libc::SIGKILL).is_empty());
    child.wait().unwrap();
    assert!(procs::signal(&[(pid, started)], libc::SIGTERM).is_empty(), "gone: not a matter of rights");
}

/// The chosen program is hidden by the search: the foot's button would end what nobody sees.
#[test]
fn what_the_search_hides_is_not_ended() {
    for tab in [Tab::Details, Tab::Processes] {
        let app = App::showing(Arc::new(Shared::new(data(), tab, PerfItem::Cpu)), tab, PerfItem::Cpu);
        let mut w = Window::open(app, vec2(800.0, 600.0));
        let can = |w: &Window<App>| !w.nodes().find(|n| n.label() == Some("End task")).expect("in the foot").is_disabled();
        assert!(!can(&w));
        w.app.sel_pid = Some(100);
        w.rest();
        assert!(can(&w), "{tab:?}");
        w.app.search = "tool-07".into();
        w.rest();
        assert!(!can(&w) && w.app.sel_pid == Some(100), "{tab:?}");
        w.app.search.clear();
        w.rest();
        assert!(can(&w), "{tab:?}");
    }
}

/// Opened with the keyboard, a page or a list has it: from a tile, from "Go to details", and as the pane's program ends.
#[test]
fn the_keyboard_is_never_lost() {
    let mut w = open(Tab::Processes);
    w.tab_to("Disk");
    w.press(Key::Enter);
    assert_eq!(w.at(), "Disk 0 (sda)");

    let mut w = open(Tab::Processes);
    w.tab_to("Paint (3)");
    w.press(Key::Menu);
    while w.at() != "Go to details" {
        w.press(Key::ArrowDown);
    }
    w.press(Key::Enter);
    assert_eq!((w.app.tab, w.at()), (Tab::Details, "paint (100)".into()));

    let mut w = open(Tab::Processes);
    w.app.made_up = true;
    w.app.sel_pid = Some(200);
    w.rest();
    w.tab_to("End task");
    // it begins to use the graphics card: the buttons go down, and the keyboard stays on one of them
    {
        let mut d = w.app.shared.data.lock().unwrap();
        let g = d.groups.iter_mut().find(|g| g.root == 200).unwrap();
        (g.gpu, g.gpu_mem) = (Some(3.0), Some(1 << 20));
    }
    w.rest();
    assert_eq!(w.at(), "End task");
    w.press(Key::Enter);
    {
        let mut d = w.app.shared.data.lock().unwrap();
        d.procs.retain(|p| p.pid != 200);
        d.groups.retain(|g| g.root != 200);
    }
    w.rest();
    w.rest();
    assert_eq!((w.at(), w.app.sel_pid), ("tool-01".into(), None));
}

/// Tab goes down the window: the strip, the page, the foot.
#[test]
fn tab_goes_from_the_top_to_the_foot() {
    let mut w = open(Tab::Details);
    let order: Vec<String> = ["Search", "Name", "paint (100)", "Run new task", "Update speed"].map(String::from).into();
    let mut met = vec![];
    for _ in 0..60 {
        w.press(Key::Tab);
        if order.contains(&w.at()) && !met.contains(&w.at()) {
            met.push(w.at());
        }
    }
    let from = met.iter().position(|n| n == "Search").expect("the search");
    met.rotate_left(from);
    assert_eq!(met, order);
}

/// The tabs are as high in the strip as the window buttons, whether they all fit or go sideways.
#[test]
fn the_tabs_stand_level_with_the_window_buttons() {
    for wide in [600.0, 760.0, 1100.0, 1300.0] {
        let app = App::showing(Arc::new(Shared::new(data(), Tab::Processes, PerfItem::Cpu)), Tab::Processes, PerfItem::Cpu);
        let mut w = Window::open(app, vec2(wide, 520.0));
        w.rest();
        let middle = |name, role| spot(&w, name, role).unwrap().center().y;
        let (tab, button) = (middle("Processes", Role::Tab), middle("Close", Role::Button));
        assert!((tab - button).abs() <= 0.5, "{wide}: the tab at {tab}, the button at {button}");
    }
}

/// The search ended 16 points before the table did. The strip has the page's margins.
#[test]
fn the_search_ends_where_the_page_does() {
    for wide in [600.0, 760.0, 1100.0, 1300.0] {
        let app = App::showing(Arc::new(Shared::new(data(), Tab::Processes, PerfItem::Cpu)), Tab::Processes, PerfItem::Cpu);
        let mut w = Window::open(app, vec2(wide, 520.0));
        w.rest();
        let search = spot(&w, "Search", Role::TextInput).unwrap();
        assert!((search.right() - (wide - 12.0)).abs() <= 0.5, "{wide}: {search:?}");
        assert!(spot(&w, "Close", Role::Button).unwrap().right() <= wide, "{wide}");
    }
}

/// Text at 200 % leaves half the room: the tabs go sideways beside the window buttons, which all stay in the window.
#[test]
fn tabs_that_do_not_fit_go_sideways_in_the_strip() {
    for wide in [380.0, 550.0, 700.0] {
        for tab in [Tab::Processes, Tab::Performance] {
            let app = App::showing(Arc::new(Shared::new(data(), tab, PerfItem::Cpu)), tab, PerfItem::Cpu);
            let mut w = Window::open(app, vec2(wide, 480.0));
            w.rest();
            // (they go sideways there: each comes into sight with the keyboard)
            for name in ["Close", "Minimize", "Update speed"].into_iter().chain(TABS.iter().map(|t| t.1)) {
                if TABS.iter().any(|t| t.1 == name) {
                    w.tab_to(name);
                    (0..10).for_each(|_| w.rest());
                }
                let r = place(&w, name);
                assert!(r.x0 >= 0.0 && r.x1 <= wide as f64 && r.y1 <= 480.0 && r.x1 - r.x0 > 5.0, "{wide} {tab:?}: {name} at {r:?}");
            }
        }
    }
}

/// Traffic through a VPN goes through the card as well: it counts once. Two of a kind have their names.
#[test]
fn the_network_is_counted_once() {
    let net = |name: &str, kind: &str, card, recv_rate| sys::Adapter {
        name: name.into(),
        kind: kind.into(),
        card,
        recv_rate,
        ..Default::default()
    };
    let says = |adapters: Vec<sys::Adapter>| {
        let mut d = data();
        d.sys.adapters = adapters;
        let w = Window::open(App::showing(Arc::new(Shared::new(d, Tab::Processes, PerfItem::Cpu)), Tab::Processes, PerfItem::Cpu), SCREEN);
        let tile = w.nodes().find(|n| n.role() == Role::Button && n.label() == Some("Network")).expect("a tile");
        tile.description().unwrap().to_string()
    };
    let (card, vpn) = (net("enp5s0", "Ethernet", true, 1.25e6), net("wg0", "VPN", false, 1.2e6));
    assert_eq!(says(vec![card.clone(), vpn.clone()]), "10.0 Mbps, 10.0 Mbps in, 0 kbps out");
    assert_eq!(says(vec![vpn]), "9.6 Mbps, 9.6 Mbps in, 0 kbps out", "no card there: what there is");

    let mut d = data();
    d.sys.adapters = vec![card, net("enp6s0", "Ethernet", true, 0.0), net("wlan0", "Wi-Fi", true, 0.0)];
    let w = Window::open(App::showing(Arc::new(Shared::new(d, Tab::Performance, PerfItem::Cpu)), Tab::Performance, PerfItem::Cpu), SCREEN);
    for name in ["Ethernet (enp5s0)", "Ethernet (enp6s0)", "Wi-Fi"] {
        assert_eq!(w.node(name).role(), Role::Tab);
    }
}

/// What a line is in keeps its room behind a name that is longer than the column.
#[test]
fn a_long_name_leaves_room_for_the_state() {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        for width in [120.0, 200.0, 400.0] {
            let cell = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, ROW_H));
            let room = |suspended, efficient| cell.right() - name_cell(ui, cell, 36.0, suspended, efficient).right();
            assert_eq!(room(false, false), 0.0);
            assert!((60.0..85.0).contains(&room(true, false)), "{width}: {}", room(true, false));
            assert!(room(false, true) >= if width > 300.0 { 90.0 } else { 24.0 }, "{width}");
        }
    });
    out.textures_delta.clear();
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

    // closed over the chosen one, by the line's triangle: the line itself is chosen
    w.app.sel_pid = Some(102);
    w.rest();
    click_triangle(&mut w, "paint (100)", 22.0);
    assert_eq!((chosen(&w), about(&w, "paint (100)")), (vec!["paint (100)"], (Some(1), Some(false))));
    // twice, quickly: opened and closed, and no Properties
    click_triangle(&mut w, "paint (100)", 22.0);
    click_triangle(&mut w, "paint (100)", 22.0);
    assert_eq!((w.app.props, about(&w, "paint (100)").1), (None, Some(false)));
    // chosen while its branch was closed (found by a search): it stays the chosen one, and its branch opens
    w.app.search = "102".into();
    w.rest();
    w.app.sel_pid = Some(102);
    w.app.search.clear();
    w.rest();
    assert_eq!((w.app.sel_pid, chosen(&w)), (Some(102), vec!["paint-help (102)"]));
    w.app.sel_pid = Some(100);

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
    let bad = sensors::Health { wrong: vec!["It's expected to fail soon."], bad_sectors: Some(8), ..fine };
    let w = page(Some(bad.clone()), false);
    assert!(says(&w, "This disk is reporting a problem. It's expected to fail soon. Back up what's on it.") && says(&w, "Bad sectors"));
    assert!(says(&page(Some(bad), true), "This disk is reporting a problem. See Performance."));

    // what the driver said of another disk is not this one's, and this one is read at once
    let (mut d, tab) = (data(), Tab::Performance);
    d.sys.disks.push(sys::Disk { name: "sdb".into(), ..Default::default() });
    d.disk_temp = Some(("sda".into(), 41.0));
    let mut w = Window::open(App::showing(Arc::new(Shared::new(d, tab, PerfItem::Disk(0))), tab, PerfItem::Disk(0)), SCREEN);
    assert!(says(&w, "41 °C") && !w.app.shared.refresh_now.load(Ordering::Relaxed));
    w.app.perf = PerfItem::Disk(1);
    w.rest();
    assert!(!says(&w, "41 °C") && w.app.shared.refresh_now.load(Ordering::Relaxed));
}

/// Connections: what a screen reader hears, and the way to the program from the keyboard, also when an address was looked for.
#[test]
fn a_connection_leads_to_its_program() {
    let mut w = open(Tab::Connections);
    let line = |w: &Window<App>, name: &str| {
        w.nodes().filter(|n| n.label() == Some(name)).filter_map(|n| n.description().map(str::to_string)).collect::<Vec<_>>()
    };
    assert_eq!(line(&w, "Paint"), ["Connected, 203.0.113.9, port 443 (HTTPS), TCP, 2.9 MB received, 2.0 KB sent"], "its helper's");
    let mut both = line(&w, "tool-30");
    both.sort();
    assert_eq!(
        both,
        ["Connected, 198.51.100.4, port 22 (SSH), TCP, 2.9 MB received, 2.0 KB sent", "Waiting, open to The network, port 8080, TCP"]
    );
    // (CI's own account is root, and the next one the system's)
    let foreign = ["App of another user (", "System app ("];
    let foreign = w.nodes().filter_map(|n| n.label()).filter(|l| foreign.iter().any(|f| l.starts_with(f))).count();
    assert_eq!(foreign, 1);
    let can = |w: &Window<App>| !w.nodes().find(|n| n.label() == Some("Go to details")).expect("the button").is_disabled();
    assert!(!can(&w), "nothing is chosen");

    w.app.search = "203.0.113".into();
    w.rest();
    assert!(line(&w, "tool-30").is_empty());
    w.tab_to("Paint");
    w.press(Key::Space);
    assert!(can(&w));
    w.tab_to("Go to details");
    w.press(Key::Enter);
    assert_eq!((w.app.tab, w.app.sel_pid, w.at()), (Tab::Details, Some(101), "paint-help (101)".into()));

    // an open port's
    let mut w = open(Tab::Connections);
    let port = w.app.shared.data.lock().unwrap().links.as_ref().unwrap()[2];
    w.app.sel_link = Some(port.id());
    w.rest();
    w.tab_to("Go to details");
    w.press(Key::Enter);
    assert_eq!((w.app.tab, w.app.sel_pid), (Tab::Details, Some(230)));

    // another account's: Linux does not say which program it is
    let mut w = open(Tab::Connections);
    let foreign = w.app.shared.data.lock().unwrap().links.as_ref().unwrap()[3];
    w.app.sel_link = Some(foreign.id());
    w.rest();
    assert!(!can(&w));
}

/// The connection that has the keyboard closes, as they do all the time: the keyboard stays where it was in the list, and nothing else
/// is chosen in its place.
#[test]
fn a_closed_connection_leaves_the_keyboard_in_its_place() {
    let mut w = open(Tab::Connections);
    let many = |gone: u64| {
        let one = |i: u64| connections::Link {
            inode: 1000 + i,
            uid: 0,
            pid: Some(230),
            tcp: true,
            state: connections::State::Connected,
            own: format!("192.0.2.7:{}", 40_000 + i).parse().unwrap(),
            far: format!("203.0.113.{i}:443").parse().unwrap(),
            bytes: None,
        };
        (1..=60).filter(|i| *i != gone).map(one).collect::<Vec<_>>()
    };
    w.app.link_sort = (Col::Far, false);
    w.app.shared.data.lock().unwrap().links = Some(many(0));
    w.rest();
    w.tab_to("tool-30");
    for _ in 0..29 {
        w.press(Key::ArrowDown);
    }
    assert_eq!(w.app.sel_link, Some(1030));
    let line = |inode: u64| Some(egui::Id::unique(("table", "Connections")).with(inode));
    let with_keyboard = |w: &Window<App>| w.ctx.memory(|m| m.focused());
    assert_eq!(with_keyboard(&w), line(1030));
    w.app.shared.data.lock().unwrap().links = Some(many(30));
    w.rest();
    assert_eq!(with_keyboard(&w), line(1031));
    assert!(!w.app.sel_shown);
}

/// The (i) beside the chosen program's name.
#[test]
fn the_pane_opens_the_properties() {
    let mut w = open(Tab::Processes);
    w.app.sel_pid = Some(100);
    w.rest();
    w.tab_to("Properties");
    w.press(Key::Enter);
    assert_eq!(w.app.props, Some(100));
}

/// Before the first look, and where Linux gives no list, the page says so.
#[test]
fn no_list_of_connections_is_said() {
    let mut w = open(Tab::Connections);
    for (refused, words) in [(false, "Loading…"), (true, "Linux doesn't list connections on this system.")] {
        {
            let mut d = w.app.shared.data.lock().unwrap();
            (d.links, d.links_refused) = (None, refused);
        }
        w.rest();
        assert!(w.nodes().any(|n| n.value() == Some(words) || n.label() == Some(words)), "{words}");
    }
}

/// App history's record: the way there, the moments from the keyboard, and what is said of them.
#[test]
fn the_record_is_gone_through_with_the_keyboard() {
    let now = 1_798_718_430;
    let minute = |ago: i64, name: &str| record::Moment {
        at: now - ago * 60,
        cpu: 40.0,
        mem: 8 << 30,
        mem_all: 32 << 30,
        busy: vec![record::Busy { name: name.into(), cpu: 38.0, mem: 1 << 30, disk: 0.0, gpu: Some(12.0), gpu_mem: Some(1 << 30) }],
        ..Default::default()
    };
    let kept = record::Kept { on: false, days: 7, bytes: 0, view: Default::default(), bars: Default::default(), now, clock_24h: true };
    let mut w = open(Tab::History);
    let set = |w: &Window<App>, k: record::Kept| w.app.shared.data.lock().unwrap().record = Some(k);
    set(&w, kept.clone());
    w.rest();
    let shown = |w: &Window<App>| w.app.busy_shown;
    assert_eq!(shown(&w), None);
    w.node("Paint");
    w.tab_to("Over time");
    w.press(Key::Enter);
    assert_eq!(shown(&w), Some(true));
    let has = |w: &Window<App>, words: &str| w.nodes().any(|n| [n.label(), n.value()].into_iter().flatten().any(|t| t.contains(words)));
    assert!(has(&w, "it stays on your computer") && !has(&w, "Delete history"));
    w.all_named();
    // (the switch asks systemd in the real window; here nothing is done)
    w.app.made_up = true;
    w.tab_to("Keep history");
    w.press(Key::Space);
    assert!(w.app.note.as_ref().is_some_and(|n| n.0.contains("nothing is changed")));
    w.app.made_up = false;

    let part = |view| {
        let moments = [minute(30, "compile"), minute(10, "copy"), minute(1, "Paint")];
        let bars = Arc::new(record::Bars::of(view, now, moments.into_iter()));
        record::Kept { on: true, bytes: 900, view, bars, ..kept.clone() }
    };
    set(&w, part(record::View::default()));
    w.rest();
    w.all_named();
    let value = |w: &Window<App>| w.node("Moment").value().unwrap().to_string();
    assert!(value(&w).ends_with("CPU 40%, memory 8.0 GB of 32.0 GB, disk 0.0 MB/s, network 0 kbps in and 0 kbps out"), "{}", value(&w));
    w.node("Paint");
    w.tab_to("Moment");
    let times: Vec<i64> = [Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft, Key::ArrowRight, Key::Home]
        .map(|k| {
            w.press(k);
            assert_eq!(w.at(), "Moment");
            (now - w.app.moment.expect("not the newest")) / 60
        })
        .into();
    assert_eq!(times, [10, 30, 30, 10, 30], "over the minutes without anything, and not past the first");
    w.node("compile");
    w.press(Key::End);
    assert_eq!(w.app.moment, None, "the newest goes on with the time");
    w.tab_to("Paint");
    assert_eq!(w.node("Paint").description(), Some("CPU 38.0%, memory 1024.0 MB, disk 0.0 MB/s, GPU 12.0%, GPU memory 1024.0 MB"));
    w.press(Key::Space);
    assert_eq!(w.app.sel_busy.as_deref(), Some("Paint"));

    // a day has longer bars: a closer look has the minutes again, and Back the day
    assert!(!has(&w, "Zoom in") && !has(&w, "Back"));
    let day = record::View { hours: 24, end: None };
    (w.app.view, w.app.moment) = (day, None);
    set(&w, part(day));
    w.rest();
    w.all_named();
    w.tab_to("Zoom in");
    w.press(Key::Enter);
    let closer = w.app.view;
    assert_eq!((closer.hours, *w.app.shared.view.lock().unwrap(), w.app.wider.as_slice()), (1, closer, [day].as_slice()));
    set(&w, part(closer));
    w.rest();
    assert_eq!(w.node("Time shown").value(), Some("Last 24 hours"));
    w.tab_to("Back");
    w.press(Key::Enter);
    assert!(w.app.view == day && w.app.wider.is_empty());

    // its end is asked first
    w.tab_to("Delete history");
    w.press(Key::Enter);
    assert!(w.app.confirm.as_ref().is_some_and(|c| c.title == "Delete history?"));
    w.press(Key::Escape);
    assert!(w.app.confirm.is_none());
}

/// The made-up day ends now and not in the evening, and a game is in it only when the evening is.
#[test]
fn the_made_up_day_has_no_hours_that_are_still_to_come() {
    // (a Friday at half past four in the afternoon, where the computer is)
    let at = |hour, minute| {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_isdst) = (127, 0, 1, hour, minute, -1);
        unsafe { libc::mktime(&mut tm) }
    };
    for (now, build_ago) in [(at(16, 30), 4 * 3600 + 50 * 60), (at(6, 0), 18 * 3600 + 20 * 60)] {
        let kept = demo::record(demo::DAY, now);
        let busy = |ago: i64| kept.bars.at(Some(now - ago)).and_then(|i| kept.bars.all[i].as_ref());
        assert_eq!(kept.now, now);
        let last = kept.bars.all.iter().rposition(Option::is_some).unwrap();
        assert!(kept.bars.begins(last) <= now, "{last}");
        assert_eq!(demo::build(now), now - build_ago);
        let first = busy(build_ago).unwrap().busy.iter().max_by(|a, b| a.cpu.total_cmp(&b.cpu)).unwrap();
        assert_eq!(first.name, "cargo", "the build before noon");
    }
}

/// The made-up system of `--demo` has its day in shorter bars as well.
#[test]
fn a_closer_look_at_the_made_up_day() {
    let app = demo::app(Tab::History, PerfItem::Cpu);
    let secs = |app: &App| app.shared.data.lock().unwrap().record.as_ref().map(|k| (k.bars.secs, k.view));
    let day = app.view;
    assert_eq!(secs(&app), Some((600, day)));
    let mut w = Window::open(app, vec2(1100.0, 720.0));
    w.rest();
    w.tab_to("Zoom in");
    w.press(Key::Enter);
    w.rest();
    assert_eq!(secs(&w.app), Some((60, w.app.view)));
    w.tab_to("Back");
    w.press(Key::Enter);
    w.rest();
    assert_eq!(secs(&w.app), Some((600, day)));
}

/// What is painted in the next frame.
fn painted(w: &mut Window<App>, size: egui::Vec2) -> Vec<yggdrasil_ui::testing::Paint> {
    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), focused: true, ..Default::default() };
    let app = &mut w.app;
    let mut out = w.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()));
    out.textures_delta.clear();
    yggdrasil_ui::testing::paints(&out.shapes)
}

/// A long command line was cut through a letter at the window's side.
#[test]
fn a_command_line_that_does_not_fit_ends_in_dots() {
    let mut d = data();
    let long = format!("/usr/bin/paint --open {}", "a-long-name/".repeat(40));
    d.procs.iter_mut().find(|p| p.pid == 100).unwrap().cmd = long.clone();
    let mut w = Window::open(App::showing(Arc::new(Shared::new(d, Tab::Details, PerfItem::Cpu)), Tab::Details, PerfItem::Cpu), SCREEN);
    let all = painted(&mut w, SCREEN);
    let line = all.iter().find(|p| p.words.as_deref() == Some(&long)).expect("its command line");
    assert!(line.cut_short && line.rect.right() <= SCREEN.x - 12.0, "{:?}", line.rect);
}

/// The pane over a narrow window's list: the number is said first (the end of that line was cut off), and the keyboard's ring
/// around the line below it does not come out at its other side.
#[test]
fn the_pane_covers_the_line_below_it() {
    let (mut d, size) = (data(), vec2(600.0, 700.0));
    d.procs[0].exe = "/usr/bin/paint".into();
    let mut w = Window::open(App::showing(Arc::new(Shared::new(d, Tab::Processes, PerfItem::Cpu)), Tab::Processes, PerfItem::Cpu), size);
    w.tab_to("Paint (3)");
    w.press(Key::Enter);
    (0..8).for_each(|_| w.rest());
    let line = spot(&w, "Paint (3)", Role::ListBoxOption).unwrap();
    let all = painted(&mut w, size);
    let says = |t: &str| all.iter().any(|p| p.words.as_deref() == Some(t));
    assert!(says("PID 100 · 3 processes") && says("Location"));
    let beside = egui::pos2(line.right() + 2.0, line.center().y);
    let at: Vec<_> = all.iter().filter(|p| p.rect.contains(beside) && p.clip.contains(beside) && p.rect.width() < 590.0).collect();
    assert!(at.iter().any(|p| !p.solid && (p.rect.height() - line.height()).abs() < 12.0), "the ring is there");
    assert!(at.last().unwrap().solid, "the ring comes out beside the pane");
}
