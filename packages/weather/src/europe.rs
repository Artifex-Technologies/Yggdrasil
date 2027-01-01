//! The warnings of Germany (Deutscher Wetterdienst) and Austria (GeoSphere Austria): each service's address for one point, and what its
//! answer says. Both give their times in UTC.

use crate::warnings::{flat, level, moment, Level, Service, Warning};
use serde_json::Value;

/// The municipality that has the point in it, latitude first: with the longitude first the answer is an empty list and no error.
/// Without `propertyName` the outline comes as well.
pub fn url_germany(lat: f64, lon: f64) -> String {
    format!(
        "https://maps.dwd.de/geoserver/dwd/ows?service=WFS&version=2.0.0&request=GetFeature&typeName=dwd:Warnungen_Gemeinden\
         &outputFormat=application/json&count=50\
         &propertyName=EVENT,STATUS,MSGTYPE,RESPONSETYPE,URGENCY,SEVERITY,CERTAINTY,ONSET,EXPIRES,DESCRIPTION\
         &CQL_FILTER=INTERSECTS(THE_GEOM,POINT({lat}%20{lon}))"
    )
}

pub fn url_austria(lat: f64, lon: f64) -> String {
    format!("https://warnungen.zamg.at/wsapp/api/getWarningsForCoords?lon={lon}&lat={lat}&lang=en")
}

/// In German only, its names in capitals ("STARKER SCHNEEFALL").
pub fn read_germany(f: &Value) -> Option<Warning> {
    let p = &f["properties"];
    let s = |k: &str| p[k].as_str().unwrap_or_default();
    let off = s("MSGTYPE") == "Cancel" || s("RESPONSETYPE") == "AllClear";
    if s("STATUS") != "Actual" || off || s("EVENT").starts_with("TEST") {
        return None;
    }
    Some(Warning {
        key: s("EVENT").to_string(),
        name: s("EVENT").to_string(),
        level: level(s("SEVERITY")),
        // "Future" is its advance notice (VORABINFORMATION)
        expected: s("URGENCY") != "Future" && s("CERTAINTY") != "Possible",
        from: moment(s("ONSET"))?.0,
        until: moment(s("EXPIRES")).map(|m| m.0),
        what: flat(s("DESCRIPTION")),
        by: Service::Germany,
        offset: None,
    })
}

/// "Yellow Storm Warning from Fri, 2027-01-01 to Sat, 2027-01-02" is one's name and its days.
pub fn read_austria(w: &Value) -> Option<Warning> {
    let p = &w["properties"];
    let raw = &p["rawinfo"];
    let s = |k: &str| p[k].as_str().unwrap_or_default();
    // seconds since 1970, in this century
    let time = |k: &str| raw[k].as_str()?.parse::<i64>().ok().filter(|t| (946_684_800..4_102_444_800).contains(t));
    let text = [s("auswirkungen"), s("meteotext")].into_iter().find(|t| !t.trim().is_empty()).unwrap_or_default();
    Some(Warning {
        key: format!("Austria {}", raw["wtype"].as_i64()?),
        name: s("text").split(" from ").next().unwrap_or_default().to_string(),
        level: match raw["wlevel"].as_i64()? {
            1 => Level::Moderate,
            2 => Level::Severe,
            3 => Level::Extreme,
            _ => return None,
        },
        expected: true,
        from: time("start")?,
        until: time("end"),
        what: flat(&text.lines().map(|l| l.trim_start_matches("* ")).collect::<Vec<_>>().join(" ")),
        by: Service::Austria,
        offset: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warnings::{add, fetch, parse, services, Clock, Told};
    use serde_json::json;

    /// Real answers of 2027-01-01 (tests/fixtures/SOURCES.md).
    const GERMANY: &str = include_str!("../tests/fixtures/warnings-germany.json");
    const AUSTRIA: &str = include_str!("../tests/fixtures/warnings-austria.json");
    /// Places in the two, and the winter's hour ahead of UTC that they share.
    const RHOEN: (f64, f64) = (50.55, 9.97);
    const VIENNA: (f64, f64) = (48.2082, 16.3738);
    const CLOCK: Clock = Clock { offset: Some(3600), h24: true };

    fn at(t: &str) -> i64 {
        moment(t).unwrap().0
    }

    fn now() -> i64 {
        at("2027-01-01T12:00:00Z")
    }

    /// What is in force at a place when its service answers this.
    fn warned((lat, lon): (f64, f64), now: i64, answer: &str) -> Vec<Warning> {
        fetch(lat, lon, now, &|_| Ok(answer.to_string())).unwrap()
    }

    fn named<'a>(all: &'a [Warning], name: &str) -> &'a Warning {
        all.iter().find(|w| w.name == name).unwrap_or_else(|| panic!("no {name} in {all:?}"))
    }

    fn told<'a>(told: &mut Told, all: &'a [Warning], now: i64) -> Vec<&'a str> {
        told.new_ones(all, now).iter().map(|w| w.name.as_str()).collect()
    }

    #[test]
    fn each_is_asked_for_its_own_country_with_two_decimals() {
        assert_eq!(services(VIENNA.0, VIENNA.1), [Service::Austria]);
        assert_eq!(
            Service::Austria.url(VIENNA.0, VIENNA.1),
            "https://warnungen.zamg.at/wsapp/api/getWarningsForCoords?lon=16.37&lat=48.21&lang=en"
        );
        assert_eq!(services(50.1109, 8.6821), [Service::Germany]);
        let asked = Service::Germany.url(50.1109, 8.6821);
        assert!(asked.ends_with("&CQL_FILTER=INTERSECTS(THE_GEOM,POINT(50.11%208.68))") && !asked.contains([' ', '\n']), "{asked}");
        // and one that is silent or refuses is not followed by another
        let asked = std::cell::Cell::new(0);
        for why in ["timeout: global", "http status: 400", "http status: 404"] {
            let silent = |_: &str| {
                asked.set(asked.get() + 1);
                Err(why.to_string())
            };
            assert_eq!(fetch(VIENNA.0, VIENNA.1, now(), &silent), None, "{why}: no answer is not `no warnings`");
        }
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn the_german_answer_is_read() {
        let all = warned(RHOEN, now(), GERMANY);
        let names: Vec<&str> = all.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(
            names[..3],
            ["STARKER SCHNEEFALL", "STURMB\u{d6}EN", "SCHWERE STURMB\u{d6}EN"],
            "the most serious first, then the sooner"
        );
        let snow = &all[0];
        assert_eq!((snow.level, snow.expected, snow.offset), (Level::Severe, true, None));
        assert_eq!((snow.from, snow.until), (at("2027-01-01T14:00:00Z"), Some(at("2027-01-02T08:00:00Z"))));
        // from 9 to 14 o'clock, and again from 14 to 5: one
        assert_eq!(names.iter().filter(|n| **n == "WINDB\u{d6}EN").count(), 1);
        let wind = named(&all, "WINDB\u{d6}EN");
        assert_eq!((wind.level, wind.from, wind.until), (Level::Minor, at("2027-01-01T09:00:00Z"), Some(at("2027-01-02T05:00:00Z"))));

        let mut known = Told::default();
        assert_eq!(told(&mut known, &all, now()), ["STARKER SCHNEEFALL"]);
        assert!(told(&mut known, &all, now() + 600).is_empty());
        let (_, text) = snow.told(now(), CLOCK);
        assert_eq!(
            text,
            "From 15:00 to Sat 09:00. Es tritt im Warnzeitraum oberhalb 600 m starker Schneefall mit Mengen zwischen 10 cm und 20 cm auf. \
             In Staulagen werden Mengen bis 30 cm erreicht. Verbreitet wird es glatt. Deutscher Wetterdienst"
        );
        // made longer or called off
        let longer = warned(RHOEN, now(), &GERMANY.replace("2027-01-02T08:00:00Z", "2027-01-02T20:00:00Z"));
        assert!(told(&mut known, &longer, now() + 1200).is_empty() && longer[0].until == Some(at("2027-01-02T20:00:00Z")));
        for off in [("\"Prepare\"", "\"AllClear\""), ("\"Alert\"", "\"Cancel\""), ("\"Actual\"", "\"Test\""), ("STARKER", "TEST-STARKER")] {
            let left = warned(RHOEN, now(), &GERMANY.replace(off.0, off.1));
            assert!(left.iter().all(|w| w.level < Level::Severe), "{off:?}");
        }
        // the advance notice stays on the card, like an American watch
        let notice = GERMANY.replace("\"Immediate\"", "\"Future\"").replace("STARKER", "VORABINFORMATION STARKER");
        let all = warned(RHOEN, now(), &notice);
        assert_eq!(all[0].level, Level::Severe);
        assert!(told(&mut Told::default(), &all, now()).is_empty());
        assert_eq!(warned(RHOEN, now(), r#"{"type":"FeatureCollection","features":[],"totalFeatures":0}"#), []);
    }

    #[test]
    fn the_austrian_answer_is_read() {
        let all = warned(VIENNA, now(), AUSTRIA);
        let storm = named(&all, "Yellow Storm Warning");
        assert_eq!((all.len(), storm.level, storm.expected), (1, Level::Moderate, true));
        assert_eq!((storm.from, storm.until), (at("2027-01-01T17:00:00Z"), Some(at("2027-01-02T04:00:00Z"))));
        assert!(storm.what.starts_with("Caution! Wind speeds exceeding 70 km/hr are anticipated."), "{}", storm.what);
        assert!(told(&mut Told::default(), &all, now()).is_empty());
        let red = AUSTRIA.replace("\"wlevel\": 1", "\"wlevel\": 3").replace("Yellow", "Red");
        let all = warned(VIENNA, now(), &red);
        assert_eq!((all[0].level, told(&mut Told::default(), &all, now())), (Level::Extreme, vec!["Red Storm Warning"]));
        for (a, b) in [("\"wlevel\": 1", "\"wlevel\": 0"), ("1798822800", "99999999999999999"), ("\"1798822800\"", "null")] {
            assert_eq!(warned(VIENNA, now(), &AUSTRIA.replace(a, b)), [], "{b}");
        }
    }

    #[test]
    fn a_worse_one_that_is_still_to_come_does_not_hide_the_one_in_force() {
        // yellow from 17:00 UTC on, orange from 20:00 on
        let (mut both, orange): (Value, Value) = (
            serde_json::from_str(AUSTRIA).unwrap(),
            serde_json::from_str(
                &AUSTRIA.replace("\"wlevel\": 1", "\"wlevel\": 2").replace("Yellow", "Orange").replace("1798822800", "1798833600"),
            )
            .unwrap(),
        );
        let later = orange["properties"]["warnings"][0].clone();
        both["properties"]["warnings"].as_array_mut().unwrap().push(later);
        let names = |now: &str| warned(VIENNA, at(now), &both.to_string()).into_iter().map(|w| w.name).collect::<Vec<_>>();
        assert_eq!(names("2027-01-01T18:00:00Z"), ["Orange Storm Warning", "Yellow Storm Warning"]);
        assert_eq!(names("2027-01-01T20:00:00Z"), ["Orange Storm Warning"]);
    }

    #[test]
    fn a_second_storm_on_the_same_day_is_told_of_as_well() {
        // (severe thunderstorms are warned of for an hour or so at a time, always under the same name)
        let storm = |from: &str, to: &str| {
            let one = GERMANY.replace("2027-01-01T14:00:00Z", from).replace("2027-01-02T08:00:00Z", to);
            warned(RHOEN, at(from), &one).into_iter().filter(|w| w.level == Level::Severe).collect::<Vec<_>>()
        };
        let (first, second) =
            (storm("2027-01-01T14:10:00Z", "2027-01-01T15:00:00Z"), storm("2027-01-01T16:30:00Z", "2027-01-01T17:30:00Z"));
        let mut known = Told::default();
        assert_eq!(told(&mut known, &first, first[0].from), ["STARKER SCHNEEFALL"]);
        assert_eq!(told(&mut known, &second, second[0].from - 300), ["STARKER SCHNEEFALL"]);
        assert!(told(&mut known, &second, second[0].from + 300).is_empty());
        // both known of at once: each once
        let both = [first[0].clone(), second[0].clone()];
        let mut known = Told::default();
        assert_eq!(told(&mut known, &both, now()).len(), 2);
        assert!(told(&mut known, &both, now() + 600).is_empty());
        // the worse one first: the later one does not make it new again, and is itself told of when it gets worse
        let (worst, mut later) = (Warning { level: Level::Extreme, ..first[0].clone() }, second[0].clone());
        let mut known = Told::default();
        assert_eq!(told(&mut known, &[worst.clone(), later.clone()], now()).len(), 2);
        assert!(told(&mut known, &[worst.clone(), later.clone()], now() + 600).is_empty());
        later.level = Level::Extreme;
        assert_eq!(known.new_ones(&[worst, later.clone()], now() + 1200), [&later]);
        // what an older version wrote is still read, and not told of again
        let mut known: Told = serde_json::from_str(&format!("{{\"STARKER SCHNEEFALL\":[\"Severe\",{}]}}", now())).unwrap();
        assert!(told(&mut known, &first, now() + 600).is_empty());
        assert_eq!(told(&mut known, &second, now() + 1200).len(), 1);
    }

    #[test]
    fn what_comes_from_a_service_stays_a_text_of_some_length() {
        let bad = "\\u001b[31m\\u202eWIND\\u0007 <b>&\\nX".to_string() + &" YY".repeat(200);
        let all = warned(RHOEN, now(), &GERMANY.replace("STARKER SCHNEEFALL", &bad));
        assert!(all[0].name.starts_with("[31mWIND <b>& X YY YY") && all[0].name.chars().count() <= 81, "{:?}", all[0].name);
        let mut card = json!({"lines": []});
        add(&mut card, &all, now(), CLOCK);
        assert!(card["lines"][0]["title"].as_str().unwrap().chars().count() <= 33);
        let one = |i: usize| {
            format!("{{\"properties\":{{\"STATUS\":\"Actual\",\"EVENT\":\"E{i}\",\"SEVERITY\":\"Severe\",\"ONSET\":\"2027-01-01T14:00:00Z\"}}}}")
        };
        let many = format!("{{\"features\":[{}]}}", (0..3000).map(one).collect::<Vec<_>>().join(","));
        assert_eq!(warned(RHOEN, now(), &many).len(), 50);
        let long = format!("{{\"features\":[],\"x\":\"{}\"}}", "x".repeat(1 << 20));
        for by in [Service::Germany, Service::Austria] {
            for t in ["", "[]", "{}", "<html>", r#"{"features": 3, "properties": 3}"#, &long] {
                assert_eq!(parse(by, t), None);
            }
            let odd = r#"{"features":[null,{},{"when":[],"properties":{"STATUS":"Actual","status":"Actual","ONSET":"\u00e9"}}],"properties":{"warnings":[null,7,{"properties":{"rawinfo":{"wtype":1,"wlevel":"2"}}}]}}"#;
            assert_eq!(parse(by, odd), Some(vec![]));
        }
    }

    #[test]
    fn the_card_names_who_warns_and_the_licence() {
        for (place, answer, by) in [(RHOEN, GERMANY, "Deutscher Wetterdienst"), (VIENNA, AUSTRIA, "GeoSphere Austria")] {
            let mut card = json!({"text": "3", "icon": "sun", "state": "ok", "help": "From Open-Meteo.", "lines": [{"title": "Now"}]});
            add(&mut card, &warned(place, now(), answer), now(), CLOCK);
            assert_eq!(card["help"], format!("From Open-Meteo. Warnings: {by} (CC BY 4.0, shortened)."));
        }
        // severe snow from 15:00 on: the sign comes when it has begun
        let mut card = json!({"icon": "sun", "state": "ok"});
        let all = warned(RHOEN, now(), GERMANY);
        add(&mut card, &all, now(), CLOCK);
        assert_eq!((card["icon"].as_str(), card["lines"][0]["title"].as_str()), (Some("sun"), Some("STARKER SCHNEEFALL")));
        assert_eq!((card["lines"][0]["value"].as_str(), card["lines"][0]["alert"].as_bool()), (Some("from 15:00"), Some(true)));
        add(&mut card, &all, all[0].from, CLOCK);
        assert_eq!((card["icon"].as_str(), card["state"].as_str()), (Some("weather-severe-alert-symbolic"), Some("warn")));
    }
}
