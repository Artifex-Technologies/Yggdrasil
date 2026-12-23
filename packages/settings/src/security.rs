//! The Security page's data: what the operating system's security monitor says (its alerts over its local API), its quarantine, the
//! malware scan of a folder, and the settings it declares; all from its `security` integration (docs/INTEGRATIONS.md). Without one
//! the page shows only the password logs. Everything here is read-only apart from the scan, which only reports.

use yggdrasil_conf::integrations::{security, Integration};

use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    /// Seconds since 1970.
    pub time: i64,
    pub detector: String,
    /// "info", "warning" or "critical".
    pub severity: String,
    pub summary: String,
    /// For connection alerts: the program and the address.
    pub process: String,
    pub remote: String,
    /// The monitor's own plain-language explanation (what happened, how serious, what it did, what to do), when it gives one.
    pub explain: Option<[String; 4]>,
    /// The MITRE ATT&CK techniques the alert's check watches for (its explanation's `attack`): what the check looks for, never
    /// a claim that a technique was used or is covered. Empty when it names none.
    pub attack: Vec<Technique>,
}

/// One ATT&CK technique as an alert names it. Both come from the monitor's API and are treated as untrusted: the ID is kept
/// only when it has a technique's shape, the name is plain text cut short.
#[derive(Clone, Debug, PartialEq)]
pub struct Technique {
    /// "T1557" or "T1557.002".
    pub id: String,
    /// MITRE's name, a sub-technique as "Parent: Sub".
    pub name: String,
}

/// Whether ID has an ATT&CK technique's shape: T and four digits, and for a sub-technique a dot and three more.
pub fn technique_id(id: &str) -> bool {
    let b = id.as_bytes();
    let digits = |r: &[u8]| r.iter().all(u8::is_ascii_digit);
    match b.len() {
        5 => b[0] == b'T' && digits(&b[1..]),
        9 => b[0] == b'T' && digits(&b[1..5]) && b[5] == b'.' && digits(&b[6..]),
        _ => false,
    }
}

/// MITRE's page for a technique (a sub-technique's dot becomes a slash), only for an ID of the right shape. Opened only when
/// the person clicks it.
pub fn technique_url(id: &str) -> Option<String> {
    technique_id(id).then(|| format!("https://attack.mitre.org/techniques/{}/", id.replace('.', "/")))
}

/// An observed name made safe to show: no control or direction characters, at most 120 characters.
fn plain_name(s: &str) -> String {
    plain_text(s, 120)
}

/// Text from outside made safe to show: no control or direction characters, at most `max` characters, no spaces around it.
pub fn plain_text(s: &str, max: usize) -> String {
    let direction = |c: char| matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let kept: String = s.chars().filter(|c| !c.is_control() && !direction(*c)).take(max).collect();
    kept.trim().to_string()
}

/// The techniques of an alert's explanation (`explain.attack`, `[{"id", "name"}]`): at most 8, each with a technique's ID and a
/// name.
fn techniques(explain: Option<&Value>) -> Vec<Technique> {
    let Some(list) = explain.and_then(|x| x.get("attack")).and_then(|a| a.as_array()) else { return vec![] };
    list.iter()
        .filter_map(|t| {
            let id = t.get("id")?.as_str()?;
            let name = plain_name(t.get("name")?.as_str()?);
            (technique_id(id) && !name.is_empty()).then(|| Technique { id: id.to_string(), name })
        })
        .take(8)
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overview {
    /// The monitor's name; empty when the operating system has none.
    pub name: String,
    /// It answers on its local API.
    pub running: bool,
    pub alerts: Vec<Alert>,
    /// ClamAV's signature database date (seconds since 1970), when ClamAV is installed.
    pub signatures: Option<i64>,
    pub clamav: bool,
    /// It declares a quarantine (and files the malware scan moved there).
    pub has_quarantine: bool,
    pub quarantine: Vec<Quarantined>,
    /// It declares a scan command.
    pub has_scan: bool,
    /// The settings it declares (switches, choices, buttons).
    pub controls: Vec<crate::controls::State>,
    /// It has contained the AI assistant: why (its `contained` file exists).
    pub contained: Option<String>,
    /// It declares a release command (run with pkexec).
    pub has_release: bool,
    /// What the monitor holds in its own quarantine, waiting for the owner (its API's /v1/quarantine), when it declares `held_release`.
    pub held: Vec<Held>,
    pub has_held: bool,
    /// What the automatic scans skip, when the monitor declares the file (`scan_exclude`).
    pub excludes: Option<Excludes>,
}

/// The automatic scans' exclusions: the file and its entries, or why it cannot be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Excludes {
    pub file: std::path::PathBuf,
    pub entries: Vec<String>,
    /// Not UTF-8 or not readable (a missing file is just empty): shown, and nothing is changed in it.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub id: String,
    pub original: String,
    pub kind: String,
    pub reason: String,
    /// Seconds since 1970.
    pub held_at: i64,
    /// The monitor saw exactly this file there before it was held (its inventory).
    pub seen_before: bool,
}

/// The JSON of /v1/quarantine: entries with "status" "held" are waiting.
pub fn parse_held(json: &str) -> Vec<Held> {
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    let Some(a) = v.as_array() else { return vec![] };
    a.iter()
        .filter(|e| e["status"].as_str() == Some("held"))
        .filter_map(|e| {
            Some(Held {
                id: e["sha256"].as_str()?.to_string(),
                original: e["original"].as_str()?.to_string(),
                kind: e["kind"].as_str().unwrap_or("").to_string(),
                reason: e["reason"].as_str().unwrap_or("").to_string(),
                held_at: e["held_at"].as_str().and_then(parse_time).unwrap_or(0),
                seen_before: e["seen_since"].as_str().is_some_and(|t| !t.starts_with("0001")),
            })
        })
        .collect()
}

/// "release" (it is good) or "confirm" (it is malware) a held file: the monitor's command through pkexec, which asks for the password.
pub fn held_act(confirm: bool, id: &str) -> Result<(), String> {
    let i = security().ok_or("there is no security monitor")?;
    let cmd = i.command(if confirm { "held_confirm" } else { "held_release" }).ok_or("the security monitor cannot do that")?;
    let mut args: Vec<&str> = cmd.iter().map(String::as_str).collect();
    args.push(id);
    crate::sys::act("pkexec", &args)
}

/// The `contained` file: JSON with an optional "reason" (and "level": "emergency" after the last resort); any content counts.
pub fn parse_contained(text: &str) -> String {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let reason = v["reason"].as_str().unwrap_or("no reason given").to_string();
    if v["level"].as_str() == Some("emergency") {
        format!("{reason} (the emergency step ran)")
    } else {
        reason
    }
}

/// Puts the approved files back and lifts the lock: the `release` command, through pkexec (it asks for the password).
pub fn release() -> Result<(), String> {
    let i = security().ok_or("there is no security monitor")?;
    let cmd = i.command("release").ok_or("the security monitor has no release command")?;
    let args: Vec<&str> = cmd.iter().map(String::as_str).collect();
    crate::sys::act("pkexec", &args)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quarantined {
    pub id: String,
    pub original: String,
    pub signature: String,
    pub when: String,
}

/// The JSON of the quarantine command's `list --json`: [{"id", "original", "signature", "when"}].
pub fn parse_quarantine(json: &str) -> Vec<Quarantined> {
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|i| {
                    Some(Quarantined {
                        id: i["id"].as_str()?.to_string(),
                        original: i["original"].as_str()?.to_string(),
                        signature: i["signature"].as_str().unwrap_or("").to_string(),
                        when: i["when"].as_str().unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The monitor's name, or "Security" when it gives none.
pub fn monitor_name(i: &Integration) -> String {
    i.get("name").unwrap_or("Security").to_string()
}

/// Runs one of the integration's commands with more arguments: its output when it worked.
fn run_cmd(i: &Integration, key: &str, extra: &[&str]) -> Option<String> {
    let cmd = i.command(key)?;
    let out = std::process::Command::new(&cmd[0]).args(&cmd[1..]).args(extra).stdin(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn quarantine_act(op: &str, id: &str) -> Result<(), String> {
    let i = security().ok_or("there is no security monitor")?;
    run_cmd(i, "quarantine", &[op, id]).map(|_| ()).ok_or_else(|| format!("could not {op} it"))
}

pub fn quarantine_restore(id: &str) -> Result<(), String> {
    quarantine_act("restore", id)
}

pub fn quarantine_delete(id: &str) -> Result<(), String> {
    quarantine_act("delete", id)
}

/// Days since 1970-01-01 for a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// "2026-10-16T14:41:14.948Z" (UTC) to seconds since 1970.
pub fn parse_time(t: &str) -> Option<i64> {
    let (date, rest) = t.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let clock = rest.trim_end_matches('Z').split(['.', '+']).next()?;
    let mut c = clock.split(':');
    let (h, mi, s): (i64, i64, i64) = (c.next()?.parse().ok()?, c.next()?.parse().ok()?, c.next()?.parse().ok()?);
    Some(days_from_civil(y, m, day) * 86400 + h * 3600 + mi * 60 + s)
}

/// "now", "5 min ago", "3 h ago", "2 d ago".
pub fn ago(then: i64, now: i64) -> String {
    let d = (now - then).max(0);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        _ => format!("{} d ago", d / 86400),
    }
}

/// The alerts out of `GET /v1/alerts` (a list, or an object with an "alerts" list), newest first.
pub fn parse_alerts(body: &str) -> Vec<Alert> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let list = v.as_array().cloned().or_else(|| v.get("alerts").and_then(|a| a.as_array()).cloned()).unwrap_or_default();
    let mut out: Vec<Alert> = list
        .iter()
        .filter_map(|a| {
            // the alert's fields: at the top of the monitor's alerts, or under "event" in older ones
            let fields = a.get("fields").or_else(|| a.get("event").and_then(|e| e.get("Fields").or_else(|| e.get("fields"))));
            let field = |k: &str| fields.and_then(|f| f.get(k)).and_then(|x| x.as_str()).unwrap_or("").to_string();
            Some(Alert {
                time: parse_time(a.get("time")?.as_str()?)?,
                detector: a.get("detector_id")?.as_str()?.to_string(),
                severity: a.get("severity")?.as_str()?.to_string(),
                summary: a.get("summary").and_then(|s| s.as_str()).unwrap_or("").to_string(),
                process: field("process"),
                remote: if field("remote_addr").is_empty() {
                    String::new()
                } else {
                    format!("{}:{}", field("remote_addr"), field("remote_port"))
                },
                explain: a.get("explain").and_then(|x| {
                    let part = |k: &str| {
                        x.get(k).and_then(|v| v.as_str()).map(|v| v.chars().filter(|c| !c.is_control()).take(400).collect::<String>())
                    };
                    Some([part("what")?, part("serious")?, part("done")?, part("do")?])
                }),
                attack: techniques(a.get("explain")),
            })
        })
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.time));
    out
}

/// Reads the monitor's local API, its quarantine and settings, and ClamAV's state (the scanner the scan command is expected to use).
pub fn overview() -> Overview {
    let Some(i) = security() else { return Overview::default() };
    let run = |cmd: &str, args: &[&str]| crate::sys::run(cmd, args);
    let api = i.loopback("api");
    let get = |path: &str, secs: &str| {
        api.as_ref().and_then(|a| run("curl", &["-s", "-m", secs, "--proto", "=http", &format!("http://{a}{path}")]))
    };
    let running = get("/healthz", "3").is_some_and(|h| h.contains("ok"));
    let alerts = if running { get("/v1/alerts?n=300", "5").map(|b| parse_alerts(&b)).unwrap_or_default() } else { vec![] };
    let mtime = |p: &str| {
        std::fs::metadata(p)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
    };
    let signatures = ["/var/lib/clamav/daily.cld", "/var/lib/clamav/daily.cvd"].iter().find_map(|p| mtime(p));
    let clamav = run("which", &["clamscan"]).map(|s| !s.trim().is_empty()).unwrap_or(false);
    let has_quarantine = i.command("quarantine").is_some();
    let quarantine = run_cmd(i, "quarantine", &["list", "--json"]).map(|b| parse_quarantine(&b)).unwrap_or_default();
    let controls = crate::controls::load(i.controls());
    let has_held = i.command("held_release").is_some();
    let held = if running && has_held { get("/v1/quarantine", "5").map(|b| parse_held(&b)).unwrap_or_default() } else { vec![] };
    let contained = i.get("contained").and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse_contained(&t));
    Overview {
        name: monitor_name(i),
        running,
        alerts,
        signatures,
        clamav,
        has_quarantine,
        quarantine,
        has_scan: i.command("scan").is_some(),
        controls,
        contained,
        has_release: i.command("release").is_some(),
        held,
        has_held,
        excludes: i.path("scan_exclude").map(|f| read_excludes(&f)),
    }
}

/// The entries of an exclusions file, as the scan reads them: one folder, file or pattern per line, without the spaces around
/// it; blank lines and lines starting with `#` are not entries.
pub fn parse_excludes(text: &str) -> Vec<String> {
    text.lines().filter(|l| !l.starts_with('#')).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

pub fn read_excludes(file: &std::path::Path) -> Excludes {
    let (entries, error) = match std::fs::read(file) {
        Ok(b) => match String::from_utf8(b) {
            Ok(t) => (parse_excludes(&t), None),
            Err(_) => (vec![], Some("The file is not plain text (UTF-8); fix or remove it by hand".to_string())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (vec![], None),
        Err(e) => (vec![], Some(e.to_string())),
    };
    Excludes { file: file.to_path_buf(), entries, error }
}

/// An entry as typed, ready for the file: one line, without the spaces around it, not a comment.
pub fn check_exclude(entry: &str) -> Result<String, String> {
    let e = entry.trim();
    if e.is_empty() {
        return Err("Type a folder, a file or a pattern such as *.iso".into());
    }
    if e.starts_with('#') {
        return Err("A line starting with # is a comment, not an entry".into());
    }
    if e.chars().any(char::is_control) {
        return Err("An entry is one line of text".into());
    }
    Ok(e.to_string())
}

/// The file's text with the entry added at the end; the text as it was when the entry is there already.
pub fn with_exclude(text: &str, entry: &str) -> String {
    if parse_excludes(text).iter().any(|e| e == entry) {
        return text.to_string();
    }
    let mut t = text.to_string();
    if !t.is_empty() && !t.ends_with('\n') {
        t.push('\n');
    }
    t + entry + "\n"
}

/// The file's text without the lines that are this entry; comments, blank lines and the other entries stay as they were.
pub fn without_exclude(text: &str, entry: &str) -> String {
    let mut out: String = text.split_inclusive('\n').filter(|l| l.starts_with('#') || l.trim() != entry).collect();
    if out.trim().is_empty() {
        out.clear();
    }
    out
}

/// Changes the exclusions file (made with its folder when missing), written whole and then moved into place. Refused when the
/// file cannot be read as text (its other lines would be lost) and while a fixture stands in for the system.
pub fn change_excludes(file: &std::path::Path, f: impl FnOnce(&str) -> String) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("not with a fixture".into());
    }
    let text = match std::fs::read(file) {
        Ok(b) => String::from_utf8(b).map_err(|_| "the file is not plain text (UTF-8)".to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let next = f(&text);
    if next == text {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".new");
    std::fs::write(&tmp, next).map_err(|e| format!("{}: {e}", file.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("{}: {e}", file.display()))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScanReport {
    pub infected: Vec<String>,
    pub summary: String,
    pub error: String,
}

/// Parses the scan command's output: "INFECTED path: Signature" lines and the closing "scanned N files ..." line (exit code 2: it
/// could not scan, the reason on its first error line).
pub fn parse_scan(stdout: &str, stderr: &str, code: i32) -> ScanReport {
    let infected = stdout.lines().filter_map(|l| l.strip_prefix("INFECTED ")).map(|s| s.to_string()).collect();
    let summary = stdout.lines().rev().find(|l| l.starts_with("scanned ")).unwrap_or("").to_string();
    let error = if code == 2 { stderr.lines().next().unwrap_or("The scan could not run.").to_string() } else { String::new() };
    ScanReport { infected, summary, error }
}

/// Scans a folder with the monitor's scan command (the folder is its last argument). Runs as the user, so it can read the user's own files.
pub fn scan_folder(folder: &str) -> ScanReport {
    let Some(cmd) = security().and_then(|i| i.command("scan")) else {
        return ScanReport { error: "there is no scanner".into(), ..Default::default() };
    };
    let out = std::process::Command::new(&cmd[0]).args(&cmd[1..]).arg(folder).stdin(std::process::Stdio::null()).output();
    match out {
        Ok(o) => parse_scan(&String::from_utf8_lossy(&o.stdout), &String::from_utf8_lossy(&o.stderr), o.status.code().unwrap_or(2)),
        Err(e) => ScanReport { error: format!("the scanner could not start: {e}"), ..Default::default() },
    }
}

#[cfg(test)]
mod tests {
    /// The scan's own reading (Labyrinth's scan tool): comments only at the start of a line, spaces around an entry dropped.
    #[test]
    fn exclusions_are_read_as_the_scan_reads_them() {
        let t = "# comment\n*.iso\n\n   \n~/Downloads/big\n  # not a comment\r\nlast-no-newline";
        assert_eq!(parse_excludes(t), ["*.iso", "~/Downloads/big", "# not a comment", "last-no-newline"]);
        assert!(check_exclude("  ").is_err() && check_exclude("#x").is_err() && check_exclude("a\nb").is_err());
        assert_eq!(check_exclude(" ~/Videos ").unwrap(), "~/Videos");
    }

    /// Adding and removing write the file and keep its comments and other lines; an unreadable file is left alone.
    #[test]
    fn exclusions_are_added_and_removed_in_the_file() {
        let d = std::env::temp_dir().join(format!("ygg-scan-exclude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let f = d.join("labyrinth/scan-exclude");
        change_excludes(&f, |t| with_exclude(t, "*.iso")).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "*.iso\n");
        std::fs::write(&f, "# mine\n*.iso\n~/Games").unwrap();
        change_excludes(&f, |t| with_exclude(t, "~/Videos")).unwrap();
        change_excludes(&f, |t| with_exclude(t, "*.iso")).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "# mine\n*.iso\n~/Games\n~/Videos\n");
        assert_eq!(read_excludes(&f).entries, ["*.iso", "~/Games", "~/Videos"]);
        change_excludes(&f, |t| without_exclude(t, "~/Games")).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "# mine\n*.iso\n~/Videos\n");
        // removing the last entry leaves the comment; a file of nothing but blanks is emptied
        assert_eq!(without_exclude("  *.iso \n\n", "*.iso"), "");
        assert_eq!(without_exclude("# keep\n*.iso\n", "*.iso"), "# keep\n");
        std::fs::write(&f, b"a\xffb\n").unwrap();
        assert!(read_excludes(&f).error.is_some());
        assert!(change_excludes(&f, |t| with_exclude(t, "x")).is_err());
        assert_eq!(std::fs::read(&f).unwrap(), b"a\xffb\n");
        assert_eq!(read_excludes(&d.join("none")), Excludes { file: d.join("none"), ..Excludes::default() });
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn held_files() {
        let j = r#"[{"sha256":"ab12","original":"/home/u/.local/bin/tool","kind":"Elf","reason":"found during a containment","status":"held","held_at":"2026-10-25T05:00:00Z","seen_since":"2026-10-01T00:00:00Z"},
                   {"sha256":"cd34","original":"/x","status":"released","held_at":"2026-10-25T05:00:00Z"},
                   {"sha256":"ef56","original":"/y","status":"held","held_at":"2026-10-25T05:00:00Z","seen_since":"0001-01-01T00:00:00Z"}]"#;
        let h = parse_held(j);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].original, "/home/u/.local/bin/tool");
        assert!(h[0].seen_before && !h[1].seen_before);
    }

    #[test]
    fn contained_reason() {
        assert_eq!(parse_contained(r#"{"reason":"planted skill","level":"contained"}"#), "planted skill");
        assert_eq!(parse_contained(r#"{"reason":"x","level":"emergency"}"#), "x (the emergency step ran)");
        assert_eq!(parse_contained("garbage"), "no reason given");
    }

    #[test]
    fn quarantine_list() {
        let q = parse_quarantine(
            r#"[{"id":"abc123def456","original":"/home/u/Downloads/a.exe","signature":"Win.Trojan.X","when":"2026-10-16 10:00:00"}]"#,
        );
        assert_eq!(q.len(), 1);
        assert_eq!((q[0].id.as_str(), q[0].signature.as_str()), ("abc123def456", "Win.Trojan.X"));
        assert!(parse_quarantine("nonsense").is_empty());
    }

    use super::*;

    #[test]
    fn times_are_read_and_shown_short() {
        assert_eq!(parse_time("1970-01-02T00:00:00Z"), Some(86400));
        assert_eq!(parse_time("2026-10-16T14:41:14.948852883Z"), Some(1792161674));
        assert_eq!(parse_time("garbage"), None);
        assert_eq!(ago(100, 130), "just now");
        assert_eq!(ago(0, 300), "5 min ago");
        assert_eq!(ago(0, 7200), "2 h ago");
        assert_eq!(ago(0, 3 * 86400), "3 d ago");
    }

    #[test]
    fn an_alert_carries_its_explanation() {
        let body = r#"[{"time":"2026-10-25T10:00:00Z","detector_id":"inbound","severity":"warning","summary":"x","explain":{"what":"Something tried\nto reach","serious":"Worth a look","done":"Blocked","do":"Nothing"}},
                      {"time":"2026-10-25T09:00:00Z","detector_id":"inbound","severity":"info","summary":"older, no explanation"}]"#;
        let a = parse_alerts(body);
        assert_eq!(a[0].explain.as_ref().map(|e| e[0].as_str()), Some("Something triedto reach"), "control characters dropped");
        assert_eq!(a[0].explain.as_ref().map(|e| e[3].as_str()), Some("Nothing"));
        assert!(a[1].explain.is_none());
    }

    #[test]
    fn an_alert_names_the_techniques_its_check_watches_for() {
        let body = r#"[{"time":"2026-11-18T10:00:00Z","detector_id":"lan-watch","severity":"critical","summary":"x",
            "explain":{"what":"a","serious":"b","done":"c","do":"d","attack":[
              {"id":"T1557.002","name":"Adversary-in-the-Middle: ARP Cache Poisoning"},
              {"id":"T1200","name":"Hardware\u202eAdditions\n"},
              {"id":"javascript:alert(1)","name":"bad id"},
              {"id":"T1557/../x","name":"bad id"},
              {"id":"T1040","name":"   "},
              {"name":"no id"}]}},
            {"time":"2026-11-18T09:00:00Z","detector_id":"inbound","severity":"info","summary":"no tags","explain":{"what":"a","serious":"b","done":"c","do":"d"}}]"#;
        let a = parse_alerts(body);
        let ids: Vec<&str> = a[0].attack.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["T1557.002", "T1200"], "only IDs of a technique's shape, with a name");
        assert_eq!(a[0].attack[0].name, "Adversary-in-the-Middle: ARP Cache Poisoning");
        assert_eq!(a[0].attack[1].name, "HardwareAdditions", "direction and control characters dropped");
        assert!(a[1].attack.is_empty());
        let long = format!(
            r#"[{{"time":"2026-11-18T10:00:00Z","detector_id":"x","severity":"info","explain":{{"attack":[{{"id":"T1059","name":"{}"}}]}}}}]"#,
            "n".repeat(500)
        );
        assert_eq!(parse_alerts(&long)[0].attack[0].name.chars().count(), 120);
    }

    #[test]
    fn mitres_page_only_for_a_techniques_id() {
        assert_eq!(technique_url("T1557.002").as_deref(), Some("https://attack.mitre.org/techniques/T1557/002/"));
        assert_eq!(technique_url("T1200").as_deref(), Some("https://attack.mitre.org/techniques/T1200/"));
        for bad in ["", "T12", "t1200", "T1200.", "T1200.02", "T1200.0021", "T12a0", "T1200/../", "TA0001", "T1557.002 "] {
            assert_eq!(technique_url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn alerts_are_read_newest_first_with_connection_details() {
        let body = r#"[
          {"time":"2026-10-16T10:00:00Z","detector_id":"file-integrity","severity":"critical","summary":"watched file changed","event":{"Fields":{"path":"/usr/bin/x"}}},
          {"time":"2026-10-16T11:00:00Z","detector_id":"connection-watch","severity":"info","summary":"curl connected","event":{"Fields":{"process":"curl","remote_addr":"5.0.0.10","remote_port":"443"}}},
          {"nonsense": true}
        ]"#;
        let a = parse_alerts(body);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].detector, "connection-watch");
        assert_eq!((a[0].process.as_str(), a[0].remote.as_str()), ("curl", "5.0.0.10:443"));
        assert_eq!(a[1].severity, "critical");
        assert!(parse_alerts("not json").is_empty());
        assert_eq!(parse_alerts(&format!("{{\"alerts\":{body}}}")).len(), 2);
    }

    #[test]
    fn scan_output_is_read() {
        let r = parse_scan("INFECTED /tmp/a: Eicar-Signature\nscanned 3 files in 1s: 1 infected, 0 could not be scanned\n", "", 1);
        assert_eq!(r.infected, vec!["/tmp/a: Eicar-Signature".to_string()]);
        assert!(r.summary.starts_with("scanned 3 files"));
        assert!(r.error.is_empty());
        // a file past ClamAV's limits: the scan ran and found nothing (Heimdall's docs/CONTRACTS.md)
        let last = "scanned 3 files in 1s: 0 infected, 0 could not be scanned, 1 not scanned in full";
        let part = parse_scan(&format!("{last}\n"), "could not scan /tmp/a in full: ClamAV stopped at a limit\n", 0);
        assert_eq!(part, ScanReport { infected: vec![], summary: last.into(), error: String::new() });
        let e = parse_scan("", "scan-files: ClamAV is not installed\n", 2);
        assert!(e.error.contains("not installed"));
    }
}

/// One line of the password logs.
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    /// Seconds since 1970 (0 when unknown).
    pub time: i64,
    pub title: String,
    pub detail: String,
    /// A failed attempt.
    pub failed: bool,
}

/// What sudo's log cannot tell (YGG-476): sudo-rs refuses someone who may not use sudo, or a command they may not run, on the
/// terminal only, and PAM says nothing of it (C sudo, on installs from before sudo-rs, logs both). Of several wrong passwords
/// in one try PAM may log only the first.
pub const SUDO_LOG_LIMITS: &str =
    "Wrong passwords and lockouts are recorded. Someone who may not use sudo, or not for that command, can be \
     refused without a record, so such a try may not show here. Several wrong passwords in one go can show as one.";

/// The account locked by pam_faillock and whether that is now ("Consecutive login failures for user ada account temporarily
/// locked") or an earlier lock met again ("User ada is temporarily locked out due to 3 consecutive failed login attempts").
fn faillock(msg: &str) -> Option<(&str, bool)> {
    if let Some(user) = msg.split_once("Consecutive login failures for user ").and_then(|(_, r)| r.split_once(" account ")) {
        return Some((user.0, true));
    }
    msg.split_once("): User ").and_then(|(_, r)| r.split_once(" is temporarily locked out")).map(|(user, _)| (user, false))
}

/// One message of a sudo process: when (seconds since 1970), the process, the text.
type SudoLine = (i64, String, String);

/// `journalctl -o json` lines, oldest first. Read as JSON, so a program started under a made-up name (its name is in front of
/// the text in the other formats) cannot pass its name off as a message.
fn sudo_messages(json: &str) -> Vec<SudoLine> {
    let read = |l: &str| {
        let v: Value = serde_json::from_str(l).ok()?;
        let time = v["__REALTIME_TIMESTAMP"].as_str()?.parse::<i64>().ok()? / 1_000_000;
        // a message that is not plain text comes as its bytes
        let msg = match &v["MESSAGE"] {
            Value::String(s) => s.clone(),
            Value::Array(b) => {
                String::from_utf8_lossy(&b.iter().filter_map(|n| n.as_u64().map(|n| n as u8)).collect::<Vec<u8>>()).into_owned()
            }
            _ => return None,
        };
        Some((time, v["_PID"].as_str().unwrap_or_default().to_string(), msg))
    };
    json.lines().filter_map(read).collect()
}

/// PAM says a lockout again at every prompt of one try: told once for a process within this time (its number is used again
/// later).
const SAME_TRY: i64 = 600;

/// sudo's messages as entries (newest first): what was run, as whom, and failed attempts. Commands come from sudo's own line
/// (sudo-rs's "ada :  PWD=/x ; USER=root ; COMMAND=/usr/bin/id"; C sudo's with the reason in front of the fields when it
/// refused), wrong passwords and lockouts from PAM's (pam_unix, pam_faillock). `SUDO_LOG_LIMITS` is what neither has. The
/// folder and the command are the asking person's own words: nothing is read from them but the command itself.
fn parse_sudo(messages: &[SudoLine]) -> Vec<LogEntry> {
    let mut out: Vec<LogEntry> = Vec::new();
    // each process's last command in `out`, for the rest of a long one, and when it last told of a lockout
    let mut commands: HashMap<&str, usize> = HashMap::new();
    let mut locked: HashMap<&str, i64> = HashMap::new();
    for (time, pid, msg) in messages {
        let (time, msg) = (*time, msg.trim());
        // a long line comes in pieces: sudo-rs's "... [...]", "[...] ...", C sudo's "ada : (command continued) ..."
        let rest = msg.strip_prefix("[...] ").or_else(|| msg.split_once(" : (command continued) ").map(|(_, r)| r));
        if let Some(rest) = rest {
            if let Some(e) = commands.get(pid.as_str()).and_then(|&i| out.get_mut(i)) {
                e.title = format!("{} {rest}", e.title.trim_end_matches("[...]").trim_end());
            }
            continue;
        }
        // "pam_unix(sudo:auth): ...": never an account's name, which has no bracket
        if msg.starts_with("pam_") && msg.split(' ').next().is_some_and(|w| w.contains('(')) {
            if msg.starts_with("pam_unix(") && msg.contains("authentication failure") {
                let user = msg.rsplit_once(" user=").map(|(_, u)| u.trim()).unwrap_or("unknown");
                out.push(LogEntry { time, title: "Wrong password".into(), detail: format!("sudo, user {user}"), failed: true });
            } else if let Some((user, now)) = faillock(msg).filter(|_| msg.starts_with("pam_faillock(")) {
                if locked.insert(pid, time).is_none_or(|t| time - t > SAME_TRY) {
                    let title = if now { "Locked for a while after wrong passwords" } else { "Tried while locked after wrong passwords" };
                    out.push(LogEntry { time, title: title.into(), detail: format!("sudo, user {user}"), failed: true });
                }
            }
            continue;
        }
        let Some((who, tail)) = msg.split_once(" : ") else { continue };
        let (who, tail) = (who.trim(), tail.trim());
        // the reason C sudo refused for: what stands before the first field
        let first = tail.split(" ; ").next().unwrap_or("");
        let is_field = first.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_uppercase()));
        let reason = if is_field { "" } else { first.trim() };
        if let Some((fields, cmd)) = tail.split_once("COMMAND=") {
            let user = fields.rsplit_once("USER=").and_then(|(_, u)| u.split(" ;").next()).unwrap_or("root").trim();
            let cmd = cmd.trim();
            let title = match reason {
                "" => cmd.to_string(),
                r if r.contains("incorrect password") => format!("Wrong password: {cmd}"),
                r => format!("Refused ({r}): {cmd}"),
            };
            commands.insert(pid, out.len());
            out.push(LogEntry { time, title, detail: format!("{who} as {user}"), failed: !reason.is_empty() });
        } else if reason.contains("NOT in sudoers") {
            out.push(LogEntry { time, title: "Not allowed to use sudo".into(), detail: who.to_string(), failed: true });
        }
    }
    out.reverse();
    out
}

/// Sudo history from the journal of the last 30 days. Asked for by the program's file, which the journal reads itself: it is
/// sudo also when started as sudoedit or under another name, and never another program that calls itself sudo.
pub fn sudo_history() -> Vec<LogEntry> {
    let ask = ["--no-pager", "-o", "json", "--output-fields=MESSAGE,_PID", "--since", "-30d", "_EXE=/usr/bin/sudo"];
    crate::sys::run("journalctl", &ask).map(|j| parse_sudo(&sudo_messages(&j))).unwrap_or_default()
}

/// Failed sign-in attempts (lock screen, login, polkit) from the journal; "Login", "lock" and "polkit" lines.
pub fn parse_failed_logins(journal: &str) -> Vec<LogEntry> {
    let mut out = Vec::new();
    for line in journal.lines() {
        let Some((ts, rest)) = line.split_once(' ') else { continue };
        let time = ts.split('.').next().and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
        let Some((head, msg)) = rest.split_once("]: ") else { continue };
        let prog = head.split_whitespace().nth(1).unwrap_or("").split('[').next().unwrap_or("");
        if matches!(prog, "sudo" | "sudoedit")
            || !(msg.contains("authentication failure") || msg.contains("FAILED LOGIN") || msg.contains("Failed password"))
        {
            continue;
        }
        let user = msg.rsplit("user=").next().filter(|_| msg.contains("user=")).unwrap_or("").trim();
        let place = match prog {
            "yggdrasil-lock" | "kscreenlocker_greet" => "Lock screen",
            "sddm-helper" | "sddm-helper-start" | "login" => "Login screen",
            "polkit-agent-helper-1" | "yggdrasil-polkit" => "Administrator question",
            "sshd" => "SSH",
            other => other,
        };
        out.push(LogEntry {
            time,
            title: format!("Wrong password at {place}"),
            detail: if user.is_empty() { prog.to_string() } else { format!("user {user}") },
            failed: true,
        });
    }
    out.reverse();
    out
}

/// Sign-ins (from the login records) followed by failed attempts (from the journal).
pub fn login_history() -> (Vec<LogEntry>, Vec<LogEntry>) {
    let mut ok = Vec::new();
    if let Some(t) = crate::sys::run("last", &["-n", "40", "-F", "-w"]) {
        for l in t.lines() {
            let p: Vec<&str> = l.split_whitespace().collect();
            if p.len() < 8 || p[0] == "reboot" || p[0] == "wtmp" {
                continue;
            }
            // user tty ... Fri Oct 16 19:13:00 2026 ...
            let Some(d) = p.iter().position(|w| matches!(*w, "Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun")) else { continue };
            if p.len() < d + 5 {
                continue;
            }
            let when = p[d..d + 5].join(" ");
            let ended = if l.contains("still logged in") { "still signed in".to_string() } else { "signed out".to_string() };
            ok.push(LogEntry { time: 0, title: format!("{} on {}", p[0], p[1]), detail: format!("{when} · {ended}"), failed: false });
        }
    }
    let bad = crate::sys::run(
        "journalctl",
        &["--no-pager", "-o", "short-unix", "--since", "-30d", "-g", "authentication failure|FAILED LOGIN|Failed password"],
    )
    .map(|j| parse_failed_logins(&j))
    .unwrap_or_default();
    (ok, bad)
}

#[cfg(test)]
mod log_tests {
    use super::*;

    /// Journal lines as `-o short-unix` prints them, as the messages the parser takes.
    fn messages(short: &str) -> Vec<SudoLine> {
        let read = |l: &str| {
            let (ts, rest) = l.trim_start().split_once(' ')?;
            let (head, msg) = rest.split_once("]: ")?;
            Some((ts.split('.').next()?.parse().ok()?, head.rsplit_once('[')?.1.to_string(), msg.to_string()))
        };
        short.lines().filter_map(read).collect()
    }

    /// The journal's JSON: text as text, anything else as bytes, and nothing of the name the program was started under.
    #[test]
    fn sudo_messages_are_read_from_json() {
        let j = concat!(
            r#"{"__REALTIME_TIMESTAMP":"1792281112048605","_PID":"7","MESSAGE":"ada :  PWD=/x ; USER=root ; COMMAND=/usr/bin/id","__CURSOR":"s"}"#,
            "\nnot json\n",
            r#"{"__REALTIME_TIMESTAMP":"1792281113000000","_PID":"8","MESSAGE":[97,255,98]}"#,
            "\n",
            r#"{"__REALTIME_TIMESTAMP":"1792281114000000","_PID":"9","MESSAGE":null}"#,
        );
        let m = sudo_messages(j);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0], (1792281112, "7".into(), "ada :  PWD=/x ; USER=root ; COMMAND=/usr/bin/id".into()));
        assert_eq!(m[1].2, "a\u{fffd}b");
    }

    /// The command, its arguments and the folder are the asking person's own words: none of them makes a command that ran look
    /// refused, hides it, or adds one that did not run (YGG-476).
    #[test]
    fn what_a_person_types_neither_hides_a_command_nor_makes_one_up() {
        let read = |j: &str| parse_sudo(&messages(j)).into_iter().map(|e| (e.title, e.detail, e.failed)).collect::<Vec<_>>();
        let ran = |c: &str, d: &str| (c.to_string(), d.to_string(), false);
        let one = |tail: &str| read(&format!("1.0 h sudo[1]: ada :  {tail}"));
        for args in ["incorrect password", "user NOT in sudoers", "authentication failure user=bob", "COMMAND=ls", "x : y"] {
            let got = one(&format!("PWD=/x ; USER=root ; COMMAND=/usr/bin/rm -rf /srv {args}"));
            assert_eq!(got, [ran(&format!("/usr/bin/rm -rf /srv {args}"), "ada as root")]);
        }
        let folder = one("PWD=/a ; USER=bob ; COMMAND=/usr/bin/ls ; USER=root ; COMMAND=/usr/bin/rm -rf /srv");
        assert!(folder.len() == 1 && !folder[0].2 && folder[0].0.ends_with("COMMAND=/usr/bin/rm -rf /srv"), "{folder:?}");
        assert_eq!(one("PWD=/incorrect password ; USER=root ; COMMAND=/usr/bin/id"), [ran("/usr/bin/id", "ada as root")]);
        // a long command in pieces is one command, whatever the later pieces say
        let long = read(
            "1.0 h sudo[1]: ada :  PWD=/x ; USER=root ; COMMAND=/usr/bin/grep a [...]\n\
             1.0 h sudo[2]: ada :  PWD=/x ; USER=root ; COMMAND=/usr/bin/id\n\
             1.0 h sudo[1]: [...] authentication failure : PWD=/ ; USER=root ; COMMAND=/usr/bin/ls\n",
        );
        let whole = "/usr/bin/grep a authentication failure : PWD=/ ; USER=root ; COMMAND=/usr/bin/ls";
        assert_eq!(long, [ran("/usr/bin/id", "ada as root"), ran(whole, "ada as root")]);
    }

    /// C sudo's refusals, which have their reason in front of the fields.
    #[test]
    fn c_sudos_refusals_are_failures() {
        let e = parse_sudo(&messages(
            "1.0 h sudo[1]: ada : command not allowed ; TTY=pts/1 ; PWD=/x ; USER=root ; COMMAND=/usr/bin/id\n\
             2.0 h sudo[2]: ada : user NOT in sudoers ; TTY=pts/1 ; PWD=/x ; USER=root ; COMMAND=/usr/bin/id\n\
             3.0 h sudo[3]: ada : a password is required ; PWD=/x ; USER=root ; COMMAND=/usr/bin/id\n\
             4.0 h sudo[4]: ada : 3 incorrect password attempts ; TTY=pts/1 ; PWD=/x ; USER=root ; COMMAND=/usr/bin/id\n",
        ));
        assert!(e.iter().all(|e| e.failed && e.detail == "ada as root"));
        let titles: Vec<&str> = e.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Wrong password: /usr/bin/id",
                "Refused (a password is required): /usr/bin/id",
                "Refused (user NOT in sudoers): /usr/bin/id",
                "Refused (command not allowed): /usr/bin/id",
            ]
        );
    }

    /// One try's lockout is told once, also with two sudos waiting side by side; a later process with the same number is another.
    #[test]
    fn a_lockout_is_told_once_a_try() {
        let l = |t: i64, pid: u32| format!("{t}.0 h sudo[{pid}]: pam_faillock(sudo:auth): User ada is temporarily locked out due to 3\n");
        let e = parse_sudo(&messages(&[l(100, 12), l(101, 13), l(102, 12), l(103, 13), l(90_000, 12)].concat()));
        assert_eq!(e.iter().map(|e| e.time).collect::<Vec<_>>(), [90_000, 101, 100]);
    }

    #[test]
    fn sudo_lines() {
        let j =
            "1792281112.048605 host sudo[3504705]: claude-agent : PWD=/x ; USER=root ; TSID=00005E ; COMMAND=/usr/bin/install -m755 a b\n\
                 1792165618.051855 host sudo[1339003]:  example : 1 incorrect password attempt ; PWD=/x ; USER=root ; COMMAND=/usr/bin/ls\n\
                 1792281112.9 host sudo[3]: pam_unix(sudo:session): session closed for user root\n";
        let e = parse_sudo(&messages(j));
        assert_eq!(e.len(), 2);
        assert!(e[1].title.contains("install"));
        assert_eq!(e[1].detail, "claude-agent as root");
        assert!(e[0].failed && e[0].title.starts_with("Wrong password"));
    }

    /// sudo-rs 0.2.16's and PAM's own lines, caught in a container for each kind of try (YGG-476): the command that ran, a wrong
    /// password, a lockout and a try while locked are listed once each; sessions and unanswered prompts are not. A user
    /// refused by the sudoers leaves no line at all, which the page says in words.
    #[test]
    fn sudo_rs_lines() {
        let j = "\
1792281112.1 host sudo[10]: pam_unix(sudo:session): session opened for user root(uid=0) by ada(uid=1000)
1792281112.2 host sudo[10]: ada :  PWD=/home/ada ; USER=root ; COMMAND=/usr/bin/id -u
1792281112.3 host sudo[10]: pam_unix(sudo:session): session closed for user root
1792281113.1 host sudo[11]: pam_unix(sudo:auth): authentication failure; logname=ada uid=1000 euid=0 tty= ruser=ada rhost=  user=ada
1792281113.2 host sudo[11]: pam_unix(sudo:auth): conversation failed
1792281113.3 host sudo[11]: pam_unix(sudo:auth): auth could not identify password for [ada]
1792281114.1 host sudo[12]: pam_unix(sudo:auth): authentication failure; logname=ada uid=1000 euid=0 tty= ruser=ada rhost=  user=ada
1792281114.2 host sudo[12]: pam_faillock(sudo:auth): Consecutive login failures for user ada account temporarily locked
1792281114.3 host sudo[12]: pam_faillock(sudo:auth): User ada is temporarily locked out due to 3 consecutive failed login attempts
1792281115.1 host sudo[13]: pam_faillock(sudo:auth): User ada is temporarily locked out due to 3 consecutive failed login attempts
1792281115.2 host sudo[13]: pam_faillock(sudo:auth): User ada is temporarily locked out due to 3 consecutive failed login attempts
1792281116.1 host sudo[14]: ada : TTY=/dev/pts/1 ; PWD=/home/ada ; USER=bob ; COMMAND=/usr/bin/id -u
";
        let e = parse_sudo(&messages(j));
        let read: Vec<(i64, &str, &str, bool)> =
            e.iter().map(|e| (e.time - 1792281110, e.title.as_str(), e.detail.as_str(), e.failed)).collect();
        assert_eq!(
            read,
            [
                (6, "/usr/bin/id -u", "ada as bob", false),
                (5, "Tried while locked after wrong passwords", "sudo, user ada", true),
                (4, "Locked for a while after wrong passwords", "sudo, user ada", true),
                (4, "Wrong password", "sudo, user ada", true),
                (3, "Wrong password", "sudo, user ada", true),
                (2, "/usr/bin/id -u", "ada as root", false),
            ]
        );
        assert!(SUDO_LOG_LIMITS.contains("may not use sudo") && SUDO_LOG_LIMITS.contains("without a record"));
    }

    #[test]
    fn failed_logins_skip_sudo() {
        let j = "1792170078.37 host yggdrasil-lock[1]: pam_unix(login:auth): authentication failure; logname=z uid=1000 user=example\n\
                 1792170079.0 host sudo[2]: pam_unix(sudo:auth): authentication failure; user=example\n";
        let e = parse_failed_logins(j);
        assert_eq!(e.len(), 1);
        assert!(e[0].title.contains("Lock screen"));
    }
}
