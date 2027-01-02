//! Settings > Wi-Fi & network > Connect before sign-in: Heimdall's heimdall-net-gate (Heimdall's docs/NET_GATE.md and
//! docs/CONTRACTS.md). Saved networks are the system's and come up at power-on; with this off, the gate holds networking off
//! until a person signs in, and again once the last one has signed out.
//!
//! - **Read**, by any account: `heimdall-net-gate get`, one JSON line. No answer (Heimdall is not installed, or one from
//!   before the gate): the row is not shown.
//! - **Change**: `pkexec /usr/bin/heimdall-net-gate set yes|no` (the administrator's password). `set no` can succeed and still warn
//!   (the computer may lose a disk it has over the network): each line is shown under the row.

use crate::holds_ui::Root;
use crate::sys;

const BIN: &str = "/usr/bin/heimdall-net-gate";

/// Whether networks may connect before a sign-in, from the gate's answer; None when it is not one.
pub fn parse(json: &str) -> Option<bool> {
    serde_json::from_str::<serde_json::Value>(json).ok()?.get("connect_before_signin")?.as_bool()
}

/// The setting as the gate has it; None without the gate.
pub fn read() -> Option<bool> {
    // (a fixture answers for the bare name; the real program is asked by its path, as pkexec is)
    let get = if crate::fixture::get().is_some() { "heimdall-net-gate" } else { BIN };
    parse(&sys::run(get, &["get"])?)
}

/// What is run to change it.
pub fn set_command(connect_before: bool) -> [&'static str; 3] {
    [BIN, "set", if connect_before { "yes" } else { "no" }]
}

/// Changes it. What the gate warned of though it did what was asked, a line each: only for `set no`, as what `set yes` writes there
/// is a report and no warning.
pub fn set(root: &Root, connect_before: bool) -> Result<Vec<String>, String> {
    if crate::fixture::get().is_some() {
        return sys::act("pkexec", &set_command(connect_before)).map(|()| vec![]);
    }
    let r = root.run(&set_command(connect_before).map(String::from))?;
    let said = r.err.trim();
    match r.code {
        Some(0) if connect_before => Ok(vec![]),
        Some(0) => Ok(said.lines().map(warning).filter(|l| !l.is_empty()).collect()),
        // closing the password box is not an error to explain
        _ if said.contains("Request dismissed") || said.contains("Not authorized") => Err(String::new()),
        _ => Err(said.to_string()),
    }
}

/// A line of the gate's as a sentence of its own: without its name in front, which is a program's.
fn warning(line: &str) -> String {
    let text = crate::security::plain_text(line.trim().trim_start_matches("heimdall-net-gate:"), 500);
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gates_answer_is_read() {
        // Heimdall's own lines (its docs/NET_GATE.md and tests/cli_netgate.rs)
        assert_eq!(parse(r#"{"connect_before_signin":true,"source":"setting","signed_in":true,"gated":false}"#), Some(true));
        assert_eq!(parse(r#"{"connect_before_signin":false,"source":"os","signed_in":null,"gated":null}"#), Some(false));
        // anything else is no answer, so no row
        for junk in ["", "heimdalld: unknown command", "{}", r#"{"connect_before_signin":"yes"}"#, "[true]"] {
            assert_eq!(parse(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn the_change_is_the_gates_set_through_the_password_box() {
        assert_eq!(set_command(true), ["/usr/bin/heimdall-net-gate", "set", "yes"]);
        assert_eq!(set_command(false), ["/usr/bin/heimdall-net-gate", "set", "no"]);
    }

    /// `set no` that worked and warns: every line is shown. What `set yes` writes in the same place is no warning.
    #[test]
    fn a_warning_of_a_change_that_worked_is_shown() {
        let dir = std::env::temp_dir().join(format!("ygg-netgate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("pkexec");
        let root = Root { pkexec: vec!["/bin/sh".into(), script.display().to_string()] };
        let gate = |code: i32, err: &str| std::fs::write(&script, format!("printf '{err}' >&2\nexit {code}\n")).unwrap();
        let lines = "heimdall-net-gate: the next time you log out, your computer may lose a disk.\\n\\n\
                     heimdall-net-gate: networking is kept off in memory only\\n";
        gate(0, lines);
        let warned = ["The next time you log out, your computer may lose a disk.", "Networking is kept off in memory only"];
        assert_eq!(set(&root, false).unwrap(), warned);
        assert_eq!(set(&root, true), Ok(vec![]));
        gate(0, "");
        assert_eq!(set(&root, false), Ok(vec![]));
        gate(1, "heimdall-net-gate: the disk is full\\n");
        assert_eq!(set(&root, false), Err("heimdall-net-gate: the disk is full".into()));
        gate(126, "Error executing command as another user: Request dismissed\\n");
        assert_eq!(set(&root, false), Err(String::new()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
