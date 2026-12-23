//! yggdrasil-portal: the xdg-desktop-portal backend that makes Minos the open/save dialog of every application
//! (`org.freedesktop.impl.portal.FileChooser`). When a program asks for a file, this starts `minos --pick ...`, reads the
//! paths Minos prints and answers with file:// URIs. It decides nothing about access itself; the portal frontend and the
//! sandbox do that. Nothing is logged but errors.
//!
//! It also answers `org.freedesktop.impl.portal.Settings` (settings.rs): dark or light, and the accent colour, for every program;
//! and, on Yggdrasil's own compositor, `org.freedesktop.impl.portal.ScreenCast` (screencast.rs: screen sharing) and
//! `org.freedesktop.impl.portal.Screenshot` (screenshot.rs: screenshots and picked colours).
//!
//! The dialog opens in the folder the same program last picked from (remembered per program in
//! `~/.local/state/yggdrasil/picker-folders`), unless the program asks for a folder of its own. "The same program" is the
//! app id the portal gives, else the window with the focus when the dialog is asked for (that is the program asking), else
//! the dialog's title.

mod screencast;
mod screenshot;
mod settings;

use std::collections::{HashMap, HashSet};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

type Options = HashMap<String, OwnedValue>;
type Filters = Vec<(String, Vec<(u32, String)>)>;
type Results = HashMap<String, OwnedValue>;

/// `file://` URI for a path (percent-encoding everything outside the unreserved set and `/`).
fn uri(path: &str) -> String {
    let mut out = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A byte-string option (`ay`, NUL-terminated) as text.
fn bytes_text(b: Vec<u8>) -> String {
    String::from_utf8_lossy(&b).trim_end_matches('\0').to_string()
}

fn opt_bool(o: &Options, k: &str) -> bool {
    o.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn opt_str(o: &Options, k: &str) -> Option<String> {
    o.get(k).and_then(|v| String::try_from(v.clone()).ok()).filter(|s| !s.is_empty())
}

fn opt_path(o: &Options, k: &str) -> Option<String> {
    o.get(k).and_then(|v| Vec::<u8>::try_from(v.clone()).ok()).map(bytes_text).filter(|s| !s.is_empty())
}

/// What the system knows about file types (shared-mime-info).
struct Types {
    /// `weight:type:glob` lines, some with `:flags` after them
    globs: String,
    /// `other-name type` lines
    aliases: String,
    /// `type what-it-is-a-kind-of` lines
    subclasses: String,
}

impl Types {
    fn read() -> Types {
        let file = |name: &str| std::fs::read_to_string(format!("/usr/share/mime/{name}")).unwrap_or_default();
        Types { globs: file("globs2"), aliases: file("aliases"), subclasses: file("subclasses") }
    }

    /// The names files of a type have, `image/*` meaning every picture. As in GTK's and Qt's own dialogs a type takes in those
    /// that are a kind of it (a script is a text), and may be asked for by another name it has.
    fn globs(&self, mime: &str) -> Vec<String> {
        if matches!(mime, "*/*" | "application/octet-stream") {
            return vec!["*".to_string()];
        }
        let own_name = |m| self.aliases.lines().filter_map(|l| l.split_once(' ')).find(|(other, _)| *other == m).map_or(m, |(_, own)| own);
        let mime = own_name(mime);
        let media = if mime == "text/plain" { Some("text/") } else { mime.strip_suffix('*').filter(|m| m.ends_with('/')) };
        let asked = |t: &str| t == mime || media.is_some_and(|m| t.starts_with(m));
        let named: Vec<(&str, &str)> = self
            .globs
            .lines()
            .filter_map(|l| {
                let mut p = l.split(':');
                let (_, t, g) = (p.next()?, p.next()?, p.next()?);
                Some((t, g))
            })
            .collect();
        let kinds: Vec<(&str, &str)> = self.subclasses.lines().filter_map(|l| l.split_once(' ')).map(|(t, of)| (t, own_name(of))).collect();
        let mut wanted: HashSet<&str> =
            named.iter().map(|n| n.0).chain(kinds.iter().flat_map(|k| [k.0, k.1])).filter(|t| asked(t)).collect();
        loop {
            let before = wanted.len();
            for (t, of) in &kinds {
                if wanted.contains(of) {
                    wanted.insert(t);
                }
            }
            if wanted.len() == before {
                break;
            }
        }
        let mut seen = HashSet::new();
        named.into_iter().filter(|(t, g)| wanted.contains(t) && seen.insert(*g)).map(|(_, g)| g.to_string()).collect()
    }
}

/// The `--filter` arguments for the filters an application sent. Minos shows every file for one without a pattern, so one whose
/// types have no known names says that it does.
fn filter_args(filters: &Filters, types: &Types) -> Vec<String> {
    let mut a = vec![];
    for (label, pats) in filters {
        let mut globs: Vec<String> = vec![];
        for (kind, pat) in pats {
            if *kind == 0 {
                globs.push(pat.clone());
            } else {
                globs.extend(types.globs(pat));
            }
        }
        let every = if globs.is_empty() { " (every file)" } else { "" };
        a.push("--filter".to_string());
        a.push(format!("{label}{every}|{}", globs.join(";")));
    }
    a
}

struct Chooser {
    /// Running Minos children by request handle, so Close can stop one.
    running: Arc<Mutex<HashMap<String, u32>>>,
}

struct Request {
    handle: String,
    running: Arc<Mutex<HashMap<String, u32>>>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    fn close(&self) {
        if let Some(pid) = self.running.lock().unwrap().remove(&self.handle) {
            unsafe { libc_kill(pid as i32) };
        }
    }
}

extern "C" {
    #[link_name = "kill"]
    fn kill(pid: i32, sig: i32) -> i32;
}

unsafe fn libc_kill(pid: i32) {
    kill(pid, 15);
}

/// Where the last folder of each program is kept: `key<TAB>folder` lines.
fn folders_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))?;
    Some(base.join("yggdrasil/picker-folders"))
}

fn remembered(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(folders_file()?).ok()?;
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .find(|(k, _)| *k == key)
        .map(|(_, f)| f.to_string())
        .filter(|f| std::path::Path::new(f).is_dir())
}

fn remember(key: &str, folder: &str) {
    let Some(path) = folders_file() else { return };
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    // newest first, kept to the last 200 programs
    let mut lines: Vec<String> = text.lines().filter(|l| l.split_once('\t').is_some_and(|(k, _)| k != key)).map(str::to_string).collect();
    lines.insert(0, format!("{key}\t{folder}"));
    lines.truncate(200);
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&path, lines.join("\n") + "\n");
}

/// Which program is asking: its app id, else the class of the window with the focus (the compositor's, through yggdrasil-wm),
/// else the dialog's title.
fn program_key(app_id: &str, title: &str) -> String {
    if !app_id.is_empty() {
        return format!("app:{app_id}");
    }
    let class = yggdrasil_wm::Desk::detect().and_then(|d| d.active_window()).map(|w| w.class).filter(|c| !c.is_empty());
    match class {
        Some(class) => format!("window:{class}"),
        None => format!("title:{title}"),
    }
}

/// Run Minos as a chooser; Some(paths) when the user chose, None when they cancelled.
fn pick(handle: &str, running: &Arc<Mutex<HashMap<String, u32>>>, args: Vec<String>) -> Option<Vec<String>> {
    let child = Command::new("minos").arg("--pick").args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let child = match child {
        Ok(c) => c,
        Err(e) => {
            eprintln!("yggdrasil-portal: could not start minos: {e}");
            return None;
        }
    };
    running.lock().unwrap().insert(handle.to_string(), child.id());
    let out = child.wait_with_output();
    running.lock().unwrap().remove(handle);
    let out = out.ok()?;
    if !out.status.success() {
        return None;
    }
    let paths: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
    if paths.is_empty() {
        None
    } else {
        Some(paths)
    }
}

fn reply(paths: Option<Vec<String>>, filters: &Filters) -> (u32, Results) {
    let mut r = Results::new();
    let Some(paths) = paths else { return (1, r) };
    let uris: Vec<String> = paths.iter().map(|p| uri(p)).collect();
    r.insert("uris".into(), Value::from(uris).try_into().unwrap());
    let _ = filters;
    (0, r)
}

impl Chooser {
    async fn run(
        &self,
        server: &zbus::object_server::ObjectServer,
        handle: OwnedObjectPath,
        app_id: &str,
        mode: &str,
        title: String,
        o: Options,
    ) -> (u32, Results) {
        let key = program_key(app_id, &title);
        let _ = server.at(handle.as_str(), Request { handle: handle.to_string(), running: self.running.clone() }).await;
        let filters: Filters = o.get("filters").and_then(|v| Filters::try_from(v.clone()).ok()).unwrap_or_default();
        let mut args = vec![mode.to_string(), "--title".into(), title.clone()];
        if opt_bool(&o, "multiple") {
            args.push("--multiple".into());
        }
        if let Some(l) = opt_str(&o, "accept_label") {
            args.push("--accept".into());
            args.push(l);
        }
        let mut folder = opt_path(&o, "current_folder");
        if let Some(f) = opt_path(&o, "current_file") {
            let p = std::path::Path::new(&f);
            if folder.is_none() {
                folder = p.parent().map(|d| d.display().to_string());
            }
            if let Some(n) = p.file_name() {
                args.push("--name".into());
                args.push(n.to_string_lossy().into_owned());
            }
        }
        if let Some(n) = opt_str(&o, "current_name") {
            args.push("--name".into());
            args.push(n);
        }
        // the program's own folder wins; else where it last picked from
        if let Some(f) = folder.or_else(|| remembered(&key)) {
            args.push("--folder".into());
            args.push(f);
        }
        args.extend(filter_args(&filters, &Types::read()));
        if let Some((label, _)) = o.get("current_filter").and_then(|v| <(String, Vec<(u32, String)>)>::try_from(v.clone()).ok()) {
            if let Some(i) = filters.iter().position(|f| f.0 == label) {
                args.push("--filter-index".into());
                args.push(i.to_string());
            }
        }
        let (h, run) = (handle.to_string(), self.running.clone());
        let paths = blocking::unblock(move || pick(&h, &run, args)).await;
        let _ = server.remove::<Request, _>(handle.as_str()).await;
        if let Some(first) = paths.as_ref().and_then(|p| p.first()) {
            let p = std::path::Path::new(first);
            let dir = if mode == "dir" || p.is_dir() { Some(p) } else { p.parent() };
            if let Some(d) = dir {
                remember(&key, &d.display().to_string());
            }
        }
        reply(paths, &filters)
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl Chooser {
    async fn open_file(
        &self,
        #[zbus(object_server)] server: &zbus::object_server::ObjectServer,
        handle: OwnedObjectPath,
        app_id: String,
        _parent: String,
        title: String,
        options: Options,
    ) -> (u32, Results) {
        let mode = if opt_bool(&options, "directory") { "dir" } else { "open" };
        self.run(server, handle, &app_id, mode, title, options).await
    }

    async fn save_file(
        &self,
        #[zbus(object_server)] server: &zbus::object_server::ObjectServer,
        handle: OwnedObjectPath,
        app_id: String,
        _parent: String,
        title: String,
        options: Options,
    ) -> (u32, Results) {
        self.run(server, handle, &app_id, "save", title, options).await
    }

    /// Save several files into one folder: pick the folder, answer with each file name inside it.
    async fn save_files(
        &self,
        #[zbus(object_server)] server: &zbus::object_server::ObjectServer,
        handle: OwnedObjectPath,
        app_id: String,
        _parent: String,
        title: String,
        options: Options,
    ) -> (u32, Results) {
        let names: Vec<String> = options
            .get("files")
            .and_then(|v| Vec::<Vec<u8>>::try_from(v.clone()).ok())
            .unwrap_or_default()
            .into_iter()
            .map(bytes_text)
            .collect();
        let (code, mut r) = self.run(server, handle, &app_id, "dir", title, options).await;
        if code != 0 {
            return (code, r);
        }
        let dirs: Vec<String> = r.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok()).unwrap_or_default();
        if let Some(d) = dirs.first() {
            let uris: Vec<String> =
                names.iter().map(|n| format!("{}/{}", d.trim_end_matches('/'), uri(n).trim_start_matches("file://"))).collect();
            r.insert("uris".into(), Value::from(uris).try_into().unwrap());
        }
        (0, r)
    }
}

fn main() -> zbus::Result<()> {
    // the bar's Stop sharing (the screen sharing item's `act`): the running portal ends every share
    if std::env::args().nth(1).as_deref() == Some("--stop-sharing") {
        let bus = zbus::blocking::Connection::session()?;
        bus.call_method(
            Some("org.freedesktop.impl.portal.desktop.yggdrasil"),
            "/org/yggdrasil/ScreenSharing",
            Some("org.yggdrasil.ScreenSharing"),
            "StopAll",
            &(),
        )?;
        return Ok(());
    }
    let running = Arc::new(Mutex::new(HashMap::new()));
    let sessions: screencast::Sessions = Default::default();
    // nothing is shared yet: a bar item left from a portal that ended is put out
    screencast::publish(&sessions);
    let cast = screencast::ScreenCast { sessions: sessions.clone(), running: running.clone(), next: Default::default() };
    let shots = screenshot::Screenshot { running: running.clone(), count: Default::default() };
    let conn = zbus::blocking::connection::Builder::session()?
        .name("org.freedesktop.impl.portal.desktop.yggdrasil")?
        .serve_at("/org/freedesktop/portal/desktop", Chooser { running })?
        .serve_at("/org/freedesktop/portal/desktop", cast)?
        .serve_at("/org/freedesktop/portal/desktop", shots)?
        .serve_at("/org/yggdrasil/ScreenSharing", screencast::Sharing { sessions })?
        .serve_at("/org/freedesktop/portal/desktop", settings::Settings)?
        .build()?;
    settings::watch(conn.clone(), "/org/freedesktop/portal/desktop");
    loop {
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_are_encoded() {
        assert_eq!(uri("/home/a b/ü.txt"), "file:///home/a%20b/%C3%BC.txt");
    }

    fn types() -> Types {
        Types {
            globs: "# made by update-mime-database\n50:image/png:*.png\n50:image/jpeg:*.jpg\n10:image/jpeg:*.jpeg\n\
                    50:image/svg+xml:*.svg\n50:audio/vnd.wave:*.wav\n50:text/x-readme:readme*\n50:text/x-c++src:*.C:cs\n\
                    50:text/plain:*.txt\n50:application/xml:*.xml\n50:application/x-shellscript:*.sh\n50:text/x-again:*.sh\n"
                .into(),
            aliases: "audio/x-wav audio/vnd.wave\ntext/xml application/xml\n".into(),
            subclasses: "image/svg+xml text/xml\napplication/xml text/plain\napplication/x-shellscript application/x-executable\n\
                         application/x-shellscript text/plain\napplication/x-loop application/x-loop\n"
                .into(),
        }
    }

    #[test]
    fn a_type_becomes_the_names_its_files_have() {
        let t = types();
        assert_eq!(t.globs("image/jpeg"), ["*.jpg", "*.jpeg"]);
        assert_eq!(t.globs("text/x-readme"), ["readme*"]);
        assert_eq!(t.globs("text/x-c++src"), ["*.C"], "without its flags");
        assert_eq!(t.globs("audio/x-wav"), ["*.wav"], "another name of the type");
        assert!(t.globs("application/x-loop").is_empty() && t.globs("video/*").is_empty() && t.globs("image").is_empty());
    }

    #[test]
    fn a_type_takes_in_the_kinds_of_it() {
        let t = types();
        assert_eq!(t.globs("image/*"), ["*.png", "*.jpg", "*.jpeg", "*.svg"], "pictures only");
        assert_eq!(t.globs("application/xml"), ["*.svg", "*.xml"], "its parent is written with another name");
        assert_eq!(t.globs("application/x-executable"), ["*.sh"], "a type without a name of its own");
        let texts = ["*.svg", "readme*", "*.C", "*.txt", "*.xml", "*.sh"];
        assert_eq!(t.globs("text/plain"), texts, "every text, a name once, a kind of a kind too");
        assert_eq!((t.globs("*/*"), t.globs("application/octet-stream")), (vec!["*".to_string()], vec!["*".to_string()]));
    }

    #[test]
    fn filters_turn_into_arguments() {
        let of = |label: &str, pats: &[(u32, &str)]| (label.to_string(), pats.iter().map(|(k, p)| (*k, p.to_string())).collect());
        let f: Filters =
            vec![of("Pictures", &[(1, "image/*"), (1, "image/x-unknown")]), of("Text", &[(0, "*.txt")]), of("Videos", &[(1, "video/*")])];
        let says = ["--filter", "Pictures|*.png;*.jpg;*.jpeg;*.svg", "--filter", "Text|*.txt", "--filter", "Videos (every file)|"];
        assert_eq!(filter_args(&f, &types()), says);
    }

    #[test]
    fn byte_strings_drop_the_nul() {
        assert_eq!(bytes_text(b"/tmp\0".to_vec()), "/tmp");
    }
}
