//! The lock screen for screen readers (YGG-27): it draws its own pixels, so a reader knows nothing of it unless it is described.
//! An AT-SPI tree through AccessKit, as the panel has (packages/panel/src/a11y.rs): the window ("Screen locked"), the password
//! field (its role and whose password it is; never what was typed, nor how many characters), and a log of what the lock says,
//! read out by the reader as it comes: "Screen locked. Enter your password", "Wrong password". While a reader listens (it has
//! asked for the tree), each announcement also plays a short sound.
//!
//! The login screen (yggdrasil-greeter) uses the same tree with its own window name ("Sign in") and its power buttons
//! (YGG-34): each a button with its label ("Shut down", or the question it asks), the reader's focus on the one the keyboard
//! is on, and a reader's click on one doing what a click with the pointer does.
//!
//! Both have the on-screen keyboard's button beside the field (YGG-32, osk.rs: "Show the on-screen keyboard", "Hide ...") and,
//! while the keyboard shows, its keys as buttons named after the key ("q", "Shift", "Backspace"): a reader's click on one
//! presses it. Never what was typed: the keys' names are all the tree says, and nothing is announced when one is pressed.
//!
//! Nothing here can keep the lock from working: without an accessibility bus the adapter has nobody to talk to, and the sound
//! is a program started and not waited for.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use accesskit::{
    Action, ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Live, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate,
};

const ROOT: NodeId = NodeId(1);
const FIELD: NodeId = NodeId(2);
const LOG: NodeId = NodeId(3);
/// The on-screen keyboard's button, and the group of its keys.
const OSK: NodeId = NodeId(4);
const KEYBOARD: NodeId = NodeId(5);
/// The keys' ids: KEYS + their place.
const KEYS: u64 = 0x300;
/// The buttons' ids: BUTTONS + their place.
const BUTTONS: u64 = 0x200;
/// The announcements kept in the log (the newest last).
const KEEP: usize = 3;

#[allow(dead_code)] // the lock's (the login screen says other things)
pub const LOCKED: &str = "Screen locked. Enter your password";
pub const WRONG: &str = "Wrong password";

/// What the tree shows: the window's name, whose password the field asks for, the buttons (the login screen's power
/// buttons) and which of them has the keyboard focus (None: the field).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub window: String,
    pub user: String,
    pub buttons: Vec<String>,
    pub focus: Option<usize>,
    /// The on-screen keyboard shows, and its keys' names (osk.rs, `Keyboard::name`) while it does.
    pub osk: bool,
    pub keys: Vec<String>,
}

/// What a reader's click pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clicked {
    /// A power button (its place).
    Button(usize),
    /// The on-screen keyboard's button.
    Osk,
    /// A key of the on-screen keyboard (its place in `Shown::keys`).
    Key(usize),
}

impl Shown {
    /// The lock screen: no power buttons.
    #[allow(dead_code)] // the lock's
    pub fn locked(user: &str) -> Shown {
        Shown { window: "Screen locked".into(), user: user.into(), ..Default::default() }
    }
}

/// The tree for what is `shown`, with the announcements `said` (oldest first).
pub fn tree(shown: &Shown, said: &[String]) -> TreeUpdate {
    let mut nodes = vec![];
    let mut kids = vec![];
    for (i, s) in said.iter().enumerate() {
        let id = NodeId(0x100 + i as u64);
        let mut n = Node::new(Role::ListItem);
        n.set_label(s.clone());
        nodes.push((id, n));
        kids.push(id);
    }
    let mut log = Node::new(Role::Log);
    log.set_label("Lock screen messages");
    log.set_live(Live::Assertive);
    log.set_children(kids);
    nodes.push((LOG, log));
    let user = &shown.user;
    let mut field = Node::new(Role::PasswordInput);
    field.set_label(if user.is_empty() { "Password".to_string() } else { format!("Password for {user}") });
    nodes.push((FIELD, field));
    let mut osk = Node::new(Role::Button);
    osk.set_label(if shown.osk { "Hide the on-screen keyboard" } else { "Show the on-screen keyboard" });
    osk.add_action(Action::Click);
    nodes.push((OSK, osk));
    let mut kids = vec![FIELD, OSK];
    if !shown.keys.is_empty() {
        let mut keys = vec![];
        for (i, name) in shown.keys.iter().enumerate() {
            let mut k = Node::new(Role::Button);
            k.set_label(name.clone());
            k.add_action(Action::Click);
            let id = NodeId(KEYS + i as u64);
            nodes.push((id, k));
            keys.push(id);
        }
        let mut group = Node::new(Role::Group);
        group.set_label("On-screen keyboard");
        group.set_children(keys);
        nodes.push((KEYBOARD, group));
        kids.push(KEYBOARD);
    }
    for (i, label) in shown.buttons.iter().enumerate() {
        let mut b = Node::new(Role::Button);
        b.set_label(label.clone());
        b.add_action(Action::Click);
        let id = NodeId(BUTTONS + i as u64);
        nodes.push((id, b));
        kids.push(id);
    }
    kids.push(LOG);
    let mut root = Node::new(Role::Window);
    root.set_label(shown.window.clone());
    root.set_children(kids);
    nodes.push((ROOT, root));
    let mut t = TreeInfo::new(ROOT);
    t.toolkit_name = Some("yggdrasil-lock".into());
    let focus = shown.focus.filter(|&i| i < shown.buttons.len()).map(|i| NodeId(BUTTONS + i as u64)).unwrap_or(FIELD);
    TreeUpdate { nodes, tree: Some(t), tree_id: TreeId::ROOT, focus }
}

struct Activation {
    latest: Arc<Mutex<Option<TreeUpdate>>>,
    listening: Arc<AtomicBool>,
}

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.listening.store(true, Ordering::Relaxed);
        self.latest.lock().ok().and_then(|g| g.clone())
    }
}

/// A reader's click on a button or a key goes to `clicks`.
struct Clicks(Option<calloop::channel::Sender<Clicked>>);

impl ActionHandler for Clicks {
    fn do_action(&mut self, req: ActionRequest) {
        if req.action != Action::Click {
            return;
        }
        let id = req.target_node.0;
        let clicked = match id {
            _ if req.target_node == OSK => Clicked::Osk,
            _ if (BUTTONS..KEYS).contains(&id) => Clicked::Button((id - BUTTONS) as usize),
            _ if (KEYS..KEYS + 0x100).contains(&id) => Clicked::Key((id - KEYS) as usize),
            _ => return,
        };
        if let Some(tx) = &self.0 {
            let _ = tx.send(clicked);
        }
    }
}

struct Deactivation(Arc<AtomicBool>);

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// The connection to the accessibility bus, and what was said.
pub struct A11y {
    adapter: accesskit_unix::Adapter,
    latest: Arc<Mutex<Option<TreeUpdate>>>,
    listening: Arc<AtomicBool>,
    shown: Shown,
    said: Vec<String>,
}

impl A11y {
    /// `clicks` gets a reader's clicks on the buttons and keys.
    pub fn new(shown: Shown, clicks: Option<calloop::channel::Sender<Clicked>>) -> A11y {
        let latest = Arc::new(Mutex::new(Some(tree(&shown, &[]))));
        let listening = Arc::new(AtomicBool::new(false));
        let adapter = accesskit_unix::Adapter::new(
            Activation { latest: latest.clone(), listening: listening.clone() },
            Clicks(clicks),
            Deactivation(listening.clone()),
        );
        A11y { adapter, latest, listening, shown, said: vec![] }
    }

    fn send(&mut self) {
        let update = tree(&self.shown, &self.said);
        if let Ok(mut l) = self.latest.lock() {
            *l = Some(update.clone());
        }
        self.adapter.update_if_active(|| update);
    }

    /// Says `text`: it joins the log a reader reads out, and, while a reader listens, a short sound plays (`sound`).
    pub fn say(&mut self, text: &str, sound: &str) {
        self.said.push(text.to_string());
        if self.said.len() > KEEP {
            self.said.remove(0);
        }
        self.send();
        if self.listening.load(Ordering::Relaxed) {
            play(sound);
        }
    }

    /// Shows the window's parts as they are now (the account, the buttons, the keyboard, the focus), when that changed.
    pub fn show(&mut self, shown: Shown) {
        if shown != self.shown {
            let focus_was = self.shown.focus;
            self.shown = shown;
            self.send();
            // the reader follows the keyboard onto a button (the window is the only one on the screen, it has the focus)
            if focus_was.is_none() != self.shown.focus.is_none() {
                self.adapter.update_window_focus_state(true);
            }
        }
    }
}

/// One of the desktop's sounds (freedesktop's theme), through pw-play or paplay, started and left to run.
fn play(name: &str) {
    let file = format!("/usr/share/sounds/freedesktop/stereo/{name}.oga");
    if !std::path::Path::new(&file).exists() {
        return;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(player) = ["pw-play", "paplay"].into_iter().find(|p| std::env::split_paths(&path).any(|d| d.join(p).is_file())) else {
        return;
    };
    let _ = std::process::Command::new(player)
        .arg(&file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_says_what_the_lock_said_and_never_the_password() {
        let t = tree(&Shown::locked("example"), &[LOCKED.to_string(), WRONG.to_string()]);
        let label = |id: NodeId| t.nodes.iter().find(|(i, _)| *i == id).and_then(|(_, n)| n.label().map(str::to_owned));
        assert_eq!(label(ROOT).as_deref(), Some("Screen locked"));
        assert_eq!(label(FIELD).as_deref(), Some("Password for example"));
        let log = t.nodes.iter().find(|(i, _)| *i == LOG).unwrap();
        assert_eq!(log.1.live(), Some(Live::Assertive), "read out as it comes");
        let said: Vec<String> = log.1.children().iter().filter_map(|c| label(*c)).collect();
        assert_eq!(said, [LOCKED, WRONG]);
        let field = &t.nodes.iter().find(|(i, _)| *i == FIELD).unwrap().1;
        assert_eq!(field.role(), Role::PasswordInput);
        assert!(field.value().is_none(), "nothing typed is described");
        assert_eq!(t.focus, FIELD);
    }

    #[test]
    fn the_login_screens_power_buttons_are_buttons_with_labels_and_the_focus_follows_the_keyboard() {
        let mut shown = Shown {
            window: "Sign in".into(),
            user: "example".into(),
            buttons: vec!["Restart".into(), "Shut down now?".into()],
            focus: None,
            ..Default::default()
        };
        let t = tree(&shown, &[]);
        let node = |t: &TreeUpdate, id: NodeId| t.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone()).unwrap();
        assert_eq!(node(&t, ROOT).label(), Some("Sign in"));
        let kids = node(&t, ROOT).children().to_vec();
        assert_eq!(kids, [FIELD, OSK, NodeId(BUTTONS), NodeId(BUTTONS + 1), LOG], "the field, the keyboard's button, the buttons, the log");
        for (id, label) in [(NodeId(BUTTONS), "Restart"), (NodeId(BUTTONS + 1), "Shut down now?")] {
            let b = node(&t, id);
            assert_eq!((b.role(), b.label()), (Role::Button, Some(label)));
            assert!(b.supports_action(Action::Click), "a reader can press it");
        }
        assert_eq!(t.focus, FIELD);
        shown.focus = Some(1);
        assert_eq!(tree(&shown, &[]).focus, NodeId(BUTTONS + 1));
        shown.focus = Some(7);
        assert_eq!(tree(&shown, &[]).focus, FIELD, "never a focus the tree does not have");
    }

    #[test]
    fn a_readers_click_on_a_button_names_its_place() {
        let (tx, rx) = calloop::channel::channel::<Clicked>();
        let mut c = Clicks(Some(tx));
        let req = |action, id| ActionRequest { action, target_tree: TreeId::ROOT, target_node: NodeId(id), data: None };
        c.do_action(req(Action::Click, BUTTONS + 2));
        c.do_action(req(Action::Focus, BUTTONS + 1));
        c.do_action(req(Action::Click, 2));
        c.do_action(req(Action::Click, OSK.0));
        c.do_action(req(Action::Click, KEYS + 7));
        c.do_action(req(Action::Click, KEYBOARD.0));
        let got: Vec<Clicked> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(got, [Clicked::Button(2), Clicked::Osk, Clicked::Key(7)], "only clicks, only on buttons and keys");
    }

    #[test]
    fn the_keyboard_is_a_button_and_its_keys_are_buttons_named_after_the_key_never_what_was_typed() {
        let mut shown = Shown::locked("example");
        let t = tree(&shown, &[]);
        let node = |t: &TreeUpdate, id: NodeId| t.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone());
        let b = node(&t, OSK).unwrap();
        assert_eq!((b.role(), b.label()), (Role::Button, Some("Show the on-screen keyboard")));
        assert!(node(&t, KEYBOARD).is_none(), "no keys while it is hidden");
        shown.osk = true;
        shown.keys = vec!["q".into(), "Shift".into(), "Enter".into()];
        let t = tree(&shown, &[]);
        assert_eq!(node(&t, OSK).unwrap().label(), Some("Hide the on-screen keyboard"));
        let group = node(&t, KEYBOARD).unwrap();
        assert_eq!(group.children(), [NodeId(KEYS), NodeId(KEYS + 1), NodeId(KEYS + 2)]);
        for (i, name) in ["q", "Shift", "Enter"].iter().enumerate() {
            let k = node(&t, NodeId(KEYS + i as u64)).unwrap();
            assert_eq!((k.role(), k.label()), (Role::Button, Some(*name)));
            assert!(k.supports_action(Action::Click));
            assert!(k.value().is_none() && k.description().is_none(), "a key says only its name");
        }
        // nothing in the tree carries a value (what was typed): the field neither
        assert!(t.nodes.iter().all(|(_, n)| n.value().is_none()));
    }
}
