//! yggdrasil-lights: the lighting service. The lights of RGB equipment show what Settings > Peripherals > Lighting saved
//! (`~/.config/yggdrasil/lighting.conf`; by default the desktop's accent colour).
//!
//!   yggdrasil-lights apply   once: every attached device is told what it should show, where that differs from what it shows
//!   yggdrasil-lights plan    what `apply` would send now, one line each; nothing is sent
//!   yggdrasil-lights watch   apply, then again whenever a device is plugged in, OpenRazer's daemon starts, or the choice or
//!                            the desktop's accent colour changes (started with the session)
//!
//! While the idle watch has the lights off for a dimmed screen (its record in the state folder), colours and effects are
//! still sent and no brightness is: the lights stay off until someone is back.
//!
//! Devices run their effects themselves, so nothing runs between two changes: `watch` waits on the session bus and on the
//! settings folder and looks at nothing meanwhile. Razer devices are reached through OpenRazer's daemon (lights::razer); the
//! daemon is never started from here, and without it there is nothing to do.

use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use lights::{plan, razer};
use yggdrasil_conf::lighting::LightingConf;

const ME: &str = "yggdrasil-lights";
/// A device that was just plugged in is ready a moment after OpenRazer says so; several changes in a row are one.
const SETTLE: Duration = Duration::from_millis(1200);

/// The desktop's accent colour: the one chosen in Appearance, else the operating system's.
fn accent() -> [u8; 3] {
    yggdrasil_conf::appearance::load().accent.unwrap_or_else(yggdrasil_conf::integrations::default_accent)
}

/// What the attached devices must be told so that they show the saved choice (nothing without OpenRazer's daemon).
fn changes(bus: &zbus::blocking::Connection) -> Result<Vec<(String, razer::Change)>, String> {
    if !razer::running(bus) {
        return Ok(vec![]);
    }
    let devices = razer::list_on(bus)?;
    // while the screen is dimmed and the idle watch has the lights off, they stay off (it puts each brightness back)
    Ok(plan::while_held_off(plan::razer_changes(&LightingConf::load(), accent(), &devices), yggdrasil_conf::lighting::held_off()))
}

/// Every attached device told what it should show. The number of changes sent.
fn apply() -> Result<usize, String> {
    let bus = razer::session()?;
    let changes = changes(&bus)?;
    let mut failed = vec![];
    for (id, change) in &changes {
        if let Err(e) = razer::apply_on(&bus, id, change) {
            failed.push(e);
        }
    }
    match failed.first() {
        Some(e) => Err(format!("{} of {} changes were not taken: {e}", failed.len(), changes.len())),
        None => Ok(changes.len()),
    }
}

fn apply_and_say(why: &str) {
    match apply() {
        Ok(0) => {}
        Ok(n) => eprintln!("{ME}: {why}: {n} change(s) sent"),
        Err(e) => eprintln!("{ME}: {why}: {e}"),
    }
}

/// OpenRazer's daemon appearing on the bus, and its "a device was added": each a word on the channel.
fn watch_bus(tx: Sender<&'static str>) {
    std::thread::spawn(move || {
        let Ok(bus) = zbus::blocking::Connection::session() else { return };
        // the daemon itself starting (at sign-in it may come after this service)
        let owner = tx.clone();
        let conn = bus.clone();
        std::thread::spawn(move || {
            let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else { return };
            let Ok(changes) = dbus.receive_name_owner_changed() else { return };
            for c in changes {
                let Ok(a) = c.args() else { continue };
                if a.name() == razer::BUS && a.new_owner().is_some() && owner.send("the daemon started").is_err() {
                    return;
                }
            }
        });
        let Ok(rule) =
            zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(razer::BUS).and_then(|b| b.member("device_added"))
        else {
            return;
        };
        let Ok(iter) = zbus::blocking::MessageIterator::for_match_rule(rule.build(), &bus, None) else { return };
        for _ in iter.flatten() {
            if tx.send("a device was plugged in").is_err() {
                return;
            }
        }
    });
}

/// lighting.conf or appearance.conf written in the settings folder: a word on the channel.
fn watch_settings(tx: Sender<&'static str>) {
    std::thread::spawn(move || {
        let dir = yggdrasil_conf::dirs::config();
        let _ = std::fs::create_dir_all(&dir);
        let Ok(mut ino) = inotify::Inotify::init() else { return };
        let mask = inotify::WatchMask::CLOSE_WRITE | inotify::WatchMask::MOVED_TO | inotify::WatchMask::CREATE;
        if ino.watches().add(&dir, mask).is_err() {
            return;
        }
        let mut buf = [0u8; 4096];
        while let Ok(events) = ino.read_events_blocking(&mut buf) {
            let ours = events.filter_map(|e| e.name.map(|n| n.to_os_string())).any(|n| n == "lighting.conf" || n == "appearance.conf");
            if ours && tx.send("the choice changed").is_err() {
                return;
            }
        }
    });
}

fn watch() -> ! {
    apply_and_say("at the start");
    let (tx, rx) = mpsc::channel();
    watch_bus(tx.clone());
    watch_settings(tx);
    loop {
        let Ok(why) = rx.recv() else { std::process::exit(1) };
        // what follows at once belongs to the same change
        while rx.recv_timeout(SETTLE).is_ok() {}
        apply_and_say(why);
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("apply") => match apply() {
            Ok(n) => println!("{n} change(s) sent"),
            Err(e) => {
                eprintln!("{ME}: {e}");
                std::process::exit(1)
            }
        },
        Some("plan") => match razer::session().and_then(|bus| changes(&bus)) {
            Ok(changes) if changes.is_empty() => println!("nothing to send: every light shows the saved choice"),
            Ok(changes) => changes.iter().for_each(|(id, change)| println!("{id}: {change:?}")),
            Err(e) => {
                eprintln!("{ME}: {e}");
                std::process::exit(1)
            }
        },
        Some("watch") => watch(),
        _ => {
            eprintln!("usage: {ME} apply | plan | watch");
            std::process::exit(2)
        }
    }
}
