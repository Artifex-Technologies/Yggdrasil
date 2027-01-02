//! What a screen reader finds in the Event Viewer, and where the keyboard goes in it (YGG-239).

use eframe::egui::accesskit::Role;
use eframe::egui::Key;
use yggdrasil_ui::testing::Window;

use super::*;

/// The window with the made-up entries, once they are read.
fn open(log: Log) -> Window<App> {
    let ctx = egui::Context::default();
    let mut w = Window::open(App::new(&ctx, log, Some(Demo::load())), vec2(1180.0, 760.0));
    read(&mut w);
    w
}

fn read(w: &mut Window<App>) {
    for _ in 0..500 {
        w.rest();
        if !w.app.loading {
            return w.rest();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("it never stops reading");
}

/// The entry shown as the `n`th, as a reader says it.
fn said(w: &Window<App>, n: usize) -> String {
    let e = &w.app.rows[w.app.shown[n]].e;
    format!("{}, {}: {}", e.level.name(), e.source, e.first_line())
}

#[test]
fn every_control_has_a_name() {
    let mut w = open(Log::System);
    let list = w.nodes().filter(|n| n.role() == Role::ListBoxOption).count();
    assert!(list > 5, "{list}");
    // (two entries may read the same: not all_named)
    for name in ["Find", "Live", "Boot", "Time range", "Refresh", "Export", "Services", "Problems", "Error"] {
        w.node(name);
    }
    w.app.selected = Some(w.app.rows[0].seq);
    w.rest();
    w.node("Message");
    open(Log::Problems).all_named();
}

#[test]
fn an_open_drop_down_closes_when_tab_leaves_it() {
    let mut w = open(Log::System);
    for name in ["Boot", "Time range"] {
        w.drop_down_closes(name);
    }
}

/// The list is one stop for Tab, and the arrows choose in it; a filter that takes the chosen entry away leaves the keyboard at its place.
#[test]
fn the_entries_are_gone_through_with_the_keyboard() {
    let mut w = open(Log::System);
    let first = said(&w, 0);
    w.tab_to(&first);
    assert_eq!(w.app.selected, None);
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), w.app.selected), (said(&w, 1), Some(w.app.rows[w.app.shown[1]].seq)));
    let last = w.app.shown.len() - 1;
    w.press(Key::End);
    assert_eq!((w.at(), w.app.selected), (said(&w, last), Some(w.app.rows[w.app.shown[last]].seq)));
    // Enter closes its details, and the arrows go on from there
    w.press(Key::Enter);
    assert_eq!((w.at(), w.app.selected), (said(&w, last), None));
    w.press(Key::ArrowUp);
    assert_eq!(w.at(), said(&w, last - 1));

    let gone = w.app.rows[w.app.shown[last - 1]].e.level;
    w.app.levels[gone.index()] = false;
    w.app.refilter();
    w.rest();
    let end = w.app.shown.len() - 1;
    assert!(end > 0);
    assert_eq!(w.at(), said(&w, end.min(last - 1)));
}

/// The button under the last entry is seen with it, and Tab goes there.
#[test]
fn older_entries_can_be_asked_for_with_the_keyboard() {
    let mut w = open(Log::System);
    w.app.more = true;
    let first = said(&w, 0);
    w.tab_to(&first);
    w.press(Key::End);
    let last = w.app.shown.len() - 1;
    assert_eq!(w.at(), said(&w, last));
    w.press(Key::ArrowDown);
    assert_eq!(w.at(), said(&w, last), "the button is no entry");
    w.press(Key::Tab);
    assert_eq!(w.at(), "Load older entries");
}

/// The arrow keys of the window, with nothing that has the keyboard, bring it to the entry they choose.
#[test]
fn an_entry_chosen_from_anywhere_is_read_out_and_seen() {
    let mut w = open(Log::System);
    w.press(Key::ArrowDown);
    assert_eq!((w.at(), w.app.selected), (said(&w, 0), Some(w.app.rows[w.app.shown[0]].seq)));
}

#[test]
fn a_problem_opens_and_gives_the_keyboard_back() {
    let mut w = open(Log::Problems);
    w.press(Key::ArrowDown);
    w.press(Key::ArrowDown);
    let (at, id) = (w.at(), w.app.problems_selected());
    assert!(id.is_some() && w.node(&at).is_selected() == Some(true), "{at}");
    w.press(Key::Enter);
    read(&mut w);
    assert!(matches!(w.app.log, Log::Problem { .. }));
    w.press(Key::Escape);
    assert_eq!((w.at(), w.app.problems_selected()), (at, id));
}

/// What there is no room for ends in dots, in the logs and among the problems, also in a narrow window: nothing is cut in a letter.
#[test]
fn long_lines_end_in_dots() {
    for log in [Log::Security, Log::Problems] {
        let mut w = open(log.clone());
        for size in [vec2(1180.0, 760.0), vec2(760.0, 560.0)] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
            let mut draw = || w.ctx.clone().run_ui(input.clone(), |ui| eframe::App::ui(&mut w.app, ui, &mut eframe::Frame::_new_kittest()));
            draw().textures_delta.clear();
            let out = draw();
            let all = yggdrasil_ui::testing::paints(&out.shapes);
            let cut: Vec<_> = all.iter().filter(|p| p.words.is_some() && p.rect.right() > p.clip.right() + 1.0).map(|p| &p.words).collect();
            assert!(cut.is_empty(), "{log:?} {size}: {cut:?}");
            assert!(all.iter().any(|p| p.cut_short), "{log:?} {size}: a line that is too long is among them");
        }
    }
}

#[test]
fn one_entry_is_not_called_entries() {
    assert_eq!([0, 1, 12].map(entries), ["0 entries", "1 entry", "12 entries"]);
}
