//! The page Memory: Sarina's notes as a map (`map.rs`) and as a list, the note that is open beside them, and what waits for review. The
//! list has all that the map has, for the keyboard and for screen readers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{
    self, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText, Sense, Stroke, StrokeKind,
};
use yggdrasil_sarina::proto::{self, NoteText};
use yggdrasil_sarina::tree::{self, Tree};
use yggdrasil_sarina::vault::Vault;
use yggdrasil_ui::theme::{self, Palette};

use crate::map::{self, Map, Shown};
use crate::{fit, framed, vis, Act, App};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Map,
    List,
    Review,
}

/// A row of the list.
enum Row {
    /// a folder and how many of its notes are shown
    Folder(String, usize),
    Note(u32),
}

/// What is worked out from the notes, anew when they changed.
#[derive(Default)]
pub struct Page {
    pub tab: Tab,
    pub search: String,
    map: Map,
    /// the notes this is from (`Vault::revision`)
    of: Option<u64>,
    tree: Tree,
    paths: Vec<String>,
    titles: Vec<String>,
    /// what the search looks through, in small letters: title, path and tags
    words: Vec<String>,
    modified: Vec<i64>,
    fresh: Vec<f32>,
    place: HashMap<String, u32>,
    /// what was searched for, and what it found (None: nothing is searched for)
    searched: String,
    found: Option<HashSet<u32>>,
    rows: Vec<Row>,
}

/// How new a note is, from 1 (now) towards 0; half of it after two months.
fn freshness(modified: i64, now: i64) -> f32 {
    let days = (now - modified).max(0) as f32 / 86_400.0;
    1.0 / (1.0 + days / 60.0)
}

/// How long ago, in words.
fn ago(modified: i64, now: i64) -> String {
    let days = (now - modified).max(0) / 86_400;
    let some = |n: i64, one: &str| if n == 1 { format!("1 {one} ago") } else { format!("{n} {one}s ago") };
    match days {
        0 => "in the last 24 hours".into(),
        1..60 => some(days, "day"),
        60..730 => some(days / 30, "month"),
        _ => some(days / 365, "year"),
    }
}

/// The text of a note without the block of settings that some begin with, and without a first heading that is its TITLE again.
fn body<'a>(text: &'a str, title: &str) -> &'a str {
    let rest = text.strip_prefix("---\n").and_then(|t| t.split_once("\n---\n")).map_or(text, |x| x.1).trim_start_matches('\n');
    let (first, more) = rest.split_once('\n').unwrap_or((rest, ""));
    match first.strip_prefix("# ") {
        Some(t) if t.trim() == title => more.trim_start_matches('\n'),
        _ => rest,
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Page {
    fn follow(&mut self, v: &Vault, now: i64) {
        if self.of != Some(v.revision) {
            self.of = Some(v.revision);
            self.tree = tree::grow(&v.notes);
            self.paths = v.notes.keys().cloned().collect();
            self.place = self.paths.iter().cloned().zip(0..).collect();
            let title = |n: &proto::Note| if n.title.trim().is_empty() { n.path.clone() } else { n.title.clone() };
            self.titles = v.notes.values().map(title).collect();
            self.modified = v.notes.values().map(|n| n.modified).collect();
            self.fresh = self.modified.iter().map(|m| freshness(*m, now)).collect();
            self.words = v.notes.values().map(|n| format!("{}\n{}\n{}", n.title, n.path, n.tags.join("\n")).to_lowercase()).collect();
            self.look(v);
        }
        if self.searched != self.search {
            self.look(v);
        }
    }

    /// The notes that have every word that is searched for.
    fn look(&mut self, v: &Vault) {
        self.searched = self.search.clone();
        let asked = self.search.to_lowercase();
        let asked: Vec<&str> = asked.split_whitespace().collect();
        let has = |w: &String| asked.iter().all(|a| w.contains(a));
        self.found = (!asked.is_empty()).then(|| (0..).zip(&self.words).filter(|(_, w)| has(w)).map(|(i, _)| i).collect());
        let mut folders: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for (i, n) in (0..).zip(v.notes.values()) {
            if self.found.as_ref().is_none_or(|f| f.contains(&i)) {
                folders.entry(&n.folder).or_default().push(i);
            }
        }
        self.rows.clear();
        for (folder, mut notes) in folders {
            notes.sort_by_key(|n| std::cmp::Reverse(self.modified[*n as usize]));
            self.rows.push(Row::Folder(folder.to_owned(), notes.len()));
            self.rows.extend(notes.into_iter().map(Row::Note));
        }
    }

    /// The first note that the list shows.
    fn first(&self) -> Option<u32> {
        self.rows.iter().find_map(|r| if let Row::Note(n) = r { Some(*n) } else { None })
    }

    /// Where the note with this TITLE was drawn last, and its path.
    #[cfg(test)]
    pub fn seen(&self, title: &str) -> Option<(String, egui::Pos2)> {
        let n = self.titles.iter().position(|t| t == title)?;
        Some((self.paths[n].clone(), self.map.drawn.get(n).copied().flatten()?))
    }

    #[cfg(test)]
    pub fn eye(&self) -> map::Eye {
        self.map.eye
    }

    #[cfg(test)]
    pub fn turn_by(&mut self, by: f32) {
        self.map.eye.turn += by;
    }

    fn ink(&self, n: u32, pal: &Palette) -> Color32 {
        self.tree.stars[n as usize].topic.map_or(pal.text, |t| map::colour(t as usize, pal))
    }
}

/// C, pushed until it can be read on the page.
fn readable(c: egui::Color32, pal: &Palette) -> egui::Color32 {
    let rgb = |c: egui::Color32| [c.r(), c.g(), c.b()];
    let [r, g, b] = yggdrasil_conf::contrast::toward(rgb(c), &[rgb(pal.bg)], yggdrasil_conf::contrast::TEXT);
    egui::Color32::from_rgb(r, g, b)
}

impl App {
    pub(crate) fn memory(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>) {
        if !self.model.offers(proto::OP_NOTES) {
            return self.review(ui, pal, acts);
        }
        self.model.want_notes();
        // (egui's own blue is hard to read on a light page)
        ui.visuals_mut().hyperlink_color = readable(pal.accent, pal);
        let now = now();
        self.notes.follow(&self.model.vault, now);
        let review = self.model.offers(proto::OP_MEMORY);
        if self.notes.tab == Tab::Review && !review {
            self.notes.tab = Tab::Map;
        }
        ui.add_space(2.0);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), Layout::left_to_right(Align::Center), |ui| {
            let waiting = match self.model.memory.len() {
                0 => "To review".to_owned(),
                n => format!("To review ({n})"),
            };
            for (tab, name) in [(Tab::Map, "Map"), (Tab::List, "List"), (Tab::Review, waiting.as_str())] {
                if (tab != Tab::Review || review) && ui.selectable_label(self.notes.tab == tab, name).clicked() {
                    self.notes.tab = tab;
                }
            }
            if self.notes.tab != Tab::Review {
                self.search_notes(ui, acts);
            }
        });
        ui.add_space(4.0);
        if self.notes.tab == Tab::Review {
            return self.review(ui, pal, acts);
        }
        if let Some(why) = self.model.vault.error.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Sarina's notes could not be read: {}", vis(&why))).color(pal.amber));
                if ui.add(framed(pal, "Try again")).clicked() {
                    self.model.vault.changed();
                }
            });
        } else if !self.model.vault.read {
            let (here, all) = (self.model.vault.notes.len(), self.model.vault.total);
            let words = if all > here { format!("Reading Sarina's notes: {here} of {all}") } else { "Reading Sarina's notes…".into() };
            ui.label(RichText::new(words).color(pal.dim));
        } else if self.model.vault.notes.is_empty() {
            ui.label("Sarina has no notes yet.");
        }
        self.used_notes(ui, pal, acts);
        if self.model.vault.open.is_some() {
            // beside the map where both have room, else in its place
            let room = ui.available_width();
            if room < 700.0 {
                return self.open_note(ui, pal, acts, now);
            }
            egui::Panel::right("open-note")
                .default_size((room * 0.4).clamp(280.0, 420.0))
                .size_range(260.0..=(room - 320.0))
                .frame(Frame::new().inner_margin(Margin { left: 12, right: 4, top: 2, bottom: 4 }))
                .show(ui, |ui| self.open_note(ui, pal, acts, now));
        }
        match self.notes.tab {
            Tab::List => self.list_notes(ui, pal, acts, now),
            _ => self.map_notes(ui, pal, acts),
        }
    }

    fn search_notes(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            let edit = egui::TextEdit::singleline(&mut self.notes.search).hint_text("Search the notes").desired_width(220.0);
            let r = ui.add(edit.margin(vec2(8.0, 5.0))).accessible_name("Search the notes");
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
                r.request_focus();
            }
            if let Some(f) = &self.notes.found {
                let n = f.len();
                ui.label(format!("{n} {}", if n == 1 { "note" } else { "notes" }));
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && self.notes.found.is_some() {
                if let Some(n) = self.notes.first() {
                    self.go_to(ui, n, acts);
                }
            }
        });
    }

    /// Opens the note N, and has it in the middle of the map.
    fn go_to(&mut self, ui: &egui::Ui, n: u32, acts: &mut Vec<Act>) {
        self.notes.map.go(ui.ctx(), self.notes.tree.stars[n as usize].at, theme::reduce_motion());
        acts.push(Act::OpenNote(self.notes.paths[n as usize].clone()));
    }

    /// The notes of Sarina's last answer that are still there.
    fn used_here(&self) -> Vec<u32> {
        self.model.used.iter().filter_map(|p| self.notes.place.get(p).copied()).collect()
    }

    fn used_notes(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>) {
        let used = self.used_here();
        if used.is_empty() {
            return;
        }
        let mut to = None;
        ui.horizontal_wrapped(|ui| {
            let what = if self.model.run.is_some() { "Sarina is looking at:" } else { "Looked at for the last answer:" };
            ui.label(RichText::new(what).size(12.5).color(pal.dim));
            for n in used.iter().take(6) {
                let title: String = vis(&self.notes.titles[*n as usize]).chars().take(40).collect();
                let ink = ui.visuals().hyperlink_color;
                if ui.link(RichText::new(title).size(12.5).color(ink)).clicked() {
                    to = Some(*n);
                }
            }
            if used.len() > 6 {
                ui.label(RichText::new(format!("and {} more", used.len() - 6)).size(12.5).color(pal.dim));
            }
        });
        if let Some(n) = to {
            self.go_to(ui, n, acts);
        }
    }

    fn opened(&self) -> Option<u32> {
        self.notes.place.get(&self.model.vault.open.as_ref()?.path).copied()
    }

    fn map_notes(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>) {
        let still = theme::reduce_motion();
        egui::Panel::bottom("map-buttons").show_separator_line(false).frame(Frame::new().inner_margin(Margin::symmetric(0, 4))).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    for (words, name, f) in [("+", "Larger", 1.4), ("−", "Smaller", 1.0 / 1.4)] {
                        if ui.add(framed(pal, words).min_size(vec2(30.0, 28.0))).on_hover_text(name).accessible_name(name).clicked() {
                            self.notes.map.step(f);
                        }
                    }
                    if ui.add(framed(pal, "Whole tree").min_size(vec2(0.0, 28.0))).clicked() {
                        self.notes.map.whole(ui.ctx(), still);
                    }
                    ui.label(RichText::new("Drag to turn, scroll or pinch to zoom, hold Shift to move").size(11.5).color(pal.dim));
                });
            },
        );
        let used: HashSet<u32> = self.used_here().into_iter().collect();
        let open = self.opened();
        let page = &mut self.notes;
        let says = format!("Map of {} notes in {} folders. The list shows the same.", page.paths.len(), page.tree.topics.len());
        let shown = Shown { tree: &page.tree, titles: &page.titles, fresh: &page.fresh, found: page.found.as_ref(), used: &used, open };
        if let Some(n) = page.map.show(ui, pal, &shown, &says, still) {
            acts.push(Act::OpenNote(page.paths[n as usize].clone()));
        }
    }

    fn list_notes(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>, now: i64) {
        let (used, open) = (self.used_here(), self.opened());
        let page = &self.notes;
        if page.rows.is_empty() && page.found.is_some() {
            ui.label(RichText::new("No note matches.").color(pal.dim));
        }
        let mut to = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 28.0, page.rows.len(), |ui, rows| {
            for row in &page.rows[rows] {
                let sense = if matches!(row, Row::Note(_)) { Sense::click() } else { Sense::hover() };
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 12.0, 28.0), sense);
                let left = rect.left_center();
                match row {
                    Row::Folder(name, n) => {
                        let name = if name.is_empty() { "Not in a folder".to_owned() } else { vis(name) };
                        let words = format!("{name} ({n})");
                        ui.painter().text(left + vec2(4.0, 3.0), Align2::LEFT_CENTER, &words, FontId::proportional(12.0), pal.dim);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &words));
                    }
                    Row::Note(n) => {
                        let shown = open == Some(*n);
                        let back = if shown { Some(pal.select) } else { resp.hovered().then_some(pal.hover) };
                        if let Some(c) = back {
                            ui.painter().rect_filled(rect, CornerRadius::same(8), c);
                        }
                        if resp.has_focus() {
                            ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
                        }
                        ui.painter().circle_filled(left + vec2(16.0, 0.0), 4.0, page.ink(*n, pal));
                        let when = ago(page.modified[*n as usize], now);
                        let looked = if used.contains(n) { "looked at for the last answer, " } else { "" };
                        let end = ui.painter().text(
                            rect.right_center() - vec2(8.0, 0.0),
                            Align2::RIGHT_CENTER,
                            format!("{looked}{when}"),
                            FontId::proportional(11.5),
                            pal.dim,
                        );
                        let (title, font) = (vis(&page.titles[*n as usize]), FontId::proportional(13.5));
                        let words = fit(ui, &title, &font, end.left() - left.x - 40.0);
                        ui.painter().text(left + vec2(30.0, 0.0), Align2::LEFT_CENTER, words, font, pal.text);
                        resp.widget_info(|| {
                            egui::WidgetInfo::selected(egui::Role::Button, true, shown, format!("{title}, {looked}changed {when}"))
                        });
                        if resp.clicked() {
                            to = Some(*n);
                        }
                    }
                }
            }
        });
        if let Some(n) = to {
            self.go_to(ui, n, acts);
        }
    }

    fn open_note(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>, now: i64) {
        let Some(open) = &self.model.vault.open else { return };
        let n = self.notes.place.get(&open.path).copied();
        let title = n.map_or(&open.path, |n| &self.notes.titles[n as usize]);
        let mut close = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close |= ui.add(framed(pal, "Close")).accessible_name("Close the note").clicked();
                if self.notes.tab == Tab::List && n.is_some() && ui.add(framed(pal, "Show on the map")).clicked() {
                    self.notes.tab = Tab::Map;
                }
            });
        });
        ui.label(RichText::new(vis(title)).size(17.0).strong());
        let folder = open.path.rsplit_once('/').map_or("Not in a folder".to_owned(), |x| format!("In {}", vis(x.0)));
        let when = n.map(|n| format!(", changed {}", ago(self.notes.modified[n as usize], now))).unwrap_or_default();
        ui.label(RichText::new(format!("{folder}{when}")).size(12.0).color(pal.dim));
        ui.add_space(6.0);
        let mut to = None;
        egui::ScrollArea::vertical().id_salt(("note", &open.path)).auto_shrink([false, false]).show(ui, |ui| match &open.text {
            None => {
                ui.label(RichText::new("Reading…").color(pal.dim));
            }
            Some(Err(why)) => {
                ui.label(RichText::new(format!("The note could not be read: {}", vis(why))).color(pal.amber));
            }
            Some(Ok(t)) => to = self.note_text(ui, pal, t),
        });
        if let Some(path) = to {
            match self.notes.place.get(&path) {
                Some(n) => self.go_to(ui, *n, acts),
                None => acts.push(Act::OpenNote(path)),
            }
        }
        if close {
            self.model.vault.open = None;
        }
    }

    /// The text of a note and what it is linked with; the link that was clicked.
    fn note_text(&self, ui: &mut egui::Ui, pal: &Palette, t: &NoteText) -> Option<String> {
        if !t.note.tags.is_empty() {
            ui.label(RichText::new(format!("Tags: {}", vis(&t.note.tags.join(", ")))).size(12.0).color(pal.dim));
        }
        if t.redacted {
            ui.label(RichText::new("Something secret was taken out of this text.").size(12.0).color(pal.amber));
        }
        ui.label(vis(body(&t.text, &t.note.title)));
        let mut to = None;
        for (what, paths) in [("Links to", &t.note.links), ("Linked from", &t.linked_from)] {
            if paths.is_empty() {
                continue;
            }
            ui.add_space(10.0);
            ui.label(RichText::new(what).size(12.0).color(pal.dim));
            for p in paths {
                let title = self.notes.place.get(p).map_or(p, |n| &self.notes.titles[*n as usize]);
                if ui.link(vis(title)).clicked() {
                    to = Some(p.clone());
                }
            }
        }
        to
    }
}
