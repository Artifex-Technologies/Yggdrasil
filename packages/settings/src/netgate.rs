//! Settings > Wi-Fi & Network > Connect before sign-in: Heimdall's heimdall-net-gate (Heimdall's docs/NET_GATE.md and
//! docs/CONTRACTS.md). Saved networks are the system's and come up at power-on; with this off, the gate holds networking off
//! until a person signs in, and again once the last one has signed out.
//!
//! - **Read**, by any account: `heimdall-net-gate get`, one JSON line. No answer (Heimdall is not installed, or one from
//!   before the gate): the row is not shown.
//! - **Change**: `pkexec /usr/bin/heimdall-net-gate set yes|no` (the administrator's password).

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

pub fn set(connect_before: bool) -> Result<(), String> {
    sys::act("pkexec", &set_command(connect_before)).map_err(|e| {
        // closing the password box is not an error to explain
        if e.contains("Request dismissed") || e.contains("Not authorized") {
            String::new()
        } else {
            e
        }
    })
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
}
