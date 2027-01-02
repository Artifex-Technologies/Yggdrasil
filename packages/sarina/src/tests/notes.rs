//! The page with Sarina's notes, on the stand-in's made-up vault and without a window.

use super::*;
use crate::notes_page::Tab;

fn on_notes(ctx: &egui::Context, name: &str, notes: usize) -> (App, standin::StandIn, PathBuf) {
    let (mut app, s, dir) = on_stand_in(ctx, name, standin::Options { notes, ..Default::default() });
    app.view = View::Memory;
    until(ctx, &mut app, "the notes", |app| app.model.vault.read);
    (app, s, dir)
}

fn labels(out: &egui::FullOutput) -> Vec<String> {
    let update = out.platform_output.accesskit_update.as_ref().expect("AccessKit is on");
    update.nodes.iter().flat_map(|(_, n)| [n.label(), n.value()]).flatten().map(str::to_owned).collect()
}

/// Without the op the page is the review queue as before; with it the notes come first and the queue has a tab of its own.
#[test]
fn the_notes_show_only_when_the_host_has_them() {
    let ctx = context();
    let mut app = offline(&ctx, &[proto::OP_MEMORY]);
    app.view = View::Memory;
    let got = names(&ctx, &mut app);
    assert!(!got.contains("Map") && got.contains("Nothing to review."), "{got:?}");
    assert!(app.model.take_outbox().is_empty(), "nothing is asked for that is not offered");
    let mut app = offline(&ctx, &[proto::OP_NOTES, proto::OP_NOTE]);
    assert!(names(&ctx, &mut app).contains("Memory"));
    assert!(app.model.take_outbox().is_empty(), "nor before the page is open");
    app.view = View::Memory;
    let got = names(&ctx, &mut app);
    assert!(got.contains("Map") && got.contains("List") && !got.iter().any(|n| n.starts_with("To review")), "{got:?}");
    let asked = app.model.take_outbox();
    assert_eq!(asked.len(), 1, "once, however many frames there are: {asked:?}");
    assert!(asked[0].contains(r#""op":"notes""#), "{asked:?}");
}

/// The link to Sarina drops for a moment: the page is still open when it is back.
#[test]
fn the_page_stays_open_while_the_link_is_down() {
    let ctx = context();
    let mut app = offline(&ctx, &[proto::OP_NOTES, proto::OP_NOTE]);
    app.view = View::Memory;
    app.model.link = Link::Connecting;
    frame(&ctx, &mut app);
    assert!(app.view == View::Memory);
    app.model.link = Link::Up;
    assert!(names(&ctx, &mut app).contains("Map"));
    app.model.ops.clear();
    frame(&ctx, &mut app);
    assert!(app.view == View::Conversation, "a host without the notes has no such page");
}

/// The line that says how the map is moved was cut off at the right with large text: where it does not fit beside the buttons it is below them,
/// on as many lines as it takes.
#[test]
fn how_the_map_is_moved_can_be_read_in_a_narrow_window() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "hint", 0);
    app.notes.tab = Tab::Map;
    // (680 by 440 is the smallest window; 629 points is the usual one with text at 175 %. Nothing draws a second frame after a new size)
    let (usual, least) = (vec2(1100.0, 740.0), vec2(680.0, 440.0));
    for (size, zoom) in [(usual, 1.0), (usual, 1.0), (least, 1.0), (usual, 1.0), (usual, 1.75), (least, 1.0)] {
        ctx.set_zoom_factor(zoom);
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size / zoom));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.draw(ui));
        out.textures_delta.clear();
        let hint = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with("Drag to rotate") => Some((t.visual_bounding_rect(), s.clip_rect)),
            _ => None,
        });
        let (at, seen) = hint.unwrap_or_else(|| panic!("{size:?} at {zoom}: no such line"));
        assert!(seen.expand(0.5).contains_rect(at), "{size:?} at {zoom}: {at:?} in {seen:?}");
        // (drawn twice only when its place changes, not for as long as the page is open; a new zoom is there from the second frame)
        let passes = [0, 1].map(|_| {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.draw(ui));
            out.textures_delta.clear();
            out.platform_output.num_completed_passes
        });
        assert_eq!(passes[1], 1, "{size:?} at {zoom}");
    }
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The list has every note, a click opens it with its text and links, and Escape closes it.
#[test]
fn a_note_is_opened_from_the_list() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "list", 0);
    app.notes.tab = Tab::List;
    app.notes.search = "restore file".into();
    frame(&ctx, &mut app);
    let out = frame(&ctx, &mut app);
    assert!(labels(&out).iter().any(|l| l == "1 note") && labels(&out).iter().any(|l| l == "Guides (1)"), "{:?}", labels(&out));
    let row = labels(&out).into_iter().find(|l| l.starts_with("Restore a file, ")).unwrap();
    click(&ctx, &mut app, centre_of(&out, &row), 1.0e4);
    until(&ctx, &mut app, "the text", |app| matches!(&app.model.vault.open, Some(o) if matches!(o.text, Some(Ok(_)))));
    let out = frame(&ctx, &mut app);
    let got = labels(&out);
    assert!(got.iter().any(|l| l.contains("A made-up note about")), "{got:?}");
    assert!(
        !got.iter().any(|l| l.contains("status: active") || l.contains("# Restore a file")),
        "neither its settings nor its title again: {got:?}"
    );
    assert!(got.contains(&"Links to".to_owned()) && got.contains(&"Linked from".to_owned()), "{got:?}");
    frame_with(&ctx, &mut app, vec![key(Key::Escape)]);
    assert_eq!(app.model.vault.open, None);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A click on a star opens its note; the middle of the map is empty of other meanings.
#[test]
fn a_star_is_opened_with_a_click_and_the_keys_turn_the_tree() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "map", 0);
    run(&ctx, &mut app, vec![], Some(1.0e4), true);
    let out = run(&ctx, &mut app, vec![], Some(1.0e4 + 1.0), true);
    let map = labels(&out).into_iter().find(|l| l.starts_with("Map of ")).expect("the map says what it is");
    assert_eq!(map, format!("Map of {} notes in 8 folders. The list shows the same notes.", app.model.vault.notes.len()));
    let (path, at) = app.notes.seen("Garden plan").unwrap();
    click(&ctx, &mut app, at, 1.0e4 + 2.0);
    assert_eq!(app.model.vault.open.as_ref().map(|o| o.path.as_str()), Some(path.as_str()));
    // the click gave the map the keyboard
    let before = app.notes.eye();
    run(&ctx, &mut app, vec![key(Key::ArrowLeft)], Some(1.0e4 + 3.0), true);
    let turned = app.notes.eye();
    assert!(turned.turn != before.turn && turned.zoom == before.zoom, "{before:?} {turned:?}");
    run(&ctx, &mut app, vec![key(Key::Plus)], Some(1.0e4 + 4.0), true);
    assert!(app.notes.eye().zoom > turned.zoom);
    run(&ctx, &mut app, vec![key(Key::Home)], Some(1.0e4 + 5.0), true);
    run(&ctx, &mut app, vec![], Some(1.0e4 + 6.0), true);
    assert_eq!(app.notes.eye(), crate::map::Eye::default(), "back to the whole tree");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the wheel makes larger stays under the pointer.
#[test]
fn the_wheel_zooms_to_the_pointer() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "wheel", 0);
    run(&ctx, &mut app, vec![], Some(1.0e4), true);
    let (_, at) = app.notes.seen("Garden plan").unwrap();
    let wheel = |y| egui::Event::MouseWheel {
        source: egui::MouseWheelSource::Wheel,
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, y),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    run(&ctx, &mut app, vec![egui::Event::PointerMoved(at), wheel(120.0)], Some(1.0e4 + 1.0), true);
    for i in 1..30 {
        run(&ctx, &mut app, vec![], Some(1.0e4 + 1.0 + i as f64 / 60.0), true);
    }
    assert!(app.notes.eye().zoom > 1.2, "{:?}", app.notes.eye());
    let (_, now) = app.notes.seen("Garden plan").unwrap();
    // (a star in front of the middle moves a little more than the middle)
    assert!(now.distance(at) < 14.0, "{at:?} {now:?}");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Nothing is drawn while nothing happens, also with 5,000 notes; what changes on the disk comes by itself.
#[test]
fn a_still_map_asks_for_no_frame_and_follows_the_disk() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "still", 5000);
    assert_eq!(app.model.vault.notes.len(), 5000);
    for i in 0..4 {
        run(&ctx, &mut app, vec![], Some(1.0e4 + i as f64), true);
    }
    let out = run(&ctx, &mut app, vec![], Some(1.0e4 + 9.0), true);
    assert!(repaint_in(&out) > Duration::from_secs(60), "{:?}", repaint_in(&out));
    s.change_note("Talks/A new one.md", Some("# A new one\n\nSee [[Tea]].\n"));
    s.change_note("Talks/Bread.md", None);
    until(&ctx, &mut app, "the change", |app| {
        app.model.vault.notes.contains_key("Talks/A new one.md") && app.notes.seen("Bread").is_none()
    });
    assert_eq!(app.model.vault.notes["Talks/A new one.md"].links, ["Talks/Tea.md"]);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The notes that Sarina's tools name are marked, in words too, until the next run begins.
#[test]
fn the_notes_of_the_last_answer_are_named() {
    let ctx = context();
    let opts = standin::Options { first: "what do my notes say about backups?", ..Default::default() };
    let dir = std::env::temp_dir().join(format!("ygg-sarina-used-{}", std::process::id()));
    let path = proto::socket_in(&dir);
    let s = standin::StandIn::start(&path, standin::Options { preplay: true, ..opts }).unwrap();
    let mut app = App::new(&ctx, Ok(path));
    app.view = View::Memory;
    until(&ctx, &mut app, "the run", |app| app.model.used.len() == 4 && app.model.vault.read);
    let got = names(&ctx, &mut app);
    assert!(got.contains("Sarina is looking at:") && got.contains("Restore a file"), "{got:?}");
    app.model.answer("ap-n", proto::DENY, "");
    until(&ctx, &mut app, "the end", |app| app.model.run.is_none());
    assert!(names(&ctx, &mut app).contains("Looked at for the last answer:"));
    app.model.send("hello");
    until(&ctx, &mut app, "the next run", |app| app.model.used.is_empty());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The panel at the left keeps its width (each row with an X used to be wider than it, and made it grow in every frame).
#[test]
fn the_conversations_keep_their_width() {
    let ctx = context();
    let mut app = offline(&ctx, &[proto::OP_SESSION_DELETE, proto::OP_TIERS]);
    frame(&ctx, &mut app);
    let width = |out: &egui::FullOutput| centre_of(out, "Tiers").x;
    let first = width(&frame(&ctx, &mut app));
    for _ in 0..20 {
        frame(&ctx, &mut app);
    }
    assert_eq!(width(&frame(&ctx, &mut app)), first);
}

/// How long a frame takes with 5,000 notes: `cargo test --release --features demo -- --ignored --nocapture frame_with`.
#[test]
#[ignore = "a measurement"]
fn a_frame_with_many_notes() {
    let ctx = context();
    for n in [0, 5000] {
        let (mut app, s, dir) = on_notes(&ctx, "time", n);
        let t = Instant::now();
        let tree = yggdrasil_sarina::tree::grow(&app.model.vault.notes);
        let grown = t.elapsed();
        let mut took = Vec::new();
        for i in 0..60 {
            app.notes.turn_by(0.05);
            let t = Instant::now();
            let out = run(&ctx, &mut app, vec![], Some(2.0e4 + i as f64 / 60.0), true);
            ctx.tessellate(out.shapes, out.pixels_per_point);
            took.push(t.elapsed());
        }
        took.sort();
        eprintln!(
            "{} notes, {} threads: grown in {grown:?}, a frame {:?}, the slowest {:?}",
            tree.stars.len(),
            tree.threads.len(),
            took[30],
            took[59]
        );
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn open(ctx: &egui::Context, app: &mut App, path: &str) {
    app.act(Act::OpenNote(path.into()));
    frame(ctx, app);
    until(ctx, app, "the text", |app| app.model.vault.open.as_ref().is_some_and(|o| o.path == path) && app.model.vault.shown().is_some());
    frame(ctx, app);
}

fn press(ctx: &egui::Context, app: &mut App, name: &str) -> egui::FullOutput {
    let out = frame(ctx, app);
    click(ctx, app, centre_of(&out, name), ctx.input(|i| i.time) + 1.0);
    frame(ctx, app)
}

/// Opens the note, begins to change it and types WORDS into it.
fn change(ctx: &egui::Context, app: &mut App, path: &str, words: &str) {
    open(ctx, app, path);
    press(ctx, app, "Edit the note");
    let out = frame(ctx, app);
    click(ctx, app, centre_of(&out, "Note text"), ctx.input(|i| i.time) + 1.0);
    frame_with(ctx, app, vec![egui::Event::Text(words.into())]);
    assert!(app.model.vault.unsaved(), "{:?}", app.model.vault.draft);
}

fn ctrl_s() -> Vec<egui::Event> {
    let mut e = key(Key::S);
    if let egui::Event::Key { modifiers, .. } = &mut e {
        *modifiers = egui::Modifiers::COMMAND;
    }
    vec![egui::Event::ModifiersChanged(egui::Modifiers::COMMAND), e, egui::Event::ModifiersChanged(egui::Modifiers::NONE)]
}

/// A link in the text leads to its note; one to no note says so, and is nothing to press.
#[test]
fn the_links_in_a_text_work() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "links", 0);
    app.notes.tab = Tab::List;
    s.change_note("Talks/Tea.md", Some("# Tea\n\n## Kinds\n\nWith [[Herbs|leaves of my own]] or [[Nothing yet]]."));
    until(&ctx, &mut app, "the change", |app| app.model.vault.notes["Talks/Tea.md"].links == ["Projects/Garden/Herbs.md"]);
    open(&ctx, &mut app, "Talks/Tea.md");
    let out = frame(&ctx, &mut app);
    let got = labels(&out);
    assert!(got.contains(&"Kinds".to_owned()) && got.contains(&"Nothing yet".to_owned()), "{got:?}");
    assert!(!got.iter().any(|l| l.contains("[[") || l.contains("##")), "{got:?}");
    let update = out.platform_output.accesskit_update.as_ref().unwrap();
    let pressed = |name: &str| update.nodes.iter().any(|(_, n)| n.label() == Some(name) && n.role() == egui::accesskit::Role::Link);
    let of = |name: &str| update.nodes.iter().filter(|(_, n)| n.label() == Some(name) || n.value() == Some(name)).collect::<Vec<_>>();
    assert!(pressed("leaves of my own") && !pressed("Nothing yet"), "{:?} {:?}", of("leaves of my own"), of("Nothing yet"));
    press(&ctx, &mut app, "leaves of my own");
    assert_eq!(app.model.vault.open.as_ref().unwrap().path, "Projects/Garden/Herbs.md");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ctrl+S saves; a note that Sarina's programs never change has no way to be changed here.
#[test]
fn a_note_is_changed_and_saved() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "edit", 0);
    app.notes.tab = Tab::List;
    change(&ctx, &mut app, "Talks/Chess.md", "More on [[Tea]].");
    frame_with(&ctx, &mut app, ctrl_s());
    until(&ctx, &mut app, "the note saved", |app| app.model.vault.draft.is_none());
    assert!(app.model.vault.shown().unwrap().text.contains("More on [[Tea]]."), "{:?}", app.model.vault.shown());
    until(&ctx, &mut app, "its links", |app| app.model.vault.notes["Talks/Chess.md"].links.len() == 2);
    // an empty one is refused, and the text to change is still there
    change(&ctx, &mut app, "Talks/Bread.md", "x");
    app.model.vault.draft.as_mut().unwrap().text = " ".into();
    press(&ctx, &mut app, "Save");
    until(&ctx, &mut app, "the refusal", |app| app.model.vault.draft.as_ref().unwrap().failed.is_some());
    assert!(names(&ctx, &mut app).contains("Couldn't save the note: the note would be empty"));
    press(&ctx, &mut app, "Cancel");
    press(&ctx, &mut app, "Discard changes");
    until(&ctx, &mut app, "the end of it", |app| app.model.vault.draft.is_none());
    open(&ctx, &mut app, "Home.md");
    let got = names(&ctx, &mut app);
    assert!(!got.contains("Edit the note") && got.iter().any(|n| n.starts_with("Sarina's programs never change this note")), "{got:?}");
    // nor has any note on a host that cannot save one
    app.model.ops.retain(|o| o != proto::OP_NOTE_SAVE);
    open(&ctx, &mut app, "Talks/Bread.md");
    assert!(!names(&ctx, &mut app).contains("Edit the note"));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another note, Close, Cancel and the end of the window: with changes each asks first, and nothing is lost unasked.
#[test]
fn changes_are_never_lost_unasked() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "unsaved", 0);
    app.notes.tab = Tab::List;
    // without changes nothing is asked
    open(&ctx, &mut app, "Talks/Chess.md");
    press(&ctx, &mut app, "Edit the note");
    press(&ctx, &mut app, "Cancel");
    assert!(app.model.vault.draft.is_none() && app.model.vault.open.is_some());
    change(&ctx, &mut app, "Talks/Chess.md", "mine");
    for name in ["Cancel", "Close the note"] {
        press(&ctx, &mut app, name);
        assert!(names(&ctx, &mut app).contains("Save your changes?"), "{name}");
        press(&ctx, &mut app, "Keep editing");
        assert!(app.model.vault.unsaved() && app.notes.leave.is_none(), "{name}");
    }
    // Escape in the text is no "Close"
    frame_with(&ctx, &mut app, vec![key(Key::Escape)]);
    frame(&ctx, &mut app);
    assert!(app.model.vault.unsaved() && app.notes.leave.is_none());
    // the window, from whichever page
    app.view = View::Conversation;
    let mut input =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))), ..Default::default() };
    input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().events.push(egui::ViewportEvent::Close);
    let mut out = ctx.run_ui(input, |ui| app.draw(ui));
    out.textures_delta.clear();
    let told = |out: &egui::FullOutput, c: egui::ViewportCommand| out.viewport_output[&egui::ViewportId::ROOT].commands.contains(&c);
    assert!(told(&out, egui::ViewportCommand::CancelClose));
    assert!(names(&ctx, &mut app).contains("Save your changes?"));
    press(&ctx, &mut app, "Keep editing");
    app.view = View::Memory;
    // another note: saved first, then opened
    app.act(Act::OpenNote("Talks/Tea.md".into()));
    press(&ctx, &mut app, "Save");
    until(&ctx, &mut app, "the other note", |app| app.model.vault.open.as_ref().unwrap().path == "Talks/Tea.md");
    open(&ctx, &mut app, "Talks/Chess.md");
    assert!(app.model.vault.shown().unwrap().text.contains("mine"));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Sarina writes into the note while it is changed here: both texts are there to look at, and the person chooses.
#[test]
fn a_note_changed_by_sarina_meanwhile_is_asked_about() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "meanwhile", 0);
    app.notes.tab = Tab::List;
    change(&ctx, &mut app, "Talks/Chess.md", "mine");
    let mine = app.model.vault.draft.as_ref().unwrap().text.clone();
    s.change_note("Talks/Chess.md", Some("# Chess\n\nHers."));
    until(&ctx, &mut app, "her text", |app| app.model.vault.meanwhile());
    let got = names(&ctx, &mut app);
    assert!(got.contains("This note was changed while you were editing it, most likely by Sarina."), "{got:?}");
    frame_with(&ctx, &mut app, ctrl_s());
    assert!(!app.model.vault.draft.as_ref().unwrap().saving, "Ctrl+S does not go over it");
    let out = press(&ctx, &mut app, "Show the new version");
    assert!(labels(&out).iter().any(|l| l.contains("Hers.")), "{:?}", labels(&out));
    press(&ctx, &mut app, "Show my version");
    press(&ctx, &mut app, "Replace with my version");
    until(&ctx, &mut app, "the note saved", |app| app.model.vault.draft.is_none());
    assert_eq!(app.model.vault.shown().unwrap().text, mine);
    // the other way round
    change(&ctx, &mut app, "Talks/Chess.md", "again");
    s.change_note("Talks/Chess.md", Some("# Chess\n\nHers."));
    until(&ctx, &mut app, "her text", |app| app.model.vault.meanwhile());
    press(&ctx, &mut app, "Use the new version");
    press(&ctx, &mut app, "Discard changes");
    until(&ctx, &mut app, "the end of it", |app| app.model.vault.draft.is_none());
    assert_eq!(app.model.vault.shown().unwrap().text, "# Chess\n\nHers.");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A note of 20,000 lines with links: after the first frame only what is in sight is laid out.
#[test]
fn a_long_note_stays_quick() {
    let ctx = context();
    let (mut app, s, dir) = on_notes(&ctx, "long", 0);
    app.notes.tab = Tab::List;
    let text: String = (0..20_000).map(|i| format!("- {i} [[Tea]]\n")).collect();
    s.change_note("Talks/Chess.md", Some(&text));
    until(&ctx, &mut app, "the change", |app| app.model.vault.notes["Talks/Chess.md"].links.contains(&"Talks/Tea.md".to_owned()));
    open(&ctx, &mut app, "Talks/Chess.md");
    frame(&ctx, &mut app);
    let links = names(&ctx, &mut app).iter().filter(|n| n.starts_with("- ")).count();
    assert!((10..200).contains(&links), "{links}");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}
