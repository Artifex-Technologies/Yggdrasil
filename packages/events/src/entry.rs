//! One event: an entry of the journal (a line of `journalctl -o json`) or a line of pacman's log, with Windows' levels.
//!
//! Everything in an entry comes from programs that may be hostile: text is shown only after `clean` took out control
//! characters, terminal colour codes and the characters that turn writing direction around.

use jiff::tz::TimeZone;
use serde_json::Value;

/// Windows' levels, from journald's priority (syslog's 0 to 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Critical,
    Error,
    Warning,
    Information,
    Verbose,
}

impl Level {
    pub const ALL: [Level; 5] = [Level::Critical, Level::Error, Level::Warning, Level::Information, Level::Verbose];

    /// 0-2 (emergency, alert, critical) Critical, 3 Error, 4 Warning, 5-6 (notice, info) Information, 7 (debug) Verbose.
    pub fn from_priority(p: u8) -> Level {
        match p {
            0..=2 => Level::Critical,
            3 => Level::Error,
            4 => Level::Warning,
            5 | 6 => Level::Information,
            _ => Level::Verbose,
        }
    }

    /// The priorities the level stands for, lowest number first.
    pub fn priorities(self) -> (u8, u8) {
        match self {
            Level::Critical => (0, 2),
            Level::Error => (3, 3),
            Level::Warning => (4, 4),
            Level::Information => (5, 6),
            Level::Verbose => (7, 7),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Critical => "Critical",
            Level::Error => "Error",
            Level::Warning => "Warning",
            Level::Information => "Information",
            Level::Verbose => "Verbose",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// The levels shown (by `Level::index`) as journalctl's `-p` range: from the most to the least serious one ticked. None when
/// every level is ticked (no `-p`) or none is.
pub fn priority_range(levels: &[bool; 5]) -> Option<String> {
    if levels.iter().all(|&l| l) || !levels.iter().any(|&l| l) {
        return None;
    }
    let first = Level::ALL.iter().position(|l| levels[l.index()])?;
    let last = Level::ALL.iter().rposition(|l| levels[l.index()])?;
    Some(format!("{}..{}", Level::ALL[first].priorities().0, Level::ALL[last].priorities().1))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Microseconds since 1970 (UTC): the journal's __REALTIME_TIMESTAMP, or pacman's time.
    pub time_us: i64,
    pub level: Level,
    /// The program that wrote it: SYSLOG_IDENTIFIER, else the process's name, else the unit ("kernel" for the kernel).
    pub source: String,
    /// The message, cleaned (`clean`).
    pub message: String,
    /// The journal's cursor (where it is in the journal); empty for a line of a log file.
    pub cursor: String,
    /// Every field, by name, as the journal gives them (cleaned); for a log file's line, the file, the line and its tag.
    pub fields: Vec<(String, String)>,
}

impl Entry {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// The systemd unit it came from (a system unit or one of the user's).
    pub fn unit(&self) -> Option<&str> {
        self.field("_SYSTEMD_UNIT").or_else(|| self.field("_SYSTEMD_USER_UNIT"))
    }

    /// The message's first line, for the list.
    pub fn first_line(&self) -> &str {
        self.message.lines().next().unwrap_or("")
    }

    /// Whether `needle` (lower case) is in its message, source or unit.
    pub fn contains(&self, needle: &str) -> bool {
        needle.is_empty()
            || self.message.to_lowercase().contains(needle)
            || self.source.to_lowercase().contains(needle)
            || self.unit().is_some_and(|u| u.to_lowercase().contains(needle))
    }
}

/// Text from a program, safe to show and to write out: terminal escape sequences (colours) and control characters taken out
/// (new lines and tabs stay), and the characters that reverse the writing direction (which can make a line read as something
/// it is not) dropped.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // CSI: ESC [ parameters... final byte (@ to ~); any other escape: the escape and the character after it
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\n' | '\t' => out.push(c),
            '\r' => {}
            c if c.is_control() => {}
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}' => {}
            c => out.push(c),
        }
    }
    out
}

/// A field's value as text: a string as it is, a number written out, bytes (a field that is not valid text, or too long for
/// plain output) as text where they are, and a field given more than once as its values on lines of their own.
pub fn field_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(clean(s)),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Array(items) if items.iter().all(Value::is_u64) => {
            let bytes: Vec<u8> = items.iter().filter_map(Value::as_u64).map(|b| b.min(255) as u8).collect();
            Some(clean(&String::from_utf8_lossy(&bytes)))
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(field_text).collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Value::Null | Value::Object(_) => None,
    }
}

/// One line of `journalctl -o json` as an entry; None for a line that is not a journal entry.
pub fn parse_journal_line(line: &str) -> Option<Entry> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let obj = v.as_object()?;
    let mut fields: Vec<(String, String)> = obj.iter().filter_map(|(k, v)| Some((clean(k), field_text(v)?))).collect();
    fields.sort();
    let get = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let time_us = get("__REALTIME_TIMESTAMP")?.trim().parse::<i64>().ok()?;
    let level = get("PRIORITY").and_then(|p| p.trim().parse::<u8>().ok()).map(Level::from_priority).unwrap_or(Level::Information);
    let kernel = get("_TRANSPORT") == Some("kernel");
    let source = get("SYSLOG_IDENTIFIER")
        .or_else(|| get("_COMM"))
        .or(kernel.then_some("kernel"))
        .or_else(|| get("_SYSTEMD_UNIT"))
        .or_else(|| get("_SYSTEMD_USER_UNIT"))
        .unwrap_or("unknown")
        .to_string();
    let message = get("MESSAGE").unwrap_or("").to_string();
    let cursor = get("__CURSOR").unwrap_or("").to_string();
    Some(Entry { time_us, level, source, message, cursor, fields })
}

/// An entry's time in `tz`, as the list shows it: 2026-11-30 10:15:22.
pub fn time_text(time_us: i64, tz: &TimeZone) -> String {
    match jiff::Timestamp::from_microsecond(time_us) {
        Ok(t) => t.to_zoned(tz.clone()).strftime("%Y-%m-%d %H:%M:%S").to_string(),
        Err(_) => String::new(),
    }
}

/// A time outside a list of entries, for a sentence: "Nov 30, 2026, 10:15", as the region and the chosen clock have it.
pub fn time_said(time_us: i64, tz: &TimeZone) -> String {
    match jiff::Timestamp::from_microsecond(time_us) {
        Ok(t) => t.to_zoned(tz.clone()).strftime(&yggdrasil_ui::theme::day_and_time()).to_string(),
        Err(_) => String::new(),
    }
}

/// The same with the offset from UTC (exports and details): 2026-11-30T10:15:22.123456-07:00.
pub fn time_full(time_us: i64, tz: &TimeZone) -> String {
    match jiff::Timestamp::from_microsecond(time_us) {
        Ok(t) => t.to_zoned(tz.clone()).strftime("%Y-%m-%dT%H:%M:%S%.6f%:z").to_string(),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"__CURSOR":"s=0;i=1","__REALTIME_TIMESTAMP":"1796000000000000","PRIORITY":"3","SYSLOG_IDENTIFIER":"example-daemon","_COMM":"example-d","_SYSTEMD_UNIT":"example.service","_PID":"412","MESSAGE":"Could not open the example file","_HOSTNAME":"computer"}"#;

    #[test]
    fn a_journal_line_becomes_an_entry() {
        let e = parse_journal_line(LINE).unwrap();
        assert_eq!(e.time_us, 1_796_000_000_000_000);
        assert_eq!(e.level, Level::Error);
        assert_eq!(e.source, "example-daemon");
        assert_eq!(e.message, "Could not open the example file");
        assert_eq!(e.cursor, "s=0;i=1");
        assert_eq!(e.unit(), Some("example.service"));
        assert_eq!(e.field("_PID"), Some("412"));
        assert!(e.fields.windows(2).all(|w| w[0].0 <= w[1].0), "fields sorted by name");
    }

    #[test]
    fn bytes_repeated_fields_and_missing_ones() {
        // MESSAGE as bytes (journalctl writes a field that is not plain text as numbers), a field given twice, no PRIORITY
        let line = r#"{"__REALTIME_TIMESTAMP":"1","MESSAGE":[104,105,27,91,51,49,109,33,27,91,48,109],"TAG":["a","b"],"_TRANSPORT":"kernel","BIG":null}"#;
        let e = parse_journal_line(line).unwrap();
        assert_eq!(e.message, "hi!", "the colour codes are taken out");
        assert_eq!(e.field("TAG"), Some("a\nb"));
        assert_eq!(e.level, Level::Information, "no priority: Information");
        assert_eq!(e.source, "kernel");
        assert_eq!(e.field("BIG"), None, "a field too large to print is left out");
        assert!(parse_journal_line("not json").is_none());
        assert!(parse_journal_line(r#"{"MESSAGE":"no time"}"#).is_none());
        assert!(parse_journal_line("[1,2]").is_none());
    }

    #[test]
    fn the_source_falls_back_from_identifier_to_process_to_unit() {
        let e = parse_journal_line(r#"{"__REALTIME_TIMESTAMP":"1","_COMM":"example-d","_SYSTEMD_UNIT":"x.service"}"#).unwrap();
        assert_eq!(e.source, "example-d");
        let e = parse_journal_line(r#"{"__REALTIME_TIMESTAMP":"1","_SYSTEMD_UNIT":"x.service"}"#).unwrap();
        assert_eq!(e.source, "x.service");
        let e = parse_journal_line(r#"{"__REALTIME_TIMESTAMP":"1"}"#).unwrap();
        assert_eq!(e.source, "unknown");
    }

    #[test]
    fn levels_from_priorities() {
        let got: Vec<Level> = (0..=7).map(Level::from_priority).collect();
        use Level::*;
        assert_eq!(got, [Critical, Critical, Critical, Error, Warning, Information, Information, Verbose]);
        for l in Level::ALL {
            let (a, b) = l.priorities();
            assert!((a..=b).all(|p| Level::from_priority(p) == l), "{l:?}");
        }
    }

    #[test]
    fn the_level_ticks_as_a_priority_range() {
        assert_eq!(priority_range(&[true; 5]), None);
        assert_eq!(priority_range(&[false; 5]), None);
        assert_eq!(priority_range(&[true, true, false, false, false]).as_deref(), Some("0..3"));
        assert_eq!(priority_range(&[false, false, true, false, false]).as_deref(), Some("4..4"));
        assert_eq!(priority_range(&[false, true, false, true, false]).as_deref(), Some("3..6"), "the span; the rest is filtered here");
        assert_eq!(priority_range(&[false, false, false, true, true]).as_deref(), Some("5..7"));
    }

    #[test]
    fn hostile_text_is_cleaned() {
        assert_eq!(clean("a\u{1b}[1;31mred\u{1b}[0m b"), "ared b");
        assert_eq!(clean("file\u{202e}gpj.exe"), "filegpj.exe", "no direction override");
        assert_eq!(clean("one\r\ntwo\tthree\u{7}"), "one\ntwo\tthree");
    }

    #[test]
    fn times_in_a_time_zone() {
        let us = 1_796_000_000_123_456;
        assert_eq!(time_text(us, &TimeZone::UTC), "2026-11-30 00:53:20");
        assert_eq!(time_full(us, &TimeZone::UTC), "2026-11-30T00:53:20.123456+00:00");
    }
}
