//! "Take your apps along" (YGG-720): the apps someone installed, as a small file that another computer's Agora reads. It holds names
//! only, no settings and no files. What comes with the system is left out, and so is what was only installed because something needed
//! it. Packages without a menu entry (tools, drivers, headers) stand in a part of their own, which the other computer does not tick by
//! itself: they often belong to the computer they were on.
//!
//! The file may come from anywhere, so nothing in it is believed: it can name packages, Flathub apps and the operating system's own
//! components, each by a plain name, and one odd name refuses the whole file. The names written beside them for people are not read;
//! what is shown on the other computer comes from its own catalog.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::catalog::{self, Entry, Installed, Source};

/// The most a list may be; a real one is a few KiB.
const MOST_BYTES: u64 = 256 * 1024;
const MOST_ITEMS: usize = 2000;
/// The file's own version; a newer one is not guessed at.
const VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// For whoever reads the file; never read back.
    pub name: String,
    pub source: Source,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// The day it was saved ("2026-12-30"), or empty.
    pub saved: String,
    pub apps: Vec<Item>,
    /// Packages with no menu entry.
    pub others: Vec<Item>,
}

/// What a computer has, as far as a list needs it.
#[derive(Default)]
pub struct Here {
    /// installed because someone asked for it, not as another package's dependency
    pub explicit: HashSet<String>,
    /// in none of the repositories
    pub foreign: HashSet<String>,
    /// comes with the operating system (the integration's `base`)
    pub base: HashSet<String>,
    /// has an entry in the menu
    pub in_menu: HashSet<String>,
    /// Flatpak apps from Flathub
    pub flathub: Vec<String>,
    /// the operating system's own builds (`catalog::local_builds`)
    pub own_builds: Vec<String>,
}

fn run(program: &str, args: &[&str], names: &[String]) -> String {
    let said = std::process::Command::new(program).args(args).args(names).env("LC_ALL", "C").output();
    said.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn words(text: &str) -> HashSet<String> {
    text.split_whitespace().map(str::to_string).collect()
}

/// The packages of a list with one name a line, '#' starting a comment.
fn base_names(text: &str) -> HashSet<String> {
    text.lines().flat_map(|l| l.split('#').next().unwrap_or("").split_whitespace()).map(str::to_string).collect()
}

impl Here {
    pub fn read() -> Here {
        let explicit = words(&run("pacman", &["-Qqe"], &[]));
        let base = yggdrasil_conf::integrations::all()
            .iter()
            .filter(|i| i.kind == "packages")
            .find_map(|i| i.path("base"))
            .and_then(|p| std::fs::read_to_string(p).ok());
        let base = base_names(&base.unwrap_or_default());
        let mut asked: Vec<String> = explicit.difference(&base).cloned().collect();
        asked.sort();
        let files = if asked.is_empty() { String::new() } else { run("pacman", &["-Ql"], &asked) };
        let apps = run("flatpak", &["list", "--app", "--columns=application,origin"], &[]);
        Here {
            foreign: words(&run("pacman", &["-Qqm"], &[])),
            in_menu: in_menu(&files, |p| std::fs::read_to_string(p).ok()),
            flathub: from_flathub(&apps),
            own_builds: catalog::local_builds(),
            explicit,
            base,
        }
    }
}

/// The packages of `pacman -Ql` ("vlc /usr/share/applications/vlc.desktop") that put something into the menu.
fn in_menu(files: &str, read: impl Fn(&str) -> Option<String>) -> HashSet<String> {
    let mut found = HashSet::new();
    for (package, file) in files.lines().filter_map(|l| l.split_once(' ')) {
        let entry = file.strip_prefix("/usr/share/applications/").is_some_and(|f| f.ends_with(".desktop"));
        if entry && !found.contains(package) && read(file).is_some_and(|t| shown_in_menu(&t)) {
            found.insert(package.to_string());
        }
    }
    found
}

/// Whether a .desktop file is an application that menus show.
fn shown_in_menu(text: &str) -> bool {
    let main = text.lines().map(str::trim).skip_while(|l| *l != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('['));
    let mut app = false;
    for (key, value) in main.filter_map(|l| l.split_once('=')) {
        match (key.trim(), value.trim()) {
            ("Type", kind) => app = kind == "Application",
            ("NoDisplay" | "Hidden", "true") => return false,
            _ => {}
        }
    }
    app
}

/// The apps of `flatpak list --columns=application,origin` that came from Flathub: another remote is not on the other computer.
fn from_flathub(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            Some((words.next()?, words.next()?))
        })
        .filter(|(id, origin)| *origin == "flathub" && catalog::plain(id))
        .map(|(id, _)| id.to_string())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The list of this computer. `own`: the entries of the operating system's catalog; one counts when it is installed and at least one
/// package of it was asked for and does not come with the system. What they do not cover is listed by its package.
pub fn gather(own: &[Entry], installed: &Installed, here: &Here) -> List {
    let mine = |p: &String| here.explicit.contains(p) && !here.base.contains(p);
    let mut covered: HashSet<String> = HashSet::new();
    let mut list = List::default();
    for e in own.iter().filter(|e| !e.preinstalled && installed.has(e)) {
        let packages: &[String] = match &e.source {
            Source::Pacman(p) | Source::Aur(p) => p,
            Source::Component(id) => installed.components.iter().find(|c| &c.0 == id).map(|c| c.1.as_slice()).unwrap_or_default(),
            Source::Flatpak(id) if here.flathub.contains(id) => std::slice::from_ref(id),
            _ => continue,
        };
        if matches!(e.source, Source::Flatpak(_)) || packages.iter().any(mine) {
            covered.extend(packages.iter().cloned());
            list.apps.push(Item { name: e.name.clone(), source: e.source.clone() });
        }
    }
    for id in here.flathub.iter().filter(|id| !covered.contains(*id)) {
        list.apps.push(Item { name: id.clone(), source: Source::Flatpak(id.clone()) });
    }
    for p in here.explicit.iter().filter(|p| mine(p) && !covered.contains(*p)) {
        let source = if !here.foreign.contains(p) {
            Source::Pacman(vec![p.clone()])
        } else if here.own_builds.contains(p) {
            // built by the system and in no repository: another package may have its name in the AUR
            continue;
        } else {
            Source::Aur(vec![p.clone()])
        };
        let part = if here.in_menu.contains(p) { &mut list.apps } else { &mut list.others };
        part.push(Item { name: p.clone(), source });
    }
    for part in [&mut list.apps, &mut list.others] {
        part.sort_by_key(|i| (i.name.to_lowercase(), i.name.clone()));
    }
    list
}

/// The file's text.
pub fn write(list: &List) -> String {
    let item = |i: &Item| {
        let mut v = match &i.source {
            Source::Pacman(p) => json!({"from": "repositories", "packages": p}),
            Source::Aur(p) => json!({"from": "aur", "packages": p}),
            Source::Flatpak(id) => json!({"from": "flathub", "id": id}),
            Source::Component(id) => json!({"from": "system", "id": id}),
            Source::Plugin { .. } => return None,
        };
        v["name"] = json!(i.name);
        Some(v)
    };
    let part = |items: &[Item]| items.iter().filter_map(item).collect::<Vec<Value>>();
    let v = json!({
        "about": "Apps installed on a computer, for Agora: History, then Open a list. It holds names only, no settings and no files.",
        "agora_list": VERSION,
        "saved": list.saved,
        "apps": part(&list.apps),
        "other_packages": part(&list.others),
    });
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

/// Reads a list, or says why it is not one.
pub fn read(text: &str) -> Result<List, String> {
    let not = "This file is not a list of apps that Agora saved.";
    let v: Value = serde_json::from_str(text).map_err(|_| not)?;
    match v.get("agora_list").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(n) if n > VERSION => {
            return Err("This list was saved by a newer Agora. Update this computer first, then open it again.".into())
        }
        _ => return Err(not.into()),
    }
    let part = |key: &str| -> Result<Vec<Item>, String> {
        let Some(items) = v.get(key) else { return Ok(vec![]) };
        let items = items.as_array().ok_or(not)?;
        if items.len() > MOST_ITEMS {
            return Err("This list is too long to be a computer's apps, so Agora does not use it.".into());
        }
        let mut out: Vec<Item> = vec![];
        for x in items {
            let source = source_of(x)?;
            if !out.iter().any(|i| i.source == source) {
                out.push(Item { name: String::new(), source });
            }
        }
        Ok(out)
    };
    // a day and nothing else: it is shown
    let saved = v.get("saved").and_then(Value::as_str).filter(|d| d.len() == 10 && d.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
    let apps = part("apps")?;
    let mut others = part("other_packages")?;
    others.retain(|o| !apps.iter().any(|a| a.source == o.source));
    Ok(List { saved: saved.unwrap_or_default().into(), apps, others })
}

fn source_of(x: &Value) -> Result<Source, String> {
    let odd = |what: &str| {
        let what: String = what.chars().take(40).collect();
        format!("This list has something in it that is not the name of an app ({what:?}), so Agora does not use it.")
    };
    let name = |v: &Value| match v.as_str() {
        Some(s) if catalog::plain(s) && s.len() <= 200 => Ok(s.to_string()),
        Some(s) => Err(odd(s)),
        None => Err(odd(&v.to_string())),
    };
    let packages = || -> Result<Vec<String>, String> {
        let list = x["packages"].as_array().filter(|l| !l.is_empty() && l.len() <= 100).ok_or_else(|| odd(&x["packages"].to_string()))?;
        list.iter().map(name).collect()
    };
    match x["from"].as_str() {
        Some("repositories") => Ok(Source::Pacman(packages()?)),
        Some("aur") => Ok(Source::Aur(packages()?)),
        Some("flathub") => Ok(Source::Flatpak(name(&x["id"])?)),
        Some("system") => Ok(Source::Component(name(&x["id"])?)),
        _ => Err(odd(&x["from"].to_string())),
    }
}

/// Reads the list in `path`: a plain file, and no more of it than a list can be.
pub fn open(path: &Path) -> Result<List, String> {
    let failed = |e: std::io::Error| format!("The file could not be read: {e}");
    if !std::fs::metadata(path).map_err(failed)?.is_file() {
        return Err("This is not a file.".into());
    }
    let mut text = String::new();
    let file = std::fs::File::open(path).map_err(failed)?;
    if file.take(MOST_BYTES + 1).read_to_string(&mut text).is_err() || text.len() as u64 > MOST_BYTES {
        return Err("This file is not a list of apps that Agora saved.".into());
    }
    read(&text)
}

/// What can be had, asked when a list is opened. None: nobody could say (no network, no package lists yet), so it is tried.
#[derive(Clone, Default)]
pub struct Known {
    pub repositories: Option<HashSet<String>>,
    pub aur: Option<HashSet<String>>,
    /// app -> its download, in Flatpak's words ("685.2 MB")
    pub flathub: Option<HashMap<String, String>>,
    pub own_builds: Vec<String>,
}

impl Known {
    /// Asks pacman's lists, and the AUR and Flathub only when the list names something of theirs.
    pub fn ask(list: &List) -> Known {
        let all = || list.apps.iter().chain(&list.others);
        let repositories = Some(words(&run("pacman", &["-Slq"], &[]))).filter(|n| !n.is_empty() && !yggdrasil_updates::lists_missing());
        let mut aur: Vec<String> =
            all().filter_map(|i| if let Source::Aur(p) = &i.source { Some(p.clone()) } else { None }).flatten().collect();
        aur.sort();
        aur.dedup();
        let flatpaks = all().any(|i| matches!(i.source, Source::Flatpak(_)));
        Known {
            aur: if aur.is_empty() { None } else { ask_aur(&aur) },
            flathub: flatpaks
                .then(|| flathub_apps(&run("flatpak", &["remote-ls", "flathub", "--app", "--columns=application,download-size"], &[])))
                .filter(|m| !m.is_empty()),
            own_builds: catalog::local_builds(),
            repositories,
        }
    }
}

/// Which of `names` the AUR has; None when it did not answer.
fn ask_aur(names: &[String]) -> Option<HashSet<String>> {
    let out = std::process::Command::new("yay").args(["-Si", "--aur"]).args(names).env("LC_ALL", "C").output().ok()?;
    aur_answer(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr))
}

/// The answer from what yay printed. Without one it says so first, and then of every name that no package was found: each line is
/// looked at, or an AUR out of reach would make every app of it "gone".
fn aur_answer(out: &str, err: &str) -> Option<HashSet<String>> {
    let silent = |l: &str| crate::install::aur_silent(&[crate::install::plain(l).trim().to_string()]).is_some();
    (!err.lines().any(silent)).then(|| aur_names(out))
}

/// The packages `yay -Si` describes ("Name                          : yay-bin").
fn aur_names(text: &str) -> HashSet<String> {
    let fields = text.lines().filter_map(|l| l.split_once(" : "));
    fields.filter(|(key, _)| key.trim() == "Name").map(|(_, name)| name.trim().to_string()).collect()
}

fn flathub_apps(text: &str) -> HashMap<String, String> {
    text.lines().filter_map(|l| l.split_once('\t')).map(|(id, size)| (id.trim().to_string(), size.trim().to_string())).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// It is installed here.
    Here,
    /// It can be installed.
    Get,
    /// It cannot, and why.
    Gone(String),
}

/// One line of an opened list, as this computer sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// This computer's own name for it: its catalog's, else the package's.
    pub name: String,
    /// Where it comes from, in words.
    pub whence: &'static str,
    pub source: Source,
    /// The entry of the operating system's catalog for it, by index. An added source's is not taken: it could give a package
    /// another app's name.
    pub entry: Option<usize>,
    pub state: State,
    /// In the list's first part: ticked from the start.
    pub app: bool,
}

/// What a list means on this computer. `own`: the entries of the operating system's catalog.
pub fn judge(list: &List, own: &[Entry], installed: &Installed, known: &Known) -> Vec<Row> {
    let in_repositories = |p: &[String]| known.repositories.as_ref().map(|r| p.iter().all(|x| r.contains(x)));
    let row = |i: &Item, app: bool| {
        // what the AUR had then may have moved to the repositories since, which are asked first here as anywhere
        let source = match &i.source {
            Source::Aur(p) if in_repositories(p) == Some(true) => Source::Pacman(p.clone()),
            other => other.clone(),
        };
        let same = |e: &Entry| match (&e.source, &source) {
            (Source::Pacman(a) | Source::Aur(a), Source::Pacman(b) | Source::Aur(b)) => a == b,
            (a, b) => a == b,
        };
        let entry = own.iter().position(same);
        let gone = |why: &str| State::Gone(why.to_string());
        let state = if installed.has_source(&source) {
            State::Here
        } else {
            match &source {
                Source::Pacman(p) if in_repositories(p) == Some(false) => gone("not in this computer's repositories"),
                Source::Aur(p) if p.iter().any(|x| known.own_builds.contains(x)) => gone("part of the system, not from the AUR"),
                Source::Aur(p) if known.aur.as_ref().is_some_and(|a| !p.iter().all(|x| a.contains(x))) => gone("no longer in the AUR"),
                Source::Flatpak(id) if known.flathub.as_ref().is_some_and(|f| !f.contains_key(id)) => gone("no longer on Flathub"),
                Source::Component(_) if entry.is_none() => gone("not in this system's catalog"),
                _ => State::Get,
            }
        };
        let name = match (entry, &source) {
            (Some(e), _) => own[e].name.clone(),
            (None, Source::Pacman(p) | Source::Aur(p)) => p.join(", "),
            (None, Source::Flatpak(id) | Source::Component(id)) => id.clone(),
            (None, Source::Plugin { .. }) => String::new(),
        };
        let whence = match &source {
            Source::Pacman(_) => "Repositories",
            Source::Aur(_) => "AUR",
            Source::Flatpak(_) => "Flathub",
            _ => "Part of the system",
        };
        Row { name, whence, source, entry, state, app }
    };
    let mut rows: Vec<Row> = vec![];
    for r in list.apps.iter().map(|i| row(i, true)).chain(list.others.iter().map(|i| row(i, false))) {
        if !rows.iter().any(|x| x.source == r.source) {
            rows.push(r);
        }
    }
    rows
}

/// Whether a row can be ticked: an add-on only goes with its app, which has to be here or be ticked too.
pub fn can_tick(rows: &[Row], picked: &HashSet<String>, own: &[Entry], installed: &Installed, row: &Row) -> bool {
    if row.state != State::Get {
        return false;
    }
    let Some(e) = row.entry.map(|i| &own[i]).filter(|e| !e.addon_of.is_empty()) else { return true };
    let Some(parent) = catalog::parent_of(own, e) else { return false };
    installed.has_own(&own[parent])
        || rows.iter().any(|r| r.entry == Some(parent) && r.state == State::Get && picked.contains(&key(&r.source)))
}

/// What a row is known by while its list is open, also after the catalogs were read again.
pub fn key(source: &Source) -> String {
    match source {
        Source::Pacman(p) => format!("r:{}", p.join(" ")),
        Source::Aur(p) => format!("a:{}", p.join(" ")),
        Source::Flatpak(id) => format!("f:{id}"),
        Source::Component(id) => format!("s:{id}"),
        Source::Plugin { repo } => format!("p:{repo}"),
    }
}

/// The one terminal command for what no reviewed entry installs: each kind asks and shows what it always does (yay its recipes),
/// and one that fails does not stop the next. None when there is nothing.
pub fn terminal_script(sources: &[Source], lists_first: bool) -> Option<String> {
    let mut parts: [Vec<&str>; 3] = Default::default();
    for s in sources {
        match s {
            Source::Pacman(p) => parts[0].extend(p.iter().map(String::as_str)),
            Source::Aur(p) => parts[1].extend(p.iter().map(String::as_str)),
            Source::Flatpak(id) => parts[2].push(id),
            Source::Component(_) | Source::Plugin { .. } => {}
        }
    }
    // the names went through `plain` when the list was read; what goes to a shell is looked at once more
    if parts.iter().flatten().any(|n| !catalog::plain(n)) {
        return None;
    }
    let commands = ["sudo pacman -S --needed", "yay -S --needed", "flatpak install flathub"];
    let mut script: Vec<String> =
        commands.iter().zip(&parts).filter(|(_, p)| !p.is_empty()).map(|(c, p)| format!("{c} {}", p.join(" "))).collect();
    if script.is_empty() {
        return None;
    }
    if lists_first && !(parts[0].is_empty() && parts[1].is_empty()) {
        script.insert(0, "sudo pacman -Syu".into());
    }
    Some(script.join("; "))
}

/// What pacman would download for `packages`, with everything they need, in bytes; None when it cannot say.
pub fn download(packages: &[String]) -> Option<u64> {
    if packages.is_empty() {
        return Some(0);
    }
    let args = ["-S", "--print", "--needed", "--noconfirm", "--print-format", "%s"];
    let out = std::process::Command::new("pacman").args(args).args(packages).env("LC_ALL", "C").output().ok()?;
    if !out.status.success() {
        return None;
    }
    // a line that is no number is something pacman said beside the list
    Some(String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse::<u64>().ok()).sum())
}

/// "685.2 MB" in bytes.
pub fn bytes(size: &str) -> Option<u64> {
    let size = size.replace('\u{a0}', " ");
    let (n, unit) = size.trim().split_once(' ')?;
    let by = match unit.trim() {
        "bytes" | "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        _ => return None,
    };
    Some((n.replace(',', ".").parse::<f64>().ok()? * by) as u64)
}

pub fn size_words(bytes: u64) -> String {
    match bytes {
        0..=999_999 => "less than 1 MB".into(),
        1_000_000..=999_999_999 => format!("{} MB", (bytes as f64 / 1e6).round()),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

/// The desktop's file window (the FileChooser portal): Ok(None) when nothing was chosen. `save`: the name offered for a new file.
pub fn choose(title: &str, save: Option<&str>) -> Result<Option<PathBuf>, String> {
    use zbus::zvariant::{OwnedValue, Value};
    let unreachable = |_| "The desktop's file window could not be opened.".to_string();
    let conn = zbus::blocking::Connection::session().map_err(unreachable)?;
    let token = format!("agora_list_{}", std::process::id());
    let sender = conn.unique_name().ok_or("No name on the session bus.")?.trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let portal = "org.freedesktop.portal.Desktop";
    let proxy = zbus::blocking::Proxy::new(&conn, portal, request, "org.freedesktop.portal.Request").map_err(unreachable)?;
    let mut answers = proxy.receive_signal("Response").map_err(unreachable)?;
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("filters", Value::from(vec![("Lists of apps", vec![(0u32, "*.json")])]));
    if let Some(name) = save {
        opts.insert("current_name", Value::from(name));
    }
    let method = if save.is_some() { "SaveFile" } else { "OpenFile" };
    let chooser = Some("org.freedesktop.portal.FileChooser");
    conn.call_method(Some(portal), "/org/freedesktop/portal/desktop", chooser, method, &("", title, opts)).map_err(unreachable)?;
    let Some(msg) = answers.next() else { return Ok(None) };
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(|e| e.to_string())?;
    if code != 0 {
        return Ok(None);
    }
    let uris: Vec<String> = results.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok()).unwrap_or_default();
    Ok(yggdrasil_ui::dnd::parse_uri_list(&uris.join("\n")).into_iter().next())
}

#[cfg(test)]
#[path = "carry_tests.rs"]
pub(crate) mod tests;
