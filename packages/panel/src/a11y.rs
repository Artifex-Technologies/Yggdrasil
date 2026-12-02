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

use crate::shell::{self, Action, Hit, Model};

/// Which surface a list of hit areas belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Bar,
    Dock,
    Toasts,
}

const ROOT: NodeId = NodeId(1);
const BAR: NodeId = NodeId(2);
const DOCK: NodeId = NodeId(3);
const TOASTS: NodeId = NodeId(4);
const LIST: NodeId = NodeId(5);
const WALLPAPERS: NodeId = NodeId(6);

/// What a reader says for an area: (role, name, extra description). None = not worth exposing.
pub fn describe(a: &Action, m: &Model) -> Option<(Role, String, String)> {
    let button = |name: String| Some((Role::Button, name, String::new()));
    match a {
        Action::Logo => button("Start menu".into()),
        Action::Clock => Some((Role::Button, format!("Clock, {}", m.clock.replace('\n', " ")), "Opens the calendar".into())),
        Action::Workspace(i) => button(format!("Desktop {}", i + 1)),
        Action::NewWorkspace => button("New desktop".into()),
        Action::Notch => button("Fylgja".into()),
        Action::NotchSection(i) => {
            button(crate::fylgja::SECTIONS.get(*i).map(|s| format!("Fylgja, {s}")).unwrap_or_else(|| "Fylgja section".into()))
        }
        Action::Network => button("Network".into()),
        Action::ConfirmNow => button("Go ahead now".into()),
        Action::ConfirmCancel => button("Cancel".into()),
        Action::Bluetooth => button("Bluetooth".into()),
        Action::Addon(i) => {
            let a = m.addons.get(*i)?;
            Some((Role::Button, format!("{}, {}", a.name, a.text), "Opens its details".into()))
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
            button(format!("{}{}", it.name, state))
        }
        Action::DockWin(_, wi) => {
            let w = m.wins.get(*wi)?;
            button(format!(
                "Window: {}{}",
                if w.title.is_empty() { &w.app_id } else { &w.title },
                if w.active() { ", focused" } else { "" }
            ))
        }
        Action::ToastOpen(id) => {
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
            let n = m.notifs.get(*id)?;
            let label = shell_toast_label(n, *i)?;
            button(label)
        }
        Action::Notifications => {
            let n = m.notifs.unread_count();
            button(if n == 0 { "Notifications, none unread".to_string() } else { format!("Notifications, {n} unread") })
        }
        Action::Tray(key) => {
            let t = m.tray.iter().find(|t| &t.key == key)?;
            button(if t.title.is_empty() { t.id.clone() } else { t.title.clone() })
        }
        Action::TrayMore(_) => button("More notification area icons".into()),
        // listed from the model (`wallpaper_list`), not from a surface's areas
        Action::Wallpaper(_) => None,
    }
}

fn shell_toast_label(n: &crate::notify::Notif, i: usize) -> Option<String> {
    crate::notify::toast_actions(n).get(i).map(|(_, label)| label.to_string())
}

/// A stable id for an area, from what it does (the same area keeps its id while the panel redraws).
fn id_of(a: &Action) -> NodeId {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("{a:?}").bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    NodeId(h | (1 << 40))
}

/// The whole tree and, for every clickable node, the action a click on it means.
pub fn tree(m: &Model, parts: &[(Part, Vec<Hit>)]) -> (TreeUpdate, HashMap<u64, Action>) {
    let mut nodes: Vec<(NodeId, Node)> = vec![];
    let mut table = HashMap::new();
    let mut groups: HashMap<u8, Vec<NodeId>> = HashMap::new();
    for (part, hits) in parts {
        // reading order: left to right along a bar, top to bottom down a side dock
        let mut hits: Vec<&Hit> = hits.iter().collect();
        hits.sort_by(|a, b| (a.rect.1, a.rect.0).partial_cmp(&(b.rect.1, b.rect.0)).unwrap_or(std::cmp::Ordering::Equal));
        for h in hits {
            let Some((role, name, desc)) = describe(&h.action, m) else { continue };
            let id = id_of(&h.action);
            if table.contains_key(&id.0) || nodes.iter().any(|(i, _)| *i == id) {
                continue; // the same area on a second screen
            }
            let mut n = Node::new(role);
            n.set_label(name);
            if !desc.is_empty() {
                n.set_description(desc);
            }
            // a reader's click on a text field puts typing there, as a click with the mouse does
            if matches!(role, Role::Button | Role::ListItem | Role::TextInput) {
                n.add_action(AkAction::Click);
                table.insert(id.0, h.action.clone());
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
    let toasts = groups.remove(&(Part::Toasts as u8)).unwrap_or_default();
    // the kept notifications, newest first (what the list shows when it is open)
    let mut list_kids = vec![];
    for g in m.notifs.groups().into_iter().take(10) {
        for n in g.items.iter().take(3) {
            let id = NodeId(0x2_0000_0000 + u64::from(n.id));
            let mut node = Node::new(Role::ListItem);
            node.set_label(format!("{}: {}", n.app, n.summary));
            if !n.body.is_empty() {
                node.set_description(n.body.clone());
            }
            nodes.push((id, node));
            list_kids.push(id);
        }
    }
    nodes.push((BAR, part_node(Role::Toolbar, "Top bar", bar, false)));
    nodes.push((DOCK, part_node(Role::Toolbar, "Dock", dock, false)));
    nodes.push((TOASTS, part_node(Role::Log, "New notifications", toasts, true)));
    nodes.push((LIST, part_node(Role::List, "Kept notifications", list_kids, false)));
    let mut kids = vec![BAR, DOCK, TOASTS, LIST];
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
    let mut root = Node::new(Role::Window);
    root.set_label("Desktop");
    root.set_children(kids);
    nodes.push((ROOT, root));
    let focus = focus_of(m.notch_focus, |id| nodes.iter().any(|(i, _)| *i == id));
    let mut t = TreeInfo::new(ROOT);
    t.toolkit_name = Some("yggdrasil-panel".into());
    (TreeUpdate { nodes, tree: Some(t), tree_id: TreeId::ROOT, focus }, table)
}

/// The notch's Wallpaper section for a reader: the pictures on the page shown, by file name, the wallpaper now saying
/// "current"; a reader's click on one makes it the wallpaper.
fn wallpaper_list(m: &Model) -> Vec<(NodeId, Node, Action)> {
    let fy = &m.fylgja;
    let pages = fy.walls.len().div_ceil(crate::fylgja::WALL_PAGE).max(1);
    let page = fy.wall_page.min(pages - 1);
    fy.walls
        .iter()
        .skip(page * crate::fylgja::WALL_PAGE)
        .take(crate::fylgja::WALL_PAGE)
        .map(|p| {
            let action = Action::Wallpaper(p.clone());
            let mut n = Node::new(Role::ListItem);
            let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let current = fy.wall_current.as_deref() == Some(p.as_path());
            n.set_label(if current { format!("{name}, current") } else { name });
            n.set_description("Wallpaper");
            if current {
                n.set_selected(true);
            }
            n.add_action(AkAction::Click);
            (id_of(&action), n, action)
        })
        .collect()
}

/// Where the reader's focus is: on the notch's section title the keyboard focus is on (`Model::notch_focus`), when the tree has
/// it; otherwise on the whole (the panel then tells the reader it does not have the focus, see `A11y::sync`).
fn focus_of(notch_focus: Option<usize>, has: impl Fn(NodeId) -> bool) -> NodeId {
    notch_focus.map(|i| id_of(&Action::NotchSection(i))).filter(|id| has(*id)).unwrap_or(ROOT)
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
        if req.action != AkAction::Click {
            return;
        }
        let action = self.table.lock().ok().and_then(|t| t.get(&req.target_node.0).cloned());
        if let Some(a) = action {
            let _ = self.tx.send(a);
        }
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
}

impl A11y {
    pub fn new(tx: calloop::channel::Sender<Action>) -> A11y {
        let latest = Arc::new(Mutex::new(None));
        let table = Arc::new(Mutex::new(HashMap::new()));
        let adapter = accesskit_unix::Adapter::new(Activation(latest.clone()), Actions { table: table.clone(), tx }, Deactivation);
        A11y { adapter, latest, table, last_key: String::new(), focused: false }
    }

    /// Send the current tree if it changed since the last call.
    pub fn sync(&mut self, m: &Model, parts: &[(Part, Vec<Hit>)]) {
        let (update, actions) = tree(m, parts);
        // what a reader can see: names, descriptions, structure and the focus. Skip the update when none of it changed.
        let focused = update.focus != ROOT;
        let key = format!(
            "{:?} {:?}",
            update.focus,
            update
                .nodes
                .iter()
                .map(|(i, n)| (i.0, n.label().map(str::to_owned), n.description().map(str::to_owned), n.children().len()))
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

    /// The reader's focus follows the keyboard onto the notch's section titles (YGG-215), and stays on the whole when that title
    /// is not in the tree (AccessKit refuses a focus that is not).
    #[test]
    fn the_readers_focus_follows_the_notchs_keyboard_focus() {
        let today = id_of(&Action::NotchSection(1));
        assert_eq!(focus_of(Some(1), |id| id == today), today);
        assert_eq!(focus_of(None, |_| true), ROOT, "no keyboard focus in the notch");
        assert_eq!(focus_of(Some(4), |id| id == today), ROOT, "a title the bar does not show");
    }

    #[test]
    fn a_pop_ups_reply_field_is_a_text_field_a_reader_can_click() {
        let mut m = Model {
            apps: vec![],
            pinned: vec![],
            wins: vec![],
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
            tray: vec![],
            addons: vec![],
            now_secs: 0,
            hibernate: false,
            conf: Default::default(),
            dark: true,
            status: Default::default(),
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
            reply: "Write to the group".into(),
        });
        let hit = |y: f32, action: Action| Hit { rect: (0.0, y, 10.0, 10.0), action };
        let parts = [(Part::Toasts, vec![hit(0.0, Action::ToastReply(3)), hit(0.0, Action::ToastSend(3)), hit(0.0, Action::ToastOpen(3))])];
        let (update, actions) = tree(&m, &parts);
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
}
