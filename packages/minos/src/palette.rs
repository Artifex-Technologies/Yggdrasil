//! Ctrl+Shift+P lists everything Minos can do here, and Ctrl+K the folders to go to: those one was in, the favorites and the others in
//! the home folder. What is typed finds one (finding.rs), the arrows choose, Enter takes it. The actions on files are the entries of
//! the right-click menu themselves (menu.rs), so the two cannot differ.

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, Key, Modifiers, Rect, RichText, Sense};
use minos_core::finding::{self, Walk};
use minos_core::grouping::GroupBy;
use minos_core::listing::{Sort, SortKey};
use minos_core::state::ViewMode;
use minos_core::undo::Side;
use minos_core::{archive, columns, commandbar, fileops, places, visited};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use yggdrasil_ui::theme::Palette;

use crate::commandbar::{Command, Facts};
use crate::icons::{self, Icon};
use crate::menu::Menu;
use crate::{file_entries, Action, App, Ctx};

const ROW: f32 = 32.0;
/// So many lines are seen at once, and so many of what fits are kept.
const SEEN: usize = 10;
const KEPT: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum What {
    Actions,
    Folders,
}

struct Row {
    /// What it is called, and the same in small letters.
    name: String,
    low: String,
    /// An action's keys, or where a folder is.
    beside: String,
    place: String,
    enabled: bool,
    tip: String,
    /// Where it leads.
    to: Option<PathBuf>,
}

pub(crate) struct Finder {
    what: What,
    typed: String,
    rows: Vec<Row>,
    /// Those that fit, the best first, and which one is marked.
    fits: Vec<usize>,
    at: usize,
    /// The first line that is seen.
    top: f32,
    fresh: bool,
    walk: Option<Walk>,
    /// The open folder is on the list only when its name is typed.
    here: Option<PathBuf>,
}

/// The keys of an action that has some.
pub(crate) fn keys(action: &str) -> &'static str {
    match action {
        "Look at it large" => "Space",
        "Cut" => "Ctrl+X",
        "Copy" => "Ctrl+C",
        "Paste" => "Ctrl+V",
        "Rename" | "Rename..." => "F2",
        "Move to trash" | "Delete" => "Delete",
        "Put in the drawer" => "Ctrl+D",
        "Properties" => "Alt+Enter",
        "New folder" => "Ctrl+Shift+N",
        "Select all" => "Ctrl+A",
        "Search" => "Ctrl+F",
        "Go to folder..." => "Ctrl+K",
        "Type an address" => "Ctrl+L",
        "Back" => "Alt+Left",
        "Forward" => "Alt+Right",
        "Up to the folder above" => "Alt+Up",
        "Refresh" => "F5",
        "New tab" => "Ctrl+T",
        "Close tab" => "Ctrl+W",
        "Reopen the closed tab" => "Ctrl+Shift+T",
        "Next tab" => "Ctrl+Tab",
        "Previous tab" => "Ctrl+Shift+Tab",
        "Go to the other pane" => "Tab",
        "Show the preview pane" | "Hide the preview pane" => "F3",
        "Full screen" => "F11",
        "Close the window" => "Ctrl+Shift+W",
        a if a.starts_with("Undo: ") => "Ctrl+Z",
        a if a.starts_with("Redo: ") => "Ctrl+Shift+Z",
        _ => "",
    }
}

fn shown_place(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| folder.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.display().to_string(),
    }
}

fn folder(path: PathBuf, home: Option<&Path>) -> Row {
    let name = places::label_for(&path);
    let place = path.parent().map(|p| shown_place(p, home)).unwrap_or_default();
    // (one of the usual folders is found by its own name on the drive, too)
    let own = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (low, place_low) = (name.to_lowercase(), place.to_lowercase());
    let place_low = if own == low { place_low } else { format!("{place_low}/{own}") };
    Row { low, place: place_low, name, beside: place, enabled: true, tip: String::new(), to: Some(path) }
}

impl Finder {
    /// Puts the rows that fit in order; the marked one stays marked while only others came.
    fn sort(&mut self, typed: bool) {
        let marked = self.fits.get(self.at).copied().filter(|_| !typed && self.at > 0);
        let words = finding::words(&self.typed);
        let fit = |(i, r): (usize, &Row)| {
            // with nothing typed they stand as they are listed
            let how =
                if words.is_empty() { (r.to.is_none() || r.to != self.here).then_some(0) } else { finding::fit(&words, &r.low, &r.place) }?;
            Some((!r.enabled, std::cmp::Reverse(how), i))
        };
        let mut all: Vec<_> = self.rows.iter().enumerate().filter_map(fit).collect();
        if words.is_empty() {
            all.sort_by_key(|(_, _, i)| *i);
        } else {
            all.sort();
        }
        all.truncate(KEPT);
        self.fits = all.into_iter().map(|(_, _, i)| i).collect();
        self.at = marked.and_then(|m| self.fits.iter().position(|i| *i == m)).unwrap_or(0);
        if typed {
            self.top = 0.0;
        }
    }

    /// An address that was typed instead of a name.
    fn address(&self) -> Option<PathBuf> {
        let typed = self.typed.trim();
        if self.what != What::Folders || !typed.starts_with(['/', '~', '$']) {
            return None;
        }
        let to = PathBuf::from(minos_core::expand_address(typed, |k| std::env::var(k).ok()));
        (to.is_absolute() && places::folder(&to)).then_some(to)
    }
}

impl App {
    /// Whether nothing else asks for the keyboard.
    pub(crate) fn finder_may_open(&self, ctx: &egui::Context) -> bool {
        let asked = self.look.is_some()
            || self.renames.is_some()
            || self.rename.is_some()
            || self.tag_ask.is_some()
            || self.trash_ask.is_some()
            || self.disk_ask.is_some()
            || self.used_by.is_some()
            || self.unlock_ask.is_some()
            || self.format_form.is_some()
            || self.props.is_some()
            || self.settings_win.is_some();
        !asked && !egui::Popup::is_any_open(ctx)
    }

    pub(crate) fn open_finder(&mut self, ctx: &egui::Context, what: What) {
        let mut f = Finder { what, typed: String::new(), rows: vec![], fits: vec![], at: 0, top: 0.0, fresh: true, walk: None, here: None };
        if what == What::Folders {
            let home = dirs::home_dir();
            let here = Some(self.panes[self.focus].cur().dir()).filter(|d| !places::is_virtual(d) && archive::split(d).is_none());
            let been = self.st_path.as_deref().map(visited::load).unwrap_or_default();
            let mut there = HashSet::new();
            let own = self.st.favorites.iter().cloned().chain(home.clone());
            // (a drive that may take long to answer is not asked)
            f.rows = been
                .into_iter()
                .chain(own)
                .chain(here.clone())
                .filter(|p| there.insert(p.clone()) && places::folder(p))
                .map(|p| folder(p, home.as_deref()))
                .collect();
            f.here = here;
            let c = ctx.clone();
            f.walk = home.map(|h| Walk::start(h, self.st.show_hidden, move || c.request_repaint()));
        }
        f.sort(true);
        self.finder = Some(f);
    }

    pub(crate) fn show_finder(&mut self, ui: &mut egui::Ui, pal: &Palette, clip_has: bool, actions: &mut Vec<Action>) {
        let Some(mut f) = self.finder.take() else { return };
        let ctx = ui.ctx().clone();
        if f.what == What::Actions && f.rows.is_empty() {
            let mut listed = vec![];
            self.every_action(&mut Menu::list(ui, &mut listed), clip_has, &mut vec![]);
            let mut there = HashSet::new();
            f.rows = listed
                .into_iter()
                .filter(|(name, ..)| there.insert(name.clone()))
                .map(|(name, enabled, note)| {
                    let beside = if note.is_empty() { keys(&name).into() } else { note };
                    let (low, tip) = (name.to_lowercase(), if enabled { "" } else { "Not for what is chosen now" });
                    Row { low, name, beside, place: String::new(), enabled, tip: tip.into(), to: None }
                })
                .collect();
            f.sort(true);
        }
        if let Some(some) = f.walk.as_ref().map(|w| w.rx.try_iter().flatten().collect::<Vec<_>>()).filter(|s| !s.is_empty()) {
            let home = dirs::home_dir();
            let there: HashSet<PathBuf> = f.rows.iter().filter_map(|r| r.to.clone()).collect();
            f.rows.extend(some.into_iter().filter(|p| !there.contains(p)).map(|p| folder(p, home.as_deref())));
            f.sort(false);
        }

        let (esc, enter, tab, by) = ctx.input_mut(|i| {
            let esc = i.consume_key(Modifiers::NONE, Key::Escape);
            let tab = i.consume_key(Modifiers::COMMAND, Key::Enter);
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            let mut times = |key| i.count_and_consume_key(Modifiers::NONE, key) as isize;
            let by = times(Key::ArrowDown) - times(Key::ArrowUp) + SEEN as isize * (times(Key::PageDown) - times(Key::PageUp));
            (esc, enter, tab, by)
        });
        if by != 0 && !f.fits.is_empty() {
            f.at = f.at.saturating_add_signed(by).min(f.fits.len() - 1);
            let y = f.at as f32 * ROW;
            f.top = f.top.min(y).max(y + ROW - SEEN as f32 * ROW);
        }

        let mut taken = None;
        let title = if f.what == What::Actions { "Find an action" } else { "Go to folder" };
        let id = egui::Id::unique("minos-finder");
        let wide = (ctx.content_rect().width() - 40.0).clamp(200.0, 600.0);
        let area = egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 72.0)).accessible_name(title);
        let modal = egui::Modal::new(id).area(area).frame(egui::Frame::popup(ui.style()).inner_margin(12)).show(&ctx, |ui| {
            yggdrasil_ui::theme::edges(ui);
            ui.set_width(wide);
            let field = egui::TextEdit::singleline(&mut f.typed)
                .hint_text(RichText::new(title).size(16.0))
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(10, 7))
                .font(FontId::proportional(16.0));
            let field = ui.add(field);
            ui.ctx().accesskit_node_builder(field.id, |n| n.set_label(title));
            if std::mem::take(&mut f.fresh) || !field.has_focus() {
                field.request_focus();
            }
            if field.changed() {
                f.sort(true);
            }
            ui.add_space(6.0);
            let address = f.address();
            if let Some(to) = &address {
                ui.label(RichText::new(format!("Enter opens {}", to.display())).color(pal.dim));
            } else if f.fits.is_empty() {
                let none = if f.what == What::Actions { "Nothing is called that" } else { "No folder is called that" };
                ui.label(RichText::new(none).color(pal.dim));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let n = if address.is_some() { 0 } else { f.fits.len() };
            let list = egui::ScrollArea::vertical().max_height(SEEN as f32 * ROW).vertical_scroll_offset(f.top);
            let out = list.show_rows(ui, ROW, n, |ui, lines| {
                for line in lines {
                    let r = &f.rows[f.fits[line]];
                    let marked = line == f.at;
                    let resp = draw(ui, pal, r, marked, line);
                    if marked && !field.changed() {
                        yggdrasil_ui::focus::stands_for(&field, &resp);
                    }
                    if resp.clicked() && r.enabled {
                        taken = Some((line, ui.input(|i| i.modifiers.command)));
                    }
                }
            });
            f.top = out.state.clamped_offset().y;
            if n > 0 && f.what == What::Folders {
                ui.add_space(6.0);
                ui.label(RichText::new("Ctrl+Enter opens it in a new tab").size(12.0).color(pal.dim));
            }
            address
        });
        let mut go = |to: PathBuf, tab: bool| {
            actions.push(if tab && self.picker.is_none() { Action::OpenTab(self.focus, to) } else { Action::Go(self.focus, to) });
        };
        if esc || modal.backdrop_response.clicked() {
            return;
        }
        if let (true, Some(to)) = (enter || tab, modal.inner) {
            return go(to, tab);
        }
        if enter || tab {
            taken = Some((f.at, tab));
        }
        let row = taken.and_then(|(line, tab)| f.fits.get(line).map(|i| (&f.rows[*i], tab)));
        match row {
            Some((Row { to: Some(to), .. }, tab)) => go(to.clone(), tab),
            Some((r, _)) if r.enabled => self.every_action(&mut Menu::take(ui, &r.name), clip_has, actions),
            _ => self.finder = Some(f),
        }
    }

    /// Everything that can be done here, in the order it is listed in.
    pub(crate) fn every_action(&self, m: &mut Menu, clip_has: bool, actions: &mut Vec<Action>) {
        let f = self.focus;
        let pane = &self.panes[f];
        let t = &pane.tabs[pane.active];
        let (dir, st) = (t.dir(), &self.st);
        let files = |here: &Path| !places::is_virtual(here) && archive::split(here).is_none();
        let facts = Facts {
            selected: t.selected.len(),
            clipboard: clip_has,
            virtual_folder: places::is_virtual(&dir),
            in_archive: archive::split(&dir).is_some(),
            in_trash: fileops::is_trash_folder(&dir),
            inside_trash: fileops::in_trash_tree(&dir),
        };
        let mut does = |m: &mut Menu, on: bool, name: &str, what: Action| {
            if m.entry_if(on, name, "") {
                actions.push(what);
            }
        };
        let chosen = |at: &Option<PathBuf>| t.shown().iter().find(|e| Some(&e.path) == at.as_ref() && t.selected.contains(&e.path));
        if let Some(e) = chosen(&t.cursor).or_else(|| t.shown().iter().find(|e| t.selected.contains(&e.path))) {
            let cx = Ctx { st, links: &self.links, reports: &self.reports, drives: &self.cloud_drives, clip_has, pi: f };
            let mut of_files = vec![];
            file_entries(m, e, &t.selected.iter().cloned().collect::<Vec<_>>(), t.shown(), &t.selected, &cx, &mut of_files);
            // (one's own action may be called as one of those below)
            if !of_files.is_empty() {
                return actions.append(&mut of_files);
            }
        } else if files(&dir) {
            for name in ["Cut", "Copy", "Rename", "Move to trash", "Put in the drawer", "Look at it large"] {
                m.entry_if(false, name, "");
            }
            does(m, commandbar::enabled(Command::Paste, &facts), "Paste", Action::Paste(f));
            does(m, commandbar::enabled(Command::Properties, &facts), "Properties", Action::Properties(f));
        }
        does(m, commandbar::enabled(Command::NewFolder, &facts), "New folder", Action::NewFolder(f));
        does(m, commandbar::enabled(Command::NewFile, &facts), "New file", Action::NewFile(f));
        if facts.in_trash {
            does(m, !t.entries.is_empty(), st.layout.empty_trash_label(), Action::EmptyTrash(dir.clone()));
        }
        does(m, !t.shown().is_empty(), "Select all", Action::SelectAll(f));
        if let Some(what) = &st.undo {
            does(m, true, &format!("Undo: {what}"), Action::Step(Side::Undo));
        }
        if let Some(what) = &st.redo {
            does(m, true, &format!("Redo: {what}"), Action::Step(Side::Redo));
        }
        does(m, true, "Recent changes...", Action::RecentChanges);
        if !self.drawer.is_empty() {
            let open = commandbar::enabled(Command::NewFolder, &facts);
            does(m, open, "Drawer: Move here", Action::FromDrawer(true));
            does(m, open, "Drawer: Copy here", Action::FromDrawer(false));
            does(m, true, "Drawer: Empty it", Action::EmptyDrawer);
        }

        does(m, true, "Go to folder...", Action::Find(What::Folders));
        does(m, true, "Search", Action::Search(f));
        does(m, true, "Type an address", Action::EditAddress(f));
        does(m, t.tab.history.can_back(), "Back", Action::Back(f));
        does(m, t.tab.history.can_forward(), "Forward", Action::Forward(f));
        does(m, true, "Up to the folder above", Action::Up(f));
        if let Some(home) = dirs::home_dir() {
            does(m, true, "Go home", Action::Go(f, home));
        }
        does(m, true, "Refresh", Action::Reload);

        let (n, at) = (pane.tabs.len(), pane.active);
        does(m, true, "New tab", Action::NewTab(f));
        does(m, n > 1 && !t.tab.pinned, "Close tab", Action::CloseTab(f, at));
        does(m, !self.closed_tabs.is_empty(), "Reopen the closed tab", Action::ReopenTab);
        does(m, n > 1, "Next tab", Action::SelectTab(f, (at + 1) % n));
        does(m, n > 1, "Previous tab", Action::SelectTab(f, (at + n - 1) % n));
        does(m, true, if t.tab.pinned { "Unpin tab" } else { "Pin tab" }, Action::PinTab(f, at));
        if st.split {
            does(m, true, "Go to the other pane", Action::FocusOtherPane);
        }

        let view = st.view_in(&dir);
        does(m, view != ViewMode::Details, "Details view", Action::SetView(f, ViewMode::Details));
        does(m, view != ViewMode::Gallery, "Gallery view", Action::SetView(f, ViewMode::Gallery));
        for (key, name) in
            [(SortKey::Name, "name"), (SortKey::Modified, "date modified"), (SortKey::Created, "date created"), (SortKey::Size, "size")]
        {
            does(m, pane.sort.key != key, &format!("Sort by {name}"), Action::SetSort(f, Sort { key, ..pane.sort }));
        }
        let turned = Sort { descending: !pane.sort.descending, ..pane.sort };
        does(m, true, if turned.descending { "Sort descending" } else { "Sort ascending" }, Action::SetSort(f, turned));
        for g in GroupBy::ALL {
            let name = if g == GroupBy::None { "Do not group".into() } else { format!("Group by {}", g.label().to_lowercase()) };
            does(m, st.group_in(&dir) != g, &name, Action::SetGroup(f, g));
        }
        for c in columns::ListColumn::CHOOSABLE {
            let word = if st.columns.shows(c) { "Hide" } else { "Show" };
            does(m, view == ViewMode::Details, &format!("{word} the column {}", c.label()), Action::ToggleColumn(c));
        }
        let side = |on: bool, what: &str| format!("{} the {what}", if on { "Hide" } else { "Show" });
        does(m, true, &side(st.preview, "preview pane"), Action::TogglePreview);
        does(m, true, &side(!st.sidebar_hidden, "sidebar"), Action::ToggleSidebar);
        does(m, true, if st.split { "One pane" } else { "Split pane" }, Action::ToggleSplit);
        does(m, true, "Full screen", Action::FullScreen);
        does(m, true, "Settings...", Action::OpenSettings);
        if Path::new(crate::EVENT_VIEWER).is_file() {
            does(m, true, "Event Viewer", Action::OpenEventViewer);
        }
        does(m, true, "Close the window", Action::CloseWindow);
    }

    /// Remembers the folder that is open, once it is there.
    pub(crate) fn note_visited(&mut self) {
        let t = self.panes[self.focus].cur();
        let dir = t.dir();
        if self.last_visited == dir || t.pending.is_some() || t.error.is_some() || self.picker.is_some() {
            return;
        }
        self.last_visited = dir.clone();
        let usual = !places::is_virtual(&dir) && archive::split(&dir).is_none() && !fileops::in_trash_tree(&dir);
        if let Some(state) = self.st_path.as_deref().filter(|_| usual && yggdrasil_conf::PanelConf::load().minos_visited) {
            // (only a convenience: nothing is said when it cannot be written)
            let _ = visited::note(state, &dir);
        }
    }
}

fn draw(ui: &mut egui::Ui, pal: &Palette, r: &Row, marked: bool, line: usize) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("finder", line)), Sense::CLICK);
    let corners = CornerRadius::same(8);
    if marked {
        ui.painter().rect_filled(rect, corners, pal.select);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, corners, pal.hover);
    }
    let mut x = rect.left() + 10.0;
    if r.to.is_some() {
        icons::paint(ui.painter(), Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(16.0, 16.0)), Icon::Folder, pal.folder);
        x += 26.0;
    }
    let cut = |text: &str, size: f32, color, room: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(0.0));
        ui.painter().layout_job(job)
    };
    let room = rect.right() - 10.0 - x;
    let name = cut(&r.name, 14.0, if r.enabled { pal.text } else { pal.dim.gamma_multiply(0.6) }, room);
    let beside = cut(&r.beside, 12.5, pal.dim, room - name.size().x - 16.0);
    let middle = |g: &egui::Galley| rect.center().y - g.size().y / 2.0;
    let right = pos2(rect.right() - 10.0 - beside.size().x, middle(&beside));
    ui.painter().galley(pos2(x, middle(&name)), name, pal.text);
    ui.painter().galley(right, beside, pal.dim);
    let said = if r.beside.is_empty() { r.name.clone() } else { format!("{}, {}", r.name, r.beside) };
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, r.enabled, marked, &said));
    if r.tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(&r.tip)
    }
}
