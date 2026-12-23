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
//!     stays until it is answered, and the list has its buttons too (`Toasts`, YGG-516).
//!   * An app that offers the `inline-reply` action (chat apps) gets a reply field on the pop-up: what is typed there goes back to
//!     it as `NotificationReplied`.
//!
//! The pure parts (the store, grouping, the text clean-up, times) are tested below; the D-Bus and Wayland
//! parts are checked on the running desktop.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use resvg::tiny_skia::Pixmap;

use crate::paint::{self, Fonts, Icons, Rgba};

pub const MAX_KEPT: usize = 200;
const MAX_TEXT: usize = 400;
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
    /// page. A click on it and its button both open it, as no app waits to hear of either.
    pub link: String,
    /// The picture the app sent with it (a contact's face, an album cover): a PNG or SVG file, drawn in the pop-up in the
    /// icon's place. One sent inline (`image-data`) is saved in `images_dir()` and goes when the notification does.
    pub image: String,
    /// The sound its pop-up plays: empty for the usual one, a file the app named (`sound-file`, `sound-name`), or "-" when
    /// the app asked for none (`suppress-sound`). Only for the arrival: not kept.
    pub sound: String,
    /// It is a question that waits for an answer, and this program waits for it (its own name on the bus, ":1.42"): it has two
    /// buttons or more to choose from, and its app asked for it to stay until it is answered (an expiry of 0), as a firewall's
    /// Allow / Deny does. A message's "Mark as read", a lone "Settings" or an offer to install something is none. None again
    /// once that program is gone (`Store::sender_gone`). In memory only: after a restart of the panel nobody is known to wait.
    pub asks: Option<String>,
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

#[derive(Default)]
pub struct Store {
    items: Vec<Notif>,
    /// Groups the user opened out.
    pub expanded: HashSet<String>,
    /// How many rows the list is scrolled down.
    pub scroll: usize,
    /// The button the keyboard is on, ringed in the accent: a question's id and which of its buttons. None until a key goes
    /// there, and once the mouse is used.
    pub focus: Option<(u32, usize)>,
    /// Do not disturb is on (copied from the settings; shown on the list's footer button).
    pub dnd: bool,
    /// Arrived since the list was last looked at (in memory only: after a restart everything counts as seen).
    unread: HashSet<u32>,
    path: Option<PathBuf>,
}

pub fn state_path() -> Option<PathBuf> {
    Some(yggdrasil_conf::dirs::state().join("notifications.json"))
}

impl Store {
    pub fn load(path: Option<PathBuf>) -> Store {
        let mut st = Store { path, ..Store::default() };
        if let Some(p) = &st.path {
            if let Ok(t) = std::fs::read_to_string(p) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                    st.items = v.as_array().map(|a| a.iter().filter_map(Notif::from_json).collect()).unwrap_or_default();
                }
            }
        }
        st
    }

    pub fn save(&self) {
        let Some(p) = &self.path else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::Value::Array(self.items.iter().map(Notif::to_json).collect()).to_string();
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }

    pub fn max_id(&self) -> u32 {
        self.items.iter().map(|n| n.id).max().unwrap_or(0)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: u32) -> Option<&Notif> {
        self.items.iter().find(|n| n.id == id)
    }

    /// Adds a notification; one with the same id (an app updating its own) is replaced in place.
    pub fn add(&mut self, n: Notif) {
        self.unread.insert(n.id);
        if let Some(old) = self.items.iter_mut().find(|o| o.id == n.id) {
            if old.image != n.image {
                drop_image(old);
            }
            *old = n;
        } else {
            self.items.push(n);
            if self.items.len() > MAX_KEPT {
                let drop = self.items.len() - MAX_KEPT;
                // the oldest, with their pictures, their unread marks and an opened-out group left empty
                for o in self.items.drain(..drop).collect::<Vec<_>>() {
                    drop_image(&o);
                    self.unread.remove(&o.id);
                }
                self.forget_empty_groups();
            }
        }
        self.save();
    }

    /// An opened-out group none of whose notifications is left is forgotten (its key went into `expanded` for good before).
    fn forget_empty_groups(&mut self) {
        let items = &self.items;
        self.expanded.retain(|k| items.iter().any(|n| &n.group_key() == k));
    }

    pub fn remove(&mut self, id: u32) -> Option<Notif> {
        let i = self.items.iter().position(|n| n.id == id)?;
        let n = self.items.remove(i);
        drop_image(&n);
        self.unread.remove(&id);
        self.forget_empty_groups();
        self.save();
        Some(n)
    }

    pub fn unread_count(&self) -> usize {
        self.unread.len()
    }

    /// The list was looked at.
    pub fn mark_read(&mut self) {
        self.unread.clear();
    }

    pub fn clear_group(&mut self, key: &str) -> Vec<u32> {
        let ids: Vec<u32> = self.items.iter().filter(|n| n.group_key() == key).map(|n| n.id).collect();
        for id in &ids {
            self.unread.remove(id);
        }
        self.items.iter().filter(|n| n.group_key() == key).for_each(drop_image);
        self.items.retain(|n| n.group_key() != key);
        self.expanded.remove(key);
        self.save();
        ids
    }

    pub fn clear_all(&mut self) -> Vec<u32> {
        let ids = self.items.iter().map(|n| n.id).collect();
        self.items.iter().for_each(drop_image);
        self.items.clear();
        self.unread.clear();
        self.expanded.clear();
        self.scroll = 0;
        self.save();
        ids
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
            g.items.push(n.clone());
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

    /// The questions that wait for an answer, in the order the list shows them: each one's id and how many buttons it has.
    pub fn questions(&self) -> Vec<(u32, usize)> {
        self.groups().iter().flat_map(|g| &g.items).filter(|n| n.asks.is_some()).map(|n| (n.id, toast_actions(n).len())).collect()
    }

    /// The program `sender` (its name on the bus) is gone and waits for no answer any more: its questions are ordinary
    /// notifications from now on. Their ids.
    pub fn sender_gone(&mut self, sender: &str) -> Vec<u32> {
        let its = self.items.iter_mut().filter(|n| n.asks.as_deref() == Some(sender));
        its.map(|n| {
            n.asks = None;
            n.id
        })
        .collect()
    }

    pub fn toggle_group(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_string());
        }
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

/// "now", "5m", "3h", "2d": how long ago, short.
pub fn ago(then: u64, now: u64) -> String {
    let d = now.saturating_sub(then);
    match d {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86399 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}

// ------------------------------------------------------------------------------------------------ messages

/// What the D-Bus thread and the security-alert thread tell the panel.
#[derive(Debug)]
pub enum NMsg {
    New(Box<Notif>),
    /// An app asked to take this one away.
    Close(u32),
    /// The program with this name on the bus, which had asked something, is gone.
    Gone(String),
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
static CONN: OnceLock<zbus::blocking::Connection> = OnceLock::new();

pub fn set_next_id(after: u32) {
    NEXT_ID.store(after + 1, Ordering::Relaxed);
}

pub fn next_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Tells the sending app a notification closed (reason 2: dismissed by the user, 3: closed by a call).
pub fn emit_closed(id: u32, reason: u32) {
    if let Some(c) = CONN.get() {
        let _ = c.emit_signal(
            None::<&str>,
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "NotificationClosed",
            &(id, reason),
        );
    }
}

/// Tells the sending app one of its actions was chosen.
pub fn emit_action(id: u32, key: &str) {
    if let Some(c) = CONN.get() {
        let _ = c.emit_signal(None::<&str>, "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "ActionInvoked", &(id, key));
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
pub fn emit_replied(id: u32, text: &str) {
    if let Some(c) = CONN.get() {
        let (member, body) = replied_signal(id, text);
        let _ = c.emit_signal(None::<&str>, "/org/freedesktop/Notifications", "org.freedesktop.Notifications", member, &body);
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
fn image_of(hints: &HashMap<String, zbus::zvariant::OwnedValue>, id: u32) -> String {
    for key in ["image-data", "image_data", "icon_data"] {
        let Some(png) = hints.get(key).and_then(inline_png) else { continue };
        let dir = images_dir();
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let path = dir.join(format!("{id}-{}-{nanos}.png", now_secs()));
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
}

/// Tells the panel when the program `sender`, which asked something, leaves the bus: it stopped waiting for the answer (the
/// firewall ends its question's program after five minutes, and that one says nothing more). A thread asleep on the bus's own
/// word of it, one for each such program however much it asks.
fn watch_sender(sender: String, tx: calloop::channel::Sender<NMsg>) {
    static WATCHED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let watched = || WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    if !watched().insert(sender.clone()) {
        return;
    }
    std::thread::spawn(move || {
        let _ = wait_until_gone(&sender);
        watched().remove(&sender);
        let _ = tx.send(NMsg::Gone(sender));
    });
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
        let id = if replaces_id != 0 { replaces_id } else { next_id() };
        let urgency = hints.get("urgency").and_then(|v| u8::try_from(v).ok()).unwrap_or(1).min(2);
        let entry =
            hints.get("desktop-entry").and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").trim_end_matches(".desktop").to_string();
        // an image-path that is an icon's name (not a file) stands in for a missing app icon, as before
        let named = hints.get("image-path").and_then(|v| <&str>::try_from(v).ok()).filter(|p| !p.contains('/')).unwrap_or("");
        let icon = if app_icon.is_empty() { named.to_string() } else { app_icon };
        let image = image_of(&hints, id);
        let sound = sound_of(&hints);
        let reply = reply_placeholder(&hints);
        let acts: Vec<(String, String)> = actions.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].clone(), clean(&c[1]))).collect();
        let mut n = Notif {
            id,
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
            reply,
        };
        if expire_timeout == 0 && toast_actions(&n).len() > 1 {
            n.asks = header.sender().map(|s| s.to_string());
        }
        let asks = n.asks.clone();
        let _ = self.tx.send(NMsg::New(Box::new(n)));
        if let Some(sender) = asks {
            watch_sender(sender, self.tx.clone());
        }
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.tx.send(NMsg::Close(id));
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        // the version is the system's (VERSION at the top of the repository, read when this is built); 1.2 is the spec's
        ("Yggdrasil".into(), "Yggdrasil".into(), include_str!("../../../VERSION").trim_ascii().into(), "1.2".into())
    }
}

/// Serves the notification interface. If another program (mako, say) holds the name it tries again every
/// ten seconds, so stopping that program is all it takes to switch over.
pub fn spawn_server(tx: calloop::channel::Sender<NMsg>) {
    std::thread::spawn(move || {
        let mut told = false;
        loop {
            let built = crate::bus::session()
                .and_then(|b| b.name("org.freedesktop.Notifications"))
                .map(|b| b.replace_existing_names(true))
                .and_then(|b| b.serve_at("/org/freedesktop/Notifications", Server { tx: tx.clone() }))
                .and_then(|b| b.build());
            match built {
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

/// The notification for one security alert (a JSON object from the monitor's /v1/alerts), if it is at least `min`
/// ("info", "warning", "critical"). The summary can quote what a hostile file said, so it is only ever
/// shown as text.
pub fn from_alert(v: &serde_json::Value, min: &str, id: u32) -> Option<Notif> {
    let sev = v.get("severity")?.as_str()?;
    if severity_rank(sev) < severity_rank(min) {
        return None;
    }
    // the alert's fields: at the top of the monitor's alerts, or under "event" in older ones
    let field = |k: &str| {
        v.get("fields")
            .or_else(|| v.get("event").and_then(|e| e.get("Fields").or_else(|| e.get("fields"))))
            .and_then(|f| f.get(k))
            .and_then(|x| x.as_str())
    };
    // Sarina's evals plant hostile files and fake secrets on purpose: the monitor still catches and keeps those alerts (the evals
    // score them) but marks them practice, and they are not popped up as if they were real
    if field("practice") == Some("1") {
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
        field("app")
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

/// What makes two alerts the same one: everything but the time. The time is when the monitor saw it, so an alert it
/// replays from its session after a restart comes back with a new time, and must not be announced again (YGG-22).
fn alert_key(a: &serde_json::Value) -> String {
    let f = |k: &str| a.get(k).and_then(|x| x.as_str()).unwrap_or("");
    format!("{}|{}|{}|{}|{}", f("detector_id"), f("event_kind"), f("summary"), f("event_text"), f("session_id"))
}

/// The alerts of one poll not seen before, oldest first (each marked seen). On the first poll nothing is new: what is there
/// when the panel starts was there before it.
fn fresh_alerts(list: &[serde_json::Value], seen: &mut HashSet<String>, first: bool) -> Vec<serde_json::Value> {
    let mut fresh: Vec<serde_json::Value> = list.iter().filter(|a| seen.insert(alert_key(a)) && !first).cloned().collect();
    fresh.sort_by(|a, b| a.get("time").and_then(|x| x.as_str()).cmp(&b.get("time").and_then(|x| x.as_str())));
    fresh
}

/// The security monitor's alerts, from its local API (its integration's `api`), as notifications. The panel waits on the
/// monitor for the next alert (`AlertWatch`: one request a minute while nothing happens) and reads the list when one was
/// raised; a monitor that cannot be waited on is asked every 5 seconds, as before. What is already there when the panel
/// starts is not announced. Nothing runs when the operating system has no security monitor.
pub fn spawn_security_alerts(tx: calloop::channel::Sender<NMsg>) {
    let Some(addr) = crate::addons::integration("security").and_then(|i| i.loopback("api")) else { return };
    std::thread::spawn(move || {
        let mut seen: HashSet<String> = HashSet::new();
        let mut first = true;
        let mut watch = AlertWatch::default();
        loop {
            let min = yggdrasil_conf::PanelConf::load().security_alerts.as_str();
            if min == "off" {
                // switched off in Settings: looked at again in a while, and nothing is asked of the monitor
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
            match watch.wait(&addr, 55) {
                Next::Read => {}
                Next::Again => continue,
                Next::Pause => std::thread::sleep(Duration::from_secs(5)),
            }
            {
                if let Some(body) = http_get(&addr, "/v1/alerts?n=60") {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
                        let list =
                            v.as_array().cloned().or_else(|| v.get("alerts").and_then(|a| a.as_array()).cloned()).unwrap_or_default();
                        // oldest first, so they arrive in order
                        let fresh = fresh_alerts(&list, &mut seen, first);
                        for a in fresh.iter().take(5) {
                            if let Some(n) = from_alert(a, min, next_id()) {
                                let _ = tx.send(NMsg::New(Box::new(n)));
                            }
                        }
                        if seen.len() > 2000 {
                            seen.clear();
                            first = true; // do not re-announce the whole history after trimming
                        } else {
                            first = false;
                        }
                    }
                }
            }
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
    /// Dismiss one without opening it.
    Dismiss(u32),
    ClearGroup(String),
    ClearAll,
    /// Turn Do not disturb on or off.
    ToggleDnd,
    /// Scroll the list by this many rows.
    Scroll(i32),
    /// A waiting question's button, as on its pop-up (`Action::ToastButton`).
    Button(u32, usize),
}

pub type Rect = (f32, f32, f32, f32);

const WHITE: Rgba = (255, 255, 255, 255);
/// Dim text (with high contrast `paint::HC_DIM`).
fn dim() -> Rgba {
    paint::hc_or((150, 150, 165, 255), paint::HC_DIM)
}
const RED: Rgba = (232, 84, 84, 255);
const HEAD_H: f32 = 54.0;
const ITEM_H: f32 = 46.0;
const FOOT_H: f32 = 34.0;
/// What a waiting question's buttons add to its row's height, in this list and in the notification centre's.
pub const BUTTONS_H: f32 = 32.0;

enum Row<'a> {
    Head(&'a Group),
    Item(&'a Notif),
}

impl Row<'_> {
    /// The question whose buttons the row shows, if it waits: a group of one is its heading.
    fn asks(&self) -> Option<&Notif> {
        let n = match self {
            Row::Head(g) => g.items.first().filter(|_| g.items.len() == 1)?,
            Row::Item(n) => n,
        };
        n.asks.is_some().then_some(n)
    }

    fn height(&self) -> f32 {
        let base = match self {
            Row::Head(_) => HEAD_H,
            Row::Item(_) => ITEM_H,
        };
        base + if self.asks().is_some() { BUTTONS_H } else { 0.0 }
    }
}

/// The list's rows: each group's heading, and under it all of its notifications when it is opened out. Folded, it still shows
/// the questions in it that wait, with their buttons.
fn rows<'a>(groups: &'a [Group], expanded: &HashSet<String>) -> Vec<Row<'a>> {
    let mut v = vec![];
    for g in groups {
        v.push(Row::Head(g));
        if g.items.len() > 1 {
            let open = expanded.contains(&g.key);
            v.extend(g.items.iter().filter(|n| open || n.asks.is_some()).map(Row::Item));
        }
    }
    v
}

/// The row that shows the buttons of question `id`, for scrolling to it.
pub fn row_of(store: &Store, id: u32) -> Option<usize> {
    rows(&store.groups(), &store.expanded).iter().position(|r| r.asks().is_some_and(|n| n.id == id))
}

/// What a key does among the buttons of the questions in the list (`list_key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKey {
    /// The keyboard goes to this button (a question's id and which of its buttons).
    Focus(u32, usize),
    /// It leaves the buttons, past the first or the last.
    Leave,
    Press(u32, usize),
    Nothing,
}

/// What `key` (an evdev key code, as Wayland sends it) does among the buttons of the list's `questions` (`Store::questions`)
/// with the keyboard on button `at`: Left and Right move along a question's buttons, Up and Down to the question before and
/// after (up from the first leaves), Tab and Shift+Tab through all the buttons and out at either end; Enter or Space presses.
/// With the keyboard on none of them, Down and Tab go to the first button and Shift+Tab to the last.
pub fn list_key(questions: &[(u32, usize)], at: Option<(u32, usize)>, key: u32, shift: bool) -> ListKey {
    use crate::fylgja::{DOWN, ENTER, KP_ENTER, LEFT, RIGHT, SPACE, TAB, UP};
    let to = |q: Option<usize>, i: usize| match q.and_then(|q| questions.get(q)) {
        Some(&(id, n)) => ListKey::Focus(id, i.min(n.saturating_sub(1))),
        None => ListKey::Leave,
    };
    let on = at.and_then(|(id, i)| questions.iter().position(|q| q.0 == id).map(|q| (q, i.min(questions[q].1.saturating_sub(1)))));
    let Some((q, i)) = on else {
        return match key {
            _ if questions.is_empty() => ListKey::Nothing,
            TAB if shift => to(Some(questions.len() - 1), usize::MAX),
            TAB | DOWN => to(Some(0), 0),
            _ => ListKey::Nothing,
        };
    };
    match key {
        LEFT => to(Some(q), i.saturating_sub(1)),
        RIGHT => to(Some(q), i + 1),
        TAB if shift && i > 0 => to(Some(q), i - 1),
        TAB if shift => to(q.checked_sub(1), usize::MAX),
        TAB if i + 1 < questions[q].1 => to(Some(q), i + 1),
        TAB => to(Some(q + 1), 0),
        UP => to(q.checked_sub(1), i),
        DOWN => to(Some((q + 1).min(questions.len() - 1)), i),
        ENTER | KP_ENTER | SPACE => ListKey::Press(questions[q].0, i),
        _ => ListKey::Nothing,
    }
}

fn over(p: (f32, f32), r: Rect) -> bool {
    p.0 >= r.0 && p.0 < r.0 + r.2 && p.1 >= r.1 && p.1 < r.1 + r.3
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
    // the picture the notification came with, in the icon's place
    if image.starts_with('/') {
        if let Some(ic) = icons.get(image, px) {
            paint::draw_pixmap(pix, ic, (x * s) as i32, (y * s) as i32);
            return;
        }
    }
    let candidates = [icon.to_string(), name.to_lowercase(), name.to_lowercase().replace(' ', "-")];
    for c in candidates.iter().filter(|c| !c.is_empty() && !c.contains('/')) {
        if c.ends_with("-symbolic") {
            if let Some(ic) = icons.get_tinted(c, px, ink) {
                paint::draw_pixmap(pix, ic, (x * s) as i32, (y * s) as i32);
                return;
            }
        }
        if let Some(ic) = icons.get(c, px) {
            paint::draw_pixmap(pix, ic, (x * s) as i32, (y * s) as i32);
            return;
        }
    }
    if let Some(ic) = icons.get("application-default-icon", px) {
        paint::draw_pixmap(pix, ic, (x * s) as i32, (y * s) as i32);
        return;
    }
    let col = if urgent { RED } else { paint::accent(255) };
    paint::fill_circle(pix, (x + size / 2.0) * s, (y + size / 2.0) * s, size / 2.0 * s, col);
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
    let lw = paint::text_width(&fonts.bold, size * 0.5 * s, &letter);
    paint::draw_text(pix, &fonts.bold, size * 0.5 * s, (x + size / 2.0) * s - lw / 2.0, (y + size / 2.0) * s, WHITE, &letter);
}

fn fit(font: &ab_glyph::FontVec, size: f32, text: &str, max: f32) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    crate::fylgja::fit(font, size, line, max)
}

/// Draws the grouped list inside `area` (logical px; `s` the scale) and returns what can be clicked,
/// last drawn on top. The bottom strip holds "Clear all".
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn paint_list(
    pix: &mut Pixmap,
    s: f32,
    area: Rect,
    store: &Store,
    pointer: (f32, f32),
    now: u64,
    fonts: &Fonts,
    icons: &mut Icons,
) -> Vec<(Rect, NAct)> {
    let mut hits: Vec<(Rect, NAct)> = vec![];
    let (ax, ay, aw, ah) = area;
    let groups = store.groups();
    if groups.is_empty() {
        let msg = "No notifications";
        let w = paint::text_width(&fonts.regular, 13.0 * s, msg);
        paint::draw_text(pix, &fonts.regular, 13.0 * s, (ax + aw / 2.0) * s - w / 2.0, (ay + ah / 2.0 - 10.0) * s, dim(), msg);
    }
    let list_h = ah - FOOT_H;
    let all = rows(&groups, &store.expanded);
    let start = store.scroll.min(all.len().saturating_sub(1));
    let mut y = ay;
    let mut shown = 0;
    for row in all.iter().skip(start) {
        let h = row.height();
        if y + h > ay + list_h + 0.5 {
            break;
        }
        shown += 1;
        match row {
            Row::Head(g) => {
                let r = (ax, y, aw, h - 4.0);
                let hot = over(pointer, r);
                paint::fill_rounded(
                    pix,
                    r.0 * s,
                    r.1 * s,
                    r.2 * s,
                    r.3 * s,
                    12.0 * s,
                    if hot { (255, 255, 255, 30) } else { (255, 255, 255, 16) },
                );
                let top = &g.items[0];
                let urgent = g.items.iter().any(|n| n.urgency == 2);
                draw_app_icon(pix, s, icons, fonts, &g.name, &g.icon, "", ax + 10.0, y + 9.0, 30.0, urgent, WHITE);
                let text_x = ax + 50.0;
                let right = ax + aw - 12.0;
                let t = ago(top.time, now);
                let tw = paint::text_width(&fonts.regular, 10.5 * s, &t) / s;
                paint::draw_text(pix, &fonts.regular, 10.5 * s, (right - tw) * s, (y + 15.0) * s, dim(), &t);
                let many = g.items.len() > 1;
                let mut name_right = right - tw - 8.0;
                if many {
                    let badge = g.items.len().to_string();
                    let bw = (paint::text_width(&fonts.bold, 10.5 * s, &badge) / s + 12.0).max(20.0);
                    paint::fill_rounded(
                        pix,
                        (right - bw) * s,
                        (y + 27.0) * s,
                        bw * s,
                        17.0 * s,
                        8.5 * s,
                        if urgent { RED } else { paint::accent(255) },
                    );
                    let lw = paint::text_width(&fonts.bold, 10.5 * s, &badge);
                    paint::draw_text(pix, &fonts.bold, 10.5 * s, (right - bw / 2.0) * s - lw / 2.0, (y + 35.5) * s, WHITE, &badge);
                    name_right = name_right.min(right - 4.0);
                }
                paint::draw_text(
                    pix,
                    &fonts.bold,
                    12.5 * s,
                    text_x * s,
                    (y + 15.0) * s,
                    WHITE,
                    &fit(&fonts.bold, 12.5 * s, &g.name, (name_right - text_x) * s),
                );
                let preview = match (top.summary.is_empty(), top.body.is_empty()) {
                    (false, false) => format!("{}: {}", top.summary, top.body.lines().next().unwrap_or("")),
                    (true, _) => top.body.clone(),
                    _ => top.summary.clone(),
                };
                let pw = (right - text_x - if many { 30.0 } else { 0.0 }) * s;
                paint::draw_text(
                    pix,
                    &fonts.regular,
                    11.5 * s,
                    text_x * s,
                    (y + 34.0) * s,
                    dim(),
                    &fit(&fonts.regular, 11.5 * s, &preview, pw),
                );
                hits.push((r, if many { NAct::Toggle(g.key.clone()) } else { NAct::Open(top.id) }));
                if let Some(n) = row.asks() {
                    question(pix, s, fonts, n, (text_x, y + HEAD_H - 6.0), right, store, pointer, &mut hits);
                }
                if hot {
                    let x = (right - tw - 22.0, y + 3.0, 14.0, 14.0);
                    // the small x on the header: clear the group
                    let hx = over(pointer, x);
                    paint::draw_text(pix, &fonts.bold, 13.0 * s, x.0 * s, (x.1 + 7.0) * s, if hx { WHITE } else { dim() }, "×");
                    hits.push((x, NAct::ClearGroup(g.key.clone())));
                }
            }
            Row::Item(n) => {
                let r = (ax + 14.0, y, aw - 14.0, h - 4.0);
                let hot = over(pointer, r);
                paint::fill_rounded(
                    pix,
                    r.0 * s,
                    r.1 * s,
                    r.2 * s,
                    r.3 * s,
                    10.0 * s,
                    if hot { (255, 255, 255, 26) } else { (255, 255, 255, 10) },
                );
                let right = r.0 + r.2 - 10.0;
                let t = ago(n.time, now);
                let tw = paint::text_width(&fonts.regular, 10.0 * s, &t) / s;
                paint::draw_text(pix, &fonts.regular, 10.0 * s, (right - tw) * s, (y + 13.0) * s, dim(), &t);
                if n.urgency == 2 {
                    paint::fill_circle(pix, (r.0 + 9.0) * s, (y + 13.0) * s, 3.0 * s, RED);
                }
                let tx = r.0 + 20.0;
                let title = if n.summary.is_empty() { &n.body } else { &n.summary };
                paint::draw_text(
                    pix,
                    &fonts.bold,
                    12.0 * s,
                    tx * s,
                    (y + 13.0) * s,
                    WHITE,
                    &fit(&fonts.bold, 12.0 * s, title, (right - tw - 8.0 - tx) * s),
                );
                if !n.summary.is_empty() && !n.body.is_empty() {
                    paint::draw_text(
                        pix,
                        &fonts.regular,
                        11.0 * s,
                        tx * s,
                        (y + 30.0) * s,
                        dim(),
                        &fit(&fonts.regular, 11.0 * s, &n.body, (right - tx) * s),
                    );
                }
                hits.push((r, NAct::Open(n.id)));
                if let Some(n) = row.asks() {
                    question(pix, s, fonts, n, (tx, y + ITEM_H - 6.0), right, store, pointer, &mut hits);
                }
                if hot {
                    let x = (right - tw - 16.0, y + 3.0, 14.0, 14.0);
                    let hx = over(pointer, x);
                    paint::draw_text(pix, &fonts.bold, 13.0 * s, x.0 * s, (x.1 + 7.0) * s, if hx { WHITE } else { dim() }, "×");
                    hits.push((x, NAct::Dismiss(n.id)));
                }
            }
        }
        y += h;
    }
    // scroll hints: rows above or below the ones shown
    if start > 0 {
        hits.push(((ax, ay, aw, 0.0), NAct::Scroll(-1)));
    }
    let _ = shown;
    // the foot: how many, and "Clear all"
    let fy = ay + ah - FOOT_H + 6.0;
    let count = format!("{} notification{}", store.len(), if store.len() == 1 { "" } else { "s" });
    paint::draw_text(pix, &fonts.regular, 11.5 * s, (ax + 6.0) * s, (fy + 11.0) * s, dim(), &count);
    let dl = "Do not disturb";
    let dw = paint::text_width(&fonts.regular, 11.0 * s, dl) / s + 18.0;
    let db = (ax + aw / 2.0 - dw / 2.0 + 20.0, fy, dw, 22.0);
    let dhot = over(pointer, db);
    paint::fill_rounded(
        pix,
        db.0 * s,
        db.1 * s,
        db.2 * s,
        db.3 * s,
        11.0 * s,
        if store.dnd {
            paint::accent(255)
        } else if dhot {
            (255, 255, 255, 40)
        } else {
            (255, 255, 255, 18)
        },
    );
    paint::draw_text(
        pix,
        &fonts.regular,
        11.0 * s,
        (db.0 + 9.0) * s,
        (db.1 + 11.0) * s,
        if store.dnd || dhot { WHITE } else { (210, 210, 222, 255) },
        dl,
    );
    hits.push((db, NAct::ToggleDnd));
    let label = "Clear all";
    let lw = paint::text_width(&fonts.bold, 11.5 * s, label) / s;
    let b = (ax + aw - lw - 22.0, fy, lw + 20.0, 22.0);
    let hot = over(pointer, b);
    paint::fill_rounded(pix, b.0 * s, b.1 * s, b.2 * s, b.3 * s, 11.0 * s, if hot { (255, 255, 255, 40) } else { (255, 255, 255, 18) });
    paint::draw_text(pix, &fonts.bold, 11.5 * s, (b.0 + 10.0) * s, (b.1 + 11.0) * s, if hot { WHITE } else { (210, 210, 222, 255) }, label);
    hits.push((b, NAct::ClearAll));
    hits
}

/// A waiting question's buttons under its text in the list, from `at` to `right`, and their hits.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and fonts, then what to draw and where
fn question(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    n: &Notif,
    at: (f32, f32),
    right: f32,
    store: &Store,
    pointer: (f32, f32),
    hits: &mut Vec<(Rect, NAct)>,
) {
    let focus = store.focus.filter(|f| f.0 == n.id).map(|f| f.1);
    let places = paint_buttons(pix, s, fonts, &toast_actions(n), at, right - at.0, &ON_BLACK, |_, r| over(pointer, r), focus);
    hits.extend(places.into_iter().enumerate().map(|(i, r)| (r, NAct::Button(n.id, i))));
}

/// How an app's buttons look: their text and ground, their outline if they have one, and the text of the one pointed at (its
/// ground is the accent).
pub struct ButtonLook {
    pub ink: Rgba,
    pub ground: Rgba,
    pub line: Option<Rgba>,
    pub lit: Rgba,
}

/// The buttons on the black cards: the pop-ups and this list.
const ON_BLACK: ButtonLook = ButtonLook { ink: WHITE, ground: (255, 255, 255, 28), line: None, lit: WHITE };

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
        let (ground, ink) = if on { (paint::accent(255), look.lit) } else { (look.ground, look.ink) };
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
            line(3.0, 1.5, paint::accent(255));
        }
        paint::draw_text(pix, &fonts.bold, 11.5 * s, (b.0 + 12.0) * s, (b.1 + 13.0) * s, ink, label);
        out.push(b);
        x += b.2 + 8.0;
    }
    out
}

// ------------------------------------------------------------------------------------------------ pop-ups

/// One notification's pop-up.
#[derive(Clone, Debug, PartialEq)]
struct Toast {
    id: u32,
    /// When it was first drawn: its time counts from there.
    since: Option<Instant>,
    /// Put aside: a question without a pop-up for now (`Toasts`).
    aside: bool,
}

/// The pop-ups, oldest first. At most `TOAST_MAX` are on screen: critical ones first, then the questions that wait, then the
/// rest, and of two alike the newer, so an ordinary one never takes a question's place. An ordinary one without room is only
/// kept in the list; a question without room, or whose time is up where it may not stay, is put aside and comes back.
#[derive(Default)]
pub struct Toasts(Vec<Toast>);

impl Toasts {
    /// The ones on screen, oldest first.
    pub fn up(&self) -> Vec<u32> {
        self.0.iter().filter(|t| !t.aside).map(|t| t.id).collect()
    }

    /// The questions put aside.
    pub fn aside(&self) -> Vec<u32> {
        self.0.iter().filter(|t| t.aside).map(|t| t.id).collect()
    }

    pub fn is_up(&self, id: u32) -> bool {
        self.0.iter().any(|t| t.id == id && !t.aside)
    }

    /// A notification of `store` pops up, or pops up again after a change. False: the others leave it no room.
    pub fn add(&mut self, id: u32, store: &Store) -> bool {
        self.remove(id);
        self.0.push(Toast { id, since: None, aside: false });
        self.make_room(store);
        self.is_up(id)
    }

    /// This one's pop-up goes and does not come back.
    pub fn remove(&mut self, id: u32) {
        self.0.retain(|t| t.id != id);
    }

    /// Of the ones on screen only these stay.
    pub fn keep_up(&mut self, stay: &[u32]) {
        self.0.retain(|t| t.aside || stay.contains(&t.id));
    }

    /// The time of this one is up: it goes, or a question that still waits is put aside.
    pub fn time_up(&mut self, id: u32, store: &Store) {
        match self.0.iter_mut().find(|t| t.id == id) {
            Some(t) if store.get(id).is_some_and(|n| n.asks.is_some()) => t.aside = true,
            _ => self.remove(id),
        }
    }

    /// The questions put aside that still wait come back, as many as there is room for.
    pub fn bring_back(&mut self, store: &Store) {
        self.0.retain(|t| !t.aside || store.get(t.id).is_some_and(|n| n.asks.is_some()));
        self.0.iter_mut().for_each(|t| t.aside = false);
        self.make_room(store);
    }

    fn make_room(&mut self, store: &Store) {
        self.0.retain(|t| store.get(t.id).is_some());
        let rank = |id: u32| match store.get(id) {
            Some(n) if n.urgency == 2 => 2,
            Some(n) if n.asks.is_some() => 1,
            _ => 0,
        };
        while self.up().len() > TOAST_MAX {
            // the oldest of the least urgent
            let Some(id) = self.up().into_iter().min_by_key(|id| rank(*id)) else { return };
            self.time_up(id, store);
        }
    }

    /// The pop-ups were drawn at `now`: the ones drawn for the first time, whose time starts.
    pub fn drawn(&mut self, now: Instant) -> Vec<u32> {
        let new = self.0.iter_mut().filter(|t| !t.aside && t.since.is_none());
        new.map(|t| {
            t.since = Some(now);
            t.id
        })
        .collect()
    }

    /// What is left at `now` of the `time` pop-up `id` has on screen; None when it is not there or not drawn yet.
    pub fn left(&self, id: u32, time: Duration, now: Instant) -> Option<Duration> {
        let since = self.0.iter().find(|t| t.id == id && !t.aside)?.since?;
        Some(time.saturating_sub(now.saturating_duration_since(since)))
    }
}

/// How long a pop-up stays by itself.
pub fn toast_time(n: &Notif) -> Duration {
    Duration::from_secs(if n.urgency == 2 { 14 } else { 7 })
}

pub const TOAST_W: u32 = 360;
const TOAST_H: f32 = 78.0;
const TOAST_ACTIONS_H: f32 = 36.0;
const TOAST_GAP: f32 = 8.0;
const TOAST_MAX: usize = 3;

/// The buttons a pop-up shows: the app's own actions except "default" (that is a click on the pop-up) and "inline-reply" (that
/// is the reply field), at most three: a firewall's question has Allow, Allow all and Deny, and none of them may be missing.
pub fn toast_actions(n: &Notif) -> Vec<&(String, String)> {
    n.actions.iter().filter(|(k, l)| k != "default" && k != INLINE_REPLY && !l.is_empty()).take(3).collect()
}

/// What a screen reader says of a notification's button: its label, and what it answers.
pub fn button_words(n: &Notif, i: usize) -> Option<(String, String)> {
    let (_, label) = toast_actions(n).get(i).copied()?;
    let title = if n.summary.is_empty() { &n.body } else { &n.summary };
    Some((label.clone(), format!("{}: {title}", n.app)))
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

/// A card: its text, a row for the app's buttons when it has any, and one for the reply field when it takes a reply.
fn toast_height(n: &Notif) -> f32 {
    let rows = usize::from(!toast_actions(n).is_empty()) + usize::from(n.takes_reply());
    TOAST_H + rows as f32 * TOAST_ACTIONS_H
}

/// The pop-up surface is as tall as three cards with buttons, and a reply field on one of them; the cards stack up from its
/// bottom.
pub fn surface_h() -> u32 {
    (TOAST_MAX as f32 * (TOAST_H + TOAST_ACTIONS_H + TOAST_GAP) + TOAST_ACTIONS_H) as u32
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
        if key == 14 {
            return self.text.pop().is_some();
        }
        let chars: String = typed.chars().filter(|c| !c.is_control()).collect();
        if chars.is_empty() || self.text.chars().count() + chars.chars().count() > MAX_REPLY {
            return false;
        }
        self.text.push_str(&chars);
        true
    }
}

/// The end of `text` that fits in `max` physical pixels (a field shows the end of what is typed, where the caret is).
fn tail_fit(font: &ab_glyph::FontVec, size: f32, text: &str, max: f32) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut start = 0;
    while start < chars.len() && paint::text_width(font, size, &chars[start..].iter().collect::<String>()) > max {
        start += 1;
    }
    chars[start..].iter().collect()
}

/// Draws the pop-ups (oldest on top, newest at the bottom corner) and returns their hits in physical pixels: first a card's
/// close button and its action buttons, then the card, so the buttons win where they overlap.
pub fn paint_toasts(
    pix: &mut Pixmap,
    s: f32,
    list: &[Notif],
    hover: Option<usize>,
    reply: Option<&Reply>,
    fonts: &Fonts,
    icons: &mut Icons,
) -> Vec<crate::shell::Hit> {
    use crate::shell::{Action, Hit};
    pix.fill(paint::color((0, 0, 0, 0)));
    let (w, h) = (pix.width() as f32 / s, pix.height() as f32 / s);
    let mut hits = vec![];
    let now = now_secs();
    let phys = |r: Rect| (r.0 * s, r.1 * s, r.2 * s, r.3 * s);
    let mut bottom = h;
    for n in list.iter().rev() {
        let ch = toast_height(n);
        let y = bottom - ch;
        bottom = y - TOAST_GAP;
        let r = (0.0, y, w, ch);
        let first_hit = hits.len();
        let acts = toast_actions(n);
        // hits are pushed close, then actions, then the reply field and its Send, then the card; the card's index is known once
        // they are
        let card_idx = first_hit + 1 + acts.len() + if n.takes_reply() { 2 } else { 0 };
        let lit = hover.map(|i| i >= first_hit && i <= card_idx).unwrap_or(false);
        let card = match (lit, paint::high_contrast()) {
            (true, false) => (14, 14, 18, 245),
            (false, false) => (0, 0, 0, 238),
            (true, true) => paint::HC_HOVER,
            (false, true) => (0, 0, 0, 255),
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
                (true, false) => (232, 84, 84, 140),
                (false, false) => (255, 255, 255, 34),
                (true, true) => RED,
                (false, true) => paint::HC_LINE,
            },
        );
        draw_app_icon(pix, s, icons, fonts, &n.app, &n.icon, &n.image, 14.0, y + 14.0, 36.0, n.urgency == 2, WHITE);
        let tx = 62.0;
        let right = w - 14.0;
        let t = ago(n.time, now);
        let tw = paint::text_width(&fonts.regular, 10.5 * s, &t) / s;
        paint::draw_text(pix, &fonts.regular, 10.5 * s, (right - tw - 18.0) * s, (y + 17.0) * s, dim(), &t);
        paint::draw_text(
            pix,
            &fonts.bold,
            11.0 * s,
            tx * s,
            (y + 17.0) * s,
            (190, 190, 205, 255),
            &fit(&fonts.bold, 11.0 * s, &n.app, (right - tw - 30.0 - tx) * s),
        );
        let title = if n.summary.is_empty() { &n.body } else { &n.summary };
        paint::draw_text(pix, &fonts.bold, 13.0 * s, tx * s, (y + 38.0) * s, WHITE, &fit(&fonts.bold, 13.0 * s, title, (right - tx) * s));
        if !n.summary.is_empty() && !n.body.is_empty() {
            paint::draw_text(
                pix,
                &fonts.regular,
                12.0 * s,
                tx * s,
                (y + 58.0) * s,
                dim(),
                &fit(&fonts.regular, 12.0 * s, &n.body, (right - tx) * s),
            );
        }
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
        // the app's buttons along the bottom
        let lit = |i: usize, _: Rect| hover == Some(first_hit + 1 + i);
        let places = paint_buttons(pix, s, fonts, &acts, (tx, y + TOAST_H - 6.0), right - tx, &ON_BLACK, lit, None);
        hits.extend(places.into_iter().enumerate().map(|(i, b)| Hit { rect: phys(b), action: Action::ToastButton(n.id, i) }));
        // the reply field along the bottom, with its Send button
        if n.takes_reply() {
            let ry = y + TOAST_H - 6.0 + if acts.is_empty() { 0.0 } else { TOAST_ACTIONS_H };
            let mine = reply.filter(|r| r.id == n.id);
            let (text, typing) = mine.map(|r| (r.text.as_str(), r.typing)).unwrap_or(("", false));
            let send = "Send";
            let sw = paint::text_width(&fonts.bold, 11.5 * s, send) / s + 24.0;
            let f = (tx, ry, right - tx - sw - 8.0, 26.0);
            let fi = first_hit + 1 + acts.len();
            paint::fill_rounded(
                pix,
                f.0 * s,
                f.1 * s,
                f.2 * s,
                f.3 * s,
                13.0 * s,
                if hover == Some(fi) && !typing { (255, 255, 255, 34) } else { (255, 255, 255, 18) },
            );
            if typing {
                paint::stroke_rounded(
                    pix,
                    (f.0 + 0.5) * s,
                    (f.1 + 0.5) * s,
                    (f.2 - 1.0) * s,
                    (f.3 - 1.0) * s,
                    13.0 * s,
                    s,
                    paint::accent(255),
                );
            }
            let inner = (f.2 - 24.0) * s;
            let mut caret_x = f.0 + 12.0;
            if text.is_empty() {
                paint::draw_text(
                    pix,
                    &fonts.regular,
                    11.5 * s,
                    (f.0 + 12.0) * s,
                    (f.1 + 13.0) * s,
                    dim(),
                    &fit(&fonts.regular, 11.5 * s, n.reply_hint(), inner),
                );
            } else {
                let shown = tail_fit(&fonts.regular, 11.5 * s, text, inner);
                paint::draw_text(pix, &fonts.regular, 11.5 * s, (f.0 + 12.0) * s, (f.1 + 13.0) * s, WHITE, &shown);
                caret_x += paint::text_width(&fonts.regular, 11.5 * s, &shown) / s + 1.0;
            }
            // a caret that stands still (a blinking one would wake the panel twice a second)
            if typing {
                paint::fill_rounded(pix, caret_x * s, (f.1 + 6.0) * s, (1.5 * s).max(1.0), 14.0 * s, 0.0, paint::accent(255));
            }
            hits.push(Hit { rect: phys(f), action: Action::ToastReply(n.id) });
            let b = (right - sw, ry, sw, 26.0);
            let ready = reply_text(text).is_some();
            paint::fill_rounded(
                pix,
                b.0 * s,
                b.1 * s,
                b.2 * s,
                b.3 * s,
                13.0 * s,
                match (ready, hover == Some(fi + 1)) {
                    (true, _) => paint::accent(255),
                    (false, true) => (255, 255, 255, 40),
                    (false, false) => (255, 255, 255, 28),
                },
            );
            paint::draw_text(pix, &fonts.bold, 11.5 * s, (b.0 + 12.0) * s, (b.1 + 13.0) * s, if ready { WHITE } else { dim() }, send);
            hits.push(Hit { rect: phys(b), action: Action::ToastSend(n.id) });
        }
        hits.push(Hit { rect: phys(r), action: Action::ToastOpen(n.id) });
    }
    hits
}

/// How many rows the list can scroll down to (for the wheel).
pub fn max_scroll(store: &Store) -> usize {
    rows(&store.groups(), &store.expanded).len().saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn n(id: u32, app: &str, summary: &str, time: u64) -> Notif {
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
            reply: String::new(),
        }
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

    /// YGG-320: a question waits for an answer when it has two buttons or more and its app asked for no expiry; a click on the
    /// pop-up (`default`) or a reply field is no button. It is known who waits: the program that sent it.
    #[test]
    fn a_question_has_buttons_and_no_expiry() {
        let (tx, rx) = calloop::channel::channel();
        let server = Server { tx };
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
                    assert!(n.asks.is_none() || n.asks.as_deref() == Some(":1.42"), "{:?}", n.asks);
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

    /// A question of `app`'s from the program `sender`: Allow, Allow all and Deny, as the firewall asks.
    fn question(id: u32, app: &str, time: u64, sender: &str) -> Notif {
        let button = |k: &str, l: &str| (k.to_string(), l.to_string());
        let actions = vec![button("allow", "Allow"), button("all", "Allow all"), button("deny", "Deny")];
        Notif { actions, asks: Some(sender.into()), ..n(id, app, "Connect?", time) }
    }

    /// YGG-516: the list shows a waiting question's buttons, in a folded group too, until its program is gone. After a restart
    /// of the panel nobody is known to wait, so the kept question comes back without them.
    #[test]
    fn a_waiting_question_has_its_buttons_in_the_list() {
        let dir = std::env::temp_dir().join(format!("ygg-notify-asks-{}", std::process::id()));
        let mut s = Store::load(Some(dir.join("n.json")));
        s.add(question(1, "Firewall", 10, ":1.5"));
        s.add(n(2, "Mail", "a letter", 20));
        s.add(question(3, "Backup", 30, ":1.6"));
        s.add(n(4, "Backup", "done", 40));
        assert_eq!(s.questions(), [(3, 3), (1, 3)], "in the list's order: Backup's group is the newest");
        let shown = |s: &Store| {
            let groups = s.groups();
            let rows = rows(&groups, &s.expanded);
            rows.iter()
                .map(|r| {
                    let id = match r {
                        Row::Head(g) => g.items[0].id,
                        Row::Item(n) => n.id,
                    };
                    (id, matches!(r, Row::Head(_)), r.height())
                })
                .collect::<Vec<_>>()
        };
        let folded = [(4, true, HEAD_H), (3, false, ITEM_H + BUTTONS_H), (2, true, HEAD_H), (1, true, HEAD_H + BUTTONS_H)];
        assert_eq!(shown(&s), folded, "the question under its folded group's heading, and the one that is a group of its own");
        assert_eq!((row_of(&s, 3), row_of(&s, 1), row_of(&s, 2)), (Some(1), Some(3), None));
        s.toggle_group("backup");
        assert_eq!(shown(&s)[..3], [(4, true, HEAD_H), (4, false, ITEM_H), (3, false, ITEM_H + BUTTONS_H)], "opened out: once");
        s.toggle_group("backup");

        // a program that asked is gone: only its own question waits no longer
        assert_eq!(s.sender_gone(":1.6"), [3]);
        assert!(s.sender_gone(":1.6").is_empty());
        assert_eq!(s.questions(), [(1, 3)]);
        assert_eq!(shown(&s), [(4, true, HEAD_H), (2, true, HEAD_H), (1, true, HEAD_H + BUTTONS_H)]);

        // the panel starts again: the question is kept, its buttons are not shown
        let back = Store::load(Some(dir.join("n.json")));
        assert!(back.get(1).is_some() && back.questions().is_empty());
        assert_eq!(shown(&back).last(), Some(&(1, true, HEAD_H)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The keyboard among the list's buttons: into them with Down or Tab, along one question and from one to the next, out above
    /// the first and with Tab past either end.
    #[test]
    fn keys_move_along_the_lists_buttons_and_press_them() {
        use crate::fylgja::{DOWN, ENTER, KP_ENTER, LEFT, RIGHT, SPACE, TAB, UP};
        use ListKey::*;
        let two = [(7, 3), (4, 2)];
        let go = |at: Option<(u32, usize)>, key: u32| list_key(&two, at, key, false);
        assert_eq!((go(None, DOWN), go(None, TAB)), (Focus(7, 0), Focus(7, 0)));
        assert_eq!(list_key(&two, None, TAB, true), Focus(4, 1), "Shift+Tab: from the end");
        assert_eq!((go(None, ENTER), go(None, RIGHT), go(None, UP)), (Nothing, Nothing, Nothing), "nothing is pressed unseen");
        assert_eq!((go(Some((7, 0)), RIGHT), go(Some((7, 2)), RIGHT)), (Focus(7, 1), Focus(7, 2)));
        assert_eq!((go(Some((7, 1)), LEFT), go(Some((7, 0)), LEFT)), (Focus(7, 0), Focus(7, 0)));
        assert_eq!((go(Some((7, 2)), DOWN), go(Some((4, 1)), DOWN)), (Focus(4, 1), Focus(4, 1)), "the next has two buttons; the last");
        assert_eq!((go(Some((4, 1)), UP), go(Some((7, 1)), UP)), (Focus(7, 1), Leave));
        assert_eq!((go(Some((7, 1)), TAB), go(Some((7, 2)), TAB), go(Some((4, 1)), TAB)), (Focus(7, 2), Focus(4, 0), Leave));
        let back = |at: (u32, usize)| list_key(&two, Some(at), TAB, true);
        assert_eq!((back((4, 1)), back((4, 0)), back((7, 0))), (Focus(4, 0), Focus(7, 2), Leave));
        assert_eq!((go(Some((7, 2)), ENTER), go(Some((4, 0)), SPACE), go(Some((4, 1)), KP_ENTER)), (Press(7, 2), Press(4, 0), Press(4, 1)));
        assert_eq!(go(Some((7, 2)), 30), Nothing, "a letter");
        // the question the keyboard was on is gone: Enter answers no other one in its place
        assert_eq!((go(Some((9, 1)), ENTER), go(Some((9, 1)), DOWN)), (Nothing, Focus(7, 0)));
        assert_eq!((list_key(&[], None, DOWN, false), list_key(&[], Some((7, 0)), TAB, true)), (Nothing, Nothing), "no question");
    }

    /// At most three pop-ups: an ordinary one never takes a waiting question's place, a critical one does; the question comes
    /// back when there is room again.
    #[test]
    fn a_question_keeps_its_pop_up_beside_ordinary_ones() {
        let mut s = Store::default();
        let mut t = Toasts::default();
        let add = |t: &mut Toasts, s: &mut Store, n: Notif| {
            let id = n.id;
            s.add(n);
            t.add(id, s)
        };
        // four ordinary ones, as before: the oldest goes for good
        for id in 1..=4 {
            assert!(add(&mut t, &mut s, n(id, "Mail", "x", id as u64)));
        }
        assert_eq!((t.up(), t.aside()), (vec![2, 3, 4], vec![]));
        // a question among them stays while ordinary ones come and go
        assert!(add(&mut t, &mut s, question(5, "Firewall", 5, ":1.5")));
        for id in 6..=9 {
            assert!(add(&mut t, &mut s, n(id, "Mail", "x", id as u64)));
        }
        assert_eq!(t.up(), [5, 8, 9]);
        // three questions: an ordinary one has no room and is only kept, a critical one takes the oldest question's place
        assert!(add(&mut t, &mut s, question(10, "Firewall", 10, ":1.6")) && add(&mut t, &mut s, question(11, "Firewall", 11, ":1.7")));
        assert_eq!(t.up(), [5, 10, 11]);
        assert!(!add(&mut t, &mut s, n(12, "Mail", "x", 12)));
        assert_eq!((t.up(), t.aside()), (vec![5, 10, 11], vec![]));
        let critical = Notif { urgency: 2, ..n(13, "Battery", "nearly empty", 13) };
        assert!(add(&mut t, &mut s, critical));
        assert_eq!((t.up(), t.aside()), (vec![10, 11, 13], vec![5]));
        t.time_up(13, &s);
        t.bring_back(&s);
        assert_eq!((t.up(), t.aside()), (vec![5, 10, 11], vec![]), "back, where it was");
        // a fourth question: the newest are seen, and an answer makes room for the oldest
        assert!(add(&mut t, &mut s, question(14, "Firewall", 14, ":1.8")));
        assert_eq!((t.up(), t.aside()), (vec![10, 11, 14], vec![5]));
        s.remove(11);
        t.remove(11);
        t.bring_back(&s);
        assert_eq!((t.up(), t.aside()), (vec![5, 10, 14], vec![]));
        // put away with its x: not again
        t.remove(5);
        t.bring_back(&s);
        assert_eq!(t.up(), [10, 14]);
    }

    /// A pop-up's time counts from when it was drawn. Over a full-screen window a question's is up like any other's, and it is put
    /// aside until it comes back, unless its program is gone by then.
    #[test]
    fn a_question_whose_time_is_up_comes_back_while_it_waits() {
        let mut s = Store::default();
        s.add(n(1, "Mail", "x", 1));
        s.add(question(2, "Firewall", 2, ":1.5"));
        s.add(question(3, "Backup", 3, ":1.6"));
        let mut t = Toasts::default();
        assert!(t.add(1, &s) && t.add(2, &s) && t.add(3, &s));
        let time = toast_time(s.get(2).unwrap());
        assert_eq!(time, Duration::from_secs(7));
        assert_eq!(toast_time(&Notif { urgency: 2, ..n(9, "A", "x", 1) }), Duration::from_secs(14));
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        assert_eq!(t.left(2, time, start), None, "not drawn yet");
        assert_eq!(t.drawn(start), [1, 2, 3]);
        assert!(t.drawn(at(1)).is_empty(), "their time started once");
        assert_eq!((t.left(2, time, at(3)), t.left(2, time, at(60))), (Some(Duration::from_secs(4)), Some(Duration::ZERO)));
        t.time_up(1, &s);
        t.time_up(2, &s);
        t.time_up(3, &s);
        assert_eq!((t.up(), t.aside(), t.left(2, time, at(9))), (vec![], vec![2, 3], None));
        s.sender_gone(":1.6");
        t.bring_back(&s);
        assert_eq!((t.up(), t.aside()), (vec![2], vec![]), "not the one nobody waits for, nor the ordinary one");
        assert_eq!(t.left(2, time, at(9)), Some(Duration::ZERO), "its time was up once: it goes at once over the next full-screen window");
        // changed by its app: it pops up again and has its time again
        assert!(t.add(2, &s));
        assert_eq!(t.drawn(at(20)), [2]);
        assert_eq!(t.left(2, time, at(20)), Some(time));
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
        let mut store = Store::load(None);
        store.add(shown);
        assert_eq!(store.len(), 1, "one notification kept");
        // a different alert after the replay is new
        let b = fresh_alerts(&[replay[0].clone(), replay[1].clone(), alert("2026-11-24T03:05:00Z", "B")], &mut seen, false);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0]["summary"], "B");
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
        assert_eq!(s.clear_group("a"), vec![1]);
        assert_eq!(s.remove(2).map(|x| x.id), Some(2));
        assert!(s.is_empty());
        s.add(n(3, "C", "z", 4));
        assert_eq!(s.clear_all(), vec![3]);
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
        // the reply is a field, not a button: the other buttons stay, and the card has a row for each
        assert_eq!(toast_actions(&a).iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["read"]);
        assert_eq!(toast_height(&a), TOAST_H + 2.0 * TOAST_ACTIONS_H);
        assert!(toast_height(&a) <= surface_h() as f32);
        let mut b = n(2, "Mail", "x", 1);
        assert!(!b.takes_reply());
        assert_eq!(b.reply_hint(), "Reply");
        b.actions = vec![(INLINE_REPLY.into(), "Reply".into())];
        assert_eq!(toast_height(&b), TOAST_H + TOAST_ACTIONS_H);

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
        let mut s = Store::load(Some(path.clone()));
        let mut a = n(7, "Mail", "hello", 55);
        a.actions = vec![("default".into(), "Open".into()), (INLINE_REPLY.into(), "Reply".into())];
        a.reply = "Write back".into();
        a.urgency = 2;
        s.add(a.clone());
        let back = Store::load(Some(path));
        assert_eq!(back.get(7), Some(&a));
        assert_eq!(back.max_id(), 7);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn markup_is_stripped() {
        assert_eq!(clean("<b>Hi</b> there &amp; <a href=\"x\">you</a>"), "Hi there & you");
        assert_eq!(clean("a\u{7}b"), "ab");
        assert!(clean(&"x".repeat(1000)).chars().count() <= MAX_TEXT + 1);
    }

    #[test]
    fn times_are_short() {
        assert_eq!(ago(100, 130), "now");
        assert_eq!(ago(0, 300), "5m");
        assert_eq!(ago(0, 7200), "2h");
        assert_eq!(ago(0, 3 * 86400), "3d");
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

#[cfg(test)]
mod render {
    use super::*;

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
            let h = paint_list(&mut pix, 2.0, (20.0, 14.0, 400.0, 350.0), &s, (0.0, 0.0), now, &fonts, &mut icons);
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
            let h = paint_list(&mut pix, 2.0, (20.0, 14.0, 400.0, 350.0), s, (0.0, 0.0), now, &fonts, &mut icons);
            if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
                pix.save_png(std::path::Path::new(&dir).join(name)).unwrap();
            }
            (pix, h)
        };
        let (plain, hits) = draw(&s, "list-question.png");
        let row = hits.iter().position(|(_, a)| *a == NAct::Open(5)).unwrap();
        let places: Vec<Rect> = (0..3).filter_map(|i| hits[row..].iter().find(|(_, a)| *a == NAct::Button(5, i))).map(|h| h.0).collect();
        assert_eq!(places.len(), 3);
        let card = hits[row].0;
        assert!(places.windows(2).all(|p| p[0].0 + p[0].2 < p[1].0) && places[2].0 + places[2].2 <= card.0 + card.2, "{places:?}");
        assert!(places[0].1 >= card.1 + 40.0 && places[0].1 + places[0].3 <= card.1 + card.3, "{places:?} in {card:?}");
        s.focus = Some((5, 2));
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
        let lh = paint_toasts(&mut pix, 2.0, &[long], None, None, &fonts, &mut icons);
        let card = lh.last().unwrap().rect;
        assert!(lh[1..4].windows(2).all(|b| b[0].rect.0 + b[0].rect.2 < b[1].rect.0), "beside each other");
        assert!(lh[3].rect.0 + lh[3].rect.2 <= card.0 + card.2 - 13.0 * 2.0, "inside the card");
        let list = vec![with_buttons, s.get(3).unwrap().clone()];
        let th = paint_toasts(&mut pix, 2.0, &list, None, None, &fonts, &mut icons);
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
        paint_toasts(&mut with, 2.0, &[pictured], None, None, &fonts, &mut icons);
        let _ = std::fs::remove_file(&file);
        let mut without = Pixmap::new(720, 2 * surface_h()).unwrap();
        paint_toasts(&mut without, 2.0, &[s.get(4).unwrap().clone()], None, None, &fonts, &mut icons);
        assert!(green(&with) > 3000 && green(&without) == 0, "{} {}", green(&with), green(&without));
        // a pop-up that takes a reply: its field along the bottom of the card, then Send; the headless compositor's test
        // (packages/compositor/tests/apps.rs) clicks the field 100 px from the surface's left and 29 px above its bottom
        let mut chat = s.get(4).unwrap().clone();
        chat.actions = vec![(INLINE_REPLY.into(), "Reply".into())];
        let mut pix = Pixmap::new(720, 2 * surface_h()).unwrap();
        let typed = Reply { id: 4, text: "on my way".into(), typing: true };
        let th = paint_toasts(&mut pix, 2.0, &[chat], None, Some(&typed), &fonts, &mut icons);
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
