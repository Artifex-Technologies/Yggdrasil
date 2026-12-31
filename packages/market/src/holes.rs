//! Which waiting updates close a security hole (YGG-745): the operating system's own list of the holes it has closed in its packages, in
//! the format of Arch's security tracker, with a signature beside it. The integration of kind `packages` names both the list's address
//! (`security`) and the key it is signed with (`security_key`); without them, nothing is asked. The list is fetched only while an update
//! is waiting, at most every few hours, and the request says nothing about this computer. One without a good signature, or signed
//! before the one that is here, is not used: the last good one stays.

use crate::catalog::{newer, Update};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use yggdrasil_conf::integrations::Integration;

/// How long the list that is here is good enough: a new one comes once a day.
const FRESH: Duration = Duration::from_secs(6 * 3600);

/// A hole that an update closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hole {
    /// Its bulletin ("LSB-2027-001"), the bulletin's sentence, and how bad it is ("high").
    pub name: String,
    pub what: String,
    pub severity: String,
}

impl Hole {
    /// What the page says of it.
    pub fn line(&self) -> String {
        format!("{} ({}, {})", self.what, self.severity, self.name)
    }
}

/// The packages of a list of updates that close holes, with the holes of each.
pub type Holes = BTreeMap<String, Vec<Hole>>;

/// Where the list comes from, whose signature it has, and the folder it is kept in.
struct List {
    url: String,
    key: PathBuf,
    folder: PathBuf,
}

/// The holes the waiting `updates` close, by the operating system's list, which is kept in `folder`; none without a list.
pub fn closed_by(updates: &[Update], os: Option<&Integration>, folder: Option<PathBuf>) -> Holes {
    let list = || {
        let os = os?;
        let url = os.get("security").filter(|u| u.starts_with("https://"))?.to_string();
        Some(List { url, key: os.path("security_key")?, folder: folder? })
    };
    // the list is about the repositories' packages; a namesake in the AUR has nothing to do with them
    if updates.iter().all(|u| u.aur) {
        return Holes::new();
    }
    list().and_then(|l| l.read(fetch)).map(|entries| in_updates(&entries, updates)).unwrap_or_default()
}

fn fetch(url: &str, to: &Path) -> bool {
    let get = ["-fsSL", "--proto", "=https", "--max-time", "30", "--max-filesize", "5000000", "-o"];
    Command::new("curl").args(get).arg(to).arg(url).stdin(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

impl List {
    /// The entries of the newest good list: the one that is here, after a look for a newer one when it is some hours old.
    fn read(&self, fetch: impl Fn(&str, &Path) -> bool) -> Option<Vec<serde_json::Value>> {
        let (file, sig) = self.at("security.json");
        let here = self.good(&file, &sig);
        let age = std::fs::metadata(&sig).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
        if here.is_some() && age.is_some_and(|a| a < FRESH) {
            return here.map(|(_, entries)| entries);
        }
        let _ = std::fs::create_dir_all(&self.folder);
        let (new, new_sig) = self.at(&format!("security-{}.new", std::process::id()));
        let came = fetch(&self.url, &new) && fetch(&format!("{}.sig", self.url), &new_sig);
        let newest = came.then(|| self.good(&new, &new_sig)).flatten().filter(|(t, _)| here.as_ref().is_none_or(|(h, _)| t >= h));
        // stopped between the two, the pair has no good signature and the next look fetches it again
        let kept = newest.is_some() && std::fs::rename(&new, &file).and_then(|()| std::fs::rename(&new_sig, &sig)).is_ok();
        if !kept {
            let _ = (std::fs::remove_file(&new), std::fs::remove_file(&new_sig));
        }
        newest.or(here).map(|(_, entries)| entries)
    }

    fn at(&self, name: &str) -> (PathBuf, PathBuf) {
        (self.folder.join(name), self.folder.join(format!("{name}.sig")))
    }

    /// When `file` was signed and its entries, if `sig` is a good signature of it by the operating system's key.
    fn good(&self, file: &Path, sig: &Path) -> Option<(u64, Vec<serde_json::Value>)> {
        let mut gpgv = Command::new("gpgv");
        // (GNUPGHOME: gpgv looks for keys of its own there; this folder has none)
        gpgv.args(["--status-fd", "1", "--keyring"]).args([&self.key, sig, file]).env("GNUPGHOME", &self.folder);
        let out = gpgv.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
        let said = String::from_utf8_lossy(&out.stdout);
        // "VALIDSIG FINGERPRINT DAY TIME ..."
        let time = said.lines().find_map(|l| l.strip_prefix("[GNUPG:] VALIDSIG "))?.split(' ').nth(2)?.parse().ok()?;
        Some((time, serde_json::from_slice(&std::fs::read(file).ok()?).ok()?))
    }
}

/// What the list says of these updates: a hole counts where the installed version still has it and the new one has not.
fn in_updates(entries: &[serde_json::Value], updates: &[Update]) -> Holes {
    let mut holes = Holes::new();
    for e in entries {
        let word = |key: &str| e[key].as_str().unwrap_or_default().trim().to_string();
        let (name, what, fixed) = (word("name"), word("type"), word("fixed"));
        if word("status") != "Fixed" || what.is_empty() || fixed.is_empty() {
            continue;
        }
        let of = |u: &&Update| !u.aur && e["packages"].as_array().is_some_and(|p| p.iter().any(|p| p.as_str() == Some(&u.name)));
        for u in updates.iter().filter(of) {
            if newer(&fixed, &u.old) && !newer(&fixed, &u.new) {
                let hole = Hole { name: name.clone(), what: what.clone(), severity: word("severity").to_lowercase() };
                holes.entry(u.name.clone()).or_default().push(hole);
            }
        }
    }
    holes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The lists in tests/holes, signed with a made-up key: `first.json`, then `second.json` eight days later, which has one hole more.
    fn made_up() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/holes")
    }

    fn list(name: &str) -> List {
        let folder = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&folder);
        List { url: "https://example.org/security.json".into(), key: made_up().join("key.gpg"), folder }
    }

    /// Reads the list while the server has `file` with the signature `sig`; how many holes it names, and how often it was asked.
    fn read(l: &List, file: &str, sig: &str) -> (Option<usize>, usize) {
        let asked = Cell::new(0);
        let entries = l.read(|url, to| {
            asked.set(asked.get() + 1);
            assert_eq!(url.trim_end_matches(".sig"), l.url);
            std::fs::copy(made_up().join(if url.ends_with(".sig") { sig } else { file }), to).is_ok()
        });
        (entries.map(|e| e.len()), asked.get())
    }

    fn age(l: &List, hours: u64) {
        let sig = std::fs::File::options().write(true).open(l.folder.join("security.json.sig")).unwrap();
        sig.set_modified(SystemTime::now() - Duration::from_secs(hours * 3600)).unwrap();
    }

    #[test]
    fn only_a_list_with_a_good_signature_is_used_and_the_newest_stays() {
        let l = list("holes-signed");
        assert_eq!(read(&l, "first.json", "second.json.sig"), (None, 2), "another list's signature");
        assert_eq!(read(&l, "second.json", "second.json.stranger.sig"), (None, 2), "a stranger's signature");
        assert_eq!(read(&l, "first.json", "no-such-file"), (None, 2), "no signature");
        assert_eq!(read(&l, "not-a-list.json", "not-a-list.json.sig"), (None, 2), "signed, and not a list");
        assert_eq!(read(&l, "second.json", "second.json.sig"), (Some(2), 2));
        age(&l, 1);
        assert_eq!(read(&l, "no-such-file", ""), (Some(2), 0), "it is not asked for again right away");
        age(&l, 7);
        assert_eq!(read(&l, "first.json", "first.json.sig"), (Some(2), 2), "an older list would hide a hole");
        assert_eq!(read(&l, "no-such-file", ""), (Some(2), 1), "the last good one stays without a network");
        let left: Vec<_> = std::fs::read_dir(&l.folder).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
        age(&l, 1);
        std::fs::write(l.folder.join("security.json"), "[]").unwrap();
        assert_eq!(read(&l, "no-such-file", ""), (None, 1), "what is kept is checked each time");
    }

    #[test]
    fn a_newer_list_replaces_the_one_that_is_here() {
        let l = list("holes-newer");
        assert_eq!(read(&l, "first.json", "first.json.sig"), (Some(1), 2));
        age(&l, 7);
        assert_eq!(read(&l, "second.json", "second.json.sig"), (Some(2), 2));
        age(&l, 1);
        assert_eq!(read(&l, "no-such-file", ""), (Some(2), 0));
    }

    #[test]
    fn an_update_closes_the_holes_between_its_two_versions() {
        let entries: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(made_up().join("second.json")).unwrap()).unwrap();
        let of = |name: &str, old: &str, new: &str, aur: bool| {
            let u = Update { name: name.into(), old: old.into(), new: new.into(), aur, ..Default::default() };
            in_updates(&entries, &[u]).into_values().flatten().map(|h| h.name).collect::<Vec<_>>()
        };
        let (one, two) = ("LSB-2027-001".to_string(), "LSB-2027-002".to_string());
        assert_eq!(of("notes-git", "1.1.0-6", "1.2.0-3", false), [two.clone(), one.clone()]);
        assert_eq!(of("notes-git", "1.1.0-6", "1.1.0-9", false), std::slice::from_ref(&one), "the second is still open after it");
        assert_eq!(of("notes-git", "1.1.0-7", "1.2.0-1", false), [two], "the first was closed before");
        assert_eq!(of("files-git", "1.1.0-6", "1.1.0-7", false), [one]);
        assert!(of("files-git", "1.1.0-7", "1.1.0-8", false).is_empty());
        assert!(of("other-git", "1.0.0-1", "1.2.0-1", false).is_empty());
        assert!(of("notes-git", "1.1.0-6", "1.2.0-3", true).is_empty(), "the AUR's namesake");
    }

    #[test]
    fn a_system_that_names_no_list_and_key_is_asked_nothing() {
        let u = [Update { name: "notes-git".into(), old: "1-1".into(), new: "2-1".into(), ..Default::default() }];
        let folder = std::env::temp_dir().join("holes-none");
        for text in ["", "security = https://example.org/s.json\n", "security = http://example.org/s.json\nsecurity_key = /k.gpg\n"] {
            let os = Integration::parse(Path::new("os.conf"), &format!("kind = packages\n{text}")).unwrap();
            assert!(closed_by(&u, Some(&os), Some(folder.clone())).is_empty());
        }
        assert!(closed_by(&u, None, Some(folder.clone())).is_empty());
        assert!(!folder.exists());
    }
}
