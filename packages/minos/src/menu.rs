//! The right-click menu of files can be searched (YGG-710): what is typed while it is open leaves the entries that have it, those of
//! its submenus too; the arrows choose among them, and Enter takes the one that is marked.

use eframe::egui::{self, Key, Modifiers, RichText, WidgetText};
use yggdrasil_tags::Colour;
use yggdrasil_ui::theme;

/// What was typed into the menu that is open: for which file, in which frame it was drawn last, the words, and which entry is marked.
#[derive(Clone, Default, PartialEq)]
struct Typed {
    of: Option<egui::Id>,
    frame: u64,
    find: String,
    at: usize,
}

/// What becomes of the entries: they are drawn; or put on a list, each with its name, whether it can be used and a word on it; or the
/// one of this name is taken (palette.rs).
enum Way<'a> {
    Draw,
    List(&'a mut Vec<(String, bool, String)>),
    Take(&'a str),
}

pub(crate) struct Menu<'a> {
    pub ui: &'a mut egui::Ui,
    /// In small letters; empty while nothing is searched.
    find: String,
    /// The submenu whose entries are drawn among the others.
    under: String,
    at: usize,
    enter: bool,
    /// So many entries were drawn.
    n: usize,
    way: Way<'a>,
}

/// Draws the menu of `of`.
pub(crate) fn show(ui: &mut egui::Ui, of: egui::Id, entries: impl FnOnce(&mut Menu)) {
    let ctx = ui.ctx().clone();
    let id = egui::Id::unique("minos-menu-typed");
    let frame = ctx.cumulative_frame_nr();
    let mut t: Typed = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if t.of != Some(of) || frame.saturating_sub(t.frame) > 1 {
        t = Typed { of: Some(of), ..Typed::default() };
    }
    let before = t.find.clone();
    let enter = ctx.input_mut(|i| {
        for e in &i.events {
            if let egui::Event::Text(words) = e {
                t.find.extend(words.chars().filter(|c| !c.is_control()));
            }
        }
        i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
        if i.consume_key(Modifiers::NONE, Key::Backspace) {
            t.find.pop();
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
            t.at += 1;
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
            t.at = t.at.saturating_sub(1);
        }
        !t.find.trim().is_empty() && i.consume_key(Modifiers::NONE, Key::Enter)
    });
    if t.find != before || t.find.is_empty() {
        t.at = 0;
    }
    let head = if t.find.is_empty() { "Type to find an action" } else { &t.find };
    let head = RichText::new(head);
    let head = if t.find.is_empty() { head.size(12.0).weak() } else { head.strong() };
    theme::in_menu(ui, |ui| ui.label(head));
    let mut m = Menu { ui, find: t.find.trim().to_lowercase(), under: String::new(), at: t.at, enter, n: 0, way: Way::Draw };
    entries(&mut m);
    let n = m.n;
    if n == 0 {
        theme::in_menu(ui, |ui| ui.label(RichText::new("No matching actions").weak()));
    }
    if t.at >= n.max(1) {
        t.at = n.max(1) - 1;
        ctx.request_repaint();
    }
    t.frame = frame;
    ctx.data_mut(|d| d.insert_temp(id, t));
}

impl<'a> Menu<'a> {
    pub fn list(ui: &'a mut egui::Ui, into: &'a mut Vec<(String, bool, String)>) -> Menu<'a> {
        Menu { ui, find: String::new(), under: String::new(), at: 0, enter: false, n: 0, way: Way::List(into) }
    }

    pub fn take(ui: &'a mut egui::Ui, name: &'a str) -> Menu<'a> {
        Menu { ui, find: String::new(), under: String::new(), at: 0, enter: false, n: 0, way: Way::Take(name) }
    }

    /// The entry, where none is drawn: whether it is taken.
    fn undrawn(&mut self, label: &str, enabled: bool, note: &str) -> Option<bool> {
        let name = self.named(label);
        match &mut self.way {
            Way::Draw => None,
            Way::List(all) => {
                all.push((name, enabled, note.into()));
                Some(false)
            }
            Way::Take(what) => Some(enabled && *what == name),
        }
    }

    fn finds(&self, label: &str) -> bool {
        let label = format!("{} {}", self.under, label).to_lowercase();
        self.find.split_whitespace().all(|w| label.contains(w))
    }

    /// An entry; true when it is taken, and the menu closes then. `look` is its label as it is drawn.
    fn draw(&mut self, label: &str, look: WidgetText, enabled: bool, tip: &str) -> bool {
        if let Some(taken) = self.undrawn(label, enabled, "") {
            return taken;
        }
        self.put(label, look, enabled, tip).is_some_and(|(_, taken)| taken)
    }

    fn put(&mut self, label: &str, look: WidgetText, enabled: bool, tip: &str) -> Option<(egui::Response, bool)> {
        if !self.finds(label) {
            return None;
        }
        let marked = !self.find.is_empty() && self.n == self.at;
        self.n += 1;
        let r = self.ui.add_enabled(enabled, egui::Button::new(look).selected(marked));
        let r = if tip.is_empty() { r } else { r.on_hover_text(tip).on_disabled_hover_text(tip) };
        let taken = r.clicked() || (marked && enabled && self.enter);
        if taken {
            self.ui.close();
        }
        Some((r, taken))
    }

    fn named(&self, label: &str) -> String {
        if self.under.is_empty() {
            label.to_string()
        } else {
            // ("Compress to ZIP", and "Tags: Red")
            format!("{}{} {label}", self.under, if self.under.ends_with(" to") { "" } else { ":" })
        }
    }

    pub fn entry(&mut self, label: &str) -> bool {
        self.entry_if(true, label, "")
    }

    pub fn entry_if(&mut self, enabled: bool, label: &str, tip: &str) -> bool {
        self.draw(label, self.named(label).into(), enabled, tip)
    }

    pub fn colored(&mut self, label: &str, color: egui::Color32) -> bool {
        self.draw(label, RichText::new(self.named(label)).color(color).into(), true, "")
    }

    /// A tag: its dot before the name, and behind it a tick when the files have it.
    pub fn tag(&mut self, name: &str, color: Option<Colour>, on: bool) -> bool {
        if let Some(taken) = self.undrawn(name, true, if on { "already has this tag" } else { "" }) {
            return taken;
        }
        // room for the two
        let look = format!("\u{2003}\u{2003}{}\u{2003}\u{2003}", self.named(name));
        let Some((r, taken)) = self.put(name, look.into(), true, "") else { return false };
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, self.named(name)));
        let (p, look, middle) = (self.ui.painter(), self.ui.style().interact(&r), r.rect.center().y);
        let at = egui::pos2(r.rect.left() + 20.0, middle);
        match color {
            Some(c) => p.circle_filled(at, 5.0, crate::rgb(c.rgb())),
            None => p.circle_stroke(at, 4.25, egui::Stroke::new(1.5, look.text_color())),
        };
        if on {
            let tick = [(-14.0, 0.0), (-10.5, 3.5), (-4.5, -4.0)].map(|(x, y)| egui::pos2(r.rect.right() + x - 8.0, middle + y));
            p.line(tick.to_vec(), egui::Stroke::new(2.0, look.text_color()));
        }
        taken
    }

    pub fn line(&mut self) {
        if self.find.is_empty() && matches!(self.way, Way::Draw) {
            self.ui.separator();
        }
    }

    /// A submenu; while something is searched its entries are among the others.
    pub fn sub(&mut self, label: &str, entries: impl FnOnce(&mut Menu)) {
        if self.find.is_empty() && matches!(self.way, Way::Draw) {
            self.n += 1;
            self.ui.menu_button(label, |ui| {
                entries(&mut Menu { ui, find: String::new(), under: String::new(), at: 0, enter: false, n: 0, way: Way::Draw })
            });
        } else {
            self.under = label.to_string();
            entries(self);
            self.under.clear();
        }
    }
}
