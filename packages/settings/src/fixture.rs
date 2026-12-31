//! Debug builds only: a made-up system, for screenshots of pages without the real one behind them. With
//! `$YGGDRASIL_SETTINGS_FIXTURE` naming a JSON file
//!
//!     {"run": {"nmcli -t -f ... device": "its output", "curl *": "..."}, "scan": "made-up access points",
//!      "razer": [made-up OpenRazer devices, as razer::Device], "tools": ["solaar", ...]}
//!
//! every command `sys::run` would start is answered from `run` instead (a key ending in `*` answers every command line it
//! starts; a command not listed gets no answer) and none is started, every change (`sys::act`) is refused, and the Wi-Fi
//! scan is `scan` (yggdrasil-wifiscan's fixture lines) instead of the radio's. Settings > Peripherals lists `razer` instead of
//! asking OpenRazer's daemon (none when it is missing: as if OpenRazer were not installed), takes the programs in `tools` as
//! the ones installed, and the compositor's devices from `run`'s `yggdrasil-compositor ctl devices`. `files` stands in for the
//! files a page reads where it says so. `cleanup` is what Storage > Free up space finds (nothing when it is missing); nothing is
//! removed. `map` is what is on each drive for Storage analyzer. Release builds never read it. Examples: packages/settings/tests/fixtures/wifi.json,
//! peripherals.json, holds.json, firmware.json. The test of every page (sizes.rs) lays them all out, with every file in that folder.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Default, Deserialize)]
pub struct Fixture {
    #[serde(default)]
    pub run: BTreeMap<String, String>,
    #[serde(default)]
    pub scan: String,
    #[serde(default)]
    pub razer: Option<Vec<crate::razer::Device>>,
    #[serde(default)]
    pub tools: Vec<String>,
    /// Settings > Battery: UPower's charge history (a history-charge file's lines) and the apps' processor time.
    #[serde(default)]
    pub battery: Option<BatteryFixture>,
    /// Settings > Peripherals > Camera: made-up cameras (their names) instead of /sys/class/video4linux.
    #[serde(default)]
    pub cameras: Vec<String>,
    /// Made-up files, by path: a string is the file's text, any other JSON is the file (as JSON). Read instead of the real
    /// ones where a page says so (Security > Remote-access holds: Heimdall's switch, its records and its unit; Restore points:
    /// Snapper's configuration, and /etc/kernel/cmdline for a system on systemd-boot; Users: /etc/passwd and /etc/group); a path
    /// not listed is missing.
    #[serde(default)]
    pub files: BTreeMap<String, serde_json::Value>,
    /// Settings > General > Storage > Free up space: what there is to remove.
    #[serde(default)]
    pub cleanup: Vec<CleanupFixture>,
    /// The past cleanups there, the newest first, as cleanup_past.rs keeps them.
    #[serde(default)]
    pub cleanups: Vec<String>,
    /// Settings > General > Storage > Storage analyzer: the files on the drive, each with its bytes ("home/example/a.mkv").
    #[serde(default)]
    pub map: Vec<(String, u64)>,
    /// Settings > Wi-Fi & Network: the network adapters, whose addresses the windows for joining a network show.
    #[serde(default)]
    pub adapters: Vec<AdapterFixture>,
}

/// One network adapter.
#[derive(Clone, Debug, Deserialize)]
pub struct AdapterFixture {
    /// `wlan0`
    pub device: String,
    /// `wifi` or `ethernet`
    pub kind: String,
    /// its hardware address
    pub address: String,
}

/// One thing that can go: an app's cache, an item of the trash, an old download.
#[derive(Clone, Debug, Deserialize)]
pub struct CleanupFixture {
    /// `yggdrasil_cleanup::Kind::word`: `caches`, `trash`, ... For a system kind the name is how many there are
    pub kind: String,
    pub name: String,
    pub bytes: u64,
    pub folder: String,
    /// only parts of that folder are cache
    #[serde(default)]
    pub parts: bool,
    /// "2026-12-03": when it was put in the trash, or a download last changed
    #[serde(default)]
    pub day: Option<String>,
    /// its app runs
    #[serde(default)]
    pub open: bool,
    /// what else is said about it: "Cargo builds it again"
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct BatteryFixture {
    #[serde(default)]
    pub history: String,
    /// (desktop id, microseconds of processor time)
    #[serde(default)]
    pub activity: Vec<(String, u64)>,
    #[serde(default)]
    pub system: u64,
}

/// The fixture, when a debug build was started with one. A file that cannot be read gives an empty one (nothing real is run
/// either way).
pub fn get() -> Option<&'static Fixture> {
    static F: OnceLock<Option<Fixture>> = OnceLock::new();
    F.get_or_init(|| {
        if !cfg!(debug_assertions) {
            return None;
        }
        let p = std::env::var_os("YGGDRASIL_SETTINGS_FIXTURE")?;
        let f = std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
        Some(f.unwrap_or_else(|e| {
            eprintln!("yggdrasil-settings: the fixture {} could not be read ({e}); answering nothing", p.to_string_lossy());
            Fixture::default()
        }))
    })
    .as_ref()
}

impl Fixture {
    /// The made-up output of a command line.
    pub fn answer(&self, cmd: &str, args: &[&str]) -> Option<String> {
        let line = std::iter::once(cmd).chain(args.iter().copied()).collect::<Vec<_>>().join(" ");
        if let Some(v) = self.run.get(&line) {
            return Some(v.clone());
        }
        self.run.iter().find(|(k, _)| k.strip_suffix('*').is_some_and(|p| line.starts_with(p))).map(|(_, v)| v.clone())
    }

    /// A made-up file's text; None when it has no such file.
    pub fn file(&self, path: &str) -> Option<String> {
        self.files.get(path).map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
    }

    pub fn adapters(&self) -> Vec<yggdrasil_netjoin::mac::Adapter> {
        let real = |a: &AdapterFixture| yggdrasil_netjoin::mac::Adapter {
            device: a.device.clone(),
            kind: a.kind.clone(),
            address: a.address.clone(),
            permanent: a.address.clone(),
            ..Default::default()
        };
        self.adapters.iter().map(real).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_by_line_or_prefix() {
        let f: Fixture = serde_json::from_str(r#"{"run":{"nmcli radio wifi":"enabled\n","curl *":"{}"}}"#).unwrap();
        assert_eq!(f.answer("nmcli", &["radio", "wifi"]).as_deref(), Some("enabled\n"));
        assert_eq!(f.answer("curl", &["-s", "http://127.0.0.1:1/x"]).as_deref(), Some("{}"));
        assert_eq!(f.answer("nmcli", &["device"]), None, "not listed: no answer, and nothing is run");
    }

    /// The committed fixture for the Peripherals screenshots reads: a keyboard and a mouse (logo and scroll wheel), made up.
    #[test]
    fn the_peripherals_fixture_reads() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/peripherals.json")).unwrap();
        let f: Fixture = serde_json::from_str(&text).unwrap();
        let razer = f.razer.as_ref().unwrap();
        assert!(razer.iter().any(|d| d.is_keyboard_side()));
        let mouse = razer.iter().find(|d| d.is_mouse_side()).unwrap();
        assert_eq!(mouse.zones.iter().map(|z| z.kind).collect::<Vec<_>>(), [crate::razer::ZoneKind::Logo, crate::razer::ZoneKind::Scroll]);
        assert!(mouse.dpi.is_some() && mouse.poll.is_some());
        let devices: Vec<_> =
            f.answer("yggdrasil-compositor", &["ctl", "devices"]).unwrap().lines().filter_map(yggdrasil_wm::own::parse_device).collect();
        assert_eq!(yggdrasil_wm::input::mice(&devices).len(), 2);
        assert!(f.tools.iter().any(|t| t == "solaar"));
    }

    /// The committed fixture for the Wi-Fi screenshots reads, and every name and address in it is a made-up one.
    #[test]
    fn the_wifi_fixture_is_made_up() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/wifi.json")).unwrap();
        let f: Fixture = serde_json::from_str(&text).unwrap();
        let scan = yggdrasil_wifiscan::parse_fixture(&f.scan);
        assert!(scan.len() >= 6);
        for b in &scan {
            // locally administered addresses, or the documentation-style ones below: none from a real place
            assert!(heimdall_macvendor::is_local(&b.bssid) || b.bssid[3..5] == [0xd0, 0xc5], "{}", yggdrasil_wifiscan::mac_text(&b.bssid));
        }
        // a computer with Wi-Fi has an adapter, whose address is made up too
        assert!(f.adapters().iter().any(|a| a.kind == "wifi"));
        assert!(f.adapters().iter().all(|a| a.address.contains(":D0:C5:")), "{:?}", f.adapters);
    }
}
