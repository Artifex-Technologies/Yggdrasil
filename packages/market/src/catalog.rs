//! What the Marketplace lists and where it comes from: the operating system's own catalog (reviewed; declared in its `packages`
//! integration, see Yggdrasil's docs/INTEGRATIONS.md), repositories the user adds (a catalog file, or Omarchy's plugin registry), and
//! what is installed. Nothing here installs anything by itself;
//! `install_script` and `remove_script` build the command that runs in a terminal, where the password prompt and the output are visible.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use serde_json::{json, Value};

/// The operating system's `packages` integration, if it has one.
fn os() -> Option<&'static yggdrasil_conf::integrations::Integration> {
    static OS: std::sync::OnceLock<Option<yggdrasil_conf::integrations::Integration>> = std::sync::OnceLock::new();
    OS.get_or_init(|| yggdrasil_conf::integrations::first("packages")).as_ref()
}

/// Whose reviewed catalog this is ("Reviewed by ..."): the integration's `name`, else the system's name from /etc/os-release.
pub fn os_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        os().and_then(|i| i.get("name")).map(str::to_string).or_else(|| os_release("NAME")).unwrap_or_else(|| "this system".into())
    })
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

/// The apps of one publisher (by `publisher_of`, however the name is typed), in the catalog's order.
pub fn by_publisher(apps: &[Entry], publisher: &str) -> Vec<usize> {
    let want = publisher.trim().to_lowercase();
    (0..apps.len()).filter(|&i| publisher_of(&apps[i]).trim().to_lowercase() == want).collect()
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

/// Which edition of the OS this is: the integration's `edition`, else ID from /etc/os-release (AGORA_EDITION tries another). Apps a
/// catalog marks for some editions only are not listed in the others.
pub fn edition() -> String {
    if let Ok(e) = std::env::var("AGORA_EDITION") {
        return e.to_lowercase();
    }
    os().and_then(|i| i.get("edition")).map(str::to_string).or_else(|| os_release("ID")).unwrap_or_default().to_lowercase()
}

/// The apps of `catalog` that this edition lists.
pub fn for_edition(mut c: Catalog, edition: &str) -> Catalog {
    c.apps.retain(|a| a.editions.is_empty() || a.editions.iter().any(|e| e == edition));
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
        // package and app names go to a shell: refuse anything but plain names
        let plain = |x: &str| !x.is_empty() && x.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+@".contains(c));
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
            tags: strings(&a["tags"]),
            from: from.to_string(),
            publisher: if trusted { s(a, "publisher") } else { String::new() },
            launch: s(a, "launch"),
            editions: if trusted { strings(&a["editions"]) } else { vec![] },
            repo: if trusted && s(a, "repo").starts_with("https://") { s(a, "repo") } else { String::new() },
            preinstalled: trusted && a.get("preinstalled").and_then(|p| p.as_bool()).unwrap_or(false),
            appstream: if trusted { s(a, "appstream") } else { String::new() },
            flathub: if trusted { s(a, "flathub") } else { String::new() },
            logo: if trusted { s(a, "logo") } else { String::new() },
            icon_url: Some(s(a, "icon_url")).filter(|u| trusted && crate::vendor::fetchable(u)).unwrap_or_default(),
            recommends: if trusted { strings(&a["recommends"]) } else { vec![] },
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
            let mut note = String::from("An Omarchy shell plugin (QML for Quickshell). It runs unsandboxed with your user's permissions in Omarchy's shell, and the listing's checks are a pattern scan, not an audit.");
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
        return Err("only https:// addresses are accepted".into());
    }
    let out = std::process::Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--max-time", "60", "--max-filesize", "40000000", url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err("could not download it".into());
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
    /// package names with an update waiting
    pub updates: Vec<String>,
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
    // updates are looked for separately (they need the network): see check_updates
    Installed { pacman, flatpak, components, updates: vec![] }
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
            let p = p
                .into_iter()
                .map(|name| {
                    if pacman.contains(&name) {
                        return name;
                    }
                    strings(&x["installed_as"][name.as_str()]).into_iter().find(|t| pacman.contains(t)).unwrap_or(name)
                })
                .collect();
            (s(x, "id"), p)
        })
        .collect()
}

impl Installed {
    pub fn has(&self, e: &Entry) -> bool {
        match &e.source {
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
    Some(match &e.source {
        Source::Pacman(p) | Source::Aur(p) => format!("sudo pacman -Rs {}", p.join(" ")),
        Source::Flatpak(a) => format!("flatpak uninstall {a}"),
        Source::Component(c) => format!("{} remove {c}", component_command()?.join(" ")),
        Source::Plugin { .. } => return None,
    })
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
/// (anyone can publish one) would replace it. An own build (`local`) is skipped only while it is such a package: the names are
/// given to pacman's `--ignore`, which holds back a repository's update too, so one that came from the operating system's
/// repository must not be in the list, or its updates never arrive.
pub fn aur_ignore(foreign: &[String], aur_allowed: &[String], local: &[String]) -> Vec<String> {
    let mut v: Vec<String> = foreign.iter().filter(|p| !aur_allowed.contains(p) || local.contains(p)).cloned().collect();
    v.sort();
    v.dedup();
    v
}

/// The packages installed from outside the repositories (pacman -Qmq).
pub fn foreign_packages() -> Vec<String> {
    std::process::Command::new("pacman")
        .arg("-Qmq")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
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

fn newer(new: &str, old: &str) -> bool {
    std::process::Command::new("vercmp").args([new, old]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1").unwrap_or(true)
}

/// What a look for updates found: the updates a full update takes, and the AUR updates it holds back (YGG-224: a package
/// installed outside Agora, whose name goes to pacman's `--ignore`, `aur_ignore`), each sorted by name.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub updates: Vec<Update>,
    pub held: Vec<Update>,
}

impl Found {
    /// Splits a list by the names a full update ignores.
    pub fn split(list: Vec<Update>, ignore: &[String]) -> Found {
        let (held, updates) = list.into_iter().partition(|u| u.aur && ignore.contains(&u.name));
        Found { updates, held }
    }

    /// A held package that may update from the AUR from now on (remembered by the caller): it joins the updates.
    pub fn allow(&mut self, name: &str) {
        let (now, still): (Vec<Update>, Vec<Update>) = std::mem::take(&mut self.held).into_iter().partition(|u| u.name == name);
        self.held = still;
        self.updates.extend(now);
        self.updates.sort_by(|a, b| a.name.cmp(&b.name));
    }
}

/// What can be updated right now: the repositories asked afresh through the shared checker (packages/updates: a private copy of the
/// sync databases refreshed without root, like checkupdates does), the AUR through yay; the operating system's own builds and anything
/// that would go backwards are left out, and what a full update would hold back is listed apart. Needs the network.
pub fn check_updates() -> Found {
    let mut out = yggdrasil_updates::check_repos(false).updates;
    let skip = local_builds();
    for u in yggdrasil_updates::parse_updates(&run("yay", &["-Qua"]), true) {
        if !skip.contains(&u.name) && newer(&u.new, &u.old) && !out.iter().any(|x| x.name == u.name) {
            out.push(u);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Found::split(out, &aur_ignore(&foreign_packages(), &aur_allowed(), &skip))
}

/// Distinct sub-categories of a category, sorted.
pub fn subcategories(apps: &[Entry], category: &str) -> Vec<String> {
    let set: BTreeSet<String> =
        apps.iter().filter(|a| a.category == category && !a.subcategory.is_empty()).map(|a| a.subcategory.clone()).collect();
    set.into_iter().collect()
}

#[cfg(test)]
pub const SAMPLE: &str = include_str!("../test-catalog.json");

#[cfg(test)]
mod tests {
    use super::*;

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
          {"id":"c","name":"C","category":"Work","reviewed":true,"source":{"type":"pacman","packages":["fine"]}}]}"#;
        let c = parse_catalog(t, "x", false).unwrap();
        assert_eq!(c.apps.len(), 1);
        assert_eq!(c.apps[0].id, "c");
        assert!(!c.apps[0].reviewed, "an added repository cannot mark itself reviewed");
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
        assert_eq!(publisher_of(&apps[0]), "Proton AG");
        assert_eq!(publisher_of(&apps[3]), "OS", "none named: whose catalog it is, as before");
        assert_eq!(by_publisher(&apps, "Proton AG"), vec![0, 1]);
        assert_eq!(by_publisher(&apps, "proton ag"), vec![0, 1], "however it is typed");
        assert_eq!(by_publisher(&apps, "OS"), vec![3]);
        assert!(by_publisher(&apps, "Nobody").is_empty());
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
        let up = |name: &str, aur: bool| Update { name: name.into(), old: "1".into(), new: "2".into(), aur, size: 0, repo: String::new() };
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
}
