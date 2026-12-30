//! Bar add-ons: a program the user installed (from Agora, say) that puts a pill in the top bar and a card with its details.
//!
//! An add-on describes itself in an integration file of kind `bar-item` (docs/INTEGRATIONS.md):
//!
//!   kind = bar-item
//!   name = Agents
//!   command = /usr/bin/yggdrasil-agent-usage --agents
//!   interval = 600
//!
//! The panel runs `command` every `interval` seconds (at least 60) on a thread of its own, with a 30-second limit and 64 KiB of output,
//! and when the card is opened. It prints one JSON object:
//!
//!   {"text": "Claude 31% · 16h", "state": "ok" | "warn" | "alert" | "off",
//!    "lines": [{"title": "Weekly", "value": "31%", "percent": 31, "note": "resets in 16 h", "alert": false}],
//!    "help": "a sentence under the details"}
//!
//! "off" (or no text) hides the pill. The panel shows what the add-on printed; it never runs anything else for it.
//!
//! Other ways to feed the pill, instead of `command`:
//!
//!   file = %h/.local/state/yggdrasil/timer/bar.json   # the same JSON in a file, read again as soon as it changes
//!   text = 2FA                                        # a fixed label (leave it out for an icon alone)
//!
//! and, for any of them:
//!
//!   icon = timer-symbolic        # an icon before the text (an icon theme name, tinted like the bar's icons)
//!   open = /usr/bin/yggdrasil-timer --toggle   # a click runs this (a window of the add-on's own) instead of opening the card
//!   settings = /usr/bin/yggdrasil-weather-settings   # the card gets a Settings button that runs this
//!
//! A card with controls (buttons, a stepper, a text field, rows to pick) lists them in `"card"`, and `act` names the program that
//! handles a press (run as `act ID`, a field as `act ID TEXT`; docs/INTEGRATIONS.md, "Cards you can use"). The panel only ever runs
//! `act` with an id the card listed. `interval = 0` runs a command add-on only when its card opens and after presses.
//!
//! The JSON may also name an `"icon"` (replacing the conf's while it does), and carry `"until": UNIX-SECONDS`: "{countdown}" in its text is then drawn as the time left (m:ss, or h:mm:ss), redrawn
//! every second by the panel itself while it is to be seen, so a countdown needs no program running every second. `"ring": 0-100`
//! draws a small ring before the text, filled that far (in the text's colour: amber or red with the state).
//!
//! A command add-on can also name folders to watch (`watch = %h/.claude/sessions /var/lib/x`, absolute, at most 8): a file
//! written, made or removed in one runs the command again, at most once a minute, instead of waiting for its interval. A
//! folder that is not there yet is waited for. The folders are watched (inotify), never looked at on a timer.
//!
//! Add-ons the user hid in Settings (`~/.config/yggdrasil/bar-hidden`, yggdrasil_conf::bar_hidden) are left out altogether:
//! no pill and their programs are not run. So is an add-on that names a program that is not installed.
//!
//! The signs (yggdrasil_conf::signs: a shared screen) are add-ons that a person must see. That list does not count for them, and
//! whatever is in their file but "off", they show: red, with the panel's own picture, and its word when the file has no text.

use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use yggdrasil_conf::signs;

use crate::tones;

#[derive(Clone, Debug, PartialEq)]
pub enum Feed {
    Command { cmd: Vec<String>, interval: u64 },
    File(std::path::PathBuf),
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Addon {
    pub id: String,
    pub name: String,
    pub feed: Feed,
    pub open: Option<Vec<String>>,
    pub icon: String,
    pub settings: Option<Vec<String>>,
    pub act: Option<Vec<String>>,
    /// Folders whose changes run a command add-on again (at most once a minute).
    pub watch: Vec<std::path::PathBuf>,
    /// The tray icons this add-on stands in for (`tray_ids`).
    pub tray: Vec<String>,
}

/// A command add-on is run again for a change in its watched folders at most this often.
const WATCH_GAP: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    #[default]
    Ok,
    Warn,
    Alert,
}

impl Level {
    /// The colour an add-on's text has: `ink` like the rest of the bar, amber or red when it says something needs attention.
    pub fn colour(self, ink: crate::paint::Rgba, dark: bool) -> crate::paint::Rgba {
        match self {
            Level::Ok => ink,
            Level::Warn => tones::signals(dark).warn,
            Level::Alert => tones::signals(dark).alert,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub title: String,
    pub value: String,
    pub percent: Option<f32>,
    pub note: String,
    pub alert: bool,
    /// The rows that a click on the line opens under it.
    pub more: Vec<Small>,
}

/// One row of an opened line: all of it on one line, the meter in the middle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Small {
    pub title: String,
    pub value: String,
    pub percent: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Button {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub accent: bool,
    pub close: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub note: String,
    pub value: String,
    pub on: bool,
    pub close: bool,
}

/// One block of a card with controls.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// A large clock-style line (may hold "{countdown}"), a caption, and a bar: from/to Unix times, or a fixed 0-100.
    Big {
        text: String,
        caption: String,
        progress: Option<(f64, Option<f64>)>,
    },
    Section(String),
    Buttons {
        items: Vec<Button>,
        columns: usize,
    },
    Stepper {
        label: String,
        value: String,
        minus: String,
        plus: String,
    },
    Field {
        id: String,
        hint: String,
        value: String,
        submit: String,
    },
    List(Vec<Row>),
    Text {
        text: String,
        dim: bool,
    },
}

/// What one add-on last printed.
/// One tab of a card: its label, and what the card shows while it is chosen (before the add-on's own lines and controls).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tab {
    pub label: String,
    pub lines: Vec<Line>,
    pub card: Vec<Block>,
    /// The entries of a tray icon the add-on stands in for go onto this tab.
    pub tray: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub id: String,
    pub name: String,
    pub text: String,
    pub level: Level,
    pub lines: Vec<Line>,
    pub help: String,
    /// For "{countdown}" in the text: the moment it counts down to (seconds since 1970).
    pub until: Option<i64>,
    /// A click runs this instead of opening the card.
    pub open: Option<Vec<String>>,
    pub icon: String,
    /// The add-on said "off": no pill, not even its icon.
    pub off: bool,
    /// A Settings button on the card runs this (the add-on's settings window).
    pub settings: Option<Vec<String>>,
    /// The card's controls, and the program that handles a press.
    pub card: Vec<Block>,
    pub act: Option<Vec<String>>,
    /// Read the add-on again at this moment while its card is open.
    pub refresh_at: Option<i64>,
    /// A small ring before the text, filled this far (0-100).
    pub ring: Option<f32>,
    /// The tray icons this add-on stands in for (its conf's `tray`).
    pub tray: Vec<String>,
    /// The card's title, when the add-on gives one ("Agents (3)"); its name otherwise.
    pub title: String,
    /// The card's tabs, and the one chosen (the panel remembers it; one past the end is the last).
    pub tabs: Vec<Tab>,
    pub tab: usize,
    /// The line whose rows are open, by its title (the panel keeps it while the card is open).
    pub opened: Option<String>,
}

impl View {
    /// Whether it has something to show on the bar.
    pub fn has_pill(&self) -> bool {
        !self.off && !(self.text.is_empty() && self.icon.is_empty())
    }

    /// The moment its text counts down to, while it does.
    pub fn counts(&self) -> Option<i64> {
        self.until.filter(|_| self.text.contains("{countdown}"))
    }

    /// The pill's text at `now`: "{countdown}" becomes the time left until `until`.
    pub fn display(&self, now: i64) -> String {
        self.fill(&self.text, now)
    }

    /// The pill's text for a screen reader: a countdown in whole minutes, or it would be news every second.
    pub fn words(&self, now: i64) -> String {
        self.calm(&self.text, now)
    }

    /// `text`, of the pill or of the card, for a screen reader (`words`).
    pub fn calm(&self, text: &str, now: i64) -> String {
        let Some(until) = self.until.filter(|_| text.contains("{countdown}")) else { return text.to_string() };
        let min = ((until - now).max(0) + 59) / 60;
        text.replace("{countdown}", &format!("{min} minute{} left", if min == 1 { "" } else { "s" }))
    }

    /// `text` with "{countdown}" as the time left until `until`.
    pub fn fill(&self, text: &str, now: i64) -> String {
        match self.until {
            Some(u) if text.contains("{countdown}") => {
                let d = (u - now).max(0);
                let t =
                    if d >= 3600 { format!("{}:{:02}:{:02}", d / 3600, d / 60 % 60, d % 60) } else { format!("{}:{:02}", d / 60, d % 60) };
                text.replace("{countdown}", &t)
            }
            _ => text.to_string(),
        }
    }

    /// The card's title: the add-on's own, else its name.
    pub fn card_title(&self) -> &str {
        if self.title.is_empty() {
            &self.name
        } else {
            &self.title
        }
    }

    /// The rows of a line that are to be seen.
    pub fn rows<'a>(&self, l: &'a Line) -> &'a [Small] {
        if self.opened.as_ref() == Some(&l.title) {
            &l.more
        } else {
            &[]
        }
    }

    /// The tab chosen, when the card has tabs.
    pub fn chosen(&self) -> Option<&Tab> {
        self.tabs.get(self.tab.min(self.tabs.len().saturating_sub(1)))
    }

    /// What the card shows now: the chosen tab's lines and controls, then the add-on's own.
    pub fn face(&self) -> (Vec<&Line>, Vec<&Block>) {
        let tab = self.chosen();
        let lines = tab.into_iter().flat_map(|t| t.lines.iter()).chain(self.lines.iter()).collect();
        let card = tab.into_iter().flat_map(|t| t.card.iter()).chain(self.card.iter()).collect();
        (lines, card)
    }

    /// Whether the card lists this id, on any of its tabs (only those are ever passed to `act`).
    pub fn lists(&self, id: &str) -> bool {
        self.card.iter().chain(self.tabs.iter().flat_map(|t| t.card.iter())).any(|b| match b {
            Block::Buttons { items, .. } => items.iter().any(|x| x.id == id),
            Block::Stepper { minus, plus, .. } => minus == id || plus == id,
            Block::Field { id: f, submit, .. } => f == id || submit == id,
            Block::List(rows) => rows.iter().any(|r| r.id == id),
            _ => false,
        })
    }
}

fn expand(p: &str) -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    std::path::PathBuf::from(p.replace("%h", &home))
}

/// The folders the integration files (the add-ons' and the ones `integration` finds) are read from: the system's, or only the one
/// `YGGDRASIL_PANEL_ADDONS` names (the tests' own: a panel under test never runs the computer's add-ons, which may reach the
/// network, nor hears its security monitor).
fn integration_dirs() -> Vec<std::path::PathBuf> {
    match std::env::var_os("YGGDRASIL_PANEL_ADDONS") {
        Some(dir) => vec![dir.into()],
        None => vec![yggdrasil_conf::dirs::system_data().join("integrations"), yggdrasil_conf::dirs::system_config().join("integrations")],
    }
}

/// The operating system's integration of `kind` that the panel uses itself: its security monitor ("security"), its assistant, its
/// app launcher ("apps").
pub fn integration(kind: &str) -> Option<yggdrasil_conf::integrations::Integration> {
    yggdrasil_conf::integrations::all_in(&integration_dirs()).into_iter().find(|i| i.kind == kind)
}

/// The installed add-ons, less the ones hidden in Settings.
pub fn load() -> Vec<Addon> {
    addons(yggdrasil_conf::integrations::all_in(&integration_dirs()), &yggdrasil_conf::bar_hidden::load())
}

/// The add-ons among `list`, less the `hidden` ones (a sign cannot be hidden) and those that name a program (`command`, `open`,
/// `act`, `settings`) that is not installed: such an add-on is not shown at all.
fn addons(list: Vec<yggdrasil_conf::integrations::Integration>, hidden: &[String]) -> Vec<Addon> {
    list.into_iter()
        .filter(|i| i.kind == "bar-item")
        .filter(|i| signs::of(&i.id()).is_some() || !hidden.contains(&i.id()))
        .filter(|i| i.programs_installed(&yggdrasil_conf::integrations::BAR_ITEM_PROGRAMS))
        .filter_map(|i| {
            let name = i.get("name").unwrap_or("Add-on").to_string();
            let feed = if let Some(cmd) = i.command("command") {
                // 0: only when the card opens (and after presses)
                let interval = i.get("interval").and_then(|v| v.parse().ok()).unwrap_or(300u64);
                Feed::Command { cmd, interval: if interval == 0 { 0 } else { interval.max(60) } }
            } else if let Some(f) = i.get("file") {
                Feed::File(expand(f))
            } else {
                // a fixed label, or just the icon (a button that opens the add-on's window)
                Feed::Text(clip(i.get("text").or(i.get("icon").map(|_| ""))?, 40))
            };
            Some(Addon {
                id: i.id(),
                name,
                feed,
                open: i.command("open"),
                icon: i.get("icon").unwrap_or("").to_string(),
                settings: i.command("settings"),
                act: i.command("act"),
                watch: watch_dirs(i.get("watch").unwrap_or("")),
                tray: tray_ids(i.get("tray").unwrap_or("")),
            })
        })
        .collect()
}

/// The start of a card id that is a stood-for tray icon's menu entry (`tray:NUMBER`): the panel's own, never an add-on's.
pub const TRAY_ID: &str = "tray:";

/// The tray icons a `tray` value names, by their ids (StatusNotifierItem's Id): a whole id, or its beginning followed by
/// `*` (an app that numbers its icons: `Claude_status_icon_*`). At most 4; letters, digits and `_.-` only, and at least 4
/// characters before a `*`, so nothing stands in for every icon.
pub fn tray_ids(v: &str) -> Vec<String> {
    v.split_whitespace()
        .filter(|t| {
            let name = t.strip_suffix('*').unwrap_or(t);
            let enough = if t.ends_with('*') { name.len() >= 4 } else { !name.is_empty() };
            enough && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        })
        .take(4)
        .map(str::to_string)
        .collect()
}

/// The add-on that stands in for the tray icon with this id, when it shows (an add-on that is off, or hidden in Settings,
/// stands in for nothing: the icon is in the tray again).
pub fn stands_for(views: &[View], item_id: &str) -> Option<usize> {
    views.iter().position(|v| {
        !v.off
            && v.tray.iter().any(|t| match t.strip_suffix('*') {
                Some(begin) => item_id.starts_with(begin),
                None => item_id == t,
            })
    })
}

/// A tray menu's entries as a card's buttons: the ones that can be pressed (not greyed out, not a separator, not a
/// submenu), at most 6. A press closes the card, as choosing from the icon's menu closed the menu.
pub fn tray_buttons(menu: &[crate::tray::MenuItem]) -> Vec<Button> {
    menu.iter()
        .filter(|m| m.enabled && !m.separator && m.children.is_empty())
        .map(|m| (m.id, clip(&crate::tray::clean_label(&m.label), 28)))
        .filter(|(_, label)| !label.is_empty())
        .take(6)
        .map(|(id, label)| Button { id: format!("{TRAY_ID}{id}"), label, close: true, ..Default::default() })
        .collect()
}

/// The menu entry a card id names (`tray:7` is 7).
pub fn tray_event(id: &str) -> Option<i32> {
    id.strip_prefix(TRAY_ID)?.parse().ok()
}

/// The views with, for each add-on that stands in for a tray icon that is there, that icon's menu entries (`menus`, by the
/// icon's key) as the first block of its card.
pub fn with_tray(
    mut views: Vec<View>,
    tray: &[crate::tray::TrayItem],
    menus: &std::collections::HashMap<String, Vec<Button>>,
) -> Vec<View> {
    for item in tray {
        let Some(buttons) = menus.get(&item.key).filter(|b| !b.is_empty()) else { continue };
        if let Some(i) = stands_for(&views, &item.id) {
            // onto the tab that asks for them, else the part every tab shares; once
            let v = &mut views[i];
            let card = match v.tabs.iter_mut().find(|t| t.tray) {
                Some(tab) => &mut tab.card,
                None => &mut v.card,
            };
            if !card.iter().any(|b| matches!(b, Block::Buttons { items, .. } if items.iter().any(|x| x.id.starts_with(TRAY_ID)))) {
                card.insert(0, Block::Buttons { items: buttons.clone(), columns: buttons.len().min(3) });
            }
        }
    }
    views
}

/// The folders of a `watch` value: absolute ones only (after %h), at most 8.
fn watch_dirs(v: &str) -> Vec<std::path::PathBuf> {
    v.split_whitespace().map(expand).filter(|p| p.is_absolute() && !p.as_os_str().is_empty()).take(8).collect()
}

fn clip(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

/// The `lines` of an add-on's JSON, or of one of its tabs (at most 16).
fn lines_of(v: &serde_json::Value) -> Vec<Line> {
    v["lines"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(16)
                .map(|l| Line {
                    title: clip(l["title"].as_str().unwrap_or(""), 40),
                    value: clip(l["value"].as_str().unwrap_or(""), 24),
                    percent: l["percent"].as_f64().map(|p| p.clamp(0.0, 100.0) as f32),
                    note: clip(l["note"].as_str().unwrap_or(""), 80),
                    alert: l["alert"].as_bool().unwrap_or(false),
                    more: l["more"].as_array().map(|a| a.iter().take(24).map(small).collect()).unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn small(r: &serde_json::Value) -> Small {
    Small {
        title: str_of(&r["title"], 24),
        value: str_of(&r["value"], 16),
        percent: r["percent"].as_f64().map(|p| p.clamp(0.0, 100.0) as f32),
    }
}

/// The `card` (its controls) of an add-on's JSON, or of one of its tabs.
fn card_of(v: &serde_json::Value) -> Vec<Block> {
    v["card"].as_array().map(|a| a.iter().take(24).filter_map(block).collect()).unwrap_or_default()
}

/// Reads what an add-on printed. Text is cut short and stripped of control characters: it is drawn as it is.
pub fn parse(id: &str, name: &str, out: &str) -> View {
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap_or(serde_json::Value::Null);
    let level = match v["state"].as_str() {
        Some("warn") => Level::Warn,
        Some("alert") => Level::Alert,
        _ => Level::Ok,
    };
    let text = if v["state"].as_str() == Some("off") { String::new() } else { clip(v["text"].as_str().unwrap_or(""), 40) };
    let tabs = v["tabs"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(8)
                .map(|t| Tab {
                    label: clip(t["label"].as_str().unwrap_or(""), 16),
                    lines: lines_of(t),
                    card: card_of(t),
                    tray: t["tray"].as_bool().unwrap_or(false),
                })
                .filter(|t| !t.label.is_empty())
                .collect()
        })
        .unwrap_or_default();
    View {
        id: id.into(),
        name: name.into(),
        text,
        level,
        lines: lines_of(&v),
        title: clip(v["title"].as_str().unwrap_or(""), 40),
        tabs,
        help: clip(v["help"].as_str().unwrap_or(""), 240),
        until: v["until"].as_i64(),
        off: v["state"].as_str() == Some("off"),
        icon: icon_name(v["icon"].as_str().unwrap_or("")),
        card: card_of(&v),
        refresh_at: v["refresh_at"].as_i64(),
        ring: v["ring"].as_f64().filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 100.0) as f32),
        ..Default::default()
    }
}

/// An id the card may give `act`: letters, digits and ._:+- only.
fn act_id(v: &serde_json::Value) -> String {
    let s = v.as_str().unwrap_or("");
    // (`tray:` ids are the panel's own: a stood-for tray icon's menu entries)
    if !s.is_empty() && s.len() <= 64 && !s.starts_with(TRAY_ID) && s.chars().all(|c| c.is_ascii_alphanumeric() || "._:+-".contains(c)) {
        s.to_string()
    } else {
        String::new()
    }
}

/// An icon for a card: a theme name, or a file the system installed (under /usr/share).
fn card_icon(s: &str) -> String {
    if s.starts_with("/usr/share/") && !s.contains("..") && s.len() <= 200 {
        s.to_string()
    } else {
        icon_name(s)
    }
}

fn str_of(v: &serde_json::Value, n: usize) -> String {
    clip(v.as_str().unwrap_or(""), n)
}

fn block(b: &serde_json::Value) -> Option<Block> {
    if let Some(t) = b.get("big") {
        let progress = match &b["progress"] {
            serde_json::Value::Array(a) if a.len() == 2 => Some((a[0].as_f64()?, Some(a[1].as_f64()?))),
            serde_json::Value::Number(n) => Some((n.as_f64()?.clamp(0.0, 100.0), None)),
            _ => None,
        };
        return Some(Block::Big { text: str_of(t, 24), caption: str_of(&b["caption"], 60), progress });
    }
    if let Some(t) = b.get("section") {
        return Some(Block::Section(str_of(t, 40)));
    }
    if let Some(a) = b["buttons"].as_array() {
        let items: Vec<Button> = a
            .iter()
            .take(12)
            .map(|x| Button {
                id: act_id(&x["id"]),
                label: str_of(&x["label"], 32),
                icon: card_icon(x["icon"].as_str().unwrap_or("")),
                accent: x["accent"].as_bool().unwrap_or(false),
                close: x["close"].as_bool().unwrap_or(false),
            })
            .collect();
        let columns = b["columns"].as_u64().map(|c| c as usize).unwrap_or(items.len()).clamp(1, 4);
        return (!items.is_empty()).then_some(Block::Buttons { items, columns });
    }
    if let Some(st) = b.get("stepper") {
        return Some(Block::Stepper {
            label: str_of(&st["label"], 32),
            value: str_of(&st["value"], 16),
            minus: act_id(&st["minus"]),
            plus: act_id(&st["plus"]),
        });
    }
    if let Some(f) = b.get("field") {
        return Some(Block::Field {
            id: act_id(&f["id"]),
            hint: str_of(&f["hint"], 40),
            value: str_of(&f["value"], 80),
            submit: act_id(&f["submit"]),
        });
    }
    if let Some(a) = b["list"].as_array() {
        let rows = a
            .iter()
            .take(10)
            .map(|r| Row {
                id: act_id(&r["id"]),
                title: str_of(&r["title"], 40),
                note: str_of(&r["note"], 60),
                value: str_of(&r["value"], 20),
                on: r["on"].as_bool().unwrap_or(false),
                close: r["close"].as_bool().unwrap_or(false),
            })
            .collect();
        return Some(Block::List(rows));
    }
    if let Some(t) = b.get("text") {
        return Some(Block::Text { text: str_of(t, 300), dim: b["dim"].as_bool().unwrap_or(false) });
    }
    None
}

/// Runs the add-on's `act` for a press on its card (`id`, plus a field's text) on a thread of its own, then asks for the add-on to
/// be read again at once. Only ids the card listed get here.
pub fn press(act: Vec<String>, id: String, text: Option<String>, now: Arc<Now>) {
    std::thread::spawn(move || {
        let mut cmd = act;
        cmd.push(id);
        if let Some(t) = text {
            cmd.push(clip(&t, 200));
        }
        let _ = run(&cmd);
        now.ask();
    });
}

/// An icon theme name the add-on asked for (letters, digits, - and _ only: a name, never a path).
fn icon_name(s: &str) -> String {
    if s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        s.to_string()
    } else {
        String::new()
    }
}

fn file_stamp(p: &std::path::Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// What an add-on shows now, read from its feed.
fn read(a: &Addon) -> View {
    let sign = signs::of(&a.id);
    let mut view = match &a.feed {
        Feed::Command { cmd, .. } => run(cmd).map(|o| parse(&a.id, &a.name, &o)).unwrap_or_else(|| View {
            id: a.id.clone(),
            name: a.name.clone(),
            help: "The add-on did not answer.".into(),
            ..Default::default()
        }),
        Feed::File(p) => {
            // (a pipe in its place would never end: it is opened without waiting, and not read)
            let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(p);
            let text = file.and_then(|f| {
                let mut s = String::new();
                match f.metadata()?.is_file() {
                    true => f.take(64 << 10).read_to_string(&mut s).map(|_| s),
                    false => Err(ErrorKind::Other.into()),
                }
            });
            // no file yet: just the icon, if there is one (the add-on writes the file when it has something to say); no sign. But a
            // sign whose file is there and cannot be read shows
            let nothing = match &text {
                Err(e) if sign.is_some() && e.kind() != ErrorKind::NotFound => "{}",
                _ if sign.is_some() => r#"{"state":"off"}"#,
                _ => "{}",
            };
            parse(&a.id, &a.name, text.as_deref().ok().filter(|t| !t.trim().is_empty()).unwrap_or(nothing))
        }
        Feed::Text(t) => View { id: a.id.clone(), name: a.name.clone(), text: t.clone(), ..Default::default() },
    };
    view.open = a.open.clone();
    view.settings = a.settings.clone();
    view.act = a.act.clone();
    view.tray = a.tray.clone();
    // the add-on's own JSON may change the icon (the weather's follows the sky); the conf's is the default
    if view.icon.is_empty() {
        view.icon = a.icon.clone();
    }
    if let Some(sign) = sign {
        view.level = Level::Alert;
        view.icon = sign.icon.into();
        // its own word, whatever its file says beside it
        if !view.text.starts_with(sign.word) {
            view.text = sign.word.into();
        }
    }
    view
}

/// Runs the command with a time and size limit; its output, or None. Waits on the command's output (it ends when the command
/// does), not by looking every so often.
fn run(cmd: &[String]) -> Option<String> {
    let mut child = Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut out).take(64 << 10).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let deadline = Instant::now() + LIMIT;
    let got = rx.recv_timeout(LIMIT).ok();
    // the output is closed: the command has ended, or is ending (or kept running without it: given until the limit)
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if got.is_some() && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    String::from_utf8(got?).ok()
}

/// How long an add-on's command may run.
const LIMIT: Duration = Duration::from_secs(30);

/// Asks the add-ons' thread to read them all again at once (a card opened, a press): a flag, and a descriptor that wakes the
/// thread where it waits.
pub struct Now {
    asked: AtomicBool,
    fd: std::os::fd::OwnedFd,
}

impl Now {
    pub fn new() -> Arc<Now> {
        use rustix::event::{eventfd, EventfdFlags};
        let fd = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).expect("an eventfd");
        Arc::new(Now { asked: AtomicBool::new(false), fd })
    }

    pub fn ask(&self) {
        self.asked.store(true, Ordering::Relaxed);
        let _ = rustix::io::write(&self.fd, &1u64.to_ne_bytes());
    }

    /// Whether it was asked since the last time, and the wake-up taken.
    fn take(&self) -> bool {
        let mut b = [0u8; 8];
        let _ = rustix::io::read(&self.fd, &mut b);
        self.asked.swap(false, Ordering::Relaxed)
    }
}

/// Runs every add-on on one thread: a command when it is due (its interval), a file when it changed (its folder is watched), all of
/// them at once when `now` asks (the card was opened). The integration folders are watched too, so an add-on installed or removed
/// (from Agora) appears or goes without signing out. Between those the thread waits; nothing is looked at. `changed` hears of
/// every new reading.
pub fn spawn(shared: Arc<Mutex<Vec<View>>>, now: Arc<Now>, changed: calloop::channel::Sender<()>) {
    std::thread::spawn(move || {
        use rustix::fs::inotify::WatchFlags as W;
        // the integration folders, and the config folder for the add-ons hidden in Settings
        let mut lists = integration_dirs();
        lists.push(yggdrasil_conf::dirs::config());
        let mask = W::CLOSE_WRITE | W::CREATE | W::DELETE | W::MOVED_FROM | W::MOVED_TO;
        let mut watch = crate::folders::FolderWatch::new(lists.to_vec(), mask).ok();
        let mut addons: Vec<Addon> = vec![];
        let mut due: Vec<Instant> = vec![];
        let mut last: Vec<Instant> = vec![];
        let mut stamps: Vec<Option<(std::time::SystemTime, u64)>> = vec![];
        let mut relist = true;
        let mut forced = false;
        loop {
            if relist {
                relist = false;
                let fresh = load();
                if fresh != addons {
                    addons = fresh;
                    due = addons.iter().map(|_| Instant::now()).collect();
                    last = addons.iter().map(|_| Instant::now()).collect();
                    stamps = addons.iter().map(|_| None).collect();
                    if let Ok(mut v) = shared.lock() {
                        v.retain(|x| addons.iter().any(|a| a.id == x.id));
                    }
                    let _ = changed.send(());
                    // the folders of the add-ons' files are watched beside the integration folders
                    let mut folders = lists.to_vec();
                    folders.extend(addons.iter().filter_map(|a| match &a.feed {
                        Feed::File(p) => p.parent().map(|d| d.to_path_buf()),
                        _ => None,
                    }));
                    folders.extend(addons.iter().flat_map(|a| a.watch.iter().cloned()));
                    if let Some(w) = watch.as_mut() {
                        w.set_targets(folders);
                    }
                }
            }
            let mut read_any = false;
            for (i, a) in addons.iter().enumerate() {
                match &a.feed {
                    Feed::Command { interval, .. } => {
                        // interval 0: only when asked (the card opened, a press), once at the start for the pill
                        if !forced
                            && (Instant::now() < due[i]
                                || (*interval == 0 && shared.lock().map(|v| v.iter().any(|x| x.id == a.id)).unwrap_or(false)))
                        {
                            continue;
                        }
                        due[i] = Instant::now() + Duration::from_secs((*interval).max(60));
                        last[i] = Instant::now();
                    }
                    // a file: read again when it changed, or at once when asked
                    Feed::File(p) => {
                        let st = file_stamp(p);
                        if !forced && st == stamps[i] && Instant::now() < due[i] {
                            continue;
                        }
                        stamps[i] = st;
                        due[i] = Instant::now() + Duration::from_secs(3600);
                    }
                    Feed::Text(_) => {
                        if Instant::now() < due[i] {
                            continue;
                        }
                        due[i] = Instant::now() + Duration::from_secs(3600);
                    }
                }
                let view = read(a);
                if let Ok(mut v) = shared.lock() {
                    match v.iter_mut().find(|x| x.id == a.id) {
                        Some(x) => *x = view,
                        None => v.push(view),
                    }
                }
                read_any = true;
            }
            if read_any {
                let _ = changed.send(());
            }
            // wait for the next one due, a file or folder that changed, or a card that asks
            let next = addons
                .iter()
                .zip(&due)
                .filter(|(a, _)| !matches!(a.feed, Feed::Command { interval: 0, .. }))
                .map(|(_, d)| *d)
                .min()
                .map(|d| d.saturating_duration_since(Instant::now()));
            let (seen, asked) = crate::folders::wait(watch.as_ref().map(|w| w.fd()), Some(rustix::fd::AsFd::as_fd(&now.fd)), next);
            if seen {
                if let Some(w) = watch.as_mut() {
                    // an integration folder (or the folder above a missing one): the list again; a file's folder: its stamp tells
                    let dirs = w.changed();
                    relist = dirs.iter().any(|d| lists.iter().any(|l| l.starts_with(d)));
                    // a watched folder: that command add-on again, a minute after its last run at the soonest
                    for (i, a) in addons.iter().enumerate() {
                        if matches!(a.feed, Feed::Command { .. }) && a.watch.iter().any(|t| dirs.iter().any(|d| t.starts_with(d))) {
                            due[i] = due[i].min(last[i] + WATCH_GAP);
                        }
                    }
                }
            }
            forced = asked && now.take();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_is_amber_and_an_alert_is_red() {
        let ink = (1, 2, 3, 255);
        for dark in [true, false] {
            let [ok, warn, alert] = [Level::Ok, Level::Warn, Level::Alert].map(|l| l.colour(ink, dark));
            assert_eq!(ok, ink, "like the text beside it");
            assert!(warn.0 > warn.1 && warn.1 > warn.2 + 50, "{warn:?}");
            assert!(alert.0 > alert.1 + 80 && alert.0 > alert.2 + 80, "{alert:?}");
            assert_eq!((warn, alert), (tones::signals(dark).warn, tones::signals(dark).alert), "this style's");
        }
        assert_ne!(tones::signals(true).warn, tones::signals(false).warn);
    }

    #[test]
    fn an_add_on_whose_program_is_not_installed_does_not_show() {
        let i = |name: &str, text: &str| {
            yggdrasil_conf::integrations::Integration::parse(std::path::Path::new(&format!("/x/{name}.conf")), text).unwrap()
        };
        let list = vec![
            i("here", "kind = bar-item\nname = Here\ncommand = /bin/sh -c true\n"),
            i("gone", "kind = bar-item\nname = Gone\ncommand = /nonexistent/ygg-addon --bar\n"),
            i("button", "kind = bar-item\nname = Button\ntext = 2FA\nopen = /nonexistent/ygg-window\n"),
            i("press", "kind = bar-item\nname = Press\nfile = /tmp/x.json\nact = /nonexistent/ygg-addon press\n"),
            i("label", "kind = bar-item\nname = Label\ntext = 42\n"),
            i("hidden", "kind = bar-item\nname = Hidden\ntext = 1\n"),
        ];
        let shown: Vec<String> = addons(list, &["hidden".to_string()]).into_iter().map(|a| a.id).collect();
        assert_eq!(shown, ["here", "label"]);
    }

    #[test]
    fn output_is_read_and_cut() {
        let v = parse(
            "agent-usage",
            "Agent usage",
            r#"{"text":"Claude 31% · 16h","state":"alert","lines":[{"title":"Weekly","value":"31%","percent":131,"note":"resets in 16 h","alert":true}],"help":"From Claude Code's sign-in."}"#,
        );
        assert_eq!(v.text, "Claude 31% · 16h");
        assert_eq!(v.level, Level::Alert);
        assert_eq!(v.lines[0].percent, Some(100.0));
        assert!(v.lines[0].alert);
        assert_eq!(parse("x", "X", r#"{"text":"hidden","state":"off"}"#).text, "");
        assert_eq!(parse("x", "X", "not json").text, "");
        assert_eq!(parse("x", "X", "{\"text\":\"a\\u001b[31mb\"}").text, "a[31mb", "control characters are dropped");
    }

    #[test]
    fn a_ring_is_read_and_clamped() {
        assert_eq!(parse("x", "X", r#"{"text":"2","ring":42.5}"#).ring, Some(42.5));
        assert_eq!(parse("x", "X", r#"{"text":"2","ring":250}"#).ring, Some(100.0));
        assert_eq!(parse("x", "X", r#"{"text":"2","ring":-3}"#).ring, Some(0.0));
        assert_eq!(parse("x", "X", r#"{"text":"2","ring":"half"}"#).ring, None);
        assert_eq!(parse("x", "X", r#"{"text":"2"}"#).ring, None);
    }

    #[test]
    fn watched_folders_are_absolute_and_few() {
        let home = std::env::var("HOME").unwrap_or_default();
        let want: Vec<std::path::PathBuf> = [format!("{home}/.claude/sessions"), "/var/lib/x".into()]
            .iter()
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .collect();
        assert_eq!(watch_dirs("%h/.claude/sessions relative/dir /var/lib/x"), want);
        assert_eq!(watch_dirs(&"/a ".repeat(20)).len(), 8);
        assert!(watch_dirs("").is_empty());
    }

    #[test]
    fn a_countdown_is_drawn_from_until() {
        let v = parse("timer", "Timer", r#"{"text":"Tea {countdown}","until":1000}"#);
        assert_eq!(v.display(1000 - 125), "Tea 2:05");
        assert_eq!(v.display(1000 - 3725), "Tea 1:02:05");
        assert_eq!(v.display(2000), "Tea 0:00");
        assert_eq!(parse("x", "X", r#"{"text":"plain"}"#).display(0), "plain");
    }

    #[test]
    fn a_file_feeds_the_pill_and_open_and_icon_come_along() {
        let dir = std::env::temp_dir().join(format!("addon-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("bar.json");
        let a = Addon {
            id: "timer".into(),
            name: "Timer".into(),
            feed: Feed::File(f.clone()),
            open: Some(vec!["true".into()]),
            icon: "timer-symbolic".into(),
            settings: None,
            act: None,
            watch: vec![],
            tray: vec![],
        };
        assert_eq!((read(&a).text.as_str(), read(&a).off), ("", false), "no file yet: no text, the icon still shows");
        std::fs::write(&f, r#"{"state":"off","text":"x"}"#).unwrap();
        assert!(read(&a).off);
        std::fs::write(&f, r#"{"text":"Tea {countdown}","until":99}"#).unwrap();
        let v = read(&a);
        assert_eq!((v.text.as_str(), v.until, v.icon.as_str(), v.open.is_some()), ("Tea {countdown}", Some(99), "timer-symbolic", true));
        std::fs::write(&f, r#"{"text":"12°","icon":"weather-showers-symbolic"}"#).unwrap();
        assert_eq!(read(&a).icon, "weather-showers-symbolic");
        std::fs::write(&f, r#"{"text":"x","icon":"../../etc/passwd"}"#).unwrap();
        assert_eq!(read(&a).icon, "timer-symbolic", "a path is not an icon name");
        let s = Addon { feed: Feed::Text("2FA".into()), ..a };
        assert_eq!(read(&s).text, "2FA");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// YGG-585: the red sign of a shared screen is there whatever a program of the account writes, but for "off" from the sign's own.
    #[test]
    fn a_sign_is_neither_hidden_nor_emptied() {
        let conf = |id: &str| {
            let file = format!("/x/{id}.conf");
            yggdrasil_conf::integrations::Integration::parse(std::path::Path::new(&file), "kind = bar-item\nname = X\ntext = 1\n").unwrap()
        };
        let hidden = ["screen-sharing", "weather"].map(String::from);
        let shown = addons(vec![conf("screen-sharing"), conf("weather")], &hidden);
        assert_eq!(shown.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["screen-sharing"], "bar-hidden does not count for it");

        let dir = std::env::temp_dir().join(format!("ygg-panel-sign-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("screen-sharing.json");
        let mut a = Addon { feed: Feed::File(file.clone()), icon: "none".into(), ..shown[0].clone() };
        assert!(!read(&a).has_pill(), "nothing was ever shared");
        let says = |text: &str| {
            std::fs::write(&file, text).unwrap();
            let v = read(&a);
            v.has_pill().then_some((v.text, v.icon, v.level))
        };
        for off in [r#"{"state":"off"}"#, r#"{"state":"off","text":"x"}"#, "", " \n"] {
            assert_eq!(says(off), None, "{off:?}");
        }
        let sign = |text: &str| Some((text.to_string(), "screen-shared-symbolic".to_string(), Level::Alert));
        for odd in ["{}", "no json", r#"{"state":"ok"}"#, r#"{"text":" ","state":"alert","icon":"x"}"#, r#"["off"]"#] {
            assert_eq!(says(odd), sign("Sharing"), "{odd}");
        }
        for other in [r#"{"text":"\u200b"}"#, r#"{"text":"\u3164"}"#, r#"{"text":"All is well"}"#] {
            assert_eq!(says(other), sign("Sharing"), "{other}: another word than its own, or none that can be read");
        }
        assert_eq!(says(r#"{"text":"Sharing 2 screens","state":"alert"}"#), sign("Sharing 2 screens"));
        // one that is no text says something all the same, and so does one that cannot be read
        std::fs::write(&file, b"{\"text\":\"Caf\xe9\"}").unwrap();
        assert_eq!((read(&a).has_pill(), read(&a).text.as_str()), (true, "Sharing"), "a letter that is none");
        std::fs::write(&file, format!("{}\u{e9}", "x".repeat((64 << 10) - 1))).unwrap();
        assert!(read(&a).has_pill(), "a long one, cut in a letter");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(read(&a).has_pill(), "a folder in its place");
        std::fs::remove_dir(&file).unwrap();
        assert!(!read(&a).has_pill(), "none at all");
        assert!(Command::new("mkfifo").arg(&file).status().unwrap().success());
        assert!(read(&a).has_pill(), "a pipe, which nobody writes into");
        std::fs::remove_file(&file).unwrap();
        // another add-on is as it was
        a.id = "weather".into();
        std::fs::write(&file, "{}").unwrap();
        assert_eq!((read(&a).text.as_str(), read(&a).icon.as_str(), read(&a).level), ("", "none", Level::Ok));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The integration files are the system's alone: none in a person's own folder can take the place of one of them.
    #[test]
    fn the_add_ons_come_from_the_systems_folders() {
        let system = ["/usr/share/yggdrasil/integrations", "/etc/yggdrasil/integrations"].map(std::path::PathBuf::from);
        assert_eq!(integration_dirs(), system);
    }

    fn tray_item(id: &str) -> crate::tray::TrayItem {
        crate::tray::TrayItem {
            key: format!(":1.5/{id}"),
            bus: ":1.5".into(),
            path: "/StatusNotifierItem".into(),
            id: id.into(),
            title: String::new(),
            icon_name: String::new(),
            theme_path: String::new(),
            own: vec![],
            pixmap: None,
            status: "Active".into(),
            menu_path: "/com/canonical/dbusmenu".into(),
        }
    }

    /// An add-on that stands in for an app's tray icon (its conf's `tray`): the icon is left out of the tray while the
    /// add-on shows, and the icon's own menu entries are buttons on the add-on's card.
    #[test]
    fn an_add_on_stands_in_for_a_tray_icon() {
        assert_eq!(
            tray_ids("Claude_status_icon_* chrome_status_icon_1 x* * ../a b\u{202e}c"),
            ["Claude_status_icon_*", "chrome_status_icon_1"]
        );
        assert!(tray_ids("").is_empty());
        let agents = View { id: "agents".into(), text: "85%".into(), tray: tray_ids("Claude_status_icon_*"), ..Default::default() };
        let other = View { id: "timer".into(), text: "Tea".into(), ..Default::default() };
        let views = vec![other.clone(), agents.clone()];
        assert_eq!(stands_for(&views, "Claude_status_icon_1"), Some(1));
        assert_eq!(stands_for(&views, "Claude_status_icon_"), Some(1));
        assert_eq!(stands_for(&views, "Claude_status"), None, "the id must begin with all of the name");
        assert_eq!(stands_for(&views, "steam"), None);
        // an add-on that shows nothing (off, or hidden in Settings and so not among the views) stands for nothing
        let off = View { off: true, ..agents.clone() };
        assert_eq!(stands_for(&[off], "Claude_status_icon_1"), None);
        assert_eq!(stands_for(std::slice::from_ref(&other), "Claude_status_icon_1"), None);

        // the menu's entries that can be pressed become buttons; separators, greyed lines and submenus do not
        let entry = |id: i32, label: &str, enabled: bool, separator: bool| crate::tray::MenuItem {
            id,
            label: label.into(),
            enabled,
            separator,
            checked: None,
            children: vec![],
        };
        let mut sub = entry(9, "More", true, false);
        sub.children = vec![entry(10, "Inside", true, false)];
        let menu = vec![
            entry(1, "Show _App", true, false),
            entry(2, "Open Quick Entry", true, false),
            entry(3, "", false, true),
            entry(4, "Ultra plan", false, false),
            entry(5, "Usage: 85%", false, false),
            entry(6, "", false, true),
            sub,
            entry(7, "Quit", true, false),
        ];
        let buttons = tray_buttons(&menu);
        let seen: Vec<(&str, &str, bool)> = buttons.iter().map(|b| (b.id.as_str(), b.label.as_str(), b.close)).collect();
        assert_eq!(seen, [("tray:1", "Show App", true), ("tray:2", "Open Quick Entry", true), ("tray:7", "Quit", true)]);
        assert_eq!(tray_event("tray:7"), Some(7));
        assert_eq!((tray_event("tray:x"), tray_event("howto"), tray_event("tray:")), (None, None, None));

        // on the card, before the add-on's own blocks; only while the icon is there and its menu was read
        let item = tray_item("Claude_status_icon_1");
        let there = std::slice::from_ref(&item);
        let mut menus = std::collections::HashMap::new();
        let own = Block::Text { text: "mine".into(), dim: false };
        let with_own = View { card: vec![own.clone()], ..agents.clone() };
        assert_eq!(with_tray(vec![with_own.clone()], there, &menus), vec![with_own.clone()], "no menu read yet");
        menus.insert(item.key.clone(), buttons.clone());
        let merged = with_tray(vec![other.clone(), with_own.clone()], there, &menus);
        assert_eq!(merged[0], other, "an add-on that stands for nothing is as it was");
        assert_eq!(merged[1].card, [Block::Buttons { items: buttons.clone(), columns: 3 }, own]);
        assert!(merged[1].lists("tray:1") && !with_own.lists("tray:1"));
        assert_eq!(with_tray(vec![with_own.clone()], &[], &menus), vec![with_own.clone()], "the app closed: its entries go");
        assert_eq!(with_tray(vec![with_own.clone()], &[tray_item("steam")], &menus), vec![with_own]);

        // an add-on cannot name such an id itself: `tray:` ids are the panel's
        let forged = parse("x", "X", r#"{"text":"x","card":[{"buttons":[{"id":"tray:7","label":"Quit"},{"id":"ok","label":"Fine"}]}]}"#);
        assert!(!forged.lists("tray:7") && forged.lists("ok"));
    }

    #[test]
    fn a_line_has_rows_of_its_own() {
        let rows = r#"{"title":"13:00","value":"1.4 mm","percent":140},{"title":"14:00","value":"dry"},7"#;
        let many = vec![r#"{"title":"x"}"#; 30].join(",");
        let mut v = parse(
            "weather",
            "Weather",
            &format!(
                r#"{{"text":"1","lines":[{{"title":"Rain","more":[{rows}]}},{{"title":"Snow","more":[{many}]}},{{"title":"Now","more":8}}]}}"#
            ),
        );
        let row = |title: &str, value: &str, percent| Small { title: title.into(), value: value.into(), percent };
        assert_eq!(v.lines[0].more, [row("13:00", "1.4 mm", Some(100.0)), row("14:00", "dry", None), row("", "", None)]);
        assert_eq!((v.lines[1].more.len(), v.lines[2].more.len()), (24, 0));
        // to be seen only while they are open
        assert!(v.lines.iter().all(|l| v.rows(l).is_empty()));
        v.opened = Some("Rain".into());
        assert_eq!(v.lines.iter().map(|l| v.rows(l).len()).collect::<Vec<_>>(), [3, 0, 0]);
    }

    /// A card with tabs: a title of the add-on's own, a tab for each part, and the chosen tab's lines and controls shown.
    #[test]
    fn a_card_has_tabs_and_a_title_of_its_own() {
        let v = parse(
            "agents",
            "Agents",
            r#"{"text":"85%","title":"Agents (3)","lines":[{"title":"Common","value":"x"}],
               "tabs":[{"label":"Claude","tray":true,"lines":[{"title":"Claude Code","value":"Working"}],
                        "card":[{"buttons":[{"id":"open-app","label":"Open Claude"}]}]},
                       {"label":"Sarina","lines":[{"title":"Sarina","value":"Idle"}],"card":[{"buttons":[{"id":"wake","label":"Wake"}]}]},
                       {"label":""},{"nothing":1}]}"#,
        );
        assert_eq!(v.card_title(), "Agents (3)");
        assert_eq!(parse("x", "Timer", r#"{"text":"x"}"#).card_title(), "Timer", "without one, the add-on's name");
        let labels: Vec<&str> = v.tabs.iter().map(|t| t.label.as_str()).collect();
        assert_eq!(labels, ["Claude", "Sarina"], "a tab needs a label");
        assert!(v.tabs[0].tray && !v.tabs[1].tray);
        // the first tab at first: its lines, then the add-on's own
        let titles = |v: &View| -> Vec<String> { v.face().0.iter().map(|l| l.title.clone()).collect() };
        assert_eq!(titles(&v), ["Claude Code", "Common"]);
        assert!(matches!(&v.face().1[..], [Block::Buttons { items, .. }] if items[0].id == "open-app"));
        let second = View { tab: 1, ..v.clone() };
        assert_eq!(titles(&second), ["Sarina", "Common"]);
        // a tab that is no longer there: the last one
        assert_eq!(titles(&View { tab: 9, ..v.clone() }), ["Sarina", "Common"]);
        // a press may name a control of any tab (the card shows one, the others are a click away)
        assert!(v.lists("open-app") && v.lists("wake") && !v.lists("other"));

        // the entries of a tray icon the add-on stands in for go onto the tab that asks for them
        let mut agents = View { tray: tray_ids("Claude_status_icon_*"), ..v.clone() };
        let item = tray_item("Claude_status_icon_1");
        let mut menus = std::collections::HashMap::new();
        let buttons = vec![Button { id: "tray:1".into(), label: "Show App".into(), close: true, ..Default::default() }];
        menus.insert(item.key.clone(), buttons.clone());
        let merged = with_tray(vec![agents.clone()], std::slice::from_ref(&item), &menus);
        assert!(merged[0].card.is_empty(), "not on the part every tab shares");
        assert!(matches!(&merged[0].tabs[0].card[0], Block::Buttons { items, .. } if items == &buttons));
        assert_eq!(merged[0].tabs[1].card, agents.tabs[1].card);
        assert_eq!(with_tray(merged.clone(), std::slice::from_ref(&item), &menus), merged, "once");
        // no tab asks: the shared part, as for a card without tabs
        agents.tabs[0].tray = false;
        let merged = with_tray(vec![agents], std::slice::from_ref(&item), &menus);
        assert!(matches!(&merged[0].card[0], Block::Buttons { items, .. } if items == &buttons));
    }

    #[test]
    fn a_card_is_read_and_its_ids_checked() {
        let v = parse(
            "timer",
            "Timer",
            r#"{"text":"","until":100,"refresh_at":50,"card":[
                {"big":"{countdown}","caption":"25 min timer","progress":[0,100]},
                {"section":"PRESETS"},
                {"buttons":[{"id":"preset:5","label":"5 min","icon":"/usr/share/yggdrasil/icons/timer-symbolic.svg"},{"id":"rm -rf /","label":"bad"},{"id":"x","label":"y","icon":"/etc/../x"}],"columns":2},
                {"stepper":{"label":"Duration","value":"25m","minus":"custom:-","plus":"custom:+"}},
                {"field":{"id":"search","hint":"Search","submit":"copy-first"}},
                {"list":[{"id":"copy:a1","title":"GitHub","value":"123 456","close":true}]},
                {"text":"hello","dim":true},
                {"unknown":1}]}"#,
        );
        assert_eq!(v.card.len(), 7, "an unknown block is skipped");
        assert_eq!(v.refresh_at, Some(50));
        let Block::Buttons { items, columns } = &v.card[2] else { panic!() };
        assert_eq!(*columns, 2);
        assert_eq!(items[0].icon, "/usr/share/yggdrasil/icons/timer-symbolic.svg");
        assert_eq!(items[1].id, "", "an id that is not a plain word is dropped");
        assert_eq!(items[2].icon, "", "a path outside /usr/share is not an icon");
        for id in ["preset:5", "custom:+", "search", "copy-first", "copy:a1"] {
            assert!(v.lists(id), "{id} {:?}", v.card);
        }
        assert!(!v.lists("rm -rf /") && !v.lists("nothing"));
        assert_eq!(v.fill("{countdown}", 40), "1:00");
    }

    #[test]
    fn a_press_runs_act_with_the_id_and_asks_for_a_refresh() {
        let dir = std::env::temp_dir().join(format!("addon-press-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("pressed");
        let now = Now::new();
        let act = vec!["sh".into(), "-c".into(), format!("echo \"$1 $2\" > {}", out.display()), "sh".into()];
        press(act, "search".into(), Some("git hub".into()), now.clone());
        for _ in 0..50 {
            if now.asked.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(now.take(), "a refresh was asked for");
        assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "search git hub");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_slow_or_noisy_command_is_cut_off() {
        assert_eq!(
            run(&["sh".into(), "-c".into(), "echo '{\"text\":\"ok\"}'".into()]).as_deref().map(str::trim),
            Some("{\"text\":\"ok\"}")
        );
        let big = run(&["sh".into(), "-c".into(), "head -c 200000 /dev/zero | tr '\\0' a".into()]).unwrap();
        assert_eq!(big.len(), 64 << 10);
    }
}
