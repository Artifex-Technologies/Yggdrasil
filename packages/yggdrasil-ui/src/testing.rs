//! A whole window drawn without a screen, for the apps' tests: keys go in, and what a screen reader would find comes out (YGG-239).
//! Only with the feature `testing`, which the apps turn on for their tests.

use std::collections::BTreeSet;

use eframe::egui::accesskit::{Action, Node, NodeId, Role};
use eframe::egui::{self, Event, Key, Modifiers, Pos2, Rect, Vec2};

pub struct Window<A> {
    pub ctx: egui::Context,
    pub app: A,
    size: Vec2,
    nodes: Vec<(NodeId, Node)>,
}

impl<A: eframe::App> Window<A> {
    pub fn open(app: A, size: Vec2) -> Self {
        let mut w = Window { ctx: Default::default(), app, size, nodes: vec![] };
        w.ctx.enable_accesskit();
        w.frame(vec![]);
        w.rest();
        w
    }

    pub fn frame(&mut self, events: Vec<Event>) {
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.size));
        let input = egui::RawInput { screen_rect, events, focused: true, ..Default::default() };
        let mut out = self.ctx.run_ui(input, |ui| self.app.ui(ui, &mut eframe::Frame::_new_kittest()));
        out.textures_delta.clear();
        self.nodes = out.platform_output.accesskit_update.expect("the tree for a screen reader").nodes;
    }

    /// Frames until what the last one asked for (the keyboard, scrolling) is there.
    pub fn rest(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }

    pub fn press(&mut self, key: Key) {
        self.press_with(Modifiers::NONE, key);
    }

    pub fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![Event::ModifiersChanged(modifiers), event(true), event(false), Event::ModifiersChanged(Modifiers::NONE)]);
        self.rest();
    }

    pub fn type_text(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.rest();
    }

    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.iter().map(|(_, n)| n)
    }

    pub fn node(&self, name: &str) -> &Node {
        let names = || self.nodes().filter_map(|n| n.label()).collect::<Vec<_>>();
        self.nodes().find(|n| n.label() == Some(name)).unwrap_or_else(|| panic!("no {name:?} in {:?}", names()))
    }

    /// What a screen reader says has the keyboard: the control, or the line that it stands for (`focus::stands_for`).
    pub fn at(&self) -> String {
        let Some(on) = self.ctx.memory(|m| m.focused()) else { return "nothing".into() };
        let by = |id: NodeId| self.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n);
        let node = by(on.accesskit_id());
        let node = node.and_then(|n| n.active_descendant()).map_or(node, by);
        node.and_then(|n| n.label()).unwrap_or("something without a name").to_string()
    }

    /// Tab, until the control called `name` has the keyboard.
    pub fn tab_to(&mut self, name: &str) {
        let mut seen = vec![];
        for _ in 0..80 {
            self.press(Key::Tab);
            if self.at() == name {
                return;
            }
            seen.push(self.at());
        }
        panic!("Tab never comes to {name:?}: {seen:?}");
    }

    /// The drop-down called `name` opens with the keyboard and closes when Tab goes on from it: open, it would lie over what has the
    /// keyboard then (YGG-554).
    pub fn drop_down_closes(&mut self, name: &str) {
        let open = |w: &Self| w.ctx.viewport(|v| v.prev_pass.layers.values().any(|l| !l.open_popups.is_empty()));
        self.tab_to(name);
        self.press(Key::Enter);
        assert!(open(self), "{name} does not open");
        for _ in 0..80 {
            self.press(Key::Tab);
            // (Tab goes through its own lines first)
            if !open(self) {
                return;
            }
        }
        panic!("{name} stays open, with the keyboard at {:?}", self.at());
    }

    /// Nothing that can be pressed or typed into stands nearer to the window's sides than `margin`, and something reaches as far at
    /// the left. (The window buttons have a place of their own there, whatever the margin.)
    pub fn margins(&self, margin: f64) {
        let of = |n: &Node| (n.bounds(), n.label().unwrap_or_default().to_string());
        let all: Vec<_> = self.nodes().filter(|n| n.supports_action(Action::Click) && n.role() != Role::Label).map(of).collect();
        let own = |name: &str| !["Close", "Minimize", "Maximize", "Restore"].contains(&name);
        let all: Vec<_> =
            all.into_iter().filter(|n| own(&n.1)).filter_map(|(at, name)| Some((at?.x0, f64::from(self.size.x) - at?.x1, name))).collect();
        let nearest = |side: fn(&(f64, f64, String)) -> f64| all.iter().map(side).fold(f64::INFINITY, f64::min);
        let (left, right) = (nearest(|n| n.0), nearest(|n| n.1));
        assert!((left - margin).abs() <= 0.5 && right >= margin - 0.5, "{left} left, {right} right, not {margin}: {all:?}");
    }

    /// Everything that can be pressed or typed into has a name, no two of them the same one.
    pub fn all_named(&self) {
        let mut names = vec![];
        for n in self.nodes() {
            assert_ne!(n.role(), Role::Unknown, "{n:?}");
            let typed =
                matches!(n.role(), Role::TextInput | Role::PasswordInput | Role::MultilineTextInput | Role::ComboBox | Role::Slider);
            // (text that can be marked is a click for egui, too)
            if matches!(n.role(), Role::ScrollBar | Role::Label) || !(typed || n.supports_action(Action::Click)) {
                continue;
            }
            let name = n.label().unwrap_or_default().trim();
            // a sign alone says nothing when it is read out; a digit does
            assert!(name.chars().count() > 1 || name.parse::<u8>().is_ok(), "a {:?} called {name:?}: {n:?}", n.role());
            names.push(name);
        }
        let all = names.len();
        names.sort_unstable();
        let shown = format!("{names:?}");
        names.dedup();
        assert_eq!(names.len(), all, "{shown}");
        assert!(all > 0, "nothing was drawn");
    }
}

// what the tests that lay out every page in many windows look at (Settings' and Agora's sizes.rs)

/// What is wrong: the words or the name of a thing, and what is wrong with it.
pub type Faults = BTreeSet<(String, String)>;

/// Pixels are rounded: what is missing of a thing by less than this is not missing.
pub const SLACK: f32 = 2.0;

/// The wheel turned right and down by that many points. (Between the start and the end of a touch the page goes exactly as far as it is told,
/// at once.)
pub fn wheel(phase: egui::TouchPhase, by: Vec2) -> Event {
    let (unit, source) = (egui::MouseWheelUnit::Point, egui::MouseWheelSource::Wheel);
    Event::MouseWheel { unit, delta: -by, phase, source, modifiers: egui::Modifiers::NONE }
}

/// Whether the two have more in common than an edge.
pub fn overlap(a: Rect, b: Rect) -> bool {
    let both = a.intersect(b);
    both.width() > SLACK && both.height() > SLACK
}

/// Something painted.
pub struct Paint {
    pub words: Option<String>,
    /// the words end in dots before they are all said
    pub cut_short: bool,
    /// nothing can be seen through it
    pub solid: bool,
    pub rect: Rect,
    pub clip: Rect,
}

/// What `shapes` are, in the order they are painted.
pub fn paints(shapes: &[egui::epaint::ClippedShape]) -> Vec<Paint> {
    fn walk(s: &egui::Shape, clip: Rect, out: &mut Vec<Paint>) {
        let (mut words, mut cut_short, mut solid) = (None, false, false);
        let rect = match s {
            egui::Shape::Vec(v) => return v.iter().for_each(|s| walk(s, clip, out)),
            egui::Shape::Noop => return,
            // a window's shadow
            egui::Shape::Rect(r) if r.blur_width > 0.0 => return,
            egui::Shape::Text(t) => {
                (words, cut_short) = (Some(t.galley.text().to_string()), t.galley.elided);
                // the letters themselves, without the room above and below them
                t.galley.mesh_bounds.translate(t.pos.to_vec2())
            }
            egui::Shape::Rect(r) => {
                solid = r.fill.is_opaque();
                r.rect
            }
            // (a picture counts like the colored tile that a computer without icon packs has in its place; a shading does not)
            egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                solid = true;
                m.calc_bounds()
            }
            s => s.visual_bounding_rect(),
        };
        out.push(Paint { words, cut_short, solid, rect, clip });
    }
    let mut out = vec![];
    shapes.iter().for_each(|s| walk(&s.shape, s.clip_rect, &mut out));
    out
}

/// The texts among `shapes`: what they say, where, and where they are drawn at most.
pub fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, Rect, Rect)> {
    paints(shapes).into_iter().filter_map(|p| p.words.map(|w| (w, p.rect, p.clip))).collect()
}

/// Words in a column so narrow that one is broken in two cannot be read (a path or an address may be: it has no better place).
pub fn broken_words(s: &egui::Shape, faults: &mut Faults) {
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
