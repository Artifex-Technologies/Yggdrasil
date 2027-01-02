//! The top of the window, laid out as the Files app lays it out (YGG-169): the tabs (in the title strip, or above each pane in
//! split view), then the navigation row (back, forward, up, refresh, the address bar, the favorite star, the sidebar button and
//! search), then the command bar over the list (New, Cut, Copy, Paste, Rename, Share, Delete, Properties on the left; Filter,
//! Sort, Group, the view and the preview pane on the right). The rules for which commands apply are in
//! `minos_core::commandbar`; the Properties dialog is here too.

use super::*;
use minos_core::commandbar::{self, Command, Facts};
use minos_core::grouping::GroupBy;
use minos_core::{foldersize, props};

/// A button of a row with the gap after it.
const STEP: f32 = 32.0;

/// The least the address bar has: in a pane with less room the navigation row goes sideways.
const ADDRESS_LEAST: f32 = 100.0;

/// The navigation row: back, forward, up, refresh, the address bar (a text field when clicked: Enter goes there, Esc cancels),
/// the favorite star, the sidebar button (`sidebar_button`) and search.
#[allow(clippy::too_many_arguments)]
pub(crate) fn nav_bar(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    pi: usize,
    pal: &Palette,
    st: &State,
    sidebar_button: bool,
    actions: &mut Vec<Action>,
) {
    let sort = pane.sort;
    let hidden = st.show_hidden;
    let t = pane.cur();
    let beside = STEP * if sidebar_button { 3.0 } else { 2.0 } + 8.0;
    let row = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if icon_button(ui, pal, Icon::Back, "Back (Alt+Left)", t.tab.history.can_back(), false).clicked() && t.tab.history.back().is_some()
        {
            t.search = None;
            t.results = None;
            t.reload(sort, hidden);
        }
        if icon_button(ui, pal, Icon::Forward, "Forward (Alt+Right)", t.tab.history.can_forward(), false).clicked()
            && t.tab.history.forward().is_some()
        {
            t.search = None;
            t.results = None;
            t.reload(sort, hidden);
        }
        let dir = t.dir();
        if icon_button(ui, pal, Icon::Up, "Up (Alt+Up / Backspace)", !places::is_this_pc(&dir), false).clicked() {
            actions.push(Action::Up(pi));
        }
        if icon_button(ui, pal, Icon::Refresh, "Refresh (F5)", true, false).clicked() {
            actions.push(Action::Reload);
        }
        ui.add_space(6.0);
        let in_pc = places::is_virtual(&dir);
        let fav = st.favorites.contains(&dir);
        breadcrumb(ui, pal, t, pi, ui.available_width() - beside, actions);
        ui.add_space(2.0);
        let star_tip = if fav { "Remove from favorites" } else { "Add to favorites" };
        if icon_button(ui, pal, if fav { Icon::StarFilled } else { Icon::Star }, star_tip, !in_pc, fav).clicked() {
            actions.push(Action::ToggleFav(dir.clone()));
        }
        if sidebar_button {
            let tip = if st.sidebar_hidden { "Show the sidebar" } else { "Hide the sidebar" };
            if icon_button(ui, pal, Icon::Sidebar, tip, true, false).clicked() {
                actions.push(Action::ToggleSidebar);
            }
        }
        let magnifier = icon_button(ui, pal, Icon::Search, "Search (Ctrl+F)", true, t.search_open || !t.query.is_empty());
        if magnifier.clicked() {
            t.search_open = !t.search_open;
            t.search_focus = t.search_open;
        }
        if t.search_open {
            let ctx = ui.ctx().clone();
            let area = egui::Area::new(egui::Id::unique(("minos-search", pi)))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(magnifier.rect.right() - 250.0, magnifier.rect.bottom() + 4.0))
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        let te =
                            ui.add(egui::TextEdit::singleline(&mut t.query).hint_text("Search names, or tag:Red").desired_width(230.0));
                        if t.search_focus {
                            te.request_focus();
                            t.search_focus = false;
                        }
                        if te.changed() {
                            t.restart_search(&ctx, hidden);
                        }
                    });
                });
            let (esc, pressed) = ctx.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.any_pressed()));
            if esc {
                t.search_open = false;
                t.query.clear();
                t.restart_search(&ctx, hidden);
            } else if pressed && !area.response.contains_pointer() && !magnifier.contains_pointer() {
                t.search_open = false; // the words stay, so the results do
            }
        }
    };
    // (the four buttons before the address)
    let least = 4.0 * STEP + 6.0 + ADDRESS_LEAST + beside;
    if ui.available_width() >= least {
        ui.horizontal(row);
    } else {
        let ground = if st.split { pal.bg } else { pal.strip };
        sideways::row(ui, "navigation", ground, least, true, |ui| ui.horizontal(row).inner);
    }
}

/// A button with an icon and a small down arrow: it opens a menu.
fn menu_button(ui: &mut egui::Ui, pal: &Palette, icon: Icon, tip: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 30.0), Sense::click());
    if active {
        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
    }
    icons::paint(ui.painter(), Rect::from_min_size(rect.min + vec2(7.0, 7.0), vec2(16.0, 16.0)), icon, pal.text);
    icons::paint(ui.painter(), Rect::from_min_size(rect.min + vec2(27.0, 11.0), vec2(10.0, 10.0)), Icon::ChevronDown, pal.dim);
    // a button to screen readers, named as its tooltip
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_text(tip)
}

/// How wide the New button is, with its word or without.
fn new_width(ui: &egui::Ui, word: bool) -> f32 {
    let word =
        if word { 6.0 + ui.painter().layout_no_wrap("New".into(), FontId::proportional(13.5), Color32::WHITE).size().x } else { 0.0 };
    8.0 + 16.0 + word + 4.0 + 10.0 + 8.0
}

/// The New button: a plus in a circle, "New" (where there is room for the `word`) and a down arrow.
fn new_button(ui: &mut egui::Ui, pal: &Palette, enabled: bool, word: bool) -> egui::Response {
    let col = if enabled { pal.text } else { pal.dim.gamma_multiply(0.45) };
    let w = new_width(ui, word);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
    }
    icons::paint(ui.painter(), Rect::from_min_size(rect.min + vec2(8.0, 7.0), vec2(16.0, 16.0)), Icon::NewItem, col);
    if word {
        ui.painter().text(rect.left_center() + vec2(30.0, 0.0), Align2::LEFT_CENTER, "New", FontId::proportional(13.5), col);
    }
    let arrow = Rect::from_min_size(rect.right_top() + vec2(-18.0, 10.0), vec2(10.0, 10.0));
    icons::paint(ui.painter(), arrow, Icon::ChevronDown, pal.dim);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, "New folder or file"));
    resp.on_hover_text("New folder or file")
}

/// How wide the trash's Empty button is.
fn empty_width(ui: &egui::Ui, label: &str) -> f32 {
    8.0 + 16.0 + 6.0 + ui.painter().layout_no_wrap(label.into(), FontId::proportional(13.5), Color32::WHITE).size().x + 8.0
}

/// The trash's Empty button, where New is everywhere else: the trash icon and its name.
fn empty_button(ui: &mut egui::Ui, pal: &Palette, label: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(label.into(), FontId::proportional(13.5), pal.text);
    let (rect, resp) = ui.allocate_exact_size(vec2(empty_width(ui, label), 30.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
    }
    icons::paint(ui.painter(), Rect::from_min_size(rect.min + vec2(8.0, 7.0), vec2(16.0, 16.0)), Icon::Trash, pal.text);
    ui.painter().galley(pos2(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0), galley, pal.text);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp
}

fn command_icon(c: Command) -> Icon {
    match c {
        Command::NewFolder => Icon::NewFolder,
        Command::NewFile => Icon::NewFile,
        Command::Cut => Icon::Cut,
        Command::Copy => Icon::Copy,
        Command::Paste => Icon::Paste,
        Command::Rename => Icon::Rename,
        Command::Share => Icon::Share,
        Command::Delete => Icon::Trash,
        Command::Restore => Icon::Restore,
        Command::Properties => Icon::Properties,
    }
}

/// Sort: by name, date modified or size, up or down. Changes `sort`.
fn sort_menu(ui: &mut egui::Ui, sort: &mut minos_core::listing::Sort) {
    use minos_core::listing::SortKey;
    theme::in_menu(ui, |ui| ui.label(RichText::new("Sort by").small()));
    for (k, label) in
        [(SortKey::Name, "Name"), (SortKey::Modified, "Date modified"), (SortKey::Created, "Date created"), (SortKey::Size, "Size")]
    {
        if ui.selectable_label(sort.key == k, label).clicked() {
            sort.key = k;
            ui.close();
        }
    }
    ui.separator();
    for (desc, label) in [(false, "Ascending"), (true, "Descending")] {
        if ui.selectable_label(sort.descending == desc, label).clicked() {
            sort.descending = desc;
            ui.close();
        }
    }
}

fn group_menu(ui: &mut egui::Ui, st: &State, dir: &Path, pi: usize, actions: &mut Vec<Action>) {
    theme::in_menu(ui, |ui| ui.label(RichText::new("Group by").small()));
    for g in GroupBy::ALL {
        if ui.selectable_label(st.group_in(dir) == g, g.label()).clicked() {
            actions.push(Action::SetGroup(pi, g));
            ui.close();
        }
    }
}

fn view_menu(ui: &mut egui::Ui, st: &State, dir: &Path, pi: usize, actions: &mut Vec<Action>) {
    let view = st.view_in(dir);
    theme::in_menu(ui, |ui| ui.label(RichText::new("Layout").small()));
    if ui.selectable_label(view == ViewMode::Details, "Details").clicked() {
        actions.push(Action::SetView(pi, ViewMode::Details));
        ui.close();
    }
    if ui.selectable_label(view == ViewMode::Gallery, "Gallery").clicked() {
        actions.push(Action::SetView(pi, ViewMode::Gallery));
        ui.close();
    }
    if view == ViewMode::Details {
        ui.separator();
        columns_menu(ui, st, &mut |c| actions.push(Action::ToggleColumn(c)));
    }
    crate::views::menu(ui, st, dir, pi, actions);
}

/// How the command bar fits its pane (`bar_fit`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct BarFit {
    /// "New" stands beside its plus.
    word: bool,
    /// The commands that can never be used here are left out.
    usable_only: bool,
    /// The room of the commands, when they go sideways in it.
    commands: Option<f32>,
    /// The width of the whole bar, when all of it goes sideways.
    bar: Option<f32>,
}

/// What gives way in a bar of `room`, so that nothing lies on anything else: first the commands that can never be used here, then New's
/// word, then the commands go sideways, and in a very narrow pane the whole bar. `lead`: what is before the commands, with the word and
/// without it; `all` and `usable`: how many commands there are; `end`: the width of the buttons at the right.
fn bar_fit(room: f32, lead: [f32; 2], all: usize, usable: usize, end: f32) -> BarFit {
    let wide = |word: bool, n: usize| lead[usize::from(!word)] + n as f32 * STEP + end;
    for (word, usable_only) in [(true, false), (true, true), (false, true)] {
        if wide(word, if usable_only { usable } else { all }) <= room {
            return BarFit { word, usable_only, commands: None, bar: None };
        }
    }
    let left = room - wide(false, 0);
    let narrow = BarFit { word: false, usable_only: true, commands: None, bar: None };
    // (two buttons and a half: one that is cut off says that there is more, and egui gives what goes sideways 64 points at least)
    if left >= 2.5 * STEP {
        BarFit { commands: Some(left), ..narrow }
    } else {
        BarFit { bar: Some(wide(false, usable)), ..narrow }
    }
}

/// The command bar over the list. In a narrow pane Sort, Group, the layout and the preview pane share one menu.
#[allow(clippy::too_many_arguments)]
pub(crate) fn command_bar(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    pi: usize,
    pal: &Palette,
    st: &State,
    clip_has: bool,
    actions: &mut Vec<Action>,
) {
    let mut sort = pane.sort;
    let t = pane.cur();
    let dir = t.dir();
    let facts = Facts {
        selected: t.selected.len(),
        clipboard: clip_has,
        virtual_folder: places::is_virtual(&dir),
        in_archive: archive::split(&dir).is_some(),
        in_trash: fileops::is_trash_folder(&dir),
        inside_trash: fileops::in_trash_tree(&dir),
    };
    let mut filter_button: Option<egui::Response> = None;
    egui::Frame::new()
        .fill(pal.field)
        .stroke(egui::Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(6, 3))
        .show(ui, |ui| {
            let room = ui.available_width();
            ui.set_width(room);
            let compact = room < 600.0;
            let own = commandbar::left(&facts);
            // (the gap after the first button, and the line between it and the commands)
            let lead = [true, false].map(|word| {
                let first = match () {
                    _ if facts.in_trash && !t.entries.is_empty() => empty_width(ui, st.layout.empty_trash_label()) + 2.0,
                    _ if facts.inside_trash => 0.0,
                    _ => new_width(ui, word) + 2.0,
                };
                first + 4.0 + 8.0
            });
            let usable = own.iter().filter(|c| **c != Command::Share).count();
            let fit = bar_fit(room, lead, own.len(), usable, if compact { STEP + 44.0 } else { 2.0 * STEP + 3.0 * 46.0 });
            let commands = |ui: &mut egui::Ui, actions: &mut Vec<Action>| {
                for &c in own.iter().filter(|c| !fit.usable_only || **c != Command::Share) {
                    let on = commandbar::enabled(c, &facts);
                    if icon_button(ui, pal, command_icon(c), commandbar::tooltip(c, facts.inside_trash), on, false).clicked() {
                        let sel = || t.selected.iter().cloned().collect::<Vec<PathBuf>>();
                        actions.push(match c {
                            Command::Cut => Action::Cut(sel()),
                            Command::Copy => Action::Copy(sel()),
                            Command::Paste => Action::Paste(pi),
                            Command::Rename => Action::rename(sel()),
                            Command::Delete => Action::Trash(sel()),
                            Command::Restore => Action::Restore(sel()),
                            Command::Properties => Action::Properties(pi),
                            Command::NewFolder => Action::NewFolder(pi),
                            Command::NewFile => Action::NewFile(pi),
                            Command::Share => continue,
                        });
                    }
                }
            };
            let bar = |ui: &mut egui::Ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if facts.in_trash {
                    // the trash makes nothing new: its Empty button stands where New is, and only while it holds something
                    if !t.entries.is_empty() && empty_button(ui, pal, st.layout.empty_trash_label()).clicked() {
                        actions.push(Action::EmptyTrash(dir.clone()));
                    }
                } else if !facts.inside_trash {
                    let new = new_button(ui, pal, commandbar::enabled(Command::NewFolder, &facts), fit.word);
                    egui::Popup::menu(&new).show(|ui| {
                        if ui.button("Folder    Ctrl+Shift+N").clicked() {
                            actions.push(Action::NewFolder(pi));
                            ui.close();
                        }
                        if ui.button("File").clicked() {
                            actions.push(Action::NewFile(pi));
                            ui.close();
                        }
                    });
                }
                ui.add_space(4.0);
                ui.add(egui::Separator::default().vertical().spacing(6.0));
                match fit.commands {
                    None => commands(ui, actions),
                    Some(wide) => {
                        let (place, _) = ui.allocate_exact_size(vec2(wide - 2.0, 30.0), Sense::hover());
                        ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::top_down(Align::Min)), |ui| {
                            let all = usable as f32 * STEP - 2.0;
                            sideways::row(ui, "commands", pal.field, all, true, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    commands(ui, actions);
                                });
                            });
                        });
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if compact {
                        let more = menu_button(ui, pal, Icon::Sort, "Sort, group, layout, and preview pane", false);
                        egui::Popup::menu(&more).show(|ui| {
                            sort_menu(ui, &mut sort);
                            ui.separator();
                            group_menu(ui, st, &dir, pi, actions);
                            ui.separator();
                            view_menu(ui, st, &dir, pi, actions);
                            ui.separator();
                            if ui.selectable_label(st.preview, "Preview pane (F3)").clicked() {
                                actions.push(Action::TogglePreview);
                                ui.close();
                            }
                        });
                    } else {
                        if icon_button(ui, pal, Icon::Preview, "Preview pane (F3)", true, st.preview).clicked() {
                            actions.push(Action::TogglePreview);
                        }
                        let view_icon = if st.view_in(&dir) == ViewMode::Gallery { Icon::Grid } else { Icon::List };
                        let view = menu_button(ui, pal, view_icon, "Layout: details or gallery", false);
                        egui::Popup::menu(&view).show(|ui| view_menu(ui, st, &dir, pi, actions));
                        let group = menu_button(ui, pal, Icon::Group, "Group by", st.group_in(&dir) != GroupBy::None);
                        egui::Popup::menu(&group).show(|ui| group_menu(ui, st, &dir, pi, actions));
                        let sorter = menu_button(ui, pal, Icon::Sort, "Sort", false);
                        egui::Popup::menu(&sorter).show(|ui| sort_menu(ui, &mut sort));
                    }
                    filter_button = Some(icon_button(
                        ui,
                        pal,
                        Icon::Filter,
                        "Filter this folder by name",
                        !facts.virtual_folder,
                        t.filter_open || !t.filter.is_empty(),
                    ));
                });
            };
            match fit.bar {
                None => ui.horizontal(bar).inner,
                Some(wide) => sideways::row(ui, "bar", pal.field, wide, true, |ui| ui.horizontal(bar).inner),
            }
        });
    if let Some(b) = filter_button {
        if b.clicked() {
            t.filter_open = !t.filter_open;
            t.filter_focus = t.filter_open;
        }
        if t.filter_open {
            let ctx = ui.ctx().clone();
            let area = egui::Area::new(egui::Id::unique(("minos-filter", pi)))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(b.rect.right() - 250.0, b.rect.bottom() + 4.0))
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        let te = ui.add(egui::TextEdit::singleline(&mut t.filter).hint_text("Filter by name").desired_width(230.0));
                        if t.filter_focus {
                            te.request_focus();
                            t.filter_focus = false;
                        }
                    });
                });
            let (esc, pressed) = ctx.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.any_pressed()));
            if esc {
                t.filter_open = false;
                t.filter.clear();
            } else if pressed && !area.response.contains_pointer() && !b.contains_pointer() {
                t.filter_open = false; // the words stay, so does the filter
            }
        }
    }
    if sort.key != pane.sort.key || sort.descending != pane.sort.descending {
        actions.push(Action::SetSort(pi, sort));
    }
}

// ---------------------------------------------------------------------------------------------- Properties

/// The Properties dialog: one item's facts, or for several (or a folder) the total size. Folders are walked on a thread by the
/// status bar's walker (`foldersize`), so both count the same way: links not followed, and network or cloud drives never walked.
pub(crate) struct PropsDlg {
    paths: Vec<PathBuf>,
    /// None while a drive that is slow to answer is asked: it comes in at `coming`.
    facts: Option<Result<props::Facts, String>>,
    coming: Option<Receiver<Result<props::Facts, String>>>,
    location: String,
    /// The bytes of the files among `paths` (known at once), how many of them are files and how many folders.
    files: u64,
    own: (u64, u64),
    /// The walk through the folders among `paths`, while it runs.
    counter: Option<foldersize::Counter>,
    /// The total once known, and whether a network or cloud drive inside was left out.
    total: Option<(u64, bool)>,
    /// The files and folders inside, once known (YGG-183).
    inside: Option<(u64, u64)>,
    /// Counting was left out: a network or cloud drive.
    stalls: bool,
}

/// "1.2 MB (1234567 bytes)".
fn bytes_line(b: u64) -> String {
    format!("{} ({b} bytes)", listing::human_size(b))
}

impl PropsDlg {
    pub(crate) fn open(ctx: &egui::Context, paths: Vec<PathBuf>) -> PropsDlg {
        let first = paths.first().cloned().unwrap_or_default();
        let stalls = paths.iter().any(|p| places::may_stall(p));
        let location = first.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let c = ctx.clone();
        let read = move || props::facts(&first).map_err(|e| e.to_string());
        let (facts, coming) = match later::ask(later::MOMENT, read, move || c.request_repaint()) {
            Ok(f) => (Some(f), None),
            Err(rx) => (None, Some(rx)),
        };
        let (mut dirs, mut files, mut own) = (Vec::new(), 0u64, (0u64, 0u64));
        if !stalls {
            for p in &paths {
                match std::fs::symlink_metadata(p) {
                    Ok(m) if m.is_dir() => {
                        dirs.push(p.clone());
                        own.1 += 1;
                    }
                    Ok(m) => {
                        files += m.len();
                        own.0 += 1;
                    }
                    Err(_) => {}
                }
            }
        }
        let (counter, total, inside) = if stalls || dirs.is_empty() {
            (None, Some((files, false)), Some((0, 0)))
        } else {
            let c = ctx.clone();
            (Some(foldersize::Counter::start(dirs, move || c.request_repaint())), None, None)
        };
        PropsDlg { paths, facts, coming, location, files, own, counter, total, inside, stalls }
    }

    /// The Contains line: what is inside the folder, or (several chosen) what they are and hold; "so far" while counting.
    fn contains_line(&self) -> String {
        let several = self.paths.len() > 1;
        let (files, folders, more) = match (self.inside, &self.counter) {
            (Some((f, d)), _) => (f, d, ""),
            (None, Some(c)) => {
                let t = c.so_far();
                (t.files, t.folders, " so far")
            }
            (None, None) => (0, 0, ""),
        };
        // several chosen: the chosen files and folders count too
        let (files, folders) = if several { (files + self.own.0, folders + self.own.1) } else { (files, folders) };
        format!("{}{more}", minos_core::fmt::contents(folders, files))
    }

    /// The size line: the total once it is in, "Counting..." before.
    fn size_line(&self) -> String {
        match self.total {
            Some((b, partial)) => {
                let mut s = bytes_line(b);
                if partial {
                    s.push_str("\nA network or cloud drive inside isn't included");
                }
                s
            }
            None => match &self.counter {
                Some(c) => format!("Counting… {} so far", listing::human_size(self.files + c.so_far().bytes)),
                None => "Counting…".into(),
            },
        }
    }

    /// Draws the dialog; false once it is closed.
    pub(crate) fn show(&mut self, ctx: &egui::Context, pal: &Palette) -> bool {
        if let Some(c) = self.counter.as_ref().and_then(|c| c.poll()) {
            self.total = Some((self.files + c.bytes.iter().sum::<u64>(), c.partial));
            self.inside = Some((c.files, c.folders));
            self.counter = None;
        }
        // while it counts, the figures grow on screen a few times a second (nothing is drawn once it is done)
        if self.counter.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if let Some(f) = self.coming.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.facts, self.coming) = (Some(f), None);
        }
        let mut open = true;
        let mut close = false;
        let title = match (&self.facts, self.paths.len()) {
            (_, n) if n > 1 => format!("{n} items"),
            (Some(Ok(f)), _) => f.name.clone(),
            _ => self.paths.first().and_then(|p| p.file_name()).map_or("Properties".into(), |n| n.to_string_lossy().into_owned()),
        };
        let size = self.size_line();
        let contains = self.contains_line();
        smallwin::window(egui::Id::unique("minos-properties"), format!("Properties: {title}")).open(&mut open).show(ctx, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(RichText::new(k).color(pal.dim));
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            };
            egui::Grid::new("minos-properties-grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| match &self.facts {
                Some(Err(e)) => row(ui, "Error", e.clone()),
                Some(Ok(f)) if self.paths.len() == 1 => {
                    row(ui, "Name", f.name.clone());
                    row(ui, "Type", f.kind.clone());
                    let size = match (self.stalls, f.is_dir) {
                        (true, true) => "Not counted because it's on a network or cloud drive".into(),
                        (true, false) => bytes_line(f.size),
                        (false, _) => size,
                    };
                    row(ui, "Size", size);
                    if f.is_dir && !self.stalls {
                        row(ui, "Contains", contains);
                    }
                    row(ui, "Location", self.location.clone());
                    row(ui, "Created", f.created.map(minos_core::fmt::local).unwrap_or_else(|| "Not recorded by this drive".into()));
                    row(ui, "Modified", f.modified.map(minos_core::fmt::local).unwrap_or_default());
                    if !f.tags.is_empty() {
                        let why = if f.listed { "\nKept by Minos because this drive can't store tags" } else { "" };
                        row(ui, "Tags", format!("{}{why}", f.tags.join(", ")));
                    }
                    row(ui, "Permissions", format!("{}\n{}", f.mode, f.access));
                    row(ui, "Owner", f.owner.clone());
                }
                None if self.paths.len() == 1 => {
                    row(ui, "Location", self.location.clone());
                    row(ui, "", "Waiting for the drive to respond…".into());
                }
                _ => {
                    row(ui, "Items", format!("{} selected", self.paths.len()));
                    let size = if self.stalls { "Not counted because they're on a network or cloud drive".into() } else { size };
                    row(ui, "Size", size);
                    if !self.stalls {
                        row(ui, "Contains", contains);
                    }
                    row(ui, "Location", self.location.clone());
                }
            });
            close = smallwin::answers(ui, pal, [smallwin::quiet("Close", ())]).is_some();
        });
        open && !close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_command_bar_gives_way_a_step_at_a_time() {
        let fit = |room| bar_fit(room, [94.0, 60.0], 7, 6, 76.0);
        let all = BarFit { word: true, usable_only: false, commands: None, bar: None };
        assert_eq!(fit(394.0), all);
        assert_eq!(fit(393.0), BarFit { usable_only: true, ..all });
        let narrow = BarFit { word: false, usable_only: true, ..all };
        assert_eq!((fit(361.0), fit(328.0)), (narrow, narrow));
        assert_eq!(fit(327.0), BarFit { commands: Some(191.0), ..narrow });
        assert_eq!(fit(216.0), BarFit { commands: Some(80.0), ..narrow });
        assert_eq!(fit(215.0), BarFit { bar: Some(328.0), ..narrow });
    }

    /// In split view the filter's button lay on the wrench, and in a narrower window the star on the address.
    #[test]
    fn nothing_at_the_top_of_a_narrow_pane_lies_on_anything_else() {
        use crate::undo_tests::{apart, Window};
        apart("topbar::tests::nothing_at_the_top_of_a_narrow_pane_lies_on_anything_else", |d| {
            std::fs::create_dir_all(d.join("home/Documents/A folder with quite a long name")).unwrap();
            let mut w = Window::new(d);
            let long = w.home.join("Documents/A folder with quite a long name");
            w.act(vec![Action::NewTab(0), Action::Go(0, long.clone()), Action::Go(1, long)]);
            w.app.st.preview = false;
            w.ctx.enable_accesskit();
            let trash = w.home.join(".local/share/Trash/files");
            std::fs::create_dir_all(trash.join("An old folder")).unwrap();
            for (split, in_trash) in [(true, false), (false, false), (true, true)] {
                w.app.st.split = split;
                if in_trash {
                    w.act(vec![Action::Go(0, trash.clone()), Action::Go(1, trash.clone())]);
                }
                for wide in (360..1300).step_by(47) {
                    let mut drawn = egui::FullOutput::default();
                    for _ in 0..3 {
                        drawn.textures_delta.clear();
                        let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(wide as f32, 600.0)));
                        let input = egui::RawInput { screen_rect, ..Default::default() };
                        drawn = w.ctx.run_ui(input, |ui| eframe::App::ui(&mut w.app, ui, &mut eframe::Frame::_new_kittest()));
                    }
                    drawn.textures_delta.clear();
                    let nodes = drawn.platform_output.accesskit_update.expect("AccessKit is on").nodes;
                    let name = |id: egui::Id| {
                        let node = nodes.iter().find(|(n, _)| *n == id.accesskit_id()).map(|(_, n)| n)?;
                        node.label().filter(|_| node.role() == egui::Role::Button)
                    };
                    // (what is in sight of each: a row that goes sideways cuts some off)
                    let seen: Vec<(&str, Rect)> = w.ctx.viewport(|v| {
                        let all = v.prev_pass.widgets.layers().flat_map(|(_, all)| all.iter());
                        all.filter(|r| r.rect.height() == 30.0 && r.interact_rect.is_positive())
                            .filter_map(|r| Some((name(r.id)?, r.interact_rect)))
                            .collect()
                    });
                    let count = |name: &str| seen.iter().filter(|(n, _)| *n == name).count();
                    assert_eq!(count("Back (Alt+Left)"), if split { 2 } else { 1 }, "{wide}: {seen:?}");
                    for (i, (a, at)) in seen.iter().enumerate() {
                        for (b, other) in &seen[i + 1..] {
                            let both = at.intersect(*other);
                            assert!(both.width() < 0.5 || both.height() < 0.5, "{wide}, split {split}: {a:?} {at:?} and {b:?} {other:?}");
                        }
                    }
                    assert_eq!(count(w.app.st.layout.empty_trash_label()) > 0, in_trash, "{wide}: {seen:?}");
                    if split && wide >= 1200 {
                        assert_eq!((count("Properties (Alt+Enter)"), count("Filter this folder by name")), (2, 2), "{wide}: {seen:?}");
                    }
                }
            }
        });
    }

    /// What a narrow pane has no room for is a turn of the wheel away: Search and the filter were cut off at the pane's edge for good.
    #[test]
    fn the_wheel_brings_the_rest_of_a_narrow_pane_into_sight() {
        use crate::undo_tests::{apart, Window};
        apart("topbar::tests::the_wheel_brings_the_rest_of_a_narrow_pane_into_sight", |d| {
            let mut w = Window::new(d);
            w.app.st.split = true;
            w.ctx.enable_accesskit();
            // (how much of each pane's button is in sight, and where)
            let mut seen = |name: &str, events: Vec<egui::Event>| -> Vec<Rect> {
                let mut now = Some(events);
                let mut nodes = vec![];
                // (egui moves it over a few frames)
                for _ in 0..40 {
                    let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0)));
                    let input = egui::RawInput { screen_rect, events: now.take().unwrap_or_default(), ..Default::default() };
                    let mut out = w.ctx.run_ui(input, |ui| eframe::App::ui(&mut w.app, ui, &mut eframe::Frame::_new_kittest()));
                    out.textures_delta.clear();
                    nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
                }
                let named = |id: egui::Id| nodes.iter().any(|(n, node)| *n == id.accesskit_id() && node.label() == Some(name));
                w.ctx.viewport(|v| {
                    let all = v.prev_pass.widgets.layers().flat_map(|(_, all)| all.iter());
                    all.filter(|r| r.interact_rect.width() >= 29.0 && named(r.id)).map(|r| r.interact_rect).collect()
                })
            };
            for (first, last) in [("Back (Alt+Left)", "Search (Ctrl+F)"), ("New folder or file", "Filter this folder by name")] {
                let rows = seen(first, vec![]);
                assert_eq!((rows.len(), seen(last, vec![]).len()), (2, 0), "{first}, {last}");
                for (i, row) in rows.iter().enumerate() {
                    let wheel = egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        source: egui::MouseWheelSource::Wheel,
                        delta: vec2(0.0, -2000.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: Default::default(),
                    };
                    let there = seen(last, vec![egui::Event::PointerMoved(row.center()), wheel]);
                    assert_eq!(there.len(), i + 1, "{last}, pane {i}: {there:?}");
                }
            }
        });
    }

    /// YGG-183: a folder's Properties say what is inside it once counted; several chosen count themselves too.
    #[test]
    fn properties_say_what_a_folder_contains() {
        let d = std::env::temp_dir().join(format!("minos-props-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("f/sub")).unwrap();
        std::fs::write(d.join("f/a.txt"), b"12345").unwrap();
        std::fs::write(d.join("f/sub/b.txt"), b"123").unwrap();
        std::fs::write(d.join("loose.txt"), b"1").unwrap();
        let ctx = egui::Context::default();
        let done = |dlg: &mut PropsDlg| {
            let t = std::time::Instant::now();
            while dlg.inside.is_none() {
                if let Some(c) = dlg.counter.as_ref().and_then(|c| c.poll()) {
                    dlg.total = Some((dlg.files + c.bytes.iter().sum::<u64>(), c.partial));
                    dlg.inside = Some((c.files, c.folders));
                    dlg.counter = None;
                }
                assert!(t.elapsed() < std::time::Duration::from_secs(10));
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let mut one = PropsDlg::open(&ctx, vec![d.join("f")]);
        done(&mut one);
        assert_eq!(one.contains_line(), "1 folder, 2 files");
        assert_eq!(one.total, Some((8, false)));
        let mut two = PropsDlg::open(&ctx, vec![d.join("f"), d.join("loose.txt")]);
        done(&mut two);
        assert_eq!(two.contains_line(), "2 folders, 3 files", "the chosen file and folder count too");
        let files = PropsDlg::open(&ctx, vec![d.join("loose.txt")]);
        assert_eq!(files.inside, Some((0, 0)), "a file alone: nothing to walk");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
