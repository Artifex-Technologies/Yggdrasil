//! What has been installed through the Marketplace: an entry is added when an install (or reinstall) *finishes*. A cancelled or failed one
//! is never added. Kept in ~/.local/share/yggdrasil/market/history.json, newest first.

use std::path::PathBuf;

use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// "installed" or "reinstalled"
    pub what: String,
    pub when: String,
    pub at: i64,
}

fn path() -> PathBuf {
    // the tests' installs are not the account's
    if cfg!(test) {
        return crate::install::state_dir().join("history.json");
    }
    yggdrasil_conf::dirs::data().join("market/history.json")
}

pub fn load() -> Vec<Item> {
    let v: Value = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|x| Item {
                    id: s(x, "id"),
                    name: s(x, "name"),
                    what: s(x, "what"),
                    when: s(x, "when"),
                    at: x.get("at").and_then(|n| n.as_i64()).unwrap_or(0),
                })
                .filter(|i| !i.id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn save(items: &[Item]) {
    let p = path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let v: Vec<Value> = items.iter().map(|i| json!({"id": i.id, "name": i.name, "what": i.what, "when": i.when, "at": i.at})).collect();
    let _ = std::fs::write(p, serde_json::to_string_pretty(&v).unwrap_or_default());
}

/// Add an install that finished `at` to the top of the history (an app installed again moves up instead of appearing twice).
pub fn record(id: &str, name: &str, what: &str, at: i64) {
    let when = day(at, yggdrasil_conf::dates::day_year());
    let mut items = load();
    items.retain(|i| i.id != id);
    items.insert(0, Item { id: id.to_string(), name: name.to_string(), what: what.to_string(), when, at });
    items.truncate(500);
    save(&items);
}

/// The day of the time `at`, written as FORM has it.
fn day(at: i64, form: &str) -> String {
    std::process::Command::new("date")
        .args(["-d", &format!("@{at}"), &format!("+{form}")])
        // (the month in English, as the text around it)
        .env("LC_ALL", "C")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Forget one entry, or all.
pub fn forget(id: Option<&str>) {
    let mut items = load();
    match id {
        Some(i) => items.retain(|x| x.id != i),
        None => items.clear(),
    }
    save(&items);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The day is saved as this person's region writes it (noon, so it is the same day in nearly every time zone).
    #[test]
    fn a_day_is_written_as_the_region_does() {
        let noon = 1_798_718_400;
        assert_eq!((day(noon, "%b %-d, %Y").as_str(), day(noon, "%-d %b %Y").as_str()), ("Dec 31, 2026", "31 Dec 2026"));
        record("a-day", "A day", "installed", noon);
        let saved = load().into_iter().find(|i| i.id == "a-day").unwrap().when;
        forget(Some("a-day"));
        assert_eq!(saved, day(noon, yggdrasil_conf::dates::day_year()));
    }
}
