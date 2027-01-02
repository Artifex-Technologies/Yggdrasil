//! The test that lays out every page of Settings in windows of the sizes people have, from the usual one down to a small laptop's
//! at the largest text size and to half a screen, and with a font as wide as OpenDyslexic. It fails when something that can be
//! clicked or read
//! - is cut off or outside the window at a side, cut short with dots, or painted over the sidebar or over other words;
//! - cannot be seen whole wherever the page is scrolled to, or part by part when it is higher than the page: it is out of reach,
//!   or a box, something painted or another control hides it;
//! - is a control that is too small to press, or without a name (what is set in it, or an example of that, is none);
//! - is the word of a button and touches the button's sides;
//! - is never reached with Tab, or is out of sight when Tab gets there (`walk`).
//!
//! It says the page, the window's size and the thing.
//!
//! What is laid out finds itself, so a page added later takes part:
//! - every page in `PAGES`, with each made-up system in tests/fixtures (a new file there is one more system);
//! - from each, every page a row or an (i) opens (`ui::opens_page` notes them), and what every button whose words end in
//!   dots asks: they are pressed as a screen reader presses them, one after the other;
//! - on each, what folds is unfolded, and every drop-down and colour is opened in the smallest windows;
//! - what no such row or button leads to is in `more`, and the two small windows with readings (readout.rs) are in `readouts`.
//!
//! Every window over a page is made by `ui::dialog` or `ui::modal`: the test also fails for one in the sources that was never
//! laid out.
//!
//! Nothing real is read or changed: each system is a process of its own with a made-up home, no bus, and no programs to start
//! but the pictures' stand-ins.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use eframe::egui::{self, accesskit, vec2, Event, Rect, Vec2};
use yggdrasil_ui::testing::{broken_words, overlap, paints, texts, wheel, Faults, SLACK};

use crate::{App, Page, PAGES};

/// The windows, in points: the usual one; the narrowest with a sidebar; the largest one between the bar and the dock of a
/// 1920x1080 laptop at a text size of 250% and of a 1366x768 one at 200%; the smallest at 100%; a 1366x768 laptop's at 250%.
const SIZES: [Vec2; 6] =
    [vec2(1060.0, 720.0), vec2(crate::NARROW, 412.0), vec2(762.0, 376.0), vec2(675.0, 313.0), vec2(560.0, 400.0), vec2(540.0, 251.0)];

/// Half of a 1366x768 screen and of a 1920x1080 one at 250%, where a window put to one side goes.
const HALVES: [Vec2; 2] = [vec2(273.0, 257.0), vec2(384.0, 390.0)];

/// The window in which one goes from page to page: a small one is drawn faster.
const WAY: Vec2 = SIZES[3];

/// Small screens, in pixels.
const SCREENS: [Vec2; 3] = [vec2(1366.0, 768.0), vec2(1280.0, 800.0), vec2(1024.0, 600.0)];

/// The least windows on them at 250%: on a desktop that does not say what its panels leave, which is the least of all.
fn least(sizes: yggdrasil_ui::winsize::Sizes) -> [Vec2; 3] {
    SCREENS.map(|s| sizes.least_in(yggdrasil_ui::winsize::room_on(s), 2.5) / 2.5)
}

/// The fonts Settings offers for people who read badly are wider than egui's own, OpenDyslexic most: 1.7 times. Its file is not
/// on every computer, so egui's own stands in for it, that much larger (its lines are as high as OpenDyslexic's, or higher).
fn wide(fonts: &mut egui::FontDefinitions) {
    for (name, scale) in [("Ubuntu-Light", 1.7), ("Hack", 1.22)] {
        let font = std::sync::Arc::make_mut(fonts.font_data.get_mut(name).unwrap());
        font.tweak.scale = scale;
    }
}

/// Higher than any page is long: a window that has all of it in view.
const TALL: f32 = 20000.0;

/// A control smaller than this can hardly be pressed.
const LEAST: f32 = 8.0;

/// A button's word is at least so far from its sides.
const SIDE: f32 = 7.0;

/// What screen readers call the search box over the list of pages, and a narrow window's button for that list.
const SEARCH: &str = "Search settings";
const LIST: &str = "Pages and search";

/// Set for the process that lays out one made-up system.
const CHILD: &str = "YGG_SETTINGS_SIZES_CHILD";

/// The window itself, among the parts of a page that scroll.
const WINDOW: egui::Id = egui::Id::NULL;

/// A part of a page that scrolls by itself, or the window.
#[derive(Clone, Copy, Debug)]
struct Part {
    id: egui::Id,
    /// What shows of it. Out of sight it is negative: from its own top to the bottom of the page when it is below, from the top
    /// of the page to its own bottom when it is above.
    shown: Rect,
    /// Where its contents begin.
    top: f32,
}

/// Something on a page that can be clicked or read: a control, words of their own, or painted words.
#[derive(Clone, Debug)]
struct Thing {
    name: String,
    clicks: bool,
    /// a drop-down, a menu or a colour: a click opens something over the page
    opens: bool,
    /// it has more under it, folded away
    folded: bool,
    /// a line of a list, which is one stop for Tab
    line: bool,
    /// it is only words that are painted: there may be the same ones elsewhere
    painted: bool,
    rect: Rect,
    /// the part of it that shows (nothing, `is_negative`: scrolled out of sight, or outside the window)
    shown: Rect,
    /// what is over it, if anything
    under: Option<String>,
    /// the parts of the page it is in that scroll, from the innermost out; and the window
    inside: Rc<[Part]>,
}

type Things = Vec<(egui::Id, Thing)>;

/// One frame's outcome.
#[derive(Default)]
struct Seen {
    things: Things,
    parts: HashMap<egui::Id, Part>,
    /// What is wrong with what is drawn, wherever the page is scrolled to.
    faults: Faults,
}

/// What has been seen of a thing, from wherever the page was scrolled to.
struct Met {
    name: String,
    size: Vec2,
    /// how far down it is in the part that scrolls
    y: f32,
    inside: Rc<[Part]>,
    /// its upper and its lower end were in view, or beyond the other edge of it: a thing for which both hold went through all of
    /// the view, or was in it
    top: bool,
    bottom: bool,
    /// how much of it was in view, from its top down, and whether that is all of it: at once, or bit by bit when it is higher
    /// than the view
    bits: Vec<egui::Rangef>,
    whole: bool,
    /// what hides it where all of it should be in view
    why: Option<String>,
    /// how often something was scrolled just for it, and how often of these one of the parts it is in, in turn
    visits: usize,
    turns: usize,
    /// the look at which it was last there
    last: usize,
}

type AllMet = HashMap<egui::Id, Vec<Met>>;

/// What was drawn in one layer.
type Layer = (egui::LayerId, Vec<egui::epaint::ClippedShape>);

/// What draws the window.
type Draw = Box<dyn Fn(&mut App, &mut egui::Ui)>;

struct Rig {
    ctx: egui::Context,
    app: App,
    draw: Draw,
    time: f64,
    size: Vec2,
    /// What the last frame drew: the page, and what is over it, the uppermost last.
    drawn: Vec<Layer>,
}

/// How many threads this process has: what a page reads on threads of its own has come in when they are back to what they were.
fn threads() -> usize {
    std::fs::read_dir("/proc/self/task").map(|d| d.count()).unwrap_or(1)
}

/// What windows are drawn in, as `main` makes it.
fn context() -> egui::Context {
    let ctx = egui::Context::default();
    yggdrasil_ui::fonts::install(&ctx);
    egui_extras::install_image_loaders(&ctx);
    // (the fonts are there from the first frame on)
    ctx.run_ui(Default::default(), |_| {}).drop_without_applying_deltas();
    ctx
}

/// Nothing in `ctx` is open, scrolled or remembered any more.
fn forget(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        let options = std::mem::take(&mut m.options);
        *m = Default::default();
        m.options = options;
    });
}

impl Rig {
    /// Settings as it starts, on `page`, and then after `setup`. `ctx` is this process's `context`: the fonts and pictures it has
    /// read stay, and nothing else of the page before.
    fn new(ctx: &egui::Context, page: Page, setup: Option<Setup>) -> Rig {
        let mut rig = Rig::of(ctx, Box::new(|app, ui| app.window(ui)));
        rig.app.page = page;
        let before = threads();
        for m in crate::read_page(page, &rig.app.tx.clone()) {
            rig.app.tx.send(m).unwrap();
        }
        rig.settle(before);
        if let Some(setup) = setup {
            setup(&mut rig);
            rig.settle(before);
        }
        rig
    }

    fn of(ctx: &egui::Context, draw: Draw) -> Rig {
        forget(ctx);
        Rig { ctx: ctx.clone(), app: App::bare(), draw, time: ctx.input(|i| i.time), size: WAY, drawn: vec![] }
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.1;
        let rect = Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let input = egui::RawInput {
            screen_rect: Some(rect),
            time: Some(self.time),
            focused: true,
            // as a graphics card's: wallpapers are large
            max_texture_side: Some(16384),
            events,
            ..Default::default()
        };
        let Rig { ctx, app, draw, drawn, .. } = self;
        ctx.run_ui(input, |ui| {
            draw(app, ui);
            let page = egui::LayerId::background();
            let over: Vec<_> = ctx.memory(|m| m.layer_ids().filter(|l| *l != page && m.areas().is_visible(l)).collect());
            let shapes = |layer| ctx.graphics(|g| g.get(layer).map(|g| g.all_entries().cloned().collect()).unwrap_or_default());
            *drawn = std::iter::once(page).chain(over).map(|layer| (layer, shapes(layer))).collect();
        })
    }

    /// What a person can use now: the window on top, or the page when none is over it.
    fn top(&self) -> &Layer {
        self.drawn.last().unwrap()
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]).drop_without_applying_deltas();
        }
    }

    /// Frames until what the page reads has come in: its threads have ended, or nothing has changed for a while (one that goes
    /// on reading).
    fn settle(&mut self, before: usize) {
        let start = Instant::now();
        let mut last = vec![];
        loop {
            self.frames(1);
            let now: Vec<String> = texts(&self.top().1).into_iter().map(|t| t.0).collect();
            let (same, reads, waited) = (now == last, threads() > before, Instant::now());
            last = now;
            // (without drawing: a frame takes longer than most of what is read)
            while threads() > before && waited.elapsed() < Duration::from_millis(400) {
                std::thread::sleep(Duration::from_millis(1));
            }
            // what has come in meanwhile shows in the next frame
            let came = reads && threads() <= before;
            if same && !came || start.elapsed() > Duration::from_secs(10) {
                return;
            }
        }
    }

    /// Whether the page or the sidebar beside it looks like none that has been laid out yet, by this system or another (each
    /// leaves a file in `laid_out`).
    fn is_new(&mut self, laid_out: &Path) -> bool {
        use std::hash::{DefaultHasher, Hash, Hasher};
        self.size = vec2(SIZES[0].x, TALL);
        self.frames(3);
        let out = self.frame(vec![]);
        // a page that asks to be drawn again each time costs twice the work for as long as it is looked at
        let (passes, why) = (out.platform_output.num_completed_passes, &out.platform_output.request_discard_reasons);
        assert!(passes == 1, "a page nothing changes on is drawn {passes} times: {why:?}");
        out.drop_without_applying_deltas();
        let mut looks = [DefaultHasher::new(), DefaultHasher::new()];
        for (text, rect, _) in texts(&self.top().1) {
            // (a clock goes on meanwhile)
            let numbers = text.contains(|c: char| c.is_ascii_digit());
            let at = (!numbers).then(|| (rect.min.x.to_bits(), rect.min.y.to_bits()));
            let words = text.replace(|c: char| c.is_ascii_digit(), "0");
            (words, at).hash(&mut looks[(rect.left() < crate::SIDEBAR) as usize]);
        }
        looks.map(|look| std::fs::File::create_new(laid_out.join(look.finish().to_string())).is_ok()).contains(&true)
    }

    /// What is drawn, and the names of all there is, also of what is scrolled out of sight.
    fn shows(&mut self) -> (Vec<Layer>, Vec<String>) {
        let names = self.look().things.into_iter().map(|(_, t)| t.name).collect();
        (self.drawn.clone(), names)
    }

    /// Presses the control named `name`, as a screen reader does (it may be scrolled out of sight). False when there is none.
    fn press(&mut self, name: &str) -> bool {
        let (mut there, things) = self.leads();
        there.extend(things.into_iter().filter(|(_, t)| t.clicks).map(|(id, t)| (id, t.name)));
        let Some(id) = there.into_iter().find(|(_, n)| n == name).map(|(id, _)| id) else { return false };
        let before = threads();
        self.act(id, accesskit::Action::Click);
        self.settle(before);
        true
    }

    /// What a screen reader can ask of a thing.
    fn act(&mut self, id: egui::Id, action: accesskit::Action) {
        let (target_tree, target_node) = (accesskit::TreeId::ROOT, id.accesskit_id());
        let request = accesskit::ActionRequest { action, target_tree, target_node, data: None };
        self.frame(vec![Event::AccessKitActionRequest(request)]).drop_without_applying_deltas();
    }

    /// Unfolds what the page has folded, and what is folded in that.
    fn unfold(&mut self) {
        for _ in 0..30 {
            let Some((id, _)) = self.look().things.into_iter().find(|(_, t)| t.folded && t.name != LIST) else { return };
            self.act(id, accesskit::Action::Click);
            // (it opens over some frames)
            self.frames(4);
        }
    }

    /// The rows that open a page, the (i)s, and the buttons that ask something first ("Remove..."; the second "Change..." of a
    /// page is "Change... 2"). And all there is.
    fn leads(&mut self) -> (Vec<(egui::Id, String)>, Things) {
        let asks = |name: &str| name.ends_with('\u{2026}') || name.ends_with("...");
        crate::ui::headless::opened(&self.ctx);
        let things = self.look().things;
        let mut out = crate::ui::headless::opened(&self.ctx);
        out.extend(things.iter().filter(|(_, t)| t.clicks && asks(&t.name)).map(|(id, t)| (*id, t.name.clone())));
        let mut times: HashMap<String, usize> = HashMap::new();
        for (_, name) in &mut out {
            let n = times.entry(name.clone()).or_default();
            *n += 1;
            if *n > 1 {
                *name = format!("{name} {n}");
            }
        }
        (out, things)
    }

    fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            let event = Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
            self.frame(vec![event]).drop_without_applying_deltas();
        }
        self.frames(3);
    }

    /// What has the keyboard, by its name.
    fn focused(&mut self) -> String {
        let id = self.ctx.memory(|m| m.focused());
        self.look().things.into_iter().find(|(i, _)| Some(*i) == id).map(|(_, t)| t.name).unwrap_or_default()
    }

    /// Everything wrong with the page for the keyboard alone, in a window of `size`: Tab goes from stop to stop until it comes round,
    /// each of them is in sight as it gets there, and it stops at all that a click does something to.
    fn walk(&mut self, size: Vec2) -> Faults {
        let mut faults = Faults::new();
        self.size = size;
        self.frames(2);
        if let Some(id) = self.ctx.memory(|m| m.focused()) {
            self.ctx.memory_mut(|m| m.surrender_focus(id));
        }
        let mut stops: Vec<egui::Id> = vec![];
        let name = |things: &Things, id| things.iter().find(|(i, _)| *i == id).map_or("?".to_string(), |(_, t)| t.name.clone());
        loop {
            self.key(egui::Key::Tab);
            for _ in 0..20 {
                if !self.ctx.has_requested_repaint() {
                    break;
                }
                self.frames(1);
            }
            let Some(id) = self.ctx.memory(|m| m.focused()) else {
                faults.insert(("the keyboard".into(), format!("is nowhere after {} stops", stops.len())));
                break;
            };
            let things = self.look().things;
            if stops.contains(&id) {
                if stops[0] != id {
                    faults.insert((name(&things, id), format!("has the keyboard again, and \"{}\" never", name(&things, stops[0]))));
                }
                break;
            }
            stops.push(id);
            let Some(at) = self.ctx.read_response(id) else {
                faults.insert((format!("{id:?}"), "has the keyboard and is not there".into()));
                continue;
            };
            let (all, seen) = (at.rect, at.interact_rect);
            let high = things.iter().find(|(i, _)| *i == id).map_or(size.y, |(_, t)| t.inside[0].shown.height());
            if !seen.expand(1.0).contains_rect(all) && all.height() < high {
                faults.insert((name(&things, id), format!("has the keyboard out of sight: {seen:?} of {all:?}")));
            }
            if stops.len() > 400 {
                faults.insert(("the keyboard".into(), "does not come round".into()));
                break;
            }
        }
        // (what is on it is reached another way: the points of the one are stops, and the list under the other has the same things)
        let for_the_mouse = |name: &str| name == "Fan curve" || name.starts_with("A picture of what is in ");
        for (id, t) in self.look().things {
            if t.clicks
                && !t.line
                && !for_the_mouse(&t.name)
                && !stops.contains(&id)
                && self.ctx.read_response(id).is_some_and(|r| r.enabled())
            {
                faults.insert((t.name, "is never reached with Tab".into()));
            }
        }
        faults
    }

    fn look(&mut self) -> Seen {
        self.look_after(vec![])
    }

    /// What there is once `events` have happened. In a window as high as all of the page, also what is wrong with what lies
    /// under the uppermost window.
    fn look_after(&mut self, events: Vec<Event>) -> Seen {
        // (its tree is made only here: that takes a while)
        self.ctx.enable_accesskit();
        let out = self.frame(events);
        self.ctx.disable_accesskit();
        let nodes: Nodes = out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.iter().map(|(i, n)| (*i, n))).collect();
        let mut seen = self.look_at(self.top(), &nodes);
        if self.size.y == TALL {
            for layer in &self.drawn[..self.drawn.len() - 1] {
                let below = self.look_at(layer, &nodes);
                seen.faults.extend(below.faults);
                let hidden = below.things.into_iter().filter(|(_, t)| t.inside.len() == 1 && !(t.shows() && t.under.is_none()));
                seen.faults.extend(hidden.map(|(_, t)| (t.name.clone(), t.hidden())));
            }
        }
        out.drop_without_applying_deltas();
        seen
    }

    fn look_at(&self, (layer, shapes): &Layer, nodes: &Nodes) -> Seen {
        use accesskit::Role;
        let window = Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let whole = Part { id: WINDOW, shown: window, top: 0.0 };
        let (mut things, mut faults) = (Things::new(), Faults::new());
        let mut fields = vec![];
        let mut buttons = vec![];
        let mut chains = HashMap::new();
        self.ctx.viewport(|v| {
            let all = &v.prev_pass.widgets;
            for w in all.get_layer(*layer) {
                let Some(node) = nodes.get(&w.id.accesskit_id()) else { continue };
                let role = node.role();
                if matches!(role, Role::TextInput | Role::MultilineTextInput | Role::PasswordInput) {
                    fields.push(w.rect);
                }
                if role == Role::Button {
                    buttons.push(w.rect);
                }
                // what only holds other things
                let holds = matches!(role, Role::GenericContainer | Role::Window | Role::Dialog | Role::Pane | Role::ListBox);
                let (takes, unknown) = (w.sense.senses_click() || w.sense.senses_drag(), role == Role::Unknown);
                let control = takes && !holds && role != Role::Label;
                let own = name_of(nodes, node);
                let name = own.or_else(|| node.value()).or_else(|| node.placeholder()).filter(|n| !n.is_empty());
                if !w.visible || role == Role::ScrollBar || (holds || unknown) && !takes || holds && name.is_none() {
                    continue;
                }
                let name = name.map_or_else(|| format!("{role:?}"), str::to_string);
                if control && own.is_none() {
                    faults.insert((name.clone(), "has no name".to_string()));
                }
                if control && w.rect.size().min_elem() < LEAST {
                    faults.insert((name.clone(), format!("is too small to press: {}", w.rect.size())));
                }
                if !w.rect.is_positive() {
                    continue;
                }
                let clicks = w.sense.senses_click() && control;
                let opens = w.enabled && (matches!(role, Role::ComboBox | Role::ColorWell) || node.has_popup().is_some());
                let folded = node.is_expanded() == Some(false);
                let (rect, shown) = (w.rect, w.interact_rect.intersect(window));
                let inside = inside(all, w.parent_id, whole, &mut chains);
                let line = role == Role::ListBoxOption;
                things.push((w.id, Thing { name, clicks, opens, folded, line, painted: false, rect, shown, under: None, inside }));
            }
        });
        for n in 0..things.len() {
            let (t, later) = (&things[n].1, &things[n + 1..]);
            // (what is scrolled out of sight has its left and right end in sight all the same)
            if t.rect.left() < t.shown.left() - 0.5 || t.rect.right() > t.shown.right() + 0.5 {
                faults.insert((t.name.clone(), "is cut off at the side".to_string()));
            }
            if !t.clicks || !t.shown.is_positive() {
                continue;
            }
            // a click goes to what was drawn last. (A small control on a large one, as a switch on its row, leaves enough of it.)
            let r = Rect::from_center_size(t.shown.center(), t.shown.size() / 2.0);
            let points = [r.center(), r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()];
            let over = later.iter().find(|(_, o)| {
                let on_it = t.rect.intersect(o.rect).area() > 0.8 * o.rect.area();
                o.clicks && overlap(t.shown, o.shown) && (!on_it || points.iter().all(|p| o.shown.contains(*p)))
            });
            let under = over.map(|(_, o)| format!("lies under \"{}\"", o.name));
            things[n].1.under = under;
        }
        let paints = paints(shapes);
        let solid: Vec<(usize, Rect)> =
            paints.iter().enumerate().filter(|(_, p)| p.solid).map(|(n, p)| (n, p.rect.intersect(p.clip))).collect();
        for (_, t) in things.iter_mut().filter(|(_, t)| t.under.is_none() && t.shown.is_positive()) {
            // (what is painted after the last of what is painted in it)
            let own = paints.iter().rposition(|p| t.rect.expand(3.0).contains_rect(p.rect));
            if own.is_some_and(|own| solid.iter().any(|(m, r)| *m > own && r.contains_rect(t.shown))) {
                t.under = Some("lies under something painted".to_string());
            }
        }
        let controls: Vec<(Rect, Rect, String)> =
            things.iter().filter(|(_, t)| t.clicks).map(|(_, t)| (t.rect, t.shown, t.name.clone())).collect();
        let mut texts = vec![];
        for (n, p) in paints.iter().enumerate() {
            let (rect, clip) = (p.rect, p.clip.intersect(window));
            let shown = rect.intersect(clip);
            let Some(text) = &p.words else {
                // (what fills a window goes over its edges)
                if rect.contains_rect(clip) {
                    continue;
                }
                let out = rect.left() < clip.left() - 3.0 || rect.right() > clip.right() + 3.0;
                // (what does not show all of a part that scrolls is no box that cuts it off)
                let scrolls = || chains.values().any(|c| (c[0].shown.height() - clip.height()).abs() < SLACK);
                let cut = self.size.y == TALL && (rect.top() < clip.top() - 3.0 || rect.bottom() > clip.bottom() + 3.0) && !scrolls();
                // (what is painted for a thing is told of that)
                if (out || cut) && shown.is_positive() && !things.iter().any(|(_, t)| t.rect.expand(3.0).contains_rect(rect)) {
                    let how = if out { "is cut off at the side" } else { "is cut off above or below" };
                    faults.insert((format!("a picture {} at {}", rect.size(), rect.min), how.to_string()));
                }
                continue;
            };
            // (one that is drawn nowhere is in something that is out of sight)
            if text.trim().is_empty() || !rect.is_finite() || !clip.is_positive() {
                continue;
            }
            // what is typed scrolls in its box
            // (as wide as it shows, and as high as it is: it may be out of sight)
            let typed = Rect::from_x_y_ranges(shown.x_range(), rect.y_range());
            if fields.iter().any(|f| f.expand(4.0).contains_rect(typed)) {
                continue;
            }
            if p.cut_short {
                faults.insert((text.clone(), "is cut short with dots".to_string()));
            }
            if no_last_period(text) {
                faults.insert((text.clone(), "has two sentences and no period at its end".to_string()));
            }
            // the word of a button that is a box of its own keeps away from the box's sides (a mark alone, as "+", may not)
            let boxed = |b: &&Rect| b.contains_rect(rect) && solid.iter().any(|(m, r)| *m < n && (r.size() - b.size()).length() < 3.0);
            // (the lines of an open list begin at its edge, all of them)
            let list = layer.order == egui::Order::Foreground;
            if let Some(b) = buttons.iter().find(boxed).filter(|_| !list && text.chars().count() > 1) {
                if (rect.left() - b.left()).min(b.right() - rect.right()) < SIDE {
                    faults.insert((text.clone(), "touches the side of its button".to_string()));
                }
            }
            let covered = solid.iter().any(|(m, r)| *m > n && overlap(shown, *r));
            let on = controls.iter().find(|(r, there, _)| overlap(shown, *there) && !r.expand(SLACK).contains_rect(shown));
            let under = match on {
                _ if covered => Some("lies under something painted".to_string()),
                Some((.., name)) => Some(format!("is half on \"{name}\"")),
                None => None,
            };
            // it scrolls with the smallest part of the page that holds all it may be drawn in
            let holds = |r: Rect| r.top() < clip.top() + 4.0 && r.bottom() > clip.bottom() - 4.0 && r.intersects(clip);
            let inside = chains.values().filter(|c: &&Rc<[Part]>| c[0].shown.is_positive() && holds(c[0].shown));
            let inside = inside.min_by(|a, b| a[0].shown.area().total_cmp(&b[0].shown.area())).cloned().unwrap_or_else(|| [whole].into());
            let id = egui::Id::unique((text, rect.left().to_bits()));
            let name = text.clone();
            things.push((
                id,
                Thing { name, clicks: false, opens: false, folded: false, line: false, painted: true, rect, shown, under, inside },
            ));
            texts.push((text, rect, shown));
        }
        // the sidebar goes as far as its search box and the edge beside it
        let sidebar = things.iter().find(|(_, t)| t.name == SEARCH).map(|(_, t)| t.rect.right());
        for (_, t) in things.iter().filter(|(_, t)| t.shown.is_positive()) {
            if sidebar.is_some_and(|s| t.shown.left() < s && t.shown.right() > s + 10.0) {
                faults.insert((t.name.clone(), "is painted over the sidebar".to_string()));
            }
        }
        for (n, (text, rect, shown)) in texts.iter().enumerate() {
            if rect.left() < shown.left() - 1.0 || rect.right() > shown.right() + 1.0 {
                faults.insert((text.to_string(), "is cut off at the side".to_string()));
            }
            for (other, _, there) in &texts[n + 1..] {
                if shown.shrink(1.5).intersect(there.shrink(1.5)).is_positive() {
                    faults.insert((text.to_string(), format!("is painted over \"{other}\"")));
                }
            }
        }
        shapes.iter().for_each(|s| broken_words(&s.shape, &mut faults));
        let parts = chains.values().flat_map(|c| c.iter()).chain([&whole]).map(|p| (p.id, *p)).collect();
        Seen { things, parts, faults }
    }

    /// Everything wrong with the page as it is, in a window of `size`.
    fn check(&mut self, size: Vec2) -> Faults {
        // what the page has, all of it at once: as wide as the window and as high as the page is long
        let all = vec2(size.x, TALL);
        self.size = all;
        // (scrolled down in the window before, it would be half out of sight for a frame)
        self.ctx.data_mut(|d| d.remove_by_type::<egui::scroll_area::State>());
        let (mut faults, all) = self.sure(|rig| rig.reach(None));
        // and in the window itself
        self.size = size;
        faults.extend(self.sure(|rig| rig.reach(Some(&all))).0);
        faults
    }

    /// What `find` finds. A window just resized may need some more frames to be as it stays.
    fn sure(&mut self, find: impl Fn(&mut Rig) -> (Faults, AllMet)) -> (Faults, AllMet) {
        let found = find(self);
        if found.0.is_empty() {
            return found;
        }
        self.frames(2);
        find(self)
    }

    /// The page's drop-downs, menus and colours.
    fn openers(&mut self) -> impl Iterator<Item = (egui::Id, String)> + use<> {
        self.look().things.into_iter().filter(|(_, t)| t.opens).map(|(id, t)| (id, t.name))
    }

    /// Everything wrong with what those named `names` open, in a window of `size`.
    fn check_opened(&mut self, size: Vec2, names: &BTreeSet<String>) -> Faults {
        let mut faults = Faults::new();
        self.size = size;
        self.frames(1);
        for (id, name) in self.openers().filter(|(_, name)| names.contains(name)) {
            // one comes to it by scrolling
            self.act(id, accesskit::Action::ScrollIntoView);
            self.frames(1);
            let page = self.top().0;
            self.act(id, accesskit::Action::Click);
            self.frames(1);
            if self.top().0 == page {
                faults.insert((name, "opens nothing".to_string()));
                continue;
            }
            // (the square of colours is egui's own, and has no name)
            let found = self.reach(None).0.into_iter().filter(|(thing, _)| thing != "Unknown");
            faults.extend(found.map(|(thing, fault)| (format!("{name} > {thing}"), fault)));
            egui::Popup::close_all(&self.ctx);
        }
        // (egui has a closed one among its layers for one more frame)
        self.frames(2);
        faults
    }

    /// Everything wrong with the window as it is: `look`'s, wherever one scrolls to, and what cannot be seen by scrolling. And
    /// what there is.
    ///
    /// A thing is seen when all of it shows at one place the page is scrolled to, or its parts at several when it is higher than
    /// the view. What went through the view from one place to the next was seen when it is among `known`, as large as it is now:
    /// that was met in a window as high as the page. The page is scrolled to anything else.
    fn reach(&mut self, known: Option<&AllMet>) -> (Faults, AllMet) {
        let mut faults = Faults::new();
        let mut met = AllMet::new();
        let mut went = BTreeSet::new();
        let mut seen = self.look();
        // what scrolls, as it was at each look
        let mut before: Vec<HashMap<egui::Id, Part>> = vec![];
        for look in 1.. {
            faults.append(&mut seen.faults);
            for (id, t) in &seen.things {
                Met::meet(&mut met, *id, t, &before).see(t, look);
            }
            for m in met.values_mut() {
                m.retain_mut(|m| m.last == look || m.pass(&seen.parts));
            }
            before.push(seen.parts);
            let missing = |id: &egui::Id, m: &Met| {
                let same = |k: &Met| k.whole && (k.size - m.size).abs().max_elem() < 1.0;
                !m.whole && !(m.top && m.bottom && known.and_then(|k| k.get(id)).is_some_and(|k| k.iter().all(same)))
            };
            let mut missed: Vec<&mut Met> = met
                .iter_mut()
                .flat_map(|(id, m)| m.iter_mut().map(move |m| (id, m)))
                .filter(|(id, m)| missing(id, m))
                .map(|(_, m)| m)
                .collect();
            // as a person: first to both ends, of a list in the page before the page, which moves it
            let ends = missed.iter().flat_map(|m| {
                let ways = [(!m.bottom, true), (!m.top, false)].into_iter().filter(|(misses, _)| *misses);
                ways.flat_map(|(_, down)| m.moves().map(move |p| (*p, down)))
            });
            let ends = ends.filter(|(p, down)| !went.contains(&(p.id.value(), *down)));
            let end = ends.min_by(|(a, _), (b, _)| (a.shown.area(), a.id.value()).partial_cmp(&(b.shown.area(), b.id.value())).unwrap());
            let (part, by) = if let Some((part, down)) = end {
                went.insert((part.id.value(), down));
                (part, if down { 1e6 } else { -1e6 })
            } else {
                // then to each thing itself
                missed.sort_by(|a, b| (a.visits, a.y).partial_cmp(&(b.visits, b.y)).unwrap());
                // (a page that is as it should be takes fifty looks at most)
                let to = (look < 150).then(|| missed.iter_mut().find_map(|m| m.visit())).flatten();
                let Some(to) = to else {
                    let hidden =
                        missed.iter().map(|m| (m.name.clone(), m.why.clone().unwrap_or_else(|| "cannot be scrolled to".to_string())));
                    faults.extend(hidden);
                    break;
                };
                to
            };
            seen = self.scroll(&part, by);
        }
        if met.is_empty() {
            faults.insert(("the window".to_string(), "shows nothing".to_string()));
        }
        (faults, met)
    }

    /// What there is after `part` was scrolled down `by` that much, as a person does it: with the pointer over it, at its edge (a
    /// list in its middle would scroll instead).
    fn scroll(&mut self, part: &Part, by: f32) -> Seen {
        use egui::TouchPhase::{End, Move, Start};
        // (the window's own edge resizes it)
        let there = Event::PointerMoved(egui::pos2(part.shown.left().max(12.0) + 3.0, part.shown.center().y));
        self.frame(vec![there, wheel(Start, Vec2::ZERO), wheel(Move, vec2(0.0, by))]).drop_without_applying_deltas();
        self.look_after(vec![wheel(End, Vec2::ZERO), Event::PointerMoved(egui::pos2(-9.0, -9.0))])
    }
}

impl Thing {
    /// All of it, from top to bottom.
    fn shows(&self) -> bool {
        self.shown.is_positive() && self.shown.height() > self.rect.height() - SLACK
    }

    fn hidden(&self) -> String {
        self.under.clone().unwrap_or_else(|| "is cut off above or below".to_string())
    }
}

/// Two sentences in one line both end with a period (docs/WORDING.md). A name after a number ("1. Example") or with a revision
/// ("Rev. A") is no sentence.
fn no_last_period(text: &str) -> bool {
    let begins = |rest: &str| rest.chars().next().is_some_and(char::is_uppercase);
    let ends = |before: &str| !before.ends_with("Rev") && before.chars().next_back().is_some_and(|c| c.is_lowercase() || ")%”".contains(c));
    let two = |line: &str| {
        let mut stops = [". ", "? ", "! "].into_iter().flat_map(|stop| line.match_indices(stop));
        stops.any(|(i, _)| ends(&line[..i]) && begins(&line[i + 2..]))
    };
    text.lines().any(|line| two(line) && !line.ends_with(['.', '!', '?', ':', '…']))
}

/// Whether the upper end of what is at `y` is in the view of `inside` or below that, and whether the lower end is in it or above.
fn ends(inside: &[Part], y: egui::Rangef) -> (bool, bool) {
    // what is in a part that is out of sight went by unseen
    if inside.iter().any(|p| !p.shown.is_positive()) {
        return (false, false);
    }
    (y.min > inside[0].shown.top() - SLACK, y.max < inside[0].shown.bottom() + SLACK)
}

impl Met {
    /// What is known of `t`. One met for the first time was out of sight `before`.
    fn meet<'a>(met: &'a mut AllMet, id: egui::Id, t: &Thing, before: &[HashMap<egui::Id, Part>]) -> &'a mut Met {
        let y = t.rect.top() - t.inside[0].top;
        let those = met.entry(id).or_default();
        let same = |m: &Met| if t.painted { (m.y - y).abs() < SLACK } else { m.name == t.name };
        let n = those.iter().position(same).unwrap_or_else(|| {
            let (name, size, inside) = (t.name.clone(), t.rect.size(), t.inside.clone());
            let (top, bottom, whole, why) = (false, false, false, None);
            let mut new = Met { name, size, y, inside, top, bottom, bits: vec![], whole, why, visits: 0, turns: 0, last: 0 };
            before.iter().for_each(|parts| _ = new.pass(parts));
            those.push(new);
            those.len() - 1
        });
        &mut those[n]
    }

    /// `t` as it is at this `look`.
    fn see(&mut self, t: &Thing, look: usize) {
        (self.size, self.y, self.last) = (t.rect.size(), t.rect.top() - t.inside[0].top, look);
        self.inside = t.inside.clone();
        let (top, bottom) = ends(&t.inside, t.rect.y_range());
        let view = t.inside[0].shown.height();
        if t.under.is_none() && t.shows() {
            self.whole = true;
        } else if top && bottom {
            self.why = Some(t.hidden());
            return;
        } else if t.under.is_none() && t.shown.is_positive() && self.size.y > view {
            self.bits.push(egui::Rangef::new(t.shown.top() - t.rect.top(), t.shown.bottom() - t.rect.top()));
            self.whole = self.next_bit() > self.size.y - SLACK;
        }
        (self.top, self.bottom) = (self.top | top, self.bottom | bottom);
    }

    /// Where the first part of it begins that was not in view yet, from its top.
    fn next_bit(&self) -> f32 {
        let mut to = 0.0;
        while let Some(more) = self.bits.iter().find(|b| b.min < to + 1.0 && b.max > to + 1.0) {
            to = more.max;
        }
        to
    }

    /// It is not drawn now: is it out of sight (a long list makes only the rows in view)? False when it is gone.
    fn pass(&mut self, parts: &HashMap<egui::Id, Part>) -> bool {
        let Some(inside) = self.inside.iter().map(|p| parts.get(&p.id).copied()).collect::<Option<Rc<[Part]>>>() else { return false };
        let top = inside[0].top + self.y;
        let y = egui::Rangef::new(top, top + self.size.y);
        self.inside = inside;
        let (top, bottom) = ends(&self.inside, y);
        (self.top, self.bottom) = (self.top | top, self.bottom | bottom);
        let view = self.inside[0].shown;
        !self.inside.iter().all(|p| p.shown.is_positive()) || y.max < view.top() + SLACK || y.min > view.bottom() - SLACK
    }

    /// The parts it is in that can be scrolled now.
    fn moves(&self) -> impl Iterator<Item = &Part> {
        self.inside.iter().filter(|p| p.id != WINDOW && p.shown.is_positive())
    }

    /// Which part to scroll, and how far, to see it, or more of it. None when that was tried often enough.
    fn visit(&mut self) -> Option<(Part, f32)> {
        let parts = self.inside.len() - 1;
        let view = self.inside[0].shown;
        if parts == 0 || self.visits > 3 * parts + (2.0 * self.size.y / view.height().max(20.0)) as usize {
            return None;
        }
        self.visits += 1;
        if let Some(n) = self.inside.iter().rposition(|p| !p.shown.is_positive()) {
            let (part, page) = (self.inside[n].shown, self.inside[n + 1]);
            let below = part.bottom() > page.shown.bottom() - SLACK;
            let by = if below { part.top() - page.shown.top() } else { part.bottom() - page.shown.bottom() };
            return (page.id != WINDOW).then_some((page, by));
        }
        let part = self.inside[self.turns % parts];
        self.turns += 1;
        let top = self.inside[0].top + self.y;
        // to the upper edge; at first one that is over the view only as far as it is seen: what is over it is met on the way
        let short = top + self.size.y - part.shown.bottom();
        let by = if self.turns <= parts && top < view.top() && self.size.y < view.height() {
            short
        } else {
            top + self.next_bit() - part.shown.top()
        };
        Some((part, by))
    }
}

type Nodes<'a> = HashMap<accesskit::NodeId, &'a accesskit::Node>;

/// What a screen reader calls a control: its own name, or that of the words it is labelled by. What is set or typed in it, an
/// example of that and the unit after a number do not say what it is for.
fn name_of<'a>(nodes: &Nodes<'a>, node: &'a accesskit::Node) -> Option<&'a str> {
    let unit = |name: &str| node.role() == accesskit::Role::SpinButton && node.value().is_some_and(|v| v.ends_with(name));
    let words = |node: &'a accesskit::Node| match node.role() {
        accesskit::Role::Label => node.value(),
        _ => name_of(nodes, node),
    };
    let by = || node.labelled_by().iter().filter_map(|id| nodes.get(id)).find_map(|by| words(by));
    node.label().filter(|n| !unit(n)).or_else(by).filter(|n| !n.trim().is_empty())
}

/// The parts that scroll which what is in the widget `id` is in, from the innermost out, and the `window`; `known` has those of
/// other widgets.
fn inside(all: &egui::WidgetRects, id: egui::Id, window: Part, known: &mut HashMap<egui::Id, Rc<[Part]>>) -> Rc<[Part]> {
    if let Some(parts) = known.get(&id) {
        return parts.clone();
    }
    let holds = |w: &egui::WidgetRect| all.get(w.parent_id).filter(|p| p.id != w.id).copied();
    let Some((part, around)) = all.get(id).and_then(|w| holds(w).map(|h| (*w, h))) else { return [window].into() };
    let mut parts = inside(all, around.id, window, known);
    // what scrolls is longer than what it is in, or shows less than that leaves of it (a page a little longer than its window, at
    // its end, goes up only behind the path over it)
    let (all, holds, shown) = (part.rect.y_range(), around.rect.y_range(), part.interact_rect.y_range());
    let left = part.rect.intersect(around.interact_rect).y_range();
    if all.min < holds.min - 1.0 || all.max > holds.max + 1.0 || (left.min - shown.min).abs() > 1.0 || (left.max - shown.max).abs() > 1.0 {
        let part = Part { id, shown: part.interact_rect, top: part.rect.top() };
        parts = std::iter::once(part).chain(parts.iter().copied()).collect();
    }
    known.insert(id, parts.clone());
    parts
}

type Setup = fn(&mut Rig);

/// Something to lay out: a page as `setup` leaves it, after the presses in `way`.
struct Place {
    page: Page,
    /// what `setup` makes of the page, in the test's words
    what: &'static str,
    setup: Option<Setup>,
    way: Vec<String>,
    /// the path before the last of the presses, and what could be pressed there
    offered: (Vec<String>, BTreeSet<String>),
}

impl Place {
    fn new(page: Page, what: &'static str, setup: Option<Setup>) -> Place {
        Place { page, what, setup, way: vec![], offered: Default::default() }
    }
}

/// What no row and no button that ends in dots leads to: the made-up system it is on, the page, what it is, a name or words that
/// are there then, and how to get there.
fn more() -> Vec<(&'static str, Page, &'static str, &'static str, Setup)> {
    fn press(rig: &mut Rig, names: &[&str]) {
        for name in names {
            let before = rig.shows();
            if !rig.press(name) {
                let there: Vec<String> = rig.look().things.into_iter().filter(|(_, t)| t.clicks).map(|(_, t)| t.name).collect();
                panic!("there is no \"{name}\" to press on {:?}: {there:?}", rig.app.path());
            }
            assert!(rig.shows() != before, "nothing came of pressing \"{name}\" on {:?}", rig.app.path());
        }
    }
    fn check_said(rig: &mut Rig, said: Result<crate::wifihealth::Report, String>) {
        press(rig, &["Lantern Hall details", "Wi-Fi checks"]);
        rig.app.wifi_check = Some(said);
    }
    fn add_drive(rig: &mut Rig, what: &str) {
        press(rig, &["Add a cloud drive…", "Provider", what]);
        // (a drop-down closes at a click of the pointer, not at a screen reader's)
        rig.key(egui::Key::Escape);
    }
    vec![
        ("system", Page::About, "Turn on Developer options?", "Not now", |r| r.app.dev_prompt = true),
        ("system", Page::About, "Report a problem", "Create report", |r| press(r, &["Report a problem"])),
        ("system", Page::About, "a report that is ready", "Show the file", |r| {
            press(r, &["Report a problem"]);
            r.app.report_ui.made = Some(Ok(yggdrasil_report::Made {
                path: "/home/example/labyrinth-report-2026-12-20-1412.zip".into(),
                subject: "Problem report: Sound and microphone (Labyrinth OS 1.0.0)".into(),
                message: "What happened: no sound comes out of the headphones after the computer slept.\n\nThe report is attached.".into(),
            }));
            r.app.report_ui.support = Some(yggdrasil_report::Support {
                name: "Example OS".into(),
                email: Some("support@example.org".into()),
                github: Some("https://github.com/example/example".into()),
                includes: vec![],
            });
        }),
        ("system", Page::General, "Clean up?", "Clean up?", |r| press(r, &["Storage", "Free up space", "Clean up"])),
        ("system", Page::General, "Clean up everything?", "Items deleted from the trash can't be recovered.", |r| {
            press(r, &["Storage", "Free up space", "Game shaders", "Trash", "Old downloads", "Clean up"]);
        }),
        ("system", Page::General, "cleaned up", "12 items couldn't be removed", |r| {
            press(r, &["Storage", "Free up space"]);
            r.app.cleanup.as_mut().unwrap().result = Some(cleaned());
        }),
        ("system", Page::General, "only new packages", "Update in Agora", |r| {
            press(r, &["Software update", "Available updates"]);
            let checked = yggdrasil_updates::pause::now();
            let new = crate::sysupdate::State { checked, joined: 2, asked: yggdrasil_updates::Asked::Not, ..Default::default() };
            r.app.data.sys_updates = Some(new);
        }),
        ("system", Page::Peripherals, "keys that act as another", "Press the other key", |r| {
            press(r, &["Keyboard"]);
            r.app.peri.acts();
        }),
        ("system", Page::Peripherals, "a shortcut's new keys", "Save", |r| {
            press(r, &["Keyboard", "Shortcuts", "Change Win + E: Files (Minos)"]);
            r.app.shortcuts.asks_twice();
        }),
        ("system", Page::Peripherals, "the built-in shortcuts again", "Shortcuts you changed go back", |r| {
            press(r, &["Keyboard", "Shortcuts", "Reset shortcuts…"]);
        }),
        ("system", Page::Peripherals, "a shortcut that has other keys", "Reset to Win + C", |r| {
            press(r, &["Keyboard", "Shortcuts", "Change Win + Shift + D: Calendar"]);
        }),
        ("system", Page::Displays, "Keep these display settings?", "Revert", |r| {
            let keep = crate::displays::Keep { deadline: Instant::now() + Duration::from_secs(3600) };
            r.app.displays_ui.prompt = Some(crate::displays_ui::Prompt { keep, answer: Default::default() });
        }),
        ("system", Page::CloudStorage, "Remove a drive", "Remove OneDrive?", |r| press(r, &["OneDrive details", "Remove"])),
        ("system", Page::CloudStorage, "add Google Drive", "Sign in", |r| add_drive(r, "Google Drive")),
        ("system", Page::CloudStorage, "add an rclone remote", "Remote", |r| add_drive(r, "An existing rclone remote")),
        ("system", Page::CloudStorage, "add a folder", "Enter a name that isn't in use yet", |r| {
            add_drive(r, "A folder from a sync app");
            press(r, &["Add"]);
        }),
        ("system", Page::Bluetooth, "a controller's options", "Light bar", |r| {
            let bluetooth = r.app.data.bluetooth.as_mut().unwrap();
            bluetooth.pads = controllers();
            r.app.pad_sel = Some(bluetooth.pads[0].uniq.clone());
        }),
        ("system", Page::Security, "the monitor", "Recent alerts", |r| {
            r.app.data.security = Some(monitor());
            r.app.sec_sub = crate::SecSub::Monitor;
        }),
        ("system", Page::Security, "distress, filled in", "What it does", |r| {
            r.app.distress = crate::distress::State::demo(true);
            r.app.sec_sub = crate::SecSub::Distress;
        }),
        ("system", Page::Security, "distress, not on yet", "Turn on the distress password?", |r| {
            r.app.distress = crate::distress::State::demo(false);
            r.app.sec_sub = crate::SecSub::Distress;
            // (off, and on again)
            press(r, &["Use a distress password", "Use a distress password"]);
        }),
        ("system", Page::Security, "files that are held", "Win.Trojan.Example-9954321-0", |r| {
            let held = crate::security::Quarantined {
                id: "1".into(),
                original: "/home/example/Downloads/an-invoice-with-a-long-name-2026-12.pdf.exe".into(),
                signature: "Win.Trojan.Example-9954321-0".into(),
                when: "2026-12-20 14:12".into(),
            };
            r.app.data.security = Some(crate::security::Overview { has_quarantine: true, quarantine: vec![held], ..monitor() });
            r.app.sec_sub = crate::SecSub::Monitor;
        }),
        ("system", Page::Assistant, "with settings", "Preview voice", |r| r.app.data.assistant = Some(controls())),
        ("system", Page::Apps, "an app that says what it is", "Records, edits and exports music", |r| {
            let apps = r.app.data.installed.as_mut().unwrap();
            apps.iter_mut().for_each(|a| a.comment = "Records, edits and exports music in as many tracks as your computer can play".into());
            press(r, &["Example Studio"]);
        }),
        ("system", Page::CloudStorage, "a drive that is being disconnected", "Disconnecting Proton Drive", |r| {
            r.app.cloud_panel.as_mut().unwrap().begin("proton", "Disconnecting Proton Drive".into(), false);
        }),
        ("system", Page::CloudStorage, "a drive that is about to be removed", "Checking for files that aren't in OneDrive yet", |r| {
            press(r, &["OneDrive details"]);
            r.app.cloud_panel.as_mut().unwrap().begin("OneDrive", "Checking for files that aren't in OneDrive yet".into(), false);
        }),
        ("parts", Page::Security, "Remove a license?", "Remove Windows 11 Pro?", |r| {
            press(r, &["Limbo", "Remove Windows 11 Pro", "Remove Windows 11 Pro: press again to continue"]);
        }),
        ("parts", Page::Security, "a guest's snapshots", "Snapshots of windows-11-for-the-scanner", |r| {
            press(r, &["Limbo", "More for windows-11-for-the-scanner", "Snapshots…"]);
        }),
        ("parts", Page::Security, "Go back to a snapshot?", "Go back", |r| {
            press(r, &["Limbo", "More for windows-11-for-the-scanner", "Snapshots…", "Go back…"]);
        }),
        ("parts", Page::Security, "Free the space of a guest?", "Free space", |r| {
            press(r, &["Limbo", "More for windows-11-for-the-scanner", "Free space…"]);
        }),
        ("system", Page::Bluetooth, "Forget?", "Forget “Example Headphones”?", |r| press(r, &["Example Headphones details", "Forget"])),
        ("system", Page::Bluetooth, "a new controller", "8BitDo", |r| r.app.pad_add = Some(Some(gamepads::Model::EightBitDo))),
        ("system", Page::Vpn, "OpenVPN", "Import", |r| press(r, &["Add VPN configuration…", "OpenVPN"])),
        ("system", Page::Vpn, "IKEv2", "Server", |r| {
            r.app.data.vpn.as_mut().unwrap().ikev2 = true;
            press(r, &["Add VPN configuration…", "IKEv2"]);
        }),
        ("system", Page::Appearance, "quiet hours", "From", |r| press(r, &["Notifications", "Quiet hours"])),
        ("system", Page::Appearance, "Match wallpaper", "From the picture's colors", |r| {
            // (with the longest line there is, and a scheme's own accent beside the picture's)
            let picture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../wallpapers/himeji.png");
            let a = r.app.data.appearance.as_mut().unwrap();
            a.wall_conf.set_light(&picture, yggdrasil_conf::wallpapers::Light::Day);
            (a.wall_ours, a.wall_day, a.wall_current) = (true, true, Some(picture));
            (a.style_follows, a.accent_follows, a.scheme) = (true, true, "aizome");
        }),
        ("system", Page::Printers, "what waits, and a printer that was found", "Office_Printer_Second_Floor-1482", |r| {
            let printers = r.app.data.printers.as_mut().unwrap();
            printers.jobs = vec![crate::printers::Job {
                id: "Office_Printer_Second_Floor-1482".into(),
                printer: "Office_Printer_Second_Floor".into(),
                owner: "example".into(),
                size: "1048576".into(),
            }];
            let at = "ipp://Example%20OfficeJet%20Pro%209010%20series%20%5B5A0010%5D._ipp._tcp.local/";
            printers.found = vec![("Example OfficeJet Pro 9010 series [5A0010]".into(), at.into())];
        }),
        ("laptop", Page::Weather, "follows the computer", "Approximate: the city or region", |_| {}),
        ("system", Page::Weather, "a search with long names, after a failure", "Truth or Consequences", |r| {
            press(r, &["Chosen location"]);
            let place = |name: &str| crate::weather_ui::Found { name: name.into(), lat: 53.22, lon: -4.2 };
            r.app.weather_answered(Ok(crate::weather_ui::Weather {
                mode: Some("timezone".into()),
                name: Some("Denver".into()),
                units: "metric".into(),
                results: vec![place("Truth or Consequences, New Mexico, United States"), place("Oslo, Norway")],
                ..Default::default()
            }));
            r.app.weather_answered(Err("The weather service isn't responding.".into()));
        }),
        ("system", Page::Restore, "not allowed", "Get access", |r| {
            let view = r.app.data.restore.as_mut().expect("it is read");
            (view.state, view.once.chosen) = (crate::restore::State::NoPermission, Some(41));
        }),
        ("system", Page::Restore, "one to be started once", "You may be asked for your disk password", |r| press(r, &["Restart into…"])),
        ("system", Page::Restore, "one is chosen for the next restart", "Starting from a restore point", |r| {
            r.app.data.restore.as_mut().expect("it is read").once.chosen = Some(41);
        }),
        ("system", Page::Restore, "none can be started now", "“Restart into” isn't available right now", |r| {
            let why = "Your computer was hibernated and hasn't resumed yet. Starting a restore point now could damage your files.";
            r.app.data.restore.as_mut().expect("it is read").once.why = Some(why.into());
        }),
        ("system", Page::Restore, "in an older version", "You're using a restore point", |r| {
            let older = yggdrasil_conf::older::Older { taken: Some(1_798_484_709), home_stays: false, normal_next: true };
            r.app.data.restore.as_mut().expect("it is read").older = Some(older);
        }),
        ("system", Page::Users, "a password that was refused", "the current password is incorrect", |r| {
            press(r, &["Change…"]);
            (r.app.pw_cur, r.app.pw_new, r.app.pw_confirm) = ("a".into(), "abcdefgh".into(), "abcdefgi".into());
            let why = "Couldn't change the password: the current password is incorrect, or the new one is too simple";
            r.app.pw_msg = Some((why.into(), false));
        }),
        ("system", Page::Users, "a new account, filled in wrong", "Account name", |r| {
            press(r, &["Add account…"]);
            let form = &mut r.app.acct_form;
            (form.login, form.pw, form.pw2) = ("Bad Name".into(), "abc".into(), "abd".into());
        }),
        ("system", Page::Users, "a fingerprint reader", "Synaptics Sensors", |r| {
            r.app.data.fingerprint = Some(crate::laptop_ui::Fingerprint {
                reader: "Synaptics Sensors".into(),
                fingers: vec!["right-index-finger".into()],
                sudo: false,
                secure_boot: true,
                keys_enrolled: Some(true),
                encrypted: true,
            });
        }),
        ("parts", Page::Appearance, "a boot screen with its picture", "Your picture", |r| {
            press(r, &["Boot screen"]);
            // (the picture lies in a folder of its own, as the operating system's does)
            let folder = PathBuf::from(std::env::var_os("HOME").unwrap()).join("animation");
            std::fs::create_dir_all(&folder).unwrap();
            image::RgbImage::from_pixel(320, 180, image::Rgb([90, 60, 140])).save(folder.join("preview.png")).unwrap();
            let info = serde_json::json!({"ready": true, "choice": "animation", "animation": folder});
            r.app.boot_info = Some((Instant::now() + Duration::from_secs(3600), info));
        }),
        ("firmware", Page::General, "an update under way", "45%", |r| {
            press(r, &["Software update", "Firmware"]);
            let name = "Thunderbolt Controller in the Example Dock TB4 with Power Delivery";
            r.app.firmware.job = Some(crate::firmware::Job::Update("x".into(), name.into()));
            r.app.firmware.progress = Some(("Restarting device…".into(), Some(45.0)));
        }),
        ("firmware", Page::General, "an update that failed", "Plug the computer in and try again", |r| {
            press(r, &["Software update", "Firmware", "Update"]);
            let why = "The update could not be installed: the battery is under 30%. Plug the computer in and try again.";
            r.app.firmware.outcome = Some((why.into(), true));
        }),
        ("holds", Page::Security, "holds, not on yet", "Block remote access tools you haven't approved?", |r| {
            r.app.holds_panel.as_mut().unwrap().confirming = true;
        }),
        ("parts", Page::Users, "another account", "Can sign in", |r| press(r, &["Casey Example with a Rather Long Name"])),
        ("parts", Page::Users, "an account that is kept", "Managed by the operating system", |r| press(r, &["Backup Helper"])),
        ("wifi", Page::Network, "a password", "Connect to “Harbor Lights 7”", |r| press(r, &["Harbor Lights 7"])),
        ("wifi", Page::Network, "a password, with two adapters", "Copy", |r| {
            let usb = yggdrasil_netjoin::mac::Adapter {
                device: "wlan1".into(),
                kind: "wifi".into(),
                permanent: "3A:5C:00:D0:C5:97".into(),
                usb: true,
                product: "Example 802.11ac WLAN Adapter".into(),
                ..Default::default()
            };
            let network = r.app.data.network.as_mut().unwrap();
            network.addresses.push(usb);
            network.private_wifi = true;
            let real = "Use your computer's real address (for networks that reserve or allow specific addresses)";
            press(r, &["Harbor Lights 7", real]);
        }),
        ("wifi", Page::Network, "Join this network anyway?", "Join anyway", |r| press(r, &["Maple Street"])),
        ("wifi", Page::Network, "all it can ask", "Name or address, a colon, and the port", |r| {
            press(r, &["Lantern Hall details", "Delete", "Custom", "Manual"]);
            // (the first "Manual" is IPv4's)
            let asked = r.app.net_draft.as_mut().unwrap();
            asked.v6.method = crate::netconf::IpMethod::Manual;
            asked.proxy = crate::netconf::ProxyMode::Manual;
        }),
        ("wifi", Page::Network, "an automatic proxy", "Automatic", |r| {
            press(r, &["Lantern Hall details", "Delete", "Custom", "Manual"]);
            r.app.net_draft.as_mut().unwrap().proxy = crate::netconf::ProxyMode::Auto;
        }),
        ("wifi", Page::Network, "several connections, their limits", "Done", |r| press(r, &["Several connections at once", "Limits"])),
        ("wifi", Page::Network, "what a check found", "Results", |r| check_said(r, crate::wifihealth::parse(CHECK))),
        ("wifi", Page::Network, "a check that failed", "Heimdall could not run the check.", |r| {
            check_said(r, Err("Heimdall could not run the check.".into()));
        }),
    ]
}

/// The longest of what a Wi-Fi check answers, in Heimdall's words.
const CHECK: &str = r#"{"connected": true, "verdict": "bad",
"summary": "Your Wi-Fi is fine; the problem is past the router (the internet provider or the router's connection)",
"link": {"ssid": "Example-Coffee-House-Guests-2.4G", "band": "2.4 GHz", "channel": 11, "width": 20, "signal_dbm": -80, "rx_mbps": 72.2, "tx_mbps": 65.0},
"findings": [
 {"status": "bad", "title": "Weak signal", "detail": "-80 dBm on 2.4 GHz channel 11. This alone makes Wi-Fi slow and unreliable. Move closer to the router, or add a mesh point or extender between."},
 {"status": "bad", "title": "Crowded channel", "detail": "12 other networks share channel 11 loudly enough to take turns with yours: Example-Coffee-House-Guests-2.4G (74%), Birchwood Library (72%), a hidden network (61%), Maple Street (60%). Channel 1 or 6 is quieter here; the channel is set on the router. Lantern Hall Guest also comes from your own router (a second network on the same radio); it is not counted."},
 {"status": "warn", "title": "Busy network", "detail": "The signal is good and the channel quiet, yet the router answers slowly: other devices are probably using the Wi-Fi heavily (a download, a game update, video). 14 devices are on now (Wi-Fi & network > Devices)."},
 {"status": "warn", "title": "Slow answers while the line is full", "detail": "Answers took 420 ms longer during the download. When one device fills the connection, everything else waits: games lag and calls stutter. Routers with \"smart queue\" (SQM) settings fix this."},
 {"status": "info", "title": "Power saving makes some answers late", "detail": "The Wi-Fi adapter naps between the router's beacons, so a few answers took up to 180 ms. Downloads do not suffer; online games may feel it as a hitch now and then."},
 {"status": "good", "title": "Good link to the router", "detail": "Typically 2.4 ms, nothing lost."}
]}"#;

/// What cleaning up did: something of everything it can say.
fn cleaned() -> Vec<yggdrasil_cleanup::Outcome> {
    use yggdrasil_cleanup::{Kind, Outcome};
    let failed = "/home/example/.cache/example-studio/a folder with a long name/index.db: Permission denied (os error 13)";
    vec![
        Outcome {
            freed: 6_300_000_000,
            left_out: vec!["Vivaldi".into(), "VS Code".into()],
            failed: vec![failed.into(); 2],
            failed_count: 12,
            ..Outcome::new(Kind::Caches)
        },
        Outcome { moved: 3, trashed: 1_200_000_000, ..Outcome::new(Kind::Downloads) },
    ]
}

/// Two controllers: one with lights that can be set, one that is nearly empty.
fn controllers() -> Vec<gamepads::Pad> {
    use gamepads::*;
    let pad = |name: &str, model, uniq: &str, percent| Pad {
        name: name.into(),
        model,
        connection: Connection::Bluetooth,
        uniq: uniq.into(),
        vendor: 0x054c,
        product: 0x0ce6,
        driver: "playstation".into(),
        event: Some("/nonexistent".into()),
        battery: Some(Battery { percent: Some(percent), level: None, status: "Discharging".into() }),
        leds: Leds { lightbar: Some("/nonexistent".into()), rgb: None, players: vec!["/nonexistent".into(); 5], writable: true },
    };
    vec![pad("", Model::DualSense, "5a:00:00:b7:10:21", 80), pad("", Model::EightBitDo, "5a:00:00:b7:10:22", 10)]
}

/// A security monitor that has found things, and holds one.
fn monitor() -> crate::security::Overview {
    use crate::security::*;
    let alert = |severity: &str, summary: &str| Alert {
        time: 1_796_000_000,
        detector: "outgoing-connections".into(),
        severity: severity.into(),
        summary: summary.into(),
        process: "example-updater".into(),
        remote: "192.0.2.44:443".into(),
        explain: None,
        attack: vec![Technique { id: "T1071.001".into(), name: "Application Layer Protocol: Web Protocols".into() }],
    };
    Overview {
        name: "Monitor".into(),
        running: true,
        alerts: vec![
            alert("critical", "A program nobody started before sends data to an address no other program uses, every sixty seconds"),
            alert("warning", "A new program listens for connections from the network"),
        ],
        signatures: Some(1_796_000_000),
        clamav: true,
        has_quarantine: true,
        quarantine: vec![],
        has_scan: true,
        controls: controls(),
        contained: Some("It read files it was not asked to read".into()),
        has_release: true,
        held: vec![Held {
            id: "0".into(),
            original: "/home/example/Downloads/invoice-december-2026.pdf.desktop".into(),
            kind: "file".into(),
            reason: "A program that looks like a document".into(),
            held_at: 1_796_000_000,
            seen_before: false,
        }],
        has_held: true,
        excludes: Some(Excludes {
            file: "/etc/example/scan-exclude".into(),
            entries: vec!["*.iso".into(), "~/Downloads/a folder with a long name/and another inside it".into()],
            error: None,
        }),
    }
}

/// The settings an operating system declares: a switch, a choice of many and a button.
fn controls() -> Vec<crate::controls::State> {
    use crate::controls::{State, Value};
    use yggdrasil_conf::integrations::{Control, ControlKind};
    let state = |kind, label: &str, value| State {
        control: Control {
            kind,
            id: label.to_lowercase(),
            label: label.into(),
            description: "What it does, in a line that is as long as such lines are: two or three short sentences. Like these.".into(),
            command: vec!["/nonexistent".into()],
        },
        value,
    };
    let options: Vec<String> = ["Amber", "Rowan", "Slate", "Juniper", "Marigold", "Cornflower"].map(String::from).to_vec();
    vec![
        state(ControlKind::Switch, "Check new files", Value::Switch(true)),
        state(ControlKind::Choice, "Voice", Value::Choice { current: options[0].clone(), options }),
        state(ControlKind::Action, "Preview voice", Value::Action),
    ]
}

/// Run in a process of its own by the test below, with one made-up system.
#[test]
fn child() {
    let Some(laid_out) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    let system = PathBuf::from(std::env::var_os("YGGDRASIL_SETTINGS_FIXTURE").unwrap());
    let system = system.file_stem().unwrap().to_str().unwrap();
    // before anything asks: their operating system is made up too (tests/os), and one has none that says anything
    let os = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/os");
    yggdrasil_conf::integrations::read_from(if system == "displays-single" { vec![] } else { vec![os] });
    let start = Instant::now();
    let mut places: Vec<Place> = PAGES.iter().map(|(page, ..)| Place::new(*page, "", None)).collect();
    let mut shown = HashMap::new();
    for (_, page, what, shows, setup) in more().into_iter().filter(|m| m.0 == system) {
        places.push(Place::new(page, what, Some(setup)));
        shown.insert(what, shows);
    }
    let mut been: BTreeSet<Vec<String>> = BTreeSet::new();
    // the drop-downs of a page are there after each of its presses
    let mut opened: HashMap<Vec<String>, BTreeSet<String>> = HashMap::new();
    let ctx = context();
    let in_wide = context();
    let mut fonts = in_wide.fonts(|f| f.definitions().clone());
    wide(&mut fonts);
    while let Some(Place { page, what, setup, way, offered }) = places.pop() {
        let mut rig = Rig::new(&ctx, page, setup);
        let mut path = rig.app.path();
        if let Some(shows) = shown.remove(what) {
            let there: Vec<String> = rig.look().things.into_iter().map(|(_, t)| t.name).collect();
            assert!(there.iter().any(|t| t.contains(shows)), "{what} on {page:?}: there is no \"{shows}\", only {there:?}");
        }
        // the presses that left the path as it is: many buttons ask on the page they are on
        let mut asked = vec![what.to_string()];
        let there = way.iter().all(|name| {
            let pressed = rig.press(name);
            let now = rig.app.path();
            if now == path {
                asked.push(name.clone());
            } else {
                (path, asked) = (now, vec![]);
            }
            pressed
        });
        assert!(there, "on {page:?} {what} there was something of each of these names to press, and now there is not: {way:?}");
        // (more than one way leads to most pages)
        let place: Vec<String> = path.iter().chain(&asked).filter(|p| !p.is_empty()).cloned().collect();
        if !been.insert(place.clone()) {
            continue;
        }
        let place = place.join(" > ");
        rig.unfold();
        // most systems have most pages alike: each is laid out once
        if rig.is_new(&laid_out) {
            let say = |size: Vec2, how: &str, faults: Faults| {
                for (thing, fault) in faults {
                    println!("FAULT {place}, {} x {}{how}: \"{thing:.70}\" {fault}", size.x, size.y);
                }
            };
            let least = least(crate::SIZES);
            for size in SIZES.into_iter().chain(HALVES).chain([least[2]]) {
                say(size, "", rig.check(size));
            }
            say(WAY, " by keyboard", rig.walk(WAY));
            let before = opened.entry(path.clone()).or_default();
            let new: BTreeSet<String> = rig.openers().map(|(_, name)| name).filter(|name| before.insert(name.clone())).collect();
            for size in [SIZES[5], least[2], HALVES[0]].into_iter().filter(|_| !new.is_empty()) {
                say(size, "", rig.check_opened(size, &new));
            }
            let usual = std::mem::replace(&mut rig.ctx, in_wide.clone());
            forget(&rig.ctx);
            rig.size = WAY;
            rig.unfold();
            for size in [SIZES[3], least[0], least[1]] {
                // (each time: the page of the fonts sets them anew)
                rig.ctx.set_fonts(fonts.clone());
                say(size, " in a wide font", rig.check(size));
            }
            rig.ctx = usual;
            println!("PLACE {place} ({:?})", start.elapsed());
        }
        if way.len() < 3 {
            rig.size = WAY;
            // what the same page led to before the last press is on its way already
            let mut led = if offered.0 == path { offered.1 } else { BTreeSet::new() };
            let new: Vec<String> = rig.leads().0.into_iter().map(|(_, name)| name).filter(|name| led.insert(name.clone())).collect();
            for name in new {
                let way = way.iter().cloned().chain([name]).collect();
                places.push(Place { page, what, setup, way, offered: (path.clone(), led.clone()) });
            }
        }
    }
    if system == "parts" {
        readouts(&ctx, "", &HALVES);
        in_wide.set_fonts(fonts);
        readouts(&in_wide, " in a wide font", &[]);
    }
    for (file, line) in crate::ui::headless::WINDOWS.lock().unwrap().iter() {
        println!("WINDOW {file}:{line}");
    }
    println!("DONE {} places in {:?}", been.len(), start.elapsed());
}

/// Lays out the two small windows with the graphics card's and the processor's readings, in their own sizes and in `more`.
fn readouts(ctx: &egui::Context, how: &str, more: &[Vec2]) {
    use crate::readout::{Kind, Window, SIZES};
    for kind in [Kind::Gpu, Kind::Cpu] {
        let window = std::cell::RefCell::new(Window::new(kind, ctx));
        let mut rig = Rig::of(ctx, Box::new(move |_, ui| window.borrow_mut().draw(ui)));
        // (the first reading comes after a second)
        let start = Instant::now();
        while !rig.look().things.iter().any(|(_, t)| t.name == "Load") {
            assert!(start.elapsed() < Duration::from_secs(30), "no readings in the window \"{}\"", kind.title());
            std::thread::sleep(Duration::from_millis(50));
        }
        for size in [Vec2::from(SIZES.usual), Vec2::from(SIZES.least)].into_iter().chain(least(SIZES)).chain(more.iter().copied()) {
            for (thing, fault) in rig.check(size) {
                println!("FAULT the window \"{}\", {} x {}{how}: \"{thing:.70}\" {fault}", kind.title(), size.x, size.y);
            }
        }
        println!("PLACE the window \"{}\"{how}", kind.title());
    }
}

/// A made-up home for `system` under `work`: the pictures' (tests/screenshots/home), the packaged wallpapers' names, two apps,
/// the operating system's list of optional software (tests/os), and for some the other layout.
fn home(work: &Path, system: &str) -> PathBuf {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let to = to.join(e.file_name());
            if e.path().is_dir() {
                copy(&e.path(), &to);
            } else {
                std::fs::copy(e.path(), to).unwrap();
            }
        }
    }
    let home = work.join(system);
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    copy(&here.join("../../tests/screenshots/home"), &home);
    std::fs::copy(here.join("tests/os/components.json"), home.join("components.json")).unwrap();
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    for (id, name) in [("org.example.Studio", "Example Studio"), ("org.example.Notes", "Example Notes with a Rather Long Name")] {
        let text =
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=/nonexistent/{id} %U\nMimeType=text/markdown;application/pdf;\n");
        std::fs::write(apps.join(format!("{id}.desktop")), text).unwrap();
    }
    // the names of the packaged wallpapers, each under a small picture (they are in no folder of the system where none is installed)
    let pictures = home.join("Pictures/Packaged");
    std::fs::create_dir_all(&pictures).unwrap();
    for facts in std::fs::read_dir(here.join("../wallpapers")).unwrap().flatten().map(|e| e.path()) {
        if facts.extension().is_some_and(|e| e == "txt") {
            let to = pictures.join(facts.file_name().unwrap());
            std::fs::copy(&facts, &to).unwrap();
            std::fs::copy(home.join("Pictures/Morning lake.png"), to.with_extension("png")).unwrap();
            std::fs::copy(facts.with_extension("day"), to.with_extension("day")).unwrap();
        }
    }
    std::fs::write(home.join(".config/yggdrasil/wallpapers.conf"), format!("folder = {}\n", pictures.display())).unwrap();
    if system == "parts" {
        std::fs::write(home.join(".config/yggdrasil/panel.conf"), "layout = windows\ndeveloper = yes\n").unwrap();
    }
    // one of the fonts there are (the stand-in's list), for its sample on Appearance > Fonts
    let fonts = home.join(".local/share/fonts");
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::write(fonts.join("ExampleSans.ttf"), &*egui::FontDefinitions::default().font_data["Ubuntu-Light"].font).unwrap();
    home
}

/// A folder of its own for the test named `name`: the stand-ins for the programs a page starts by itself, and the homes.
fn work(name: &str) -> PathBuf {
    let work = std::env::temp_dir().join(format!("yggdrasil-settings-{name}-{}", std::process::id()));
    std::fs::create_dir_all(work.join("bin")).unwrap();
    std::fs::create_dir_all(work.join("laid-out")).unwrap();
    let link = |to: &Path, name: &str| std::os::unix::fs::symlink(to, work.join("bin").join(name)).unwrap();
    let standin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/screenshots/bin/standin");
    for name in ["snapper", "systemctl", "nvidia-smi", "fc-list", "heimdall-fileguard"] {
        link(&standin, name);
    }
    link(Path::new("/usr/bin/basename"), "basename");
    work
}

/// Runs the test `test` in a process of its own, on the made-up system in `file`: what it printed.
fn run(work: &Path, file: &Path, test: &str) -> String {
    let system = file.file_stem().unwrap().to_str().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env_clear()
        .env(CHILD, work.join("laid-out"))
        .env("YGGDRASIL_SETTINGS_FIXTURE", file)
        .env("HOME", home(work, system))
        .env("PATH", work.join("bin"))
        .env("LANG", "C.UTF-8")
        .env("XDG_DATA_DIRS", work.join("none"))
        .env("XDG_RUNTIME_DIR", work.join("none"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    // (a name that is no test's runs nothing, and that is no failure to the test program)
    let done = out.status.success() && text.lines().any(|l| l.starts_with("DONE"));
    assert!(done, "{system}: {text}\n{}", String::from_utf8_lossy(&out.stderr));
    text
}

#[test]
fn every_page_fits_every_window() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let work = work("sizes");
    let mut systems: Vec<PathBuf> = std::fs::read_dir(here.join("tests/fixtures")).unwrap().flatten().map(|e| e.path()).collect();
    systems.sort();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let said = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()).min(systems.len()) {
            s.spawn(|| {
                while let Some(file) = systems.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let text = run(&work, file, "sizes::child");
                    said.lock().unwrap().push((file.file_name().unwrap().to_string_lossy(), text));
                }
            });
        }
    });
    let _ = std::fs::remove_dir_all(&work);
    let (mut faults, mut windows) = (vec![], BTreeSet::new());
    for (system, text) in said.into_inner().unwrap() {
        faults.extend(text.lines().filter_map(|l| l.strip_prefix("FAULT ")).map(|l| format!("{l} ({system})")));
        windows.extend(text.lines().filter_map(|l| l.strip_prefix("WINDOW ")).map(str::to_string));
    }
    assert!(faults.is_empty(), "{} things do not fit:\n{}", faults.len(), faults.join("\n"));
    // what the sources can put over a page, by file and line
    let mut unseen = vec![];
    for e in std::fs::read_dir(here.join("src")).unwrap().flatten() {
        let name = format!("src/{}", e.file_name().to_string_lossy());
        let text = if name.ends_with(".rs") && name != "src/sizes.rs" { std::fs::read_to_string(e.path()).unwrap() } else { continue };
        for (n, line) in text.lines().take_while(|l| *l != "mod tests {").enumerate() {
            let at = format!("{name}:{}", n + 1);
            // (the list of pages has a test of its own, below)
            let made = line.contains("ui::dialog(") || line.contains("ui::modal(") && !line.contains("pages-over");
            if made && !windows.contains(&at) {
                unseen.push(at.clone());
            }
            // (a test asks whether one is open)
            let line = line.replace("egui::Popup::is_", "");
            let own = ["Window::new(", "Modal::new(", "Area::new(", "Popup::"].iter().any(|w| line.contains(&format!("egui::{w}")));
            assert!(!own || name == "src/ui.rs", "{at}: a window over a page is made by ui::dialog or ui::modal");
        }
    }
    assert!(unseen.is_empty(), "not laid out: say in `more` (src/sizes.rs) how to open the window at {}", unseen.join(", "));
}

/// The test of the test: on a page that is as it should be, it finds the one thing that is put where it does not belong.
#[test]
fn what_does_not_fit_is_found() {
    type Plant = fn(&mut egui::Ui, egui::Pos2);
    type Place = fn(Rect) -> egui::Pos2;
    let ctx = egui::Context::default();
    // what is wrong with a page that scrolls, with `plant` on it or in the window beside it
    let faults = |on_page: bool, plant: Plant, place: Place| {
        let draw = move |_: &mut App, ui: &mut egui::Ui| {
            let window = ui.ctx().content_rect();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                (0..30).for_each(|n| {
                    ui.horizontal(|ui| {
                        ui.add_space(100.0);
                        ui.button(format!("Button {n}"))
                    });
                });
                if on_page {
                    plant(ui, place(Rect::from_x_y_ranges(window.x_range(), ui.min_rect().y_range())));
                }
            });
            if !on_page {
                plant(ui, place(window));
            }
        };
        let faults = Rig::of(&ctx, Box::new(draw)).check(vec2(600.0, 300.0));
        assert!(
            faults.iter().all(|(name, fault)| name == "Unknown" || name.contains("planted") || fault.contains("planted")),
            "{faults:?}"
        );
        faults
    };
    fn beside(ui: &mut egui::Ui, at: egui::Pos2) -> egui::Ui {
        ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(at, vec2(80.0, 20.0))))
    }
    let button: Plant = |ui, at| drop(beside(ui, at).button("planted"));
    let plants: [(&str, Plant); 3] = [
        ("button", button),
        ("label", |ui, at| drop(beside(ui, at).label("planted"))),
        ("painted text", |ui, at| {
            ui.painter().text(at, egui::Align2::LEFT_TOP, "planted", egui::FontId::default(), egui::Color32::WHITE);
        }),
    ];
    let inside: Place = |r| r.left_top() + vec2(200.0, 50.0);
    let outside: [(&str, Place); 6] = [
        ("at the left", |r| r.left_top() + vec2(-300.0, 50.0)),
        ("at the right", |r| r.right_top() + vec2(50.0, 50.0)),
        ("above", |r| r.left_top() + vec2(200.0, -100.0)),
        ("below", |r| r.left_bottom() + vec2(200.0, 50.0)),
        ("half at the left", |r| r.left_top() + vec2(-20.0, 50.0)),
        ("half at the right", |r| r.right_top() + vec2(-20.0, 50.0)),
    ];
    let mut missed = vec![];
    for on_page in [true, false] {
        for (what, plant) in plants {
            assert_eq!(faults(on_page, plant, inside), BTreeSet::new(), "a {what} in its place");
            let not_seen = outside.iter().filter(|(_, place)| faults(on_page, plant, *place).is_empty());
            missed.extend(not_seen.map(|(at, _)| format!("a {what} {at} ({})", if on_page { "on the page" } else { "in the window" })));
        }
    }
    let others: [(&str, Plant, Place); 5] = [
        (
            "a pop-up below",
            |ui, at| {
                let area = egui::Area::new(egui::Id::unique("area")).fixed_pos(at).constrain(false);
                area.show(ui.ctx(), |ui| drop(ui.button("planted")));
            },
            outside[3].1,
        ),
        (
            "a button under another",
            |ui, at| {
                let _ = beside(ui, at).button("planted");
                beside(ui, at).add_sized(vec2(90.0, 30.0), egui::Button::new("over it"));
            },
            inside,
        ),
        (
            "a button without words",
            |ui, at| drop(ui.interact(Rect::from_min_size(at, vec2(20.0, 20.0)), ui.scope_id().with("planted"), egui::Sense::click())),
            inside,
        ),
        (
            "a question and a sentence without a period",
            |ui, at| {
                let words = "Is it planted? It has no period";
                ui.painter().text(at, egui::Align2::LEFT_TOP, words, egui::FontId::default(), egui::Color32::WHITE);
            },
            inside,
        ),
        (
            "two sentences of which the last has no period",
            |ui, at| {
                ui.painter().text(at, egui::Align2::LEFT_TOP, "It is planted. So is this", egui::FontId::default(), egui::Color32::WHITE);
            },
            inside,
        ),
    ];
    missed.extend(others.iter().filter(|(_, plant, place)| faults(false, *plant, *place).is_empty()).map(|(what, ..)| what.to_string()));
    assert!(missed.is_empty(), "not found: {}", missed.join(", "));
}

/// The same in the middle of a page that is longer than its window: whatever is planted there is found, and nothing else is.
#[test]
fn what_cannot_be_seen_or_pressed_is_found() {
    use egui::{Align2, Button, Color32, ComboBox, FontId, Label, Role, ScrollArea, Sense, Slider, TextEdit, Ui, WidgetInfo};
    type Plant = fn(&mut Ui);
    fn at(ui: &mut Ui, at: egui::Pos2, size: Vec2, name: &str) {
        ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(at, size))).add_sized(size, Button::new(name));
    }
    // a place for something, and a control there named `planted`
    fn place(ui: &mut Ui, size: Vec2, sense: Sense, role: Option<Role>) -> Rect {
        let (rect, resp) = ui.allocate_exact_size(size, sense);
        if let Some(role) = role {
            resp.widget_info(|| WidgetInfo::labeled(role, true, "planted"));
        }
        rect
    }
    fn words(ui: &Ui, clip: Rect, at: egui::Pos2) {
        let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
        painter.text(at, Align2::LEFT_TOP, "planted words\nthat go on", FontId::default(), Color32::WHITE);
    }
    // (egui's own font: the test goes the same on every computer)
    let ctx = egui::Context::default();
    let size = vec2(600.0, 300.0);
    let page = |plant: Plant| {
        let draw = move |_: &mut App, ui: &mut Ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                (0..12).for_each(|n| drop(ui.button(format!("Button {n}"))));
                plant(ui);
                (12..30).for_each(|n| drop(ui.button(format!("Button {n}"))));
            });
        };
        Rig::of(&ctx, Box::new(draw))
    };
    let faults = |plant: Plant| {
        let mut rig = page(plant);
        let mut faults = rig.check(size);
        let openers = rig.openers().map(|(_, name)| name).collect();
        faults.extend(rig.check_opened(size, &openers));
        faults
    };
    let fine: &[(&str, Plant)] = &[
        ("nothing", |_| {}),
        ("named controls", |ui| {
            let (mut n, mut words) = (1.0, "typed".to_string());
            ui.name_inputs("a name", |ui| {
                ui.add(Slider::new(&mut n, 0.0..=5.0));
                ui.add(TextEdit::singleline(&mut words));
                ComboBox::from_id_salt("a").selected_text("100%").show_ui(ui, |ui| ui.button("one"));
            });
            ComboBox::from_label("a label").selected_text("100%").show_ui(ui, |ui| ui.button("one"));
            crate::ui::field(ui, &yggdrasil_ui::theme::palette(true), &mut words, "an example", 90.0, false).accessible_name("a name");
        }),
        ("a list of its own, longer than the page", |ui| {
            ScrollArea::vertical().max_height(90.0).show(ui, |ui| (0..40).for_each(|n| drop(ui.button(format!("in the list {n}")))));
        }),
        ("a list that makes only the rows in view", |ui| {
            ScrollArea::vertical().max_height(90.0).show_rows(ui, 24.0, 90, |ui, rows| {
                rows.for_each(|n| drop(ui.add_sized(vec2(120.0, 24.0), Button::new(format!("in the list {n}")))));
            });
        }),
        ("a list under the window's edge, and the row in it that has the keyboard also out of sight, with a clock", |ui| {
            ScrollArea::vertical().max_height(90.0).show_viewport(ui, |ui, view| {
                ui.set_min_size(vec2(200.0, 90.0 * 22.0));
                let left_top = ui.max_rect().left_top();
                let seen = (view.top() / 22.0) as usize..(view.bottom() / 22.0).ceil().min(90.0) as usize;
                for n in seen.clone().chain((!seen.contains(&40)).then_some(40)) {
                    let r = Rect::from_min_size(left_top + vec2(0.0, 22.0 * n as f32), vec2(120.0, 20.0));
                    let row = ui.interact(r, ui.unique_id().with(n), Sense::click());
                    row.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("row {n}")));
                }
                // (a minute ends after all of the page was seen in a high window)
                let clock = if ui.ctx().content_rect().height() == TALL { "12:00" } else { "12:01" };
                let at = left_top + vec2(130.0, 22.0 * 40.0);
                ui.painter().text(at, Align2::LEFT_TOP, clock, FontId::default(), Color32::WHITE);
            });
        }),
        ("words higher than the window", |ui| drop(ui.label("a line\n".repeat(60)))),
        ("a switch on its row", |ui| {
            let row = ui.allocate_response(vec2(300.0, 40.0), Sense::click());
            row.widget_info(|| WidgetInfo::labeled(Role::Button, true, "a row"));
            at(ui, row.rect.right_top() + vec2(-50.0, 5.0), vec2(40.0, 30.0), "on it");
        }),
    ];
    for (what, plant) in fine {
        assert_eq!(faults(*plant), Faults::new(), "{what}");
        // (nor does it need the second look `sure` takes)
        let mut rig = page(*plant);
        rig.size = vec2(size.x, TALL);
        rig.frames(3);
        let (_, all) = rig.reach(None);
        rig.size = size;
        rig.frames(3);
        assert_eq!(rig.reach(Some(&all)).0, Faults::new(), "{what}, at the first look");
    }
    // a page a little longer than its window, by less than what is over it, that stands at its end
    let mut rig = Rig::of(
        &ctx,
        Box::new(|_, ui| {
            ui.heading("the path over the page");
            ui.add_space(20.0);
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| (0..12).for_each(|n| drop(ui.button(format!("Button {n}")))));
        }),
    );
    rig.size = size;
    rig.frames(3);
    rig.frame(vec![
        Event::PointerMoved(egui::pos2(15.0, 200.0)),
        wheel(egui::TouchPhase::Start, Vec2::ZERO),
        wheel(egui::TouchPhase::Move, vec2(0.0, 1e6)),
    ])
    .drop_without_applying_deltas();
    rig.frame(vec![wheel(egui::TouchPhase::End, Vec2::ZERO)]).drop_without_applying_deltas();
    assert_eq!(rig.reach(None).0, Faults::new(), "a page that stands at its end");
    let plants: &[(&str, &str, Plant)] = &[
        ("a slider without a name", "has no name", |ui| drop(ui.add(Slider::new(&mut 1.0, 0.0..=5.0)))),
        ("a slider without a name or a number", "has no name", |ui| drop(ui.add(Slider::new(&mut 1.0, 0.0..=5.0).show_value(false)))),
        ("a number without a name", "has no name", |ui| drop(ui.add(egui::DragValue::new(&mut 1.0).suffix(" planted")))),
        ("a drop-down without a name", "has no name", |ui| {
            ComboBox::from_id_salt("a").selected_text("planted").show_ui(ui, |ui| ui.button("one"));
        }),
        ("a check box without a name", "has no name", |ui| drop(ui.checkbox(&mut true, ""))),
        ("a text box without a name", "has no name", |ui| drop(ui.text_edit_singleline(&mut String::new()))),
        ("a text box without a name, filled in", "has no name", |ui| drop(ui.text_edit_singleline(&mut "planted".to_string()))),
        ("a text box with an example", "has no name", |ui| drop(ui.add(TextEdit::singleline(&mut String::new()).hint_text("planted")))),
        ("a switch without a name", "has no name", |ui| drop(crate::ui::switch(ui, &yggdrasil_ui::theme::palette(true), &mut true))),
        ("an icon without a name that is dragged", "has no name", |ui| _ = place(ui, vec2(20.0, 20.0), Sense::drag(), None)),
        ("a button without height", "is too small to press", |ui| _ = place(ui, vec2(100.0, 0.0), Sense::click(), Some(Role::Button))),
        ("a button one point high", "is too small to press", |ui| _ = place(ui, vec2(100.0, 1.0), Sense::click(), Some(Role::Button))),
        ("a button under a painted panel", "lies under something painted", |ui| {
            let r = ui.button("planted").rect;
            ui.painter().rect_filled(r.expand(5.0), 0.0, Color32::RED);
        }),
        ("a switch under a painted panel", "lies under something painted", |ui| {
            let mut on = true;
            let r = ui.name_inputs("planted", |ui| crate::ui::switch(ui, &yggdrasil_ui::theme::palette(true), &mut on)).rect;
            ui.painter().rect_filled(r.expand(5.0), 0.0, Color32::RED);
        }),
        ("a slider under a painted panel", "lies under something painted", |ui| {
            let mut n = 1.0;
            let r = ui.name_inputs("planted", |ui| ui.add(Slider::new(&mut n, 0.0..=5.0).show_value(false))).rect;
            ui.painter().rect_filled(r.expand(5.0), 0.0, Color32::RED);
        }),
        ("a button half under another", "lies under \"over it\"", |ui| {
            let r = ui.button("planted").rect;
            at(ui, r.center_top(), vec2(90.0, 20.0), "over it");
        }),
        ("words that end on a switch", "is half on \"a switch\"", |ui| {
            let r = place(ui, vec2(40.0, 50.0), Sense::hover(), None);
            let mut on = true;
            let mut switch = ui.new_child(egui::UiBuilder::new().max_rect(r.translate(vec2(60.0, 0.0))));
            switch.name_inputs("a switch", |ui| crate::ui::switch(ui, &yggdrasil_ui::theme::palette(true), &mut on));
            words(ui, Rect::EVERYTHING, r.min);
        }),
        ("words cut below by a fixed row", "is cut off above or below", |ui| {
            let r = place(ui, vec2(200.0, 12.0), Sense::hover(), None);
            words(ui, r, r.min);
        }),
        ("words of a button cut below", "is cut off above or below", |ui| {
            let r = place(ui, vec2(200.0, 12.0), Sense::click(), Some(Role::Button));
            words(ui, r, r.min);
        }),
        ("words of a button cut at its right", "is cut off at the side", |ui| {
            let r = place(ui, vec2(50.0, 40.0), Sense::click(), Some(Role::Button));
            words(ui, r, r.min);
        }),
        ("words out of their button", "is half on", |ui| {
            let r = place(ui, vec2(50.0, 40.0), Sense::click(), Some(Role::Button));
            words(ui, Rect::EVERYTHING, r.min);
        }),
        ("words cut short with dots", "is cut short with dots", |ui| {
            ui.scope(|ui| {
                ui.set_max_width(60.0);
                ui.add(Label::new("planted words that go on and on").truncate());
            });
        }),
        ("a picture that goes out at the right", "is cut off at the side", |ui| {
            let r = Rect::from_min_size(ui.max_rect().right_top() + vec2(-10.0, 40.0), vec2(60.0, 20.0));
            ui.painter().rect_filled(r, 0.0, Color32::RED);
        }),
        ("a picture cut below by a fixed box", "is cut off above or below", |ui| {
            let r = place(ui, vec2(200.0, 40.0), Sense::hover(), None);
            ui.painter_at(r).rect_filled(Rect::from_min_size(r.min, vec2(60.0, 80.0)), 0.0, Color32::RED);
        }),
        ("a list that does not scroll", "cannot be scrolled to", |ui| {
            let list = ScrollArea::vertical().max_height(80.0).scroll_source(egui::scroll_area::ScrollSource::NONE);
            list.show(ui, |ui| (0..20).for_each(|n| drop(ui.button(format!("planted {n}")))));
        }),
        ("a box that cuts off the last of its buttons", "cannot be scrolled to", |ui| {
            let r = place(ui, vec2(200.0, 60.0), Sense::hover(), None);
            let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(r));
            inside.set_clip_rect(r.intersect(ui.clip_rect()));
            (0..6).for_each(|n| drop(inside.button(format!("planted {n}"))));
        }),
        ("a box that cuts off the last of its buttons in a low window", "cannot be scrolled to", |ui| {
            let r = place(ui, vec2(200.0, (ui.ctx().content_rect().height() / 3.0).min(400.0)), Sense::hover(), None);
            let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(r));
            inside.set_clip_rect(r.intersect(ui.clip_rect()));
            (0..8).for_each(|n| drop(inside.button(format!("planted {n}"))));
        }),
        ("a menu higher than the window", "cannot be scrolled to", |ui| {
            crate::ui::menu(ui, "a menu", "a menu".into(), |ui| (0..30).for_each(|n| drop(ui.button(format!("planted {n}")))));
        }),
        ("a drop-down whose list is too wide", "is cut off at the side", |ui| {
            ComboBox::from_label("a list").selected_text("a").show_ui(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.selectable_label(false, "planted ".repeat(30))
            });
        }),
        ("a page cut under a question", "is cut off at the side", |ui| {
            let r = Rect::from_min_size(ui.max_rect().right_top() + vec2(20.0, 40.0), vec2(60.0, 20.0));
            at(ui, r.min, r.size(), "planted");
            let _ = crate::ui::dialog("Question").show(ui.ctx(), |ui| drop(ui.label("words")));
        }),
        ("a question too wide under another", "is cut off at the side", |ui| {
            let _ = crate::ui::dialog("Planted").show(ui.ctx(), |ui| {
                ui.horizontal(|ui| (0..12).for_each(|n| drop(ui.button(format!("planted {n}")))));
            });
            let _ = crate::ui::dialog("Question").show(ui.ctx(), |ui| drop(ui.label("words")));
        }),
    ];
    let mut missed = vec![];
    for (what, how, plant) in plants {
        let faults = faults(*plant);
        if !faults.iter().any(|(_, fault)| fault.starts_with(how)) {
            missed.push(format!("{what} ({how}): {faults:?}"));
        }
    }
    assert!(missed.is_empty(), "not found: {}", missed.join(", "));
}

/// Run in a process of its own by the test below.
#[test]
fn list_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let ctx = context();
    // YGG-792: the page's name stands in the strip with the window's buttons, and the four color schemes beside each other
    let mut r = Rig::new(&ctx, Page::Appearance, None);
    r.size = SIZES[0];
    r.frames(3);
    let things: Vec<Thing> = r.look().things.into_iter().map(|(_, t)| t).collect();
    let name = things.iter().filter(|t| t.name == "Appearance" && t.rect.left() > 250.0).map(|t| t.rect).next();
    assert!(name.is_some_and(|r| r.bottom() < 44.0), "the page's name: {name:?}");
    let cards = yggdrasil_conf::scheme::SCHEMES.iter().map(|s| format!("{}: {}", s.name, s.about));
    let tops: Vec<f32> = cards.map(|c| things.iter().find(|t| t.name == c).unwrap_or_else(|| panic!("no {c}")).rect.top()).collect();
    assert!(tops.len() == 4 && tops.iter().all(|t| *t == tops[0]), "{tops:?}");
    let mut r = Rig::new(&ctx, Page::General, None);
    r.size = SIZES[0];
    r.frames(3);
    let shows = |r: &mut Rig, name: &str| r.look().things.iter().any(|(_, t)| t.name == name);
    assert!(shows(&mut r, SEARCH) && !shows(&mut r, LIST), "the usual window has the sidebar");
    r.size = SIZES[3];
    r.frames(3);
    assert!(!shows(&mut r, SEARCH) && shows(&mut r, LIST), "a narrow one has a button in its place");
    let expanded = |r: &mut Rig| {
        r.ctx.enable_accesskit();
        let out = r.frame(vec![]);
        let nodes = out.platform_output.accesskit_update.as_ref().map(|u| u.nodes.clone()).unwrap_or_default();
        out.drop_without_applying_deltas();
        nodes.into_iter().find(|(_, n)| n.label() == Some(LIST)).and_then(|(_, n)| n.is_expanded())
    };
    // with the keyboard alone: Tab comes to the button first, and one types at once
    r.key(egui::Key::Tab);
    assert_eq!((r.focused().as_str(), expanded(&mut r)), (LIST, Some(false)));
    r.key(egui::Key::Enter);
    assert_eq!((r.focused().as_str(), expanded(&mut r)), (SEARCH, Some(true)));
    r.frame(vec![Event::Text("displ".into())]).drop_without_applying_deltas();
    r.frames(3);
    assert!(shows(&mut r, "Displays") && !shows(&mut r, "Sound"), "the search finds its page");
    r.key(egui::Key::Tab);
    assert_eq!(r.focused(), "Displays");
    r.key(egui::Key::Enter);
    assert!(r.app.page == Page::Displays && !shows(&mut r, SEARCH), "choosing a page closes the list");
    // Esc and a click beside it close it, and the page stays; the search starts afresh
    assert!(r.press(LIST) && shows(&mut r, "Sound"));
    r.key(egui::Key::Escape);
    assert!(r.app.page == Page::Displays && !shows(&mut r, SEARCH));
    assert_eq!(r.focused(), LIST, "the keyboard goes back to the button");
    assert!(r.press(LIST));
    for events in crate::ui::headless::click(egui::pos2(500.0, 200.0)) {
        r.frame(events).drop_without_applying_deltas();
    }
    r.frames(3);
    assert!(r.app.page == Page::Displays && !shows(&mut r, SEARCH));
    // every page of the list can be reached in the smallest window
    for size in SIZES.into_iter().skip(2).chain(least(crate::SIZES)) {
        r.size = size;
        r.frames(3);
        assert!(r.press(LIST));
        assert_eq!(r.check(size), BTreeSet::new(), "{size}");
        r.key(egui::Key::Escape);
    }
    // a window made wide again has the sidebar, and the list is not open over it
    assert!(r.press(LIST));
    r.size = SIZES[0];
    r.frames(3);
    assert!(shows(&mut r, SEARCH) && !shows(&mut r, LIST) && !r.app.pages_open);
    // a window made narrower or wider has the same page: a text box keeps the keyboard and a list its place
    let mut r = Rig::new(&ctx, Page::DateTime, None);
    r.size = SIZES[0];
    r.frames(3);
    let zone = "Mountain Time (US & Canada)";
    let search = "Search time zones";
    // (the map has the zone's name too, as words)
    let of = |r: &mut Rig, name: &str| r.look().things.into_iter().find(|(_, t)| t.clicks && t.name == name).map(|(id, _)| id);
    assert!(of(&mut r, zone).is_some(), "the list of time zones is at the chosen one");
    let id = of(&mut r, search).unwrap();
    r.ctx.memory_mut(|m| m.request_focus(id));
    for size in [SIZES[4], SIZES[0], SIZES[5]] {
        r.size = size;
        r.frames(3);
        assert_eq!(r.focused(), search, "{size}");
        assert!(of(&mut r, zone).is_some(), "{size}: the list lost its place");
    }
    // the row of the page is in sight in the list, whatever opened the page, and the person scrolls from there
    let mut r = Rig::new(&ctx, Page::Accessibility, None);
    r.size = SIZES[1];
    r.frames(3);
    fn row(r: &mut Rig, name: &str) -> Rect {
        let at = r.look().things.into_iter().find(|(_, t)| t.clicks && t.name == name && t.rect.right() < crate::SIDEBAR);
        at.unwrap_or_else(|| panic!("no row {name}")).1.rect
    }
    fn seen(r: &mut Rig, name: &str) -> bool {
        let row = row(r, name);
        // (the list ends 16 above the window's end, and fades away in its last 20)
        row.top() > 60.0 && row.bottom() < r.size.y - 35.0
    }
    assert!(seen(&mut r, "Accessibility"), "{:?}", row(&mut r, "Accessibility"));
    for (page, name) in [(Page::Security, "Security"), (Page::Network, "Wi-Fi & network"), (Page::About, "General")] {
        let ctx = r.ctx.clone();
        r.app.open_page(page, &ctx);
        r.frames(3);
        assert!(seen(&mut r, name), "{name}: {:?}", row(&mut r, name));
    }
    // a new window gets the size it stays at after its first frames
    for size in [SIZES[0], SIZES[1]] {
        let ctx = r.ctx.clone();
        r.app.open_page(Page::Users, &ctx);
        r.size = size;
        r.frames(3);
        assert!(seen(&mut r, "Users"), "{size}: {:?}", row(&mut r, "Users"));
    }
    let ctx = r.ctx.clone();
    r.app.open_page(Page::Network, &ctx);
    r.frames(3);
    r.app.open_page(Page::About, &ctx);
    r.frames(3);
    let before = row(&mut r, "General");
    r.frame(vec![Event::PointerMoved(egui::pos2(100.0, 250.0))]).drop_without_applying_deltas();
    r.frame(vec![wheel(egui::TouchPhase::Move, vec2(0.0, -400.0))]).drop_without_applying_deltas();
    r.frames(20);
    assert!(row(&mut r, "General").top() > before.top() + 20.0, "it stays where the person scrolled it");
    // a click on a row in sight moves nothing
    let bluetooth = row(&mut r, "Bluetooth");
    assert!(seen(&mut r, "Bluetooth") && r.press("Bluetooth") && r.app.page == Page::Bluetooth);
    r.frames(3);
    assert_eq!(row(&mut r, "Bluetooth"), bluetooth);
    // (also at the list's end, where it fades away)
    r.size.y = 420.0;
    r.frames(3);
    let printers = row(&mut r, "Printers");
    assert!(!seen(&mut r, "Printers") && printers.bottom() < r.size.y - 16.0, "{printers:?}");
    assert!(r.press("Printers") && r.app.page == Page::Printers);
    r.frames(3);
    assert_eq!(row(&mut r, "Printers"), printers);
    // Escape is the answer that changes nothing
    let mut r = Rig::new(&ctx, Page::About, Some(|r| r.app.dev_prompt = true));
    assert!(shows(&mut r, "Not now"));
    r.key(egui::Key::Escape);
    assert!(!r.app.dev_prompt);
    let mut r = Rig::new(&ctx, Page::Users, Some(|r| r.app.acct_remove = Some(("someone".into(), true))));
    assert!(shows(&mut r, "Remove and delete files"));
    r.key(egui::Key::Escape);
    assert!(r.app.acct_remove.is_none() && !r.app.acct_busy);
    println!("DONE");
}

/// Run in a process of its own by the test below.
#[test]
fn once_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    const BUTTON: &str = "Restart into\u{2026}";
    const CHOSEN: &str = "Starting from a restore point";
    let ctx = context();
    let shows = |r: &mut Rig, name: &str| r.look().things.iter().any(|(_, t)| t.name == name);
    let line =
        |r: &mut Rig| r.look().things.iter().any(|(_, t)| t.name.starts_with("“Restart into” is only available for some restore points."));
    let mut r = Rig::new(&ctx, Page::Restore, None);
    r.size = SIZES[0];
    r.frames(3);
    // with the keyboard alone: Tab comes to the answer that changes nothing first, and that one and Escape give the keyboard back
    let button = r.look().things.into_iter().find(|(_, t)| t.name == BUTTON).unwrap().0;
    for leaves in [egui::Key::Escape, egui::Key::Enter] {
        r.ctx.memory_mut(|m| m.request_focus(button));
        r.key(egui::Key::Enter);
        assert_eq!(r.app.once_ask, Some(41));
        // (of the page behind the question only the words can be had)
        assert!(texts(&r.drawn[0].1).iter().any(|t| t.0 == BUTTON), "the button stays in its row, so the line under the list is true");
        r.key(egui::Key::Tab);
        assert_eq!(r.focused(), "Cancel");
        if leaves == egui::Key::Escape {
            r.key(egui::Key::Tab);
            assert_eq!(r.focused(), "Restart");
        }
        r.key(leaves);
        assert_eq!((r.app.once_ask, r.focused().as_str()), (None, BUTTON));
    }
    assert!(line(&mut r));
    // the page is left, or opened afresh, or the restore point cannot be started any more
    r.app.once_ask = Some(41);
    r.app.page = Page::About;
    r.frames(1);
    assert_eq!(r.app.once_ask, None);
    r.app.page = Page::Restore;
    r.app.once_ask = Some(41);
    r.app.rewind(Page::Restore);
    assert_eq!(r.app.once_ask, None);
    r.app.once_ask = Some(41);
    r.app.data.restore.as_mut().unwrap().once.why = Some("An update is waiting for a restart.".into());
    r.frames(3);
    assert!(r.app.once_ask.is_none() && !shows(&mut r, "Restart"));
    // one is chosen: the line under the list would be untrue
    let mut r = Rig::new(&ctx, Page::Restore, None);
    r.size = SIZES[0];
    r.app.data.restore.as_mut().unwrap().once.chosen = Some(41);
    r.frames(3);
    assert!(shows(&mut r, CHOSEN) && shows(&mut r, "Cancel") && !line(&mut r));
    println!("DONE");
}

/// Run in a process of its own by the test below.
#[test]
fn not_allowed_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let mut r = Rig::new(&context(), Page::Restore, None);
    let there: Vec<String> = r.look().things.into_iter().map(|(_, t)| t.name).collect();
    for name in ["Get access\u{2026}", "Starting from a restore point", "Cancel"] {
        assert!(there.iter().any(|t| t == name), "no {name}: {there:?}");
    }
    assert!(there.iter().any(|t| t.starts_with("Restore point 41. Applies only the next time your computer starts")), "{there:?}");
    println!("DONE");
}

/// "Restart into..." asks in a small window, and what is chosen is shown to somebody who may not see the restore points, too.
#[test]
fn a_restore_point_is_started_once_only_after_a_question() {
    let work = work("once");
    let system = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/system.json");
    run(&work, &system, "sizes::once_child");
    let snapper = work.join("bin/snapper");
    std::fs::remove_file(&snapper).unwrap();
    // (written by `install`: this process never holds it open for writing, which a parallel test's start would inherit)
    let text = work.join("text");
    std::fs::write(&text, "#!/bin/sh\necho 'No permissions.' >&2\nexit 1\n").unwrap();
    assert!(Command::new("install").args(["-m", "755"]).args([&text, &snapper]).status().unwrap().success());
    let chosen = work.join("chosen.json");
    let of = std::fs::read_to_string(system).unwrap();
    std::fs::write(&chosen, of.replace(r#"\"chosen\":null"#, r#"\"chosen\":41"#)).unwrap();
    run(&work, &chosen, "sizes::not_allowed_child");
    let _ = std::fs::remove_dir_all(&work);
}

/// Under `NARROW` a button at the top left opens the list of pages over the page.
#[test]
fn a_narrow_window_has_its_pages_behind_a_button() {
    let work = work("list");
    run(&work, &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/system.json"), "sizes::list_child");
    let _ = std::fs::remove_dir_all(&work);
}
