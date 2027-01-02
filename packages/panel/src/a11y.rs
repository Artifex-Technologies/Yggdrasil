//! The panel for screen readers: the bar, the dock, the pop-ups and the notification list as an AT-SPI tree (through AccessKit),
//! so Orca (or any AT-SPI reader) can read them and press their buttons. The panel draws its own pixels, so none of this exists
//! unless we describe it: this module turns what the panel knows (its model and the clickable areas of each surface) into nodes.
//!
//! `tree()` is a pure function of the model and the hit areas, tested without a display. `A11y` owns the connection: it hands
//! the tree to the accessibility bus and turns a reader's "click" back into the same `shell::Action` a real click would send.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use accesskit::{
    Action as AkAction, ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Live, Node, NodeId, Role, TreeId, TreeInfo,
    TreeUpdate,
};

use crate::apps::App;
use crate::centre::CAct;
use crate::fylgja::{self, FAct};
use crate::notify::{NAct, On};
use crate::reminders::{self, Act};
use crate::shell::{self, Action, Hit, Model, StartAct, StartFocus};
use crate::startmenu::{self, StartState};
use crate::told;

/// Which surface a list of hit areas belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Bar,
    Dock,
    /// The Windows-style layout's taskbar (it stands in for the bar and the dock).
    Taskbar,
    Toasts,
    /// The Windows-style layout's notification centre, while it is open (centre.rs).
    Centre,
    /// The Windows-style layout's quick settings, while it is open (quick.rs).
    Quick,
}

/// The menu open in a pop-up (an app's tray menu, a dock app's, the taskbar's), for a reader: its name, its key (as the tray
/// pop-up keys its menus) and the entries at the level shown.
pub struct MenuView<'a> {
    pub name: String,
    pub key: &'a str,
    pub items: &'a [crate::tray::MenuItem],
    /// The entry that the keys have reached.
    pub focus: Option<i32>,
}

/// What a reader hears of the arrow of a bar: how many items are behind it, how many of them ask for attention (its dot), and whether
/// its list is open. The model does not know it, each bar folds for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrow {
    pub items: usize,
    pub alerts: usize,
    pub open: bool,
}

pub const ROOT: NodeId = NodeId(1);
const BAR: NodeId = NodeId(2);
const DOCK: NodeId = NodeId(3);
const TOASTS: NodeId = NodeId(4);
const LIST: NodeId = NodeId(5);
const WALLPAPERS: NodeId = NodeId(6);
const TASKBAR: NodeId = NodeId(7);
const MENU: NodeId = NodeId(8);
const CENTRE: NodeId = NodeId(9);
const QUICK: NodeId = NodeId(10);
const STATS: NodeId = NodeId(11);
const TODAY: NodeId = NodeId(16);
const LEAVING: NodeId = NodeId(12);
const LEFT: NodeId = NodeId(13);
const START: NodeId = NodeId(14);
const SEARCH: NodeId = NodeId(15);
/// The kept notifications' own nodes, and those of what can be pressed on them: a question's buttons, the caret of a row in the open
/// list.
fn kept_id(id: u32) -> NodeId {
    NodeId(0x2_0000_0000 + u64::from(id))
}
fn kept_part_id(m: &Model, id: u32, on: On) -> Option<NodeId> {
    let i = match on {
        On::Button(i) => i,
        On::Caret => return Some(hashed(&format!("kept {id} caret"))),
        On::Reply => return Some(hashed(&format!("kept {id} reply"))),
        // (parts of the notification centre, which has its own: `A11y::on`)
        On::Row | On::Fold => return None,
    };
    let (name, about) = crate::notify::button_words(m.notifs.get(id)?, i)?;
    Some(button_id("kept", id, i, &name, &about))
}
/// How far a reader's step moves one of quick settings' sliders, in percent.
const SLIDER_STEP: i32 = 5;

/// What a reader says for an area: (role, name, extra description). None = not worth exposing.
pub fn describe(a: &Action, m: &Model) -> Option<(Role, String, String)> {
    let button = |name: String| Some((Role::Button, name, String::new()));
    match a {
        Action::Logo => button("Start menu".into()),
        // (the open menu is told whole, `say_start`)
        Action::Start(_) => None,
        // the Windows-style layout's date and time button holds the bell
        Action::Clock if m.conf.layout == yggdrasil_conf::DesktopLayout::Windows => {
            let n = m.notifs.unread_count();
            let unread = if n == 0 { "none unread".to_string() } else { format!("{n} unread") };
            let dnd = if m.conf.notify_dnd { ", Do not disturb on" } else { "" };
            let name = format!("Date and time, {}, {}; notifications, {unread}{dnd}", m.clock.replace('\n', " "), m.date);
            Some((Role::Button, name, "Opens the notification center".into()))
        }
        Action::Clock => Some((Role::Button, format!("Clock, {}", m.clock.replace('\n', " ")), "Opens the calendar".into())),
        Action::Centre(c) => {
            let (name, desc) = crate::centre::reader_words(c, m, m.now_secs.max(0) as u64)?;
            let role = match c {
                CAct::N(NAct::Reply(_)) => Role::TextInput,
                _ if inert(a) => Role::ListItem,
                _ => Role::Button,
            };
            Some((role, name, desc))
        }
        Action::Workspace(i) => button(format!("Desktop {}", i + 1)),
        Action::NewWorkspace => button("New desktop".into()),
        Action::Desktops => {
            let n = m.status.desktops.len().max(1);
            let name = format!("Desktop {} of {n}", m.status.current.min(n - 1) + 1);
            Some((Role::Button, name, "Opens the list of desktops".into()))
        }
        Action::Notch => button("Fylgja".into()),
        Action::NotchSection(i) => {
            button(crate::fylgja::SECTIONS.get(*i).map(|s| format!("Fylgja, {s}")).unwrap_or_else(|| "Fylgja section".into()))
        }
        Action::Network => button("Network".into()),
        Action::Bluetooth => button("Bluetooth".into()),
        Action::Vpn => Some((Role::Button, crate::vpn::shown(m)?.words(), "Opens Proton VPN".into())),
        Action::Addon(i) => {
            let a = m.addons.get(*i)?;
            Some((Role::Button, format!("{}, {}", a.name, a.words(m.now_secs)), "Opens its details".into()))
        }
        Action::Dock(id) => {
            let items = shell::dock_items(m);
            let it = items.iter().find(|i| &i.app_id == id)?;
            let state = if it.active {
                ", focused"
            } else if !it.wins.is_empty() {
                ", running"
            } else {
                ""
            };
            let whose = if it.guest.is_some() { ", Limbo guest" } else { "" };
            button(format!("{}{whose}{state}", it.name))
        }
        Action::DockWin(_, wi) => {
            let w = m.wins.get(*wi)?;
            button(format!(
                "Window: {}{}",
                if w.title.is_empty() { &w.app_id } else { &w.title },
                if w.active() { ", focused" } else { "" }
            ))
        }
        Action::ToastOpen(id) | Action::ToastCard(id) => {
            let n = m.notifs.get(*id)?;
            Some((Role::ListItem, format!("{}: {}", n.app, n.summary), n.body.clone()))
        }
        Action::ToastClose(_) => button("Dismiss notification".into()),
        Action::ToastReply(id) => {
            let n = m.notifs.get(*id)?;
            Some((Role::TextInput, format!("Reply to {}", n.app), n.reply_hint().to_string()))
        }
        Action::ToastSend(_) => button("Send reply".into()),
        Action::ToastButton(id, i) => {
            let (name, desc) = crate::notify::button_words(m.notifs.get(*id)?, *i)?;
            Some((Role::Button, name, desc))
        }
        Action::Notifications => {
            let n = m.notifs.unread_count();
            button(if n == 0 { "Notifications, none unread".to_string() } else { format!("Notifications, {n} unread") })
        }
        Action::Tray(key) => {
            let t = m.tray.iter().find(|t| &t.key == key)?;
            button(if t.title.is_empty() { t.id.clone() } else { t.title.clone() })
        }
        // `say_arrow` puts in how many
        Action::Fold => Some((Role::Button, "More items".into(), "Items that don't fit on the bar".into())),
        Action::QuickSettings => {
            let (vol, muted) = m.fylgja.snap.master.unwrap_or((100, false));
            let sound = if muted { "sound muted".to_string() } else { format!("volume {vol}%") };
            Some((Role::Button, "Quick settings".into(), format!("{}, {sound}", m.status.net.words())))
        }
        // a slider says its level; a reader moves it up and down (`tree`)
        Action::Quick(f) => {
            let (name, desc) = crate::quick::reader_words(f, m)?;
            let role = match f {
                crate::fylgja::FAct::Slide(_) => Role::Slider,
                _ if inert(a) => Role::ListItem,
                _ => Role::Button,
            };
            Some((role, name, desc))
        }
        Action::QuickPage(k, shown) => {
            let name = format!("Tiles, page {} of {}{}", k + 1, crate::quick::tile_pages(m), if *shown { ", shown" } else { "" });
            Some((Role::Button, name, String::new()))
        }
        Action::QuickBattery(_) => {
            let (pct, charging, _) = crate::quick::battery(m)?;
            let state = if charging { ", charging" } else { "" };
            Some((Role::Button, format!("Battery, {}%{state}", pct.round() as u32), "Opens quick settings".into()))
        }
        // listed from the model (`wallpaper_list`), the open menu (`menu_entries`), the countdown (`say_leaving`) and the open card
        // (told.rs), not from a surface's areas; a slider's step is only what a reader's Increment or Decrement sends
        Action::ConfirmNow
        | Action::ConfirmCancel
        | Action::Wallpaper(_)
        | Action::MenuEntry(..)
        | Action::SlideBy(..)
        | Action::SlideTo(..)
        | Action::Month(_)
        | Action::Card(_) => None,
    }
}

/// Whether a click there does nothing: a question beside its buttons, what quick settings show as in use. A reader reads it and
/// is offered no click.
fn inert(a: &Action) -> bool {
    matches!(a, Action::ToastCard(_) | Action::Centre(CAct::N(NAct::Row(_))) | Action::Quick(FAct::Quick(crate::quick::QAct::InUse(..))))
}

/// Says of a caret whether its row shows the whole text.
fn set_expanded(node: &mut Node, a: &Action, m: &Model) {
    if let Action::Centre(CAct::N(NAct::Whole(id))) = a {
        node.set_expanded(m.notifs.is_whole(*id) == Some(true));
    }
}

/// A slider at `level` percent, which a reader sets or moves a step up or down.
pub fn adjustable(level: u32) -> Node {
    let mut n = Node::new(Role::Slider);
    n.set_numeric_value(f64::from(level));
    n.set_min_numeric_value(0.0);
    n.set_max_numeric_value(100.0);
    n.set_numeric_value_step(f64::from(SLIDER_STEP));
    n.add_action(AkAction::SetValue);
    n.add_action(AkAction::Increment);
    n.add_action(AkAction::Decrement);
    n
}

/// A stable id for an area, from what it does (the same area keeps its id while the panel redraws).
pub fn id_of(a: &Action) -> NodeId {
    hashed(&format!("{a:?}"))
}

/// The id of a notification's button, from what a reader reads of it too: once its app changes that, it is another button, and a
/// reader's click on the one that was read finds nothing.
fn button_id(place: &str, id: u32, i: usize, name: &str, about: &str) -> NodeId {
    hashed(&format!("{place} {id} {i} {name} {about}"))
}

pub fn hashed(what: &str) -> NodeId {
    NodeId(hash(what) | (1 << 40))
}

/// A number that stands for `what`, the same one every time.
pub fn hash(what: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in what.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Says on the arrow's button what is behind it. It is the same button whatever comes and goes there.
fn say_arrow(update: &mut TreeUpdate, arrow: Arrow) {
    let Some((_, node)) = update.nodes.iter_mut().find(|(id, _)| *id == id_of(&Action::Fold)) else { return };
    let mut label = format!("{} more item{}", arrow.items, if arrow.items == 1 { "" } else { "s" });
    if arrow.alerts > 0 {
        label += &format!(", {} need{} attention", arrow.alerts, if arrow.alerts == 1 { "s" } else { "" });
    }
    node.set_label(label);
    node.set_toggled(if arrow.open { accesskit::Toggled::True } else { accesskit::Toggled::False });
}

/// The countdown before a restart, a shutdown or a sign-out: a question over everything else. The time left is told at once and again
/// as it gets short (`Live`), and the focus is on the button that Enter presses.
fn say_leaving(update: &mut TreeUpdate, table: &mut HashMap<u64, Action>, act: shell::PowerAct, left: u64) {
    let (title, about, line, at_once) = crate::confirm::reader_words(act, left);
    let mut time = Node::new(Role::Label);
    time.set_value(line); // (a label's text is its value)
    time.set_live(Live::Assertive);
    let mut kids = vec![LEFT];
    update.nodes.push((LEFT, time));
    for (name, action) in [("Cancel", Action::ConfirmCancel), (at_once, Action::ConfirmNow)] {
        let mut b = Node::new(Role::Button);
        b.set_label(name);
        b.add_action(AkAction::Click);
        let id = id_of(&action);
        kids.push(id);
        update.nodes.push((id, b));
        table.insert(id.0, action);
    }
    let mut card = Node::new(Role::AlertDialog);
    card.set_label(title);
    card.set_description(about);
    card.set_modal();
    card.set_children(kids);
    update.nodes.push((LEAVING, card));
    if let Some((_, root)) = update.nodes.iter_mut().find(|(id, _)| *id == ROOT) {
        root.push_child(LEAVING);
    }
    update.focus = id_of(&Action::ConfirmNow);
}

/// The open start menu for a reader, whole, also what is scrolled out of sight: the search field with what was typed, the pins and
/// the apps (or the favourites, the folders and the open folder's apps, or what was found), and the power choices once they are open.
/// The reader's focus is where the keys are.
fn say_start(update: &mut TreeUpdate, table: &mut HashMap<u64, Action>, m: &Model, st: &StartState, parts: &shell::StartParts) {
    struct Said<'a> {
        nodes: &'a mut Vec<(NodeId, Node)>,
        table: &'a mut HashMap<u64, Action>,
        kids: Vec<NodeId>,
    }
    impl Said<'_> {
        fn item(&mut self, id: NodeId, role: Role, name: &str, about: &str, act: StartAct, open: Option<bool>) {
            let mut n = Node::new(role);
            n.set_label(name);
            if !about.is_empty() {
                n.set_description(about);
            }
            if let Some(open) = open {
                n.set_expanded(open);
            }
            n.add_action(AkAction::Click);
            self.nodes.push((id, n));
            self.table.insert(id.0, Action::Start(act));
        }
        fn list(&mut self, role: Role, name: &str, kids: Vec<NodeId>) {
            let id = hashed(&format!("start list {name}"));
            let mut n = Node::new(role);
            n.set_label(name);
            n.set_children(kids);
            self.nodes.push((id, n));
            self.kids.push(id);
        }
        /// The same app can stand in two lists, so its node is told by the list too; one that stands twice in a list (a pin on top of all
        /// apps) is told once. Gives back a node for each of `apps`.
        fn apps(&mut self, name: &str, apps: &[&App]) -> Vec<NodeId> {
            let (mut ids, mut once) = (vec![], vec![]);
            for a in apps {
                let id = hashed(&format!("start {name} {}", a.id));
                if !ids.contains(&id) {
                    once.push(id);
                    let from = if a.from.is_empty() { String::new() } else { format!("From {}", a.from) };
                    self.item(id, Role::ListItem, &a.name, &from, StartAct::Launch(a.id.clone()), None);
                }
                ids.push(id);
            }
            self.list(Role::List, name, once);
            ids
        }
    }
    let mut said = Said { nodes: &mut update.nodes, table, kids: vec![SEARCH] };
    let found = shell::search_apps(&m.apps, &st.query);
    let mut field = Node::new(Role::SearchInput);
    field.set_label("Search apps");
    field.set_value(st.query.clone());
    if st.searching() {
        field.set_description(found.get(st.sel).map_or("No apps match".into(), |a| format!("Enter opens {}", a.name)));
    }
    said.nodes.push((SEARCH, field));
    let mut focus = Some(SEARCH);
    let mut at = |here: StartFocus, ids: &[NodeId], i: usize| {
        if st.focus == here {
            focus = ids.get(i).copied();
        }
    };
    if st.searching() {
        let ids = said.apps("Results", &found);
        // the first is told with the field, while it is typed in
        if st.sel > 0 {
            at(StartFocus::Search, &ids, st.sel);
        }
    } else if m.conf.start_theme != yggdrasil_conf::StartTheme::Folders {
        if parts.pin_cols > 0 {
            at(StartFocus::Pins, &said.apps("Pinned", &shell::pinned_apps(m)), st.pin_sel);
        }
        at(StartFocus::List, &said.apps("All apps", &startmenu::listed(m, parts)), st.sel);
    } else {
        let mut ids = said.apps("Favorites", &shell::pinned_apps(m));
        let folders = crate::apps::folders(&m.apps);
        let first = ids.len();
        for (i, (name, list)) in folders.iter().enumerate() {
            let id = hashed(&format!("start folder {name}"));
            let holds = if list.len() == 1 { "1 app".into() } else { format!("{} apps", list.len()) };
            said.item(id, Role::ListItem, name, &holds, StartAct::Folder(i), Some(st.cat == Some(i)));
            ids.push(id);
        }
        said.list(Role::List, "Folders", ids[first..].to_vec());
        at(StartFocus::List, &ids, st.sel);
        if let Some((name, list)) = st.cat.and_then(|c| folders.get(c)) {
            at(StartFocus::Sub, &said.apps(name, list), st.sub_sel);
        }
    }
    let power = hashed("start power");
    said.item(power, Role::Button, "Power", "Lock, sleep, log out, restart, or shut down", StartAct::TogglePower, Some(st.power_open));
    said.kids.push(power);
    if st.power_open {
        let mut ids = vec![];
        for (name, act) in shell::power_items(m) {
            let id = hashed(&format!("start power {name}"));
            said.item(id, Role::MenuItem, name, "", StartAct::Power(act), None);
            ids.push(id);
        }
        at(StartFocus::Power, &ids, st.power_sel);
        said.list(Role::Menu, "Power choices", ids);
    }
    let mut dialog = Node::new(Role::Dialog);
    dialog.set_label("Start menu");
    dialog.set_children(said.kids);
    update.nodes.push((START, dialog));
    if let Some((_, root)) = update.nodes.iter_mut().find(|(id, _)| *id == ROOT) {
        root.push_child(START);
    }
    update.focus = focus.unwrap_or(START);
}

/// The open menu's entries for a reader: a plain entry is a menu item, one with a tick a check box (the taskbar's lock), and the
/// taskbar's edges are radio buttons, the current one checked; a reader's click chooses it, as a click on its row does.
fn menu_entries(menu: &MenuView) -> Vec<(NodeId, Node, Action)> {
    menu.items
        .iter()
        .filter(|e| !e.separator)
        .map(|e| {
            let action = Action::MenuEntry(menu.key.to_string(), e.id);
            let edge =
                menu.key == crate::taskbar::MENU && matches!(crate::taskbar::menu_choice(e.id), Some(crate::taskbar::MenuChoice::Edge(_)));
            let role = match e.checked {
                Some(_) if edge => Role::MenuItemRadio,
                Some(_) => Role::MenuItemCheckBox,
                None => Role::MenuItem,
            };
            let mut n = Node::new(role);
            n.set_label(e.label.clone());
            if let Some(c) = e.checked {
                n.set_toggled(if c { accesskit::Toggled::True } else { accesskit::Toggled::False });
            }
            if !e.children.is_empty() {
                n.set_has_popup(accesskit::HasPopup::Menu);
            }
            if e.enabled {
                n.add_action(AkAction::Click);
            } else {
                n.set_disabled();
            }
            (id_of(&action), n, action)
        })
        .collect()
}

/// The whole tree and, for every clickable node, the action a click on it means.
pub fn tree(m: &Model, parts: &[(Part, Vec<Hit>)], menu: Option<&MenuView>) -> (TreeUpdate, HashMap<u64, Action>) {
    let mut nodes: Vec<(NodeId, Node)> = vec![];
    let mut table = HashMap::new();
    let mut groups: HashMap<u8, Vec<NodeId>> = HashMap::new();
    for (part, hits) in parts {
        // reading order: left to right along a bar, top to bottom down a side dock
        let mut hits: Vec<&Hit> = hits.iter().collect();
        // (quick settings come in the order to read: the dots beside the two rows of tiles belong after them)
        if !matches!(part, Part::Quick) {
            hits.sort_by(|a, b| (a.rect.1, a.rect.0).partial_cmp(&(b.rect.1, b.rect.0)).unwrap_or(std::cmp::Ordering::Equal));
        }
        for h in hits {
            let Some((role, name, desc)) = describe(&h.action, m) else { continue };
            let id = match h.action {
                Action::ToastButton(id, i) => button_id("up", id, i, &name, &desc),
                Action::Centre(CAct::N(NAct::Button(id, i))) => button_id("centre", id, i, &name, &desc),
                _ => id_of(&h.action),
            };
            if table.contains_key(&id.0) || nodes.iter().any(|(i, _)| *i == id) {
                continue; // the same area on a second screen
            }
            let mut n = Node::new(role);
            n.set_label(name);
            if !desc.is_empty() {
                n.set_description(desc);
            }
            set_expanded(&mut n, &h.action, m);
            // a reader's click on a text field puts typing there, as a click with the mouse does
            if matches!(role, Role::Button | Role::ListItem | Role::TextInput) && !inert(&h.action) {
                n.add_action(AkAction::Click);
                table.insert(id.0, h.action.clone());
            }
            // quick settings' sliders: their level, which a reader sets (AT-SPI's Value) or moves a step up or down (no click: it has no
            // place on them)
            if let (Role::Slider, Action::Quick(crate::fylgja::FAct::Slide(who))) = (role, &h.action) {
                if let Some(v) = crate::quick::level(m, who) {
                    let mut at = adjustable(v);
                    at.set_label(n.label().unwrap_or_default());
                    n = at;
                    table.insert(id.0, h.action.clone());
                }
            }
            nodes.push((id, n));
            groups.entry(*part as u8).or_default().push(id);
        }
    }
    let part_node = |role: Role, name: &str, kids: Vec<NodeId>, live: bool| {
        let mut n = Node::new(role);
        n.set_label(name);
        n.set_children(kids);
        if live {
            n.set_live(Live::Polite);
        }
        n
    };
    let bar = groups.remove(&(Part::Bar as u8)).unwrap_or_default();
    let dock = groups.remove(&(Part::Dock as u8)).unwrap_or_default();
    let taskbar = groups.remove(&(Part::Taskbar as u8)).unwrap_or_default();
    let toasts = groups.remove(&(Part::Toasts as u8)).unwrap_or_default();
    let centre = groups.remove(&(Part::Centre as u8)).unwrap_or_default();
    let quick = groups.remove(&(Part::Quick as u8)).unwrap_or_default();
    // the kept notifications, newest first (what the list shows when it is open): the first of each app, the one the keyboard is on,
    // and every question that waits for an answer, with its buttons, whether or not the list is open
    let mut list_kids = vec![];
    let on = |id: u32| m.notifs.focus.is_some_and(|f| f.0 == id);
    for (gi, g) in m.notifs.groups().into_iter().enumerate() {
        for n in g.items.iter().enumerate().filter(|(i, n)| (gi < 10 && *i < 3) || n.asks.is_some() || on(n.id)).map(|(_, n)| n) {
            let mut node = Node::new(Role::ListItem);
            node.set_label(format!("{}: {}", n.app, n.summary));
            if !n.body.is_empty() {
                node.set_description(n.body.clone());
            }
            let caret = m.notifs.is_whole(n.id).map(|_| (On::Caret, Action::Centre(CAct::N(NAct::Whole(n.id)))));
            let answers = (0..n.list_buttons().len()).map(|i| (On::Button(i), Action::ToastButton(n.id, i)));
            // (its field takes a click only in a list that is open)
            let field = m.notifs.has_reply_field(n.id).then_some((On::Reply, Action::Centre(CAct::N(NAct::Reply(n.id)))));
            for (part, action) in caret.into_iter().chain(answers).chain(field) {
                let (Some(id), Some((role, name, desc))) = (kept_part_id(m, n.id, part), describe(&action, m)) else { continue };
                let mut b = Node::new(role);
                b.set_label(name);
                b.set_description(desc);
                set_expanded(&mut b, &action, m);
                b.add_action(AkAction::Click);
                nodes.push((id, b));
                node.push_child(id);
                table.insert(id.0, action);
            }
            nodes.push((kept_id(n.id), node));
            list_kids.push(kept_id(n.id));
        }
    }
    // the layout in use: the top bar and the dock, or the taskbar
    let mut kids = vec![];
    for (id, name, part) in [(BAR, "Top bar", bar), (DOCK, "Dock", dock), (TASKBAR, "Taskbar", taskbar)] {
        if !part.is_empty() {
            nodes.push((id, part_node(Role::Toolbar, name, part, false)));
            kids.push(id);
        }
    }
    nodes.push((TOASTS, part_node(Role::Log, "New notifications", toasts, true)));
    nodes.push((LIST, part_node(Role::List, "Kept notifications", list_kids, false)));
    kids.extend([TOASTS, LIST]);
    if !centre.is_empty() {
        nodes.push((CENTRE, part_node(Role::Dialog, "Notification center", centre, false)));
        kids.push(CENTRE);
    }
    if !quick.is_empty() {
        nodes.push((QUICK, part_node(Role::Dialog, "Quick settings", quick, false)));
        kids.push(QUICK);
    }
    if let Some(menu) = menu {
        let entries = menu_entries(menu);
        let ids: Vec<NodeId> = entries.iter().map(|(id, _, _)| *id).collect();
        for (id, node, action) in entries {
            nodes.push((id, node));
            table.insert(id.0, action);
        }
        nodes.push((MENU, part_node(Role::Menu, &menu.name, ids, false)));
        kids.push(MENU);
    }
    if m.notch_tab == Some(crate::fylgja::WALLPAPER) {
        let walls = wallpaper_list(m);
        let ids: Vec<NodeId> = walls.iter().map(|(id, _, _)| *id).collect();
        for (id, node, action) in walls {
            nodes.push((id, node));
            table.insert(id.0, action);
        }
        nodes.push((WALLPAPERS, part_node(Role::List, "Fylgja, Wallpaper", ids, false)));
        kids.push(WALLPAPERS);
    }
    // the button in Fylgja's Stats, whether or not its picture has been drawn yet
    let tasks = Action::Quick(FAct::TaskManager);
    if let Some((role, name, desc)) = describe(&tasks, m).filter(|_| fylgja::has_tasks(m, m.notch_tab)) {
        let mut n = Node::new(role);
        n.set_label(name);
        n.set_description(desc);
        n.add_action(AkAction::Click);
        let id = id_of(&tasks);
        nodes.push((id, n));
        table.insert(id.0, tasks);
        nodes.push((STATS, part_node(Role::Group, "Fylgja, Stats", vec![id], false)));
        kids.push(STATS);
    }
    if m.notch_tab == Some(fylgja::TODAY) {
        let parts = today(m);
        let ids = parts.iter().map(|(id, _, _)| *id).collect();
        for (id, node, action) in parts {
            nodes.push((id, node));
            table.insert(id.0, action);
        }
        nodes.push((TODAY, part_node(Role::Group, "Fylgja, Today", ids, false)));
        kids.push(TODAY);
    }
    let mut root = Node::new(Role::Window);
    root.set_label("Desktop");
    root.set_children(kids);
    nodes.push((ROOT, root));
    let in_menu = menu.and_then(|v| Some(id_of(&Action::MenuEntry(v.key.to_string(), v.focus?))));
    let in_today = m.fylgja.reminders.on.map(|on| {
        id_of(&remind(match on {
            reminders::On::Field => Act::Field,
            reminders::On::Row(id) => Act::Change(id),
        }))
    });
    let in_list = in_menu.or(in_today).or_else(|| m.notifs.focus.and_then(|(id, on)| kept_part_id(m, id, on)));
    let focus = focus_of(m.notch_focus, in_list, |id| nodes.iter().any(|(i, _)| *i == id));
    let mut t = TreeInfo::new(ROOT);
    t.toolkit_name = Some("yggdrasil-panel".into());
    (TreeUpdate { nodes, tree: Some(t), tree_id: TreeId::ROOT, focus }, table)
}

/// The notch's Wallpaper section for a reader: the pictures on the page shown, by what they are called, the wallpaper
/// now saying "current"; a reader's click on one makes it the wallpaper.
fn wallpaper_list(m: &Model) -> Vec<(NodeId, Node, Action)> {
    let fy = &m.fylgja;
    let pages = fy.walls.len().div_ceil(crate::fylgja::WALL_PAGE).max(1);
    let page = fy.wall_page.min(pages - 1);
    fy.walls
        .iter()
        .zip(&fy.wall_names)
        .skip(page * crate::fylgja::WALL_PAGE)
        .take(crate::fylgja::WALL_PAGE)
        .map(|(p, name)| {
            let action = Action::Wallpaper(p.clone());
            let mut n = Node::new(Role::ListItem);
            let current = fy.wall_current.as_deref() == Some(p.as_path());
            n.set_label(if current { format!("{name}, current") } else { name.clone() });
            n.set_description("Wallpaper");
            if current {
                n.set_selected(true);
            }
            n.add_action(AkAction::Click);
            (id_of(&action), n, action)
        })
        .collect()
}

fn remind(act: Act) -> Action {
    Action::Quick(FAct::Remind(act))
}

/// The reminders in the notch's Today for a reader: the field, which says what the line is understood as, and each of those on the
/// page shown, with a button that removes it.
fn today(m: &Model) -> Vec<(NodeId, Node, Action)> {
    let r = &m.fylgja.reminders;
    let part = |role, act, label: String, says: String| {
        let mut n = Node::new(role);
        n.set_label(label);
        n.set_description(says);
        n.add_action(AkAction::Click);
        (id_of(&remind(act)), n, remind(act))
    };
    let (now, h24) = (m.now_secs, m.conf.clock_24h);
    let (label, keep) = if r.changes.is_some() { ("Edit reminder", "Save") } else { ("New reminder", "Add") };
    let mut field = part(Role::TextInput, Act::Field, label.into(), reminders::words(r, now, h24).0);
    field.1.set_value(r.line.as_str());
    let mut all = vec![field, part(Role::Button, Act::Keep, keep.into(), String::new())];
    for one in r.shown() {
        let when = reminders::said(one.at, now, h24);
        all.push(part(Role::Button, Act::Change(one.id), format!("{}, {when}", one.text), "Edits it".into()));
        all.push(part(Role::Button, Act::Remove(one.id), format!("Remove {}", one.text), String::new()));
    }
    if r.pages() > 1 {
        let says = format!("Page {} of {}", r.page() + 1, r.pages());
        all.push(part(Role::Button, Act::Page(-1), "Earlier reminders".into(), says.clone()));
        all.push(part(Role::Button, Act::Page(1), "Later reminders".into(), says));
    }
    all
}

/// Where the reader's focus is: on the row of a menu, the caret or button of the notification list (`Store::focus`) or the notch's
/// section title (`Model::notch_focus`) the keyboard focus is on, when the tree has it; otherwise on the whole (the panel then tells
/// the reader it does not have the focus, see `A11y::sync`).
fn focus_of(notch_focus: Option<usize>, in_list: Option<NodeId>, has: impl Fn(NodeId) -> bool) -> NodeId {
    let title = notch_focus.map(|i| match i {
        fylgja::TASKS => id_of(&Action::Quick(FAct::TaskManager)),
        i => id_of(&Action::NotchSection(i)),
    });
    in_list.or(title).filter(|id| has(*id)).unwrap_or(ROOT)
}

struct Activation(Arc<Mutex<Option<TreeUpdate>>>);

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.lock().ok().and_then(|g| g.clone())
    }
}

struct Actions {
    table: Arc<Mutex<HashMap<u64, Action>>>,
    tx: calloop::channel::Sender<Action>,
}

impl ActionHandler for Actions {
    fn do_action(&mut self, req: ActionRequest) {
        let action = self.table.lock().ok().and_then(|t| t.get(&req.target_node.0).cloned());
        let Some(a) = action else { return };
        let _ = match (req.action, a) {
            // a slider: set to a level (Orca, through AT-SPI's Value) or a step up or down, never a click
            (AkAction::SetValue, Action::Quick(crate::fylgja::FAct::Slide(who))) => match req.data {
                Some(accesskit::ActionData::NumericValue(v)) if v.is_finite() => {
                    self.tx.send(Action::SlideTo(who, v.round().clamp(0.0, 100.0) as u32))
                }
                _ => return,
            },
            (AkAction::Increment, Action::Quick(crate::fylgja::FAct::Slide(who))) => self.tx.send(Action::SlideBy(who, SLIDER_STEP)),
            (AkAction::Decrement, Action::Quick(crate::fylgja::FAct::Slide(who))) => self.tx.send(Action::SlideBy(who, -SLIDER_STEP)),
            (_, Action::Quick(crate::fylgja::FAct::Slide(_))) => return,
            (AkAction::Click, a) => self.tx.send(a),
            _ => return,
        };
    }
}

struct Deactivation;

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {}
}

/// The connection to the accessibility bus.
pub struct A11y {
    adapter: accesskit_unix::Adapter,
    latest: Arc<Mutex<Option<TreeUpdate>>>,
    table: Arc<Mutex<HashMap<u64, Action>>>,
    last_key: String,
    /// The reader was told the panel has the focus (a notch section title holds the keyboard focus).
    focused: bool,
    /// What the keyboard is on, on a pop-up, the dock or the bar (barkeys.rs).
    pub on: Option<Action>,
}

impl A11y {
    pub fn new(tx: calloop::channel::Sender<Action>) -> A11y {
        let latest = Arc::new(Mutex::new(None));
        let table = Arc::new(Mutex::new(HashMap::new()));
        let adapter = accesskit_unix::Adapter::new(Activation(latest.clone()), Actions { table: table.clone(), tx }, Deactivation);
        A11y { adapter, latest, table, last_key: String::new(), focused: false, on: None }
    }

    /// Send the current tree if it changed since the last call. `leaving`: what the countdown leads to and the seconds left; `card`: the one that
    /// hangs open.
    #[allow(clippy::too_many_arguments)] // what the model does not know, each open or not on its own
    pub fn sync(
        &mut self,
        m: &Model,
        parts: &[(Part, Vec<Hit>)],
        menu: Option<&MenuView>,
        arrow: Option<Arrow>,
        leaving: Option<(shell::PowerAct, u64)>,
        card: Option<told::Card>,
        start: Option<(&StartState, &shell::StartParts)>,
    ) {
        let (mut update, mut actions) = tree(m, parts, menu);
        if let Some(arrow) = arrow {
            say_arrow(&mut update, arrow);
        }
        if let Some((st, parts)) = start {
            say_start(&mut update, &mut actions, m, st, parts);
        }
        if let Some(card) = &card {
            told::say(&mut update, &mut actions, m, card, (TODAY, STATS));
        }
        if let Some((act, left)) = leaving {
            say_leaving(&mut update, &mut actions, act, left);
        }
        if let Some(id) = self.on.as_ref().map(id_of).filter(|id| update.nodes.iter().any(|(i, _)| i == id)) {
            update.focus = id;
        }
        // what a reader can see: names, descriptions, structure and the focus. Skip the update when none of it changed.
        let focused = update.focus != ROOT;
        let key = format!(
            "{:?} {:?}",
            update.focus,
            update
                .nodes
                .iter()
                .map(|(i, n)| {
                    let says = [n.label(), n.value(), n.description()].map(|t| t.map(str::to_owned));
                    (i.0, n.role(), says, n.children().len(), n.toggled(), n.is_expanded())
                })
                .collect::<Vec<_>>()
        );
        if key != self.last_key {
            self.last_key = key;
            if let Ok(mut t) = self.table.lock() {
                *t = actions;
            }
            if let Ok(mut l) = self.latest.lock() {
                *l = Some(update.clone());
            }
            self.adapter.update_if_active(|| update);
        }
        // the reader follows the keyboard into the notch's titles (and is told when it leaves them), after the tree has the node
        if focused != self.focused {
            self.focused = focused;
            self.adapter.update_window_focus_state(focused);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The countdown before a restart is told, with the way to stop it, and has the focus where Enter goes (YGG-652).
    #[test]
    fn the_countdown_is_told_and_can_be_cancelled() {
        let mut table = HashMap::new();
        let root = vec![(ROOT, Node::new(Role::Window))];
        let mut t = TreeUpdate { nodes: root, tree: None, tree_id: TreeId::ROOT, focus: ROOT };
        say_leaving(&mut t, &mut table, shell::PowerAct::Restart, 30);
        let node = |id: NodeId| &t.nodes.iter().find(|(i, _)| *i == id).expect("the node").1;
        assert!(node(ROOT).children().contains(&LEAVING));
        let card = node(LEAVING);
        assert_eq!((card.role(), card.label(), card.is_modal()), (Role::AlertDialog, Some("Restart?"), true));
        let time = node(LEFT);
        assert_eq!(time.live(), Some(Live::Assertive));
        assert_eq!(time.value(), Some("Your computer will restart in 30 seconds. Press Escape to cancel, or Enter to restart now."));
        let buttons: Vec<_> = card.children()[1..].iter().map(|id| (node(*id).label().unwrap(), table[&id.0].clone())).collect();
        assert_eq!(buttons, [("Cancel", Action::ConfirmCancel), ("Restart now", Action::ConfirmNow)]);
        assert_eq!(t.focus, card.children()[2]);
    }

    /// The reader's focus follows the keyboard onto the notch's section titles (YGG-215), and stays on the whole when that title
    /// is not in the tree (AccessKit refuses a focus that is not).
    #[test]
    fn the_readers_focus_follows_the_notchs_keyboard_focus() {
        let today = id_of(&Action::NotchSection(1));
        assert_eq!(focus_of(Some(1), None, |id| id == today), today);
        assert_eq!(focus_of(None, None, |_| true), ROOT, "no keyboard focus in the notch");
        assert_eq!(focus_of(Some(4), None, |id| id == today), ROOT, "a title the bar does not show");
        let deny = button_id("kept", 7, 2, "Deny", "Firewall: Let it out?");
        assert_eq!(focus_of(None, Some(deny), |id| id == deny), deny, "a question's button in the list");
        assert_eq!(focus_of(None, Some(deny), |_| false), ROOT, "gone");
    }

    /// YGG-516: a question that waits is in the kept list with its buttons, however many newer notifications there are; a
    /// reader's click on one is the click on its pop-up's. Once its program is gone it has none.
    #[test]
    fn a_waiting_questions_buttons_are_in_the_kept_list() {
        let mut m = crate::quick::tests_model();
        let note = |id: u32, app: &str| crate::notify::Notif {
            id,
            app: app.into(),
            entry: String::new(),
            icon: String::new(),
            summary: format!("Note {id}"),
            body: String::new(),
            urgency: 1,
            time: u64::from(id),
            actions: vec![],
            link: String::new(),
            image: String::new(),
            sound: String::new(),
            asks: None,
            from: None,
            reply: String::new(),
        };
        let actions = ["Allow", "Allow all", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec();
        m.notifs.add(crate::notify::Notif { actions, asks: Some(":1.5".into()), ..note(1, "Firewall") });
        for id in 2..=20 {
            m.notifs.add(note(id, &if id <= 5 { "Firewall".to_string() } else { format!("App {id}") }));
        }
        let kept = |m: &Model| {
            let (update, actions) = tree(m, &[], None);
            let node = |id: NodeId| update.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone());
            let list = node(LIST).unwrap().children().to_vec();
            let answers: Vec<_> = node(kept_id(1)).map(|n| n.children().to_vec()).unwrap_or_default();
            let words = |id: &NodeId| node(*id).map(|n| (n.role(), n.label().unwrap().to_string(), n.description().unwrap().to_string()));
            (list.contains(&kept_id(1)), list.len(), answers.iter().filter_map(words).collect::<Vec<_>>(), actions)
        };
        let (there, len, buttons, actions) = kept(&m);
        assert!(there && len == 11, "ten apps' newest, and the question: {len}");
        let want = ["Allow", "Allow all", "Deny"].map(|l| (Role::Button, l.to_string(), "Firewall: Note 1".to_string()));
        assert_eq!(buttons, want);
        let deny = kept_part_id(&m, 1, On::Button(2)).unwrap();
        assert_eq!(actions.get(&deny.0), Some(&Action::ToastButton(1, 2)), "a reader's click answers");
        m.notifs.focus = Some((1, On::Button(2)));
        assert_eq!(tree(&m, &[], None).0.focus, deny, "the reader follows the keyboard onto it");
        m.notifs.sender_gone(":1.5");
        let (there, len, buttons, actions) = kept(&m);
        assert!(!there && len == 10 && buttons.is_empty() && actions.is_empty(), "an old notification like any other");
    }

    /// YGG-550: in the open list the caret of a long text is a button of its notification that says whether the whole text shows, and the
    /// reader's focus follows the keyboard onto it. The whole text is what the notification says in any case, and its pop-up too.
    /// What the tree says of the open start menu: names under each of its lists, and what has the reader's focus.
    fn start_says(m: &Model, st: &StartState, parts: &shell::StartParts) -> (HashMap<String, Vec<String>>, String, HashMap<u64, Action>) {
        let (mut update, mut table) = tree(m, &[], None);
        say_start(&mut update, &mut table, m, st, parts);
        let node = |id: &NodeId| &update.nodes.iter().find(|(i, _)| i == id).expect("every child is there").1;
        let name = |id: &NodeId| node(id).label().unwrap_or_default().to_string();
        let mut lists = HashMap::new();
        for id in node(&START).children() {
            lists.insert(name(id), node(id).children().iter().map(name).collect());
        }
        let mut ids: Vec<u64> = update.nodes.iter().map(|(i, _)| i.0).collect();
        ids.sort_unstable();
        assert!(ids.windows(2).all(|w| w[0] != w[1]), "no node twice");
        (lists, name(&update.focus), table)
    }

    /// Both start menus say every pin, app, folder and power choice, also those that are scrolled out of sight, a click on each does
    /// what it does with the mouse, and the focus is where the keys are.
    #[test]
    fn the_start_menu_is_told_whole() {
        for simple in [true, false] {
            let m = crate::startmenu::tests::menu_model(simple);
            let parts = shell::StartParts { pin_cols: 6, ..Default::default() };
            let (lists, focus, table) = start_says(&m, &StartState::default(), &parts);
            assert_eq!(focus, "Search apps");
            assert_eq!(lists[if simple { "Pinned" } else { "Favorites" }].len(), 20);
            if simple {
                assert_eq!(lists["All apps"].len(), 40);
            } else {
                assert!(!lists["Folders"].is_empty());
            }
            assert!(lists.contains_key("Power") && !lists.contains_key("Power choices"));
            assert!(table.values().any(|a| *a == Action::Start(StartAct::Launch("a19".into()))));

            let st = StartState { focus: StartFocus::Power, power_open: true, power_sel: 1, ..Default::default() };
            let (lists, focus, table) = start_says(&m, &st, &parts);
            assert_eq!(focus, "Sleep");
            assert_eq!(lists["Power choices"], ["Lock", "Sleep", "Hibernate", "Log out", "Restart", "Shut down"]);
            assert!(table.values().any(|a| *a == Action::Start(StartAct::Power(shell::PowerAct::Restart))));

            let st = StartState { query: "app 3".into(), sel: 2, ..Default::default() };
            let (lists, focus, _) = start_says(&m, &st, &parts);
            assert_eq!((lists["Results"].len(), focus.as_str()), (10, "App 32"));
            let st = StartState { focus: StartFocus::List, sel: 3, ..Default::default() };
            assert_eq!(start_says(&m, &st, &parts).1, "App 03");
        }
        let m = crate::startmenu::tests::menu_model(false);
        let st = StartState { focus: StartFocus::Sub, cat: Some(0), sub_sel: 30, sel: 20, ..Default::default() };
        let (_, focus, _) = start_says(&m, &st, &Default::default());
        assert_eq!(focus, "App 30", "in the open folder");
        // where the pins have no place of their own they are the first of the list, told once each
        let m = crate::startmenu::tests::menu_model(true);
        let (lists, _, _) = start_says(&m, &StartState::default(), &Default::default());
        assert!(!lists.contains_key("Pinned") && lists["All apps"].len() == 40);
    }

    #[test]
    fn a_rows_caret_is_a_button_of_its_notification() {
        let Some(fonts) = crate::paint::Fonts::load() else { return };
        let mut m = crate::quick::tests_model();
        for (id, body) in [(1, crate::notify::WARNING), (2, "Lunch?")] {
            m.notifs.add(crate::notify::Notif {
                id,
                app: format!("App {id}"),
                entry: String::new(),
                icon: String::new(),
                summary: "Note".into(),
                body: body.into(),
                urgency: 1,
                time: 1,
                actions: vec![],
                link: String::new(),
                image: String::new(),
                sound: String::new(),
                asks: None,
                from: None,
                reply: String::new(),
            });
        }
        let act = Action::Centre(CAct::N(NAct::Whole(1)));
        // the caret's name, what it is about and its state, and whether the focus is on it
        let caret = |m: &Model| {
            let (update, actions) = tree(m, &[], None);
            let node = |id: NodeId| update.nodes.iter().find(|(i, _)| *i == id).unwrap().1.clone();
            assert_eq!(node(kept_id(1)).description(), Some(crate::notify::WARNING));
            let short = update.nodes.iter().find(|(i, _)| *i == kept_id(2));
            assert!(short.is_none_or(|(_, n)| n.children().is_empty()), "a short text has none");
            let id = *node(kept_id(1)).children().first()?;
            assert_eq!((node(id).role(), actions.get(&id.0)), (Role::Button, Some(&act)));
            let words = (node(id).label()?.to_string(), node(id).description()?.to_string());
            Some((words, node(id).is_expanded(), update.focus == id))
        };
        let says = |state: &str| (format!("Full text, {state}"), "App 1: Note".to_string());
        assert_eq!(caret(&m), None, "no list is open");
        m.notifs.settle((400.0, 350.0), &fonts);
        assert_eq!(caret(&m), Some((says("hidden"), Some(false), false)));
        m.notifs.toggle_whole(1);
        m.notifs.go(1, On::Caret);
        m.notifs.settle((400.0, 350.0), &fonts);
        assert_eq!(caret(&m), Some((says("shown"), Some(true), true)));
        // the notification centre's own says it too
        let shown = |m: &Model| {
            let hit = Hit { rect: (0.0, 0.0, 10.0, 10.0), action: act.clone() };
            let (update, _) = tree(m, &[(Part::Centre, vec![hit])], None);
            update.nodes.iter().find(|(id, _)| *id == id_of(&act)).unwrap().1.is_expanded()
        };
        assert_eq!(shown(&m), Some(true));
        m.notifs.toggle_whole(1);
        assert_eq!(shown(&m), Some(false));
        // and the keyboard is followed to one that is not among the ten newest
        for id in 3..20 {
            let mut n = m.notifs.get(2).unwrap().clone();
            (n.id, n.app, n.time) = (id, format!("App {id}"), 10 + id as u64);
            m.notifs.add(n);
        }
        m.notifs.settle((400.0, 5000.0), &fonts);
        assert_eq!(caret(&m), Some((says("hidden"), Some(false), true)));
        m.notifs.closed();
        let known = |m: &Model| tree(m, &[], None).0.nodes.iter().any(|(id, _)| *id == kept_id(1));
        assert!(!known(&m), "closed, and not among the newest");
        assert_eq!(describe(&Action::ToastOpen(1), &m).unwrap().2, crate::notify::WARNING);
    }

    /// A reader's click names its button: once its app asks something else in the question's place, or gives it other buttons, a click
    /// on the button that was read out finds nothing, on the pop-up, in the kept list and in the notification centre.
    #[test]
    fn a_readers_click_finds_only_the_button_that_was_read() {
        let mut m = crate::quick::tests_model();
        let mut ask = |title: &str, body: &str, first: &str| {
            m.notifs.add(crate::notify::Notif {
                id: 1,
                app: "Firewall".into(),
                entry: String::new(),
                icon: String::new(),
                summary: title.into(),
                body: body.into(),
                urgency: 1,
                time: 1,
                actions: vec![("first".into(), first.into()), ("no".into(), "No".into())],
                link: String::new(),
                image: String::new(),
                sound: String::new(),
                asks: Some(":1.5".into()),
                from: None,
                reply: String::new(),
            });
            let button = Action::Centre(crate::centre::CAct::N(crate::notify::NAct::Button(1, 0)));
            let hit = |action: &Action| vec![Hit { rect: (0.0, 0.0, 10.0, 10.0), action: action.clone() }];
            let firsts = [Action::ToastButton(1, 0), button];
            let (_, table) = tree(&m, &[(Part::Toasts, hit(&firsts[0])), (Part::Centre, hit(&firsts[1]))], None);
            table.into_iter().filter(|(_, a)| firsts.contains(a)).map(|(id, _)| id).collect::<std::collections::BTreeSet<u64>>()
        };
        let read = ask("Let it out?", "30 seconds left", "Yes");
        assert_eq!(read.len(), 3, "in all three places");
        assert_eq!(ask("Let it out?", "29 seconds left", "Yes"), read, "the same question");
        assert!(ask("Erase it all?", "29 seconds left", "Yes").is_disjoint(&read), "another question");
        assert!(ask("Let it out?", "29 seconds left", "Always").is_disjoint(&read), "another button");
    }

    #[test]
    fn a_pop_ups_reply_field_is_a_text_field_a_reader_can_click() {
        let mut m = Model {
            apps: Default::default(),
            pinned: vec![],
            wins: vec![],
            dock: Default::default(),
            clock: String::new(),
            clock_secs: String::new(),
            date: String::new(),
            today: (2026, 12, 1),
            user: String::new(),
            notch_open: false,
            fylgja: Default::default(),
            notch_w: 0.0,
            notch_tab: None,
            notch_focus: None,
            notifs: Default::default(),
            tray: Default::default(),
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf: Default::default(),
            dark: true,
            status: Default::default(),
            proton_vpn: false,
            trash_full: false,
            ask_lit: true,
        };
        m.notifs.add(crate::notify::Notif {
            id: 3,
            app: "Chat".into(),
            entry: String::new(),
            icon: String::new(),
            summary: "New message".into(),
            body: "lunch?".into(),
            urgency: 1,
            time: 0,
            actions: vec![(crate::notify::INLINE_REPLY.into(), "Reply".into())],
            link: String::new(),
            image: String::new(),
            sound: String::new(),
            asks: None,
            from: None,
            reply: "Write to the group".into(),
        });
        let hit = |y: f32, action: Action| Hit { rect: (0.0, y, 10.0, 10.0), action };
        let parts = [(Part::Toasts, vec![hit(0.0, Action::ToastReply(3)), hit(0.0, Action::ToastSend(3)), hit(0.0, Action::ToastOpen(3))])];
        let (update, actions) = tree(&m, &parts, None);
        let node = |id: NodeId| update.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n).unwrap();
        let field = node(id_of(&Action::ToastReply(3)));
        assert_eq!(field.role(), Role::TextInput);
        assert_eq!(field.label(), Some("Reply to Chat"));
        assert_eq!(field.description(), Some("Write to the group"), "the app's placeholder");
        assert!(field.supports_action(AkAction::Click));
        assert_eq!(actions.get(&id_of(&Action::ToastReply(3)).0), Some(&Action::ToastReply(3)), "a reader's click starts typing");
        let send = node(id_of(&Action::ToastSend(3)));
        assert_eq!((send.role(), send.label()), (Role::Button, Some("Send reply")));
        assert!(node(TOASTS).children().contains(&id_of(&Action::ToastReply(3))), "in the pop-ups' log");
    }

    /// The Windows-style layout: the taskbar is a tool bar of its own (no empty top bar or dock beside it), and its menu is a menu:
    /// the edges radio buttons with the current one checked, "Lock the taskbar" a check box with its state, the rest menu items,
    /// each a reader can click to choose it.
    #[test]
    fn the_taskbar_and_its_menu_have_names_roles_and_states() {
        let m = Model {
            apps: Default::default(),
            pinned: vec![],
            wins: vec![],
            dock: Default::default(),
            clock: "16:41".into(),
            clock_secs: String::new(),
            date: String::new(),
            today: (2026, 12, 2),
            user: String::new(),
            notch_open: false,
            fylgja: Default::default(),
            notch_w: 0.0,
            notch_tab: None,
            notch_focus: None,
            notifs: Default::default(),
            tray: Default::default(),
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf: Default::default(),
            dark: true,
            status: Default::default(),
            proton_vpn: false,
            trash_full: false,
            ask_lit: false,
        };
        let hit = |x: f32, action: Action| Hit { rect: (x, 0.0, 10.0, 10.0), action };
        let parts = [(Part::Taskbar, vec![hit(0.0, Action::Logo), hit(900.0, Action::Clock)])];
        let conf =
            yggdrasil_conf::PanelConf { taskbar_edge: yggdrasil_conf::TaskbarEdge::Left, taskbar_locked: false, ..Default::default() };
        let items = crate::taskbar::menu_items(&conf, true);
        let menu = MenuView { name: "Taskbar menu".into(), key: crate::taskbar::MENU, items: &items, focus: None };
        let (update, actions) = tree(&m, &parts, Some(&menu));
        let node = |id: NodeId| update.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n);
        let root = node(ROOT).unwrap();
        assert!(root.children().contains(&TASKBAR) && !root.children().contains(&BAR) && !root.children().contains(&DOCK));
        assert_eq!(node(TASKBAR).map(|n| (n.role(), n.label())), Some((Role::Toolbar, Some("Taskbar"))));
        assert_eq!(node(MENU).map(|n| (n.role(), n.label(), n.children().len())), Some((Role::Menu, Some("Taskbar menu"), 7)));
        let entry = |label: &str| update.nodes.iter().map(|(_, n)| n).find(|n| n.label() == Some(label)).unwrap();
        assert_eq!(entry("Task Manager").role(), Role::MenuItem);
        assert_eq!((entry("Left").role(), entry("Left").toggled()), (Role::MenuItemRadio, Some(accesskit::Toggled::True)));
        assert_eq!(entry("Bottom").toggled(), Some(accesskit::Toggled::False));
        let lock = entry("Lock the taskbar");
        assert_eq!((lock.role(), lock.toggled()), (Role::MenuItemCheckBox, Some(accesskit::Toggled::False)));
        assert!(lock.supports_action(AkAction::Click));
        let top = items.iter().find(|e| e.label == "Top").unwrap().id;
        assert_eq!(
            actions.get(&id_of(&Action::MenuEntry(crate::taskbar::MENU.into(), top)).0),
            Some(&Action::MenuEntry(crate::taskbar::MENU.into(), top)),
            "a reader's click chooses the edge"
        );
    }

    /// The bar's arrow is one button, whatever is behind it: how many there are, how many of them ask for attention and whether its list
    /// is open are its name and its state. The open list is a menu, its rows by name.
    #[test]
    fn the_arrow_says_how_many_are_behind_it_and_whether_it_is_open() {
        let m = crate::quick::tests_model();
        let bar = |act: Action| vec![(Part::Bar, vec![Hit { rect: (0.0, 0.0, 24.0, 28.0), action: act }])];
        let says = |items, alerts, open| {
            let (mut update, actions) = tree(&m, &bar(Action::Fold), None);
            say_arrow(&mut update, Arrow { items, alerts, open });
            let (id, node) = update.nodes.iter().find(|(id, _)| actions.get(&id.0) == Some(&Action::Fold)).unwrap();
            assert_eq!((*id, node.role()), (id_of(&Action::Fold), Role::Button));
            assert!(node.supports_action(AkAction::Click));
            (node.label().unwrap().to_string(), node.toggled())
        };
        use accesskit::Toggled::{False, True};
        assert_eq!(says(5, 0, false), ("5 more items".into(), Some(False)));
        assert_eq!(says(1, 0, true), ("1 more item".into(), Some(True)));
        assert_eq!(says(5, 1, false), ("5 more items, 1 needs attention".into(), Some(False)));
        assert_eq!(says(7, 2, true), ("7 more items, 2 need attention".into(), Some(True)));
        // a bar without an arrow: nothing is said of one
        let (mut update, _) = tree(&m, &bar(Action::Clock), None);
        let before = format!("{update:?}");
        say_arrow(&mut update, Arrow { items: 0, alerts: 0, open: false });
        assert_eq!(format!("{update:?}"), before);

        let items =
            [crate::tray::MenuItem { id: 7, label: "Network".into(), enabled: true, separator: false, checked: None, children: vec![] }];
        let menu = MenuView { name: "More items".into(), key: crate::foldlist::MENU, items: &items, focus: Some(7) };
        let (update, actions) = tree(&m, &bar(Action::Fold), Some(&menu));
        let list = &update.nodes.iter().find(|(id, _)| *id == MENU).unwrap().1;
        assert_eq!((list.role(), list.label(), list.children().len()), (Role::Menu, Some("More items"), 1));
        assert_eq!(actions.get(&list.children()[0].0), Some(&Action::MenuEntry(crate::foldlist::MENU.into(), 7)));
        // the reader is on the row that the keys have reached, and on none that is not there
        assert_eq!(update.focus, list.children()[0]);
        for focus in [None, Some(8)] {
            assert_eq!(tree(&m, &bar(Action::Fold), Some(&MenuView { name: String::new(), focus, ..menu })).0.focus, ROOT);
        }
    }

    /// The one desktop the bar has room for says which it is of how many, and a timer its minutes, not a new text every second.
    #[test]
    fn a_small_pill_still_has_its_whole_name() {
        let mut m = crate::quick::tests_model();
        m.status.desktops = vec![Default::default(); 5];
        m.status.current = 1;
        let name = |m: &Model, a: &Action| describe(a, m).unwrap().1;
        assert_eq!(name(&m, &Action::Desktops), "Desktop 2 of 5");
        m.addons = vec![crate::addons::parse("timer", "Timer", r#"{"text":"Tea {countdown}","until":1000}"#)];
        let left = |m: &mut Model, s: i64| {
            m.now_secs = 1000 - s;
            name(m, &Action::Addon(0))
        };
        assert_eq!(left(&mut m, 720), "Timer, Tea 12 minutes left");
        assert_eq!((left(&mut m, 719), left(&mut m, 661)), (left(&mut m, 720), left(&mut m, 720)));
        assert_eq!((left(&mut m, 60).as_str(), left(&mut m, 0).as_str()), ("Timer, Tea 1 minute left", "Timer, Tea 0 minutes left"));
    }

    /// Proton VPN's button says its state, with the country in words, and what a click does.
    #[test]
    fn the_vpns_button_says_its_state_and_the_country_in_words() {
        use crate::vpn::{country, Vpn};
        let mut m = crate::quick::tests_model();
        assert_eq!(describe(&Action::Vpn, &m), None, "not without the app");
        m.proton_vpn = true;
        for (state, name) in [
            (Vpn::Off, "Proton VPN, not connected"),
            (Vpn::Wait, "Proton VPN, waiting for its server"),
            (Vpn::On(None), "Proton VPN, connected"),
            (Vpn::On(country("CH-US#1")), "Proton VPN, connected, United States"),
        ] {
            m.status.vpn = state;
            assert_eq!(describe(&Action::Vpn, &m), Some((Role::Button, name.into(), "Opens Proton VPN".into())));
        }
    }

    /// The Windows-style layout's date and time button says the unread count and Do not disturb, and the open notification
    /// centre is a dialog of buttons named for what they do (Do not disturb with its state, a group's "+N", Focus's minutes); a
    /// reader's click on one is the click.
    #[test]
    fn the_notification_centre_has_names_a_reader_can_click() {
        use crate::centre::CAct;
        use crate::notify::NAct;
        let mut m = crate::quick::tests_model();
        m.conf.layout = yggdrasil_conf::DesktopLayout::Windows;
        m.clock = "16:41".into();
        m.date = "Wed Dec 2".into();
        for id in [1, 2] {
            m.notifs.add(crate::notify::Notif {
                id,
                app: "Mail".into(),
                entry: String::new(),
                icon: String::new(),
                summary: format!("Letter {id}"),
                body: String::new(),
                urgency: 1,
                time: u64::from(id),
                actions: vec![],
                link: String::new(),
                image: String::new(),
                sound: String::new(),
                asks: None,
                from: None,
                reply: String::new(),
            });
        }
        m.conf.set_dnd(true);
        let hit = |y: f32, action: Action| Hit { rect: (0.0, y, 10.0, 10.0), action };
        let flyout = vec![
            hit(0.0, Action::Centre(CAct::N(NAct::ToggleDnd))),
            hit(40.0, Action::Centre(CAct::N(NAct::Open(2)))),
            hit(80.0, Action::Centre(CAct::N(NAct::Toggle("mail".into())))),
            hit(400.0, Action::Centre(CAct::Focus(30))),
        ];
        let parts = [(Part::Taskbar, vec![hit(0.0, Action::Clock)]), (Part::Centre, flyout)];
        let (update, actions) = tree(&m, &parts, None);
        let node = |id: NodeId| update.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n).unwrap();
        let clock = node(id_of(&Action::Clock));
        assert_eq!(clock.label(), Some("Date and time, 16:41, Wed Dec 2; notifications, 2 unread, Do not disturb on"));
        assert_eq!(clock.description(), Some("Opens the notification center"));
        let centre = node(CENTRE);
        assert_eq!((centre.role(), centre.label(), centre.children().len()), (Role::Dialog, Some("Notification center"), 4));
        assert_eq!(node(id_of(&Action::Centre(CAct::N(NAct::ToggleDnd)))).label(), Some("Do not disturb, on"));
        assert_eq!(node(id_of(&Action::Centre(CAct::N(NAct::Open(2))))).label(), Some("Mail: Letter 2"));
        assert_eq!(node(id_of(&Action::Centre(CAct::N(NAct::Toggle("mail".into()))))).label(), Some("Mail, 1 more notification"));
        let focus = Action::Centre(CAct::Focus(30));
        assert_eq!(node(id_of(&focus)).label(), Some("Focus for 30 minutes"));
        assert_eq!(actions.get(&id_of(&focus).0), Some(&focus), "a reader's click starts it");
        // closed: no dialog
        let (update, _) = tree(&m, &parts[..1], None);
        assert!(!update.nodes.iter().any(|(i, _)| *i == CENTRE));
    }

    /// Quick settings for a reader: a dialog whose tiles say their state (Wi-Fi with the network joined), the arrows where
    /// they lead, the sliders their level (a reader sets it or moves it a step, never by a click), the dots which page is
    /// shown, and a page behind its rows (a network, a device) with theirs; a reader's click on one is the click.
    #[test]
    fn quick_settings_have_names_and_states_a_reader_can_use() {
        use crate::fylgja::{FAct, Slider};
        use crate::quick::{Page, QAct};
        let mut m = crate::quick::tests_model();
        m.conf.layout = yggdrasil_conf::DesktopLayout::Windows;
        m.fylgja.snap.wifi = Some((true, "Example".into()));
        m.fylgja.snap.bt = Some((false, String::new()));
        m.fylgja.snap.master = Some((40, false));
        m.fylgja.snap.night = true;
        m.fylgja.quick.airplane = Some(false);
        m.fylgja.quick.brightness = Some(70);
        m.fylgja.quick.networks = vec![crate::quick::Net { ssid: "Other".into(), signal: 60, secure: true, in_use: false, known: false }];
        m.fylgja.quick.devices = vec![crate::quick::Dev { mac: "00:00:00:00:00:01".into(), name: "Headphones".into(), connected: true }];
        let hit = |y: f32, action: Action| Hit { rect: (0.0, y, 10.0, 10.0), action };
        let q = |a: FAct| Action::Quick(a);
        let flyout = vec![
            hit(0.0, q(FAct::Wifi)),
            hit(1.0, q(FAct::Quick(QAct::Page(Page::Wifi)))),
            hit(2.0, q(FAct::Bt)),
            hit(3.0, q(FAct::Quick(QAct::Airplane))),
            hit(4.0, q(FAct::Night)),
            hit(5.0, q(FAct::Dark)),
            hit(6.0, Action::QuickPage(0, true)),
            hit(7.0, Action::QuickPage(1, false)),
            hit(8.0, q(FAct::Slide(Slider::Brightness))),
            hit(9.0, q(FAct::Mute)),
            hit(10.0, q(FAct::Slide(Slider::Master))),
            hit(11.0, q(FAct::Quick(QAct::Page(Page::Sound)))),
            hit(12.0, q(FAct::Quick(QAct::Settings))),
        ];
        let parts = [(Part::Taskbar, vec![hit(0.0, Action::QuickSettings)]), (Part::Quick, flyout.clone())];
        let (update, actions) = tree(&m, &parts, None);
        let node = |a: &Action| update.nodes.iter().find(|(i, _)| *i == id_of(a)).map(|(_, n)| n).unwrap_or_else(|| panic!("{a:?}"));
        let quick = update.nodes.iter().find(|(i, _)| *i == QUICK).map(|(_, n)| n).unwrap();
        assert_eq!((quick.role(), quick.label(), quick.children().len()), (Role::Dialog, Some("Quick settings"), flyout.len()));
        for (a, name) in [
            (q(FAct::Wifi), "Wi-Fi, on, connected to Example"),
            (q(FAct::Quick(QAct::Page(Page::Wifi))), "Wi-Fi networks"),
            (q(FAct::Bt), "Bluetooth, off"),
            (q(FAct::Quick(QAct::Airplane)), "Airplane mode, off"),
            (q(FAct::Night), "Night light, on"),
            (q(FAct::Dark), "Dark mode, on"),
            (Action::QuickPage(0, true), "Tiles, page 1 of 2, shown"),
            (q(FAct::Mute), "Mute, off"),
            (q(FAct::Quick(QAct::Page(Page::Sound))), "Sound output"),
            (q(FAct::Quick(QAct::Settings)), "Settings"),
        ] {
            let n = node(&a);
            assert_eq!((n.role(), n.label()), (Role::Button, Some(name)), "{a:?}");
            assert_eq!(actions.get(&id_of(&a).0), Some(&a), "a reader's click: {a:?}");
        }
        assert_eq!(node(&q(FAct::Wifi)).description(), Some("Turns Wi-Fi off"));
        for (who, name, v) in [(Slider::Brightness, "Brightness, 70%", 70.0), (Slider::Master, "Volume, 40%", 40.0)] {
            let n = node(&q(FAct::Slide(who.clone())));
            assert_eq!((n.role(), n.label(), n.numeric_value()), (Role::Slider, Some(name), Some(v)));
            assert!(n.supports_action(AkAction::Increment) && n.supports_action(AkAction::Decrement));
            assert!(!n.supports_action(AkAction::Click), "no place along it to click");
        }
        // a reader's step on a slider: SlideBy, never the click (which would set it to 0); a click is refused
        let (tx, rx) = calloop::channel::channel();
        let table = Arc::new(Mutex::new(actions));
        let mut handler = Actions { table, tx };
        let volume = id_of(&q(FAct::Slide(Slider::Master)));
        let req = |action| ActionRequest { action, target_tree: TreeId::ROOT, target_node: volume, data: None };
        handler.do_action(req(AkAction::Click));
        handler.do_action(req(AkAction::Increment));
        handler.do_action(req(AkAction::Decrement));
        handler.do_action(ActionRequest { data: Some(accesskit::ActionData::NumericValue(55.4)), ..req(AkAction::SetValue) });
        handler.do_action(ActionRequest { data: Some(accesskit::ActionData::NumericValue(f64::NAN)), ..req(AkAction::SetValue) });
        let sent: Vec<Action> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(sent, [Action::SlideBy(Slider::Master, 5), Action::SlideBy(Slider::Master, -5), Action::SlideTo(Slider::Master, 55)]);
        // the Wi-Fi page: its rows with their state
        let page = vec![
            hit(0.0, q(FAct::Quick(QAct::Page(Page::Main)))),
            hit(1.0, q(FAct::Wifi)),
            hit(2.0, q(FAct::Quick(QAct::Network("Other".into())))),
            hit(3.0, q(FAct::Quick(QAct::Device("00:00:00:00:00:01".into())))),
            hit(4.0, q(FAct::Quick(QAct::Refresh))),
        ];
        let (update, _) = tree(&m, &[(Part::Quick, page)], None);
        let label = |a: &Action| update.nodes.iter().find(|(i, _)| *i == id_of(a)).and_then(|(_, n)| n.label().map(str::to_owned));
        assert_eq!(label(&q(FAct::Quick(QAct::Page(Page::Main)))).as_deref(), Some("Back"));
        assert_eq!(label(&q(FAct::Quick(QAct::Network("Other".into())))).as_deref(), Some("Other, secured, signal 60%"));
        assert_eq!(label(&q(FAct::Quick(QAct::Device("00:00:00:00:00:01".into())))).as_deref(), Some("Headphones, connected"));
        assert_eq!(label(&q(FAct::Quick(QAct::Refresh))).as_deref(), Some("Look for networks again"));
        // what is in use is read, and offers no click
        m.fylgja.quick.networks.push(crate::quick::Net { ssid: "Example".into(), signal: 80, secure: true, in_use: true, known: true });
        m.fylgja.snap.sinks = vec![("out-1".into(), "Speakers".into())];
        let used = [(Page::Wifi, "Example", "Example, secured, connected, signal 80%"), (Page::Sound, "out-1", "Speakers, in use")];
        let used = used.map(|(page, name, says)| (q(FAct::Quick(QAct::InUse(page, name.into()))), says));
        let hits = used.iter().map(|(a, _)| hit(0.0, a.clone())).collect();
        let (update, actions) = tree(&m, &[(Part::Quick, hits)], None);
        for (a, says) in &used {
            let n = update.nodes.iter().find(|(i, _)| *i == id_of(a)).map(|(_, n)| n).expect(says);
            assert_eq!((n.role(), n.label()), (Role::ListItem, Some(*says)));
            assert!(!n.supports_action(AkAction::Click) && !actions.contains_key(&id_of(a).0), "{says}");
        }
        // the dots stand beside the tiles and are read after them, as they come
        let beside = vec![hit(0.0, q(FAct::Wifi)), hit(9.0, q(FAct::Dark)), hit(4.0, Action::QuickPage(0, true))];
        let ids: Vec<NodeId> = beside.iter().map(|h| id_of(&h.action)).collect();
        let (update, _) = tree(&m, &[(Part::Quick, beside)], None);
        assert_eq!(update.nodes.iter().find(|(i, _)| *i == QUICK).map(|(_, n)| n.children().to_vec()), Some(ids));
        // closed: no dialog
        let (update, _) = tree(&m, &parts[..1], None);
        assert!(!update.nodes.iter().any(|(i, _)| *i == QUICK));
    }
}
