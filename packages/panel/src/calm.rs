//! The power saver, for calm mode (YGG-699): power-profiles-daemon (or tuned's stand-in for it) says on the system bus when the
//! profile changes. Nothing is asked again and again, and a daemon that does not run is not started by the question.

use crate::quick::PPD;
use std::collections::HashMap;
use zbus::zvariant::OwnedValue;

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// Tells `told` whether the power saver is in use: once at the start, then at every change, on a thread of its own, until it
/// says false.
pub fn watch(told: impl Fn(bool) -> bool + Send + 'static) {
    std::thread::spawn(move || {
        _ = crate::bus::system().and_then(|b| follow(b.build()?, &told));
    });
}

fn follow(conn: zbus::blocking::Connection, told: &impl Fn(bool) -> bool) -> zbus::Result<()> {
    let [name, path, iface] = PPD;
    let dbus = zbus::blocking::fdo::DBusProxy::new(&conn)?;
    for rule in [
        format!("type='signal',sender='{name}',path='{path}',interface='{PROPERTIES}',member='PropertiesChanged'"),
        format!("type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{name}'"),
    ] {
        dbus.add_match_rule(zbus::MatchRule::try_from(rule.as_str())?)?;
    }
    // (listened to before the first question: a change between the two is heard)
    let signals = zbus::blocking::MessageIterator::from(&conn);
    let now = || -> bool {
        let there = zbus::names::BusName::try_from(name).is_ok_and(|n| dbus.name_has_owner(n).unwrap_or(false));
        let ask = || conn.call_method(Some(name), path, Some(PROPERTIES), "Get", &(iface, "ActiveProfile")).ok();
        there && ask().and_then(|m| m.body().deserialize::<OwnedValue>().ok()).is_some_and(|v| is_saver(&v))
    };
    let mut last = now();
    if !told(last) {
        return Ok(());
    }
    for msg in signals.flatten() {
        let on = match msg.header().member().map(|m| m.as_str()) {
            Some("PropertiesChanged") => {
                let Ok((_, changed, _)) = msg.body().deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>() else { continue };
                let Some(profile) = changed.get("ActiveProfile") else { continue };
                is_saver(profile)
            }
            // the daemon came or went
            Some("NameOwnerChanged") => now(),
            _ => continue,
        };
        if on != last && !told(on) {
            return Ok(());
        }
        last = on;
    }
    Ok(())
}

fn is_saver(profile: &OwnedValue) -> bool {
    <&str>::try_from(profile).is_ok_and(|p| p == "power-saver")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// power-profiles-daemon as far as the panel needs it.
    struct Daemon(String);

    #[zbus::interface(name = "net.hadess.PowerProfiles")]
    impl Daemon {
        #[zbus(property)]
        fn active_profile(&self) -> String {
            self.0.clone()
        }

        #[zbus(property)]
        fn set_active_profile(&mut self, v: String) {
            self.0 = v;
        }
    }

    /// On a bus of the test's own: no daemon, one that starts in the power saver, changes of the profile (another mode is no
    /// news), and one that goes away. The question starts no daemon.
    #[test]
    fn the_power_saver_is_told_of_as_it_comes_and_goes() {
        let dir = std::env::temp_dir().join(format!("ygg-calm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.display();
        let conf = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={d}/bus</listen><servicedir>{d}</servicedir>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>"#
        );
        std::fs::write(dir.join("conf"), conf).unwrap();
        // one that could be started, and must not be
        let service = format!("[D-BUS Service]\nName={}\nExec=/usr/bin/touch {d}/started\n", PPD[0]);
        std::fs::write(dir.join("ppd.service"), service).unwrap();
        let mut daemon = std::process::Command::new("dbus-daemon");
        daemon.arg(format!("--config-file={d}/conf")).arg("--nofork");
        // it never outlives the test, however that ends
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut daemon, || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            })
        };
        let mut daemon = daemon.spawn().expect("dbus-daemon (the dbus package) runs");
        let (since, long) = (Instant::now(), Duration::from_secs(30));
        let connect = || loop {
            match std::os::unix::net::UnixStream::connect(dir.join("bus")) {
                Ok(bus) => break zbus::blocking::connection::Builder::async_io_unix_stream(bus).build().unwrap(),
                Err(e) => assert!(since.elapsed() < long, "no bus: {e}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let (tell, told) = std::sync::mpsc::channel();
        let conn = connect();
        std::thread::spawn(move || follow(conn, &move |on| tell.send(on).is_ok()));
        let next = || told.recv_timeout(long).expect("told of");
        assert!(!next(), "no daemon");
        assert!(!dir.join("started").exists());

        let ppd = connect();
        ppd.object_server().at(PPD[1], Daemon("power-saver".into())).unwrap();
        ppd.request_name(PPD[0]).unwrap();
        assert!(next(), "one that starts in the power saver");
        let other = connect();
        let set = |v: &str| {
            let v = zbus::zvariant::Value::from(v);
            other.call_method(Some(PPD[0]), PPD[1], Some(PROPERTIES), "Set", &(PPD[2], "ActiveProfile", v)).unwrap();
        };
        set("balanced");
        assert!(!next());
        set("performance");
        set("power-saver");
        assert!(next());
        ppd.release_name(PPD[0]).unwrap();
        assert!(!next(), "the daemon went");
        assert!(told.try_recv().is_err());
        let _ = (daemon.kill(), daemon.wait());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
