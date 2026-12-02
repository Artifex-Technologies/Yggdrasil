//! The lock screen for screen readers (YGG-27): it draws its own pixels, so a reader knows nothing of it unless it is described.
//! An AT-SPI tree through AccessKit, as the panel has (packages/panel/src/a11y.rs): the window ("Screen locked"), the password
//! field (its role and whose password it is; never what was typed, nor how many characters), and a log of what the lock says,
//! read out by the reader as it comes: "Screen locked. Enter your password", "Wrong password". While a reader listens (it has
//! asked for the tree), each announcement also plays a short sound.
//!
//! Nothing here can keep the lock from working: without an accessibility bus the adapter has nobody to talk to, and the sound
//! is a program started and not waited for.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use accesskit::{
    ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Live, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate,
};

const ROOT: NodeId = NodeId(1);
const FIELD: NodeId = NodeId(2);
const LOG: NodeId = NodeId(3);
/// The announcements kept in the log (the newest last).
const KEEP: usize = 3;

pub const LOCKED: &str = "Screen locked. Enter your password";
pub const WRONG: &str = "Wrong password";

/// The tree for `user`'s lock screen with the announcements `said` (oldest first).
pub fn tree(user: &str, said: &[String]) -> TreeUpdate {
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
    let mut field = Node::new(Role::PasswordInput);
    field.set_label(if user.is_empty() { "Password".to_string() } else { format!("Password for {user}") });
    nodes.push((FIELD, field));
    let mut root = Node::new(Role::Window);
    root.set_label("Screen locked");
    root.set_children(vec![FIELD, LOG]);
    nodes.push((ROOT, root));
    let mut t = TreeInfo::new(ROOT);
    t.toolkit_name = Some("yggdrasil-lock".into());
    TreeUpdate { nodes, tree: Some(t), tree_id: TreeId::ROOT, focus: FIELD }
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

/// The lock offers no actions to a reader: the password is typed on the keyboard.
struct NoActions;

impl ActionHandler for NoActions {
    fn do_action(&mut self, _: ActionRequest) {}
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
    user: String,
    said: Vec<String>,
}

impl A11y {
    pub fn new(user: &str) -> A11y {
        let latest = Arc::new(Mutex::new(Some(tree(user, &[]))));
        let listening = Arc::new(AtomicBool::new(false));
        let adapter = accesskit_unix::Adapter::new(
            Activation { latest: latest.clone(), listening: listening.clone() },
            NoActions,
            Deactivation(listening.clone()),
        );
        A11y { adapter, latest, listening, user: user.to_string(), said: vec![] }
    }

    /// Says `text`: it joins the log a reader reads out, and, while a reader listens, a short sound plays (`sound`).
    pub fn say(&mut self, text: &str, sound: &str) {
        self.said.push(text.to_string());
        if self.said.len() > KEEP {
            self.said.remove(0);
        }
        let update = tree(&self.user, &self.said);
        if let Ok(mut l) = self.latest.lock() {
            *l = Some(update.clone());
        }
        self.adapter.update_if_active(|| update);
        if self.listening.load(Ordering::Relaxed) {
            play(sound);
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
        let t = tree("example", &[LOCKED.to_string(), WRONG.to_string()]);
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
}
