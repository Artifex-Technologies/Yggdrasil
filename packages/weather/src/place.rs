//! `yggdrasil-weather place`: the place and the units for other programs (Settings > Weather), one JSON object per call. The same
//! choices as the card's, made by the same [`card::press`]; nothing is kept between two calls, so a search's results come back
//! with their coordinates and one of them is chosen with `place at`.

use crate::card::CardState;
use crate::config::Config;
use crate::openmeteo::Place;
use serde_json::{json, Value};

pub const USAGE: &str =
    "usage: place [auto | timezone | chosen | units metric|us | kp off|always|from [1-9] | search CITY | at LAT LON NAME]";

/// What a call asks for: the card's press and the state it is made in. `None`: only what is so now.
pub fn asked(args: &[String]) -> Result<Option<(String, CardState)>, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let press = |id: &str| Ok(Some((id.to_string(), CardState::default())));
    match words.as_slice() {
        [] => Ok(None),
        ["auto"] => press("mode:auto"),
        ["timezone"] => press("mode:timezone"),
        ["chosen"] => press("mode:manual"),
        ["units", u @ ("metric" | "us")] => press(&format!("units:{u}")),
        ["kp", show @ ("off" | "always" | "from")] => press(&format!("kp:{show}")),
        ["kp", "from", n] if matches!(n.parse(), Ok(1..=9u8)) => press(&format!("kp:from:{n}")),
        ["search", city @ ..] if !city.is_empty() => {
            Ok(Some(("search-go".into(), CardState { query: city.join(" ").chars().take(100).collect(), ..Default::default() })))
        }
        ["at", lat, lon, name @ ..] if !name.is_empty() => {
            let number = |t: &str, most: f64| t.parse::<f64>().ok().filter(|v| v.abs() <= most);
            let (Some(latitude), Some(longitude)) = (number(lat, 90.0), number(lon, 180.0)) else {
                return Err(format!("no such coordinates: {lat} {lon}"));
            };
            let p = Place {
                name: name.join(" ").chars().take(200).collect(),
                latitude,
                longitude,
                country: String::new(),
                admin1: String::new(),
                timezone: String::new(),
            };
            Ok(Some(("pick:0".into(), CardState { results: vec![p], ..Default::default() })))
        }
        _ => Err(USAGE.into()),
    }
}

/// The answer. `failed`: what was asked for could not be done, and `said` is why (in the card's words); the place is then the one
/// that was in use before.
pub fn answer(cfg: Option<&Config>, st: &CardState, failed: bool) -> Value {
    json!({
        "mode": cfg.map(|c| c.mode.as_str()),
        "name": cfg.map(|c| c.name.as_str()),
        "units": cfg.map_or("metric", |c| c.units.as_str()),
        "kp": cfg.map(|c| c.kp).unwrap_or_default(),
        "found_at": cfg.filter(|c| c.mode == "auto" && c.detected_at > 0).map(|c| c.detected_at),
        "chosen": cfg.and_then(|c| c.chosen.as_ref()).map(|c| c.name.as_str()),
        "said": st.status,
        "failed": failed,
        "results": st.results.iter().map(|p| json!({"name": p.label(), "lat": p.latitude, "lon": p.longitude})).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(t: &str) -> Result<Option<(String, CardState)>, String> {
        asked(&t.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn each_word_is_a_press_of_the_card() {
        assert_eq!(call(""), Ok(None));
        for (t, id) in [
            ("auto", "mode:auto"),
            ("timezone", "mode:timezone"),
            ("chosen", "mode:manual"),
            ("units us", "units:us"),
            ("kp from", "kp:from"),
            ("kp from 6", "kp:from:6"),
        ] {
            assert_eq!(call(t).unwrap().unwrap().0, id);
        }
        let (id, st) = call("search New York").unwrap().unwrap();
        assert_eq!((id.as_str(), st.query.as_str()), ("search-go", "New York"));
        let (id, st) = call("at 40.71 -74.01 New York, United States").unwrap().unwrap();
        assert_eq!((id.as_str(), st.results[0].label().as_str()), ("pick:0", "New York, United States"));
    }

    #[test]
    fn anything_else_is_refused() {
        for t in [
            "automatic",
            "units",
            "units kelvin",
            "kp",
            "kp 5",
            "kp from 0",
            "kp from 10",
            "search",
            "at 1 2",
            "at 91 0 Nowhere",
            "at x 0 Nowhere",
            "at NaN 0 Nowhere",
            "at 0 181 Nowhere",
        ] {
            assert!(call(t).is_err(), "{t}");
        }
    }
}
