//! Installed applications (desktop entries) and the dock's list of pinned apps. An entry whose TryExec program is not installed
//! is not an app here: not in the start menu, its search or the dock. The same holds for one without a command, and for one that a
//! more important folder says is `Hidden`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct App {
    /// The desktop file name without ".desktop" (also the app id a window usually reports).
    /// In a folder below `applications` its folders come first: `wine-Programs-Notes` for wine/Programs/Notes.desktop.
    pub id: String,
    /// In the language of the session, when the entry has it and the panel's font can draw it.
    pub name: String,
    /// Name as the entry has it for every language: what a program may call itself in its notifications.
    pub plain: String,
    pub icon: String,
    pub exec: String,
    /// The folder it starts in (empty: the panel's own).
    pub path: String,
    pub wm_class: String,
    pub no_display: bool,
    /// The desktop entry's Categories (Utility, Network, ...).
    pub categories: Vec<String>,
    /// Terminal=true: a command-line program, started in a terminal.
    pub terminal: bool,
    /// Other words the app is found by, lowercase: its GenericName ("app store") and Keywords ("store", "marketplace").
    pub keywords: Vec<String>,
    /// Where it comes from ("Flatpak"), when another app that is listed has the same name; else empty.
    pub from: String,
    /// Another app that is listed has the same name and starts the same command: this one is not listed beside it.
    pub twin: bool,
}

impl App {
    /// Whether the start menu, its folders and its search list it.
    pub fn listed(&self) -> bool {
        !self.no_display && !self.twin
    }
}

/// What entries are read for: this session.
pub struct Here<'a> {
    /// The names of the desktop, lowercase.
    pub desktops: Vec<String>,
    /// The languages names are wanted in, the best first ("pt_BR", "pt"); none: as the entry has them for every language.
    pub languages: Vec<String>,
    /// Whether the panel's font has every letter of a text: a name that would be boxes is not taken.
    pub draws: &'a dyn Fn(&str) -> bool,
}

impl<'a> Here<'a> {
    pub fn now(draws: &'a dyn Fn(&str) -> bool) -> Here<'a> {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].map(var).into_iter().find(|v| !v.is_empty()).unwrap_or_default();
        Here { desktops: current_desktops(), languages: languages(&var("LANGUAGE"), &locale), draws }
    }
}

/// The languages of a session, the best first, as gettext reads them: `LANGUAGE`'s list and then the locale, each as the keys an
/// entry may have for it ("de_AT.UTF-8@euro": de_AT@euro, de_AT, de@euro, de). None for the locale "C".
fn languages(list: &str, locale: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if matches!(locale.split(['.', '@']).next(), None | Some("" | "C" | "POSIX")) {
        return out;
    }
    for l in list.split(':').chain([locale]).filter(|l| !l.is_empty()) {
        let (l, modifier) = l.split_once('@').map_or((l, ""), |(l, m)| (l, m));
        let l = l.split('.').next().unwrap_or(l);
        let lang = l.split('_').next().unwrap_or(l);
        for l in [l, lang] {
            for m in [modifier, ""] {
                let key = if m.is_empty() { l.to_string() } else { format!("{l}@{m}") };
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
    }
    out
}

/// The desktop's names as programs see them (XDG_CURRENT_DESKTOP, e.g. "Yggdrasil"), lowercase, for OnlyShowIn/NotShowIn.
fn current_desktops() -> Vec<String> {
    let v = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    let mut out: Vec<String> = v.split(':').filter(|s| !s.is_empty()).map(str::to_string).collect();
    if out.is_empty() {
        out.push("yggdrasil".into());
    }
    out
}

/// What a desktop file says.
#[allow(clippy::large_enum_variant)] // held for a moment, one at a time
enum Entry {
    App(App),
    /// `Hidden=true`: whoever wrote it took the app of this id away, wherever else it is.
    Hidden,
    /// Broken, not an app, without a command, or its program (TryExec) is not installed.
    None,
}

/// Parse the `[Desktop Entry]` group of a desktop file.
#[cfg(test)]
pub fn parse_entry(id: &str, text: &str) -> Option<App> {
    parse_entry_for(id, text, &current_desktops())
}

/// `parse_entry` for a given desktop (the names in `desktops`, lowercase).
#[cfg(test)]
pub fn parse_entry_for(id: &str, text: &str, desktops: &[String]) -> Option<App> {
    match read_entry(id, text, &Here { desktops: desktops.to_vec(), languages: vec![], draws: &|_| true }) {
        Entry::App(a) => Some(a),
        _ => None,
    }
}

fn read_entry(id: &str, text: &str, here: &Here) -> Entry {
    let mut app = App { id: id.to_string(), ..Default::default() };
    let mut in_main = false;
    let mut kind_ok = false;
    let mut only_in = String::new();
    let mut not_in = String::new();
    let mut try_exec = String::new();
    // the name in the best language so far, and how good that is
    let mut translated: Option<(usize, String)> = None;
    let words = |v: &str| v.split(';').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim_end(), v.trim_start());
        // Name[de], Keywords[de]: the same in one language
        if let Some((k, lang)) = k.strip_suffix(']').and_then(|k| k.split_once('[')) {
            let Some(rank) = here.languages.iter().position(|l| l == lang) else { continue };
            match k {
                "Name" if !v.is_empty() && translated.as_ref().is_none_or(|(r, _)| rank < *r) && (here.draws)(v) => {
                    translated = Some((rank, v.to_string()));
                }
                "GenericName" | "Keywords" => app.keywords.extend(words(v)),
                _ => {}
            }
            continue;
        }
        match k {
            "Name" => app.name = v.to_string(),
            "Icon" => app.icon = v.to_string(),
            "Exec" => app.exec = v.to_string(),
            "Path" => app.path = unescaped(v),
            "StartupWMClass" => app.wm_class = v.to_string(),
            "NoDisplay" => app.no_display = v == "true",
            "Terminal" => app.terminal = v == "true",
            "Categories" => app.categories = v.split(';').filter(|c| !c.is_empty()).map(str::to_string).collect(),
            "GenericName" | "Keywords" => app.keywords.extend(words(v)),
            "OnlyShowIn" => only_in = v.to_lowercase(),
            "NotShowIn" => not_in = v.to_lowercase(),
            "Hidden" if v == "true" => return Entry::Hidden,
            "Type" => kind_ok = v == "Application",
            "TryExec" => try_exec = v.to_string(),
            _ => {}
        }
    }
    if !kind_ok || app.name.is_empty() || command(&app.exec).is_empty() {
        return Entry::None;
    }
    // TryExec names the program that must be installed for the entry to count (the desktop entry spec): without it, no app
    if !try_exec.is_empty() && !installed(&try_exec) {
        return Entry::None;
    }
    // Apps that are for other desktops (GNOME-only tools, KDE-only settings) are not listed.
    let has = |list: &str| list.split(';').any(|d| here.desktops.iter().any(|x| x == d));
    if (!only_in.is_empty() && !has(&only_in)) || has(&not_in) {
        app.no_display = true;
    }
    app.plain = app.name.clone();
    if let Some((_, name)) = translated {
        // found by the name it has everywhere else too
        app.keywords.push(app.plain.to_lowercase());
        app.name = name;
    }
    Entry::App(app)
}

/// Whether a program is installed: an executable file at `name` when it is a path, else in a folder of PATH.
fn installed(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        return runs(Path::new(name));
    }
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| runs(&d.join(name))))
}

/// The folders apps are listed in, least important first (an app in a later one wins): every XDG_DATA_DIRS entry from the last to
/// the first, Flatpak's exports (the system's, then the user's) where XDG_DATA_DIRS does not name them (a session started before
/// Flatpak was installed), then the user's own (XDG_DATA_HOME).
pub fn app_dirs() -> Vec<PathBuf> {
    let data_dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut dirs: Vec<PathBuf> =
        data_dirs.split(':').filter(|s| !s.is_empty()).rev().map(|d| PathBuf::from(d).join("applications")).collect();
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let mut flatpak = vec![PathBuf::from("/var/lib/flatpak/exports/share/applications")];
    flatpak.extend(home.iter().map(|h| h.join("flatpak/exports/share/applications")));
    for f in flatpak {
        if !dirs.contains(&f) {
            dirs.push(f);
        }
    }
    if let Some(h) = home {
        dirs.push(h.join("applications"));
    }
    dirs.dedup();
    dirs
}

/// `dir` and the folders in it, each with its way from `dir` as an id has it ("wine-Programs-"): Wine sorts its apps into folders.
/// A link that leads back is followed once.
pub fn folders_below(dir: &Path) -> Vec<(PathBuf, String)> {
    use std::os::unix::fs::MetadataExt;
    let mut out: Vec<(PathBuf, String)> = vec![];
    let mut seen = HashSet::new();
    let mut next = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, way)) = next.pop() {
        if !std::fs::metadata(&d).is_ok_and(|m| m.is_dir() && seen.insert((m.dev(), m.ino()))) {
            continue;
        }
        // (a link is not known for a folder without a look at where it leads; a desktop file is never one)
        let inside = std::fs::read_dir(&d).into_iter().flatten().flatten();
        let mut dirs: Vec<PathBuf> = inside
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || (t.is_symlink() && !is_entry(&e.path()))))
            .map(|e| e.path())
            .collect();
        dirs.sort();
        // (the last of them is the next one read)
        next.extend(dirs.into_iter().rev().map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let way = format!("{way}{name}-");
            (p, way)
        }));
        out.push((d, way));
    }
    out
}

fn is_entry(p: &Path) -> bool {
    p.extension().is_some_and(|x| x == "desktop")
}

/// When the app folders last changed (a file added, removed or replaced changes its folder's time): compared to know when to
/// read the apps again, when the folders cannot be watched (the inotify watch limit reached).
pub fn stamp() -> Vec<(PathBuf, Option<std::time::SystemTime>)> {
    let all = app_dirs().into_iter().flat_map(|d| folders_below(&d));
    all.map(|(d, _)| (d.clone(), std::fs::metadata(&d).and_then(|m| m.modified()).ok())).collect()
}

/// The apps of this session, their names in letters that `fonts` can draw.
pub fn load_all(fonts: &crate::paint::Fonts) -> Vec<App> {
    load_from(&app_dirs(), &Here::now(&|t| fonts.can_draw(t)))
}

/// The apps in `dirs` (least important first, as `app_dirs`).
pub fn load_from(dirs: &[PathBuf], here: &Here) -> Vec<App> {
    // from the most important folder on: the first entry of an id counts, also when it only says that the app is hidden
    let mut taken: HashSet<String> = HashSet::new();
    let mut apps: Vec<(App, String)> = vec![];
    for dir in dirs.iter().rev() {
        for (d, way) in folders_below(dir) {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()).collect();
            files.retain(|p| is_entry(p));
            files.sort();
            for p in files {
                let id = format!("{way}{}", p.file_stem().unwrap_or_default().to_string_lossy());
                if taken.contains(&id) {
                    continue;
                }
                match read_entry(&id, &yggdrasil_conf::conffile::text(&p), here) {
                    Entry::App(a) => {
                        let from = source(dir, &way, &a);
                        apps.push((a, from));
                    }
                    Entry::Hidden => {}
                    // a broken one takes nothing away
                    Entry::None => continue,
                }
                taken.insert(id);
            }
        }
    }
    tell_apart(&mut apps);
    apps.into_iter().rev().map(|(a, _)| a).collect()
}

/// Where an app comes from, in a word or two, for a name that two apps have.
fn source(dir: &Path, way: &str, app: &App) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute());
    let below = |p: &str| dir.starts_with(p);
    if dir.ends_with("flatpak/exports/share/applications") {
        "Flatpak"
    } else if below("/var/lib/snapd") {
        "Snap"
    } else if way.starts_with("wine-") {
        "Wine"
    } else if app.exec.contains("steam://rungameid/") {
        "Steam"
    } else if home.is_some_and(|h| dir.starts_with(h)) {
        "this account"
    } else if below("/usr/local") {
        "/usr/local"
    } else {
        "system"
    }
    .into()
}

/// Apps of one name among those that are listed: the ones that start the same command are one, and the others say where they come
/// from. The most important come first.
fn tell_apart(apps: &mut [(App, String)]) {
    let mut names: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
    for (i, (a, _)) in apps.iter().enumerate().filter(|(_, (a, _))| !a.no_display) {
        names.entry(a.name.to_lowercase()).or_default().push(i);
    }
    let commands: Vec<_> = apps.iter().map(|(a, _)| (command(&a.exec), a.terminal)).collect();
    for same in names.into_values().filter(|v| v.len() > 1) {
        let mut kept: Vec<usize> = vec![];
        for i in same {
            if kept.iter().any(|k| commands[*k] == commands[i]) {
                apps[i].0.twin = true;
            } else {
                kept.push(i);
            }
        }
        if kept.len() < 2 {
            continue;
        }
        // the first of these that is another one for each: the source, the program, and the id, which always is
        let program = |i: &usize| {
            let cmd = &commands[*i].0;
            let p = cmd.iter().find(|w| *w != "env" && !w.contains('=')).or(cmd.first());
            p.map(|p| p.rsplit('/').next().unwrap_or(p).to_string()).unwrap_or_default()
        };
        let ways: [Vec<String>; 3] = [
            kept.iter().map(|i| apps[*i].1.clone()).collect(),
            kept.iter().map(program).collect(),
            kept.iter().map(|i| apps[*i].0.id.clone()).collect(),
        ];
        let tells = |w: &Vec<String>| w.iter().collect::<HashSet<_>>().len() == w.len();
        let words = ways.iter().find(|w| tells(w)).unwrap_or(&ways[2]).clone();
        for (i, w) in kept.into_iter().zip(words) {
            apps[i].0.from = w;
        }
    }
}

/// The start menu's folder for an app, from its freedesktop categories (the first kind that fits).
pub fn folder_of(a: &App) -> &'static str {
    // Security first: a security tool is also a Network or System one, and is looked for under Security (LykanOS's tools)
    const MAP: [(&str, &str); 13] = [
        ("Security", "Security"),
        ("Game", "Games"),
        ("AudioVideo", "Multimedia"),
        ("Audio", "Multimedia"),
        ("Video", "Multimedia"),
        ("Graphics", "Graphics"),
        ("Office", "Office"),
        ("Development", "Development"),
        ("Education", "Education"),
        ("Science", "Science"),
        ("Network", "Internet"),
        ("Settings", "Settings"),
        ("System", "System"),
    ];
    for (cat, folder) in MAP {
        if a.categories.iter().any(|c| c == cat) {
            return folder;
        }
    }
    if a.categories.iter().any(|c| c == "Utility") {
        "Accessories"
    } else {
        "Other"
    }
}

/// The apps to list, A to Z, without the ones that hide themselves.
pub fn listed(apps: &[App]) -> Vec<&App> {
    let mut v: Vec<&App> = apps.iter().filter(|a| a.listed()).collect();
    v.sort_by_cached_key(|a| (a.name.to_lowercase(), a.from.to_lowercase()));
    v
}

/// The folders to show: each with its apps A to Z; folders A to Z with "Other" last, empty ones left out.
pub fn folders(apps: &[App]) -> Vec<(&'static str, Vec<&App>)> {
    let mut out: Vec<(&'static str, Vec<&App>)> = vec![];
    for a in listed(apps) {
        let f = folder_of(a);
        match out.iter_mut().find(|(n, _)| *n == f) {
            Some((_, v)) => v.push(a),
            None => out.push((f, vec![a])),
        }
    }
    out.sort_by_key(|(n, _)| (*n == "Other", *n));
    out
}

/// The app that goes with a window's app id; none with a guest's (yggdrasil_conf::guest).
pub fn for_app_id<'a>(apps: &'a [App], app_id: &str) -> Option<&'a App> {
    if app_id.is_empty() || yggdrasil_conf::guest::of(app_id).is_some() {
        return None;
    }
    let lower = app_id.to_lowercase();
    apps.iter()
        .find(|a| a.id == app_id)
        .or_else(|| apps.iter().find(|a| a.id.to_lowercase() == lower))
        .or_else(|| apps.iter().find(|a| !a.wm_class.is_empty() && a.wm_class.to_lowercase() == lower))
        // a running Steam game's window is `steam_app_<id>`; its shortcut (made by Steam) starts steam://rungameid/<id>
        .or_else(|| {
            let n = steam_game(&lower)?;
            let url = format!("steam://rungameid/{n}");
            apps.iter().find(|a| a.icon == format!("steam_icon_{n}") || a.exec.split_whitespace().any(|w| w.trim_matches('"') == url))
        })
        // Proton's own dialogs (shaders being processed, a game's first start) are Steam's
        .or_else(|| (lower == PROTON).then(|| apps.iter().find(|a| a.id == "steam")).flatten())
}

/// The X11 class of Proton's own dialogs.
const PROTON: &str = "steam_proton";

/// The game number of a Steam game's window (`steam_app_242760`), if it is one.
pub fn steam_game(app_id: &str) -> Option<&str> {
    let n = app_id.strip_prefix("steam_app_").or_else(|| app_id.strip_prefix("STEAM_APP_"))?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(n)
}

/// The Steam game a program belongs to, from its environment (`/proc/<pid>/environ`: NUL-separated `KEY=value`): Steam
/// starts every game, native or under Proton, with `SteamAppId` set to its number. A native game names its window after
/// itself (often its program's name), not `steam_app_<id>`, so this is how its window finds Steam's shortcut and icon.
/// Only that one variable is looked at; nothing else is kept.
pub fn steam_game_in(environ: &[u8]) -> Option<String> {
    let v = environ.split(|b| *b == 0).find_map(|kv| kv.strip_prefix(b"SteamAppId="))?;
    (!v.is_empty() && v != b"0" && v.iter().all(u8::is_ascii_digit)).then(|| String::from_utf8_lossy(v).into_owned())
}

/// The icon for a window no desktop entry matches: a Steam game's own icon (Steam saves `steam_icon_<id>` in the icon theme
/// folder whether or not it made a shortcut), otherwise the app id itself (icon themes name many icons after it).
pub fn fallback_icon(app_id: &str) -> String {
    match steam_game(app_id) {
        Some(n) => format!("steam_icon_{n}"),
        // Proton's dialogs, where Steam has no desktop entry: Steam's icon all the same
        None if app_id.eq_ignore_ascii_case(PROTON) => "steam".into(),
        None => app_id.to_string(),
    }
}

/// A value of a desktop file with its escapes undone (`\s`, `\n`, `\t`, `\r`, `\\`); a backslash before anything else stays.
fn unescaped(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        let to = match (c, chars.peek()) {
            ('\\', Some('\\')) => '\\',
            ('\\', Some('s')) => ' ',
            ('\\', Some('n')) => '\n',
            ('\\', Some('t')) => '\t',
            ('\\', Some('r')) => '\r',
            _ => {
                out.push(c);
                continue;
            }
        };
        chars.next();
        out.push(to);
    }
    out
}

/// The command from an Exec line with the field codes (%u, %F ...) removed. Its backslashes count twice, once for the file and once
/// for the line: Wine writes `C:\\\\Start\\ Menu` for `C:\Start Menu`.
pub fn command(exec: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote = false;
    let exec = unescaped(exec);
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => quote = !quote,
            '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            '%' => {
                if let Some(n) = chars.peek().copied() {
                    chars.next();
                    if n == '%' {
                        cur.push('%');
                    }
                }
            }
            c if c.is_whitespace() && !quote => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The operating system's app launcher (its apps integration's `launch`), read once.
fn launcher() -> Option<Vec<String>> {
    static LAUNCH: std::sync::OnceLock<Option<Vec<String>>> = std::sync::OnceLock::new();
    LAUNCH.get_or_init(|| crate::addons::integration("apps").and_then(|i| i.command("launch"))).clone()
}

/// Starts an app, without waiting for anything.
pub fn launch(app: &App) {
    // Through the operating system's launcher when it has one (its apps integration): the app then runs with the OS's per-app rules
    // (network, sandbox) and is counted for Settings > Apps. Whether it did it is known once it ends: waited for on a thread.
    let by_the_system = launcher().filter(|_| !app.id.is_empty());
    let app = app.clone();
    let _ = std::thread::Builder::new().name("launch".into()).spawn(move || {
        let done = by_the_system.is_some_and(|cmd| {
            let mut c = std::process::Command::new(&cmd[0]);
            c.args(&cmd[1..]).arg(&app.id);
            c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            c.status().is_ok_and(|s| s.success())
        });
        if !done {
            start(&app);
        }
    });
}

/// Starts an app's own command.
fn start(app: &App) {
    let mut cmd = command(&app.exec);
    if app.terminal {
        match in_terminal(&cmd, std::env::var("TERMINAL").ok().as_deref(), &on_path) {
            Some(c) => cmd = c,
            None => return,
        }
    }
    let Some((prog, args)) = cmd.split_first() else { return };
    let mut c = std::process::Command::new("setsid");
    c.arg("-f").arg(prog).args(args);
    if Path::new(&app.path).is_dir() {
        c.current_dir(&app.path);
    }
    crate::started::start(c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()));
}

/// Terminals a command-line app can be started in: (program, the arguments that come before the command), as Minos knows them.
const TERMINALS: [(&str, &[&str]); 7] = [
    ("ghostty", &["-e"]),
    ("foot", &[]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("konsole", &["-e"]),
    ("gnome-terminal", &["--"]),
    ("xterm", &["-e"]),
];

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// A command-line app's command in a terminal (`$TERMINAL` when it is a known one, else the first installed), with the user's
/// shell open there afterwards: a tool started from the menu (nmap, sqlmap) prints its help and waits to be used. The command is
/// arguments to sh, never script text. None when no terminal is installed.
pub fn in_terminal(cmd: &[String], terminal_env: Option<&str>, installed: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    if cmd.is_empty() {
        return None;
    }
    let preferred = terminal_env.and_then(|t| TERMINALS.iter().find(|(name, _)| *name == t)).filter(|(name, _)| installed(name));
    let (term, before) = preferred.or_else(|| TERMINALS.iter().find(|(name, _)| installed(name)))?;
    let mut out: Vec<String> = std::iter::once(term.to_string()).chain(before.iter().map(|s| s.to_string())).collect();
    out.extend(["sh", "-c", "\"$@\"; echo; exec \"${SHELL:-/bin/sh}\"", "sh"].map(String::from));
    out.extend(cmd.iter().cloned());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_sorted_into_folders() {
        let mk = |name: &str, cats: &str| App {
            id: name.into(),
            name: name.into(),
            categories: cats.split(';').filter(|c| !c.is_empty()).map(str::to_string).collect(),
            ..Default::default()
        };
        let apps = vec![
            mk("Zed", "Development;TextEditor;"),
            mk("Browser", "Network;WebBrowser;"),
            mk("Amp", "AudioVideo;Audio;"),
            mk("Calc", "Utility;"),
            mk("Mystery", ""),
            mk("Chess", "Game;BoardGame;"),
        ];
        let f = folders(&apps);
        let names: Vec<&str> = f.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["Accessories", "Development", "Games", "Internet", "Multimedia", "Other"]);
        assert_eq!(folder_of(&apps[2]), "Multimedia");
        assert_eq!(folder_of(&mk("nmap", "Network;Security;")), "Security", "a security tool is under Security, not Internet");
        let t = "[Desktop Entry]\nType=Application\nName=nmap\nExec=nmap\nTerminal=true\nCategories=Network;Security;\n";
        let a = parse_entry("sarina-nmap", t).unwrap();
        assert!(a.terminal && !mk("Zed", "").terminal);
        let mut hidden = mk("Hidden", "Utility;");
        hidden.no_display = true;
        assert!(folders(&[hidden]).is_empty());
    }

    #[test]
    fn parses_a_desktop_entry() {
        let t = "[Desktop Entry]\nType=Application\nName=Minos\nIcon=minos\nExec=minos %U\nStartupWMClass=minos\n[Desktop Action x]\nName=Other\n";
        let a = parse_entry("minos", t).unwrap();
        assert_eq!((a.name.as_str(), a.icon.as_str(), a.exec.as_str()), ("Minos", "minos", "minos %U"));
        let gnome = "[Desktop Entry]
Type=Application
Name=G
Exec=x
OnlyShowIn=GNOME;
";
        let not_kde = "[Desktop Entry]
Type=Application
Name=N
Exec=x
NotShowIn=KDE;GNOME;
";
        let both = "[Desktop Entry]
Type=Application
Name=B
Exec=x
OnlyShowIn=KDE;GNOME;
";
        let kde = ["kde".to_string()];
        assert!(parse_entry_for("g", gnome, &kde).unwrap().no_display);
        assert!(parse_entry_for("n", not_kde, &kde).unwrap().no_display);
        assert!(!parse_entry_for("b", both, &kde).unwrap().no_display);
        // in Yggdrasil's own session a KDE-only or GNOME-only entry is not listed
        let ygg = ["yggdrasil".to_string()];
        assert!(parse_entry_for("b", both, &ygg).unwrap().no_display);
        assert!(!parse_entry_for("n", not_kde, &ygg).unwrap().no_display);
        assert!(parse_entry("h", "[Desktop Entry]\nType=Application\nName=H\nHidden=true\n").is_none());
        assert!(parse_entry("l", "[Desktop Entry]\nType=Link\nName=L\n").is_none());
    }

    #[test]
    fn an_entry_whose_try_exec_is_not_installed_is_not_an_app() {
        let entry = |t: &str| format!("[Desktop Entry]\nType=Application\nName=A\nExec=a\nTryExec={t}\n");
        assert!(parse_entry("a", &entry("/bin/sh")).is_some());
        assert!(parse_entry("a", &entry("sh")).is_some(), "a name is looked for in PATH");
        assert!(parse_entry("a", &entry("/nonexistent/ygg-app")).is_none());
        assert!(parse_entry("a", &entry("ygg-no-such-program")).is_none());
        assert!(parse_entry("a", &entry("/etc/passwd")).is_none(), "a file that cannot be run");
    }

    #[test]
    fn exec_field_codes_are_removed() {
        assert_eq!(command("vivaldi-stable %U"), vec!["vivaldi-stable"]);
        let cmd = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let only = |names: &'static [&'static str]| move |p: &str| names.contains(&p);
        assert_eq!(
            in_terminal(&cmd(&["nmap"]), None, &only(&["ghostty", "xterm"])).unwrap(),
            cmd(&["ghostty", "-e", "sh", "-c", "\"$@\"; echo; exec \"${SHELL:-/bin/sh}\"", "sh", "nmap"])
        );
        assert_eq!(
            in_terminal(&cmd(&["nmap", "-h"]), Some("xterm"), &only(&["ghostty", "xterm"])).unwrap()[..2],
            cmd(&["xterm", "-e"])[..]
        );
        assert_eq!(
            in_terminal(&cmd(&["htop"]), Some("weird-term"), &only(&["foot"])).unwrap()[0],
            "foot",
            "an unknown $TERMINAL is passed over"
        );
        assert!(in_terminal(&cmd(&["nmap"]), None, &only(&[])).is_none(), "no terminal installed");
        assert!(in_terminal(&[], None, &only(&["ghostty"])).is_none());
        assert_eq!(command("env FOO=1 \"/opt/my app/run\" --flag %f"), vec!["env", "FOO=1", "/opt/my app/run", "--flag"]);
        assert_eq!(command("sh -c 'echo 100%%'"), vec!["sh", "-c", "'echo", "100%'"]);
    }

    /// Made-up folders of apps, gone when dropped.
    struct Folders(PathBuf);

    impl Folders {
        fn new(name: &str) -> Folders {
            let p = std::env::temp_dir().join(format!("ygg-panel-apps-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Folders(p)
        }
        fn put(&self, at: &str, text: &str) {
            let p = self.0.join(at);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        fn load(&self, dirs: &[&str], languages: &[&str], draws: &dyn Fn(&str) -> bool) -> Vec<App> {
            let dirs: Vec<PathBuf> = dirs.iter().map(|d| self.0.join(d)).collect();
            let languages = languages.iter().map(|l| l.to_string()).collect();
            load_from(&dirs, &Here { desktops: vec!["yggdrasil".into()], languages, draws })
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn app(name: &str, more: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\n{more}\n")
    }

    /// The names that are listed, with where each comes from.
    fn names(apps: &[App]) -> Vec<String> {
        listed(apps).iter().map(|a| if a.from.is_empty() { a.name.clone() } else { format!("{} ({})", a.name, a.from) }).collect()
    }

    #[test]
    fn the_list_holds_what_the_folders_say() {
        let f = Folders::new("list");
        f.put("sys/hidden.desktop", &app("Hidden by me", "Exec=a"));
        f.put("own/hidden.desktop", "[Desktop Entry]\nHidden=true\n");
        f.put("sys/changed.desktop", &app("The system's", "Exec=b"));
        f.put("own/changed.desktop", &app("Mine", "Exec=b"));
        // a broken file of mine takes the system's away as little as one that starts nothing
        f.put("sys/whole.desktop", &app("Whole", "Exec=c"));
        f.put("own/whole.desktop", "\u{0}\u{1}[Desk");
        f.put("sys/whole2.desktop", &app("Whole too", "Exec=c2"));
        f.put("own/whole2.desktop", &app("Starts nothing", ""));
        f.put("sys/empty.desktop", &app("Empty command", "Exec=  "));
        f.put("sys/codes.desktop", &app("Codes alone", "Exec=%U"));
        f.put("sys/spaces.desktop", "[Desktop Entry]\nType = Application\nName = Spaces\nExec = d\n");
        std::fs::write(f.0.join("sys/latin.desktop"), b"[Desktop Entry]\nType=Application\nName=Latin\nComment=\xe4\nExec=e\n").unwrap();
        // Wine's folders, a pipe, and a link that leads back
        f.put("own/wine/Programs/Notes/Notes.desktop", &app("Notes", "Exec=wine n"));
        f.put("sys/wine-Programs-Notes-Notes.desktop", &app("The same id", "Exec=f"));
        std::os::unix::fs::symlink(f.0.join("own"), f.0.join("own/wine/again")).unwrap();
        let pipe = std::ffi::CString::new(f.0.join("sys/pipe.desktop").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);

        let apps = f.load(&["sys", "own", "not there"], &[], &|_| true);
        assert_eq!(names(&apps), ["Latin", "Mine", "Notes", "Spaces", "Whole", "Whole too"]);
        let notes: Vec<_> = apps.iter().filter(|a| a.name == "Notes").map(|a| a.id.as_str()).collect();
        assert_eq!(notes, ["wine-Programs-Notes-Notes"], "found once, not once more by the way of the link");
    }

    #[test]
    fn two_apps_of_one_name_are_both_there_and_one_app_is_there_once() {
        let f = Folders::new("names");
        let flatpak = "flatpak/exports/share/applications";
        f.put("sys/files.desktop", &app("Files", "Exec=files %U"));
        f.put(&format!("{flatpak}/org.example.Files.desktop"), &app("Files", "Exec=flatpak run org.example.Files"));
        // one app with two entries: the more important one
        f.put("sys/web.desktop", &app("Web", "Exec=web %U"));
        f.put("own/web-again.desktop", &app("Web", "Exec=web"));
        // the same source: the programs tell them apart, and where these are the same the ids do
        f.put("sys/a.desktop", &app("Term", "Exec=env A=1 /usr/bin/foot"));
        f.put("sys/b.desktop", &app("Term", "Exec=kitty"));
        f.put("sys/c.desktop", &app("Play", "Exec=play one"));
        f.put("sys/d.desktop", &app("Play", "Exec=play two"));
        // one that is not listed is no other app
        f.put("sys/e.desktop", &app("Alone", "Exec=e"));
        f.put("sys/g.desktop", &app("Alone", "Exec=g\nNoDisplay=true"));
        let apps = f.load(&["sys", flatpak, "own"], &[], &|_| true);
        let want = ["Alone", "Files (Flatpak)", "Files (system)", "Play (c)", "Play (d)", "Term (foot)", "Term (kitty)", "Web"];
        assert_eq!(names(&apps), want);
        let web: Vec<_> = listed(&apps).into_iter().filter(|a| a.name == "Web").map(|a| a.id.as_str()).collect();
        assert_eq!(web, ["web-again"]);
        assert!(for_app_id(&apps, "web").is_some(), "its windows still find it");
        assert_eq!(folders(&apps).iter().map(|(_, v)| v.len()).sum::<usize>(), want.len());
    }

    #[test]
    fn a_name_is_in_the_language_of_the_session() {
        assert_eq!(languages("", "pt_BR.UTF-8"), ["pt_BR", "pt"]);
        assert_eq!(languages("", "sr_RS.UTF-8@latin"), ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]);
        assert_eq!(languages("de_AT:fr", "en_US.UTF-8"), ["de_AT", "de", "fr", "en_US", "en"]);
        for c in ["", "C", "C.UTF-8", "POSIX"] {
            assert!(languages("de", c).is_empty(), "{c:?}");
        }
        let f = Folders::new("language");
        let text =
            "Name[pt]=Ficheiros\nName[pt_BR]=Arquivos\nName[ja]=ファイル\nName[fr]=\nKeywords=folder;\nKeywords[pt]=pasta;\nExec=files";
        f.put("sys/files.desktop", &app("Files", text));
        let latin = |t: &str| t.chars().all(|c| (c as u32) < 0x250);
        let of = |l: &[&str]| f.load(&["sys"], l, &latin).remove(0);
        assert_eq!(of(&["pt_BR", "pt"]).name, "Arquivos");
        assert_eq!(of(&["pt_PT", "pt"]).name, "Ficheiros");
        assert_eq!(of(&["ja"]).name, "Files", "no boxes");
        assert_eq!(of(&["ja", "pt"]).name, "Ficheiros");
        assert_eq!(of(&["fr"]).name, "Files");
        assert_eq!(of(&[]).name, "Files");
        let a = of(&["pt"]);
        assert_eq!(a.plain, "Files");
        assert_eq!(a.keywords, ["folder", "pasta", "files"], "found by its words in both languages");
    }

    #[test]
    fn what_wine_writes_starts_what_it_means() {
        let line = r#"env WINEPREFIX="/home/me/.wine" wine C:\\\\ProgramData\\\\Start\\ Menu\\\\Notes.lnk"#;
        let want = ["env", "WINEPREFIX=/home/me/.wine", "wine", r"C:\ProgramData\Start Menu\Notes.lnk"];
        assert_eq!(command(line), want);
        assert_eq!(command(r#"sh -c "echo \\"a b\\" \\$HOME""#), ["sh", "-c", r#"echo "a b" $HOME"#]);
        assert_eq!(command(r"/opt/one\ app/run a\sb"), ["/opt/one app/run", "a", "b"]);
        let Entry::App(a) = read_entry(
            "n",
            &app(
                "N",
                r"Exec=n
Path=/home/me/.wine/dosdevices/c:/Program\sFiles",
            ),
            &Here { desktops: vec![], languages: vec![], draws: &|_| true },
        ) else {
            panic!()
        };
        assert_eq!(a.path, "/home/me/.wine/dosdevices/c:/Program Files");
    }

    #[test]
    fn windows_match_apps_by_id_or_class() {
        let apps = vec![
            App { id: "org.kde.konsole".into(), name: "Konsole".into(), ..Default::default() },
            App { id: "vivaldi-stable".into(), name: "Vivaldi".into(), wm_class: "Vivaldi-stable".into(), ..Default::default() },
        ];
        assert_eq!(for_app_id(&apps, "org.kde.konsole").unwrap().name, "Konsole");
        assert_eq!(for_app_id(&apps, "vivaldi-stable").unwrap().name, "Vivaldi");
        assert_eq!(for_app_id(&apps, "VIVALDI-STABLE").unwrap().name, "Vivaldi");
        assert!(for_app_id(&apps, "nope").is_none());
        // a Steam game's window finds the shortcut Steam made for it, by its number (not by a longer number that starts the same)
        let games = vec![
            App {
                id: "The Forest".into(),
                name: "The Forest".into(),
                exec: "steam steam://rungameid/242760".into(),
                icon: "steam_icon_242760".into(),
                ..Default::default()
            },
            App {
                id: "Other".into(),
                name: "Other".into(),
                exec: "steam steam://rungameid/24276".into(),
                icon: "x".into(),
                ..Default::default()
            },
        ];
        assert_eq!(for_app_id(&games, "steam_app_242760").unwrap().name, "The Forest");
        assert_eq!(for_app_id(&games, "steam_app_24276").unwrap().name, "Other");
        assert!(for_app_id(&games, "steam_app_1").is_none());
        // Proton's dialogs go with Steam's entry when there is one
        assert!(for_app_id(&games, "steam_proton").is_none(), "no Steam entry: none");
        let with_steam: Vec<App> = games
            .iter()
            .cloned()
            .chain([App { id: "steam".into(), name: "Steam".into(), icon: "steam".into(), ..Default::default() }])
            .collect();
        assert_eq!(for_app_id(&with_steam, "steam_proton").unwrap().name, "Steam");
        assert_eq!(fallback_icon("steam_app_1"), "steam_icon_1");
        assert_eq!(fallback_icon("steam_proton"), "steam", "Proton's dialogs: Steam's icon");
        assert_eq!(fallback_icon("steam_app_x"), "steam_app_x");
        assert_eq!(fallback_icon("xterm"), "xterm");
        assert!(for_app_id(&apps, "").is_none());
        assert!(for_app_id(&apps, "guest/lab/green").is_none(), "a guest of Limbo's");
    }

    #[test]
    fn a_native_steam_game_is_known_by_the_number_steam_started_it_with() {
        let env = b"HOME=/home/someone\0SteamGameId=242760\0SteamAppId=242760\0SDL_VIDEODRIVER=x11\0";
        assert_eq!(steam_game_in(env).as_deref(), Some("242760"));
        // a shortcut to a program that is not a Steam game (SteamAppId=0), or none set at all
        assert_eq!(steam_game_in(b"SteamAppId=0\0SteamGameId=12345678901234567890\0"), None);
        assert_eq!(steam_game_in(b"PATH=/usr/bin\0"), None);
        assert_eq!(steam_game_in(b"SteamAppId=\0"), None);
        assert_eq!(steam_game_in(b"SteamAppId=12x\0"), None);
        // the name has to be the whole key, not the end of a longer one
        assert_eq!(steam_game_in(b"NotSteamAppId=5\0"), None);
        assert_eq!(steam_game_in(b""), None);
    }
}
