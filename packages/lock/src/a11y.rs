//! The lock screen for screen readers (YGG-27): it draws its own pixels, so a reader knows nothing of it unless it is described.
//! An AT-SPI tree through AccessKit, as the panel has (packages/panel/src/a11y.rs): the window ("Screen locked"), the password
//! field (its role and whose password it is; never what was typed, nor how many characters), and a log of what the lock says,
//! read out by the reader as it comes: "Screen locked. Enter your password", "Checking" when a password's check takes long,
//! "Wrong password". While a reader listens (it has asked for the tree), each announcement also plays a short sound.
//!
//! The login screen (yggdrasil-greeter) uses the same tree with its own window name ("Sign in") and its power buttons
//! (YGG-34): each a button with its label ("Shut down", or the question it asks), the reader's focus on the one the keyboard
//! is on, and a reader's click on one doing what a click with the pointer does. The box that says what stands in the way of a
//! restart (YGG-558, notice.rs) is an alert of the window while it shows, named after its title, with its other parts as text in
//! it; when it comes it is said as a whole, and the question after it.
//!
//! Both have the on-screen keyboard's button beside the field (YGG-32, osk.rs: "Show the on-screen keyboard", "Hide ...") and,
//! while the keyboard shows, its keys as buttons named after the key ("q", "Shift", "Backspace"): a reader's click on one
//! presses it. Never what was typed: the keys' names are all the tree says, and nothing is announced when one is pressed.
//!
//! The login screen's session and account (YGG-92) are combo boxes ("Session", its value the chosen session's name; "Account")
//! with the names as options, the chosen one selected, whether its list is open as the box's expanded state: a reader's click
//! on the box opens or closes the list a finger opens, a click on an option picks it. They are in the tree whenever there is
//! more than one to choose from, drawn or not (a finger shows them on the screen; F2 and Down and Up do the same by keys).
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
/// The login screen's session and account combo boxes, their lists, and their options' ids (+ their place).
const SESSIONS: NodeId = NodeId(6);
const ACCOUNTS: NodeId = NodeId(7);
const SESSION_LIST: NodeId = NodeId(8);
const ACCOUNT_LIST: NodeId = NodeId(9);
/// The login screen's box, and the ids of what stands under its title.
const NOTICE: NodeId = NodeId(10);
const NOTICE_LINES: u64 = 0x10;
const SESSION_ITEMS: u64 = 0x400;
const ACCOUNT_ITEMS: u64 = 0x500;
/// The buttons' ids: BUTTONS + their place.
const BUTTONS: u64 = 0x200;
/// The announcements kept in the log (the newest last).
const KEEP: usize = 3;

#[allow(dead_code)] // the lock's (the login screen says other things)
pub const LOCKED: &str = "Screen locked. Enter your password";
pub const WRONG: &str = "Wrong password";
#[allow(dead_code)] // the lock's: on its screen too
pub const CHECKING: &str = "Checking";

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
    /// The login screen's sessions and the chosen one, and whether the drop-down's list is open (YGG-92). Fewer than two:
    /// no combo box.
    pub sessions: Vec<String>,
    pub session: usize,
    pub sessions_open: bool,
    /// The same for the accounts.
    pub accounts: Vec<String>,
    pub account: usize,
    pub accounts_open: bool,
    /// The login screen's box (YGG-558) while it shows: its title, then its other parts from top to bottom.
    pub notice: Vec<String>,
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
    /// The session combo box (its list opens or closes), and a session in it (its place in `Shown::sessions`).
    Sessions,
    Session(usize),
    /// The account combo box, and an account in it.
    Accounts,
    Account(usize),
}

impl Shown {
    /// The lock screen: no power buttons.
    #[allow(dead_code)] // the lock's
    pub fn locked(user: &str) -> Shown {
        Shown { window: "Screen locked".into(), user: user.into(), ..Default::default() }
    }
}

/// The tree for what is `shown`, with the announcements `said` (oldest first), each under its number.
pub fn tree(shown: &Shown, said: &[(u64, String)]) -> TreeUpdate {
    let mut nodes = vec![];
    let mut kids = vec![];
    for (number, s) in said {
        let id = NodeId(0x100 + number % 0x100);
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
    for (id, list, items, label, names, chosen, open) in [
        (SESSIONS, SESSION_LIST, SESSION_ITEMS, "Session", &shown.sessions, shown.session, shown.sessions_open),
        (ACCOUNTS, ACCOUNT_LIST, ACCOUNT_ITEMS, "Account", &shown.accounts, shown.account, shown.accounts_open),
    ] {
        if names.len() < 2 {
            continue;
        }
        let mut options = vec![];
        for (i, name) in names.iter().take(0x100).enumerate() {
            let mut o = Node::new(Role::ListBoxOption);
            o.set_label(name.clone());
            o.set_selected(i == chosen);
            o.add_action(Action::Click);
            let oid = NodeId(items + i as u64);
            nodes.push((oid, o));
            options.push(oid);
        }
        let mut l = Node::new(Role::ListBox);
        l.set_label(format!("{label}s"));
        l.set_children(options);
        nodes.push((list, l));
        let mut c = Node::new(Role::ComboBox);
        c.set_label(label);
        c.set_value(names.get(chosen).cloned().unwrap_or_default());
        c.set_expanded(open);
        c.add_action(Action::Click);
        c.set_children(vec![list]);
        nodes.push((id, c));
        kids.push(id);
    }
    if let [title, rest @ ..] = &shown.notice[..] {
        let mut lines = vec![];
        for (i, text) in rest.iter().enumerate() {
            let mut l = Node::new(Role::Label);
            l.set_value(text.clone());
            let id = NodeId(NOTICE_LINES + i as u64);
            nodes.push((id, l));
            lines.push(id);
        }
        let mut n = Node::new(Role::AlertDialog);
        n.set_label(title.clone());
        n.set_children(lines);
        nodes.push((NOTICE, n));
        kids.push(NOTICE);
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

/// `text` joins what was `said`, under a number of its own: a reader reads out a line that is new, and one whose words change.
fn add(said: &mut Vec<(u64, String)>, text: &str) {
    said.push((said.last().map_or(0, |s| s.0 + 1), text.into()));
    if said.len() > KEEP {
        said.remove(0);
    }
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
            _ if req.target_node == SESSIONS => Clicked::Sessions,
            _ if req.target_node == ACCOUNTS => Clicked::Accounts,
            _ if (SESSION_ITEMS..SESSION_ITEMS + 0x100).contains(&id) => Clicked::Session((id - SESSION_ITEMS) as usize),
            _ if (ACCOUNT_ITEMS..ACCOUNT_ITEMS + 0x100).contains(&id) => Clicked::Account((id - ACCOUNT_ITEMS) as usize),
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
    said: Vec<(u64, String)>,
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
        add(&mut self.said, text);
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
        let t = tree(&Shown::locked("example"), &[(0, LOCKED.to_string()), (1, WRONG.to_string())]);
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

    /// A reader reads a line of the log out when it is new, or when its words change: so a line keeps its number while others come,
    /// and the same words said again are a new line.
    #[test]
    fn each_announcement_is_a_line_of_its_own() {
        let (mut said, mut seen) = (vec![], std::collections::HashMap::new());
        for text in ["Restart now?", "Restart now?", "Restart was refused", "Restart now?", "Restart now?", "Restart now?"] {
            add(&mut said, text);
            let t = tree(&Shown::default(), &said);
            let node = |id: NodeId| t.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n).unwrap();
            let lines: Vec<(NodeId, String)> = node(LOG).children().iter().map(|&c| (c, node(c).label().unwrap().into())).collect();
            assert!(lines.len() <= KEEP);
            let (new, old) = lines.split_last().unwrap();
            assert_eq!(new.1, text);
            assert_eq!(seen.insert(new.0, new.1.clone()), None, "{text}: a line of its own");
            for (id, words) in old {
                assert_eq!(seen.get(id), Some(words), "not read out a second time");
            }
        }
        // the numbers stay among the log's own, however long the login screen is up
        said = vec![(u64::MAX / 2, "x".into())];
        let id = tree(&Shown::default(), &said).nodes[0].0;
        assert!((0x100..BUTTONS).contains(&id.0), "{id:?}");
    }

    #[test]
    fn the_box_is_a_dialog_of_the_window_with_all_of_its_words() {
        let mut shown = Shown {
            window: "Sign in".into(),
            user: "example".into(),
            buttons: vec!["Restart now?".into()],
            focus: Some(0),
            notice: ["This computer may not start again", "No kernel is installed.", "To repair it:", "run0 repair"]
                .map(String::from)
                .into(),
            ..Default::default()
        };
        let t = tree(&shown, &[]);
        let node = |t: &TreeUpdate, id: NodeId| t.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone());
        let kids = node(&t, ROOT).unwrap().children().to_vec();
        assert_eq!(kids, [FIELD, OSK, NOTICE, NodeId(BUTTONS), LOG], "above the buttons, as on the screen");
        let b = node(&t, NOTICE).unwrap();
        assert_eq!((b.role(), b.label()), (Role::AlertDialog, Some("This computer may not start again")));
        let words: Vec<_> =
            b.children().iter().map(|&c| node(&t, c).unwrap()).map(|n| (n.role(), n.value().unwrap().to_string())).collect();
        assert_eq!(words, ["No kernel is installed.", "To repair it:", "run0 repair"].map(|w| (Role::Label, w.to_string())));
        // the keyboard stays where it is, and the button what it was
        assert_eq!(t.focus, NodeId(BUTTONS));
        assert_eq!(node(&t, NodeId(BUTTONS)).unwrap().label(), Some("Restart now?"));
        shown.notice.clear();
        let t = tree(&shown, &[]);
        assert!(node(&t, NOTICE).is_none());
        assert_eq!(node(&t, ROOT).unwrap().children(), [FIELD, OSK, NodeId(BUTTONS), LOG]);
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
    fn the_login_screens_session_and_account_are_combo_boxes_with_their_names_and_a_click_picks_one() {
        let mut shown = Shown {
            window: "Sign in".into(),
            user: "example".into(),
            sessions: vec!["First".into(), "Second".into()],
            session: 1,
            accounts: vec!["example".into()],
            ..Default::default()
        };
        let t = tree(&shown, &[]);
        let node = |t: &TreeUpdate, id: NodeId| t.nodes.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone());
        let c = node(&t, SESSIONS).unwrap();
        assert_eq!((c.role(), c.label(), c.value()), (Role::ComboBox, Some("Session"), Some("Second")));
        assert_eq!(c.is_expanded(), Some(false));
        assert!(c.supports_action(Action::Click));
        assert_eq!(c.children(), [SESSION_LIST]);
        let list = node(&t, SESSION_LIST).unwrap();
        assert_eq!((list.role(), list.children()), (Role::ListBox, &[NodeId(SESSION_ITEMS), NodeId(SESSION_ITEMS + 1)][..]));
        for (i, name) in ["First", "Second"].iter().enumerate() {
            let o = node(&t, NodeId(SESSION_ITEMS + i as u64)).unwrap();
            assert_eq!((o.role(), o.label(), o.is_selected()), (Role::ListBoxOption, Some(*name), Some(i == 1)));
            assert!(o.supports_action(Action::Click));
        }
        assert!(node(&t, ACCOUNTS).is_none(), "one account: nothing to choose");
        assert_eq!(node(&t, ROOT).unwrap().children(), [FIELD, OSK, SESSIONS, LOG]);
        shown.sessions_open = true;
        shown.accounts = vec!["example".into(), "demo".into()];
        let t = tree(&shown, &[]);
        assert_eq!(node(&t, SESSIONS).unwrap().is_expanded(), Some(true));
        let a = node(&t, ACCOUNTS).unwrap();
        assert_eq!((a.role(), a.value()), (Role::ComboBox, Some("example")));
        assert_eq!(node(&t, ROOT).unwrap().children(), [FIELD, OSK, SESSIONS, ACCOUNTS, LOG]);
        // a reader's clicks: the box, an option, the other box's option
        let (tx, rx) = calloop::channel::channel::<Clicked>();
        let mut clicks = Clicks(Some(tx));
        let req = |id| ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: NodeId(id), data: None };
        clicks.do_action(req(SESSIONS.0));
        clicks.do_action(req(SESSION_ITEMS));
        clicks.do_action(req(ACCOUNTS.0));
        clicks.do_action(req(ACCOUNT_ITEMS + 1));
        clicks.do_action(req(SESSION_LIST.0));
        let got: Vec<Clicked> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(got, [Clicked::Sessions, Clicked::Session(0), Clicked::Accounts, Clicked::Account(1)]);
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
