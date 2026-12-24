//! "From time zone" from end to end: the program itself, as the panel runs it for a press on the card, with a made-up folder of zone
//! tables. That press asks no network, and everything it writes is in the test's folder.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Made(PathBuf);

impl Made {
    fn new(name: &str) -> Made {
        let dir = std::env::temp_dir().join(format!("ygg-weather-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zones")).unwrap();
        let made = Made(dir);
        made.table("zone1970.tab", b"# made up\nUS\t+394421-1045903\tAmerica/Denver\tMountain\nUS\t+340308-1181434\tAmerica/Los_Angeles\n");
        // (Denver lies elsewhere here: the first table is the one that counts)
        made.table("zone.tab", b"NO\t+5955+01045\tEurope/Oslo\nUS\t+0000+00000\tAmerica/Denver\n");
        made.table("tzdata.zi", b"L America/Los_Angeles US/Pacific\nZ Etc/UTC 0 - UTC\n");
        made
    }

    fn zones(&self) -> PathBuf {
        self.0.join("zones")
    }

    fn table(&self, name: &str, text: &[u8]) {
        std::fs::write(self.zones().join(name), text).unwrap();
    }

    fn json(&self, path: &Path) -> serde_json::Value {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// The press, with the computer in this zone: the place that was saved (name, latitude, longitude) and what the card says.
    fn press(&self, zone: &str) -> (Option<(String, f64, f64)>, String) {
        let _ = std::fs::remove_file(self.0.join("weather.json"));
        let done = Command::new(env!("CARGO_BIN_EXE_yggdrasil-weather"))
            .args(["press", "mode:timezone"])
            .env("TZ", zone)
            .env("TZDIR", self.zones())
            .env("HOME", &self.0)
            .env("YGGDRASIL_WEATHER_CONFIG", self.0.join("weather.json"))
            .env("YGGDRASIL_WEATHER_RUNTIME", self.0.join("run"))
            .status()
            .unwrap();
        assert!(done.success(), "{zone}: {done}");
        let saved = self.json(&self.0.join("weather.json"));
        let place = saved["name"].as_str().map(|n| (n.to_string(), saved["lat"].as_f64().unwrap(), saved["lon"].as_f64().unwrap()));
        assert!(place.is_none() || saved["mode"] == "timezone", "{saved}");
        (place, self.json(&self.0.join("run/card.json"))["status"].as_str().unwrap().to_string())
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_press_on_from_time_zone_takes_the_zones_city() {
    let m = Made::new("city");
    for (zone, city, lat, lon) in [
        ("America/Denver", "Denver", 39.74, -104.98),
        // only in zone.tab
        ("Europe/Oslo", "Oslo", 59.92, 10.75),
        // an old name
        ("US/Pacific", "Los Angeles", 34.05, -118.24),
    ] {
        assert_eq!(m.press(zone), (Some((city.into(), lat, lon)), format!("Using {city}, from your time zone.")), "{zone}");
    }
}

#[test]
fn a_zone_without_a_city_and_spoiled_tables_are_told_plainly() {
    let m = Made::new("none");
    for zone in ["Etc/UTC", "Etc/GMT+5"] {
        assert_eq!(m.press(zone), (None, format!("{zone} has no place in the time zone table")));
    }
    // cut in the middle of a line
    m.table("zone1970.tab", b"US\t+394421-1045");
    m.table("zone.tab", b"NO\t+5955+01045\tEurope/Os");
    assert_eq!(m.press("Europe/Oslo"), (None, "Europe/Oslo has no place in the time zone table".into()));
    // not text
    for table in ["zone1970.tab", "zone.tab", "tzdata.zi"] {
        m.table(table, b"\xff\xfe\0\t\t\t\n");
    }
    let (place, said) = m.press("Europe/Oslo");
    assert!(place.is_none() && said.starts_with("no time zone table: ") && said.contains("UTF-8"), "{said}");
}

#[test]
fn a_tzdir_without_tables_does_not_count() {
    if !Path::new("/usr/share/zoneinfo/zone1970.tab").exists() {
        eprintln!("skipped: no zone tables here");
        return;
    }
    let m = Made::new("tzdir");
    std::fs::remove_dir_all(m.zones()).unwrap();
    assert_eq!(m.press("America/Denver").1, "Using Denver, from your time zone.");
}
