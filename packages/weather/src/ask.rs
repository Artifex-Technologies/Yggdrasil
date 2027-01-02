//! Asking the services, and what is kept of their answers: the bar, its card and the weather app show the same numbers, because they
//! ask here, with the same addresses and the same kept answers.

use crate::config::{self, Config};
use crate::consensus::{self, Hour};
use crate::observe::{self, Station};
use crate::openmeteo::{self, Forecast};
use crate::timeutil::now_epoch;
use crate::verify::{self, Obs, Record};
use crate::{locate, nowcast};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// How many scored forecasts a model needs before its accuracy counts.
pub const MIN_SCORED: usize = 24;
pub const MAX_STATION_KM: f64 = 60.0;

/// Why there is no answer, in words for a person, and the detail after them.
fn silent(e: ureq::Error) -> String {
    format!("The weather service isn't responding ({e}).")
}

pub fn http_get(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(12))).build().into();
    let mut resp = agent.get(url).header("User-Agent", &crate::user_agent()).call().map_err(silent)?;
    resp.body_mut().read_to_string().map_err(silent)
}

/// An older answer still helps while a service is silent, for so long.
const STALE_S: u64 = 6 * 3600;

/// Kept answers that are too old for that are deleted: a place that was looked at once would leave its file for good.
fn forget(folder: &std::path::Path) {
    let Ok(all) = std::fs::read_dir(folder) else { return };
    for f in all.flatten() {
        let ours = f.path().extension().is_some_and(|e| e == "txt" || e == "tmp");
        let age = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if ours && age.is_some_and(|a| a.as_secs() >= STALE_S) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// `url`'s answer, from the cache when it is younger than `max_age` seconds (0: always asked again). Every answer is cached; when
/// the service cannot be reached, an answer up to six hours old is used instead. The card asks again after each press, so it reads
/// from here and stays quick.
pub fn get_cached(url: &str, max_age: u64) -> Result<String, String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let path = yggdrasil_conf::dirs::cache().join("weather").join(format!("{:016x}.txt", h.finish()));
    let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs());
    if max_age > 0 && age.is_some_and(|a| a < max_age) {
        if let Ok(t) = std::fs::read_to_string(&path) {
            return Ok(t);
        }
    }
    match http_get(url) {
        Ok(t) => {
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, &t).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
            forget(path.parent().unwrap());
            Ok(t)
        }
        Err(e) if age.is_some_and(|a| a < STALE_S) => std::fs::read_to_string(&path).map_err(|_| e),
        Err(e) => Err(e),
    }
}

/// How long the card and the bar reuse an answer.
pub const PANEL_CACHE_S: u64 = 600;

type Ensemble = (Vec<String>, Vec<Vec<Option<f64>>>);

pub struct Fetched {
    pub forecast: Forecast,
    pub ensemble: Option<Ensemble>,
    /// The nearest measured one, and how many kilometres away it is.
    pub station: Option<(Station, f64)>,
}

pub fn fetch(cfg: &Config, max_age: u64) -> Result<Fetched, String> {
    fetch_with(cfg, &|url| get_cached(url, max_age))
}

/// The same from answers that `get` has (an app's tests ask nobody).
pub fn fetch_with(cfg: &Config, get: &dyn Fn(&str) -> Result<String, String>) -> Result<Fetched, String> {
    let forecast = openmeteo::parse_multi(&get(&openmeteo::forecast_url(cfg.lat, cfg.lon, openmeteo::DEFAULT_MODELS, 3))?)?;
    // The ensemble and the measured station are extras: their failure must not break the bar.
    let ensemble = get(&openmeteo::ensemble_url(cfg.lat, cfg.lon, 3)).ok().and_then(|t| openmeteo::parse_ensemble(&t).ok());
    let station = get(&observe::metar_url(cfg.lat, cfg.lon))
        .ok()
        .and_then(|t| observe::parse_metar(&t).ok())
        .and_then(|s| observe::nearest(&s, cfg.lat, cfg.lon, MAX_STATION_KM));
    Ok(Fetched { forecast, ensemble, station })
}

pub fn history_paths() -> Option<(PathBuf, PathBuf)> {
    let d = config::data_dir()?;
    Some((d.join("records.jsonl"), d.join("observations.jsonl")))
}

pub fn learned_weights() -> HashMap<String, f64> {
    let Some((rp, op)) = history_paths() else { return HashMap::new() };
    let (records, obs): (Vec<Record>, Vec<Obs>) = (verify::read_jsonl(&rp), verify::read_jsonl(&op));
    verify::weights(&verify::score(&records, &obs, 1800), MIN_SCORED)
}

/// The place to use: the saved one, or the time zone's main city (when nothing is saved, or that mode is chosen). The time
/// zone place is worked out each time, offline, and never written.
pub fn load_config() -> Result<Config, String> {
    let path = config::config_path().ok_or("Couldn't find your settings folder.")?;
    let saved = config::load(&path);
    if let Some(c) = saved.as_ref().filter(|c| c.mode != "timezone") {
        return Ok(c.clone());
    }
    let f = locate::from_timezone().map_err(|e| format!("{e} Choose a city in the weather settings."))?;
    // the time zone's place, with what else was saved (units, the last chosen place)
    let base = saved.unwrap_or(Config {
        name: String::new(),
        lat: 0.0,
        lon: 0.0,
        units: "metric".into(),
        mode: "timezone".into(),
        detected_at: 0,
        chosen: None,
        kp: Default::default(),
        warnings: Default::default(),
    });
    Ok(Config { name: f.name, lat: f.lat, lon: f.lon, mode: "timezone".into(), detected_at: 0, ..base })
}

/// Saves the place and says so to the panel, which watches the folder of this file (weather.conf, `watch`): the pill then shows the
/// new place within a minute, also when it was chosen in Settings.
pub fn save_place(c: &Config) -> Result<(), String> {
    let path = config::config_path().ok_or("Couldn't find your settings folder.")?;
    config::save(&path, c).map_err(|e| format!("Couldn't save your choice: {e}."))?;
    let told = yggdrasil_conf::dirs::cache().join("weather-place");
    let _ = std::fs::create_dir_all(&told).and_then(|()| std::fs::write(told.join("changed"), ""));
    Ok(())
}

pub fn hours_for(f: &Fetched, weights: &HashMap<String, f64>) -> Vec<Hour> {
    let ens = f.ensemble.as_ref().map(|(t, m)| (t.as_slice(), m.as_slice()));
    consensus::consensus(&f.forecast, ens, weights)
}

/// The rain outlook from now, or None when the nowcast could not be fetched.
pub fn fetch_nowcast(cfg: &Config, max_age: u64) -> Option<nowcast::Outlook> {
    nowcast::outlook(&nowcast::parse(&nowcast_text(cfg, max_age)?).ok()?, now_epoch())
}

/// The rain by the hour, from the same answer as `fetch_nowcast`; and the place's offset from UTC.
pub fn fetch_rain_hours(cfg: &Config, max_age: u64) -> Option<(Vec<nowcast::Step>, i64)> {
    nowcast::hours(&nowcast_text(cfg, max_age)?, now_epoch())
}

fn nowcast_text(cfg: &Config, max_age: u64) -> Option<String> {
    get_cached(&nowcast::url(cfg.lat, cfg.lon), max_age).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What goes wrong is said in whole sentences, which the card, Settings and an app's own page show as they are, whatever part of an
    /// answer is missing; the detail follows in parentheses.
    #[test]
    fn what_goes_wrong_is_said_in_sentences() {
        // (nobody is asked: no such address can be)
        let bad_address = http_get("http://").unwrap_err();
        assert!(bad_address.starts_with("The weather service isn't responding ("), "{bad_address}");
        // (a place outside the United States is told by this number)
        assert!(silent(ureq::Error::StatusCode(400)).contains("400"));
        let said = [
            bad_address,
            openmeteo::parse_multi("<html>").unwrap_err(),
            openmeteo::parse_multi(r#"{"hourly":{}}"#).unwrap_err(),
            openmeteo::parse_multi(r#"{"hourly":{"time":["2026-12-01T00:00"]}}"#).unwrap_err(),
            openmeteo::parse_ensemble(r#"{"hourly":{"time":["2026-12-01T00:00"]}}"#).unwrap_err(),
            openmeteo::parse_places("<html>").unwrap_err(),
            nowcast::parse("<html>").map(|_| ()).unwrap_err(),
            nowcast::parse("{}").map(|_| ()).unwrap_err(),
            observe::parse_metar("<html>").map(|_| ()).unwrap_err(),
        ];
        for s in said {
            assert!(s.starts_with(char::is_uppercase) && s.ends_with('.') && !s.contains(".."), "{s}");
            for raw in ["parse", "reply", "minutely", "METAR", "series"] {
                assert!(!s.contains(raw), "{raw}: {s}");
            }
        }
    }
    use std::time::{Duration, SystemTime};

    #[test]
    fn answers_too_old_to_help_are_deleted() {
        let folder = std::env::temp_dir().join(format!("ygg-weather-kept-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let hours = |h: u64| SystemTime::now() - Duration::from_secs(h * 3600);
        for (name, age) in [("new.txt", 0), ("fallback.txt", 5), ("old.txt", 7), ("half.tmp", 7), ("other.json", 7)] {
            let f = std::fs::File::create(folder.join(name)).unwrap();
            f.set_modified(hours(age)).unwrap();
        }
        forget(&folder);
        let mut left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["fallback.txt", "new.txt", "other.json"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
