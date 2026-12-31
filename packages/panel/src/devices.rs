//! Drives coming and going: a notification when a USB stick or SD card is plugged in (click it to open the drive in Minos) and a quiet one
//! when it goes. This replaces KDE's "device notifier" for the one thing it did for us. It listens to udisks2 on the system bus
//! (`InterfacesAdded` / `InterfacesRemoved` of the block devices) and never mounts anything: opening the notification starts Minos with
//! the drive (`minos --open-disk`), which opens it as it does on a click.
//!
//! udisks2 runs only from when somebody first asks it something, and until then it says nothing. So udev is listened to as well
//! (plugged.rs): when it tells of a drive, udisks2 is asked what there is, which starts it. The drives that were there before are told
//! of neither then nor when the panel starts, and nothing runs on a computer where no drive comes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};
use zbus::MatchRule;

use crate::notify::{self, NMsg, Notif};
use crate::plugged;

const UDISKS: &str = "org.freedesktop.UDisks2";
const MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

type Props = HashMap<String, HashMap<String, OwnedValue>>;

/// What the panel needs to know about a drive that appeared.
#[derive(Debug, PartialEq, Eq)]
pub struct Drive {
    pub device: String,
    pub label: String,
    pub size: u64,
}

fn text(p: &HashMap<String, OwnedValue>, k: &str) -> String {
    p.get(k).and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").to_string()
}

/// A device path such as `/dev/sdb1` from udisks2's `Device` property (bytes with a trailing 0).
fn device_path(p: &HashMap<String, OwnedValue>) -> String {
    p.get("Device")
        .and_then(|v| Vec::<u8>::try_from(v.try_clone().ok()?).ok())
        .map(|b| String::from_utf8_lossy(&b).trim_end_matches('\0').to_string())
        .unwrap_or_default()
}

/// Is this a user's drive (something to tell them about)? Not a system disk, not a hidden device, and it has a file system or is
/// encrypted. What is in an encrypted one, there once its password was given, is no other drive.
pub fn drive_from(ifaces: &Props) -> Option<Drive> {
    let block = ifaces.get("org.freedesktop.UDisks2.Block")?;
    ["org.freedesktop.UDisks2.Filesystem", "org.freedesktop.UDisks2.Encrypted"].iter().find_map(|i| ifaces.get(*i))?;
    let outer = block.get("CryptoBackingDevice").and_then(|v| v.downcast_ref::<ObjectPath>().ok());
    if outer.is_some_and(|o| o.as_str() != "/") {
        return None;
    }
    let flag = |k: &str| block.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
    if flag("HintSystem") || flag("HintIgnore") {
        return None;
    }
    let device = device_path(block);
    if device.is_empty() {
        return None;
    }
    let size = block.get("Size").and_then(|v| u64::try_from(v).ok()).unwrap_or(0);
    Some(Drive { device, label: text(block, "IdLabel"), size })
}

pub fn size_text(bytes: u64) -> String {
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= 1000.0 * GB {
        format!("{:.1} TB", b / (1000.0 * GB))
    } else if b >= GB {
        format!("{:.0} GB", b / GB)
    } else {
        format!("{:.0} MB", b / 1_000_000.0)
    }
}

fn announce(tx: &calloop::channel::Sender<NMsg>, d: &Drive, arrived: bool) {
    let name = if d.label.is_empty() { d.device.clone() } else { d.label.clone() };
    let n = Notif {
        id: notify::next_id(),
        app: "Drives".into(),
        entry: String::new(),
        icon: "drive-removable-media".into(),
        summary: if arrived { "Drive connected".into() } else { "Drive disconnected".into() },
        body: if d.size > 0 { format!("{name} ({})", size_text(d.size)) } else { name },
        // a quiet one when it goes: kept in the list, no pop-up
        urgency: if arrived { 1 } else { 0 },
        time: notify::now_secs(),
        actions: vec![],
        link: if arrived { format!("mount:{}", d.device) } else { String::new() },
        image: String::new(),
        sound: String::new(),
        asks: None,
        from: None,
        reply: String::new(),
    };
    let _ = tx.send(NMsg::New(Box::new(n)));
}

/// The drives that were told of, by their object at udisks2, so that a removal can say which one went.
struct Drives<F> {
    known: Mutex<HashMap<String, Drive>>,
    tell: F,
}

impl<F: Fn(&Drive, bool)> Drives<F> {
    fn new(tell: F) -> Drives<F> {
        Drives { known: Mutex::default(), tell }
    }

    /// One is there. It is told of once, whoever hears of it first.
    fn came(&self, path: &str, drive: Drive) {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if !known.contains_key(path) {
            (self.tell)(&drive, true);
            known.insert(path.into(), drive);
        }
    }

    fn went(&self, path: &str) {
        if let Some(drive) = self.known.lock().unwrap_or_else(|e| e.into_inner()).remove(path) {
            (self.tell)(&drive, false);
        }
    }

    /// Listens to what udisks2 says, for as long as there is a bus.
    fn listen(&self, says: MessageIterator) {
        for msg in says.flatten() {
            let hdr = msg.header();
            match hdr.member().map(|m| m.as_str()).unwrap_or("") {
                "InterfacesAdded" => {
                    let Ok((path, ifaces)) = msg.body().deserialize::<(OwnedObjectPath, Props)>() else { continue };
                    if let Some(d) = drive_from(&ifaces) {
                        self.came(path.as_str(), d);
                    }
                }
                "InterfacesRemoved" => {
                    let Ok((path, _)) = msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>() else { continue };
                    self.went(path.as_str());
                }
                _ => {}
            }
        }
    }

    /// udev says that these DEVICES came: udisks2, which may start only now and says nothing of what it finds then, is asked for them.
    fn ask(&self, conn: &Connection, devices: &[String]) -> zbus::Result<()> {
        let there = conn.call_method(Some(UDISKS), "/org/freedesktop/UDisks2", Some(MANAGER), "GetManagedObjects", &())?;
        for (path, ifaces) in there.body().deserialize::<HashMap<OwnedObjectPath, Props>>()? {
            if let Some(drive) = drive_from(&ifaces).filter(|d| devices.contains(&d.device)) {
                self.came(path.as_str(), drive);
            }
        }
        Ok(())
    }
}

/// What udisks2 says from now on. It isn't started for that.
fn says(conn: &Connection) -> zbus::Result<MessageIterator> {
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(UDISKS)?.interface(MANAGER)?.build();
    MessageIterator::for_match_rule(rule, conn, None)
}

pub fn spawn(tx: calloop::channel::Sender<NMsg>) {
    std::thread::spawn(move || {
        let Ok(conn) = crate::bus::system().and_then(|b| b.build()) else { return };
        let Ok(says) = says(&conn) else { return };
        let drives = Arc::new(Drives::new(move |d: &Drive, arrived: bool| announce(&tx, d, arrived)));
        let udev = drives.clone();
        std::thread::spawn(move || {
            let ask = |devices: Vec<String>| {
                if let Err(e) = udev.ask(&conn, &devices) {
                    eprintln!("yggdrasil-panel: {} came, and udisks2 does not answer: {e}", devices.join(", "));
                }
            };
            if let Err(e) = plugged::listen(ask) {
                eprintln!("yggdrasil-panel: udev is not heard, so the first drive that comes may not be told of: {e}");
            }
        });
        drives.listen(says);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::{ObjectPath, Value};

    fn ov<'a>(v: impl Into<Value<'a>>) -> OwnedValue {
        OwnedValue::try_from(v.into()).unwrap()
    }

    fn props(system: bool, with_fs: bool) -> Props {
        let mut block = HashMap::new();
        block.insert("HintSystem".to_string(), ov(system));
        block.insert("HintIgnore".to_string(), ov(false));
        block.insert("Device".to_string(), ov(b"/dev/sdb1\0".to_vec()));
        block.insert("IdLabel".to_string(), ov("BACKUP"));
        block.insert("Size".to_string(), ov(32_000_000_000u64));
        let mut p: Props = HashMap::new();
        p.insert("org.freedesktop.UDisks2.Block".into(), block);
        if with_fs {
            p.insert("org.freedesktop.UDisks2.Filesystem".into(), HashMap::new());
        }
        p
    }

    #[test]
    fn a_usb_stick_is_announced_a_system_disk_is_not() {
        assert_eq!(
            drive_from(&props(false, true)),
            Some(Drive { device: "/dev/sdb1".into(), label: "BACKUP".into(), size: 32_000_000_000 })
        );
        assert_eq!(drive_from(&props(true, true)), None, "system disks are not announced");
        assert_eq!(drive_from(&props(false, false)), None, "no file system: nothing to open");
    }

    /// YGG-580: Minos asks for its password.
    #[test]
    fn an_encrypted_stick_is_announced_once() {
        let mut stick = props(false, false);
        stick.insert("org.freedesktop.UDisks2.Encrypted".into(), HashMap::new());
        let backs = |p: &mut Props, path: &'static str| {
            let block = p.get_mut("org.freedesktop.UDisks2.Block").unwrap();
            block.insert("CryptoBackingDevice".into(), ov(ObjectPath::try_from(path).unwrap()));
        };
        backs(&mut stick, "/");
        assert_eq!(drive_from(&stick).map(|d| d.device), Some("/dev/sdb1".into()));
        let mut content = props(false, true);
        backs(&mut content, "/org/freedesktop/UDisks2/block_devices/sdb1");
        assert_eq!(drive_from(&content), None);
    }

    /// udisks2, as far as the panel knows it. It finds two drives when it starts, says so to whoever asks, and tells then of one of them
    /// again and of a third that comes and goes.
    struct Udisks(std::sync::mpsc::Sender<()>);

    fn block(device: &str, label: &str) -> HashMap<String, HashMap<String, Value<'static>>> {
        let device = [device.as_bytes(), b"\0"].concat();
        let block = [("Device", Value::from(device)), ("IdLabel", label.to_string().into()), ("Size", 32_000_000_000u64.into())];
        let block = block.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        [(format!("{UDISKS}.Block"), block), (format!("{UDISKS}.Filesystem"), HashMap::new())].into()
    }

    fn object(name: &str) -> ObjectPath<'static> {
        ObjectPath::try_from(format!("/org/freedesktop/UDisks2/block_devices/{name}")).unwrap()
    }

    #[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
    impl Udisks {
        fn get_managed_objects(&self) -> HashMap<ObjectPath<'static>, HashMap<String, HashMap<String, Value<'static>>>> {
            let _ = self.0.send(());
            [(object("sda1"), block("/dev/sda1", "WAS THERE")), (object("sdb1"), block("/dev/sdb1", "BACKUP"))].into()
        }
    }

    /// Not a test: the program that the test's bus starts as udisks2 when somebody asks for it.
    #[test]
    #[ignore = "udisks2 for the_first_drive_starts_udisks2_and_is_told_of_once"]
    fn as_udisks2() {
        let Ok(address) = std::env::var("DBUS_STARTER_ADDRESS") else { return };
        let bus = std::os::unix::net::UnixStream::connect(crate::bus::socket_path(&address).unwrap()).unwrap();
        let (asked, asks) = std::sync::mpsc::channel();
        let builder = zbus::blocking::connection::Builder::async_io_unix_stream(bus);
        let conn = builder.serve_at("/org/freedesktop/UDisks2", Udisks(asked)).unwrap().name(UDISKS).unwrap().build().unwrap();
        let says = conn.clone();
        std::thread::spawn(move || {
            for () in asks {
                let (at, nobody) = ("/org/freedesktop/UDisks2", None::<&str>);
                for (name, device, label) in [("sdb1", "/dev/sdb1", "BACKUP"), ("sdc1", "/dev/sdc1", "SECOND")] {
                    says.emit_signal(nobody, at, MANAGER, "InterfacesAdded", &(object(name), block(device, label))).unwrap();
                }
                for name in ["sda1", "sdc1"] {
                    let gone = (object(name), vec![format!("{UDISKS}.Block")]);
                    says.emit_signal(nobody, at, MANAGER, "InterfacesRemoved", &gone).unwrap();
                }
            }
        });
        // it goes when the bus does
        MessageIterator::from(&conn).for_each(drop);
    }

    #[test]
    fn the_first_drive_starts_udisks2_and_is_told_of_once() {
        let dir = std::env::temp_dir().join(format!("ygg-drives-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.display();
        let conf = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={d}/bus</listen><servicedir>{d}</servicedir>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>"#
        );
        std::fs::write(dir.join("conf"), conf).unwrap();
        let this = std::env::current_exe().unwrap();
        let service = format!("[D-BUS Service]\nName={UDISKS}\nExec={} --exact devices::tests::as_udisks2 --ignored\n", this.display());
        std::fs::write(dir.join("udisks2.service"), service).unwrap();
        let mut daemon = std::process::Command::new("dbus-daemon");
        daemon.arg(format!("--config-file={d}/conf")).arg("--nofork");
        // it never outlives the test, however that ends
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut daemon, || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            })
        };
        let mut daemon = daemon.spawn().expect("dbus-daemon (the dbus package) runs");
        let since = std::time::Instant::now();
        let long = std::time::Duration::from_secs(30);
        let connect = || loop {
            match std::os::unix::net::UnixStream::connect(dir.join("bus")) {
                Ok(bus) => break zbus::blocking::connection::Builder::async_io_unix_stream(bus).build().unwrap(),
                Err(e) => assert!(since.elapsed() < long, "no bus: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let (tell, told) = std::sync::mpsc::channel();
        let drives = Arc::new(Drives::new(move |d: &Drive, arrived: bool| tell.send((d.label.clone(), arrived)).unwrap()));
        let (listens, conn) = (drives.clone(), connect());
        let says = says(&conn).unwrap();
        std::thread::spawn(move || listens.listen(says));
        // the panel listens, and nobody has started udisks2 by that
        let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).unwrap();
        let runs = || dbus.name_has_owner(UDISKS.try_into().unwrap()).unwrap();
        assert!(!runs());
        drives.ask(&conn, &["/dev/sdb1".into()]).unwrap();
        assert!(runs());
        // the one that came, and no word of the one that was there; the one that comes later, and goes again
        let next = || told.recv_timeout(long).expect("a drive is told of");
        assert_eq!([next(), next(), next()], [("BACKUP".into(), true), ("SECOND".into(), true), ("SECOND".into(), false)]);
        assert!(told.try_recv().is_err());
        let _ = (daemon.kill(), daemon.wait());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(size_text(2_000_000_000_000), "2.0 TB");
        assert_eq!(size_text(32_000_000_000), "32 GB");
        assert_eq!(size_text(500_000_000), "500 MB");
    }
}
