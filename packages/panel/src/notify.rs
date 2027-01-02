//! Notifications: the system's notification service (`org.freedesktop.Notifications`), the security
//! monitor's alert feed (when the operating system has one: its `security` integration), and the list both of
//! the desktop's places for them draw (Fylgja's Notifications section and the right-hand pane).
//!
//! What it does:
//!   * Apps send notifications over D-Bus; they are kept (up to `MAX_KEPT`, in
//!     ~/.local/state/yggdrasil/notifications.json) until the user opens or clears them.
//!   * The security monitor's alerts (warning and critical by default) come in as notifications under its name.
//!   * They are shown grouped by app, the groups ordered by their newest notification; a group with several
//!     opens to show them all. Opening one goes to the app (and asks the app to show what it is about).
//!   * A pop-up (a "toast") shows a new one at the bottom right for a few seconds; a question that waits for an answer (`asks`)
//!     stays until it is answered, and the list has its buttons too (`Toasts`, YGG-516). A press there answers it only once it has
//!     been in that place long enough to be read (`Seen`).
//!   * A pop-up has up to three lines of the text. A row of a list has one, and when that is not all of it a caret, which opens the
//!     row out to the whole text (`Text`, YGG-550). The lists' scrolling and keys are here too (`Store::place`, `Store::key`), also
//!     the notification centre's.
//!   * An app that offers the `inline-reply` action (chat apps) gets a reply field on the pop-up: what is typed there goes back to
//!     it as `NotificationReplied`.
//!
//! The pure parts (the store, grouping, the text clean-up, times) are tested below; the D-Bus and Wayland
//! parts are checked on the running desktop.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use resvg::tiny_skia::Pixmap;

use crate::drawn::{Counted, Key};
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::quick::{self, Pal};
use crate::saver::Later;
use crate::tones::{self, WHITE};

pub const MAX_KEPT: usize = 200;
/// The most characters kept of a text. (An answer about a crash has up to 900, and a warning says at its end what to do.)
const MAX_TEXT: usize = 1000;
/// The action key of a reply typed into a notification (see `Notif::takes_reply`).
pub const INLINE_REPLY: &str = "inline-reply";
/// The longest reply the field takes, in characters.
pub const MAX_REPLY: usize = 1000;
/// The name the security monitor's alerts come under: its integration's `name`.
pub fn security_app() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        crate::addons::integration("security").and_then(|i| i.get("name").map(str::to_string)).unwrap_or_else(|| "Security".into())
    })
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The program that waits for a question's answer. The question's number is its own (`Numbers`) for as long as the question is kept,
/// and this with it.
#[derive(Clone, Debug)]
pub struct Asker {
    /// its connection's own name on the bus, ":1.42"
    name: String,
    waits: Arc<()>,
}

impl From<&str> for Asker {
    fn from(name: &str) -> Asker {
        Asker { name: name.into(), waits: Arc::default() }
    }
}

impl PartialEq for Asker {
    fn eq(&self, o: &Asker) -> bool {
        self.name == o.name
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notif {
    pub id: u32,
    /// The sending program's name as it sent it.
    pub app: String,
    /// Its desktop file name (without .desktop), when it said (hint `desktop-entry`).
    pub entry: String,
    /// An icon name or path.
    pub icon: String,
    pub summary: String,
    pub body: String,
    /// 0 low, 1 normal, 2 critical.
    pub urgency: u8,
    pub time: u64,
    /// (key, label) pairs the app offered; the key "default" is what a click on the notification means.
    pub actions: Vec<(String, String)>,
    /// What to open for a notification that is not an app's (a security alert's, a nearly full drive's): a `yggdrasil-settings`
    /// page, or Agora's Updates page (`updated::is_one`). A click on it and its button both open it, as no app waits to hear of
    /// either; only the question about a restart does what its buttons say (`updated::restarts`).
    pub link: String,
    /// The picture the app sent with it (a contact's face, an album cover): a PNG or SVG file, drawn in the pop-up in the
    /// icon's place. One sent inline (`image-data`) is saved in `images_dir()` and goes when the notification does.
    pub image: String,
    /// The sound its pop-up plays: empty for the usual one, a file the app named (`sound-file`, `sound-name`), or "-" when
    /// the app asked for none (`suppress-sound`). Only for the arrival: not kept.
    pub sound: String,
    /// It is a question that waits for an answer, and this program waits for it: it has two
    /// buttons or more to choose from, and its app asked for it to stay until it is answered (an expiry of 0), as a firewall's
    /// Allow / Deny does. A message's "Mark as read", a lone "Settings" or an offer to install something is none. None again
    /// once that program is gone (`Store::sender_gone`). In memory only: after a restart of the panel nobody is known to wait.
    pub asks: Option<Asker>,
    /// The program that sent it (its connection's own name on the bus) while it is there to hear what is answered, when it offered
    /// buttons or takes a reply: the lists show those then, as its pop-up did. In memory only, as `asks`.
    pub from: Option<String>,
    /// The grey text in its reply field when the app takes a reply typed into the pop-up (see `takes_reply`): what the app
    /// asked for (`x-kde-reply-placeholder-text`), or empty for the usual one.
    pub reply: String,
}

impl Notif {
    /// What groups notifications: the desktop entry when known, else the app name.
    pub fn group_key(&self) -> String {
        if !self.entry.is_empty() {
            self.entry.to_lowercase()
        } else {
            self.app.to_lowercase()
        }
    }

    /// Whether the app takes a reply typed into the notification: it offered the `inline-reply` action (the convention chat apps
    /// use through libnotify and Electron). The pop-up then shows a reply field in place of a button for it.
    pub fn takes_reply(&self) -> bool {
        self.actions.iter().any(|(k, _)| k == INLINE_REPLY)
    }

    /// Whether an answer to it from a list is heard.
    fn is_heard(&self) -> bool {
        self.asks.is_some() || self.from.is_some()
    }

    /// The buttons its row in a list has: its pop-up's, as long as its program is there.
    pub fn list_buttons(&self) -> Vec<&(String, String)> {
        if self.is_heard() {
            toast_actions(self)
        } else {
            vec![]
        }
    }

    /// Whether its row in a list has a reply field.
    pub fn list_reply(&self) -> bool {
        self.is_heard() && self.takes_reply()
    }

    /// Whether a click beside its buttons goes to its app. On a question it does only when the app said what it means (its action
    /// "default"): a near miss must not throw the question away.
    fn opens(&self) -> bool {
        self.asks.is_none() || self.actions.iter().any(|(k, _)| k == "default")
    }

    /// What a click on its row in a list does.
    pub fn row_act(&self) -> NAct {
        if self.opens() {
            NAct::Open(self.id)
        } else {
            NAct::Row(self.id)
        }
    }

    /// The grey text of the reply field while nothing is typed: the app's own, or "Reply".
    pub fn reply_hint(&self) -> &str {
        if self.reply.is_empty() {
            "Reply"
        } else {
            &self.reply
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"id": self.id, "app": self.app, "entry": self.entry, "icon": self.icon, "summary": self.summary,
            "body": self.body, "urgency": self.urgency, "time": self.time, "link": self.link, "image": self.image, "reply": self.reply,
            "actions": self.actions.iter().map(|(k, l)| serde_json::json!([k, l])).collect::<Vec<_>>()})
    }

    fn from_json(v: &serde_json::Value) -> Option<Notif> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        Some(Notif {
            id: v.get("id")?.as_u64()? as u32,
            app: s("app"),
            entry: s("entry"),
            icon: s("icon"),
            summary: s("summary"),
            body: s("body"),
            urgency: v.get("urgency").and_then(|x| x.as_u64()).unwrap_or(1).min(2) as u8,
            time: v.get("time").and_then(|x| x.as_u64()).unwrap_or(0),
            link: s("link"),
            image: s("image"),
            sound: String::new(),
            asks: None,
            from: None,
            reply: s("reply"),
            actions: v
                .get("actions")
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string()))).collect())
                .unwrap_or_default(),
        })
    }
}

/// One app's notifications, newest first.
#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub items: Vec<Notif>,
}

/// The file the list is kept in, and the thread that writes it.
struct Kept {
    file: PathBuf,
    later: Later,
}

#[derive(Default)]
pub struct Store {
    /// (Each shared with the write that waits, so that a change copies no text.)
    items: Vec<Arc<Notif>>,
    /// Groups the user opened out.
    pub expanded: HashSet<String>,
    /// Where the open list starts.
    pub scroll: Scroll,
    /// Where in the open list the keyboard is, ringed in the accent. None until a key goes there, and once the mouse is used.
    pub focus: Option<(u32, On)>,
    /// The questions that were pressed while it is not known yet whether that counts: the keyboard, coming to the list, goes past them.
    pub pressed: Vec<u32>,
    /// The row whose notification was put away with the keyboard on it (`fall`), until the list is laid out without it.
    gone: Option<usize>,
    /// What the open list keeps in view (`sought`). None: the list stays where the person scrolled it.
    seek: Option<(u32, Side)>,
    /// The reply field that was typed into in the open list, and whether typing goes there. (A pop-up's is the panel's own.)
    pub reply: Option<Reply>,
    /// The notifications whose rows show the whole text, until the list closes (`closed`), and how much higher than a closed one each
    /// has been. It gets no lower: a text that goes on changing would move what is under it again and again, and no press on a question
    /// there would ever count.
    whole: HashMap<u32, f32>,
    /// What the open list's rows show of the texts, measured once.
    texts: HashMap<u32, Text>,
    view: View,
    /// What the list's foot shows of Do not disturb and Focus, from the settings.
    pub dnd: Dnd,
    /// Arrived since the list was last looked at (in memory only: after a restart everything counts as seen).
    unread: HashSet<u32>,
    /// None: kept nowhere.
    kept: Option<Kept>,
}

pub fn state_path() -> PathBuf {
    yggdrasil_conf::dirs::state().join("notifications.json")
}

impl Store {
    pub fn load(file: PathBuf, later: Later) -> Store {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let all: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap_or_default();
        let items = all.iter().filter_map(Notif::from_json).map(Arc::new).collect();
        Store { items, kept: Some(Kept { file, later }), ..Store::default() }
    }

    /// Has the list written within a second, with what else changes until then. `tell` hears whether it is, or nothing when the list
    /// is kept nowhere.
    pub fn save(&self, tell: Option<std::sync::mpsc::Sender<bool>>) {
        let Some(Kept { file, later }) = &self.kept else { return };
        // (without who waits for an answer, which is not written: one that is over would seem to go on until then, `Numbers::anothers`)
        let plain = |n: &Arc<Notif>| match n.asks {
            Some(_) => Arc::new(Notif { asks: None, ..Notif::clone(n) }),
            None => n.clone(),
        };
        let (file, items) = (file.clone(), self.items.iter().map(plain).collect::<Vec<_>>());
        later.save("the notifications were", tell, move || {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let text = serde_json::Value::Array(items.iter().map(|n| n.to_json()).collect()).to_string();
            let tmp = file.with_extension("json.tmp");
            std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &file)).map_err(|e| e.to_string())
        });
    }

    pub fn iter(&self) -> impl Iterator<Item = &Notif> {
        self.items.iter().map(|n| &**n)
    }

    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.items.iter().map(|n| n.id)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// The notifications of the open list's rows, as it was last laid out (None: a heading of several, and what is no notification).
    #[cfg(test)]
    fn rows_shown(&self) -> Vec<Option<u32>> {
        self.view.rows.iter().map(|r| r.id).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: u32) -> Option<&Notif> {
        self.iter().find(|n| n.id == id)
    }

    /// Adds a notification; one with the same id (an app updating its own) is replaced in place, and one with other buttons
    /// takes the keyboard off them. A question with only its text changed stays where it is, with its time. A full list drops its
    /// oldest, but no question that waits, and a further question than those is not kept.
    pub fn add(&mut self, mut n: Notif) {
        let id = n.id;
        let waiting = |n: &&Notif| n.asks.is_some();
        if n.asks.is_some() && self.iter().filter(waiting).filter(|o| o.id != id).count() >= MAX_KEPT {
            self.remove(id);
            drop_image(&n);
            return;
        }
        self.unread.insert(id);
        let goes_on = self.get(id).filter(|old| same_question(old, &n)).map(|old| old.time);
        n.time = goes_on.unwrap_or(n.time);
        if let Some(old) = self.items.iter_mut().find(|o| o.id == id) {
            if old.image != n.image {
                drop_image(old);
            }
            let old = std::mem::replace(old, Arc::new(n));
            self.texts.remove(&id);
            if self.focus.is_some_and(|f| f.0 == id && f.1.answers())
                && self.get(id).is_none_or(|n| n.list_buttons() != old.list_buttons() || n.list_reply() != old.list_reply())
            {
                self.focus = None;
            }
            // (what is typed stays while there is a field for it)
            if self.reply.as_ref().is_some_and(|r| r.id == id) && !self.get(id).is_some_and(Notif::list_reply) {
                self.reply = None;
            }
        } else {
            self.items.push(Arc::new(n));
            while self.items.len() > MAX_KEPT {
                let Some(oldest) = self.items.iter().position(|o| o.asks.is_none() && o.id != id) else { break };
                let o = self.items.remove(oldest);
                self.forget(&o);
            }
            self.forget_empty_groups();
        }
        // (with the keyboard at the end of its long text its new title would be out of sight)
        if self.focus.is_none_or(|f| f.0 == id) && goes_on.is_none() && self.get(id).is_some_and(|n| n.asks.is_some()) {
            self.seek = Some((id, Side::Top));
        }
        self.save(None);
    }

    /// What goes with a notification that left the list: its picture, its unread mark, its opened row and the keyboard's place on it.
    fn forget(&mut self, n: &Notif) {
        drop_image(n);
        self.unread.remove(&n.id);
        self.whole.remove(&n.id);
        self.texts.remove(&n.id);
        self.reply.take_if(|r| r.id == n.id);
        if self.focus.take_if(|f| f.0 == n.id).is_some() && n.asks.is_none() {
            self.seek = None;
        }
    }

    /// An opened-out group none of whose notifications is left is forgotten (its key went into `expanded` for good before).
    fn forget_empty_groups(&mut self) {
        let items = &self.items;
        self.expanded.retain(|k| items.iter().any(|n| &n.group_key() == k));
    }

    pub fn remove(&mut self, id: u32) -> Option<Notif> {
        let i = self.items.iter().position(|n| n.id == id)?;
        let n = self.items.remove(i);
        self.forget(&n);
        self.forget_empty_groups();
        self.save(None);
        Some(Arc::unwrap_or_clone(n))
    }

    pub fn unread_count(&self) -> usize {
        self.unread.len()
    }

    /// The list was looked at.
    pub fn mark_read(&mut self) {
        self.unread.clear();
    }

    pub fn clear_group(&mut self, key: &str) -> Vec<Notif> {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.items).into_iter().partition(|n| n.group_key() == key);
        self.items = kept;
        self.cleared(gone)
    }

    pub fn clear_all(&mut self) -> Vec<Notif> {
        let gone = std::mem::take(&mut self.items);
        self.scroll = Scroll::default();
        self.cleared(gone)
    }

    /// These were cleared from the list.
    fn cleared(&mut self, gone: Vec<Arc<Notif>>) -> Vec<Notif> {
        gone.iter().for_each(|n| self.forget(n));
        self.forget_empty_groups();
        self.save(None);
        gone.into_iter().map(Arc::unwrap_or_clone).collect()
    }

    /// The groups, the one with the newest notification first; inside a group the newest first too.
    pub fn groups(&self) -> Vec<Group> {
        let mut map: HashMap<String, Group> = HashMap::new();
        for n in &self.items {
            let g = map.entry(n.group_key()).or_insert_with(|| Group {
                key: n.group_key(),
                name: n.app.clone(),
                icon: String::new(),
                items: vec![],
            });
            if g.icon.is_empty() && !n.icon.is_empty() {
                g.icon = n.icon.clone();
            }
            if n.app.len() > g.name.len() && g.name.is_empty() {
                g.name = n.app.clone();
            }
            g.items.push(Notif::clone(n));
        }
        let mut out: Vec<Group> = map.into_values().collect();
        for g in &mut out {
            g.items.sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
            if g.name.is_empty() {
                g.name = if g.key.is_empty() { "Other".into() } else { g.key.clone() };
            }
        }
        out.sort_by(|a, b| b.items[0].time.cmp(&a.items[0].time).then(b.items[0].id.cmp(&a.items[0].id)));
        out
    }

    /// How high the list has to be to show one of its notifications whole, a question that waits with its buttons.
    pub fn needs(&self) -> f32 {
        HEAD_H + if self.waits() { BUTTONS_H } else { 0.0 } + FOOT_H
    }

    /// Whether a question in it waits for an answer.
    pub fn waits(&self) -> bool {
        self.items.iter().any(|n| n.asks.is_some())
    }

    /// The questions that wait for an answer, in the order the list shows them.
    pub fn questions(&self) -> Vec<u32> {
        self.groups().iter().flat_map(|g| &g.items).filter(|n| n.asks.is_some()).map(|n| n.id).collect()
    }

    /// The program `sender` (its name on the bus) is gone and waits for no answer any more: its questions are ordinary
    /// notifications from now on. Their ids. No answer to anything else it sent is heard either: buttons and reply fields go.
    pub fn sender_gone(&mut self, sender: &str) -> Vec<u32> {
        let mut deaf = vec![];
        for n in self.items.iter_mut().filter(|n| n.from.as_deref() == Some(sender)) {
            let n = Arc::make_mut(n);
            n.from = None;
            deaf.push(n.id);
        }
        let its = self.items.iter_mut().filter(|n| n.asks.as_ref().is_some_and(|a| a.name == sender));
        let ids: Vec<u32> = its
            .map(|n| {
                let n = Arc::make_mut(n);
                n.asks = None;
                n.id
            })
            .collect();
        deaf.extend(&ids);
        self.focus.take_if(|f| deaf.contains(&f.0) && f.1.answers());
        self.reply.take_if(|r| deaf.contains(&r.id));
        ids
    }

    /// Opens a group out, or folds it with every row of it that is open.
    pub fn toggle_group(&mut self, key: &str) {
        if self.expanded.remove(key) {
            for n in self.items.iter().filter(|n| n.group_key() == key) {
                self.whole.remove(&n.id);
                self.texts.remove(&n.id);
            }
        } else {
            self.expanded.insert(key.to_string());
        }
        // the person looks at this group now
        self.seek = None;
    }

    /// The caret of notification `id` was pressed: its row shows the whole text, or a line of it again. The row stays where it is under
    /// the pointer; the list goes to it only when the keyboard is on it.
    pub fn toggle_whole(&mut self, id: u32) {
        if self.get(id).is_none() {
            return;
        }
        if self.whole.remove(&id).is_none() {
            self.whole.insert(id, 0.0);
        }
        self.texts.remove(&id);
        self.seek = self.focus.filter(|f| f.0 == id).map(|_| (id, Side::Top));
    }

    /// Whether the row of notification `id` was opened: a folded group shows it too.
    pub fn opened_out(&self, id: u32) -> bool {
        self.whole.contains_key(&id)
    }

    /// Whether the open list shows the whole text of notification `id`; None when its row has no caret.
    pub fn is_whole(&self, id: u32) -> Option<bool> {
        self.view.rows.iter().find(|r| r.id == Some(id) && r.caret).map(|_| self.whole.contains_key(&id))
    }

    /// The wheel turned over the open list, by so many steps: the list stays where it is put.
    pub fn wheel(&mut self, by: i32) {
        self.turn(by);
        self.seek = None;
    }

    /// Scrolls the open list by so many steps of the wheel.
    pub fn turn(&mut self, by: i32) {
        for _ in 0..by.unsigned_abs() {
            self.scroll = self.view.step(self.scroll, by > 0);
        }
    }

    /// The keyboard goes to this place in the open list, which shows it.
    pub fn go(&mut self, id: u32, on: On) {
        self.stop_typing();
        self.gone = None;
        self.focus = Some((id, on));
        self.seek = Some((id, if matches!(on, On::Row | On::Caret) { Side::Top } else { Side::End }));
    }

    /// The first place in the open list where the keyboard can be, or the last.
    pub fn end(&self, last: bool) -> Option<(u32, On)> {
        let mut stops = self.view.rows.iter().flat_map(Line::stops).filter(|s| self.get(s.0).is_some());
        if last {
            stops.last()
        } else {
            stops.next()
        }
    }

    /// The row the keyboard is on.
    pub fn row(&self) -> Option<usize> {
        self.view.rows.iter().position(|r| r.stops().any(|s| Some(s) == self.focus))
    }

    /// What was in this row is gone, and the keyboard was on it: it goes to what is there now, or to the last place before. Whether there
    /// is one. The rows are known again only when the list is laid out, which waits for the screen: it is asked then once more.
    pub fn fall(&mut self, row: usize) -> bool {
        let after = self.view.rows.iter().skip(row).flat_map(Line::stops).find(|s| self.get(s.0).is_some());
        match after.or_else(|| self.end(true)) {
            Some((id, on)) => {
                self.go(id, on);
                self.gone = Some(row);
                true
            }
            None => {
                self.leave();
                false
            }
        }
    }

    /// The keyboard leaves the open list; a question it was on stays in view. Whether it was there.
    pub fn leave(&mut self) -> bool {
        self.stop_typing();
        self.gone = None;
        let Some((id, _)) = self.focus.take() else { return false };
        if self.get(id).is_none_or(|n| n.asks.is_none()) {
            self.seek = None;
        }
        true
    }

    /// Typing goes to the reply field in the row of `id` from now on, if it has one (what was typed there before is kept). Whether
    /// it does.
    pub fn type_reply(&mut self, id: u32) -> bool {
        if !self.get(id).is_some_and(Notif::list_reply) {
            return false;
        }
        self.go(id, On::Reply);
        let text = self.reply.take().filter(|r| r.id == id).map(|r| r.text).unwrap_or_default();
        self.reply = Some(Reply { id, text, typing: true });
        true
    }

    /// The notification whose reply field in the open list is typed into.
    pub fn typing(&self) -> Option<u32> {
        self.reply.as_ref().filter(|r| r.typing).map(|r| r.id)
    }

    /// Keys do not go to the reply field any more; the text stays in it.
    fn stop_typing(&mut self) {
        if let Some(r) = &mut self.reply {
            r.typing = false;
        }
    }

    /// Whether the open list has a row with a reply field for `id`.
    pub fn has_reply_field(&self, id: u32) -> bool {
        self.view.rows.iter().any(|r| r.id == Some(id) && r.reply)
    }

    /// A list of these was opened: it shows the first question that waits, wherever it is.
    pub fn opened(&mut self) {
        self.seek = self.questions().first().map(|id| (*id, Side::Top));
    }

    /// The list was closed: the keyboard is not in it any more, and where it was scrolled to and the rows opened out are forgotten.
    pub fn closed(&mut self) {
        self.focus = None;
        self.stop_typing();
        self.scroll = Scroll::default();
        self.whole.clear();
        self.unmeasure();
        self.view = View::default();
    }

    /// The texts are measured anew: the fonts changed.
    pub fn unmeasure(&mut self) {
        self.texts = HashMap::new();
    }

    /// What the open list keeps in view: the notification the keyboard is on, else the question that came last; once that is answered
    /// the first that waits.
    fn sought(&self) -> Option<(u32, Side)> {
        let (id, side) = self.seek?;
        if self.focus.is_some_and(|f| f.0 == id) || self.get(id).is_some_and(|n| n.asks.is_some()) {
            return Some((id, side));
        }
        self.questions().first().map(|id| (*id, Side::Top))
    }

    /// Lays out the list that `paint_list` draws in an area of this size: what its rows show, how high they are, where it starts.
    pub fn settle(&mut self, (w, h): (f32, f32), fonts: &Fonts) {
        let groups = self.groups();
        let all = rows(&groups, self);
        for row in &all {
            if let Some(n) = row.one() {
                self.measure(n, row.look(w), fonts);
            }
        }
        let headed = |i: usize| i > 0 && matches!((&all[i - 1], &all[i]), (Row::Head(_), Row::Item(_)));
        let lines = all.iter().enumerate().map(|(i, r)| Line { headed: headed(i), ..r.line(self) }).collect();
        self.place(lines, h - FOOT_H, false);
    }

    /// Measures the text of `n` for a row that writes it like this, unless that was done.
    pub fn measure(&mut self, n: &Notif, look: Look, fonts: &Fonts) {
        if self.texts.get(&n.id).is_none_or(|t| t.look != look) {
            let mut text = Text::new(n, look, self.whole.contains_key(&n.id), fonts);
            if let Some(high) = self.whole.get_mut(&n.id) {
                *high = high.max(text.more());
                text.high = *high;
                // (the caret that closes it stays, whatever its text is now)
                text.long |= *high > 0.0;
            }
            self.texts.insert(n.id, text);
        }
    }

    /// What a row that writes `n` like this shows of its text (`measure`d, or it is done here).
    pub fn text(&self, n: &Notif, look: Look, fonts: &Fonts) -> Cow<'_, Text> {
        let known = self.texts.get(&n.id).filter(|t| t.look == look);
        known.map_or_else(|| Cow::Owned(Text::new(n, look, false, fonts)), Cow::Borrowed)
    }

    /// The row of `n` in the open list, `closed` high with one line of its text and no buttons.
    pub fn line(&self, n: &Notif, closed: f32) -> Line {
        let (text, buttons, reply) = (self.texts.get(&n.id), n.list_buttons().len(), n.list_reply());
        let lines = u8::from(buttons > 0) + u8::from(reply);
        Line {
            id: Some(n.id),
            height: closed + text.map_or(0.0, Text::more) + f32::from(lines) * BUTTONS_H,
            caret: text.is_some_and(|t| t.long),
            buttons,
            reply,
            ..Line::default()
        }
    }

    /// The open list has these rows now, in this room. It starts where it did, or where what it keeps in view shows. `full`: it scrolls
    /// until its last rows fill the room, else until the last is on top.
    pub fn place(&mut self, rows: Vec<Line>, room: f32, full: bool) {
        let heights: Vec<f32> = rows.iter().map(|r| r.height).collect();
        let last = rows.len().saturating_sub(1);
        self.scroll = self.read_on(&rows, room);
        self.view = View { rows, room, last: Scroll::default() };
        self.view.last = if full { filled(&heights, room) } else { Scroll { row: last, into: self.view.depth(last) } };
        self.scroll = self.view.within(self.scroll);
        if let Some(row) = self.gone.take() {
            self.fall(row);
            self.gone = None;
        }
        if self.focus.is_some_and(|f| !self.view.rows.iter().flat_map(Line::stops).any(|s| s == f)) {
            self.leave();
        }
        let Some((id, side)) = self.sought() else { return };
        let stop = self.focus.filter(|f| f.0 == id);
        let on = stop.and_then(|f| self.view.rows.iter().position(|r| r.stops().any(|s| s == f)));
        let Some(row) = on.or_else(|| self.view.rows.iter().position(|r| r.id == Some(id))) else { return };
        self.scroll = first_to_show(&heights, self.scroll, room, row, self.view.rows[row].headed, side);
        self.seek = Some((id, Side::Any));
    }

    /// Where the list starts when it gets these rows in this room, so that what somebody reads stays where it is while others come and go:
    /// the first opened row in view, or else the first of all. A list that shows its top goes on showing it: the newest come there.
    fn read_on(&self, rows: &[Line], room: f32) -> Scroll {
        let (now, was) = (self.scroll, &self.view.rows);
        if now == Scroll::default() || was == rows {
            return now;
        }
        // the rows in view that are there still: how far under the list's top each began, and which it is now
        let mut y = -now.into;
        let mut there = vec![];
        for r in was.iter().skip(now.row) {
            if y >= self.view.room {
                break;
            }
            there.extend(r.id.and_then(|id| Some((id, y, rows.iter().position(|r| r.id == Some(id))?))));
            y += r.height;
        }
        let read = there.iter().find(|r| self.whole.contains_key(&r.0)).or(there.first());
        let Some((_, mut y, mut row)) = read.copied() else { return now };
        let into = (-y).max(0.0);
        // and as much over it as there was
        while row > 0 && y > 0.5 {
            let high = rows[row - 1].height;
            if high > y + 0.5 {
                // (a list can start inside of a row only when that is higher than its room)
                return if high > room + 0.5 { Scroll { row: row - 1, into: high - y } } else { Scroll { row, into } };
            }
            (row, y) = (row - 1, y - high);
        }
        Scroll { row, into }
    }

    /// What `key` (an evdev key code, as Wayland sends it) does in the open list. Its carets and the buttons of its questions are where
    /// the keyboard can be, in the order they are seen: Tab and Shift+Tab go through them all and out at either end; Up and Down go a
    /// line at a time (a question's buttons are one), up from the first out; Left and Right stay in the row; Enter or Space presses.
    /// In a row higher than the list Up and Down scroll first. With the keyboard not in the list Down and Tab go to the first
    /// question's first button, or with no question to the first place in view, and Shift+Tab to the last.
    pub fn key(&self, key: u32, shift: bool) -> ListKey {
        use crate::fylgja::{DOWN, ENTER, KP_ENTER, LEFT, RIGHT, SPACE, TAB, UP};
        // (the rows are as they were last laid out, which waits for the screen: one that was answered or put away since is no place to go)
        let first = |rows: usize| self.view.rows.iter().take(rows).flat_map(Line::stops).filter(|s| self.get(s.0).is_some());
        let stops: Vec<(u32, On)> = first(usize::MAX).collect();
        let to = |at: Option<usize>| at.and_then(|i| stops.get(i)).map_or(ListKey::Leave, |(id, on)| ListKey::Focus(*id, *on));
        let Some(at) = self.focus.and_then(|f| stops.iter().position(|s| *s == f)) else {
            let asks = |id: u32| self.get(id).is_some_and(|n| n.asks.is_some()) && !self.pressed.contains(&id);
            let button = || stops.iter().position(|s| s.1.answers() && asks(s.0));
            let in_view = || first(self.scroll.row).count();
            return match key {
                _ if stops.is_empty() => ListKey::Nothing,
                TAB if shift => to(Some(stops.len() - 1)),
                TAB | DOWN => to(Some(button().unwrap_or_else(|| in_view().min(stops.len() - 1)))),
                _ => ListKey::Nothing,
            };
        };
        let (id, on) = stops[at];
        // the line `i` is in, as where it begins, and the place in the line that begins there which is as far along as this one
        let line = |i: usize| match stops[i].1 {
            On::Button(n) => i - n,
            On::Row | On::Caret | On::Reply | On::Fold => i,
        };
        let along = |begin: usize| {
            let n = if let On::Button(n) = on { n } else { 0 };
            (begin..=begin + n).rev().find(|i| *i < stops.len() && line(*i) == begin)
        };
        let tall = self.view.rows.get(self.scroll.row).filter(|r| on == On::Caret && r.id == Some(id));
        let depth = tall.map_or(0.0, |_| self.view.depth(self.scroll.row));
        match key {
            DOWN if self.scroll.into + 0.5 < depth => ListKey::Turn(1),
            UP if depth > 0.0 && self.scroll.into > 0.0 => ListKey::Turn(-1),
            LEFT | RIGHT => {
                let next = if key == LEFT { at.checked_sub(1) } else { Some(at + 1) };
                to(next.filter(|i| stops.get(*i).is_some_and(|s| s.0 == id && s.1 != On::Fold && on != On::Fold)).or(Some(at)))
            }
            TAB if shift => to(at.checked_sub(1)),
            TAB => to(Some(at + 1)),
            UP => to(line(at).checked_sub(1).and_then(|i| along(line(i)))),
            DOWN => to((at + 1..stops.len()).find(|i| line(*i) != line(at)).and_then(along).or(Some(at))),
            ENTER | KP_ENTER | SPACE => ListKey::Press(id, on),
            _ => ListKey::Nothing,
        }
    }
}

/// Where a list starts: at this row, so far into it.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Scroll {
    pub row: usize,
    pub into: f32,
}

/// What of a row that is higher than the list is to be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Any,
    Top,
    End,
}

/// What of a notification's row the keyboard can be on: the row itself, which opens the notification, the caret that opens the row
/// out, one of its buttons, or its reply field; and what opens its group out or folds it (the first and the last in the notification
/// centre alone: `Line::opens`, `Line::fold`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Row,
    Caret,
    Button(usize),
    Reply,
    Fold,
}

impl On {
    /// What answers a question or a message: it is there only as long as somebody waits for it.
    fn answers(self) -> bool {
        matches!(self, On::Button(_) | On::Reply)
    }
}

/// A row of the open list: the notification it shows (none: the heading of several, and what is no notification), how high it is,
/// whether the row before is its heading, whether it has a caret, how many buttons, and whether a reply field. `opens`: the keyboard
/// stops on the row itself too. `fold`: it opens the group out that this notification is in, or folds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub id: Option<u32>,
    pub height: f32,
    pub headed: bool,
    pub caret: bool,
    pub buttons: usize,
    pub reply: bool,
    pub opens: bool,
    pub fold: Option<u32>,
}

impl Line {
    fn stops(&self) -> impl Iterator<Item = (u32, On)> + '_ {
        let own = [self.opens.then_some(On::Row), self.caret.then_some(On::Caret)].into_iter().flatten();
        let all = own.chain((0..self.buttons).map(On::Button)).chain(self.reply.then_some(On::Reply));
        all.filter_map(|on| Some((self.id?, on))).chain(self.fold.map(|id| (id, On::Fold)))
    }
}

/// How far a step of the wheel scrolls inside a row that is higher than the list, and a finger the whole list.
pub const STEP: f32 = 3.0 * LINE_H;

/// The open list as it was last laid out: its rows, the room they have, and how far it scrolls.
#[derive(Default)]
struct View {
    rows: Vec<Line>,
    room: f32,
    last: Scroll,
}

impl View {
    /// How far the list scrolls into this row: into one that is higher than the room, until its end shows.
    fn depth(&self, row: usize) -> f32 {
        let over = self.rows.get(row).map_or(0.0, |r| r.height - self.room);
        if over > 0.5 {
            over
        } else {
            0.0
        }
    }

    /// `at`, or where the rows as they are now allow.
    fn within(&self, at: Scroll) -> Scroll {
        let into = if self.depth(at.row) > 0.0 { at.into.min(self.rows[at.row].height) } else { 0.0 };
        let at = Scroll { into, ..at };
        if at > self.last {
            self.last
        } else {
            at
        }
    }

    /// Where a step of the wheel goes from `at`: to the next row or the one before, and through a row that is higher than the room.
    fn step(&self, at: Scroll, down: bool) -> Scroll {
        let Scroll { row, into } = at;
        self.within(match down {
            true if into + 0.5 < self.depth(row) => Scroll { row, into: (into + STEP).min(self.depth(row)) },
            true => Scroll { row: row + 1, into: 0.0 },
            false if into > 0.0 => Scroll { row, into: (into - STEP).max(0.0) },
            false if row > 0 => Scroll { row: row - 1, into: self.depth(row - 1) },
            false => at,
        })
    }
}

/// Where a list of rows this high starts so that the last of them ends where the `room` does.
fn filled(heights: &[f32], room: f32) -> Scroll {
    let mut used = 0.0;
    for (row, h) in heights.iter().enumerate().rev() {
        used += h;
        if used > room + 0.5 {
            return if *h > room + 0.5 { Scroll { row, into: used - room } } else { Scroll { row: row + 1, into: 0.0 } };
        }
    }
    Scroll::default()
}

/// Where a list of rows this high starts so that `row` is in view: at `now`, where it starts already, when it is. A row further up
/// comes to the top, under the heading before it (`headed`) when both fit, and one further down to the foot. Of one that is higher
/// than the room `side` shows, or as much as fits from its top.
fn first_to_show(heights: &[f32], now: Scroll, room: f32, row: usize, headed: bool, side: Side) -> Scroll {
    let (top, end) = (Scroll { row, into: 0.0 }, filled(&heights[..=row], room));
    if end > top {
        return match side {
            Side::End => end,
            Side::Any if now.row == row => now,
            _ => top,
        };
    }
    if now < end {
        end
    } else if now <= top {
        now
    } else if headed && heights[row - 1] + heights[row] <= room + 0.5 {
        Scroll { row: row - 1, into: 0.0 }
    } else {
        top
    }
}

// ------------------------------------------------------------------------------------------------ text

/// A notification's text without markup: the tags apps use (<b>, <i>, <a href>, <img>) taken out, the
/// entities put back, and cut to a sane length.
pub fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if in_tag => {}
            '\r' => {}
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    let out = out.trim().to_string();
    if out.chars().count() > MAX_TEXT {
        let cut: String = out.chars().take(MAX_TEXT).collect();
        format!("{cut}…")
    } else {
        out
    }
}

/// "just now", "5 min ago", "yesterday": how long ago, as every app says it.
pub fn ago(then: u64, now: u64) -> String {
    yggdrasil_conf::dates::ago(then as i64, now as i64)
}

// ------------------------------------------------------------------------------------------------ messages

/// What the D-Bus thread and the security-alert thread tell the panel.
#[derive(Debug)]
pub enum NMsg {
    New(Box<Notif>),
    /// The same, and the sender waits to hear whether the list is written. It hears nothing when the list has no place for it.
    Alert(Box<Notif>, std::sync::mpsc::Sender<bool>),
    /// An app asked to take this one away.
    Close(u32),
    /// The program with this name on the bus, which had asked something, is gone.
    Gone(String),
}

static NUMBERS: LazyLock<Mutex<Numbers>> = LazyLock::new(Mutex::default);
static CONN: OnceLock<zbus::blocking::Connection> = OnceLock::new();

/// The notifications' numbers: the one given out next, and whose each waiting question is.
#[derive(Default)]
struct Numbers {
    last: u32,
    /// Never given out: a program made them up (it names one it was not given), or they were kept from before.
    taken: HashSet<u32>,
    /// The connection that asked, and whether the question still waits.
    questions: HashMap<u32, (String, Weak<()>)>,
}

impl Numbers {
    fn next(&mut self) -> u32 {
        loop {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.taken.contains(&self.last) {
                return self.last;
            }
        }
    }

    /// The number of what the connection `sender` sends in the place of `replaces` (0: of none): that one, unless it is a question
    /// that another connection waits for. Nobody else can put other words in its place.
    fn number(&mut self, replaces: u32, sender: &str) -> u32 {
        if replaces == 0 || self.anothers(replaces, sender).is_some() {
            return self.next();
        }
        self.taken.insert(replaces);
        replaces
    }

    /// The connection that waits for the question `id`, if that is another one than `sender`.
    fn anothers(&self, id: u32, sender: &str) -> Option<&str> {
        self.questions.get(&id).filter(|(asker, waits)| asker != sender && waits.strong_count() > 0).map(|q| &*q.0)
    }

    /// The connection `asker` is gone: it waits for nothing any more.
    fn gone(&mut self, asker: &str) {
        self.questions.retain(|_, q| q.0 != asker);
    }

    /// `id` is now something that `sender` sent: a question it waits for (`asks`), or anything else.
    fn sent(&mut self, id: u32, sender: &str, asks: bool) -> Option<Asker> {
        self.questions.remove(&id);
        self.questions.retain(|_, q| q.1.strong_count() > 0);
        let asker = asks.then(|| Asker::from(sender))?;
        self.questions.insert(id, (asker.name.clone(), Arc::downgrade(&asker.waits)));
        Some(asker)
    }
}

fn numbers() -> MutexGuard<'static, Numbers> {
    NUMBERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The list as it was kept has these numbers: no new notification gets one of them.
pub fn keep_ids(ids: impl Iterator<Item = u32>) {
    let mut n = numbers();
    n.taken.extend(ids);
    n.last = n.taken.iter().copied().max().unwrap_or(0);
}

pub fn next_id() -> u32 {
    numbers().next()
}

/// The number of a question that the panel asks itself, and who waits for it: nobody on the bus that a signal could go to. The number
/// is its own until it is answered, as a program's question has it.
pub fn own_question() -> (u32, Option<Asker>) {
    let mut n = numbers();
    let id = n.next();
    (id, n.sent(id, "", true))
}

/// Who a signal about a notification goes to: the program that waits for its answer alone, else everyone (none), as scripts listen for
/// what they sent and left.
fn listener(to: Option<&Asker>) -> Option<&str> {
    to.map(|a| a.name.as_str())
}

/// Tells the sending app a notification closed (reason 2: dismissed by the user, 3: closed by a call, 4: neither, it was not kept).
pub fn emit_closed(id: u32, to: Option<&Asker>, reason: u32) {
    if let Some(c) = CONN.get() {
        let _ = c.emit_signal(
            listener(to),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "NotificationClosed",
            &(id, reason),
        );
    }
}

/// Tells the sending app one of its actions was chosen.
pub fn emit_action(id: u32, to: Option<&Asker>, key: &str) {
    if let Some(c) = CONN.get() {
        let _ = c.emit_signal(listener(to), "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "ActionInvoked", &(id, key));
    }
}

/// What a reply typed into a pop-up sends: the text without the spaces around it, or None when that leaves nothing.
pub fn reply_text(typed: &str) -> Option<String> {
    let t = typed.trim();
    (!t.is_empty()).then(|| t.chars().take(MAX_REPLY).collect())
}

/// The signal that tells an app what was replied to its notification `id`: `NotificationReplied(u id, s text)`, its member name and
/// body as sent.
pub fn replied_signal(id: u32, text: &str) -> (&'static str, (u32, String)) {
    ("NotificationReplied", (id, text.to_string()))
}

/// Tells the sending app what the user replied (the caller then closes the notification, reason 2).
pub fn emit_replied(id: u32, to: Option<&Asker>, text: &str) {
    if let Some(c) = CONN.get() {
        let (member, body) = replied_signal(id, text);
        let _ = c.emit_signal(listener(to), "/org/freedesktop/Notifications", "org.freedesktop.Notifications", member, &body);
    }
}

/// The reply field's grey text an app asked for (hint `x-kde-reply-placeholder-text`), as plain text; empty when it asked for none.
fn reply_placeholder(hints: &HashMap<String, zbus::zvariant::OwnedValue>) -> String {
    hints.get("x-kde-reply-placeholder-text").and_then(|v| <&str>::try_from(v).ok()).map(clean).unwrap_or_default()
}

/// Pictures sent inline with notifications, saved as PNG files while their notification is kept.
pub fn images_dir() -> PathBuf {
    yggdrasil_conf::dirs::cache().join("notification-images")
}

/// Removes a notification's picture when it is one of ours (an inline picture saved in `images_dir()`).
fn drop_image(n: &Notif) {
    if !n.image.is_empty() && std::path::Path::new(&n.image).starts_with(images_dir()) {
        let _ = std::fs::remove_file(&n.image);
    }
}

/// The PNG of an inline picture (`image-data`: width, height, bytes per row, has alpha, bits per sample, channels, the
/// bytes), at most 256 pixels on its long side. None when the numbers do not describe the bytes.
#[allow(clippy::too_many_arguments)]
pub fn image_data_png(w: i32, h: i32, stride: i32, alpha: bool, bits: i32, channels: i32, data: &[u8]) -> Option<Vec<u8>> {
    if bits != 8 || !(channels == 4 && alpha || channels == 3 && !alpha) {
        return None;
    }
    let (w, h, stride, ch) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?, usize::try_from(stride).ok()?, channels as usize);
    if w == 0 || h == 0 || w > 4096 || h > 4096 || stride < w as usize * ch {
        return None;
    }
    let need = stride.checked_mul(h as usize - 1)?.checked_add(w as usize * ch)?;
    if data.len() < need {
        return None;
    }
    let mut pm = Pixmap::new(w, h)?;
    let px = pm.pixels_mut();
    for y in 0..h as usize {
        for x in 0..w as usize {
            let p = &data[y * stride + x * ch..y * stride + x * ch + ch];
            let a = if ch == 4 { p[3] } else { 255 };
            px[y * w as usize + x] = resvg::tiny_skia::ColorU8::from_rgba(p[0], p[1], p[2], a).premultiply();
        }
    }
    let long = w.max(h);
    let pm = if long > 256 {
        let k = 256.0 / long as f32;
        paint::area_resize(&pm, ((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))?
    } else {
        pm
    };
    pm.encode_png().ok()
}

/// The PNG of an inline picture as D-Bus sends it (the `(iiibiiay)` structure).
fn inline_png(v: &zbus::zvariant::OwnedValue) -> Option<Vec<u8>> {
    let (w, h, stride, alpha, bits, ch, data) = <(i32, i32, i32, bool, i32, i32, Vec<u8>)>::try_from(v.try_clone().ok()?).ok()?;
    image_data_png(w, h, stride, alpha, bits, ch, &data)
}

/// The usual sound of a pop-up (the freedesktop sound theme's).
const POP_SOUND: &str = "/usr/share/sounds/freedesktop/stereo/message-new-instant.oga";

/// The sound a notification asks for (see `Notif::sound`): `suppress-sound`, else `sound-file`, else `sound-name` from the
/// freedesktop theme.
fn sound_of(hints: &HashMap<String, zbus::zvariant::OwnedValue>) -> String {
    if hints.get("suppress-sound").and_then(|v| bool::try_from(v).ok()) == Some(true) {
        return "-".into();
    }
    if let Some(p) = hints.get("sound-file").and_then(|v| <&str>::try_from(v).ok()).and_then(file_path) {
        return p;
    }
    let named = hints.get("sound-name").and_then(|v| <&str>::try_from(v).ok()).unwrap_or("");
    if !named.is_empty() && named.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        for ext in ["oga", "ogg", "wav"] {
            let p = format!("/usr/share/sounds/freedesktop/stereo/{named}.{ext}");
            if std::path::Path::new(&p).is_file() {
                return p;
            }
        }
    }
    String::new()
}

/// The command that plays a pop-up's sound, or None (the app asked for quiet, or the file is not there). `player` is the
/// first of pw-play and paplay on PATH.
pub fn sound_command(sound: &str, player: Option<&str>) -> Option<Vec<String>> {
    let player = player?;
    let file = match sound {
        "-" => return None,
        "" => POP_SOUND,
        f => f,
    };
    std::path::Path::new(file).is_file().then(|| vec![player.to_string(), file.to_string()])
}

/// pw-play (PipeWire) or paplay (PulseAudio), whichever is installed.
pub fn sound_player() -> Option<&'static str> {
    static P: OnceLock<Option<&'static str>> = OnceLock::new();
    *P.get_or_init(|| {
        let path = std::env::var_os("PATH")?;
        ["pw-play", "paplay"].into_iter().find(|p| std::env::split_paths(&path).any(|d| d.join(p).is_file()))
    })
}

/// A `file://` address as a path (its %XX escapes undone); a plain path as it is.
pub(crate) fn file_path(s: &str) -> Option<String> {
    let Some(rest) = s.strip_prefix("file://") else { return s.starts_with('/').then(|| s.to_string()) };
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    let p = String::from_utf8(out).ok()?;
    p.starts_with('/').then_some(p)
}

/// A notification's picture: `image-data` (or the older `image_data` and `icon_data`) saved to a file, else `image-path`
/// (`image_path`) when it names a file. Empty when there is none.
fn image_of(hints: &HashMap<String, zbus::zvariant::OwnedValue>) -> String {
    for key in ["image-data", "image_data", "icon_data"] {
        let Some(png) = hints.get(key).and_then(inline_png) else { continue };
        let dir = images_dir();
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let path = dir.join(format!("{}-{nanos}.png", now_secs()));
        if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&path, png).is_ok() {
            return path.to_string_lossy().into_owned();
        }
    }
    for key in ["image-path", "image_path"] {
        if let Some(p) = hints.get(key).and_then(|v| <&str>::try_from(v).ok()).and_then(file_path) {
            if std::path::Path::new(&p).is_file() {
                return p;
            }
        }
    }
    String::new()
}

struct Server {
    tx: calloop::channel::Sender<NMsg>,
    /// whether the bus says that a program is gone (`is_gone`)
    is_gone: fn(String) -> bool,
}

/// Tells the panel when the program `sender`, which asked something or takes answers, leaves the bus: it stopped waiting for the answer (the
/// firewall ends its question's program after five minutes, and that one says nothing more). A thread asleep in `until_gone`
/// (`wait_until_gone`), one for each such program however much it asks.
fn watch_sender(sender: String, tx: calloop::channel::Sender<NMsg>, until_gone: impl FnOnce(&str) + Send + 'static) {
    static WATCHED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let watched = || WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    if !watched().insert(sender.clone()) {
        return;
    }
    std::thread::spawn(move || {
        until_gone(&sender);
        watched().remove(&sender);
        let _ = tx.send(NMsg::Gone(sender));
    });
}

/// Whether the bus says that the connection `name` is gone. Asked on a connection made for it: the thread that would read the answer
/// on the panel's own is the one that asks.
fn is_gone(name: String) -> bool {
    says_gone(move || {
        let conn = crate::bus::session()?.build()?;
        Ok(zbus::blocking::fdo::DBusProxy::new(&conn)?.name_has_owner(name.as_str().try_into()?)?)
    })
}

/// Whether `there`, which asks the bus for a program, hears that it is not there. No answer in good time says nothing.
fn says_gone(there: impl FnOnce() -> zbus::Result<bool> + Send + 'static) -> bool {
    let (tx, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(there());
    });
    matches!(answer.recv_timeout(Duration::from_millis(300)), Ok(Ok(false)))
}

/// Returns when no program has the name `sender` on the bus (or the bus itself is gone).
fn wait_until_gone(sender: &str) -> zbus::Result<()> {
    let conn = CONN.wait();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .add_arg(sender)?
        .build();
    // the watch first, then the look: a program gone in between is noticed by one of them
    let mut gone = zbus::blocking::MessageIterator::for_match_rule(rule, conn, Some(1))?;
    if zbus::blocking::fdo::DBusProxy::new(conn)?.name_has_owner(sender.try_into()?)? {
        // a connection's own name is never given to another one: its first change is its end
        gone.next().transpose()?;
    }
    Ok(())
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<String> {
        ["body", "actions", "icon-static", "persistence", INLINE_REPLY].iter().map(|s| s.to_string()).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, zbus::zvariant::OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let urgency = hints.get("urgency").and_then(|v| u8::try_from(v).ok()).unwrap_or(1).min(2);
        let entry =
            hints.get("desktop-entry").and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").trim_end_matches(".desktop").to_string();
        // an image-path that is an icon's name (not a file) stands in for a missing app icon, as before
        let named = hints.get("image-path").and_then(|v| <&str>::try_from(v).ok()).filter(|p| !p.contains('/')).unwrap_or("");
        let icon = if app_icon.is_empty() { named.to_string() } else { app_icon };
        let image = image_of(&hints);
        let sound = sound_of(&hints);
        let reply = reply_placeholder(&hints);
        let acts: Vec<(String, String)> = actions.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].clone(), clean(&c[1]))).collect();
        let mut n = Notif {
            id: 0,
            app: clean(&app_name),
            entry,
            icon,
            summary: clean(&summary),
            body: clean(&body),
            urgency,
            time: now_secs(),
            actions: acts,
            link: String::new(),
            image,
            sound,
            asks: None,
            from: None,
            reply,
        };
        let sender = header.sender().map(|s| s.as_str()).unwrap_or_default();
        let asks = expire_timeout == 0 && toast_actions(&n).len() > 1;
        // (a program that ends and asks again at once is here before the panel has heard of its end)
        let asker = numbers().anothers(replaces_id, sender).map(String::from);
        if let Some(asker) = asker.filter(|a| (self.is_gone)(a.clone())) {
            numbers().gone(&asker);
        }
        // handed on before anyone else is given a number: the panel hears them in the order of whose each number is
        let mut numbers = numbers();
        let id = numbers.number(replaces_id, sender);
        (n.id, n.asks) = (id, numbers.sent(id, sender, asks));
        let answers = !sender.is_empty() && (!toast_actions(&n).is_empty() || n.takes_reply());
        n.from = answers.then(|| sender.to_string());
        let _ = self.tx.send(NMsg::New(Box::new(n)));
        drop(numbers);
        if asks || answers {
            watch_sender(sender.to_string(), self.tx.clone(), |s| drop(wait_until_gone(s)));
        }
        id
    }

    fn close_notification(&self, #[zbus(header)] header: zbus::message::Header<'_>, id: u32) {
        let numbers = numbers();
        // (nobody takes away what another program waits for)
        if numbers.anothers(id, header.sender().map(|s| s.as_str()).unwrap_or_default()).is_none() {
            let _ = self.tx.send(NMsg::Close(id));
        }
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        // the version is the system's (VERSION at the top of the repository, read when this is built); 1.2 is the spec's
        ("Yggdrasil".into(), "Yggdrasil".into(), include_str!("../../../VERSION").trim_ascii().into(), "1.2".into())
    }
}

/// The notification interface on this bus.
fn serve(bus: zbus::blocking::connection::Builder<'_>, tx: calloop::channel::Sender<NMsg>) -> zbus::Result<zbus::blocking::Connection> {
    bus.name("org.freedesktop.Notifications")?
        .replace_existing_names(true)
        .serve_at("/org/freedesktop/Notifications", Server { tx, is_gone })?
        .build()
}

/// Serves the notification interface. If another program (mako, say) holds the name it tries again every
/// ten seconds, so stopping that program is all it takes to switch over.
pub fn spawn_server(tx: calloop::channel::Sender<NMsg>) {
    std::thread::spawn(move || {
        let mut told = false;
        loop {
            match crate::bus::session().and_then(|b| serve(b, tx.clone())) {
                Ok(conn) => {
                    let _ = CONN.set(conn.clone());
                    eprintln!("yggdrasil-panel: serving notifications");
                    // the connection serves on its own threads; keep this one (and the connection) alive, asleep
                    loop {
                        std::thread::park();
                    }
                }
                Err(e) => {
                    if !told {
                        eprintln!("yggdrasil-panel: notifications not served (another program holds the name?): {e}");
                        told = true;
                    }
                    std::thread::sleep(Duration::from_secs(10));
                }
            }
        }
    });
}

// ------------------------------------------------------------------------------------------------ the compositor's messages

// ------------------------------------------------------------------------------------------------ security alerts

fn severity_rank(s: &str) -> u8 {
    match s {
        "critical" => 2,
        "warning" => 1,
        _ => 0,
    }
}

/// One of an alert's fields: at the top of the monitor's alerts, or under "event" in older ones.
fn alert_field<'a>(v: &'a serde_json::Value, k: &str) -> Option<&'a str> {
    v.get("fields")
        .or_else(|| v.get("event").and_then(|e| e.get("Fields").or_else(|| e.get("fields"))))
        .and_then(|f| f.get(k))
        .and_then(|x| x.as_str())
}

/// The notification for one security alert (a JSON object from the monitor's /v1/alerts), if it is at least `min`
/// ("info", "warning", "critical"). The summary can quote what a hostile file said, so it is only ever
/// shown as text.
pub fn from_alert(v: &serde_json::Value, min: &str, id: u32) -> Option<Notif> {
    let sev = v.get("severity")?.as_str()?;
    if severity_rank(sev) < severity_rank(min) {
        return None;
    }
    // Sarina's evals plant hostile files and fake secrets on purpose: the monitor still catches and keeps those alerts (the evals
    // score them) but marks them practice, and they are not popped up as if they were real
    if alert_field(v, "practice") == Some("1") {
        return None;
    }
    let detector = v.get("detector_id").and_then(|x| x.as_str()).unwrap_or("alert");
    let summary = clean(v.get("summary").and_then(|x| x.as_str()).unwrap_or(""));
    // the monitor's own plain-language next step, when it gives one, under the summary
    let todo = v.get("explain").and_then(|x| x.get("do")).and_then(|x| x.as_str()).map(clean).filter(|t| !t.is_empty());
    let body = match todo {
        Some(t) => format!("{summary}\nWhat to do: {t}"),
        None => summary,
    };
    // a blocked app that connected has a page of its own in Settings
    // a new device on the home network opens the device list
    let link = if detector == "lan-watch" && v.get("event_kind").and_then(|k| k.as_str()) == Some("new_lan_device") {
        "network:devices".to_string()
    } else {
        alert_field(v, "app")
            .filter(|a| !a.is_empty() && detector == "connection-watch")
            .map(|a| format!("apps:{a}"))
            .unwrap_or_else(|| "security:monitor".into())
    };
    Some(Notif {
        id,
        app: security_app().into(),
        entry: String::new(),
        icon: "security-high".into(),
        summary: format!("{} · {}", if sev == "critical" { "Critical" } else { "Warning" }, detector),
        body,
        urgency: if sev == "critical" { 2 } else { 1 },
        time: now_secs(),
        actions: vec![],
        link,
        image: String::new(),
        sound: String::new(),
        asks: None,
        from: None,
        reply: String::new(),
    })
}

/// One GET on the monitor's loopback API: the status and the body. None when it does not answer within `patience`.
fn http_status(addr: &str, path: &str, patience: Duration) -> Option<(u16, String)> {
    let mut s = std::net::TcpStream::connect_timeout(&addr.parse().ok()?, Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(patience)).ok()?;
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let mut text = String::new();
    s.read_to_string(&mut text).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.strip_prefix("HTTP/1.0 ").or_else(|| head.strip_prefix("HTTP/1.1 "))?.get(..3)?.parse().ok()?;
    Some((status, body.to_string()))
}

fn http_get(addr: &str, path: &str) -> Option<String> {
    http_status(addr, path, Duration::from_secs(3)).filter(|(status, _)| *status == 200).map(|(_, body)| body)
}

/// How the panel learns of a new alert without asking again and again: the monitor's `GET /v1/alerts/wait` (Heimdall's
/// docs/CONTRACTS.md) is answered when an alert is raised, or when the time asked for is up. `count` is the monitor's count
/// of alerts the list was last read at; `asks` is set by a monitor that has no such way (it is then asked every few seconds,
/// as before).
#[derive(Default)]
struct AlertWatch {
    count: Option<u64>,
    asks: bool,
}

/// What to do after a wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// The count changed (or is the first one told): read the list.
    Read,
    /// The time was up and nothing came: wait again.
    Again,
    /// The monitor did not answer, had no place to wait or cannot be waited on: read the list in a while, as before.
    Pause,
}

impl AlertWatch {
    /// Waits up to `secs` for the monitor's count to differ from the one kept.
    fn wait(&mut self, addr: &str, secs: u64) -> Next {
        if self.asks {
            return Next::Pause;
        }
        let path = match self.count {
            Some(n) => format!("/v1/alerts/wait?after={n}&timeout={secs}"),
            None => "/v1/alerts/wait".to_string(),
        };
        match http_status(addr, &path, Duration::from_secs(secs + 5)) {
            Some((200, body)) => {
                let told = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v.get("seq")?.as_u64());
                match told {
                    Some(n) if Some(n) != self.count => {
                        self.count = Some(n);
                        Next::Read
                    }
                    Some(_) => Next::Again,
                    None => Next::Pause,
                }
            }
            Some((404, _)) => {
                self.asks = true;
                Next::Pause
            }
            _ => Next::Pause,
        }
    }
}

/// What makes an alert the one already known. A critical one is its words and the moment it is about: `since` for something
/// that stands and that the monitor finds again each time it starts (Heimdall's docs/CONTRACTS.md, "A repeat, or something
/// new"), else its own time. The same words later are another alert, as a second pop-up does less harm than a lost alert
/// (YGG-536). Any other is its words alone, so that a monitor that starts again does not repeat its warnings (YGG-22).
fn alert_key(a: &serde_json::Value) -> String {
    let f = |k: &str| a.get(k).and_then(|x| x.as_str()).unwrap_or("");
    let words = format!("{}|{}|{}|{}|{}", f("detector_id"), f("event_kind"), f("summary"), f("event_text"), f("session_id"));
    if !is_critical(a) {
        return words;
    }
    let when = alert_field(a, "since").filter(|s| !s.is_empty()).unwrap_or(f("time"));
    format!("critical|{when}|{words}")
}

/// The alerts of one poll not seen before, oldest first (each marked seen). On the first poll nothing is new: what is there
/// when the panel starts was there before it (`Feed::missed` looks at those).
fn fresh_alerts(list: &[serde_json::Value], seen: &mut HashSet<String>, first: bool) -> Vec<serde_json::Value> {
    let mut fresh: Vec<serde_json::Value> = list.iter().filter(|a| seen.insert(alert_key(a)) && !first).cloned().collect();
    fresh.sort_by(|a, b| a.get("time").and_then(|x| x.as_str()).cmp(&b.get("time").and_then(|x| x.as_str())));
    fresh
}

fn is_critical(a: &serde_json::Value) -> bool {
    a.get("severity").and_then(|x| x.as_str()) == Some("critical")
}

/// An alert in the file of the known ones: FNV-1a of its key, as an alert's words can quote a conversation.
fn mark(a: &serde_json::Value) -> String {
    let hash = alert_key(a).bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    format!("{hash:016x}")
}

/// How many alerts a reading asks for: all that Heimdall keeps. A critical one among many others is told too.
const ALL_ALERTS: usize = 500;
const KNOWN_MAX: usize = 2 * ALL_ALERTS;
/// The file of the known alerts is never longer than this (a mark takes 19 bytes).
const KNOWN_BYTES: u64 = 64 * 1024;
/// How many notifications one reading makes at most.
const AT_ONCE: usize = 5;

/// The critical alerts this account was told of, or found there when it first signed in (their marks, the newest last). Kept in
/// `file`, so that one raised while no panel ran is announced at the next sign-in, once (YGG-536).
struct Known {
    file: PathBuf,
    marks: Vec<String>,
    /// The file holds them.
    saved: bool,
}

impl Known {
    /// What the file holds, and whether there was none: this account's first start. One that is there and cannot be read as what
    /// it should be tells nothing: everything is announced once more rather than never.
    fn load(file: PathBuf) -> (Known, bool) {
        let text = Known::read(&file);
        let first = text.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let marks: Option<Vec<String>> = text.ok().and_then(|t| serde_json::from_slice(&t).ok());
        (Known { file, saved: marks.is_some(), marks: marks.unwrap_or_default() }, first)
    }

    /// Only a plain file of a sane length: a pipe put in its place would hold up every alert.
    fn read(file: &std::path::Path) -> std::io::Result<Vec<u8>> {
        let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file)?;
        let m = f.metadata()?;
        if !m.is_file() || m.len() > KNOWN_BYTES {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut text = vec![];
        f.take(KNOWN_BYTES).read_to_end(&mut text)?;
        Ok(text)
    }

    fn has(&self, a: &serde_json::Value) -> bool {
        self.marks.contains(&mark(a))
    }

    /// These are known from now on.
    fn note(&mut self, marks: Vec<String>) {
        let mut all = self.marks.clone();
        all.retain(|m| !marks.contains(m));
        all.extend(marks);
        all.drain(..all.len().saturating_sub(KNOWN_MAX));
        if !self.saved || self.marks != all {
            self.marks = all;
            self.saved = self.save().is_ok();
        }
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.file.with_extension("json.tmp");
        let _ = std::fs::remove_file(&tmp);
        std::fs::File::create_new(&tmp)?.write_all(serde_json::json!(self.marks).to_string().as_bytes())?;
        std::fs::rename(&tmp, &self.file)
    }
}

/// A notification of the feed, and the critical alerts it tells of: their marks, known once the list has kept it.
#[derive(Debug)]
struct Told {
    note: Notif,
    marks: Vec<String>,
}

impl Told {
    /// None for an alert that is not announced (`from_alert`).
    fn of(a: &serde_json::Value, min: &str) -> Option<Told> {
        Some(Told { note: from_alert(a, min, next_id())?, marks: if is_critical(a) { vec![mark(a)] } else { vec![] } })
    }

    /// Several critical ones as one that opens their page.
    fn as_one(several: Vec<Told>, title: String) -> Option<Told> {
        let marks = several.iter().flat_map(|t| t.marks.clone()).collect();
        let mut note = several.into_iter().next()?.note;
        note.summary = title;
        note.body = "Click to see them in Settings.".into();
        note.link = "security:monitor".into();
        Some(Told { note, marks })
    }
}

/// What the panel knows of the monitor's alerts, and what it announces of each reading of their list.
struct Feed {
    /// Every alert of this run (`alert_key`).
    seen: HashSet<String>,
    known: Known,
    /// The list was read.
    started: bool,
    /// What the first reading finds is known without a word: this account never had a panel, or announcements were off.
    quiet: bool,
}

impl Feed {
    fn new(file: PathBuf) -> Feed {
        let (known, quiet) = Known::load(file);
        Feed { seen: HashSet::new(), known, started: false, quiet }
    }

    /// Announcements are switched off. When they were off from the start, what is there once they are switched on stays silent.
    fn off(&mut self) {
        self.quiet |= !self.started;
    }

    /// One reading of the list: what is announced of it, oldest first. The caller hands each on and then notes its marks as
    /// known. `judged` are the files the monitor held and a person decided about, asked for only when an alert is about a file.
    fn read(&mut self, list: &[serde_json::Value], min: &str, judged: &dyn Fn() -> Vec<Judged>) -> Vec<Told> {
        let first = !std::mem::replace(&mut self.started, true);
        let fresh = fresh_alerts(list, &mut self.seen, first);
        let mut told: Vec<Told> = if first {
            let old = list.iter().rev().filter(|a| is_critical(a) && (self.quiet || self.known.has(a))).map(mark).collect();
            self.known.note(old);
            self.missed(list, judged).into_iter().collect()
        } else {
            fresh.iter().filter(|a| !is_critical(a) || !self.known.has(a)).filter_map(|a| Told::of(a, min)).collect()
        };
        if told.len() > AT_ONCE {
            // a flood of others must not crowd out a critical one, and critical ones past the last place are told as one
            told.sort_by_key(|t| std::cmp::Reverse(t.note.urgency));
            let critical = told.iter().filter(|t| t.note.urgency == 2).count();
            let rest: Vec<Told> = if critical > AT_ONCE { told.drain(AT_ONCE - 1..critical).collect() } else { vec![] };
            told.truncate(if rest.is_empty() { AT_ONCE } else { AT_ONCE - 1 });
            let title = format!("{} more critical alerts", rest.len());
            told.extend(Told::as_one(rest, title));
        }
        if self.seen.len() > 2000 {
            // only what is in the list now can come again in the next one
            self.seen = list.iter().map(alert_key).collect();
        }
        told
    }

    /// The critical alerts raised since this account last had a panel, as one notification: the alert itself, or how many.
    /// None for a file a person decided about since.
    fn missed(&self, list: &[serde_json::Value], judged: &dyn Fn() -> Vec<Judged>) -> Option<Told> {
        let mut once = HashSet::new();
        let mut new: Vec<&serde_json::Value> =
            list.iter().rev().filter(|a| is_critical(a) && !self.known.has(a) && once.insert(alert_key(a))).collect();
        if new.iter().any(|a| alert_field(a, "sha256").is_some()) {
            let judged = judged();
            new.retain(|a| !judged.iter().any(|j| j.settles(a)));
        }
        let mut told: Vec<Told> = new.iter().filter_map(|a| Told::of(a, "critical")).collect();
        if told.len() > 1 {
            let title = format!("{} critical alerts from earlier", told.len());
            return Told::as_one(told, title);
        }
        let mut one = told.pop()?;
        one.note.summary.push_str(" · from earlier");
        Some(one)
    }
}

/// A file the monitor held and a person decided about: its SHA-256, and when it was confirmed as malware (None: judged good).
struct Judged {
    sha256: String,
    malware: Option<String>,
}

impl Judged {
    /// Whether that decision was about this alert too. One raised after a file was confirmed as malware says it is back.
    fn settles(&self, a: &serde_json::Value) -> bool {
        // both in UTC, to the second: such texts sort as their times do
        let second = |t: &str| t.strip_suffix('Z').and_then(|t| t.get(..19)).map(str::to_string);
        let raised = a.get("time").and_then(|x| x.as_str()).and_then(second);
        alert_field(a, "sha256") == Some(self.sha256.as_str())
            && self.malware.as_ref().is_none_or(|t| second(t).zip(raised).is_some_and(|(judged, raised)| judged > raised))
    }
}

/// The monitor's list of alerts, newest first; None when it did not answer with one.
fn alert_list(addr: &str) -> Option<Vec<serde_json::Value>> {
    let v: serde_json::Value = serde_json::from_str(&http_get(addr, &format!("/v1/alerts?n={ALL_ALERTS}"))?).ok()?;
    Some(v.as_array().or_else(|| v.get("alerts").and_then(|a| a.as_array())).cloned().unwrap_or_default())
}

/// The files the monitor held that a person decided about (`GET /v1/quarantine`): given back (`released`), or confirmed as
/// malware (`immune`). One that waits for its judgement (`held`, `suspect`) is not among them, nor is `reference`, which the
/// monitor also writes by itself when ClamAV knows the file: nobody may have looked yet.
fn judged_files(addr: &str) -> Vec<Judged> {
    let v: serde_json::Value = http_get(addr, "/v1/quarantine").and_then(|b| serde_json::from_str(&b).ok()).unwrap_or_default();
    let judged = |e: &serde_json::Value| {
        let f = |k: &str| e.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let malware = match f("status")?.as_str() {
            "released" => None,
            "immune" => Some(f("confirmed")?),
            _ => return None,
        };
        Some(Judged { sha256: f("sha256")?, malware })
    };
    v.as_array().into_iter().flatten().filter_map(judged).collect()
}

/// Hands the notifications on together, as the list is written once for them all, and waits until it has kept them. The marks of
/// those it has: none of one it could not keep (a full disk, a panel that ends).
fn hand_on(tx: &calloop::channel::Sender<NMsg>, all: Vec<Told>) -> Vec<String> {
    let waits = all.into_iter().map(|Told { note, marks }| {
        let (kept, answer) = std::sync::mpsc::channel();
        let _ = tx.send(NMsg::Alert(Box::new(note), kept));
        (answer, marks)
    });
    let waits: Vec<_> = waits.collect();
    waits.into_iter().filter(|(answer, _)| answer.recv() == Ok(true)).flat_map(|(_, marks)| marks).collect()
}

/// The security monitor's alerts, from its local API (its integration's `api`), as notifications. The panel waits on the
/// monitor for the next alert (`AlertWatch`: one request a minute while nothing happens) and reads the list when one was
/// raised; a monitor that cannot be waited on is asked every 5 seconds, as before. Of what is already there when the panel
/// starts, only critical alerts this account does not know yet are announced (`Feed`). Nothing runs when the operating system
/// has no security monitor.
pub fn spawn_security_alerts(tx: calloop::channel::Sender<NMsg>) {
    let api = || crate::addons::integration("security").and_then(|i| i.loopback("api"));
    let Some(addr) = crate::quick::fixture_monitor().or_else(api) else { return };
    std::thread::spawn(move || {
        let mut feed = Feed::new(yggdrasil_conf::dirs::state().join("security-alerts.json"));
        let mut watch = AlertWatch::default();
        loop {
            let min = yggdrasil_conf::PanelConf::load().security_alerts.as_str();
            if min == "off" {
                // switched off in Settings: looked at again in a while, and nothing is asked of the monitor
                feed.off();
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
            match watch.wait(&addr, 55) {
                Next::Read => {}
                Next::Again => continue,
                Next::Pause => std::thread::sleep(Duration::from_secs(5)),
            }
            let Some(list) = alert_list(&addr) else {
                // it is read again in a moment, not only at the next alert
                watch.count = None;
                std::thread::sleep(Duration::from_secs(5));
                continue;
            };
            let told = feed.read(&list, min, &|| judged_files(&addr));
            // written down as known only once they are kept: a panel that ends in between tells them again
            let kept = hand_on(&tx, told);
            feed.known.note(kept);
        }
    });
}

// ------------------------------------------------------------------------------------------------ the list

#[derive(Clone, Debug, PartialEq)]
pub enum NAct {
    /// Open a group out or fold it.
    Toggle(String),
    /// Open this notification (go to the app).
    Open(u32),
    /// A question's row beside its buttons, where a click does nothing (`Notif::opens`).
    Row(u32),
    /// The row's caret: its whole text, or a line of it again.
    Whole(u32),
    /// Dismiss one without opening it.
    Dismiss(u32),
    ClearGroup(String),
    ClearAll,
    /// Turn Do not disturb on or off (off ends a Focus too).
    ToggleDnd,
    /// Do not disturb for the minutes in the settings.
    Focus,
    /// The Focus that runs ends later (true) or earlier.
    MoveFocus(bool),
    /// One of its buttons, as on its pop-up (`Action::ToastButton`).
    Button(u32, usize),
    /// The row's reply field: typing goes there.
    Reply(u32),
    /// Sends what is typed there.
    Send(u32),
}

impl NAct {
    /// The one notification that a press on it answers or puts away.
    pub fn question(&self) -> Option<u32> {
        match self {
            NAct::Button(id, _) | NAct::Open(id) | NAct::Row(id) | NAct::Send(id) | NAct::Dismiss(id) => Some(*id),
            _ => None,
        }
    }
}

pub type Rect = (f32, f32, f32, f32);

/// Dim text (with high contrast `paint::HC_DIM`).
fn dim() -> Rgba {
    paint::hc_or(tones::night().dim, paint::HC_DIM)
}

/// The list's colours on the notch's card, which is black whatever the style (`quick::pal` has the pane's, which follow it).
pub fn on_black() -> Pal {
    let p = Pal { accent: paint::night_accent(255), on_accent: paint::on_night_accent(), ..quick::pal(true) };
    if paint::high_contrast() {
        return p;
    }
    let white = tones::white;
    Pal { bg: tones::BLACK, text: WHITE, dim: dim(), tile: white(16), hot: white(30), track: white(28), ..p }
}

const HEAD_H: f32 = 54.0;
const ITEM_H: f32 = 46.0;
const FOOT_H: f32 = 34.0;
/// What a line of buttons adds to its row's height, and the reply field too, in this list and in the notification centre's.
pub const BUTTONS_H: f32 = 32.0;

/// From one line of an opened row's text to the next.
pub const LINE_H: f32 = 16.0;
/// A caret's box, and what a line of text beside it leaves to it.
const CARET: f32 = 24.0;
const CARET_ROOM: f32 = 22.0;
/// What a row's title leaves to the time at its right, whatever that says: as much as the widest ones need in this font.
pub fn time_room(fonts: &Fonts) -> f32 {
    ["59 min ago", "23 hours ago", "Nov 30, 2028"].map(|t| paint::text_width(&fonts.regular, 10.5, t)).into_iter().fold(0.0, f32::max) + 8.0
}

/// How a list's row writes its notification: the size of the title and of the text, the width of a line of text with nothing beside
/// it, and whether the closed row has both in one line (the heading of an app with a single notification).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub title: f32,
    pub text: f32,
    pub width: f32,
    pub joined: bool,
}

/// What a list's row shows of its notification's text: the lines of the title and of the text (a closed row has one of each at most,
/// and one that is `joined` only the latter), and whether there is more than a closed row can show, so that it has a caret.
#[derive(Clone, Debug)]
pub struct Text {
    look: Look,
    pub title: Vec<String>,
    pub text: Vec<String>,
    pub long: bool,
    /// How much higher than a closed row the open one has been (`Store::whole`).
    high: f32,
}

impl Text {
    /// `whole`: all of it. (Widths grow with the size of the letters, so lines broken at one scale are right at every other.)
    fn new(n: &Notif, look: Look, whole: bool, fonts: &Fonts) -> Text {
        let (title, text) = if n.summary.is_empty() { (n.body.as_str(), "") } else { (n.summary.as_str(), n.body.as_str()) };
        let lines = |bold: bool, text: &str, beside: f32, most: usize| {
            let (font, size) = if bold { (&fonts.bold, look.title) } else { (&fonts.regular, look.text) };
            crate::fylgja::wrap(font, size, text, look.width - beside, most)
        };
        let time_room = time_room(fonts);
        let beside_title = if look.joined { CARET_ROOM } else { time_room };
        let both = in_a_line(n);
        let (head, line) = if look.joined { ("", both.as_str()) } else { (title, text) };
        let ((mut title_lines, more), (mut text_lines, more_text)) = (lines(true, head, time_room, 1), lines(false, line, 0.0, 1));
        let long = more || more_text;
        if long && whole {
            title_lines = lines(true, title, beside_title, usize::MAX).0;
            text_lines = lines(false, text, CARET_ROOM, usize::MAX).0;
        } else if long {
            text_lines = lines(false, line, CARET_ROOM, 1).0;
        }
        Text { look, title: title_lines, text: text_lines, long, high: 0.0 }
    }

    /// How much higher than a closed row the row is.
    pub fn more(&self) -> f32 {
        let closed = if self.look.joined { 1 } else { 2 };
        self.high.max((self.title.len() + self.text.len()).saturating_sub(closed) as f32 * LINE_H)
    }
}

/// A notification's title and text as one.
fn in_a_line(n: &Notif) -> String {
    let between = if n.summary.is_empty() || n.body.is_empty() { "" } else { ": " };
    format!("{}{between}{}", n.summary, n.body)
}

enum Row<'a> {
    Head(&'a Group),
    Item(&'a Notif),
}

impl<'a> Row<'a> {
    /// The notification the row is of: one that is a group by itself has the heading.
    fn one(&self) -> Option<&'a Notif> {
        match self {
            Row::Head(g) => g.items.first().filter(|_| g.items.len() == 1),
            Row::Item(n) => Some(n),
        }
    }

    /// How it writes it in a list `w` wide.
    fn look(&self, w: f32) -> Look {
        match self {
            Row::Head(_) => Look { title: 11.5, text: 11.5, width: w - 62.0, joined: true },
            Row::Item(_) => Look { title: 12.0, text: 11.0, width: w - 44.0, joined: false },
        }
    }

    fn line(&self, store: &Store) -> Line {
        let height = match self {
            Row::Head(_) => HEAD_H,
            Row::Item(_) => ITEM_H,
        };
        self.one().map_or(Line { height, ..Line::default() }, |n| store.line(n, height))
    }
}

/// The list's rows: each group's heading, and under it all of its notifications when it is opened out. Folded, it still shows
/// the questions in it that wait, with their buttons.
fn rows<'a>(groups: &'a [Group], store: &Store) -> Vec<Row<'a>> {
    let mut v = vec![];
    for g in groups {
        v.push(Row::Head(g));
        if g.items.len() > 1 {
            let open = store.expanded.contains(&g.key);
            v.extend(g.items.iter().filter(|n| open || n.asks.is_some() || store.whole.contains_key(&n.id)).map(Row::Item));
        }
    }
    v
}

/// What a key does in the open list (`Store::key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKey {
    /// The keyboard goes to this place in the list: a notification's id, and what of its row.
    Focus(u32, On),
    /// It leaves the list, past the first or the last.
    Leave,
    Press(u32, On),
    /// The list scrolls by so many steps.
    Turn(i32),
    Nothing,
}

fn over(p: (f32, f32), r: Rect) -> bool {
    paint::over(p, r)
}

/// The app's icon, or a coloured disc with its first letter when the theme has none. A symbolic icon has no colour of its own
/// and is drawn in `ink`, the colour of the text beside it (it came out black on the black card, YGG-474).
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn draw_app_icon(
    pix: &mut Pixmap,
    s: f32,
    icons: &mut Icons,
    fonts: &Fonts,
    name: &str,
    icon: &str,
    image: &str,
    x: f32,
    y: f32,
    size: f32,
    urgent: bool,
    ink: Rgba,
) {
    let px = (size * s) as u32;
    icons.waiting = false;
    // the picture the notification came with, in the icon's place
    if image.starts_with('/') {
        if let Some(ic) = icons.get(image, px) {
            paint::draw_pixmap(pix, ic, (x * s) as i32, (y * s) as i32);
            return;
        }
    }
    let candidates = [icon.to_string(), name.to_lowercase(), name.to_lowercase().replace(' ', "-"), "application-default-icon".into()];
    for c in candidates.iter().filter(|c| !c.is_empty() && !c.contains('/')) {
        // (what is on its way has the letter in its place, not the next best)
        if icons.waiting {
            break;
        }
        if c.ends_with("-symbolic") {
            if let Some(ic) = icons.get_tinted(c, px, ink) {
                paint::draw_pixmap(pix, ic, (x * s) as i32, (y * s) as i32);
                return;
            }
        }
        if let Some(ic) = icons.get(c, px) {
            paint::draw_app(pix, ic, (x * s) as i32, (y * s) as i32);
            return;
        }
    }
    let (col, ink) = if urgent { (tones::status().red, WHITE) } else { (paint::accent(255), paint::on_accent()) };
    paint::fill_circle(pix, (x + size / 2.0) * s, (y + size / 2.0) * s, size / 2.0 * s, col);
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
    let lw = paint::text_width(&fonts.bold, size * 0.5 * s, &letter);
    paint::draw_text(pix, &fonts.bold, size * 0.5 * s, (x + size / 2.0) * s - lw / 2.0, (y + size / 2.0) * s, ink, &letter);
}

fn fit(font: &paint::Face, size: f32, text: &str, max: f32) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    crate::fylgja::fit(font, size, line, max)
}

/// Draws lines of text under each other, the middle of the first at `y`, but for those out of the list's `sight` (from, to).
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and font, then what to draw and where
pub fn paint_lines(
    pix: &mut Pixmap,
    s: f32,
    (font, size): (&paint::Face, f32),
    (x, y): (f32, f32),
    lines: &[String],
    ink: Rgba,
    sight: (f32, f32),
) {
    for (i, line) in lines.iter().enumerate() {
        let y = y + i as f32 * LINE_H;
        if y + LINE_H > sight.0 && y - LINE_H < sight.1 {
            paint::draw_text(pix, font, size * s, x * s, y * s, ink, line);
        }
    }
}

/// The caret of a row whose text does not fit, its middle at `at`: pointing down, or up while the whole text shows. `focus`: the
/// keyboard is on it. Its place.
pub fn paint_caret(pix: &mut Pixmap, s: f32, at: (f32, f32), whole: bool, p: &Pal, pointer: (f32, f32), focus: bool) -> Rect {
    let r = (at.0 - CARET / 2.0, at.1 - CARET / 2.0, CARET, CARET);
    crate::centre::caret(pix, s, at, whole, if over(pointer, r) { p.text } else { p.dim });
    if focus {
        let (x, y, w) = ((r.0 + 1.75) * s, (r.1 + 1.75) * s, (CARET - 3.5) * s);
        paint::stroke_rounded(pix, x, y, w, w, 6.0 * s, 1.5 * s, p.accent);
    }
    r
}

/// What `paint_list` draws from (and the notification centre's list): the notifications, and how long ago each says it came.
pub fn list_key(k: &mut Key, store: &Counted<Store>, now: u64) {
    k.add(store);
    store.iter().for_each(|n| _ = k.add(ago(n.time, now)));
}

/// Do not disturb and Focus as the list's foot shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Dnd {
    pub on: bool,
    /// When the Focus that runs ends, as the clock shows it. The time and not what is left of it: that would be drawn every minute.
    pub until: Option<String>,
    /// How long the next one lasts.
    pub minutes: u32,
}

impl Default for Dnd {
    fn default() -> Dnd {
        Dnd::of(&yggdrasil_conf::PanelConf::default())
    }
}

impl Dnd {
    pub fn of(c: &yggdrasil_conf::PanelConf) -> Dnd {
        let until = (c.notify_dnd && c.notify_dnd_until != 0).then(|| crate::centre::time_of(c.notify_dnd_until, c.clock_24h));
        Dnd { on: c.notify_dnd, until, minutes: c.focus_minutes }
    }
}

/// Draws the grouped list inside `area` (logical px; `s` the scale) in the colours `p`, from where it is scrolled to, and returns
/// what can be clicked, last drawn on top. The first row is cut off where the room ends when it is higher than that, and so is one
/// whose whole text shows; any other is drawn whole or not at all. The bottom strip holds "Clear all".
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn paint_list(
    pix: &mut Pixmap,
    s: f32,
    area: Rect,
    store: &Store,
    p: &Pal,
    pointer: (f32, f32),
    now: u64,
    fonts: &Fonts,
    icons: &mut Icons,
) -> Vec<(Rect, NAct)> {
    let mut hits: Vec<(Rect, NAct)> = vec![];
    let (ax, ay, aw, ah) = area;
    // (on a very small screen the month reaches down to here: its days are not drawn over)
    if ah < FOOT_H {
        return hits;
    }
    let groups = store.groups();
    if groups.is_empty() {
        let msg = "No notifications";
        let w = paint::text_width(&fonts.regular, 13.0 * s, msg);
        paint::draw_text(pix, &fonts.regular, 13.0 * s, (ax + aw / 2.0) * s - w / 2.0, (ay + ah / 2.0 - 10.0) * s, p.dim, msg);
    }
    let sight = (ay, ay + ah - FOOT_H);
    let mut y = ay - store.scroll.into;
    for (i, row) in rows(&groups, store).iter().enumerate().skip(store.scroll.row) {
        let h = row.line(store).height;
        let whole = row.one().is_some_and(|n| store.is_whole(n.id) == Some(true));
        if sight.1 <= y || (y + h > sight.1 + 0.5 && i > store.scroll.row && !whole) {
            break;
        }
        let draw =
            |pix: &mut Pixmap, parts: &mut _| paint_row(pix, s, store, row, (ax, y, aw), sight, p, pointer, now, fonts, icons, parts);
        hits.extend(in_sight(pix, s, (ax, y, aw, h), sight, draw));
        y += h;
    }
    foot(pix, s, area, store, p, pointer, fonts, &mut hits);
    hits
}

/// The list's foot: how many there are (where there is room for it), Do not disturb and Focus, or the Focus that runs between minus and
/// plus, and Clear all.
#[allow(clippy::too_many_arguments)]
fn foot(
    pix: &mut Pixmap,
    s: f32,
    (ax, ay, aw, ah): Rect,
    store: &Store,
    p: &Pal,
    pointer: (f32, f32),
    fonts: &Fonts,
    hits: &mut Vec<(Rect, NAct)>,
) {
    const H: f32 = 22.0;
    let y = ay + ah - FOOT_H + 6.0;
    let mid = (y + H / 2.0) * s;
    // from the right to the left, each up to `end`
    let mut end = ax + aw - 2.0;
    let mut ground = |pix: &mut Pixmap, w: f32, lit: bool, act: NAct| {
        let b = (end - w, y, w, H);
        end = b.0 - 6.0;
        let (ground, ink) = match (lit, over(pointer, b)) {
            (true, _) => (p.accent, p.on_accent),
            (false, hot) => (if hot { p.hot } else { p.tile }, p.text),
        };
        paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 11.0 * s, ground);
        hits.push((b, act));
        (b.0, ink)
    };
    let mut pill = |pix: &mut Pixmap, label: &str, lit: bool, act: NAct| {
        let bold = act == NAct::ClearAll;
        let (font, size, pad) = if bold { (&fonts.bold, 11.5, 10.0) } else { (&fonts.regular, 11.0, 9.0) };
        let w = paint::text_width(font, size * s, label) / s + 2.0 * pad;
        let (x, ink) = ground(pix, w, lit, act);
        paint::draw_text(pix, font, size * s, (x + pad) * s, mid, ink, label);
    };
    pill(pix, "Clear all", false, NAct::ClearAll);
    match &store.dnd.until {
        None => {
            pill(pix, &format!("Focus {} min", store.dnd.minutes), false, NAct::Focus);
            pill(pix, "Do not disturb", store.dnd.on, NAct::ToggleDnd);
        }
        Some(until) => {
            pill(pix, "+", false, NAct::MoveFocus(true));
            pill(pix, &format!("Focus until {until}"), true, NAct::ToggleDnd);
            pill(pix, "\u{2212}", false, NAct::MoveFocus(false));
        }
    }
    let count = format!("{} notification{}", store.len(), if store.len() == 1 { "" } else { "s" });
    if ax + 6.0 + paint::text_width(&fonts.regular, 11.5 * s, &count) / s <= end {
        paint::draw_text(pix, &fonts.regular, 11.5 * s, (ax + 6.0) * s, mid, p.dim, &count);
    }
}

/// Draws a row of a list, at `r`, cut off where the list ends (`sight`: from, to). Its parts that can be clicked: of one that is cut off
/// what is left, but no button and no caret, which take a press only when they are drawn whole.
pub fn in_sight(
    pix: &mut Pixmap,
    s: f32,
    r: Rect,
    sight: (f32, f32),
    draw: impl FnOnce(&mut Pixmap, &mut Vec<(Rect, NAct)>),
) -> Vec<(Rect, NAct)> {
    let mut parts = vec![];
    if r.1 < sight.0 || r.1 + r.3 > sight.1 + 0.5 {
        paint::between(pix, (r.0 * s, r.1 * s, r.2 * s, r.3 * s), (sight.0 * s, sight.1 * s), |pix| draw(pix, &mut parts));
    } else {
        draw(pix, &mut parts);
    }
    let left = |((x, y, w, h), act): (Rect, NAct)| {
        if y >= sight.0 && y + h <= sight.1 + 0.5 {
            return Some(((x, y, w, h), act));
        }
        let (from, to) = (y.max(sight.0), (y + h).min(sight.1));
        (to > from && !matches!(act, NAct::Button(..) | NAct::Whole(_) | NAct::Reply(_) | NAct::Send(_)))
            .then_some(((x, from, w, to - from), act))
    };
    parts.into_iter().filter_map(left).collect()
}

/// One row of the list from (`x`, `y`), `w` wide, and its parts that can be clicked.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, colours, fonts and icons, then what to draw and where
fn paint_row(
    pix: &mut Pixmap,
    s: f32,
    store: &Store,
    row: &Row,
    (ax, y, aw): (f32, f32, f32),
    sight: (f32, f32),
    p: &Pal,
    pointer: (f32, f32),
    now: u64,
    fonts: &Fonts,
    icons: &mut Icons,
    hits: &mut Vec<(Rect, NAct)>,
) {
    let h = row.line(store).height;
    let own = row.one().map(|n| (n, store.text(n, row.look(aw), fonts)));
    let focus = |id: u32| store.focus.filter(|f| f.0 == id).map(|f| f.1);
    let (bold, regular) = (&fonts.bold, &fonts.regular);
    // the caret at the right of its text, and its buttons and its reply field under it
    let caret = |pix: &mut Pixmap, at: (f32, f32), hits: &mut Vec<(Rect, NAct)>| {
        let Some((n, _)) = own.as_ref().filter(|(_, t)| t.long) else { return };
        let whole = store.is_whole(n.id) == Some(true);
        hits.push((paint_caret(pix, s, at, whole, p, pointer, focus(n.id) == Some(On::Caret)), NAct::Whole(n.id)));
    };
    let question = |pix: &mut Pixmap, at: (f32, f32), right: f32, hits: &mut Vec<(Rect, NAct)>| {
        let Some((n, _)) = own.as_ref() else { return };
        paint_answers(pix, s, fonts, store, n, at, right, p, pointer, hits);
    };
    match row {
        Row::Head(g) => {
            let r = (ax, y, aw, h - 4.0);
            let hot = over(pointer, r);
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 12.0 * s, if hot { p.hot } else { p.tile });
            let top = &g.items[0];
            let urgent = g.items.iter().any(|n| n.urgency == 2);
            draw_app_icon(pix, s, icons, fonts, &g.name, &g.icon, "", ax + 10.0, y + 9.0, 30.0, urgent, p.text);
            let text_x = ax + 50.0;
            let right = ax + aw - 12.0;
            let t = ago(top.time, now);
            let tw = paint::text_width(regular, 10.5 * s, &t) / s;
            paint::draw_text(pix, regular, 10.5 * s, (right - tw) * s, (y + 15.0) * s, p.dim, &t);
            let mut name_right = right - tw - 8.0;
            if own.is_none() {
                let badge = g.items.len().to_string();
                let bw = (paint::text_width(bold, 10.5 * s, &badge) / s + 12.0).max(20.0);
                let (ground, ink) = if urgent { (tones::status().red, WHITE) } else { (p.accent, p.on_accent) };
                paint::fill_rounded(pix, (right - bw) * s, (y + 27.0) * s, bw * s, 17.0 * s, 8.5 * s, ground);
                let lw = paint::text_width(bold, 10.5 * s, &badge);
                paint::draw_text(pix, bold, 10.5 * s, (right - bw / 2.0) * s - lw / 2.0, (y + 35.5) * s, ink, &badge);
                name_right = name_right.min(right - 4.0);
            }
            let name = fit(bold, 12.5 * s, &g.name, (name_right - text_x) * s);
            paint::draw_text(pix, bold, 12.5 * s, text_x * s, (y + 15.0) * s, p.text, &name);
            if let Some((_, text)) = &own {
                let under = y + 34.0 + text.title.len() as f32 * LINE_H;
                paint_lines(pix, s, (bold, 11.5), (text_x, y + 34.0), &text.title, p.text, sight);
                paint_lines(pix, s, (regular, 11.5), (text_x, under), &text.text, p.dim, sight);
                hits.push((r, top.row_act()));
                caret(pix, (right - 5.0, y + 34.0), hits);
                question(pix, (text_x, y + HEAD_H - 6.0 + text.more()), right, hits);
            } else {
                // of several the newest, in a line beside their number
                let (newest, _) = crate::fylgja::wrap(regular, 11.5, &in_a_line(top), right - text_x - 30.0, 1);
                paint_lines(pix, s, (regular, 11.5), (text_x, y + 34.0), &newest, p.dim, sight);
                hits.push((r, NAct::Toggle(g.key.clone())));
            }
            if hot {
                let x = (right - tw - 22.0, y + 3.0, 14.0, 14.0);
                // the small x on the header: clear the group
                let ink = if over(pointer, x) { p.text } else { p.dim };
                paint::draw_text(pix, bold, 13.0 * s, x.0 * s, (x.1 + 7.0) * s, ink, "×");
                hits.push((x, NAct::ClearGroup(g.key.clone())));
            }
        }
        Row::Item(n) => {
            let r = (ax + 14.0, y, aw - 14.0, h - 4.0);
            let hot = over(pointer, r);
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 10.0 * s, if hot { p.hot } else { p.tile });
            let right = r.0 + r.2 - 10.0;
            let t = ago(n.time, now);
            let tw = paint::text_width(regular, 10.0 * s, &t) / s;
            paint::draw_text(pix, regular, 10.0 * s, (right - tw) * s, (y + 13.0) * s, p.dim, &t);
            if n.urgency == 2 {
                paint::fill_circle(pix, (r.0 + 9.0) * s, (y + 13.0) * s, 3.0 * s, tones::status().red);
            }
            let tx = r.0 + 20.0;
            let text = store.text(n, row.look(aw), fonts);
            let under = y + 30.0 + text.title.len().saturating_sub(1) as f32 * LINE_H;
            paint_lines(pix, s, (bold, 12.0), (tx, y + 13.0), &text.title, p.text, sight);
            paint_lines(pix, s, (regular, 11.0), (tx, under), &text.text, p.dim, sight);
            hits.push((r, n.row_act()));
            caret(pix, (right - 5.0, y + 30.0), hits);
            question(pix, (tx, y + ITEM_H - 4.0 + text.more()), right, hits);
            if hot {
                let x = (right - tw - 16.0, y + 3.0, 14.0, 14.0);
                let ink = if over(pointer, x) { p.text } else { p.dim };
                paint::draw_text(pix, bold, 13.0 * s, x.0 * s, (x.1 + 7.0) * s, ink, "×");
                hits.push((x, NAct::Dismiss(n.id)));
            }
        }
    }
}

/// How an app's buttons look: their text and ground, their outline if they have one, and the ground and text of the one pointed at.
pub struct ButtonLook {
    pub ink: Rgba,
    pub ground: Rgba,
    pub line: Option<Rgba>,
    pub accent: Rgba,
    pub lit: Rgba,
}

impl ButtonLook {
    /// On a card in these colours; outlined with high contrast.
    pub fn of(p: &Pal) -> ButtonLook {
        let hc = paint::high_contrast();
        ButtonLook {
            ink: p.text,
            ground: if hc { p.tile } else { p.track },
            line: hc.then_some(p.border),
            accent: p.accent,
            lit: p.on_accent,
        }
    }
}

/// An app's buttons beside each other from `at`, as wide as their labels want within `room` (`button_widths`): where each one
/// is. `lit`: whether the pointer is on one; `focus`: the one the keyboard is on, with a ring in the accent round it.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and fonts, then what to draw, where, its look and state
pub fn paint_buttons(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    acts: &[&(String, String)],
    at: (f32, f32),
    room: f32,
    look: &ButtonLook,
    lit: impl Fn(usize, Rect) -> bool,
    focus: Option<usize>,
) -> Vec<Rect> {
    let wanted: Vec<f32> = acts.iter().map(|(_, l)| paint::text_width(&fonts.bold, 11.5 * s, l) / s + 24.0).collect();
    let widths = button_widths(&wanted, room - 8.0 * acts.len().saturating_sub(1) as f32);
    let mut x = at.0;
    let mut out = vec![];
    for (i, (_, label)) in acts.iter().enumerate() {
        let b = (x, at.1, widths[i], 26.0);
        let label = if b.2 < wanted[i] { &fit(&fonts.bold, 11.5 * s, label, (b.2 - 24.0) * s) } else { label };
        let on = lit(i, b);
        let (ground, ink) = if on { (look.accent, look.lit) } else { (look.ground, look.ink) };
        paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 13.0 * s, ground);
        // an outline of `width` (in units) `out` units outside the button
        let mut line = |out: f32, width: f32, c: Rgba| {
            let (d, r) = (out - width / 2.0, 13.0 + out - width / 2.0);
            paint::stroke_rounded(pix, (b.0 - d) * s, (b.1 - d) * s, (b.2 + 2.0 * d) * s, (b.3 + 2.0 * d) * s, r * s, width * s, c);
        };
        if let Some(c) = look.line.filter(|_| !on) {
            line(0.0, 1.0, c);
        }
        if focus == Some(i) {
            line(3.0, 1.5, look.accent);
        }
        paint::draw_text(pix, &fonts.bold, 11.5 * s, (b.0 + 12.0) * s, (b.1 + 13.0) * s, ink, label);
        out.push(b);
        x += b.2 + 8.0;
    }
    out
}

/// What a row of a list has under its text, from `at` to `right`: its buttons, and under them the reply field with its Send.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and fonts, then what to draw, where, its colours and state
pub fn paint_answers(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    store: &Store,
    n: &Notif,
    at: (f32, f32),
    right: f32,
    p: &Pal,
    pointer: (f32, f32),
    hits: &mut Vec<(Rect, NAct)>,
) {
    let on = store.focus.filter(|f| f.0 == n.id).map(|f| f.1);
    let (acts, mut y) = (n.list_buttons(), at.1);
    if !acts.is_empty() {
        let focus = on.and_then(|on| if let On::Button(i) = on { Some(i) } else { None });
        let lit = |_, r| over(pointer, r);
        let places = paint_buttons(pix, s, fonts, &acts, (at.0, y), right - at.0, &ButtonLook::of(p), lit, focus);
        hits.extend(places.into_iter().enumerate().map(|(i, r)| (r, NAct::Button(n.id, i))));
        y += BUTTONS_H;
    }
    if n.list_reply() {
        let look = ReplyLook::of(p);
        let [field, send] =
            paint_reply(pix, s, fonts, n, store.reply.as_ref(), (at.0, y), right, &look, |_, r| over(pointer, r), on == Some(On::Reply));
        hits.extend([(field, NAct::Reply(n.id)), (send, NAct::Send(n.id))]);
    }
}

/// How a reply field and its Send look: the text, what is grey in it, the ground of the field and of Send with nothing to send
/// (plain, and pointed at), their outline if they have one, and the ground and text of a Send that is ready.
pub struct ReplyLook {
    ink: Rgba,
    dim: Rgba,
    field: [Rgba; 2],
    send: [Rgba; 2],
    line: Option<Rgba>,
    accent: Rgba,
    on_accent: Rgba,
}

impl ReplyLook {
    /// On a pop-up, which is black whatever the style.
    pub fn on_toast() -> ReplyLook {
        ReplyLook {
            ink: WHITE,
            dim: dim(),
            field: [tones::white(18), tones::white(34)],
            send: [tones::white(28), tones::white(40)],
            line: None,
            accent: paint::night_accent(255),
            on_accent: paint::on_night_accent(),
        }
    }

    /// On a card in these colours: the field has the ground of the list itself, on which its grey text reads as well as the card's.
    fn of(p: &Pal) -> ReplyLook {
        let send = if paint::high_contrast() { [p.tile, p.hot] } else { [p.track, p.hot] };
        let field = [(p.bg.0, p.bg.1, p.bg.2, 255); 2];
        ReplyLook { ink: p.text, dim: p.dim, field, send, line: Some(p.border), accent: p.accent, on_accent: p.on_accent }
    }
}

/// A field of one line, and the button behind it.
pub struct Field<'a> {
    pub text: &'a str,
    /// The grey text while nothing is typed.
    pub hint: &'a str,
    pub typing: bool,
    pub button: &'a str,
    /// The button does something now: it is in the accent.
    pub ready: bool,
}

/// The reply field of `n` from `at`, with its Send ending at `right`: where the two are. `lit`: whether the pointer is on the field
/// (0) or on Send (1); `focus`: the keyboard is on the field, whose outline is in the accent then and while it is typed into.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and fonts, then what to draw, where, its look and state
fn paint_reply(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    n: &Notif,
    reply: Option<&Reply>,
    at: (f32, f32),
    right: f32,
    look: &ReplyLook,
    lit: impl Fn(usize, Rect) -> bool,
    focus: bool,
) -> [Rect; 2] {
    let (text, typing) = reply.filter(|r| r.id == n.id).map_or(("", false), |r| (r.text.as_str(), r.typing));
    let field = Field { text, hint: n.reply_hint(), typing, button: "Send", ready: reply_text(text).is_some() };
    paint_field(pix, s, fonts, &field, at, right, look, lit, focus)
}

/// `paint_reply` for any field.
#[allow(clippy::too_many_arguments)] // the same
pub fn paint_field(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    &Field { text, hint, typing, button, ready }: &Field,
    (x, y): (f32, f32),
    right: f32,
    look: &ReplyLook,
    lit: impl Fn(usize, Rect) -> bool,
    focus: bool,
) -> [Rect; 2] {
    let sw = paint::text_width(&fonts.bold, 11.5 * s, button) / s + 24.0;
    let f = (x, y, right - x - sw - 8.0, 26.0);
    let b = (right - sw, y, sw, 26.0);
    let outline = |pix: &mut Pixmap, r: Rect, c: Rgba| {
        paint::stroke_rounded(pix, (r.0 + 0.5) * s, (r.1 + 0.5) * s, (r.2 - 1.0) * s, (r.3 - 1.0) * s, 13.0 * s, s, c);
    };
    let ground = look.field[usize::from(lit(0, f) && !typing)];
    paint::fill_rounded(pix, f.0 * s, f.1 * s, f.2 * s, f.3 * s, 13.0 * s, ground);
    if let Some(c) = if typing || focus { Some(look.accent) } else { look.line } {
        outline(pix, f, c);
    }
    let inner = (f.2 - 24.0) * s;
    let mut caret_x = f.0 + 12.0;
    let (words, ink) = if text.is_empty() {
        (fit(&fonts.regular, 11.5 * s, hint, inner), look.dim)
    } else {
        (tail_fit(&fonts.regular, 11.5 * s, text, inner), look.ink)
    };
    paint::draw_text(pix, &fonts.regular, 11.5 * s, (f.0 + 12.0) * s, (f.1 + 13.0) * s, ink, &words);
    if !text.is_empty() {
        caret_x += paint::text_width(&fonts.regular, 11.5 * s, &words) / s + 1.0;
    }
    // a caret that stands still (a blinking one would wake the panel twice a second)
    if typing {
        paint::fill_rounded(pix, caret_x * s, (f.1 + 6.0) * s, (1.5 * s).max(1.0), 14.0 * s, 0.0, look.accent);
    }
    let ground = if ready { look.accent } else { look.send[usize::from(lit(1, b))] };
    paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 13.0 * s, ground);
    if let Some(c) = look.line.filter(|_| !ready && paint::high_contrast()) {
        outline(pix, b, c);
    }
    let ink = if ready { look.on_accent } else { look.dim };
    paint::draw_text(pix, &fonts.bold, 11.5 * s, (b.0 + 12.0) * s, (b.1 + 13.0) * s, ink, button);
    [f, b]
}

// ------------------------------------------------------------------------------------------------ one press, one question

/// How long a question has to be shown in one place before a press there counts (`Seen`).
pub fn seen_for() -> Duration {
    tests_ms("YGGDRASIL_PANEL_SEEN_MS").unwrap_or(Duration::from_millis(500))
}

/// A time the tests give their panel in place of its own, in milliseconds (packages/compositor/tests/apps.rs); a release build
/// never looks.
pub fn tests_ms(var: &str) -> Option<Duration> {
    let ms = cfg!(debug_assertions).then(|| std::env::var(var).ok()).flatten()?;
    ms.parse().ok().map(Duration::from_millis)
}

/// A text that changed this many times, each time less than `STILL` after the last, goes on changing (a counter): from then on a
/// change of it is nothing new, until it has stood still that long.
const CHANGES: u32 = 3;
const STILL: Duration = Duration::from_secs(2);

/// A question as a surface shows it: what it says, where it and its buttons are, and since when that is so.
struct Shown {
    id: u32,
    asks: Vec<String>,
    text: String,
    places: Vec<Rect>,
    /// Since when it is where it is, whatever it says.
    there: Instant,
    /// Since when it is there as it is.
    since: Instant,
    /// When its text last changed (or it came), and how often it did, each time less than `STILL` after the last.
    changed: Instant,
    times: u32,
}

/// The waiting questions a surface shows. One press answers one question, and never one that was not there to be read: as one is
/// answered the next slides into its place, a new one shifts the others, and a program changes what its own says, all of it under a
/// finger already on its way down. So a question takes a press only when it has been where it is, as it is, for `seen_for`; one
/// whose text goes on changing (`CHANGES`) when the rest of it has. Nothing is timed: the press is compared with when that began.
#[derive(Default)]
pub struct Seen(Vec<Shown>);

/// What a question asks, but for its text: who asks, its app's name, its title and its buttons.
fn asks(n: &Notif) -> Vec<&str> {
    let buttons = toast_actions(n).into_iter().flat_map(|(k, l)| [k.as_str(), l.as_str()]);
    let who = n.asks.as_ref().map_or("", |a| &a.name);
    [who, n.app.as_str(), &n.summary].into_iter().chain(buttons).collect()
}

/// Whether `n` is the question `old` with only its text changed.
pub fn same_question(old: &Notif, n: &Notif) -> bool {
    old.asks.is_some() && asks(old) == asks(n)
}

impl Seen {
    /// The surface was drawn at `now` with these `parts`. (The x is left out: it is there only while its row is pointed at.)
    pub fn drawn(&mut self, store: &Store, parts: &[(Rect, NAct)], now: Instant) {
        let mut shown: Vec<Shown> = vec![];
        for (r, act) in parts {
            let (NAct::Button(id, _) | NAct::Open(id) | NAct::Row(id)) = act else { continue };
            if let Some(q) = shown.iter_mut().find(|q| q.id == *id) {
                q.places.push(*r);
            } else if let Some(n) = store.get(*id).filter(|n| n.asks.is_some()) {
                shown.push(Shown {
                    id: *id,
                    asks: asks(n).into_iter().map(String::from).collect(),
                    text: n.body.clone(),
                    places: vec![*r],
                    there: now,
                    since: now,
                    changed: now,
                    times: 0,
                });
            }
        }
        for q in &mut shown {
            let Some(b) = self.0.iter().find(|b| b.id == q.id) else { continue };
            let (moved, other) = (b.places != q.places, b.asks != q.asks);
            if !moved {
                q.there = b.there;
            }
            if b.text == q.text {
                (q.changed, q.times) = (b.changed, b.times);
            } else {
                q.times = if now - b.changed < STILL { b.times + 1 } else { 1 };
            }
            if !moved && !other && (b.text == q.text || q.times > CHANGES) {
                q.since = b.since;
            }
        }
        self.0 = shown;
    }

    /// Whether every question that was drawn still waits.
    pub fn all_wait(&self, store: &Store) -> bool {
        self.0.iter().all(|q| store.get(q.id).is_some_and(|n| n.asks.is_some()))
    }

    /// Where question `id` and its buttons are; nothing when it is not here or no question.
    pub fn places(&self, id: u32) -> &[Rect] {
        self.0.iter().find(|q| q.id == id).map_or(&[], |q| &q.places)
    }

    /// What lay over the places that are `under` it went at `now`: a question there counts as shown from then on.
    pub fn uncovered(&mut self, under: impl Fn(Rect) -> bool, now: Instant) {
        self.0.iter_mut().filter(|q| q.places.iter().any(|r| under(*r))).for_each(|q| (q.there, q.since) = (now, now));
    }

    /// Whether a press made at `at` on `act` counts. What only puts a question away (its x, and what takes several away at once, for
    /// each that is in view) waits until it has been there that long, not for what it says: one that changes on and on can be put
    /// away. `screen`: since when the surface's screen shows the desktop at all, asked only about a question (None: not known).
    pub fn takes(&self, store: &Store, act: &NAct, at: Instant, screen: impl Fn() -> Option<Instant>) -> bool {
        let long = |since: Instant| at.saturating_duration_since(since) >= seen_for();
        let screen = LazyCell::new(screen);
        let shown = |n: &Notif| self.0.iter().find(|q| q.id == n.id);
        let there = |q: &Shown| long(q.there) && screen.is_none_or(long);
        // (what it says now may not be drawn yet)
        let going_on = |q: &Shown| q.times >= CHANGES && at.saturating_duration_since(q.changed) < STILL;
        let read = |q: &Shown, n: &Notif| q.asks == asks(n) && (q.text == n.body || going_on(q)) && long(q.since) && there(q);
        let mut waiting = store.items.iter().filter(|n| n.asks.is_some());
        match act {
            NAct::Button(id, _) | NAct::Open(id) | NAct::Row(id) | NAct::Send(id) => {
                waiting.find(|n| n.id == *id).is_none_or(|n| shown(n).is_some_and(|q| read(q, n)))
            }
            NAct::Dismiss(id) => waiting.find(|n| n.id == *id).is_none_or(|n| shown(n).is_some_and(there)),
            NAct::ClearGroup(key) => waiting.filter(|n| &n.group_key() == key).all(|n| shown(n).is_none_or(there)),
            NAct::ClearAll => waiting.all(|n| shown(n).is_none_or(there)),
            NAct::Toggle(_) | NAct::Whole(_) | NAct::ToggleDnd | NAct::Focus | NAct::MoveFocus(_) | NAct::Reply(_) => true,
        }
    }
}

/// When the press with this event time was made (Wayland's, in milliseconds of the computer's monotonic clock, wrapping): the panel
/// may come to it later, busy drawing. A clock that is not that one is no help: then it is now.
pub fn pressed_at(time: u32) -> Instant {
    Instant::now().checked_sub(late(event_clock(), time)).unwrap_or_else(Instant::now)
}

/// How long before `clock` a press at `time` was made; nothing where the two cannot be of the same clock.
fn late(clock: u32, time: u32) -> Duration {
    let late = clock.wrapping_sub(time);
    Duration::from_millis(if late < 10_000 { late.into() } else { 0 })
}

fn event_clock() -> u32 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    (now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000) as u32
}

// ------------------------------------------------------------------------------------------------ pop-ups

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// On screen.
    Up,
    /// Without a place on screen: it only just came, or it is a question that waits its turn.
    Turn,
    /// A question that had its time where it may not stay, until it may.
    Past,
}

/// One notification's pop-up.
#[derive(Clone, Debug, PartialEq)]
struct Toast {
    id: u32,
    /// When it was drawn after it came on screen: its time counts from there.
    since: Option<Instant>,
    place: Place,
    /// It has been on screen: it makes no sound when it comes back.
    shown: bool,
    /// While it is on screen it gets no lower: a text that goes on changing would make it jump, and those above it.
    high: Heights,
}

/// How high a pop-up is with its title alone, with at most one line of its text, two, and so on (`toast_heights`).
type Heights = [f32; TOAST_LINES + 1];

/// How high pop-ups of these heights are together.
fn stacked(heights: impl Iterator<Item = f32>) -> f32 {
    heights.map(|h| h + TOAST_GAP).sum::<f32>() - TOAST_GAP
}

/// The pop-ups, oldest first. There is room for `TOAST_MAX`, and questions that wait hold at most `TOAST_ASKS` of it, so that they
/// do not silence everything else for as long as they wait. A question without a place waits its turn and slides in when one is
/// free; an ordinary notification without one is only kept in the list.
#[derive(Default)]
pub struct Toasts(Vec<Toast>);

impl Toasts {
    /// The ones on screen, oldest first.
    pub fn up(&self) -> Vec<u32> {
        self.0.iter().filter(|t| t.place == Place::Up).map(|t| t.id).collect()
    }

    pub fn is_up(&self, id: u32) -> bool {
        self.0.iter().any(|t| t.id == id && t.place == Place::Up)
    }

    /// Whether this one stays for the pointer that is on pop-up `by`: that one, and those below it, or it would slide from under the
    /// pointer as they go.
    pub fn held(&self, id: u32, by: Option<u32>) -> bool {
        let up = self.up();
        let at = |id: u32| up.iter().position(|u| *u == id);
        by.and_then(at).is_some_and(|by| at(id) >= Some(by))
    }

    /// Notification `id` pops up when there is room (`fill`), or pops up again after a change, in the place it has.
    pub fn add(&mut self, id: u32) {
        let up = self.0.iter().find(|t| t.id == id && t.place == Place::Up);
        let (place, high) = up.map_or((Place::Turn, Heights::default()), |t| (t.place, t.high));
        self.remove(id);
        self.0.push(Toast { id, since: None, place, shown: false, high });
    }

    /// This one's pop-up goes and does not come back.
    pub fn remove(&mut self, id: u32) {
        self.0.retain(|t| t.id != id);
    }

    /// Of all of them, on screen or not, only these stay. Whether one went.
    pub fn keep(&mut self, stays: impl Fn(u32) -> bool) -> bool {
        let before = self.0.len();
        self.0.retain(|t| stays(t.id));
        self.0.len() < before
    }

    /// The time of this one is up: it goes, and a question that still waits comes back when it may stay (`may_stay`).
    pub fn time_up(&mut self, id: u32, store: &Store) {
        match self.0.iter_mut().find(|t| t.id == id) {
            Some(t) if store.get(id).is_some_and(|n| n.asks.is_some()) => t.place = Place::Past,
            _ => self.remove(id),
        }
    }

    /// Questions may stay on screen now: the ones that had their time wait their turn again.
    pub fn may_stay(&mut self) {
        self.0.iter_mut().filter(|t| t.place == Place::Past).for_each(|t| t.place = Place::Turn);
    }

    /// Gives out the places and returns the ones that are on screen for the first time, for their sound. The one a reply is typed
    /// into (`typing`) keeps its place; then come the critical ones, the questions (critical ones first, then the ones on screen,
    /// then the one that waited longest), and the rest, the newest first. A pop-up is `high` and there is only so much `room`: all but
    /// the first have to fit in it, with a line of their text each.
    pub fn fill(&mut self, store: &Store, typing: Option<u32>, room: f32, high: impl Fn(&Notif) -> Heights) -> Vec<u32> {
        // a question nobody waits for any more does not come back; one that never was on screen is like any other new one
        self.0.retain(|t| store.get(t.id).is_some_and(|n| n.asks.is_some() || t.place == Place::Up || !t.shown));
        let asks = |t: &Toast| store.get(t.id).is_some_and(|n| n.asks.is_some());
        let mut order: Vec<(i32, i32, usize)> = vec![];
        for (i, t) in self.0.iter().enumerate().filter(|(_, t)| t.place != Place::Past) {
            let critical = store.get(t.id).is_some_and(|n| n.urgency == 2);
            let rank = match (asks(t), critical) {
                _ if typing == Some(t.id) => 0,
                (false, true) => 1,
                (true, true) => 2,
                (true, false) => 3 + i32::from(t.place != Place::Up),
                (false, false) => 5,
            };
            let age = i as i32;
            order.push((rank, if asks(t) { age } else { -age }, i));
        }
        order.sort_unstable();
        let first_other = order.iter().map(|o| o.2).find(|i| !asks(&self.0[*i]));
        let (mut up, mut asking) = (vec![], 0);
        for (_, _, i) in order {
            let ask = asks(&self.0[i]);
            if up.len() == TOAST_MAX || ask && asking == TOAST_ASKS {
                continue;
            }
            // a second question leaves a place for one that is none, also where there is no room for three
            let other = first_other.filter(|o| ask && asking > 0 && !up.contains(o));
            for i in [Some(i), other].into_iter().flatten() {
                let (t, now) = (&self.0[i], store.get(self.0[i].id).map(&high).unwrap_or_default());
                self.0[i].high = if t.place == Place::Up { std::array::from_fn(|l| now[l].max(t.high[l])) } else { now };
            }
            let with = up.iter().copied().chain([i]).chain(other);
            if up.is_empty() || stacked(with.map(|i| self.0[i].high[1])) <= room + 0.5 {
                asking += usize::from(ask);
                up.push(i);
            } else if ask {
                // no question that came later gets ahead of it
                asking = TOAST_ASKS;
            }
        }
        let mut new = vec![];
        for (i, t) in self.0.iter_mut().enumerate() {
            if up.contains(&i) {
                if t.place != Place::Up {
                    t.since = None;
                }
                if !t.shown {
                    new.push(t.id);
                }
                (t.place, t.shown) = (Place::Up, true);
            } else if t.place == Place::Up {
                t.place = Place::Turn;
            }
        }
        self.0.retain(|t| t.place == Place::Up || asks(t));
        new
    }

    /// How many lines of their text the pop-ups have at most on a surface this high, all of them as many. None: one alone that has no
    /// room for more than a line of its title.
    fn lines(&self, room: f32) -> usize {
        let high = |lines: &usize| stacked(self.0.iter().filter(|t| t.place == Place::Up).map(|t| t.high[*lines]));
        (1..=TOAST_LINES).rev().find(|l| high(l) <= room + 0.5).unwrap_or(0)
    }

    /// The pop-ups were drawn at `now`: the ones that came on screen with it, whose time starts.
    pub fn drawn(&mut self, now: Instant) -> Vec<u32> {
        let new = self.0.iter_mut().filter(|t| t.place == Place::Up && t.since.is_none());
        new.map(|t| {
            t.since = Some(now);
            t.id
        })
        .collect()
    }

    /// What is left at `now` of the `time` pop-up `id` has on screen; None when it is not there or not drawn yet.
    pub fn left(&self, id: u32, time: Duration, now: Instant) -> Option<Duration> {
        let since = self.0.iter().find(|t| t.id == id && t.place == Place::Up)?.since?;
        Some(time.saturating_sub(now.saturating_duration_since(since)))
    }
}

/// How long a pop-up stays by itself: 7 seconds, a critical one twice that.
pub fn toast_time(n: &Notif) -> Duration {
    tests_ms("YGGDRASIL_PANEL_TOAST_MS").unwrap_or(Duration::from_secs(7)) * if n.urgency == 2 { 2 } else { 1 }
}

pub const TOAST_W: u32 = 360;
/// A pop-up with one line of its title and one of its text.
const TOAST_H: f32 = 78.0;
/// One with a line of its title alone: its icon, and as much under it as over it.
const TOAST_LEAST: f32 = 64.0;
/// The most lines of its text it has, and of its title.
pub const TOAST_LINES: usize = 3;
const TOAST_TITLE: usize = 2;
/// One with all of them.
const TOAST_FULL: f32 = TOAST_H + (TOAST_LINES + TOAST_TITLE - 2) as f32 * LINE_H;
/// Where its text begins and ends.
pub const TOAST_LEFT: f32 = 62.0;
pub const TOAST_RIGHT: f32 = TOAST_W as f32 - 14.0;
const TOAST_ACTIONS_H: f32 = 36.0;
const TOAST_GAP: f32 = 8.0;
const TOAST_MAX: usize = 3;
const TOAST_ASKS: usize = 2;

/// The buttons a pop-up shows: the app's own actions except "default" (that is a click on the pop-up) and "inline-reply" (that
/// is the reply field), at most three: a firewall's question has Allow, Allow all and Deny, and none of them may be missing.
pub fn toast_actions(n: &Notif) -> Vec<&(String, String)> {
    n.actions.iter().filter(|(k, l)| k != "default" && k != INLINE_REPLY && !l.is_empty()).take(3).collect()
}

/// What a screen reader says of a notification's button: its label, and what it answers.
pub fn button_words(n: &Notif, i: usize) -> Option<(String, String)> {
    let (_, label) = toast_actions(n).get(i).copied()?;
    Some((label.clone(), app_and_title(n)))
}

/// What it says of a row's caret. The state is in its name: no reader on Linux hears AccessKit's (`Node::set_expanded`) yet.
pub fn caret_words(n: &Notif, whole: bool) -> (String, String) {
    (format!("Full text, {}", if whole { "shown" } else { "hidden" }), app_and_title(n))
}

fn app_and_title(n: &Notif) -> String {
    format!("{}: {}", n.app, if n.summary.is_empty() { &n.body } else { &n.summary })
}

/// How wide a pop-up's buttons are drawn so that they fit side by side in `room`: each as wide as its label wants, and when that
/// is too much the widest ones give way until all fit.
fn button_widths(wanted: &[f32], room: f32) -> Vec<f32> {
    let mut sorted = wanted.to_vec();
    sorted.sort_by(f32::total_cmp);
    let (mut left, mut n) = (room, sorted.len());
    for w in sorted {
        if w * n as f32 > left {
            let most = left / n as f32;
            return wanted.iter().map(|w| w.min(most)).collect();
        }
        left -= w;
        n -= 1;
    }
    wanted.to_vec()
}

/// The lines of a pop-up: its title, which takes a second only when it needs it, and up to `most` of its text; with none of that the
/// title has one. A text without a title has the title's place.
pub fn toast_words(n: &Notif, most: usize, fonts: &Fonts) -> (Vec<String>, Vec<String>) {
    let lines = |font, size, text: &str, most| crate::fylgja::wrap(font, size, text, TOAST_RIGHT - TOAST_LEFT, most).0;
    if n.summary.is_empty() {
        return (lines(&fonts.bold, 13.0, &n.body, most.max(1)), vec![]);
    }
    if most == 0 {
        return (lines(&fonts.bold, 13.0, &n.summary, 1), vec![]);
    }
    (lines(&fonts.bold, 13.0, &n.summary, TOAST_TITLE), lines(&fonts.regular, 12.0, &n.body, most))
}

/// How high a pop-up is: its lines, a row for the app's buttons when it has any, and one for the reply field when it takes a reply.
pub fn toast_heights(n: &Notif, fonts: &Fonts) -> Heights {
    let rows = usize::from(!toast_actions(n).is_empty()) + usize::from(n.takes_reply());
    std::array::from_fn(|most| {
        let (title, text) = toast_words(n, most, fonts);
        let words = toast_line((title.len() + text.len()).saturating_sub(1), !text.is_empty()) + 20.0;
        words.max(if most == 0 { TOAST_LEAST } else { TOAST_H }) + rows as f32 * TOAST_ACTIONS_H
    })
}

/// How far down the middle of its line `i` is; `text`: that is one of the text, under a title.
fn toast_line(i: usize, text: bool) -> f32 {
    38.0 + i as f32 * LINE_H + if text { 4.0 } else { 0.0 }
}

/// The pop-up surface has room for every card with all its lines, buttons and a reply field; the cards stack up from its bottom. A
/// screen lower than that leaves it less, and them fewer lines (`Toasts::lines`).
pub fn surface_h() -> u32 {
    (TOAST_MAX as f32 * (TOAST_FULL + 2.0 * TOAST_ACTIONS_H + TOAST_GAP)) as u32
}

/// A pop-up's reply field as it is now: whose it is, what is typed in it, and whether typing goes there (the pop-up has the
/// keyboard while it does).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub id: u32,
    pub text: String,
    pub typing: bool,
}

impl Reply {
    /// A key typed into the field: Backspace takes the last character away, other text is added (up to `MAX_REPLY`
    /// characters). Enter and Escape are the caller's (send, leave). Whether the text changed.
    pub fn type_key(&mut self, key: u32, typed: &str) -> bool {
        type_into(&mut self.text, key, typed, MAX_REPLY)
    }
}

/// `Reply::type_key` for any field of one line that takes `most` characters.
pub fn type_into(text: &mut String, key: u32, typed: &str, most: usize) -> bool {
    if key == 14 {
        return text.pop().is_some();
    }
    let chars: String = typed.chars().filter(|c| !c.is_control()).collect();
    if chars.is_empty() || text.chars().count() + chars.chars().count() > most {
        return false;
    }
    text.push_str(&chars);
    true
}

/// The end of `text` that fits in `max` physical pixels (a field shows the end of what is typed, where the caret is).
fn tail_fit(font: &paint::Face, size: f32, text: &str, max: f32) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut start = 0;
    while start < chars.len() && paint::text_width(font, size, &chars[start..].iter().collect::<String>()) > max {
        start += 1;
    }
    chars[start..].iter().collect()
}

/// The room two questions' pop-ups take from the corner up: where a question that waits is.
pub const CORNER_H: f32 = 2.0 * (TOAST_FULL + TOAST_ACTIONS_H) + TOAST_GAP;

/// What `paint_toasts` draws from.
pub fn toasts_key(k: &mut Key, store: &Store, toasts: &Toasts, hover: Option<usize>, reply: Option<&Reply>, now: u64) {
    k.add((hover, reply));
    for t in toasts.0.iter().filter(|t| t.place == Place::Up) {
        let n = store.get(t.id);
        k.add((t.id, t.high, n, n.map(|n| ago(n.time, now))));
    }
}

/// Draws the pop-ups (oldest on top, newest at the bottom corner) and returns their hits in physical pixels: first a card's
/// close button and its action buttons, then the card, so the buttons win where they overlap.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and its state
pub fn paint_toasts(
    pix: &mut Pixmap,
    s: f32,
    store: &Store,
    toasts: &Toasts,
    hover: Option<usize>,
    reply: Option<&Reply>,
    now: u64,
    fonts: &Fonts,
    icons: &mut Icons,
) -> Vec<crate::shell::Hit> {
    use crate::shell::{Action, Hit};
    pix.fill(paint::color((0, 0, 0, 0)));
    let (w, h) = (pix.width() as f32 / s, pix.height() as f32 / s);
    let mut hits = vec![];
    let phys = |r: Rect| (r.0 * s, r.1 * s, r.2 * s, r.3 * s);
    let lines = toasts.lines(h);
    let mut bottom = h;
    for t in toasts.0.iter().rev().filter(|t| t.place == Place::Up) {
        let Some(n) = store.get(t.id) else { continue };
        let ch = t.high[lines];
        // (where even that has no room, what is cut off is its foot)
        let y = if lines == 0 { (bottom - ch).max(0.0) } else { bottom - ch };
        bottom = y - TOAST_GAP;
        let r = (0.0, y, w, ch);
        let first_hit = hits.len();
        let acts = toast_actions(n);
        // hits are pushed close, then actions, then the reply field and its Send, then the card; the card's index is known once
        // they are
        let card_idx = first_hit + 1 + acts.len() + if n.takes_reply() { 2 } else { 0 };
        let lit = hover.map(|i| i >= first_hit && i <= card_idx).unwrap_or(false);
        let card = match (lit, paint::high_contrast()) {
            (true, false) => tones::at(tones::night().raised, 245),
            (false, false) => tones::at(tones::BLACK, 238),
            (true, true) => paint::HC_HOVER,
            (false, true) => tones::BLACK,
        };
        paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 16.0 * s, card);
        paint::stroke_rounded(
            pix,
            (r.0 + 0.5) * s,
            (r.1 + 0.5) * s,
            (r.2 - 1.0) * s,
            (r.3 - 1.0) * s,
            16.0 * s,
            s,
            match (n.urgency == 2, paint::high_contrast()) {
                (true, false) => tones::at(tones::status().red, 140),
                (false, false) => tones::white(34),
                (true, true) => tones::status().red,
                (false, true) => paint::HC_LINE,
            },
        );
        draw_app_icon(pix, s, icons, fonts, &n.app, &n.icon, &n.image, 14.0, y + 14.0, 36.0, n.urgency == 2, WHITE);
        let (tx, right) = (TOAST_LEFT, TOAST_RIGHT);
        let t = ago(n.time, now);
        let tw = paint::text_width(&fonts.regular, 10.5 * s, &t) / s;
        paint::draw_text(pix, &fonts.regular, 10.5 * s, (right - tw - 18.0) * s, (y + 17.0) * s, dim(), &t);
        paint::draw_text(
            pix,
            &fonts.bold,
            11.0 * s,
            tx * s,
            (y + 17.0) * s,
            tones::night().label,
            &fit(&fonts.bold, 11.0 * s, &n.app, (right - tw - 30.0 - tx) * s),
        );
        let (title, text) = toast_words(n, lines, fonts);
        paint_lines(pix, s, (&fonts.bold, 13.0), (tx, y + toast_line(0, false)), &title, WHITE, (0.0, h));
        paint_lines(pix, s, (&fonts.regular, 12.0), (tx, y + toast_line(title.len(), true)), &text, dim(), (0.0, h));
        let x = (right - 14.0, y + 6.0, 20.0, 20.0);
        paint::draw_text(
            pix,
            &fonts.bold,
            14.0 * s,
            (x.0 + 4.0) * s,
            (x.1 + 10.0) * s,
            if hover == Some(first_hit) { WHITE } else { dim() },
            "×",
        );
        hits.push(Hit { rect: phys(x), action: Action::ToastClose(n.id) });
        // the app's buttons along the bottom, and under them the reply field
        let ry = y + ch - 42.0;
        let by = if n.takes_reply() { ry - TOAST_ACTIONS_H } else { ry };
        let lit = |i: usize, _: Rect| hover == Some(first_hit + 1 + i);
        let places = paint_buttons(pix, s, fonts, &acts, (tx, by), right - tx, &ButtonLook::of(&on_black()), lit, None);
        hits.extend(places.into_iter().enumerate().map(|(i, b)| Hit { rect: phys(b), action: Action::ToastButton(n.id, i) }));
        // the reply field with its Send button
        if n.takes_reply() {
            let fi = first_hit + 1 + acts.len();
            let lit = |i: usize, _: Rect| hover == Some(fi + i);
            let [f, b] = paint_reply(pix, s, fonts, n, reply, (tx, ry), right, &ReplyLook::on_toast(), lit, false);
            hits.push(Hit { rect: phys(f), action: Action::ToastReply(n.id) });
            hits.push(Hit { rect: phys(b), action: Action::ToastSend(n.id) });
        }
        hits.push(Hit { rect: phys(r), action: if n.opens() { Action::ToastOpen(n.id) } else { Action::ToastCard(n.id) } });
    }
    hits
}

/// Whether a press on this part is still for what it was made on, with `then` in the list at that time: the question it answers waits,
/// and of what it puts away together nothing came since.
pub fn pressed_on(part: &NAct, then: &[u32], store: &Store) -> bool {
    let seen = |n: &Arc<Notif>| then.contains(&n.id);
    match part {
        NAct::ClearAll => store.items.iter().all(seen),
        NAct::ClearGroup(key) => store.items.iter().filter(|n| &n.group_key() == key).all(seen),
        _ => part.question().and_then(|id| store.get(id)).is_some_and(|n| n.asks.is_some()),
    }
}

/// A pop-up's part as the list's own (`Seen` reads both).
pub fn toast_part(a: &crate::shell::Action) -> Option<NAct> {
    use crate::shell::Action;
    Some(match a {
        Action::ToastButton(id, i) => NAct::Button(*id, *i),
        Action::ToastOpen(id) => NAct::Open(*id),
        // (its reply is sent on the same terms)
        Action::ToastCard(id) | Action::ToastSend(id) => NAct::Row(*id),
        Action::ToastClose(id) => NAct::Dismiss(*id),
        _ => return None,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::saver::Saver;

    /// A stand-in for the security monitor's API on loopback: answers each request with the next of `answers` (a status and
    /// a body) and notes the paths asked.
    fn monitor(answers: Vec<(u16, &'static str)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let log = asked.clone();
        std::thread::spawn(move || {
            for (status, body) in answers {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut line = String::new();
                let _ = BufReader::new(&s).read_line(&mut line);
                log.lock().unwrap().push(line.split_whitespace().nth(1).unwrap_or_default().to_string());
                let _ = s.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (addr, asked)
    }

    #[test]
    fn a_press_that_waited_is_for_what_was_there_then() {
        let list = |questions: &[u32], others: &[u32]| {
            let asked = questions.iter().map(|id| question(*id, "Firewall", 10, ":1.5"));
            Store { items: asked.chain(others.iter().map(|id| n(*id, "Mail", "a letter", 20))).map(Arc::new).collect(), ..Store::default() }
        };
        let part = NAct::Button(2, 0);
        assert!(pressed_on(&part, &[1, 2], &list(&[2, 3], &[])), "another one came");
        assert!(!pressed_on(&part, &[1, 2], &list(&[1], &[])), "it is gone");
        assert!(!pressed_on(&part, &[1, 2], &list(&[1], &[2])), "it waits no longer");
        let (all, firewall) = (NAct::ClearAll, NAct::ClearGroup("firewall".into()));
        assert!(pressed_on(&all, &[1, 2, 4], &list(&[2], &[4])));
        assert!(!pressed_on(&all, &[1, 2], &list(&[2, 3], &[])) && !pressed_on(&firewall, &[1, 2], &list(&[2, 3], &[])));
        // a letter that came meanwhile has been seen by nobody
        assert!(!pressed_on(&all, &[1, 2], &list(&[2], &[4])) && pressed_on(&firewall, &[1, 2], &list(&[2], &[4])));
    }

    /// YGG-249: Do not disturb and Focus in the list's foot, in Fylgja's and in the narrower pane's.
    #[test]
    fn the_foot_has_focus() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut c = yggdrasil_conf::PanelConf::default();
        let mut foot = |c: &yggdrasil_conf::PanelConf, width: f32| {
            let store = Store { dnd: Dnd::of(c), ..Store::default() };
            let mut pix = Pixmap::new(width as u32, 200).unwrap();
            let hits = paint_list(&mut pix, 1.0, (0.0, 0.0, width, 200.0), &store, &on_black(), (0.0, 0.0), 9, &fonts, &mut icons);
            assert!(hits.iter().all(|(r, _)| r.0 >= 0.0 && r.0 + r.2 <= width), "{hits:?}");
            assert!(hits.windows(2).all(|h| h[1].0 .0 + h[1].0 .2 < h[0].0 .0), "none on another: {hits:?}");
            hits.into_iter().map(|h| h.1).collect::<Vec<_>>()
        };
        for width in [372.0, 400.0] {
            c.focus_minutes = 240;
            c.set_dnd(false);
            assert_eq!(foot(&c, width), [NAct::ClearAll, NAct::Focus, NAct::ToggleDnd]);
            c.set_dnd(true);
            assert_eq!(foot(&c, width), [NAct::ClearAll, NAct::Focus, NAct::ToggleDnd], "on by hand: a Focus gives it an end");
            c.start_focus(now_secs(), 30);
            assert_eq!(foot(&c, width), [NAct::ClearAll, NAct::MoveFocus(true), NAct::ToggleDnd, NAct::MoveFocus(false)]);
        }
        c.start_focus(1_796_000_000, 30);
        c.clock_24h = true;
        let shown = Dnd::of(&c).until.unwrap();
        assert!(shown.len() == 5 && shown.contains(':'), "{shown}");
    }

    #[test]
    fn an_urgent_pop_up_has_a_red_edge() {
        let Some(fonts) = Fonts::load() else { return };
        let edge = |urgency| {
            let mut one = n(1, "App", "A title", 100);
            one.urgency = urgency;
            let (mut store, mut toasts) = (Store::default(), Toasts::default());
            store.add(one);
            toasts.add(1);
            toasts.fill(&store, None, 400.0, |n| toast_heights(n, &fonts));
            let mut pix = Pixmap::new(TOAST_W, 400).unwrap();
            let card =
                paint_toasts(&mut pix, 1.0, &store, &toasts, None, None, now_secs(), &fonts, &mut Icons::none()).last().unwrap().rect;
            let c = pix.pixel((card.0 + card.2 / 2.0) as u32, card.1 as u32).unwrap().demultiply();
            i32::from(c.red()) - i32::from(c.green())
        };
        assert!(edge(2) > 60 && edge(1) < 20, "{} {}", edge(2), edge(1));
    }

    #[test]
    fn an_urgent_app_without_an_icon_has_a_red_dot() {
        let Some(fonts) = Fonts::load() else { return };
        let dot = |urgent| {
            let mut pix = Pixmap::new(30, 30).unwrap();
            draw_app_icon(&mut pix, 1.0, &mut Icons::none(), &fonts, "App", "", "", 0.0, 0.0, 30.0, urgent, WHITE);
            // (above its letter)
            let p = pix.pixel(15, 3).unwrap();
            (p.red(), p.green(), p.blue(), p.alpha())
        };
        assert_eq!(dot(true), tones::status().red);
        assert_ne!(dot(false), tones::status().red);
    }

    #[test]
    fn a_program_that_asks_much_is_watched_once() {
        use std::sync::mpsc;
        let (tx, told) = calloop::channel::channel();
        // each watch as it begins: whose it is, and what ends it when it is dropped
        let (begins, begun) = mpsc::channel::<(String, mpsc::Sender<()>)>();
        let asks = |who: &str| {
            let begins = begins.clone();
            watch_sender(who.into(), tx.clone(), move |who| {
                let (end, ended) = mpsc::channel();
                begins.send((who.into(), end)).unwrap();
                let _ = ended.recv();
            });
        };
        [":test.1", ":test.1", ":test.2", ":test.1"].into_iter().for_each(asks);
        let mut watches: Vec<_> = begun.iter().take(2).collect();
        watches.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(watches.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), [":test.1", ":test.2"]);
        assert!(begun.recv_timeout(std::time::Duration::from_millis(100)).is_err(), "no third one");
        // the first program ends: the panel is told, and that alone
        drop(watches.remove(0));
        assert!(matches!(told.recv(), Ok(NMsg::Gone(who)) if who == ":test.1"));
        assert!(told.try_recv().is_err());
    }

    #[test]
    fn the_panel_waits_for_an_alert_instead_of_asking_again() {
        let (addr, asked) =
            monitor(vec![(200, "{\"seq\":3}\n"), (200, "{\"seq\":3}\n"), (200, "{\"seq\":4}\n"), (503, "too many\n"), (200, "{}")]);
        let mut w = AlertWatch::default();
        // the count first (answered at once), and the list is read
        assert_eq!(w.wait(&addr, 2), Next::Read);
        // then waiting on that count: the time was up and nothing came, so nothing is read
        assert_eq!(w.wait(&addr, 2), Next::Again);
        // an alert: read
        assert_eq!(w.wait(&addr, 2), Next::Read);
        // no place to wait, or an answer that is none: as before, in a while, and waiting is tried again
        assert_eq!(w.wait(&addr, 2), Next::Pause);
        assert_eq!(w.wait(&addr, 2), Next::Pause);
        assert_eq!(
            *asked.lock().unwrap(),
            [
                "/v1/alerts/wait",
                "/v1/alerts/wait?after=3&timeout=2",
                "/v1/alerts/wait?after=3&timeout=2",
                "/v1/alerts/wait?after=4&timeout=2",
                "/v1/alerts/wait?after=4&timeout=2"
            ]
        );
    }

    #[test]
    fn a_monitor_that_cannot_be_waited_on_is_asked_as_before() {
        // a monitor from before the wait: 404 once, and it is not asked to wait again
        let (addr, asked) = monitor(vec![(404, "404 page not found\n")]);
        let mut w = AlertWatch::default();
        assert_eq!(w.wait(&addr, 2), Next::Pause);
        assert_eq!(w.wait(&addr, 2), Next::Pause);
        assert_eq!(w.wait(&addr, 2), Next::Pause);
        assert_eq!(asked.lock().unwrap().len(), 1);
        // no monitor at all: in a while, and it is tried again (it may be starting)
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let mut w = AlertWatch::default();
        assert_eq!(w.wait(&gone, 2), Next::Pause);
        assert!(!w.asks);
    }

    pub fn n(id: u32, app: &str, summary: &str, time: u64) -> Notif {
        Notif {
            id,
            app: app.into(),
            entry: String::new(),
            icon: String::new(),
            summary: summary.into(),
            body: String::new(),
            urgency: 1,
            time,
            actions: vec![],
            link: String::new(),
            image: String::new(),
            sound: String::new(),
            asks: None,
            from: None,
            reply: String::new(),
        }
    }

    fn ids(gone: Vec<Notif>) -> Vec<u32> {
        gone.iter().map(|n| n.id).collect()
    }

    #[test]
    fn an_inline_picture_becomes_a_png() {
        // 2x2, RGB with two bytes of padding per row: red, green / blue, white
        let rgb = [255, 0, 0, 0, 255, 0, 9, 9, 0, 0, 255, 255, 255, 255, 9, 9];
        let png = image_data_png(2, 2, 8, false, 8, 3, &rgb).unwrap();
        let pm = Pixmap::decode_png(&png).unwrap();
        let px = |i: usize| pm.pixels()[i].demultiply();
        assert_eq!((px(0).red(), px(1).green(), px(2).blue(), px(3).alpha()), (255, 255, 255, 255));
        // as D-Bus sends it
        let v = zbus::zvariant::Value::from((2i32, 2i32, 8i32, false, 8i32, 3i32, rgb.to_vec()));
        let owned = zbus::zvariant::OwnedValue::try_from(v).unwrap();
        assert_eq!(inline_png(&owned), Some(png));
        // numbers that do not describe the bytes, and other kinds of picture, are refused
        assert_eq!(image_data_png(2, 2, 8, false, 8, 3, &rgb[..10]), None, "too few bytes");
        assert_eq!(image_data_png(2, 2, 4, false, 8, 3, &rgb), None, "rows shorter than a row of pixels");
        assert_eq!(image_data_png(2, 2, 8, false, 16, 3, &rgb), None, "16 bits a sample");
        assert_eq!(image_data_png(-2, 2, 8, false, 8, 3, &rgb), None);
        assert_eq!(image_data_png(2, 2, 8, true, 8, 3, &rgb), None, "alpha with three channels");
        // a large one is kept at 256 pixels on its long side
        let big = vec![200u8; 1000 * 500 * 4];
        let pm = Pixmap::decode_png(&image_data_png(1000, 500, 4000, true, 8, 4, &big).unwrap()).unwrap();
        assert_eq!((pm.width(), pm.height()), (256, 128));
    }

    #[test]
    fn a_pop_up_plays_its_sound_unless_asked_for_quiet() {
        let file = std::env::temp_dir().join(format!("ygg-notify-sound-{}.oga", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let f = file.to_string_lossy().into_owned();
        assert_eq!(sound_command(&f, Some("pw-play")), Some(vec!["pw-play".to_string(), f.clone()]));
        assert_eq!(sound_command("-", Some("pw-play")), None, "suppress-sound");
        assert_eq!(sound_command(&f, None), None, "no player");
        assert_eq!(sound_command("/nowhere/x.oga", Some("pw-play")), None);
        let _ = std::fs::remove_file(&file);
        // the hints
        let h = |k: &str, v: zbus::zvariant::Value| -> HashMap<String, zbus::zvariant::OwnedValue> {
            [(k.to_string(), zbus::zvariant::OwnedValue::try_from(v).unwrap())].into()
        };
        assert_eq!(sound_of(&h("suppress-sound", true.into())), "-");
        assert_eq!(sound_of(&h("sound-name", "../../etc/passwd".into())), "", "a name is only a name");
        assert_eq!(sound_of(&HashMap::new()), "");
    }

    /// YGG-648: a message with a flag that nobody knows, which any program of the account can send, does not end the connection the
    /// notifications come on: the next one still comes. (zbus gave the connection up for one before 5.19.1.)
    #[test]
    fn an_odd_message_does_not_end_the_notifications() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let dir = std::env::temp_dir().join(format!("ygg-notifications-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = dir.join("bus");
        let conf = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={}</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>"#,
            bus.display()
        );
        std::fs::write(dir.join("conf"), conf).unwrap();
        let mut daemon = std::process::Command::new("dbus-daemon");
        daemon.arg(format!("--config-file={}/conf", dir.display())).arg("--nofork");
        // it never outlives the test, however that ends
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut daemon, || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            })
        };
        let mut daemon = daemon.spawn().expect("dbus-daemon (the dbus package) runs");
        let long = Duration::from_secs(30);
        let since = std::time::Instant::now();
        while UnixStream::connect(&bus).is_err() {
            assert!(since.elapsed() < long, "the test's bus comes");
            std::thread::sleep(Duration::from_millis(5));
        }
        let (tx, rx) = calloop::channel::channel();
        let serves = serve(crate::bus::on(bus.clone()).unwrap(), tx).unwrap();
        let to = serves.unique_name().unwrap().to_string();

        // (by hand: zbus does not write such a message either)
        let mut odd = UnixStream::connect(&bus).unwrap();
        let user: String = unsafe { libc::getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        odd.write_all(format!("\0AUTH EXTERNAL {user}\r\nBEGIN\r\n").as_bytes()).unwrap();
        let mut sends = |m: zbus::Result<zbus::message::Message>, flag: u8| {
            let mut bytes = m.unwrap().data().to_vec();
            bytes[2] |= flag;
            odd.write_all(&bytes).unwrap();
        };
        let call = |what| {
            let m = zbus::message::Message::method_call("/org/freedesktop/DBus", what).unwrap();
            m.destination("org.freedesktop.DBus").unwrap()
        };
        sends(call("Hello").build(&()), 0);
        let signal = zbus::message::Message::signal("/", "org.example.Odd", "Odd").unwrap();
        sends(signal.destination(to).unwrap().build(&5_i64), 0x80);
        sends(call("RequestName").build(&("org.example.Done", 4_u32)), 0);

        // an app of its own, once the odd one was passed on
        let app = zbus::blocking::connection::Builder::async_io_unix_stream(UnixStream::connect(&bus).unwrap());
        let app = app.method_timeout(long).build().unwrap();
        let bus_says = zbus::blocking::fdo::DBusProxy::new(&app).unwrap();
        while !bus_says.name_has_owner("org.example.Done".try_into().unwrap()).unwrap() {
            assert!(since.elapsed() < long, "all is passed on");
            std::thread::sleep(Duration::from_millis(5));
        }
        let name = "org.freedesktop.Notifications";
        let (nothing, hints) = (Vec::<&str>::new(), HashMap::<&str, zbus::zvariant::Value>::new());
        let body = ("App", 0_u32, "", "Still here", "", nothing, hints, -1_i32);
        app.call_method(Some(name), "/org/freedesktop/Notifications", Some(name), "Notify", &body).expect("the panel still serves");
        assert!(matches!(rx.try_recv(), Ok(NMsg::New(n)) if n.summary == "Still here"));
        let _ = daemon.kill();
        let _ = daemon.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// YGG-320: a question waits for an answer when it has two buttons or more and its app asked for no expiry; a click on the
    /// pop-up (`default`) or a reply field is no button. It is known who waits: the program that sent it.
    #[test]
    fn a_question_has_buttons_and_no_expiry() {
        let (tx, rx) = calloop::channel::channel();
        let server = Server { tx, is_gone: |who| who == ":7.3" };
        let call = zbus::message::Message::method_call("/org/freedesktop/Notifications", "Notify")
            .and_then(|m| m.sender(":1.42"))
            .and_then(|m| m.build(&()))
            .unwrap();
        let asks = |actions: &[&str], expiry: i32| {
            let actions = actions.iter().map(|a| a.to_string()).collect();
            let (app, title) = ("Firewall".to_string(), "Connect?".to_string());
            server.notify(call.header(), app, 1, String::new(), title, String::new(), actions, HashMap::new(), expiry);
            match rx.try_recv() {
                Ok(NMsg::New(n)) => {
                    assert!(n.asks.as_ref().is_none_or(|a| a.name == ":1.42"), "{:?}", n.asks);
                    n.asks.is_some()
                }
                _ => panic!("the notification is handed on"),
            }
        };
        assert!(asks(&["allow", "Allow", "all", "Allow all", "deny", "Deny"], 0));
        assert!(asks(&["allow", "Allow", "deny", "Deny"], 0));
        assert!(!asks(&["settings", "Settings"], 0), "nothing to choose from");
        assert!(!asks(&["allow", "Allow", "deny", "Deny"], -1), "the usual time: an offer, not a question that waits");
        assert!(!asks(&["read", "Mark as read"], 5000));
        assert!(!asks(&["default", "Open", INLINE_REPLY, "Reply"], 0), "a message");
        assert!(!asks(&[], 0));
    }

    /// The numbers: a waiting question's is its asker's own; every other one can be used by anybody, as notify-send -r does, which is
    /// another connection each time. A number that a program made up is not given to another one later.
    #[test]
    fn a_waiting_questions_number_is_its_askers_own() {
        let mut n = Numbers::default();
        let asks = |n: &mut Numbers, replaces: u32, who: &str| {
            let id = n.number(replaces, who);
            (id, n.sent(id, who, true).unwrap())
        };
        let tells = |n: &mut Numbers, replaces: u32, who: &str| {
            let id = n.number(replaces, who);
            assert_eq!(n.sent(id, who, false), None);
            id
        };
        assert_eq!((tells(&mut n, 0, ":1.1"), tells(&mut n, 1, ":1.2")), (1, 1), "an ordinary one is replaced by anybody");
        let (id, waits) = asks(&mut n, 1, ":1.3");
        assert_eq!((id, &waits.name[..]), (1, ":1.3"), "by a question too");
        assert_eq!((tells(&mut n, 1, ":1.2"), asks(&mut n, 1, ":1.4").0), (2, 3), "which another program's do not replace");
        assert_eq!((n.anothers(1, ":1.2"), n.anothers(1, ":1.3"), n.anothers(2, ":1.9")), (Some(":1.3"), None, None));

        // its asker makes an ordinary message of it, and a question again
        assert_eq!(tells(&mut n, 1, ":1.3"), 1);
        assert_eq!(n.anothers(1, ":1.2"), None, "what is no question is anybody's, though the panel may not have heard yet");
        let (id, again) = asks(&mut n, 1, ":1.3");
        assert!(id == 1 && n.anothers(1, ":1.2").is_some());
        drop(waits);
        assert!(n.anothers(1, ":1.2").is_some(), "the earlier one gone from the list changes nothing");
        // answered, closed, or its program gone: nothing waits
        drop(again);
        assert_eq!(tells(&mut n, 1, ":1.2"), 1);
        assert!(n.questions.is_empty(), "nor is it remembered");
        // nor what a program asked that the bus says is gone, before the panel has come to that; another one's stays
        let (_gone, _there) = (asks(&mut n, 1, ":1.7"), asks(&mut n, 3, ":1.8"));
        n.gone(":1.7");
        assert_eq!((n.anothers(1, ":1.9"), n.anothers(3, ":1.9")), (None, Some(":1.8")));
        n.gone(":1.8");

        // made up: 7, which is not reached yet, and the last number there is
        let (id, _waits) = asks(&mut n, 7, ":1.5");
        assert_eq!((id, tells(&mut n, u32::MAX, ":1.6")), (7, u32::MAX));
        assert_eq!([0; 5].map(|_| n.next()), [4, 5, 6, 8, 9]);
        n.last = u32::MAX - 1;
        assert_eq!(n.next(), 2, "round again, past 0 and what is taken");
    }

    /// What comes over the bus: the number that a program is told is the one its notification has, and a question is closed by the
    /// program that asked it alone. The numbers here are this test's own (`NUMBERS` is every test's).
    #[test]
    fn another_program_neither_replaces_nor_closes_a_question() {
        let (tx, rx) = calloop::channel::channel();
        let server = Server { tx, is_gone: |who| who == ":7.3" };
        let from = |who: &str| {
            let call = zbus::message::Message::method_call("/org/freedesktop/Notifications", "Notify");
            call.and_then(|m| m.sender(who.to_string())).and_then(|m| m.build(&())).unwrap()
        };
        let (firewall, other) = (from(":7.1"), from(":7.2"));
        let sends = |call: &zbus::message::Message, id: u32, expiry: i32| {
            let actions = ["allow", "Allow", "deny", "Deny"].map(str::to_string).to_vec();
            let (app, title) = ("Firewall".to_string(), "Connect?".to_string());
            let told = server.notify(call.header(), app, id, String::new(), title, String::new(), actions, HashMap::new(), expiry);
            let Ok(NMsg::New(n)) = rx.try_recv() else { panic!("the notification is handed on") };
            assert_eq!(n.id, told, "the number it is told");
            n
        };
        let closes = |call: &zbus::message::Message, id: u32| {
            server.close_notification(call.header(), id);
            matches!(rx.try_recv(), Ok(NMsg::Close(i)) if i == id)
        };
        let asked = sends(&firewall, 70_001, 0);
        assert_eq!((asked.id, asked.asks.clone()), (70_001, Some(":7.1".into())));
        let its_own = sends(&other, 70_001, -1);
        assert!(![0, 70_001].contains(&its_own.id), "a new number: {}", its_own.id);
        assert!(!closes(&other, 70_001) && closes(&firewall, 70_001));
        drop(asked);
        assert_eq!(sends(&other, 70_001, -1).id, 70_001, "answered: anybody's");
        assert!(closes(&firewall, 70_001) && closes(&other, 70_001));
        let (own, asks) = own_question();
        assert!(sends(&other, own, -1).id != own && !closes(&other, own), "the panel's own is nobody else's either");
        drop(asks);
        assert_eq!(sends(&other, own, -1).id, own);
        let _ended = sends(&from(":7.3"), 70_002, 0);
        assert_eq!(sends(&other, 70_002, -1).id, 70_002, "its program has ended, which the panel has not heard yet");
    }

    /// A question of `app`'s from the program `sender`: Allow, Allow all and Deny, as the firewall asks.
    fn question(id: u32, app: &str, time: u64, sender: &str) -> Notif {
        let button = |k: &str, l: &str| (k.to_string(), l.to_string());
        let actions = vec![button("allow", "Allow"), button("all", "Allow all"), button("deny", "Deny")];
        Notif { actions, asks: Some(sender.into()), ..n(id, app, "Connect?", time) }
    }

    /// YGG-248: the list shows what an ordinary notification takes for an answer too, its buttons and its reply field, by mouse and by
    /// key, as long as its program is there to hear it.
    #[test]
    fn a_chats_buttons_and_reply_field_are_in_the_list() {
        use crate::fylgja::{DOWN, ENTER, RIGHT, TAB, UP};
        let Some(fonts) = Fonts::load() else { return };
        let act = |k: &str, l: &str| (k.to_string(), l.to_string());
        let actions = vec![act("default", "Open"), act("read", "Mark as read"), act("mute", "Mute"), act(INLINE_REPLY, "Reply")];
        let chat =
            |id: u32, app: &str, time: u64| Notif { actions: actions.clone(), from: Some(":1.9".into()), ..n(id, app, "Lunch?", time) };
        let mut s = Store::default();
        s.add(Notif { from: None, ..chat(1, "Mail", 10) });
        s.add(chat(2, "Chat", 20));
        let area = (0.0, 0.0, 372.0, 500.0);
        let mut icons = Icons::new();
        let mut hits = |s: &mut Store| {
            s.settle((area.2, area.3), &fonts);
            let mut pix = Pixmap::new(372, 500).unwrap();
            paint_list(&mut pix, 1.0, area, s, &on_black(), (0.0, 0.0), 100, &fonts, &mut icons)
        };
        let parts = |hits: &[(Rect, NAct)]| -> Vec<NAct> {
            let its = |a: &NAct| matches!(a, NAct::Button(..) | NAct::Reply(_) | NAct::Send(_));
            hits.iter().map(|h| h.1.clone()).filter(its).collect()
        };
        let drawn = hits(&mut s);
        assert_eq!(
            parts(&drawn),
            [NAct::Button(2, 0), NAct::Button(2, 1), NAct::Reply(2), NAct::Send(2)],
            "none of the one whose app is gone"
        );
        let row = drawn.iter().find(|h| h.1 == NAct::Open(2)).unwrap().0;
        assert_eq!(row.3, HEAD_H + 2.0 * BUTTONS_H - 4.0);
        for (r, _) in drawn.iter().filter(|h| matches!(h.1, NAct::Button(..) | NAct::Reply(_) | NAct::Send(_))) {
            assert!(r.1 > row.1 && r.1 + r.3 < row.1 + row.3 && r.0 + r.2 <= row.0 + row.2, "{r:?} in {row:?}");
        }

        // a question goes first; without one the keyboard starts at the top
        s.add(question(3, "Firewall", 5, ":1.5"));
        hits(&mut s);
        assert_eq!(s.key(DOWN, false), ListKey::Focus(3, On::Button(0)));
        s.remove(3);
        hits(&mut s);
        assert_eq!(s.key(DOWN, false), ListKey::Focus(2, On::Button(0)));
        s.go(2, On::Button(0));
        assert_eq!((s.key(RIGHT, false), s.key(DOWN, false)), (ListKey::Focus(2, On::Button(1)), ListKey::Focus(2, On::Reply)));
        s.go(2, On::Reply);
        assert_eq!((s.key(UP, false), s.key(TAB, false)), (ListKey::Focus(2, On::Button(0)), ListKey::Leave));
        assert_eq!(s.key(ENTER, false), ListKey::Press(2, On::Reply));
        // typed, left and come back to
        assert!(s.type_reply(2) && !s.type_reply(1));
        assert!(s.reply.as_mut().unwrap().type_key(0, "noon"));
        s.leave();
        assert_eq!((s.typing(), s.reply.as_ref().map(|r| r.text.as_str())), (None, Some("noon")));
        assert!(s.type_reply(2));
        assert_eq!((s.typing(), s.reply.as_ref().map(|r| r.text.as_str())), (Some(2), Some("noon")));
        // another message in its place keeps what is typed, and its program's end takes it all away
        s.add(chat(2, "Chat", 30));
        assert_eq!(s.typing(), Some(2));
        assert!(s.sender_gone(":1.9").is_empty(), "no question of its");
        assert_eq!((s.typing(), s.focus, parts(&hits(&mut s))), (None, None, vec![]));
    }

    /// YGG-516: the list shows a waiting question's buttons, in a folded group too, until its program is gone. After a restart
    /// of the panel nobody is known to wait, so the kept question comes back without them.
    #[test]
    fn a_waiting_question_has_its_buttons_in_the_list() {
        let dir = std::env::temp_dir().join(format!("ygg-notify-asks-{}", std::process::id()));
        let saver = Saver::start(|| {});
        let mut s = Store::load(dir.join("n.json"), saver.later());
        s.add(question(1, "Firewall", 10, ":1.5"));
        s.add(n(2, "Mail", "a letter", 20));
        s.add(question(3, "Backup", 30, ":1.6"));
        s.add(n(4, "Backup", "done", 40));
        assert_eq!(s.questions(), [3, 1], "in the list's order: Backup's group is the newest");
        let shown = |s: &Store| {
            let groups = s.groups();
            let rows = rows(&groups, s);
            rows.iter()
                .map(|r| {
                    let id = match r {
                        Row::Head(g) => g.items[0].id,
                        Row::Item(n) => n.id,
                    };
                    (id, matches!(r, Row::Head(_)), r.line(s).height)
                })
                .collect::<Vec<_>>()
        };
        let folded = [(4, true, HEAD_H), (3, false, ITEM_H + BUTTONS_H), (2, true, HEAD_H), (1, true, HEAD_H + BUTTONS_H)];
        assert_eq!(shown(&s), folded, "the question under its folded group's heading, and the one that is a group of its own");
        s.toggle_group("backup");
        assert_eq!(shown(&s)[..3], [(4, true, HEAD_H), (4, false, ITEM_H), (3, false, ITEM_H + BUTTONS_H)], "opened out: once");
        s.toggle_group("backup");

        // a program that asked is gone: only its own question waits no longer
        assert_eq!(s.sender_gone(":1.6"), [3]);
        assert!(s.sender_gone(":1.6").is_empty());
        assert_eq!(s.questions(), [1]);
        assert_eq!(shown(&s), [(4, true, HEAD_H), (2, true, HEAD_H), (1, true, HEAD_H + BUTTONS_H)]);

        // the panel starts again: the question is kept, its buttons are not shown
        saver.flush();
        let back = Store::load(dir.join("n.json"), saver.later());
        assert!(back.get(1).is_some() && back.questions().is_empty());
        assert_eq!(shown(&back).last(), Some(&(1, true, HEAD_H)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An open list whose rows are these, in this room: a notification's id (0: a heading of several), its height, whether it has a
    /// caret, and how many buttons (a question's).
    fn laid_out(rows: &[(u32, f32, bool, usize)], room: f32) -> Store {
        let asks = |buttons: usize| (buttons > 0).then(|| Asker::from(":1.5"));
        let its = rows.iter().filter(|r| r.0 > 0).map(|r| Notif { asks: asks(r.3), ..n(r.0, "App", "Title", 0) });
        let mut s = Store { items: its.map(Arc::new).collect(), ..Store::default() };
        let line = |r: &(u32, f32, bool, usize)| Line {
            id: Some(r.0).filter(|id| *id > 0),
            height: r.1,
            headed: false,
            caret: r.2,
            buttons: r.3,
            ..Line::default()
        };
        s.place(rows.iter().map(line).collect(), room, false);
        s
    }

    /// A key that comes before the list is laid out without a question that was just answered goes to what is still there: the next
    /// question, and stays there once it is laid out.
    #[test]
    fn a_key_goes_to_no_question_that_was_answered() {
        use crate::fylgja::{DOWN, TAB};
        let line = |id: u32| Line { id: Some(id), height: 86.0, buttons: 3, ..Line::default() };
        for key in [DOWN, TAB] {
            let mut s = Store::default();
            [1, 2, 3].into_iter().for_each(|id| s.add(question(id, "Firewall", 10 + u64::from(id), ":1.5")));
            s.place(vec![line(3), line(2), line(1)], 400.0, false);
            s.remove(3);
            assert_eq!(s.key(key, false), ListKey::Focus(2, On::Button(0)));
            s.go(2, On::Button(0));
            s.place(vec![line(2), line(1)], 400.0, false);
            assert_eq!(s.focus, Some((2, On::Button(0))));
            [2, 1].into_iter().for_each(|id| _ = s.remove(id));
            assert_eq!(s.key(key, false), ListKey::Nothing, "none is left");
        }
    }

    /// The keyboard among the list's buttons: into them with Down or Tab, along one question and from one to the next, out above
    /// the first and with Tab past either end.
    #[test]
    fn keys_move_along_the_lists_buttons_and_press_them() {
        use crate::fylgja::{DOWN, ENTER, KP_ENTER, LEFT, RIGHT, SPACE, TAB, UP};
        use ListKey::{Leave, Nothing};
        let press = |s: &mut Store, at: Option<(u32, usize)>, key: u32, shift: bool| {
            s.focus = at.map(|(id, i)| (id, On::Button(i)));
            s.key(key, shift)
        };
        let two = &mut laid_out(&[(7, 86.0, false, 3), (4, 86.0, false, 2)], 400.0);
        let mut go = |at: Option<(u32, usize)>, key: u32| press(two, at, key, false);
        #[allow(non_snake_case)] // as the keys' own names
        let (Focus, Press) = (|id, i| ListKey::Focus(id, On::Button(i)), |id, i| ListKey::Press(id, On::Button(i)));
        assert_eq!((go(None, DOWN), go(None, TAB)), (Focus(7, 0), Focus(7, 0)));
        assert_eq!((go(None, ENTER), go(None, RIGHT), go(None, UP)), (Nothing, Nothing, Nothing), "nothing is pressed unseen");
        assert_eq!((go(Some((7, 0)), RIGHT), go(Some((7, 2)), RIGHT)), (Focus(7, 1), Focus(7, 2)));
        assert_eq!((go(Some((7, 1)), LEFT), go(Some((7, 0)), LEFT)), (Focus(7, 0), Focus(7, 0)));
        assert_eq!((go(Some((7, 2)), DOWN), go(Some((4, 1)), DOWN)), (Focus(4, 1), Focus(4, 1)), "the next has two buttons; the last");
        assert_eq!((go(Some((4, 1)), UP), go(Some((7, 1)), UP)), (Focus(7, 1), Leave));
        assert_eq!((go(Some((7, 1)), TAB), go(Some((7, 2)), TAB), go(Some((4, 1)), TAB)), (Focus(7, 2), Focus(4, 0), Leave));
        assert_eq!((go(Some((7, 2)), ENTER), go(Some((4, 0)), SPACE), go(Some((4, 1)), KP_ENTER)), (Press(7, 2), Press(4, 0), Press(4, 1)));
        assert_eq!(go(Some((7, 2)), 30), Nothing, "a letter");
        // the question the keyboard was on is gone: Enter answers no other one in its place
        assert_eq!((go(Some((9, 1)), ENTER), go(Some((9, 1)), DOWN)), (Nothing, Focus(7, 0)));
        let mut back = |at: Option<(u32, usize)>| press(two, at, TAB, true);
        assert_eq!(back(None), Focus(4, 1), "Shift+Tab: from the end");
        assert_eq!((back(Some((4, 1))), back(Some((4, 0))), back(Some((7, 0)))), (Focus(4, 0), Focus(7, 2), Leave));
        let none = &mut laid_out(&[(3, 54.0, false, 0)], 400.0);
        assert_eq!((press(none, None, DOWN, false), press(none, Some((7, 0)), TAB, true)), (Nothing, Nothing), "no question");
    }

    /// YGG-550: the carets are places for the keyboard as the buttons are, in the order they are seen; a row with neither is none.
    #[test]
    fn keys_go_to_the_carets_too() {
        use crate::fylgja::{DOWN, ENTER, LEFT, RIGHT, SPACE, TAB, UP};
        use ListKey::{Focus, Leave, Press};
        use On::{Button, Caret};
        // a long text, a short one, a heading of several, a long question, a short one, a long text
        let rows =
            [(1, 54.0, true, 0), (2, 54.0, false, 0), (0, 54.0, false, 0), (3, 78.0, true, 3), (4, 86.0, false, 2), (5, 54.0, true, 0)];
        let mut s = laid_out(&rows, 1000.0);
        let mut go = |at: (u32, On), key: u32, shift: bool| {
            s.focus = Some(at);
            s.key(key, shift)
        };
        let all = [(1, Caret), (3, Caret), (3, Button(0)), (3, Button(1)), (3, Button(2)), (4, Button(0)), (4, Button(1)), (5, Caret)];
        for (i, at) in all.iter().enumerate() {
            let place = |i: Option<usize>| i.and_then(|i| all.get(i)).map_or(Leave, |(id, on)| Focus(*id, *on));
            assert_eq!((go(*at, TAB, false), go(*at, TAB, true)), (place(Some(i + 1)), place(i.checked_sub(1))), "Tab from {at:?}");
            assert_eq!((go(*at, ENTER, false), go(*at, SPACE, false)), (Press(at.0, at.1), Press(at.0, at.1)));
        }
        // a line at a time: a question's caret, then its buttons
        let down = [((1, Caret), (3, Caret)), ((3, Caret), (3, Button(0))), ((3, Button(2)), (4, Button(1))), ((4, Button(1)), (5, Caret))];
        for (from, to) in down {
            assert_eq!(go(from, DOWN, false), Focus(to.0, to.1), "Down from {from:?}");
        }
        assert_eq!(go((5, Caret), DOWN, false), Focus(5, Caret), "the last");
        let up = [((5, Caret), (4, Button(0))), ((4, Button(1)), (3, Button(1))), ((3, Button(1)), (3, Caret)), ((3, Caret), (1, Caret))];
        for (from, to) in up {
            assert_eq!(go(from, UP, false), Focus(to.0, to.1), "Up from {from:?}");
        }
        assert_eq!(go((1, Caret), UP, false), Leave);
        // within the row
        assert_eq!((go((3, Caret), RIGHT, false), go((3, Button(0)), LEFT, false)), (Focus(3, Button(0)), Focus(3, Caret)));
        assert_eq!((go((3, Caret), LEFT, false), go((3, Button(2)), RIGHT, false)), (Focus(3, Caret), Focus(3, Button(2))));
        assert_eq!((go((1, Caret), RIGHT, false), go((5, Caret), LEFT, false)), (Focus(1, Caret), Focus(5, Caret)));

        // into the list: to a question that waits, else to the first caret in view
        s.focus = None;
        assert_eq!((s.key(DOWN, false), s.key(TAB, true)), (Focus(3, Button(0)), Focus(5, Caret)));
        s.pressed = vec![3];
        assert_eq!(s.key(DOWN, false), Focus(4, Button(0)), "that one is being answered");
        let mut s = laid_out(&[(1, 54.0, true, 0), (2, 54.0, false, 0), (3, 54.0, true, 0), (4, 54.0, false, 0)], 54.0);
        assert_eq!(s.key(DOWN, false), Focus(1, Caret));
        s.wheel(1);
        assert_eq!(s.key(TAB, false), Focus(3, Caret), "the first one is scrolled away");
        s.wheel(2);
        assert_eq!(s.key(DOWN, false), Focus(3, Caret), "none further down: the last");
        assert_eq!(laid_out(&[(2, 54.0, false, 0)], 54.0).key(DOWN, false), ListKey::Nothing);
    }

    /// YGG-550: the wheel goes a row at a time, and through a row that is higher than the list by three lines at a time, down to its
    /// end and up again; so do Up and Down with the keyboard on its caret, before they go on.
    #[test]
    fn a_row_higher_than_the_list_is_scrolled_through() {
        use crate::fylgja::{DOWN, UP};
        let at = |row: usize, into: f32| Scroll { row, into };
        let rows = [(1, 54.0, true, 0), (2, 254.0, true, 0), (3, 86.0, false, 2)];
        let mut s = laid_out(&rows, 150.0);
        let mut seen = vec![];
        for by in [1; 6].into_iter().chain([-1; 6]) {
            s.wheel(by);
            seen.push(s.scroll);
        }
        let (down, up) = ([at(1, 0.0), at(1, 48.0), at(1, 96.0), at(1, 104.0), at(2, 0.0), at(2, 0.0)], [56.0, 8.0, 0.0]);
        assert_eq!(seen[..6], down, "its last line is at the foot before the next row comes, and the last row stays");
        assert_eq!(seen[6..], [at(1, 104.0), at(1, up[0]), at(1, up[1]), at(1, up[2]), at(0, 0.0), at(0, 0.0)]);

        // the notification centre's ends with its last rows filling the room
        let lines = std::mem::take(&mut s.view.rows);
        s.place(lines, 150.0, true);
        s.wheel(9);
        assert_eq!(s.scroll, at(1, 190.0), "the end of the high one above the last");
        s.wheel(-1);
        assert_eq!(s.scroll, at(1, 142.0));

        // the keyboard; the list is laid out anew for every picture
        let drawn = |s: &mut Store| s.place(s.view.rows.clone(), 150.0, false);
        let mut s = laid_out(&rows, 150.0);
        s.go(2, On::Caret);
        drawn(&mut s);
        assert_eq!(s.scroll, at(1, 0.0), "at its top");
        for into in [48.0, 96.0, 104.0] {
            assert_eq!(s.key(DOWN, false), ListKey::Turn(1));
            s.turn(1);
            drawn(&mut s);
            assert_eq!(s.scroll, at(1, into), "it stays where the key put it");
        }
        assert_eq!(s.key(DOWN, false), ListKey::Focus(3, On::Button(0)));
        assert_eq!(s.key(UP, false), ListKey::Turn(-1));
        s.scroll = at(1, 0.0);
        assert_eq!(s.key(UP, false), ListKey::Focus(1, On::Caret));
        // on a question's button in a high row its end shows, where the buttons are
        let mut s = laid_out(&[(1, 54.0, true, 0), (2, 254.0, true, 2)], 150.0);
        s.go(2, On::Button(1));
        drawn(&mut s);
        assert_eq!(s.scroll, at(1, 104.0));
        s.leave();
        drawn(&mut s);
        assert_eq!(s.scroll, at(1, 104.0), "the mouse takes the keyboard off: nothing moves");
    }

    /// Where a list starts to show a row: a list with room for what it needs stays where it is; a row further down comes to the foot,
    /// one further up to the top.
    #[test]
    fn a_list_goes_to_the_row_that_is_to_be_seen() {
        let at = |row: usize, into: f32| Scroll { row, into };
        let h = [54.0, 46.0, 46.0, 300.0, 54.0, 54.0];
        let show = |now: Scroll, row: usize, side: Side| first_to_show(&h, now, 150.0, row, row == 1, side);
        assert_eq!(show(at(0, 0.0), 2, Side::Any), at(0, 0.0), "in view");
        assert_eq!((show(at(2, 0.0), 1, Side::Any), show(at(1, 0.0), 0, Side::Any)), (at(0, 0.0), at(0, 0.0)), "with its heading");
        assert_eq!((show(at(4, 0.0), 2, Side::Any), show(at(3, 40.0), 2, Side::Any)), (at(2, 0.0), at(2, 0.0)), "up to the top");
        assert_eq!((show(at(3, 0.0), 4, Side::Any), show(at(3, 0.0), 5, Side::Top)), (at(3, 204.0), at(3, 258.0)), "down to the foot");
        // one higher than the room: its top, its end, or as it is
        assert_eq!(
            (show(at(0, 0.0), 3, Side::Any), show(at(5, 0.0), 3, Side::Top), show(at(3, 90.0), 3, Side::Top)),
            (at(3, 0.0), at(3, 0.0), at(3, 0.0))
        );
        assert_eq!((show(at(0, 0.0), 3, Side::End), show(at(3, 90.0), 3, Side::Any)), (at(3, 150.0), at(3, 90.0)));

        // how far a list scrolls whose last rows fill the room
        let ends =
            [([54.0, 46.0, 30.0], 1000.0, at(0, 0.0)), ([54.0, 46.0, 30.0], 76.0, at(1, 0.0)), ([54.0, 46.0, 30.0], 75.0, at(2, 0.0))];
        for (rows, room, end) in ends {
            assert_eq!(filled(&rows, room), end, "{rows:?} in {room}");
        }
        assert_eq!((filled(&[54.0, 46.0], 10.0), filled(&[], 10.0)), (at(1, 36.0), at(0, 0.0)));
    }

    /// YGG-550: a row whose title or text does not fit has a caret, which opens it out to all of it; a short one has none. What is opened
    /// out stays so while its text changes, until the list closes or the notification goes.
    #[test]
    fn a_text_that_does_not_fit_opens_out() {
        let Some(fonts) = Fonts::load() else { return };
        let long = "The kernel does not have all of the files to start with. Please do not restart before that is repaired. ".repeat(3);
        let mut s = Store::default();
        s.add(Notif { body: long.clone(), ..n(1, "Updates", "This computer may not start again", 5) });
        s.add(Notif { body: "a\nb".into(), ..n(2, "Lines", "Two of them", 4) });
        s.add(Notif { body: String::new(), ..n(3, "Mail", &long, 3) });
        s.add(Notif { body: "x".into(), ..n(4, "Mail", "Short", 2) });
        s.add(Notif { body: long.clone(), ..question(5, "Firewall", 1, ":1.5") });
        s.toggle_group("mail");
        s.settle((400.0, 2000.0), &fonts);
        let carets = |s: &Store| (1..=5).map(|id| s.is_whole(id)).collect::<Vec<_>>();
        assert_eq!(carets(&s), [Some(false), Some(false), Some(false), None, Some(false)]);
        let height = |s: &Store, id: u32| s.view.rows.iter().find(|r| r.id == Some(id)).unwrap().height;
        let closed = [HEAD_H, HEAD_H, ITEM_H, ITEM_H, HEAD_H + BUTTONS_H];
        assert_eq!((1..=5).map(|id| height(&s, id)).collect::<Vec<_>>(), closed);

        (1..=5).for_each(|id| s.toggle_whole(id));
        s.settle((400.0, 2000.0), &fonts);
        assert_eq!(carets(&s), [Some(true), Some(true), Some(true), None, Some(true)]);
        let lines = |bold: bool, text: &str, size: f32, max: f32| {
            crate::fylgja::wrap(if bold { &fonts.bold } else { &fonts.regular }, size, text, max, 99).0.len() as f32
        };
        let (text, title) = (lines(false, &long, 11.5, 316.0), lines(true, &long, 12.0, 324.0));
        assert!(text >= 4.0 && title >= 4.0);
        // a heading has room for one line, the title or the text; the row of one of several for one of each
        let opened =
            [HEAD_H + text * LINE_H, HEAD_H + 2.0 * LINE_H, ITEM_H + (title - 2.0) * LINE_H, ITEM_H, HEAD_H + BUTTONS_H + text * LINE_H];
        assert_eq!((1..=5).map(|id| height(&s, id)).collect::<Vec<_>>(), opened);

        // its app changes the text
        s.add(Notif { body: "c\nd\ne".into(), ..n(2, "Lines", "Three of them", 4) });
        s.settle((400.0, 2000.0), &fonts);
        assert_eq!((s.is_whole(2), height(&s, 2)), (Some(true), HEAD_H + 3.0 * LINE_H));
        // it goes, and another has its number
        s.remove(2);
        s.add(Notif { body: "a\nb".into(), ..n(2, "Lines", "Two of them", 4) });
        s.settle((400.0, 2000.0), &fonts);
        assert_eq!((s.is_whole(2), s.is_whole(1)), (Some(false), Some(true)));
        s.toggle_whole(1);
        s.toggle_whole(99);
        s.settle((400.0, 2000.0), &fonts);
        assert_eq!((s.is_whole(1), height(&s, 1), s.is_whole(99)), (Some(false), HEAD_H, None), "closed again");
        s.closed();
        s.settle((400.0, 2000.0), &fonts);
        assert_eq!(carets(&s), [Some(false), Some(false), Some(false), None, Some(false)], "the list was closed");
    }

    /// A click beside a question's buttons does nothing, unless its app said what it means (its action "default"); on any other
    /// notification it goes to the app.
    #[test]
    fn a_click_beside_a_questions_buttons_does_nothing() {
        let ask = question(1, "Firewall", 1, ":1.5");
        assert_eq!((ask.row_act(), n(2, "Mail", "x", 2).row_act()), (NAct::Row(1), NAct::Open(2)));
        let mut opens = ask.clone();
        opens.actions.push(("default".into(), String::new()));
        assert_eq!(opens.row_act(), NAct::Open(1));
        assert_eq!(Notif { asks: None, ..ask }.row_act(), NAct::Open(1), "nobody waits for its answer any more");
    }

    /// Gives out the pop-ups' places where there is room enough.
    fn fill(t: &mut Toasts, s: &Store, typing: Option<u32>) -> Vec<u32> {
        t.fill(s, typing, f32::MAX, |_| Heights::default())
    }

    /// There is room for three pop-ups, and waiting questions hold at most two of the places: an ordinary one always has the third,
    /// a further question waits its turn, and a critical notification comes before them all.
    #[test]
    fn waiting_questions_hold_two_of_the_three_places() {
        let (mut s, mut t) = (Store::default(), Toasts::default());
        // what is on screen for the first time once this one came
        let come = |s: &mut Store, t: &mut Toasts, n: Notif| {
            t.add(n.id);
            s.add(n);
            fill(t, s, None)
        };
        // four ordinary ones: the oldest goes for good
        for id in 1..=4 {
            assert_eq!(come(&mut s, &mut t, n(id, "Mail", "x", 1)), [id]);
        }
        assert_eq!(t.up(), [2, 3, 4]);
        // a question among them stays while ordinary ones come and go
        assert_eq!(come(&mut s, &mut t, question(5, "Firewall", 5, ":1.5")), [5]);
        for id in 6..=9 {
            assert_eq!(come(&mut s, &mut t, n(id, "Mail", "x", 1)), [id]);
        }
        assert_eq!(t.up(), [5, 8, 9]);
        // a second one has a place, a third waits its turn, and ordinary ones still come
        assert_eq!(come(&mut s, &mut t, question(10, "Firewall", 10, ":1.6")), [10]);
        assert!(come(&mut s, &mut t, question(11, "Firewall", 11, ":1.7")).is_empty());
        assert_eq!(t.up(), [5, 9, 10]);
        assert_eq!(come(&mut s, &mut t, n(12, "Monitor", "x", 12)), [12]);
        assert_eq!(t.up(), [5, 10, 12]);
        // one is answered: the next slides in, and is heard then
        s.remove(5);
        t.remove(5);
        assert_eq!(fill(&mut t, &s, None), [11]);
        assert_eq!(t.up(), [10, 11, 12]);
        // critical ones take the ordinary one's place, then the questions', the older question last; those come back unheard
        let critical = |id| Notif { urgency: 2, ..n(id, "Battery", "nearly empty", 1) };
        for (id, up) in [(13, [10, 11, 13]), (14, [10, 13, 14]), (15, [13, 14, 15])] {
            assert_eq!(come(&mut s, &mut t, critical(id)), [id]);
            assert_eq!(t.up(), up);
        }
        [13, 14, 15].iter().for_each(|id| t.time_up(*id, &s));
        assert!(fill(&mut t, &s, None).is_empty());
        assert_eq!(t.up(), [10, 11]);
        // put away with its x: not again
        t.remove(10);
        fill(&mut t, &s, None);
        assert_eq!(t.up(), [11]);
        // the one a reply is typed into keeps its place whatever comes
        come(&mut s, &mut t, n(16, "Chat", "x", 1));
        for id in 17..=19 {
            t.add(id);
            s.add(critical(id));
            fill(&mut t, &s, Some(16));
        }
        assert_eq!(t.up(), [16, 18, 19]);
        // an app was muted
        assert!(t.keep(|id| id != 18) && !t.keep(|id| id != 18));
        fill(&mut t, &s, None);
        assert_eq!(t.up(), [11, 16, 19]);
    }

    /// YGG-550: where the screen is too low for three pop-ups there are fewer, each of them whole. The second question gives its place to
    /// one that is none, and has it back after; with room for a single one a question that waits has it.
    #[test]
    fn on_a_low_screen_there_are_fewer_pop_ups() {
        let (mut s, mut t) = (Store::default(), Toasts::default());
        // a question is 100 high here, one with a long title 150, anything else 80
        let high = |n: &Notif| [if n.asks.is_none() { 80.0 } else { 100.0 + n.body.len() as f32 }; TOAST_LINES + 1];
        let fill = |t: &mut Toasts, s: &Store, room: f32| (t.fill(s, None, room, high), t.up());
        let two = 200.0 + TOAST_GAP;
        for id in 1..=4 {
            s.add(Notif { body: " ".repeat(if id == 3 { 50 } else { 0 }), ..question(id, "Firewall", 1, &format!(":1.{id}")) });
            t.add(id);
        }
        assert_eq!(fill(&mut t, &s, two), (vec![1, 2], vec![1, 2]));
        s.add(n(5, "Mail", "x", 5));
        t.add(5);
        assert_eq!(fill(&mut t, &s, two), (vec![5], vec![1, 5]), "the second question makes way");
        t.time_up(5, &s);
        assert_eq!(fill(&mut t, &s, two), (vec![], vec![1, 2]), "it is back, unheard");
        // the third does not fit beside the second, and the fourth, which does, came after it
        s.remove(1);
        assert_eq!(fill(&mut t, &s, two), (vec![], vec![2]));
        assert_eq!(fill(&mut t, &s, two + 50.0), (vec![3], vec![2, 3]), "there is more room now");
        // room for one: only a critical one comes before the question
        s.add(n(6, "Mail", "x", 6));
        t.add(6);
        assert_eq!(fill(&mut t, &s, 120.0), (vec![], vec![2]));
        s.add(Notif { urgency: 2, ..n(7, "Battery", "nearly empty", 7) });
        t.add(7);
        assert_eq!(fill(&mut t, &s, 120.0), (vec![7], vec![7]));
        t.remove(7);
        assert_eq!(fill(&mut t, &s, 120.0), (vec![], vec![2]));
        assert_eq!(fill(&mut t, &s, 10.0), (vec![], vec![2]), "one is there in any case");
        assert_eq!(fill(&mut t, &s, f32::MAX), (vec![], vec![2, 3]), "the message is only in the list");
    }

    /// Of the questions that wait for a place a critical one comes first, then the one that waited longest.
    #[test]
    fn a_critical_question_goes_first_and_then_the_oldest() {
        let (mut s, mut t) = (Store::default(), Toasts::default());
        for (id, urgency) in [(1, 1), (2, 1), (3, 1), (4, 1), (5, 2)] {
            s.add(Notif { urgency, ..question(id, "Firewall", 1, &format!(":1.{id}")) });
            t.add(id);
        }
        for (answered, up) in [(None, [1, 5]), (Some(5), [1, 2]), (Some(1), [2, 3]), (Some(2), [3, 4])] {
            answered.iter().for_each(|id| t.remove(*id));
            fill(&mut t, &s, None);
            assert_eq!(t.up(), up, "{answered:?} was answered");
        }
        // a critical one takes a place that another question has
        s.add(Notif { urgency: 2, ..question(6, "Heimdall", 2, ":1.6") });
        t.add(6);
        fill(&mut t, &s, None);
        assert_eq!(t.up(), [3, 6]);
    }

    /// The clock of the events starts again at zero after 49 days, and a clock that cannot be the same one says nothing.
    #[test]
    fn how_long_ago_a_press_was_made() {
        for (clock, time, ms) in [(5_000, 4_700, 300), (5, u32::MAX - 4, 10), (90, 100, 0), (20_000, 5, 0), (7, 7, 0)] {
            assert_eq!(late(clock, time), Duration::from_millis(ms), "{time} seen at {clock}");
        }
    }

    /// A pop-up's time counts from when it was drawn. Where a question may not stay, its time is up like any other's and it is away
    /// until it may, unless its program is gone by then.
    #[test]
    fn a_question_whose_time_is_up_comes_back_while_it_waits() {
        let mut s = Store::default();
        s.add(n(1, "Mail", "x", 1));
        s.add(question(2, "Firewall", 2, ":1.5"));
        s.add(question(3, "Backup", 3, ":1.6"));
        let mut t = Toasts::default();
        [1, 2, 3].iter().for_each(|id| t.add(*id));
        assert_eq!(fill(&mut t, &s, None), [1, 2, 3]);
        let time = toast_time(s.get(2).unwrap());
        assert_eq!(time, Duration::from_secs(7));
        assert_eq!(toast_time(&Notif { urgency: 2, ..n(9, "A", "x", 1) }), Duration::from_secs(14));
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        assert_eq!(t.left(2, time, start), None, "not drawn yet");
        assert_eq!(t.drawn(start), [1, 2, 3]);
        assert!(t.drawn(at(1)).is_empty(), "their time started once");
        assert_eq!((t.left(2, time, at(3)), t.left(2, time, at(60))), (Some(Duration::from_secs(4)), Some(Duration::ZERO)));
        [1, 2, 3].iter().for_each(|id| t.time_up(*id, &s));
        fill(&mut t, &s, None);
        assert_eq!((t.up(), t.left(2, time, at(9))), (vec![], None));
        s.sender_gone(":1.6");
        t.may_stay();
        assert!(fill(&mut t, &s, None).is_empty(), "heard once");
        assert_eq!(t.up(), [2], "not the one nobody waits for, nor the ordinary one");
        assert_eq!(t.drawn(at(20)), [2], "on screen again, it has its time again");
        assert_eq!(t.left(2, time, at(22)), Some(Duration::from_secs(5)));
        // changed by its app: heard and timed as a new one, where it is
        t.add(2);
        assert_eq!(fill(&mut t, &s, None), [2]);
        assert_eq!((t.up(), t.drawn(at(30)), t.left(2, time, at(30))), (vec![2], vec![2], Some(time)));
        // its app changed it into something that asks nothing: like any other
        s.add(n(2, "Firewall", "allowed", 40));
        t.time_up(2, &s);
        t.may_stay();
        fill(&mut t, &s, None);
        assert!(t.up().is_empty());
    }

    /// One press answers one question, and none that was not there to be read: a press counts once the question has been in its place,
    /// as it is, for half a second.
    #[test]
    fn a_question_takes_a_press_only_where_it_has_been_to_be_read() {
        let mut s = Store::default();
        s.add(question(1, "Firewall", 1, ":1.5"));
        s.add(question(2, "Backup", 2, ":1.6"));
        s.add(n(3, "Mail", "x", 3));
        // a row at `y` with a button on it
        let row = |id: u32, y: f32| [((0.0, y, 300.0, 80.0), NAct::Row(id)), ((10.0, y + 50.0, 60.0, 26.0), NAct::Button(id, 0))];
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut seen = Seen::default();
        let takes = |seen: &Seen, s: &Store, act: &NAct, at: Instant| seen.takes(s, act, at, || None);
        let allow = |id: u32| NAct::Button(id, 0);
        assert!(!takes(&seen, &s, &allow(1), at(9000)), "not on this surface");
        seen.drawn(&s, &[row(2, 0.0), row(1, 100.0)].concat(), start);
        assert!(!takes(&seen, &s, &allow(1), at(499)) && takes(&seen, &s, &allow(1), at(500)));
        // drawn again where it is, and pointed at (its x is there only then), it goes on counting
        let hot = [row(2, 0.0), row(1, 100.0)].concat().into_iter().chain([((280.0, 3.0, 14.0, 14.0), NAct::Dismiss(2))]);
        seen.drawn(&s, &hot.collect::<Vec<_>>(), at(400));
        assert!(takes(&seen, &s, &NAct::Dismiss(2), at(500)) && !takes(&seen, &s, &NAct::Dismiss(2), at(300)));
        // the upper one is answered and the other slides into its place
        s.remove(2);
        seen.drawn(&s, &row(1, 0.0), at(1000));
        assert!(!takes(&seen, &s, &allow(1), at(1200)), "the second click of a double click");
        assert!(!takes(&seen, &s, &allow(1), at(900)), "pressed before it was there");
        assert!(takes(&seen, &s, &allow(1), at(1500)));
        // its app changes what it says: it counts from when that is drawn
        s.add(Notif { summary: "Erase everything?".into(), ..question(1, "Firewall", 4, ":1.5") });
        assert!(!takes(&seen, &s, &allow(1), at(3000)));
        seen.drawn(&s, &row(1, 0.0), at(3000));
        assert!(!takes(&seen, &s, &allow(1), at(3400)) && takes(&seen, &s, &allow(1), at(3500)));
        // something lay over it, or elsewhere
        seen.uncovered(|r| r.1 > 90.0, at(4000));
        assert!(takes(&seen, &s, &allow(1), at(4100)));
        seen.uncovered(|r| r.1 > 40.0, at(4000));
        assert!(!takes(&seen, &s, &allow(1), at(4100)) && takes(&seen, &s, &allow(1), at(4500)));
        // what takes it along with others waits for it too, but not for one that is out of sight
        s.add(question(5, "Backup", 5, ":1.6"));
        let group = |key: &str| NAct::ClearGroup(key.into());
        assert!(!takes(&seen, &s, &NAct::ClearAll, at(4100)) && takes(&seen, &s, &NAct::ClearAll, at(4500)));
        assert!(!takes(&seen, &s, &group("firewall"), at(4100)) && takes(&seen, &s, &group("backup"), at(4100)));
        // its screen was dark, or covered, until later
        let lit = |ms: u64, act: &NAct| seen.takes(&s, act, at(ms), || Some(at(5000)));
        assert!(!lit(4900, &allow(1)) && !lit(5400, &allow(1)) && !lit(5400, &NAct::ClearAll) && lit(5500, &allow(1)));
        // ordinary notifications are never held back
        assert!([NAct::Open(3), NAct::Button(3, 0), NAct::Dismiss(3), group("mail"), NAct::Toggle("mail".into()), NAct::ToggleDnd]
            .iter()
            .all(|a| takes(&seen, &s, a, at(4100))));
    }

    /// What a question says counts too: other buttons, another title, another name or another text, and it is a new one to be read. Only
    /// a text that goes on changing (a counter) is nothing new after its third change, until it stood still for two seconds: such a
    /// question can be answered. To put one away is not to answer it: that waits for its place alone.
    #[test]
    fn a_question_that_says_something_else_is_read_anew() {
        let (start, place) = (Instant::now(), (0.0, 0.0, 300.0, 80.0));
        let at = |ms: u64| start + Duration::from_millis(ms);
        let asked = || question(1, "Files", 1, ":1.5");
        let (pause, away) = (NAct::Button(1, 0), [NAct::Dismiss(1), NAct::ClearGroup("files".into()), NAct::ClearAll]);
        let shows = |seen: &mut Seen, s: &mut Store, n: Notif, ms: u64| {
            s.add(n);
            seen.drawn(s, &[(place, NAct::Row(1))], at(ms));
        };
        let takes = |seen: &Seen, s: &Store, ms: u64| {
            assert!(away.iter().all(|a| seen.takes(s, a, at(ms), || None)), "it can be put away");
            seen.takes(s, &pause, at(ms), || None)
        };
        let button = |k: &str, l: &str| vec![(k.to_string(), l.to_string())];
        for (what, other) in [
            ("title", Notif { summary: "Erase it?".into(), ..asked() }),
            ("text", Notif { body: "/home".into(), ..asked() }),
            ("app", Notif { app: "FILES".into(), ..asked() }),
            ("buttons", Notif { actions: button("allow", "Erase"), ..asked() }),
            ("answer", Notif { actions: button("erase", "Allow"), ..asked() }),
            ("asker", Notif { asks: Some(":1.6".into()), ..asked() }),
        ] {
            let (mut seen, mut s) = (Seen::default(), Store::default());
            shows(&mut seen, &mut s, asked(), 0);
            assert!(takes(&seen, &s, 1000), "{what}");
            s.add(other.clone());
            assert!(!takes(&seen, &s, 1000), "{what}: not drawn yet");
            shows(&mut seen, &mut s, other, 1000);
            assert!(!takes(&seen, &s, 1499) && takes(&seen, &s, 1500), "{what}");
        }

        // a counter, four times a second
        let counts = |n: u64| Notif { body: format!("{n} files left"), ..asked() };
        let (mut seen, mut s) = (Seen::default(), Store::default());
        shows(&mut seen, &mut s, asked(), 0);
        for n in 1..=3 {
            shows(&mut seen, &mut s, counts(n), 1000 + 250 * n);
            assert!(!takes(&seen, &s, 1000 + 250 * n + 200), "change {n}");
        }
        for n in 4..=20 {
            s.add(counts(n));
            let now = 1000 + 250 * n;
            assert_eq!(takes(&seen, &s, now), n >= 5, "change {n}, not drawn yet: half a second after the third");
            shows(&mut seen, &mut s, counts(n), now);
            assert_eq!(takes(&seen, &s, now), n >= 5, "change {n}");
        }
        // another title is read anew, and the text under it still goes on changing
        let paused = |n: u64| Notif { summary: "Paused".into(), ..counts(n) };
        shows(&mut seen, &mut s, paused(20), 6100);
        shows(&mut seen, &mut s, paused(21), 6350);
        assert!(!takes(&seen, &s, 6599) && takes(&seen, &s, 6600));
        shows(&mut seen, &mut s, paused(24), 7300);
        assert!(takes(&seen, &s, 7300));
        // and so is a change after two seconds of standing still, drawn or not
        s.add(paused(25));
        assert!(takes(&seen, &s, 9299) && !takes(&seen, &s, 9300));
        shows(&mut seen, &mut s, paused(25), 9300);
        assert!(!takes(&seen, &s, 9799) && takes(&seen, &s, 9800));
        // it waits for its place all the same
        seen.drawn(&s, &[((0.0, 90.0, 300.0, 80.0), NAct::Row(1))], at(9900));
        assert!(away.iter().chain([&pause]).all(|a| !seen.takes(&s, a, at(10_300), || None)));

        // a copy that names each of its files in its title too, one a second: half of the time
        let (mut seen, mut s) = (Seen::default(), Store::default());
        shows(&mut seen, &mut s, asked(), 0);
        for n in 2..=20 {
            shows(&mut seen, &mut s, Notif { summary: format!("File {}", n / 4), ..counts(n) }, 250 * n);
            assert_eq!(takes(&seen, &s, 250 * n), n > 4 && n % 4 >= 2, "change {n}");
        }
    }

    /// Two programs' questions with a counter in each: neither moves the other in the list or takes it out of view as it counts.
    #[test]
    fn a_question_that_counts_stays_in_its_place() {
        let mut s = Store::default();
        let counts = |id: u32, app: &str, time: u64| Notif { body: format!("{time} left"), ..question(id, app, time, &format!(":1.{id}")) };
        s.add(counts(1, "Files", 1));
        s.add(counts(2, "Backup", 2));
        // (the wheel turned: the list stays where the person put it)
        s.wheel(1);
        s.add(counts(1, "Files", 9));
        assert_eq!((s.questions(), s.sought(), s.get(1).unwrap().body.as_str()), (vec![2, 1], None, "9 left"));
        s.add(Notif { summary: "Erase it?".into(), ..counts(1, "Files", 10) });
        assert_eq!((s.questions(), s.sought()), (vec![1, 2], Some((1, Side::Top))), "a new question");
    }

    /// A press that the panel comes to late counts from when it was made; a time of another clock is no help.
    #[test]
    fn a_press_is_as_old_as_its_event_says() {
        let age = |by: i32| Instant::now() - pressed_at(event_clock().wrapping_add_signed(-by));
        assert!(age(4000) >= Duration::from_millis(3990));
        assert!([0, -5000, 60_000].into_iter().all(|by| age(by) < Duration::from_secs(3)));
    }

    /// The open list shows a question that waits, however far down it is and however little room there is, until the wheel is turned.
    #[test]
    fn the_open_list_shows_a_question_that_waits() {
        let Some(fonts) = Fonts::load() else { return };
        let settle = |s: &mut Store, h: f32| s.settle((400.0, h), &fonts);
        let mut s = Store::default();
        s.add(question(1, "Firewall", 1, ":1.5"));
        for id in 2..=20 {
            s.add(n(id, &format!("App {id}"), "x", id as u64));
        }
        let first = |s: &Store| {
            let groups = s.groups();
            match rows(&groups, s)[s.scroll.row] {
                Row::Head(g) => g.items[0].id,
                Row::Item(n) => n.id,
            }
        };
        let sought = |s: &Store| s.sought().map(|q| q.0);
        s.opened();
        settle(&mut s, 400.0);
        assert_eq!(first(&s), 6, "it is the last of what fits: 400 less the foot, itself and five headings");
        settle(&mut s, FOOT_H + 20.0);
        assert_eq!(first(&s), 1, "less room than it needs: as much of it as fits");
        settle(&mut s, HEAD_H + BUTTONS_H + FOOT_H);
        assert_eq!((first(&s), s.scroll.into), (1, 0.0), "room for it alone");
        // the wheel: it stays where the person put it, within its rows
        s.wheel(-5);
        settle(&mut s, HEAD_H + BUTTONS_H + FOOT_H);
        assert_eq!(first(&s), 6);
        s.wheel(100);
        settle(&mut s, 400.0);
        assert_eq!(first(&s), 1, "the last row");
        // closed and opened, or another of the lists: from the top again, and down to the question
        s.closed();
        s.opened();
        settle(&mut s, 400.0);
        assert_eq!(first(&s), 6);
        s.wheel(-100);
        settle(&mut s, 400.0);
        assert_eq!(first(&s), 20);
        // another comes while the list is open: the list goes to it; the keyboard's place goes before it
        s.add(question(21, "App 9", 0, ":1.6"));
        settle(&mut s, 400.0);
        assert_eq!((first(&s), sought(&s)), (13, Some(21)), "under its group's heading, the last of what fits");
        s.go(21, On::Button(0));
        s.add(question(22, "App 8", 0, ":1.7"));
        assert_eq!(sought(&s), Some(21));
        // answered: the first of the others
        s.remove(21);
        assert_eq!(sought(&s), Some(22));
        // an opened-out group is what the person looks at now
        s.toggle_group("app 9");
        assert_eq!(sought(&s), None);
        s.opened();
        s.sender_gone(":1.7");
        assert_eq!(sought(&s), Some(1));
        s.sender_gone(":1.5");
        assert_eq!(sought(&s), None);
    }

    /// A list too low for a question shows as much of it as fits above its foot, and takes no press on a button that is cut off.
    #[test]
    fn a_question_taller_than_the_list_is_cut_off() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut s = Store::default();
        s.add(question(1, "Firewall", 1, ":1.5"));
        s.add(n(2, "Mail", "newer", 2));
        s.opened();
        let p = quick::pal(true);
        for (h, buttons) in [(s.needs(), 3), (s.needs() - 20.0, 0), (FOOT_H + 30.0, 0)] {
            let mut pix = Pixmap::new(400, h as u32).unwrap();
            s.settle((400.0, h), &fonts);
            let hits = paint_list(&mut pix, 1.0, (0.0, 0.0, 400.0, h), &s, &p, (0.0, 0.0), 9, &fonts, &mut icons);
            let end = h - FOOT_H;
            let row = hits.iter().find(|x| x.1 == NAct::Row(1)).expect("the question").0;
            assert!(row.1 == 0.0 && row.3 > 0.0 && row.3 <= end + 0.5, "{h}: {row:?}");
            assert_eq!(hits.iter().filter(|x| matches!(x.1, NAct::Button(..))).count(), buttons, "{h}");
            let drawn = |y: f32| pix.pixel(30, y as u32).unwrap().alpha() > 0;
            assert!(drawn(end - 5.0) && !drawn(end + 1.0), "{h}: drawn down to the foot, not over it");
        }
    }

    /// YGG-566: only a bus that says so makes a program gone, and its question anybody's: one that does not answer, or cannot be asked,
    /// does not.
    #[test]
    fn a_bus_that_does_not_answer_makes_no_program_gone() {
        assert!(says_gone(|| Ok(false)) && !says_gone(|| Ok(true)));
        assert!(!says_gone(|| Err(zbus::Error::InvalidReply)), "it cannot be asked");
        let (_open, never) = std::sync::mpsc::channel::<()>();
        let silent = move || {
            let _ = never.recv();
            Ok(false)
        };
        assert!(!says_gone(silent), "it does not answer");
    }

    /// The keyboard leaves a question whose app gives it other buttons, or asks no more; other words alone do not take it off.
    #[test]
    fn the_keyboard_leaves_a_question_that_gets_other_buttons() {
        let mut s = Store::default();
        s.add(question(1, "Firewall", 1, ":1.5"));
        let on = |s: &mut Store, n: Notif| {
            s.focus = Some((1, On::Button(2)));
            s.add(n);
            s.focus
        };
        assert_eq!(on(&mut s, Notif { body: "port 443".into(), ..question(1, "Firewall", 2, ":1.5") }), Some((1, On::Button(2))));
        assert_eq!(on(&mut s, question(2, "Firewall", 2, ":1.5")), Some((1, On::Button(2))), "another one");
        let mut fewer = question(1, "Firewall", 3, ":1.5");
        fewer.actions.truncate(2);
        assert_eq!(on(&mut s, fewer.clone()), None);
        assert_eq!(on(&mut s, Notif { asks: None, ..fewer.clone() }), None);
        s.add(question(1, "Firewall", 3, ":1.5"));
        s.focus = Some((1, On::Button(2)));
        s.sender_gone(":1.5");
        assert_eq!(s.focus, None);
        // its caret is there whatever it asks
        s.add(question(1, "Firewall", 3, ":1.5"));
        s.focus = Some((1, On::Caret));
        s.sender_gone(":1.5");
        s.add(fewer);
        assert_eq!(s.focus, Some((1, On::Caret)));
        for gone in
            [|s: &mut Store| drop(s.remove(1)), |s: &mut Store| drop(s.clear_group("firewall")), |s: &mut Store| drop(s.clear_all())]
        {
            s.add(question(1, "Firewall", 3, ":1.5"));
            s.focus = Some((1, On::Button(2)));
            gone(&mut s);
            assert_eq!(s.focus, None);
        }
    }

    #[test]
    fn a_picture_named_by_a_file_address() {
        assert_eq!(file_path("file:///home/a%20b/x.png").as_deref(), Some("/home/a b/x.png"));
        assert_eq!(file_path("/tmp/y.png").as_deref(), Some("/tmp/y.png"));
        assert_eq!(file_path("dialog-information"), None);
        assert_eq!(file_path("file://relative%"), None);
    }

    #[test]
    fn an_alert_replayed_after_the_monitor_restarts_is_not_announced_again() {
        let alert = |time: &str, summary: &str| {
            serde_json::json!({"time": time, "detector_id": "file-watch", "severity": "warning", "summary": summary,
                "event_kind": "file_created", "event_text": "x", "session_id": "s1"})
        };
        let mut seen = HashSet::new();
        assert!(fresh_alerts(&[alert("2026-11-24T01:00:00Z", "old")], &mut seen, true).is_empty(), "there before the panel");
        let new = fresh_alerts(&[alert("2026-11-24T01:00:00Z", "old"), alert("2026-11-24T02:00:00Z", "A")], &mut seen, false);
        assert_eq!(new.len(), 1);
        let shown = from_alert(&new[0], "warning", 1).unwrap();
        // the monitor restarts: its session's alerts come back with the times of the replay
        let replay = [alert("2026-11-24T03:00:00Z", "old"), alert("2026-11-24T03:00:01Z", "A")];
        assert!(fresh_alerts(&replay, &mut seen, false).is_empty(), "nothing announced twice");
        let mut store = Store::default();
        store.add(shown);
        assert_eq!(store.len(), 1, "one notification kept");
        // a different alert after the replay is new
        let b = fresh_alerts(&[replay[0].clone(), replay[1].clone(), alert("2026-11-24T03:05:00Z", "B")], &mut seen, false);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0]["summary"], "B");
    }

    /// A folder of a test's own for the file of the known alerts; one place for each sign-in of the same account.
    struct Account(PathBuf);

    impl Account {
        fn new(name: &str) -> Account {
            let dir = std::env::temp_dir().join(format!("ygg-alerts-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Account(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join("state/security-alerts.json")
        }
        /// The panel starts.
        fn signs_in(&self) -> Feed {
            Feed::new(self.file())
        }
    }

    impl Drop for Account {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn alert(time: &str, severity: &str, summary: &str) -> serde_json::Value {
        serde_json::json!({"time": time, "detector_id": "file-watch", "severity": severity, "summary": summary,
            "event_kind": "file_created", "event_text": "x"})
    }

    /// One about something that stands since `since`, raised again at `time` by a monitor that started again.
    fn standing(time: &str, since: &str, summary: &str) -> serde_json::Value {
        let mut a = alert(time, "critical", summary);
        a["fields"] = serde_json::json!({"since": since});
        a
    }

    /// What a reading of the list (newest first, as the monitor gives it) announces; the list keeps each one.
    fn read(feed: &mut Feed, list: &[serde_json::Value], min: &str) -> Vec<Notif> {
        let told = feed.read(list, min, &Vec::new);
        told.into_iter()
            .map(|t| {
                feed.known.note(t.marks);
                t.note
            })
            .collect()
    }

    /// Each one's title.
    fn told(feed: &mut Feed, list: &[serde_json::Value]) -> Vec<String> {
        read(feed, list, "warning").into_iter().map(|n| n.summary).collect()
    }

    /// YGG-536: a critical alert raised while this account was not signed in is announced at the sign-in, and only then.
    #[test]
    fn a_critical_alert_from_before_the_sign_in_is_announced_once() {
        let me = Account::new("once");
        let old = alert("2026-12-20T08:00:00Z", "critical", "old");
        // the first start ever: what is there stays silent, also when the list was empty then
        assert!(told(&mut me.signs_in(), std::slice::from_ref(&old)).is_empty(), "the first start");
        let warning = alert("2026-12-20T09:30:00Z", "warning", "W");
        let new = alert("2026-12-20T09:00:00Z", "critical", "A");
        let list = [warning, new.clone(), old.clone()];
        let mut feed = me.signs_in();
        let notes = read(&mut feed, &list, "warning");
        assert_eq!(notes.len(), 1, "the critical one, neither the warning nor the one known: {notes:?}");
        assert_eq!((notes[0].summary.as_str(), notes[0].body.as_str()), ("Critical · file-watch · from earlier", "A"));
        assert_eq!((notes[0].urgency, notes[0].link.as_str()), (2, "security:monitor"));
        assert!(told(&mut feed, &list).is_empty(), "read again");
        // the panel or the compositor starts again, then the next sign-ins
        for _ in 0..3 {
            assert!(told(&mut me.signs_in(), &list).is_empty(), "announced twice");
        }
        // one announced while I was signed in is known at the next sign-in too
        let live = alert("2026-12-20T10:00:00Z", "critical", "B");
        let list = [live, new, old];
        assert_eq!(told(&mut feed, &list), ["Critical · file-watch"], "raised while the panel runs");
        assert!(told(&mut me.signs_in(), &list).is_empty());

        let empty = Account::new("empty");
        assert!(told(&mut empty.signs_in(), &[]).is_empty());
        assert_eq!(told(&mut empty.signs_in(), &list[..1]).len(), 1, "nothing was there at the first start: this one is new");
    }

    #[test]
    fn several_critical_alerts_from_before_are_one_notification() {
        let me = Account::new("several");
        told(&mut me.signs_in(), &[]);
        let mut list: Vec<_> = (0..7).map(|i| alert("2026-12-20T08:00:00Z", "critical", &format!("A{i}"))).collect();
        list[3]["fields"] = serde_json::json!({"app": "x"});
        // the same one twice, a warning, and one of the evals
        list.push(list[0].clone());
        list.push(alert("2026-12-20T08:00:00Z", "warning", "W"));
        list.push(alert("2026-12-20T08:00:00Z", "critical", "planted"));
        list[9]["fields"] = serde_json::json!({"practice": "1"});
        let notes = read(&mut me.signs_in(), &list, "critical");
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].summary.as_str(), notes[0].urgency), ("7 critical alerts from earlier", 2));
        assert_eq!((notes[0].body.as_str(), notes[0].link.as_str()), ("Click to see them in Settings.", "security:monitor"));
        assert!(told(&mut me.signs_in(), &list).is_empty(), "announced twice");
    }

    /// Neither the clock nor the monitor's list decides what is new: the time an alert carries may be anything, and the monitor's
    /// list may be emptied, cut or told again.
    #[test]
    fn a_changed_clock_or_a_new_list_announces_nothing_twice() {
        let me = Account::new("clock");
        told(&mut me.signs_in(), &[]);
        let from = "2026-12-20T07:59:59.5Z";
        let (a, b) = (standing("2026-12-20T08:00:00Z", from, "A"), standing("2026-12-20T09:00:00Z", from, "B"));
        assert_eq!(told(&mut me.signs_in(), &[b.clone(), a.clone()]).len(), 1);
        // the monitor starts again and raises them once more, by a clock set back or ahead, one after the sign-in
        for year in ["1970", "2031"] {
            let (a, b) = (standing(&format!("{year}-01-01T00:00:01Z"), from, "A"), standing(&format!("{year}-01-01T00:00:02Z"), from, "B"));
            let mut feed = me.signs_in();
            assert!(told(&mut feed, &[]).is_empty(), "the list is new and empty");
            assert!(told(&mut feed, std::slice::from_ref(&a)).is_empty(), "{year}: raised again after the sign-in");
            assert!(told(&mut me.signs_in(), &[b, a]).is_empty(), "{year}: raised again before it");
        }
        // one raised by a clock set back is new all the same
        let c = alert("1970-01-01T00:00:03Z", "critical", "C");
        assert_eq!(told(&mut me.signs_in(), &[c, b, a]), ["Critical · file-watch · from earlier"]);
    }

    /// Known words never keep a new critical alert silent, live or at the sign-in: a watched file that changed twice, a tool that
    /// was removed and came back. A monitor that does not say since when something stands is told twice rather than never.
    #[test]
    fn the_same_words_later_are_a_new_critical_alert() {
        let me = Account::new("words");
        told(&mut me.signs_in(), &[]);
        let mut first = alert("2026-12-21T08:00:00.1Z", "critical", "watched file changed unexpectedly: /etc/made-up");
        first["fields"] = serde_json::json!({"new_hash": "aa"});
        let mut second = first.clone();
        second["time"] = "2026-12-22T08:00:00.2Z".into();
        second["fields"]["new_hash"] = "bb".into();
        assert_eq!(told(&mut me.signs_in(), std::slice::from_ref(&first)).len(), 1);
        let mut feed = me.signs_in();
        assert!(told(&mut feed, std::slice::from_ref(&first)).is_empty(), "known");
        let mut third = second.clone();
        third["time"] = "2026-12-22T08:00:01Z".into();
        let list = [third, second, first];
        assert_eq!(told(&mut feed, &list), ["Critical · file-watch"; 2], "both live");
        assert!(told(&mut feed, &list).is_empty(), "read again");
        assert!(told(&mut me.signs_in(), &list).is_empty(), "announced twice");
        let mut fourth = list[0].clone();
        fourth["time"] = "2026-12-23T08:00:00Z".into();
        assert_eq!(told(&mut me.signs_in(), &[fourth]).len(), 1, "at the sign-in");

        let tool = |time: &str, since: &str| standing(time, since, "a made-up remote-access tool is installed");
        let (monday, friday) = ("2026-12-14T08:00:00Z", "2026-12-18T08:00:00Z");
        assert_eq!(told(&mut feed, &[tool(monday, monday)]).len(), 1);
        assert!(told(&mut feed, &[tool("2026-12-15T08:00:00Z", monday)]).is_empty(), "the monitor starts again");
        assert!(told(&mut me.signs_in(), &[tool("2026-12-16T08:00:00Z", monday)]).is_empty(), "and before a sign-in");
        assert_eq!(told(&mut feed, &[tool(friday, friday)]).len(), 1, "removed, and installed again");

        // a warning is known by its words, and never by those of a critical one
        let warning = alert("2026-12-22T09:00:00Z", "warning", "watched file changed unexpectedly: /etc/made-up");
        assert_eq!(told(&mut feed, std::slice::from_ref(&warning)), ["Warning · file-watch"]);
        let mut again = warning;
        again["time"] = "2026-12-22T10:00:00Z".into();
        assert!(told(&mut feed, &[again]).is_empty());
    }

    /// What the notification list has not kept is not known: the panel ended first, or the disk is full.
    #[test]
    fn an_alert_the_list_did_not_keep_is_announced_again() {
        let me = Account::new("kept");
        told(&mut me.signs_in(), &[]);
        let list = [alert("2026-12-21T08:00:00Z", "critical", "A")];
        let marks = || std::fs::read_to_string(me.file()).unwrap();
        for _ in 0..2 {
            assert_eq!(me.signs_in().read(&list, "warning", &Vec::new).len(), 1);
            assert_eq!(marks(), "[]", "not before it is kept");
        }
        // the panel's side: it answers once the list is written, and has all of them before that
        let saver = Saver::start(|| {});
        let hands_on = |store: Option<Store>| {
            let (tx, rx) = calloop::channel::channel();
            std::thread::spawn(move || {
                let Ok(NMsg::Alert(first, kept)) = rx.recv() else { panic!("an alert") };
                let Some(mut store) = store else { return };
                let Ok(NMsg::Alert(second, also)) = rx.recv() else { panic!("another") };
                for (n, kept) in [(first, kept), (second, also)] {
                    store.add(*n);
                    store.save(Some(kept));
                }
            });
            let told = |id: u32, mark: &str| Told { note: n(id, "Monitor", mark, 1), marks: vec![mark.into()] };
            hand_on(&tx, vec![told(1, "A"), told(2, "B")])
        };
        let file = me.0.join("notifications.json");
        assert!(hands_on(None).is_empty(), "the panel ended");
        assert!(hands_on(Some(Store::load(me.file().join("notifications.json"), saver.later()))).is_empty(), "it could not be written");
        assert_eq!(hands_on(Some(Store::load(file.clone(), saver.later()))), ["A", "B"]);
        assert_eq!(std::fs::read_to_string(file).unwrap().matches("Monitor").count(), 2);
    }

    #[test]
    fn alerts_from_a_time_without_announcements_stay_silent() {
        let me = Account::new("off");
        told(&mut me.signs_in(), &[]);
        let list = [alert("2026-12-20T08:00:00Z", "critical", "A")];
        // off at the sign-in, then switched on
        let mut feed = me.signs_in();
        feed.off();
        assert!(told(&mut feed, &list).is_empty());
        assert!(told(&mut me.signs_in(), &list).is_empty(), "nor at the next sign-in");
    }

    /// An alert about a file that was judged good, or confirmed as malware since, is settled. One about a file that still waits, or
    /// that came up again after it was confirmed, is not.
    #[test]
    fn a_file_somebody_decided_about_is_not_announced() {
        let me = Account::new("judged");
        told(&mut me.signs_in(), &[]);
        let about = |sha: &str, time: &str| {
            let mut a = alert(time, "critical", &format!("{sha} at {time}"));
            a["fields"] = serde_json::json!({"sha256": sha});
            a
        };
        let judged = || {
            let (addr, _) = monitor(vec![(
                200,
                r#"[{"sha256":"good","status":"released","released":"2026-12-20T09:00:00Z"},{"sha256":"held","status":"held"},
                    {"sha256":"bad","status":"immune","confirmed":"2026-12-20T09:00:00Z"},{"sha256":"odd","status":"immune"},
                    {"sha256":"known","status":"reference","confirmed":"2026-12-20T09:00:00Z"},{"status":"released"}]"#,
            )]);
            judged_files(&addr)
        };
        let announced = |a: serde_json::Value| !me.signs_in().read(&[a], "warning", &judged).is_empty();
        assert!(!announced(about("good", "2026-12-20T08:00:00Z")));
        assert!(!announced(about("bad", "2026-12-20T08:59:59.9Z")), "confirmed since");
        assert!(announced(about("bad", "2026-12-20T09:00:00.1Z")), "it is back");
        assert!(announced(about("bad", "2026-12-20T10:00:00+02:00")), "a time that cannot be compared");
        for waits in ["held", "known", "odd", "never seen"] {
            assert!(announced(about(waits, "2026-12-20T08:00:00Z")), "{waits}");
        }
        // a monitor that keeps no such list, or none that can be reached: nothing counts as settled
        assert!(judged_files(&monitor(vec![(404, "404 page not found\n")]).0).is_empty());
    }

    #[test]
    fn many_alerts_at_once_never_hide_a_critical_one() {
        let me = Account::new("many");
        let mut feed = me.signs_in();
        told(&mut feed, &[]);
        let mut list = vec![alert("2026-12-20T09:00:00Z", "critical", "A")];
        list.extend((0..8).map(|i| alert("2026-12-20T08:00:00Z", "info", &format!("I{i}"))));
        list.extend((0..8).map(|i| alert("2026-12-20T08:00:00Z", "warning", &format!("W{i}"))));
        let notes = read(&mut feed, &list, "warning");
        assert_eq!((notes.len(), notes[0].urgency), (5, 2), "{notes:?}");
        // after thousands the list of the seen starts anew, and still nothing is swallowed or announced twice
        let flood: Vec<_> = (0..2100).map(|i| alert("2026-12-20T09:00:00Z", "info", &format!("F{i}"))).collect();
        told(&mut feed, &flood);
        list.insert(0, alert("2026-12-20T10:00:00Z", "critical", "B"));
        assert_eq!(told(&mut feed, &list[..2]), ["Critical · file-watch"], "B, and not A again");
    }

    /// The ones past the last place are told as one, and none counts as known that no notification told of.
    #[test]
    fn more_critical_alerts_than_places_are_not_known_unseen() {
        let me = Account::new("places");
        told(&mut me.signs_in(), &[]);
        let mut feed = me.signs_in();
        told(&mut feed, &[]);
        let mut list = vec![alert("2026-12-21T09:00:00Z", "warning", "W")];
        list.extend((0..7).rev().map(|i| alert(&format!("2026-12-21T08:00:0{i}Z"), "critical", &format!("C{i}"))));
        let told_of = feed.read(&list, "warning", &Vec::new);
        let bodies: Vec<&str> = told_of.iter().map(|t| t.note.body.as_str()).collect();
        assert_eq!(bodies, ["C0", "C1", "C2", "C3", "Click to see them in Settings."]);
        let last = &told_of[4];
        assert_eq!((last.note.summary.as_str(), last.note.urgency, last.marks.len()), ("3 more critical alerts", 2, 3));
        assert_eq!(last.note.link, "security:monitor");
        // the list kept the first four only
        told_of.into_iter().take(4).for_each(|t| feed.known.note(t.marks));
        assert_eq!(told(&mut me.signs_in(), &list), ["3 critical alerts from earlier"]);
    }

    #[test]
    fn the_file_of_the_known_alerts_is_small_and_holds_no_words() {
        let me = Account::new("file");
        told(&mut me.signs_in(), &[]);
        let list: Vec<_> = (0..1500).map(|i| alert("t", "critical", &format!("a word {i}"))).collect();
        assert_eq!(told(&mut me.signs_in(), &list), ["1500 critical alerts from earlier"]);
        let text = std::fs::read_to_string(me.file()).unwrap();
        assert!(text.len() < 20_000 && !text.contains("word"), "{}", text.len());
        assert!(told(&mut me.signs_in(), &list[..500]).is_empty(), "the newest are the ones kept");
        // what still stands stays known, however many others came after it
        let stands = |i: u32| standing(&format!("2026-12-2{i}T08:00:00Z"), "2026-12-20T08:00:00Z", "stands");
        told(&mut me.signs_in(), &[stands(0)]);
        for i in 1..5 {
            let mut others: Vec<_> = (0..499).map(|j| alert(&format!("{i}"), "critical", &format!("{j}"))).collect();
            others.push(stands(i));
            assert_eq!(told(&mut me.signs_in(), &others), ["499 critical alerts from earlier"]);
        }
    }

    /// Whatever is put in the file's place holds nothing up and hides nothing: what cannot be read as the known alerts is as if
    /// nothing were known, and an entry put in before an alert came does not name it.
    #[test]
    fn something_else_in_the_place_of_the_known_alerts_hides_nothing() {
        let me = Account::new("place");
        told(&mut me.signs_in(), &[]);
        let (file, tmp) = (me.file(), me.file().with_extension("json.tmp"));
        let pipe = |at: &std::path::Path| {
            let _ = std::fs::remove_file(at);
            let at = std::ffi::CString::new(at.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(at.as_ptr(), 0o600) }, 0);
        };
        let a = alert("2026-12-21T08:00:00Z", "critical", "A");
        let known = serde_json::json!([mark(&a)]).to_string();
        // a sign-in with A in the list, in a thread that must not hang
        let sign_in = || {
            let (tx, rx) = std::sync::mpsc::channel();
            let (file, a) = (me.file(), a.clone());
            std::thread::spawn(move || tx.send(told(&mut Feed::new(file), &[a]).len()));
            rx.recv_timeout(Duration::from_secs(10)).expect("the alerts wait for the file")
        };
        std::fs::write(&file, &known).unwrap();
        assert_eq!(sign_in(), 0, "as it should be");
        let elsewhere = me.0.join("elsewhere");
        std::fs::write(&elsewhere, &known).unwrap();
        let put: [(&str, &dyn Fn()); 5] = [
            ("a pipe", &|| pipe(&file)),
            ("a pipe where it is written", &|| {
                pipe(&tmp);
                std::fs::write(&file, "[]").unwrap();
            }),
            ("a link", &|| {
                std::fs::remove_file(&file).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
            }),
            ("damaged", &|| std::fs::write(&file, &known[..9]).unwrap()),
            ("too long", &|| std::fs::write(&file, known.clone() + &" ".repeat(70_000)).unwrap()),
        ];
        for (what, put) in put {
            put();
            assert_eq!(sign_in(), 1, "{what}");
            assert_eq!(sign_in(), 0, "{what}: written anew");
        }
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), known, "nothing is written through a link");

        // the words of a coming alert are known, its moment is not
        let guess = |time: &str| mark(&alert(time, "critical", "coming"));
        std::fs::write(&file, serde_json::json!([guess(""), guess("2026-12-22T08:00:00Z")]).to_string()).unwrap();
        let mut feed = me.signs_in();
        told(&mut feed, &[]);
        assert_eq!(told(&mut feed, &[alert("2026-12-22T08:00:00.123456789Z", "critical", "coming")]).len(), 1);
    }

    #[test]
    fn groups_by_app_newest_group_first() {
        let mut s = Store::default();
        s.add(n(1, "Mail", "a", 100));
        s.add(n(2, "Chat", "b", 200));
        s.add(n(3, "Mail", "c", 300));
        let g = s.groups();
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "Mail"); // its newest (300) beats Chat's (200)
        assert_eq!(g[0].items.iter().map(|x| x.id).collect::<Vec<_>>(), vec![3, 1]);
        assert_eq!(g[1].name, "Chat");
    }

    #[test]
    fn desktop_entry_groups_across_names() {
        let mut s = Store::default();
        let mut a = n(1, "Telegram", "x", 10);
        a.entry = "org.telegram.desktop".into();
        let mut b = n(2, "Telegram Desktop", "y", 20);
        b.entry = "org.telegram.desktop".into();
        s.add(a);
        s.add(b);
        assert_eq!(s.groups().len(), 1);
    }

    #[test]
    fn replace_keeps_one_and_remove_clear_work() {
        let mut s = Store::default();
        s.add(n(1, "A", "old", 1));
        s.add(n(1, "A", "new", 2));
        assert_eq!(s.len(), 1);
        assert_eq!(s.get(1).unwrap().summary, "new");
        s.add(n(2, "B", "x", 3));
        assert_eq!(ids(s.clear_group("a")), [1]);
        assert_eq!(s.remove(2).map(|x| x.id), Some(2));
        assert!(s.is_empty());
        s.add(n(3, "C", "z", 4));
        assert_eq!(ids(s.clear_all()), [3]);
    }

    #[test]
    fn unread_counts_arrivals_until_looked_at() {
        let mut s = Store::default();
        s.add(n(1, "A", "x", 1));
        s.add(n(2, "A", "y", 2));
        assert_eq!(s.unread_count(), 2);
        s.remove(1);
        assert_eq!(s.unread_count(), 1);
        s.mark_read();
        assert_eq!(s.unread_count(), 0);
        s.add(n(3, "B", "z", 3));
        s.add(n(3, "B", "z again", 4)); // an app updating its own notification is still one unread
        assert_eq!(s.unread_count(), 1);
        s.clear_group("b");
        assert_eq!(s.unread_count(), 0);
        s.add(n(4, "C", "w", 5));
        s.clear_all();
        assert_eq!(s.unread_count(), 0);
    }

    #[test]
    fn toast_buttons_skip_default_and_cap_at_three() {
        let mut a = n(1, "A", "x", 1);
        a.actions = vec![
            ("default".into(), "Open".into()),
            ("allow".into(), "Allow".into()),
            ("all".into(), "Allow all".into()),
            ("deny".into(), "Deny".into()),
            ("more".into(), "More".into()),
        ];
        let acts = toast_actions(&a);
        assert_eq!(acts.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["allow", "all", "deny"]);
        assert!(toast_actions(&n(2, "B", "y", 1)).is_empty());
    }

    #[test]
    fn buttons_fit_side_by_side() {
        assert_eq!(button_widths(&[60.0, 80.0, 60.0], 268.0), vec![60.0, 80.0, 60.0]);
        assert_eq!(button_widths(&[60.0, 300.0, 200.0], 260.0), vec![60.0, 100.0, 100.0], "only the widest give way");
        assert_eq!(button_widths(&[300.0, 300.0, 300.0], 270.0), vec![90.0; 3]);
        assert!(button_widths(&[], 268.0).is_empty());
    }

    #[test]
    fn a_notification_offering_inline_reply_takes_a_typed_reply() {
        // the action and the placeholder hint, as a chat app sends them
        let hints: HashMap<String, zbus::zvariant::OwnedValue> = [(
            "x-kde-reply-placeholder-text".to_string(),
            zbus::zvariant::OwnedValue::try_from(zbus::zvariant::Value::from("Reply to <b>the group</b>")).unwrap(),
        )]
        .into();
        let mut a = n(1, "Chat", "New message", 1);
        a.actions = vec![("default".into(), "Open".into()), (INLINE_REPLY.into(), "Reply".into()), ("read".into(), "Mark read".into())];
        a.reply = reply_placeholder(&hints);
        assert!(a.takes_reply());
        assert_eq!(a.reply_hint(), "Reply to the group", "the app's placeholder, as plain text");
        assert_eq!(reply_placeholder(&HashMap::new()), "");
        // the reply is a field, not a button: the other buttons stay
        assert_eq!(toast_actions(&a).iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["read"]);
        let mut b = n(2, "Mail", "x", 1);
        assert!(!b.takes_reply());
        assert_eq!(b.reply_hint(), "Reply");
        b.actions = vec![(INLINE_REPLY.into(), "Reply".into())];
        assert!(b.takes_reply() && toast_actions(&b).is_empty());

        // typing: text is added, Backspace takes the last character, control characters and too much are not
        let mut r = Reply { id: 1, text: String::new(), typing: true };
        assert!(r.type_key(35, "h") && r.type_key(23, "i") && r.type_key(57, " "));
        assert!(!r.type_key(15, "\t"), "a Tab is not text");
        assert!(r.type_key(14, ""));
        assert_eq!(r.text, "hi");
        r.text = "x".repeat(MAX_REPLY);
        assert!(!r.type_key(30, "a"), "at most MAX_REPLY characters");

        // what is sent: the text without the spaces around it, nothing for an empty field
        assert_eq!(reply_text("  see you at 8 \n").as_deref(), Some("see you at 8"));
        assert_eq!(reply_text(" \n "), None);
        // the signal: NotificationReplied(u id, s text)
        let (member, body) = replied_signal(7, "on my way");
        assert_eq!(member, "NotificationReplied");
        assert_eq!(body, (7, "on my way".to_string()));
        let msg = zbus::message::Message::signal("/org/freedesktop/Notifications", "org.freedesktop.Notifications", member)
            .unwrap()
            .build(&body)
            .unwrap();
        assert_eq!(msg.body().signature().to_string_no_parens(), "us", "two arguments: the id and the text");
        assert_eq!(msg.body().deserialize::<(u32, String)>().unwrap(), body);
    }

    #[test]
    fn keeps_at_most_max() {
        let mut s = Store::default();
        for i in 0..(MAX_KEPT as u32 + 10) {
            s.add(n(i + 1, "A", "x", i as u64));
        }
        assert_eq!(s.len(), MAX_KEPT);
        assert!(s.get(1).is_none()); // the oldest went
        assert!(s.get(MAX_KEPT as u32 + 10).is_some());
        // and their unread marks with them: the badge counts what is kept (YGG-88: every mark stayed until the list was opened)
        assert_eq!(s.unread_count(), MAX_KEPT);
    }

    /// The full list drops its oldest, but no question that waits; full of those, it keeps no other one, and one ordinary
    /// notification besides.
    #[test]
    fn a_full_list_keeps_the_questions_that_wait() {
        let keeps = |s: &mut Store, n: Notif| {
            let id = n.id;
            s.add(n);
            s.get(id).is_some()
        };
        let mut s = Store::default();
        let max = MAX_KEPT as u32;
        s.add(question(1, "Firewall", 1, ":1.5"));
        (2..=max + 1).for_each(|id| assert!(keeps(&mut s, n(id, "Mail", "x", id as u64))));
        assert_eq!((s.len(), s.get(1).is_some(), s.get(2).is_some(), s.get(3).is_some()), (MAX_KEPT, true, false, true));
        s.sender_gone(":1.5");
        s.add(n(max + 2, "Mail", "x", 1));
        assert!(s.get(1).is_none() && s.get(3).is_some(), "nobody waits for it any more: the oldest like any other");

        let mut s = Store::default();
        (1..=max).for_each(|id| assert!(keeps(&mut s, question(id, "Firewall", 1, ":1.5"))));
        assert!(!keeps(&mut s, question(max + 1, "Firewall", 2, ":1.5")), "no room for it");
        assert!(keeps(&mut s, question(max, "Firewall", 2, ":1.5")), "one of them, changed by its app");
        assert_eq!((s.len(), s.get(max + 1)), (MAX_KEPT, None));
        assert!(keeps(&mut s, n(max + 2, "Mail", "x", 3)) && keeps(&mut s, n(max + 3, "Mail", "x", 3)));
        assert_eq!((s.len(), s.questions().len(), s.get(max + 2)), (MAX_KEPT + 1, MAX_KEPT, None));
    }

    #[test]
    fn an_opened_out_group_is_forgotten_once_its_last_notification_goes() {
        let mut s = Store::default();
        s.add(n(1, "Mail", "a", 1));
        s.add(n(2, "Chat", "b", 2));
        s.toggle_group("mail");
        s.toggle_group("chat");
        s.remove(1);
        assert!(!s.expanded.contains("mail") && s.expanded.contains("chat"));
        for i in 0..MAX_KEPT as u32 {
            s.add(n(10 + i, "Other", "c", 10 + i as u64));
        }
        assert!(s.expanded.is_empty(), "the chat went as the oldest: {:?}", s.expanded);
    }

    #[test]
    fn saved_and_loaded_back() {
        let dir = std::env::temp_dir().join(format!("lab-notify-{}", std::process::id()));
        let path = dir.join("n.json");
        let saver = Saver::start(|| {});
        let mut s = Store::load(path.clone(), saver.later());
        let mut a = n(7, "Mail", "hello", 55);
        a.actions = vec![("default".into(), "Open".into()), (INLINE_REPLY.into(), "Reply".into())];
        a.reply = "Write back".into();
        a.urgency = 2;
        s.add(a.clone());
        saver.flush();
        let back = Store::load(path, saver.later());
        assert_eq!(back.get(7), Some(&a));
        assert_eq!(back.ids().collect::<Vec<_>>(), [7]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Each change wrote the whole list, 424 KB of 200 long ones (YGG-608).
    #[test]
    fn many_changes_are_one_write_and_none_is_lost_at_the_end() {
        let dir = std::env::temp_dir().join(format!("ygg-notify-writes-{}", std::process::id()));
        let path = dir.join("n.json");
        let (tx, writes) = std::sync::mpsc::channel();
        let saver = Saver::start(move || _ = tx.send(()));
        // (held up, so that a slow computer makes no second write of it)
        let (go, wait) = std::sync::mpsc::channel::<()>();
        saver.save("the first was", move || wait.recv().map_err(|e| e.to_string()));
        let mut s = Store::load(path.clone(), saver.later());
        (1..=30).for_each(|id| s.add(n(id, if id % 2 == 0 { "Mail" } else { "Chat" }, "hello", u64::from(id))));
        s.add(n(30, "Mail", "changed", 31));
        s.remove(2);
        s.clear_group("chat");
        assert!(!path.exists(), "the panel's own thread writes nothing");
        go.send(()).unwrap();
        // the panel's end
        drop(saver);
        let writes = writes.try_iter().count();
        assert!((2..=3).contains(&writes), "the one that held up, the list, and the end's own, if it told already: {writes}");
        let text = std::fs::read_to_string(&path).unwrap();
        let all: Vec<Notif> = serde_json::from_str::<Vec<serde_json::Value>>(&text).unwrap().iter().filter_map(Notif::from_json).collect();
        assert_eq!(all.iter().map(|n| n.id).collect::<Vec<_>>(), (4..=30).step_by(2).collect::<Vec<_>>());
        assert_eq!(all.last().unwrap().body, s.get(30).unwrap().body);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A write that waits knows nothing of who waits for an answer: a question whose program went is over at once, or nobody could close
    /// it until then (`Numbers::anothers`).
    #[test]
    fn a_write_that_waits_keeps_no_question_open() {
        let dir = std::env::temp_dir().join(format!("ygg-notify-over-{}", std::process::id()));
        let saver = Saver::start(|| {});
        let mut s = Store::load(dir.join("n.json"), saver.later());
        let q = question(1, "Firewall", 10, ":1.5");
        let waits = Arc::downgrade(&q.asks.as_ref().unwrap().waits);
        s.add(q);
        assert_eq!(waits.strong_count(), 1, "the list's own");
        s.sender_gone(":1.5");
        assert_eq!(waits.strong_count(), 0);
        drop(saver);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn markup_is_stripped() {
        assert_eq!(clean("<b>Hi</b> there &amp; <a href=\"x\">you</a>"), "Hi there & you");
        assert_eq!(clean("a\u{7}b"), "ab");
    }

    /// YGG-550: a long warning is kept whole, for what to do about it comes at its end; there is a limit all the same.
    #[test]
    fn a_long_text_is_kept_whole() {
        assert_eq!(clean(&"\u{e9}".repeat(1000)), "\u{e9}".repeat(1000));
        assert_eq!(clean(&"\u{e9}".repeat(5000)), "\u{e9}".repeat(1000) + "…");
    }

    #[test]
    fn a_notification_says_how_old_it_is_in_words() {
        assert_eq!(ago(100, 130), "just now");
        assert_eq!(ago(0, 300), "5 min ago");
        assert_eq!(ago(0, 7200), "2 hours ago");
    }

    /// A row's title ends before its time, also before the widest ("23 hours ago", a day with its year).
    #[test]
    fn every_time_has_room_beside_a_title() {
        let Some(fonts) = Fonts::load() else { return };
        let (now, room) = (1_800_000_000, time_room(&fonts));
        let ages = (1..60).map(|m| m * 60).chain((1..24).map(|h| h * 3600)).chain((1..500).map(|d| d * 86_400));
        for t in ages.map(|age| ago(now - age, now)) {
            let w = paint::text_width(&fonts.regular, 10.5, &t);
            assert!(w + 4.0 <= room, "{t}: {w} of {room}");
        }
    }

    #[test]
    fn security_alert_to_notification() {
        let v = serde_json::json!({"time": "t", "detector_id": "connection-watch", "severity": "critical", "summary": "app \"x\" ...",
            "event": {"Fields": {"app": "x"}}});
        let note = from_alert(&v, "warning", 9).unwrap();
        assert_eq!(note.app, security_app());
        assert_eq!(note.urgency, 2);
        assert_eq!(note.link, "apps:x");
        assert!(note.summary.starts_with("Critical"));
        let info = serde_json::json!({"detector_id": "connection-watch", "severity": "info", "summary": "s"});
        assert!(from_alert(&info, "warning", 1).is_none());
        let explained = serde_json::json!({"severity":"warning","detector_id":"inbound","summary":"blocked","explain":{"what":"w","serious":"s","done":"d","do":"Nothing to do"}});
        assert_eq!(
            from_alert(&explained, "warning", 2).unwrap().body,
            "blocked\nWhat to do: Nothing to do",
            "the monitor's next step comes under the summary"
        );
        assert_eq!(from_alert(&info, "info", 1).unwrap().link, "security:monitor", "other alerts open the monitor's page");
        // the monitor's alerts carry their fields at the top
        let top = serde_json::json!({"detector_id": "connection-watch", "severity": "warning", "summary": "s", "fields": {"app": "y"}});
        assert_eq!(from_alert(&top, "warning", 3).unwrap().link, "apps:y");
        let device = serde_json::json!({"detector_id": "lan-watch", "severity": "warning", "summary": "a new device joined", "event_kind": "new_lan_device"});
        assert_eq!(from_alert(&device, "warning", 5).unwrap().link, "network:devices", "a new device opens the device list");
        // Sarina's evals: caught and kept by the monitor, not popped up
        let practice =
            serde_json::json!({"detector_id": "injection-phrase", "severity": "critical", "summary": "s", "fields": {"practice": "1"}});
        assert!(from_alert(&practice, "warning", 4).is_none());
    }
}

/// A long text for the tests, as the system warns.
#[cfg(test)]
pub const WARNING: &str = "The kernel linux-cachyos does not have all of the files to start with. An update was cut short in the middle \
of lib32-mesa and zlib. Please do not restart, switch off or hibernate before that is repaired. In a terminal: \
run0 labyrinth-package-hold repair";

/// The caret of notification `id` among a list's parts: in its row, with room for a finger, below the time, and clear of the x that is
/// there while the row is pointed at and of a question's buttons.
#[cfg(test)]
pub fn clear_caret(hits: &[(Rect, NAct)], id: u32) -> Rect {
    let own = |a: &NAct| matches!(a, NAct::Open(i) | NAct::Row(i) | NAct::Button(i, _) | NAct::Dismiss(i) | NAct::Whole(i) if *i == id);
    let at = |want: fn(&NAct) -> bool| hits.iter().filter(|h| own(&h.1) && want(&h.1)).map(|h| h.0).collect::<Vec<_>>();
    let (row, caret) = (at(|a| matches!(a, NAct::Open(_) | NAct::Row(_)))[0], at(|a| matches!(a, NAct::Whole(_)))[0]);
    assert!(caret.2 >= 24.0 && caret.3 >= 24.0, "{caret:?}");
    assert!(caret.0 >= row.0 && caret.0 + caret.2 <= row.0 + row.2 && caret.1 + caret.3 <= row.1 + row.3, "{caret:?} in {row:?}");
    assert!(caret.1 >= row.1 + 18.0, "{caret:?} under the time of {row:?}");
    let crossed = hits.iter().filter(|h| matches!(h.1, NAct::ClearGroup(_))).map(|h| h.0);
    for r in at(|a| matches!(a, NAct::Button(..) | NAct::Dismiss(_))).into_iter().chain(crossed) {
        let apart = r.0 + r.2 <= caret.0 || caret.0 + caret.2 <= r.0 || r.1 + r.3 <= caret.1 || caret.1 + caret.3 <= r.1;
        assert!(apart, "{caret:?} and {r:?}");
    }
    caret
}

#[cfg(test)]
mod render {
    use super::tests::n;
    use super::*;
    use crate::drawn::Moment;

    /// Notifications of `app`'s, each with this title and text, the first the oldest; a question where `asks`.
    fn notes(all: &[(u32, &str, &str, &str, bool)]) -> Store {
        let mut s = Store::default();
        for (i, (id, app, title, text, asks)) in all.iter().enumerate() {
            s.add(Notif {
                id: *id,
                app: (*app).into(),
                entry: String::new(),
                icon: String::new(),
                summary: (*title).into(),
                body: (*text).into(),
                urgency: 1,
                time: 100 + i as u64,
                actions: ["Allow", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec(),
                link: String::new(),
                image: String::new(),
                sound: String::new(),
                asks: asks.then(|| ":1.5".into()),
                from: None,
                reply: String::new(),
            });
        }
        s
    }

    /// The pop-ups of these, the first the oldest, on a surface this high.
    fn pop_ups(all: &[Notif], room: f32, fonts: &Fonts) -> (Store, Toasts) {
        let (mut s, mut t) = (Store::default(), Toasts::default());
        for n in all {
            s.add(n.clone());
            t.add(n.id);
        }
        t.fill(&s, None, room, |n| toast_heights(n, fonts));
        (s, t)
    }

    /// How many lines of lettering are in this place, drawn twice as large.
    fn lines_in(pix: &Pixmap, (x, y, w, h): Rect) -> usize {
        let at = |x: f32, y: u32| pix.pixel((x * 2.0) as u32, y).unwrap();
        let ground = at(x, (y * 2.0) as u32);
        let ink = |py: u32| (0..w as u32 * 2).any(|i| pix.pixel((x * 2.0) as u32 + i, py).unwrap() != ground);
        let rows: Vec<bool> = ((y * 2.0) as u32..((y + h) * 2.0) as u32).map(ink).collect();
        rows.windows(2).filter(|r| r[0] && !r[1]).count()
    }

    const LONG_TITLE: &str = "This computer may not start again once it has been switched off or restarted";

    /// A pop-up with buttons and a reply field, or without.
    fn full(id: u32, title: &str, text: &str, buttons: bool, reply: bool) -> Notif {
        let mut n = notes(&[(id, "Updates", title, text, false)]).get(id).unwrap().clone();
        n.actions.truncate(if buttons { 2 } else { 0 });
        n.actions.extend(reply.then(|| (INLINE_REPLY.to_string(), "Reply".to_string())));
        n
    }

    /// YGG-550: a pop-up has its title in one line, or in two when it needs them, and up to three lines of its text, and is as high as
    /// they are; its buttons and its reply field are along its lower edge.
    #[test]
    fn a_pop_up_is_as_high_as_its_lines() {
        use crate::shell::Action;
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for (title, text, lines, words) in [
            ("Alice", "Lunch?", 2, 78.0),
            ("Alice", "", 1, 78.0),
            ("Alice", "Lunch?\nAt twelve?", 3, 94.0),
            ("Alice", WARNING, 4, 110.0),
            (LONG_TITLE, "Lunch?", 3, 94.0),
            (LONG_TITLE, WARNING, 5, 126.0),
            (LONG_TITLE, "", 2, 78.0),
            ("", "Lunch?", 1, 78.0),
            ("", WARNING, 3, 90.0),
            ("", "", 0, 78.0),
        ] {
            for (buttons, reply) in [(false, false), (true, false), (false, true), (true, true)] {
                let h = surface_h() as f32;
                let (s, t) = pop_ups(&[full(1, title, text, buttons, reply)], h, &fonts);
                let mut pix = Pixmap::new(2 * TOAST_W, 2 * surface_h()).unwrap();
                let hits = paint_toasts(&mut pix, 2.0, &s, &t, None, None, now_secs(), &fonts, &mut icons);
                let at = |a: Action| hits.iter().find(|h| h.action == a).map(|h| h.rect.1 / 2.0 + h.rect.3 / 2.0);
                let rows = f32::from(u8::from(buttons) + u8::from(reply)) * TOAST_ACTIONS_H;
                let card = hits.last().unwrap().rect;
                assert_eq!((card.1 / 2.0, card.3 / 2.0), (h - words - rows, words + rows), "{title:?} {text:?} {buttons} {reply}");
                assert_eq!(at(Action::ToastReply(1)), reply.then_some(h - 16.0));
                assert_eq!(at(Action::ToastButton(1, 0)), buttons.then_some(h - if reply { 52.0 } else { 16.0 }));
                let place = (TOAST_LEFT, card.1 / 2.0 + 28.0, TOAST_RIGHT - TOAST_LEFT, words - 32.0);
                assert_eq!(lines_in(&pix, place), lines, "{title:?} {text:?}");
            }
        }
    }

    /// YGG-550: while a pop-up is on screen its text may get shorter, and its buttons go, but it does not get lower, so that those above
    /// it stay where they are. One that comes again is as high as it needs to be then.
    #[test]
    fn a_pop_up_gets_no_lower_while_it_is_up() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut asked = full(1, "Connect?", "port 443", true, false);
        asked.asks = Some(":1.5".into());
        let (mut s, mut t) = pop_ups(&[asked, full(2, "Files", "1 of 90", true, false)], 600.0, &fonts);
        // the tops of the two, once what is on screen changed to this
        let mut tops = |s: &Store, t: &mut Toasts| {
            t.fill(s, None, 600.0, |n| toast_heights(n, &fonts));
            let mut pix = Pixmap::new(TOAST_W, 600).unwrap();
            let hits = paint_toasts(&mut pix, 1.0, s, t, None, None, now_secs(), &fonts, &mut icons);
            let cards = hits.iter().filter(|h| matches!(h.action, crate::shell::Action::ToastOpen(_) | crate::shell::Action::ToastCard(_)));
            cards.map(|h| h.rect.1).collect::<Vec<_>>()
        };
        assert_eq!(tops(&s, &mut t), [600.0 - 114.0, 600.0 - 114.0 - 8.0 - 114.0]);
        for (title, text, buttons) in
            [("Files", WARNING, true), ("Files", "3 of 90", true), (LONG_TITLE, "4 of 90", true), ("Files", "", false)]
        {
            s.add(full(2, title, text, buttons, false));
            t.add(2);
            assert_eq!(tops(&s, &mut t), [600.0 - 146.0, 600.0 - 146.0 - 8.0 - 114.0], "{title:?} {text:?}");
        }
        // the question's own words change without a new pop-up (a counter)
        for text in [WARNING, "port 80"] {
            s.add(Notif { body: text.into(), ..s.get(1).unwrap().clone() });
            assert_eq!(tops(&s, &mut t)[1], 600.0 - 146.0 - 8.0 - 146.0);
        }
        t.remove(2);
        t.time_up(1, &s);
        assert!(tops(&s, &mut t).is_empty());
        t.may_stay();
        assert_eq!(tops(&s, &mut t), [600.0 - 114.0]);
    }

    /// YGG-550: where three pop-ups with all their lines do not fit, their texts have fewer; title, buttons and reply field stay, and a
    /// pop-up is there whole or not at all.
    #[test]
    fn pop_ups_have_fewer_lines_where_there_is_less_room() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let all: Vec<Notif> = (1..=3).map(|id| full(id, LONG_TITLE, WARNING, true, true)).collect();
        let three = |card: f32| 3.0 * card + 2.0 * TOAST_GAP;
        for (room, cards, high) in [
            (surface_h() as f32, 3, 198.0),
            (three(198.0), 3, 198.0),
            (three(198.0) - 1.0, 3, 182.0),
            (three(182.0) - 1.0, 3, 166.0),
            (three(166.0), 3, 166.0),
            (three(166.0) - 1.0, 2, 198.0),
            (2.0 * 166.0 + TOAST_GAP, 2, 166.0),
            (300.0, 1, 198.0),
            (170.0, 1, 166.0),
            (165.0, 1, 136.0),
            (136.0, 1, 136.0),
        ] {
            let (s, t) = pop_ups(&all, room, &fonts);
            let mut pix = Pixmap::new(2 * TOAST_W, 2 * room as u32).unwrap();
            let hits = paint_toasts(&mut pix, 2.0, &s, &t, None, None, now_secs(), &fonts, &mut icons);
            // of each the x, two buttons, the reply field and Send, and the card
            assert_eq!(hits.len(), 6 * cards, "in {room}");
            for card in hits.chunks(6).map(|c| c[5].rect) {
                assert!(card.1 >= 0.0 && card.3 == 2.0 * high, "{card:?} in {room}");
                let words = (TOAST_LEFT, card.1 / 2.0 + 28.0, TOAST_RIGHT - TOAST_LEFT, high - 2.0 * TOAST_ACTIONS_H - 32.0);
                // (the lowest has one line of its title, and no text)
                let lines = if high < 166.0 { 1 } else { 2 + ((high - 150.0) / LINE_H) as usize };
                assert_eq!(lines_in(&pix, words), lines, "in {room}");
            }
        }
    }

    /// YGG-550: the caret of a long text is in the same place while its row is closed and while it is open, in every kind of row, with
    /// room for a finger and clear of all else that can be pressed; an opened row has its whole text, and its buttons under it.
    #[test]
    fn a_caret_has_a_place_of_its_own() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let long_label = "Allow it from now on, whatever it is that asks for it here";
        let mut s = notes(&[
            (1, "Mail", "Short", "text", false),
            (2, "Updates", "This computer may not start again", WARNING, false),
            (3, "Firewall", "Connect?", WARNING, true),
            (4, "Mail", "Again", WARNING, false),
            (5, "Mail", "Erase it?", WARNING, true),
        ]);
        s.items.iter_mut().for_each(|n| Arc::make_mut(n).actions[1].1 = long_label.into());
        s.toggle_group("mail");
        for width in [400.0, 372.0] {
            let mut draw = |s: &mut Store, pointer: (f32, f32)| {
                let mut pix = Pixmap::new(400, 1400).unwrap();
                s.settle((width, 1400.0), &fonts);
                paint_list(&mut pix, 1.0, (0.0, 0.0, width, 1400.0), s, &on_black(), pointer, 200, &fonts, &mut icons)
            };
            let row =
                |hits: &[(Rect, NAct)], id: u32| hits.iter().find(|h| matches!(h.1, NAct::Open(i) | NAct::Row(i) if i == id)).unwrap().0;
            let hits = draw(&mut s, (0.0, 0.0));
            assert!(!hits.iter().any(|h| matches!(h.1, NAct::Whole(1))), "a short text has none");
            for id in 2..=5 {
                let closed = row(&draw(&mut s, (0.0, 0.0)), id);
                let on = (closed.0 + 60.0, closed.1 + 10.0);
                let caret = clear_caret(&draw(&mut s, on), id);
                s.toggle_whole(id);
                let hits = draw(&mut s, on);
                assert_eq!((clear_caret(&hits, id), row(&hits, id).1), (caret, closed.1), "{id} opens where it is");
                assert!(row(&hits, id).3 >= closed.3 + 2.0 * LINE_H, "{id} is as high as its text");
                let buttons: Vec<Rect> = hits.iter().filter(|h| matches!(h.1, NAct::Button(i, _) if i == id)).map(|h| h.0).collect();
                let end = row(&hits, id).1 + row(&hits, id).3;
                assert_eq!(buttons.len(), if [3, 5].contains(&id) { 2 } else { 0 });
                assert!(buttons.iter().all(|b| b.1 + b.3 < end && b.1 > end - 40.0), "{id}: at its foot {buttons:?}");
                s.toggle_whole(id);
            }
        }
    }

    /// YGG-550: an opened row that reaches past the list's end, or that the list is scrolled into, is drawn as far as the list goes, and
    /// what is cut off of it takes no press.
    #[test]
    fn an_opened_row_is_cut_off_where_the_list_ends() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let long = WARNING.repeat(4);
        let mut s = notes(&[(1, "Firewall", "Connect?", &long, true), (2, "Mail", "Short", "text", false)]);
        s.toggle_whole(1);
        // a list of this height that begins 30 down the picture, with its foot under it: whether the caret, a button and the row are there
        let mut draw = |s: &mut Store, h: f32| {
            let (top, end) = (30.0, 30.0 + h);
            let mut pix = Pixmap::new(400, 300).unwrap();
            s.settle((400.0, h + FOOT_H), &fonts);
            let hits = paint_list(&mut pix, 1.0, (0.0, top, 400.0, h + FOOT_H), s, &on_black(), (0.0, 0.0), 200, &fonts, &mut icons);
            let drawn = |y: f32| (0..400).any(|x| pix.pixel(x, y as u32).unwrap().alpha() > 0);
            assert!(!drawn(top - 1.0) && !drawn(top - 20.0) && !drawn(end + 1.0), "nothing outside the list");
            assert!(drawn(end - 6.0), "down to its end");
            for (r, act) in hits.iter().filter(|h| !matches!(h.1, NAct::ToggleDnd | NAct::Focus | NAct::ClearAll)) {
                assert!(r.1 >= top && r.1 + r.3 <= end + 0.5, "{act:?} {r:?}");
            }
            let has = |a: NAct| hits.iter().any(|h| h.1 == a);
            (has(NAct::Whole(1)), has(NAct::Button(1, 0)), has(NAct::Row(1)))
        };
        assert_eq!(draw(&mut s, HEAD_H + 40.0), (false, false, true), "under the first row: its caret is cut off");
        assert_eq!(draw(&mut s, 150.0), (true, false, true));
        s.wheel(1);
        assert_eq!(draw(&mut s, 150.0), (true, false, true), "at its top");
        s.wheel(1);
        assert_eq!(draw(&mut s, 150.0), (false, false, true), "in the middle: only text");
        s.wheel(99);
        assert_eq!((draw(&mut s, 150.0), s.scroll.row), ((false, true, true), 1), "at its end the buttons");
    }

    /// YGG-550: a question that moves because a row above it opens has to be there for its half second again before a press answers it.
    #[test]
    fn a_question_that_an_opened_row_moves_is_new_there() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut s = notes(&[(1, "Firewall", "Connect?", "port 443", true), (2, "Updates", "Mind this", WARNING, false)]);
        let mut seen = Seen::default();
        let mut draw = |s: &mut Store, seen: &mut Seen, at: Instant| {
            let mut pix = Pixmap::new(400, 350).unwrap();
            s.settle((400.0, 350.0), &fonts);
            let hits = paint_list(&mut pix, 1.0, (0.0, 0.0, 400.0, 350.0), s, &on_black(), (0.0, 0.0), 200, &fonts, &mut icons);
            seen.drawn(s, &hits, at);
        };
        let t = Instant::now();
        let ms = |ms: u64| t + Duration::from_millis(ms);
        let takes = |seen: &Seen, s: &Store, at: Instant| seen.takes(s, &NAct::Button(1, 0), at, || None);
        draw(&mut s, &mut seen, t);
        assert!(takes(&seen, &s, ms(600)) && seen.takes(&s, &NAct::Whole(2), t, || None), "a caret takes every press");
        s.toggle_whole(2);
        draw(&mut s, &mut seen, ms(700));
        assert!(!takes(&seen, &s, ms(1100)) && takes(&seen, &s, ms(1300)));
        s.toggle_whole(2);
        draw(&mut s, &mut seen, ms(1400));
        assert!(!takes(&seen, &s, ms(1800)) && takes(&seen, &s, ms(1950)), "and as it closes");
    }

    /// YGG-550: an open row whose text goes on changing gets higher and never lower until it is closed, and its caret stays. So a question
    /// under it, and its own buttons, stay where they are, and a press on them counts.
    #[test]
    fn an_open_row_gets_no_lower_until_it_is_closed() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let copying = |s: &mut Store, times: usize| {
            let text = if times == 0 { "Done.".into() } else { WARNING.repeat(times) };
            s.add(Notif { body: text, ..s.get(2).unwrap().clone() })
        };
        let first = [(1, "Firewall", "Connect?", "port 443", true), (2, "Files", "Copying", WARNING, true)];
        let mut s = notes(&first);
        let mut seen = Seen::default();
        let mut draw = |s: &mut Store, seen: &mut Seen, at: Instant| {
            let mut pix = Pixmap::new(400, 900).unwrap();
            s.settle((400.0, 900.0), &fonts);
            let hits = paint_list(&mut pix, 1.0, (0.0, 0.0, 400.0, 900.0), s, &on_black(), (0.0, 0.0), 200, &fonts, &mut icons);
            seen.drawn(s, &hits, at);
            hits.into_iter().find(|h| h.1 == NAct::Row(2)).expect("its row").0 .3
        };
        let t = Instant::now();
        let ms = |ms: u64| t + Duration::from_millis(ms);
        let closed = draw(&mut s, &mut seen, t);
        s.toggle_whole(2);
        let once = draw(&mut s, &mut seen, ms(100));
        copying(&mut s, 2);
        let high = draw(&mut s, &mut seen, ms(200));
        assert!(closed < once && once < high, "as high as its text: {closed} {once} {high}");
        for (i, times) in [1, 0, 2, 1, 0, 1, 2, 0].into_iter().enumerate() {
            copying(&mut s, times);
            assert_eq!(draw(&mut s, &mut seen, ms(300 + 100 * i as u64)), high, "no lower with {times} times its text");
            assert_eq!(s.is_whole(2), Some(true), "its caret is there");
        }
        for id in [1, 2] {
            assert!(seen.takes(&s, &NAct::Button(id, 0), ms(1000), || None), "{id}: nothing moved for a while");
        }
        // closed, and opened again: as high as what it says now
        s.toggle_whole(2);
        assert_eq!((draw(&mut s, &mut seen, ms(1100)), s.is_whole(2)), (closed, None), "a short text has no caret");
        copying(&mut s, 1);
        s.toggle_whole(2);
        assert_eq!(draw(&mut s, &mut seen, ms(1200)), once);
    }

    /// YGG-550: somebody reads a long text in an opened row, and others come and go: what they read stays where it is, also when its
    /// app sends one more and the two are folded into a group. At the top of the list what is new comes into view.
    #[test]
    fn what_is_read_stays_in_view_while_others_come_and_go() {
        let Some(fonts) = Fonts::load() else { return };
        let long = WARNING.repeat(6);
        // the row the list starts at, and how far into it; `read` is the one that is opened out
        let start = |s: &mut Store| {
            s.settle((400.0, 300.0), &fonts);
            (s.view.rows[s.scroll.row].id, s.scroll.into)
        };
        // how far down the list the row of this notification begins
        let top = |s: &Store, id: u32| {
            let row = s.view.rows.iter().position(|r| r.id == Some(id)).expect("its row");
            let y: f32 = s.view.rows[s.scroll.row..row].iter().map(|r| r.height).sum();
            assert!(row >= s.scroll.row && y - s.scroll.into < s.view.room, "{id} is in view");
            y - s.scroll.into
        };
        let reading = |steps: i32| {
            let mut s = notes(&[(1, "Mail", "To read", &long, false)]);
            for id in 10..16 {
                s.add(n(id, &format!("App {id}"), "x", if id < 14 { 0 } else { 200 } + id as u64));
            }
            s.toggle_whole(1);
            s.settle((400.0, 300.0), &fonts);
            s.wheel(steps);
            s.settle((400.0, 300.0), &fonts);
            s
        };
        // (two rows are over it: 15 and 14; the third step is its top, and two more go into it)
        let mut s = reading(5);
        let at = start(&mut s);
        assert!(at.0 == Some(1) && at.1 > LINE_H, "in the middle of it: {at:?}");
        s.add(n(20, "Another", "new", 900));
        assert_eq!(start(&mut s), at, "another program's comes");
        s.add(n(21, "Mail", "new", 901));
        assert_eq!(start(&mut s), at, "one more of its own app comes, and folds the two");
        assert_eq!(s.rows_shown(), [None, Some(1), Some(20), Some(15), Some(14), Some(13), Some(12), Some(11), Some(10)]);
        s.remove(20);
        s.remove(15);
        assert_eq!(start(&mut s), at, "others go");
        s.clear_group("app 14");
        assert_eq!(start(&mut s), at);

        // it is further down the list, under one of an app that sends more
        let mut s = reading(1);
        assert_eq!((start(&mut s).0, top(&s, 1)), (Some(14), HEAD_H));
        s.add(n(22, "App 14", "new", 902));
        start(&mut s);
        assert_eq!(top(&s, 1), HEAD_H, "the one over it has moved to the top of the list, and 15 is there now");
        s.add(Notif { body: long.clone(), ..n(13, "App 13", "x", 210) });
        s.toggle_whole(13);
        start(&mut s);
        assert_eq!((top(&s, 1), s.scroll.row), (HEAD_H, 2), "under the end of one that is higher than the list");
        s.remove(13);
        s.remove(15);
        start(&mut s);
        assert_eq!((top(&s, 1), s.scroll.row), (HEAD_H, 0));

        // it goes itself: the list goes on with what came after it
        let mut s = reading(5);
        start(&mut s);
        s.remove(1);
        assert_eq!(start(&mut s), (Some(13), 0.0));

        // at the top of the list
        let mut s = reading(0);
        assert_eq!(start(&mut s), (Some(15), 0.0));
        s.add(n(23, "Another", "new", 903));
        assert_eq!(start(&mut s), (Some(23), 0.0));
    }

    /// YGG-550: a row that is open is shown in a folded group too, until it is closed or the group is folded by hand.
    #[test]
    fn folding_a_group_closes_its_rows() {
        let mut s = notes(&[(1, "Mail", "One", WARNING, false), (2, "Mail", "Two", WARNING, true), (3, "Mail", "Three", "x", false)]);
        let ids = |s: &Store| rows(&s.groups(), s).iter().filter_map(|r| if let Row::Item(n) = r { Some(n.id) } else { None }).collect();
        let shown = |s: &Store| -> Vec<u32> { ids(s) };
        assert_eq!(shown(&s), [2], "a question");
        s.toggle_whole(1);
        assert_eq!(shown(&s), [2, 1]);
        s.toggle_group("mail");
        assert_eq!((shown(&s), s.opened_out(1)), (vec![3, 2, 1], true), "opening the group changes nothing about it");
        s.toggle_whole(2);
        s.toggle_group("mail");
        assert_eq!((shown(&s), s.opened_out(1), s.opened_out(2)), (vec![2], false, false));
        s.toggle_whole(1);
        s.toggle_whole(1);
        assert_eq!(shown(&s), [2]);
    }

    /// YGG-550: a question that asks something else while the keyboard is at the end of its long text is shown from its top again, so
    /// that Enter answers no question whose title nobody saw. Other words under the same title move nothing.
    #[test]
    fn a_question_with_a_new_title_is_shown_from_its_top() {
        let Some(fonts) = Fonts::load() else { return };
        let mut s = notes(&[(1, "Firewall", "Connect?", &WARNING.repeat(6), true)]);
        let ask = |s: &mut Store, title: &str, times: usize| {
            s.add(Notif { summary: title.into(), body: WARNING.repeat(times), ..s.get(1).unwrap().clone() });
            s.settle((400.0, 300.0), &fonts);
            s.scroll.into
        };
        s.toggle_whole(1);
        s.settle((400.0, 300.0), &fonts);
        s.go(1, On::Button(0));
        let end = ask(&mut s, "Connect?", 6);
        assert!(end > 100.0, "its buttons are in view: {end}");
        assert_eq!(ask(&mut s, "Connect?", 5), end);
        assert_eq!(ask(&mut s, "Erase everything?", 6), 0.0);
        assert_eq!(s.focus, Some((1, On::Button(0))), "(Enter brings the button into view first)");
    }

    /// YGG-550: no line of a text reaches under the caret, or that of a title under the time, however wide the list is just then.
    #[test]
    fn no_line_reaches_under_the_caret() {
        let Some(fonts) = Fonts::load() else { return };
        // (words of all lengths, so that some line would nearly fill its room)
        let words: String = (1..120).map(|i| "nnnnnnnnnnnn"[..1 + i * 7 % 12].to_string() + " ").collect();
        let mut s = notes(&[(1, "Mail", &words, &words, false), (2, "Files", &words, &words, false), (3, "Files", &words, &words, false)]);
        s.toggle_group("files");
        for whole in [false, true] {
            for w in [400.0, 372.0, 330.0] {
                s.settle((w, 5000.0), &fonts);
                for (id, joined) in [(1, true), (2, false), (3, false)] {
                    let t = &s.texts[&id];
                    assert!(t.long && t.look.joined == joined && t.look.width < w);
                    let widest =
                        |font, size: f32, lines: &[String]| lines.iter().map(|l| paint::text_width(font, size, l)).fold(0.0, f32::max);
                    let (title, text) = (widest(&fonts.bold, t.look.title, &t.title), widest(&fonts.regular, t.look.text, &t.text));
                    let room = t.look.width - CARET_ROOM;
                    assert!(text <= room + 0.5 && text > room - 80.0, "{id} in {w}, whole {whole}: {text} of {room}");
                    let room = t.look.width - if joined { CARET_ROOM } else { time_room(&fonts) };
                    assert!(title <= room + 0.5, "{id} in {w}, whole {whole}: the title is {title} of {room}");
                }
            }
            [1, 2, 3].into_iter().for_each(|id| s.toggle_whole(id));
        }
    }

    /// YGG-550: opened with a key, a row at the foot of the list goes up as far as its text needs.
    #[test]
    fn a_row_opened_with_a_key_comes_into_view() {
        let Some(fonts) = Fonts::load() else { return };
        let mut s = notes(&[(1, "Mail", "To read", WARNING, false)]);
        for id in 10..16 {
            s.add(n(id, &format!("App {id}"), "x", 300 + id as u64));
        }
        let settle = |s: &mut Store| s.settle((400.0, 300.0), &fonts);
        settle(&mut s);
        s.go(1, On::Caret);
        settle(&mut s);
        let before = s.scroll.row;
        s.toggle_whole(1);
        settle(&mut s);
        let shown: f32 = s.view.rows[s.scroll.row..].iter().map(|r| r.height).sum();
        assert!(s.scroll.row > before && shown <= s.view.room + 0.5, "all of it: {shown} of {}", s.view.room);
        // by the pointer it stays where it is
        s.toggle_whole(1);
        s.leave();
        s.wheel(-9);
        settle(&mut s);
        s.wheel(2);
        settle(&mut s);
        s.toggle_whole(1);
        settle(&mut s);
        assert_eq!(s.scroll.row, 2);
    }

    /// The list in the right-hand pane follows the style: in the light one, the dark one and with high contrast its texts and
    /// buttons stand out from what they are drawn on (as much as `yggdrasil_conf::contrast` wants with high contrast).
    #[test]
    fn the_list_is_readable_in_every_style() {
        use yggdrasil_conf::{contrast, PanelConf};
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut s = Store::default();
        let note = |id: u32, app: &str, asks| Notif {
            id,
            app: app.into(),
            entry: String::new(),
            icon: String::new(),
            summary: "browser wants to connect".into(),
            body: "example.com, port 443".into(),
            urgency: 1,
            time: 100 + u64::from(id),
            actions: ["Allow", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec(),
            link: String::new(),
            image: String::new(),
            sound: String::new(),
            asks,
            from: None,
            reply: String::new(),
        };
        s.add(note(1, "Mail", None));
        s.add(note(2, "Firewall", None));
        s.add(note(3, "Firewall", Some(":1.5".into())));
        // how much the lettering in a place stands out: the most any pixel does from the colour most of them have
        let stands_out = |pix: &Pixmap, (x, y, w, h): Rect| {
            let mut colours: HashMap<[u8; 3], usize> = HashMap::new();
            for py in (y * 2.0) as u32..((y + h) * 2.0) as u32 {
                for px in (x * 2.0) as u32..((x + w) * 2.0) as u32 {
                    let c = pix.pixel(px, py).unwrap().demultiply();
                    *colours.entry([c.red(), c.green(), c.blue()]).or_default() += 1;
                }
            }
            let ground = *colours.iter().max_by_key(|c| c.1).unwrap().0;
            colours.keys().map(|c| contrast::ratio(*c, ground)).fold(0.0, f32::max)
        };
        let hc = PanelConf { high_contrast: true, ..PanelConf::default() };
        for (name, conf, dark) in [("dark", PanelConf::default(), true), ("light", PanelConf::default(), false), ("contrast", hc, false)] {
            paint::set_access(&conf);
            // the faintest otherwise: the grey text, the notification centre's, on a row pointed at
            let least = if paint::high_contrast() { contrast::TEXT } else { 3.8 };
            let p = quick::pal(dark);
            for pointer in [(0.0, 0.0), (60.0, 40.0), (60.0, 100.0)] {
                let mut pix = Pixmap::new(880, 744).unwrap();
                pix.fill(paint::color((p.bg.0, p.bg.1, p.bg.2, 255)));
                let area = (20.0, 14.0, 400.0, 350.0);
                let hits = paint_list(&mut pix, 2.0, area, &s, &p, pointer, 200, &fonts, &mut icons);
                if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR").filter(|_| pointer.0 == 0.0) {
                    pix.save_png(std::path::Path::new(&dir).join(format!("list-{name}.png"))).unwrap();
                }
                let reads = |place: Rect, what: &str| {
                    let r = stands_out(&pix, place);
                    assert!(r >= least, "{name}: {what} stands out {r:.1} to 1 with the pointer at {pointer:?}");
                };
                assert_eq!(hits.iter().filter(|h| matches!(h.1, NAct::Button(3, _))).count(), 2);
                for (r, act) in &hits {
                    match act {
                        // the title line, and the text under it, right of the icon
                        NAct::Toggle(_) | NAct::Open(_) => {
                            reads((r.0 + 50.0, r.1 + 6.0, 150.0, 16.0), &format!("{act:?}'s title"));
                            reads((r.0 + 50.0, r.1 + 26.0, 150.0, 16.0), &format!("{act:?}'s text"));
                        }
                        NAct::Row(_) => reads((r.0 + 20.0, r.1 + 4.0, 150.0, 34.0), "the question"),
                        NAct::Button(..) | NAct::ToggleDnd | NAct::ClearAll => {
                            reads((r.0 + 6.0, r.1 + 4.0, r.2 - 12.0, r.3 - 8.0), &format!("{act:?}"));
                        }
                        _ => {}
                    }
                }
                reads((area.0, area.1 + area.3 - 28.0, 90.0, 22.0), "how many there are");
            }
        }
        paint::set_access(&yggdrasil_conf::PanelConf::default());
    }

    /// Writes what a long warning looks like as a pop-up and in the three lists, closed and open, in both styles, to $NOTIFY_PNG_DIR
    /// (run by hand to see them).
    #[test]
    fn draws_a_long_warning_everywhere() {
        use crate::{centre, fylgja, shell};
        let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") else { return };
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let title = "This computer may not start again";
        let kept = [
            (1, "Files", "Copied", "90 files are in Documents now.", false),
            (2, "Mail", "Alice", "Are we still on for lunch?", false),
            (
                3,
                "Mail",
                "Bob",
                "The invoice for October is attached. Please have a look at it this week, as the office is closed after that.",
                false,
            ),
            (4, "Updates", title, WARNING, false),
            (5, "Firewall", "A browser wants to connect", "example.com, port 443", true),
        ];
        let now = now_secs();
        let mut m = quick::tests_model();
        m.date = "Wed Dec 23".into();
        m.hang = Some(crate::taskbar::Hang { edge: yggdrasil_conf::TaskbarEdge::Bottom, along: 700.0, inset: 0.0 });
        let fy = fylgja::FyState { open: true, pinned: true, section: fylgja::NOTIFS, ..Default::default() };
        for (dark, style, ground) in [(true, "dark", (44, 50, 66, 255)), (false, "light", (206, 214, 226, 255))] {
            m.dark = dark;
            for (s, scale) in [(1.0, 100), (2.0, 200)] {
                // what is drawn on a surface of this size, on a plain ground, as much of it as `part` says
                let mut picture = |name: &str, (w, h): (u32, u32), draw: &mut dyn FnMut(&mut Pixmap, &mut Icons) -> Rect| {
                    let mut pix = Pixmap::new(w * s as u32, h * s as u32).unwrap();
                    let part = draw(&mut pix, &mut icons);
                    let mut all = Pixmap::new(pix.width(), pix.height()).unwrap();
                    all.fill(paint::color(ground));
                    paint::draw_pixmap(&mut all, &pix, 0, 0);
                    let (x, y) = ((part.0 - 16.0).max(0.0), (part.1 - 16.0).max(0.0));
                    let (right, end) = ((part.0 + part.2 + 16.0).min(w as f32), (part.1 + part.3 + 16.0).min(h as f32));
                    let at = resvg::tiny_skia::IntRect::from_ltrb((x * s) as i32, (y * s) as i32, (right * s) as i32, (end * s) as i32);
                    let file = std::path::Path::new(&dir).join(format!("{name}-{style}-{scale}.png"));
                    all.clone_rect(at.unwrap()).unwrap().save_png(file).unwrap();
                };
                let (mut asked, mut warned) =
                    (full(5, "A browser wants to connect", kept[4].3, true, false), full(4, title, WARNING, false, false));
                (asked.app, asked.asks, asked.time) = ("Firewall".into(), Some(":1.5".into()), now - 90);
                (warned.icon, warned.time) = ("dialog-warning".into(), now);
                let (store, ups) = pop_ups(&[asked, warned], surface_h() as f32, &fonts);
                picture("pop-up", (TOAST_W, surface_h()), &mut |pix, icons| {
                    let hits = paint_toasts(pix, s, &store, &ups, None, None, now_secs(), &fonts, icons);
                    let top = hits.iter().map(|h| h.rect.1 / s).fold(f32::MAX, f32::min);
                    (0.0, top, TOAST_W as f32, surface_h() as f32 - top)
                });
                for open in ["closed", "open"] {
                    let fresh = || {
                        let mut s = notes(&kept);
                        s.items.iter_mut().for_each(|n| Arc::make_mut(n).time = now - 600 / u64::from(n.id));
                        Arc::make_mut(&mut s.items[3]).icon = "dialog-warning".into();
                        s.toggle_group("mail");
                        s
                    };
                    m.notifs = fresh().into();
                    picture(&format!("notch-{open}"), (640, 420), &mut |pix, icons| {
                        m.notifs.settle(fylgja::notifs_size(420.0), &fonts);
                        if open == "open" {
                            m.notifs.toggle_whole(4);
                            m.notifs.settle(fylgja::notifs_size(420.0), &fonts);
                        }
                        fylgja::paint(pix, s, &m, &fy, 1.0, (0.0, 0.0), &Moment { secs: now, ..Moment::now() }, &fonts, icons).0
                    });
                    m.notifs = fresh().into();
                    picture(&format!("pane-{open}"), (420, 860), &mut |pix, icons| {
                        shell::paint_calendar(pix, s, &m, Some(0), &fonts, true);
                        let area = shell::pane_list(420.0, 860.0, true);
                        if open == "open" {
                            m.notifs.toggle_whole(4);
                        }
                        m.notifs.settle((area.2, area.3), &fonts);
                        paint_list(pix, s, area, &m.notifs, &quick::pal(m.dark), (0.0, 0.0), now, &fonts, icons);
                        shell::pane_rect(420.0, 860.0)
                    });
                    m.notifs = fresh().into();
                    picture(&format!("centre-{open}"), (720, 860), &mut |pix, icons| {
                        if open == "open" {
                            m.notifs.toggle_whole(4);
                        }
                        centre::paint(
                            pix,
                            s,
                            &mut m,
                            &centre::CState::default(),
                            (0.0, 0.0),
                            &Moment { secs: now, ..Moment::now() },
                            &fonts,
                            icons,
                        )
                        .card
                    });
                }
            }
        }
    }

    /// Writes what the list and the pop-ups look like to $NOTIFY_PNG_DIR (run by hand to see them).
    #[test]
    fn draws_the_list_and_toasts() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut s = Store::default();
        let now = now_secs();
        let mk = |id, app: &str, sum: &str, body: &str, age, urgency| Notif {
            id,
            app: app.into(),
            entry: String::new(),
            icon: String::new(),
            summary: sum.into(),
            body: body.into(),
            urgency,
            time: now - age,
            actions: vec![],
            link: String::new(),
            image: String::new(),
            sound: String::new(),
            asks: None,
            from: None,
            reply: String::new(),
        };
        s.add(mk(1, "Mail", "Alice", "Are we still on for lunch?", 600, 1));
        s.add(mk(2, "Mail", "Bob", "Invoice attached for October", 120, 1));
        s.add(mk(3, "Heimdall", "Critical · connection-watch", "app \"x\" has its network switched off but curl connected", 30, 2));
        s.add(mk(4, "Chat", "Sam", "ok", 4000, 1));
        s.toggle_group("mail");
        let hits = {
            let mut pix = Pixmap::new(880, 744).unwrap();
            pix.fill(paint::color((0, 0, 0, 255)));
            let h = paint_list(&mut pix, 2.0, (20.0, 14.0, 400.0, 350.0), &s, &on_black(), (0.0, 0.0), now, &fonts, &mut icons);
            if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
                pix.save_png(std::path::Path::new(&dir).join("list.png")).unwrap();
            }
            h
        };
        assert!(hits.iter().any(|(_, a)| *a == NAct::ClearAll));
        assert!(hits.iter().any(|(_, a)| matches!(a, NAct::Open(_))));
        assert!(!hits.iter().any(|(_, a)| matches!(a, NAct::Button(..))), "no question, no buttons");
        // a question that waits: its buttons under its text, side by side in its row, on top of the row's own click; the keyboard
        // on Deny draws a ring round it
        let mut asked = mk(5, "Firewall", "browser wants to connect", "example.com, port 443", 5, 1);
        asked.actions = vec![("allow".into(), "Allow".into()), ("all".into(), "Allow all".into()), ("deny".into(), "Deny".into())];
        asked.asks = Some(":1.5".into());
        s.add(asked);
        let mut draw = |s: &Store, name: &str| {
            let mut pix = Pixmap::new(880, 744).unwrap();
            pix.fill(paint::color((0, 0, 0, 255)));
            let h = paint_list(&mut pix, 2.0, (20.0, 14.0, 400.0, 350.0), s, &on_black(), (0.0, 0.0), now, &fonts, &mut icons);
            if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
                pix.save_png(std::path::Path::new(&dir).join(name)).unwrap();
            }
            (pix, h)
        };
        let (plain, hits) = draw(&s, "list-question.png");
        let row = hits.iter().position(|(_, a)| *a == NAct::Row(5)).unwrap();
        let places: Vec<Rect> = (0..3).filter_map(|i| hits[row..].iter().find(|(_, a)| *a == NAct::Button(5, i))).map(|h| h.0).collect();
        assert_eq!(places.len(), 3);
        let card = hits[row].0;
        assert!(places.windows(2).all(|p| p[0].0 + p[0].2 < p[1].0) && places[2].0 + places[2].2 <= card.0 + card.2, "{places:?}");
        assert!(places[0].1 >= card.1 + 40.0 && places[0].1 + places[0].3 <= card.1 + card.3, "{places:?} in {card:?}");
        s.focus = Some((5, On::Button(2)));
        let (ringed, _) = draw(&s, "list-question-focus.png");
        let px = |p: &Pixmap, x: f32, y: f32| p.pixel((x * 2.0) as u32, (y * 2.0) as u32).unwrap().demultiply();
        let above = |b: Rect| (b.0 + b.2 / 2.0, b.1 - 2.2);
        let (on, off) = (above(places[2]), above(places[1]));
        assert_ne!(px(&ringed, on.0, on.1), px(&plain, on.0, on.1), "the ring above Deny");
        assert_eq!(px(&ringed, off.0, off.1), px(&plain, off.0, off.1), "none above Allow all");
        let mut pix = Pixmap::new(720, 2 * surface_h()).unwrap();
        let mut with_buttons = s.get(2).unwrap().clone();
        with_buttons.actions = vec![("allow".into(), "Allow".into()), ("all".into(), "Allow all".into()), ("deny".into(), "Deny".into())];
        // three long labels stay on the card, beside each other
        let mut long = with_buttons.clone();
        long.actions = (0..3).map(|i| (i.to_string(), "Remember this answer for good".into())).collect();
        let mut draw = |pix: &mut Pixmap, all: &[Notif], reply: Option<&Reply>| {
            let (s, t) = pop_ups(all, surface_h() as f32, &fonts);
            paint_toasts(pix, 2.0, &s, &t, None, reply, now_secs(), &fonts, &mut icons)
        };
        let lh = draw(&mut pix, &[long], None);
        let card = lh.last().unwrap().rect;
        assert!(lh[1..4].windows(2).all(|b| b[0].rect.0 + b[0].rect.2 < b[1].rect.0), "beside each other");
        assert!(lh[3].rect.0 + lh[3].rect.2 <= card.0 + card.2 - 13.0 * 2.0, "inside the card");
        let th = draw(&mut pix, &[with_buttons, s.get(3).unwrap().clone()], None);
        if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
            pix.save_png(std::path::Path::new(&dir).join("toast-buttons.png")).unwrap();
        }
        assert_eq!(th.len(), 7); // first: close, three buttons, card; second: close, card
                                 // a pop-up with a picture draws it in the icon's place (a green square here: nothing else on a card is green)
        let green = |p: &Pixmap| {
            p.pixels()
                .iter()
                .filter(|c| {
                    let c = c.demultiply();
                    c.green() > 200 && c.red() < 60 && c.blue() < 60
                })
                .count()
        };
        let file = std::env::temp_dir().join(format!("ygg-notify-picture-{}.png", std::process::id()));
        let square = [0u8, 255, 0, 255].repeat(64 * 64);
        std::fs::write(&file, image_data_png(64, 64, 256, true, 8, 4, &square).unwrap()).unwrap();
        let mut pictured = s.get(4).unwrap().clone();
        pictured.image = file.to_string_lossy().into_owned();
        let mut with = Pixmap::new(720, 2 * surface_h()).unwrap();
        draw(&mut with, &[pictured], None);
        let _ = std::fs::remove_file(&file);
        let mut without = Pixmap::new(720, 2 * surface_h()).unwrap();
        draw(&mut without, &[s.get(4).unwrap().clone()], None);
        assert!(green(&with) > 3000 && green(&without) == 0, "{} {}", green(&with), green(&without));
        // a pop-up that takes a reply: its field along the bottom of the card, then Send; the headless compositor's test
        // (packages/compositor/tests/apps.rs) clicks the field 100 px from the surface's left and 29 px above its bottom
        let mut chat = s.get(4).unwrap().clone();
        chat.actions = vec![(INLINE_REPLY.into(), "Reply".into())];
        let mut pix = Pixmap::new(720, 2 * surface_h()).unwrap();
        let typed = Reply { id: 4, text: "on my way".into(), typing: true };
        let th = draw(&mut pix, &[chat], Some(&typed));
        let at = |x: f32, y: f32| th.iter().find(|h| h.contains(x * 2.0, y * 2.0)).map(|h| h.action.clone());
        let h = surface_h() as f32;
        assert_eq!(at(100.0, h - 29.0), Some(crate::shell::Action::ToastReply(4)));
        assert_eq!(at(TOAST_W as f32 - 30.0, h - 29.0), Some(crate::shell::Action::ToastSend(4)));
        assert_eq!(th.len(), 4, "close, field, Send, card");
        if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
            pix.save_png(std::path::Path::new(&dir).join("toast-reply.png")).unwrap();
        }
        if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
            pix.save_png(std::path::Path::new(&dir).join("toast.png")).unwrap();
        }
    }
}
