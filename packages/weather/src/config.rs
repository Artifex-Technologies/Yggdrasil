//! Where you are: a place you chose ("manual"), the time zone's main city ("timezone": offline, rough, the default when
//! nothing is set), or the IP address through beaconDB ("auto"), only when you pick it.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    /// "metric" (deg C) or "us" (deg F).
    #[serde(default = "metric")]
    pub units: String,
    /// "manual", "timezone" or "auto". Configs from before modes were chosen places.
    #[serde(default = "manual")]
    pub mode: String,
    /// For "auto": when the place was last found (seconds since 1970).
    #[serde(default)]
    pub detected_at: i64,
    /// The last place picked from a search, kept while another mode is used, so "Chosen location" can go back to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<Chosen>,
    /// When the top bar shows the Kp index, off by default.
    #[serde(default, deserialize_with = "kp_or_off")]
    pub kp: crate::kp::Choice,
    /// Where the official warnings go: a notification for the severe ones, too, by default.
    #[serde(default, deserialize_with = "warnings_or_all")]
    pub warnings: crate::warnings::Show,
}

/// A choice that cannot be read is no choice: it must not cost the place.
fn kp_or_off<'de, D: serde::Deserializer<'de>>(d: D) -> Result<crate::kp::Choice, D::Error> {
    let c: crate::kp::Choice = serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default();
    Ok(crate::kp::Choice { from: c.from.clamp(1, 9), ..c })
}

fn warnings_or_all<'de, D: serde::Deserializer<'de>>(d: D) -> Result<crate::warnings::Show, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Chosen {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

fn manual() -> String {
    "manual".into()
}

fn metric() -> String {
    "metric".into()
}

impl Config {
    pub fn valid(&self) -> bool {
        (-90.0..=90.0).contains(&self.lat)
            && (-180.0..=180.0).contains(&self.lon)
            && (self.units == "metric" || self.units == "us")
            && ["manual", "timezone", "auto"].contains(&self.mode.as_str())
    }

    /// How the place was found, for the card and the settings window.
    pub fn how(&self) -> &'static str {
        match self.mode.as_str() {
            "auto" => "from your IP address",
            "timezone" => "from your time zone (approximate)",
            _ => "chosen",
        }
    }
}

/// `YGGDRASIL_WEATHER_CONFIG` overrides the path (used by tests).
pub fn config_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("YGGDRASIL_WEATHER_CONFIG") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    Some(yggdrasil_conf::dirs::config().join("weather.json"))
}

/// `YGGDRASIL_WEATHER_DATA` overrides the history directory.
pub fn data_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("YGGDRASIL_WEATHER_DATA") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    Some(yggdrasil_conf::dirs::data().join("weather"))
}

pub fn load(path: &std::path::Path) -> Option<Config> {
    let c: Config = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    c.valid().then_some(c)
}

pub fn save(path: &std::path::Path, c: &Config) -> std::io::Result<()> {
    if !c.valid() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid location"));
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(c).map_err(std::io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_validation() {
        let d = std::env::temp_dir().join(format!("lw-config-{}", std::process::id()));
        let f = d.join("w.json");
        let c = Config {
            name: "Test".into(),
            lat: 40.7,
            lon: -74.0,
            units: "us".into(),
            mode: "auto".into(),
            detected_at: 5,
            chosen: Some(Chosen { name: "Home".into(), lat: 1.0, lon: 2.0 }),
            kp: crate::kp::Choice { show: crate::kp::Show::From, from: 6 },
            warnings: crate::warnings::Show::Card,
        };
        save(&f, &c).unwrap();
        assert_eq!(load(&f), Some(c));
        assert!(save(
            &f,
            &Config {
                name: "x".into(),
                lat: 91.0,
                lon: 0.0,
                units: "metric".into(),
                mode: "manual".into(),
                detected_at: 0,
                chosen: None,
                kp: Default::default(),
                warnings: Default::default(),
            }
        )
        .is_err());
        std::fs::write(&f, r#"{"name":"x","lat":1.0,"lon":2.0}"#).unwrap();
        assert_eq!((load(&f).unwrap().units.as_str(), load(&f).unwrap().mode.as_str()), ("metric", "manual"));
        assert_eq!(load(&f).unwrap().kp, Default::default(), "off until it is chosen");
        for (text, want) in [
            (r#"{"show":"sometimes"}"#, Default::default()),
            ("7", Default::default()),
            (r#"{"show":"from","from":200}"#, crate::kp::Choice { show: crate::kp::Show::From, from: 9 }),
        ] {
            std::fs::write(&f, format!(r#"{{"name":"x","lat":1.0,"lon":2.0,"kp":{text}}}"#)).unwrap();
            assert_eq!(load(&f).unwrap().kp, want, "{text} does not cost the place");
        }
        for (text, want) in [("\"off\"", crate::warnings::Show::Off), ("\"loud\"", Default::default()), ("[]", Default::default())] {
            std::fs::write(&f, format!(r#"{{"name":"x","lat":1.0,"lon":2.0,"warnings":{text}}}"#)).unwrap();
            assert_eq!(load(&f).unwrap().warnings, want, "{text}");
        }
        std::fs::write(&f, r#"{"name":"x","lat":200.0,"lon":2.0}"#).unwrap();
        assert!(load(&f).is_none());
        std::fs::write(&f, "garbage").unwrap();
        assert!(load(&f).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
