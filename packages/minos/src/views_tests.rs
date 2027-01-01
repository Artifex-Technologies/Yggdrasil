//! A folder's own view, in Minos's own window.

use super::undo_tests::{apart, Window};
use super::views::Own;
use super::*;

fn first(w: &Window) -> String {
    let pane = &w.app.panes[0];
    let t = &pane.tabs[pane.active];
    let group = w.app.st.group_in(&t.dir());
    t.shown()[t.order(false, group)[0]].name.clone()
}

#[test]
fn a_folder_keeps_its_own_view_and_can_go_back() {
    apart("views_tests::a_folder_keeps_its_own_view_and_can_go_back", |d| {
        let mut w = Window::new(d);
        for (f, text) in [
            ("Bills/a.txt", "1"),
            ("Bills/b.txt", "long"),
            ("Bills/2025/c.txt", "1"),
            ("Bills/2025/d.txt", "long"),
            ("Else/a.txt", "1"),
            ("Else/b.txt", "long"),
        ] {
            w.file(f, text);
        }
        let go = |w: &mut Window, dir: &str| {
            w.act(vec![Action::Go(0, w.home.join(dir))]);
            w.until("the list is there", |w| w.says(".txt"));
        };
        let size = Sort { key: SortKey::Size, descending: true };
        let state = |w: &Window, dir: &str| (w.app.st.view_in(&w.home.join(dir)), w.app.panes[0].sort);

        go(&mut w, "Bills");
        w.app.apply(&w.ctx.clone(), vec![Action::OwnView(0, Own::Keep), Action::SetSort(0, size), Action::SetGroup(0, GroupBy::Size)]);
        w.draw(Default::default(), vec![]);
        assert_eq!(w.app.panes[0].sort, size);
        w.act(vec![Action::SetGroup(0, GroupBy::None)]);
        go(&mut w, "Else");
        assert_eq!((first(&w), state(&w, "Else")), ("a.txt".into(), (ViewMode::Details, Sort::default())), "the others stay as they were");

        // back in it, its order is there, also for a new tab, and the folder in it has the usual one until told
        go(&mut w, "Bills");
        assert_eq!(w.app.panes[0].sort, size);
        go(&mut w, "Bills/2025");
        assert_eq!(first(&w), "c.txt");
        go(&mut w, "Bills");
        w.act(vec![Action::OwnView(0, Own::InsideToo(true)), Action::SetView(0, ViewMode::Gallery)]);
        go(&mut w, "Bills/2025");
        assert_eq!((first(&w), state(&w, "Bills/2025")), ("d.txt".into(), (ViewMode::Gallery, size)));
        assert_eq!(state(&w, "Else").0, ViewMode::Details);

        // a change in there is for the view it has, which is the one above
        w.act(vec![Action::SetView(0, ViewMode::Details)]);
        assert_eq!(state(&w, "Bills").0, ViewMode::Details);

        go(&mut w, "Bills");
        w.act(vec![Action::OwnView(0, Own::Usual)]);
        assert_eq!((state(&w, "Bills").1, w.app.st.folder_views.len()), (Sort::default(), 0));

        // without one, a change is for every folder
        w.act(vec![Action::SetSort(0, size)]);
        go(&mut w, "Else");
        assert_eq!(first(&w), "b.txt");
        assert!(w.home.join("Bills").read_dir().unwrap().count() == 3, "nothing is written into the folder");
    });
}

/// Whatever Tab comes to in the list has a name, the edges between its columns as well.
#[test]
fn the_edges_of_the_columns_have_names() {
    apart("views_tests::the_edges_of_the_columns_have_names", |d| {
        let mut w = Window::new(d);
        w.file("Documents/a.txt", "alpha");
        w.act(vec![Action::Go(0, w.home.join("Documents"))]);
        w.until("the list is there", |w| w.says("a.txt"));
        w.ctx.enable_accesskit();
        let mut nodes = vec![];
        for _ in 0..3 {
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 760.0)));
            let input = egui::RawInput { screen_rect, ..Default::default() };
            let mut out = w.ctx.run_ui(input, |ui| eframe::App::ui(&mut w.app, ui, &mut eframe::Frame::_new_kittest()));
            out.textures_delta.clear();
            nodes = out.platform_output.accesskit_update.unwrap().nodes;
        }
        let mut edges: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::Role::Splitter)
            .map(|(_, n)| n.label().unwrap_or("no name").to_string())
            .collect();
        edges.sort();
        edges.retain(|e| e != "Resize panel");
        assert_eq!(edges, ["Right edge of Date modified", "Right edge of Size", "Right edge of Type"]);
        use egui::accesskit::Action::Click;
        let nameless: Vec<_> = nodes
            .iter()
            .map(|(_, n)| n)
            .filter(|n| n.supports_action(Click) && n.label().or(n.value()).unwrap_or_default().trim().is_empty())
            // (a cell of the list is a container of its words)
            .filter(|n| !matches!(n.role(), egui::Role::ScrollBar | egui::Role::GenericContainer))
            .collect();
        assert!(nameless.is_empty(), "{nameless:#?}");
    });
}

/// YGG-172.
#[test]
fn the_transfers_are_open_or_folded_as_they_were_left() {
    apart("views_tests::the_transfers_are_open_or_folded_as_they_were_left", |d| {
        // one start of Minos: what is there of the panel, and after a click on the bottom bar's line
        let start = || {
            let mut w = Window::new(d);
            // the window saves by itself a second after the last time, and a busy computer takes that long to draw it
            w.app.last_saved += std::time::Duration::from_secs(3600);
            let open = w.app.transfers.expanded;
            w.app.transfers.demo("failed");
            w.app.transfers.expanded = open;
            w.draw(Default::default(), vec![]);
            let before = w.says("transfers completed");
            w.click("2 failed");
            let after = w.says("transfers completed");
            assert!(w.app.dirty, "it is kept");
            w.app.save();
            (before, after)
        };
        assert_eq!(start(), (false, true), "at first only the line in the bottom bar");
        assert_eq!(start(), (true, false));
        assert_eq!(start(), (false, true));
    });
}
