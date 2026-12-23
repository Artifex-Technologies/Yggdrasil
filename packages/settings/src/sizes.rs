//! The test that lays out every page of Settings in windows of the sizes people have, from the usual one down to a small laptop's
//! at the largest text size, and with a font as wide as OpenDyslexic. It fails when something that can be clicked or read is cut
//! off or outside the window at a side, painted over the sidebar or over other words, or cannot be scrolled to, and when
//! something that can be clicked has no name or lies under other such things. It says the page, the window's size and the thing.
//!
//! What is laid out finds itself, so a page added later takes part:
//! - every page in `PAGES`, with each made-up system in tests/fixtures (a new file there is one more system);
//! - from each, every page a row or an (i) opens (`ui::opens_page` notes them), and what every button whose words end in
//!   dots asks: they are pressed as a screen reader presses them, one after the other;
//! - on each, what folds is unfolded, and every drop-down and colour is opened in the smallest windows;
//! - what no such row or button leads to is in `more`.
//!
//! It does not see words that a page cuts short itself, with dots at their end.
//!
//! Every window over a page is made by `ui::dialog` or `ui::modal`: the test also fails for one in the sources that was never
//! laid out.
//!
//! Nothing real is read or changed: each system is a process of its own with a made-up home, no bus, and no programs to start
//! but the pictures' stand-ins.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eframe::egui::{self, accesskit, vec2, Event, Rect, Vec2};

use crate::{App, Page, PAGES};

/// The windows, in points: the usual one; the narrowest with a sidebar; the largest one between the bar and the dock of a
/// 1920x1080 laptop at a text size of 250 % and of a 1366x768 one at 200 %; the smallest at 100 %; a 1366x768 laptop's at 250 %.
const SIZES: [Vec2; 6] =
    [vec2(1060.0, 720.0), vec2(crate::NARROW, 412.0), vec2(762.0, 376.0), vec2(675.0, 313.0), vec2(560.0, 400.0), vec2(540.0, 251.0)];

/// The window in which one goes from page to page: a small one is drawn faster.
const WAY: Vec2 = SIZES[3];

/// The least windows on small screens at 250 %: on a desktop that does not say what its panels leave, which is the least of all.
fn least() -> [Vec2; 3] {
    [(1366.0, 768.0), (1280.0, 800.0), (1024.0, 600.0)]
        .map(|(w, h)| crate::SIZES.least_in(yggdrasil_ui::winsize::room_on(vec2(w, h)), 2.5) / 2.5)
}

/// The fonts Settings offers for people who read badly are wider than egui's own, OpenDyslexic most: 1.7 times. Its file is not
/// on every computer, so egui's own stands in for it, that much larger (its lines are as high as OpenDyslexic's, or higher).
fn wide(fonts: &mut egui::FontDefinitions) {
    for (name, scale) in [("Ubuntu-Light", 1.7), ("Hack", 1.22)] {
        let font = std::sync::Arc::make_mut(fonts.font_data.get_mut(name).unwrap());
        font.tweak.scale = scale;
    }
}

/// What screen readers call the search box over the list of pages, and a narrow window's button for that list.
const SEARCH: &str = "Search settings";
const LIST: &str = "Pages and search";

/// Set for the process that lays out one made-up system.
const CHILD: &str = "YGG_SETTINGS_SIZES_CHILD";

/// The window itself, among the parts of a page that scroll.
const WINDOW: egui::Id = egui::Id::NULL;

/// Something on a page that can be clicked or read.
#[derive(Clone, Debug)]
struct Thing {
    name: String,
    clicks: bool,
    /// a drop-down or a colour: a click opens something over the page
    opens: bool,
    /// it has more under it, folded away
    folded: bool,
    rect: Rect,
    /// the part of it that shows (nothing, `is_negative`: scrolled out of sight, or outside the window)
    shown: Rect,
    /// the parts of the page it is in that scroll, from the innermost out, as they show; and the window
    inside: Vec<(egui::Id, Rect)>,
}

type Things = Vec<(egui::Id, Thing)>;

/// One frame's outcome.
struct Seen {
    things: Things,
    /// What is wrong with what is drawn, wherever the page is scrolled to: the words, and what is wrong with them.
    faults: BTreeSet<(String, String)>,
}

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
    /// What the last frame drew where a person can use it now: in the window on top, or on the page when none is over it.
    drawn: Layer,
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
        Rig {
            ctx: ctx.clone(),
            app: App::bare(),
            draw,
            time: ctx.input(|i| i.time),
            size: WAY,
            drawn: (egui::LayerId::background(), vec![]),
        }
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
            let over = ctx.memory(|m| m.layer_ids().filter(|l| m.areas().is_visible(l)).last());
            let top = over.unwrap_or(egui::LayerId::background());
            *drawn = (top, ctx.graphics(|g| g.get(top).map(|g| g.all_entries().cloned().collect()).unwrap_or_default()));
        })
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
            let now: Vec<String> = texts(&self.drawn.1).into_iter().map(|t| t.0).collect();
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

    /// Whether no page that looks just like this one has been laid out yet, by this system or another (each leaves a file in
    /// `laid_out`).
    fn is_new(&mut self, laid_out: &Path) -> bool {
        use std::hash::{Hash, Hasher};
        self.size = vec2(SIZES[0].x, 20000.0);
        self.frames(3);
        let mut look = std::hash::DefaultHasher::new();
        for (text, rect, _) in texts(&self.drawn.1) {
            (text, rect.min.x.to_bits(), rect.min.y.to_bits()).hash(&mut look);
        }
        std::fs::File::create_new(laid_out.join(look.finish().to_string())).is_ok()
    }

    /// Presses what is named `name`, as a screen reader does (it may be scrolled out of sight). False when it is not there.
    fn press(&mut self, name: &str) -> bool {
        let (mut there, things) = self.leads();
        there.extend(things.into_iter().map(|(id, t)| (id, t.name)));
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

    fn look(&mut self) -> Seen {
        self.look_after(vec![])
    }

    /// What there is once `events` have happened.
    fn look_after(&mut self, events: Vec<Event>) -> Seen {
        // (its tree is made only here: that takes a while)
        self.ctx.enable_accesskit();
        let out = self.frame(events);
        self.ctx.disable_accesskit();
        let window = Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let nodes: HashMap<accesskit::NodeId, &accesskit::Node> =
            out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.iter().map(|(i, n)| (*i, n))).collect();
        let mut faults = BTreeSet::new();
        let mut things = vec![];
        let mut fields = vec![];
        self.ctx.viewport(|v| {
            let all = &v.prev_pass.widgets;
            for w in all.layers().filter(|(layer, _)| **layer == self.drawn.0).flat_map(|(_, list)| list) {
                use accesskit::Role;
                let Some(node) = nodes.get(&w.id.accesskit_id()) else { continue };
                let role = node.role();
                if role == Role::TextInput {
                    fields.push(w.interact_rect);
                }
                let name =
                    [node.label(), node.value(), node.placeholder()].into_iter().flatten().find(|n| !n.is_empty()).unwrap_or_default();
                // what only holds other things
                let holds = matches!(role, Role::GenericContainer | Role::Window | Role::Dialog | Role::Pane | Role::ListBox);
                let (takes, unknown) = (w.sense.senses_click(), role == Role::Unknown);
                let clicks = takes && !holds;
                if !w.visible || !w.rect.is_positive() || (holds || unknown) && !takes || holds && name.is_empty() {
                    continue;
                }
                if name.is_empty() && clicks && role != Role::ScrollBar {
                    faults.insert((format!("{role:?}"), "has no name".to_string()));
                }
                let name = if name.is_empty() { format!("{role:?}") } else { name.to_string() };
                let (mut inside, mut part) = (vec![], w);
                while let Some(holds) = all.get(part.parent_id).filter(|p| p.id != part.id) {
                    // what scrolls is longer than what it is in
                    let (part_y, holds_y) = (part.rect.y_range(), holds.rect.y_range());
                    if part.id != w.id
                        && part.interact_rect.is_positive()
                        && (part_y.min < holds_y.min - 1.0 || part_y.max > holds_y.max + 1.0)
                    {
                        inside.push((part.id, part.interact_rect));
                    }
                    part = holds;
                }
                inside.push((WINDOW, window));
                let opens = w.enabled && matches!(role, Role::ComboBox | Role::ColorWell);
                let folded = node.is_expanded() == Some(false);
                let shown = w.interact_rect.intersect(window);
                things.push((w.id, Thing { name, clicks, opens, folded, rect: w.rect, shown, inside }));
            }
        });
        out.drop_without_applying_deltas();
        for (n, (_, t)) in things.iter().enumerate() {
            // (what is scrolled out of sight has its left and right end in sight all the same)
            if t.rect.left() < t.shown.left() - 0.5 || t.rect.right() > t.shown.right() + 0.5 {
                faults.insert((t.name.clone(), "is cut off at the side".to_string()));
            }
            // a click goes to what was drawn last
            let middle = Rect::from_center_size(t.shown.center(), t.shown.size() / 2.0);
            let over = |at| things[n + 1..].iter().find(|(_, o)| o.clicks && o.shown.contains(at));
            if let Some((_, o)) = over(middle.center()).filter(|_| t.clicks && t.shown.is_positive()) {
                if [middle.left_top(), middle.right_top(), middle.left_bottom(), middle.right_bottom()]
                    .into_iter()
                    .all(|p| over(p).is_some())
                {
                    faults.insert((t.name.clone(), format!("lies under \"{}\"", o.name)));
                }
            }
        }
        let texts: Vec<_> = texts(&self.drawn.1)
            .into_iter()
            .map(|(text, rect, clip)| (text, rect, clip.intersect(window)))
            // (one that is drawn nowhere is in something that is out of sight)
            .filter(|(text, rect, clip)| !text.trim().is_empty() && rect.is_finite() && clip.is_positive())
            // what is typed scrolls in its box
            .filter(|(_, rect, clip)| !fields.iter().any(|f| f.expand(2.0).contains_rect(rect.intersect(*clip))))
            .collect();
        for (text, rect, clip) in &texts {
            // what is only painted is no thing to egui: here it is one, which scrolls with the smallest part of the page that
            // holds all it may be drawn in
            if !things.iter().any(|(_, t)| t.rect.expand(2.0).contains(rect.center())) {
                let holds =
                    |r: &Rect| r.top() < clip.top() + 4.0 && r.bottom() > clip.bottom() - 4.0 && r.x_range().contains(clip.center().x);
                let parts = things.iter().flat_map(|(_, t)| &t.inside).filter(|(_, r)| holds(r));
                let part = parts.min_by(|(_, a), (_, b)| a.area().total_cmp(&b.area())).copied();
                let inside = part.into_iter().chain([(WINDOW, window)]).collect();
                let id = egui::Id::unique((text, rect.left().to_bits()));
                let shown = rect.intersect(*clip);
                let name = text.clone();
                things.push((id, Thing { name, clicks: false, opens: false, folded: false, rect: *rect, shown, inside }));
            }
        }
        let texts: Vec<_> = texts.into_iter().map(|(text, rect, clip)| (text, rect, rect.intersect(clip))).collect();
        // the sidebar goes as far as its search box and the edge beside it
        let sidebar = things.iter().find(|(_, t)| t.name == SEARCH).map(|(_, t)| t.rect.right());
        let drawn = things.iter().map(|(_, t)| (&t.name, t.shown)).chain(texts.iter().map(|(text, _, shown)| (text, *shown)));
        for (name, shown) in drawn.filter(|(_, shown)| shown.is_positive()) {
            if sidebar.is_some_and(|s| shown.left() < s && shown.right() > s + 10.0) {
                faults.insert((name.clone(), "is painted over the sidebar".to_string()));
            }
        }
        for (n, (text, rect, shown)) in texts.iter().enumerate() {
            if rect.left() < shown.left() - 1.0 || rect.right() > shown.right() + 1.0 {
                faults.insert((text.clone(), "is cut off at the side".to_string()));
            }
            for (other, _, there) in &texts[n + 1..] {
                let both = shown.shrink(1.5).intersect(there.shrink(1.5));
                if both.is_positive() {
                    faults.insert((text.clone(), format!("is painted over \"{other}\"")));
                }
            }
        }
        self.drawn.1.iter().for_each(|s| broken_words(&s.shape, &mut faults));
        Seen { things, faults }
    }

    /// Everything wrong with the page as it is, in a window of `size`.
    fn check(&mut self, size: Vec2) -> BTreeSet<(String, String)> {
        // in the window itself the whole of each thing shows, or it does after scrolling
        self.size = size;
        self.frames(1);
        let mut faults = self.sure(Rig::reach);
        // and what the page has, all of it at once: as wide as the window and as high as the page is long
        self.size.y = 20000.0;
        faults.extend(self.sure(|rig| {
            let mut seen = rig.look();
            if seen.things.is_empty() {
                seen.faults.insert(("the window".to_string(), "shows nothing".to_string()));
            }
            seen.faults
        }));
        faults
    }

    /// What `find` finds. A window just resized may need some more frames to be as it stays.
    fn sure(&mut self, find: fn(&mut Rig) -> BTreeSet<(String, String)>) -> BTreeSet<(String, String)> {
        let faults = find(self);
        if faults.is_empty() {
            return faults;
        }
        self.frames(2);
        find(self)
    }

    /// The page's drop-downs and colours.
    fn openers(&mut self) -> impl Iterator<Item = (egui::Id, String)> + use<> {
        self.look().things.into_iter().filter(|(_, t)| t.opens).map(|(id, t)| (id, t.name))
    }

    /// Everything wrong with what those named `names` open, in a window of `size`.
    fn check_opened(&mut self, size: Vec2, names: &BTreeSet<String>) -> BTreeSet<(String, String)> {
        let mut faults = BTreeSet::new();
        self.size = size;
        self.frames(1);
        for (id, name) in self.openers().filter(|(_, name)| names.contains(name)) {
            // one comes to it by scrolling
            self.act(id, accesskit::Action::ScrollIntoView);
            self.frames(1);
            let page = self.drawn.0;
            self.act(id, accesskit::Action::Click);
            self.frames(1);
            if self.drawn.0 == page {
                faults.insert((name, "opens nothing".to_string()));
                continue;
            }
            // (the square of colours is egui's own, and has no name)
            let found = self.reach().into_iter().filter(|(thing, _)| thing != "Unknown");
            faults.extend(found.map(|(thing, fault)| (format!("{name} > {thing}"), fault)));
            self.key(egui::Key::Escape);
        }
        faults
    }

    /// Everything wrong with the window as it is: `look`'s, wherever one scrolls to, and what cannot be scrolled to.
    fn reach(&mut self) -> BTreeSet<(String, String)> {
        let mut faults = BTreeSet::new();
        // for each thing, whether its upper and its lower end have been in view or can be: what is between the first and the
        // last place a page scrolls to is passed on the way
        let mut ends: HashMap<egui::Id, (String, bool, bool)> = HashMap::new();
        let mut scrolled: Vec<egui::Id> = vec![];
        let mut before: Things = vec![];
        let times = |scrolled: &[egui::Id], id| scrolled.iter().filter(|s| **s == id).count();
        let mut after = vec![];
        loop {
            let seen = self.look_after(after);
            faults.extend(seen.faults);
            // a long list makes only the rows in view: one that is gone was passed
            for (id, t) in before.iter().filter(|(_, t)| scrolled.last() == Some(&t.inside[0].0)) {
                if !seen.things.iter().any(|(now, _)| now == id) {
                    ends.insert(*id, (t.name.clone(), true, true));
                }
            }
            let mut next: Option<(egui::Id, Rect)> = None;
            for (id, t) in &seen.things {
                let e = ends.entry(*id).or_insert_with(|| (t.name.clone(), false, false));
                let place = t.inside[0].1;
                let (top, bottom) = (t.rect.top() > place.top() - 1.5, t.rect.bottom() < place.bottom() + 1.5);
                // all of it in view, or all of that place filled with it: nothing else hides it
                if !(top && bottom) || t.shown.height() > t.rect.height() - 3.0 {
                    *e = (t.name.clone(), e.1 | top, e.2 | bottom);
                }
                if e.1 && e.2 {
                    continue;
                }
                // a list inside the page before the page, which moves it
                for (id, r) in t.inside.iter().filter(|(id, _)| *id != WINDOW && times(&scrolled, *id) < 3) {
                    if next.is_none_or(|(_, n)| r.area() < n.area()) {
                        next = Some((*id, *r));
                    }
                }
            }
            let Some((id, inside)) = next else { break };
            // down, back up, and down again (it may have begun at its end)
            let down = times(&scrolled, id) != 1;
            // as a person: the pointer over that part of the page (at its edge: a list in its middle would scroll instead), and
            // the wheel, a long way
            scrolled.push(id);
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, if down { -1e6 } else { 1e6 }),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(inside.left_center() + vec2(3.0, 0.0)), wheel]).drop_without_applying_deltas();
            // (the wheel turns on for some frames: with the pointer elsewhere, a list at its end does not hand that to the page)
            after = vec![Event::PointerMoved(egui::pos2(-9.0, -9.0))];
            before = seen.things;
        }
        let hidden = ends.into_values().filter(|(_, top, bottom)| !(top & bottom));
        faults.extend(hidden.map(|(name, ..)| (name, "cannot be scrolled to".to_string())));
        faults
    }
}

/// The texts among `shapes`: what they say, where, and where they are drawn at most.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, Rect, Rect)> {
    fn walk(s: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect, Rect)>) {
        match s {
            egui::Shape::Text(t) => {
                // the letters themselves, without the room above and below them
                let rect = t.galley.mesh_bounds.translate(t.pos.to_vec2());
                out.push((t.galley.text().to_string(), rect, clip));
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    shapes.iter().for_each(|s| walk(&s.shape, s.clip_rect, &mut out));
    out
}

/// Words in a column so narrow that one is broken in two cannot be read (a path or an address may be: it has no better place).
fn broken_words(s: &egui::Shape, faults: &mut BTreeSet<(String, String)>) {
    match s {
        egui::Shape::Text(t) => {
            for pair in t.galley.rows.windows(2) {
                let (a, b) = (pair[0].text(), pair[1].text());
                let end = a.rsplit(' ').next().unwrap_or_default();
                let start = b.split(' ').next().unwrap_or_default();
                if !pair[0].ends_with_newline && !end.is_empty() && end.chars().chain(start.chars()).all(char::is_alphabetic) {
                    faults.insert((t.galley.text().to_string(), format!("has a word broken in two: \"{end}\" \"{start}\"")));
                }
            }
        }
        egui::Shape::Vec(v) => v.iter().for_each(|s| broken_words(s, faults)),
        _ => {}
    }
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

/// What no row and no button that ends in dots leads to: the made-up system it is on, the page, what it is, and how to get
/// there.
fn more() -> Vec<(&'static str, Page, &'static str, Setup)> {
    fn press(rig: &mut Rig, names: &[&str]) {
        for name in names {
            if !rig.press(name) {
                let there: Vec<String> = rig.look().things.into_iter().map(|(_, t)| t.name).collect();
                panic!("there is no \"{name}\" on {:?}: {there:?}", rig.app.path());
            }
        }
    }
    fn add_drive(rig: &mut Rig, what: &str) {
        press(rig, &["Add a cloud drive", "Choose...", what]);
        // (a drop-down closes at a click of the pointer, not at a screen reader's)
        rig.key(egui::Key::Escape);
    }
    vec![
        ("system", Page::About, "Turn on Developer options?", |r| r.app.dev_prompt = true),
        ("system", Page::About, "Report a problem", |r| press(r, &["Report a problem"])),
        ("system", Page::About, "a report that is ready", |r| {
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
        ("system", Page::General, "Clean up?", |r| press(r, &["Storage", "Free up space", "Clean up"])),
        ("system", Page::General, "Clean up everything?", |r| {
            press(r, &["Storage", "Free up space", "Game shaders", "Trash", "Old downloads", "Clean up"]);
        }),
        ("system", Page::General, "cleaned up", |r| {
            press(r, &["Storage", "Free up space"]);
            r.app.cleanup.as_mut().unwrap().result = Some(cleaned());
        }),
        ("system", Page::Displays, "Keep these display settings?", |r| {
            let keep = crate::displays::Keep { deadline: Instant::now() + Duration::from_secs(3600) };
            r.app.displays_ui.prompt = Some(crate::displays_ui::Prompt { keep, answer: Default::default() });
        }),
        ("system", Page::CloudStorage, "Remove a drive", |r| press(r, &["OneDrive details", "Remove"])),
        ("system", Page::CloudStorage, "add Google Drive", |r| add_drive(r, "Google Drive")),
        ("system", Page::CloudStorage, "add an rclone remote", |r| add_drive(r, "An existing rclone remote")),
        ("system", Page::CloudStorage, "add a folder", |r| {
            add_drive(r, "A folder a sync app keeps");
            press(r, &["Add"]);
        }),
        ("system", Page::Bluetooth, "a controller's options", |r| {
            let bluetooth = r.app.data.bluetooth.as_mut().unwrap();
            bluetooth.pads = controllers();
            r.app.pad_sel = Some(bluetooth.pads[0].uniq.clone());
        }),
        ("system", Page::Security, "the monitor", |r| {
            r.app.data.security = Some(monitor());
            r.app.sec_sub = crate::SecSub::Monitor;
        }),
        ("system", Page::Security, "distress, filled in", |r| {
            r.app.distress = crate::distress::State::demo(true);
            r.app.sec_sub = crate::SecSub::Distress;
        }),
        ("system", Page::Assistant, "with settings", |r| r.app.data.assistant = Some(controls())),
        ("parts", Page::Users, "another account", |r| press(r, &["Casey Example with a Rather Long Name"])),
        ("parts", Page::Users, "an account that is kept", |r| press(r, &["Backup Helper"])),
        ("wifi", Page::Network, "a password", |r| press(r, &["Harbor Lights 7"])),
        ("wifi", Page::Network, "Join it anyway?", |r| press(r, &["Maple Street"])),
        ("wifi", Page::Network, "all it can ask", |r| press(r, &["Lantern Hall details", "Delete", "Custom", "Manual"])),
    ]
}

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
            description: "What it does, in a line that is as long as such lines are: two or three short sentences. Like these".into(),
            command: vec!["/nonexistent".into()],
        },
        value,
    };
    let options: Vec<String> = ["Amber", "Rowan", "Slate", "Juniper", "Marigold", "Cornflower"].map(String::from).to_vec();
    vec![
        state(ControlKind::Switch, "Check new files", Value::Switch(true)),
        state(ControlKind::Choice, "Voice", Value::Choice { current: options[0].clone(), options }),
        state(ControlKind::Action, "Hear the voice", Value::Action),
    ]
}

/// Run in a process of its own by the test below, with one made-up system.
#[test]
fn child() {
    let Some(laid_out) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    let system = PathBuf::from(std::env::var_os("YGGDRASIL_SETTINGS_FIXTURE").unwrap());
    let system = system.file_stem().unwrap().to_str().unwrap();
    let start = Instant::now();
    let mut places: Vec<Place> = PAGES.iter().map(|(page, ..)| Place::new(*page, "", None)).collect();
    places.extend(more().into_iter().filter(|m| m.0 == system).map(|(_, page, what, setup)| Place::new(page, what, Some(setup))));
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
        // a way that is gone: what it began with has changed meanwhile
        if !there {
            continue;
        }
        // (more than one way leads to most pages)
        let place: Vec<String> = path.iter().chain(&asked).filter(|p| !p.is_empty()).cloned().collect();
        if !been.insert(place.clone()) {
            continue;
        }
        let place = place.join(" > ");
        rig.unfold();
        // most systems have most pages alike: each is laid out once
        if rig.is_new(&laid_out) {
            let say = |size: Vec2, how: &str, faults: BTreeSet<(String, String)>| {
                for (thing, fault) in faults {
                    println!("FAULT {place}, {} x {}{how}: \"{thing:.70}\" {fault}", size.x, size.y);
                }
            };
            let least = least();
            for size in SIZES.into_iter().chain([least[2]]) {
                say(size, "", rig.check(size));
            }
            let before = opened.entry(path.clone()).or_default();
            let new: BTreeSet<String> = rig.openers().map(|(_, name)| name).filter(|name| before.insert(name.clone())).collect();
            for size in [SIZES[5], least[2]].into_iter().filter(|_| !new.is_empty()) {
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
    for (file, line) in crate::ui::headless::WINDOWS.lock().unwrap().iter() {
        println!("WINDOW {file}:{line}");
    }
    println!("DONE {} places in {:?}", been.len(), start.elapsed());
}

/// A made-up home for `system` under `work`: the pictures' (tests/screenshots/home), two apps, and for some the other layout.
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
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/screenshots/home"), &home);
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    for (id, name) in [("org.example.Studio", "Example Studio"), ("org.example.Notes", "Example Notes with a Rather Long Name")] {
        let text =
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=/nonexistent/{id} %U\nMimeType=text/markdown;application/pdf;\n");
        std::fs::write(apps.join(format!("{id}.desktop")), text).unwrap();
    }
    if system == "parts" {
        std::fs::write(home.join(".config/yggdrasil/panel.conf"), "layout = windows\ndeveloper = yes\n").unwrap();
    }
    home
}

/// A folder of its own for the test named `name`: the stand-ins for the programs a page starts by itself, and the homes.
fn work(name: &str) -> PathBuf {
    let work = std::env::temp_dir().join(format!("yggdrasil-settings-{name}-{}", std::process::id()));
    std::fs::create_dir_all(work.join("bin")).unwrap();
    std::fs::create_dir_all(work.join("laid-out")).unwrap();
    let link = |to: &Path, name: &str| std::os::unix::fs::symlink(to, work.join("bin").join(name)).unwrap();
    let standin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/screenshots/bin/standin");
    for name in ["snapper", "systemctl", "nvidia-smi"] {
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
        for (n, line) in text.lines().enumerate() {
            let at = format!("{name}:{}", n + 1);
            // (the list of pages has a test of its own, below)
            let made = line.contains("ui::dialog(") || line.contains("ui::modal(") && !line.contains("pages-over");
            if made && !windows.contains(&at) {
                unseen.push(at.clone());
            }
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
                (0..30).for_each(|n| drop(ui.button(format!("Button {n}"))));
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
            faults.iter().all(|(name, fault)| ["planted", "Unknown"].contains(&name.as_str()) || fault.contains("planted")),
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
    let others: [(&str, Plant, Place); 3] = [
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
    ];
    missed.extend(others.iter().filter(|(_, plant, place)| faults(false, *plant, *place).is_empty()).map(|(what, ..)| what.to_string()));
    assert!(missed.is_empty(), "not found: {}", missed.join(", "));
}

/// Run in a process of its own by the test below.
#[test]
fn list_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let ctx = context();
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
    for size in SIZES.into_iter().skip(2).chain(least()) {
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
    println!("DONE");
}

/// Under `NARROW` a button at the top left opens the list of pages over the page.
#[test]
fn a_narrow_window_has_its_pages_behind_a_button() {
    let work = work("list");
    run(&work, &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/system.json"), "sizes::list_child");
    let _ = std::fs::remove_dir_all(&work);
}
