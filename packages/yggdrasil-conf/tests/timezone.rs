//! The time zone's city, from made-up tables and then from this system's own.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use yggdrasil_conf::timezone::{city, zone, NoCity};

const TAB_1970: &str = "# a comment\n\
    US\t+394421-1045903\tAmerica/Denver\tMountain (most areas)\n\
    US\t+340308-1181434\tAmerica/Los_Angeles\tPacific\n\
    AU\t-3133+15905\tAustralia/Lord_Howe\tLord Howe Island\n\
    AR\t-3436-05827\tAmerica/Argentina/Buenos_Aires\n\
    XX\t+9999+00000\tToo/Far\n\
    XX\t\tNo/Where\n\
    #XX\t+0000+00000\tNot/Yet\n\
    XX\n";
/// Denver lies elsewhere here, to tell the tables apart.
const TAB: &str = "NL\t+5222+00454\tEurope/Amsterdam\nDK\t+5540+01235\tEurope/Copenhagen\nNO\t+5955+01045\tEurope/Oslo\n\
    SE\t+5920+01803\tEurope/Stockholm\nUS\t+0000+00000\tAmerica/Denver\n";
const ZI: &str =
    "# version 2026b\nZ Etc/UTC 0 - UTC\nL Etc/UTC UTC\nL America/Los_Angeles US/Pacific\nL One/Way Other/Way\nL Other/Way One/Way\n";

struct Made(PathBuf);

impl Made {
    fn new(name: &str) -> Made {
        let dir = std::env::temp_dir().join(format!("ygg-timezone-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (file, text) in [("zone1970.tab", TAB_1970), ("zone.tab", TAB), ("tzdata.zi", ZI)] {
            fs::write(dir.join(file), text).unwrap();
        }
        Made(dir)
    }

    /// The zone's name in the tables, the city's name, and its place rounded to two decimals. None: no place.
    fn city(&self, zone: &str) -> Option<(String, String, f64, f64)> {
        match city(&self.0, zone) {
            Ok(c) => Some((c.name(), c.zone, (c.lat * 100.0).round() / 100.0, (c.lon * 100.0).round() / 100.0)),
            Err(NoCity::NoPlace) => None,
            Err(NoCity::NoTable(e)) => panic!("{zone}: {e}"),
        }
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn found(name: &str, zone: &str, lat: f64, lon: f64) -> Option<(String, String, f64, f64)> {
    Some((name.into(), zone.into(), lat, lon))
}

#[test]
fn every_zone_in_either_table_has_its_city() {
    let m = Made::new("tables");
    assert_eq!(m.city("Europe/Oslo"), found("Oslo", "Europe/Oslo", 59.92, 10.75));
    assert_eq!(m.city("Europe/Stockholm"), found("Stockholm", "Europe/Stockholm", 59.33, 18.05));
    assert_eq!(m.city("Europe/Amsterdam"), found("Amsterdam", "Europe/Amsterdam", 52.37, 4.9));
    assert_eq!(m.city("Europe/Copenhagen"), found("Copenhagen", "Europe/Copenhagen", 55.67, 12.58));
    assert_eq!(m.city("Australia/Lord_Howe"), found("Lord Howe", "Australia/Lord_Howe", -31.55, 159.08));
    assert_eq!(m.city("America/Argentina/Buenos_Aires"), found("Buenos Aires", "America/Argentina/Buenos_Aires", -34.6, -58.45));
    // in both: zone1970.tab counts
    assert_eq!(m.city("America/Denver"), found("Denver", "America/Denver", 39.74, -104.98));
    // an old name
    assert_eq!(m.city("US/Pacific"), found("Los Angeles", "America/Los_Angeles", 34.05, -118.24));
}

#[test]
fn a_zone_without_a_place_has_no_city() {
    let m = Made::new("none");
    // (two old names that lead to each other lead nowhere)
    for zone in
        ["UTC", "Etc/UTC", "Etc/GMT+5", "Mars/Olympus", "One/Way", "Too/Far", "No/Where", "Not/Yet", "", "#", "XX", "../../etc/passwd"]
    {
        assert_eq!(m.city(zone), None, "{zone}");
    }
}

#[test]
fn missing_and_spoiled_tables_are_no_place_or_no_table() {
    let m = Made::new("spoiled");
    // one table is enough
    fs::remove_file(m.0.join("zone1970.tab")).unwrap();
    assert!(m.city("Europe/Oslo").is_some() && m.city("America/Denver").is_some());
    // cut anywhere, a table gives the right place or none
    let whole = m.city("Europe/Oslo");
    for n in 0..TAB.len() {
        fs::write(m.0.join("zone.tab"), &TAB[..n]).unwrap();
        let cut = m.city("Europe/Oslo");
        assert!(cut.is_none() || cut == whole, "{n}: {cut:?}");
    }
    // not text, a folder, not there
    fs::write(m.0.join("zone.tab"), b"\xff\xfe\0\t\t\t\n").unwrap();
    assert!(matches!(city(&m.0, "Europe/Oslo"), Err(NoCity::NoTable(_))));
    fs::remove_file(m.0.join("zone.tab")).unwrap();
    fs::create_dir(m.0.join("zone.tab")).unwrap();
    assert!(matches!(city(&m.0, "Europe/Oslo"), Err(NoCity::NoTable(_))));
    assert!(matches!(city(&m.0.join("no-such"), "UTC"), Err(NoCity::NoTable(_))));
}

#[test]
fn the_zone_is_told_by_tz_or_by_the_link() {
    let m = Made::new("link");
    let link = m.0.join("localtime");
    assert_eq!(zone(None, &link), None);
    std::os::unix::fs::symlink("../usr/share/zoneinfo/America/Denver", &link).unwrap();
    assert_eq!(zone(None, &link).as_deref(), Some("America/Denver"));
    assert_eq!(zone(Some(":Europe/Oslo"), &link).as_deref(), Some("Europe/Oslo"));
    assert_eq!(zone(Some(link.to_str().unwrap()), Path::new("/no/such")).as_deref(), Some("America/Denver"));
    // the same zone with its clock counted in another way
    for kind in ["posix", "right"] {
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(format!("/usr/share/zoneinfo/{kind}/Europe/Oslo"), &link).unwrap();
        assert_eq!(zone(None, &link).as_deref(), Some("Europe/Oslo"), "{kind}");
    }
}

/// The tz database leads these to a zone with the same clock far away.
#[test]
fn an_old_name_gives_the_place_that_is_meant() {
    let m = Made::new("meant");
    fs::write(
        m.0.join("zone.tab"),
        "IS\t+6409-02151\tAtlantic/Reykjavik\nCI\t+0519-00402\tAfrica/Abidjan\nPA\t+0858-07932\tAmerica/Panama\n",
    )
    .unwrap();
    fs::write(m.0.join("tzdata.zi"), "L Africa/Abidjan Iceland\nL America/Panama EST\n").unwrap();
    assert_eq!(m.city("Iceland"), found("Reykjavik", "Atlantic/Reykjavik", 64.15, -21.85));
    assert_eq!(m.city("EST"), None);
}

/// All zones and old names of this system. Those without a city are the ones that are only a distance to UTC. An old name leads to
/// where the tz database says, or to the place that is meant when that lies elsewhere.
#[test]
fn every_zone_of_this_system_that_has_a_place_gives_its_city() {
    let zones = Path::new("/usr/share/zoneinfo");
    let read = |file: &str| fs::read_to_string(zones.join(file)).unwrap_or_default();
    let tables = read("zone1970.tab") + &read("zone.tab");
    let placed: BTreeSet<&str> = tables.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split('\t').nth(2)).collect();
    if placed.is_empty() {
        eprintln!("skipped: no zone tables here");
        return;
    }
    for zone in &placed {
        let c = city(zones, zone).unwrap_or_else(|e| panic!("{zone}: {e:?}"));
        assert_eq!(c.zone, *zone);
        assert!(c.lat.abs() <= 90.0 && c.lon.abs() <= 180.0 && !c.name().is_empty(), "{c:?}");
    }
    let meant = [
        ("Africa/Asmera", "Africa/Asmara"),
        ("Africa/Timbuktu", "Africa/Bamako"),
        ("America/Coral_Harbour", "America/Atikokan"),
        ("Antarctica/South_Pole", "Antarctica/McMurdo"),
        ("Atlantic/Jan_Mayen", "Arctic/Longyearbyen"),
        ("Iceland", "Atlantic/Reykjavik"),
        ("Pacific/Ponape", "Pacific/Pohnpei"),
        ("Pacific/Truk", "Pacific/Chuuk"),
        ("Pacific/Yap", "Pacific/Chuuk"),
    ];
    let list = read("tzdata.zi");
    for line in list.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (name, leads_to) = match words[..] {
            ["Z", name, ..] => (name, name),
            ["L", to, name] => (name, to),
            _ => continue,
        };
        if name == "EST" {
            assert!(matches!(city(zones, name), Err(NoCity::NoPlace)));
            continue;
        }
        let leads_to = meant.iter().find(|(old, _)| *old == name).map_or(leads_to, |(_, zone)| zone);
        match city(zones, name) {
            Ok(c) => assert!(placed.contains(c.zone.as_str()) && [name, leads_to].contains(&c.zone.as_str()), "{name}: {c:?}"),
            Err(NoCity::NoPlace) => assert!(!placed.contains(name) && !placed.contains(leads_to), "{name} has a place"),
            Err(e) => panic!("{name}: {e:?}"),
        }
    }
}
