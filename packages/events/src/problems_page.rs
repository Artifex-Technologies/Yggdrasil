//! The page Problems, and the head over one problem's entries.

use eframe::egui::{self, vec2, Align2, Color32, CornerRadius, FontId, RichText};
use yggdrasil_ui::theme::Palette;
use yggdrasil_ui::{table, widgets};

use crate::entry::{self, Level};
use crate::logs::Log;
use crate::problems::{Found, Problem, Solved, Standing, DAYS};
use crate::{level_colour, level_icon, reader, App, Msg};

const ROW_H: f32 = 48.0;
/// A day's bar and the gap after it.
const DAY_W: f32 = 4.0;

/// What the page holds; nothing of it is left when another log is opened.
#[derive(Default)]
pub struct Page {
    found: Option<Found>,
    solved: Solved,
    show_solved: bool,
    find: String,
    /// The problem the arrow keys are on, or whose entries were looked at last.
    selected: Option<u128>,
    /// It is to get the keyboard, which shows it as well.
    go_to: bool,
}

impl Page {
    pub fn close(&mut self) {
        *self = Page { show_solved: self.show_solved, ..Page::default() };
    }

    fn listed(&self) -> Vec<(Standing, &Problem)> {
        let needle = self.find.trim().to_lowercase();
        self.found.as_ref().map(|f| f.listed(&self.solved, self.show_solved, &needle)).unwrap_or_default()
    }
}

/// "once", "12 times".
fn times(n: u64) -> String {
    match n {
        1 => "once".into(),
        n => format!("{n} times"),
    }
}

fn counted(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// 2026-11-30 10:15.
fn to_the_minute(time_us: i64, tz: &jiff::tz::TimeZone) -> String {
    entry::time_text(time_us, tz).chars().take(16).collect()
}

/// Its program, and when it came first and last.
fn about(p: &Problem, tz: &jiff::tz::TimeZone) -> String {
    let (first, last) = (to_the_minute(p.first_us, tz), to_the_minute(p.last_us, tz));
    if first == last {
        format!("{}  ·  {last}", p.of.source)
    } else {
        format!("{}  ·  first {first}, last {last}", p.of.source)
    }
}

impl App {
    pub(crate) fn read_problems(&mut self, ctx: &egui::Context) {
        self.loading = true;
        self.problems.found = None;
        // (a mark is a file of this account's: the made-up entries have none)
        self.problems.solved = if self.demo.is_some() { Solved::default() } else { Solved::load(&Solved::path()) };
        let (tx, c, gen, demo, tz) = (self.tx.clone(), ctx.clone(), self.gen, self.demo.clone(), self.tz.clone());
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            let result = reader::problems(demo.as_deref(), &tz, &stop);
            let _ = tx.send(Msg::Problems { gen, result });
            c.request_repaint();
        });
    }

    pub(crate) fn got_problems(&mut self, result: Result<Option<Found>, String>) {
        self.loading = false;
        match result {
            Ok(found) => {
                self.note = found.as_ref().and_then(|f| f.note.clone());
                self.problems.found = found;
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn open_problem(&mut self, id: u128, ctx: &egui::Context) {
        let Some(p) = self.problems.found.as_ref().and_then(|f| f.get(id)) else { return };
        let log = Log::Problem { of: Box::new(p.of.clone()), first_us: p.first_us };
        self.problems.selected = Some(id);
        // (what was looked for in a log is not looked for here)
        self.find.clear();
        self.grep.clear();
        self.open_log(log, ctx);
    }

    /// Back from one problem's entries to the page as it was, without reading again.
    pub(crate) fn back_to_problems(&mut self) {
        self.clear();
        self.log = Log::Problems;
        self.note = self.problems.found.as_ref().and_then(|f| f.note.clone());
        self.problems.go_to = true;
    }

    #[cfg(test)]
    pub(crate) fn problems_selected(&self) -> Option<u128> {
        self.problems.selected
    }

    fn mark(&mut self, id: u128, solved: bool) {
        let when = solved.then(|| match &self.demo {
            // (the made-up entries' own time)
            Some(_) => self.problems.found.as_ref().and_then(|f| f.get(id)).map_or(0, |p| p.last_us),
            None => jiff::Timestamp::now().as_microsecond(),
        });
        if self.demo.is_some() {
            self.problems.solved.mark(id, when);
        } else if let Err(e) = self.problems.solved.mark_in(&Solved::path(), id, when) {
            self.error = Some(format!("Couldn't save the change: {e}"));
        }
    }

    pub(crate) fn problem_keys(&mut self, ctx: &egui::Context, up: bool, down: bool) {
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if !(up || down || enter) || ctx.egui_wants_keyboard_input() {
            return;
        }
        let ids: Vec<u128> = self.problems.listed().iter().map(|(_, p)| p.of.id).collect();
        let at = self.problems.selected.and_then(|s| ids.iter().position(|&i| i == s));
        if enter {
            if let Some(at) = at {
                self.open_problem(ids[at], ctx);
            }
            return;
        }
        let next = match at {
            None => 0,
            Some(a) if down => a + 1,
            Some(a) => a.saturating_sub(1),
        };
        if let Some(&id) = ids.get(next.min(ids.len().saturating_sub(1))) {
            (self.problems.selected, self.problems.go_to) = (Some(id), true);
        }
    }

    pub(crate) fn problems_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            // as high as the field, so that all of them stand on one line
            ui.set_min_height(24.0);
            if ui.button("Refresh").on_hover_text("Reload the problems (F5)").clicked() {
                self.reload(ctx);
            }
            widgets::switch(ui, pal, &mut self.problems.show_solved)
                .on_hover_text("Also show problems marked as solved")
                .accessible_name("Show solved");
            ui.label("Show solved");
            let find = egui::TextEdit::singleline(&mut self.problems.find).hint_text("Find").desired_width(220.0).margin(vec2(8.0, 4.0));
            let find = ui.add(find).accessible_name("Find");
            if std::mem::take(&mut self.focus_find) {
                find.request_focus();
            }
            if self.loading {
                ui.spinner();
            }
        });
        let (tz, rows) = (self.tz.clone(), self.problems.listed());
        if let Some(f) = &self.problems.found {
            let new = f.problems.iter().filter(|p| f.standing(p, &self.problems.solved) == Standing::New).count();
            let mut says = format!(
                "{} in {}",
                counted(f.problems.len(), "problem"),
                counted(f.entries as usize, "entry").replace("entrys", "entries")
            );
            if let Some(u) = f.update_us {
                says += &format!("  ·  {new} new since the update on {}", to_the_minute(u, &tz));
            }
            if f.left_out > 0 {
                says += &format!("  ·  {} more entries aren't grouped because there are too many different ones", f.left_out);
            }
            ui.label(RichText::new(says).size(12.5).color(pal.dim));
        }
        for (text, colour) in [(&self.note, pal.amber), (&self.error, pal.red)] {
            if let Some(t) = text {
                ui.label(RichText::new(t).size(12.5).color(colour));
            }
        }
        ui.add_space(6.0);
        if rows.is_empty() {
            let all = self.problems.found.as_ref().map(|f| f.problems.len());
            let what = match all {
                None if self.loading => "Loading the last 30 days...",
                None => "",
                Some(0) => "No errors or crashes in the last 30 days.",
                Some(_) if !self.problems.find.trim().is_empty() => "No problems match.",
                Some(_) => "All problems are marked as solved.",
            };
            ui.add_space(24.0);
            ui.vertical_centered(|ui| ui.label(RichText::new(what).color(pal.dim)));
            return;
        }
        let (selected, mut open) = (self.problems.selected, None);
        if let Some(id) = selected.filter(|_| self.problems.go_to) {
            table::take(ctx, PROBLEMS, id);
        }
        let at = rows.iter().position(|(_, p)| Some(p.of.id) == selected);
        let to = table::lines(
            ui,
            PROBLEMS,
            ROW_H,
            rows.len(),
            at,
            |i| Some(rows[i].1.of.id),
            |ui, i, rect, resp| {
                let (standing, p) = &rows[i];
                row(ui, pal, *standing, p, Some(p.of.id) == selected, &tz, rect, resp);
                if resp.clicked() {
                    open = Some(p.of.id);
                }
            },
        );
        let to = to.map(|i| rows[i].1.of.id);
        self.problems.selected = to.or(selected);
        self.problems.go_to = false;
        if let Some(id) = open {
            self.open_problem(id, ctx);
        }
    }

    /// Over one problem's entries: the way back, what it is, and its mark.
    pub(crate) fn problem_head(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Log::Problem { of, .. } = &self.log else { return };
        let (id, title) = (of.id, of.title.clone());
        let known = self.problems.found.as_ref().and_then(|f| Some((f.standing(f.get(id)?, &self.problems.solved), f.get(id)?.clone())));
        let (mut back, mut mark) = (false, None);
        ui.horizontal(|ui| {
            back = ui.button("Back to Problems").on_hover_text("Escape").clicked();
            if let Some((standing, _)) = &known {
                let solved = *standing == Standing::Solved;
                let (text, says) = if solved {
                    ("Mark as unsolved", "Put it back on the list")
                } else {
                    ("Mark as solved", "Take it off the list until it happens again")
                };
                if ui.button(text).on_hover_text(says).clicked() {
                    mark = Some(!solved);
                }
            }
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(&title).size(16.0).strong()).truncate()).on_hover_text(&title);
        if let Some((standing, p)) = &known {
            let mut says = format!("{}  ·  {}", about(p, &self.tz), times(p.count));
            if *standing != Standing::Open {
                says += &format!("  ·  {}", standing.name());
            }
            ui.label(RichText::new(says).size(12.5).color(pal.dim));
        }
        if let Some(solved) = mark {
            self.mark(id, solved);
        }
        if back {
            self.back_to_problems();
        }
    }
}

/// The list of problems.
const PROBLEMS: &str = "Problems";

/// One problem: its text; its program and times; its days as small bars, and how often it came.
#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    pal: &Palette,
    standing: Standing,
    p: &Problem,
    selected: bool,
    tz: &jiff::tz::TimeZone,
    rect: egui::Rect,
    resp: &egui::Response,
) {
    let paint = ui.painter();
    let fill = if selected { pal.select } else { pal.hover };
    if selected || resp.hovered() {
        paint.rect_filled(rect, CornerRadius::same(6), fill);
    }
    let dim = if selected { pal.text } else { pal.dim };
    level_icon(paint, egui::pos2(rect.left() + 16.0, rect.top() + 15.0), p.level, level_colour(pal, p.level));
    // from the right: how often, and the days
    let count = egui::pos2(rect.right() - 10.0, rect.center().y);
    paint.text(count, Align2::RIGHT_CENTER, format!("{}×", p.count), FontId::proportional(13.0), pal.text);
    let (days, foot) = (rect.right() - 76.0 - DAYS as f32 * DAY_W, rect.bottom() - 13.0);
    for (i, &n) in p.days.iter().enumerate() {
        let x = days + i as f32 * DAY_W;
        // 1, 10, 100, 1,000: each a step higher
        let high = if n == 0 { 1.0 } else { (6.0 + 6.0 * (n as f32).log10()).min(24.0) };
        let bar = egui::Rect::from_min_max(egui::pos2(x, foot - high), egui::pos2(x + DAY_W - 1.0, foot));
        paint.rect_filled(bar, CornerRadius::ZERO, if n == 0 { pal.border } else { level_colour(pal, p.level) });
    }
    let left = rect.left() + 34.0;
    let words = paint.with_clip_rect(egui::Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(days - 12.0, rect.bottom())));
    words.text(egui::pos2(left, rect.top() + 15.0), Align2::LEFT_CENTER, &p.of.title, FontId::proportional(13.5), pal.text);
    let (mut x, y) = (left, rect.top() + 34.0);
    if standing != Standing::Open {
        let colour = mark_colour(pal, standing);
        let mark = words.layout_no_wrap(standing.name().into(), FontId::proportional(11.0), pal.on(colour));
        let pill = egui::Rect::from_min_size(egui::pos2(x, y - 8.0), vec2(mark.size().x + 14.0, 16.0));
        words.rect_filled(pill, CornerRadius::same(8), colour);
        words.galley(egui::pos2(x + 7.0, y - mark.size().y / 2.0), mark, pal.text);
        x = pill.right() + 8.0;
    }
    let says = about(p, tz);
    words.text(egui::pos2(x, y), Align2::LEFT_CENTER, &says, FontId::proportional(12.0), dim);
    let level = if p.level == Level::Critical && p.of.crash { "Crash" } else { p.level.name() };
    let mut spoken = format!("{level}, {}, {says}, {}", p.of.title, times(p.count));
    if standing != Standing::Open {
        spoken = format!("{}, {spoken}", standing.name());
    }
    table::one_of(resp, egui::Role::ListBoxOption, selected, &spoken);
    resp.clone().on_hover_text(&p.of.title);
}

fn mark_colour(pal: &Palette, s: Standing) -> Color32 {
    match s {
        Standing::CameBack => pal.amber,
        Standing::New => pal.accent,
        Standing::Open | Standing::Solved => pal.border,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Demo;
    use egui::accesskit::{Action, ActionRequest, Node, NodeId, TreeId};

    /// The window with the made-up entries, drawn without a screen.
    struct Window {
        ctx: egui::Context,
        app: App,
        nodes: Vec<(NodeId, Node)>,
    }

    impl Window {
        fn open() -> Window {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let app = App::new(&ctx, Log::Problems, Some(Demo::load()));
            let mut w = Window { ctx, app, nodes: vec![] };
            w.read();
            w
        }

        /// Draws until nothing is being read any more.
        fn read(&mut self) {
            for _ in 0..500 {
                self.frame(vec![]);
                if !self.app.loading {
                    return self.frame(vec![]);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("it never stops reading");
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1180.0, 760.0)));
            let (app, pal) = (&mut self.app, yggdrasil_ui::theme::palette_with(true, None, false));
            let mut out = self.ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
                let ctx = ui.ctx().clone();
                app.receive();
                app.keys(&ctx);
                egui::Panel::top("strip").show(ui, |ui| app.strip(ui, &pal));
                egui::CentralPanel::default().show(ui, |ui| {
                    if app.log == Log::Problems {
                        app.problems_page(ui, &pal, &ctx);
                    } else {
                        app.header(ui, &pal, &ctx);
                        app.table(ui, &pal, &ctx);
                    }
                });
            });
            out.textures_delta.clear();
            self.nodes = out.platform_output.accesskit_update.expect("the tree for a screen reader").nodes;
        }

        fn key(&mut self, key: egui::Key) {
            let press = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            self.frame(vec![press(true), press(false)]);
            self.read();
        }

        /// The problems on the page from the top, as a screen reader says them.
        fn rows(&self) -> Vec<String> {
            let said = |n: &Node| n.label().filter(|l| l.ends_with(" times") || l.ends_with(", once")).map(String::from);
            let mut v: Vec<(i64, String)> = self.nodes.iter().filter_map(|(_, n)| Some((n.bounds()?.y0 as i64, said(n)?))).collect();
            v.sort();
            v.into_iter().map(|(_, l)| l).collect()
        }

        /// Presses what a screen reader finds under a name that begins so.
        fn press(&mut self, name: &str) {
            let found = self.nodes.iter().find(|(_, n)| n.label().is_some_and(|l| l.starts_with(name)));
            let target_node = found.unwrap_or_else(|| panic!("no {name} in {:?}", self.nodes)).0;
            let request = ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node, data: None };
            self.frame(vec![egui::Event::AccessKitActionRequest(request)]);
            self.read();
        }

        fn says(&self, words: &str) -> bool {
            self.nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|l| l.contains(words)))
        }
    }

    #[test]
    fn the_logs_name_stands_once_in_the_strip() {
        let mut w = Window::open();
        let at = |w: &Window, words: &str| -> Vec<f64> {
            let named = w.nodes.iter().filter(|(_, n)| n.label().or(n.value()) == Some(words));
            named.filter_map(|(_, n)| Some(n.bounds()?.y0)).collect()
        };
        for log in [Log::Problems, Log::Security] {
            w.app.log = log.clone();
            w.frame(vec![]);
            for words in [log.title(), log.about().to_string()] {
                let at = at(&w, &words);
                assert!(at.len() == 1 && at[0] < 40.0, "{words}: {at:?}");
            }
        }
    }

    #[test]
    fn a_problem_opens_its_entries_and_is_marked_solved() {
        let mut w = Window::open();
        let rows = w.rows();
        assert!(rows[0].starts_with("New, ") && w.says("new since the update on 2026-11-28 02:13"), "{rows:#?}");
        assert!(
            rows.iter().any(|r| r.starts_with("New, Crash, example-editor crashed (SIGABRT), ") && r.ends_with("4 times")),
            "{rows:#?}"
        );
        assert!(rows.iter().any(|r| r.starts_with("Crash, example-player crashed (SIGSEGV), ")), "older than the update: {rows:#?}");

        // its entries and no others, whatever was looked for in a log before
        w.app.find = "nothing has this".into();
        w.app.grep = w.app.find.clone();
        w.press("New, Crash, example-editor");
        assert_eq!((w.app.rows.len(), w.app.shown.len()), (4, 4));
        assert!(w.app.rows.iter().all(|r| r.e.field("COREDUMP_EXE") == Some("/usr/bin/example-editor")));
        assert!(w.app.rows.iter().zip(w.app.rows.iter().skip(1)).all(|(a, b)| a.e.time_us > b.e.time_us), "newest first");

        // marked solved it is gone from the page, and there among the solved ones
        w.press("Mark as solved");
        assert!(w.says("Solved"));
        w.key(egui::Key::Escape);
        assert_eq!(w.rows().len(), rows.len() - 1);
        w.app.problems.show_solved = true;
        w.frame(vec![]);
        assert!(w.rows().last().unwrap().starts_with("Solved, Crash, example-editor"), "{:#?}", w.rows());

        // it comes again: that is said, and it stands first
        let id = w.app.problems.selected.unwrap();
        w.app.problems.solved.mark(id, Some(1));
        w.frame(vec![]);
        assert!(w.rows()[0].starts_with("Came back, Crash, example-editor"), "{:#?}", w.rows());
        w.press("Came back, ");
        w.press("Mark as solved");
        w.press("Mark as unsolved");
        w.press("Back to Problems");
        assert!(w.rows().iter().any(|r| r.starts_with("New, Crash, example-editor")), "{:#?}", w.rows());
    }

    #[test]
    fn the_keys_go_through_the_problems() {
        let mut w = Window::open();
        let ids: Vec<u128> = w.app.problems.listed().iter().map(|(_, p)| p.of.id).collect();
        assert!(ids.len() > 4);
        w.key(egui::Key::ArrowDown);
        w.key(egui::Key::ArrowDown);
        assert_eq!(w.app.problems.selected, Some(ids[1]));
        w.key(egui::Key::ArrowUp);
        w.key(egui::Key::ArrowUp);
        assert_eq!(w.app.problems.selected, Some(ids[0]), "it stays on the first");
        w.key(egui::Key::Enter);
        assert!(matches!(&w.app.log, Log::Problem { of, .. } if of.id == ids[0]));
        w.key(egui::Key::Escape);
        assert_eq!((&w.app.log, w.app.problems.selected), (&Log::Problems, Some(ids[0])));
    }

    #[test]
    fn nothing_read_is_left_when_another_log_is_opened() {
        let mut w = Window::open();
        assert!(w.app.problems.found.is_some());
        let (ctx, reading) = (w.ctx.clone(), w.app.stop.clone());
        w.app.open_log(Log::System, &ctx);
        assert!(w.app.problems.found.is_none());
        assert!(reading.load(std::sync::atomic::Ordering::Relaxed), "what was still being read is told to end");
        w.read();
        let levels = [true, true, false, false, false];
        assert!(w.app.rows.iter().any(|r| !levels[r.e.level.index()]), "the logs have their own levels");
    }

    #[test]
    fn a_problem_reads_in_every_look() {
        for dark in [true, false] {
            for high in [true, false] {
                let pal = yggdrasil_ui::theme::palette_with(dark, None, high);
                for s in [Standing::CameBack, Standing::New, Standing::Solved] {
                    let c = mark_colour(&pal, s);
                    let r = yggdrasil_ui::theme::contrast(pal.on(c), c);
                    assert!(r >= 4.5, "{s:?}, dark {dark}, high {high}: {r:.2}:1");
                }
            }
        }
    }
}
