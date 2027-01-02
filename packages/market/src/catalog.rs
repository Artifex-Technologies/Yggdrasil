//! What the Marketplace lists and where it comes from: the operating system's own catalog (reviewed; declared in its `packages`
//! integration, see Yggdrasil's docs/INTEGRATIONS.md), repositories the user adds (a catalog file, or Omarchy's plugin registry), and
//! what is installed. Nothing here installs anything by itself;
//! `install_script` and `remove_script` build the command that runs in a terminal, where the password prompt and the output are visible.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use crate::holes;
use serde_json::{json, Value};
use yggdrasil_conf::integrations::{self, Integration};

use crate::install::{self, Op};

/// The operating system's `packages` integration, if it has one.
fn os() -> Option<&'static Integration> {
    static OS: std::sync::OnceLock<Option<Integration>> = std::sync::OnceLock::new();
    OS.get_or_init(|| integrations::first("packages")).as_ref()
}

/// Whose reviewed catalog this is ("Reviewed by ..."): the integration's `name`, else the system's name from /etc/os-release.
pub fn os_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        os().and_then(|i| i.get("name")).map(str::to_string).or_else(|| os_release("NAME")).unwrap_or_else(|| "this system".into())
    })
}

/// What the system calls itself (NAME in /etc/os-release), for what is new in it; without one, whose catalog this is.
pub fn system_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| os_release("NAME").unwrap_or_else(|| os_name().to_string()))
}

/// The operating system's own catalog file (its text), if it declares one.
pub fn os_catalog() -> Option<String> {
    std::fs::read_to_string(os()?.path("catalog")?).ok()
}

/// Who an app is from, as shown on its page: its publisher, or whose catalog it is in when none is named.
pub fn publisher_of(e: &Entry) -> &str {
    if e.publisher.is_empty() {
        &e.from
    } else {
        &e.publisher
    }
}

/// The apps of one publisher (by `publisher_of`, however the name is typed) among the listed ones (`listed`), in the
/// catalog's order.
pub fn by_publisher(apps: &[Entry], list: &[usize], publisher: &str) -> Vec<usize> {
    let want = publisher.trim().to_lowercase();
    list.iter().copied().filter(|&i| publisher_of(&apps[i]).trim().to_lowercase() == want).collect()
}

/// A mark of the operating system's catalog as it is on disk now (0 without one): it changes when an update replaces the file,
/// which is when the list of apps is read again.
pub fn os_catalog_mark() -> u64 {
    text_mark(&os_catalog().unwrap_or_default())
}

fn text_mark(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    if text.is_empty() {
        0
    } else {
        h.finish() | 1
    }
}

/// The program that installs and removes the operating system's optional components (`install ID` / `remove ID`), if any.
pub fn component_command() -> Option<Vec<String>> {
    os()?.command("component")
}

fn os_release(key: &str) -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('=').map(|v| v.trim().trim_matches('"').to_string()))
        .filter(|v| !v.is_empty())
}

/// The system's id (ID in /etc/os-release), which its own package repository has for a name.
pub fn system_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| os_release("ID").unwrap_or_default())
}

/// Which edition of the OS this is: the integration's `edition`, else ID from /etc/os-release (AGORA_EDITION tries another). Apps a
/// catalog marks for some editions only are not listed in the others.
pub fn edition() -> String {
    if let Ok(e) = std::env::var("AGORA_EDITION") {
        return e.to_lowercase();
    }
    os().and_then(|i| i.get("edition")).map(str::to_string).or_else(|| os_release("ID")).unwrap_or_default().to_lowercase()
}

/// The apps of `catalog` that this edition lists. An add-on goes with its parent: one whose `addon_of` names no entry of
/// this edition (or names another add-on, or itself) is not listed either, so nothing outside this catalog can stand in as
/// its parent.
pub fn for_edition(mut c: Catalog, edition: &str) -> Catalog {
    c.apps.retain(|a| a.editions.is_empty() || a.editions.iter().any(|e| e == edition));
    let parents: HashSet<String> = c.apps.iter().filter(|a| a.addon_of.is_empty()).map(|a| a.id.clone()).collect();
    c.apps.retain(|a| a.addon_of.is_empty() || parents.contains(&a.addon_of));
    c
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Packages from the Arch repositories.
    Pacman(Vec<String>),
    /// Packages built from the AUR with yay.
    Aur(Vec<String>),
    Flatpak(String),
    /// One of the operating system's optional components (its `component` command).
    Component(String),
    /// An Omarchy shell plugin: listed, not installable here yet.
    Plugin {
        repo: String,
    },
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub description: String,
    /// Create, Work, Play, Develop, Security, Internet, Utilities, Plugins ...
    pub category: String,
    pub subcategory: String,
    pub source: Source,
    pub icon: String,
    /// Looked at by the operating system's makers (only in its own catalog).
    pub reviewed: bool,
    pub note: String,
    /// What to know before it is installed ("It reports how you use it to ..."): shown on its page, and asked about before every
    /// first install (`caution_dialog`); empty: nothing. Only from the operating system's catalog.
    pub caution: String,
    pub tags: Vec<String>,
    /// The catalog this came from.
    pub from: String,
    /// Who makes the app ("Proton AG"), from the operating system's catalog; empty: not said (`publisher_of` then names the
    /// catalog). A catalog someone added cannot name one: it could claim another maker's name.
    pub publisher: String,
    pub launch: String,
    /// AppStream ids (only in the operating system's catalog): the app's own, and its Flathub one.
    pub appstream: String,
    pub flathub: String,
    /// Which editions of the OS list it (os-release IDs); empty means all of them.
    pub editions: Vec<String>,
    /// Part of the base system: it is listed (and can be reinstalled) but not removed from here.
    pub preinstalled: bool,
    /// Where the (open) source code is, if it is public: shown as a link on the app's page.
    pub repo: String,
    /// A logo from Liki's brand set (Simple Icons) for an app with no icon of its own, by its name there ("docker"); only from the
    /// operating system's catalog.
    pub logo: String,
    /// The app's icon on the web (https; best pinned to a commit), for an app whose icon is neither on this computer nor on Flathub:
    /// fetched only with the online switch on and kept only if it is a PNG or SVG (vendor.rs); only from the operating system's catalog.
    pub icon_url: String,
    /// Other entries (by id) worth having with this one, shown on its page as "Recommended with ..." (Steam: controller support);
    /// only from the operating system's catalog.
    pub recommends: Vec<String>,
    /// The entry (by id) this one is an add-on of; empty: not an add-on. An add-on is listed only while its parent's own
    /// package is installed (`shown`), and then on the parent's page under "Add-ons"; only from the operating system's
    /// catalog.
    pub addon_of: String,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub apps: Vec<Entry>,
    /// (id, tagline, kicker)
    pub featured: Vec<(String, String, String)>,
    /// A colour chosen for an app's tile on Discover (otherwise one is made from its name): id -> (r, g, b).
    pub tile_colors: std::collections::HashMap<String, (u8, u8, u8)>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// Whether a package's or an app's name is a plain one. Such names go to a shell: refuse anything else. And to pacman, yay and
/// flatpak, which read a name that starts with "-" as an option: "--noconfirm" among an entry's packages would answer the very
/// prompts the terminal is there to show (no package, Flatpak or component is named like that).
pub fn plain(x: &str) -> bool {
    !x.is_empty() && !x.starts_with('-') && x.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+@".contains(c))
}

/// Read a catalog file. `trusted` (the operating system's own catalog only) allows reviewed entries and components.
pub fn parse_catalog(text: &str, from: &str, trusted: bool) -> Result<Catalog, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not a catalog: {e}"))?;
    let list = v.get("apps").and_then(|a| a.as_array()).ok_or("no \"apps\" list in this file")?;
    let mut apps = vec![];
    for a in list {
        let src = a.get("source").cloned().unwrap_or(Value::Null);
        let source = match src.get("type").and_then(|t| t.as_str()) {
            Some("pacman") => Source::Pacman(strings(&src["packages"])),
            Some("aur") => Source::Aur(strings(&src["packages"])),
            Some("flatpak") => Source::Flatpak(s(&src, "app")),
            // components exist only in the operating system's own catalog, and only when it says how to install them
            Some("component") if trusted && component_command().is_some() => Source::Component(s(&src, "id")),
            _ => continue,
        };
        let id = s(a, "id");
        let name = s(a, "name");
        if id.is_empty() || name.is_empty() {
            continue;
        }
        // the launch (else the id) goes to gtk-launch on Open and names a .desktop file: plain names too (YGG-404)
        let launch = s(a, "launch");
        if !plain(&id) || !(launch.is_empty() || plain(&launch)) {
            continue;
        }
        let ok = match &source {
            Source::Pacman(p) | Source::Aur(p) => !p.is_empty() && p.iter().all(|x| plain(x)),
            Source::Flatpak(x) | Source::Component(x) => plain(x),
            Source::Plugin { .. } => false,
        };
        if !ok {
            continue;
        }
        apps.push(Entry {
            icon: if s(a, "icon").is_empty() { id.clone() } else { s(a, "icon") },
            subtitle: s(a, "subtitle"),
            description: s(a, "description"),
            category: if s(a, "category").is_empty() { "Other".into() } else { s(a, "category") },
            subcategory: s(a, "subcategory"),
            reviewed: trusted && a.get("reviewed").and_then(|r| r.as_bool()).unwrap_or(false),
            note: s(a, "note"),
            caution: if trusted { s(a, "caution") } else { String::new() },
            tags: strings(&a["tags"]),
            from: from.to_string(),
            publisher: if trusted { s(a, "publisher") } else { String::new() },
            launch,
            editions: if trusted { strings(&a["editions"]) } else { vec![] },
            repo: if trusted && s(a, "repo").starts_with("https://") { s(a, "repo") } else { String::new() },
            preinstalled: trusted && a.get("preinstalled").and_then(|p| p.as_bool()).unwrap_or(false),
            appstream: if trusted { s(a, "appstream") } else { String::new() },
            flathub: if trusted { s(a, "flathub") } else { String::new() },
            logo: if trusted { s(a, "logo") } else { String::new() },
            icon_url: Some(s(a, "icon_url")).filter(|u| trusted && crate::vendor::fetchable(u)).unwrap_or_default(),
            recommends: if trusted { strings(&a["recommends"]) } else { vec![] },
            addon_of: if trusted { s(a, "addon_of") } else { String::new() },
            id,
            name,
            source,
        });
    }
    let featured = v
        .get("featured")
        .and_then(|f| f.as_array())
        .map(|f| f.iter().map(|x| (s(x, "id"), s(x, "tagline"), s(x, "kicker"))).collect())
        .unwrap_or_default();
    let mut tile_colors = std::collections::HashMap::new();
    if let Some(o) = v.get("tile_colors").and_then(|t| t.as_object()) {
        for (k, c) in o {
            let Some(h) = c.as_str().and_then(|c| c.strip_prefix('#')).filter(|h| h.len() == 6) else { continue };
            let part = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
            if let (Some(r), Some(g), Some(b)) = (part(0), part(2), part(4)) {
                tile_colors.insert(k.clone(), (r, g, b));
            }
        }
    }
    Ok(Catalog { apps, featured, tile_colors })
}

/// Omarchy's marketplace registry: a long list of plugin repositories. Listed for browsing; each is unreviewed and runs
/// unsandboxed in Omarchy's own shell, so there is no install button until a sandboxed host exists.
pub fn parse_omarchy(text: &str, from: &str) -> Result<Catalog, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not an Omarchy registry: {e}"))?;
    let sources = v.get("sources").and_then(|a| a.as_array()).ok_or("no \"sources\" list in this file")?;
    let mut apps = vec![];
    for src in sources {
        let repo = s(src, "repo");
        let caps = src.get("automatedSecurityBaseline").map(|b| strings(&b["capabilities"])).unwrap_or_default();
        let plugins = src.get("plugins").and_then(|p| p.as_object());
        let Some(plugins) = plugins else { continue };
        for (pid, p) in plugins {
            let tags = strings(&p["tags"]);
            let cat = s(p, "category");
            let games = tags.iter().any(|t| t == "games");
            let name = pid.rsplit('.').next().unwrap_or(pid).replace(['-', '_'], " ");
            let mut note = String::from(
                "An Omarchy shell plugin (QML for Quickshell). It runs in Omarchy's shell with your account's \
                                         permissions and without a sandbox. The registry checks it with a pattern scan, not an audit.",
            );
            if !caps.is_empty() {
                note.push_str(&format!(" Flagged capabilities: {}.", caps.join(", ")));
            }
            apps.push(Entry {
                id: pid.clone(),
                name,
                subtitle: {
                    let owner = pid.rsplit_once('.').map(|x| x.0).unwrap_or("");
                    let base = if cat.is_empty() { "Omarchy plugin".to_string() } else { format!("Omarchy plugin: {cat}") };
                    if owner.is_empty() {
                        base
                    } else {
                        format!("{base}  \u{b7}  {owner}")
                    }
                },
                description: format!(
                    "{} Source: {repo}",
                    if tags.is_empty() { String::new() } else { format!("Tags: {}.", tags.join(", ")) }
                ),
                category: if games { "Play".into() } else { "Plugins".into() },
                subcategory: if games {
                    "Plugin games".into()
                } else if cat.is_empty() {
                    "Other".into()
                } else {
                    cat
                },
                source: Source::Plugin { repo: repo.clone() },
                icon: String::new(),
                reviewed: false,
                note,
                tags,
                from: from.to_string(),
                publisher: String::new(),
                launch: String::new(),
                appstream: String::new(),
                flathub: String::new(),
                editions: vec![],
                preinstalled: false,
                repo: String::new(),
                logo: String::new(),
                icon_url: String::new(),
                recommends: vec![],
                addon_of: String::new(),
                caution: String::new(),
            });
        }
    }
    Ok(Catalog { apps, featured: vec![], tile_colors: Default::default() })
}

// ------------------------------------------------------------------ repositories the user added

#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    pub name: String,
    pub url: String,
    /// "catalog" (a catalog file) or "omarchy" (the plugin registry)
    pub kind: String,
    pub enabled: bool,
}

pub const OMARCHY_URL: &str = "https://raw.githubusercontent.com/omacom/omarchy-plugin-marketplace/main/registry.json";

fn config_dir() -> PathBuf {
    yggdrasil_conf::dirs::config().join("market")
}

fn cache_dir() -> PathBuf {
    yggdrasil_conf::dirs::cache().join("market")
}

pub fn load_repos() -> Vec<Repo> {
    let text = std::fs::read_to_string(config_dir().join("repos.json")).unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|r| Repo {
                    name: s(r, "name"),
                    url: s(r, "url"),
                    kind: if s(r, "kind") == "omarchy" { "omarchy".into() } else { "catalog".into() },
                    enabled: r.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true),
                })
                .filter(|r| r.url.starts_with("https://"))
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_repos(repos: &[Repo]) {
    let v: Vec<Value> = repos.iter().map(|r| json!({"name": r.name, "url": r.url, "kind": r.kind, "enabled": r.enabled})).collect();
    let d = config_dir();
    let _ = std::fs::create_dir_all(&d);
    let _ = std::fs::write(d.join("repos.json"), serde_json::to_string_pretty(&v).unwrap_or_default());
}

fn cache_path(url: &str) -> PathBuf {
    // a stable file name from the address
    let mut h: u64 = 1469598103934665603;
    for b in url.bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    cache_dir().join(format!("{h:016x}.json"))
}

/// Download a catalog (HTTPS only, size-limited) into the cache; returns its text.
pub fn fetch(url: &str) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err("the address has to start with https://".into());
    }
    let out = std::process::Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--max-time", "60", "--max-filesize", "40000000", url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err("couldn't download it".into());
    }
    let text = String::from_utf8(out.stdout).map_err(|_| "not text".to_string())?;
    let p = cache_path(url);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, &text);
    Ok(text)
}

/// The last download of a repository, if any.
pub fn cached(url: &str) -> Option<String> {
    std::fs::read_to_string(cache_path(url)).ok()
}

pub fn load_repo(r: &Repo, text: &str) -> Result<Catalog, String> {
    if r.kind == "omarchy" {
        parse_omarchy(text, &r.name)
    } else {
        parse_catalog(text, &r.name, false)
    }
}

// ------------------------------------------------------------------ installed state

#[derive(Default, Clone)]
pub struct Installed {
    pub pacman: HashSet<String>,
    pub flatpak: HashSet<String>,
    /// component id -> its package names
    pub components: Vec<(String, Vec<String>)>,
    /// component id -> the package built from its own recipe (`pkgbuild`), for the components that have one
    pub own: Vec<(String, String)>,
    /// package names with an update waiting
    pub updates: Vec<String>,
}

/// Which repository each of `names` comes from, by the package lists on this computer; what they do not have is left out.
pub fn repositories(names: &HashSet<String>) -> HashMap<String, String> {
    repositories_in(&run("pacman", &["-Sl"]), names)
}

/// The same from what `pacman -Sl` prints ("extra vlc 3.0.23-1 [installed]"). Of several repositories that have a package the first
/// one counts, as for pacman.
fn repositories_in(lists: &str, names: &HashSet<String>) -> HashMap<String, String> {
    let mut from = HashMap::new();
    for line in lists.lines() {
        let mut words = line.split(' ');
        if let (Some(repository), Some(name)) = (words.next(), words.next()) {
            if names.contains(name) && !from.contains_key(name) {
                from.insert(name.to_string(), repository.to_string());
            }
        }
    }
    from
}

/// Where `packages` come from, for an app's page: "Labyrinth OS repository: disktree". `from`: `repositories`; `id` and `name`: the
/// operating system's own, whose repository has its id for a name. A package that no list has is under "Repositories", so all of
/// them are while there are no lists.
pub fn whence(packages: &[String], from: &HashMap<String, String>, id: &str, name: &str) -> String {
    let owner = |package: &String| match from.get(package).map(String::as_str) {
        Some(repository) if repository == id => format!("{name} repository"),
        Some("core" | "extra" | "multilib") => "Arch repositories".into(),
        Some(repository) => format!("Repository {repository}"),
        None => "Repositories".into(),
    };
    let mut parts: Vec<(String, Vec<&str>)> = vec![];
    for package in packages {
        let owner = owner(package);
        match parts.iter_mut().find(|p| p.0 == owner) {
            Some(part) => part.1.push(package),
            None => parts.push((owner, vec![package])),
        }
    }
    parts.iter().map(|(owner, names)| format!("{owner}: {}", names.join(", "))).collect::<Vec<_>>().join("; ")
}

fn run(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd).args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

pub fn read_installed() -> Installed {
    let pacman: HashSet<String> = run("pacman", &["-Qq"]).split_whitespace().map(str::to_string).collect();
    let flatpak: HashSet<String> =
        run("flatpak", &["list", "--app", "--columns=application"]).split_whitespace().map(str::to_string).collect();
    let comps = os().and_then(|i| i.path("components")).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let components = component_packages(&comps, &pacman);
    let own = component_own(&comps, &pacman);
    // updates are looked for separately (they need the network): see check_updates
    Installed { pacman, flatpak, components, own, updates: vec![] }
}

/// Each component of the operating system's components.json with the package names it has on this computer: everything it
/// installs (repository packages, AUR packages, its own build), where a missing one is replaced by an installed twin named
/// in its `installed_as` (the same program under another name, such as CachyOS's proton-pass for the AUR's
/// proton-pass-bin), the way `labyrinth-apps` counts it.
fn component_packages(text: &str, pacman: &HashSet<String>) -> Vec<(String, Vec<String>)> {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let Some(list) = v.get("components").and_then(|c| c.as_array()) else { return vec![] };
    list.iter()
        .map(|x| {
            let mut p = strings(&x["packages"]);
            p.extend(strings(&x["aur"]));
            if let Some(b) = x.get("pkgbuild").and_then(|b| b.as_str()) {
                p.push(b.to_string());
            }
            (s(x, "id"), p.into_iter().map(|name| as_installed(x, name, pacman)).collect())
        })
        .collect()
}

/// A component's package under the name it has on this computer: its own, else an installed twin from `installed_as`.
fn as_installed(component: &Value, name: String, pacman: &HashSet<String>) -> String {
    if pacman.contains(&name) {
        return name;
    }
    strings(&component["installed_as"][name.as_str()]).into_iter().find(|t| pacman.contains(t)).unwrap_or(name)
}

/// Each component that is built from a recipe of its own (`pkgbuild`), with that package's name on this computer: the
/// component's own program, beside whatever else it brings (Labyrinth's `sarina` component: sarina-git).
fn component_own(text: &str, pacman: &HashSet<String>) -> Vec<(String, String)> {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let Some(list) = v.get("components").and_then(|c| c.as_array()) else { return vec![] };
    list.iter()
        .filter_map(|x| {
            let own = x.get("pkgbuild").and_then(|b| b.as_str()).filter(|b| !b.is_empty())?;
            Some((s(x, "id"), as_installed(x, own.to_string(), pacman)))
        })
        .collect()
}

impl Installed {
    pub fn has(&self, e: &Entry) -> bool {
        self.has_source(&e.source)
    }

    pub fn has_source(&self, source: &Source) -> bool {
        match source {
            Source::Pacman(p) | Source::Aur(p) => p.iter().all(|x| self.pacman.contains(x)),
            Source::Flatpak(a) => self.flatpak.contains(a),
            Source::Component(id) => self
                .components
                .iter()
                .find(|c| &c.0 == id)
                .map(|c| !c.1.is_empty() && c.1.iter().all(|p| self.pacman.contains(p)))
                .unwrap_or(false),
            Source::Plugin { .. } => false,
        }
    }

    /// Whether an entry's own package is installed: what an add-on asks of its parent. For a component built from a recipe
    /// of its own that is that one package (`own`), not everything the component brings, so a parent that lost one of its
    /// extra packages still has its add-ons; for anything else it is `has`.
    pub fn has_own(&self, e: &Entry) -> bool {
        if let Source::Component(id) = &e.source {
            if let Some((_, package)) = self.own.iter().find(|c| &c.0 == id) {
                return self.pacman.contains(package);
            }
        }
        self.has(e)
    }

    /// What of an entry is on this computer, as a removal names it: the packages of it that are installed (one is enough: a
    /// half-installed add-on still stands in the way of removing its parent), its Flatpak, or its component.
    pub fn part(&self, e: &Entry) -> Option<Source> {
        match &e.source {
            Source::Pacman(p) | Source::Aur(p) => {
                let have: Vec<String> = p.iter().filter(|x| self.pacman.contains(*x)).cloned().collect();
                (!have.is_empty()).then_some(Source::Pacman(have))
            }
            Source::Flatpak(_) | Source::Component(_) => self.has(e).then(|| e.source.clone()),
            Source::Plugin { .. } => None,
        }
    }

    pub fn update_for(&self, e: &Entry) -> bool {
        match &e.source {
            Source::Pacman(p) | Source::Aur(p) => p.iter().any(|x| self.updates.contains(x)),
            // a component's packages: Labyrinth's own builds update from its repository, Proton's and Microsoft's apps from the AUR
            Source::Component(id) => {
                self.components.iter().find(|c| &c.0 == id).is_some_and(|c| c.1.iter().any(|x| self.updates.contains(x)))
            }
            _ => false,
        }
    }
}

/// Whether an install has to begin with the full update that fetches the package lists: a repository has none here (a system fresh
/// from an old image, a repository added since). pacman finds no package without it and yay looks for all of them in the AUR,
/// and the lists alone would leave the system half updated. The operating system's component command sees to that itself.
pub fn lists_first(source: &Source, op: Op) -> bool {
    matches!((source, op), (Source::Pacman(_) | Source::Aur(_), Op::Install | Op::Reinstall)) && yggdrasil_updates::lists_missing()
}

/// The command (a shell script) that installs an entry, run in a terminal.
pub fn install_script(e: &Entry) -> Option<String> {
    Some(match &e.source {
        Source::Pacman(p) => format!("sudo pacman -S --needed {}", p.join(" ")),
        Source::Aur(p) => format!("yay -S --needed {}", p.join(" ")),
        Source::Flatpak(a) => format!("flatpak install -y flathub {a}"),
        Source::Component(c) => format!("{} install {c}", component_command()?.join(" ")),
        Source::Plugin { .. } => return None,
    })
}

pub fn remove_script(e: &Entry) -> Option<String> {
    remove_script_of(&e.source, component_command())
}

/// The removal of one source; `component` is the operating system's component command, if it has one.
fn remove_script_of(source: &Source, component: Option<Vec<String>>) -> Option<String> {
    Some(match source {
        Source::Pacman(p) | Source::Aur(p) => format!("sudo pacman -Rs {}", p.join(" ")),
        Source::Flatpak(a) => format!("flatpak uninstall {a}"),
        Source::Component(c) => format!("{} remove {c}", component.filter(|c| !c.is_empty())?.join(" ")),
        Source::Plugin { .. } => return None,
    })
}

/// The command (a shell script) that removes several things in the order given (`removal`: an app's installed add-ons,
/// then the app), stopping at the first that fails; None when one of them cannot be removed here.
pub fn remove_script_all(order: &[(Source, Vec<String>)]) -> Option<String> {
    let sources: Vec<Source> = order.iter().map(|(source, _)| source.clone()).collect();
    remove_script_all_with(&sources, component_command())
}

fn remove_script_all_with(order: &[Source], component: Option<Vec<String>>) -> Option<String> {
    let steps: Option<Vec<String>> = order.iter().map(|s| remove_script_of(s, component.clone())).collect();
    steps.filter(|s| !s.is_empty()).map(|s| s.join(" && "))
}

/// One package that can be updated (the shared checker's, packages/updates).
pub use yggdrasil_updates::Update;

/// Programs the operating system builds from its own build files: they may share a name with unrelated AUR packages, so they are never
/// updated from the AUR. From the integration's `own_builds` folder (one folder per package) and its catalog's `local_builds` list.
pub fn local_builds() -> Vec<String> {
    let mut v: Vec<String> = os()
        .and_then(|i| i.path("own_builds"))
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).collect())
        .unwrap_or_default();
    v.extend(local_builds_in(&os_catalog().unwrap_or_default()));
    v.sort();
    v.dedup();
    v
}

/// What a full update must not take from the AUR: every package installed from outside the repositories (`foreign`: the
/// operating system's own builds made on this computer among them, and anything else installed by hand) that is not known to
/// come from the AUR. yay treats every such package as an AUR one, so an AUR package with the same name and a higher version
/// (anyone can publish one) would replace it. The names are given to yay's `--ignore`.
pub fn aur_ignore(foreign: &[String], aur_allowed: &[String], local: &[String]) -> Vec<String> {
    let mut v: Vec<String> = foreign.iter().filter(|p| !aur_allowed.contains(p) || local.contains(p)).cloned().collect();
    v.sort();
    v.dedup();
    v
}

/// The packages installed from outside the repositories, and those of them that a full update must not take from the AUR
/// (`aur_ignore`).
pub struct Outside {
    pub foreign: Vec<String>,
    pub skip: Vec<String>,
}

/// Those, by the system's own package lists; None when a repository has no list: everything from there would pass for foreign.
pub fn from_outside() -> Option<Outside> {
    let foreign = yggdrasil_updates::foreign()?;
    let skip = aur_ignore(&foreign, &aur_allowed(), &local_builds());
    Some(Outside { foreign, skip })
}

/// Packages whose updates may come from the AUR: the operating system catalog's AUR apps and its `aur_updates_ok`, and what
/// Agora itself installed from the AUR.
pub fn aur_allowed() -> Vec<String> {
    let mut v = remembered_aur();
    if let Some(text) = os_catalog() {
        if let Ok(c) = parse_catalog(&text, "os", true) {
            for a in c.apps {
                if let Source::Aur(p) = a.source {
                    v.extend(p);
                }
            }
        }
        if let Ok(j) = serde_json::from_str::<Value>(&text) {
            v.extend(strings(&j["aur_updates_ok"]));
        }
    }
    v.sort();
    v.dedup();
    v
}

/// A file of Agora's in $XDG_STATE_HOME/agora (`aur-installed`: may update from the AUR; `aur-kept`: held back by my answer).
fn state_file(name: &str) -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))?;
    Some(base.join("agora").join(name))
}

/// The names in a file of one name a line (none when it is missing).
fn lines(p: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(p).map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

/// Adds names to such a file, each once, sorted.
fn add_lines(p: &std::path::Path, names: &[String]) {
    let mut v = lines(p);
    v.extend(names.iter().cloned());
    v.sort();
    v.dedup();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, v.join("\n") + "\n");
}

fn remembered_aur() -> Vec<String> {
    state_file("aur-installed").map(|p| lines(&p)).unwrap_or_default()
}

/// Remembers packages installed from the AUR through Agora (or let update from there by my answer, YGG-224), so a full
/// update may take their updates from the AUR.
pub fn remember_aur(pkgs: &[String]) {
    if let Some(p) = state_file("aur-installed") {
        add_lines(&p, pkgs);
    }
}

/// Packages I answered "keep holding it back" for (YGG-224): their held update is listed without the question.
pub fn kept_back() -> Vec<String> {
    state_file("aur-kept").map(|p| lines(&p)).unwrap_or_default()
}

/// Remembers my answer "keep holding it back" for a package.
pub fn keep_back(name: &str) {
    if let Some(p) = state_file("aur-kept") {
        add_lines(&p, &[name.to_string()]);
    }
}

/// A catalog's `local_builds`, without its `aur_updates_ok` (the same programs as upstream: their updates do come from the AUR).
fn local_builds_in(catalog: &str) -> Vec<String> {
    let Ok(c) = serde_json::from_str::<Value>(catalog) else { return vec![] };
    let ok = strings(&c["aur_updates_ok"]);
    strings(&c["local_builds"]).into_iter().filter(|n| !ok.contains(n)).collect()
}

pub fn newer(new: &str, old: &str) -> bool {
    std::process::Command::new("vercmp").args([new, old]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1").unwrap_or(true)
}

/// What a look for updates found: the updates a full update takes, and the AUR updates it holds back (YGG-224: a package
/// installed outside Agora, whose name goes to yay's `--ignore`, `aur_ignore`), each sorted by name; and the packages that
/// joined the operating system, which a full update from here installs after them (YGG-353).
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub updates: Vec<Update>,
    pub held: Vec<Update>,
    pub joined: Vec<Joined>,
    /// Whether the repositories' servers answered, and why not (YGG-497).
    pub asked: yggdrasil_updates::Asked,
    /// Why the AUR could not be asked about what came from there (YGG-542); None: it answered, or there was nothing to ask.
    pub aur_silent: Option<String>,
}

impl Found {
    /// Splits a list by the names a full update ignores.
    pub fn split(list: Vec<Update>, ignore: &[String]) -> Found {
        let (held, updates) = list.into_iter().partition(|u| u.aur && ignore.contains(&u.name));
        Found { updates, held, ..Default::default() }
    }

    /// A held package that may update from the AUR from now on (remembered by the caller): it joins the updates.
    pub fn allow(&mut self, name: &str) {
        let (now, still): (Vec<Update>, Vec<Update>) = std::mem::take(&mut self.held).into_iter().partition(|u| u.name == name);
        self.held = still;
        self.updates.extend(now);
        self.updates.sort_by(|a, b| a.name.cmp(&b.name));
    }
}

/// A package that is part of the operating system and that this computer does not have (YGG-353): an update brings newer
/// versions of what is installed, never a package that is new to the system.
#[derive(Clone, Debug, PartialEq)]
pub struct Joined {
    pub package: String,
    /// Its name and a line about it: the app's where the operating system's own catalog lists the package, else the package's.
    pub name: String,
    pub line: String,
}

/// Those packages: the names the operating system's `joined` command prints (`yggdrasil_updates::joined`), as far as a
/// repository has them. The command and what it knows come with updates too, so its integration is read each time.
pub fn joined() -> Vec<Joined> {
    joined_in(&integrations::all(), package_info)
}

/// `pacman -Si` of packages, in English, as `described` reads it; pacman ends with an error when no repository has one of
/// them, and prints the others.
fn package_info(names: &[String]) -> String {
    let said = std::process::Command::new("pacman").arg("-Si").args(names).env("LC_ALL", "C").output();
    said.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// `joined` by the integration files given. An operating system can have several of kind `packages`, and any of them may name
/// the command: Labyrinth's comes with the program that answers it, not with the catalog. `info`: `package_info`.
fn joined_in(files: &[Integration], info: impl Fn(&[String]) -> String) -> Vec<Joined> {
    let packages = || files.iter().filter(|i| i.kind == "packages");
    let names = packages().find_map(|i| i.command("joined")).map(|c| yggdrasil_updates::joined::names(&c)).unwrap_or_default();
    if names.is_empty() {
        return vec![];
    }
    let own = packages().find_map(|i| i.path("catalog")).and_then(|p| std::fs::read_to_string(p).ok());
    let own = own.and_then(|text| parse_catalog(&text, "os", true).ok()).unwrap_or_default();
    let said = info(&names);
    described(names, &said, &own.apps)
}

/// Those of `names` that `info` (`pacman -Si`) describes, in the order given, as the catalog's apps `own` name them; a package
/// that several repositories have is described by the first, which is the one pacman installs from.
fn described(names: Vec<String>, info: &str, own: &[Entry]) -> Vec<Joined> {
    let mut known = std::collections::HashMap::new();
    let mut name = "";
    for (key, value) in info.lines().filter_map(|l| l.split_once(" : ")) {
        match key.trim_end() {
            "Name" => name = value,
            "Description" => {
                known.entry(name).or_insert(value);
            }
            _ => {}
        }
    }
    let of = |package: String| {
        let about = known.remove(package.as_str())?;
        let app = own.iter().find(|e| matches!(&e.source, Source::Pacman(p) if p.iter().eq([&package])));
        let (name, line) = app.map_or((package.as_str(), about), |e| (&e.name, &e.subtitle));
        Some(Joined { name: name.to_string(), line: line.to_string(), package })
    };
    names.into_iter().filter_map(of).collect()
}

/// What can be updated right now: the repositories asked afresh through the shared checker (packages/updates: a private
/// database refreshed without root, like checkupdates does, kept in the runtime folder, the lists the system is up to date for
/// linked to the system's own), then the AUR through yay (`aur_updates`); the operating system's own builds and anything that
/// would go backwards are left out, and what a full update would hold back is listed apart, as is what joined the operating
/// system (`joined`). Needs the network.
pub fn check_updates() -> Found {
    let local = local_builds();
    let repos = yggdrasil_updates::check_repos(false);
    let aur = aur_updates(&repos, &local, "yay");
    let ignore = aur_ignore(repos.foreign.as_deref().unwrap_or_default(), &aur_allowed(), &local);
    found(repos, aur, &ignore, &integrations::all(), package_info)
}

/// The security holes these updates close, by the operating system's own list (holes.rs).
pub fn holes(updates: &[Update]) -> holes::Holes {
    let all = integrations::all();
    let os = all.iter().find(|i| i.kind == "packages" && i.get("security").is_some());
    holes::closed_by(updates, os, state_file("security"))
}

/// What the AUR has that is newer, by `yay -Qua` with the package lists of the check `repos`, so that it asks about nothing a
/// repository has; and why, when the AUR could not be asked. It is not started when nothing came from outside the repositories
/// but the system's own builds (`local`) and what a repository's package replaces, and not without the lists, where all that is
/// installed would pass for the AUR's (YGG-542: one look then used up the address's questions for the day).
fn aur_updates(repos: &yggdrasil_updates::Check, local: &[String], yay: &str) -> (Vec<Update>, Option<String>) {
    let Some(foreign) = &repos.foreign else { return (vec![], Some(install::NO_LISTS.into())) };
    let theirs = |name: &String| local.contains(name) || repos.updates.iter().any(|u| u.replaces.contains(name));
    if foreign.iter().all(theirs) {
        return (vec![], None);
    }
    let look = std::process::Command::new(yay).arg("-Qua").args(&repos.on).env("LC_ALL", "C").stdin(std::process::Stdio::null()).output();
    let said = match look {
        Ok(said) => said,
        Err(e) => return (vec![], Some(format!("couldn't start {yay}: {e}"))),
    };
    let mut aur = yggdrasil_updates::parse_updates(&String::from_utf8_lossy(&said.stdout), true);
    aur.retain(|u| !theirs(&u.name) && newer(&u.new, &u.old));
    let words: Vec<String> = String::from_utf8_lossy(&said.stderr).lines().map(|l| install::plain(l).trim().to_string()).collect();
    let failed = || {
        let last = words.iter().rev().find(|l| !l.is_empty() && !l.starts_with("warning:"));
        let last = last.map(|l| l.trim_start_matches("-> ").to_string());
        match said.status.code() {
            Some(0) => None,
            // also its code for nothing to update, of which it says nothing
            Some(1) => last,
            _ => Some(last.unwrap_or_else(|| "yay stopped with an error".into())),
        }
    };
    (aur, install::aur_silent(&words).map(str::to_string).or_else(failed))
}

/// Those answers as one: the AUR's update only where no repository has one, what a full update ignores (`ignore`) apart, and
/// what joined the operating system by its integration `files` (`joined_in`), unless it comes as an update already, in the place
/// of what it replaces.
fn found(
    repos: yggdrasil_updates::Check,
    (aur, aur_silent): (Vec<Update>, Option<String>),
    ignore: &[String],
    files: &[Integration],
    info: impl Fn(&[String]) -> String,
) -> Found {
    let mut list = repos.updates;
    for u in aur {
        if !list.iter().any(|x| x.name == u.name) {
            list.push(u);
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    let mut joined = joined_in(files, info);
    joined.retain(|j| !list.iter().any(|u| u.name == j.package));
    Found { asked: repos.asked, aur_silent, joined, ..Found::split(list, ignore) }
}

/// The packages with a newer version of their own waiting. One that comes in the place of another is not among them: its app is not
/// here to update, and installing it by itself does not take the old one away as the full update does.
pub fn own_updates(updates: &[Update]) -> Vec<String> {
    updates.iter().filter(|u| u.replaces.is_empty()).map(|u| u.name.clone()).collect()
}

/// Distinct sub-categories of a category among the listed entries (`listed`), sorted.
pub fn subcategories(apps: &[Entry], list: &[usize], category: &str) -> Vec<String> {
    let set: BTreeSet<String> = list
        .iter()
        .map(|&i| &apps[i])
        .filter(|a| a.category == category && !a.subcategory.is_empty())
        .map(|a| a.subcategory.clone())
        .collect();
    set.into_iter().collect()
}

/// The listed entries (`listed`) of one sub-category, in the catalogs' order.
pub fn in_subcategory(apps: &[Entry], list: &[usize], category: &str, subcategory: &str) -> Vec<usize> {
    list.iter().copied().filter(|&i| apps[i].category == category && apps[i].subcategory == subcategory).collect()
}

/// What a search for `query` finds among the listed entries (`listed`): every word must be in an entry's name, subtitle,
/// description, category, sub-category, tags or publisher (the maker's name finds its apps too: "proton ag"); a name that
/// is the query comes first, then names that start with it, names that contain it, the rest.
pub fn search(apps: &[Entry], list: &[usize], query: &str) -> Vec<usize> {
    let q = query.to_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut hits: Vec<(i32, usize)> = vec![];
    for &i in list {
        let a = &apps[i];
        let hay =
            format!("{} {} {} {} {} {} {}", a.name, a.subtitle, a.description, a.category, a.subcategory, a.tags.join(" "), a.publisher)
                .to_lowercase();
        if terms.iter().all(|t| hay.contains(t)) {
            let name = a.name.to_lowercase();
            let score = if name == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if name.contains(&q) {
                2
            } else {
                3
            };
            hits.push((score, i));
        }
    }
    hits.sort();
    hits.into_iter().map(|h| h.1).collect()
}

// ------------------------------------------------------------------ add-ons

/// The entry `e` is an add-on of, by index into `apps`: the first entry with the id its `addon_of` names that is not an
/// add-on itself. The operating system's catalog comes first in `apps` and keeps only add-ons whose parent it lists
/// (`for_edition`), so this is always an entry of that catalog.
pub fn parent_of(apps: &[Entry], e: &Entry) -> Option<usize> {
    if e.addon_of.is_empty() {
        return None;
    }
    apps.iter().position(|a| a.id == e.addon_of && a.addon_of.is_empty())
}

/// The one rule for what the lists show (Discover and its featured cards, the tabs, Categories and its counts, a
/// sub-category, a publisher's apps, search results): everything but an add-on whose parent's own package is not
/// installed (`Installed::has_own`). An add-on installed by its package alone would bring its parent in half set up, so
/// until the parent is there the add-on is not offered anywhere.
pub fn shown(apps: &[Entry], installed: &Installed, e: &Entry) -> bool {
    e.addon_of.is_empty() || parent_of(apps, e).is_some_and(|p| installed.has_own(&apps[p]))
}

/// The entries the lists show (`shown`), by index, in the catalogs' order: every list is made from this one.
pub fn listed(apps: &[Entry], installed: &Installed) -> Vec<usize> {
    (0..apps.len()).filter(|&i| shown(apps, installed, &apps[i])).collect()
}

/// The add-ons of `apps[parent]` in this edition's catalog, installed or not, in the catalog's order.
pub fn addons_of(apps: &[Entry], parent: usize) -> Vec<usize> {
    (0..apps.len()).filter(|&i| parent_of(apps, &apps[i]) == Some(parent)).collect()
}

/// The add-ons of `apps[parent]` that removing it takes along: those on this computer (`Installed::part`), but never one
/// that is part of the base system.
pub fn installed_addons(apps: &[Entry], installed: &Installed, parent: usize) -> Vec<usize> {
    addons_of(apps, parent).into_iter().filter(|&i| !apps[i].preinstalled && installed.part(&apps[i]).is_some()).collect()
}

/// Whether a job on `apps[idx]` has to wait for the rest of its family, because the two would cross. Nothing is done to
/// an add-on while its parent is on its way out (`leaving`): installed then, its package would bring the parent's back by
/// dependency once it was gone, without the parent's set-up. And an app is not removed while one of its add-ons is at
/// work (`busy`): an add-on that lands after the removal was put together is not among the ones removed first, and pacman
/// refuses the app.
pub fn must_wait(apps: &[Entry], idx: usize, removing: bool, leaving: impl Fn(usize) -> bool, busy: impl Fn(usize) -> bool) -> bool {
    let Some(e) = apps.get(idx) else { return false };
    match parent_of(apps, e) {
        Some(parent) => leaving(parent),
        None => removing && addons_of(apps, idx).into_iter().any(busy),
    }
}

/// The entries with an update waiting, by index. Not made from `listed`: an installed add-on's update is offered even
/// when its parent is gone.
pub fn with_updates(apps: &[Entry], installed: &Installed) -> Vec<usize> {
    (0..apps.len()).filter(|&i| installed.update_for(&apps[i])).collect()
}

/// What removing an entry with its installed add-ons removes, in order: the add-ons first (what is installed of each),
/// then the entry. An add-on's package depends on its parent's, so the parent cannot go while one is there. Package
/// removals next to each other are one pacman call (add-ons and a parent from the repositories go in one transaction: all
/// of it or nothing). A component's own removal is its command's alone, which takes no other packages along, so the
/// add-ons' packages are a step before it; each step comes with the names of what it removes, to say what is gone when a
/// later one fails (YGG-407).
pub fn removal(parent: &Entry, addons: &[&Entry], installed: &Installed) -> Vec<(Source, Vec<String>)> {
    let mut order: Vec<(Source, Vec<String>)> = vec![];
    let parent_source = match &parent.source {
        Source::Aur(p) => Source::Pacman(p.clone()),
        other => other.clone(),
    };
    let theirs = addons.iter().filter_map(|a| Some((installed.part(a)?, a.name.clone())));
    for (source, title) in theirs.chain([(parent_source, parent.name.clone())]) {
        match (order.last_mut(), source) {
            (Some((Source::Pacman(have), titles)), Source::Pacman(more)) => {
                for name in more {
                    if !have.contains(&name) {
                        have.push(name);
                    }
                }
                titles.push(title);
            }
            (_, source) => order.push((source, vec![title])),
        }
    }
    order
}

/// What an entry's button offers, in the lists and on its page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Offer {
    /// An Omarchy plugin: its repository is opened.
    View,
    Update,
    Open,
    /// An installed add-on with nothing of its own to start (no `launch`): a word, not a button.
    Installed,
    Get,
    /// An add-on whose parent is not installed: nothing to press, its page names the parent instead.
    NeedsParent,
}

/// What `e`'s button offers. An installed app opens (by its `launch`, else its id); an installed add-on only when it names
/// something to start. An add-on that is not installed can be had only while its parent is.
pub fn offer(apps: &[Entry], installed: &Installed, e: &Entry) -> Offer {
    if matches!(e.source, Source::Plugin { .. }) {
        return Offer::View;
    }
    let have = installed.has(e);
    if !have && !shown(apps, installed, e) {
        return Offer::NeedsParent;
    }
    if installed.update_for(e) {
        Offer::Update
    } else if have && !e.addon_of.is_empty() && e.launch.is_empty() {
        Offer::Installed
    } else if have {
        Offer::Open
    } else {
        Offer::Get
    }
}

/// The install command an entry's page shows under Information ("Installs with: ..."): `install_script`, but none
/// for an add-on whose parent is not installed. Its page offers no Get then, and does not hand out the command that would
/// install it by its package alone either.
pub fn shown_install_script(apps: &[Entry], installed: &Installed, e: &Entry) -> Option<String> {
    if offer(apps, installed, e) == Offer::NeedsParent {
        return None;
    }
    install_script(e)
}

#[cfg(test)]
pub const SAMPLE: &str = include_str!("../test-catalog.json");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_apps_page_names_the_repository_its_packages_come_from() {
        let lists = "tested extra-of-ours 1-1\nextra vlc 3.0.23-1\nextra vlc-plugins 3.0.23-1 [installed]\nmultilib steam 1.0-1\n\
                     tested vlc 4.0-1\nlabyrinth disktree 0.9-1 [installed: 0.8-1]\n";
        let names = |all: &[&str]| all.iter().map(|n| n.to_string()).collect::<Vec<String>>();
        let all = names(&["disktree", "vlc", "steam", "extra-of-ours", "nowhere"]);
        let from = repositories_in(lists, &all.iter().cloned().collect());
        assert_eq!(from.len(), 4, "only what is asked for: {from:?}");
        let says = |packages: &[&str]| whence(&names(packages), &from, "labyrinth", "Labyrinth OS");
        assert_eq!(says(&["disktree"]), "Labyrinth OS repository: disktree");
        assert_eq!(says(&["vlc", "steam"]), "Arch repositories: vlc, steam", "vlc is in two, and pacman takes the first");
        assert_eq!(says(&["extra-of-ours"]), "Repository tested: extra-of-ours");
        assert_eq!(says(&["vlc", "disktree", "steam"]), "Arch repositories: vlc, steam; Labyrinth OS repository: disktree");
        assert_eq!(says(&["nowhere"]), "Repositories: nowhere");
        assert_eq!(
            whence(&all, &repositories_in("", &HashSet::new()), "labyrinth", "Labyrinth OS"),
            format!("Repositories: {}", all.join(", "))
        );
    }

    #[test]
    fn a_catalog_parses_and_every_app_has_a_category() {
        let c = parse_catalog(SAMPLE, "Sample", true).unwrap();
        assert!(c.apps.len() >= 4);
        assert!(c.apps.iter().all(|a| !a.category.is_empty() && !a.subcategory.is_empty() && a.reviewed || !a.reviewed));
        assert!(c.featured.iter().all(|(id, _, _)| c.apps.iter().any(|a| &a.id == id)), "featured apps exist");
        assert_eq!(local_builds_in(SAMPLE), vec!["own-thing-git".to_string()], "aur_updates_ok is taken out");
    }

    /// A component counts its installed twin (installed_as) as its package: Proton Pass with CachyOS's proton-pass shows as
    /// installed, and that package's updates are its updates.
    #[test]
    fn an_installed_twin_stands_in_for_a_components_package() {
        let text = r#"{"components":[{"id":"proton-pass","aur":["proton-pass-bin"],"installed_as":{"proton-pass-bin":["proton-pass"]}},
                       {"id":"limbo","pkgbuild":"limbo-git"}]}"#;
        let have: HashSet<String> = ["proton-pass", "limbo-git"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            component_packages(text, &have),
            [("proton-pass".to_string(), vec!["proton-pass".to_string()]), ("limbo".to_string(), vec!["limbo-git".to_string()])]
        );
        let none = HashSet::new();
        assert_eq!(component_packages(text, &none)[0].1, ["proton-pass-bin"], "neither: the component's own name");
        let both: HashSet<String> = ["proton-pass", "proton-pass-bin"].iter().map(|s| s.to_string()).collect();
        assert_eq!(component_packages(text, &both)[0].1, ["proton-pass-bin"], "its own name first");
        let mut e = parse_catalog(SAMPLE, "Sample", true).unwrap().apps[0].clone();
        e.source = Source::Component("proton-pass".into());
        let i = Installed {
            pacman: have.clone(),
            flatpak: HashSet::new(),
            components: component_packages(text, &have),
            own: component_own(text, &have),
            updates: vec!["proton-pass".into()],
        };
        assert!(i.has(&e) && i.update_for(&e));
    }

    #[test]
    fn a_component_shows_an_update_when_one_of_its_packages_has_one() {
        let mut e = parse_catalog(SAMPLE, "Sample", true).unwrap().apps[0].clone();
        e.source = Source::Component("limbo".into());
        let mut i = Installed {
            pacman: HashSet::new(),
            flatpak: HashSet::new(),
            components: vec![("limbo".into(), vec!["limbo-git".into()]), ("mail".into(), vec!["proton-mail-bin".into()])],
            own: vec![],
            updates: vec![],
        };
        assert!(!i.update_for(&e));
        i.updates = vec!["limbo-git".into()];
        assert!(i.update_for(&e), "Labyrinth's own build, newer in its repository");
        e.source = Source::Component("mail".into());
        assert!(!i.update_for(&e));
        i.updates.push("proton-mail-bin".into());
        assert!(i.update_for(&e), "an AUR app of a component");
    }

    #[test]
    fn a_repository_cannot_use_components_or_odd_package_names() {
        let t = r#"{"name":"x","apps":[
          {"id":"a","name":"A","category":"Work","source":{"type":"component","id":"steam"}},
          {"id":"b","name":"B","category":"Work","source":{"type":"pacman","packages":["ok-name","bad; rm -rf ~"]}},
          {"id":"c","name":"C","category":"Work","reviewed":true,"caution":"Known","source":{"type":"pacman","packages":["fine"]}}]}"#;
        let c = parse_catalog(t, "x", false).unwrap();
        assert_eq!(c.apps.len(), 1);
        assert_eq!(c.apps[0].caution, "", "nor speak as the system does");
        assert_eq!(parse_catalog(t, "x", true).unwrap().apps.iter().find(|a| a.id == "c").unwrap().caution, "Known");
        assert_eq!(c.apps[0].id, "c");
        assert!(!c.apps[0].reviewed, "an added repository cannot mark itself reviewed");
        // a name that pacman, yay or flatpak would read as an option is no name: "--noconfirm" among the packages would
        // answer the prompts an entry that is not reviewed is run in a terminal for
        let t = r#"{"name":"x","apps":[
          {"id":"a","name":"A","category":"Work","source":{"type":"pacman","packages":["fine","--noconfirm"]}},
          {"id":"b","name":"B","category":"Work","source":{"type":"aur","packages":["-dd","fine"]}},
          {"id":"c","name":"C","category":"Work","source":{"type":"flatpak","app":"--system"}},
          {"id":"d","name":"D","category":"Work","source":{"type":"component","id":"-x"}},
          {"id":"e","name":"E","category":"Work","source":{"type":"pacman","packages":["fine-name","lib32-fine","a-b"]}}]}"#;
        for trusted in [false, true] {
            let c = parse_catalog(t, "x", trusted).unwrap();
            assert_eq!(c.apps.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["e"], "a dash inside a name is fine");
        }
    }

    /// YGG-353: a look for updates asks what joined the operating system too, by whichever of its `packages` files names the
    /// command (Labyrinth's first one, by name, is the catalog's and does not), and each is named as its catalog has it, else
    /// as the first repository that has the package describes it; what no repository has cannot be installed and is left out.
    #[test]
    fn a_look_for_updates_finds_what_joined_the_system() {
        let d = std::env::temp_dir().join(format!("agora-joined-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let file = |name: &str, text: String| std::fs::write(d.join(name), text).unwrap();
        file("a-assistant.conf", "kind = assistant\njoined = /bin/echo not-this\n".into());
        file("os-packages.conf", format!("kind = packages\nname = OS\ncatalog = {}/catalog.json\n", d.display()));
        file("os-tools.conf", format!("kind = packages\njoined = /bin/cat {}/joined\n", d.display()));
        file("joined", "saga-git\ngone\ngparted\n".into());
        let own = r#"{"apps":[
          {"id":"notes","name":"Notes","subtitle":"Text in tabs","source":{"type":"pacman","packages":["saga-git"]}},
          {"id":"disks","name":"Disk tools","subtitle":"Two packages","source":{"type":"pacman","packages":["gparted","other"]}}]}"#;
        file("catalog.json", own.into());
        let info = |names: &[String]| {
            assert_eq!(names, ["saga-git", "gone", "gparted"]);
            "Repository      : extra-v3\nName            : gparted\nVersion         : 1.8-2\nDescription     : Partitions : all of them\n\n\
             Repository      : extra\nName            : gparted\nVersion         : 1.8-1\nDescription     : the second's\n\n\
             Repository      : os\nName            : saga-git\nVersion         : 1.0-1\nDescription     : Saga: notes in tabs\n"
                .to_string()
        };
        let up = |name: &str, aur: bool| Update {
            name: name.into(),
            old: "1".into(),
            new: "2".into(),
            aur,
            size: 0,
            repo: String::new(),
            replaces: vec![],
        };
        let files = integrations::all_in(std::slice::from_ref(&d));
        let look = |updates: Vec<Update>| {
            let repos = yggdrasil_updates::Check { updates, asked: yggdrasil_updates::Asked::NoAnswer, ..Default::default() };
            let aur = vec![up("spotify", true), up("mesa", true), up("by-hand", true)];
            found(repos, (aur, Some("it didn't respond".into())), &["by-hand".to_string()], &files, info)
        };
        let found = look(vec![up("mesa", false)]);
        let replacing = look(vec![Update { replaces: vec!["old-notes".into()], ..up("saga-git", false) }]);
        std::fs::remove_dir_all(&d).unwrap();
        let joined = |package: &str, name: &str, line: &str| Joined { package: package.into(), name: name.into(), line: line.into() };
        // a set of packages is not the one package
        assert_eq!(found.joined, [joined("saga-git", "Notes", "Text in tabs"), joined("gparted", "gparted", "Partitions : all of them")]);
        assert_eq!((found.updates, found.held), (vec![up("mesa", false), up("spotify", true)], vec![up("by-hand", true)]));
        assert_eq!((found.asked, found.aur_silent.as_deref()), (yggdrasil_updates::Asked::NoAnswer, Some("it didn't respond")));
        // one that comes in the place of an old package is an update, and not named twice (YGG-542)
        assert_eq!(replacing.joined.iter().map(|j| j.package.as_str()).collect::<Vec<_>>(), ["gparted"]);
        assert!(replacing.updates.iter().any(|u| u.name == "saga-git"));
    }

    /// YGG-542: yay is asked only about what no repository has, by the lists the check has just fetched, and not at all without
    /// them, or when nothing is left but the system's own builds and what a repository's package replaces. Whether the AUR
    /// answered is told by what yay says, not by its exit code, which is 1 with nothing to update too.
    #[test]
    fn the_aur_is_asked_only_about_what_came_from_it() {
        let d = std::env::temp_dir().join(format!("agora-aur-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let v = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let look = |foreign: Option<&[&str]>, ends: u8, prints: &str, says: &str| {
            for (file, text) in [("prints", prints), ("says", says), ("ends", &ends.to_string())] {
                std::fs::write(d.join(file), text).unwrap();
            }
            let script = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho \"$*\" >> did\ncat prints\ncat says >&2\nexit \"$(cat ends)\"\n";
            std::fs::write(d.join("yay.txt"), script).unwrap();
            // made by another program, so no thread here holds it open for writing (ETXTBSY when it is run)
            let made = std::process::Command::new("install").args(["-m", "755"]).args([d.join("yay.txt"), d.join("yay")]).status();
            assert!(made.unwrap().success());
            let saga = Update { name: "saga-git".into(), replaces: v(&["notes"]), ..Update::default() };
            let on = ["--config", "/run/x/pacman.conf"].map(std::ffi::OsString::from).to_vec();
            let repos = yggdrasil_updates::Check { updates: vec![saga], foreign: foreign.map(v), on, ..Default::default() };
            let (found, silent) = aur_updates(&repos, &v(&["own-git"]), d.join("yay").to_str().unwrap());
            let did = std::fs::read_to_string(d.join("did")).unwrap_or_default();
            let _ = std::fs::remove_file(d.join("did"));
            (found.into_iter().map(|u| u.name).collect::<Vec<_>>(), silent, did)
        };
        let limit = "-> status 429: Rate limit reached";
        assert_eq!(look(None, 1, "", limit), (vec![], Some(install::NO_LISTS.into()), String::new()), "no lists: not started");
        for nothing in [&[][..], &["own-git"], &["own-git", "notes"]] {
            assert_eq!(look(Some(nothing), 1, "", limit), (vec![], None, String::new()), "{nothing:?}");
        }
        let foreign = Some(&["notes", "own-git", "spotify", "zoom"][..]);
        let did = "-Qua --config /run/x/pacman.conf\n".to_string();
        let new = "spotify 1-1 -> 2-1\nown-git 1-1 -> 2-1\nnotes 1-1 -> 9-1\nzoom 3-1 -> 2-1\n";
        assert_eq!(look(foreign, 0, new, ""), (v(&["spotify"]), None, did.clone()));
        assert_eq!(look(foreign, 1, "", ""), (vec![], None, did.clone()), "nothing to update");
        assert_eq!(look(foreign, 1, "", "warning: directive 'X' not recognized\n").1, None);
        // it did not start, or could not read what is installed: that is not "nothing new"
        let old = "yay: error while loading shared libraries: libalpm.so.15: cannot open shared object file";
        assert_eq!(look(foreign, 127, "", &format!("{old}\n")).1.as_deref(), Some(old));
        assert_eq!(
            look(foreign, 1, "", " \u{1b}[31m->\u{1b}[0m unable to CreateHandle: x\n").1.as_deref(),
            Some("unable to CreateHandle: x")
        );
        assert_eq!(look(foreign, 2, "", "").1.as_deref(), Some("yay stopped with an error"));
        let why = "it isn't accepting more requests from your internet connection for now";
        assert_eq!(look(foreign, 1, "", &format!(" \u{1b}[31m->\u{1b}[0m {}\n", &limit[3..])), (vec![], Some(why.into()), did));
        std::fs::remove_dir_all(&d).unwrap();
        assert!(look_without_yay(&d).1.unwrap().starts_with("couldn't start "));
    }

    fn look_without_yay(gone: &std::path::Path) -> (Vec<Update>, Option<String>) {
        let repos = yggdrasil_updates::Check { foreign: Some(vec!["spotify".into()]), ..Default::default() };
        aur_updates(&repos, &[], gone.join("yay").to_str().unwrap())
    }

    #[test]
    fn an_id_or_launch_that_gtk_launch_would_read_as_an_option_is_skipped() {
        // Open hands the entry's launch (else its id) to gtk-launch, which reads a value starting with "-" as an option, and
        // the same value names a .desktop file: only plain names (YGG-404)
        let t = r#"{"name":"x","apps":[
          {"id":"--help","name":"A","category":"Work","source":{"type":"pacman","packages":["a"]}},
          {"id":"b","name":"B","category":"Work","launch":"--version","source":{"type":"pacman","packages":["b"]}},
          {"id":"c","name":"C","category":"Work","launch":"../../c","source":{"type":"pacman","packages":["c"]}},
          {"id":"d e","name":"D","category":"Work","source":{"type":"pacman","packages":["d"]}},
          {"id":"f","name":"F","category":"Work","launch":"org.example.F.desktop","source":{"type":"pacman","packages":["f"]}},
          {"id":"g","name":"G","category":"Work","source":{"type":"pacman","packages":["g"]}}]}"#;
        for trusted in [false, true] {
            let c = parse_catalog(t, "x", trusted).unwrap();
            assert_eq!(
                c.apps.iter().map(|a| (a.id.as_str(), a.launch.as_str())).collect::<Vec<_>>(),
                [("f", "org.example.F.desktop"), ("g", "")]
            );
        }
        assert_eq!(parse_catalog(SAMPLE, "Sample", true).unwrap().apps.len(), 8, "the sample's entries all pass");
    }

    #[test]
    fn only_the_systems_catalog_names_an_icon_address_and_only_https() {
        let t = r#"{"name":"x","apps":[
          {"id":"a","name":"A","category":"Work","source":{"type":"pacman","packages":["a"]},"icon_url":"https://e.org/a.png"},
          {"id":"b","name":"B","category":"Work","source":{"type":"pacman","packages":["b"]},"icon_url":"http://e.org/b.png"}]}"#;
        let ours = parse_catalog(t, "x", true).unwrap();
        assert_eq!((ours.apps[0].icon_url.as_str(), ours.apps[1].icon_url.as_str()), ("https://e.org/a.png", ""));
        let added = parse_catalog(t, "x", false).unwrap();
        assert!(added.apps.iter().all(|a| a.icon_url.is_empty()), "an added repository cannot make Agora fetch an address");
        let c = parse_catalog(SAMPLE, "Sample", true).unwrap();
        assert!(c.apps.iter().find(|a| a.id == "pdfcraft").unwrap().icon_url.starts_with("https://raw.githubusercontent.com/"));
    }

    #[test]
    fn omarchy_plugins_are_listed_but_not_installable() {
        let t = r#"{"sources":[{"repo":"https://github.com/a/b","plugins":{"io.github.a.snake":{"category":"Widgets","tags":["games","quickshell"]}}}]}"#;
        let c = parse_omarchy(t, "Omarchy").unwrap();
        assert_eq!(c.apps[0].category, "Play");
        assert!(install_script(&c.apps[0]).is_none());
    }

    #[test]
    fn apps_for_one_edition_are_not_listed_in_another() {
        let c = parse_catalog(SAMPLE, "Sample", true).unwrap();
        let one = for_edition(c.clone(), "plain");
        let other = for_edition(c, "lab");
        assert!(one.apps.iter().all(|a| a.id != "ghidra"));
        assert!(other.apps.iter().any(|a| a.id == "ghidra") && other.apps.iter().any(|a| a.id == "krita"));
    }

    #[test]
    fn install_commands() {
        let c = parse_catalog(SAMPLE, "Sample", true).unwrap();
        let e = c.apps.iter().find(|a| a.id == "krita").unwrap();
        assert_eq!(install_script(e).unwrap(), "sudo pacman -S --needed krita");
        let a = c.apps.iter().find(|a| a.id == "pdfcraft").unwrap();
        assert_eq!(install_script(a).unwrap(), "yay -S --needed pdfcraft-bin");
    }

    #[test]
    fn an_app_names_its_publisher_and_a_publishers_apps_are_found() {
        let text = r#"{"name":"OS","apps":[
            {"id":"mail","name":"Mail","category":"Work","subcategory":"Email","source":{"type":"pacman","packages":["mail"]},"publisher":"Proton AG"},
            {"id":"pass","name":"Pass","category":"Work","subcategory":"Passwords","source":{"type":"pacman","packages":["pass"]},"publisher":"Proton AG"},
            {"id":"paint","name":"Paint","category":"Create","subcategory":"Graphics","source":{"type":"pacman","packages":["paint"]},"publisher":"KDE"},
            {"id":"own","name":"Own","category":"Work","subcategory":"Office","source":{"type":"pacman","packages":["own"]}}]}"#;
        let apps = parse_catalog(text, "OS", true).unwrap().apps;
        let all = listed(&apps, &Installed::default());
        assert_eq!(publisher_of(&apps[0]), "Proton AG");
        assert_eq!(publisher_of(&apps[3]), "OS", "none named: whose catalog it is, as before");
        assert_eq!(by_publisher(&apps, &all, "Proton AG"), vec![0, 1]);
        assert_eq!(by_publisher(&apps, &all, "proton ag"), vec![0, 1], "however it is typed");
        assert_eq!(by_publisher(&apps, &all, "OS"), vec![3]);
        assert!(by_publisher(&apps, &all, "Nobody").is_empty());
        // a catalog someone added cannot say its apps are another maker's: it is named itself
        let added = parse_catalog(text, "Some repo", false).unwrap().apps;
        assert_eq!(publisher_of(&added[0]), "Some repo");
    }

    #[test]
    fn a_replaced_catalog_has_another_mark() {
        // Agora, open while an update replaced the catalog, kept showing the old one (2026-11-29: the new apps were not there)
        assert_eq!(text_mark(""), 0);
        assert_ne!(text_mark(r#"{"apps":[]}"#), 0);
        assert_eq!(text_mark(r#"{"apps":[]}"#), text_mark(r#"{"apps":[]}"#));
        assert_ne!(text_mark(r#"{"apps":[]}"#), text_mark(r#"{"apps":[{"id":"lumo"}]}"#));
    }

    #[test]
    fn a_full_update_takes_only_known_aur_packages_from_the_aur() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let foreign = v(&["yggdrasil-settings", "heimdall-git", "yay", "spotify", "my-hand-built-thing", "own-build-git"]);
        let allowed = v(&["yay", "spotify", "own-build-git"]);
        // the operating system's own builds: one installed by hand here (not from a repository), two that came from its repository
        let local = v(&["own-build-git", "labyrinth-branding", "yggdrasil-panel"]);
        let skip = aur_ignore(&foreign, &allowed, &local);
        assert_eq!(skip, v(&["heimdall-git", "my-hand-built-thing", "own-build-git", "yggdrasil-settings"]));
        // what a repository has is updated from it: skipping it would hold back the operating system's own updates (2026-11-29:
        // "Update everything" left the panel's update in place three times, because every own build was skipped by name)
        assert!(!skip.contains(&"yggdrasil-panel".to_string()) && !skip.contains(&"labyrinth-branding".to_string()));
    }

    /// YGG-224: an AUR update a full update would hold back (its name is in the ignore list) is listed apart, not as one that
    /// will come; a repository's update is never held by an AUR rule.
    #[test]
    fn an_update_a_full_update_holds_back_is_listed_apart() {
        let up = |name: &str, aur: bool| Update {
            name: name.into(),
            old: "1".into(),
            new: "2".into(),
            aur,
            size: 0,
            repo: String::new(),
            replaces: vec![],
        };
        let ignore = ["my-hand-built-thing".to_string(), "heimdall-git".to_string()];
        let found = Found::split(vec![up("spotify", true), up("my-hand-built-thing", true), up("mesa", false)], &ignore);
        assert_eq!(found.updates.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["spotify", "mesa"]);
        assert_eq!(found.held.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["my-hand-built-thing"]);
        // allowed from now on (Agora remembers it): it moves to the updates that come
        let mut found = found;
        found.allow("my-hand-built-thing");
        assert!(found.held.is_empty());
        assert_eq!(found.updates.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["mesa", "my-hand-built-thing", "spotify"]);
    }

    /// The answers kept per package: written once each, read back, sorted, blank lines ignored.
    #[test]
    fn a_kept_answer_is_written_once() {
        let d = std::env::temp_dir().join(format!("agora-answers-{}", std::process::id()));
        let file = d.join("agora/aur-kept");
        add_lines(&file, &["b-thing".into(), "a-thing".into()]);
        add_lines(&file, &["a-thing".into()]);
        assert_eq!(lines(&file), ["a-thing", "b-thing"]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a-thing\nb-thing\n");
        assert!(lines(&d.join("none")).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    // ---- add-ons (YGG-402)

    /// What is installed, by package name.
    fn have(names: &[&str]) -> Installed {
        Installed { pacman: names.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn ids<'a>(apps: &'a [Entry], list: &[usize]) -> Vec<&'a str> {
        list.iter().map(|&i| apps[i].id.as_str()).collect()
    }

    /// The sample catalog as one edition lists it.
    fn sample(edition: &str) -> Vec<Entry> {
        for_edition(parse_catalog(SAMPLE, "Sample", true).unwrap(), edition).apps
    }

    fn at(apps: &[Entry], id: &str) -> usize {
        apps.iter().position(|a| a.id == id).unwrap_or_else(|| panic!("no {id}"))
    }

    #[test]
    fn an_add_on_is_hidden_without_its_parent_and_listed_with_it() {
        let apps = sample("plain");
        assert_eq!(apps[at(&apps, "krita-brushes")].addon_of, "krita");
        assert!(apps[at(&apps, "krita")].addon_of.is_empty());
        let none = have(&[]);
        assert_eq!(ids(&apps, &listed(&apps, &none)), ["krita", "pdfcraft", "gimp"], "no add-on without its parent");
        assert!(!shown(&apps, &none, &apps[at(&apps, "krita-brushes")]));
        // the add-on's own package installed does not list it: only its parent's does
        let alone = have(&["krita-brushes"]);
        assert_eq!(ids(&apps, &listed(&apps, &alone)), ["krita", "pdfcraft", "gimp"]);
        let with = have(&["krita"]);
        assert_eq!(ids(&apps, &listed(&apps, &with)), ["krita", "pdfcraft", "gimp", "krita-brushes", "krita-storyboard"]);
        // another app installed lists nobody else's add-ons
        assert_eq!(ids(&apps, &listed(&apps, &have(&["pdfcraft-bin"]))), ["krita", "pdfcraft", "gimp"]);
    }

    /// Every list is made from `listed`: the counts on Categories, a sub-category's page, a publisher's apps.
    #[test]
    fn the_lists_and_counts_leave_a_hidden_add_on_out() {
        let apps = sample("plain");
        let (none, with) = (have(&[]), have(&["krita"]));
        let (hidden, there) = (listed(&apps, &none), listed(&apps, &with));
        assert_eq!(subcategories(&apps, &hidden, "Create"), ["Graphics & design"], "Film has only an add-on in it");
        assert_eq!(subcategories(&apps, &there, "Create"), ["Film", "Graphics & design"]);
        assert_eq!(ids(&apps, &in_subcategory(&apps, &hidden, "Create", "Graphics & design")), ["krita", "gimp"]);
        assert_eq!(ids(&apps, &in_subcategory(&apps, &there, "Create", "Graphics & design")), ["krita", "gimp", "krita-brushes"]);
        assert!(in_subcategory(&apps, &hidden, "Create", "Film").is_empty());
        assert_eq!(by_publisher(&apps, &hidden, "Sample").len(), 3);
        assert_eq!(by_publisher(&apps, &there, "sample").len(), 5);
    }

    #[test]
    fn an_add_on_for_another_edition_is_hidden_there() {
        let plain = sample("plain");
        assert!(plain.iter().all(|a| a.id != "krita-lab-filters"));
        let lab = sample("lab");
        let with = have(&["krita"]);
        assert!(ids(&lab, &listed(&lab, &with)).contains(&"krita-lab-filters"));
        assert!(!ids(&lab, &listed(&lab, &have(&[]))).contains(&"krita-lab-filters"), "and there only with its parent");
        assert_eq!(ids(&lab, &addons_of(&lab, at(&lab, "krita"))), ["krita-brushes", "krita-storyboard", "krita-lab-filters"]);
        assert_eq!(ids(&plain, &addons_of(&plain, at(&plain, "krita"))), ["krita-brushes", "krita-storyboard"]);
    }

    /// An add-on whose parent this edition does not list is never shown, whatever is installed: it is not listed by the
    /// edition, and the rule itself hides one that has no parent among the apps. Nor can an add-on be a parent.
    #[test]
    fn an_add_on_whose_parent_is_not_in_this_edition_is_never_shown() {
        let everything = have(&["krita", "ghidra", "ghidra-scripts", "a", "b", "c", "d"]);
        let plain = sample("plain");
        assert!(plain.iter().all(|a| a.id != "ghidra-scripts"), "ghidra is the lab edition's");
        let lab = sample("lab");
        assert!(ids(&lab, &listed(&lab, &everything)).contains(&"ghidra-scripts"));
        // the rule alone, on a list nobody filtered
        let raw: Vec<Entry> = parse_catalog(SAMPLE, "Sample", true).unwrap().apps.into_iter().filter(|a| a.id != "ghidra").collect();
        let orphan = &raw[at(&raw, "ghidra-scripts")];
        assert_eq!(parent_of(&raw, orphan), None);
        assert!(!shown(&raw, &everything, orphan));
        assert_eq!(offer(&raw, &have(&[]), orphan), Offer::NeedsParent, "and it is never offered");
        // an add-on of an add-on, of itself, of nothing that exists; and a second entry taking a parent's id
        let t = r#"{"name":"x","apps":[
          {"id":"a","name":"A","category":"Work","source":{"type":"pacman","packages":["a"]}},
          {"id":"b","name":"B","category":"Work","source":{"type":"pacman","packages":["b"]},"addon_of":"a"},
          {"id":"c","name":"C","category":"Work","source":{"type":"pacman","packages":["c"]},"addon_of":"b"},
          {"id":"d","name":"D","category":"Work","source":{"type":"pacman","packages":["d"]},"addon_of":"d"},
          {"id":"e","name":"E","category":"Work","source":{"type":"pacman","packages":["e"]},"addon_of":"nothing"},
          {"id":"f","name":"F","category":"Work","source":{"type":"pacman","packages":["f"]},"addon_of":"../a"}]}"#;
        let c = parse_catalog(t, "x", true).unwrap();
        assert!(c.apps.iter().filter(|a| a.id != "a").all(|a| !shown(&c.apps, &everything, a) || a.id == "b"));
        let apps = for_edition(c, "plain").apps;
        assert_eq!(ids(&apps, &listed(&apps, &everything)), ["a", "b"]);
    }

    /// Modelled on the components test: `addon_of` is the operating system's catalog's alone. From an added repository
    /// the entry is an ordinary, unreviewed one: it can neither hide itself nor put itself on another app's page.
    #[test]
    fn a_repository_cannot_make_an_add_on() {
        let t = r#"{"name":"x","apps":[
          {"id":"krita","name":"Krita","category":"Create","source":{"type":"pacman","packages":["krita"]}},
          {"id":"extra","name":"Extra","category":"Create","source":{"type":"pacman","packages":["extra"]},"addon_of":"krita"}]}"#;
        let added = parse_catalog(t, "Some repo", false).unwrap();
        assert_eq!(added.apps.len(), 2);
        assert!(added.apps.iter().all(|a| a.addon_of.is_empty()));
        let ours = parse_catalog(t, "OS", true).unwrap();
        assert_eq!(ours.apps[1].addon_of, "krita");
        // beside the system's catalog (always first): the repository's entry is on nobody's page, and is listed as itself
        let mut apps = sample("plain");
        apps.extend(added.apps);
        let with = have(&["krita"]);
        assert_eq!(ids(&apps, &addons_of(&apps, at(&apps, "krita"))), ["krita-brushes", "krita-storyboard"]);
        assert!(ids(&apps, &listed(&apps, &have(&[]))).contains(&"extra"));
        // nor does a repository's entry with a parent's id become the parent
        let extra = apps.len() - 1;
        assert!(addons_of(&apps, extra - 1).is_empty(), "the repository's own krita has no add-ons");
        assert_eq!(parent_of(&apps, &apps[at(&apps, "krita-brushes")]), Some(0));
        assert!(shown(&apps, &with, &apps[at(&apps, "krita-brushes")]));
        // and a wrong type for the key is no add-on
        let odd = r#"{"apps":[{"id":"a","name":"A","source":{"type":"pacman","packages":["a"]},"addon_of":["krita"]}]}"#;
        assert!(parse_catalog(odd, "OS", true).unwrap().apps[0].addon_of.is_empty());
    }

    #[test]
    fn search_hides_an_add_on_and_shows_it_with_its_parent() {
        let apps = sample("plain");
        let find = |installed: &Installed, q: &str| ids(&apps, &search(&apps, &listed(&apps, installed), q)).join(" ");
        let (none, with) = (have(&[]), have(&["krita"]));
        assert_eq!(find(&none, "brush"), "");
        assert_eq!(find(&none, "storyboard"), "");
        assert_eq!(find(&none, "krita"), "krita", "its add-ons name it in their subtitles: still not found");
        assert_eq!(find(&with, "brush"), "krita-brushes");
        assert_eq!(find(&with, "krita"), "krita krita-brushes krita-storyboard", "the app itself first");
        assert_eq!(find(&with, "lab filters"), "", "another edition's");
        // as before for everything else
        assert_eq!(find(&none, "PDF tools"), "pdfcraft");
        assert_eq!(find(&none, "create"), "krita gimp");
        assert_eq!(find(&none, "nothing-like-this"), "");
    }

    /// A component counts as an add-on's parent by its own package (its `pkgbuild`), not by everything it brings: with
    /// one of its extra packages gone the app's page still has its add-ons.
    #[test]
    fn a_components_own_package_is_what_its_add_ons_ask_for() {
        let text = r#"{"components":[
            {"id":"sarina","pkgbuild":"sarina-git","packages":["espeak-ng","bubblewrap"]},
            {"id":"steam","packages":["steam","gamemode"]},
            {"id":"pass","pkgbuild":"pass-bin","installed_as":{"pass-bin":["pass"]}}]}"#;
        let on = |names: &[&str]| {
            let pacman: HashSet<String> = names.iter().map(|s| s.to_string()).collect();
            Installed { components: component_packages(text, &pacman), own: component_own(text, &pacman), pacman, ..Default::default() }
        };
        assert_eq!(on(&[]).own, [("sarina".to_string(), "sarina-git".to_string()), ("pass".to_string(), "pass-bin".to_string())]);
        let mut apps = sample("plain");
        let (sarina, steam, addon) = (at(&apps, "krita"), at(&apps, "pdfcraft"), at(&apps, "krita-brushes"));
        apps[sarina].source = Source::Component("sarina".into());
        apps[steam].source = Source::Component("steam".into());
        let own_only = on(&["sarina-git"]);
        assert!(!own_only.has(&apps[sarina]), "the component is not whole");
        assert!(own_only.has_own(&apps[sarina]));
        assert!(shown(&apps, &own_only, &apps[addon]));
        let extras_only = on(&["espeak-ng", "bubblewrap"]);
        assert!(!extras_only.has_own(&apps[sarina]) && !shown(&apps, &extras_only, &apps[addon]));
        // a component without a recipe of its own: all of it, as `has`
        assert!(!on(&["steam"]).has_own(&apps[steam]));
        assert!(on(&["steam", "gamemode"]).has_own(&apps[steam]));
        // the own package under its twin's name
        apps[steam].source = Source::Component("pass".into());
        assert!(on(&["pass"]).has_own(&apps[steam]));
        // a component the file does not know is not installed
        apps[steam].source = Source::Component("unknown".into());
        assert!(!on(&["steam", "sarina-git"]).has_own(&apps[steam]));
    }

    #[test]
    fn an_installed_add_on_opens_only_when_it_has_something_to_start() {
        let apps = sample("plain");
        let e = |id: &str| &apps[at(&apps, id)];
        let all = have(&["krita", "krita-brushes", "krita-storyboard", "krita-storyboard-data"]);
        assert_eq!(offer(&apps, &all, e("krita")), Offer::Open, "an app without `launch` opens by its id, as before");
        assert_eq!(offer(&apps, &all, e("krita-brushes")), Offer::Installed);
        assert_eq!(offer(&apps, &all, e("krita-storyboard")), Offer::Open, "it names what to start");
        let parent_only = have(&["krita"]);
        assert_eq!(offer(&apps, &parent_only, e("krita-brushes")), Offer::Get);
        assert_eq!(offer(&apps, &have(&[]), e("krita-brushes")), Offer::NeedsParent);
        assert_eq!(offer(&apps, &have(&[]), e("krita")), Offer::Get);
        // half of an add-on without its parent is still not to be had
        assert_eq!(offer(&apps, &have(&["krita-storyboard-data"]), e("krita-storyboard")), Offer::NeedsParent);
        // an update for an installed add-on is offered, with its parent and without it
        let mut updated = all.clone();
        updated.updates = vec!["krita-brushes".into()];
        assert_eq!(offer(&apps, &updated, e("krita-brushes")), Offer::Update);
        assert_eq!(ids(&apps, &with_updates(&apps, &updated)), ["krita-brushes"]);
        let mut orphaned = have(&["krita-brushes"]);
        orphaned.updates = vec!["krita-brushes".into()];
        assert!(!shown(&apps, &orphaned, e("krita-brushes")), "no list shows it");
        assert_eq!(offer(&apps, &orphaned, e("krita-brushes")), Offer::Update);
        assert_eq!(ids(&apps, &with_updates(&apps, &orphaned)), ["krita-brushes"], "but its update is");
        orphaned.updates.clear();
        assert_eq!(offer(&apps, &orphaned, e("krita-brushes")), Offer::Installed);
        // the page of an add-on that cannot be had does not show the command that would install it either
        assert_eq!(shown_install_script(&apps, &have(&[]), e("krita-brushes")), None);
        assert_eq!(shown_install_script(&apps, &have(&["krita-storyboard-data"]), e("krita-storyboard")), None);
        assert_eq!(shown_install_script(&apps, &parent_only, e("krita-brushes")).unwrap(), "sudo pacman -S --needed krita-brushes");
        assert_eq!(shown_install_script(&apps, &all, e("krita-brushes")).unwrap(), "sudo pacman -S --needed krita-brushes");
        assert_eq!(shown_install_script(&apps, &have(&[]), e("krita")).unwrap(), "sudo pacman -S --needed krita", "an app: as before");
        // a plugin is viewed, whatever else
        let plugin = parse_omarchy(r#"{"sources":[{"repo":"https://github.com/a/b","plugins":{"io.a.x":{}}}]}"#, "Omarchy").unwrap();
        assert_eq!(offer(&plugin.apps, &all, &plugin.apps[0]), Offer::View);
        assert!(plugin.apps[0].addon_of.is_empty());
    }

    /// Removing an app takes its installed add-ons first: from the repositories in one pacman call with the add-ons'
    /// packages named first, a component after a call for the add-ons.
    #[test]
    fn an_apps_installed_add_ons_are_removed_first() {
        let mut apps = sample("lab");
        let krita = at(&apps, "krita");
        let on = have(&["krita", "krita-brushes", "krita-storyboard-data", "pdfcraft-bin"]);
        // installed add-ons: the whole one and the half one; not the one that is not there
        let theirs = installed_addons(&apps, &on, krita);
        assert_eq!(ids(&apps, &theirs), ["krita-brushes", "krita-storyboard"]);
        let whole = |apps: &[Entry], on: &Installed| {
            let theirs: Vec<&Entry> = installed_addons(apps, on, krita).into_iter().map(|i| &apps[i]).collect();
            removal(&apps[krita], &theirs, on)
        };
        let order = |apps: &[Entry], on: &Installed| whole(apps, on).into_iter().map(|step| step.0).collect::<Vec<_>>();
        // what each step removes, as the store names it
        let titles = |apps: &[Entry], on: &Installed| whole(apps, on).into_iter().map(|step| step.1).collect::<Vec<_>>();
        let title = |apps: &[Entry], id: &str| apps[at(apps, id)].name.clone();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            order(&apps, &on),
            [Source::Pacman(names(&["krita-brushes", "krita-storyboard-data", "krita"]))],
            "only what is installed of an add-on is named, and the app last"
        );
        let (brushes, storyboard, app) = (title(&apps, "krita-brushes"), title(&apps, "krita-storyboard"), title(&apps, "krita"));
        assert_eq!(titles(&apps, &on), [[brushes.clone(), storyboard.clone(), app.clone()]], "one step removes all three");
        let os = Some(vec!["/usr/bin/os-apps".to_string()]);
        assert_eq!(
            remove_script_all_with(&order(&apps, &on), os.clone()).unwrap(),
            "sudo pacman -Rs krita-brushes krita-storyboard-data krita"
        );
        // no add-on installed: the app alone, as before
        assert!(installed_addons(&apps, &have(&["krita"]), krita).is_empty());
        assert_eq!(order(&apps, &have(&["krita"])), [Source::Pacman(names(&["krita"]))]);
        // an app from the AUR is removed by pacman too
        apps[krita].source = Source::Aur(names(&["krita"]));
        assert_eq!(order(&apps, &on), [Source::Pacman(names(&["krita-brushes", "krita-storyboard-data", "krita"]))]);
        // a component: its add-ons' packages first, then the component's own removal
        apps[krita].source = Source::Component("sarina".into());
        let steps = order(&apps, &on);
        assert_eq!(steps, [Source::Pacman(names(&["krita-brushes", "krita-storyboard-data"])), Source::Component("sarina".into())]);
        assert_eq!(titles(&apps, &on), [vec![brushes, storyboard], vec![app]], "the first step's, then the app");
        assert_eq!(
            remove_script_all_with(&steps, os.clone()).unwrap(),
            "sudo pacman -Rs krita-brushes krita-storyboard-data && /usr/bin/os-apps remove sarina"
        );
        assert_eq!(remove_script_all_with(&steps, None), None, "no component command: no half removal");
        assert_eq!(remove_script_all_with(&[], os.clone()), None);
        // an add-on from Flathub is a step of its own, between the package calls it parts
        let filters = at(&apps, "krita-lab-filters");
        apps[filters].source = Source::Flatpak("org.example.Filters".into());
        let mut mixed = have(&["krita-brushes", "krita-storyboard", "krita-storyboard-data"]);
        mixed.flatpak.insert("org.example.Filters".into());
        apps[krita].source = Source::Pacman(names(&["krita"]));
        assert_eq!(
            order(&apps, &mixed),
            [
                Source::Pacman(names(&["krita-brushes", "krita-storyboard", "krita-storyboard-data"])),
                Source::Flatpak("org.example.Filters".into()),
                Source::Pacman(names(&["krita"])),
            ]
        );
        assert_eq!(
            remove_script_all_with(&order(&apps, &mixed), os).unwrap(),
            "sudo pacman -Rs krita-brushes krita-storyboard krita-storyboard-data && flatpak uninstall org.example.Filters && sudo pacman -Rs krita"
        );
        // a package two add-ons share is named once
        let brushes = at(&apps, "krita-brushes");
        apps[brushes].source = Source::Pacman(names(&["krita-brushes", "krita-storyboard-data"]));
        apps[filters].source = Source::Pacman(names(&["krita-lab-filters"]));
        assert_eq!(order(&apps, &on), [Source::Pacman(names(&["krita-brushes", "krita-storyboard-data", "krita"]))]);
        // an add-on that is part of the base system is not removed from here
        apps[brushes].preinstalled = true;
        assert_eq!(ids(&apps, &installed_addons(&apps, &on, krita)), ["krita-storyboard"]);
        // and another app's add-ons are not this one's
        assert!(installed_addons(&apps, &have(&["ghidra", "krita-brushes"]), at(&apps, "ghidra")).is_empty());
    }

    /// Jobs of one family that would cross wait: an add-on asked for while its parent is being removed would bring the
    /// parent's package back by dependency (the half set-up parent add-ons are hidden to avoid), and an app removed while
    /// an add-on of it is still being installed is refused by pacman.
    #[test]
    fn an_add_on_waits_while_its_parent_leaves_and_an_app_while_its_add_ons_work() {
        let apps = sample("plain");
        let (krita, brushes, story, gimp) =
            (at(&apps, "krita"), at(&apps, "krita-brushes"), at(&apps, "krita-storyboard"), at(&apps, "gimp"));
        let no = |_: usize| false;
        for i in 0..apps.len() {
            assert!(!must_wait(&apps, i, false, no, no) && !must_wait(&apps, i, true, no, no), "nothing at work: nothing waits");
        }
        // the parent on its way out: nothing is done to its add-ons meanwhile; nobody else waits
        let leaving = |i: usize| i == krita;
        assert!(must_wait(&apps, brushes, false, leaving, no), "not installed: its package would bring Krita back");
        assert!(must_wait(&apps, story, false, leaving, no));
        assert!(must_wait(&apps, brushes, true, leaving, no), "nor removed: the parent's job is doing that");
        assert!(!must_wait(&apps, gimp, false, leaving, no));
        assert!(
            !must_wait(&apps, krita, false, leaving, no) && !must_wait(&apps, krita, true, leaving, no),
            "its own job is not its family"
        );
        // a parent that is only at work (an update) holds nothing: the add-on asks whether it leaves
        assert!(!must_wait(&apps, brushes, false, no, |i| i == krita));
        // an add-on at work: its parent is not removed meanwhile, but may be updated; other apps and add-ons are free
        let busy = |i: usize| i == brushes;
        assert!(must_wait(&apps, krita, true, no, busy));
        assert!(!must_wait(&apps, krita, false, no, busy));
        assert!(!must_wait(&apps, gimp, true, no, busy));
        assert!(!must_wait(&apps, story, false, no, busy) && !must_wait(&apps, story, true, no, busy));
        // an entry that is not there waits for nothing
        assert!(!must_wait(&apps, apps.len(), true, leaving, busy));
    }
}
