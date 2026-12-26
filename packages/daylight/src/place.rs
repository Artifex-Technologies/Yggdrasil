//! Where the computer is, as far as it can be told without asking anybody: the place chosen by hand for the weather, else the main
//! city of the time zone (yggdrasil_conf::timezone), else what the clock's distance to UTC says. Nothing here reads or sends
//! anything over a network.

use crate::sky::{Place, MIDDLE};
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use yggdrasil_conf::timezone;

/// How a place was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Chosen by hand in the weather's settings, with the name it has there.
    Chosen(String),
    /// The main city of this time zone ("America/Denver").
    Zone(String),
    /// Only the longitude, from the clock: 15 degrees an hour. In summer time that is 15 degrees too far east.
    Clock,
}

/// Where to look; a test has a folder of its own.
#[derive(Clone, Debug)]
pub struct Files {
    /// The weather's settings (packages/weather/src/config.rs).
    pub weather: PathBuf,
    /// The folder of zone1970.tab, zone.tab and tzdata.zi.
    pub zones: PathBuf,
    /// The link that names the system's time zone.
    pub localtime: PathBuf,
    /// The variable TZ, which goes before the link.
    pub tz: Option<String>,
}

impl Files {
    /// Those of this computer and of whoever runs the program.
    pub fn system() -> Files {
        let named = std::env::var_os("YGGDRASIL_WEATHER_CONFIG").filter(|p| !p.is_empty());
        Files {
            weather: named.map_or_else(|| yggdrasil_conf::dirs::config().join("weather.json"), PathBuf::from),
            zones: "/usr/share/zoneinfo".into(),
            localtime: "/etc/localtime".into(),
            tz: std::env::var("TZ").ok(),
        }
    }
}

/// The place, for a clock that is `hours` ahead of UTC (behind it: below 0).
pub fn find(files: &Files, hours: f64) -> (Place, Source) {
    if let Some((place, name)) = chosen(&files.weather) {
        return (place, Source::Chosen(name));
    }
    if let Some((place, zone)) = city(files) {
        return (place, Source::Zone(zone));
    }
    let longitude = if hours.is_finite() { (hours * 15.0 + 180.0).rem_euclid(360.0) - 180.0 } else { 0.0 };
    (Place::new(MIDDLE.latitude(), longitude).unwrap_or(MIDDLE), Source::Clock)
}

/// The main city of the time zone, and the zone's name in the tables.
fn city(files: &Files) -> Option<(Place, String)> {
    let zone = timezone::zone(files.tz.as_deref(), &files.localtime)?;
    let city = timezone::city(&files.zones, &zone).ok()?;
    Some((Place::new(city.lat, city.lon)?, city.zone))
}

/// The weather's place when it was chosen by hand. One that the weather found by the network address does not count, nor one that
/// was chosen earlier and is only kept for coming back to it.
fn chosen(weather: &Path) -> Option<(Place, String)> {
    #[derive(Deserialize)]
    struct Weather {
        lat: f64,
        lon: f64,
        #[serde(default)]
        name: String,
        /// Files from before there were modes have a chosen place.
        #[serde(default = "manual")]
        mode: String,
    }
    fn manual() -> String {
        "manual".into()
    }
    let mut text = String::new();
    // (it is a short file: one that is far longer is not read to its end, and one that is none, as a pipe, not at all: the lock screen
    // would wait for it)
    crate::file::plain(weather, 0).ok()??.take(1 << 20).read_to_string(&mut text).ok()?;
    let w: Weather = serde_json::from_str(&text).ok()?;
    Some((Place::new(w.lat, w.lon).filter(|_| w.mode == manual())?, w.name))
}
