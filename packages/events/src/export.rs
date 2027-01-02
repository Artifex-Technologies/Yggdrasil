//! Export: the entries shown (the log with its filters) to a file, as text, JSON or CSV, through the desktop's file chooser
//! (the FileChooser portal's SaveFile, as Settings > Appearance > Fonts opens files).

use std::collections::HashMap;
use std::path::PathBuf;

use jiff::tz::TimeZone;
use serde_json::{json, Map, Value};

use crate::entry::{time_full, Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
    Csv,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Text, Format::Json, Format::Csv];

    pub fn name(self) -> &'static str {
        match self {
            Format::Text => "Text (.txt)",
            Format::Json => "JSON (.json)",
            Format::Csv => "CSV (.csv)",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Text => "txt",
            Format::Json => "json",
            Format::Csv => "csv",
        }
    }
}

/// The entries as `format`, oldest first as a log is read.
pub fn render(entries: &[&Entry], format: Format, log: &str, tz: &TimeZone) -> String {
    match format {
        Format::Text => text(entries, log, tz),
        Format::Json => json_text(entries, tz),
        Format::Csv => csv(entries, tz),
    }
}

/// A line each: the time, the level, the source and the message; a message's further lines indented under it.
pub fn text(entries: &[&Entry], log: &str, tz: &TimeZone) -> String {
    let mut out = format!("# Event Viewer: {log}, {}\n", crate::entries(entries.len()));
    for e in entries.iter().rev() {
        let mut lines = e.message.lines();
        let first = lines.next().unwrap_or("");
        out.push_str(&format!("{}  {:<11}  {}: {}\n", time_full(e.time_us, tz), e.level.name(), e.source, first));
        for l in lines {
            out.push_str("    ");
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// A JSON array: time, level, source, message and every field of each entry.
pub fn json_text(entries: &[&Entry], tz: &TimeZone) -> String {
    let list: Vec<Value> = entries
        .iter()
        .rev()
        .map(|e| {
            let fields: Map<String, Value> = e.fields.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
            json!({
                "time": time_full(e.time_us, tz),
                "level": e.level.name(),
                "source": e.source,
                "message": e.message,
                "fields": fields,
            })
        })
        .collect();
    serde_json::to_string_pretty(&Value::Array(list)).unwrap_or_default() + "\n"
}

/// Time, level, source, unit and message, one row each (RFC 4180 quoting).
pub fn csv(entries: &[&Entry], tz: &TimeZone) -> String {
    let q = |s: &str| {
        // a cell starting with = + - @ is read as a formula by spreadsheets: a leading ' keeps it text
        let s = if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_string() };
        format!("\"{}\"", s.replace('"', "\"\""))
    };
    let mut out = String::from("time,level,source,unit,message\r\n");
    for e in entries.iter().rev() {
        let row =
            [time_full(e.time_us, tz), e.level.name().to_string(), e.source.clone(), e.unit().unwrap_or("").to_string(), e.message.clone()];
        out.push_str(&row.iter().map(|c| q(c)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

/// The file name offered: the log's name and the date.
pub fn suggested_name(log: &str, format: Format, today: &str) -> String {
    let base: String = log.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '-' }).collect();
    format!("{}-{today}.{}", base.trim_matches('-').to_lowercase(), format.ext())
}

/// The desktop's file chooser, asking where to save; None when it was cancelled or there is no portal.
pub fn ask_where(name: &str, format: Format) -> Result<Option<PathBuf>, String> {
    use zbus::zvariant::{OwnedValue, Value};
    let conn = zbus::blocking::Connection::session().map_err(|e| format!("no session bus: {e}"))?;
    let token = format!("yggdrasil_events_{}", std::process::id());
    let sender = conn.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let proxy = zbus::blocking::Proxy::new(&conn, "org.freedesktop.portal.Desktop", request, "org.freedesktop.portal.Request")
        .map_err(|e| e.to_string())?;
    let mut answers = proxy.receive_signal("Response").map_err(|e| e.to_string())?;
    let glob = format!("*.{}", format.ext());
    let filters: Vec<(&str, Vec<(u32, &str)>)> = vec![(format.name(), vec![(0, glob.as_str())])];
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("current_name", Value::from(name));
    opts.insert("filters", Value::from(filters));
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.FileChooser"),
        "SaveFile",
        &("", "Export events", opts),
    )
    .map_err(|e| format!("the save dialog couldn't be opened: {e}"))?;
    let Some(msg) = answers.next() else { return Ok(None) };
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(|e| e.to_string())?;
    if code != 0 {
        return Ok(None);
    }
    let uris: Vec<String> = results.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok()).unwrap_or_default();
    Ok(yggdrasil_ui::dnd::parse_uri_list(&uris.join("\n")).into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::parse_journal_line;

    fn two() -> Vec<Entry> {
        // newest first, as the list holds them
        vec![
            parse_journal_line(r#"{"__REALTIME_TIMESTAMP":"1796000060000000","PRIORITY":"3","SYSLOG_IDENTIFIER":"exampled","_SYSTEMD_UNIT":"example.service","MESSAGE":"failed: \"disk\"\nsecond line"}"#).unwrap(),
            parse_journal_line(r#"{"__REALTIME_TIMESTAMP":"1796000000000000","PRIORITY":"6","SYSLOG_IDENTIFIER":"sudo","MESSAGE":"=cmd"}"#).unwrap(),
        ]
    }

    #[test]
    fn text_is_a_line_each_oldest_first() {
        let e = two();
        let refs: Vec<&Entry> = e.iter().collect();
        let t = text(&refs, "System", &TimeZone::UTC);
        assert_eq!(
            t,
            "# Event Viewer: System, 2 entries\n\
             2026-11-30T00:53:20.000000+00:00  Information  sudo: =cmd\n\
             2026-11-30T00:54:20.000000+00:00  Error        exampled: failed: \"disk\"\n    second line\n"
        );
    }

    #[test]
    fn json_keeps_every_field() {
        let e = two();
        let refs: Vec<&Entry> = e.iter().collect();
        let v: Value = serde_json::from_str(&json_text(&refs, &TimeZone::UTC)).unwrap();
        let list = v.as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1]["level"], "Error");
        assert_eq!(list[1]["fields"]["_SYSTEMD_UNIT"], "example.service");
        assert_eq!(list[0]["source"], "sudo");
    }

    #[test]
    fn csv_quotes_and_keeps_formulas_text() {
        let e = two();
        let refs: Vec<&Entry> = e.iter().collect();
        let c = csv(&refs, &TimeZone::UTC);
        let rows: Vec<&str> = c.split("\r\n").collect();
        assert_eq!(rows[0], "time,level,source,unit,message");
        assert_eq!(rows[1], "\"2026-11-30T00:53:20.000000+00:00\",\"Information\",\"sudo\",\"\",\"'=cmd\"");
        assert!(rows[2].ends_with("\"failed: \"\"disk\"\"\nsecond line\""), "{}", rows[2]);
    }

    #[test]
    fn the_file_name_offered() {
        assert_eq!(suggested_name("System", Format::Json, "2026-11-30"), "system-2026-11-30.json");
        assert_eq!(suggested_name("Lock and idle", Format::Text, "2026-11-30"), "lock-and-idle-2026-11-30.txt");
        assert_eq!(suggested_name("example.service", Format::Csv, "2026-11-30"), "example.service-2026-11-30.csv");
    }
}
