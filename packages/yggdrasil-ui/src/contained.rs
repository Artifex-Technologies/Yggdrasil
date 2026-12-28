//! The security monitor's lock on the AI assistant: while the file its integration names (`contained`) exists, the assistant was
//! stopped and does not start again until the owner releases it (Settings > Security).

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The most of the lock that is read: a reason is a sentence.
const MOST: u64 = 64 * 1024;

/// Where the lock is while the assistant is contained. None when no security monitor names one.
pub fn lock() -> Option<PathBuf> {
    yggdrasil_conf::integrations::security()?.path("contained")
}

/// What the monitor is called.
pub fn monitor() -> &'static str {
    yggdrasil_conf::integrations::security().and_then(|i| i.get("name")).unwrap_or("The security monitor")
}

/// Why the assistant is contained; None when there is no lock. A lock that cannot be read counts too, as for the assistant itself.
pub fn why(lock: &Path) -> Option<String> {
    std::fs::symlink_metadata(lock).ok()?;
    let mut text = Vec::new();
    // (a pipe laid in its place would hold the window up for ever)
    if std::fs::metadata(lock).is_ok_and(|m| m.is_file()) {
        let _ = std::fs::File::open(lock).and_then(|f| f.take(MOST).read_to_end(&mut text));
    }
    Some(reason(&String::from_utf8_lossy(&text)))
}

/// The lock's text: JSON with an optional "reason" (and "level": "emergency" after the last resort); any content counts.
pub fn reason(text: &str) -> String {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let reason = v["reason"].as_str().map(|r| r.trim().trim_end_matches('.')).filter(|r| !r.is_empty()).unwrap_or("no reason given");
    match v["level"].as_str() {
        Some("emergency") => format!("{reason} (the emergency step ran)"),
        _ => reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_locks_reason() {
        assert_eq!(reason(r#"{"reason":"planted skill","level":"contained"}"#), "planted skill");
        assert_eq!(reason(r#"{"reason":"x","level":"emergency"}"#), "x (the emergency step ran)");
        assert_eq!(reason(r#"{"reason":"It read a key. "}"#), "It read a key", "a sentence goes on after it");
        for none in ["garbage", "", r#"{"reason":""}"#, r#"{"reason":3}"#] {
            assert_eq!(reason(none), "no reason given", "{none}");
        }
    }

    #[test]
    fn any_lock_counts() {
        let dir = std::env::temp_dir().join(format!("ygg-contained-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("contained");
        assert_eq!(why(&lock), None);
        std::fs::write(&lock, "").unwrap();
        assert_eq!(why(&lock).as_deref(), Some("no reason given"), "a full disk leaves it empty");
        std::fs::write(&lock, r#"{"reason":"planted skill"}"#).unwrap();
        assert_eq!(why(&lock).as_deref(), Some("planted skill"));
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert_eq!(why(&lock).as_deref(), Some("no reason given"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
