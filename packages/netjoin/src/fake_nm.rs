//! A made-up NetworkManager on a private peer-to-peer D-Bus connection (a socket pair in this process), for the tests: no bus,
//! no real NetworkManager, nothing on the computer is changed. The addresses are made up (locally administered, 02:...).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::blocking::Connection;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::join::{Offer, DEACTIVATED, FAILED, NO_SECRETS};

pub const NM_PATH: &str = "/org/freedesktop/NetworkManager";
pub const WIFI: u32 = 2;
pub const ACTIVATED: u32 = 2;

pub type Asked = Arc<Mutex<Vec<(HashMap<String, HashMap<String, OwnedValue>>, String, String)>>>;

/// The states a new connection goes through, and the reason its adapter fails with when it does.
type Course = Arc<Mutex<(Vec<u32>, u32)>>;

struct Nm {
    asked: Asked,
    course: Course,
    home: Offer,
}

/// Whether the real NetworkManager (1.58.1, read in a virtual machine with simulated Wi-Fi) takes this password. WPA2, WPA2 with
/// WPA3, and a network out of sight: 8 to 63 bytes, or the 64 hex digits of a key. WPA3 alone: any.
pub fn takes(password: &str, wpa3_alone: bool) -> bool {
    wpa3_alone || matches!(password.len(), 8..=63) || (password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[zbus::interface(name = "org.freedesktop.NetworkManager")]
impl Nm {
    fn get_devices(&self) -> Vec<OwnedObjectPath> {
        ["/d/eth", "/d/wlan", "/d/usb"].iter().map(|p| OwnedObjectPath::try_from(*p).unwrap()).collect()
    }

    fn add_and_activate_connection(
        &self,
        connection: HashMap<String, HashMap<String, OwnedValue>>,
        device: OwnedObjectPath,
        specific_object: OwnedObjectPath,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        let ap = specific_object.as_str();
        let wpa3_alone = matches!(ap, "/ap/1" | "/ap/2" | "/ap/5") && self.home == WPA3;
        let password = connection.get("802-11-wireless-security").and_then(|s| s.get("psk")).and_then(|v| <&str>::try_from(v).ok());
        if password.is_some_and(|p| !takes(p, wpa3_alone)) {
            // no error for the caller: the profile is made, and its activation fails at once for want of a password
            *self.course.lock().unwrap() = (vec![1, DEACTIVATED], NO_SECRETS);
        }
        self.asked.lock().unwrap().push((connection, device.to_string(), specific_object.to_string()));
        (OwnedObjectPath::try_from("/s/new").unwrap(), OwnedObjectPath::try_from("/a/new").unwrap())
    }
}

/// An adapter: its type, interface name, current address, driver and udev path.
struct Device(u32, &'static str, &'static str, &'static str, &'static str);

#[zbus::interface(name = "org.freedesktop.NetworkManager.Device")]
impl Device {
    #[zbus(property)]
    fn device_type(&self) -> u32 {
        self.0
    }
    #[zbus(signal)]
    async fn state_changed(to: &SignalEmitter<'_>, new: u32, old: u32, reason: u32) -> zbus::Result<()>;
    #[zbus(property)]
    fn interface(&self) -> String {
        self.1.into()
    }
    #[zbus(property)]
    fn hw_address(&self) -> String {
        self.2.into()
    }
    #[zbus(property)]
    fn driver(&self) -> String {
        self.3.into()
    }
    #[zbus(property)]
    fn path(&self) -> String {
        self.4.into()
    }
}

/// The adapters asked to scan, in order (by their object path).
pub type Scans = Arc<Mutex<Vec<&'static str>>>;

/// A Wi-Fi adapter's access points and its permanent address; its object path, the scans asked of it and whether it
/// refuses them (as NetworkManager does right after a scan).
struct Wireless(Vec<&'static str>, &'static str, &'static str, Scans, bool);

#[zbus::interface(name = "org.freedesktop.NetworkManager.Device.Wireless")]
impl Wireless {
    fn request_scan(&self, _options: HashMap<String, OwnedValue>) -> zbus::fdo::Result<()> {
        self.3.lock().unwrap().push(self.2);
        if self.4 {
            return Err(zbus::fdo::Error::Failed("Scanning not allowed immediately following previous scan".into()));
        }
        Ok(())
    }
    fn get_all_access_points(&self) -> Vec<OwnedObjectPath> {
        self.0.iter().map(|p| OwnedObjectPath::try_from(*p).unwrap()).collect()
    }
    #[zbus(property)]
    fn perm_hw_address(&self) -> String {
        self.1.into()
    }
}

struct Wired(&'static str);

#[zbus::interface(name = "org.freedesktop.NetworkManager.Device.Wired")]
impl Wired {
    #[zbus(property)]
    fn perm_hw_address(&self) -> String {
        self.0.into()
    }
}

struct Ap(&'static [u8], u8, Offer);

#[zbus::interface(name = "org.freedesktop.NetworkManager.AccessPoint")]
impl Ap {
    #[zbus(property)]
    fn ssid(&self) -> Vec<u8> {
        self.0.to_vec()
    }
    #[zbus(property)]
    fn strength(&self) -> u8 {
        self.1
    }
    #[zbus(property)]
    fn flags(&self) -> u32 {
        self.2.flags
    }
    #[zbus(property)]
    fn wpa_flags(&self) -> u32 {
        self.2.wpa_flags
    }
    #[zbus(property)]
    fn rsn_flags(&self) -> u32 {
        self.2.rsn_flags
    }
}

/// Takes the agents programs register, which NetworkManager asks for a password it does not have.
struct AgentManager(Arc<Mutex<Vec<String>>>);

#[zbus::interface(name = "org.freedesktop.NetworkManager.AgentManager")]
impl AgentManager {
    fn register(&self, identifier: String) {
        self.0.lock().unwrap().push(identifier);
    }
}

/// What an activation looks at: its course, what was asked for, the agents, and how often the desktop's password box opened.
struct Active(Course, Asked, Arc<Mutex<Vec<String>>>, Arc<Mutex<u32>>);

impl Active {
    /// The password was refused, or there is none: the agent of the program that joins is asked first, as the real one does, and
    /// its "cancelled" ends it. Without that the desktop's agent is, which opens its box.
    async fn ask(&self, bus: &zbus::Connection) {
        let agent = !self.2.lock().unwrap().is_empty();
        let ssid = self.1.lock().unwrap().last().unwrap().0["802-11-wireless"]["ssid"].try_clone().unwrap();
        let network = HashMap::from([("802-11-wireless", HashMap::from([("ssid", ssid)]))]);
        let path = OwnedObjectPath::try_from("/s/new").unwrap();
        let question = (network, path, "802-11-wireless-security", Vec::<String>::new(), 3u32);
        let to = "/org/freedesktop/NetworkManager/SecretAgent";
        let answer = match agent {
            true => bus.call_method(None::<&str>, to, Some("org.freedesktop.NetworkManager.SecretAgent"), "GetSecrets", &question).await,
            false => return *self.3.lock().unwrap() += 1,
        };
        let Err(zbus::Error::MethodError(name, ..)) = &answer else { panic!("{answer:?}") };
        assert_eq!(name.as_str(), "org.freedesktop.NetworkManager.SecretAgent.UserCanceled");
    }
}

#[zbus::interface(name = "org.freedesktop.NetworkManager.Connection.Active")]
impl Active {
    /// Each read gives the next state of the list (the last one stays). Before a failure is read its adapter has said why, in a
    /// signal, and is disconnected again: as with the real one, that signal is the only place with the reason.
    #[zbus(property)]
    async fn state(&self, #[zbus(connection)] bus: &zbus::Connection) -> u32 {
        let (next, reason) = {
            let mut course = self.0.lock().unwrap();
            let next = if course.0.len() > 1 { course.0.remove(0) } else { course.0[0] };
            (next, course.1)
        };
        if next == DEACTIVATED {
            if reason == NO_SECRETS {
                self.ask(bus).await;
            }
            let device = self.1.lock().unwrap().last().unwrap().1.clone();
            let to = SignalEmitter::new(bus, device).unwrap();
            Device::state_changed(&to, FAILED, 60, reason).await.unwrap();
            Device::state_changed(&to, 30, FAILED, 0).await.unwrap();
        }
        next
    }
}

struct Profile(Arc<Mutex<bool>>);

#[zbus::interface(name = "org.freedesktop.NetworkManager.Settings.Connection")]
impl Profile {
    fn delete(&self) {
        *self.0.lock().unwrap() = true;
    }
}

pub const WPA2: Offer = Offer { flags: 1, wpa_flags: 0, rsn_flags: 0x188 };
pub const WPA3: Offer = Offer { flags: 1, wpa_flags: 0, rsn_flags: 0x488 };
/// WPA2 and WPA3 at once.
pub const MIXED: Offer = Offer { flags: 1, wpa_flags: 0, rsn_flags: 0x588 };

/// A NetworkManager with a wired adapter and two Wi-Fi adapters (a built-in one, and a USB one plugged in after it). The
/// built-in one hears two access points named "Home" (the second stronger), one "Other" and a weak "Far"; the USB one a
/// weaker "Home", "Far" strongly and "Usb-Only". The new connection goes through `states`, and fails with `reason` when it does;
/// a password the real one does not take fails whatever they say.
pub struct World {
    pub bus: Connection,
    _server: Connection,
    pub asked: Asked,
    pub deleted: Arc<Mutex<bool>>,
    pub scans: Scans,
    /// How often the desktop's password box was opened.
    pub boxes: Arc<Mutex<u32>>,
}

// unix_stream: deprecated only because a build with zbus's tokio feature would lack it, and this one has no tokio
#[allow(deprecated)]
pub fn world(states: Vec<u32>, reason: u32, home: Offer) -> World {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    let asked: Asked = Arc::default();
    let deleted = Arc::new(Mutex::new(false));
    let scans: Scans = Arc::default();
    let boxes = Arc::new(Mutex::new(0));
    let (asked2, deleted2, scans2, boxes2) = (asked.clone(), deleted.clone(), scans.clone(), boxes.clone());
    let agents: Arc<Mutex<Vec<String>>> = Arc::default();
    let course: Course = Arc::new(Mutex::new((states, reason)));
    let server = std::thread::spawn(move || {
        zbus::blocking::connection::Builder::unix_stream(a)
            .server(zbus::Guid::generate())
            .unwrap()
            .p2p()
            .serve_at(NM_PATH, Nm { asked: asked2.clone(), course: course.clone(), home })
            .unwrap()
            .serve_at("/d/eth", Device(1, "eth0", "02:00:00:00:00:10", "e1000e", "pci-0000:00:1f.6"))
            .unwrap()
            .serve_at("/d/eth", Wired("02:00:00:00:00:10"))
            .unwrap()
            .serve_at("/d/wlan", Device(WIFI, "wlan0", "02:00:00:00:00:99", "iwlwifi", "pci-0000:00:14.3"))
            .unwrap()
            .serve_at("/d/wlan", Wireless(vec!["/ap/1", "/ap/2", "/ap/3", "/ap/4"], "02:00:00:00:00:01", "/d/wlan", scans2.clone(), false))
            .unwrap()
            .serve_at("/d/usb", Device(WIFI, "wlan1", "02:00:00:00:00:98", "rtw88_8812au", "pci-0000:00:14.0-usb-0:2:1.0"))
            .unwrap()
            .serve_at("/d/usb", Wireless(vec!["/ap/5", "/ap/6", "/ap/7"], "02:00:00:00:00:02", "/d/usb", scans2, true))
            .unwrap()
            .serve_at("/ap/4", Ap(b"Far", 20, WPA2))
            .unwrap()
            .serve_at("/ap/5", Ap(b"Home", 55, home))
            .unwrap()
            .serve_at("/ap/6", Ap(b"Far", 80, WPA2))
            .unwrap()
            .serve_at("/ap/7", Ap(b"Usb-Only", 50, WPA2))
            .unwrap()
            .serve_at("/ap/1", Ap(b"Home", 40, home))
            .unwrap()
            .serve_at("/ap/2", Ap(b"Home", 70, home))
            .unwrap()
            .serve_at("/ap/3", Ap(b"Other", 90, WPA2))
            .unwrap()
            .serve_at("/org/freedesktop/NetworkManager/AgentManager", AgentManager(agents.clone()))
            .unwrap()
            .serve_at("/a/new", Active(course, asked2, agents, boxes2))
            .unwrap()
            .serve_at("/s/new", Profile(deleted2))
            .unwrap()
            .build()
            .unwrap()
    });
    let bus = zbus::blocking::connection::Builder::unix_stream(b).p2p().build().unwrap();
    World { bus, _server: server.join().unwrap(), asked, deleted, scans, boxes }
}
