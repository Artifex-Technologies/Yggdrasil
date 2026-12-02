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
//! settings and state folders and looks at nothing meanwhile. The one exception is an effect a device lacks and takes frames
//! for (flame; stars and breathing on a mouse): `watch` draws it, lights::draw::FPS frames a second, on a thread of its own,
//! only while it is chosen, the device is there and the lights are not held off for a dimmed screen. `apply` and `plan`
//! never draw. Razer devices are reached through OpenRazer's daemon (lights::razer); the daemon is never started from here,
//! and without it there is nothing to do. Its own syncing of effects across devices is turned off (it would repeat every
//! frame's call on the other devices).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use lights::draw::{self, Cmd, Job};
use lights::{plan, razer};
use yggdrasil_conf::lighting::{self, LightingConf};

const ME: &str = "yggdrasil-lights";
/// A device that was just plugged in is ready a moment after OpenRazer says so; several changes in a row are one.
const SETTLE: Duration = Duration::from_millis(1200);

/// The desktop's accent colour: the one chosen in Appearance, else the operating system's.
fn accent() -> [u8; 3] {
    yggdrasil_conf::appearance::load().accent.unwrap_or_else(yggdrasil_conf::integrations::default_accent)
}

/// Changes for devices: (the device's id on the bus, the change).
type Changes = Vec<(String, razer::Change)>;

/// What the attached devices must be told so that they show the saved choice, and what is drawn for them (nothing without
/// OpenRazer's daemon). `stopped`: devices whose drawing ends now; they show the last frame until their effect is sent again,
/// so what they say they show counts for nothing.
fn changes(bus: &zbus::blocking::Connection, stopped: &[String]) -> Result<(Changes, Vec<Job>), String> {
    if !razer::running(bus) {
        return Ok((vec![], vec![]));
    }
    let mut devices = razer::list_on(bus)?;
    let (conf, accent) = (LightingConf::load(), accent());
    let jobs = plan::drawn(&conf, accent, &devices);
    for d in devices.iter_mut().filter(|d| stopped.contains(&d.id) && !jobs.iter().any(|j| j.id == d.id)) {
        d.zones.iter_mut().for_each(|z| z.effect = None);
    }
    // while the screen is dimmed and the idle watch has the lights off, they stay off (it puts each brightness back)
    Ok((plan::while_held_off(plan::razer_changes(&conf, accent, &devices), lighting::held_off()), jobs))
}

/// The service's drawing: the thread that draws, and the devices it draws for now.
#[derive(Default)]
struct Drawing {
    tx: Option<Sender<Cmd>>,
    ids: Vec<String>,
}

impl Drawing {
    /// The jobs drawn from now on; returns once the old ones' frames have stopped. The thread starts at the first job.
    fn set(&mut self, jobs: Vec<Job>) {
        if jobs.is_empty() && self.tx.is_none() {
            return;
        }
        let tx = self.tx.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || match razer::session() {
                Ok(bus) => draw::run(rx, |id, frame| razer::draw_on(&bus, id, frame)),
                Err(e) => eprintln!("{ME}: nothing is drawn: {e}"),
            });
            tx
        });
        self.ids = jobs.iter().map(|j| j.id.clone()).collect();
        let (done, wait) = mpsc::channel();
        if tx.send(Cmd::Jobs(jobs, done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(5));
        }
        self.hold();
    }

    /// Nothing drawn while the idle watch holds the lights off, or while the screen is locked.
    fn hold(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Cmd::Hold(held(lighting::held_off(), LOCKED.load(Ordering::Relaxed))));
        }
    }
}

/// Every attached device told what it should show, and (with `drawing`) the drawn effects started or stopped first. The
/// number of changes sent.
fn apply(drawing: Option<&mut Drawing>) -> Result<usize, String> {
    let bus = razer::session()?;
    if razer::running(&bus) {
        if let Ok(true) = razer::unsync(&bus) {
            eprintln!("{ME}: OpenRazer's own syncing of effects is turned off (Settings' \"All devices together\" does it)");
        }
    }
    let stopped = drawing.as_ref().map(|d| d.ids.clone()).unwrap_or_default();
    let (changes, jobs) = changes(&bus, &stopped)?;
    if let Some(d) = drawing {
        d.set(jobs);
    }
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

fn apply_and_say(why: &str, drawing: &mut Drawing) {
    match apply(Some(drawing)) {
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

/// The idle watch's record of lights held off came or went (the state folder), or the screen was locked or unlocked.
const HELD: &str = "the lights are held off, or back";

/// The screen is locked: logind's LockedHint for this session, which the compositor sets as it locks and unlocks.
static LOCKED: AtomicBool = AtomicBool::new(false);

/// Whether drawing pauses: while the idle watch holds the lights off (the screen dimmed), and while the screen is locked
/// (YGG-227: a lock by hand, Super+L, comes before any dimming).
fn held(held_off: bool, locked: bool) -> bool {
    held_off || locked
}

/// The session locked or unlocked (logind's LockedHint on the system bus, as signals): a word on the channel. Without
/// logind, or a session to follow, nothing is watched and only the idle watch's record pauses the drawing.
fn watch_lock(tx: Sender<&'static str>) {
    std::thread::spawn(move || {
        const LOGIN: &str = "org.freedesktop.login1";
        const SESSION: &str = "org.freedesktop.login1.Session";
        let Ok(sys) = zbus::blocking::Connection::system() else { return };
        // a user service is in no session itself: "auto" is the user's display session; its signals come from its real path
        let Ok(auto) = zbus::blocking::Proxy::new(&sys, LOGIN, "/org/freedesktop/login1/session/auto", SESSION) else { return };
        let Ok(id) = auto.get_property::<String>("Id") else { return };
        let Ok(manager) = zbus::blocking::Proxy::new(&sys, LOGIN, "/org/freedesktop/login1", "org.freedesktop.login1.Manager") else {
            return;
        };
        let Ok(path) = manager.call::<_, _, zbus::zvariant::OwnedObjectPath>("GetSession", &(id,)) else { return };
        let Ok(session) = zbus::blocking::Proxy::new(&sys, LOGIN, path, SESSION) else { return };
        let changes = session.receive_property_changed::<bool>("LockedHint");
        if session.get_property::<bool>("LockedHint") == Ok(true) {
            LOCKED.store(true, Ordering::Relaxed);
            let _ = tx.send(HELD);
        }
        for c in changes {
            let Ok(locked) = c.get() else { continue };
            LOCKED.store(locked, Ordering::Relaxed);
            if tx.send(HELD).is_err() {
                return;
            }
        }
    });
}

/// lighting.conf or appearance.conf written in the settings folder, or the idle watch's record of lights held off made or
/// removed in the state folder: a word on the channel.
fn watch_settings(tx: Sender<&'static str>) {
    std::thread::spawn(move || {
        let (config, state) = (yggdrasil_conf::dirs::config(), yggdrasil_conf::dirs::state());
        let _ = std::fs::create_dir_all(&config);
        let _ = std::fs::create_dir_all(&state);
        let Ok(mut ino) = inotify::Inotify::init() else { return };
        let written = inotify::WatchMask::CLOSE_WRITE | inotify::WatchMask::MOVED_TO | inotify::WatchMask::CREATE;
        let Ok(conf) = ino.watches().add(&config, written) else { return };
        // the state folder only for the drawing, which stops while the lights are held off; without it nothing more is lost
        let _ = ino.watches().add(&state, written | inotify::WatchMask::DELETE | inotify::WatchMask::MOVED_FROM);
        let mut buf = [0u8; 4096];
        while let Ok(events) = ino.read_events_blocking(&mut buf) {
            let (mut choice, mut held) = (false, false);
            for e in events {
                let Some(name) = e.name else { continue };
                if e.wd == conf {
                    choice |= name == "lighting.conf" || name == "appearance.conf";
                } else {
                    held |= name == lighting::HELD_OFF;
                }
            }
            if (held && tx.send(HELD).is_err()) || (choice && tx.send("the choice changed").is_err()) {
                return;
            }
        }
    });
}

fn watch() -> ! {
    let mut drawing = Drawing::default();
    apply_and_say("at the start", &mut drawing);
    let (tx, rx) = mpsc::channel();
    watch_bus(tx.clone());
    watch_lock(tx.clone());
    watch_settings(tx);
    loop {
        let Ok(mut why) = rx.recv() else { std::process::exit(1) };
        // the lights held off or back: the drawing stops or goes on at once, nothing else changes
        if why == HELD {
            drawing.hold();
            continue;
        }
        // what follows at once belongs to the same change
        while let Ok(more) = rx.recv_timeout(SETTLE) {
            if more == HELD {
                drawing.hold();
            } else {
                why = more;
            }
        }
        apply_and_say(why, &mut drawing);
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("apply") => match apply(None) {
            Ok(n) => println!("{n} change(s) sent"),
            Err(e) => {
                eprintln!("{ME}: {e}");
                std::process::exit(1)
            }
        },
        Some("plan") => match razer::session().and_then(|bus| changes(&bus, &[])) {
            Ok((changes, jobs)) => {
                if changes.is_empty() {
                    println!("nothing to send: every light shows the saved choice");
                }
                changes.iter().for_each(|(id, change)| println!("{id}: {change:?}"));
                for j in jobs {
                    println!(
                        "{}: {} drawn by `watch`, {} x {} lights, {} frames a second",
                        j.id,
                        j.effect.label(),
                        j.rows,
                        j.cols,
                        draw::FPS
                    );
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// YGG-227: a drawn effect pauses while the screen is dimmed (the idle watch's record) and while it is locked by hand.
    #[test]
    fn drawing_pauses_while_dimmed_or_locked() {
        assert!(!held(false, false));
        assert!(held(true, false) && held(false, true) && held(true, true));
    }
}
