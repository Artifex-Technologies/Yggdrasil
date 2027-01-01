//! A session that is locked with no lock screen gets one (YGG-524), and what becomes of the lock screen, the screens and the
//! screensaver when yggdrasil-idle ends and is started again: the compositor (headless), yggdrasil-idle and the lock screen as
//! the session runs them, with a stand-in for logind on a bus of the test's own.
//!
//! The compositor and the lock screen are named by variables, and the tests are skipped without them unless
//! YGGDRASIL_TEST_APPS_REQUIRED is set (CI):
//!   YGGDRASIL_COMPOSITOR    target/debug/yggdrasil-compositor
//!   YGGDRASIL_TEST_LOCK     yggdrasil-lock built with `--features test-auth` (refused otherwise: a real build asks PAM)
//!
//! Nothing here reaches the computer's own logind or desktop: every program gets an empty environment with the test's folder as
//! its home and runtime folder, this bus as its system bus, and a PATH of stand-ins: `loginctl`, which asks the stand-in logind
//! (as the real one asks the real one), `yggdrasil-lock`, which writes down that it started and becomes the test build, and a
//! screensaver that shows nothing.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry;
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedFd, OwnedObjectPath};

const MANAGER: &str = "/org/freedesktop/login1";
const SESSION: &str = "/org/freedesktop/login1/session/_31";

/// What yggdrasil-idle asks of logind's manager. Sleep is held back with one end of a pair of sockets: the other, kept here,
/// tells when it is let go.
struct Manager(Arc<Mutex<Vec<UnixStream>>>);

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    async fn get_session(&self, _id: String) -> OwnedObjectPath {
        OwnedObjectPath::try_from(SESSION).unwrap()
    }

    async fn inhibit(&self, _what: String, _who: String, _why: String, _mode: String) -> OwnedFd {
        let (kept, given) = UnixStream::pair().unwrap();
        self.0.lock().unwrap().push(kept);
        OwnedFd::from(std::os::fd::OwnedFd::from(given))
    }

    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

/// The session, which tells whoever answers for it to lock when it is asked to (as `loginctl lock-session` asks). It counts.
struct Session(Arc<AtomicUsize>);

#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl Session {
    #[zbus(name = "Lock")]
    async fn asked_to_lock(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.0.fetch_add(1, Ordering::SeqCst);
        let _ = Self::lock(&emitter).await;
    }

    #[zbus(signal)]
    async fn lock(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// A program of the test's own; it is killed with the thread that started it (the test), however that ends.
struct Running(Child);

impl Running {
    fn start(cmd: &mut Command) -> Running {
        // SAFETY: prctl is async-signal-safe and touches nothing of the parent
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            })
        };
        Running(cmd.spawn().unwrap_or_else(|e| panic!("{cmd:?}: {e}")))
    }
}

impl Running {
    /// The code it ends with, by itself.
    fn code(&mut self) -> Option<i32> {
        let from = Instant::now();
        loop {
            match self.0.try_wait().unwrap() {
                Some(status) => return status.code(),
                None => assert!(from.elapsed() < Duration::from_secs(20), "it did not end"),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn program(var: &str) -> Option<PathBuf> {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(p) if p.is_file() => Some(p),
        Some(p) => panic!("{var}={}: no such program", p.display()),
        None => {
            assert!(std::env::var_os("YGGDRASIL_TEST_APPS_REQUIRED").is_none(), "{var} is not set");
            eprintln!("skipped: {var} is not set");
            None
        }
    }
}

/// The session: its folder, its programs and what the stand-ins count. The programs end before the folder goes.
struct World {
    ctl: PathBuf,
    wayland: PathBuf,
    address: String,
    asked: Arc<AtomicUsize>,
    /// what holds sleep back, each time it was asked for
    holds: Arc<Mutex<Vec<UnixStream>>>,
    logind: zbus::blocking::Connection,
    /// yggdrasil-idle, until a test ends it
    idle: Option<Running>,
    _programs: Vec<Running>,
    dir: Dir,
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl World {
    /// The session of the test `name`, with yggdrasil-idle running. None (the test is skipped) without the programs.
    fn start(name: &str) -> Option<World> {
        let (compositor, lock) = (program("YGGDRASIL_COMPOSITOR")?, program("YGGDRASIL_TEST_LOCK")?);
        let build = std::fs::read(&lock).unwrap();
        assert!(
            build.windows(28).any(|w| w == b"YGGDRASIL_LOCK_TEST_PASSWORD"),
            "{} is not a test-auth build (cargo build --features test-auth): refused",
            lock.display()
        );
        // a hang ends the test program, and its children with it
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(150));
            eprintln!("still running after 150 s, ending the test program");
            std::process::exit(124);
        });
        let dir = Dir(std::env::temp_dir().join(format!("ygg-again-{name}-{}", std::process::id())));
        let d = dir.0.as_path();
        let _ = std::fs::remove_dir_all(d);
        for f in ["run", "home", "bin", "etc"] {
            std::fs::create_dir_all(d.join(f)).unwrap();
        }
        std::fs::set_permissions(d.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
        // the bus, with no service files: nothing installed is ever started by it
        let address = format!("unix:path={}", d.join("bus").display());
        std::fs::write(
            d.join("bus.conf"),
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>{address}</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>"#
            ),
        )
        .unwrap();
        let mut bus = Command::new("/usr/bin/dbus-daemon");
        bus.arg(format!("--config-file={}", d.join("bus.conf").display())).arg("--nofork").env_clear().stdout(Stdio::null());
        let mut programs = vec![Running::start(&mut bus)];
        // (its socket is there a moment before anybody listens on it)
        wait("the bus", 10, || UnixStream::connect(d.join("bus")).is_ok());
        let (asked, holds) = (Arc::new(AtomicUsize::new(0)), Arc::<Mutex<Vec<UnixStream>>>::default());
        let logind = zbus::blocking::connection::Builder::address(address.as_str())
            .unwrap()
            .name("org.freedesktop.login1")
            .unwrap()
            .serve_at(MANAGER, Manager(holds.clone()))
            .unwrap()
            .serve_at(SESSION, Session(asked.clone()))
            .unwrap()
            .build()
            .expect("the stand-in logind on the test's own bus");

        script(
            d,
            "loginctl",
            &format!(
                "[ \"$*\" = lock-session ] || exit 1\nexec /usr/bin/busctl --address={address} call org.freedesktop.login1 {SESSION} org.freedesktop.login1.Session Lock"
            ),
        );
        // (the lock screen finds its fonts with fc-match)
        let log = d.join("lockers");
        script(d, "yggdrasil-lock", &format!("echo $$ >> '{}'\nPATH=/usr/bin exec '{}'", log.display(), lock.display()));
        script(d, "yggdrasil-splash", &format!("echo $$ >> '{}'\nexec /usr/bin/sleep 100", d.join("screensavers").display()));

        let mut c = base(&compositor, d, &address);
        c.args(["--headless", "--size", "800x600"])
            .env("YGGDRASIL_COMPOSITOR_ETC", d.join("etc"))
            .env("YGGDRASIL_COMPOSITOR_XWAYLAND", "0");
        let mut c = Running::start(c.stdout(Stdio::piped()));
        let (mut wayland, mut ctl) = (None, None);
        let mut lines = BufReader::new(c.0.stdout.take().unwrap()).lines().map_while(Result::ok);
        while wayland.is_none() || ctl.is_none() {
            let l = lines.next().expect("the compositor starts");
            if let Some(v) = l.strip_prefix("WAYLAND_DISPLAY=") {
                wayland = Some(d.join("run").join(v));
            } else if let Some(v) = l.strip_prefix("YGGDRASIL_COMPOSITOR_CTL=") {
                ctl = Some(PathBuf::from(v));
            }
        }
        std::thread::spawn(move || lines.for_each(drop));
        programs.push(c);
        let (wayland, ctl) = (wayland.unwrap(), ctl.unwrap());
        let mut w = World { ctl, wayland, address, asked, holds, logind, idle: None, _programs: programs, dir };
        w.start_idle();
        Some(w)
    }

    /// yggdrasil-idle on the Wayland display `display` (a name in the runtime folder).
    fn idle_on(&self, display: &std::ffi::OsStr) -> Running {
        let mut idle = base(Path::new(env!("CARGO_BIN_EXE_yggdrasil-idle")), &self.dir.0, &self.address);
        idle.env("WAYLAND_DISPLAY", display)
            .env("XDG_CURRENT_DESKTOP", "Yggdrasil")
            .env("XDG_SESSION_ID", "1")
            .env("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse");
        Running::start(&mut idle)
    }

    /// yggdrasil-idle as the session starts it, and starts it again after a crash; back once it answers lock requests and
    /// holds sleep back.
    fn start_idle(&mut self) {
        let answers = || self.log().matches("yggdrasil-lock answers lock requests").count();
        let (before, holds) = (answers(), self.holds.lock().unwrap().len());
        let idle = self.idle_on(self.wayland.file_name().unwrap());
        wait("yggdrasil-idle answers lock requests", 20, || answers() > before && self.holds.lock().unwrap().len() > holds);
        self.idle = Some(idle);
    }

    /// yggdrasil-idle's log.
    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.0.join("home/.local/state/yggdrasil/idle.log")).unwrap_or_default()
    }

    /// yggdrasil-idle's settings.
    fn idle_conf(&self, text: &str) {
        let dir = self.dir.0.join("home/.config/yggdrasil");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("idle.conf"), text).unwrap();
    }

    /// The computer is about to sleep: yggdrasil-idle's word that it may.
    fn sleeps(&self) {
        let hold = self.holds.lock().unwrap().pop().expect("sleep is held back");
        self.logind.emit_signal(None::<&str>, MANAGER, "org.freedesktop.login1.Manager", "PrepareForSleep", &(true,)).unwrap();
        let mut let_go = libc::pollfd { fd: hold.as_raw_fd(), events: 0, revents: 0 };
        // SAFETY: one pollfd, of a socket that lives here
        assert_eq!(unsafe { libc::poll(&mut let_go, 1, 20_000) }, 1, "sleep is still held back");
    }

    /// The computer has woken.
    fn wakes(&self) {
        self.logind.emit_signal(None::<&str>, MANAGER, "org.freedesktop.login1.Manager", "PrepareForSleep", &(false,)).unwrap();
    }

    /// logind has the session locked, asked by somebody else (not counted: `asked`).
    fn lock_asked_for(&self) {
        self.logind.emit_signal(None::<&str>, SESSION, "org.freedesktop.login1.Session", "Lock", &()).unwrap();
    }

    /// One command on the compositor's control socket: the lines of its answer.
    fn ctl(&self, cmd: &str) -> Vec<String> {
        let mut s = UnixStream::connect(&self.ctl).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        s.write_all(format!("{cmd}\n").as_bytes()).unwrap();
        let mut lines: Vec<String> = BufReader::new(s).lines().map_while(Result::ok).collect();
        assert_eq!(lines.pop().as_deref(), Some("ok"), "{cmd}: {lines:?}");
        lines
    }

    /// The lock screens started so far, by process id.
    fn lockers(&self) -> Vec<i32> {
        self.started("lockers")
    }

    /// The process ids a stand-in wrote down.
    fn started(&self, list: &str) -> Vec<i32> {
        let text = std::fs::read_to_string(self.dir.0.join(list)).unwrap_or_default();
        text.lines().map(|l| l.parse().unwrap()).collect()
    }

    /// How often logind was asked to lock the session.
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// The lock screen is up and drawn (and there is one locker for it).
    fn lock_screen(&self) -> bool {
        self.ctl("lock") == ["locked", "HEADLESS-1\t800x600"]
    }

    fn unlock(&self) {
        // the keys count once the lock screen heard that it is locked
        wait("the password unlocks", 20, || {
            self.ctl("type correct horse");
            self.ctl("key Return");
            std::thread::sleep(Duration::from_millis(500));
            self.ctl("lock") == ["unlocked"]
        });
    }
}

/// A program under test in an environment of the test's own (the folder `d`, the bus at `address`).
fn base(bin: &Path, d: &Path, address: &str) -> Command {
    let mut c = Command::new(bin);
    c.env_clear()
        .env("PATH", d.join("bin"))
        .env("HOME", d.join("home"))
        .env("USER", "yggdrasil-test")
        .env("LANG", "C.UTF-8")
        .env("XDG_RUNTIME_DIR", d.join("run"))
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", d.join("no-bus").display()))
        .env("DBUS_SYSTEM_BUS_ADDRESS", address)
        .stdin(Stdio::null());
    c
}

/// Whether a process lives (one that has ended and is waited for by nobody yet does not).
fn lives(pid: i32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    stat.rsplit(") ").next().is_some_and(|s| !s.is_empty() && !s.starts_with(['Z', 'X']))
}

/// Ends a process that a program of this test's own started, as a crash does.
fn crash(pid: i32) {
    // SAFETY: only signals the process
    unsafe { libc::kill(pid, libc::SIGKILL) };
    wait("the process ends", 10, || !lives(pid));
}

/// A program for the PATH of the programs under test. It is put there by another process: a script this one still had open to
/// write (another thread's child may keep it so) could not be run.
fn script(dir: &Path, name: &str, body: &str) {
    let text = dir.join("text");
    std::fs::write(&text, format!("#!/bin/sh\n{body}\n")).unwrap();
    let ok = Command::new("install").args(["-m", "755"]).arg(&text).arg(dir.join("bin").join(name)).status();
    assert!(ok.is_ok_and(|s| s.success()), "{name} not written");
}

fn wait(what: &str, secs: u64, done: impl Fn() -> bool) -> Duration {
    let from = Instant::now();
    while !done() {
        assert!(from.elapsed() < Duration::from_secs(secs), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
    from.elapsed()
}

/// Another program's locker: it draws nothing.
#[derive(Default)]
struct Other {
    locked: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Other {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Other: ExtSessionLockManagerV1);

impl Dispatch<ExtSessionLockV1, ()> for Other {
    fn event(o: &mut Self, _: &ExtSessionLockV1, e: ext_session_lock_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        o.locked |= matches!(e, ext_session_lock_v1::Event::Locked);
    }
}

/// The session locked by another program's locker, for as long as the connection lives.
fn locked_by_another(w: &World) -> Connection {
    let conn = Connection::from_socket(UnixStream::connect(&w.wayland).unwrap()).unwrap();
    let (globals, mut queue) = registry_queue_init::<Other>(&conn).unwrap();
    let mgr: ExtSessionLockManagerV1 = globals.bind(&queue.handle(), 1..=1, ()).unwrap();
    mgr.lock(&queue.handle(), ());
    let mut o = Other::default();
    while !o.locked {
        queue.blocking_dispatch(&mut o).unwrap();
    }
    conn
}

/// Another program's locker locked the session and died: within a few seconds our lock screen is there and takes the password.
/// yggdrasil-idle's own is started again by yggdrasil-idle, before the compositor asks for one, and one lock screen runs at a
/// time.
#[test]
fn a_session_left_locked_without_a_lock_screen_gets_ours() {
    let Some(w) = World::start("left") else { return };

    let other = locked_by_another(&w);
    assert_eq!(w.ctl("lock"), ["locked"]);
    drop(other); // it dies
    let after = wait("our lock screen", 20, || w.lock_screen());
    assert!(after < Duration::from_secs(8), "within a few seconds: {after:?}");
    assert_eq!((w.asked(), w.lockers().len()), (1, 1), "logind was asked once, one lock screen was started");
    w.unlock();

    // Super+L, and our lock screen crashes: yggdrasil-idle has it up again before the compositor would ask
    w.ctl("key super+l");
    wait("locked by Super+L", 20, || w.lock_screen());
    assert_eq!((w.asked(), w.lockers().len()), (2, 2));
    crash(w.lockers()[1]);
    wait("a new lock screen", 20, || w.lockers().len() == 3 && w.lock_screen());
    // for longer than the compositor waits before it asks
    std::thread::sleep(Duration::from_secs(5));
    assert!(w.lock_screen());
    assert_eq!((w.asked(), w.lockers().len()), (2, 3), "nobody else was asked, no other lock screen was started");
    w.unlock();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!((w.asked(), w.lockers().len()), (2, 3), "unlocked: nothing is started again");
}

/// yggdrasil-idle crashes while its lock screen is up, and is started again: that lock screen works on, and is the only one,
/// whoever asks for the lock. Before a sleep it counts like yggdrasil-idle's own, so the computer sleeps at once. When it is
/// the one that goes, the session gets another.
#[test]
fn a_lock_screen_that_works_outlives_yggdrasil_idle() {
    let Some(mut w) = World::start("outlives") else { return };
    w.ctl("key super+l");
    wait("locked by Super+L", 20, || w.lock_screen());
    let first = w.lockers();
    drop(w.idle.take()); // it crashes
    assert!(lives(first[0]) && w.lock_screen());
    w.start_idle();
    w.lock_asked_for();
    std::thread::sleep(Duration::from_secs(2));
    w.sleeps();
    assert!(!w.log().contains("did not confirm in time"), "sleep waited for a lock screen that is there: {}", w.log());
    w.wakes();
    assert!(lives(first[0]) && w.lock_screen());
    assert_eq!((w.asked(), w.lockers()), (1, first.clone()), "no other was started, none was missed");
    w.unlock();

    // once more; it goes while nobody watches it, and the compositor asks for another as for any that goes
    w.ctl("key super+l");
    wait("locked by Super+L", 20, || w.lock_screen() && w.lockers().len() == 2);
    drop(w.idle.take());
    w.start_idle();
    crash(w.lockers()[1]);
    // (the compositor may not have noticed yet that the last one is gone)
    wait("another lock screen", 20, || w.lockers().len() == 3 && w.lock_screen());
    assert_eq!((w.asked(), w.lockers().len()), (3, 3), "asked for once, started once");
    w.unlock();
}

/// yggdrasil-idle and its lock screen are both gone (the kernel ended them for want of memory). Started again it finds the
/// session locked with nobody to unlock it, and has a lock screen up at once: the compositor, which asks less and less often,
/// is not waited for.
#[test]
fn a_session_found_locked_without_a_lock_screen_gets_one_at_once() {
    let Some(mut w) = World::start("found") else { return };
    w.ctl("key super+l");
    wait("locked by Super+L", 20, || w.lock_screen());
    drop(w.idle.take());
    crash(w.lockers()[0]);
    // nobody hears the compositor ask for one: it asks again six seconds later, and twelve after that
    wait("the compositor asks", 20, || w.asked() == 3);
    assert_eq!((w.ctl("lock"), w.lockers().len()), (vec!["locked".to_string()], 1));
    w.start_idle();
    wait("a lock screen", 20, || w.lock_screen());
    assert_eq!((w.asked(), w.lockers().len()), (3, 2), "before the compositor asked again");
    w.unlock();
}

/// A lock screen that hangs (stopped here, as one stuck for good) is replaced once somebody presses something and gets no answer:
/// the session is locked all the while, and the new one takes the password. At rest a lock screen paints nothing, and one that
/// works is left alone however much is pressed.
#[test]
fn a_lock_screen_that_hangs_is_replaced() {
    let Some(w) = World::start("hangs") else { return };
    w.ctl("key super+l");
    wait("locked by Super+L", 20, || w.lock_screen());
    // at rest: the clock's next minute is the one thing that may come
    std::thread::sleep(Duration::from_secs(3));
    let drawn = || w.ctl("frames")[0].strip_prefix("drawn ").unwrap().parse::<u64>().unwrap();
    let before = drawn();
    std::thread::sleep(Duration::from_secs(5));
    assert!(drawn() - before <= 2, "it paints at rest: {} pictures in 5 s", drawn() - before);
    // pressed for longer than one that hangs is given
    for _ in 0..24 {
        w.ctl("key shift");
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!((w.asked(), w.lockers().len(), w.lock_screen()), (1, 1, true), "it works, and stays");

    let first = w.lockers()[0];
    // SAFETY: only signals the process, one that this test's own yggdrasil-idle started
    unsafe { libc::kill(first, libc::SIGSTOP) };
    // nobody is there: it is not asked for anything
    std::thread::sleep(Duration::from_secs(3));
    let from = Instant::now();
    w.ctl("key a");
    while w.lockers().len() == 1 || !w.lock_screen() {
        assert!(from.elapsed() < Duration::from_secs(40), "no new lock screen: {:?}, {}", w.ctl("lock"), w.log());
        assert_eq!(w.ctl("lock")[0], "locked");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(from.elapsed() > Duration::from_secs(9), "it had its time to answer: {:?}", from.elapsed());
    assert!(!lives(first), "the old one is ended");
    assert_eq!((w.asked(), w.lockers().len()), (2, 2), "asked for once, started once");
    w.unlock();
}

/// What yggdrasil-idle switched off or covered for somebody who is away does not stay so without it: the screensaver, which
/// takes all input, ends with it, however that ends, and the next one switches the screens on.
#[test]
fn a_crash_of_yggdrasil_idle_leaves_no_screensaver_and_no_dark_screen() {
    let Some(mut w) = World::start("dark") else { return };
    let off = |w: &World| w.ctl("outputs")[0].contains("power=off");
    w.idle_conf("mode = act\nscreensaver = 1\ndisplay_off = 2\n");
    wait("the screensaver, then the screen off", 30, || w.started("screensavers").len() == 1 && off(&w));
    let screensaver = w.started("screensavers")[0];
    assert!(lives(screensaver));
    w.idle_conf("mode = observe\n");
    drop(w.idle.take());
    let from = Instant::now();
    while lives(screensaver) && from.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left = lives(screensaver);
    if left {
        crash(screensaver);
    }
    assert!(!left, "the screensaver runs on with nobody to end it");
    assert!(off(&w), "nobody has switched the screen on yet");
    w.start_idle();
    wait("the screen on", 20, || !off(&w));
}

/// A control socket that takes what it is asked and keeps silent for five seconds, as a compositor that is busy does.
struct Silent {
    /// What was asked, and whether the one who asked has gone without an answer.
    asked: Arc<Mutex<Vec<(String, bool)>>>,
}

impl Silent {
    fn on(path: &Path) -> Silent {
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        let asked = Arc::new(Mutex::new(vec![]));
        let list = asked.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().map_while(Result::ok) {
                let list = list.clone();
                std::thread::spawn(move || {
                    let mut lines = BufReader::new(s);
                    let mut asked = String::new();
                    let _ = lines.read_line(&mut asked);
                    let n = {
                        let mut list = list.lock().unwrap();
                        list.push((asked.trim().to_string(), false));
                        list.len() - 1
                    };
                    lines.get_ref().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    // (nothing more is asked on it: the end is that of the one who asked)
                    let gone = matches!(lines.read_line(&mut String::new()), Ok(0));
                    list.lock().unwrap()[n].1 = gone;
                });
            }
        });
        Silent { asked }
    }

    /// How often this was asked, and how many of those who asked have given up.
    fn times(&self, command: &str) -> (usize, usize) {
        let list = self.asked.lock().unwrap();
        let of = || list.iter().filter(|(c, _)| c == command);
        (of().count(), of().filter(|(_, gone)| *gone).count())
    }
}

/// The screen dims, and is bright again once somebody is back, while the compositor leaves a question about the pointer unanswered:
/// yggdrasil-idle does not wait for it. (The pictures go to the real compositor; only its control socket is a stand-in.)
#[test]
fn the_screen_dims_while_the_compositor_keeps_silent() {
    let Some(mut w) = World::start("silent") else { return };
    drop(w.idle.take());
    w.idle_conf("mode = act\ndim = 1\n");
    let run = w.wayland.parent().unwrap().to_path_buf();
    std::os::unix::fs::symlink(&w.wayland, run.join("silent")).unwrap();
    let silent = Silent::on(&run.join("yggdrasil-compositor-silent.ctl"));
    let _idle = w.idle_on(std::ffi::OsStr::new("silent"));
    let dimmed = || w.ctl("layers").iter().any(|l| l.contains("yggdrasil-dim"));
    // (it gives an answer two seconds: asked at the start and as it dims, it would dim only after the second one it gave up)
    wait("the screen dimmed", 30, dimmed);
    let (asked, given_up) = silent.times("pointer-timeout");
    assert!(asked > 0 && given_up < 2, "it waited for the compositor: {given_up} of {asked} given up");
    w.ctl("key shift");
    wait("the screen bright again", 10, || !dimmed());
}

/// The pointer, which no cover darkens, is hidden while the screen is dimmed and is as it was afterwards, also when yggdrasil-idle
/// ended meanwhile.
#[test]
fn the_pointer_is_hidden_while_the_screen_is_dimmed() {
    let Some(mut w) = World::start("pointer") else { return };
    let timeout = |w: &World| w.ctl("pointer-timeout")[0].parse::<f32>().unwrap();
    w.ctl("pointer-timeout 7");
    w.idle_conf("mode = act\ndim = 1\n");
    wait("the pointer hidden", 30, || timeout(&w) == 0.25);
    w.ctl("key shift");
    wait("the pointer as it was", 10, || timeout(&w) == 7.0);
    wait("the pointer hidden again", 30, || timeout(&w) == 0.25);
    w.idle_conf("mode = observe\n");
    drop(w.idle.take());
    w.start_idle();
    wait("the pointer shown", 10, || timeout(&w) == 0.0);
}

/// How it ends says whether to start it again (yggdrasil-idle-autostart.conf): 1 after a mistake of its own, as after a crash; 2
/// where it cannot work; 0 when the session is over.
#[test]
fn the_exit_code_says_whether_to_start_it_again() {
    let Some(mut w) = World::start("codes") else { return };
    // its covers for a dimmed screen are the panel the compositor finds it by
    w.idle_conf("mode = act\ndim = 1\n");
    wait("the screen dimmed", 30, || w.ctl("layers").iter().any(|l| l.contains("yggdrasil-dim")));
    w.ctl("protocol-error yggdrasil-dim");
    assert_eq!(w.idle.take().unwrap().code(), Some(1), "thrown out by a compositor that runs on");
    w.start_idle();
    assert_eq!(w.idle_on(std::ffi::OsStr::new("no-display")).code(), Some(2));
    w.ctl("quit");
    assert_eq!(w.idle.take().unwrap().code(), Some(0), "the compositor ended");
}
