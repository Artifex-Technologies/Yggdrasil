//! Where the computer is, as far as it can be told without asking anybody: the place chosen by hand for the weather, else the main
//! city of the time zone, which stands in the system's own zone tables, else what the clock's distance to UTC says. Nothing here
//! reads or sends anything over a network.

use crate::sky::{Place, MIDDLE};
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};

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
    if let Some((place, zone)) = zone(files).and_then(|z| city(&files.zones, z)) {
        return (place, Source::Zone(zone));
    }
    let longitude = if hours.is_finite() { (hours * 15.0 + 180.0).rem_euclid(360.0) - 180.0 } else { 0.0 };
    (Place::new(MIDDLE.latitude(), longitude).unwrap_or(MIDDLE), Source::Clock)
}

/// A text file, unless it is far longer than any of these, or none (a pipe would keep the lock screen waiting).
fn read(path: &Path) -> Option<String> {
    let mut text = String::new();
    crate::file::plain(path, 0).ok()??.take(1 << 20).read_to_string(&mut text).ok()?;
    Some(text)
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
    let w: Weather = serde_json::from_str(&read(weather)?).ok()?;
    Some((Place::new(w.lat, w.lon).filter(|_| w.mode == manual())?, w.name))
}

/// The name of the system's time zone. It is only ever looked for in the tables, never opened as a file.
fn zone(files: &Files) -> Option<String> {
    // (some systems link to a link that leads to the zone's file)
    let linked = |link: &Path| {
        let to = std::fs::read_link(link).ok()?;
        let direct = to.to_str().is_some_and(|l| l.contains("zoneinfo/"));
        Some(if direct { to } else { link.canonicalize().ok()? }.to_str()?.to_string())
    };
    let name = match files.tz.as_ref().map(|tz| tz.strip_prefix(':').unwrap_or(tz)) {
        // TZ=:/etc/localtime names the link itself
        Some(tz) if tz.starts_with('/') && !tz.contains("zoneinfo/") => linked(tz.as_ref())?,
        Some(tz) => tz.to_string(),
        None => linked(&files.localtime)?,
    };
    let name = name.rsplit_once("zoneinfo/").map_or(name.as_str(), |(_, zone)| zone);
    Some(name.strip_prefix("posix/").or(name.strip_prefix("right/")).unwrap_or(name).to_string())
}

/// The main city of a time zone, and the name under which the tables have it. An old name (US/Pacific) leads to the new one.
fn city(zones: &Path, mut zone: String) -> Option<(Place, String)> {
    // zone.tab has a city for every country, also where its clocks go with those of a neighbour
    let tables = ["zone1970.tab", "zone.tab"].map(|t| read(&zones.join(t)).unwrap_or_default());
    let mut links = None;
    for _ in 0..4 {
        if let Some(place) = tables.iter().find_map(|t| in_table(t, &zone)) {
            return Some((place, zone));
        }
        let links = links.get_or_insert_with(|| ["tzdata.zi", "backward"].map(|f| read(&zones.join(f)).unwrap_or_default()));
        zone = links.iter().find_map(|l| target(l, &zone))?;
    }
    None
}

/// The place in a zone table: country, coordinates, zone and remarks, with a tab between each.
fn in_table(table: &str, zone: &str) -> Option<Place> {
    table.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        let mut fields = l.split('\t').skip(1);
        let (coordinates, name) = (fields.next()?, fields.next()?);
        (name == zone).then(|| degrees(coordinates))?
    })
}

/// Coordinates as ISO 6709 writes them: degrees, minutes and perhaps seconds, "+2232+08822" or "+394421-1045903".
fn degrees(text: &str) -> Option<Place> {
    let part = |text: &str, whole: usize| {
        let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
        let digits = text.get(1..).filter(|d| d.bytes().all(|b| b.is_ascii_digit()) && [whole + 2, whole + 4].contains(&d.len()))?;
        let number = |from: usize, to: usize| digits.get(from..to).and_then(|d| d.parse::<f64>().ok());
        Some(sign * (number(0, whole)? + number(whole, whole + 2)? / 60.0 + number(whole + 2, whole + 4).unwrap_or(0.0) / 3600.0))
    };
    let (lat, lon) = text.split_at(text.rfind(['+', '-'])?);
    Place::new(part(lat, 2)?, part(lon, 3)?)
}

/// Where a link leads: "L America/Los_Angeles US/Pacific" in tzdata.zi, with "Link" in the file `backward`.
fn target(links: &str, zone: &str) -> Option<String> {
    links.lines().find_map(|l| {
        let mut words = l.split_whitespace();
        let link = matches!(words.next()?, "L" | "Link");
        let (to, from) = (words.next()?, words.next()?);
        (link && from == zone).then(|| to.to_string())
    })
}
