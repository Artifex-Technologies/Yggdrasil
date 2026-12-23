//! While a join waits, nobody is asked for another password. NetworkManager asks the agents on the bus for one when the network
//! refused the first, and the desktop's agent (packages/polkit) then opens its password box over the window that has the password's
//! field, for as long as the join waits. It asks the agent of the program that joins before any other, and that one's "cancelled"
//! ends the question for all of them; nmcli does the same. About any other connection (a VPN, a company's network) it has no
//! answer, and NetworkManager asks the next agent.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

type Settings = HashMap<String, HashMap<String, OwnedValue>>;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.NetworkManager.SecretAgent")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    UserCanceled(String),
    NoSecrets(String),
}

/// For the network of this name.
struct Nobody(Vec<u8>);

impl Nobody {
    fn answer(&self, connection: &Settings) -> AgentError {
        let ssid =
            connection.get("802-11-wireless").and_then(|s| s.get("ssid")).and_then(|v| Vec::<u8>::try_from(v.try_clone().ok()?).ok());
        match ssid.as_ref() == Some(&self.0) {
            true => AgentError::UserCanceled("the password is asked for where it was typed".into()),
            false => AgentError::NoSecrets("another network is joined here".into()),
        }
    }
}

#[zbus::interface(name = "org.freedesktop.NetworkManager.SecretAgent")]
impl Nobody {
    fn get_secrets(
        &self,
        connection: Settings,
        _connection_path: OwnedObjectPath,
        _setting_name: String,
        _hints: Vec<String>,
        _flags: u32,
    ) -> Result<Settings, AgentError> {
        Err(self.answer(&connection))
    }

    fn cancel_get_secrets(&self, _connection_path: OwnedObjectPath, _setting_name: String) {}

    fn save_secrets(&self, _connection: Settings, _connection_path: OwnedObjectPath) {}

    fn delete_secrets(&self, _connection: Settings, _connection_path: OwnedObjectPath) {}
}

/// From now until `bus` is closed, for the network `ssid` that is joined over it.
pub fn is_asked(bus: &Connection, ssid: &str) -> zbus::Result<()> {
    bus.object_server().at("/org/freedesktop/NetworkManager/SecretAgent", Nobody(ssid.into()))?;
    // (a name of its own: NetworkManager takes each only once from a user)
    let id = format!("org.yggdrasil.join{}", bus.unique_name().map_or("", |n| n.trim_start_matches(':')));
    let agents = "org.freedesktop.NetworkManager.AgentManager";
    bus.call_method(Some(crate::join::NM), "/org/freedesktop/NetworkManager/AgentManager", Some(agents), "Register", &(id,))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    #[test]
    fn only_the_question_about_the_network_that_is_joined_is_cancelled() {
        let wifi = |ssid: &str| {
            let ssid = OwnedValue::try_from(Value::from(ssid.as_bytes().to_vec())).unwrap();
            HashMap::from([("802-11-wireless".to_string(), HashMap::from([("ssid".to_string(), ssid)]))])
        };
        let ends = |c: Settings| matches!(Nobody("Café".into()).answer(&c), AgentError::UserCanceled(_));
        assert!(ends(wifi("Café")));
        assert!(!ends(wifi("Company")));
        assert!(!ends(HashMap::from([("vpn".to_string(), HashMap::new())])));
    }
}
