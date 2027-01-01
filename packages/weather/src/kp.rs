//! The Kp index: how disturbed the Earth's magnetic field is, from 0 to 9, worldwide. The higher it is, the farther from the poles
//! the northern and southern lights reach. NOAA's Space Weather Prediction Center (US government, public domain) publishes it in
//! steps of three hours, measured and forecast for three days, in one small file that is the same for everybody: it learns no place.
//! It is asked only while the person has it on (Settings > Weather, or `yggdrasil-weather place kp ...`).

use crate::timeutil::{format_local, parse_local};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const URL: &str = "https://services.swpc.noaa.gov/products/noaa-planetary-k-index-forecast.json";
const STEP_S: i64 = 3 * 3600;
/// A minor storm: where the switch "from a level" starts.
pub const STORM: u8 = 5;

/// When the top bar shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    #[default]
    Off,
    Always,
    /// only from `Choice::from` on
    From,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default)]
    pub show: Show,
    /// 1 to 9; kept while something else is chosen
    #[serde(default = "storm")]
    pub from: u8,
}

fn storm() -> u8 {
    STORM
}

impl Default for Choice {
    fn default() -> Self {
        Choice { show: Show::Off, from: STORM }
    }
}

/// Three hours and their index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub start: i64,
    pub kp: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// Now, as a whole number (4.67 is "5 minus" and counts as 5, as in NOAA's storm levels).
    pub now: u8,
    /// The highest of the 24 hours after these three, when it is higher than now.
    pub peak: Option<Step>,
}

/// NOAA's file: a list of `{"time_tag": "2026-12-30T21:00:00", "kp": 5.33, ...}` in UTC. Steps it cannot read are left out.
pub fn parse(text: &str) -> Vec<Step> {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let mut steps: Vec<Step> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let kp = s["kp"].as_f64().filter(|k| (0.0..=9.0).contains(k))?;
            Some(Step { start: parse_local(s["time_tag"].as_str()?.get(..16)?, 0)?, kp })
        })
        .collect();
    steps.sort_by_key(|s| s.start);
    steps
}

pub fn whole(kp: f64) -> u8 {
    kp.round().clamp(0.0, 9.0) as u8
}

/// What it is now and what is coming; None when the file has nothing for now.
pub fn reading(steps: &[Step], now: i64) -> Option<Reading> {
    let at = steps.iter().find(|s| (s.start..s.start + STEP_S).contains(&now))?;
    let coming = steps.iter().filter(|s| s.start > at.start && s.start < now + 24 * 3600);
    // (the first of equal ones)
    let peak = coming.copied().reduce(|a, b| if whole(b.kp) > whole(a.kp) { b } else { a });
    Some(Reading { now: whole(at.kp), peak: peak.filter(|p| whole(p.kp) > whole(at.kp)) })
}

/// The level in words, NOAA's for the storms.
pub fn words(kp: u8) -> &'static str {
    match kp {
        0..=2 => "quiet",
        3 => "a little unsettled",
        4 => "active",
        5 => "minor storm (G1)",
        6 => "moderate storm (G2)",
        7 => "strong storm (G3)",
        8 => "severe storm (G4)",
        _ => "extreme storm (G5)",
    }
}

/// Puts it into the panel's answer: right of the weather in the pill when it is to be shown there, and on the card.
pub fn add(v: &mut Value, choice: Choice, r: Reading, utc_offset_s: i64) {
    let shown = match choice.show {
        Show::Off => return,
        Show::Always => true,
        Show::From => r.now >= choice.from,
    };
    if shown {
        let text = v["text"].as_str().unwrap_or_default();
        let dot = if text.is_empty() { "" } else { " \u{00B7} " };
        v["text"] = json!(format!("{text}{dot}Kp {}", r.now));
    }
    let mut lines = vec![json!({"title": "Kp index", "value": r.now.to_string(), "note": words(r.now)})];
    if let Some(p) = r.peak {
        let (kp, at) = (whole(p.kp), format_local(p.start, utc_offset_s));
        lines.push(json!({"title": "Highest in 24 hours", "value": kp.to_string(), "note": format!("{}, from {}", words(kp), at.get(11..).unwrap_or_default())}));
    }
    match v["lines"].as_array_mut() {
        // the place stays last
        Some(l) => {
            let end = l.len().saturating_sub(1);
            l.splice(end..end, lines);
        }
        None => v["lines"] = json!(lines),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NOAA's own file of 2026-12-30, its last 26 steps.
    const FILE: &str = include_str!("../tests/fixtures/kp.json");

    fn at(t: &str) -> i64 {
        parse_local(t, 0).unwrap()
    }

    fn pill(choice: Choice, r: Reading) -> Value {
        let mut v = json!({"text": "72\u{00B0}", "lines": [{"title": "Now"}, {"title": "Location"}]});
        add(&mut v, choice, r, -7 * 3600);
        v
    }

    #[test]
    fn noaas_file_is_read() {
        let steps = parse(FILE);
        assert_eq!(steps.len(), 26);
        let r = reading(&steps, at("2026-12-30T17:27")).unwrap();
        assert_eq!((r.now, r.peak), (3, Some(Step { start: at("2026-12-30T21:00"), kp: 5.33 })));
        // at the peak itself nothing higher is coming
        assert_eq!(reading(&steps, at("2026-12-30T21:00")).unwrap(), Reading { now: 5, peak: None });
        assert_eq!(reading(&steps, at("2026-12-01T00:00")), None, "before the file");
        assert_eq!(reading(&steps, at("2027-01-02T03:00")), None, "after it");
    }

    #[test]
    fn a_spoiled_file_is_no_reading() {
        for t in ["", "[]", "{}", "[1, null]", r#"[{"time_tag":"2026","kp":3}]"#, r#"[{"time_tag":"2026-12-30T15:00:00","kp":"x"}]"#] {
            assert!(parse(t).is_empty(), "{t}");
        }
        assert!(parse(r#"[{"time_tag":"2026-12-30T15:00:00","kp":99}]"#).is_empty(), "there is nothing above 9");
    }

    #[test]
    fn the_pill_shows_it_always_or_from_the_level() {
        let choice = |show, from| Choice { show, from };
        let r = Reading { now: 5, peak: None };
        assert_eq!(pill(choice(Show::Always, 9), r)["text"], "72\u{00B0} \u{00B7} Kp 5");
        assert_eq!(pill(choice(Show::From, 5), r)["text"], "72\u{00B0} \u{00B7} Kp 5");
        let below = pill(choice(Show::From, 6), r);
        assert_eq!(below["text"], "72\u{00B0}");
        assert_eq!(below["lines"][1]["title"], "Kp index", "the card has it all the same: {below}");
        assert_eq!(below["lines"][2]["title"], "Location");
        let off = pill(choice(Show::Off, 1), r);
        assert_eq!((off["text"].as_str(), off["lines"].as_array().unwrap().len()), (Some("72\u{00B0}"), 2));
    }

    #[test]
    fn what_is_coming_is_told_in_the_places_time() {
        let v =
            pill(Choice { show: Show::Always, from: 5 }, Reading { now: 3, peak: Some(Step { start: at("2026-12-30T21:00"), kp: 5.33 }) });
        assert_eq!((v["lines"][2]["value"].as_str(), v["lines"][2]["note"].as_str()), (Some("5"), Some("minor storm (G1), from 14:00")));
    }

    #[test]
    fn without_weather_it_stands_alone() {
        let mut v = json!({"text": "", "icon": "x"});
        add(&mut v, Choice { show: Show::Always, from: 5 }, Reading { now: 4, peak: None }, 0);
        assert_eq!((v["text"].as_str(), v["lines"][0]["note"].as_str()), (Some("Kp 4"), Some("active")));
    }
}
