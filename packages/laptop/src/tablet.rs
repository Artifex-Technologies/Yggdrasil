//! Tablet mode and screen rotation on a 2-in-1 (`/usr/lib/yggdrasil/tablet watch`, started with the session).
//!
//! - Tablet mode comes from the laptop's switch (SW_TABLET_MODE). The compositor gets the switch's events and runs `tablet
//!   mode on` / `tablet mode off`, which tell the watcher over its socket; at start a ThinkPad's thinkpad_acpi says where it
//!   is. Folded into a tablet, the built-in screen follows the accelerometer; opened as a laptop it goes back upright. A
//!   screen with an accelerometer and no switch (a tablet) always follows it.
//! - Rotation: the accelerometer through iio-sensor-proxy, claimed only while it is followed (so the sensor sleeps otherwise);
//!   the turn is given to the compositor for the built-in screen (eDP/DSI) through its control socket (`transform NAME N`).
//!   The compositor turns the touchscreen and the built-in pen with the screen itself, so a touch lands under the finger,
//!   and keeps the turn when Settings' file is read again: nothing needs turning twice.
//! - The lock (Settings > Displays, `tablet lock on`): the screen stays as it is now. Kept in ~/.config/yggdrasil/tablet.conf.
//! - The on-screen keyboard (wvkbd, an online component in Agora: "On-screen keyboard"): shown in tablet mode while no keyboard
//!   is plugged in by USB or Bluetooth, closed otherwise. `keyboard = off` in tablet.conf never shows it there.
//! - On demand (YGG-32): `osk toggle` on the socket (yggdrasil-osk: Super+Ctrl+O and the top bar's keyboard button) shows it or
//!   hides it, whatever tablet mode says, until the laptop is folded or opened again. On a computer without tablet mode no
//!   watcher runs, and yggdrasil-osk keeps the keyboard itself (a watcher with no screen to turn) until it is asked to hide it.
//! - Folding has to hold (YGG-437): tablet mode is believed only once the switch has said so for `SETTLE` and, on a ThinkPad,
//!   thinkpad_acpi still says so then; opened, the laptop is upright at once. An X1 Yoga's switches report tablet mode for a
//!   moment when the open laptop is only moved, and each report reaches the watcher as its own `tablet mode` command, so they
//!   may also arrive out of order: before this, a nudge turned the screen with the keyboard still in use.
//! - `keyboard?` on the socket answers `yes` while the keyboard is wanted: the lock screen then shows its own (packages/lock).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use yggdrasil_wm::own::Own;
use yggdrasil_wm::Screen;

/// The on-screen keyboard: wvkbd's international layout (from the AUR, through Agora's "On-screen keyboard").
pub const OSK: &str = yggdrasil_conf::osk::PROGRAM;

/// Which way up the screen is held, as iio-sensor-proxy names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Normal,
    LeftUp,
    BottomUp,
    RightUp,
}

impl Orientation {
    /// iio-sensor-proxy's AccelerometerOrientation; "undefined" (lying flat) and anything else is None: the screen stays.
    pub fn parse(s: &str) -> Option<Orientation> {
        match s {
            "normal" => Some(Orientation::Normal),
            "left-up" => Some(Orientation::LeftUp),
            "bottom-up" => Some(Orientation::BottomUp),
            "right-up" => Some(Orientation::RightUp),
            _ => None,
        }
    }

    /// The screen's transform (wl_output's numbering): the picture turned 90° counter-clockwise for each
    /// step, as GNOME does for the same readings.
    pub fn transform(self) -> u32 {
        match self {
            Orientation::Normal => 0,
            Orientation::LeftUp => 1,
            Orientation::BottomUp => 2,
            Orientation::RightUp => 3,
        }
    }
}

/// ~/.config/yggdrasil/tablet.conf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conf {
    /// The screen stays as it is (Settings > Displays > Lock rotation).
    pub rotation_lock: bool,
    /// The on-screen keyboard shows in tablet mode.
    pub keyboard: bool,
}

impl Default for Conf {
    fn default() -> Conf {
        Conf { rotation_lock: false, keyboard: true }
    }
}

impl Conf {
    /// `rotation-lock = on`, `keyboard = off`; anything else is left at its default.
    pub fn parse(text: &str) -> Conf {
        let mut c = Conf::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let on = match v.trim() {
                "on" | "true" | "yes" | "1" => true,
                "off" | "false" | "no" | "0" => false,
                _ => continue,
            };
            match k.trim() {
                "rotation-lock" => c.rotation_lock = on,
                "keyboard" => c.keyboard = on,
                _ => {}
            }
        }
        c
    }

    pub fn text(&self) -> String {
        let w = |b: bool| if b { "on" } else { "off" };
        format!(
            "# Written by Settings > Displays (tablet mode and rotation on a 2-in-1).\nrotation-lock = {}\nkeyboard = {}\n",
            w(self.rotation_lock),
            w(self.keyboard)
        )
    }

    pub fn path() -> PathBuf {
        yggdrasil_conf::dirs::config().join("tablet.conf")
    }

    pub fn load(path: &Path) -> Conf {
        std::fs::read_to_string(path).map(|t| Conf::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, self.text()).map_err(|e| e.to_string())
    }
}

/// What the watcher knows, and what it wants from it.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// The laptop has a tablet-mode switch (without one, a screen with an accelerometer is a tablet).
    pub has_switch: bool,
    /// Folded into a tablet, as the switch last said.
    pub tablet: bool,
    /// The accelerometer's last reading (None: lying flat, or not read yet).
    pub orientation: Option<Orientation>,
    pub conf: Conf,
    /// A keyboard plugged in by USB or Bluetooth.
    pub plugged_keyboard: bool,
    /// The turn the screen should have now (kept while locked).
    pub rotation: u32,
    /// The keyboard shown (true) or hidden on demand (`osk toggle`), until tablet mode changes; None: as tablet mode says.
    pub asked: Option<bool>,
}

impl State {
    /// Used as a tablet: folded, or a tablet without a switch.
    pub fn as_tablet(&self) -> bool {
        !self.has_switch || self.tablet
    }

    /// The accelerometer is read (and so claimed from iio-sensor-proxy).
    pub fn follows(&self) -> bool {
        self.as_tablet() && !self.conf.rotation_lock
    }

    /// The turn wanted: upright as a laptop; as a tablet the accelerometer's, unless locked (then it stays) or lying flat.
    pub fn wanted(&self) -> u32 {
        if !self.as_tablet() {
            0
        } else if self.conf.rotation_lock {
            self.rotation
        } else {
            self.orientation.map(Orientation::transform).unwrap_or(self.rotation)
        }
    }

    /// The on-screen keyboard is shown: as asked on demand, else folded into a tablet (a switch said so), with no keyboard
    /// plugged in, not turned off.
    pub fn keyboard(&self) -> bool {
        self.asked.unwrap_or(self.has_switch && self.tablet && !self.plugged_keyboard && self.conf.keyboard)
    }
}

/// The built-in screen: a laptop's panel (eDP) or a tablet's (DSI), switched on.
pub fn panel(screens: &[Screen]) -> Option<&Screen> {
    screens.iter().find(|s| !s.disabled && (s.name.starts_with("eDP") || s.name.starts_with("DSI")))
}

/// A turn the watcher works with (as the device is held: the accelerometer's, 0 upright) as the screen's own turn: added to
/// the turn the panel is mounted with in its case (YGG-160: a tablet's or handheld's panel sits turned, and the compositor
/// turns it upright by default), as Mutter combines its logical and panel transforms. Rotations only (0 to 3).
pub fn on_screen(mounted: u32, held: u32) -> u32 {
    (mounted % 4 + held % 4) % 4
}

/// The other way: the turn as the device is held, from the screen's own.
pub fn held(mounted: u32, on_screen: u32) -> u32 {
    (on_screen % 4 + 4 - mounted % 4) % 4
}

/// The built-in screen's name and the turn its panel is mounted with.
fn panel_and_mount(o: &Own) -> Option<(String, u32)> {
    let name = panel(&o.screens_all())?.name.clone();
    let mounted = o.mounted().into_iter().find(|(n, _)| *n == name).map_or(0, |(_, t)| t);
    Some((name, mounted))
}

/// Turns the built-in screen to `transform` as the device is held (its touchscreen and pen turn with it in the compositor).
pub fn rotate(o: &Own, transform: u32) -> Result<(), String> {
    let (name, mounted) = panel_and_mount(o).ok_or("no built-in screen")?;
    o.set_transform(&name, on_screen(mounted, transform))
}

/// The built-in screen's turn now, as the device is held.
pub fn current(o: &Own) -> Option<u32> {
    let (name, mounted) = panel_and_mount(o)?;
    o.transforms().into_iter().find(|(n, _)| *n == name).map(|(_, t)| held(mounted, t))
}

/// What the watcher hears.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The switch: folded into a tablet (true) or opened (false).
    Mode(bool),
    /// The accelerometer's new reading.
    Orientation(Option<Orientation>),
    /// tablet.conf changed (Settings).
    Conf,
    /// A device came or went in /dev/input (a keyboard plugged in?).
    Inputs,
    /// The on-screen keyboard on demand: shown (Some(true)), hidden, or the other way from now (None).
    Osk(Option<bool>),
}

/// A line on the watcher's socket.
pub fn parse_command(line: &str) -> Option<Event> {
    match line.trim() {
        "mode on" => Some(Event::Mode(true)),
        "mode off" => Some(Event::Mode(false)),
        "conf" => Some(Event::Conf),
        "osk on" => Some(Event::Osk(Some(true))),
        "osk off" => Some(Event::Osk(Some(false))),
        "osk toggle" => Some(Event::Osk(None)),
        _ => None,
    }
}

/// The watcher's socket in the runtime folder.
pub fn socket_path(runtime: &Path) -> PathBuf {
    runtime.join("yggdrasil-tablet.sock")
}

/// Tells a running watcher (`tablet mode on`, `tablet lock on`). Ok(false) when none runs.
pub fn tell(runtime: &Path, line: &str) -> Result<bool, String> {
    let p = socket_path(runtime);
    if !yggdrasil_wm::sock::ours(&p) {
        return Ok(false);
    }
    match yggdrasil_wm::sock::request(&p, format!("{line}\n").as_bytes(), Duration::from_secs(2)) {
        Some(a) if a.trim() == "ok" => Ok(true),
        Some(a) => Err(a.trim().to_string()),
        None => Ok(false),
    }
}

/// Listens on the socket; each line it understands is passed on, and `keyboard?` is answered from `wants` (`yes` or `no`).
pub fn listen(path: &Path, tx: Sender<Event>, wants: Arc<AtomicBool>) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            let _ = BufReader::new(std::io::Read::take(&c, 256)).read_line(&mut line);
            let answer = match parse_command(&line) {
                None if line.trim() == "keyboard?" => {
                    if wants.load(Ordering::Relaxed) {
                        "yes\n"
                    } else {
                        "no\n"
                    }
                }
                Some(e) => {
                    if tx.send(e).is_err() {
                        return;
                    }
                    "ok\n"
                }
                None => "unknown command\n",
            };
            let _ = c.write_all(answer.as_bytes());
        }
    });
    Ok(())
}

/// Devices coming and going in /dev/input (inotify: no polling).
pub fn watch_inputs(dir: &Path, tx: Sender<Event>) {
    let Ok(mut ino) = inotify::Inotify::init() else { return };
    if ino.watches().add(dir, inotify::WatchMask::CREATE | inotify::WatchMask::DELETE).is_err() {
        return;
    }
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(events) = ino.read_events_blocking(&mut buf) {
            if events.into_iter().any(|e| e.name.is_some_and(|n| n.to_string_lossy().starts_with("event")))
                && tx.send(Event::Inputs).is_err()
            {
                return;
            }
        }
    });
}

/// iio-sensor-proxy's accelerometer on the system bus (or a stand-in on another connection, in tests).
pub struct Accel {
    proxy: zbus::blocking::Proxy<'static>,
    claimed: bool,
}

impl Accel {
    pub fn new(conn: &zbus::blocking::Connection) -> zbus::Result<Accel> {
        let proxy = zbus::blocking::Proxy::new(conn, "net.hadess.SensorProxy", "/net/hadess/SensorProxy", "net.hadess.SensorProxy")?;
        Ok(Accel { proxy, claimed: false })
    }

    pub fn present(&self) -> bool {
        self.proxy.get_property::<bool>("HasAccelerometer").unwrap_or(false)
    }

    /// Readings start (true) or stop; iio-sensor-proxy stops reading the sensor when nobody holds a claim.
    pub fn claim(&mut self, on: bool) -> Result<(), String> {
        if on != self.claimed {
            self.proxy.call_method(if on { "ClaimAccelerometer" } else { "ReleaseAccelerometer" }, &()).map_err(|e| e.to_string())?;
            self.claimed = on;
        }
        Ok(())
    }

    pub fn orientation(&self) -> Option<Orientation> {
        self.proxy.get_property::<String>("AccelerometerOrientation").ok().and_then(|o| Orientation::parse(&o))
    }

    /// Each new reading, passed on.
    pub fn watch(&self, tx: Sender<Event>) {
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            for change in p.receive_property_changed::<String>("AccelerometerOrientation") {
                if let Ok(o) = change.get() {
                    if tx.send(Event::Orientation(Orientation::parse(&o))).is_err() {
                        return;
                    }
                }
            }
        });
    }
}

/// The on-screen keyboard's process: started to show it, ended to hide it (it uses nothing while hidden).
pub struct Osk {
    pub command: Vec<String>,
    child: Option<Child>,
}

impl Osk {
    pub fn new(command: Vec<String>) -> Osk {
        Osk { command, child: None }
    }

    /// It is shown now (the process runs).
    pub fn shown(&mut self) -> bool {
        match &mut self.child {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    }

    pub fn set(&mut self, show: bool) -> Result<(), String> {
        if show == self.shown() {
            return Ok(());
        }
        if show {
            let (prog, args) = self.command.split_first().ok_or("no keyboard program")?;
            if !Path::new(prog).exists() {
                return Err(format!("{prog} isn't installed. Install \"On-screen keyboard\" from Agora"));
            }
            self.child = Some(Command::new(prog).args(args).spawn().map_err(|e| e.to_string())?);
        } else if let Some(mut c) = self.child.take() {
            unsafe { libc::kill(c.id() as libc::pid_t, libc::SIGTERM) };
            let _ = c.wait();
        }
        Ok(())
    }
}

impl Drop for Osk {
    fn drop(&mut self) {
        let _ = self.set(false);
    }
}

/// The watcher: the state, and the compositor, accelerometer and keyboard it acts through.
pub struct Watcher {
    pub state: State,
    /// The compositor, when one is found
    pub own: Option<Own>,
    pub accel: Option<Accel>,
    pub osk: Osk,
    /// /sys's root (the keyboards are looked for there again after each /dev/input change).
    pub root: PathBuf,
    pub conf_path: PathBuf,
    /// The turn the compositor has (None: unknown, turn it again).
    pub applied: Option<u32>,
    /// What went wrong last, said once.
    last_error: Option<String>,
    /// The keyboard is wanted now (`keyboard?` on the socket).
    pub wants: Arc<AtomicBool>,
    /// How long the switch must say tablet mode before it is believed (`SETTLE`; tests set their own).
    pub settle: Duration,
    /// The switch said tablet mode at this moment and has not said otherwise since; not believed yet.
    folding: Option<Instant>,
}

/// How long a 2-in-1's switch must hold tablet mode before the screen follows the accelerometer (YGG-437).
pub const SETTLE: Duration = Duration::from_millis(1500);

impl Watcher {
    pub fn new(state: State, own: Option<Own>, accel: Option<Accel>, osk: Osk, root: PathBuf, conf_path: PathBuf) -> Watcher {
        let applied = own.as_ref().and_then(current);
        let mut state = state;
        if let Some(a) = applied {
            state.rotation = a;
        }
        Watcher {
            state,
            own,
            accel,
            osk,
            root,
            conf_path,
            applied,
            last_error: None,
            wants: Arc::new(AtomicBool::new(false)),
            settle: SETTLE,
            folding: None,
        }
    }

    fn note(&mut self, r: Result<(), String>) {
        match r {
            Ok(()) => self.last_error = None,
            Err(e) => {
                if self.last_error.as_ref() != Some(&e) {
                    eprintln!("tablet: {e}");
                }
                self.last_error = Some(e);
            }
        }
    }

    pub fn handle(&mut self, e: Event) {
        match e {
            // folded: believed once it has held (settle_at); opened: at once, and tablet mode decides the keyboard again
            Event::Mode(true) => {
                if !self.state.tablet && self.folding.is_none() {
                    self.folding = Some(Instant::now());
                }
            }
            Event::Mode(false) => {
                self.folding = None;
                if self.state.tablet {
                    self.state.asked = None;
                }
                self.state.tablet = false;
            }
            Event::Osk(want) => self.state.asked = Some(want.unwrap_or(!self.osk.shown())),
            Event::Orientation(o) => self.state.orientation = o,
            Event::Conf => self.state.conf = Conf::load(&self.conf_path),
            Event::Inputs => self.state.plugged_keyboard = crate::sysfs::plugged_keyboard(&self.root),
        }
    }

    /// Tablet mode said `settle` ago and not taken back is believed, unless a ThinkPad's thinkpad_acpi says it is open after all
    /// (a report that came late, or a moment's flicker).
    pub fn settle_at(&mut self, now: Instant) {
        let Some(since) = self.folding else { return };
        if now.saturating_duration_since(since) < self.settle {
            return;
        }
        self.folding = None;
        if crate::sysfs::thinkpad_tablet_mode(&self.root) == Some(false) {
            return;
        }
        self.state.asked = None;
        self.state.tablet = true;
    }

    /// How long until a fold said is believed (the watcher's loop wakes then); None: nothing waiting.
    pub fn wait(&self) -> Option<Duration> {
        self.folding.map(|since| self.settle.saturating_sub(since.elapsed()))
    }

    /// Brings the screen, the accelerometer's claim and the keyboard in line with the state.
    pub fn step(&mut self) {
        self.settle_at(Instant::now());
        let follows = self.state.follows();
        if let Some(a) = &mut self.accel {
            let r = a.claim(follows);
            if r.is_ok() && follows {
                // the reading at the moment of the claim (the changes follow as signals)
                if let Some(o) = a.orientation() {
                    self.state.orientation = Some(o);
                }
            }
            self.note(r);
        }
        let want = self.state.wanted();
        self.state.rotation = want;
        if self.applied != Some(want) {
            if let Some(r) = self.own.as_ref().map(|o| rotate(o, want)) {
                if r.is_ok() {
                    self.applied = Some(want);
                }
                self.note(r);
            }
        }
        let show = self.state.keyboard();
        self.wants.store(show, Ordering::Relaxed);
        let r = self.osk.set(show);
        self.note(r);
    }
}

/// On a computer where no watcher runs (no tablet mode): shows the on-screen keyboard and keeps it until `osk toggle` or `osk
/// off` on the watcher's socket hides it (yggdrasil-osk pressed again), answering `keyboard?` meanwhile; then the socket goes.
/// A watcher with no screen, sensor or keyboard list: nothing but the keyboard.
pub fn hold(runtime: &Path, osk: Osk) -> Result<(), String> {
    let state = State {
        has_switch: false,
        tablet: false,
        orientation: None,
        conf: Conf::default(),
        plugged_keyboard: false,
        rotation: 0,
        asked: Some(true),
    };
    let mut w = Watcher::new(state, None, None, osk, PathBuf::new(), PathBuf::new());
    let path = socket_path(runtime);
    let (tx, rx) = std::sync::mpsc::channel();
    listen(&path, tx, w.wants.clone()).map_err(|e| e.to_string())?;
    let r = loop {
        w.step();
        if let Some(e) = w.last_error.take() {
            break Err(e);
        }
        if !w.osk.shown() {
            break Ok(());
        }
        match rx.recv() {
            // tablet.conf is the watcher's: nothing here reads it
            Ok(Event::Conf) => {}
            Ok(e) => w.handle(e),
            Err(_) => break Ok(()),
        }
    };
    let _ = std::fs::remove_file(&path);
    r
}

/// The top bar's keyboard button (`yggdrasil-osk --bar`, the add-on yggdrasil-osk.conf): the icon alone while wvkbd is installed,
/// hidden ("off") while it is not.
pub fn bar_json(installed: bool) -> &'static str {
    if installed {
        "{}"
    } else {
        r#"{"state": "off"}"#
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, transform: u32) -> Screen {
        Screen {
            id: Some(0),
            name: name.into(),
            make: String::new(),
            model: String::new(),
            x: 0,
            y: 0,
            width: 2880,
            height: 1800,
            scale: Some(1.75),
            transform,
            reserved: [0; 4],
            focused: true,
            disabled: false,
            copy_of: None,
            varies: false,
            active_workspace: Some(1),
            refresh: Some(60.001),
            modes: vec![],
        }
    }

    fn yoga() -> State {
        State {
            has_switch: true,
            tablet: false,
            orientation: None,
            conf: Conf::default(),
            plugged_keyboard: false,
            rotation: 0,
            asked: None,
        }
    }

    /// A stand-in for the compositor's control socket: the laptop's screen (eDP-1, upright at first) and its turn; every
    /// command asked is kept.
    fn fake_own(dir: &Path) -> (Own, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        fake_own_mounted(dir, None)
    }

    /// The same with a panel mounted turned in its case (`mounted`: the compositor's answer, and the screen's turn at the start);
    /// None: a compositor that does not know the command.
    fn fake_own_mounted(dir: &Path, mounted: Option<u32>) -> (Own, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::sync::{Arc, Mutex};
        let ctl = dir.join("yggdrasil-compositor-test.ctl");
        let listener = UnixListener::bind(&ctl).unwrap();
        let asked = Arc::new(Mutex::new(vec![]));
        let seen = asked.clone();
        std::thread::spawn(move || {
            let mut turn = mounted.unwrap_or(0);
            for mut s in listener.incoming().map_while(Result::ok) {
                let mut line = String::new();
                if BufReader::new(&s).read_line(&mut line).is_err() {
                    continue;
                }
                let line = line.trim().to_string();
                let answer = match line.split(' ').collect::<Vec<_>>().as_slice() {
                    ["screens", "all"] => {
                        "eDP-1\t0,0\t1920x1200\t1.25\t0,28,0,76\tfocused\t60.00\t1920x1200@60.00Hz\ton\tAUO\tpanel\nok\n".to_string()
                    }
                    ["transform"] => format!("eDP-1\t{turn}\nok\n"),
                    ["mounted"] => match mounted {
                        Some(m) => format!("eDP-1\t{m}\nok\n"),
                        None => "error: unknown command\n".to_string(),
                    },
                    ["transform", "eDP-1", n] => match n.parse::<u32>() {
                        Ok(n) if n < 8 => {
                            turn = n;
                            "ok\n".to_string()
                        }
                        _ => "error: not a turn\n".to_string(),
                    },
                    _ => "error: unknown\n".to_string(),
                };
                seen.lock().unwrap().push(line);
                let _ = s.write_all(answer.as_bytes());
            }
        });
        (Own { ctl }, asked)
    }

    #[test]
    fn the_screen_is_turned_through_the_compositors_control_socket() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-tablet-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (own, asked) = fake_own(&dir);
        let turns = |asked: &std::sync::Mutex<Vec<String>>| -> Vec<String> {
            asked.lock().unwrap().iter().filter(|l| l.starts_with("transform ")).cloned().collect()
        };
        // folded into a tablet, held with its left edge up
        let mut state = yoga();
        state.tablet = true;
        state.orientation = Some(Orientation::LeftUp);
        let mut w = Watcher::new(state, Some(own), None, Osk::new(vec!["true".into()]), dir.clone(), dir.join("tablet.conf"));
        assert_eq!(w.applied, Some(0), "the turn the compositor has at the start");
        w.step();
        assert_eq!(turns(&asked), ["transform eDP-1 1"]);
        assert_eq!(w.applied, Some(1));
        // nothing changed: nothing asked again
        w.step();
        assert_eq!(turns(&asked).len(), 1);
        // opened as a laptop again: upright
        w.handle(Event::Mode(false));
        w.step();
        assert_eq!(turns(&asked), ["transform eDP-1 1", "transform eDP-1 0"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// YGG-160: a panel mounted turned in its case keeps its turn under the accelerometer's: each reading is added to it.
    #[test]
    fn a_panel_mounted_turned_is_turned_from_its_own_upright() {
        // every mount with every reading: the screen gets their sum, and reads back as the reading
        for mounted in 0..4 {
            for reading in 0..4 {
                assert_eq!(on_screen(mounted, reading), (mounted + reading) % 4);
                assert_eq!(held(mounted, on_screen(mounted, reading)), reading, "mount {mounted}, reading {reading}");
            }
        }
        let dir = std::env::temp_dir().join(format!("yggdrasil-tablet-mounted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // a panel mounted with its right side up (3): the compositor starts it at 3, upright as the device is held
        let (own, asked) = fake_own_mounted(&dir, Some(3));
        let turns = || -> Vec<String> { asked.lock().unwrap().iter().filter(|l| l.starts_with("transform ")).cloned().collect() };
        let mut state = yoga();
        state.tablet = true;
        state.orientation = Some(Orientation::LeftUp);
        let mut w = Watcher::new(state, Some(own), None, Osk::new(vec!["true".into()]), dir.clone(), dir.join("tablet.conf"));
        assert_eq!(w.applied, Some(0), "upright as held, though the screen's own turn is 3");
        w.step();
        assert_eq!(turns(), ["transform eDP-1 0"], "the reading (1) on the mount (3)");
        w.handle(Event::Mode(false));
        w.step();
        assert_eq!(turns(), ["transform eDP-1 0", "transform eDP-1 3"], "opened as a laptop: back to the mount's upright, not 0");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn readings_turn_the_screen_as_gnome_does() {
        assert_eq!(
            ["normal", "left-up", "bottom-up", "right-up"].map(|s| Orientation::parse(s).map(Orientation::transform)),
            [Some(0), Some(1), Some(2), Some(3)]
        );
        assert_eq!(Orientation::parse("undefined"), None);
        assert_eq!(Orientation::parse(""), None);
    }

    #[test]
    fn a_laptop_stays_upright_and_a_tablet_follows_unless_locked() {
        let mut s = yoga();
        s.orientation = Some(Orientation::LeftUp);
        assert!(!s.follows() && s.wanted() == 0 && !s.keyboard(), "opened as a laptop: upright, no keyboard, sensor asleep");
        s.tablet = true;
        assert!(s.follows() && s.wanted() == 1 && s.keyboard(), "folded: follows, and the keyboard shows");
        s.rotation = 1;
        s.orientation = None;
        assert_eq!(s.wanted(), 1, "lying flat: stays as it was");
        s.conf.rotation_lock = true;
        s.orientation = Some(Orientation::BottomUp);
        assert!(!s.follows() && s.wanted() == 1, "locked: stays, and the sensor is let go");
        s.plugged_keyboard = true;
        assert!(!s.keyboard(), "a keyboard is plugged in: none on the screen");
        s.plugged_keyboard = false;
        s.conf.keyboard = false;
        assert!(!s.keyboard(), "turned off in tablet.conf");
        s.tablet = false;
        assert_eq!(s.wanted(), 0, "opened again: upright even while locked");
        let tablet = State { has_switch: false, orientation: Some(Orientation::RightUp), ..yoga() };
        assert!(tablet.follows() && tablet.wanted() == 3 && !tablet.keyboard(), "no switch: a tablet; no switch to say a keyboard is gone");
    }

    #[test]
    fn the_settings_file_is_read_and_written() {
        assert_eq!(Conf::parse(""), Conf::default());
        let c = Conf::parse("# x\nrotation-lock = on\nkeyboard=off\nrotation-lock: maybe\nother = 1\n");
        assert_eq!(c, Conf { rotation_lock: true, keyboard: false });
        assert_eq!(Conf::parse(&c.text()), c);
        let d = std::env::temp_dir().join(format!("ygg-tablet-conf-{}", std::process::id()));
        let p = d.join("yggdrasil/tablet.conf");
        assert_eq!(Conf::load(&p), Conf::default(), "no file: the defaults");
        c.save(&p).unwrap();
        assert_eq!(Conf::load(&p), c);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_built_in_screen_is_the_one_turned() {
        let screens = vec![Screen { name: "DP-1".into(), ..screen("DP-1", 0) }, screen("eDP-1", 0)];
        assert_eq!(panel(&screens).map(|s| s.name.as_str()), Some("eDP-1"));
        assert_eq!(panel(&[screen("DSI-1", 0)]).map(|s| s.name.as_str()), Some("DSI-1"), "a tablet's own screen");
        assert!(panel(&[Screen { disabled: true, ..screen("eDP-1", 0) }]).is_none(), "lid closed and the panel off: nothing to turn");
        assert!(panel(&[screen("DP-1", 0)]).is_none());
    }

    #[test]
    fn socket_lines() {
        assert_eq!(parse_command("mode on\n"), Some(Event::Mode(true)));
        assert_eq!(parse_command("mode off"), Some(Event::Mode(false)));
        assert_eq!(parse_command("conf"), Some(Event::Conf));
        assert_eq!(parse_command("osk toggle"), Some(Event::Osk(None)));
        assert_eq!(parse_command("osk on\n"), Some(Event::Osk(Some(true))));
        assert_eq!(parse_command("osk off"), Some(Event::Osk(Some(false))));
        assert_eq!(parse_command("rm -rf"), None);
    }

    #[test]
    fn the_keyboard_on_demand_toggles_over_what_tablet_mode_says_until_it_changes() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-tablet-osk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let keyboard = Osk::new(vec!["/usr/bin/sleep".into(), "30".into()]);
        let mut w = Watcher::new(yoga(), None, None, keyboard, dir.clone(), dir.join("tablet.conf"));
        // folding believed at once here (the wait has its own test)
        w.settle = Duration::ZERO;
        w.step();
        assert!(!w.osk.shown() && !w.wants.load(Ordering::Relaxed), "a laptop: no keyboard");
        // on demand: shown, then hidden again
        w.handle(Event::Osk(None));
        w.step();
        assert!(w.osk.shown() && w.wants.load(Ordering::Relaxed), "toggled on");
        w.handle(Event::Osk(None));
        w.step();
        assert!(!w.osk.shown(), "toggled off");
        // folded: shown by tablet mode; a toggle hides it while folded, and folding again lets tablet mode decide
        w.handle(Event::Mode(true));
        w.step();
        assert!(w.osk.shown());
        w.handle(Event::Osk(None));
        w.step();
        assert!(!w.osk.shown() && !w.wants.load(Ordering::Relaxed), "hidden on demand in tablet mode");
        w.handle(Event::Mode(true));
        w.step();
        assert!(!w.osk.shown(), "the same mode again changes nothing");
        w.handle(Event::Mode(false));
        w.handle(Event::Mode(true));
        w.step();
        assert!(w.osk.shown(), "folded again: tablet mode decides");
        w.handle(Event::Osk(Some(true)));
        w.step();
        assert!(w.osk.shown(), "on is on");
        w.handle(Event::Mode(false));
        w.step();
        assert!(!w.osk.shown(), "opened as a laptop: gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// YGG-437: an open laptop moved a little makes its switch say tablet mode for a moment (an X1 Yoga), and the reports may
    /// come late or out of order: the screen turns only once tablet mode has held, and not when thinkpad_acpi says it is open.
    #[test]
    fn the_screen_turns_only_once_tablet_mode_has_held() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-tablet-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (own, asked) = fake_own(&dir);
        let turns = || -> Vec<String> { asked.lock().unwrap().iter().filter(|l| l.starts_with("transform ")).cloned().collect() };
        let mut state = yoga();
        state.orientation = Some(Orientation::LeftUp);
        let mut w = Watcher::new(state, Some(own), None, Osk::new(vec!["true".into()]), dir.clone(), dir.join("tablet.conf"));
        let t0 = Instant::now();
        // a nudge: on, then off before it has held
        w.handle(Event::Mode(true));
        assert!(w.wait().is_some_and(|d| d <= SETTLE), "woken when it would have held");
        w.settle_at(t0 + SETTLE / 2);
        w.handle(Event::Mode(false));
        w.settle_at(t0 + SETTLE * 2);
        w.step();
        assert!(!w.state.tablet && turns().is_empty(), "nudged: still a laptop, upright: {:?}", turns());
        assert_eq!(w.wait(), None);
        // a late "on" after the "off" while thinkpad_acpi says it is open: not believed
        let acpi = dir.join("sys/devices/platform/thinkpad_acpi");
        std::fs::create_dir_all(&acpi).unwrap();
        std::fs::write(acpi.join("hotkey_tablet_mode"), "0\n").unwrap();
        w.handle(Event::Mode(true));
        w.settle_at(Instant::now() + SETTLE);
        w.step();
        assert!(!w.state.tablet && turns().is_empty(), "thinkpad_acpi says open: {:?}", turns());
        // really folded: held, and thinkpad_acpi agrees; the screen follows the accelerometer
        std::fs::write(acpi.join("hotkey_tablet_mode"), "1\n").unwrap();
        w.handle(Event::Mode(true));
        w.handle(Event::Mode(true));
        w.settle_at(Instant::now() + SETTLE);
        w.step();
        assert!(w.state.tablet);
        assert_eq!(turns(), ["transform eDP-1 1"]);
        // opened: upright at once
        w.handle(Event::Mode(false));
        w.step();
        assert_eq!(turns(), ["transform eDP-1 1", "transform eDP-1 0"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_keyboard_process_starts_and_ends_with_tablet_mode() {
        let mut osk = Osk::new(vec!["/usr/bin/sleep".into(), "30".into()]);
        assert!(!osk.shown());
        osk.set(true).unwrap();
        let pid = osk.child.as_ref().unwrap().id();
        osk.set(true).unwrap();
        assert_eq!(osk.child.as_ref().unwrap().id(), pid, "shown once, not twice");
        osk.set(false).unwrap();
        assert!(!osk.shown() && osk.child.is_none());
        let mut missing = Osk::new(vec!["/nonexistent/wvkbd-mobintl".into()]);
        assert!(missing.set(true).unwrap_err().contains("Agora"), "not installed: said so, nothing started");
        assert!(missing.set(false).is_ok());
    }
}
