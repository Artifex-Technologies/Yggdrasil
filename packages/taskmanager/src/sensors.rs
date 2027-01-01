//! How warm the processor and the disks are, and how the disks say they are: what an account may read without a password. The
//! temperatures come from the kernel's drivers (/sys/class/hwmon), a disk's own report (SMART) from udisks, which reads it every ten
//! minutes. How much power the processor draws is not here: the kernel shows that to the administrator alone.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// The temperatures of one driver, in °C, with their names.
fn temps(dir: &Path) -> Vec<(String, f32)> {
    let named = |i: usize| {
        let milli: f32 = read(&dir.join(format!("temp{i}_input")))?.parse().ok()?;
        Some((read(&dir.join(format!("temp{i}_label"))).unwrap_or_default(), milli / 1000.0))
    };
    (1..=4).filter_map(named).collect()
}

/// The processor's temperature: Intel's whole package, AMD's (the true one, where it also has one that is raised for the fans), or
/// that of an ARM board's chip. The warmest of several processors.
pub fn processor(hwmon: &Path) -> Option<f32> {
    let of = |dir: std::fs::DirEntry| {
        let dir = dir.path();
        let known = ["coretemp", "k10temp", "zenpower", "cpu_thermal"];
        read(&dir.join("name")).filter(|n| known.contains(&n.as_str()))?;
        let all = temps(&dir);
        all.iter().find(|t| t.0 == "Tdie").or(all.first()).map(|t| t.1)
    };
    std::fs::read_dir(hwmon).ok()?.flatten().filter_map(of).reduce(f32::max)
}

/// A disk's temperature from its driver: /sys/block/NAME/device has an `hwmonN` (NVMe), or a folder `hwmon` with one (SATA).
pub fn disk(device: &Path) -> Option<f32> {
    let inside = |dir: &Path| {
        let found = std::fs::read_dir(dir).ok()?.flatten().find(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix("hwmon").is_some_and(|n| !n.is_empty())
        });
        temps(&found?.path()).first().map(|t| t.1)
    };
    inside(device).or_else(|| inside(&device.join("hwmon")))
}

/// What a disk says of itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Health {
    /// What is wrong, in words; empty when it reports nothing.
    pub wrong: Vec<&'static str>,
    pub temp: Option<f32>,
    pub hours: Option<u64>,
    /// How much of the life its maker rates it for is used, in percent (it may go on past 100).
    pub used: Option<u64>,
    pub written: Option<u64>,
    pub bad_sectors: Option<u64>,
}

const UDISKS: &str = "org.freedesktop.UDisks2";
const NVME: &str = "org.freedesktop.UDisks2.NVMe.Controller";
const ATA: &str = "org.freedesktop.UDisks2.Drive.Ata";

/// The disks that have a report: name (nvme0n1), what it says, and for an NVMe one the object to ask for more. `objects` is udisks'
/// whole answer to GetManagedObjects, `serial` a disk's serial number by its name, as the kernel says it.
fn reports(objects: &Value, serial: impl Fn(&str) -> Option<String>) -> Vec<(String, Health, Option<String>)> {
    let Some(all) = objects["data"][0].as_object() else { return vec![] };
    let mut out = vec![];
    for (path, of) in all {
        // (a partition has the same drive: only the disk itself counts)
        let block = &of["org.freedesktop.UDisks2.Block"];
        if !block.is_object() || of.get("org.freedesktop.UDisks2.Partition").is_some() {
            continue;
        }
        let (Some(name), Some(drive)) = (path.rsplit('/').next(), block["Drive"]["data"].as_str()) else { continue };
        // (udisks 2.12 can leave out which drive an NVMe disk is, and says "/": the serial number tells)
        let same = |of: &Value, serial: &str| of["org.freedesktop.UDisks2.Drive"]["Serial"]["data"].as_str() == Some(serial);
        let by_serial = || serial(name).filter(|s| !s.is_empty()).and_then(|s| all.iter().find(|(_, of)| same(of, &s)));
        let Some((drive, of)) = all.get_key_value(drive).or_else(by_serial) else { continue };
        let number = |of: &Value, what: &str| of[what]["data"].as_f64().filter(|n| *n > 0.0);
        let celsius = |of: &Value| number(of, "SmartTemperature").map(|k| (k - 273.15) as f32);
        if let Some(of) = of.get(NVME).filter(|of| number(of, "SmartUpdated").is_some()) {
            let wrong = of["SmartCriticalWarning"]["data"].as_array().into_iter().flatten().filter_map(Value::as_str);
            let wrong = wrong.map(|w| match w {
                "spare" => "It's running out of spare space to replace worn parts.",
                "temperature" => "It's too hot or too cold.",
                "degraded" => "It has had errors and is less reliable.",
                "readonly" => "It's now read-only.",
                "volatile_mem" => "Its protection against power loss has failed.",
                _ => "It's reporting a fault.",
            });
            let hours = number(of, "SmartPowerOnHours").map(|h| h as u64);
            let health = Health { wrong: wrong.collect(), temp: celsius(of), hours, ..Default::default() };
            out.push((name.to_string(), health, Some(drive.clone())));
        } else if let Some(of) = of.get(ATA).filter(|of| number(of, "SmartUpdated").is_some()) {
            let failing = of["SmartFailing"]["data"].as_bool() == Some(true);
            let health = Health {
                wrong: failing.then_some("It's expected to fail soon.").into_iter().collect(),
                temp: celsius(of),
                hours: number(of, "SmartPowerOnSeconds").map(|s| (s / 3600.0) as u64),
                bad_sectors: number(of, "SmartNumBadSectors").map(|n| n as u64),
                ..Default::default()
            };
            out.push((name.to_string(), health, None));
        }
    }
    out
}

/// What only an NVMe disk tells: udisks' answer to SmartGetAttributes.
fn more(attributes: &Value, health: &mut Health) {
    let number = |what: &str| attributes["data"][0][what]["data"].as_u64();
    (health.used, health.written) = (number("percent_used"), number("total_data_written"));
}

fn ask(args: &[&str]) -> Option<Value> {
    let mut busctl = Command::new("busctl");
    busctl.args(["--system", "--json=short", "--timeout=10", "--allow-interactive-authorization=no", "call", UDISKS]).args(args);
    let out = busctl.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// Every disk's report, by its name; None when udisks does not answer. Waits for it: not for the thread that reads the rest.
pub fn disks() -> Option<HashMap<String, Health>> {
    let objects = ask(&["/org/freedesktop/UDisks2", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects"])?;
    let mut all = HashMap::new();
    for (name, mut health, drive) in reports(&objects, |disk| read(&Path::new("/sys/block").join(disk).join("device/serial"))) {
        if let Some(told) = drive.and_then(|d| ask(&[&d, NVME, "SmartGetAttributes", "a{sv}", "0"])) {
            more(&told, &mut health);
        }
        all.insert(name, health);
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("taskmanager-sensors-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Dir(dir)
        }

        fn file(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("{text}\n")).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_processors_temperature() {
        let d = Dir::new("cpu");
        assert_eq!(processor(&d.0), None);
        // something else's is not taken for it
        d.file("hwmon0/name", "nvme");
        d.file("hwmon0/temp1_input", "71850");
        assert_eq!(processor(&d.0), None);
        // AMD: Tctl is 27 degrees above the real one on some
        d.file("hwmon1/name", "k10temp");
        d.file("hwmon1/temp1_input", "79000");
        d.file("hwmon1/temp1_label", "Tctl");
        d.file("hwmon1/temp2_input", "52000");
        d.file("hwmon1/temp2_label", "Tdie");
        assert_eq!(processor(&d.0), Some(52.0));
        // two processors: the warmer one, and its package, not a core
        d.file("hwmon2/name", "coretemp");
        d.file("hwmon2/temp1_input", "61000");
        d.file("hwmon2/temp1_label", "Package id 1");
        d.file("hwmon2/temp2_input", "66000");
        d.file("hwmon2/temp2_label", "Core 0");
        assert_eq!(processor(&d.0), Some(61.0));
        d.file("hwmon2/temp1_input", "not now");
        d.file("hwmon2/temp2_input", "");
        assert_eq!(processor(&d.0), Some(52.0));
    }

    #[test]
    fn a_disks_temperature() {
        let d = Dir::new("disk");
        d.file("nvme/hwmon1/temp1_input", "40850");
        d.file("sata/hwmon/hwmon5/temp1_input", "33000");
        d.file("none/model", "x");
        assert_eq!(disk(&d.0.join("nvme")), Some(40.85));
        assert_eq!(disk(&d.0.join("sata")), Some(33.0));
        assert_eq!(disk(&d.0.join("none")), None);
    }

    /// udisks' answers as busctl prints them (2.12, shortened).
    #[test]
    fn what_disks_say_of_themselves() {
        let block = |drive: &str| json!({"org.freedesktop.UDisks2.Block": {"Drive": {"type": "o", "data": drive}}});
        let mut part = block("/d/fast");
        part["org.freedesktop.UDisks2.Partition"] = json!({});
        let nvme = |warn: Value| {
            json!({NVME: {
                "SmartUpdated": {"type": "t", "data": 1798743044u64},
                "SmartCriticalWarning": {"type": "as", "data": warn},
                "SmartPowerOnHours": {"type": "t", "data": 1708},
                "SmartTemperature": {"type": "q", "data": 314},
            }})
        };
        let mut lost = nvme(json!([]));
        lost["org.freedesktop.UDisks2.Drive"] = json!({"Serial": {"type": "s", "data": "S2"}});
        let ata = |updated: u64, failing: bool, bad: i64| {
            json!({ATA: {
                "SmartUpdated": {"type": "t", "data": updated},
                "SmartFailing": {"type": "b", "data": failing},
                "SmartPowerOnSeconds": {"type": "t", "data": 7_200_000},
                "SmartTemperature": {"type": "d", "data": 306.15},
                "SmartNumBadSectors": {"type": "x", "data": bad},
            }})
        };
        let objects = json!({"type": "a{oa{sa{sv}}}", "data": [{
            "/b/nvme0n1": block("/d/fast"),
            "/b/nvme0n1p1": part,
            "/b/nvme1n1": block("/d/worn"),
            "/b/nvme2n1": block("/"),
            "/b/sda": block("/d/old"),
            "/b/sdb": block("/d/new"),
            "/b/sdc": block("/d/stick"),
            "/b/dm_2d0": block("/"),
            "/d/fast": nvme(json!([])),
            "/d/worn": nvme(json!(["spare", "readonly"])),
            "/d/lost": lost,
            "/d/old": ata(1798743044, true, 8),
            // never read yet: nothing in it means anything
            "/d/new": ata(0, false, -1),
            "/d/stick": {"org.freedesktop.UDisks2.Drive": {}},
        }]});
        let all = reports(&objects, |disk| (disk == "nvme2n1").then(|| "S2".into()));
        let names: Vec<&str> = all.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(names, ["nvme0n1", "nvme1n1", "nvme2n1", "sda"]);
        assert_eq!((all[2].1.hours, all[2].2.as_deref()), (Some(1708), Some("/d/lost")));
        let mut fast = all[0].1.clone();
        assert_eq!((fast.wrong.len(), fast.hours, fast.temp.unwrap().round()), (0, Some(1708), 41.0));
        assert_eq!(all[0].2.as_deref(), Some("/d/fast"));
        assert_eq!(all[1].1.wrong, ["It's running out of spare space to replace worn parts.", "It's now read-only."]);
        let old = &all[3].1;
        assert_eq!((old.wrong.as_slice(), old.hours, old.bad_sectors), (&["It's expected to fail soon."][..], Some(2000), Some(8)));
        more(
            &json!({"type": "a{sv}", "data": [{"percent_used": {"type": "y", "data": 4}, "total_data_written": {"type": "t", "data": 35_436_473_856_000u64}}]}),
            &mut fast,
        );
        assert_eq!((fast.used, fast.written), (Some(4), Some(35_436_473_856_000)));
        // (udisks is not there, or answers something else)
        assert!(reports(&Value::Null, |_| None).is_empty() && reports(&json!({"data": [7]}), |_| None).is_empty());
    }
}
