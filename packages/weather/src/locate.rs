//! Finding the place without a terminal: from the time zone (offline, rough) or from the IP address through beaconDB (an
//! open, non-profit location service; packages/geolocate: the IP address only, no Wi-Fi networks, no hardware IDs, and nothing
//! while a VPN is on). Nothing here runs unless the user picked that mode.

use geolocate::round2;
use std::path::{Path, PathBuf};
use std::time::Duration;
use yggdrasil_conf::timezone::{self, NoCity};

/// "yggdrasil-weather/1.0.0 (+https://github.com/Artifex-Technologies/Yggdrasil)"
fn ua() -> String {
    format!("{} (+https://github.com/Artifex-Technologies/Yggdrasil)", crate::user_agent())
}
/// How close the time zone's city must be to name a detected place after it.
const NAME_KM: f64 = 80.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

/// Offline and rough: the time zone's main city.
pub fn from_timezone() -> Result<Found, String> {
    // where the C library looks for the zones too, on a system that keeps them elsewhere; TZDIR may also name a folder without
    // the tables (/usr/share/zoneinfo/right)
    let zones = std::env::var_os("TZDIR")
        .map(PathBuf::from)
        .filter(|d| ["zone1970.tab", "zone.tab"].iter().any(|t| d.join(t).exists()))
        .unwrap_or_else(|| "/usr/share/zoneinfo".into());
    zone_city(&zones, std::env::var("TZ").ok().as_deref(), Path::new("/etc/localtime"))
}

/// The main city of the zone that TZ or the link `localtime` names.
fn zone_city(zones: &Path, tz: Option<&str>, localtime: &Path) -> Result<Found, String> {
    // only an Area/City in TZ says where the computer is; a program may have been started with TZ=UTC anywhere
    let tz = tz.map(|t| t.trim_start_matches(':')).filter(|t| t.contains('/') && !t.starts_with('/'));
    let zone = timezone::zone(tz, localtime).ok_or("the time zone is not set")?;
    let city = timezone::city(zones, &zone).map_err(|e| match e {
        NoCity::NoTable(e) => format!("no time zone table: {e}"),
        NoCity::NoPlace => format!("{zone} has no place in the time zone table"),
    })?;
    Ok(Found { name: city.name(), lat: round2(city.lat), lon: round2(city.lon) })
}

pub fn km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, lo1, la2, lo2) = (a.0.to_radians(), a.1.to_radians(), b.0.to_radians(), b.1.to_radians());
    let h = ((la2 - la1) / 2.0).sin().powi(2) + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    6371.0 * 2.0 * h.sqrt().asin()
}

/// From the IP address through beaconDB (rounded to two decimals); `Error::Vpn` while a VPN is on, and nothing is asked then.
/// Named after the time zone's city when that is close by.
pub fn from_ip() -> Result<Found, geolocate::Error> {
    let geolocate::Place { lat, lon } = geolocate::locate(&ua())?;
    let name = from_timezone()
        .ok()
        .filter(|t| km((t.lat, t.lon), (lat, lon)) <= NAME_KM)
        .map(|t| t.name)
        .unwrap_or_else(|| "Current location".into());
    Ok(Found { name, lat, lon })
}

/// Places named like `query` (Open-Meteo's geocoding: only the typed name is sent).
pub fn search_places(query: &str) -> Result<Vec<crate::openmeteo::Place>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(12))).build().into();
    let mut resp = agent
        .get(&crate::openmeteo::geocode_url(query))
        .header("User-Agent", &ua())
        .call()
        .map_err(|e| format!("the place search could not be reached: {e}"))?;
    crate::openmeteo::parse_places(&resp.body_mut().read_to_string().map_err(|e| e.to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zone_is_that_of_tz_or_of_the_link() {
        let dir = std::env::temp_dir().join(format!("ygg-weather-zone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("zone.tab"), "NO\t+5955+01045\tEurope/Oslo\nUS\t+394421-1045903\tAmerica/Denver\n").unwrap();
        let link = dir.join("localtime");
        let city = |tz: Option<&str>| zone_city(&dir, tz, &link).map(|f| (f.name, f.lat, f.lon));
        assert_eq!(city(None), Err("the time zone is not set".into()));
        std::os::unix::fs::symlink("/usr/share/zoneinfo/America/Denver", &link).unwrap();
        let denver = Ok(("Denver".to_string(), 39.74, -104.98));
        // a TZ that is no Area/City says nothing about the place
        for tz in [None, Some(""), Some("UTC"), Some("EST5EDT"), Some("<+03>-3"), Some(":/etc/localtime"), Some("/no/such/file")] {
            assert_eq!(city(tz), denver, "{tz:?}");
        }
        for tz in ["Europe/Oslo", ":Europe/Oslo"] {
            assert_eq!(city(Some(tz)), Ok(("Oslo".into(), 59.92, 10.75)), "{tz}");
        }
        // a computer that runs in UTC
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("../usr/share/zoneinfo/UTC", &link).unwrap();
        assert_eq!(city(None), Err("UTC has no place in the time zone table".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn distances() {
        assert!(km((39.74, -104.98), (40.01, -105.27)) < 50.0);
    }
}
