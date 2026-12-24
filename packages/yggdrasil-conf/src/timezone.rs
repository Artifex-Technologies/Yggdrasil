//! The main city of the computer's time zone, out of the system's own zone tables (/usr/share/zoneinfo): the weather's place "from
//! time zone", and where the sun stands over the wallpaper. Rough, and nothing here reads or sends anything over a network.

use std::io::{Error, Read};
use std::path::Path;

/// A place in the zone tables, in degrees north and east (south and west: below 0).
#[derive(Clone, Debug, PartialEq)]
pub struct City {
    /// The time zone as the tables have it, which is the new name for one that was asked by an old name.
    pub zone: String,
    pub lat: f64,
    pub lon: f64,
}

impl City {
    /// "America/Argentina/Buenos_Aires" -> "Buenos Aires".
    pub fn name(&self) -> String {
        self.zone.rsplit('/').next().unwrap_or(&self.zone).replace('_', " ")
    }
}

/// Why there is no city.
#[derive(Debug)]
pub enum NoCity {
    /// Neither table can be read; what the first one said.
    NoTable(Error),
    /// The tables have no place for this zone, as for UTC.
    NoPlace,
}

/// The name of the system's time zone: `tz` (what the variable TZ says) goes before `localtime`, the link /etc/localtime. It is only
/// ever looked for in the tables, never opened as a file.
pub fn zone(tz: Option<&str>, localtime: &Path) -> Option<String> {
    // (some systems link to a link that leads to the zone's file)
    let linked = |link: &Path| {
        let to = std::fs::read_link(link).ok()?;
        let direct = to.to_str().is_some_and(|l| l.contains("zoneinfo/"));
        Some(if direct { to } else { link.canonicalize().ok()? }.to_str()?.to_string())
    };
    let name = match tz.map(|tz| tz.strip_prefix(':').unwrap_or(tz)) {
        // TZ=:/etc/localtime names the link itself
        Some(tz) if tz.starts_with('/') && !tz.contains("zoneinfo/") => linked(tz.as_ref())?,
        Some(tz) => tz.to_string(),
        None => linked(localtime)?,
    };
    let name = name.rsplit_once("zoneinfo/").map_or(name.as_str(), |(_, zone)| zone);
    Some(name.strip_prefix("posix/").or(name.strip_prefix("right/")).unwrap_or(name).to_string())
}

/// Old names that the tz database leads to a zone with the same clock in another part of the world (Iceland to Abidjan), and the
/// zone of the place that is meant. EST means no place: the database leads it to Panama.
const MEANT: [(&str, &str); 10] = [
    ("Africa/Asmera", "Africa/Asmara"),
    ("Africa/Timbuktu", "Africa/Bamako"),
    ("America/Coral_Harbour", "America/Atikokan"),
    ("Antarctica/South_Pole", "Antarctica/McMurdo"),
    ("Atlantic/Jan_Mayen", "Arctic/Longyearbyen"),
    ("EST", ""),
    ("Iceland", "Atlantic/Reykjavik"),
    ("Pacific/Ponape", "Pacific/Pohnpei"),
    ("Pacific/Truk", "Pacific/Chuuk"),
    ("Pacific/Yap", "Pacific/Chuuk"),
];

/// The main city of a time zone. `zones` is the folder of zone1970.tab, zone.tab and tzdata.zi. An old name (US/Pacific) leads to the
/// new one.
pub fn city(zones: &Path, zone: &str) -> Result<City, NoCity> {
    // zone.tab has a city for every country, also where its clocks go with those of a neighbour
    let tables = match ["zone1970.tab", "zone.tab"].map(|t| read(&zones.join(t))) {
        [Err(e), Err(_)] => return Err(NoCity::NoTable(e)),
        tables => tables.map(Result::unwrap_or_default),
    };
    let mut links = None;
    let mut zone = MEANT.iter().find(|(old, _)| *old == zone).map_or(zone, |(_, meant)| meant).to_string();
    for _ in 0..4 {
        if let Some((lat, lon)) = tables.iter().find_map(|t| in_table(t, &zone)) {
            return Ok(City { zone, lat, lon });
        }
        let links = links.get_or_insert_with(|| ["tzdata.zi", "backward"].map(|f| read(&zones.join(f)).unwrap_or_default()));
        zone = links.iter().find_map(|l| target(l, &zone)).ok_or(NoCity::NoPlace)?;
    }
    Err(NoCity::NoPlace)
}

/// A text file; of one that is far longer than any of these, only the beginning.
fn read(path: &Path) -> Result<String, Error> {
    let mut text = String::new();
    std::fs::File::open(path)?.take(1 << 20).read_to_string(&mut text)?;
    Ok(text)
}

/// The place in a zone table: country, coordinates, zone and remarks, with a tab between each.
fn in_table(table: &str, zone: &str) -> Option<(f64, f64)> {
    table.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        let mut fields = l.split('\t').skip(1);
        let (coordinates, name) = (fields.next()?, fields.next()?);
        (name == zone).then(|| degrees(coordinates))?
    })
}

/// Coordinates as ISO 6709 writes them: degrees, minutes and perhaps seconds, "+2232+08822" or "+394421-1045903".
fn degrees(text: &str) -> Option<(f64, f64)> {
    let part = |text: &str, whole: usize| {
        let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
        let digits = text.get(1..).filter(|d| d.bytes().all(|b| b.is_ascii_digit()) && [whole + 2, whole + 4].contains(&d.len()))?;
        let number = |from: usize, to: usize| digits.get(from..to).and_then(|d| d.parse::<f64>().ok());
        Some(sign * (number(0, whole)? + number(whole, whole + 2)? / 60.0 + number(whole + 2, whole + 4).unwrap_or(0.0) / 3600.0))
    };
    let (lat, lon) = text.split_at(text.rfind(['+', '-'])?);
    let (lat, lon) = (part(lat, 2)?, part(lon, 3)?);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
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
