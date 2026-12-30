//! Tags in the window: the dots at a file, right-click > Tags, the small window a tag is made or changed in, and the Tags in the left
//! pane, which find every file with one. What a tag is and how it stays with its file: tagged.rs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, Rect, RichText, Sense, Stroke};
use minos_core::fileops::reason;
use minos_core::listing::Entry;
use minos_core::tagged::{self, Query, Reader};
use yggdrasil_tags::{Colour, Registry};

use crate::theme::Palette;
use crate::{let_go_on, menu, rgb, Action, App, DragPaths};

const DOT: f32 = 4.5;
/// Of more tags than this only the first are drawn; all are named when the pointer is on them.
const DOTS: usize = 3;
const STEP: f32 = 6.5;

/// One tag's dot: filled, or for a tag without a color a ring.
pub(crate) fn dot(p: &egui::Painter, at: egui::Pos2, r: f32, color: Option<Colour>, pal: &Palette) {
    match color {
        Some(c) => p.circle_filled(at, r, rgb(c.rgb())),
        None => p.circle(at, r - 0.75, pal.bg, Stroke::new(1.5, pal.dim)),
    };
}

pub(crate) fn dots_width(tags: &[String]) -> f32 {
    match tags.len().min(DOTS) {
        0 => 0.0,
        n => 2.0 * DOT + 2.0 + (n - 1) as f32 * STEP,
    }
}

/// The dots of a file's tags, side by side up to `right`, each with a rim so that two of one color stay two.
pub(crate) fn dots(p: &egui::Painter, right: egui::Pos2, tags: &[String], known: &Registry, pal: &Palette) {
    for (i, tag) in tags.iter().take(DOTS).enumerate().rev() {
        let at = right - vec2(dots_width(tags) - DOT - 1.0 - i as f32 * STEP, 0.0);
        p.circle_filled(at, DOT + 1.0, pal.bg);
        dot(p, at, DOT, known.colour(tag), pal);
    }
}

/// Right-click > Tags for `files`, which are all that is chosen. A tick is at what all of them have.
pub(crate) fn submenu(ui: &mut menu::Menu, files: &[&Entry], known: &Registry, actions: &mut Vec<Action>) {
    ui.sub("Tags", |ui| {
        let paths = || files.iter().map(|e| e.path.clone()).collect::<Vec<_>>();
        let shared = tagged::shared(files.iter().map(|e| e.tags.as_slice()));
        for tag in known.with(shared.iter().map(|(t, _)| t.as_str())) {
            let on = shared.iter().any(|(t, all)| *all && t.to_lowercase() == tag.name.to_lowercase());
            if ui.tag(&tag.name, tag.colour, on) {
                actions.push(Action::Tag(paths(), tag.name.clone(), !on));
            }
        }
        ui.line();
        if ui.entry("New tag...") {
            actions.push(Action::NewTag(paths()));
        }
    });
}

/// The small window a tag is made or changed in, or the question before one goes.
pub(crate) enum TagAsk {
    Edit {
        /// The tag that is changed; None for a new one, which `files` get.
        of: Option<String>,
        files: Vec<PathBuf>,
        name: String,
        color: Option<Colour>,
        fresh: bool,
    },
    Delete(String),
}

enum Answer {
    Cancel,
    Yes,
}

impl TagAsk {
    fn show(&mut self, ctx: &egui::Context, pal: &Palette, known: &Registry) -> Option<Answer> {
        let mut answer = ctx.input(|i| i.key_pressed(egui::Key::Escape)).then_some(Answer::Cancel);
        let title = match self {
            TagAsk::Edit { of: None, .. } => "New tag".into(),
            TagAsk::Edit { of: Some(tag), .. } => format!("Tag: {tag}"),
            TagAsk::Delete(tag) => format!("Delete the tag \"{tag}\"?"),
        };
        egui::Window::new(title)
            .id(egui::Id::unique("minos-tag"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                ui.set_width(330.0);
                let (yes, ready) = match self {
                    TagAsk::Delete(_) => {
                        ui.label("It is taken off the files in your home folder that have it. The files stay.");
                        ("Delete", true)
                    }
                    TagAsk::Edit { of, files, name, color, fresh } => {
                        let label = ui.label("Name");
                        let field = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY)).labelled_by(label.id);
                        if std::mem::take(fresh) {
                            field.request_focus();
                        }
                        ui.add_space(8.0);
                        ui.label("Color");
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for c in std::iter::once(None).chain(Colour::ALL.map(Some)) {
                                if swatch(ui, pal, c, *color == c) {
                                    *color = c;
                                }
                            }
                        });
                        let clean = yggdrasil_tags::clean(name);
                        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
                        let there =
                            clean.as_deref().and_then(|n| known.find(n)).filter(|t| !of.as_deref().is_some_and(|of| same(of, &t.name)));
                        let said = match (there, &of) {
                            (Some(_), Some(_)) => "There is such a tag: the two become one",
                            // the names on a file are kept with one between them
                            _ if name.contains(',') => "The comma is left out",
                            _ => "",
                        };
                        ui.add_space(4.0);
                        ui.label(RichText::new(said).color(pal.dim));
                        (if of.is_none() && !files.is_empty() { "Add" } else { "Save" }, clean.is_some())
                    }
                };
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        answer = Some(Answer::Cancel);
                    }
                    // in the name Enter is for the button, as it is where nothing has the keyboard
                    let typing = ctx.memory(|m| m.focused()).is_none() || ctx.text_edit_focused();
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter)) && typing;
                    if ui.add_enabled(ready, egui::Button::new(yes)).clicked() || (enter && ready) {
                        answer = Some(Answer::Yes);
                    }
                    // Enter took the keyboard out of the name
                    if let (true, false, TagAsk::Edit { fresh, .. }) = (enter, ready, &mut *self) {
                        *fresh = true;
                    }
                });
            });
        answer
    }
}

/// One color to choose; true when it is.
fn swatch(ui: &mut egui::Ui, pal: &Palette, color: Option<Colour>, chosen: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let name = color.map_or("No color", Colour::default_name);
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, name));
    if r.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
    }
    dot(ui.painter(), rect.center(), 9.0, color, pal);
    if chosen {
        ui.painter().circle_stroke(rect.center(), 12.5, Stroke::new(2.0, pal.text));
    }
    r.on_hover_text(name).clicked()
}

/// `name` as it is known, or as it stands there.
fn spelled(known: &Registry, name: &str) -> String {
    known.find(name).map_or_else(|| name.to_string(), |t| t.name.clone())
}

impl App {
    /// Reads the known tags again: Saga or another window may have changed them.
    pub(crate) fn read_tags(&mut self) {
        self.st.known_tags = tagged::store().map(|s| s.registry()).unwrap_or_default();
    }

    /// Tags that were seen on files are in the left pane from then on.
    pub(crate) fn seen_tags(&mut self, seen: BTreeSet<String>) {
        for name in seen {
            if !self.st.used_tags.iter().any(|u| u.to_lowercase() == name.to_lowercase()) {
                self.st.used_tags.push(spelled(&self.st.known_tags, &name));
                self.dirty = true;
            }
        }
    }

    /// One that no file has any more leaves the left pane: its search has just looked everywhere for it.
    pub(crate) fn drop_unused_tag(&mut self) {
        let Some(home) = dirs::home_dir() else { return };
        let t = self.panes[self.focus].cur();
        let done = t.search.as_ref().is_some_and(|s| s.finished()) && t.results.as_ref().is_some_and(|r| r.is_empty());
        if done && t.search_root == home {
            let query = t.query.clone();
            let before = self.st.used_tags.len();
            self.st.used_tags.retain(|u| Query::of_tag(u) != query);
            self.dirty |= self.st.used_tags.len() != before;
        }
    }

    /// Puts the tag `name` on `files`, or takes it off.
    pub(crate) fn tag(&mut self, ctx: &egui::Context, files: Vec<PathBuf>, name: String, on: bool) {
        let job = move || {
            let Some(store) = tagged::store() else { return (BTreeMap::new(), vec![]) };
            let (mut now, mut failed) = (BTreeMap::new(), vec![]);
            for f in files {
                match if on { store.add(&f, &name) } else { store.remove(&f, &name) } {
                    Ok(_) => {
                        now.insert(f.clone(), Reader::default().tags(&f));
                    }
                    Err(e) => failed.push(format!("{}: {}", f.file_name().unwrap_or_default().to_string_lossy(), reason(&e))),
                }
            }
            (now, failed)
        };
        self.ask_drive(ctx, "", job, |app, (now, failed)| {
            app.read_tags();
            app.show_tags(&now);
            if let Some(first) = failed.first() {
                app.status = match failed.len() {
                    1 => format!("The tags stay as they were: {first}"),
                    n => format!("The tags of {n} items stay as they were: {first}"),
                };
            }
        });
    }

    /// `now` are the tags that these files have now.
    fn show_tags(&mut self, now: &BTreeMap<PathBuf, Vec<String>>) {
        for t in self.panes.iter_mut().flat_map(|p| &mut p.tabs) {
            for e in t.entries.iter_mut().chain(t.results.iter_mut().flatten()) {
                if let Some(tags) = now.get(&e.path) {
                    e.tags = tags.clone();
                }
            }
        }
        self.seen_tags(now.values().flatten().cloned().collect());
    }

    /// Every file in the home folder with this tag, in the pane that has the keyboard.
    pub(crate) fn show_tag(&mut self, ctx: &egui::Context, name: &str) {
        let Some(home) = dirs::home_dir() else { return };
        let (hidden, pane) = (self.st.show_hidden, &mut self.panes[self.focus]);
        let sort = pane.sort;
        let t = pane.cur();
        t.navigate(home.clone(), sort, hidden);
        t.query = Query::of_tag(name);
        t.recursive = true;
        t.walk_from(ctx, hidden, home);
    }

    pub(crate) fn ask_new_tag(&mut self, files: Vec<PathBuf>) {
        self.tag_ask = Some(TagAsk::Edit { of: None, files, name: String::new(), color: None, fresh: true });
    }

    pub(crate) fn ask_change_tag(&mut self, name: String) {
        let color = self.st.known_tags.colour(&name);
        self.tag_ask = Some(TagAsk::Edit { of: Some(name.clone()), files: vec![], name, color, fresh: true });
    }

    pub(crate) fn tag_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(ask) = &mut self.tag_ask else { return };
        let Some(answer) = ask.show(ctx, pal, &self.st.known_tags) else { return };
        let Some(ask) = self.tag_ask.take().filter(|_| matches!(answer, Answer::Yes)) else { return };
        match ask {
            TagAsk::Edit { of: None, files, name, color, .. } => {
                let made = tagged::store().map(|s| s.create(&name, color));
                match made {
                    Some(Ok(name)) => {
                        self.read_tags();
                        self.tag(ctx, files, name, true);
                    }
                    Some(Err(e)) => self.status = format!("The tag was not made: {}", reason(&e)),
                    None => {}
                }
            }
            TagAsk::Edit { of: Some(old), name, color, .. } => self.change_tag(ctx, old, Some((name, color))),
            TagAsk::Delete(old) => self.change_tag(ctx, old, None),
        }
    }

    /// The tag `old` gets another name and color, or goes: on every file in the home folder that has it.
    fn change_tag(&mut self, ctx: &egui::Context, old: String, new: Option<(String, Option<Colour>)>) {
        let what = if new.is_some() { "Changing the tag" } else { "Deleting the tag" };
        let was = old.clone();
        let job = move || {
            let store = tagged::store().ok_or("there is no home folder")?;
            let files = |name: &str| dirs::home_dir().map(|h| tagged::with_tag(&h, name, &AtomicBool::new(false))).unwrap_or_default();
            let done = match new {
                None => store.delete(&old, &files(&old)).map(|()| None),
                Some((name, color)) => {
                    let named = if name.trim() == old { Ok(old) } else { store.rename(&old, &name, &files(&old)) };
                    named.and_then(|n| store.set_colour(&n, color).map(|()| Some(n)))
                }
            };
            done.map_err(|e| reason(&e))
        };
        self.ask_drive(ctx, what, job, move |app, done: Result<Option<String>, String>| {
            app.read_tags();
            app.status = match &done {
                Ok(Some(name)) if *name == was => format!("The tag \"{name}\" was changed"),
                Ok(Some(name)) => format!("The tag \"{was}\" is called \"{name}\" now"),
                Ok(None) => format!("The tag \"{was}\" was deleted"),
                Err(e) => format!("The tag \"{was}\" was not changed on every file: {e}"),
            };
            if let Ok(name) = done {
                if let Some(at) = app.st.used_tags.iter().position(|u| u.to_lowercase() == was.to_lowercase()) {
                    app.st.used_tags.remove(at);
                    if let Some(name) = name.filter(|n| !app.st.used_tags.contains(n)) {
                        app.st.used_tags.insert(at, name);
                    }
                }
            }
            app.dirty = true;
            app.reload_all();
        });
    }

    /// The tags of Minos before it shared them (2026-12-30): they were in its own state, and go onto the files once. What is on a
    /// drive that is not there now stays in the state for another time.
    pub(crate) fn bring_old_tags(&mut self, ctx: &egui::Context) {
        if self.st.old_tags.is_empty() || self.st_path.is_none() {
            return;
        }
        let old = self.st.old_tags.clone();
        let job = move || {
            let Some(store) = tagged::store() else { return (old, BTreeSet::new()) };
            let (mut left, mut seen) = (BTreeMap::new(), BTreeSet::new());
            for (file, tags) in old {
                if tags.iter().all(|t| store.add(&file, t).is_ok()) {
                    seen.extend(tags);
                } else {
                    left.insert(file, tags);
                }
            }
            (left, seen)
        };
        self.ask_drive(ctx, "", job, |app, (left, seen)| {
            app.st.old_tags = left;
            app.dirty = true;
            if !seen.is_empty() {
                app.seen_tags(seen);
                app.reload_all();
            }
        });
    }

    /// The Tags in the left pane: those that files were seen to have.
    pub(crate) fn side_tags(&self, ui: &mut egui::Ui, pal: &Palette, actions: &mut Vec<Action>) {
        let known = &self.st.known_tags;
        let used = |name: &str| self.st.used_tags.iter().any(|u| u.to_lowercase() == name.to_lowercase());
        let tags = known.with(self.st.used_tags.iter().map(String::as_str)).into_iter().filter(|t| used(&t.name));
        let shown = {
            let p = &self.panes[self.focus];
            let t = &p.tabs[p.active];
            t.results.is_some().then(|| t.query.clone())
        };
        let mut head = false;
        for tag in tags {
            if !std::mem::replace(&mut head, true) {
                crate::section_heading(ui, pal, "Tags");
            }
            let selected = shown.as_ref() == Some(&Query::of_tag(&tag.name));
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, format!("Tag {}", tag.name)));
            let over = r.dnd_hover_payload::<DragPaths>().is_some();
            if selected {
                ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
            } else if r.hovered() || over {
                ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
            }
            dot(ui.painter(), pos2(rect.left() + 17.0, rect.center().y), 5.5, tag.colour, pal);
            ui.painter().with_clip_rect(rect.shrink2(vec2(4.0, 0.0)).intersect(ui.clip_rect())).text(
                pos2(rect.left() + 34.0, rect.center().y),
                Align2::LEFT_CENTER,
                &tag.name,
                FontId::proportional(13.5),
                pal.text,
            );
            if r.clicked() {
                actions.push(Action::ShowTag(tag.name.clone()));
            }
            // files let go on it get it
            if let Some(files) = let_go_on::<DragPaths>(&r) {
                actions.push(Action::Tag(files.0.clone(), tag.name.clone(), true));
            }
            r.context_menu(|ui| {
                if ui.button("Change name or color...").clicked() {
                    actions.push(Action::ChangeTag(tag.name.clone()));
                    ui.close();
                }
                if ui.button("Delete the tag...").clicked() {
                    actions.push(Action::DeleteTag(tag.name.clone()));
                    ui.close();
                }
            });
        }
    }
}

/// The dots after a name in the list, and the names of the tags when the pointer is on them.
pub(crate) fn dots_cell(ui: &mut egui::Ui, e: &Entry, known: &Registry, pal: &Palette) {
    let (rect, r) = ui.allocate_exact_size(vec2(dots_width(&e.tags), 18.0), Sense::hover());
    dots(ui.painter(), pos2(rect.right(), rect.center().y), &e.tags, known, pal);
    r.on_hover_text(e.tags.join(", "));
}

/// At a thumbnail: in its lower right corner.
pub(crate) fn dots_corner(p: &egui::Painter, picture: Rect, e: &Entry, known: &Registry, pal: &Palette) {
    dots(p, picture.right_bottom() - vec2(3.0, DOT + 4.0), &e.tags, known, pal);
}

/// Whether files here can have tags at all: not a drive, nor what is in an archive or a trash.
pub(crate) fn takes_tags(e: &Entry, in_bin: bool) -> bool {
    e.usage.is_none() && !in_bin && !minos_core::archive::inside(&e.path) && !minos_core::places::is_virtual(Path::new(&e.path))
}
