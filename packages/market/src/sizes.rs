//! The test that lays out every page of Agora in windows of the sizes people have, at every text size, from a large one down to half
//! of a small laptop's screen, and with a font as wide as OpenDyslexic. It fails when words or a control
//! - are cut off at a side and cannot be brought into sight sideways either, are cut short with dots, or have a word broken in two;
//! - lie over other words or another control, or under something painted;
//! - cannot be scrolled to, or are out of sight when Tab gets there.
//!
//! It says the page, the window's size and the thing, and looks the way Settings' own test does (packages/settings/src/sizes.rs).
//! Each text size is a process of its own: Agora reads it from a settings file, in a made-up home (test_home.rs).

use std::collections::{BTreeSet, HashMap};

use eframe::egui::{accesskit, Event, TouchPhase, Vec2};
use yggdrasil_ui::testing::{broken_words, overlap, paints, wheel, Faults, SLACK};

use super::*;
use crate::carry::{tests::own, Item, Known, List};
use crate::reader_tests::agora;

/// The windows, in the desktop's pixels: larger than usual, the usual one, and the smallest there was before this test; then those
/// that the desktop itself makes: as large as a 1366x768 and a 1024x600 screen leave, and half of the first.
const WINDOWS: [Vec2; 6] =
    [vec2(1720.0, 1300.0), vec2(1180.0, 760.0), vec2(760.0, 480.0), vec2(1350.0, 627.0), vec2(1008.0, 459.0), vec2(683.0, 643.0)];

/// Those of them that Tab is tried in as well.
const WALKED: [Vec2; 2] = [WINDOWS[1], WINDOWS[5]];

/// Higher than any page is long: a window that has all of it in view.
const TALL: f32 = 8000.0;

/// Set for the process that lays them out at one text size: that, and the words for what else is special.
const CHILD: &str = "AGORA_SIZES";

/// Names that are as long as some are.
const LONG: &str = "Xbox and 8BitDo controllers with everything for them";

fn words(n: usize) -> String {
    "a sentence of many words that goes on ".repeat(n).trim_end().into()
}

/// Agora with much on every page, and with long names.
fn full() -> App {
    let mut app = agora();
    for (i, (name, subtitle)) in
        [(LONG, "Battery, lights and alerts for game controllers of every kind"), ("Terminal", ""), ("Flask", "Experiments")]
            .iter()
            .enumerate()
    {
        let mut e = own()[1].clone();
        (e.id, e.name, e.subtitle) = (format!("more-{i}"), name.to_string(), subtitle.to_string());
        (e.category, e.subcategory) = ("Create".into(), ["Graphics & Design", "Reverse Engineering", "Film"][i].into());
        (e.from, e.publisher) = (catalog::os_name().into(), "The Foundation for Long Names".into());
        (e.source, e.preinstalled) = (Source::Pacman(vec![format!("more-{i}")]), false);
        app.apps.push(e);
    }
    app.name_flags = vec![None; app.apps.len()];
    app.catalogs[0].apps = app.apps.clone();
    let shown = [("more-0", "Everything for the controllers, in one place that is easy to find"), ("notes", "Write it down")];
    app.catalogs[0].featured.extend(shown.map(|(id, tag)| (id.into(), tag.into(), "MADE FOR THIS SYSTEM".into())));
    app.online = Some(false);
    app
}

/// A full update that ran: what it says at each `n`.
fn job(n: usize) -> install::Shared {
    use install::{Op, Status};
    let (op, status, title) = [
        (Op::UpdateAll, Status::Running, "All updates"),
        (Op::Install, Status::Running, LONG),
        (Op::Install, Status::Failed(words(4)), LONG),
        (Op::Remove, Status::Cancelled, "Painter"),
        (Op::UpdateAll, Status::Done, "All updates"),
    ][n]
        .clone();
    let job = install::queued(if op == Op::UpdateAll { "*update*" } else { "more-0" }, title, op);
    let mut j = job.lock().unwrap();
    j.phase = "Downloading a-package-with-a-long-name (3 of 12)".into();
    j.log = vec![words(3), "done".into()];
    j.frac = Some(0.4);
    if status == Status::Done {
        j.note = "the new software for the system wasn't installed and the apps from the AUR weren't updated".into();
    }
    if n == 1 {
        // it says nothing any more: Retry
        j.heard = Instant::now() - install::STALL;
    }
    j.status = status;
    drop(j);
    job
}

type Setup = fn(&mut App);

/// Every page, as `setup` leaves it.
fn places() -> Vec<(&'static str, Page, Setup)> {
    fn none(_: &mut App) {}
    fn updates(app: &mut App) {
        let of = |name: &str, aur: bool| catalog::Update {
            name: name.into(),
            old: "1:2.53.r12.gabcdef-1".into(),
            new: "1:2.54.r3.g123456-1".into(),
            aur,
            ..Default::default()
        };
        app.jobs.clear();
        app.update_list = vec![of("mesa", false), of("python-a-library-for-everything", true), of("painter", false)];
        app.installed.updates = vec!["painter".into()];
        app.held_list = vec![of("one-bin", true), of("two-bin", true)];
        app.kept_back = vec!["two-bin".into()];
        app.joined = vec![catalog::Joined { package: "notes-git".into(), name: "Notes".into(), line: words(3) }];
        let hole = holes::Hole { name: "LSB-2027-001".into(), what: words(4), severity: "high".into() };
        app.holes = [("mesa".to_string(), vec![hole])].into();
        app.after = after::tests::after(Some(("run0 a-made-up-repair --of everything", true)), true);
        app.updates_asked = Some(yggdrasil_updates::Asked::Answered);
        app.aur_silent = Some("it didn't respond".into());
    }
    fn detail(app: &mut App, at: usize) {
        let e = &mut app.apps[at];
        (e.appstream, e.note, e.caution) = ("org.example.App".into(), words(3), words(2));
        let shot = |n: usize| details::Shot { url: format!("https://example.org/{n}.png"), caption: words(1) };
        let more = details::Details {
            description: words(30),
            screenshots: vec![shot(0), shot(1)],
            homepage: "https://example.org/a/rather/long/address/of/a/page".into(),
            license: "GPL-3.0-or-later AND LGPL-2.1-or-later AND MIT".into(),
            developer: "The Foundation for Long Names".into(),
            ..Default::default()
        };
        app.details.insert(e.id.clone(), Some(more));
        // (being fetched: nothing is asked of the internet)
        app.img_loading.extend((0..2).map(|n| format!("https://example.org/{n}.png")));
        app.online = Some(true);
    }
    vec![
        ("the question about pictures", Page::Discover, |app| app.online = None),
        ("", Page::Discover, none),
        ("with recent searches", Page::Discover, |app| {
            app.recent.items = vec!["paint".into(), "a longer search for something".into()];
        }),
        ("", Page::Tab("Create"), none),
        ("", Page::Tab("Develop"), none),
        ("", Page::Categories, none),
        ("", Page::Sub("Create".into(), "Graphics & Design".into()), none),
        ("", Page::Updates, updates),
        ("at work", Page::Updates, |app| {
            app.jobs = vec![job(0)];
            app.joined = vec![catalog::Joined { package: "notes-git".into(), name: "Notes".into(), line: "Text in tabs".into() }];
        }),
        ("looking", Page::Updates, |app| (app.checking, app.update_list) = (true, vec![])),
        ("", Page::Activity, |app| {
            app.jobs.extend((0..5).map(job));
            app.last_cmd.insert("more-0".into(), (LONG.into(), install::Op::Install, vec![], install::Undo::default()));
        }),
        ("with details", Page::Activity, |app| {
            app.jobs = vec![job(4)];
            app.show_log.insert("*update*".into());
        }),
        ("what a job printed", Page::Activity, |app| app.reading = Some((LONG.into(), words(40)))),
        ("empty", Page::Activity, |app| app.jobs.clear()),
        ("", Page::History, |app| {
            let more = history::Item { id: "more-0".into(), name: LONG.into(), what: "installed".into(), ..app.installs[0].clone() };
            app.installs.push(more);
        }),
        ("empty", Page::History, |app| app.installs.clear()),
        ("", Page::Carry, |app| app.carry_news(carry_page::News::Saved(Ok(Some(words(2)))))),
        ("at work", Page::Carry, |app| app.carry.busy = Some("Checking what's installed...")),
        ("a list", Page::Carry, |app| {
            let item = |source: Source| Item { name: String::new(), source };
            let pacman = |name: &str| item(Source::Pacman(vec![name.into()]));
            let apps = own().into_iter().map(|e| item(e.source)).chain([pacman("more-0"), item(Source::Aur(vec!["unknown-bin".into()]))]);
            let others = vec![pacman("dkms"), pacman("a-package-with-a-rather-long-name-of-its-own")];
            let list = List { saved: "2026-12-30".into(), apps: apps.collect(), others };
            app.carry_news(carry_page::News::Opened(Ok(Some((list, Known::default())))));
        }),
        ("installed", Page::Detail(0), |app| {
            detail(app, 0);
            let menu = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".local/share/applications");
            std::fs::create_dir_all(&menu).unwrap();
            std::fs::write(menu.join("painter.desktop"), "[Desktop Entry]\nName=Painter\nExec=painter\n").unwrap();
        }),
        ("with its add-ons", Page::Detail(3), none),
        ("an add-on", Page::Detail(4), none),
        ("an add-on without its app", Page::Detail(4), |app| app.installed = Installed::default()),
        ("not reviewed", Page::Detail(5), |app| app.name_flags[5] = Some(names::Flag { words: words(1) })),
        ("a long name", Page::Detail(6), |app| {
            detail(app, 6);
            app.jobs.push(job(1));
            app.apps[6].recommends = vec!["painter".into(), "more-2".into()];
        }),
        ("", Page::Publisher("The Foundation for Long Names".into()), none),
        ("", Page::Sources, |app| {
            app.repos[0].url = "https://example.org/a/catalog/of/many/apps/catalog.json".into();
            app.repos[1].name = "Another catalog with a long name".into();
            app.repo_status[0] = words(1);
            app.status = "That address is already in the list.".into();
        }),
        ("a question", Page::Sources, |app| app.pending_add = Some(app.repos[0].clone())),
        ("", Page::Search, |app| app.search = "a".into()),
        ("a long one", Page::Search, |app| app.search = "something that no catalog in the whole world has".into()),
        ("a question", Page::Detail(3), |app| app.confirm_remove = Some((3, "companion".into()))),
        ("a caution", Page::Detail(0), |app| {
            app.installed.pacman.clear();
            app.apps[0].caution = words(4);
            app.cautions = vec!["painter".into()];
        }),
    ]
}

/// Agora in a window without a screen.
struct Rig {
    ctx: egui::Context,
    app: App,
    time: f64,
    /// in points, and how many pixels one of them is
    size: Vec2,
    zoom: f32,
    /// What the last frame drew: the page, and what is over it, the uppermost last.
    drawn: Vec<(egui::LayerId, Vec<egui::epaint::ClippedShape>)>,
}

/// A control of the page: its name, where it is, and what of it can be clicked.
type Control = (egui::Id, String, Rect, Rect);

impl Rig {
    fn new(app: App, zoom: f32, wide: bool) -> Rig {
        let ctx = egui::Context::default();
        if wide {
            // (as Settings' test has it: egui's own font as large as OpenDyslexic is wide)
            let mut fonts = egui::FontDefinitions::default();
            for (name, scale) in [("Ubuntu-Light", 1.7), ("Hack", 1.22)] {
                std::sync::Arc::make_mut(fonts.font_data.get_mut(name).unwrap()).tweak.scale = scale;
            }
            ctx.set_fonts(fonts);
        }
        ctx.enable_accesskit();
        Rig { ctx, app, time: 0.0, size: vec2(800.0, 600.0), zoom, drawn: vec![] }
    }

    /// A frame after `events`, and the controls in it.
    fn frame(&mut self, events: Vec<Event>) -> Vec<Control> {
        self.time += 0.1;
        let rect = Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let mut input = egui::RawInput { screen_rect: Some(rect), time: Some(self.time), focused: true, events, ..Default::default() };
        input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(1.0);
        let Rig { ctx, app, drawn, .. } = self;
        let mut out = ctx.run_ui(input, |ui| {
            eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest());
            let page = egui::LayerId::background();
            let over: Vec<_> = ctx.memory(|m| m.layer_ids().filter(|l| *l != page && m.areas().is_visible(l)).collect());
            let shapes = |layer| ctx.graphics(|g| g.get(layer).map(|g| g.all_entries().cloned().collect()).unwrap_or_default());
            *drawn = std::iter::once(page).chain(over).map(|layer| (layer, shapes(layer))).collect();
        });
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let name = |id: egui::Id| {
            let node = nodes.iter().find(|(n, _)| *n == id.accesskit_id()).map(|(_, n)| n)?;
            let typed = matches!(node.role(), accesskit::Role::TextInput | accesskit::Role::ComboBox);
            let pressed = typed || node.supports_action(accesskit::Action::Click) && node.role() != accesskit::Role::Label;
            (pressed && node.role() != accesskit::Role::ScrollBar).then(|| node.label().unwrap_or("?").to_string())
        };
        let top = self.drawn.last().unwrap().0;
        self.ctx.viewport(|v| {
            let widgets = v.prev_pass.widgets.get_layer(top);
            widgets.filter_map(|w| Some((w.id, name(w.id)?, w.rect, w.interact_rect.intersect(rect)))).collect()
        })
    }

    /// Frames until nothing moves.
    fn rest(&mut self) -> Vec<Control> {
        let (mut before, mut now) = (self.frame(vec![]), self.frame(vec![]));
        for _ in 0..5 {
            if now == before {
                break;
            }
            (before, now) = (now, self.frame(vec![]));
        }
        assert_eq!(self.ctx.zoom_factor(), self.zoom, "the text size of the settings file");
        now
    }

    /// The wheel over `at`, and what there is then.
    fn scroll(&mut self, at: egui::Pos2, by: Vec2) -> Vec<Control> {
        self.frame(vec![Event::PointerMoved(at), wheel(TouchPhase::Start, Vec2::ZERO), wheel(TouchPhase::Move, by)]);
        self.frame(vec![wheel(TouchPhase::End, Vec2::ZERO), Event::PointerMoved(pos2(-9.0, -9.0))]);
        self.rest()
    }

    fn click(&mut self, pos: egui::Pos2) -> Vec<Control> {
        let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
        let press = |pressed| vec![Event::PointerButton { pos, button, pressed, modifiers }];
        [vec![Event::PointerMoved(pos)], press(true), press(false)].into_iter().for_each(|events| drop(self.frame(events)));
        self.frame(vec![])
    }

    /// What is wrong with what is drawn now. Words and controls that are cut off at a side are only counted (`cut`) with where the
    /// page shows something of them, and those that are not in `whole`: they may be in a row that goes sideways.
    fn look(&self, controls: &[Control], whole: &mut BTreeSet<String>, cut: &mut HashMap<String, Rect>) -> Faults {
        let mut faults = Faults::new();
        let window = Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let mut met = |name: &str, rect: Rect, clip: Rect, control: bool| {
            let (start, end) = (rect.left() > clip.left() - SLACK, rect.right() < clip.right() + SLACK);
            let place = Rect::from_x_y_ranges(clip.x_range(), rect.y_range());
            let mut note = |part: &str, seen: bool| {
                let name = format!("{name}{part} @{}", rect.top().round());
                _ = if seen { whole.insert(name) } else { cut.insert(name, place).is_none() };
            };
            // (of what nearly fills its place, or is wider, each end has to be seen)
            if !control && rect.width() > clip.width() * 0.6 {
                note(" (its start)", start);
                note(" (its end)", end);
            } else {
                note("", start && end);
            }
        };
        for (layer, shapes) in &self.drawn {
            let (paints, top) = (paints(shapes), Some(layer) == self.drawn.last().map(|d| &d.0));
            let mut texts: Vec<(&str, Rect)> = vec![];
            for (n, p) in paints.iter().enumerate() {
                let clip = p.clip.intersect(window);
                let shown = p.rect.intersect(clip);
                let Some(text) = p.words.as_deref().filter(|t| !t.trim().is_empty()) else {
                    if top && p.words.is_none() && shown.is_positive() && !p.rect.contains_rect(clip) {
                        met("a picture", p.rect.shrink(1.0), clip, false);
                    }
                    continue;
                };
                if !p.rect.is_finite() || !clip.is_positive() || p.rect.bottom() < clip.top() || p.rect.top() > clip.bottom() {
                    continue;
                }
                // (what is under a question cannot be scrolled meanwhile, and a field shows as much of what was typed as it has room for)
                if top && text != self.app.search {
                    met(text, p.rect, clip, false);
                }
                if p.cut_short {
                    faults.insert((text.into(), "is cut short with dots".into()));
                }
                if paints[n + 1..].iter().any(|o| o.solid && overlap(shown, o.rect.intersect(o.clip))) {
                    faults.insert((text.into(), "lies under something painted".into()));
                }
                for (other, there) in &texts {
                    if shown.shrink(1.5).intersect(there.shrink(1.5)).is_positive() {
                        faults.insert((text.into(), format!("is painted over \"{other}\"")));
                    }
                }
                texts.push((text, shown));
            }
            if top {
                for (n, (_, name, rect, shown)) in controls.iter().enumerate().filter(|(_, c)| c.3.is_positive()) {
                    // (of one that nearly fills the page its words tell)
                    if rect.width() < self.size.x * 0.5 {
                        met(name, *rect, Rect::from_x_y_ranges(shown.x_range(), rect.y_range()), true);
                    }
                    for (_, other, r, there) in &controls[n + 1..] {
                        if overlap(*shown, *there) && !rect.expand(SLACK).contains_rect(*there) && !r.expand(SLACK).contains_rect(*shown) {
                            faults.insert((other.clone(), format!("lies over \"{name}\"")));
                        }
                    }
                    for (text, there) in &texts {
                        if overlap(*shown, *there) && !rect.expand(SLACK).contains_rect(*there) && there.is_positive() {
                            faults.insert((text.to_string(), format!("is half on \"{name}\"")));
                        }
                    }
                }
            }
            shapes.iter().for_each(|s| broken_words(&s.shape, &mut faults));
        }
        faults
    }

    /// Everything wrong with the page in a window of `size`; `walk`: also by keyboard.
    fn check(&mut self, size: Vec2, walk: bool) -> Faults {
        let (mut faults, mut whole, mut cut) = (Faults::new(), BTreeSet::new(), HashMap::new());
        // all of the page at once, and every row that goes sideways brought to its end, bit by bit
        self.size = vec2(size.x, TALL);
        self.ctx.data_mut(|d| d.remove_by_type::<egui::scroll_area::State>());
        let controls = self.rest();
        faults.extend(self.look(&controls, &mut whole, &mut cut));
        let last = self.last_words();
        let mut tried = vec![];
        while let Some((name, place)) = cut.iter().find(|(name, _)| !whole.contains(*name) && !tried.contains(*name)) {
            let place = *place;
            tried.push(name.clone());
            let mut before = vec![];
            for by in std::iter::once(-TALL).chain(std::iter::repeat_n(place.width() * 0.3, 40)) {
                let controls = self.scroll(place.center(), vec2(by, 0.0));
                faults.extend(self.look(&controls, &mut whole, &mut cut));
                // (its end is reached)
                let now: Vec<i32> = paints(&self.drawn.last().unwrap().1).iter().map(|p| p.rect.left() as i32).collect();
                if now == before {
                    break;
                }
                before = now;
            }
        }
        let never = cut.into_iter().filter(|n| !whole.contains(&n.0)).map(|n| format!("{} {:?} {size:?}", n.0, n.1));
        faults.extend(never.map(|name| (name, "is cut off at the side".to_string())));

        // in the window itself: nothing lies over another at the top and the end of the page, and its last words are there
        self.size = size;
        self.ctx.data_mut(|d| d.remove_by_type::<egui::scroll_area::State>());
        let controls = self.rest();
        faults.extend(self.look(&controls, &mut whole, &mut HashMap::new()));
        self.scroll((size / 2.0).to_pos2(), vec2(0.0, TALL));
        let controls = self.scroll(pos2(40.0, size.y - 30.0), vec2(0.0, TALL));
        faults.extend(self.look(&controls, &mut whole, &mut HashMap::new()));
        let seen = self.words();
        let lost = last.into_iter().filter(|last| !seen.iter().any(|s| s.0 == *last));
        faults.extend(lost.map(|last| (last, "cannot be scrolled to".to_string())));
        if walk {
            faults.extend(self.walk());
        }
        faults
    }

    /// The words of the page that are in sight, and where.
    fn words(&self) -> Vec<(String, Rect)> {
        let window = Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let texts = paints(&self.drawn.last().unwrap().1).into_iter().filter(|p| p.rect.is_positive());
        let seen = texts.filter(|p| {
            let clip = p.clip.intersect(window);
            clip.expand(SLACK).y_range().contains(p.rect.bottom()) && p.rect.left() < clip.right() - SLACK
        });
        seen.filter_map(|p| Some((p.words?, p.rect))).collect()
    }

    /// The last of them, in the side bar and in the page.
    fn last_words(&self) -> Vec<String> {
        let (side, page): (Vec<_>, Vec<_>) = self.words().into_iter().partition(|w| self.size.x >= NARROW && w.1.left() < SIDE);
        let last = |words: Vec<(String, Rect)>| words.into_iter().max_by(|a, b| a.1.bottom().total_cmp(&b.1.bottom())).map(|w| w.0);
        [side, page].into_iter().filter_map(last).collect()
    }

    /// Tab goes from one control to the next until it comes round, and each of them is in sight then.
    fn walk(&mut self) -> Faults {
        let (mut faults, mut stops) = (Faults::new(), vec![]);
        let key = |pressed| Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        // (one that is larger than its place cannot be in sight)
        let place = vec2(self.size.x - 2.0 * f32::from(MARGIN), self.size.y / 3.0);
        for _ in 0..200 {
            self.frame(vec![key(true), key(false)]);
            let Some(id) = self.ctx.memory(|m| m.focused()) else { continue };
            if stops.contains(&id) {
                break;
            }
            stops.push(id);
            // (the page gets there in a few frames)
            let mut out = None;
            for _ in 0..20 {
                let at = self.frame(vec![]).into_iter().find(|c| c.0 == id);
                out = at.filter(|c| !c.3.expand(1.0).contains_rect(c.2) && c.2.width() < place.x && c.2.height() < place.y);
                if out.is_none() {
                    break;
                }
            }
            if let Some((_, name, all, seen)) = out {
                faults.insert((name, format!("has the keyboard out of sight: {seen:?} of {all:?}")));
            }
        }
        if stops.is_empty() {
            faults.insert(("Tab".into(), "gets nowhere".into()));
        }
        faults
    }
}

/// Run in a process of its own by the test below, at one text size.
#[test]
fn child() {
    let Some(how) = std::env::var_os(CHILD).and_then(|h| h.into_string().ok()) else { return };
    let size: u16 = how.split(' ').next().unwrap().parse().unwrap();
    let conf = yggdrasil_conf::PanelConf::path().unwrap();
    std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
    let layout = if how.contains("windows") { "windows" } else { "macos" };
    std::fs::write(conf, format!("text_scale = {size}\nlayout = {layout}\nreduce_motion = yes\n")).unwrap();
    let zoom = f32::from(size) / 100.0;
    for (what, page, setup) in places() {
        let mut app = full();
        app.page = page.clone();
        setup(&mut app);
        let recent = !app.recent.items.is_empty();
        let mut rig = Rig::new(app, zoom, how.contains("wide"));
        if recent {
            rig.ctx.memory_mut(|m| m.request_focus(search_id()));
        }
        rig.frame(vec![]);
        for window in WINDOWS {
            for (thing, fault) in rig.check(window / zoom, WALKED.contains(&window)) {
                println!("FAULT {page:?} {what}, {} x {} at {how}: \"{thing:.190}\" {fault}", window.x, window.y);
            }
        }
    }
    println!("DONE");
}

#[test]
fn every_page_fits_every_window() {
    let run = |how: &str| {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "sizes::child", "--nocapture"]).env(CHILD, how).env_remove("AGORA_TESTS");
        let out = child.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(text.lines().any(|l| l.contains("DONE")), "{how}: {text}{}", String::from_utf8_lossy(&out.stderr));
        text
    };
    let hows = ["100", "125 windows", "150", "200 windows", "200 wide", "250"];
    let said: Vec<String> = std::thread::scope(|s| hows.map(|how| s.spawn(move || run(how))).map(|t| t.join().unwrap()).into());
    let faults: Vec<&str> = said.iter().flat_map(|t| t.lines()).filter_map(|l| l.split_once("FAULT ")).map(|l| l.1).collect();
    assert!(faults.is_empty(), "{} things do not fit:\n{}", faults.len(), faults.join("\n"));
}

/// In a narrow window the tabs stand in the top strip, level with the window buttons, and go sideways there: all of them are in reach,
/// and the one that is open is in sight.
#[test]
fn the_tabs_of_a_narrow_window_stand_level_with_its_buttons() {
    let mut rig = Rig::new(agora(), 1.0, false);
    rig.size = vec2(590.0, 380.0);
    let tabs = ["Discover", "Create", "Work", "Play", "Develop", "Categories", "Updates, 1", "Activity, 2", "History", "Sources"];
    let find = |controls: &[Control], name: &str| controls.iter().find(|c| c.1 == name).map(|c| (c.2, c.3));
    let controls = rig.rest();
    let buttons: Vec<f32> =
        controls.iter().filter(|c| ["Close", "Minimize", "Maximize"].contains(&c.1.as_str())).map(|c| c.2.center().y).collect();
    let level: Vec<f32> = tabs.iter().filter_map(|t| find(&controls, t)).map(|t| t.0.center().y).collect();
    assert_eq!((buttons.len(), level.len()), (3, tabs.len()), "{controls:?}");
    assert!(buttons.iter().chain(&level).all(|y| (y - buttons[0]).abs() < 1.0), "{buttons:?} {level:?}");
    let (last, seen) = find(&controls, "Sources").unwrap();
    assert!(!seen.contains_rect(last), "they do not all fit: {last:?}");

    // the wheel alone moves them, and a click opens the page, whatever was searched for
    rig.app.search = "paint".into();
    let first = find(&controls, "Discover").unwrap().0.center();
    let controls = rig.scroll(first, vec2(0.0, 900.0));
    let (last, seen) = find(&controls, "Sources").unwrap();
    assert!(seen.contains_rect(last), "{last:?} {seen:?}");
    let controls = rig.click(last.center());
    assert!(rig.app.page == Page::Sources && rig.app.search.is_empty());
    let (now, _) = find(&controls, "Sources").unwrap();
    assert!((now.left() - last.left()).abs() < 2.0, "it stays under the pointer: {last:?} {now:?}");

    // a page opened from elsewhere brings its tab into sight
    rig.app.page = Page::Discover;
    // (they glide there)
    (0..10).for_each(|_| drop(rig.frame(vec![])));
    let (first, seen) = find(&rig.rest(), "Discover").unwrap();
    assert!(seen.contains_rect(first), "{first:?} {seen:?}");

    // a wide window has them in its side bar, and there is nothing else in the strip but the page's name
    rig.size = vec2(1180.0, 760.0);
    let controls = rig.rest();
    let left: Vec<f32> = tabs.iter().filter_map(|t| find(&controls, t)).map(|t| t.0.left()).collect();
    assert_eq!((left.len(), left.iter().all(|x| *x == left[0] && *x < SIDE)), (tabs.len(), true), "{left:?}");
}

/// In a narrow window the recent searches are the first thing on the page: one that was scrolled down goes up to them.
#[test]
fn recent_searches_are_in_sight_on_a_page_that_was_scrolled() {
    let mut app = agora();
    (app.page, app.recent.items) = (Page::Sources, vec!["paint".into()]);
    let mut rig = Rig::new(app, 1.0, false);
    rig.size = vec2(590.0, 380.0);
    rig.rest();
    rig.scroll(pos2(200.0, 250.0), vec2(0.0, TALL));
    rig.click(pos2(200.0, 65.0));
    let controls = rig.rest();
    let (_, _, all, seen) = controls.iter().find(|c| c.1 == "Search again for paint").unwrap();
    assert!(seen.contains_rect(*all), "{seen:?} of {all:?}");
    // (and it can be scrolled away from)
    rig.scroll(pos2(200.0, 250.0), vec2(0.0, TALL));
    assert!(rig.words().iter().any(|w| w.0 == "Add source"), "{:?}", rig.words());
}

/// The line that says who reviewed an app stands apart from the buttons under it, at every width and with a wide font.
#[test]
fn the_buttons_of_an_app_stand_apart_from_the_line_above_them() {
    for (wide, width) in [(false, 1180.0), (true, 1180.0), (false, 590.0), (true, 590.0)] {
        for at in [0, 3] {
            let mut app = agora();
            app.page = Page::Detail(at);
            let mut rig = Rig::new(app, 1.0, wide);
            rig.size = vec2(width, TALL);
            let controls = rig.rest();
            let line = rig.words().into_iter().find(|w| w.0.starts_with("Reviewed by ")).expect("who reviewed it").1;
            let button = controls.iter().find(|c| c.1.starts_with("Reinstall ")).expect("a button").2;
            let gap = button.top() - line.bottom();
            assert!((8.0..60.0).contains(&gap), "app {at}, {width} wide, wide font {wide}: {gap}");
        }
    }
}

/// An added source's own words are as long as it likes: one of its apps does not take the page from the others, nor its category from
/// the other tiles.
#[test]
fn an_endless_name_leaves_the_others_room() {
    let mut app = agora();
    app.name_flags[5] = None;
    for (i, e) in app.apps.iter_mut().enumerate() {
        (e.category, e.subcategory) = ("Create".into(), if i == 5 { "endless ".repeat(200) } else { "Tools".into() });
    }
    (app.apps[5].name, app.apps[5].subtitle) = ("endless ".repeat(200), "line\n".repeat(200));
    let mut rig = Rig::new(app, 1.0, false);
    rig.size = vec2(590.0, TALL);
    for page in [Page::Tab("Create"), Page::Categories] {
        rig.app.page = page;
        for (_, name, at, _) in rig.rest() {
            assert!(at.width() < 590.0 && at.height() < 400.0, "{name:.30}: {at:?}");
        }
    }
}
