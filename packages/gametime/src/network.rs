//! The other reason to wait: on a Wi-Fi network I have not said I trust, with no VPN, a chore that downloads tells whoever runs
//! that network which system this is, when it is on and what it lacks. So the chores that ask with `--network` wait there too,
//! until this computer is on another network or a VPN is up, but never longer than a day: a laptop that only ever sees such
//! networks still gets its virus definitions once a day.
//!
//! What a network is comes from Heimdall (`/run/heimdall-wifi-guard/state.json`, its docs/CONTRACTS.md "Wi-Fi trust"); without
//! Heimdall nothing waits for this. Where traffic goes comes from the kernel's routing tables (`ip route get`, which sends
//! nothing): through a VPN of any kind, a cable or a phone, nothing goes out over that Wi-Fi network by itself, and nothing waits.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// Heimdall's word on the Wi-Fi network connected now.
pub const STATE: &str = "/run/heimdall-wifi-guard/state.json";
/// Since when the system manager's chores have been waiting (an account's: `$XDG_STATE_HOME/yggdrasil-gametime/since`). Kept
/// across restarts, or a laptop that is switched off every evening would never reach the day.
pub const SYSTEM_SINCE: &str = "/var/lib/yggdrasil-gametime/since";
/// The longest a chore waits for a better network.
pub const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);
/// Heimdall's file is a few hundred bytes; anything larger is not it.
const STATE_CAP: u64 = 64 * 1024;

/// Why a chore waits, in words.
pub const REASON: &str = "untrusted network, no VPN";

/// The untrusted Wi-Fi interface in Heimdall's state, if that is where this computer is. None for a trusted or home network,
/// with Heimdall's own VPN up, and for a file that says neither.
pub fn untrusted_wifi(state: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(state).ok()?;
    if v["level"].as_str() != Some("untrusted") || v["protections"]["vpn"].as_bool() == Some(true) {
        return None;
    }
    v["iface"].as_str().filter(|i| !i.is_empty()).map(str::to_string)
}

/// The interface in `ip -o route get ADDRESS`'s answer ("192.0.2.1 via 198.51.100.1 dev wlan0 src 198.51.100.5 uid 1000 ...").
pub fn route_dev(out: &str) -> Option<&str> {
    let mut words = out.split_whitespace();
    words.find(|w| *w == "dev")?;
    words.next()
}

/// Whether internet traffic leaves over `wifi` itself, by IPv4 or IPv6. Both addresses are documentation addresses (RFC 5737,
/// RFC 3849), only looked up in the routing tables.
fn leaves_over(wifi: &str) -> bool {
    [("-4", "192.0.2.1"), ("-6", "2001:db8::1")].iter().any(|(family, address)| {
        let o = Command::new("ip").args(["-o", family, "route", "get", address]).stdin(Stdio::null()).stderr(Stdio::null()).output();
        o.is_ok_and(|o| route_dev(&String::from_utf8_lossy(&o.stdout)) == Some(wifi))
    })
}

/// Whether chores that download wait now. Only on an untrusted Wi-Fi network is a program (`ip`) started to find out; any
/// trouble means no.
pub fn waits() -> bool {
    use std::io::Read;
    let mut text = String::new();
    let Ok(f) = fs::File::open(STATE) else { return false };
    if f.take(STATE_CAP).read_to_string(&mut text).is_err() {
        return false;
    }
    untrusted_wifi(&text).is_some_and(|wifi| leaves_over(&wifi))
}

/// What a line of the settings file says about `network`, if it is about that.
fn word(line: &str) -> Option<&str> {
    let (key, value) = line.split('#').next()?.split_once('=')?;
    (key.trim() == "network").then(|| value.trim())
}

/// `network = run` in the settings file: these chores never wait for a network.
pub fn switched_off(conf: &str) -> bool {
    conf.lines().filter_map(word).next_back() == Some("run")
}

/// The settings file with these chores waiting for a better network, or never: `network = run` once at the end, or not at
/// all. Every other line stays as it is, comments and games included.
pub fn with_network(conf: &str, wait: bool) -> String {
    let mut out: String = conf.lines().filter(|l| word(l).is_none()).flat_map(|l| [l, "\n"]).collect();
    if !wait {
        out.push_str("network = run\n");
    }
    out
}

/// Writes [`with_network`]'s text to the settings file, whole or not at all. A file that is there and cannot be read stays as
/// it is: the games in it are somebody's.
pub fn set(path: &Path, wait: bool) -> io::Result<()> {
    use std::io::Write;
    let conf = match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        r => r?,
    };
    if switched_off(&conf) != wait {
        return Ok(());
    }
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
    let new = dir.join(format!(".gametime.conf.{}", std::process::id()));
    let write = || {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&new)?;
        f.set_permissions(fs::Permissions::from_mode(0o644))?;
        f.write_all(with_network(&conf, wait).as_bytes())?;
        f.sync_all()?;
        fs::rename(&new, path)
    };
    write().inspect_err(|_| drop(fs::remove_file(&new)))
}

/// Since when each chore has been waiting for a better network: an empty file per chore, whose date says it.
pub struct Since {
    pub dir: PathBuf,
}

impl Since {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Since { dir: dir.into() }
    }

    fn file(&self, unit: &str) -> PathBuf {
        self.dir.join(unit)
    }

    /// Whether this chore waits for a network at all.
    pub fn has(&self, unit: &str) -> bool {
        crate::valid_unit(unit) && fs::symlink_metadata(self.file(unit)).is_ok()
    }

    /// Notes that `unit` waits from now on; a chore that waits already keeps its date.
    pub fn begin(&self, unit: &str) -> io::Result<()> {
        if !crate::valid_unit(unit) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("not a service name: {unit:?}")));
        }
        fs::DirBuilder::new().recursive(true).mode(0o755).create(&self.dir)?;
        match fs::OpenOptions::new().write(true).create_new(true).open(self.file(unit)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            r => r.map(drop),
        }
    }

    /// Whether `unit` has waited long enough by `now`. A date ahead of the clock (the clock was wrong then, or is now) says
    /// nothing about how long, and counts as long enough.
    pub fn over(&self, unit: &str, now: SystemTime) -> bool {
        match fs::symlink_metadata(self.file(unit)).and_then(|m| m.modified()) {
            Ok(began) => now.duration_since(began).map_or(true, |waited| waited >= LONGEST),
            Err(_) => false,
        }
    }

    /// The chore runs: its next wait is a new one.
    pub fn end(&self, unit: &str) {
        if self.has(unit) {
            let _ = fs::remove_file(self.file(unit));
        }
    }
}

/// An account's folder for [`Since`]: `$XDG_STATE_HOME`, or `.local/state` in `home`.
pub fn user_since(state_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let state = state_home.filter(|p| p.is_absolute()).map(Path::to_path_buf);
    Some(state.or_else(|| home.filter(|p| p.is_absolute()).map(|h| h.join(".local/state")))?.join("yggdrasil-gametime/since"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAFE: &str = r#"{"pending": null, "wifi": "8f0c1f5e-0000-4000-8000-000000000000", "iface": "wlan0", "trusted": false,
        "level": "untrusted", "protections": {"firewall": true, "vpn": false}}"#;

    #[test]
    fn only_an_untrusted_network_without_the_vpn_counts() {
        assert_eq!(untrusted_wifi(CAFE).as_deref(), Some("wlan0"));
        assert_eq!(untrusted_wifi(&CAFE.replace("\"vpn\": false", "\"vpn\": true")), None);
        for level in ["trusted", "home"] {
            assert_eq!(untrusted_wifi(&CAFE.replace("untrusted", level)), None, "{level}");
        }
        // between networks, and files that are not Heimdall's state
        for t in [r#"{"wifi": null, "iface": null, "level": null, "protections": null}"#, "", "[]", "{", r#"{"level": "untrusted"}"#] {
            assert_eq!(untrusted_wifi(t), None, "{t}");
        }
    }

    #[test]
    fn the_route_names_its_interface() {
        assert_eq!(route_dev("192.0.2.1 via 198.51.100.1 dev wlan0 src 198.51.100.5 uid 0 \\    cache"), Some("wlan0"));
        assert_eq!(route_dev("192.0.2.1 dev proton0 table 51820 src 10.2.0.2 uid 0"), Some("proton0"));
        assert_eq!(route_dev(""), None);
    }

    #[test]
    fn the_settings_file_can_switch_it_off() {
        assert!(!switched_off(""));
        assert!(!switched_off("# network = run\ngames = a\n"));
        assert!(!switched_off("network = wait\n"));
        assert!(switched_off("games = a\nnetwork = run   # my choice\n"));
    }

    #[test]
    fn the_switch_changes_its_own_line_only() {
        let mine = "# games\ngames = a, b\n\n# network = run\n";
        let off = with_network(mine, false);
        assert_eq!(off, format!("{mine}network = run\n"));
        assert_eq!(with_network(&off, false), off);
        assert_eq!(with_network(&off, true), mine);
        // said twice, and a last line without its end
        assert_eq!(with_network("network = run\nnetwork=wait # x\ngames = a", false), "games = a\nnetwork = run\n");
        for conf in ["", mine, "network = wait"] {
            assert!(switched_off(&with_network(conf, false)) && !switched_off(&with_network(conf, true)), "{conf:?}");
        }
    }

    #[test]
    fn a_settings_file_that_cannot_be_read_stays() {
        let dir = std::env::temp_dir().join(format!("gametime-conf-{}", std::process::id()));
        let conf = dir.join("gametime.conf");
        // made when there is none
        set(&conf, false).unwrap();
        assert_eq!(fs::read_to_string(&conf).unwrap(), "network = run\n");
        let latin = b"games = caf\xe9.exe\n";
        fs::write(&conf, latin).unwrap();
        assert!(set(&conf, false).is_err());
        assert_eq!(fs::read(&conf).unwrap(), latin);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chore_waits_a_day_at_most() {
        let dir = std::env::temp_dir().join(format!("gametime-since-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let since = Since::new(&dir);
        let unit = "clamav-freshclam-once.service";
        assert!(!since.has(unit) && !since.over(unit, SystemTime::now()));
        since.begin(unit).unwrap();
        let began = fs::metadata(dir.join(unit)).unwrap().modified().unwrap();
        // asked again an hour later: the same wait
        since.begin(unit).unwrap();
        assert_eq!(fs::metadata(dir.join(unit)).unwrap().modified().unwrap(), began);
        assert!(since.has(unit));
        assert!(!since.over(unit, began + LONGEST - Duration::from_secs(1)));
        assert!(since.over(unit, began + LONGEST));
        assert!(since.over(unit, began - Duration::from_secs(60)), "a clock that was ahead must not hold it for longer");
        since.end(unit);
        assert!(!since.has(unit) && !since.over(unit, began + LONGEST * 2));
        assert!(since.begin("../x.service").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_accounts_folder() {
        let (s, h) = (Path::new("/s"), Path::new("/home/example"));
        assert_eq!(user_since(Some(s), Some(h)).unwrap(), Path::new("/s/yggdrasil-gametime/since"));
        assert_eq!(user_since(Some(Path::new("rel")), Some(h)).unwrap(), Path::new("/home/example/.local/state/yggdrasil-gametime/since"));
        assert_eq!(user_since(None, None), None);
    }
}
