//! Official weather warnings for the place in use: the National Weather Service's in the United States, Environment Canada's in
//! Canada. Both answer for one point, need no key and no account, and get the place rounded to two decimals like the other services.
//! Elsewhere nobody is asked. The card lists what is in force or coming; what is severe or extreme and not merely possible is told
//! once as a notification (`yggdrasil-weather warnings`, every 10 minutes beside the rain watch).

use crate::timeutil::{civil_from_days, format_local, parse_local};
use geolocate::round2;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The panel's card shows so many; the most serious first.
const ON_CARD: usize = 3;
/// A warning without a number of its own that was gone for so long is a new one.
const GONE_S: i64 = 6 * 3600;

/// Where the warnings go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    Off,
    /// on the card alone
    Card,
    #[default]
    Notify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    Minor,
    Moderate,
    Severe,
    Extreme,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Us,
    Canada,
}

impl Service {
    pub fn name(self) -> &'static str {
        match self {
            Service::Us => "National Weather Service",
            Service::Canada => "Environment Canada",
        }
    }

    pub fn url(self, lat: f64, lon: f64) -> String {
        let (lat, lon) = (round2(lat), round2(lon));
        match self {
            Service::Us => format!("https://api.weather.gov/alerts/active?status=actual&point={lat},{lon}"),
            // (an area of no size: every outline that has the point in it)
            Service::Canada => {
                format!("https://api.weather.gc.ca/collections/weather-alerts/items?f=json&limit=50&bbox={lon},{lat},{lon},{lat}")
            }
        }
    }
}

/// Whose place this can be, the likelier first. Only along the border from the Great Lakes east, about Vancouver Island and beside
/// Alaska's south are there two: the second is asked when the first says that the place is not its own.
pub fn services(lat: f64, lon: f64) -> &'static [Service] {
    use Service::{Canada, Us};
    let within = |a: f64, b: f64, c: f64, d: f64| (a..=b).contains(&lat) && (c..=d).contains(&lon);
    let islands = within(18.5, 29.0, -179.0, -154.0)
        || within(17.4, 18.8, -68.0, -64.4)
        || within(13.0, 21.0, 144.0, 147.0)
        || within(-15.0, -10.5, -172.0, -168.0);
    if islands || within(51.0, 72.0, -180.0, -141.0) || within(51.0, 54.0, 172.0, 180.0) {
        &[Us]
    } else if within(54.4, 60.4, -141.0, -129.9) || within(48.2, 49.01, -125.0, -122.7) || within(41.6, 49.4, -95.2, -66.9) {
        &[Us, Canada]
    } else if within(24.3, 49.01, -125.0, -66.9) {
        &[Us]
    } else if within(43.3, 84.0, -141.0, -52.0) {
        &[Canada]
    } else {
        &[]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    /// what stays the same while it is changed and made longer
    pub key: String,
    pub name: String,
    pub level: Level,
    /// It has begun or is expected. A watch, for what is only possible in some days, is not.
    pub expected: bool,
    pub from: i64,
    pub until: Option<i64>,
    /// What is coming, in the service's own words.
    pub what: String,
    pub by: Service,
    /// The place's time, where the service gives it.
    pub offset: Option<i64>,
}

/// "2026-12-30T19:00:00-08:00", "...Z" or "....000Z": the moment, and the offset where it is a place's own.
fn moment(t: &str) -> Option<(i64, Option<i64>)> {
    let (day, rest) = (t.get(..16)?, t.get(16..)?);
    let zone = rest.trim_start_matches(|c: char| c == ':' || c == '.' || c.is_ascii_digit());
    if zone == "Z" {
        return Some((parse_local(day, 0)?, None));
    }
    let sign = match zone.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let (h, m) = zone.get(1..)?.split_once(':')?;
    let offset = sign * (h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60);
    Some((parse_local(day, offset)?, Some(offset)))
}

/// One paragraph on one line.
fn flat(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a text of the National Weather Service says is coming: its part "WHAT" or "HAZARD", else the first paragraph with a sentence.
fn what_us(text: &str) -> String {
    let parts = || text.split("\n\n").map(flat);
    let named = |head: &str| parts().find_map(|p| p.trim_start_matches("* ").strip_prefix(head).map(str::to_string));
    let sentence = || parts().find(|p| !p.starts_with(['.', '*']) && p.ends_with('.'));
    named("WHAT...").or_else(|| named("HAZARD...")).or_else(sentence).unwrap_or_default()
}

fn read_us(p: &Value) -> Option<Warning> {
    let s = |k: &str| p[k].as_str().unwrap_or_default();
    if s("status") != "Actual" || s("messageType") == "Cancel" {
        return None;
    }
    let (from, offset) = moment(s("onset")).or_else(|| moment(s("sent")))?;
    // ("expires" is only when this text is replaced: the end of the event is "ends", and it can be open)
    let until = moment(s("ends")).map(|m| m.0);
    // "/O.CON.KSEW.FL.W.0045.000000T0000Z-261231T0600Z/": the office, what it is and its number stay for all of the event
    let number = p["parameters"]["VTEC"][0].as_str().map(|v| v.split('.').skip(2).take(4).collect::<Vec<_>>().join("."));
    Some(Warning {
        key: number.filter(|n| n.split('.').count() == 4).unwrap_or_else(|| s("event").to_string()),
        name: s("event").to_string(),
        level: match s("severity") {
            "Extreme" => Level::Extreme,
            "Severe" => Level::Severe,
            "Minor" => Level::Minor,
            _ => Level::Moderate,
        },
        expected: s("urgency") != "Future" && s("certainty") != "Possible",
        from,
        until,
        what: what_us(s("description")),
        by: Service::Us,
        offset,
    })
}

fn read_canada(p: &Value) -> Option<Warning> {
    let s = |k: &str| p[k].as_str().unwrap_or_default();
    if s("status_en") == "ended" {
        return None;
    }
    let mut name = s("alert_name_en").to_string();
    name.get_mut(..1)?.make_ascii_uppercase();
    let kind = s("alert_type");
    Some(Warning {
        key: name.clone(),
        name,
        // yellow, orange and red are its own scale; a yellow warning is still a warning
        level: match (s("risk_colour_en"), kind) {
            ("red", _) => Level::Extreme,
            ("orange", _) | (_, "warning") => Level::Severe,
            (_, "statement") => Level::Minor,
            _ => Level::Moderate,
        },
        expected: kind != "watch",
        from: moment(s("validity_datetime")).or_else(|| moment(s("publication_datetime")))?.0,
        until: moment(s("event_end_datetime")).map(|m| m.0),
        what: s("alert_text_en").split("\n\n").map(flat).find(|p| !p.is_empty()).unwrap_or_default(),
        by: Service::Canada,
        offset: None,
    })
}

/// A service's answer; None when it is none. What it cannot read of it is left out.
pub fn parse(by: Service, text: &str) -> Option<Vec<Warning>> {
    let v: Value = serde_json::from_str(text).ok()?;
    let read = match by {
        Service::Us => read_us,
        Service::Canada => read_canada,
    };
    Some(v["features"].as_array()?.iter().filter_map(|f| read(&f["properties"])).filter(|w| !w.name.is_empty()).collect())
}

/// The warnings for a place that are not over, the most serious first. None: nobody could be asked, or there is nobody to ask.
pub fn fetch(lat: f64, lon: f64, now: i64, get: &dyn Fn(&str) -> Result<String, String>) -> Option<Vec<Warning>> {
    for by in services(lat, lon) {
        match get(&by.url(lat, lon)) {
            Ok(t) => return Some(in_force(parse(*by, &t)?, now)),
            // "400 Bad Request": a place outside of the United States
            Err(e) if e.contains("400") => {}
            Err(_) => return None,
        }
    }
    None
}

fn in_force(all: Vec<Warning>, now: i64) -> Vec<Warning> {
    let mut out: Vec<Warning> = vec![];
    for w in all.into_iter().filter(|w| w.until.is_none_or(|u| u > now)) {
        // the same for two areas that both have the place in them
        match out.iter_mut().find(|o| o.key == w.key) {
            Some(o) if w.level > o.level => *o = w,
            Some(_) => {}
            None => out.push(w),
        }
    }
    out.sort_by_key(|w| (std::cmp::Reverse(w.level), w.from));
    out
}

/// How a time is written: the place's offset (None: not known, and no time is said), and the clock.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub offset: Option<i64>,
    pub h24: bool,
}

impl Clock {
    /// "18:45" or "6:45 PM", with the day's name when it is not today.
    pub fn say(self, t: i64, now: i64) -> Option<String> {
        let offset = self.offset?;
        let text = format_local(t, offset);
        let (h, m) = (text[11..13].parse::<u32>().unwrap_or(0), &text[14..16]);
        let time = match (self.h24, h % 12) {
            (true, _) => format!("{h:02}:{m}"),
            (false, h12) => format!("{}:{m} {}", if h12 == 0 { 12 } else { h12 }, if h < 12 { "AM" } else { "PM" }),
        };
        let day = |t: i64| (t + offset).div_euclid(86_400);
        Some(match day(t) - day(now) {
            0 => time,
            1..=6 => format!("{} {time}", ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][day(t).rem_euclid(7) as usize]),
            _ => {
                let (_, month, d) = civil_from_days(day(t));
                const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
                format!("{} {d} {time}", MONTHS[month as usize - 1])
            }
        })
    }
}

impl Warning {
    fn begun(&self, now: i64) -> bool {
        self.from <= now
    }

    /// "until 18:45", "from Fri 21:00"; nothing when its end is open.
    fn short(&self, now: i64, clock: Clock) -> String {
        let from = clock.say(self.from, now).filter(|_| !self.begun(now)).map(|t| format!("from {t}"));
        from.or_else(|| Some(format!("until {}", clock.say(self.until?, now)?))).unwrap_or_default()
    }

    fn clock(&self, clock: Clock) -> Clock {
        Clock { offset: self.offset.or(clock.offset), ..clock }
    }

    /// The notification: its title and its text.
    pub fn told(&self, now: i64, clock: Clock) -> (String, String) {
        let clock = self.clock(clock);
        let from = clock.say(self.from, now).filter(|_| !self.begun(now));
        let when = match (from, self.until.and_then(|u| clock.say(u, now))) {
            (Some(from), Some(until)) => format!("From {from} to {until}. "),
            (Some(from), None) => format!("From {from}. "),
            (None, Some(until)) => format!("Until {until}. "),
            (None, None) => String::new(),
        };
        let what = cut(&self.what, 220);
        let dot = if what.is_empty() || what.ends_with(['.', '!', '\u{2026}']) { "" } else { "." };
        (self.name.clone(), format!("{when}{what}{dot} {}", self.by.name()).trim_start().to_string())
    }
}

/// At most `most` characters, whole sentences when there is one, else whole words.
fn cut(t: &str, most: usize) -> String {
    if t.chars().count() <= most {
        return t.to_string();
    }
    let head: String = t.chars().take(most).collect();
    match head.rfind(". ") {
        Some(i) => head[..=i].to_string(),
        None => {
            let words = head.rfind(' ').map_or(head.as_str(), |i| &head[..i]);
            format!("{}\u{2026}", words.trim_end_matches([',', ';', ':']))
        }
    }
}

/// Puts them into the panel's answer: first on the card, and as the pill's sign and color while one is in force that is severe.
pub fn add(v: &mut Value, all: &[Warning], now: i64, clock: Clock) {
    if all.is_empty() {
        return;
    }
    let mut lines: Vec<Value> = all
        .iter()
        .take(ON_CARD)
        .map(|w| {
            let value = w.short(now, w.clock(clock));
            json!({"title": w.name, "value": value, "note": cut(&w.what, 80), "alert": w.level >= Level::Severe && w.expected})
        })
        .collect();
    if all.len() > ON_CARD {
        lines.push(json!({"title": format!("and {} more", all.len() - ON_CARD), "value": ""}));
    }
    let now_severe = all.iter().filter(|w| w.begun(now) && w.expected).map(|w| w.level).max();
    if now_severe >= Some(Level::Severe) {
        v["icon"] = json!("weather-severe-alert-symbolic");
        v["state"] = json!(if now_severe == Some(Level::Extreme) { "alert" } else { "warn" });
    }
    match v["lines"].as_array_mut() {
        Some(l) => drop(l.splice(0..0, lines)),
        None => v["lines"] = json!(lines),
    }
}

/// What was told: each warning's level, and when it was last seen in force.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Told(BTreeMap<String, (Level, i64)>);

impl Told {
    /// Those to tell of now: severe or extreme, expected, and new or worse than what was told. Notes them.
    pub fn new_ones<'a>(&mut self, all: &'a [Warning], now: i64) -> Vec<&'a Warning> {
        self.0.retain(|_, (_, seen)| (now - GONE_S..=now + 3600).contains(seen));
        let mut out = vec![];
        for w in all.iter().filter(|w| w.level >= Level::Severe && w.expected) {
            let known = self.0.get(&w.key).copied();
            if known.is_none_or(|(level, _)| w.level > level) {
                out.push(w);
            }
            // (written again only once an hour: this runs every ten minutes, for days)
            match known {
                Some((level, seen)) if w.level <= level && now - seen < 3600 => {}
                _ => drop(self.0.insert(w.key.clone(), (known.map_or(w.level, |k| k.0.max(w.level)), now))),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real answers of 2026-12-30, about 20:00 UTC: warnings of several places in one file.
    const US: &str = include_str!("../tests/fixtures/warnings-us.json");
    const CANADA: &str = include_str!("../tests/fixtures/warnings-canada.json");
    const CLOCK: Clock = Clock { offset: Some(-8 * 3600), h24: true };

    fn at(t: &str) -> i64 {
        moment(t).unwrap().0
    }

    fn now() -> i64 {
        at("2026-12-30T20:00:00Z")
    }

    fn us() -> Vec<Warning> {
        in_force(parse(Service::Us, US).unwrap(), now())
    }

    fn named<'a>(all: &'a [Warning], name: &str) -> &'a Warning {
        all.iter().find(|w| w.name == name).unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn moments() {
        assert_eq!(moment("2026-12-30T19:00:00-08:00"), Some((1798686000, Some(-8 * 3600))));
        assert_eq!(moment("2026-12-31T03:00:00Z"), Some((1798686000, None)));
        assert_eq!(moment("2026-12-31T03:00:00.632Z"), Some((1798686000, None)));
        for t in ["", "2026-12-31", "2026-12-31T03:00:00", "2026-12-31T03:00:00+x", "2026-12-31T03:00:00\u{2212}08:00"] {
            assert_eq!(moment(t), None, "{t}");
        }
    }

    #[test]
    fn the_us_answer_is_read() {
        let all = us();
        assert_eq!(all[0].name, "Blizzard Warning", "the most serious first");
        assert_eq!((all[0].level, all[0].key.as_str()), (Level::Extreme, "KHNX.BZ.W.0001"));
        let flash = named(&all, "Flash Flood Warning");
        assert_eq!(
            flash.what,
            "Life threatening flash flooding. Heavy rain producing flash flooding in and around the Plaskett Burn Area."
        );
        assert_eq!((flash.until, flash.expected), (Some(at("2026-12-30T12:45:00-08:00")), true));
        assert_eq!(named(&all, "Flood Warning").what, "Minor flooding is occurring.");
        assert!(!named(&all, "High Wind Watch").expected, "a watch is only possible");
        let avalanche = named(&all, "Avalanche Warning");
        assert!(avalanche.what.starts_with("The avalanche danger is HIGH.") && avalanche.level == Level::Moderate, "it gives no level");
        let storm = named(&all, "Special Weather Statement");
        assert_eq!(
            (storm.what.as_str(), storm.key.as_str()),
            ("Wind gusts up to 40 mph and half inch size hail.", "Special Weather Statement")
        );
        // a day later the flash flood is over, and the blizzard is not
        let later = in_force(parse(Service::Us, US).unwrap(), now() + 86_400);
        assert!(later.iter().all(|w| w.name != "Flash Flood Warning") && later[0].name == "Blizzard Warning");
    }

    #[test]
    fn the_canadian_answer_is_read() {
        let all = in_force(parse(Service::Canada, CANADA).unwrap(), now());
        assert_eq!((all[0].level, named(&all, "Winter storm warning").level), (Level::Severe, Level::Severe));
        assert_eq!(named(&all, "Fog advisory").level, Level::Moderate);
        let blizzard = named(&all, "Blizzard warning");
        assert_eq!((blizzard.level, blizzard.until), (Level::Severe, Some(at("2026-12-31T14:00:00Z"))));
        assert!(blizzard.what.starts_with("Blizzard conditions with poor visibility"), "{}", blizzard.what);
        let ended = CANADA.replace("\"continued\"", "\"ended\"").replace("\"issued\"", "\"ended\"");
        assert_eq!(parse(Service::Canada, &ended), Some(vec![]));
    }

    #[test]
    fn a_spoiled_answer_is_no_warning() {
        for by in [Service::Us, Service::Canada] {
            for t in ["", "[]", "{}", "<html>", r#"{"features": 3}"#] {
                assert_eq!(parse(by, t), None, "{t}");
            }
            for t in [r#"{"features": []}"#, r#"{"features": [null, {}, {"properties": {"event": 4, "alert_name_en": "\u00e9"}}]}"#] {
                assert_eq!(parse(by, t), Some(vec![]), "{t}");
            }
        }
    }

    #[test]
    fn who_is_asked() {
        use Service::{Canada, Us};
        for (place, lat, lon, who) in [
            ("Houston", 29.76, -95.37, &[Us][..]),
            ("Seattle", 47.61, -122.33, &[Us]),
            ("Anchorage", 61.22, -149.9, &[Us]),
            ("Honolulu", 21.31, -157.86, &[Us]),
            ("San Juan", 18.47, -66.11, &[Us]),
            ("Winnipeg", 49.90, -97.14, &[Canada]),
            ("Halifax", 44.65, -63.57, &[Canada]),
            ("Iqaluit", 63.75, -68.52, &[Canada]),
            ("Vancouver", 49.28, -123.12, &[Canada]),
            ("Toronto", 43.65, -79.38, &[Us, Canada]),
            ("Victoria", 48.43, -123.37, &[Us, Canada]),
            ("Juneau", 58.30, -134.42, &[Us, Canada]),
            ("Oslo", 59.91, 10.75, &[]),
            ("Sydney", -33.87, 151.21, &[]),
        ] {
            assert_eq!(services(lat, lon), who, "{place}");
        }
        assert_eq!(Us.url(47.60621, -122.33207), "https://api.weather.gov/alerts/active?status=actual&point=47.61,-122.33");
        assert!(Canada.url(43.6532, -79.3832).ends_with("bbox=-79.38,43.65,-79.38,43.65"));
    }

    #[test]
    fn the_second_is_asked_only_when_the_place_is_not_the_firsts() {
        let asked = std::cell::RefCell::new(vec![]);
        let ask = |us: Result<&str, &str>| {
            asked.borrow_mut().clear();
            fetch(43.65, -79.38, now(), &|url| {
                asked.borrow_mut().push(url.contains("weather.gov"));
                let answer = if url.contains("weather.gov") { us } else { Ok(CANADA) };
                answer.map(String::from).map_err(String::from)
            })
        };
        assert!(ask(Err("http status: 400")).unwrap().iter().all(|w| w.by == Service::Canada));
        assert_eq!(*asked.borrow(), [true, false]);
        assert_eq!(ask(Ok(US)).unwrap().len(), us().len());
        assert_eq!(*asked.borrow(), [true]);
        assert_eq!(ask(Err("timeout")), None, "no answer is not `no warnings`");
        assert_eq!(*asked.borrow(), [true]);
        assert_eq!(fetch(59.91, 10.75, now(), &|_| panic!("nobody is asked")), None);
    }

    #[test]
    fn each_is_told_once_and_again_when_it_gets_worse() {
        let all = us();
        let mut told = Told::default();
        let names = |v: Vec<&Warning>| v.iter().map(|w| w.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(told.new_ones(&all, now())), ["Blizzard Warning", "Flash Flood Warning", "Flood Warning"]);
        let first = told.clone();
        assert!(told.new_ones(&all, now() + 600).is_empty());
        assert_eq!(told, first, "nothing to write for the next hour");
        // for days, while it is still in force
        for i in 1..200 {
            assert!(told.new_ones(&all, now() + i * 1800).is_empty(), "{i}");
        }
        let end = now() + 199 * 1800;
        let mut worse = all.clone();
        worse.iter_mut().find(|w| w.name == "Flood Warning").unwrap().level = Level::Extreme;
        assert_eq!(names(told.new_ones(&worse, end)), ["Flood Warning"]);
        assert!(told.new_ones(&all, end + 600).is_empty(), "less serious again: nothing new");
        // gone for long, then back; and a clock that was wrong once
        assert_eq!(told.new_ones(&all, end + 7 * 3600 + 600).len(), 3);
        assert_eq!(told.new_ones(&all, now()).len(), 3);
        let kept = serde_json::to_string(&told).unwrap();
        assert_eq!(serde_json::from_str::<Told>(&kept).unwrap(), told);
    }

    #[test]
    fn what_the_notification_says() {
        let all = us();
        let (title, text) = named(&all, "Flash Flood Warning").told(now(), CLOCK);
        assert_eq!(title, "Flash Flood Warning");
        assert_eq!(
            text,
            "Until 12:45. Life threatening flash flooding. Heavy rain producing flash flooding in and around the Plaskett Burn Area. \
             National Weather Service"
        );
        let (_, text) = named(&all, "Blizzard Warning").told(now(), Clock { h24: false, ..CLOCK });
        assert!(text.starts_with("Until Sat 4:00 AM. Heavy snow and gusty winds expected above 6,000 feet. "), "{text}");
        let (_, text) = named(&all, "High Wind Watch").told(now(), CLOCK);
        assert!(text.starts_with("From Thu 21:00 to Sat 09:00. "), "{text}");
        // in Canada's answer the times are UTC: the clock's offset is the place's
        let canada = in_force(parse(Service::Canada, CANADA).unwrap(), now());
        let (title, text) = named(&canada, "Blizzard warning").told(now(), Clock { offset: Some(-6 * 3600), h24: true });
        assert!(title == "Blizzard warning" && text.starts_with("Until Thu 08:00. ") && text.ends_with(" Environment Canada"), "{text}");
        // without it no time is said, rather than a wrong one
        let (_, text) = named(&canada, "Blizzard warning").told(now(), Clock { offset: None, h24: true });
        assert!(text.starts_with("Blizzard conditions"), "{text}");
        assert_eq!(named(&canada, "Blizzard warning").short(now(), Clock { offset: None, h24: true }), "");
        let far = Clock { offset: Some(0), h24: true };
        assert_eq!(far.say(at("2027-01-09T05:00:00Z"), now()).unwrap(), "Jan 9 05:00");
    }

    #[test]
    fn the_card_has_the_first_three_and_the_pill_a_sign() {
        let mut v = json!({"text": "3\u{00B0}", "state": "ok", "icon": "sun", "lines": [{"title": "Now"}, {"title": "Place"}]});
        let all = us();
        add(&mut v, &[], now(), CLOCK);
        assert_eq!((v["icon"].as_str(), v["lines"].as_array().unwrap().len()), (Some("sun"), 2));
        add(&mut v, &all, now(), CLOCK);
        let line = |i: usize, k: &str| v["lines"][i][k].as_str().unwrap_or_default().to_string();
        assert_eq!((line(0, "title"), line(0, "value")), ("Blizzard Warning".into(), "until Sat 04:00".into()));
        assert_eq!(line(3, "title"), format!("and {} more", all.len() - 3));
        assert_eq!(line(4, "title"), "Now");
        assert_eq!((v["icon"].as_str(), v["state"].as_str()), (Some("weather-severe-alert-symbolic"), Some("alert")));
        // a watch for tomorrow changes neither the sign nor the color
        let mut v = json!({"text": "3\u{00B0}", "state": "ok", "icon": "sun"});
        add(&mut v, &[named(&all, "High Wind Watch").clone()], now(), CLOCK);
        assert_eq!((v["icon"].as_str(), v["state"].as_str()), (Some("sun"), Some("ok")));
        assert_eq!((v["lines"][0]["value"].as_str(), v["lines"][0]["alert"].as_bool()), (Some("from Thu 21:00"), Some(false)));
        for l in all.iter().map(|w| cut(&w.what, 80)) {
            assert!(l.chars().count() <= 81 && !l.is_empty(), "{l}");
        }
    }

    #[test]
    fn long_texts_end_at_a_sentence_or_a_word() {
        assert_eq!(cut("Short.", 10), "Short.");
        assert_eq!(cut("One. Two is longer than that.", 12), "One.");
        assert_eq!(cut("Words, words without an end", 14), "Words, words\u{2026}");
        assert_eq!(cut("\u{e9}\u{e9}\u{e9}\u{e9}", 2), "\u{e9}\u{e9}\u{2026}");
    }
}
