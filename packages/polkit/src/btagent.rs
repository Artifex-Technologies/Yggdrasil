//! The Bluetooth pairing agent: when a device pairs, BlueZ asks it to show or confirm a code, or to type one. It opens the same box
//! as the other questions (one process per question). Only BlueZ itself may ask: a call from any other program is refused.
//! Already paired devices may use their services without asking; anything else is asked about.

use std::sync::Arc;

use zbus::blocking::connection::Builder;
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use crate::agent::Bridge;
use crate::service::{Question, Service};

const OBJECT_PATH: &str = "/org/yggdrasil/BluetoothAgent";
const BLUEZ: &str = "org.bluez";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
pub enum BtError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
    Canceled(String),
}

/// A six-digit passkey as people read it ("012345").
pub fn passkey_text(p: u32) -> String {
    format!("{:06}", p % 1_000_000)
}

/// A PIN typed for an old device: digits or letters, 1 to 16 characters.
pub fn valid_pin(s: &str) -> bool {
    (1..=16).contains(&s.chars().count()) && s.chars().all(|c| c.is_ascii_alphanumeric())
}

/// What BlueZ waits for an answer to, one at a time, and a code it only has shown.
const ASKED: &str = "asked";
const SHOWN: &str = "shown";

struct BtAgent(Arc<Service>);

impl BtAgent {
    /// Only BlueZ may ask.
    fn question(&self, hdr: &zbus::message::Header<'_>, kind: &str) -> Result<Question, BtError> {
        self.0.question(hdr, kind).ok_or_else(not_bluez)
    }
}

fn not_bluez() -> BtError {
    BtError::Rejected("only BlueZ may ask".into())
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl BtAgent {
    /// BlueZ unregisters this agent; what it still asked it has taken back before.
    fn release(&self) {}

    async fn request_pin_code(
        &self,
        device: OwnedObjectPath,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> Result<String, BtError> {
        let question = self.question(&hdr, ASKED)?;
        let name = device_name(conn, &device).await;
        let pin = blocking::unblock(move || {
            ask_text(
                &question,
                &format!("Pairing with “{name}”"),
                "Enter the PIN shown on the device or in its manual (often 0000).",
                "PIN",
            )
        })
        .await;
        pin.filter(|p| valid_pin(p)).ok_or_else(|| BtError::Rejected("no PIN".into()))
    }

    async fn display_pin_code(
        &self,
        device: OwnedObjectPath,
        pincode: String,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> Result<(), BtError> {
        let question = self.question(&hdr, ASKED)?;
        let name = device_name(conn, &device).await;
        blocking::unblock(move || {
            show(&question, &format!("Pairing with “{name}”"), &format!("Type {pincode} on “{name}”, then press Enter."))
        })
        .await;
        Ok(())
    }

    async fn request_passkey(
        &self,
        device: OwnedObjectPath,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> Result<u32, BtError> {
        let question = self.question(&hdr, ASKED)?;
        let name = device_name(conn, &device).await;
        let t = blocking::unblock(move || {
            ask_text(&question, &format!("Pairing with “{name}”"), "Enter the six-digit code shown on the device.", "Code")
        })
        .await;
        t.and_then(|t| t.trim().parse::<u32>().ok()).filter(|n| *n <= 999_999).ok_or_else(|| BtError::Rejected("no code".into()))
    }

    async fn display_passkey(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        entered: u16,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> Result<(), BtError> {
        let question = self.question(&hdr, SHOWN)?;
        // called again for every key typed on the device; the box is shown once
        if entered == 0 {
            let name = device_name(conn, &device).await;
            let code = passkey_text(passkey);
            blocking::unblock(move || {
                show(&question, &format!("Pairing with “{name}”"), &format!("Type {code} on “{name}”, then press Enter."))
            })
            .await;
        }
        Ok(())
    }

    async fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> Result<(), BtError> {
        let question = self.question(&hdr, ASKED)?;
        let name = device_name(conn, &device).await;
        let code = passkey_text(passkey);
        let yes = blocking::unblock(move || {
            confirm(&question, &format!("Pair with “{name}”?"), &format!("Make sure “{name}” shows {code}."), "Pair")
        })
        .await;
        if yes {
            Ok(())
        } else {
            Err(BtError::Rejected("not confirmed".into()))
        }
    }

    async fn request_authorization(
        &self,
        device: OwnedObjectPath,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> Result<(), BtError> {
        let question = self.question(&hdr, ASKED)?;
        let name = device_name(conn, &device).await;
        let yes = blocking::unblock(move || {
            confirm(&question, &format!("Pair with “{name}”?"), &format!("“{name}” wants to pair with your computer."), "Pair")
        })
        .await;
        if yes {
            Ok(())
        } else {
            Err(BtError::Rejected("not allowed".into()))
        }
    }

    async fn authorize_service(
        &self,
        device: OwnedObjectPath,
        _uuid: String,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> Result<(), BtError> {
        let question = self.question(&hdr, ASKED)?;
        // a device you paired (or marked trusted) may use its services; anything else is asked about
        if device_flag(conn, &device, "Paired").await || device_flag(conn, &device, "Trusted").await {
            return Ok(());
        }
        let name = device_name(conn, &device).await;
        let yes = blocking::unblock(move || {
            confirm(
                &question,
                &format!("Allow “{name}”?"),
                &format!("“{name}” wants to connect to your computer, but it isn't paired."),
                "Allow",
            )
        })
        .await;
        if yes {
            Ok(())
        } else {
            Err(BtError::Rejected("not allowed".into()))
        }
    }

    /// BlueZ does not say which question it means: the one it waits for. Its manual has this for the code of DisplayPasskey too, so
    /// without such a question it is for that.
    fn cancel(&self, #[zbus(header)] hdr: zbus::message::Header<'_>) -> Result<(), BtError> {
        if self.0.cancel(&hdr, ASKED).ok_or_else(not_bluez)? == 0 {
            self.0.cancel(&hdr, SHOWN);
        }
        Ok(())
    }
}

async fn device_prop(conn: &zbus::Connection, device: &OwnedObjectPath, prop: &str) -> Option<zbus::zvariant::OwnedValue> {
    let p = zbus::fdo::PropertiesProxy::builder(conn).destination(BLUEZ).ok()?.path(device.as_ref()).ok()?.build().await.ok()?;
    p.get(zbus::names::InterfaceName::try_from("org.bluez.Device1").ok()?, prop).await.ok()
}

async fn device_name(conn: &zbus::Connection, device: &OwnedObjectPath) -> String {
    let n = device_prop(conn, device, "Alias").await.and_then(|v| String::try_from(v).ok()).unwrap_or_default();
    let n: String = n.chars().filter(|c| !c.is_control()).take(60).collect();
    if n.trim().is_empty() {
        "a Bluetooth device".into()
    } else {
        n
    }
}

async fn device_flag(conn: &zbus::Connection, device: &OwnedObjectPath, prop: &str) -> bool {
    device_prop(conn, device, prop).await.and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn ask_text(question: &Question, title: &str, text: &str, label: &str) -> Option<String> {
    let mut b = Bridge::open(question).ok()?;
    b.send(serde_json::json!({"t": "begin", "kind": "bluetooth", "title": title, "message": text, "action_id": "", "user": ""}));
    let a = crate::helper::Ui::prompt(&mut b, label, true);
    b.close();
    a
}

fn confirm(question: &Question, title: &str, text: &str, button: &str) -> bool {
    let Ok(mut b) = Bridge::open(question) else { return false };
    b.send(serde_json::json!({"t": "begin", "kind": "bluetooth", "title": title, "message": text, "action_id": "", "user": ""}));
    let yes = b.confirm(button);
    b.close();
    yes
}

/// Shows a code until BlueZ cancels (pairing finished or failed) or the person closes the box.
fn show(question: &Question, title: &str, text: &str) {
    let Ok(mut b) = Bridge::open(question) else { return };
    b.send(serde_json::json!({"t": "begin", "kind": "bluetooth", "title": title, "message": text, "action_id": "", "user": ""}));
    b.confirm("Close");
    b.close();
}

/// Puts the agent on this connection, as the one BlueZ asks first.
pub fn service(bus: Builder<'static>) -> zbus::Result<(Builder<'static>, Arc<Service>)> {
    let sign_up = |conn: &Connection, bluez: &str| {
        let (manager, path) = (Some("org.bluez.AgentManager1"), ObjectPath::try_from(OBJECT_PATH)?);
        conn.call_method(Some(bluez), "/org/bluez", manager, "RegisterAgent", &(&path, "KeyboardDisplay"))?;
        let _ = conn.call_method(Some(bluez), "/org/bluez", manager, "RequestDefaultAgent", &path);
        Ok(true)
    };
    let bluez = Service::new(BLUEZ, "Bluetooth pairing agent", Box::new(sign_up));
    Ok((bus.serve_at(OBJECT_PATH, BtAgent(bluez.clone()))?, bluez))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_read_like_codes() {
        assert_eq!(passkey_text(42), "000042");
        assert_eq!(passkey_text(999_999), "999999");
        assert!(valid_pin("0000") && valid_pin("abc123"));
        assert!(!valid_pin("") && !valid_pin("12 34") && !valid_pin(&"1".repeat(17)));
    }
}
