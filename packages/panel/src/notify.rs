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
//!   * A pop-up (a "toast") shows a new one at the bottom right for a few seconds.
//!   * An app that offers the `inline-reply` action (chat apps) gets a reply field on the pop-up: what is typed there goes back to
//!     it as `NotificationReplied`.
//!
//! The pure parts (the store, grouping, the text clean-up, times) are tested below; the D-Bus and Wayland
//! parts are checked on the running desktop.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
    NAME.get_or_init(|| yggdrasil_conf::integrations::security().and_then(|i| i.get("name")).unwrap_or("Security").to_string())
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
    /// It is a question that waits for an answer: it has two buttons or more to choose from, and its app asked for it to stay
    /// until it is answered (an expiry of 0), as a firewall's Allow / Deny does. A message's "Mark as read", a lone "Settings"
    /// or an offer to install something is none. Only for the arrival, as the sound.
    pub asks: bool,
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
            asks: false,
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

    /// Whether it is written.
    pub fn save(&self) -> bool {
        let Some(p) = &self.path else { return false };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::Value::Array(self.items.iter().map(Notif::to_json).collect()).to_string();
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, p).is_ok()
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

    /// Adds a notification; one with the same id (an app updating its own) is replaced in place. Whether it is written.
    pub fn add(&mut self, n: Notif) -> bool {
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
        self.save()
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
    /// The same, and the sender waits to hear whether the list has kept it.
    Alert(Box<Notif>, std::sync::mpsc::Sender<bool>),
    /// An app asked to take this one away.
    Close(u32),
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

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<String> {
        ["body", "actions", "icon-static", "persistence", INLINE_REPLY].iter().map(|s| s.to_string()).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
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
            asks: false,
            reply,
        };
        n.asks = expire_timeout == 0 && toast_actions(&n).len() > 1;
        let _ = self.tx.send(NMsg::New(Box::new(n)));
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
        asks: false,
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
            let title = format!("{} critical alerts, raised earlier", told.len());
            return Told::as_one(told, title);
        }
        let mut one = told.pop()?;
        one.note.summary.push_str(" · raised earlier");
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

/// Hands a notification on and waits until the list has kept it; false when it could not (a full disk, a panel that ends).
fn hand_on(tx: &calloop::channel::Sender<NMsg>, n: Notif) -> bool {
    let (kept, answer) = std::sync::mpsc::channel();
    tx.send(NMsg::Alert(Box::new(n), kept)).is_ok() && answer.recv().unwrap_or(false)
}

/// The security monitor's alerts, from its local API (its integration's `api`), as notifications. The panel waits on the
/// monitor for the next alert (`AlertWatch`: one request a minute while nothing happens) and reads the list when one was
/// raised; a monitor that cannot be waited on is asked every 5 seconds, as before. Of what is already there when the panel
/// starts, only critical alerts this account does not know yet are announced (`Feed`). Nothing runs when the operating system
/// has no security monitor.
pub fn spawn_security_alerts(tx: calloop::channel::Sender<NMsg>) {
    let api = || yggdrasil_conf::integrations::security().and_then(|i| i.loopback("api"));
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
            for told in feed.read(&list, min, &|| judged_files(&addr)) {
                // written down as known only now: a panel that ends in between tells it again
                if hand_on(&tx, told.note) {
                    feed.known.note(told.marks);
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

enum Row<'a> {
    Head(&'a Group),
    Item(&'a Notif),
}

fn rows<'a>(groups: &'a [Group], expanded: &HashSet<String>) -> Vec<Row<'a>> {
    let mut v = vec![];
    for g in groups {
        v.push(Row::Head(g));
        if g.items.len() > 1 && expanded.contains(&g.key) {
            for n in &g.items {
                v.push(Row::Item(n));
            }
        }
    }
    v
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
        let h = match row {
            Row::Head(_) => HEAD_H,
            Row::Item(..) => ITEM_H,
        };
        if y + h > ay + list_h + 0.5 {
            break;
        }
        shown += 1;
        match row {
            Row::Head(g) => {
                let r = (ax, y, aw, HEAD_H - 4.0);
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
                if hot {
                    let x = (right - tw - 22.0, y + 3.0, 14.0, 14.0);
                    // the small x on the header: clear the group
                    let hx = over(pointer, x);
                    paint::draw_text(pix, &fonts.bold, 13.0 * s, x.0 * s, (x.1 + 7.0) * s, if hx { WHITE } else { dim() }, "×");
                    hits.push((x, NAct::ClearGroup(g.key.clone())));
                }
            }
            Row::Item(n) => {
                let r = (ax + 14.0, y, aw - 14.0, ITEM_H - 4.0);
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

// ------------------------------------------------------------------------------------------------ pop-ups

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
        let mut bx = tx;
        let wanted: Vec<f32> = acts.iter().map(|(_, l)| paint::text_width(&fonts.bold, 11.5 * s, l) / s + 24.0).collect();
        let widths = button_widths(&wanted, right - tx - 8.0 * acts.len().saturating_sub(1) as f32);
        for (i, (_, label)) in acts.iter().enumerate() {
            let bw = widths[i];
            let label = if bw < wanted[i] { &fit(&fonts.bold, 11.5 * s, label, (bw - 24.0) * s) } else { label };
            let b = (bx, y + TOAST_H - 6.0, bw, 26.0);
            let bl = hover == Some(first_hit + 1 + i);
            paint::fill_rounded(
                pix,
                b.0 * s,
                b.1 * s,
                b.2 * s,
                b.3 * s,
                13.0 * s,
                if bl { paint::accent(255) } else { (255, 255, 255, 28) },
            );
            paint::draw_text(pix, &fonts.bold, 11.5 * s, (b.0 + 12.0) * s, (b.1 + 13.0) * s, WHITE, label);
            hits.push(Hit { rect: phys(b), action: Action::ToastButton(n.id, i) });
            bx += bw + 8.0;
        }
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
            asks: false,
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
    /// pop-up (`default`) or a reply field is no button.
    #[test]
    fn a_question_has_buttons_and_no_expiry() {
        let (tx, rx) = calloop::channel::channel();
        let server = Server { tx };
        let asks = |actions: &[&str], expiry: i32| {
            let actions = actions.iter().map(|a| a.to_string()).collect();
            server.notify("Firewall".into(), 1, String::new(), "Connect?".into(), String::new(), actions, HashMap::new(), expiry);
            match rx.try_recv() {
                Ok(NMsg::New(n)) => n.asks,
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
        assert_eq!((notes[0].summary.as_str(), notes[0].body.as_str()), ("Critical · file-watch · raised earlier", "A"));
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
        assert_eq!((notes[0].summary.as_str(), notes[0].urgency), ("7 critical alerts, raised earlier", 2));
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
        assert_eq!(told(&mut me.signs_in(), &[c, b, a]), ["Critical · file-watch · raised earlier"]);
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
        // the panel's side: it answers once the list is written
        let hands_on = |store: Option<Store>| {
            let (tx, rx) = calloop::channel::channel();
            std::thread::spawn(move || {
                let Ok(NMsg::Alert(n, kept)) = rx.recv() else { panic!("an alert") };
                if let Some(mut store) = store {
                    let _ = kept.send(store.add(*n));
                }
            });
            hand_on(&tx, n(1, "Monitor", "A", 1))
        };
        assert!(!hands_on(None), "the panel ended");
        assert!(!hands_on(Some(Store::load(Some(me.file().join("notifications.json"))))), "it could not be written");
        assert!(hands_on(Some(Store::load(Some(me.0.join("notifications.json"))))));
        assert!(std::fs::read_to_string(me.0.join("notifications.json")).unwrap().contains("Monitor"));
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
        assert_eq!(told(&mut me.signs_in(), &list), ["3 critical alerts, raised earlier"]);
    }

    #[test]
    fn the_file_of_the_known_alerts_is_small_and_holds_no_words() {
        let me = Account::new("file");
        told(&mut me.signs_in(), &[]);
        let list: Vec<_> = (0..1500).map(|i| alert("t", "critical", &format!("a word {i}"))).collect();
        assert_eq!(told(&mut me.signs_in(), &list), ["1500 critical alerts, raised earlier"]);
        let text = std::fs::read_to_string(me.file()).unwrap();
        assert!(text.len() < 20_000 && !text.contains("word"), "{}", text.len());
        assert!(told(&mut me.signs_in(), &list[..500]).is_empty(), "the newest are the ones kept");
        // what still stands stays known, however many others came after it
        let stands = |i: u32| standing(&format!("2026-12-2{i}T08:00:00Z"), "2026-12-20T08:00:00Z", "stands");
        told(&mut me.signs_in(), &[stands(0)]);
        for i in 1..5 {
            let mut others: Vec<_> = (0..499).map(|j| alert(&format!("{i}"), "critical", &format!("{j}"))).collect();
            others.push(stands(i));
            assert_eq!(told(&mut me.signs_in(), &others), ["499 critical alerts, raised earlier"]);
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
            asks: false,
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
