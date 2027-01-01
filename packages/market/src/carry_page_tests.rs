use eframe::egui;

use super::*;
use crate::carry::tests::own;
use crate::carry::Item;
use crate::catalog::{Catalog, Installed};
use crate::TERMINAL;

fn item(source: Source) -> Item {
    Item { name: String::new(), source }
}

fn pacman(name: &str) -> Source {
    Source::Pacman(vec![name.into()])
}

/// An Agora with these tests' catalog and a list just opened.
fn opened(list: List, installed: Installed) -> App {
    let mut app = App { installed, ..App::bare(yggdrasil_ui::theme::palette_with(true, None, false)) };
    app.apps = own();
    app.name_flags = vec![None; app.apps.len()];
    app.catalogs = vec![Catalog { apps: own(), ..Default::default() }];
    app.carry_news(News::Opened(Ok(Some((list, Known::default())))));
    app
}

/// Something that runs already, so that what is started here waits and no program is.
fn at_work(app: &mut App) -> install::Shared {
    let job = install::queued("other", "Other", install::Op::Install);
    job.lock().unwrap().status = install::Status::Running;
    app.jobs.push(job.clone());
    job
}

fn a_list() -> List {
    List {
        saved: "2026-12-30".into(),
        apps: vec![
            item(Source::Pacman(vec!["painter".into(), "painter-brushes".into()])),
            item(Source::Component("companion".into())),
            item(pacman("companion-cards")),
            item(pacman("vlc")),
            item(Source::Aur(vec!["unknown-bin".into()])),
        ],
        others: vec![item(pacman("dkms"))],
    }
}

fn names(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|r| r.name.as_str()).collect()
}

/// One frame of the page: its texts and where they are.
fn page(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 900.0));
    let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| app.page_carry(ui, ctx));
    out.textures_delta.clear();
    let texts = out.shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
        _ => None,
    });
    texts.collect()
}

fn click(ctx: &egui::Context, app: &mut App, words: &str) {
    let texts = page(ctx, app, vec![]);
    let at = texts.iter().find(|t| t.0 == words).unwrap_or_else(|| panic!("no {words:?} in {texts:?}")).1.center();
    let button =
        |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    page(ctx, app, vec![egui::Event::PointerMoved(at), button(true)]);
    page(ctx, app, vec![button(false)]);
}

#[test]
fn apps_are_ticked_and_other_packages_are_not() {
    let app = opened(a_list(), Installed::default());
    assert_eq!(names(&app.ticked()), ["Painter", "Companion", "Cards", "vlc", "unknown-bin"]);
}

#[test]
fn a_click_ticks_and_an_add_on_follows_its_app() {
    let ctx = egui::Context::default();
    let mut app = opened(a_list(), Installed::default());
    click(&ctx, &mut app, "dkms");
    assert!(names(&app.ticked()).contains(&"dkms"));
    click(&ctx, &mut app, "Companion");
    assert_eq!(names(&app.ticked()), ["Painter", "vlc", "unknown-bin", "dkms"], "Cards is an add-on of Companion");
    let texts = page(&ctx, &mut app, vec![]);
    assert!(texts.iter().any(|t| t.0 == "needs Companion"), "{texts:?}");
    assert!(texts.iter().any(|t| t.0 == "Install 4"), "{texts:?}");
    assert!(texts.iter().any(|t| t.0 == "App list from December 30, 2026"), "{texts:?}");
}

/// The reviewed apps are jobs of Agora's, the add-on waits for its app, and the terminal opens when nothing else is at work.
#[test]
fn what_is_ticked_is_installed_in_turn() {
    let ctx = egui::Context::default();
    let mut app = opened(a_list(), Installed::default());
    let other = at_work(&mut app);
    click(&ctx, &mut app, "Install 5");
    let has_job = |app: &App, id: &str| app.job_snapshot(id).is_some_and(|j| j.status == install::Status::Queued);
    assert!(has_job(&app, "painter"));
    assert!(!has_job(&app, "cards"), "its app is not here yet");
    assert!(TERMINAL.with_borrow(Vec::is_empty), "something is at work");
    click(&ctx, &mut app, "Install 5");
    assert_eq!(app.jobs.iter().filter(|j| j.lock().unwrap().id == "painter").count(), 1, "a second press does nothing");

    let parent = install::queued("companion", "Companion", install::Op::Install);
    app.jobs.push(parent.clone());
    app.carry.add_ons = vec!["cards".into()];
    app.bring_the_rest(&ctx);
    assert_eq!(app.carry.add_ons, ["cards"], "it still waits");
    app.installed.pacman = ["painter", "painter-brushes", "companion-git"].map(String::from).into();
    app.installed.components = vec![("companion".into(), vec!["companion-git".into()])];
    app.bring_the_rest(&ctx);
    assert!(has_job(&app, "cards") && app.carry.add_ons.is_empty());
    assert!(TERMINAL.with_borrow(Vec::is_empty));

    for j in &app.jobs {
        j.lock().unwrap().status = install::Status::Done;
    }
    drop(other);
    app.bring_the_rest(&ctx);
    app.bring_the_rest(&ctx);
    // a computer without package lists, such as the one that runs these tests, begins with the full update
    let first = if yggdrasil_updates::lists_missing() { "sudo pacman -Syu; " } else { "" };
    assert_eq!(TERMINAL.take(), [format!("{first}sudo pacman -S --needed vlc; yay -S --needed unknown-bin")], "once");
}

/// An app with a caution is asked about, and until that is answered nothing else that waits goes on.
#[test]
fn a_caution_in_the_list_is_asked_about_before_the_rest_goes_on() {
    let ctx = egui::Context::default();
    let mut app = opened(a_list(), Installed::default());
    (app.apps[0].caution, app.apps[3].caution) = ("One thing.".into(), "Another.".into());
    click(&ctx, &mut app, "Install 5");
    assert_eq!(app.cautions, ["painter", "companion"]);
    app.bring_the_rest(&ctx);
    assert!(app.jobs.is_empty() && TERMINAL.with_borrow(Vec::is_empty));
    assert_eq!(app.carry.add_ons, ["cards"], "its app may still come");
    app.cautions.clear();
    app.bring_the_rest(&ctx);
    assert!(app.carry.add_ons.is_empty() && app.jobs.is_empty());
    assert_eq!(TERMINAL.take().len(), 1);
}

#[test]
fn an_add_on_is_forgotten_when_its_app_was_not_installed() {
    let ctx = egui::Context::default();
    let mut app = opened(a_list(), Installed::default());
    let parent = install::queued("companion", "Companion", install::Op::Install);
    parent.lock().unwrap().status = install::Status::Cancelled;
    app.jobs.push(parent);
    app.carry.add_ons = vec!["cards".into()];
    app.bring_the_rest(&ctx);
    assert!(app.carry.add_ons.is_empty() && app.job_snapshot("cards").is_none());
}

#[test]
fn what_was_installed_meanwhile_is_said_to_be_here() {
    let ctx = egui::Context::default();
    let mut app = opened(a_list(), Installed::default());
    app.tx.send(Msg::Installed(Installed { pacman: ["vlc".to_string()].into(), ..Default::default() })).unwrap();
    app.receive(&ctx);
    assert!(!names(&app.ticked()).contains(&"vlc"));
    let texts = page(&ctx, &mut app, vec![]);
    assert!(texts.iter().any(|t| t.0 == "Already installed (1)"), "{texts:?}");
}

#[test]
fn a_file_that_is_no_list_is_said_and_the_one_before_stays() {
    let ctx = egui::Context::default();
    let mut app = opened(a_list(), Installed::default());
    app.carry_news(News::Opened(crate::carry::read("{}").map(|l| Some((l, Known::default())))));
    let texts = page(&ctx, &mut app, vec![]);
    assert!(texts.iter().any(|t| t.0.contains("isn't an app list")), "{texts:?}");
    assert_eq!(app.ticked().len(), 5);
}

#[test]
fn a_day_is_written_out_only_when_it_is_one() {
    assert_eq!(long_day("2026-12-30"), "December 30, 2026");
    for no in ["", "2026-13-01", "2026-00-10", "2026-12-32", "2026-12", "2026-12-30-1", "----------"] {
        assert_eq!(long_day(no), "", "{no}");
    }
}
