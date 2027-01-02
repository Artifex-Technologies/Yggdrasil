//! The OS's lists: the browsers offered (and what choosing them means), the optional parts and the components they install,
//! and the files the default browser is written into (mimeapps.list, the dock's pins).

use std::collections::HashSet;

use crate::py::{decode, universal};
use crate::pyjson::{loads, Dict, Py, OTHER_NESTING};
use yggdrasil_conf::needs::{self, Need};

/// The keys that make a browser the default (as /etc/xdg/mimeapps.list sets them).
pub const BROWSER_MIME: [&str; 6] = [
    "x-scheme-handler/http",
    "x-scheme-handler/https",
    "x-scheme-handler/about",
    "x-scheme-handler/unknown",
    "text/html",
    "application/xhtml+xml",
];

/// The entries listed under `key` in one of the OS's JSON files that have an id (text, as the window reads them); none when
/// the file cannot be read or is not such a list.
pub fn entries(path: Option<&str>, key: &str) -> Vec<Py> {
    let Some(path) = path else { return vec![] };
    let Ok(bytes) = std::fs::read(path) else {
        return vec![];
    };
    let Ok(text) = decode(&bytes) else {
        return vec![];
    };
    let Ok(data) = loads(&universal(&text), OTHER_NESTING) else {
        return vec![];
    };
    match data.get(key) {
        Some(Py::List(items)) => {
            items.iter().filter(|x| x.as_dict().is_some() && x.at("id").as_str().is_some_and(|i| !i.is_empty())).cloned().collect()
        }
        _ => vec![],
    }
}

/// An entry's id (entries() made sure it is text).
pub fn id(entry: &Py) -> String {
    entry.at("id").as_str().unwrap_or("").to_string()
}

/// The text items of a list in one of the OS's files (a list is expected there; anything else is no list).
pub fn texts(v: &Py) -> Vec<String> {
    match v {
        Py::List(l) => l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => vec![],
    }
}

/// What a person calls the entries that `packages` are of: each one's name once, and a package itself where there is none.
pub fn names(catalog: &[Py], packages: &[String]) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for package in packages {
        let entry = catalog.iter().find(|b| texts(b.at("packages")).contains(package));
        let name = entry.and_then(|b| b.at("name").as_str()).filter(|n| !n.is_empty()).unwrap_or(package).to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// What choosing browsers means.
#[derive(Debug, PartialEq)]
pub struct BrowserPlan {
    /// the repository packages of the others (only those installed are removed)
    pub remove: Vec<String>,
    /// the chosen ones' packages
    pub install: Vec<String>,
    /// the chosen ones' Flathub apps
    pub flatpaks: Vec<String>,
}

pub fn browser_plan(catalog: &[Py], chosen: &[String]) -> BrowserPlan {
    let (mut remove, mut install, mut flatpaks) = (vec![], vec![], vec![]);
    for b in catalog {
        let pk = texts(b.at("packages"));
        if chosen.contains(&id(b)) {
            install.extend(pk);
            if let Some(f) = b.at("flatpak").as_str().filter(|f| !f.is_empty()) {
                flatpaks.push(f.to_string());
            }
        } else {
            remove.extend(pk);
        }
    }
    let keep: HashSet<&String> = install.iter().collect();
    let remove = remove.iter().filter(|x| !keep.contains(x)).cloned().collect();
    BrowserPlan { remove, install, flatpaks }
}

fn lstrip(s: &str) -> &str {
    s.trim_start_matches(pycompat::isspace)
}

/// /etc/xdg/mimeapps.list with `desktop` opening web links and pages (the keys added under [Default Applications] if missing).
pub fn mimeapps_with_browser(text: &str, desktop: &str) -> String {
    let mut lines: Vec<String> = pycompat::splitlines(text).into_iter().map(str::to_string).collect();
    if !lines.iter().any(|l| pycompat::strip(l) == "[Default Applications]") {
        lines.push("[Default Applications]".into());
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<String> = vec![];
    for l in &lines {
        let k = pycompat::strip(l.split('=').next().unwrap_or(""));
        match BROWSER_MIME.iter().find(|m| **m == k) {
            Some(m) if l.contains('=') && !lstrip(l).starts_with('#') => {
                out.push(format!("{k}={desktop}"));
                seen.insert(m);
            }
            _ => out.push(l.clone()),
        }
    }
    let at = out.iter().position(|l| pycompat::strip(l) == "[Default Applications]").map_or(0, |i| i + 1);
    for k in BROWSER_MIME.iter().filter(|k| !seen.contains(*k)).rev() {
        out.insert(at, format!("{k}={desktop}"));
    }
    out.join("\n") + "\n"
}

/// The dock's pinned apps with the browser pinned there (any of `browser_ids`) replaced by the default one, or taken out when
/// there is none; other browsers pinned are taken out.
pub fn dock_with_browser(text: &str, browser_ids: &HashSet<String>, default_id: Option<&str>) -> String {
    let mut out: Vec<&str> = vec![];
    let mut placed = false;
    for l in pycompat::splitlines(text) {
        if browser_ids.contains(pycompat::strip(l)) && !lstrip(l).starts_with('#') {
            if let (Some(d), false) = (default_id, placed) {
                out.push(d);
                placed = true;
            }
            continue;
        }
        out.push(l);
    }
    out.join("\n") + "\n"
}

/// The OS's optional components by id (the integration's "components" file): an id given twice keeps its first place and
/// takes the last entry.
pub fn components(path: Option<&str>) -> Dict {
    let mut d = Dict::default();
    for c in entries(path, "components") {
        d.insert(id(&c), c);
    }
    d
}

/// The names pacman knows a component by (a pkgbuild component installs its own name).
pub fn component_packages(c: &Py) -> Vec<String> {
    let mut v = texts(c.at("packages"));
    v.extend(texts(c.at("aur")));
    if let Some(p) = c.at("pkgbuild").as_str().filter(|p| !p.is_empty()) {
        v.push(p.to_string());
    }
    v
}

/// The OS's base system (the integration's "base_packages" file): one package name a line, '#' starting a comment. None when
/// the OS names no such file or it cannot be read: then only what a chosen part needs is kept.
pub fn base_packages(path: Option<&str>) -> HashSet<String> {
    let Some(text) = path.and_then(|p| std::fs::read(p).ok()).and_then(|b| decode(&b).ok()) else {
        return HashSet::new();
    };
    universal(&text).lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// A component's name for messages (its id when it has none in text).
pub fn component_name(comps: &Dict, cid: &str) -> String {
    comps.get(cid).and_then(|c| c.at("name").as_str()).unwrap_or(cid).to_string()
}

/// What an optional part `needs` of the new system (yggdrasil_conf::needs). None: something that is not known here, or no list of words;
/// such a part is not installed anywhere.
pub fn needs(e: &Py) -> Option<Vec<Need>> {
    match e.get("needs") {
        None => Some(vec![]),
        Some(words) => needs::read(words.as_list()?.iter().map(Py::as_str)),
    }
}

/// What choosing optional parts means for the new system.
#[derive(Debug, PartialEq)]
pub struct ExtrasPlan {
    /// the packages of parts not chosen that the system has (and the chosen ones do not need, and the base system has not)
    pub remove: Vec<String>,
    /// the chosen components it already has (kept: their services are switched on)
    pub keep: Vec<String>,
    /// the chosen components it lacks (installed at the first login; they need the internet)
    pub queue: Vec<String>,
}

/// `base`: the OS's base system (base_packages), never removed: a component that also names one of its packages leaves it.
pub fn extras_plan(catalog: &[Py], chosen: &[String], comps: &Dict, installed: &HashSet<String>, base: &HashSet<String>) -> ExtrasPlan {
    let (mut keep, mut queue, mut drop) = (vec![], vec![], vec![]);
    for e in catalog {
        for cid in texts(e.at("components")) {
            let Some(c) = comps.get(&cid) else { continue };
            if chosen.contains(&id(e)) {
                if component_packages(c).iter().all(|x| installed.contains(x)) {
                    keep.push(cid);
                } else if !queue.contains(&cid) {
                    queue.push(cid);
                }
            } else {
                drop.push(cid);
            }
        }
    }
    let wanted: HashSet<String> =
        keep.iter().chain(queue.iter()).flat_map(|cid| comps.get(cid).map(component_packages).unwrap_or_default()).collect();
    let mut remove: Vec<String> = vec![];
    for cid in &drop {
        for x in comps.get(cid).map(component_packages).unwrap_or_default() {
            if installed.contains(&x) && !wanted.contains(&x) && !base.contains(&x) && !remove.contains(&x) {
                remove.push(x);
            }
        }
    }
    ExtrasPlan { remove, keep, queue }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conf::tempdir::Dir;

    const BROWSERS: &str = r#"{"browsers": [
        {"id": "vivaldi", "name": "Vivaldi", "chosen": true, "packages": ["vivaldi", "vivaldi-ffmpeg-codecs"], "desktop": ["vivaldi-stable.desktop"]},
        {"id": "firefox", "name": "Firefox", "packages": ["firefox"], "desktop": ["firefox.desktop"]},
        {"id": "librewolf", "name": "LibreWolf", "packages": ["librewolf"], "desktop": ["librewolf.desktop"]},
        {"id": "example", "name": "Example Browser", "flatpak": "org.example.Browser", "desktop": ["org.example.Browser.desktop"]},
        {"name": "no id"}]}"#;
    const EXTRAS: &str = r#"{"extras": [{"id": "assistant", "name": "Assistant", "components": ["assistant"]},
        {"id": "monitor", "name": "Monitor", "components": ["monitor"]}]}"#;
    const COMPONENTS: &str = r#"{"components": [{"id": "assistant", "packages": ["assistant-git"]},
        {"id": "monitor", "packages": ["monitor-git", "clamav"], "enable_system": ["monitor.service"]}]}"#;

    fn written(d: &Dir, name: &str, text: &str) -> String {
        let p = d.path().join(name);
        std::fs::write(&p, text).unwrap();
        p.to_str().unwrap().to_string()
    }

    fn ids(v: &[Py]) -> Vec<String> {
        v.iter().map(id).collect()
    }

    fn sv(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn entries_without_an_id_are_left_out() {
        let d = Dir::new();
        let cat = entries(Some(&written(&d, "b.json", BROWSERS)), "browsers");
        assert_eq!(ids(&cat), ["vivaldi", "firefox", "librewolf", "example"]);
        assert!(entries(Some("/nonexistent.json"), "browsers").is_empty());
        assert!(entries(None, "browsers").is_empty());
        assert!(entries(Some(&written(&d, "l.json", r#"[{"id": "x"}]"#)), "browsers").is_empty(), "not an object at the top");
        assert!(entries(Some(&written(&d, "o.json", r#"{"browsers": {"id": "x"}}"#)), "browsers").is_empty());
        assert_eq!(
            ids(&entries(
                Some(&written(&d, "n.json", r#"{"browsers": [{"id": 5}, {"id": ["x"]}, {"id": ""}, {"id": "ok"}]}"#)),
                "browsers"
            )),
            ["ok"]
        );
    }

    #[test]
    fn a_choice_removes_the_others_and_installs_its_own() {
        let d = Dir::new();
        let cat = entries(Some(&written(&d, "b.json", BROWSERS)), "browsers");
        let p = browser_plan(&cat, &sv(&["librewolf", "example"]));
        assert_eq!(p.remove, ["vivaldi", "vivaldi-ffmpeg-codecs", "firefox"]);
        assert_eq!(p.install, ["librewolf"]);
        assert_eq!(p.flatpaks, ["org.example.Browser"]);
        let none = browser_plan(&cat, &[]);
        assert!(none.install.is_empty() && none.flatpaks.is_empty());
        // a person reads a browser's name, once, and a package's where the list has none
        let named = entries(
            Some(&written(
                &d,
                "named.json",
                r#"{"browsers": [{"id": "v", "name": "Vivaldi", "packages": ["vivaldi", "vivaldi-codecs"]}]}"#,
            )),
            "browsers",
        );
        assert_eq!(names(&named, &sv(&["vivaldi", "vivaldi-codecs", "firefox"])), ["Vivaldi", "firefox"]);
        let odd = entries(
            Some(&written(
                &d,
                "odd.json",
                r#"{"browsers": [{"id": "a", "packages": "abc", "flatpak": 5}, {"id": "b", "packages": ["b", 7]}]}"#,
            )),
            "browsers",
        );
        assert_eq!(browser_plan(&odd, &sv(&["a"])), BrowserPlan { remove: sv(&["b"]), install: vec![], flatpaks: vec![] });
    }

    #[test]
    fn the_default_browser_opens_links_and_sits_in_the_dock() {
        let mime = "# comment\n[Default Applications]\nx-scheme-handler/http=vivaldi-stable.desktop\ntext/html=vivaldi-stable.desktop\nvideo/mp4=yggdrasil-player.desktop\n";
        let out = mimeapps_with_browser(mime, "librewolf.desktop");
        assert!(out.contains("x-scheme-handler/http=librewolf.desktop"));
        assert!(out.contains("x-scheme-handler/https=librewolf.desktop"), "a missing key is added");
        assert!(out.contains("video/mp4=yggdrasil-player.desktop"));
        assert!(!out.contains("vivaldi"));
        assert!(mimeapps_with_browser("", "x.desktop").contains("text/html=x.desktop"));
        let dock = "# pins\nminos\nvivaldi-stable\nfirefox\nsteam\n";
        let ids: HashSet<String> = sv(&["vivaldi-stable", "firefox", "librewolf"]).into_iter().collect();
        assert_eq!(dock_with_browser(dock, &ids, Some("librewolf")), "# pins\nminos\nlibrewolf\nsteam\n");
        assert_eq!(dock_with_browser(dock, &ids, None), "# pins\nminos\nsteam\n");
    }

    #[test]
    fn on_the_medium_kept_or_removed_otherwise_left_for_later() {
        let d = Dir::new();
        let cat = entries(Some(&written(&d, "e.json", EXTRAS)), "extras");
        let comps = components(Some(&written(&d, "c.json", COMPONENTS)));
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<HashSet<String>>();
        let p = extras_plan(&cat, &sv(&["monitor"]), &comps, &set(&["assistant-git", "monitor-git", "clamav"]), &HashSet::new());
        assert_eq!((p.remove, p.keep, p.queue), (sv(&["assistant-git"]), sv(&["monitor"]), vec![]));
        let p = extras_plan(&cat, &sv(&["assistant", "monitor"]), &comps, &set(&[]), &HashSet::new());
        assert_eq!((p.remove, p.keep, p.queue), (vec![], vec![], sv(&["assistant", "monitor"])));
        let p = extras_plan(&cat, &[], &comps, &set(&["monitor-git"]), &HashSet::new());
        assert_eq!((p.remove, p.keep, p.queue), (sv(&["monitor-git"]), vec![], vec![]), "what the medium lacks is not removed");
        let odd = components(Some(&written(
            &d,
            "odd.json",
            r#"{"components": [{"id": "c", "packages": ["p"], "aur": "q", "pkgbuild": 5, "name": null}]}"#,
        )));
        assert_eq!(component_packages(odd.get("c").unwrap()), ["p"]);
        assert_eq!(component_name(&odd, "c"), "c");
    }

    /// A package two parts list stays while one of them is kept or installed (Labyrinth's LAB-80: eSpeak NG is the screen
    /// reader's voice and Sarina's phonemes), and goes when neither is chosen.
    #[test]
    fn a_package_a_chosen_part_shares_stays() {
        let d = Dir::new();
        let cat = entries(
            Some(&written(
                &d,
                "e.json",
                r#"{"extras": [{"id": "reader", "components": ["reader"]}, {"id": "assistant", "components": ["assistant"]}]}"#,
            )),
            "extras",
        );
        let comps = components(Some(&written(
            &d,
            "c.json",
            r#"{"components": [{"id": "reader", "packages": ["orca", "espeak-ng"]}, {"id": "assistant", "packages": ["espeak-ng"], "pkgbuild": "assistant-git"}]}"#,
        )));
        let medium: HashSet<String> = ["orca", "espeak-ng", "assistant-git"].iter().map(|s| s.to_string()).collect();
        let p = extras_plan(&cat, &sv(&["assistant"]), &comps, &medium, &HashSet::new());
        assert_eq!((p.remove, p.keep, p.queue), (sv(&["orca"]), sv(&["assistant"]), vec![]));
        let p =
            extras_plan(&cat, &sv(&["assistant"]), &comps, &["orca", "espeak-ng"].iter().map(|s| s.to_string()).collect(), &HashSet::new());
        assert_eq!((p.remove, p.queue), (sv(&["orca"]), sv(&["assistant"])), "installed at the first login: still wanted");
        let p = extras_plan(&cat, &[], &comps, &medium, &HashSet::new());
        assert_eq!(p.remove, sv(&["orca", "espeak-ng", "assistant-git"]));
    }

    /// The base system's packages stay when a part not chosen names one (Labyrinth's LAB-91: the asus component listed asusctl
    /// and ROG Control Center, which every install has): only the part's own packages go. The base list is read as Labyrinth's
    /// packages.base is written; without one nothing more is held back.
    #[test]
    fn a_base_package_a_dropped_part_names_stays() {
        let d = Dir::new();
        let cat = entries(Some(&written(&d, "e.json", r#"{"extras": [{"id": "asus", "components": ["asus"]}]}"#)), "extras");
        let comps = components(Some(&written(
            &d,
            "c.json",
            r#"{"components": [{"id": "asus", "packages": ["asusctl", "rog-control-center", "asus-own"]}]}"#,
        )));
        let base = base_packages(Some(&written(
            &d,
            "packages.base",
            "# laptops
asusctl
  rog-control-center  

bash # a note
",
        )));
        assert_eq!(base, ["asusctl", "rog-control-center", "bash"].iter().map(|s| s.to_string()).collect());
        let medium: HashSet<String> = ["asusctl", "rog-control-center", "asus-own"].iter().map(|s| s.to_string()).collect();
        let p = extras_plan(&cat, &[], &comps, &medium, &base);
        assert_eq!((p.remove, p.keep, p.queue), (sv(&["asus-own"]), vec![], vec![]));
        let only_base: HashSet<String> = ["asusctl", "rog-control-center"].iter().map(|s| s.to_string()).collect();
        assert!(extras_plan(&cat, &[], &comps, &only_base, &base).remove.is_empty(), "nothing of the base system goes");
        assert_eq!(extras_plan(&cat, &[], &comps, &medium, &HashSet::new()).remove, sv(&["asusctl", "rog-control-center", "asus-own"]));
        assert!(base_packages(None).is_empty() && base_packages(Some("/nonexistent/packages.base")).is_empty());
    }
}
