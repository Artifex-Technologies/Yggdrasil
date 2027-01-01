//! What a screen reader finds in Agora's window, and where the keyboard goes in it (YGG-239).

use eframe::egui::accesskit::{Action, Node, Role};

use super::*;
use crate::carry::tests::own;

const SCREEN: egui::Vec2 = vec2(1100.0, 900.0);

/// An Agora with a small catalog, some of it installed, and things that happened.
pub fn agora() -> App {
    let mut app = App::bare(theme::palette_with(true, None, false));
    let (mut apps, tabs) = (own(), ["Create", "Play", "Work"]);
    for (i, e) in apps.iter_mut().enumerate() {
        e.subtitle = format!("What {} is for", e.name);
        (e.category, e.subcategory) = (tabs[i % 3].into(), format!("Tools {}", i % 3));
        (e.from, e.repo) = (catalog::os_name().into(), "https://example.org/source".into());
    }
    apps[5].reviewed = false;
    app.name_flags = vec![None; apps.len()];
    let featured = vec![("painter".into(), "Paint and draw".into(), "New".into()), ("chat".into(), "Talk".into(), "Free".into())];
    app.catalogs = vec![Catalog { apps: apps.clone(), featured, ..Default::default() }];
    app.apps = apps;
    app.installed.pacman = ["painter", "painter-brushes", "player", "companion-git", "companion-cards"].map(String::from).into();
    app.installed.components = vec![("companion".into(), vec!["companion-git".into()])];
    let had = |id: &str, name: &str| history::Item {
        id: id.into(),
        name: name.into(),
        what: "installed".into(),
        when: "2026-12-30".into(),
        at: 0,
    };
    app.installs = vec![had("painter", "Painter"), had("gone", "Not listed any more")];
    app.repos = ["Mine", "Another"]
        .map(|n| Repo { name: n.into(), url: "https://example.org/".into(), kind: "catalog".into(), enabled: true })
        .into();
    app.repo_status = vec![String::new(); 2];
    let update = |name: &str| catalog::Update { name: name.into(), old: "1-1".into(), new: "2-1".into(), ..Default::default() };
    (app.update_list, app.held_list) = (vec![update("mesa")], vec![update("one-bin"), update("two-bin")]);
    // looked for updates just now: nothing is asked
    app.last_check = Some(Instant::now());
    let job = |id: &str, name: &str, status| {
        let j = install::queued(id, name, install::Op::Install);
        j.lock().unwrap().status = status;
        j
    };
    app.jobs = vec![job("notes", "Notes", install::Status::Running), job("chat", "Chat", install::Status::Queued)];
    app
}

/// Frames of the whole window: each one's events, and what the last one tells a screen reader, with where that is.
fn window(ctx: &egui::Context, app: &mut App, events: Vec<Vec<egui::Event>>) -> Vec<Node> {
    ctx.enable_accesskit();
    let mut nodes = vec![];
    for events in events {
        let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, SCREEN));
        let input = egui::RawInput { screen_rect, events, focused: true, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()));
        out.textures_delta.clear();
        nodes = out.platform_output.accesskit_update.unwrap().nodes.into_iter().map(|(_, n)| n).collect();
    }
    nodes
}

#[test]
fn an_open_drop_down_closes_when_tab_leaves_it() {
    let mut app = agora();
    app.page = Page::Sources;
    yggdrasil_ui::testing::Window::open(app, SCREEN).drop_down_closes("Type");
}

fn pages() -> Vec<Page> {
    let detail = (0..own().len()).map(Page::Detail);
    let mut all = vec![
        Page::Discover,
        Page::Tab("Create"),
        Page::Categories,
        Page::Sub("Create".into(), "Tools 0".into()),
        Page::Updates,
        Page::Activity,
        Page::History,
        Page::Carry,
        Page::Publisher(catalog::os_name().into()),
        Page::Sources,
        Page::Search,
    ];
    all.extend(detail);
    all
}

/// Everything on every page that can be pressed or typed into has a name, no two of them the same one.
#[test]
fn every_control_has_a_name_of_its_own() {
    for page in pages() {
        let ctx = egui::Context::default();
        let mut app = agora();
        app.page = page.clone();
        if page == Page::Search {
            app.search = "a".into();
        }
        let nodes = window(&ctx, &mut app, vec![vec![]; 3]);
        let mut names = vec![];
        for n in &nodes {
            assert_ne!(n.role(), Role::Unknown, "{page:?}: {n:?}");
            let typed = matches!(n.role(), Role::TextInput | Role::ComboBox);
            if n.role() == Role::ScrollBar || !(typed || n.supports_action(Action::Click)) {
                continue;
            }
            let name = n.label().unwrap_or_default().trim();
            // a single sign says nothing when it is read out
            assert!(name.chars().count() > 1, "{page:?}: a {:?} called {name:?}: {n:?}", n.role());
            // (what other tests' jobs left behind: the same app more than once)
            if !name.starts_with("Show output, ") {
                names.push((n.role(), name.to_string()));
            }
        }
        let mut once = names.clone();
        once.sort_by(|a, b| a.1.cmp(&b.1));
        once.dedup();
        assert_eq!(once.len(), names.len(), "{page:?}: {names:?}");
    }
}

#[test]
fn an_app_is_read_out_as_its_row_shows_it() {
    let ctx = egui::Context::default();
    let mut app = agora();
    app.page = Page::Publisher(catalog::os_name().into());
    let nodes = window(&ctx, &mut app, vec![vec![]; 2]);
    let is = |role: Role, name: &str| nodes.iter().find(|n| n.role() == role && n.label() == Some(name));
    let names: Vec<_> = nodes.iter().filter_map(|n| Some((n.role(), n.label()?))).collect();
    for (role, name) in [
        (Role::Button, "Painter, What Painter is for"),
        (Role::Button, "Cards, What Cards is for, installed"),
        (Role::Button, "Notes, What Notes is for, not reviewed"),
        (Role::Tab, "Activity, 2"),
    ] {
        assert!(is(role, name).is_some(), "no {name:?} in {names:?}");
    }
    assert!(is(Role::Button, "Notes: in progress").is_some_and(|n| n.is_disabled()), "{names:?}");
    assert!(is(Role::Button, "Chat: Waiting").is_some_and(|n| n.is_disabled()), "{names:?}");

    app.page = Page::History;
    let nodes = window(&ctx, &mut app, vec![vec![]; 2]);
    let chosen: Vec<_> =
        nodes.iter().filter(|n| n.role() == Role::Tab && n.is_selected() == Some(true)).filter_map(|n| n.label()).collect();
    assert_eq!(chosen, ["History"]);
    // an app that no catalog has any more is there to be read, not pressed
    let gone = nodes.iter().find(|n| n.value().is_some_and(|v| v.starts_with("Not listed any more, installed on"))).unwrap();
    assert!(gone.role() == Role::Label && !gone.supports_action(Action::Click), "{gone:?}");
}

/// Tab goes to a row, the ring is round it, and Enter opens the app's page.
#[test]
fn a_page_is_opened_with_the_keyboard() {
    let ctx = egui::Context::default();
    let mut app = agora();
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    let press = |k| vec![key(k, true), key(k, false)];
    window(&ctx, &mut app, vec![vec![]; 2]);
    for _ in 0..40 {
        let nodes = window(&ctx, &mut app, vec![press(egui::Key::Tab), vec![]]);
        let on = ctx.memory(|m| m.focused());
        let label = on.and_then(|id| ctx.read_response(id)).map(|r| r.rect);
        let here = nodes.iter().find(|n| n.label() == Some("Companion, What Companion is for"));
        let there = here.and_then(|n| n.bounds()).map(|b| pos2(b.x0 as f32, b.y0 as f32));
        if let (Some(at), Some(there)) = (label, there) {
            if at.min.distance(there) < 2.0 {
                window(&ctx, &mut app, vec![press(egui::Key::Enter), vec![]]);
                assert!(app.page == Page::Detail(3), "{:?}", app.page);
                return;
            }
        }
    }
    panic!("Tab never comes to it");
}

/// What comes with a caution is installed only after a yes, whether the list or its page asked, and nothing is asked twice.
#[test]
fn an_app_with_a_caution_is_installed_after_a_yes() {
    let ctx = egui::Context::default();
    let mut app = agora();
    app.installed.pacman.clear();
    app.apps[0].caution = "It tells its makers what you do in it.".into();
    let press = |nodes: &[Node], name: &str| {
        let b = nodes.iter().filter(|n| n.role() == Role::Button && n.label() == Some(name)).filter_map(|n| n.bounds()).next_back();
        let b = b.unwrap_or_else(|| panic!("no button {name}"));
        let pos = pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
        let button =
            |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(pos), button(true)], vec![button(false)], vec![], vec![]]
    };
    let says = |nodes: &[Node]| nodes.iter().filter(|n| n.value() == Some("It tells its makers what you do in it.")).count();
    app.page = Page::Detail(0);
    let nodes = window(&ctx, &mut app, vec![vec![]; 3]);
    assert_eq!(says(&nodes), 1, "its page says it before anything is pressed");
    app.do_pill(&ctx, 0, "get");
    app.do_pill(&ctx, 0, "get");
    let nodes = window(&ctx, &mut app, vec![vec![]; 3]);
    assert_eq!(says(&nodes), 2, "and so does the question");
    assert!(app.job_snapshot("painter").is_none(), "nothing begins before the answer");
    let nodes = window(&ctx, &mut app, press(&nodes, "Cancel"));
    assert_eq!((says(&nodes), app.cautions.len()), (1, 0), "asked once");
    assert!(app.job_snapshot("painter").is_none());

    app.page = Page::Discover;
    app.do_pill(&ctx, 0, "get");
    let nodes = window(&ctx, &mut app, vec![vec![]; 3]);
    window(&ctx, &mut app, press(&nodes, "Install"));
    assert_eq!(app.job_snapshot("painter").map(|j| j.status), Some(install::Status::Queued));
    assert!(app.cautions.is_empty());
}

/// Escape closes each window over the page, one at a time, and nothing is done.
#[test]
fn escape_closes_what_asks_or_shows() {
    let ctx = egui::Context::default();
    let mut app = agora();
    app.page = Page::Activity;
    let escape =
        || egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
    let closes = |app: &mut App, name: &str| {
        let open = |nodes: &[Node]| nodes.iter().any(|n| n.role() == Role::Window && n.label() == Some(name));
        assert!(open(&window(&ctx, app, vec![vec![]; 3])), "{name}");
        assert!(!open(&window(&ctx, app, vec![vec![escape()], vec![], vec![]])), "{name} stays");
    };
    app.reading = Some(("Painter: installed".into(), "what it printed".into()));
    closes(&mut app, "Painter: installed");
    assert!(app.reading.is_none());

    let repos = app.repos.len();
    app.pending_add = Some(Repo { name: "Third".into(), url: "https://example.org/3".into(), kind: "catalog".into(), enabled: true });
    closes(&mut app, "Add this source?");
    assert_eq!((app.pending_add.is_none(), app.repos.len()), (true, repos));

    let (at, e) = app.apps.iter().enumerate().find(|(i, _)| !catalog::installed_addons(&app.apps, &app.installed, *i).is_empty()).unwrap();
    let (id, name) = (e.id.clone(), e.name.clone());
    app.confirm_remove = Some((at, id));
    closes(&mut app, &format!("Remove {name}?"));
    assert!(app.confirm_remove.is_none());

    // of two that wait, the second asks then
    let two: Vec<usize> = (0..app.apps.len()).filter(|i| !app.installed.has_own(&app.apps[*i])).take(2).collect();
    for i in &two {
        app.apps[*i].caution = "It tells its makers what you do in it.".into();
        app.cautions.push(app.apps[*i].id.clone());
    }
    let jobs = app.jobs.len();
    for (n, i) in two.iter().enumerate() {
        let name = format!("Install {}?", app.apps[*i].name);
        closes(&mut app, &name);
        assert_eq!((app.cautions.len(), app.jobs.len()), (1 - n, jobs));
    }
}

#[test]
fn an_earlier_jobs_line_has_one_named_link_at_any_width() {
    let k = install::Kept { path: "/nowhere".into(), at: install::unix_now(), title: "Painter: installed, with its brushes".into() };
    let pal = theme::palette_with(true, None, false);
    for width in (120..500).step_by(5) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width as f32, 300.0)));
        let input = egui::RawInput { screen_rect, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| _ = kept_line(ui, &pal, &k));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        // (text can be marked with the mouse here: that is a click too)
        let controls = nodes.iter().map(|(_, n)| n).filter(|n| n.supports_action(Action::Click) && n.role() != Role::Label);
        let pressed: Vec<_> = controls.map(|n| (n.role(), n.label())).collect();
        assert_eq!(pressed, [(Role::Link, Some("Show output, Painter: installed, with its brushes"))], "{width} wide");
    }
}

/// YGG-792: the page's name stands in the window's top strip beside Back, once, and an app's own page has the app's name instead.
#[test]
fn the_name_of_the_page_stands_in_the_top_strip() {
    let ctx = egui::Context::default();
    let mut app = agora();
    app.search = "paint".into();
    let pages = [
        (Page::Discover, "Discover"),
        (Page::Updates, "Updates"),
        (Page::Carry, "Take your apps with you"),
        (Page::Publisher("Somebody".into()), "From Somebody"),
        (Page::Search, "Results for \u{201c}paint\u{201d}"),
    ];
    for (page, name) in pages {
        app.page = page;
        let nodes = window(&ctx, &mut app, vec![vec![]; 2]);
        let names: Vec<_> = nodes.iter().filter(|n| n.role() == Role::Label && n.value() == Some(name)).collect();
        assert_eq!(names.len(), 1, "{name}");
        assert!(names[0].bounds().is_some_and(|b| b.y1 < 44.0), "{name}: {:?}", names[0].bounds());
    }
    app.page = Page::Detail(0);
    assert_eq!(app.title(), None);
}
