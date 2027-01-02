//! Clipboard history and snippets in a small Yggdrasil window (Super+V). A rewrite in Rust of the ideas in jwkicklighter's
//! omarchy-snipboard (github.com/jwkicklighter/omarchy-snipboard, MIT): a search line over the list, Enter puts the pick on the
//! clipboard, and snippets are texts kept on purpose.
//!
//!   yggdrasil-clipboard          the window (run again while it is open: it closes)
//!   yggdrasil-clipboard daemon   the history keeper (a systemd user service): in memory only, while Settings > Appearance >
//!                                "Clipboard history" is on

mod daemon;
mod snippets;
mod store;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, vec2, Align, CornerRadius, FontId, Key, Layout, Margin, Modifiers, RichText, Sense};
use snippets::Snippet;
use store::Entry;
use yggdrasil_ui::theme::{self, Palette};
use yggdrasil_ui::{chrome, focus};

/// One request to the daemon and its answer; None when it is not running.
fn ask(req: serde_json::Value) -> Option<String> {
    if cfg!(test) {
        return None; // (it has what the person at this computer copied)
    }
    let mut s = UnixStream::connect(daemon::socket_path()).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    writeln!(s, "{req}").ok()?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).ok()?;
    Some(line)
}

fn ok(answer: Option<String>) -> bool {
    answer.and_then(|l| serde_json::from_str::<serde_json::Value>(&l).ok()).map(|v| v["ok"] == true).unwrap_or(false)
}

/// Every word typed is in the text, in any order, ignoring case.
fn matches(hay: &str, q: &str) -> bool {
    let hay = hay.to_lowercase();
    q.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

/// The keys of a list, for the line under it.
fn keys_of(tab: Tab, can_paste: bool) -> String {
    let paste = if can_paste { " · Shift+Enter: paste" } else { "" };
    match tab {
        Tab::History => format!("Enter: copy{paste} · Ctrl+P: save as snippet · Del: remove · Tab: snippets"),
        Tab::Snippets => format!("Enter: copy{paste} · Ctrl+P: pin · Ctrl+E: edit · Ctrl+N: new · Del: remove · Tab: history"),
    }
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
fn age(at: u64, now: u64) -> String {
    let d = now.saturating_sub(at);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        _ => format!("{} day{} ago", d / 86_400, if d < 2 * 86_400 { "" } else { "s" }),
    }
}

/// The first non-blank line, with how much more there is.
fn summary(text: &str) -> (String, String) {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    let lines = text.lines().count();
    let chars = match text.chars().count() {
        1 => "1 character".to_string(),
        n => format!("{n} characters"),
    };
    (first, if lines > 1 { format!("{lines} lines · {chars}") } else { chars })
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Pasting is offered only where the compositor itself can send the key press (Yggdrasil's compositor's `paste`,
/// through yggdrasil-wm); nothing types into other windows through a fake keyboard.
fn can_paste() -> bool {
    yggdrasil_wm::Desk::detect().is_some()
}

/// Terminals (and Minos, whose Ctrl+V pastes files) take Ctrl+Shift+V for text.
fn pastes_with_shift(class: &str) -> bool {
    let c = class.to_lowercase();
    ["kitty", "foot", "alacritty", "ghostty", "wezterm", "konsole", "terminal", "minos"].iter().any(|t| c.contains(t))
}

/// After this window has closed and focus is back, the compositor presses Ctrl+V (Ctrl+Shift+V in a terminal) in the window: a
/// copy of this program does it a quarter of a second later, after this one has gone.
fn paste_after_close() {
    let Ok(me) = std::env::current_exe() else { return };
    let _ = std::process::Command::new(me)
        .arg("paste-after-close")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// `yggdrasil-clipboard paste-after-close`.
fn paste_now() {
    std::thread::sleep(std::time::Duration::from_millis(250));
    if let Some(d) = yggdrasil_wm::Desk::detect() {
        let shift = d.active_window().is_some_and(|w| pastes_with_shift(&w.class));
        d.paste(shift);
    }
}

/// The search line's id: it has the keyboard unless a person has gone elsewhere with Shift+Tab.
const FIELD: &str = "search";

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    History,
    Snippets,
}

/// The snippet being written: a new one (`None`) or the one at that index.
struct Editor {
    index: Option<usize>,
    title: String,
    text: String,
}

struct App {
    tab: Tab,
    query: String,
    sel: usize,
    history: Vec<Entry>,
    /// None: the daemon does not answer; Some(false): history is off in Settings.
    history_on: Option<bool>,
    listed: Instant,
    snippets: Vec<Snippet>,
    editor: Option<Editor>,
    note: String,
    close: bool,
    /// The arrow keys chose the line, and nothing was typed since.
    chose: bool,
}

impl App {
    fn new() -> App {
        let mut snippets = snippets::load();
        snippets::sort(&mut snippets);
        let mut a = App {
            tab: Tab::History,
            query: String::new(),
            sel: 0,
            history: vec![],
            history_on: None,
            listed: Instant::now(),
            snippets,
            editor: None,
            note: String::new(),
            close: false,
            chose: false,
        };
        a.refresh();
        a
    }

    fn refresh(&mut self) {
        self.listed = Instant::now();
        match ask(serde_json::json!({"op": "list"})).and_then(|l| store::parse_list(&l)) {
            Some((on, items)) => {
                self.history_on = Some(on);
                self.history = items;
            }
            None => {
                self.history_on = None;
                self.history.clear();
            }
        }
    }

    fn save_snippets(&mut self) {
        snippets::sort(&mut self.snippets);
        if cfg!(test) {
            return; // (the person's own file)
        }
        if let Err(e) = snippets::save(&self.snippets) {
            self.note = format!("Couldn't save your snippets: {e}");
        }
    }

    /// What is shown on the current tab: indices into history or snippets.
    fn shown(&self) -> Vec<usize> {
        match self.tab {
            Tab::History => (0..self.history.len())
                .filter(|&i| {
                    let e = &self.history[i];
                    matches(if e.image.is_some() { "image picture" } else { &e.text }, &self.query)
                })
                .collect(),
            Tab::Snippets => (0..self.snippets.len())
                .filter(|&i| matches(&format!("{} {}", self.snippets[i].title, self.snippets[i].text), &self.query))
                .collect(),
        }
    }

    /// Puts the pick on the clipboard and closes; `paste` then presses Ctrl+V in the window below.
    fn pick(&mut self, i: usize, paste: bool) {
        let done = match self.tab {
            Tab::History => self.history.get(i).map(|e| ok(ask(serde_json::json!({"op": "copy", "id": e.id})))).unwrap_or(false),
            Tab::Snippets => {
                let Some(s) = self.snippets.get_mut(i) else { return };
                s.used += 1;
                let ok = daemon::wl_copy(s.text.as_bytes(), None);
                self.save_snippets();
                ok
            }
        };
        if done {
            if paste && can_paste() {
                paste_after_close();
            }
            self.close = true;
        } else {
            self.note = "Couldn't copy it (is wl-clipboard installed?).".into();
        }
    }

    fn delete(&mut self, i: usize) {
        match self.tab {
            Tab::History => {
                if let Some(e) = self.history.get(i) {
                    ask(serde_json::json!({"op": "delete", "id": e.id}));
                }
                self.refresh();
            }
            Tab::Snippets => {
                if i < self.snippets.len() {
                    self.snippets.remove(i);
                    self.save_snippets();
                }
            }
        }
    }

    /// Ctrl+P: a copied text becomes a pinned snippet; a snippet is pinned or unpinned.
    fn pin(&mut self, i: usize) {
        match self.tab {
            Tab::History => {
                let Some(e) = self.history.get(i).filter(|e| e.image.is_none()) else { return };
                if !self.snippets.iter().any(|s| s.text == e.text) {
                    self.snippets.push(Snippet { title: snippets::title_from(&e.text), text: e.text.clone(), pinned: true, used: 0 });
                    self.save_snippets();
                    self.note = "Saved as a pinned snippet.".into();
                } else {
                    self.note = "Already a snippet.".into();
                }
            }
            Tab::Snippets => {
                if let Some(s) = self.snippets.get_mut(i) {
                    s.pinned = !s.pinned;
                }
                self.save_snippets();
            }
        }
    }

    /// Ctrl+E: edit a snippet, or start a new one from a copied text.
    fn edit(&mut self, i: Option<usize>) {
        self.editor = Some(match (self.tab, i) {
            (Tab::Snippets, Some(i)) if i < self.snippets.len() => {
                Editor { index: Some(i), title: self.snippets[i].title.clone(), text: self.snippets[i].text.clone() }
            }
            (Tab::History, Some(i)) => {
                let t = self.history.get(i).map(|e| e.text.clone()).unwrap_or_default();
                Editor { index: None, title: snippets::title_from(&t), text: t }
            }
            _ => Editor { index: None, title: String::new(), text: String::new() },
        });
    }

    fn editor_ui(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        let Some(ed) = &mut self.editor else { return };
        ui.label(RichText::new(if ed.index.is_some() { "Edit snippet" } else { "New snippet" }).color(pal.dim));
        ui.add_space(4.0);
        let t = ui.add(egui::TextEdit::singleline(&mut ed.title).hint_text("Title").desired_width(f32::INFINITY).margin(vec2(10.0, 8.0)));
        let t = t.accessible_name("Title");
        if ed.title.is_empty() && ed.text.is_empty() && !t.has_focus() && ui.memory(|m| m.focused().is_none()) {
            t.request_focus();
        }
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(ui.available_height() - 44.0).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut ed.text)
                    .hint_text("Text")
                    .desired_width(f32::INFINITY)
                    .desired_rows(12)
                    .font(egui::TextStyle::Monospace),
            )
            .accessible_name("Text");
        });
        ui.add_space(6.0);
        let mut save = ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S));
        let mut cancel = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        ui.horizontal(|ui| {
            save |= ui.button("Save (Ctrl+S)").clicked();
            cancel |= ui.button("Cancel (Esc)").clicked();
        });
        if save && !ed.text.trim().is_empty() {
            let title = if ed.title.trim().is_empty() { snippets::title_from(&ed.text) } else { ed.title.trim().to_string() };
            match ed.index {
                Some(i) if i < self.snippets.len() => {
                    self.snippets[i].title = title;
                    self.snippets[i].text = ed.text.clone();
                }
                _ => self.snippets.push(Snippet { title, text: ed.text.clone(), pinned: false, used: 0 }),
            }
            self.editor = None;
            self.tab = Tab::Snippets;
            self.save_snippets();
        } else if cancel {
            self.editor = None;
        }
    }
}

fn row(ui: &mut egui::Ui, pal: &Palette, title: &str, meta: &str, pinned: bool, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
    let name = || if pinned { format!("{title}, pinned") } else { title.to_string() };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBoxOption, true, name()));
    resp.ctx.accesskit_node_builder(resp.id, |node| {
        node.set_selected(selected);
        node.set_description(meta);
    });
    let p = ui.painter();
    if selected || resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(10), if selected { pal.select } else { pal.hover });
    }
    let clip = rect.shrink2(vec2(12.0, 0.0));
    let p = p.with_clip_rect(clip);
    let x = if pinned {
        p.text(rect.left_top() + vec2(14.0, 9.0), egui::Align2::LEFT_TOP, "★", FontId::proportional(13.5), pal.accent);
        30.0
    } else {
        14.0
    };
    p.text(rect.left_top() + vec2(x, 9.0), egui::Align2::LEFT_TOP, title, FontId::proportional(13.5), pal.text);
    p.text(rect.left_top() + vec2(14.0, 29.0), egui::Align2::LEFT_TOP, meta, FontId::proportional(11.0), pal.dim);
    resp
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        chrome::resize_edges(&ctx);
        let (dark, accent) = (theme::system_dark(), theme::system_accent());
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        // what is copied while the window is open shows up
        if self.editor.is_none() && self.listed.elapsed() > Duration::from_secs(1) {
            self.refresh();
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin { left: 12, right: 12, top: 6, bottom: 12 }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    chrome::strip_start(ui, &pal);
                    ui.label(RichText::new("Clipboard").strong().color(pal.text));
                    ui.add_space(10.0);
                    for (t, name) in [(Tab::History, "History"), (Tab::Snippets, "Snippets")] {
                        let txt = RichText::new(name).color(if self.tab == t { pal.text } else { pal.dim });
                        if ui.add(egui::Button::new(txt).selected(self.tab == t).frame(self.tab == t)).clicked() && self.editor.is_none() {
                            self.tab = t;
                            self.sel = 0;
                        }
                    }
                    chrome::strip_end(ui, &pal);
                });
                ui.add_space(6.0);
                if self.editor.is_some() {
                    self.editor_ui(ui, &pal);
                    return;
                }
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                // Shift+Tab leaves the search line for what is above it, the window buttons too; until Tab is back at the line, the
                // list's keys are not the list's
                let away = ctx.memory(|m| m.focused()).is_some_and(|id| id != egui::Id::unique(FIELD));
                let tab =
                    |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if modifiers.is_none());
                if !away && ctx.input(|i| i.events.iter().any(tab)) {
                    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
                    ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    self.tab = if self.tab == Tab::History { Tab::Snippets } else { Tab::History };
                    self.sel = 0;
                }
                // Delete with an empty search line removes the entry; while typing it edits the search. (Asked before the field is
                // drawn: to it any Delete is a change, and a changed search starts at the first entry.)
                let del = ctx.input_mut(|i| {
                    !away
                        && (self.query.is_empty() && i.consume_key(Modifiers::NONE, Key::Delete)
                            || i.consume_key(Modifiers::CTRL, Key::Delete))
                });
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .id(egui::Id::unique(FIELD))
                        .hint_text(if self.tab == Tab::History { "Search history" } else { "Search snippets" })
                        .desired_width(f32::INFINITY)
                        .margin(vec2(10.0, 8.0)),
                );
                let resp = resp.accessible_name(if self.tab == Tab::History { "Search history" } else { "Search snippets" });
                if ctx.memory(|m| m.focused().is_none()) {
                    resp.request_focus();
                }
                if resp.changed() {
                    (self.sel, self.chose) = (0, false);
                }
                let shown = self.shown();
                self.sel = self.sel.min(shown.len().saturating_sub(1));
                let (down, up, enter, shift_enter, pin, edit, new) = ctx.input_mut(|i| {
                    if away {
                        return Default::default();
                    }
                    (
                        i.consume_key(Modifiers::NONE, Key::ArrowDown),
                        i.consume_key(Modifiers::NONE, Key::ArrowUp),
                        i.consume_key(Modifiers::NONE, Key::Enter),
                        i.consume_key(Modifiers::SHIFT, Key::Enter),
                        i.consume_key(Modifiers::CTRL, Key::P),
                        i.consume_key(Modifiers::CTRL, Key::E),
                        i.consume_key(Modifiers::CTRL, Key::N),
                    )
                });
                if down && self.sel + 1 < shown.len() {
                    self.sel += 1;
                }
                if up {
                    self.sel = self.sel.saturating_sub(1);
                }
                self.chose |= down || up;
                let cur = shown.get(self.sel).copied();
                let mut picked: Option<(usize, bool)> = None;
                if let Some(i) = cur {
                    if enter || shift_enter {
                        picked = Some((i, shift_enter));
                    }
                    if del {
                        self.delete(i);
                    }
                    if pin {
                        self.pin(i);
                    }
                }
                if edit {
                    self.edit(cur);
                }
                if new {
                    self.tab = Tab::Snippets;
                    self.edit(None);
                }
                // (one may be gone now, or the other list be the shown one)
                let shown = self.shown();
                self.sel = self.sel.min(shown.len().saturating_sub(1));
                ui.add_space(8.0);
                let t = now();
                // the keys (or what just happened) wrap beside Clear, so the list ends above however many lines that takes
                let clear = self.tab == Tab::History && !self.history.is_empty();
                let (words, size, ink) = if self.note.is_empty() {
                    (keys_of(self.tab, can_paste()), 11.0, pal.dim)
                } else {
                    (self.note.clone(), 14.0, pal.amber)
                };
                let room = ui.available_width() - if clear { 52.0 } else { 0.0 };
                let words = ui.painter().layout(words, egui::FontId::proportional(size), ink, room);
                let footer_h = (words.size().y + 8.0).max(28.0);
                egui::ScrollArea::vertical().max_height(ui.available_height() - footer_h).auto_shrink([false, false]).show(ui, |ui| {
                    if shown.is_empty() {
                        ui.add_space(20.0);
                        let msg = match (self.tab, self.history_on) {
                            (Tab::History, None) => {
                                "The clipboard service isn't running (systemctl --user enable --now yggdrasil-clipboard)."
                            }
                            (Tab::History, Some(false)) => "Clipboard history is off. Turn it on in Settings > Appearance.",
                            (Tab::History, _) if self.history.is_empty() => "Nothing copied yet.",
                            (Tab::Snippets, _) if self.snippets.is_empty() => {
                                "No snippets yet. Press Ctrl+N to write one, or Ctrl+P on copied text to save it as one."
                            }
                            _ => "No results.",
                        };
                        ui.vertical_centered(|ui| ui.label(RichText::new(msg).color(pal.dim)));
                    }
                    for (n, &i) in shown.iter().enumerate() {
                        let r = match self.tab {
                            Tab::History => {
                                let e = &self.history[i];
                                let (title, meta) = match e.image {
                                    Some((w, h)) => (format!("Picture {w} × {h}"), "image".to_string()),
                                    None => summary(&e.text),
                                };
                                row(ui, &pal, &title, &format!("{meta} · {}", age(e.at, t)), false, n == self.sel)
                            }
                            Tab::Snippets => {
                                let s = &self.snippets[i];
                                let (first, meta) = summary(&s.text);
                                row(ui, &pal, if s.title.is_empty() { &first } else { &s.title }, &meta, s.pinned, n == self.sel)
                            }
                        };
                        if n == self.sel && self.chose {
                            focus::stands_for(&resp, &r);
                        }
                        if n == self.sel && (down || up) {
                            r.scroll_to_me(None);
                        }
                        if r.clicked() {
                            picked = Some((i, false));
                        }
                    }
                });
                if let Some((i, paste)) = picked {
                    self.pick(i, paste);
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(words);
                        if clear {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("Clear").clicked() {
                                    ask(serde_json::json!({"op": "clear"}));
                                    self.refresh();
                                }
                            });
                        }
                    });
                });
            });
        chrome::outline(&ctx, &pal);
        // (in the lists the search line has the keyboard, and the chosen entry is lit; not so once Shift+Tab has left it)
        if self.editor.is_some() || ctx.memory(|m| m.focused()).is_some_and(|id| id != egui::Id::unique(FIELD)) {
            focus::ring(&ctx, &pal);
        }
    }
}

fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("daemon") {
        return daemon::run();
    }
    if std::env::args().nth(1).as_deref() == Some("paste-after-close") {
        paste_now();
        return std::process::ExitCode::SUCCESS;
    }
    if yggdrasil_ui::single::toggle("yggdrasil-clipboard") {
        return std::process::ExitCode::SUCCESS;
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([520.0, 560.0])
            .with_min_inner_size([360.0, 340.0])
            .with_title("Clipboard")
            .with_app_id("yggdrasil-clipboard")
            .with_decorations(false),
        ..Default::default()
    };
    match yggdrasil_ui::drawing::run(
        "Clipboard",
        options,
        Box::new(|cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    ) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yggdrasil-clipboard: {e}");
            std::process::ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The classes the shell script's `grep -iE '"class": *"[^"]*(kitty|...)'` matched: any containing one of the words, in any case.
    #[test]
    fn terminals_paste_with_shift() {
        for c in [
            "kitty",
            "foot",
            "Alacritty",
            "com.mitchellh.ghostty",
            "org.wezfurlong.wezterm",
            "org.kde.konsole",
            "gnome-terminal-server",
            "minos",
        ] {
            assert!(pastes_with_shift(c), "{c}");
        }
        for c in ["vivaldi-stable", "org.example.Editor", ""] {
            assert!(!pastes_with_shift(c), "{c}");
        }
    }

    #[test]
    fn search_ages_and_summaries() {
        assert!(matches("Hello World from Rust", "rust hello"));
        assert!(!matches("Hello", "hello there"));
        assert!(matches("anything", ""));
        assert_eq!(age(100, 130), "just now");
        assert_eq!(age(0, 300), "5 min ago");
        assert_eq!(age(0, 7200), "2 h ago");
        assert_eq!(age(0, 86_400), "1 day ago");
        assert_eq!(age(0, 3 * 86_400), "3 days ago");
        assert_eq!(summary("\n first \nsecond"), ("first".to_string(), "3 lines · 15 characters".to_string()));
        assert_eq!(summary("one").1, "3 characters");
        assert_eq!(summary("1").1, "1 character");
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;
    use yggdrasil_ui::testing::Window;

    fn open() -> Window<App> {
        open_at(vec2(460.0, 560.0))
    }

    fn open_at(size: egui::Vec2) -> Window<App> {
        let entry = |id, text: &str| Entry { id, text: text.into(), image: None, at: now() };
        let snippet = |title: &str, pinned| Snippet { title: title.into(), text: format!("{title}, all of it"), pinned, used: 0 };
        let app = App {
            tab: Tab::History,
            query: String::new(),
            sel: 0,
            history: vec![entry(1, "first"), Entry { image: Some((40, 30)), ..entry(2, "") }, entry(3, "third")],
            history_on: Some(true),
            // (never the service: it has what the person at this computer copied)
            listed: Instant::now() + Duration::from_secs(3600),
            snippets: vec![snippet("Address", true), snippet("Greeting", false)],
            editor: None,
            note: String::new(),
            close: false,
            chose: false,
        };
        Window::open(app, size)
    }

    /// The search field keeps the keyboard; a reader is told of the line that the arrow keys choose, and of the field while typing.
    #[test]
    fn the_chosen_entry_is_read_out() {
        let mut w = open();
        w.all_named();
        w.margins(12.0);
        assert_eq!(w.at(), "Search history");
        w.press(Key::ArrowDown);
        assert_eq!(w.at(), "Picture 40 × 30");
        assert_eq!((w.node("Picture 40 × 30").is_selected(), w.node("first").is_selected()), (Some(true), Some(false)));
        w.type_text("t");
        assert_eq!(w.at(), "Search history");
        w.press(Key::Tab);
        w.press(Key::ArrowUp);
        w.all_named();
        assert_eq!(w.at(), "Address, pinned", "{:?}", w.app.query);
    }

    /// The keys under the list are all in sight, beside Clear and not under it, in the usual window and in the smallest.
    #[test]
    fn the_keys_under_the_list_are_in_sight() {
        for size in [vec2(520.0, 560.0), vec2(360.0, 340.0)] {
            let mut w = open_at(size);
            let side = |w: &Window<App>, name: &str| {
                w.nodes().find(|n| n.label().or(n.value()).is_some_and(|l| l.starts_with(name))).and_then(|n| n.bounds()).unwrap()
            };
            let (keys, clear) = (side(&w, "Enter: copy"), side(&w, "Clear"));
            assert!(keys.x1 <= clear.x0 && keys.y1 <= f64::from(size.y), "{size}: {keys:?} {clear:?}");
            w.press(Key::Tab);
            let keys = side(&w, "Enter: copy");
            assert!(keys.x1 <= f64::from(size.x) && keys.y1 <= f64::from(size.y), "{size}: {keys:?}");
        }
    }

    /// The list that is drawn is the one that is left.
    #[test]
    fn the_last_entry_can_go() {
        let mut w = open();
        w.press(Key::Tab);
        w.press(Key::ArrowDown);
        w.press(Key::Delete);
        let left: Vec<_> = w.app.snippets.iter().map(|s| s.title.as_str()).collect();
        assert_eq!((left, w.at().as_str()), (vec!["Address"], "Address, pinned"));
        w.press(Key::Delete);
        assert!(w.app.snippets.is_empty());
        assert_eq!(w.at(), "Search snippets");
    }

    /// Shift+Tab goes from the search line to what is above it and on to the window buttons; Tab comes back to the line, where it
    /// changes the list again. The list's keys do nothing meanwhile.
    #[test]
    fn the_window_buttons_are_reached() {
        let mut w = open();
        let mut seen = vec![];
        while seen.len() < 20 && w.at() != "Close" {
            w.press_with(Modifiers::SHIFT, Key::Tab);
            seen.push(w.at());
        }
        assert!(seen.starts_with(&["Snippets".into(), "History".into()]) && seen.last().is_some_and(|l| l == "Close"), "{seen:?}");
        w.press(Key::Delete);
        assert_eq!(w.app.history.len(), 3);
        for _ in 0..20 {
            if w.at() == "Search history" {
                break;
            }
            w.press(Key::Tab);
        }
        assert!(w.at() == "Search history" && w.app.tab == Tab::History, "{}", w.at());
        w.press(Key::Tab);
        assert_eq!(w.at(), "Search snippets");
        // the list's name pressed from the keyboard changes it, and the keyboard stays there
        w.press_with(Modifiers::SHIFT, Key::Tab);
        w.press_with(Modifiers::SHIFT, Key::Tab);
        w.press(Key::Enter);
        assert!(w.at() == "History" && w.app.tab == Tab::History, "{}", w.at());
    }

    #[test]
    fn a_snippets_editor_has_names() {
        let mut w = open();
        w.press_with(Modifiers::CTRL, Key::N);
        w.all_named();
        assert_eq!(w.at(), "Title");
        w.press(Key::Tab);
        assert_eq!(w.at(), "Text");
    }
}
