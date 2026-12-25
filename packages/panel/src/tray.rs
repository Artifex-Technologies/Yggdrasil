//! The system tray: apps with a notification-area icon (Spotify, Steam, Solaar, Blueman ...) register on the session bus with the
//! StatusNotifierWatcher (org.kde.StatusNotifierWatcher: the panel's own, snwatcher.rs, or KDE's kded while it still runs). This
//! module is the *host* side: it
//! registers with the watcher, reads every item's icon and title, follows their changes, and tells the panel. The panel draws the
//! icons in the bar; a click calls the item's `Activate`, a right click its `ContextMenu`.
//!
//! Not done yet: the items' own menus when they only offer a dbusmenu (no `ContextMenu` of their own) and tooltips.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use resvg::tiny_skia::Pixmap;
use zbus::blocking::{fdo::PropertiesProxy, Connection, MessageIterator, Proxy};
use zbus::zvariant::OwnedValue;
use zbus::MatchRule;

use crate::drawn::Counted;
use crate::paint::Icons;

#[derive(Clone, Debug, PartialEq)]
pub struct TrayItem {
    /// The registration string as the watcher lists it (the key).
    pub key: String,
    pub bus: String,
    pub path: String,
    pub id: String,
    pub title: String,
    pub icon_name: String,
    pub theme_path: String,
    /// The files its icon may be in there (`own_files`).
    pub own: Own,
    /// The icon sent as pixels (premultiplied RGBA), when it has no name.
    pub pixmap: Option<Pixmap>,
    /// "Passive" items are hidden, "NeedsAttention" ones are shown.
    pub status: String,
    /// The object path of the item's dbusmenu (its menu), when it has one.
    pub menu_path: String,
}

/// Files of an app's own icon folder, each with the time it had when the app last said that its icon changed. They are drawn from memory
/// as long as that stays (`paint::Icons::get_own`): a drawing never looks at the disk for them.
pub type Own = Vec<(PathBuf, SystemTime)>;

impl TrayItem {
    pub fn shown(&self) -> bool {
        self.status != "Passive"
    }

    pub fn name(&self) -> &str {
        if self.title.is_empty() {
            &self.id
        } else {
            &self.title
        }
    }

    /// What stands in its place on the bar when there is no icon to draw.
    pub fn letter(&self) -> String {
        self.name().chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
    }
}

#[derive(Debug)]
pub enum TrayMsg {
    Set(Box<TrayItem>),
    /// The registry changed owner: forget every item (the new one's list follows).
    Clear,
    Remove(String),
    /// An item's menu was read: its key, the entries, and where on the bar it was asked for.
    Menu(String, Vec<MenuItem>, f32),
    /// The menu of an item a bar add-on stands in for was read, for that add-on's card (addons.rs): its key and the entries.
    CardMenu(String, Vec<MenuItem>),
}

/// "name/path" or just "name" -> (bus name, object path). libappindicator items register as ":1.23/org/ayatana/NotificationItem/x".
pub fn split_service(s: &str) -> (String, String) {
    match s.find('/') {
        Some(i) => (s[..i].to_string(), s[i..].to_string()),
        None => (s.to_string(), "/StatusNotifierItem".to_string()),
    }
}

/// The ARGB32 pixels the spec sends (network byte order, not premultiplied) as a premultiplied RGBA pixmap.
pub fn pixmap_from_argb(w: i32, h: i32, data: &[u8]) -> Option<Pixmap> {
    if w <= 0 || h <= 0 || data.len() < (w as usize) * (h as usize) * 4 {
        return None;
    }
    let mut pm = Pixmap::new(w as u32, h as u32)?;
    for (i, px) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (a, r, g, b) = (data[i * 4] as u32, data[i * 4 + 1] as u32, data[i * 4 + 2] as u32, data[i * 4 + 3] as u32);
        px[0] = (r * a / 255) as u8;
        px[1] = (g * a / 255) as u8;
        px[2] = (b * a / 255) as u8;
        px[3] = a as u8;
    }
    Some(pm)
}

fn text(props: &HashMap<String, OwnedValue>, key: &str) -> String {
    props.get(key).and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").to_string()
}

/// Reads one item's properties.
pub fn fetch(conn: &Connection, key: &str) -> Option<TrayItem> {
    let (bus, path) = split_service(key);
    let proxy = PropertiesProxy::builder(conn).destination(bus.clone()).ok()?.path(path.clone()).ok()?.build().ok()?;
    let props = proxy.get_all("org.kde.StatusNotifierItem".try_into().ok()?).ok()?;
    let pixmap = props
        .get("IconPixmap")
        .and_then(|v| Vec::<(i32, i32, Vec<u8>)>::try_from(v.try_clone().ok()?).ok())
        // the biggest one the item offers
        .and_then(|mut l| {
            l.sort_by_key(|(w, h, _)| w * h);
            l.pop()
        })
        .and_then(|(w, h, d)| pixmap_from_argb(w, h, &d));
    let (icon_name, theme_path) = (text(&props, "IconName"), text(&props, "IconThemePath"));
    Some(TrayItem {
        key: key.to_string(),
        bus,
        path,
        id: text(&props, "Id"),
        title: text(&props, "Title"),
        own: own_files(&theme_path, &icon_name),
        icon_name,
        theme_path,
        pixmap,
        status: if props.contains_key("Status") { text(&props, "Status") } else { "Active".into() },
        menu_path: props
            .get("Menu")
            .and_then(|v| v.try_clone().ok())
            .and_then(|v| zbus::zvariant::OwnedObjectPath::try_from(v).ok())
            .map(|p| p.to_string())
            .filter(|p| p != "/")
            .unwrap_or_default(),
    })
}

/// Registers as a host and keeps the panel told about the items. Runs on its own threads; returns at once.
pub fn spawn(tx: calloop::channel::Sender<TrayMsg>) {
    std::thread::spawn(move || {
        let Ok(conn) = crate::bus::session().and_then(|b| b.build()) else { return };
        let host = format!("org.kde.StatusNotifierHost-{}-1", std::process::id());
        if conn.request_name(host.as_str()).is_err() {
            return;
        }
        // the watcher may start later than we do (it lives in kded): keep trying for a while
        let mut registered = false;
        let mut items: Vec<String> = vec![];
        for _ in 0..60 {
            if let Ok(w) = Proxy::new(&conn, "org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher") {
                if w.call::<_, _, ()>("RegisterStatusNotifierHost", &(host.as_str(),)).is_ok() {
                    items = w.get_property("RegisteredStatusNotifierItems").unwrap_or_default();
                    registered = true;
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        if !registered {
            eprintln!("yggdrasil-panel: no StatusNotifierWatcher: the tray stays empty");
            return;
        }
        for k in items {
            if let Some(it) = fetch(&conn, &k) {
                let _ = tx.send(TrayMsg::Set(Box::new(it)));
            }
        }
        // the registry changed owner (another program stopped and the panel's own took over): start again with the new one
        {
            let (c3, tx3, host3) = (conn.clone(), tx.clone(), host.clone());
            std::thread::spawn(move || {
                let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&c3) else { return };
                let Ok(changes) = dbus.receive_name_owner_changed_with_args(&[(0, crate::snwatcher::NAME)]) else { return };
                for sig in changes {
                    let Ok(args) = sig.args() else { continue };
                    if args.new_owner().is_none() {
                        continue;
                    }
                    let _ = tx3.send(TrayMsg::Clear);
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    let Ok(w) = Proxy::new(&c3, crate::snwatcher::NAME, crate::snwatcher::PATH, crate::snwatcher::NAME) else { continue };
                    let _ = w.call::<_, _, ()>("RegisterStatusNotifierHost", &(host3.as_str(),));
                    let list: Vec<String> = w.get_property("RegisteredStatusNotifierItems").unwrap_or_default();
                    for k in list {
                        if let Some(it) = fetch(&c3, &k) {
                            let _ = tx3.send(TrayMsg::Set(Box::new(it)));
                        }
                    }
                }
            });
        }
        // items coming and going
        let c2 = conn.clone();
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            let Ok(rule) =
                MatchRule::builder().msg_type(zbus::message::Type::Signal).interface("org.kde.StatusNotifierWatcher").map(|b| b.build())
            else {
                return;
            };
            let Ok(iter) = MessageIterator::for_match_rule(rule, &c2, None) else { return };
            for msg in iter.flatten() {
                let hdr = msg.header();
                let member = hdr.member().map(|m| m.to_string()).unwrap_or_default();
                let Ok(key) = msg.body().deserialize::<String>() else { continue };
                match member.as_str() {
                    "StatusNotifierItemRegistered" => {
                        if let Some(it) = fetch(&c2, &key) {
                            let _ = tx2.send(TrayMsg::Set(Box::new(it)));
                        }
                    }
                    "StatusNotifierItemUnregistered" => {
                        let _ = tx2.send(TrayMsg::Remove(key));
                    }
                    _ => {}
                }
            }
        });
        // an item changed its icon, title or status: read it again (the signal's sender tells which one)
        let known: std::sync::Arc<std::sync::Mutex<HashMap<String, String>>> = Default::default();
        let Ok(rule) =
            MatchRule::builder().msg_type(zbus::message::Type::Signal).interface("org.kde.StatusNotifierItem").map(|b| b.build())
        else {
            return;
        };
        let Ok(iter) = MessageIterator::for_match_rule(rule, &conn, None) else { return };
        let _ = &known;
        for msg in iter.flatten() {
            let hdr = msg.header();
            let Some(sender) = hdr.sender().map(|s| s.to_string()) else { continue };
            let path = hdr.path().map(|p| p.to_string()).unwrap_or_default();
            // the registration key is "sender/path" for appindicator items and "sender" or the well-known name for the rest
            let w = Proxy::new(&conn, "org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher").ok();
            let list: Vec<String> = w.and_then(|w| w.get_property("RegisteredStatusNotifierItems").ok()).unwrap_or_default();
            for key in list {
                let (bus, p) = split_service(&key);
                if bus == sender && (p == path || p == "/StatusNotifierItem") {
                    if let Some(it) = fetch(&conn, &key) {
                        let _ = tx.send(TrayMsg::Set(Box::new(it)));
                    }
                }
            }
        }
    });
}

/// The item's icon at `px`: from the icon theme by name, else from the item's own icon folder, else its pixels.
pub fn icon_pixmap(it: &TrayItem, icons: &mut Icons, px: u32) -> Option<Pixmap> {
    let named = (!it.icon_name.is_empty()).then(|| icons.get(&it.icon_name, px).cloned()).flatten();
    named.or_else(|| it.own.iter().find_map(|(p, time)| icons.get_own(p, *time, px).cloned())).or_else(|| {
        it.pixmap.as_ref().and_then(|p| {
            if p.width() == px && p.height() == px {
                Some(p.clone())
            } else {
                crate::paint::area_resize(p, px, px)
            }
        })
    })
}

/// An icon the item ships in its own theme folder (`IconThemePath`): NAME.png or NAME.svg.
pub fn own_files(dir: &str, name: &str) -> Own {
    if dir.is_empty() || name.is_empty() {
        return vec![];
    }
    let file = |ext| {
        let p = Path::new(dir).join(format!("{name}.{ext}"));
        let m = std::fs::metadata(&p).ok().filter(|m| m.is_file())?;
        Some((p, m.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
    };
    ["png", "svg"].into_iter().filter_map(file).collect()
}

/// This item in place of the one with its key, or a new one. Whether that is to be seen.
pub fn set(tray: &mut Counted<Vec<TrayItem>>, icons: &mut Icons, it: TrayItem) -> bool {
    match tray.iter().position(|t| t.key == it.key) {
        Some(i) if tray[i] == it => return false,
        Some(i) => {
            let was = std::mem::replace(&mut tray[i], it);
            if was.own != tray[i].own {
                forget(icons, &[was]);
            }
        }
        None => tray.push(it),
    }
    true
}

/// These items went (or have another icon now), and the pictures of their files with them.
pub fn forget(icons: &mut Icons, gone: &[TrayItem]) {
    let files: Vec<&Path> = gone.iter().flat_map(|t| &t.own).map(|(p, _)| p.as_path()).collect();
    if !files.is_empty() {
        icons.forget_own(&files);
    }
}

/// Tells an item it was clicked (`kind` is "Activate", "ContextMenu" or "SecondaryActivate"); x and y are screen coordinates.
pub fn call(item: &TrayItem, kind: &'static str, x: i32, y: i32) {
    let (bus, path) = (item.bus.clone(), item.path.clone());
    std::thread::spawn(move || {
        if let Ok(conn) = crate::bus::session().and_then(|b| b.build()) {
            if let Ok(p) = Proxy::new(&conn, bus, path, "org.kde.StatusNotifierItem") {
                let _ = p.call::<_, _, ()>(kind, &(x, y));
            }
        }
    });
}

// ---------------------------------------------------------------- dbusmenu (the items' own menus)

/// One entry of an item's menu (com.canonical.dbusmenu).
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    /// Some(true) for a ticked check or selected radio entry, Some(false) for an unticked one, None for a plain entry.
    pub checked: Option<bool>,
    pub children: Vec<MenuItem>,
}

/// A label without its keyboard-shortcut underscore ("_Open" -> "Open", "a__b" -> "a_b").
pub fn clean_label(l: &str) -> String {
    l.replace("__", "\u{1}").replace('_', "").replace('\u{1}', "_")
}

fn menu_from_value(v: &zbus::zvariant::Value) -> Option<MenuItem> {
    use zbus::zvariant::Value;
    let fields = match v {
        Value::Structure(s) => s.fields(),
        Value::Value(inner) => return menu_from_value(inner),
        _ => return None,
    };
    let id = i32::try_from(fields.first()?).ok()?;
    let mut props: HashMap<String, OwnedValue> = HashMap::new();
    if let Value::Dict(d) = fields.get(1)? {
        for (k, val) in d.iter() {
            // dictionary values are variants: look at what is inside
            let val = match val {
                Value::Value(inner) => &**inner,
                other => other,
            };
            if let (Ok(k), Ok(val)) = (<&str>::try_from(k), val.try_clone().and_then(OwnedValue::try_from)) {
                props.insert(k.to_string(), val);
            }
        }
    }
    let flag = |k: &str, default: bool| props.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(default);
    let text = |k: &str| props.get(k).and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").to_string();
    if !flag("visible", true) {
        return None;
    }
    let toggle = text("toggle-type");
    let state = props.get("toggle-state").and_then(|v| i32::try_from(v).ok()).unwrap_or(0);
    let mut children = vec![];
    if let Some(Value::Array(a)) = fields.get(2) {
        for c in a.iter() {
            if let Some(m) = menu_from_value(c) {
                children.push(m);
            }
        }
    }
    Some(MenuItem {
        id,
        label: clean_label(&text("label")),
        enabled: flag("enabled", true),
        separator: text("type") == "separator",
        checked: if toggle == "checkmark" || toggle == "radio" { Some(state == 1) } else { None },
        children,
    })
}

/// Reads an item's menu: the entries under the root.
pub fn fetch_menu(bus: &str, path: &str) -> Option<Vec<MenuItem>> {
    let conn = crate::bus::session().and_then(|b| b.build()).ok()?;
    let p = Proxy::new(&conn, bus.to_string(), path.to_string(), "com.canonical.dbusmenu").ok()?;
    let _ = p.call::<_, _, bool>("AboutToShow", &(0i32,)); // some apps build the menu only now
    let reply = p.call_method("GetLayout", &(0i32, -1i32, Vec::<String>::new()));
    let reply = match reply {
        Ok(r) => r,
        Err(e) => {
            if std::env::var_os("YGGDRASIL_PANEL_DEBUG").is_some() {
                eprintln!("tray: GetLayout on {bus}{path} failed: {e}");
            }
            return None;
        }
    };
    let body = reply.body();
    // u(ia{sv}av): a revision, then the root node (id, properties, children as variants)
    type Layout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));
    let parsed: Result<Layout, _> = body.deserialize();
    match parsed {
        Ok((_, (_, _, kids))) => Some(kids.iter().filter_map(|k| menu_from_value(k)).collect()),
        Err(e) => {
            if std::env::var_os("YGGDRASIL_PANEL_DEBUG").is_some() {
                eprintln!("tray: GetLayout reply not understood: {e}");
            }
            None
        }
    }
}

/// Tells the app an entry was chosen.
pub fn menu_event(bus: &str, path: &str, id: i32) {
    let (bus, path) = (bus.to_string(), path.to_string());
    std::thread::spawn(move || {
        if let Ok(conn) = crate::bus::session().and_then(|b| b.build()) {
            if let Ok(p) = Proxy::new(&conn, bus, path, "com.canonical.dbusmenu") {
                let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
                let _ = p.call::<_, _, ()>("Event", &(id, "clicked", zbus::zvariant::Value::from(0i32), stamp));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_strings_split_into_bus_and_path() {
        assert_eq!(
            split_service(":1.53/org/ayatana/NotificationItem/indicator_solaar"),
            (":1.53".into(), "/org/ayatana/NotificationItem/indicator_solaar".into())
        );
        assert_eq!(
            split_service("org.kde.StatusNotifierItem-12-1"),
            ("org.kde.StatusNotifierItem-12-1".into(), "/StatusNotifierItem".into())
        );
        assert_eq!(split_service(":1.9/StatusNotifierItem"), (":1.9".into(), "/StatusNotifierItem".into()));
    }

    #[test]
    fn argb_becomes_premultiplied_rgba() {
        // two pixels: opaque red, half-transparent green (ARGB, not premultiplied)
        let data = [255, 255, 0, 0, 128, 0, 255, 0];
        let pm = pixmap_from_argb(2, 1, &data).unwrap();
        assert_eq!(&pm.data()[0..4], &[255, 0, 0, 255]);
        assert_eq!(&pm.data()[4..8], &[0, 128, 0, 128]);
        assert!(pixmap_from_argb(2, 1, &data[..4]).is_none(), "too little data");
        assert!(pixmap_from_argb(0, 1, &data).is_none());
    }

    #[test]
    fn mnemonic_underscores_go() {
        assert_eq!(clean_label("_Open window"), "Open window");
        assert_eq!(clean_label("Save_as__x"), "Saveas_x");
        assert_eq!(clean_label("Plain"), "Plain");
    }

    #[test]
    fn a_menu_layout_is_read_with_submenus_separators_and_checks() {
        use zbus::zvariant::{Array, Dict, Signature, StructureBuilder, Value};
        let props = |kv: Vec<(&'static str, Value<'static>)>| -> Value<'static> {
            let mut d = Dict::new(&Signature::Str, &Signature::Variant);
            for (k, v) in kv {
                d.append(Value::from(k), Value::new(v)).unwrap();
            }
            Value::Dict(d)
        };
        let node = |id: i32, kv: Vec<(&'static str, Value<'static>)>, kids: Vec<Value<'static>>| -> Value<'static> {
            let mut a = Array::new(&Signature::Variant);
            for k in kids {
                a.append(Value::new(k)).unwrap();
            }
            Value::Structure(StructureBuilder::new().add_field(id).append_field(props(kv)).append_field(Value::Array(a)).build().unwrap())
        };
        let root = node(
            0,
            vec![],
            vec![
                node(1, vec![("label", Value::from("_Play"))], vec![]),
                node(2, vec![("type", Value::from("separator"))], vec![]),
                node(
                    3,
                    vec![("label", Value::from("Repeat")), ("toggle-type", Value::from("checkmark")), ("toggle-state", Value::from(1i32))],
                    vec![],
                ),
                node(
                    4,
                    vec![("label", Value::from("More")), ("enabled", Value::from(false))],
                    vec![node(5, vec![("label", Value::from("Inner"))], vec![])],
                ),
                node(6, vec![("label", Value::from("Hidden")), ("visible", Value::from(false))], vec![]),
            ],
        );
        let m = menu_from_value(&root).unwrap();
        assert_eq!(m.children.len(), 4, "the invisible entry is left out");
        assert_eq!(m.children[0].label, "Play");
        assert!(m.children[1].separator);
        assert_eq!(m.children[2].checked, Some(true));
        assert!(!m.children[3].enabled);
        assert_eq!(m.children[3].children[0].label, "Inner");
    }

    #[test]
    fn passive_items_are_hidden() {
        let mut it = TrayItem {
            key: "k".into(),
            bus: "b".into(),
            path: "/p".into(),
            id: String::new(),
            title: String::new(),
            icon_name: String::new(),
            theme_path: String::new(),
            own: vec![],
            pixmap: None,
            status: "Active".into(),
            menu_path: String::new(),
        };
        assert!(it.shown());
        it.status = "Passive".into();
        assert!(!it.shown());
    }

    #[test]
    fn an_apps_own_icon_is_read_once_and_leaves_with_it() {
        let dir = std::env::temp_dir().join(format!("ygg-tray-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mail.png");
        let write = |rgb: [u8; 3], at: u64| {
            let mut pix = Pixmap::new(16, 16).unwrap();
            pix.fill(resvg::tiny_skia::Color::from_rgba8(rgb[0], rgb[1], rgb[2], 255));
            pix.save_png(&file).unwrap();
            let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(at);
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        };
        let item = || TrayItem {
            key: "k".into(),
            bus: "b".into(),
            path: "/p".into(),
            id: String::new(),
            title: String::new(),
            icon_name: "mail".into(),
            theme_path: dir.display().to_string(),
            own: own_files(&dir.display().to_string(), "mail"),
            pixmap: None,
            status: "Active".into(),
            menu_path: String::new(),
        };
        let mut icons = Icons::none();
        let mut tray = Counted::default();
        let ink =
            |icons: &mut Icons, it: &TrayItem| icon_pixmap(it, icons, 16).map(|p| p.pixels()[0].demultiply()).map(|c| (c.red(), c.blue()));
        write([255, 0, 0], 100);
        assert!(set(&mut tray, &mut icons, item()));
        assert_eq!(ink(&mut icons, &tray[0]), Some((255, 0)));
        // the file is not looked at again until the app says something
        let shown = tray[0].clone();
        write([0, 0, 255], 200);
        assert_eq!(ink(&mut icons, &shown), Some((255, 0)));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(ink(&mut icons, &shown), Some((255, 0)));
        write([0, 0, 255], 200);
        assert!(set(&mut tray, &mut icons, item()), "it said so: another file now");
        assert_eq!(ink(&mut icons, &tray[0]), Some((0, 255)));
        assert!(!set(&mut tray, &mut icons, item()), "it said so and nothing is different");
        // both are out of the memory: the first as it was replaced, the second as the app went
        let gone = std::mem::take(&mut *tray);
        forget(&mut icons, &gone);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!([&shown, &gone[0]].map(|it| ink(&mut icons, it)), [None, None]);
    }
}
