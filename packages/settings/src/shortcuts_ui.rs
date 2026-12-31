//! Peripherals > Keyboard > Shortcuts: every shortcut of the session, grouped, with a search. One is changed by pressing its new
//! keys: the compositor says them to Settings (its `next-keys`), since a shortcut's keys never reach a program. What is changed
//! is written into the person's own ~/.config/yggdrasil/shortcuts.conf, line by line (yggdrasil_conf::shortcuts::changed), and
//! holds at once.

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use yggdrasil_conf::shortcuts::{self, Line, Origin, Shortcut};
use yggdrasil_ui::theme::Palette;
use yggdrasil_wm::nextkeys::{Heard, NextKeys};

use crate::{sys, ui};

#[derive(Default)]
pub struct State {
    read: Option<Instant>,
    /// None: the compositor is from before shortcuts could be changed here (or does not answer).
    lines: Option<Vec<Line>>,
    /// Those that can only be read: the mouse's, or all of them without `lines`.
    fixed: Vec<Shortcut>,
    query: String,
    ask: Option<Ask>,
    /// The question whether all is to be as it was.
    all: bool,
    error: Option<String>,
    apps: Option<Vec<(String, String)>>,
}

/// The window in which keys are pressed.
struct Ask {
    what: What,
    keys: Option<NextKeys>,
    listens: bool,
    /// Keys that can be had, but something else goes for it.
    got: Option<(String, String)>,
    said: Option<&'static str>,
}

enum What {
    /// One shortcut, or the same one on the left and on the right key.
    Change(Vec<Line>),
    New {
        app: Option<String>,
        command: String,
    },
}

/// A shortcut as the page shows it.
struct Row {
    shown: Shortcut,
    lines: Vec<Line>,
}

const NOT_ALONE: &str = "That key alone would no longer type. Hold Win, Ctrl or Alt with it";
const NOT_HEARD: &str = "The keys were not heard. Press the button to try again";

fn path() -> std::path::PathBuf {
    yggdrasil_conf::dirs::config().join("shortcuts.conf")
}

/// Keys as shortcuts.conf has them, as people read them.
fn shown(keys: &str) -> String {
    let b = shortcuts::bind_of(keys);
    shortcuts::keys(b.modmask, &b.key)
}

/// Whether these keys may do something else than type.
fn usable(keys: &str) -> bool {
    let b = shortcuts::bind_of(keys);
    let types_nothing = |k: &str| {
        k.starts_with("XF86")
            || k.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok())
            || ["Print", "Sys_Req", "Pause", "Break", "Menu", "Help", "Undo", "Redo", "Find", "Cancel"].contains(&k)
    };
    b.modmask & (64 | 8 | 4) != 0 || types_nothing(&b.key)
}

/// Keys of which programs have their own, such as Ctrl + C.
fn of_programs(keys: &str) -> bool {
    let b = shortcuts::bind_of(keys);
    b.modmask & 64 == 0 && b.modmask & (8 | 4) != 0 && b.key.chars().count() == 1
}

/// The lines of shortcuts.conf that go, by their keys, and those that come.
type Change = (Vec<String>, Vec<(String, String)>);

/// `old` gets other keys: `keys` do `action` from now on.
fn moved(lines: &[Line], old: &[Line], action: &str, keys: &str) -> Change {
    let (mut gone, mut new) = off(old);
    new.retain(|(k, _)| k != keys);
    for l in lines.iter().filter(|l| l.keys == keys) {
        if let Origin::Own(w) | Origin::Off(w) = &l.from {
            gone.push(w.clone());
        }
    }
    // a built-in one that is back on its own keys needs no line
    if !lines.iter().any(|l| l.keys == keys && l.action == action && !matches!(l.from, Origin::Own(_))) {
        new.push((keys.to_string(), action.to_string()));
    }
    (gone, new)
}

/// They do nothing from now on.
fn off(old: &[Line]) -> Change {
    let (mut gone, mut new) = (vec![], vec![]);
    for l in old {
        match &l.from {
            Origin::Own(w) => gone.push(w.clone()),
            Origin::BuiltIn => new.push((l.keys.clone(), "none".to_string())),
            Origin::Off(_) | Origin::Taken => {}
        }
    }
    (gone, new)
}

/// The built-in keys of a shortcut that has others now.
fn before<'a>(lines: &'a [Line], now: &Line) -> Option<&'a Line> {
    matches!(now.from, Origin::Own(_)).then(|| lines.iter().find(|l| l.action == now.action && matches!(l.from, Origin::Off(_))))?
}

/// As it was built in: without the line for its keys now and the one that turned the built-in ones off.
fn as_built_in(lines: &[Line], old: &[Line]) -> Change {
    let mut gone = off(old).0;
    for l in old.iter().filter_map(|l| before(lines, l)) {
        if let Origin::Off(w) = &l.from {
            gone.push(w.clone());
        }
    }
    (gone, vec![])
}

/// An action as a new line has it: one of the person's own keeps its name, which is the line's comment.
fn written(l: &Line) -> String {
    let named = l.action.starts_with("exec ") && matches!(l.from, Origin::Own(_)) && l.what != format!("Run {}", &l.action[5..]);
    if named {
        format!("{}  # {}", l.action, l.what)
    } else {
        l.action.clone()
    }
}

/// The rows for the lines `which` takes, each shortcut once.
fn rows(lines: &[Line], which: impl Fn(&Line) -> bool) -> Vec<Row> {
    let mut out: Vec<Row> = vec![];
    for l in lines.iter().filter(|l| which(l)) {
        let Some(shown) = shortcuts::list(&[l.bind()]).pop() else { continue };
        match out.iter_mut().find(|r| r.shown == shown && r.lines[0].action == l.action) {
            Some(r) => r.lines.push(l.clone()),
            None => out.push(Row { shown, lines: vec![l.clone()] }),
        }
    }
    out
}

impl Ask {
    fn new(what: What) -> Ask {
        Ask { what, keys: None, listens: false, got: None, said: None }
    }

    fn listen(&mut self, ctx: &egui::Context) {
        (self.got, self.said) = (None, None);
        self.listens = true;
        if crate::fixture::get().is_some() {
            return;
        }
        let wake = ctx.clone();
        match yggdrasil_wm::Desk::detect().ok_or_else(String::new).and_then(|d| d.next_keys(false, move || wake.request_repaint())) {
            Ok(k) => self.keys = Some(k),
            Err(_) => self.not_heard(NOT_HEARD),
        }
    }

    fn not_heard(&mut self, why: &'static str) {
        (self.keys, self.listens, self.said) = (None, false, Some(why));
    }

    /// The action, once there is one.
    fn action(&self, apps: &[(String, String)]) -> Option<String> {
        match &self.what {
            What::Change(old) => old.first().map(written),
            What::New { app: Some(id), .. } => {
                let name = apps.iter().find(|a| a.0 == *id).map_or(id.as_str(), |a| &a.1);
                Some(format!("exec gtk-launch {}  # {name}", quoted(id)))
            }
            What::New { command, .. } => Some(command.trim()).filter(|c| !c.is_empty()).map(|c| format!("exec {c}")),
        }
    }

    fn old(&self) -> &[Line] {
        match &self.what {
            What::Change(old) => old,
            What::New { .. } => &[],
        }
    }

    /// What came: the keys to use, if nothing speaks against them. None in it: the window goes.
    fn heard(&mut self, h: Heard, lines: &[Line]) -> Option<Option<String>> {
        (self.keys, self.listens) = (None, false);
        match h {
            Heard::Shortcut(k) if k == "Escape" => return Some(None),
            Heard::Shortcut(k) if !usable(&k) => self.said = Some(NOT_ALONE),
            Heard::Shortcut(k) => {
                let now = lines.iter().find(|l| l.works() && l.keys == k);
                if now.is_some_and(|l| self.old().contains(l)) {
                    return Some(None);
                }
                let against = match now {
                    Some(l) => Some(format!("{} is \"{}\" now, which would have no keys then", shown(&k), name(l))),
                    None if of_programs(&k) => Some(format!("Many programs use {} themselves, and would no longer hear it", shown(&k))),
                    None => None,
                };
                match against {
                    Some(why) => self.got = Some((k, why)),
                    None => return Some(Some(k)),
                }
            }
            Heard::Key(_) | Heard::Nothing => self.said = Some(NOT_HEARD),
        }
        None
    }
}

/// A program's id for the shell that runs the line.
fn quoted(id: &str) -> String {
    match id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+@".contains(&b)) {
        true => id.into(),
        false => format!("'{}'", id.replace('\'', r"'\''")),
    }
}

/// What a shortcut does, as the list has it.
fn name(l: &Line) -> String {
    shortcuts::list(&[l.bind()]).pop().map_or_else(|| l.what.clone(), |s| s.what)
}

impl State {
    fn read(&mut self) {
        self.read = Some(Instant::now());
        // a made-up system (a fixture) answers as the compositor
        let ask = |what: &str| crate::fixture::get().map(|f| f.answer("yggdrasil-compositor", &["ctl", what]));
        let desk = || yggdrasil_wm::Desk::detect();
        self.lines = match ask("shortcuts") {
            Some(t) => t.map(|t| t.lines().filter_map(Line::parse).collect()),
            None => desk().and_then(|d| d.shortcuts()),
        }
        .filter(|l| !l.is_empty());
        let binds = match ask("binds") {
            Some(t) => t.map(|t| t.lines().filter_map(yggdrasil_wm::own::parse_bind).collect()),
            None => desk().and_then(|d| d.binds()),
        };
        let mut binds: Vec<shortcuts::Bind> = binds.unwrap_or_default();
        if self.lines.is_some() {
            binds.retain(|b| b.key.starts_with("mouse:"));
        }
        self.fixed = shortcuts::list(&binds);
    }

    fn save(&mut self, (gone, new): Change) {
        let file = path();
        let r = yggdrasil_conf::conffile::change(&file, |old| shortcuts::changed(old, &gone, &new)).map_err(|e| e.to_string());
        let r = r.and_then(|()| match yggdrasil_wm::Desk::detect() {
            Some(d) if crate::fixture::get().is_none() => d.reload(),
            _ => Ok(()),
        });
        self.error = r.err().map(|e| format!("The shortcut could not be changed: {e}"));
        self.read();
    }

    pub fn page(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        if self.read.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.read();
        }
        ui::beside(ui, |ui| {
            ui::field(ui, pal, &mut self.query, "Search shortcuts", 304.0, false).accessible_name("Search shortcuts");
            ui.label(RichText::new("Win + / shows them all on a card").color(pal.dim));
        });
        let lines = self.lines.clone().unwrap_or_default();
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(pal.red));
        }
        if self.lines.is_some() {
            ui.label(RichText::new("Click a shortcut's keys to give it others").color(pal.dim));
        }
        let q = self.query.trim().to_lowercase();
        let found = |s: &Shortcut| q.is_empty() || s.what.to_lowercase().contains(&q) || s.keys.to_lowercase().contains(&q);
        let mut any = false;
        let mut ask = None;
        let mut change = None;
        let work: Vec<Row> = rows(&lines, Line::works).into_iter().filter(|r| found(&r.shown)).collect();
        for g in shortcuts::GROUPS {
            let work: Vec<&Row> = work.iter().filter(|r| r.shown.group == g).collect();
            let fixed: Vec<&Shortcut> = self.fixed.iter().filter(|s| s.group == g && found(s)).collect();
            if work.is_empty() && fixed.is_empty() {
                continue;
            }
            any = true;
            ui::group(ui, pal, Some(g), |ui| {
                for (i, r) in work.iter().enumerate() {
                    let was = before(&lines, &r.lines[0]).map(|l| format!("{} until you changed it", shown(&l.keys)));
                    ui::row(ui, pal, i == 0, &r.shown.what, was.as_deref(), |ui| {
                        if keys_button(ui, pal, &r.shown.keys, &format!("Change {}: {}", r.shown.keys, r.shown.what)).clicked() {
                            ask = Some(r.lines.clone());
                        }
                    });
                }
                for (i, s) in fixed.iter().enumerate() {
                    ui::row(ui, pal, i + work.len() == 0, &s.what, None, |ui| {
                        let keys = chip(ui, pal, &s.keys, egui::Sense::empty());
                        keys.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &s.keys));
                    });
                }
            });
        }
        // built-in ones without keys, but for those that only have others
        let own = |l: &Line| lines.iter().any(|o| o.action == l.action && matches!(o.from, Origin::Own(_)));
        let without: Vec<Row> = rows(&lines, |l| !l.works() && !own(l)).into_iter().filter(|r| found(&r.shown)).collect();
        if !without.is_empty() {
            any = true;
            ui::group(ui, pal, Some("Without keys"), |ui| {
                for (i, r) in without.iter().enumerate() {
                    let was = format!("Was {}", r.shown.keys);
                    ui::row(ui, pal, i == 0, &r.shown.what, Some(&was), |ui| {
                        let give = ui::quiet(ui, pal, "Give it keys");
                        give.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Give it keys: {}", r.shown.what)));
                        if give.clicked() {
                            ask = Some(r.lines.clone());
                        }
                        if matches!(r.lines[0].from, Origin::Off(_)) {
                            let on = ui::quiet(ui, pal, "Turn on");
                            on.widget_info(|| {
                                let name = format!("Turn on {}: {}", r.shown.keys, r.shown.what);
                                egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                            });
                            if on.clicked() {
                                let gone = r.lines.iter().filter_map(|l| if let Origin::Off(w) = &l.from { Some(w.clone()) } else { None });
                                change = Some((gone.collect(), vec![]));
                            }
                        }
                    });
                }
            });
        }
        if lines.is_empty() && self.fixed.is_empty() {
            ui.label(RichText::new("The compositor did not answer").color(pal.dim));
        } else if !any {
            ui.label(RichText::new("No shortcut matches").color(pal.dim));
        } else if self.lines.is_none() {
            ui.label(RichText::new("They can be changed here after the next sign-in").color(pal.dim));
        }
        ui.add_space(8.0);
        ui::line(ui, |ui| {
            if self.lines.is_some() && ui::action(ui, pal, "Add a shortcut…").clicked() {
                self.ask = Some(Ask::new(What::New { app: None, command: String::new() }));
            }
            let changed = lines.iter().any(|l| matches!(l.from, Origin::Own(_) | Origin::Off(_)));
            if changed && ui::quiet(ui, pal, "Back to the built-in ones…").clicked() {
                self.all = true;
            }
            if ui::quiet(ui, pal, "Open the file").on_hover_text("~/.config/yggdrasil/shortcuts.conf, one line for each").clicked() {
                open_file();
            }
        });
        if let Some(c) = change {
            self.save(c);
        }
        if let Some(old) = ask {
            let mut a = Ask::new(What::Change(old));
            a.listen(ui.ctx());
            self.ask = Some(a);
        }
        self.question(ui.ctx(), pal, &lines);
        self.back(ui.ctx(), pal, &lines);
    }

    /// The window in which keys are pressed.
    fn question(&mut self, ctx: &egui::Context, pal: &Palette, lines: &[Line]) {
        let Some(ask) = &mut self.ask else { return };
        let apps = self.apps.get_or_insert_with(|| {
            // (only for a new one)
            match ask.what {
                What::New { .. } => crate::appmgr::list_apps("")
                    .into_iter()
                    .map(|a| (a.id.trim_end_matches(".desktop").to_string(), a.name.replace('#', "")))
                    .collect(),
                What::Change(_) => vec![],
            }
        });
        let action = ask.action(apps);
        let mut done: Option<Option<Change>> = None;
        if let Some(h) = ask.keys.as_ref().and_then(NextKeys::heard) {
            done = ask.heard(h, lines).map(|k| k.and_then(|k| Some(moved(lines, ask.old(), action.as_deref()?, &k))));
        }
        let title = match &ask.what {
            What::Change(_) => "Change a shortcut",
            What::New { .. } => "Add a shortcut",
        };
        ui::dialog(title).width(420.0).show(ctx, |ui| {
            if let Some(l) = ask.old().first() {
                ui.add(egui::Label::new(name(l)).wrap());
                ui.add_space(4.0);
            }
            if let What::New { app, command } = &mut ask.what {
                let label = app.as_ref().map_or("A command", |id| apps.iter().find(|a| a.0 == *id).map_or(id, |a| &a.1));
                egui::ComboBox::from_id_salt("shortcut-app")
                    .selected_text(label)
                    .width(240.0_f32.min(ui.available_width()))
                    .height(360.0)
                    .show_ui(ui, |ui| {
                        ui::long_names(ui);
                        ui.selectable_value(app, None, "A command");
                        ui.separator();
                        for (id, name) in apps.iter() {
                            ui.selectable_value(app, Some(id.clone()), name);
                        }
                    })
                    .response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "What it opens"));
                if app.is_none() {
                    let field = egui::TextEdit::singleline(command).hint_text("The command to run").desired_width(f32::INFINITY);
                    ui.add(field).accessible_name("The command to run");
                }
                ui.add_space(4.0);
            }
            let label = match &ask.got {
                Some((k, _)) => shown(k),
                None if ask.listens => "Press the new keys".into(),
                None => "Record keys".into(),
            };
            let ready = action.is_some();
            let width = ui.available_width().min(420.0);
            let button =
                egui::Button::new(RichText::new(label).monospace()).fill(pal.hover).corner_radius(8).min_size(egui::vec2(width, 44.0));
            let button = if ask.listens { button.stroke(egui::Stroke::new(1.5, pal.mark())) } else { button };
            let middle = egui::Layout::centered_and_justified(egui::Direction::TopDown);
            let record = ui.allocate_ui_with_layout(egui::vec2(width, 44.0), middle, |ui| ui.add_enabled(ready, button)).inner;
            if record.clicked() && !ask.listens {
                ask.listen(ctx);
            }
            let words = match (&ask.got, ask.said) {
                (Some((_, why)), _) => why.clone(),
                (_, Some(why)) => why.into(),
                _ if ask.listens => "Esc leaves it as it is".into(),
                _ if !ready => "Choose first what it is to do".into(),
                _ => "They work everywhere, whatever program is in front".into(),
            };
            ui.add(egui::Label::new(RichText::new(words).color(pal.dim)).wrap());
            ui.add_space(6.0);
            ui::line(ui, |ui| {
                if let Some((k, _)) = &ask.got {
                    if ui::action(ui, pal, "Use them").clicked() {
                        done = Some(action.as_deref().map(|a| moved(lines, ask.old(), a, k)));
                    }
                }
                let old = ask.old();
                if let Some(b) = old.first().and_then(|l| before(lines, l)) {
                    if ui::quiet(ui, pal, &format!("Back to {}", shown(&b.keys))).clicked() {
                        done = Some(Some(as_built_in(lines, old)));
                    }
                }
                if old.first().is_some_and(Line::works) {
                    let mine = matches!(old[0].from, Origin::Own(_)) && before(lines, &old[0]).is_none();
                    if ui::quiet(ui, pal, if mine { "Remove" } else { "Turn off" }).clicked() {
                        done = Some(Some(off(old)));
                    }
                }
                if ui::quiet(ui, pal, "Cancel").clicked() {
                    done = Some(None);
                }
            });
        });
        if let Some(change) = done {
            self.ask = None;
            if let Some(c) = change {
                self.save(c);
            }
        }
    }

    /// Everything as it was built in.
    fn back(&mut self, ctx: &egui::Context, pal: &Palette, lines: &[Line]) {
        if !self.all {
            return;
        }
        let mut sure = None;
        ui::dialog("Back to the built-in shortcuts?").width(400.0).show(ctx, |ui| {
            ui.add(egui::Label::new("The keys you changed are as they were, and the shortcuts you added go.").wrap());
            ui.add_space(6.0);
            ui::line(ui, |ui| {
                if ui::action(ui, pal, "Change them back").clicked() {
                    sure = Some(true);
                }
                if ui::quiet(ui, pal, "Cancel").clicked() {
                    sure = Some(false);
                }
            });
        });
        if let Some(sure) = sure {
            self.all = false;
            if sure {
                let gone = lines.iter().filter_map(|l| match &l.from {
                    Origin::Own(w) | Origin::Off(w) => Some(w.clone()),
                    _ => None,
                });
                self.save((gone.collect(), vec![]));
            }
        }
    }

    /// For the test of every page (sizes.rs).
    #[cfg(test)]
    pub fn asks_twice(&mut self) {
        if let Some(a) = &mut self.ask {
            a.listens = false;
            a.got = Some(("Super+l".into(), "Win + L is \"Lock the screen\" now, which would have no keys then".into()));
        }
    }
}

/// Keys that can be changed.
fn keys_button(ui: &mut egui::Ui, pal: &Palette, keys: &str, name: &str) -> egui::Response {
    let r = chip(ui, pal, keys, egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    r
}

fn chip(ui: &mut egui::Ui, pal: &Palette, keys: &str, sense: egui::Sense) -> egui::Response {
    let b = egui::Button::new(RichText::new(keys).monospace()).fill(pal.hover).corner_radius(6).min_size(egui::vec2(0.0, 26.0));
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 8.0;
        ui.add(b.sense(sense))
    })
    .inner
}

/// The person's own file (made with a short example the first time).
fn open_file() {
    let file = path();
    if !file.exists() {
        let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
        let _ = std::fs::write(&file, shortcuts::HEAD);
    }
    sys::spawn("xdg-open", &[file.to_string_lossy().as_ref()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(keys: &str, action: &str, from: Origin) -> Line {
        Line { keys: keys.into(), action: action.into(), what: action.into(), tap: false, from }
    }

    fn after(text: &str, c: Change) -> String {
        String::from_utf8(shortcuts::changed(text.as_bytes(), &c.0, &c.1)).unwrap()
    }

    #[test]
    fn keys_that_type_are_not_taken() {
        for good in ["Super+e", "Ctrl+Alt+x", "Alt+F1", "F9", "Shift+F9", "Print", "XF86AudioMute", "Ctrl+space"] {
            assert!(usable(good), "{good}");
        }
        for bad in ["e", "Shift+e", "space", "Tab", "Return", "Shift+Insert", "Fx"] {
            assert!(!usable(bad), "{bad}");
        }
        assert!(of_programs("Ctrl+c") && of_programs("Alt+f") && !of_programs("Super+c") && !of_programs("Ctrl+F9"));
    }

    /// A built-in shortcut moved, moved again and brought back leaves nothing behind in the file.
    #[test]
    fn a_shortcut_goes_and_comes_back() {
        let e = line("Super+e", "exec minos", Origin::BuiltIn);
        let text = after("# mine\n", moved(std::slice::from_ref(&e), std::slice::from_ref(&e), "exec minos", "Super+y"));
        assert_eq!(text, "# mine\nSuper+e = none\nSuper+y = exec minos\n");
        let own = |k: &str| line(k, "exec minos", Origin::Own(k.into()));
        let was = line("Super+e", "exec minos", Origin::Off("Super+e".into()));
        let lines = [own("Super+y"), was.clone()];
        assert_eq!(before(&lines, &lines[0]), Some(&was));
        let text = after(&text, moved(&lines, &lines[..1], "exec minos", "Super+u"));
        assert_eq!(text, "# mine\nSuper+e = none\nSuper+u = exec minos\n");
        let lines = [own("Super+u"), was];
        // by its button, and by pressing its first keys
        assert_eq!(after(&text, as_built_in(&lines, &lines[..1])), "# mine\n");
        assert_eq!(after(&text, moved(&lines, &lines[..1], "exec minos", "Super+e")), "# mine\n");
        assert_eq!(after(&text, off(&lines[..1])), "# mine\nSuper+e = none\n");
    }

    #[test]
    fn keys_of_another_shortcut_change_hands() {
        let lines = [
            line("Super+e", "exec minos", Origin::BuiltIn),
            line("Super+l", "lock", Origin::BuiltIn),
            line("Super+k", "exec top", Origin::Own("win+K".into())),
        ];
        let text = "win+K = exec top\n";
        assert_eq!(
            after(text, moved(&lines, &lines[..1], "exec minos", "Super+l")),
            format!("{text}Super+e = none\nSuper+l = exec minos\n")
        );
        assert_eq!(after(text, moved(&lines, &lines[..1], "exec minos", "Super+k")), "Super+e = none\nSuper+k = exec minos\n");
        // a new one
        assert_eq!(after(text, moved(&lines, &[], "exec a  # A", "F9")), format!("{text}F9 = exec a  # A\n"));
    }

    #[test]
    fn the_same_on_the_left_and_the_right_key_is_one() {
        let both = [line("Super+Super_L", "start", Origin::BuiltIn), line("Super+Super_R", "start", Origin::BuiltIn)];
        let r = rows(&both, |_| true);
        assert_eq!((r.len(), r[0].lines.len(), r[0].shown.keys.as_str()), (1, 2, "Win"));
        assert_eq!(off(&r[0].lines).1.len(), 2);
    }

    #[test]
    fn what_is_heard_is_used_or_asked_about() {
        let lines = [line("Super+e", "exec minos", Origin::BuiltIn), line("Super+l", "lock", Origin::BuiltIn)];
        let hear = |k: &str| {
            let mut a = Ask::new(What::Change(vec![lines[0].clone()]));
            let h = a.heard(Heard::Shortcut(k.into()), &lines);
            (h, a.got.map(|g| g.1), a.said)
        };
        assert_eq!(hear("Super+y"), (Some(Some("Super+y".into())), None, None));
        assert_eq!(hear("Escape"), (Some(None), None, None));
        assert_eq!(hear("Super+e"), (Some(None), None, None), "the keys it has");
        assert_eq!(hear("y"), (None, None, Some(NOT_ALONE)));
        assert_eq!(hear("Super+l").1.as_deref(), Some("Win + L is \"lock\" now, which would have no keys then"));
        assert!(hear("Ctrl+c").1.unwrap().contains("Many programs use Ctrl + C"));
        let mut a = Ask::new(What::New { app: None, command: " ".into() });
        assert_eq!((a.heard(Heard::Nothing, &lines), a.said, a.action(&[])), (None, Some(NOT_HEARD), None));
    }

    /// The name of one's own shortcut goes with it.
    #[test]
    fn an_app_keeps_its_name() {
        let a = Ask::new(What::New { app: Some("org.x".into()), command: String::new() });
        assert_eq!(a.action(&[("org.x".into(), "X Player".into())]).as_deref(), Some("exec gtk-launch org.x  # X Player"));
        assert_eq!(quoted("a b'c"), r"'a b'\''c'", "the shell gets a strange name whole");
        let own = |what: &str| Line { what: what.into(), ..line("F9", "exec x", Origin::Own("F9".into())) };
        assert_eq!(written(&own("X Player")), "exec x  # X Player");
        assert_eq!(written(&own("Run x")), "exec x");
    }
}
