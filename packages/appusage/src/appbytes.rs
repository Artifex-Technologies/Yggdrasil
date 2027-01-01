//! How much each app sends and receives (YGG-41), counted by the kernel: one nftables table with two sets, in which every
//! connection adds its bytes to its app's folder in the cgroup tree. `yggdrasil-appbytes` (a system service that systemd starts for
//! one question and that then ends) makes the table and answers with the numbers of whoever asks; this service asks, works out
//! what is new since the last time and which app it belongs to, and writes it down per day.
//!
//! Only sums are kept: no addresses, no names of servers, no times of single connections.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::counters::Key;
use crate::match_unit;

/// Where the question is asked (LABYRINTH_APPBYTES_SOCKET names another one: the tests).
const SOCKET: &str = "/run/yggdrasil-appbytes.sock";
/// How long an answer may take.
const PATIENCE: Duration = Duration::from_secs(5);
/// No answer is longer (two sets of 4096 folders are less than half of it).
const LONGEST: u64 = 1 << 20;

/// The table's name, and its sets of what came in and what went out.
pub const TABLE: &str = "yggdrasil_appbytes";
pub const SETS: [&str; 2] = ["received", "sent"];

/// Loaded in one step, and only when it is not there (`create` fails otherwise): the app's folder is the fifth one down
/// (user.slice/user-1000.slice/user@1000.service/app.slice/app-ID.slice), the person's the second. Nothing is ever held up or
/// refused, what stays in the computer is not counted, and a folder of which nothing was heard for two hours is forgotten.
///
/// The kernel's own tunnels (WireGuard, IPsec) send an app's packet a second time, wrapped up and still the app's: only TCP and UDP
/// count, and of UDP not what starts as WireGuard's data does (4, 0, 0, 0) nor IPsec's port. What comes in belongs to the tunnel
/// until it is unwrapped.
pub const RULES: &str = "create table inet yggdrasil_appbytes { comment \"counts each app's bytes, for Settings > Apps\"; }
table inet yggdrasil_appbytes {
  set sent { typeof socket cgroupv2 level 2 . socket cgroupv2 level 5; flags dynamic,timeout; timeout 2h; counter; size 4096; }
  set received { typeof socket cgroupv2 level 2 . socket cgroupv2 level 5; flags dynamic,timeout; timeout 2h; counter; size 4096; }
  chain output {
    type filter hook output priority 300; policy accept;
    oif lo accept
    meta l4proto != { tcp, udp } accept
    meta l4proto udp @th,64,32 0x04000000 accept
    udp sport 4500 accept
    update @sent { socket cgroupv2 level 2 . socket cgroupv2 level 5 }
  }
  chain input {
    type filter hook input priority 300; policy accept;
    iif lo accept
    meta l4proto != { tcp, udp } accept
    update @received { socket cgroupv2 level 2 . socket cgroupv2 level 5 }
  }
}
";

/// What a folder's programs received and sent.
pub type Bytes = (u64, u64);

/// What was counted for the folder with this number (the kernel's own, and the inode of the folder in /sys/fs/cgroup). It stays the
/// same after the folder is gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Counted {
    pub number: u64,
    pub bytes: Bytes,
}

/// The folders of one person, whose own folder has the number `person`, in what both sets hold.
pub fn of_person(received: &HashMap<Key, u64>, sent: &HashMap<Key, u64>, person: u64) -> Vec<Counted> {
    let mut out: BTreeMap<u64, Bytes> = BTreeMap::new();
    let mine = |set: &HashMap<Key, u64>| set.iter().filter(|((p, _), _)| *p == person).map(|((_, f), b)| (*f, *b)).collect::<Vec<_>>();
    mine(received).into_iter().for_each(|(f, b)| out.entry(f).or_default().0 = b);
    mine(sent).into_iter().for_each(|(f, b)| out.entry(f).or_default().1 = b);
    out.into_iter().map(|(number, bytes)| Counted { number, bytes }).collect()
}

/// The helper's answer: one list, `[number, received, sent]` for each folder.
pub fn answer(counted: &[Counted]) -> String {
    Value::from(counted.iter().map(|c| serde_json::json!([c.number, c.bytes.0, c.bytes.1])).collect::<Vec<_>>()).to_string()
}

fn understood(answer: &str) -> Option<Vec<Counted>> {
    let all: Value = serde_json::from_str(answer).ok()?;
    let one = |v: &Value| Some(Counted { number: v[0].as_u64()?, bytes: (v[1].as_u64()?, v[2].as_u64()?) });
    Some(all.as_array()?.iter().filter_map(one).collect())
}

/// Asks the helper. None where there is none (another system, no nftables) or it does not answer.
fn ask() -> Option<Vec<Counted>> {
    let socket = std::env::var_os("LABYRINTH_APPBYTES_SOCKET").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(SOCKET));
    let stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(PATIENCE)).ok()?;
    let mut said = String::new();
    stream.take(LONGEST).read_to_string(&mut said).ok()?;
    understood(&said)
}

/// The app that a folder in app.slice belongs to: a slice of its own (`app-ID.slice`; labyrinth-launch's `lapp_ID.slice`), a scope,
/// or a service that started with the desktop (`app-ID@autostart.service`).
pub fn app_of(folder: &str, ids: &BTreeSet<String>) -> Option<String> {
    if folder.ends_with(".scope") {
        return match_unit(folder, ids);
    }
    if let Some(own) = folder.strip_prefix("lapp_").and_then(|f| f.strip_suffix(".slice")) {
        return ids.iter().find(|i| crate::sanitize(i) == own).cloned();
    }
    let name = folder.replace("\\x2d", "-");
    let rest = name.strip_prefix("app-")?;
    let id = match rest.strip_suffix(".slice") {
        Some(id) => id,
        None => rest.strip_suffix(".service")?.split('@').next()?,
    };
    ids.contains(id).then(|| id.to_string())
}

/// What was counted before, by folder number.
#[derive(Default)]
pub struct Net {
    /// The folders seen, with their app: known after they are gone, too.
    apps: HashMap<u64, String>,
    seen: BTreeMap<u64, Bytes>,
    /// Where `seen` lies while the service is started anew (folder numbers count for this start of the computer alone).
    kept: Option<PathBuf>,
}

impl Net {
    pub fn new() -> Net {
        let kept = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("labyrinth-appbytes.json"));
        let seen = kept.as_ref().and_then(|f| fs::read_to_string(f).ok()).and_then(|t| understood(&t)).unwrap_or_default();
        Net { seen: seen.into_iter().map(|c| (c.number, c.bytes)).collect(), kept, ..Net::default() }
    }

    /// Looks at the folders below the manager's slices, so that an app is known when its folder is gone.
    pub fn look(&mut self, root: &Path, ids: &BTreeSet<String>) {
        let folders = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).collect::<Vec<_>>();
        for slice in folders(root) {
            for f in folders(&slice.path()) {
                let app = f.file_name().to_str().and_then(|n| app_of(n, ids));
                if let (Some(app), Ok(m)) = (app, f.metadata()) {
                    self.apps.insert(m.ino(), app);
                }
            }
        }
    }

    /// What each app received and sent since the last time.
    pub fn new_bytes(&mut self) -> BTreeMap<String, Bytes> {
        ask().map(|now| self.since(now)).unwrap_or_default()
    }

    fn since(&mut self, now: Vec<Counted>) -> BTreeMap<String, Bytes> {
        let mut out: BTreeMap<String, Bytes> = BTreeMap::new();
        for c in &now {
            // (a counter that went back was made anew: all of it is new)
            let new = |now: u64, before: u64| if now < before { now } else { now - before };
            let before = self.seen.get(&c.number).copied().unwrap_or_default();
            let new = (new(c.bytes.0, before.0), new(c.bytes.1, before.1));
            if let Some(app) = self.apps.get(&c.number).filter(|_| new != (0, 0)) {
                let sum = out.entry(app.clone()).or_default();
                *sum = (sum.0 + new.0, sum.1 + new.1);
            }
        }
        self.seen = now.iter().map(|c| (c.number, c.bytes)).collect();
        let there: BTreeSet<u64> = now.iter().map(|c| c.number).collect();
        if self.apps.len() > 1000 {
            self.apps.retain(|n, _| there.contains(n));
        }
        if let Some(file) = &self.kept {
            let _ = fs::write(file, answer(&now));
        }
        out
    }
}

/// Today, as the file names its days.
pub fn today() -> String {
    day(0)
}

/// The day `ago` days before today.
fn day(ago: i64) -> String {
    unsafe {
        let now = libc::time(std::ptr::null_mut()) - ago * 86_400;
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut t);
        format!("{:04}-{:02}-{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday)
    }
}

/// What the usage file's `net` of an app comes to for the last 30 days: received and sent. None when nothing was counted.
pub fn last_30_days(net: &Value) -> Option<Bytes> {
    // (a day to come is from a time when the clock was wrong)
    let last = day(crate::NET_DAYS as i64 - 1)..=today();
    let days = net.as_object()?.iter().filter(|(d, _)| last.contains(*d));
    let both = days.filter_map(|(_, b)| Some((b[0].as_u64()?, b[1].as_u64()?)));
    both.reduce(|a, b| (a.0.saturating_add(b.0), a.1.saturating_add(b.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> BTreeSet<String> {
        ["org.example.Web", "org.example.Mail-Box", "org.example.Sync"].map(String::from).into()
    }

    #[test]
    fn a_person_is_told_of_their_own_apps_alone() {
        let received = HashMap::from([((1000, 42), 500), ((1000, 77), 5), ((1001, 43), 99)]);
        let sent = HashMap::from([((1000, 42), 10), ((1000, 78), 6), ((1001, 42), 99)]);
        let got = of_person(&received, &sent, 1000);
        let at = |number, bytes| Counted { number, bytes };
        assert_eq!(got, [at(42, (500, 10)), at(77, (5, 0)), at(78, (0, 6))]);
        assert_eq!(understood(&answer(&got)).unwrap(), got, "as the service reads it");
        assert_eq!(of_person(&received, &sent, 1), []);
    }

    #[test]
    fn a_folder_is_an_apps_slice_scope_or_service() {
        let ids = ids();
        for (folder, app) in [
            ("app-org.example.Web.slice", Some("org.example.Web")),
            ("app-org.example.Mail\\x2dBox.slice", Some("org.example.Mail-Box")),
            ("app-org.example.Sync@autostart.service", Some("org.example.Sync")),
            ("lapp_org_example_Web_3.scope", Some("org.example.Web")),
            ("lapp_org_example_Mail_Box.slice", Some("org.example.Mail-Box")),
            ("app-flatpak-org.example.Web-12.scope", Some("org.example.Web")),
            ("app-unknown.slice", None),
            ("dbus.socket", None),
            ("pipewire.service", None),
        ] {
            assert_eq!(app_of(folder, &ids).as_deref(), app, "{folder}");
        }
    }

    #[test]
    fn the_last_30_days_are_added_up() {
        let net = serde_json::json!({day(0): [5, 1], day(29): [10, 2], day(31): [1000, 1000], day(-2): [1000, 1000], "odd": 7});
        assert_eq!(last_30_days(&net), Some((15, 3)));
        assert_eq!(last_30_days(&serde_json::json!({day(40): [1, 1]})), None);
        assert_eq!(last_30_days(&Value::Null), None);
    }

    #[test]
    fn only_what_is_new_is_added_and_an_app_that_ended_is_not_lost() {
        let mut net = Net::default();
        let at = |number, bytes| Counted { number, bytes };
        net.apps = HashMap::from([(7, "web".into()), (8, "sync".into())]);
        let web = |r, s| BTreeMap::from([("web".to_string(), (r, s))]);
        let first = net.since(vec![at(7, (100, 10)), at(8, (5, 5)), at(9, (1, 1))]);
        assert_eq!(first, BTreeMap::from([("web".into(), (100, 10)), ("sync".into(), (5, 5))]), "9 is nobody's");
        assert_eq!(net.since(vec![at(7, (100, 10))]), BTreeMap::new());
        assert_eq!(net.since(vec![at(7, (150, 10))]), web(50, 0));
        // the table was made anew: it counts from nothing
        assert_eq!(net.since(vec![at(7, (30, 2))]), web(30, 2));
    }
}
