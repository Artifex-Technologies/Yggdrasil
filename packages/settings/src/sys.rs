//! Reading and changing the system, through the usual command-line tools (nmcli, bluetoothctl, pactl ...). Every
//! parser is a pure function of the tool's output so it can be tested without the tool.

use std::collections::BTreeMap;
use std::process::Command;

use yggdrasil_conf::conffile::{self, Setting};

/// Run a program and return its standard output, or None if it is missing or failed. (A debug build started with a fixture
/// answers from it and runs nothing: fixture.rs.)
pub fn run(cmd: &str, args: &[&str]) -> Option<String> {
    if let Some(f) = crate::fixture::get() {
        return f.answer(cmd, args);
    }
    let out = Command::new(cmd).args(args).output().ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        None
    }
}

/// Run a program for its effect; Err carries its error output.
pub fn act(cmd: &str, args: &[&str]) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    match Command::new(cmd).args(args).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Err(format!("{cmd}: {e}")),
    }
}

/// Start a program and leave it running (an app, a terminal).
pub fn spawn(cmd: &str, args: &[&str]) {
    if crate::fixture::get().is_some() {
        return;
    }
    let _ = Command::new(cmd).args(args).spawn();
}

/// Whether a window open now belongs to a GTK program: its window buttons stay as they are until it is started again (GTK
/// reads the stylesheet they are written in once). A program that cannot be looked into counts as one.
pub fn gtk_window_open() -> bool {
    let Some(d) = desk() else { return false };
    d.windows().iter().filter_map(|w| w.pid).any(|pid| match std::fs::read(format!("/proc/{pid}/maps")) {
        Ok(maps) => has_gtk(&maps),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    })
}

/// Whether GTK 3 or 4 is among the files a program has loaded (its /proc maps).
fn has_gtk(maps: &[u8]) -> bool {
    [&b"/libgtk-3.so"[..], b"/libgtk-4.so"].iter().any(|lib| maps.windows(lib.len()).any(|w| w == *lib))
}

// ---------------------------------------------------------------- About

#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub os: String,
    /// The system's logo (LOGO in /etc/os-release, an icon name), as a file; empty when there is none.
    pub logo: String,
    pub hostname: String,
    pub cpu: String,
    pub memory_gib: f64,
    pub gpus: Vec<String>,
    pub kernel: String,
    pub disk_total: u64,
    pub disk_free: u64,
}

/// The file of the icon named by LOGO in /etc/os-release (the standard icon folders), if there is one.
pub fn os_logo(os_release: &str) -> String {
    let Some(name) = os_release.lines().find_map(|l| l.strip_prefix("LOGO=")).map(|v| v.trim().trim_matches('"').to_string()) else {
        return String::new();
    };
    if name.is_empty() || name.contains('/') {
        return String::new();
    }
    ["256x256/apps", "512x512/apps", "128x128/apps", "scalable/apps"]
        .iter()
        .flat_map(|d| [format!("/usr/share/icons/hicolor/{d}/{name}.png"), format!("/usr/share/icons/hicolor/{d}/{name}.svg")])
        .chain([format!("/usr/share/pixmaps/{name}.png"), format!("/usr/share/pixmaps/{name}.svg")])
        .find(|p| std::path::Path::new(p).is_file())
        .unwrap_or_default()
}

/// The system's name with its version, as About shows it: "Labyrinth OS 1.0" from PRETTY_NAME (or NAME) and VERSION_ID,
/// the number that Software update and a report name too (else VERSION). A
/// PRETTY_NAME that already names the version ("Fedora Linux 40 (Workstation Edition)") is shown as it is.
pub fn os_name(os_release: &str) -> String {
    let kv: BTreeMap<&str, &str> = os_release
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim().trim_matches('"').trim_matches('\'')))
        .collect();
    let name = kv.get("PRETTY_NAME").or(kv.get("NAME")).copied().unwrap_or_default();
    let version = kv.get("VERSION").copied().unwrap_or_default();
    let id = kv.get("VERSION_ID").copied().unwrap_or_default();
    let named = [version, id].iter().any(|v| !v.is_empty() && name.contains(v));
    if name.is_empty() || version.is_empty() && id.is_empty() || named {
        name.to_string()
    } else {
        format!("{name} {}", if id.is_empty() { version } else { id })
    }
}

pub fn cpu_model(cpuinfo: &str) -> String {
    let model = cpuinfo
        .lines()
        .find_map(|l| l.strip_prefix("model name").and_then(|r| r.split_once(':')).map(|(_, v)| v.trim().to_string()))
        .unwrap_or_default();
    let threads = cpuinfo.lines().filter(|l| l.starts_with("processor")).count();
    if threads > 0 && !model.is_empty() {
        format!("{model} × {threads}")
    } else {
        model
    }
}

pub fn mem_gib(meminfo: &str) -> f64 {
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|r| r.split_whitespace().next())
        .and_then(|kb| kb.parse::<f64>().ok())
        .map(|kb| kb / 1024.0 / 1024.0)
        .unwrap_or(0.0)
}

/// GPU names from `lspci -mm` (VGA and 3D controllers).
pub fn gpus(lspci_mm: &str) -> Vec<String> {
    lspci_mm
        .lines()
        .filter(|l| l.contains("\"VGA compatible controller\"") || l.contains("\"3D controller\"") || l.contains("\"Display controller\""))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('"').collect();
            // slot "class" "vendor" "device" ...  -> fields 1,3,5 are class, vendor, device
            if f.len() > 5 {
                Some(format!("{} {}", f[3], f[5]).trim().to_string())
            } else {
                None
            }
        })
        .collect()
}

/// Total and free bytes of the filesystem holding / from `df -B1 --output=size,avail /`.
pub fn disk(df: &str) -> (u64, u64) {
    df.lines()
        .nth(1)
        .map(|l| {
            let v: Vec<u64> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            (v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0))
        })
        .unwrap_or((0, 0))
}

pub fn about() -> About {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let (disk_total, disk_free) = disk(&run("df", &["-B1", "--output=size,avail", "/"]).unwrap_or_default());
    About {
        os: os_name(&read("/etc/os-release")),
        logo: os_logo(&read("/etc/os-release")),
        hostname: read("/etc/hostname").trim().to_string(),
        cpu: cpu_model(&read("/proc/cpuinfo")),
        memory_gib: mem_gib(&read("/proc/meminfo")),
        gpus: gpus(&run("lspci", &["-mm"]).unwrap_or_default()),
        kernel: run("uname", &["-r"]).unwrap_or_default().trim().to_string(),
        disk_total,
        disk_free,
    }
}

// ---------------------------------------------------------------- Network (NetworkManager)

// the Wi-Fi list and the adapters, read from nmcli: yggdrasil-netjoin's parsers (packages/netjoin, shared with the installer,
// where their tests are)
pub use yggdrasil_netjoin::list::{cable_in, net_devices, nm_fields, wifi_list, NetDevice, Wifi};

/// A wired interface that is a phone sharing its connection over USB: the phone's name (its own, for an iPhone that trusts
/// this computer; else its model), for "Tether (NAME)".
pub fn phone_name(dev: &str) -> Option<String> {
    yggdrasil_netjoin::list::phone_link(std::path::Path::new("/sys"), dev, &yggdrasil_netjoin::list::iphone_name)
}

#[derive(Clone, Debug, Default)]
pub struct Network {
    pub wifi_on: bool,
    pub devices: Vec<NetDevice>,
    pub networks: Vec<Wifi>,
    pub saved: Vec<crate::netconf::Profile>,
    /// What each connected profile (by its id) was given: addresses, router, DNS.
    pub live: std::collections::HashMap<String, crate::netconf::Live>,
    /// The security monitor's device list for the connection that has the router (its id, and the list), when it keeps one.
    pub lan: Option<(String, crate::devices::List)>,
    /// What the radio last heard: the kernel's scan list, read without sending anything, grouped by name
    /// (yggdrasil-wifiscan). Empty when Wi-Fi is off or the list could not be read (`air_error` says why). Shared, not
    /// copied, when the page takes its copy of the data each frame.
    pub air: std::sync::Arc<Vec<yggdrasil_wifiscan::Network>>,
    pub air_error: String,
    /// What Settings remembers between visits: when each access point was first and last heard, each network's last lease.
    pub memory: std::sync::Arc<crate::wifimem::Memory>,
    /// The adapters' hardware addresses (yggdrasil-netjoin, read over D-Bus; with a fixture its own), and whether the system gives
    /// each Wi-Fi network a private address of its own (NetworkManager's configuration): the join window shows them.
    pub addresses: Vec<yggdrasil_netjoin::mac::Adapter>,
    pub private_wifi: bool,
    /// The link the internet goes through (its interface: the lowest default route; YGG-107), None with a fixture or none.
    pub through: Option<String>,
    /// Whether saved networks may connect before anyone signs in (Heimdall's gate, netgate.rs); None without the gate.
    pub connect_before_signin: Option<bool>,
}

impl Network {
    /// What the radio heard of the network with this name (NetworkManager's name for it).
    pub fn air_for(&self, ssid: &str) -> Option<&yggdrasil_wifiscan::Network> {
        if ssid.is_empty() {
            return None;
        }
        self.air
            .iter()
            .find(|a| !a.hidden() && a.ssid == ssid.as_bytes())
            .or_else(|| self.air.iter().find(|a| !a.hidden() && a.name() == ssid))
    }
}

/// Who made an access point ("" when not known: a made-up address, or not in the IEEE's lists). Heimdall's maker lookup
/// (`heimdall-macvendor`): all four IEEE registries when downloaded, else hwdata's lists, read once and kept.
pub fn maker(mac: &[u8; 6]) -> &'static str {
    match heimdall_macvendor::lookup(mac) {
        heimdall_macvendor::Answer::Vendor(v) => v.short,
        _ => "",
    }
}

/// The company a vendor-specific element names by its 24-bit identifier.
pub fn element_maker(oui: [u8; 3]) -> Option<&'static str> {
    heimdall_macvendor::global().lookup_oui(oui).map(|v| v.short)
}

/// The kernel's last scan results on the Wi-Fi adapters (or a fixture's made-up ones), grouped by name.
fn air(devices: &[String]) -> (Vec<yggdrasil_wifiscan::Network>, String) {
    if let Some(f) = crate::fixture::get() {
        return (yggdrasil_wifiscan::group(yggdrasil_wifiscan::parse_fixture(&f.scan)), String::new());
    }
    let mut all = Vec::new();
    let mut err = String::new();
    for d in devices {
        match yggdrasil_wifiscan::nl80211::scan_dump(d) {
            Ok(v) => all.extend(v),
            Err(e) => err = e.to_string(),
        }
    }
    (yggdrasil_wifiscan::group(all), if devices.is_empty() { String::new() } else { err })
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Which hardware (MAC) address the computer shows a network, as on phones.
#[derive(Clone, Debug, PartialEq)]
pub enum MacMode {
    /// A random address of its own for this network, the same every time (NetworkManager's "stable"). The default.
    Private,
    /// A new random address every time it connects.
    Random,
    /// The adapter's real address.
    Real,
    /// One typed in.
    Custom(String),
}

impl MacMode {
    /// From NetworkManager's cloned-mac-address value. Unset follows the default, which the security setup makes private on Wi-Fi.
    pub fn from_nm(v: &str, wifi: bool) -> MacMode {
        match v.trim() {
            "stable" | "stable-ssid" => MacMode::Private,
            "random" => MacMode::Random,
            "permanent" | "preserve" => MacMode::Real,
            "" | "--" => {
                if wifi {
                    MacMode::Private
                } else {
                    MacMode::Real
                }
            }
            a if valid_mac(a) => MacMode::Custom(a.to_uppercase()),
            _ => MacMode::Private,
        }
    }

    pub fn to_nm(&self) -> String {
        match self {
            MacMode::Private => "stable".into(),
            MacMode::Random => "random".into(),
            MacMode::Real => "permanent".into(),
            MacMode::Custom(a) => a.to_uppercase(),
        }
    }
}

/// A usable address to type in: six pairs of hex digits, and not a group (multicast) address.
pub fn valid_mac(a: &str) -> bool {
    let parts: Vec<&str> = a.split(':').collect();
    parts.len() == 6
        && parts.iter().all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
        && u8::from_str_radix(parts[0], 16).map(|b| b & 1 == 0).unwrap_or(false)
}

/// A random address of the kind phones use: locally administered and not a group address, so it cannot clash with a real
/// adapter's.
pub fn random_mac() -> String {
    let mut b = [0u8; 6];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b.copy_from_slice(&t.to_le_bytes()[..6]);
    }
    b[0] = (b[0] & 0xfc) | 0x02;
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(":")
}

/// The saved networks (NetworkManager profiles, Wi-Fi and wired) with their settings.
fn saved_nets() -> Vec<crate::netconf::Profile> {
    let mut out = vec![];
    for line in run("nmcli", &["-t", "-f", "NAME,UUID,TYPE", "connection", "show"]).unwrap_or_default().lines() {
        let f = nm_fields(line);
        if f.len() < 3 || (f[2] != "802-11-wireless" && f[2] != "802-3-ethernet") {
            continue;
        }
        if let Some(p) = crate::netconf::load(&f[1]) {
            out.push(p);
        }
    }
    out
}

/// The connected profiles and the device each is on (`nmcli -t -f UUID,DEVICE connection show --active`).
pub fn active_profiles(text: &str) -> Vec<(String, String)> {
    text.lines().map(nm_fields).filter(|f| f.len() >= 2 && !f[1].is_empty()).map(|f| (f[0].clone(), f[1].clone())).collect()
}

pub fn network() -> Network {
    let mut n = Network {
        wifi_on: run("nmcli", &["radio", "wifi"]).map(|s| s.trim() == "enabled").unwrap_or(false),
        devices: net_devices(&run("nmcli", &["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"]).unwrap_or_default()),
        networks: wifi_list(
            &run("nmcli", &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY,BSSID", "device", "wifi", "list"]).unwrap_or_default(),
        ),
        saved: saved_nets(),
        live: active_profiles(&run("nmcli", &["-t", "-f", "UUID,DEVICE", "connection", "show", "--active"]).unwrap_or_default())
            .into_iter()
            .map(|(uuid, dev)| (uuid, crate::netconf::live(&dev)))
            .collect(),
        lan: None,
        air: Default::default(),
        air_error: String::new(),
        memory: Default::default(),
        addresses: crate::fixture::get().map_or_else(yggdrasil_netjoin::mac::adapters, |f| f.adapters()),
        private_wifi: crate::fixture::get().is_none() && yggdrasil_netjoin::mac::nm_private_wifi(),
        through: if crate::fixture::get().is_some() {
            None
        } else {
            yggdrasil_netjoin::list::internet_link(
                &std::fs::read_to_string("/proc/net/route").unwrap_or_default(),
                std::path::Path::new("/sys"),
            )
        },
        connect_before_signin: crate::netgate::read(),
    };
    // the connection to the router (not a VPN or Tailscale's tunnel)
    let home = n.live.iter().filter(|(_, l)| !l.router.is_empty()).map(|(u, _)| u.clone()).min();
    n.lan = home.and_then(|u| crate::devices::load(&u).map(|l| (u, l)));
    if n.wifi_on {
        let devs: Vec<String> = n.devices.iter().filter(|d| d.kind == "wifi").map(|d| d.device.clone()).collect();
        let (heard, err) = air(&devs);
        n.air = std::sync::Arc::new(heard);
        n.air_error = err;
    }
    remember(&mut n, unix_now());
    // the makers' lists are read here, off the window's thread, the first time
    heimdall_macvendor::global();
    n
}

/// The Wi-Fi lists read again after a scan (wifi_live.rs), without the rest of the page: NetworkManager's list as it stands
/// (nmcli is told not to scan itself), what the radio heard and Settings' memory of when each was heard.
#[derive(Debug)]
pub struct Air {
    pub networks: Vec<Wifi>,
    pub air: std::sync::Arc<Vec<yggdrasil_wifiscan::Network>>,
    pub air_error: String,
    pub memory: std::sync::Arc<crate::wifimem::Memory>,
}

/// `Air` on these Wi-Fi adapters.
pub fn wifi_air(devices: &[String]) -> Air {
    let list = run("nmcli", &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY,BSSID", "device", "wifi", "list", "--rescan", "no"]);
    let (heard, air_error) = air(devices);
    let mut m = crate::wifimem::load();
    if note_heard(&mut m, &heard, unix_now()) && crate::fixture::get().is_none() {
        let _ = crate::wifimem::save(&m);
    }
    Air { networks: wifi_list(&list.unwrap_or_default()), air: std::sync::Arc::new(heard), air_error, memory: std::sync::Arc::new(m) }
}

impl Network {
    /// Takes the Wi-Fi lists read again after a scan; the rest of the page stays as it was read.
    pub fn take_air(&mut self, a: Air) {
        self.networks = a.networks;
        self.air = a.air;
        self.air_error = a.air_error;
        self.memory = a.memory;
    }
}

/// Notes when each access point heard was last heard; true when the memory should be written.
fn note_heard(m: &mut crate::wifimem::Memory, air: &[yggdrasil_wifiscan::Network], now: i64) -> bool {
    let mut write = false;
    for ap in air.iter().flat_map(|a| a.aps.iter()) {
        let ago = i64::from(ap.bss.seen_ms_ago.unwrap_or(0)) / 1000;
        write |= m.note_seen(&yggdrasil_wifiscan::mac_text(&ap.bss.bssid), now - ago);
    }
    write
}

/// Notes what was heard and the saved networks' leases in Settings' memory (wifimem.rs), and keeps it in `n` for the pages.
/// With a fixture it is read, never written.
fn remember(n: &mut Network, now: i64) {
    let mut m = crate::wifimem::load();
    let mut write = note_heard(&mut m, &n.air, now);
    for p in &n.saved {
        if let Some(l) = n.live.get(&p.uuid).filter(|l| !l.v4.is_empty() || !l.router.is_empty()) {
            write |= m.note_lease(&p.uuid, crate::wifimem::Lease::from_live(l, now));
        }
    }
    let saved: Vec<&str> = n.saved.iter().map(|p| p.uuid.as_str()).collect();
    write |= m.prune(now, &saved);
    if write && crate::fixture::get().is_none() {
        let _ = crate::wifimem::save(&m);
    }
    n.memory = std::sync::Arc::new(m);
}

#[cfg(test)]
mod mac_tests {
    use super::*;

    #[test]
    fn address_settings_read_write_and_check() {
        assert_eq!(MacMode::from_nm("stable", true), MacMode::Private);
        assert_eq!(MacMode::from_nm("random", true), MacMode::Random);
        assert_eq!(MacMode::from_nm("permanent", true), MacMode::Real);
        assert_eq!(MacMode::from_nm("", true), MacMode::Private, "Wi-Fi defaults to private");
        assert_eq!(MacMode::from_nm("", false), MacMode::Real, "wired keeps the real one by default");
        assert_eq!(MacMode::from_nm("02:1a:2b:3c:4d:5e", true), MacMode::Custom("02:1A:2B:3C:4D:5E".into()));
        assert_eq!(MacMode::Custom("02:1a:2b:3c:4d:5e".into()).to_nm(), "02:1A:2B:3C:4D:5E");
        assert!(valid_mac("02:1A:2B:3C:4D:5E"));
        assert!(!valid_mac("01:1A:2B:3C:4D:5E"), "a group address");
        assert!(!valid_mac("02:1A:2B:3C:4D"), "five pairs");
        assert!(!valid_mac("02:1A:2B:3C:4D:ZZ"));
        for _ in 0..20 {
            let r = random_mac();
            assert!(valid_mac(&r), "{r}");
            assert_eq!(u8::from_str_radix(&r[..2], 16).unwrap() & 0x03, 0x02, "locally administered, not a group: {r}");
        }
        assert_ne!(random_mac(), random_mac());
    }
}

// ---------------------------------------------------------------- Bluetooth (bluetoothctl)

#[derive(Clone, Debug, PartialEq)]
pub struct BtDevice {
    pub mac: String,
    pub name: String,
    pub connected: bool,
    pub kind: String,
    pub battery: Option<u8>,
    /// A random address (Bluetooth LE privacy, BlueZ's AddressType "random"): it changes and names no maker.
    pub random: bool,
}

/// `bluetoothctl devices [Paired]`: "Device AA:BB:.. Name".
pub fn bt_list(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.strip_prefix("Device "))
        .filter_map(|r| r.split_once(' ').map(|(m, n)| (m.to_string(), n.trim().to_string())))
        .collect()
}

/// Devices found nearby that are not paired yet (bluetoothctl lists both; nameless ones, shown only as their address, are left
/// out: nothing to recognise them by).
pub fn bt_nearby() -> Vec<(String, String)> {
    let paired: Vec<String> =
        bt_list(&run("bluetoothctl", &["devices", "Paired"]).unwrap_or_default()).into_iter().map(|(m, _)| m).collect();
    bt_list(&run("bluetoothctl", &["devices"]).unwrap_or_default())
        .into_iter()
        .filter(|(m, n)| !paired.contains(m) && !n.is_empty() && n.replace('-', ":") != *m)
        .collect()
}

/// The BlueZ object of a device: /org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF (the first adapter).
pub fn bt_path(mac: &str) -> Option<String> {
    let adapter = std::fs::read_dir("/sys/class/bluetooth")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("hci") && !n.contains(':'))
        .min()?;
    (mac.len() == 17 && mac.chars().all(|c| c.is_ascii_hexdigit() || c == ':'))
        .then(|| format!("/org/bluez/{adapter}/dev_{}", mac.replace(':', "_")))
}

/// Pairs with a device, trusts it (it may connect by itself later) and connects. A code to compare or type is asked by
/// Yggdrasil's own agent (yggdrasil-polkit is BlueZ's default agent), not here.
pub fn bt_pair(mac: &str) -> Result<(), String> {
    let path = bt_path(mac).ok_or("not a device address")?;
    let ask = |args: &[&str]| -> Result<(), String> {
        let o = Command::new("busctl").args(["--timeout=90"]).args(args).output().map_err(|e| e.to_string())?;
        if o.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
    };
    ask(&["call", "org.bluez", &path, "org.bluez.Device1", "Pair"])
        .map_err(|e| if e.contains("AlreadyExists") { String::new() } else { format!("Couldn't pair: {e}") })
        .or_else(|e| if e.is_empty() { Ok(()) } else { Err(e) })?;
    ask(&["set-property", "org.bluez", &path, "org.bluez.Device1", "Trusted", "b", "true"])?;
    match ask(&["call", "org.bluez", &path, "org.bluez.Device1", "Connect"]) {
        Ok(()) => Ok(()),
        // a device with nothing BlueZ connects by itself (only a serial port, such as an OBD adapter): it is paired, and an app
        // opens its port when it needs it; before, this read as a failed pairing (an OBDLink MX+, 2026-11-13)
        Err(e) if connects_only_through_an_app(&e) => Ok(()),
        Err(e) => Err(format!("Paired, but couldn't connect yet: {e}")),
    }
}

/// `bluetoothctl VERB MAC` (connect, disconnect, remove...), reading what it says: bluetoothctl reports a failure on its
/// standard output, so Settings showed only "That did not work". Connecting a device that only an app opens (an OBD adapter's
/// serial port) is not a failure: it is paired, and the app connects it (an OBDLink MX+, 2026-11-13).
pub fn bt_act(verb: &str, mac: &str) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    let o = Command::new("bluetoothctl").args([verb, mac]).output().map_err(|e| format!("bluetoothctl: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    bt_outcome(verb, o.status.success(), &text)
}

pub fn bt_outcome(verb: &str, ok: bool, text: &str) -> Result<(), String> {
    let failed = text.lines().find(|l| l.contains("Failed") || l.contains("Error")).map(|l| l.trim().to_string());
    match failed {
        None if ok => Ok(()),
        Some(f) if verb == "connect" && connects_only_through_an_app(&f) => Ok(()),
        Some(f) => Err(f),
        None => Err(text.lines().last().unwrap_or("bluetoothctl failed").trim().to_string()),
    }
}

/// BlueZ's answer to Connect when the device offers no profile it connects by itself (no audio, no keyboard or mouse).
pub fn connects_only_through_an_app(err: &str) -> bool {
    err.contains("No more profiles to connect to") || err.contains("profile-unavailable") || err.contains("org.bluez.Error.NotAvailable")
}

/// `bluetoothctl info MAC`: (connected, icon kind, battery %).
pub fn bt_info(text: &str) -> (bool, String, Option<u8>) {
    let mut connected = false;
    let mut kind = String::new();
    let mut battery = None;
    for l in text.lines().map(str::trim) {
        if let Some(v) = l.strip_prefix("Connected:") {
            connected = v.trim() == "yes";
        } else if let Some(v) = l.strip_prefix("Icon:") {
            kind = v.trim().to_string();
        } else if let Some(v) = l.strip_prefix("Battery Percentage:") {
            // "0x5a (90)"
            battery = v.split('(').nth(1).and_then(|x| x.trim_end_matches(')').trim().parse().ok());
        }
    }
    (connected, kind, battery)
}

/// `bluetoothctl info MAC`'s first line, "Device AA:BB:.. (random)": the address is a random one, not the maker's.
pub fn bt_random(text: &str) -> bool {
    text.lines().next().is_some_and(|l| l.trim_end().ends_with("(random)"))
}

pub fn bt_powered(show: &str) -> Option<bool> {
    show.lines().map(str::trim).find_map(|l| l.strip_prefix("Powered:")).map(|v| v.trim() == "yes")
}

#[derive(Clone, Debug, Default)]
pub struct Bluetooth {
    pub present: bool,
    pub powered: bool,
    /// Paired devices other than game controllers.
    pub devices: Vec<BtDevice>,
    /// Game controllers: the ones connected now (USB or Bluetooth, from the kernel), the paired Bluetooth ones (connected or
    /// not), and the lights chosen for them (shared with the Controllers plugin, which puts them back on every connection).
    pub pads: Vec<gamepads::Pad>,
    pub paired_pads: Vec<BtDevice>,
    pub pad_settings: gamepads::Settings,
}

pub fn bluetooth() -> Bluetooth {
    let show = run("bluetoothctl", &["show"]).unwrap_or_default();
    let powered = bt_powered(&show);
    let (paired_pads, devices): (Vec<BtDevice>, Vec<BtDevice>) = bt_list(&run("bluetoothctl", &["devices", "Paired"]).unwrap_or_default())
        .into_iter()
        .map(|(mac, name)| {
            let info = run("bluetoothctl", &["info", &mac]).unwrap_or_default();
            let (connected, kind, battery) = bt_info(&info);
            BtDevice { mac, name, connected, kind, battery, random: bt_random(&info) }
        })
        .partition(|d| d.kind == "input-gaming");
    Bluetooth {
        present: powered.is_some(),
        powered: powered.unwrap_or(false),
        devices,
        pads: gamepads::list(),
        paired_pads,
        pad_settings: gamepads::Settings::load(),
    }
}

// ---------------------------------------------------------------- Sound (pactl, PipeWire)

#[derive(Clone, Debug, PartialEq)]
pub struct AudioDevice {
    pub name: String,
    pub description: String,
    pub volume: u32,
    pub muted: bool,
}

/// `pactl -f json list sinks` (or sources; monitors of outputs are left out).
pub fn audio_devices(json: &str) -> Vec<AudioDevice> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|d| d["monitor_of_sink"].is_null() || d["monitor_of_sink"] == "n/a")
                .filter(|d| !d["name"].as_str().unwrap_or("").ends_with(".monitor"))
                .map(|d| {
                    let vol = d["volume"]
                        .as_object()
                        .and_then(|o| o.values().next())
                        .and_then(|c| c["value_percent"].as_str())
                        .and_then(|p| p.trim_end_matches('%').trim().parse().ok())
                        .unwrap_or(0);
                    AudioDevice {
                        name: d["name"].as_str().unwrap_or("").to_string(),
                        description: d["description"].as_str().unwrap_or("").to_string(),
                        volume: vol,
                        muted: d["mute"].as_bool().unwrap_or(false),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Clone, Debug, Default)]
pub struct Sound {
    pub outputs: Vec<AudioDevice>,
    pub inputs: Vec<AudioDevice>,
    pub default_output: String,
    pub default_input: String,
}

pub fn sound() -> Sound {
    Sound {
        outputs: audio_devices(&run("pactl", &["-f", "json", "list", "sinks"]).unwrap_or_default()),
        inputs: audio_devices(&run("pactl", &["-f", "json", "list", "sources"]).unwrap_or_default()),
        default_output: run("pactl", &["get-default-sink"]).unwrap_or_default().trim().to_string(),
        default_input: run("pactl", &["get-default-source"]).unwrap_or_default().trim().to_string(),
    }
}

// ---------------------------------------------------------------- Displays (through the compositor)

#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub refresh: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    /// The monitor's maker and model (empty when the compositor does not say): the main display is chosen by them.
    pub make: String,
    pub model: String,
    pub enabled: bool,
    /// The main display (yggdrasil_conf::display): the dock, notifications and the start menu are there.
    pub primary: bool,
    pub scale: f64,
    pub current: String,
    pub modes: Vec<Mode>,
    pub x: i64,
    pub y: i64,
    /// Turned: 0 none, 1 90°, 2 180°, 3 270° (wl_output's transforms; 4 to 7 are those flipped).
    pub transform: u32,
    /// The turn is written to monitors.lua even when it is none (`transform = 0`): it was chosen here, or the file already said
    /// one. A laptop's or handheld's panel mounted turned in its case starts turned by its 'panel orientation' on Yggdrasil's
    /// own compositor unless the file gives a turn, so "none" left out would not last past the next start.
    pub turn_kept: bool,
    /// The screen it shows a copy of (Duplicate), when it does.
    pub mirror_of: Option<String>,
    /// Variable refresh rate as monitors.lua sets it (0 off, 1 on, 2 for full-screen games); None: the session's own setting.
    pub vrr: Option<u8>,
    /// It can vary its refresh rate.
    pub varies: bool,
}

impl Output {
    /// Its size in the space of all screens (logical pixels): the mode over the scale the compositor draws it at, turned when it is
    /// turned. A screen that is off and says no mode takes its largest one.
    pub fn logical(&self) -> (i32, i32) {
        let (w, h) = match self.current_mode().filter(|m| m.width > 0 && m.height > 0) {
            Some(m) => (m.width, m.height),
            None => self.resolutions().first().copied().unwrap_or((1920, 1080)),
        };
        let s = if self.scale.is_finite() && self.scale > 0.1 { self.scale } else { 1.0 };
        let s = yggdrasil_conf::display::covering_scale(s, (w as i32, h as i32));
        let (w, h) = ((w as f64 / s).round() as i32, (h as f64 / s).round() as i32);
        if self.transform % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// A mode to switch it on with: the one it has, else its largest at its fastest rate.
    pub fn mode_to_use(&self) -> String {
        match self.current_mode().filter(|m| m.width > 0 && m.height > 0) {
            Some(m) => m.id.clone(),
            None => self
                .resolutions()
                .first()
                .and_then(|&(w, h)| self.rates(w, h).first().map(|m| m.id.clone()))
                .unwrap_or_else(|| self.current.clone()),
        }
    }

    /// As the main display's choice sees it.
    pub fn seen(&self) -> yggdrasil_conf::display::Seen<'_> {
        yggdrasil_conf::display::Seen { connector: &self.name, make: &self.make, model: &self.model, x: self.x as i32, y: self.y as i32 }
    }

    pub fn current_mode(&self) -> Option<&Mode> {
        self.modes.iter().find(|m| m.id == self.current)
    }
    /// Distinct resolutions, largest first.
    pub fn resolutions(&self) -> Vec<(u32, u32)> {
        let mut r: Vec<(u32, u32)> = self.modes.iter().map(|m| (m.width, m.height)).collect();
        r.sort_by(|a, b| (b.0 * b.1).cmp(&(a.0 * a.1)).then(b.0.cmp(&a.0)));
        r.dedup();
        r
    }
    /// Modes of one resolution, fastest first.
    pub fn rates(&self, w: u32, h: u32) -> Vec<&Mode> {
        let mut r: Vec<&Mode> = self.modes.iter().filter(|m| m.width == w && m.height == h).collect();
        r.sort_by(|a, b| b.refresh.partial_cmp(&a.refresh).unwrap_or(std::cmp::Ordering::Equal));
        r
    }
}

#[derive(Clone, Debug, Default)]
pub struct Displays {
    pub outputs: Vec<Output>,
    pub tiling: String,
    pub caps: Caps,
    /// Older (X11) programs are enlarged to the desktop's scale, not drawn at the screen's own resolution (xwayland.conf). None
    /// without Yggdrasil's compositor.
    pub stretch: Option<bool>,
    /// The apps draw their windows on the processor (appearance.conf).
    pub software: bool,
}

/// What the compositor can do beyond modes, scales, places and switching a screen off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// Turn a screen (portrait).
    pub transform: bool,
    /// Show a copy of another screen (Duplicate).
    pub mirror: bool,
    /// Variable refresh rate per screen (for one that can: `Output::varies`).
    pub vrr: bool,
}

/// What Yggdrasil's compositor applies (a fixture stands in for it): monitors.lua's `transform`, `mirror` and `vrr`. Without the
/// compositor nothing of it is.
fn caps() -> Caps {
    caps_for(session())
}

/// What is offered with Yggdrasil's compositor (`compositor`), or without it.
fn caps_for(compositor: bool) -> Caps {
    Caps { transform: compositor, mirror: compositor, vrr: compositor }
}

pub fn displays() -> Displays {
    let tiling = yggdrasil_conf::tiling::outputs().join(",");
    let stretch = session().then(yggdrasil_conf::x11::stretch);
    let software = crate::fixture::get().is_none() && yggdrasil_conf::appearance::software_drawing();
    Displays { outputs: current_outputs().unwrap_or_default(), tiling, caps: caps(), stretch, software }
}

/// The screens now, with the main display marked and what monitors.lua adds (variable refresh rate).
fn current_outputs() -> Option<Vec<Output>> {
    let main = yggdrasil_conf::display::load();
    let screens = screens_all()?;
    let mut outs = outputs_from(&screens, main.as_ref());
    let lua = std::fs::read_to_string(monitors_path()).unwrap_or_default();
    for o in &mut outs {
        o.vrr = lua_value(&lua, &o.name, "vrr").and_then(|v| v.parse().ok()).filter(|v: &u8| *v <= 2);
        o.turn_kept = lua_value(&lua, &o.name, "transform").is_some();
    }
    Some(outs)
}

pub fn monitors_path() -> std::path::PathBuf {
    yggdrasil_conf::dirs::config().join("monitors.lua")
}

/// A value of the last `hl.monitor({ output = "NAME", ... })` line naming a screen (the form Settings writes, one per line).
fn lua_value(lua: &str, output: &str, key: &str) -> Option<String> {
    let named = format!("output = \"{output}\"");
    let line = lua.lines().rev().find(|l| l.trim_start().starts_with("hl.monitor(") && l.contains(&named))?;
    let inside = line.split_once('{')?.1.rsplit_once('}')?.0;
    inside.split(',').filter_map(|p| p.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().trim_matches('"').to_string())
}

/// The compositor (yggdrasil-wm), unless a made-up system (a fixture) stands in for the real one.
pub fn desk() -> Option<yggdrasil_wm::Desk> {
    if crate::fixture::get().is_some() {
        return None;
    }
    yggdrasil_wm::Desk::detect()
}

/// Every screen, switched-off ones too, with the modes it offers: from the compositor (a fixture answers as its `screens
/// all`).
fn screens_all() -> Option<Vec<yggdrasil_wm::Screen>> {
    if let Some(f) = crate::fixture::get() {
        let lines =
            |c: &str| f.answer("yggdrasil-compositor", &["ctl", c]).unwrap_or_default().lines().map(String::from).collect::<Vec<_>>();
        let mut all = f.answer("yggdrasil-compositor", &["ctl", "screens", "all"]).map(|t| screens_of(&t))?;
        yggdrasil_wm::own::copies_and_rates(&mut all, &lines("copies"), &lines("varies"));
        return Some(all);
    }
    yggdrasil_wm::Desk::detect().map(|d| d.screens_all())
}

/// The compositor reads its settings again (after Settings wrote them).
pub fn reload() -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    desk().ok_or("The desktop isn't responding")?.reload()
}

/// The compositor's `screens all` lines as screens.
pub fn screens_of(lines: &str) -> Vec<yggdrasil_wm::Screen> {
    lines.lines().enumerate().filter_map(|(i, l)| yggdrasil_wm::own::parse_screen(i, l, None)).collect()
}

/// This is Yggdrasil's session: its compositor answers (or a fixture stands in for one).
pub fn session() -> bool {
    crate::fixture::get().is_some() || desk().is_some()
}

/// The screens as the compositor lists them. It has no "main" screen of its own: it is the one chosen here
/// (`main`, when that monitor is on), else the one at the top left of the space. A screen that does not say its refresh rate is
/// taken as 60 Hz, and its mode now is always among its modes.
pub fn outputs_from(screens: &[yggdrasil_wm::Screen], main: Option<&yggdrasil_conf::display::MainDisplay>) -> Vec<Output> {
    let mut outs: Vec<Output> = screens
        .iter()
        .map(|m| {
            let (w, h, r) = (m.width, m.height, m.refresh.unwrap_or(60.0));
            let mut modes: Vec<Mode> = m.modes.iter().filter_map(|x| parse_mode(x)).collect();
            let current = mode_id(w, h, r);
            if !modes.iter().any(|x| x.id == current) {
                modes.push(Mode { id: current.clone(), width: w, height: h, refresh: r });
            }
            Output {
                name: m.name.clone(),
                make: m.make.clone(),
                model: m.model.clone(),
                // (the compositor lists a copy as off: it is no part of the desktop)
                enabled: !m.disabled || m.copy_of.is_some(),
                primary: false,
                scale: yggdrasil_conf::display::chosen_scale(m.scale.unwrap_or(1.0), (w as i32, h as i32)),
                current,
                modes,
                x: m.x as i64,
                y: m.y as i64,
                transform: m.transform,
                turn_kept: false,
                mirror_of: m.copy_of.clone(),
                vrr: None,
                varies: m.varies,
            }
        })
        .collect();
    let on: Vec<usize> = (0..outs.len()).filter(|&i| outs[i].enabled && outs[i].mirror_of.is_none()).collect();
    let seen: Vec<yggdrasil_conf::display::Seen> = on.iter().map(|&i| outs[i].seen()).collect();
    if let Some(i) = yggdrasil_conf::display::pick(main, &seen).map(|k| on[k]) {
        outs[i].primary = true;
    }
    outs
}

/// Makes this monitor the main display: the dock, notifications and the start menu move there (the panel watches the file), and
/// it stays the main one on another port. Yggdrasil's own compositor reads it again too (its main screen: X11 programs' primary).
pub fn set_main_display(o: &Output) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    yggdrasil_conf::display::save(&yggdrasil_conf::display::MainDisplay::of(&o.seen())).map_err(|e| e.to_string())?;
    match desk() {
        Some(d) => d.reload(),
        None => Ok(()),
    }
}

fn mode_id(w: u32, h: u32, r: f64) -> String {
    format!("{w}x{h}@{r:.2}")
}

/// "3440x1440@180.00Hz" -> a mode.
fn parse_mode(s: &str) -> Option<Mode> {
    let (size, rate) = s.trim_end_matches("Hz").split_once('@')?;
    let (w, h) = size.split_once('x')?;
    let (w, h, r) = (w.parse().ok()?, h.parse().ok()?, rate.parse::<f64>().ok()?);
    Some(Mode { id: mode_id(w, h, r), width: w, height: h, refresh: r })
}

/// The monitor lines of `~/.config/yggdrasil/monitors.lua` for these screens (the compositor loads the file). The file's form, `hl.monitor({ ... })` lines, is the one it has always had.
pub fn monitors_lua(outs: &[Output]) -> String {
    let mut t = String::from("-- Written by Settings > Displays. Loaded by Yggdrasil's compositor.\n");
    for o in outs {
        if !o.enabled {
            t.push_str(&format!("hl.monitor({{ output = \"{}\", disabled = true }})\n", o.name));
            continue;
        }
        let place = match &o.mirror_of {
            Some(of) => format!("position = \"auto\", scale = {}, mirror = \"{of}\"", o.scale),
            None => format!("position = \"{}x{}\", scale = {}", o.x, o.y, o.scale),
        };
        let mut extra = String::new();
        if o.transform != 0 || o.turn_kept {
            extra.push_str(&format!(", transform = {}", o.transform));
        }
        if let Some(v) = o.vrr {
            extra.push_str(&format!(", vrr = {v}"));
        }
        t.push_str(&format!("hl.monitor({{ output = \"{}\", mode = \"{}\", {place}{extra} }})\n", o.name, o.mode_to_use()));
    }
    t
}

/// monitors.lua before a change, to put back (None: there was none).
pub type Snapshot = Option<String>;

/// Changes the screens: `change` gets them as the compositor reports them now (the main display marked) and changes them; the
/// whole list is written to ~/.config/yggdrasil/monitors.lua and the compositor reads it again. The file as it was comes back,
/// for "Keep these display settings?".
pub fn set_screens(change: impl FnOnce(&mut Vec<Output>) -> Result<(), String>) -> Result<Snapshot, String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    let mut outs = current_outputs().ok_or("The desktop isn't responding")?;
    change(&mut outs)?;
    let path = monitors_path();
    let before = std::fs::read_to_string(&path).ok();
    write_file(&path, &monitors_lua(&outs))?;
    reload()?;
    Ok(before)
}

/// Puts monitors.lua back as it was before a change (removed when there was none) and has the compositor read it.
pub fn restore_screens(before: Snapshot) -> Result<(), String> {
    let path = monitors_path();
    match before {
        Some(t) => write_file(&path, &t)?,
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
    reload()
}

/// Written beside and renamed: the compositor never reads half a file.
fn write_file(path: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("lua.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Shows each screen's number large on it for a few seconds (the panel draws them): "DP-1=1,DP-3=2".
pub fn identify(numbers: &[(String, u32)]) -> Result<(), String> {
    let list = numbers.iter().map(|(n, k)| format!("{n}={k}")).collect::<Vec<_>>().join(",");
    act("busctl", &["--user", "call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "Identify", "s", &list])
}

/// Turns tiling on or off for one screen: the shared list (yggdrasil_conf::tiling) and then whoever draws the windows.
pub fn set_tiling(name: &str, on: bool) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    let mut list = yggdrasil_conf::tiling::outputs();
    list.retain(|n| n != name);
    if on {
        list.push(name.to_string());
    }
    yggdrasil_conf::tiling::set_outputs(&list).map_err(|e| e.to_string())?;
    reload()
}

pub fn set_stretch(on: bool) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    yggdrasil_conf::x11::set_stretch(on).map_err(|e| e.to_string())?;
    reload()
}

/// Whether the apps draw their windows on the processor (Displays > Drawing).
pub fn set_software_drawing(on: bool) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    yggdrasil_conf::appearance::set_software_drawing(on).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- Appearance

/// The accents that Settings offers, by hue. Four are colours of old Japan (YGG-603): Edo purple (edo-murasaki), evergreen (tokiwa),
/// vermilion (shu) and madder red (akane); each has 3:1 at least on the pages of both styles.
pub const ACCENTS: [(&str, [u8; 3]); 14] = [
    ("Purple", [124, 84, 214]),
    ("Edo purple", [0x74, 0x53, 0x99]),
    ("Blue", [61, 132, 245]),
    ("Teal", [38, 162, 158]),
    ("Green", [52, 168, 83]),
    ("Evergreen", [0x00, 0x7b, 0x43]),
    ("Yellow", [230, 176, 30]),
    ("Orange", [240, 120, 40]),
    ("Vermilion", [0xeb, 0x61, 0x01]),
    ("Red", [224, 60, 70]),
    ("Madder red", [0xb7, 0x28, 0x2e]),
    // Rosewood #65000b (2026-11-07), BlackArch's kind of deep red, beside LykanOS's teal; on a dark style its text is lifted
    ("Rosewood", [101, 0, 11]),
    ("Pink", [220, 90, 160]),
    ("White", [255, 255, 255]),
];

/// An icon pack (a freedesktop icon theme) that can be chosen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IconPack {
    /// The folder name, which is what the settings store.
    pub id: String,
    pub name: String,
    /// Installed by the user (in ~/.local/share/icons), so it can be removed from here.
    pub user: bool,
    /// A few sample icons (folder, files, settings, a browser) to show what the pack looks like.
    pub preview: Vec<std::path::PathBuf>,
}

/// A mouse pointer theme (an X cursor theme: a folder with a cursors/ folder in it) that can be chosen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CursorTheme {
    /// The folder name, which is what the settings store.
    pub id: String,
    pub name: String,
    /// Installed by the user (in ~/.local/share/icons or ~/.icons).
    pub user: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Appearance {
    pub icon_packs: Vec<IconPack>,
    /// The id of the pack in use.
    pub icon_theme: String,
    pub cursors: Vec<CursorTheme>,
    /// The id of the pointer theme in use.
    pub cursor: String,
    pub dark: bool,
    /// The colour scheme's name in appearance.conf.
    pub scheme: &'static str,
    pub accent: Option<[u8; 3]>,
    /// Which of the two go with the wallpaper (wallmatch.rs), and whether they can: the panel draws one.
    pub style_follows: bool,
    pub accent_follows: bool,
    pub wall_ours: bool,
    /// The pictures on offer (the built-in folders', then my own folders'), the one in use, and the folders and the slideshow.
    pub wallpapers: Vec<std::path::PathBuf>,
    /// What each of them is called (yggdrasil_conf::wallfacts::name).
    pub wall_names: Vec<String>,
    /// Which of them go through the day (wallday.rs).
    pub wall_lives: Vec<bool>,
    /// What each one's text file says: where it may be cut.
    pub wall_facts: Vec<yggdrasil_conf::wallfacts::Facts>,
    pub wall_current: Option<std::path::PathBuf>,
    /// The one in use goes through the day.
    pub wall_day: bool,
    pub wall_conf: yggdrasil_conf::wallpapers::Settings,
    pub panel: yggdrasil_conf::PanelConf,
}

pub fn appearance() -> Appearance {
    let look = yggdrasil_conf::appearance::load();
    let accent = look.accent;
    let wall_conf = yggdrasil_conf::wallpapers::Settings::load();
    let wallpapers = yggdrasil_conf::wallpapers::pictures(&wall_conf);
    let wall_current = yggdrasil_conf::wallpaper().map(std::path::PathBuf::from);
    let panel = yggdrasil_conf::PanelConf::load();
    Appearance {
        icon_packs: icon_packs(),
        icon_theme: current_icon_theme(),
        cursors: cursor_themes(),
        cursor: current_cursor(),
        dark: look.dark,
        scheme: look.scheme,
        accent,
        style_follows: look.style_follows,
        accent_follows: look.accent_follows,
        wall_ours: panel.own_wallpaper || yggdrasil_conf::own_session(),
        wall_names: wallpapers.iter().map(|p| yggdrasil_conf::wallfacts::name(p)).collect(),
        wall_lives: wallpapers.iter().map(|p| crate::wallday::lives(p)).collect(),
        wall_facts: wallpapers.iter().map(|p| yggdrasil_conf::wallfacts::Facts::of(p)).collect(),
        wallpapers,
        wall_day: wall_current.as_deref().is_some_and(crate::wallday::lives),
        wall_current,
        wall_conf,
        panel,
    }
}

// ---------------------------------------------------------------- Power

#[derive(Clone, Debug, Default)]
pub struct Power {
    pub profile: String,
    pub profiles: Vec<String>,
    /// The idle timers, in ~/.config/yggdrasil/idle.conf (yggdrasil-idle acts on them).
    pub idle: Idle,
    /// What the hardware allows and what is set for each mode (Developer options only).
    pub limits: Option<PowerLimits>,
    /// The graphics card unlock (Developer options, an NVIDIA card only).
    pub unlock: Option<GpuUnlock>,
    /// A laptop's battery; None on a computer without one (the Battery section is left out).
    pub battery: Option<Battery>,
    /// A laptop's fans and processor temperature, shown (not set: the firmware runs them) on a computer with a battery.
    pub laptop_cooling: Option<LaptopCooling>,
    /// The power mode for each power source (power.conf; the battery watcher switches when the laptop is plugged in or
    /// unplugged): a mode's id, or "keep".
    pub plugged_in: String,
    pub on_battery: String,
}

fn power_conf_path() -> std::path::PathBuf {
    yggdrasil_conf::dirs::config().join("power.conf")
}

/// power.conf's (plugged_in, on_battery): Performance plugged in and Balanced on battery unless set.
pub fn parse_power_conf(text: &str) -> (String, String) {
    let get = |key: &str, default: &str| {
        text.lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| default.to_string())
    };
    (get("plugged_in", "performance"), get("on_battery", "balanced"))
}

pub fn write_power_conf(plugged_in: &str, on_battery: &str) -> Result<(), String> {
    let p = power_conf_path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        &p,
        format!(
            "# Written by Settings > Power: the power mode the battery watcher sets when the laptop is plugged in or unplugged\n# (performance, balanced, power-saver, or keep to leave it as it is).\nplugged_in = {plugged_in}\non_battery = {on_battery}\n"
        ),
    )
    .map_err(|e| e.to_string())
}

/// A mode chosen for a power source (`plugged`: with the charger in; else on battery) is set at once when the computer under
/// `root` ("/" outside tests) runs on that source now: that mode. None when it does not or that cannot be told, and for "keep".
pub fn mode_now(root: &std::path::Path, plugged: bool, mode: &str) -> Option<String> {
    (mode != "keep" && yggdrasil_conf::power_supply::plugged_in(root) == Some(plugged)).then(|| mode.to_string())
}

/// What a laptop's firmware is doing with its fans.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaptopCooling {
    /// Each fan's speed in RPM, in hwmon's order.
    pub fans: Vec<i64>,
    /// The processor's temperature in °C (coretemp's package sensor, or k10temp's Tctl).
    pub cpu_temp: Option<i64>,
    /// The firmware's thermal profile (/sys/firmware/acpi/platform_profile: low-power, balanced, performance), which
    /// power-profiles-daemon switches with the power mode.
    pub thermal: Option<String>,
}

/// The processor's sensors: the only temperatures read (an NVMe's or a disk's wakes it, and the page reads every few seconds).
const CPU_HWMON: [&str; 2] = ["coretemp", "k10temp"];
/// A graphics card's drivers: their fans are the card's, not the laptop's, and reading them can wake a sleeping card.
const GPU_HWMON: [&str; 4] = ["amdgpu", "radeon", "nouveau", "xe"];

/// One hwmon folder's (name, fan speeds, the processor's temperature in °C).
pub fn read_hwmon(dir: &std::path::Path) -> (String, Vec<i64>, Option<i64>) {
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_string());
    let name = read("name").unwrap_or_default();
    if GPU_HWMON.contains(&name.as_str()) {
        return (name, vec![], None);
    }
    let fans = (1..=8).filter_map(|i| read(&format!("fan{i}_input")).and_then(|v| v.parse().ok())).collect();
    let temp = if CPU_HWMON.contains(&name.as_str()) {
        read("temp1_input").and_then(|v| v.parse::<i64>().ok()).map(|m| (m as f64 / 1000.0).round() as i64)
    } else {
        None
    };
    (name, fans, temp)
}

/// The fans to show: the laptop vendor's driver (thinkpad, dell_smm, asus...) rather than ACPI's generic copy of the same fan.
pub fn laptop_cooling_from(hwmons: &[(String, Vec<i64>, Option<i64>)], thermal: Option<String>) -> Option<LaptopCooling> {
    let vendor = hwmons.iter().find(|(n, f, _)| !f.is_empty() && n != "acpi_fan");
    let fans = vendor.or_else(|| hwmons.iter().find(|(_, f, _)| !f.is_empty())).map(|(_, f, _)| f.clone()).unwrap_or_default();
    let cpu_temp = hwmons.iter().find(|(n, _, t)| CPU_HWMON.contains(&n.as_str()) && t.is_some()).and_then(|(_, _, t)| *t);
    (!fans.is_empty() || cpu_temp.is_some()).then_some(LaptopCooling { fans, cpu_temp, thermal })
}

fn laptop_cooling() -> Option<LaptopCooling> {
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir("/sys/class/hwmon").ok()?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    let hwmons: Vec<_> = dirs.iter().map(|d| read_hwmon(d)).collect();
    let thermal = std::fs::read_to_string("/sys/firmware/acpi/platform_profile").ok().map(|s| s.trim().to_string());
    laptop_cooling_from(&hwmons, thermal)
}

/// `/usr/lib/yggdrasil/battery json`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub percent: i64,
    /// "2 h 10 min left", "Charging: full in 45 min"
    pub status: String,
    pub health: Option<i64>,
    pub cycles: Option<i64>,
    /// The charge limit in percent, when the battery has one.
    pub limit: Option<i64>,
}

pub fn parse_battery(json: &str) -> Option<Battery> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v["present"].as_bool().filter(|p| *p)?;
    Some(Battery {
        percent: v["percent"].as_i64().unwrap_or(0),
        status: v["status"].as_str().unwrap_or_default().to_string(),
        health: v["health"].as_i64(),
        cycles: v["cycles"].as_i64(),
        limit: v["limit"].as_i64(),
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuLimits {
    pub name: String,
    pub default: i64,
    pub min: i64,
    pub max: i64,
    /// While the unlock is tried and measured, no mode may go above this (the card's default, or lower after a hot start).
    pub hold: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PowerLimits {
    pub gpu: Option<GpuLimits>,
    /// Per mode: (processor percent, graphics watts), each None when not limited.
    pub modes: std::collections::BTreeMap<String, (Option<i64>, Option<i64>)>,
}

/// Parse `powerlimit get` (/usr/lib/yggdrasil/powerlimit).
pub fn parse_power_limits(json: &str) -> Option<PowerLimits> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let gpu = v["gpu"].as_object().map(|g| GpuLimits {
        name: g.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        default: g.get("default").and_then(|x| x.as_i64()).unwrap_or(0),
        min: g.get("min").and_then(|x| x.as_i64()).unwrap_or(0),
        max: g.get("max").and_then(|x| x.as_i64()).unwrap_or(0),
        hold: g.get("hold").and_then(|x| x.as_i64()),
    });
    let modes = v["limits"]
        .as_object()
        .map(|m| m.iter().map(|(k, l)| (k.clone(), (l["cpu"].as_i64(), l["gpu"].as_i64()))).collect())
        .unwrap_or_default();
    Some(PowerLimits { gpu, modes })
}

/// What `gpuunlock status --json` says (/usr/lib/yggdrasil/gpuunlock; its states: Labyrinth OS docs/GPU_UNLOCK.md, "How to use it").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuUnlock {
    /// unsupported, supported, armed, unlocked, failed, throttled, secure-boot, systemd-boot or no-nvidia
    pub state: String,
    pub reason: String,
    /// Why arming cannot start yet on a supported card (its boot program is not built, the boot menu cannot do one try here);
    /// on a computer that starts through systemd-boot, with a state recorded before (a result, an earlier version's arming), why
    /// arming is refused there.
    pub blocker: Option<String>,
    pub since: Option<String>,
    pub ratio: Option<f64>,
    pub hold: bool,
}

impl GpuUnlock {
    /// Whether there is an unlock row at all: never for a card that is not in the support table (the reason stays in the
    /// helper's answer and its log).
    pub fn offered(&self) -> bool {
        !matches!(self.state.as_str(), "unsupported" | "no-nvidia" | "")
    }

    /// The "Tensor-rate unlock" row's text under its title, and its button (the label, and the helper's command it runs or
    /// "confirm" for the arming dialog).
    pub fn row(&self) -> (String, Option<(&'static str, &'static str)>) {
        let since = self.since.as_deref().and_then(|t| t.get(11..16)).unwrap_or("startup");
        match self.state.as_str() {
            "supported" => match &self.blocker {
                None => ("This card matches ones that were tested, but the unlock hasn't been run on your computer. Experimental.".into(), Some(("Add to the boot menu…", "confirm"))),
                Some(b) => (format!("This card matches a tested one. Not available yet: {b}."), None),
            },
            "secure-boot" => ("Secure Boot has to be off because the unlock module isn't signed.".into(), None),
            "systemd-boot" => ("This card matches a tested one, but the unlock's one-try start isn't available yet on computers that start with systemd-boot. It's made for GRUB's boot menu.".into(), None),
            "armed" => match &self.blocker {
                None => ("The next time you restart, choose \"Labyrinth Linux, graphics card unlock (one try)\" in the boot menu. Any other choice starts normally. If the screen stays black for more than a minute, hold the power button and turn your computer on again. It starts normally, and the unlock turns itself off.".into(), Some(("Cancel", "disarm"))),
                // on systemd-boot: the helper's reason (an arming an earlier version of the helper made there, or this start
                // as the attempt), as there is no boot menu entry to pick
                Some(_) => (format!("{}.", self.reason.trim_end_matches('.')), Some(("Cancel", "disarm"))),
            },
            "unlocked" => (format!("Unlocked since {since}. {}. A restart or sleep locks it again.", self.reason), None),
            "throttled" => (format!("{}. A restart or sleep locks it again.", self.reason), None),
            _ => match &self.blocker {
                None => (self.reason.clone(), Some(("Allow another try…", "reenable"))),
                // a failed attempt on systemd-boot: no other try can be armed there
                Some(_) => (
                    format!(
                        "{}. Another try isn't available yet on computers that start with systemd-boot. The one-try start is made for GRUB's boot menu.",
                        self.reason.trim_end_matches('.')
                    ),
                    None,
                ),
            },
        }
    }
}

pub fn parse_gpu_unlock(json: &str) -> Option<GpuUnlock> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let s = |k: &str| v[k].as_str().map(String::from);
    Some(GpuUnlock {
        state: s("state")?,
        reason: s("reason").unwrap_or_default(),
        blocker: s("arm_blocker"),
        since: s("since"),
        ratio: v["ratio"].as_f64(),
        hold: v["power_hold"].as_bool().unwrap_or(false),
    })
}

/// The helper's answer. A debug build reads it from $YGGDRASIL_GPUUNLOCK_FIXTURE instead, for tests and screenshots; release
/// builds ignore that, and arming checks everything again as root.
pub fn gpu_unlock() -> Option<GpuUnlock> {
    if cfg!(debug_assertions) {
        if let Ok(path) = std::env::var("YGGDRASIL_GPUUNLOCK_FIXTURE") {
            return std::fs::read_to_string(path).ok().and_then(|s| parse_gpu_unlock(&s));
        }
    }
    run("/usr/lib/yggdrasil/gpuunlock", &["status", "--json"]).and_then(|s| parse_gpu_unlock(&s))
}

/// The newest backup of Sarina on Proton Drive (its folder's name, a date), shown before arming the unlock as a reminder.
pub fn sarina_backup() -> Option<String> {
    let dir = std::path::Path::new(&std::env::var("HOME").ok()?).join("ProtonDrive/Documents/Github/Sarina/backups");
    std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).max()
}

/// `powerprofilesctl list`: profile names ("* performance:" marks the active one).
pub fn profiles(text: &str) -> (Vec<String>, String) {
    let mut names = vec![];
    let mut active = String::new();
    for l in text.lines() {
        let t = l.trim();
        if t.ends_with(':') && !t.contains(' ') || t.starts_with("* ") && t.ends_with(':') {
            let name = t.trim_start_matches("* ").trim_end_matches(':').to_string();
            if t.starts_with("* ") {
                active = name.clone();
            }
            names.push(name);
        }
    }
    (names, active)
}

const PPD: [&str; 3] =
    ["org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles", "org.freedesktop.UPower.PowerProfiles"];

/// The power modes and the active one, read from power-profiles-daemon over D-Bus. (`powerprofilesctl` is a Python program whose
/// interpreter aborts at exit now and then, which left core dumps; it is only the fallback.)
fn profiles_dbus() -> Option<(Vec<String>, String)> {
    let list = run("busctl", &["--json=short", "get-property", PPD[0], PPD[1], PPD[2], "Profiles"])?;
    let v: serde_json::Value = serde_json::from_str(&list).ok()?;
    let names: Vec<String> = v["data"].as_array()?.iter().filter_map(|p| p["Profile"]["data"].as_str().map(String::from)).collect();
    let active = run("busctl", &["--json=short", "get-property", PPD[0], PPD[1], PPD[2], "ActiveProfile"])
        .and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok())
        .and_then(|a| a["data"].as_str().map(String::from))
        .unwrap_or_default();
    if names.is_empty() {
        None
    } else {
        Some((names, active))
    }
}

/// Switches the power mode over D-Bus (the same permission check as powerprofilesctl).
pub fn set_profile(name: &str) -> Result<(), String> {
    act("busctl", &["set-property", PPD[0], PPD[1], PPD[2], "ActiveProfile", "s", name])
        .or_else(|_| act("powerprofilesctl", &["set", name]))
}

pub fn power() -> Power {
    let (profiles, active) = profiles_dbus().unwrap_or_else(|| profiles(&run("powerprofilesctl", &["list"]).unwrap_or_default()));
    let limits = if yggdrasil_conf::PanelConf::load().developer {
        run("/usr/lib/yggdrasil/powerlimit", &["get"]).and_then(|s| parse_power_limits(&s))
    } else {
        None
    };
    let unlock = if limits.as_ref().is_some_and(|l| l.gpu.is_some()) { gpu_unlock() } else { None };
    let battery = run("/usr/lib/yggdrasil/battery", &["json"]).and_then(|s| parse_battery(&s));
    let laptop_cooling = if battery.is_some() { laptop_cooling() } else { None };
    let (plugged_in, on_battery) = parse_power_conf(&std::fs::read_to_string(power_conf_path()).unwrap_or_default());
    Power { profile: active, profiles, limits, unlock, idle: read_idle(), battery, laptop_cooling, plugged_in, on_battery }
}

/// What to do as the user stays away, in minutes (0 = never), and whether this computer can sleep and hibernate.
#[derive(Clone, Debug, PartialEq)]
pub struct Idle {
    /// The screensaver, until you are back (minutes; 0 = never).
    pub screensaver: i64,
    /// Which scene it shows (saver.rs); None: the falling characters.
    pub scene: Option<yggdrasil_scenes::Kind>,
    pub dim: i64,
    /// How bright the screen is while dimmed, in percent.
    pub dim_level: i64,
    /// Keyboard and mouse lights go off while the screen is dimmed, off or showing the screensaver.
    pub lights_off: bool,
    /// The screen covered in black, the pointer hidden (minutes; 0 = never). Unlike turning the screen off, the monitor stays
    /// connected, so nothing has to come back from an unplug.
    pub blank: i64,
    pub screen_off: i64,
    pub lock: i64,
    pub sleep: i64,
    pub hibernate: i64,
    pub can_sleep: bool,
    pub can_hibernate: bool,
    /// Why sleeping is not possible, when something switched it off (a systemd setting).
    pub sleep_note: String,
    /// A laptop's lid (yggdrasil-idle's lid.rs): lock when it closes; sleep after `lid_sleep` seconds closed (0 = never, stays
    /// awake); hibernate `lid_hibernate` seconds after closing (0 = never).
    pub lid_lock: bool,
    pub lid_sleep: i64,
    pub lid_hibernate: i64,
}

impl Default for Idle {
    fn default() -> Self {
        Idle {
            screensaver: 0,
            scene: None,
            dim: 5,
            dim_level: 30,
            lights_off: true,
            blank: 0,
            screen_off: 0,
            lock: 0,
            sleep: 0,
            hibernate: 0,
            can_sleep: true,
            can_hibernate: true,
            sleep_note: String::new(),
            lid_lock: true,
            lid_sleep: 300,
            lid_hibernate: 1800,
        }
    }
}

pub fn idle_conf_path() -> std::path::PathBuf {
    yggdrasil_conf::dirs::config().join("idle.conf")
}

/// The timers from idle.conf (seconds there, minutes here). Without the file the defaults apply: dim after 5 minutes, nothing else.
pub fn parse_idle(text: &str) -> Idle {
    let mut i = Idle { scene: yggdrasil_scenes::Kind::chosen(text), ..Idle::default() };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim() == "lights_off" {
            i.lights_off = !matches!(v.trim(), "0" | "no" | "false");
            continue;
        }
        if k.trim() == "lid_lock" {
            i.lid_lock = !matches!(v.trim(), "0" | "no" | "false" | "off");
            continue;
        }
        let Ok(n) = v.trim().parse::<i64>() else { continue };
        match k.trim() {
            "screensaver" => i.screensaver = n / 60,
            "dim" => i.dim = n / 60,
            "dim_level" => i.dim_level = n.clamp(10, 90),
            "blank" => i.blank = n / 60,
            "display_off" => i.screen_off = n / 60,
            "lock" => i.lock = n / 60,
            "suspend" => i.sleep = n / 60,
            "hibernate" => i.hibernate = n / 60,
            "lid_sleep" => i.lid_sleep = n.max(0),
            "lid_hibernate" => i.lid_hibernate = n.max(0),
            _ => {}
        }
    }
    i
}

const IDLE_HEAD: &str =
    "# Written by Settings > Power (lights_off: Peripherals > Keyboard; the lid's: a laptop). yggdrasil-idle acts on these \
                         (seconds of inactivity, 0 = never; the lid's count from when it closes).";

fn idle_settings(i: &Idle) -> Vec<Setting> {
    vec![
        ("mode", "act".into()),
        ("screensaver", (i.screensaver * 60).to_string()),
        ("scene", i.scene.map_or("characters", |k| k.id()).into()),
        ("dim", (i.dim * 60).to_string()),
        ("dim_level", i.dim_level.to_string()),
        ("lights_off", (i.lights_off as u8).to_string()),
        ("blank", (i.blank * 60).to_string()),
        ("display_off", (i.screen_off * 60).to_string()),
        ("lock", (i.lock * 60).to_string()),
        ("suspend", (i.sleep * 60).to_string()),
        ("hibernate", (i.hibernate * 60).to_string()),
        ("lid_lock", (i.lid_lock as u8).to_string()),
        ("lid_sleep", i.lid_sleep.to_string()),
        ("lid_hibernate", i.lid_hibernate.to_string()),
    ]
}

/// idle.conf with what was changed since `was`. A timer without a line gets one: Settings showed its own default for it, and
/// yggdrasil-idle's is "never".
pub fn idle_written(i: &Idle, was: &Idle, old: &[u8]) -> Vec<u8> {
    let was = idle_settings(was);
    let there = String::from_utf8_lossy(old);
    let has = |key: &str| there.lines().any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key));
    let write: Vec<Setting> = idle_settings(i).into_iter().filter(|s| s.0 == "mode" || !was.contains(s) || !has(s.0)).collect();
    conffile::set(old, IDLE_HEAD, &write, |k| k)
}

fn can(what: &str) -> bool {
    run("busctl", &["call", "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", what])
        .map(|s| s.contains("\"yes\"") || s.contains("\"challenge\""))
        .unwrap_or(false)
}

pub fn read_idle() -> Idle {
    let mut i = parse_idle(&conffile::text(&idle_conf_path()));
    i.can_sleep = can("CanSuspend");
    i.can_hibernate = can("CanHibernate");
    if !i.can_sleep || !i.can_hibernate {
        // a drop-in such as /etc/systemd/sleep.conf.d/10-never-sleep.conf that says AllowSuspend=no
        if let Ok(rd) = std::fs::read_dir("/etc/systemd/sleep.conf.d") {
            for e in rd.flatten() {
                let t = std::fs::read_to_string(e.path()).unwrap_or_default();
                if t.lines().any(|l| l.trim().starts_with("AllowSuspend=no") || l.trim().starts_with("AllowHibernation=no")) {
                    i.sleep_note = format!("Turned off by {}", e.path().display());
                }
            }
        }
    }
    i
}

/// "Keyboard and mouse lights off while dimmed" (Settings > Peripherals > Keyboard): idle.conf's `lights_off`.
pub fn lights_off() -> bool {
    parse_idle(&conffile::text(&idle_conf_path())).lights_off
}

/// Sets `lights_off` alone; the timers in idle.conf stay as they are.
pub fn set_lights_off(on: bool) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    let was = parse_idle(&conffile::text(&idle_conf_path()));
    write_idle(&Idle { lights_off: on, ..was.clone() }, &was)
}

/// The system's HibernateDelaySec for suspend-then-hibernate, in seconds: Yggdrasil's drop-in in /etc (written by the battery
/// helper), else the one the idle package ships (25 minutes).
pub fn hibernate_delay() -> i64 {
    ["/etc/systemd/sleep.conf.d/50-yggdrasil-lid.conf", "/usr/lib/systemd/sleep.conf.d/50-yggdrasil-lid.conf"]
        .iter()
        .find_map(|f| std::fs::read_to_string(f).ok().and_then(|t| parse_delay(&t)))
        .unwrap_or(1500)
}

/// `HibernateDelaySec=1500s` / `25min` / `1h` -> seconds.
pub fn parse_delay(text: &str) -> Option<i64> {
    let v = text.lines().find_map(|l| l.trim().strip_prefix("HibernateDelaySec="))?.trim();
    let num: String = v.chars().take_while(char::is_ascii_digit).collect();
    let unit: String = v.chars().skip_while(char::is_ascii_digit).collect();
    let n: i64 = num.parse().ok()?;
    Some(match unit.trim() {
        "" | "s" | "sec" => n,
        "min" | "m" => n * 60,
        "h" | "hr" => n * 3600,
        _ => return None,
    })
}

/// The delay suspend-then-hibernate needs for these lid settings (hibernate counted from closing, sleep after lid_sleep), or
/// None when the lid does not use it.
pub fn lid_delay(i: &Idle) -> Option<i64> {
    (i.lid_sleep > 0 && i.lid_hibernate > i.lid_sleep).then_some(i.lid_hibernate - i.lid_sleep)
}

/// Saves the timers (yggdrasil-idle reads them): what changed since `was`, as Settings read them, into the file as it is now.
pub fn write_idle(i: &Idle, was: &Idle) -> Result<(), String> {
    conffile::change(&idle_conf_path(), |old| idle_written(i, was, old)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod ini_tests {
    use super::*;

    #[test]
    fn power_conf_defaults_and_reads() {
        assert_eq!(parse_power_conf(""), ("performance".into(), "balanced".into()));
        assert_eq!(parse_power_conf("plugged_in = keep\non_battery = power-saver\n"), ("keep".into(), "power-saver".into()));
    }

    /// YGG-506: a laptop charged by USB-C, whose mains supply is listed but unused, is plugged in.
    #[test]
    fn a_mode_is_set_at_once_only_for_the_power_source_in_use() {
        let root = std::env::temp_dir().join(format!("ygg-settings-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |supply: &str, files: &[(&str, &str)]| {
            let dir = root.join("sys/class/power_supply").join(supply);
            std::fs::create_dir_all(&dir).unwrap();
            for (name, value) in files {
                std::fs::write(dir.join(name), format!("{value}\n")).unwrap();
            }
        };
        let now = |plugged: bool| mode_now(&root, plugged, "balanced").is_some();
        assert_eq!((now(true), now(false)), (false, false), "a desktop");
        put("BAT0", &[("type", "Battery"), ("status", "Full")]);
        assert_eq!((now(true), now(false)), (false, false), "no charger listed: it cannot be told");
        put("AC", &[("type", "Mains"), ("online", "0")]);
        put("ucsi-source-psy-1", &[("type", "USB"), ("scope", "System"), ("online", "1")]);
        assert_eq!((now(true), now(false)), (true, false), "charged by USB-C");
        assert_eq!(mode_now(&root, true, "keep"), None);
        put("ucsi-source-psy-1", &[("online", "0")]);
        assert_eq!((now(true), now(false)), (false, true), "pulled out");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_lids_settings_go_round_and_set_the_delay() {
        let i = parse_idle("lid_lock = 0\nlid_sleep = 60\nlid_hibernate = 0\n");
        assert_eq!((i.lid_lock, i.lid_sleep, i.lid_hibernate), (false, 60, 0));
        let d = Idle::default();
        assert_eq!((d.lid_lock, d.lid_sleep, d.lid_hibernate), (true, 300, 1800));
        let back = parse_idle(&String::from_utf8(idle_written(&d, &d, b"")).unwrap());
        assert_eq!((back.lid_lock, back.lid_sleep, back.lid_hibernate), (true, 300, 1800));
        assert_eq!(lid_delay(&d), Some(1500));
        assert_eq!(lid_delay(&Idle { lid_hibernate: 0, ..Idle::default() }), None);
        assert_eq!(lid_delay(&Idle { lid_sleep: 0, ..Idle::default() }), None);
        assert_eq!(parse_delay("[Sleep]\nHibernateDelaySec=25min\n"), Some(1500));
        assert_eq!(parse_delay("HibernateDelaySec=1500s"), Some(1500));
        assert_eq!(parse_delay("HibernateDelaySec=2h"), Some(7200));
    }

    #[test]
    fn reads_and_sets_one_value() {
        let t = "[General]\nAccentColor=1,2,3\n\n[Icons]\nTheme=Papirus\n";
        assert_eq!(ini_get(t, "Icons", "Theme").as_deref(), Some("Papirus"));
        assert_eq!(ini_get(t, "General", "Theme"), None);
        let s = ini_set(t, "Icons", "Theme", "Liki");
        assert_eq!(ini_get(&s, "Icons", "Theme").as_deref(), Some("Liki"));
        assert_eq!(ini_get(&s, "General", "AccentColor").as_deref(), Some("1,2,3"), "the rest stays");
        let s = ini_set("[General]\nA=1\n", "Icons", "Theme", "Liki");
        assert_eq!(s, "[General]\nA=1\n\n[Icons]\nTheme=Liki\n");
        let s = ini_set("[Icons]\n[Other]\nB=2\n", "Icons", "Theme", "X");
        assert_eq!(ini_get(&s, "Icons", "Theme").as_deref(), Some("X"));
        assert_eq!(ini_get(&s, "Other", "B").as_deref(), Some("2"));
        assert_eq!(ini_set("", "Settings", "gtk-icon-theme-name", "Liki"), "[Settings]\ngtk-icon-theme-name=Liki\n");
    }
}

#[cfg(test)]
mod idle_tests {
    use super::*;

    #[test]
    fn round_trip() {
        let i = Idle {
            screensaver: 3,
            scene: Some(yggdrasil_scenes::Kind::Moon),
            dim: 7,
            dim_level: 40,
            lights_off: false,
            blank: 20,
            screen_off: 15,
            lock: 10,
            sleep: 0,
            hibernate: 120,
            can_sleep: true,
            can_hibernate: true,
            sleep_note: String::new(),
            lid_lock: false,
            lid_sleep: 60,
            lid_hibernate: 3600,
        };
        let new = |i: &Idle| parse_idle(&String::from_utf8(idle_written(i, &Idle::default(), b"")).unwrap());
        assert_eq!(new(&i), i);
        let falling = Idle { scene: None, ..i };
        assert_eq!(new(&falling), falling);
    }

    /// A change writes its own line: remarks, a time that is no whole minute and what this version does not know stay.
    #[test]
    fn a_change_leaves_all_other_lines() {
        let old: String = idle_settings(&Idle::default()).iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        let old = format!("# mine\n{}glow = 3\n", old.replace("dim = 300", "dim = 330"));
        let was = parse_idle(&old);
        let change = |i: Idle| String::from_utf8(idle_written(&i, &was, old.as_bytes())).unwrap();
        assert_eq!(change(was.clone()), old);
        assert_eq!(change(Idle { lock: 10, ..was.clone() }), old.replace("lock = 0\nsuspend", "lock = 600\nsuspend"));
        // a file by hand: a timer that has no line gets the one Settings showed
        let by_hand =
            String::from_utf8(idle_written(&Idle { lock: 10, ..parse_idle("lock = 60\n") }, &parse_idle("lock = 60\n"), b"lock = 60\n"));
        let by_hand = by_hand.unwrap();
        assert!(by_hand.starts_with("lock = 600\nmode = act\n") && by_hand.contains("\ndim = 300\n"), "{by_hand}");
    }

    #[test]
    fn defaults_without_a_file() {
        let i = parse_idle("");
        assert_eq!((i.dim, i.dim_level, i.lock, i.sleep, i.lights_off), (5, 30, 0, 0, true));
    }
}

// ---------------------------------------------------------------- Firewall, date & time

pub fn firewall_on() -> bool {
    run("systemctl", &["is-active", "ufw"]).map(|s| s.trim() == "active").unwrap_or(false)
}

#[derive(Clone, Debug, Default)]
pub struct Time {
    pub timezone: String,
    pub ntp: bool,
    /// "Set time zone automatically": the user timer yggdrasil-autozone.timer is enabled.
    pub autozone: bool,
    /// What the weather goes by; None: the weather is not installed.
    pub weather: Option<crate::weather_ui::Weather>,
    /// The time zones to choose from (read once: zone.tab and the tz database do not change while Settings is open).
    pub catalog: std::sync::Arc<yggdrasil_tzpicker::Catalog>,
}

/// `timedatectl show`: Key=Value lines.
pub fn time_show(text: &str) -> (String, bool) {
    let kv: BTreeMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).collect();
    (kv.get("Timezone").unwrap_or(&"").to_string(), kv.get("NTP").map(|v| *v == "yes").unwrap_or(false))
}

pub fn time() -> Time {
    let (timezone, ntp) = time_show(&run("timedatectl", &["show"]).unwrap_or_default());
    static CATALOG: std::sync::OnceLock<std::sync::Arc<yggdrasil_tzpicker::Catalog>> = std::sync::OnceLock::new();
    let catalog = CATALOG.get_or_init(|| std::sync::Arc::new(yggdrasil_tzpicker::Catalog::system(&timezone))).clone();
    let autozone = run("systemctl", &["--user", "is-enabled", "yggdrasil-autozone.timer"]).is_some_and(|s| s.trim() == "enabled");
    Time { timezone, ntp, autozone, weather: crate::weather_ui::load(), catalog }
}

// ---------------------------------------------------------------- Apps (the operating system's optional software)

#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    pub id: String,
    pub name: String,
    pub description: String,
    pub installed: bool,
}

/// The operating system's optional software (the components file its packages integration names), marked installed when all its
/// repo packages are (pacman -Q).
pub fn components(json: &str, installed: &dyn Fn(&str) -> bool) -> Vec<Component> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);
    v["components"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    let pkgs: Vec<&str> =
                        c["packages"].as_array().map(|p| p.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
                    let pkgbuild = c["pkgbuild"].as_str();
                    let ok = if !pkgs.is_empty() { pkgs.iter().all(|p| installed(p)) } else { pkgbuild.map(installed).unwrap_or(false) };
                    Component {
                        id: c["id"].as_str().unwrap_or("").to_string(),
                        name: c["name"].as_str().unwrap_or("").to_string(),
                        description: c["description"].as_str().unwrap_or("").to_string(),
                        installed: ok,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn apps() -> Vec<Component> {
    let packages = yggdrasil_conf::integrations::first("packages");
    if packages.as_ref().and_then(|i| i.command("component")).is_none() {
        return vec![];
    }
    let json = packages.and_then(|i| i.path("components")).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    components(&json, &|p| run("pacman", &["-Q", p]).is_some())
}

#[cfg(test)]
mod tests {
    /// Whoever chose one of these has its numbers in appearance.conf: changed, it is no longer shown as chosen.
    #[test]
    fn the_accents_that_people_have_chosen_stay_as_they_are() {
        for (name, rgb) in [
            ("Purple", [124, 84, 214]),
            ("Blue", [61, 132, 245]),
            ("Teal", [38, 162, 158]),
            ("Green", [52, 168, 83]),
            ("Yellow", [230, 176, 30]),
            ("Orange", [240, 120, 40]),
            ("Red", [224, 60, 70]),
            ("Rosewood", [101, 0, 11]),
            ("Pink", [220, 90, 160]),
            ("White", [255, 255, 255]),
        ] {
            assert!(ACCENTS.contains(&(name, rgb)), "{name}");
        }
    }

    /// YGG-603: the four from old Japan read as a colour on the pages of both styles; every accent has a name of its own.
    #[test]
    fn the_new_accents_stand_out_in_both_styles() {
        use yggdrasil_conf::contrast::{ratio, LINES};
        let named = |name: &str| ACCENTS.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("{name}")).1;
        for name in ["Edo purple", "Evergreen", "Vermilion", "Madder red"] {
            for dark in [true, false] {
                let bg = yggdrasil_ui::theme::palette_with(dark, None, false).bg;
                let r = ratio(named(name), [bg.r(), bg.g(), bg.b()]);
                assert!(r >= LINES, "{name}, dark {dark}: {r:.2}:1");
            }
        }
        for (i, (name, rgb)) in ACCENTS.iter().enumerate() {
            assert!(ACCENTS[..i].iter().all(|(n, c)| n != name && c != rgb), "{name} is there twice");
        }
    }

    #[test]
    fn a_gtk_program_is_known_by_the_library_it_has_loaded() {
        let line = |file: &str| format!("7f0000000000-7f0000001000 r-xp 00000000 00:1b 42    {file}\n").into_bytes();
        assert!(has_gtk(&line("/usr/lib/libgtk-3.so.0.2411.32")) && has_gtk(&line("/usr/lib/libgtk-4.so.1.2400.2")));
        assert!(!has_gtk(&line("/usr/lib/libQt6Gui.so.6.9.1")) && !has_gtk(&line("/usr/lib/libgtk-layer-shell.so.0")) && !has_gtk(b""));
    }

    #[test]
    fn a_serial_only_device_is_paired_without_connecting() {
        // bluetoothctl says it on its standard output
        assert_eq!(
            bt_outcome(
                "connect",
                false,
                "Attempting to connect to AA:BB\nFailed to connect: org.bluez.Error.NotAvailable br-connection-profile-unavailable\n"
            ),
            Ok(())
        );
        assert_eq!(
            bt_outcome("connect", false, "Failed to connect: org.bluez.Error.Failed Page Timeout\n"),
            Err("Failed to connect: org.bluez.Error.Failed Page Timeout".into())
        );
        assert_eq!(bt_outcome("disconnect", true, "Successful disconnected\n"), Ok(()));
        // what busctl says for an OBDLink MX+ (a serial port only), seen 2026-11-13
        assert!(super::connects_only_through_an_app("Call failed: No more profiles to connect to"));
        assert!(super::connects_only_through_an_app("Call failed: br-connection-profile-unavailable"));
        assert!(super::connects_only_through_an_app("org.bluez.Error.NotAvailable: Operation currently not available"));
        assert!(!super::connects_only_through_an_app("Call failed: Page Timeout"));
    }

    use super::*;

    #[test]
    fn the_compositors_screens_and_their_settings_file() {
        let o = outputs_from(
            &screens_of(
                "DP-3\t3440,0\t2560x2880\t1.25\t0,0,0,0\t-\t59.95\t2560x2880@59.95Hz,1920x1080@60.00Hz\ton\n\
                 DP-1\t0,0\t3440x1440\t1\t0,28,0,70\tfocused\t180.00\t3440x1440@180.00Hz,3440x1440@60.00Hz\ton\n",
            ),
            None,
        );
        let dp1 = o.iter().find(|x| x.name == "DP-1").unwrap();
        assert!(dp1.primary, "the screen at the top left is the main one");
        assert_eq!(dp1.current, "3440x1440@180.00");
        assert_eq!(dp1.current_mode().unwrap().refresh, 180.0);
        assert_eq!(dp1.rates(3440, 1440).len(), 2);
        // a screen that says no rate and no modes (the plain `screens` answer): 60 Hz, its one mode
        let own =
            outputs_from(&[yggdrasil_wm::own::parse_screen(0, "HEADLESS-1\t0,0\t1600x900\t1\t0,32,0,64\tfocused", Some(1)).unwrap()], None);
        assert_eq!((own[0].current.as_str(), own[0].modes.len(), own[0].primary), ("1600x900@60.00", 1, true));
        let lua = monitors_lua(&o);
        assert!(lua.contains(r#"hl.monitor({ output = "DP-3", mode = "2560x2880@59.95", position = "3440x0", scale = 1.25 })"#), "{lua}");
    }

    #[test]
    fn the_main_display_is_the_chosen_monitor_when_it_is_on() {
        use yggdrasil_conf::display::MainDisplay;
        // made-up monitors: a wide one at the left, a tall one at its right
        let j = |tall_port: &str, tall_on: bool| {
            screens_of(&format!(
                "DP-1\t0,0\t3440x1440\t1\t0,0,0,0\tfocused\t60.00\t3440x1440@60.00Hz\ton\tExample Display\tUW34\n\
                 {tall_port}\t3440,0\t2560x2880\t1\t0,0,0,0\t-\t60.00\t2560x2880@60.00Hz\t{}\tSample Screens\tTall27\n",
                if tall_on { "on" } else { "off" }
            ))
        };
        let main = |o: &[Output]| o.iter().find(|x| x.primary).map(|x| x.name.clone());
        let screens = j("DP-3", true);
        let o = outputs_from(&screens, None);
        assert_eq!(main(&o).as_deref(), Some("DP-1"), "no choice: the top left");
        let tall = o.iter().find(|x| x.name == "DP-3").unwrap();
        assert_eq!((tall.make.as_str(), tall.model.as_str()), ("Sample Screens", "Tall27"));
        let c = MainDisplay::of(&tall.seen());
        assert_eq!(main(&outputs_from(&screens, Some(&c))).as_deref(), Some("DP-3"), "the choice is kept");
        let moved = j("HDMI-A-1", true);
        assert_eq!(main(&outputs_from(&moved, Some(&c))).as_deref(), Some("HDMI-A-1"), "and moves with the monitor");
        let off = j("DP-3", false);
        assert_eq!(main(&outputs_from(&off, Some(&c))).as_deref(), Some("DP-1"), "switched off: the top left again");
    }

    #[test]
    fn a_scale_moved_to_cover_the_screen_is_shown_and_saved_as_chosen() {
        // 175% at 1280x720, as the compositor lists it (212/120)
        let line = "eDP-1\t0,0\t1280x720\t1.7666666666666666\t0,0,0,0\tfocused\t60.00\t1280x720@60.00Hz,1920x1080@60.00Hz\ton\tA\tB";
        let mut o = outputs_from(&screens_of(line), None);
        assert_eq!((o[0].scale, o[0].logical()), (1.75, (725, 408)));
        assert!(monitors_lua(&o).contains("scale = 1.75 "), "{}", monitors_lua(&o));
        // another mode at the same choice
        o[0].current = "1920x1080@60.00".into();
        assert_eq!(o[0].logical(), (1097, 617));
    }

    #[test]
    fn copies_turns_vrr_and_screens_off_in_monitors_lua() {
        use crate::displays::tests::screen;
        let wide = Output { vrr: Some(2), ..screen("DP-1", (3440, 1440), (0, 0)) };
        let tall = Output { transform: 1, ..screen("DP-3", (2560, 2880), (3440, 0)) };
        let copy = Output { mirror_of: Some("DP-1".into()), ..screen("HDMI-A-1", (1920, 1080), (0, 0)) };
        let off = Output { enabled: false, ..screen("HDMI-A-2", (1920, 1080), (0, 0)) };
        // a panel mounted turned, set to no turn here: "none" is written, so its 'panel orientation' does not turn it again
        let upright = Output { turn_kept: true, ..screen("eDP-1", (1920, 1200), (0, 1440)) };
        let lua = monitors_lua(&[wide, tall, copy, off, upright]);
        assert_eq!(
            lua.lines().skip(1).collect::<Vec<_>>(),
            [
                r#"hl.monitor({ output = "DP-1", mode = "3440x1440@60.00", position = "0x0", scale = 1, vrr = 2 })"#,
                r#"hl.monitor({ output = "DP-3", mode = "2560x2880@60.00", position = "3440x0", scale = 1, transform = 1 })"#,
                r#"hl.monitor({ output = "HDMI-A-1", mode = "1920x1080@60.00", position = "auto", scale = 1, mirror = "DP-1" })"#,
                r#"hl.monitor({ output = "HDMI-A-2", disabled = true })"#,
                r#"hl.monitor({ output = "eDP-1", mode = "1920x1200@60.00", position = "0x1440", scale = 1, transform = 0 })"#,
            ]
        );
        assert_eq!(lua_value(&lua, "eDP-1", "transform").as_deref(), Some("0"), "read back: kept at the next change");
        assert_eq!(lua_value(&lua, "DP-1", "vrr").as_deref(), Some("2"), "read back for the page");
        assert_eq!(lua_value(&lua, "DP-3", "vrr"), None);
        assert_eq!(lua_value(&lua, "HDMI-A-1", "mirror").as_deref(), Some("DP-1"));
        assert_eq!(
            lua_value("hl.monitor({ output = \"DP-1\", vrr = 1 })\nhl.monitor({ output = \"DP-1\", vrr = 0 })\n", "DP-1", "vrr").as_deref(),
            Some("0"),
            "the last line wins"
        );
    }

    /// The compositor lists a copy as off, since it is no part of the desktop: here it is on, and a copy.
    #[test]
    fn a_copy_is_on_and_a_rate_that_varies_is_known() {
        let mut all = screens_of(
            "DP-1\t0,0\t3440x1440\t1\t0,0,0,0\tfocused\t164.90\t3440x1440@164.90Hz\ton\t\t\n\
             HDMI-A-1\t0,0\t1920x1080\t1\t0,0,0,0\t-\t60.00\t1920x1080@60.00Hz\toff\t\t\n\
             DP-2\t0,0\t1920x1080\t1\t0,0,0,0\t-\t60.00\t1920x1080@60.00Hz\toff\t\t\n",
        );
        yggdrasil_wm::own::copies_and_rates(&mut all, &["HDMI-A-1\tDP-1".into()], &["DP-1".into()]);
        let outs = outputs_from(&all, None);
        let told: Vec<_> = outs.iter().map(|o| (o.name.as_str(), o.enabled, o.mirror_of.as_deref(), o.varies)).collect();
        assert_eq!(told, [("DP-1", true, None, true), ("HDMI-A-1", true, Some("DP-1"), false), ("DP-2", false, None, false)]);
    }

    #[test]
    fn the_screenshot_fixtures_have_three_displays_and_one() {
        let monitors = |fixture: &str| {
            let v: serde_json::Value = serde_json::from_str(fixture).unwrap();
            outputs_from(&screens_of(v["run"]["yggdrasil-compositor ctl screens all"].as_str().unwrap()), None)
        };
        let three = monitors(include_str!("../tests/fixtures/system.json"));
        assert_eq!(three.len(), 3);
        assert_eq!(three.iter().filter(|o| !o.enabled).count(), 1, "one of them disconnected");
        assert!(crate::displays::several(&three), "the arrangement box");
        let one = monitors(include_str!("../tests/fixtures/displays-single.json"));
        assert!(one.len() == 1 && !crate::displays::several(&one), "one display: no box, no Disconnect or Duplicate");
    }

    #[test]
    fn about_parsers() {
        assert_eq!(os_name("NAME=\"Some OS\"\nPRETTY_NAME=\"Some OS 1\"\n"), "Some OS 1");
        let labyrinth =
            "NAME=\"Labyrinth OS\"\nPRETTY_NAME=\"Labyrinth OS\"\nID=labyrinth\nVERSION=\"1.0\"\nVERSION_ID=1.0.0\nBUILD_ID=rolling\n";
        assert_eq!(os_name(labyrinth), "Labyrinth OS 1.0.0", "the whole version, as elsewhere in Settings");
        assert_eq!(os_name("NAME=\"Some OS\"\nVERSION=\"7\"\n"), "Some OS 7", "VERSION where there is no VERSION_ID");
        assert_eq!(
            os_name("NAME=\"Labyrinth OS\"\nVERSION=\"1.1.1\"\nVERSION_ID=1.1.1\n"),
            "Labyrinth OS 1.1.1",
            "NAME when there is no PRETTY_NAME"
        );
        assert_eq!(
            os_name("NAME=\"Labyrinth OS\"\nPRETTY_NAME=\"Labyrinth OS\"\nID=labyrinth\n"),
            "Labyrinth OS",
            "an os-release without a version (before 1.0)"
        );
        let fedora = "NAME=\"Fedora Linux\"\nVERSION=\"40 (Workstation Edition)\"\nVERSION_ID=40\nPRETTY_NAME=\"Fedora Linux 40 (Workstation Edition)\"\n";
        assert_eq!(os_name(fedora), "Fedora Linux 40 (Workstation Edition)", "a PRETTY_NAME that names its version is not repeated");
        assert_eq!(os_name("NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\nBUILD_ID=rolling\n"), "Arch Linux");
        assert_eq!(os_logo("NAME=x\nLOGO=../../etc/passwd\n"), "", "an icon name, never a path");
        let cpu = "processor\t: 0\nmodel name\t: Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz\nprocessor\t: 1\nmodel name\t: Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz\n";
        assert_eq!(cpu_model(cpu), "Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz × 2");
        assert!((mem_gib("MemTotal:       65775396 kB\n") - 62.73).abs() < 0.01);
        let lspci = "00:02.0 \"VGA compatible controller\" \"Intel Corporation\" \"CoffeeLake-S GT2 [UHD Graphics 630]\" -r02 \"\" \"\"\n01:00.0 \"VGA compatible controller\" \"NVIDIA Corporation\" \"TU102 [GeForce RTX 2080 Ti Rev. A]\" -ra1 \"\" \"\"\n00:1f.3 \"Audio device\" \"Intel Corporation\" \"Cannon Lake PCH cAVS\" \"\" \"\"\n";
        assert_eq!(
            gpus(lspci),
            vec!["Intel Corporation CoffeeLake-S GT2 [UHD Graphics 630]", "NVIDIA Corporation TU102 [GeForce RTX 2080 Ti Rev. A]"]
        );
        assert_eq!(disk("     1B-blocks         Avail\n1000000000000 400000000000\n"), (1_000_000_000_000, 400_000_000_000));
    }

    #[test]
    fn bluetooth_device_paths() {
        if std::path::Path::new("/sys/class/bluetooth/hci0").exists() {
            assert_eq!(bt_path("AA:BB:CC:DD:EE:0F").as_deref(), Some("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_0F"));
        }
        assert_eq!(bt_path("not a mac"), None);
        assert_eq!(bt_path("AA:BB:CC:DD:EE:0F; rm"), None);
    }

    #[test]
    fn bluetooth_parsers() {
        assert_eq!(bt_list("Device 11:22:33:44:55:66 MX Mechanical\nDevice AA:BB:CC:DD:EE:FF Razer Basilisk\n").len(), 2);
        let (c, k, b) =
            bt_info("Device 11:22..\n\tName: MX Mechanical\n\tIcon: input-keyboard\n\tConnected: yes\n\tBattery Percentage: 0x5a (90)\n");
        assert!(c);
        assert_eq!(k, "input-keyboard");
        assert_eq!(b, Some(90));
        assert!(bt_random("Device 11:22:33:44:55:66 (random)\n\tName: Earbuds\n"));
        assert!(!bt_random("Device 11:22:33:44:55:66 (public)\n\tName: (random)\n") && !bt_random(""));
        assert_eq!(bt_powered("Controller ..\n\tPowered: yes\n"), Some(true));
        assert_eq!(bt_powered(""), None);
    }

    #[test]
    fn audio_parser() {
        let j = r#"[{"name":"alsa_output.pci.analog","description":"Speakers","mute":false,"volume":{"front-left":{"value":32768,"value_percent":"50%","db":"-18 dB"}},"monitor_of_sink":null},
                    {"name":"alsa_output.pci.analog.monitor","description":"Monitor of Speakers","mute":false,"volume":{},"monitor_of_sink":"alsa_output.pci.analog"}]"#;
        let d = audio_devices(j);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].volume, 50);
        assert_eq!(d[0].description, "Speakers");
    }

    #[test]
    fn power_profiles_parser() {
        let (n, a) =
            profiles("  performance:\n    CpuDriver:\tintel_pstate\n\n* balanced:\n    CpuDriver:\tintel_pstate\n\n  power-saver:\n");
        assert_eq!(n, vec!["performance", "balanced", "power-saver"]);
        assert_eq!(a, "balanced");
    }

    #[test]
    fn only_the_processors_temperature_is_read_and_a_graphics_cards_fan_is_not_the_laptops() {
        let root = std::env::temp_dir().join(format!("ygg-hwmon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |d: &str, files: &[(&str, &str)]| {
            std::fs::create_dir_all(root.join(d)).unwrap();
            for (f, v) in files {
                std::fs::write(root.join(d).join(f), format!("{v}\n")).unwrap();
            }
            read_hwmon(&root.join(d))
        };
        // reading an NVMe's or a disk's temperature wakes it, and the page reads every few seconds
        assert_eq!(mk("hwmon0", &[("name", "nvme"), ("temp1_input", "38850")]), ("nvme".to_string(), vec![], None));
        assert_eq!(mk("hwmon1", &[("name", "drivetemp"), ("temp1_input", "31000")]).2, None);
        assert_eq!(mk("hwmon2", &[("name", "coretemp"), ("temp1_input", "57400")]).2, Some(57));
        // a dGPU's hwmon (sorted before the vendor driver's) is not the laptop's fan
        let gpu = mk("hwmon3", &[("name", "amdgpu"), ("fan1_input", "2100"), ("temp1_input", "45000")]);
        assert_eq!((gpu.1.len(), gpu.2), (0, None));
        let tp = mk("hwmon4", &[("name", "thinkpad"), ("fan1_input", "6329"), ("fan2_input", "5917")]);
        assert_eq!(tp.1, vec![6329, 5917]);
        let c = laptop_cooling_from(&[gpu, tp], None).unwrap();
        assert_eq!(c.fans, vec![6329, 5917]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_laptops_fans_come_from_its_vendor_driver() {
        let h = |n: &str, f: &[i64], t: Option<i64>| (n.to_string(), f.to_vec(), t);
        let hwmons = [
            h("acpi_fan", &[6300], None),
            h("acpitz", &[], Some(56)),
            h("thinkpad", &[6329, 5917], Some(56)),
            h("coretemp", &[], Some(57)),
        ];
        let c = laptop_cooling_from(&hwmons, Some("balanced".into())).unwrap();
        assert_eq!((c.fans, c.cpu_temp, c.thermal.as_deref()), (vec![6329, 5917], Some(57), Some("balanced")));
        assert_eq!(laptop_cooling_from(&[h("nvme", &[], None)], None), None);
    }

    #[test]
    fn battery_parser() {
        let b = parse_battery(r#"{"present":true,"percent":76,"status":"Charging: full in 59 min","health":86,"cycles":209,"limit":80}"#);
        assert_eq!(b.map(|b| (b.percent, b.health, b.limit)), Some((76, Some(86), Some(80))));
        assert_eq!(parse_battery(r#"{"present":false}"#), None);
    }

    #[test]
    fn time_parser() {
        assert_eq!(time_show("Timezone=America/Denver\nLocalRTC=no\nNTP=yes\n"), ("America/Denver".to_string(), true));
    }

    #[test]
    fn components_parser() {
        let j = r#"{"components":[{"id":"steam","name":"Steam","description":"Games","packages":["steam","gamemode"]},{"id":"sarina","name":"Sarina","description":"Agent","pkgbuild":"sarina-git"}]}"#;
        let c = components(j, &|p| p == "steam" || p == "gamemode");
        assert!(c[0].installed);
        assert!(!c[1].installed);
    }
}

// ---------------------------------------------------------------- Icon packs

fn user_icons_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share/icons"))
}

/// `Key=value` from the `[Icon Theme]` section of an index.theme.
fn theme_key(index: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in index.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            inside = l == "[Icon Theme]";
        } else if inside {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim() == key {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

/// One sample icon from a pack, by name (the pack's own files only, not what it inherits).
fn theme_icon(theme: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for ctx in ["places", "apps", "devices", "mimetypes"] {
        for size in ["scalable", "512", "256", "128", "96", "64", "48", "32"] {
            for dir in [theme.join(ctx).join(size), theme.join(size).join(ctx), theme.join(format!("{size}x{size}")).join(ctx)] {
                for ext in ["svg", "png"] {
                    let p = dir.join(format!("{name}.{ext}"));
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Up to `n` icon files from a pack, whatever it has (by size folder, then name), for a preview.
fn any_icons(theme: &std::path::Path, n: usize) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    let mut dirs: Vec<std::path::PathBuf> = vec![];
    if let Ok(rd) = std::fs::read_dir(theme) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p.clone());
                if let Ok(sub) = std::fs::read_dir(&p) {
                    dirs.extend(sub.flatten().map(|s| s.path()).filter(|s| s.is_dir()));
                }
            }
        }
    }
    dirs.sort();
    for d in dirs {
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&d)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().map(|x| x == "png" || x == "svg").unwrap_or(false)).collect())
            .unwrap_or_default();
        files.sort();
        for f in files {
            out.push(f);
            if out.len() >= n {
                return out;
            }
        }
    }
    out
}

/// Every icon pack on the system and in the user's own folder, user ones first. Cursor themes, hidden
/// themes and the empty base themes are left out.
pub fn icon_packs() -> Vec<IconPack> {
    let mut out: Vec<IconPack> = vec![];
    let roots = [(user_icons_dir(), true), (Some(std::path::PathBuf::from("/usr/share/icons")), false)];
    for (root, user) in roots {
        let Some(root) = root else { continue };
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for d in dirs {
            let id = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let Ok(index) = std::fs::read_to_string(d.join("index.theme")) else { continue };
            if theme_key(&index, "Hidden").map(|h| h.eq_ignore_ascii_case("true")).unwrap_or(false)
                || theme_key(&index, "Directories").is_none()
            {
                continue;
            }
            // KDE's, GNOME's and the toolkit's own packs are not choices: Yggdrasil's pack is Liki (they stay installed only because KDE programs need them)
            let lower = id.to_lowercase();
            if matches!(id.as_str(), "default" | "hicolor" | "locolor")
                || lower.starts_with("breeze")
                || lower.starts_with("klassy")
                || lower.starts_with("adwaita")
                || lower == "highcontrast"
            {
                continue;
            }
            let samples = [
                "folder",
                "system-file-manager",
                "file-manager",
                "minos",
                "steam",
                "spotify",
                "vivaldi",
                "firefox",
                "preferences-system",
                "web-browser",
            ];
            if let Some(have) = out.iter_mut().find(|p| p.id == id) {
                // the same pack is in the user's folder and the system's (the user's adds to it): borrow samples from the system copy
                for n in samples {
                    if have.preview.len() >= 4 {
                        break;
                    }
                    if let Some(p) = theme_icon(&d, n) {
                        if !have.preview.contains(&p) {
                            have.preview.push(p);
                        }
                    }
                }
                continue;
            }
            let name = theme_key(&index, "Name").filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
            let mut preview: Vec<std::path::PathBuf> = samples.iter().filter_map(|n| theme_icon(&d, n)).take(4).collect();
            if preview.len() < 4 {
                // a pack with none of the usual sample names (an imported Android pack): show whatever it has
                for p in any_icons(&d, 4 - preview.len()) {
                    if !preview.contains(&p) {
                        preview.push(p);
                    }
                }
            }
            out.push(IconPack { id, name, user, preview });
        }
    }
    out
}

/// One value from an INI-style settings file (`[group]`, `key=value`), such as GTK's settings.ini.
pub fn ini_get(text: &str, group: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            inside = t == format!("[{group}]");
        } else if inside {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim() == key {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

/// The same file's text with one value set (the group and the key are added when missing; everything else is kept).
pub fn ini_set(text: &str, group: &str, key: &str, value: &str) -> String {
    let mut out: Vec<String> = vec![];
    let (mut inside, mut done, mut seen_group) = (false, false, false);
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if inside && !done {
                out.push(format!("{key}={value}"));
                done = true;
            }
            inside = t == format!("[{group}]");
            seen_group |= inside;
        } else if inside && !done {
            if let Some((k, _)) = t.split_once('=') {
                if k.trim() == key {
                    out.push(format!("{key}={value}"));
                    done = true;
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    if !done {
        if !seen_group {
            if out.last().map(|l| !l.trim().is_empty()).unwrap_or(false) {
                out.push(String::new());
            }
            out.push(format!("[{group}]"));
        }
        out.push(format!("{key}={value}"));
    }
    out.join("\n") + "\n"
}

/// ~/.config (or $XDG_CONFIG_HOME).
pub fn config_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
}

/// Every pointer theme installed, Yggdrasil's own first, then the user's, then the system's. "default" (only a pointer to
/// another theme) is left out.
pub fn cursor_themes() -> Vec<CursorTheme> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let roots =
        [(user_icons_dir(), true), (home.map(|h| h.join(".icons")), true), (Some(std::path::PathBuf::from("/usr/share/icons")), false)];
    let mut out: Vec<CursorTheme> = vec![];
    for (root, user) in roots {
        let Some(root) = root else { continue };
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.join("cursors").is_dir()).collect();
        dirs.sort();
        for d in dirs {
            let id = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if id == "default" || id.starts_with('.') || out.iter().any(|c| c.id == id) {
                continue;
            }
            let name = std::fs::read_to_string(d.join("index.theme"))
                .ok()
                .and_then(|t| theme_key(&t, "Name"))
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| id.clone());
            out.push(CursorTheme { id, name, user });
        }
    }
    out.sort_by_key(|c| (c.id != DEFAULT_CURSOR, !c.user));
    out
}

pub const DEFAULT_CURSOR: &str = "Yggdrasil";

/// The pointer theme in use: `cursor` in ~/.config/yggdrasil/appearance.conf (ygg-theme writes it), Yggdrasil's own when none.
pub fn current_cursor() -> String {
    let text = std::fs::read_to_string(config_dir().join("yggdrasil/appearance.conf")).unwrap_or_default();
    cursor_in(&text).unwrap_or_else(|| DEFAULT_CURSOR.to_string())
}

fn cursor_in(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.split('#').next()?.split_once('='))
        .find(|(k, _)| k.trim() == "cursor")
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod screen_tests {
    //! Settings > Displays on Yggdrasil's own compositor: a stand-in for its control socket in a runtime folder of the test's own
    //! (the desktop's is never named), and monitors.lua written in a temporary config folder.
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_screen_is_changed_through_the_compositor() {
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("ygg-settings-screens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("run")).unwrap();
        let listener = UnixListener::bind(d.join("run/yggdrasil-compositor-wayland-test.ctl")).unwrap();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = asked.clone();
        std::thread::spawn(move || {
            for c in listener.incoming() {
                let Ok(mut c) = c else { break };
                let mut line = String::new();
                if BufReader::new(&c).read_line(&mut line).is_err() {
                    continue;
                }
                let cmd = line.trim().to_string();
                let answer = match cmd.as_str() {
                    "workspaces" => "1\t1\tshown\nok\n",
                    "screens all" => {
                        "HEADLESS-1\t0,0\t1280x720\t1\t0,0,0,0\tfocused\t60.00\t1280x720@60.00Hz,1920x1080@60.00Hz\ton\n\
                         HEADLESS-2\t1280,0\t1600x900\t1.5\t0,0,0,0\t-\t59.95\t1600x900@59.95Hz\ton\nok\n"
                    }
                    _ => "ok\n",
                };
                log.lock().unwrap().push(cmd);
                let _ = c.write_all(answer.as_bytes());
            }
        });
        let saved: Vec<(&str, Option<std::ffi::OsString>)> =
            ["XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "XDG_CONFIG_HOME"].iter().map(|k| (*k, std::env::var_os(k))).collect();
        std::env::set_var("XDG_RUNTIME_DIR", d.join("run"));
        std::env::set_var("WAYLAND_DISPLAY", "wayland-test");
        std::env::set_var("XDG_CONFIG_HOME", d.join("config"));
        assert!(super::desk().is_some(), "the stand-in is the compositor found");
        let set = |name: &str, mode: Option<&str>, scale: Option<f64>| {
            let (name, mode) = (name.to_string(), mode.map(str::to_string));
            super::set_screens(move |outs| {
                let o = outs.iter_mut().find(|o| o.name == name).ok_or("that screen is not there")?;
                if let Some(m) = mode {
                    o.current = m;
                }
                if let Some(s) = scale {
                    o.scale = s;
                }
                Ok(())
            })
        };
        let mode = set("HEADLESS-1", Some("1920x1080@60.00"), None);
        let before = std::fs::read_to_string(d.join("config/yggdrasil/monitors.lua")).ok();
        let scale = set("HEADLESS-2", None, Some(2.0));
        let missing = set("HDMI-A-9", None, Some(1.0));
        let lua = std::fs::read_to_string(d.join("config/yggdrasil/monitors.lua")).unwrap_or_default();
        // "Keep these display settings?" not answered: the file as it was before the first change (none) comes back
        let undone = super::restore_screens(None);
        let gone = !d.join("config/yggdrasil/monitors.lua").exists();
        for (k, v) in saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(mode, Ok(None), "changed; there was no file before");
        assert_eq!(scale, Ok(before), "the file as it was comes back, to put back");
        assert!(missing.is_err());
        assert_eq!(
            lua.lines().skip(1).collect::<Vec<_>>(),
            [
                r#"hl.monitor({ output = "HEADLESS-1", mode = "1280x720@60.00", position = "0x0", scale = 1 })"#,
                r#"hl.monitor({ output = "HEADLESS-2", mode = "1600x900@59.95", position = "1280x0", scale = 2 })"#,
            ],
            "the last change holds what the compositor reports now, with the change, in the form the compositor reads"
        );
        assert!(undone.is_ok() && gone, "put back: no file, as before");
        let asked = asked.lock().unwrap().clone();
        assert_eq!(asked.iter().filter(|c| *c == "reload").count(), 3, "read again after each change and the undo: {asked:?}");
    }
}

#[cfg(test)]
mod cursor_tests {
    #[test]
    fn cursor_from_appearance() {
        assert_eq!(super::cursor_in("style = dark\ncursor = macOS\n").as_deref(), Some("macOS"));
        assert_eq!(super::cursor_in("style = dark\n# cursor = x\n"), None);
    }
}

/// Switch the mouse pointer for the whole desktop (ygg-theme writes every place programs read it from, and the compositor
/// switches at once).
pub fn set_cursor(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return Err("not a pointer theme name".into());
    }
    act("ygg-theme", &["cursor", id])
}

/// The icon pack in use (`icons` in ~/.config/yggdrasil/appearance.conf; the panel, Minos and ygg-theme read it too).
pub fn current_icon_theme() -> String {
    yggdrasil_conf::appearance::icon_pack().unwrap_or_default()
}

fn ini_write(path: &std::path::Path, group: &str, key: &str, value: &str) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let tmp = path.with_extension("ygg-tmp");
    std::fs::write(&tmp, ini_set(&old, group, key, value)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Choose an icon pack for the whole desktop (the panel, Minos, GTK and Qt programs follow it): the desktop's own record, then
/// GTK's settings here; `ygg-theme apply` tells the rest (X11 programs, and KDE-library programs when any are installed).
pub fn set_icon_pack(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return Err("not an icon pack name".into());
    }
    let cfg = config_dir();
    yggdrasil_conf::appearance::set_icon_pack(id).map_err(|e| e.to_string())?;
    for gtk in ["gtk-3.0", "gtk-4.0"] {
        ini_write(&cfg.join(gtk).join("settings.ini"), "Settings", "gtk-icon-theme-name", id)?;
    }
    // GTK 4 and portal-aware programs read it from GNOME's settings store, when there is one
    let _ = std::process::Command::new("gsettings")
        .args(["set", "org.gnome.desktop.interface", "icon-theme", id])
        .stdin(std::process::Stdio::null())
        .status();
    let _ = std::process::Command::new("ygg-theme")
        .arg("apply")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status();
    Ok(())
}

fn safe_name(n: &str) -> bool {
    !n.is_empty() && !n.starts_with('.') && n.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ' | '+'))
}

fn copy_tree(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let (from, to) = (e.path(), dst.join(e.file_name()));
        let t = e.file_type()?;
        if t.is_dir() {
            copy_tree(&from, &to)?;
        } else if t.is_file() {
            std::fs::copy(&from, &to)?;
        } else if t.is_symlink() {
            // a link inside the pack stays a link only when it points inside the pack (relative); others are skipped
            if let Ok(target) = std::fs::read_link(&from) {
                if target.is_relative() && !target.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                    let _ = std::os::unix::fs::symlink(target, &to);
                }
            }
        }
    }
    Ok(())
}

/// Install an icon pack from a folder, an archive (.tar.gz, .tar.xz, .tar.bz2, .zip) or an https link to one.
/// It goes into ~/.local/share/icons, so nothing needs root. Returns the names of the packs installed.
pub fn install_icon_pack(src: &str) -> Result<Vec<String>, String> {
    let src = src.trim();
    let dest_root = user_icons_dir().ok_or("Couldn't find your home folder")?;
    let tmp = std::env::temp_dir().join(format!("yggdrasil-icons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let result = (|| -> Result<Vec<String>, String> {
        let local: std::path::PathBuf = if src.starts_with("https://") {
            let file = tmp.join("download");
            act("curl", &["-fsSL", "--max-time", "300", "--max-filesize", "500000000", "-o", &file.to_string_lossy(), src])?;
            file
        } else if let Some(rest) = src.strip_prefix("~/") {
            std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest)
        } else if let Some(rest) = src.strip_prefix("file://") {
            std::path::PathBuf::from(rest)
        } else {
            std::path::PathBuf::from(src)
        };
        if !local.exists() {
            return Err("Couldn't find that file or folder.".into());
        }
        let unpacked = tmp.join("unpacked");
        std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
        if local.is_dir() {
            copy_tree(&local, &unpacked.join(local.file_name().unwrap_or_default())).map_err(|e| e.to_string())?;
        } else if local.extension().map(|e| e.eq_ignore_ascii_case("apk")).unwrap_or(false) {
            // an Android icon pack: only read (never run) and turned into a theme for the installed programs
            act("liki-icon-import", &[&local.to_string_lossy(), "--out", &unpacked.to_string_lossy()])?;
        } else {
            // bsdtar reads zip and every tar flavour, and refuses paths that climb out of the folder
            act("bsdtar", &["-xf", &local.to_string_lossy(), "-C", &unpacked.to_string_lossy()])
                .map_err(|e| format!("Couldn't open it as an archive: {e}"))?;
        }
        // packs are the folders with an index.theme: at the top, or one level down (an archive of several packs)
        let mut found: Vec<std::path::PathBuf> = vec![];
        let mut stack = vec![(unpacked.clone(), 0)];
        while let Some((d, depth)) = stack.pop() {
            if d != unpacked && d.join("index.theme").is_file() {
                found.push(d);
                continue;
            }
            if depth < 2 {
                if let Ok(rd) = std::fs::read_dir(&d) {
                    stack.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).map(|p| (p, depth + 1)));
                }
            }
        }
        if found.is_empty() {
            return Err("No icon pack found there (an icon pack is a folder with an index.theme file).".into());
        }
        std::fs::create_dir_all(&dest_root).map_err(|e| e.to_string())?;
        let mut names = vec![];
        for pack in found {
            let name = pack.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !safe_name(&name) {
                return Err(format!("The folder name {name:?} can't be used for an icon pack."));
            }
            let target = dest_root.join(&name);
            if target.exists() {
                std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
            }
            copy_tree(&pack, &target).map_err(|e| e.to_string())?;
            names.push(name);
        }
        let _ = Command::new("gtk-update-icon-cache").arg("-q").arg("-t").arg(&dest_root).status();
        Ok(names)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Remove an icon pack the user installed (never a system one).
pub fn remove_icon_pack(id: &str) -> Result<(), String> {
    if !safe_name(id) {
        return Err("not an icon pack name".into());
    }
    let dir = user_icons_dir().ok_or("Couldn't find your home folder")?.join(id);
    let meta = std::fs::symlink_metadata(&dir).map_err(|_| "That pack isn't in your own icons folder.".to_string())?;
    if !meta.is_dir() {
        return Err("That pack isn't in your own icons folder.".into());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn power_limits_parse() {
        let l = parse_power_limits(r#"{"cpu_max_khz":5000000,"gpu":{"name":"RTX","watts":260,"default":260,"min":130,"max":290},"active":"balanced","limits":{"balanced":{"cpu":80,"gpu":200},"power-saver":{"cpu":50}}}"#).unwrap();
        assert_eq!(l.gpu.as_ref().unwrap().max, 290);
        assert_eq!(l.modes["balanced"], (Some(80), Some(200)));
        assert_eq!(l.modes["power-saver"], (Some(50), None));
        assert!(parse_power_limits(r#"{"gpu":null,"limits":{}}"#).unwrap().gpu.is_none());
        assert!(parse_power_limits("nope").is_none());
        assert_eq!(l.gpu.as_ref().unwrap().hold, None);
        let held = parse_power_limits(
            r#"{"gpu":{"name":"RTX","watts":260,"default":260,"min":130,"max":290,"hold":260},"limits":{"performance":{"gpu":290}}}"#,
        )
        .unwrap();
        assert_eq!(held.gpu.unwrap().hold, Some(260), "the slider stops at the held watts");
    }

    #[test]
    fn gpu_unlock_parse_and_when_a_row_is_shown() {
        // this computer: an MSI card that is not in the support table, so no row; the reason is kept for the log
        let msi = parse_gpu_unlock(r#"{"gpu":{"name":"NVIDIA GeForce RTX 2080 Ti","device":"10de:1e07","subsystem":"1462:3711","vbios":"90.02.17.00.3E"},"secure_boot":false,"state":"unsupported","reason":"No tested entry for MSI 1462:3711 with VBIOS 90.02.17.00.3E (tested: ASUS 1043:866a, VBIOS 90.02.17.00.47)","arm_blocker":null,"last_attempt":null,"since":null,"ratio":null,"power_hold":false,"log":"/var/lib/yggdrasil/gpu-unlock/log"}"#).unwrap();
        assert!(!msi.offered());
        assert!(msi.reason.contains("1462:3711") && msi.reason.contains("90.02.17.00.3E"));
        let state = |s: &str| {
            parse_gpu_unlock(&format!(
                r#"{{"state":"{s}","reason":"r","arm_blocker":null,"since":"2026-10-27T09:12:00","ratio":2.0,"power_hold":true}}"#
            ))
            .unwrap()
        };
        assert!(!state("no-nvidia").offered());
        for s in ["supported", "armed", "unlocked", "failed", "throttled", "secure-boot", "systemd-boot"] {
            assert!(state(s).offered(), "{s}");
        }
        // on systemd-boot: a text of its own, and no button (no arming, and no "Allow another try…")
        let (sub, button) = state("systemd-boot").row();
        assert_eq!(
            sub,
            "This card matches a tested one, but the unlock's one-try start isn't available yet on computers that start with systemd-boot. It's made for GRUB's boot menu."
        );
        assert_eq!(button, None);
        assert_eq!(state("supported").row().1, Some(("Add to the boot menu…", "confirm")));
        assert_eq!(state("failed").row(), ("r".into(), Some(("Allow another try…", "reenable"))));
        assert_eq!(
            state("armed").row(),
            ("The next time you restart, choose \"Labyrinth Linux, graphics card unlock (one try)\" in the boot menu. Any other choice starts normally. If the screen stays black for more than a minute, hold the power button and turn your computer on again. It starts normally, and the unlock turns itself off.".into(), Some(("Cancel", "disarm")))
        );
        assert_eq!(state("unlocked").row().0, "Unlocked since 09:12. r. A restart or sleep locks it again.");
        // a state recorded before, on systemd-boot (the helper's arm_blocker says arming is refused there): an arming shows the
        // helper's reason, never "pick … in the boot menu", and Cancel; a failed attempt says why no other try comes, and has
        // no button
        let on_sd = |s: &str, reason: &str| GpuUnlock {
            state: s.into(),
            reason: reason.into(),
            blocker: Some("Your computer starts with systemd-boot …".into()),
            ..Default::default()
        };
        let earlier = "Armed earlier, but your computer starts with systemd-boot, and its boot menu has no one-try entry to choose. Canceling ends the arming and its temporary power limit";
        assert_eq!(on_sd("armed", earlier).row(), (format!("{earlier}."), Some(("Cancel", "disarm"))));
        assert_eq!(
            on_sd("armed", "This start is the attempt. It's checked once the desktop has started").row().0,
            "This start is the attempt. It's checked once the desktop has started."
        );
        let after =
            "Another try isn't available yet on computers that start with systemd-boot. The one-try start is made for GRUB's boot menu.";
        assert_eq!(
            on_sd("failed", "Wrong results: 3 of 4096 outputs differ").row(),
            (format!("Wrong results: 3 of 4096 outputs differ. {after}"), None)
        );
        assert_eq!(
            on_sd("failed", "The last attempt (x) didn't reach the desktop. The unlock is off.").row().0,
            format!("The last attempt (x) didn't reach the desktop. The unlock is off. {after}")
        );
        assert_eq!(on_sd("unlocked", "r").row().1, None);
        let u = state("unlocked");
        assert_eq!((u.ratio, u.hold, u.since.as_deref()), (Some(2.0), true, Some("2026-10-27T09:12:00")));
        let blocked = parse_gpu_unlock(r#"{"state":"supported","reason":"r","arm_blocker":"not built"}"#).unwrap();
        assert_eq!(blocked.blocker.as_deref(), Some("not built"));
        assert!(parse_gpu_unlock(r#"{"reason":"no state"}"#).is_none());
        assert!(parse_gpu_unlock("nope").is_none());
    }
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    #[test]
    fn only_what_the_compositor_applies_is_offered() {
        // the compositor reads a screen's turn, `mirror` and `vrr` from monitors.lua, so all three are offered
        assert_eq!(caps_for(true), Caps { transform: true, mirror: true, vrr: true });
        assert_eq!(caps_for(false), Caps::default(), "another desktop: only what every one does");
    }

    #[test]
    fn index_keys_and_names() {
        let idx = "[Icon Theme]\nName=My Pack\nDirectories=apps/scalable\nHidden=false\n[apps/scalable]\nSize=128\n";
        assert_eq!(theme_key(idx, "Name").as_deref(), Some("My Pack"));
        assert_eq!(theme_key(idx, "Directories").as_deref(), Some("apps/scalable"));
        assert_eq!(theme_key(idx, "Size"), None, "only the [Icon Theme] section counts");
        assert!(safe_name("MacTahoe-purple") && safe_name("Pack 2.0") && !safe_name("../x") && !safe_name(".hidden") && !safe_name("a/b"));
    }

    #[test]
    fn a_folder_pack_installs_into_the_home_folder_and_can_be_removed() {
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = crate::testkit::Scratch::new("icons-home");
        let from = crate::testkit::Scratch::new("icons-from");
        let src = from.join("TestPack");
        std::fs::create_dir_all(src.join("apps/scalable")).unwrap();
        std::fs::write(src.join("index.theme"), "[Icon Theme]\nName=Test Pack\nDirectories=apps/scalable\n").unwrap();
        std::fs::write(src.join("apps/scalable/x.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        std::env::set_var("HOME", home.as_os_str());
        assert_eq!(install_icon_pack(&src.to_string_lossy()).unwrap(), vec!["TestPack".to_string()]);
        assert!(home.join(".local/share/icons/TestPack/apps/scalable/x.svg").is_file());
        let packs = icon_packs();
        assert!(packs.iter().any(|p| p.id == "TestPack" && p.user && p.name == "Test Pack"));
        assert!(install_icon_pack("/nonexistent/path").is_err());
        remove_icon_pack("TestPack").unwrap();
        assert!(!home.join(".local/share/icons/TestPack").exists());
        assert!(remove_icon_pack("../etc").is_err());
        home.until_the_end();
    }
}

/// Build the Liki pack (app logos from Simple Icons, in the chosen shape and colouring) into the
/// user's icons folder, by running liki-build. `shape` is glyph, squircle, rounded, circle or hexagon;
/// `style` is brand, dark or purple.
pub fn build_brand_pack(shape: &str, style: &str) -> Result<(), String> {
    if !["glyph", "squircle", "rounded", "circle", "hexagon"].contains(&shape) || !["brand", "dark", "purple"].contains(&style) {
        return Err("unknown shape or style".into());
    }
    act("liki-build", &["--shape", shape, "--style", style])
}
