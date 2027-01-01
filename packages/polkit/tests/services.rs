//! The program with services that come, go and start anew, on a bus of the test's own: made-up ones that have the names of polkit,
//! NetworkManager and BlueZ. Nothing here reaches the computer's own: the program gets an empty environment with this bus as its
//! system bus. Skipped without dbus-daemon.
//!
//! No window opens: the Wayland socket the boxes find takes their connection and never answers, so a box stays until somebody
//! closes it, and what a test looks for is its process. polkit is never let as far as a box: that one would ask the computer's
//! own helper to check a password.

use std::collections::HashMap;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use zbus::blocking::{connection, Connection, MessageIterator};
use zbus::message::{Message, Type};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const BUS: &str = "org.freedesktop.DBus";
const POLKIT: &str = "org.freedesktop.PolicyKit1";
const NM: &str = "org.freedesktop.NetworkManager";
const BLUEZ: &str = "org.bluez";
const ALL: [&str; 3] = [POLKIT, NM, BLUEZ];
/// Far longer than anything here takes, on a slow computer too.
const LONG: Duration = Duration::from_secs(60);

fn waits(what: &str, mut is: impl FnMut() -> bool) {
    let since = Instant::now();
    while !is() {
        assert!(since.elapsed() < LONG, "waited for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A program of the test's own, with nothing of the computer's in its environment; the kernel ends it with the test, however that
/// ends.
fn program(path: &str) -> Command {
    let mut cmd = Command::new(path);
    // SAFETY: prctl is async-signal-safe and touches nothing of the parent
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        })
    };
    cmd.env_clear().env("PATH", "/usr/bin:/bin").stdin(Stdio::null()).stdout(Stdio::null());
    cmd
}

/// The bus, and the program on it once a test starts it.
struct World {
    dir: PathBuf,
    bus: Child,
    agent: Option<Child>,
    /// the boxes' Wayland, which never answers
    _wayland: UnixListener,
}

impl World {
    fn new() -> Option<World> {
        if !Path::new("/usr/bin/dbus-daemon").exists() {
            eprintln!("skipped: no dbus-daemon");
            return None;
        }
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("ygg-polkit-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conf = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={0}/bus</listen><servicedir>{0}</servicedir>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>"#,
            dir.display()
        );
        std::fs::write(dir.join("conf"), conf).unwrap();
        let conf = format!("--config-file={}", dir.join("conf").display());
        let bus = program("/usr/bin/dbus-daemon").args([&conf, "--nofork"]).stderr(Stdio::null()).spawn().unwrap();
        waits("the test's bus", || UnixStream::connect(dir.join("bus")).is_ok());
        let _wayland = UnixListener::bind(dir.join("wayland-test")).unwrap();
        Some(World { dir, bus, agent: None, _wayland })
    }

    fn connect(&self) -> Connection {
        connection::Builder::async_io_unix_stream(UnixStream::connect(self.dir.join("bus")).unwrap()).build().unwrap()
    }

    fn start(&mut self) {
        self.agent = Some(self.starts());
    }

    fn starts(&self) -> Child {
        program(env!("CARGO_BIN_EXE_yggdrasil-polkit"))
            .env("HOME", &self.dir)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", "wayland-test")
            .env("XDG_SESSION_ID", "test")
            .env("DBUS_SYSTEM_BUS_ADDRESS", format!("unix:path={}", self.dir.join("bus").display()))
            .stderr(std::fs::File::create(self.dir.join("journal")).unwrap())
            .spawn()
            .unwrap()
    }

    fn journal(&self) -> String {
        std::fs::read_to_string(self.dir.join("journal")).unwrap()
    }

    /// How many lines of the journal have this in them.
    fn lines(&self, what: &str) -> usize {
        self.journal().lines().filter(|l| l.contains(what)).count()
    }

    /// The boxes that are open: the program's own processes.
    fn boxes(&self) -> Vec<u32> {
        let agent = self.agent.as_ref().unwrap().id().to_string();
        let mut all: Vec<u32> =
            std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
        all.retain(|pid| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            let after: Vec<&str> = stat.rsplit_once(')').map(|(_, a)| a.split_whitespace().collect()).unwrap_or_default();
            after.first().is_some_and(|state| *state != "Z") && after.get(1) == Some(&agent.as_str())
        });
        all
    }

    /// The box that opens after these.
    fn next_box(&self, before: &[u32]) -> u32 {
        let mut new = None;
        waits("a box", || {
            new = self.boxes().into_iter().find(|b| !before.contains(b));
            new.is_some()
        });
        new.unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if self.agent.is_some() {
            if std::thread::panicking() {
                eprintln!("the journal:\n{}", self.journal());
            }
            for pid in self.boxes() {
                // SAFETY: a signal to a process the program under test started
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
        }
        for child in self.agent.iter_mut().chain([&mut self.bus]) {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What a made-up service does with a sign-up.
enum Does {
    Takes,
    Refuses(&'static str, &'static str),
    /// It ends without an answer.
    Goes,
}
use Does::{Goes, Refuses, Takes};

const NOT_YET: Does = Refuses("org.freedesktop.DBus.Error.UnknownObject", "no such object");

/// A made-up service that has one of the names.
struct Stand {
    conn: Connection,
    /// each sign-up it got, by the connection it came from
    signed: mpsc::Receiver<String>,
    tries: Arc<AtomicU32>,
}

impl Stand {
    fn new(world: &World, name: &str) -> Stand {
        Stand::that(world, name, |_| Takes)
    }

    /// One that does this with the first sign-up, the second, ...
    fn that(world: &World, name: &str, does: impl Fn(u32) -> Does + Send + 'static) -> Stand {
        let conn = world.connect();
        let (tx, signed) = mpsc::channel();
        let tries = Arc::new(AtomicU32::new(0));
        let (calls, here, count) = (MessageIterator::from(&conn), conn.clone(), tries.clone());
        std::thread::spawn(move || {
            for call in calls.map_while(Result::ok).filter(|m| m.message_type() == Type::MethodCall) {
                let hdr = call.header();
                let member = hdr.member().unwrap().to_string();
                let does = match member.as_str() {
                    "RegisterAuthenticationAgent" | "Register" | "RegisterAgent" => does(count.fetch_add(1, Ordering::SeqCst) + 1),
                    "RequestDefaultAgent" => {
                        let _ = here.reply(&hdr, &());
                        continue;
                    }
                    _ => NOT_YET,
                };
                match does {
                    Takes => {
                        let _ = here.reply(&hdr, &());
                        let _ = tx.send(hdr.sender().unwrap().to_string());
                    }
                    Refuses(error, text) => drop(here.reply_error(&hdr, error, &text)),
                    Goes => return drop(here.close()),
                }
            }
        });
        let stand = Stand { conn, signed, tries };
        stand.conn.call_method(Some(BUS), "/org/freedesktop/DBus", Some(BUS), "RequestName", &(name, 0u32)).unwrap();
        stand
    }

    /// Who signed up with it.
    fn agent(&self) -> String {
        self.signed.recv_timeout(LONG).expect("nobody signed up")
    }

    fn tries(&self) -> u32 {
        self.tries.load(Ordering::SeqCst)
    }

    fn goes(self) {
        self.conn.close().unwrap();
    }
}

const WIFI: &str = "802-11-wireless-security";

/// A call of the agent's method for this service.
fn call<'a>(agent: &'a str, service: &str, method: &'a str) -> zbus::message::Builder<'a> {
    let (path, interface) = match service {
        NM => ("/org/freedesktop/NetworkManager/SecretAgent", "org.freedesktop.NetworkManager.SecretAgent"),
        BLUEZ => ("/org/yggdrasil/BluetoothAgent", "org.bluez.Agent1"),
        _ => ("/org/yggdrasil/PolicyKit1/AuthenticationAgent", "org.freedesktop.PolicyKit1.AuthenticationAgent"),
    };
    Message::method_call(path, method).unwrap().destination(agent).unwrap().interface(interface).unwrap()
}

/// The question of this service about this connection or device.
fn question(agent: &str, service: &str, about: &str) -> Message {
    let path = ObjectPath::try_from(about).unwrap();
    match service {
        NM => {
            let network = HashMap::from([("connection", HashMap::from([("id", Value::from("Home"))]))]);
            call(agent, NM, "GetSecrets").build(&(network, path, WIFI, Vec::<String>::new(), 1u32))
        }
        BLUEZ => call(agent, BLUEZ, "RequestConfirmation").build(&(path, 123_456u32)),
        _ => {
            // (nobody to be: it is refused before a box opens)
            let nobody = Vec::<(String, HashMap<String, OwnedValue>)>::new();
            let details = HashMap::<String, String>::new();
            call(agent, POLKIT, "BeginAuthentication").build(&("action", "message", "icon", details, about, nobody))
        }
    }
    .unwrap()
}

/// The service takes that question back.
fn cancel(agent: &str, service: &str, about: &str) -> Message {
    match service {
        NM => call(agent, NM, "CancelGetSecrets").build(&(ObjectPath::try_from(about).unwrap(), WIFI)),
        BLUEZ => call(agent, BLUEZ, "Cancel").build(&()),
        _ => call(agent, POLKIT, "CancelAuthentication").build(&about),
    }
    .unwrap()
}

/// Sends these one right behind the other; the answer to each, in their order.
fn sends<const N: usize>(conn: &Connection, calls: [Message; N]) -> [mpsc::Receiver<String>; N] {
    let replies = MessageIterator::from(conn);
    let (answers, mut waiting): (Vec<_>, Vec<_>) = calls
        .iter()
        .map(|call| {
            let (tx, answer) = mpsc::channel();
            (answer, (call.primary_header().serial_num(), tx))
        })
        .unzip();
    for call in &calls {
        conn.send(call).unwrap();
    }
    std::thread::spawn(move || {
        for reply in replies.map_while(Result::ok) {
            let to = reply.header().reply_serial();
            if let Some(i) = waiting.iter().position(|(serial, _)| Some(*serial) == to) {
                let answer = match reply.message_type() {
                    Type::Error => zbus::Error::from(reply).to_string(),
                    _ => "answered".into(),
                };
                let _ = waiting.remove(i).1.send(answer);
            }
            if waiting.is_empty() {
                return;
            }
        }
    });
    answers.try_into().unwrap()
}

/// The question of this service, asked over this connection. Its answer comes when the box is closed.
fn asks(conn: &Connection, agent: &str, service: &str) -> mpsc::Receiver<String> {
    let [answer] = sends(conn, [question(agent, service, "/1")]);
    answer
}

/// What the agent says to a question that is taken back.
fn takes_back(conn: &Connection, agent: &str, service: &str, about: &str) -> String {
    let [answer] = sends(conn, [cancel(agent, service, about)]);
    answer.recv_timeout(LONG).unwrap()
}

/// What is said to somebody who is not the service.
fn refusal(service: &str) -> &'static str {
    match service {
        NM => "only NetworkManager may ask",
        BLUEZ => "only BlueZ may ask",
        _ => "only polkit may ask",
    }
}

const SIGNED: [(&str, &str); 3] = [
    (POLKIT, "registered as the authentication agent"),
    (NM, "registered as the Wi-Fi and VPN password agent"),
    (BLUEZ, "registered as the Bluetooth pairing agent"),
];

#[test]
fn each_service_that_starts_anew_gets_its_agent_again() {
    let Some(mut w) = World::new() else { return };
    let first = ALL.map(|name| Stand::new(&w, name));
    w.start();
    let agent = first.each_ref().map(Stand::agent);
    for (i, stand) in first.into_iter().enumerate() {
        stand.goes();
        let next = Stand::new(&w, ALL[i]);
        assert_eq!(next.agent(), agent[i]);
        waits("the line of each", || w.lines(SIGNED[i].1) == 2);
        assert_eq!(next.tries(), 1);
    }
    waits("the lines", || w.journal().lines().count() == 6);
}

#[test]
fn a_service_that_starts_later_gets_its_agent_too() {
    let Some(mut w) = World::new() else { return };
    // one the bus can start is started (polkit would come with the first question, too late for its answer); here it ends at once
    let started = w.dir.join("started");
    let file = format!("[D-BUS Service]\nName={POLKIT}\nExec=/bin/sh -c \"echo >{}; exit 1\"\n", started.display());
    std::fs::write(w.dir.join("polkit.service"), file).unwrap();
    w.start();
    waits("a line for each", || ALL.iter().all(|name| w.lines(&format!("{name} is not running")) == 1));
    assert!(started.exists());
    for (name, line) in SIGNED {
        assert_eq!(w.lines(line), 0);
        Stand::new(&w, name).agent();
        waits(line, || w.lines(line) == 1);
    }
}

/// The bus is listened to before anybody is asked: here the service ends on the very sign-up, and the next one is there at once.
#[test]
fn a_service_that_goes_at_the_first_sign_up_is_not_missed() {
    let Some(mut w) = World::new() else { return };
    let stand = Stand::that(&w, NM, |_| Goes);
    let next = Stand::new(&w, NM); // (it waits for the name behind the first)
    w.start();
    next.agent();
    assert_eq!((stand.tries(), next.tries()), (1, 1));
}

#[test]
fn a_service_whose_object_answers_later_is_asked_again_and_not_for_ever() {
    let Some(mut w) = World::new() else { return };
    let slow = Stand::that(&w, BLUEZ, |n| if n < 3 { NOT_YET } else { Takes });
    let never = Stand::that(&w, NM, |_| NOT_YET);
    w.start();
    slow.agent();
    waits("one line", || w.lines("registered as the Bluetooth pairing agent") == 1);
    assert_eq!((slow.tries(), w.lines("could not register as the Bluetooth pairing agent")), (3, 0), "no line for a try");
    waits("the end of the tries", || w.lines("could not register as the Wi-Fi and VPN password agent") == 1);
    assert_eq!(never.tries(), 5);
    // the next one is asked from the start
    never.goes();
    Stand::new(&w, NM).agent();
}

#[test]
fn a_question_is_closed_when_its_service_goes_and_no_other() {
    let Some(mut w) = World::new() else { return };
    let (nm, bluez) = (Stand::new(&w, NM), Stand::new(&w, BLUEZ));
    w.start();
    let agent = nm.agent();
    bluez.agent();
    let _network = asks(&nm.conn, &agent, NM);
    let network = w.next_box(&[]);
    let pairing = asks(&bluez.conn, &agent, BLUEZ);
    let device = w.next_box(&[network]);
    nm.goes();
    waits("the network's box to close", || !w.boxes().contains(&network));
    assert_eq!(w.boxes(), [device]);
    waits("its line", || w.lines("its question is closed") == 1);
    // the next one is asked and answered as the first
    let nm = Stand::new(&w, NM);
    nm.agent();
    let _network = asks(&nm.conn, &agent, NM);
    let network = w.next_box(&[device]);
    // BlueZ takes its own back, as it always could
    assert_eq!(takes_back(&bluez.conn, &agent, BLUEZ, ""), "answered");
    assert!(pairing.recv_timeout(LONG).unwrap().contains("not confirmed"));
    assert_eq!(w.boxes(), [network]);
}

/// Two connections want their password, and the older one gives up.
#[test]
fn the_box_of_the_question_that_is_taken_back_closes_and_no_other() {
    let Some(mut w) = World::new() else { return };
    let nm = Stand::new(&w, NM);
    w.start();
    let agent = nm.agent();
    let [older] = sends(&nm.conn, [question(&agent, NM, "/1")]);
    let first = w.next_box(&[]);
    let [newer] = sends(&nm.conn, [question(&agent, NM, "/2")]);
    let second = w.next_box(&[first]);
    // a connection that asks nothing, and another password of one that does
    assert_eq!(takes_back(&nm.conn, &agent, NM, "/3"), "answered");
    let [other] = sends(&nm.conn, [call(&agent, NM, "CancelGetSecrets").build(&(ObjectPath::try_from("/1").unwrap(), "802-1x")).unwrap()]);
    assert_eq!(other.recv_timeout(LONG).unwrap(), "answered");
    assert_eq!(w.boxes().len(), 2);
    // (a second time, when it is not open any more)
    for _ in 0..2 {
        assert_eq!(takes_back(&nm.conn, &agent, NM, "/1"), "answered");
        waits("the first box to close", || !w.boxes().contains(&first));
        assert_eq!(w.boxes(), [second]);
    }
    assert!(older.recv_timeout(LONG).unwrap().contains("cancelled"));
    assert!(newer.try_recv().is_err());
    assert_eq!(takes_back(&nm.conn, &agent, NM, "/2"), "answered");
    assert!(newer.recv_timeout(LONG).unwrap().contains("cancelled"));
    assert_eq!(w.boxes(), []);
}

/// A service can ask as soon as it knows its agent, while the program still signs up with the others. Many programs at once, as
/// at a login: on a computer that is not busy the question hardly ever comes too early.
#[test]
fn a_question_right_after_the_sign_up_is_answered() {
    let Some(w) = World::new() else { return };
    let polkit = Stand::new(&w, POLKIT);
    for _ in 0..16 {
        let mut programs: Vec<Child> = (0..40).map(|_| w.starts()).collect();
        let answers: Vec<_> = programs.iter().map(|_| asks(&polkit.conn, &polkit.agent(), POLKIT)).collect();
        let lost = answers.iter().filter(|a| a.recv_timeout(LONG / 6).is_err()).count();
        for program in &mut programs {
            program.kill().unwrap();
            program.wait().unwrap();
        }
        assert_eq!(lost, 0);
    }
}

/// BlueZ waits for no answer to DisplayPasskey: what it takes back is the question it waits for, though that one is older.
#[test]
fn bluez_takes_back_what_it_asked_before_a_code_it_only_shows() {
    let Some(mut w) = World::new() else { return };
    let bluez = Stand::new(&w, BLUEZ);
    w.start();
    let agent = bluez.agent();
    let pairing = asks(&bluez.conn, &agent, BLUEZ);
    let asked = w.next_box(&[]);
    let code = call(&agent, BLUEZ, "DisplayPasskey").build(&(ObjectPath::try_from("/2").unwrap(), 123_456u32, 0u16)).unwrap();
    let [code] = sends(&bluez.conn, [code]);
    let shown = w.next_box(&[asked]);
    assert_eq!(takes_back(&bluez.conn, &agent, BLUEZ, ""), "answered");
    waits("a box to close", || w.boxes().len() == 1);
    assert_eq!(w.boxes(), [shown]);
    assert!(pairing.recv_timeout(LONG).unwrap().contains("not confirmed"));
    assert_eq!(takes_back(&bluez.conn, &agent, BLUEZ, ""), "answered");
    assert_eq!(code.recv_timeout(LONG).unwrap(), "answered");
    assert_eq!(w.boxes(), []);
}

/// A cancel can be right behind its question, before there is a box: none stays open then.
#[test]
fn a_question_that_is_taken_back_at_once_leaves_no_box() {
    let Some(mut w) = World::new() else { return };
    let stands = [NM, BLUEZ].map(|name| (name, Stand::new(&w, name)));
    w.start();
    let [agent, _] = stands.each_ref().map(|(_, s)| s.agent());
    for (name, stand) in &stands {
        for _ in 0..20 {
            let [end, back] = sends(&stand.conn, [question(&agent, name, "/1"), cancel(&agent, name, "/1")]);
            assert_eq!(back.recv_timeout(LONG).unwrap(), "answered");
            let end = end.recv_timeout(LONG).expect("the question is still open");
            assert!(end.contains("cancelled") || end.contains("not confirmed"), "{end}");
            assert_eq!(w.boxes(), []);
        }
    }
}

#[test]
fn only_who_has_the_name_now_may_ask() {
    let Some(mut w) = World::new() else { return };
    let old = ALL.map(|name| Stand::new(&w, name));
    w.start();
    let agent = old[0].agent();
    let stranger = w.connect();
    for (i, name) in ALL.into_iter().enumerate() {
        let refused = |conn| {
            let back = takes_back(conn, &agent, name, "/1");
            asks(conn, &agent, name).recv_timeout(LONG).unwrap().contains(refusal(name)) && back.contains(refusal(name))
        };
        assert!(refused(&stranger), "{name}");
        // the old one goes on without the name
        old[i].conn.call_method(Some(BUS), "/org/freedesktop/DBus", Some(BUS), "ReleaseName", &name).unwrap();
        let new = Stand::new(&w, name);
        new.agent();
        assert!(refused(&old[i].conn), "{name}");
        assert_eq!(w.boxes(), []);
        let answer = asks(&new.conn, &agent, name);
        if name == POLKIT {
            assert!(answer.recv_timeout(LONG).unwrap().contains("no user to authenticate as"));
        } else {
            let open = w.next_box(&[]);
            assert!(refused(&stranger));
            assert_eq!(w.boxes(), [open], "{name}: somebody else took its question back");
            new.goes();
            waits("the box to close", || !w.boxes().contains(&open));
        }
    }
}

/// A program can send a signal that looks like the bus's word about a service.
#[test]
fn nobody_else_says_who_the_service_is() {
    let Some(mut w) = World::new() else { return };
    let nm = Stand::new(&w, NM);
    w.start();
    let agent = nm.agent();
    let _network = asks(&nm.conn, &agent, NM);
    let open = w.next_box(&[]);
    // (it has a name of its own, and counts who signs up)
    let other = Stand::new(&w, "org.example.Other");
    let (is, me) = (nm.conn.unique_name().unwrap().to_string(), other.conn.unique_name().unwrap().to_string());
    for (name, from, to) in [(NM, is.as_str(), me.as_str()), (BLUEZ, "", me.as_str())] {
        other.conn.emit_signal(Some(agent.as_str()), "/org/freedesktop/DBus", BUS, "NameOwnerChanged", &(name, from, to)).unwrap();
    }
    for name in [NM, BLUEZ] {
        assert!(asks(&other.conn, &agent, name).recv_timeout(LONG).unwrap().contains(refusal(name)));
    }
    // (what the bus says afterwards is heard after that)
    Stand::new(&w, BLUEZ).agent();
    assert_eq!((w.boxes(), other.tries()), (vec![open], 0));
}

/// Any program may send signals, and what the next connection's name will be is no secret: a flood of them must not keep the
/// bus's answers back.
#[test]
fn a_flood_of_signals_does_not_keep_it_from_signing_up() {
    let Some(mut w) = World::new() else { return };
    let nm = Stand::new(&w, NM);
    let others: Vec<Connection> = (0..8).map(|_| w.connect()).collect();
    let number: u32 = others[7].unique_name().unwrap().trim_start_matches(":1.").parse().unwrap();
    let (agent, over) = (format!(":1.{}", number + 1), AtomicBool::new(false));
    let signed = std::thread::scope(|all| {
        for other in &others {
            all.spawn(|| {
                while !over.load(Ordering::SeqCst) {
                    other.emit_signal(Some(agent.as_str()), "/", "org.example", "Flood", &()).unwrap();
                }
            });
        }
        w.start();
        // (it ends: as long as it goes on, each answer stands in line behind all of it, which can take a minute)
        let signed = nm.signed.recv_timeout(Duration::from_secs(1));
        over.store(true, Ordering::SeqCst);
        signed.or_else(|_| nm.signed.recv_timeout(LONG))
    });
    assert_eq!(signed.as_ref(), Ok(&agent));
}

#[test]
fn another_desktop_s_agent_keeps_the_administrator_s_password() {
    let Some(mut w) = World::new() else { return };
    let taken = |_| Refuses("org.freedesktop.PolicyKit1.Error.Failed", "An authentication agent already exists for the given subject");
    let polkit = Stand::that(&w, POLKIT, taken);
    w.start();
    let line = "another authentication agent is already running";
    waits("its line", || w.lines(line) == 1);
    assert_eq!(polkit.tries(), 1);
    polkit.goes();
    let polkit = Stand::that(&w, POLKIT, taken);
    waits("its second line", || w.lines(line) == 2);
    assert_eq!((polkit.tries(), w.lines("could not")), (1, 0));
    Stand::new(&w, NM).agent();
}

#[test]
fn a_service_that_starts_again_and_again_does_not_fill_the_journal() {
    let Some(mut w) = World::new() else { return };
    w.start();
    for _ in 0..20 {
        let stand = Stand::new(&w, BLUEZ);
        stand.agent();
        stand.goes();
    }
    // another service's lines still come
    Stand::new(&w, NM).agent();
    waits("another's line", || w.lines("registered as the Wi-Fi and VPN password agent") == 1);
    let lines = w.journal().lines().filter(|l| l.contains("luetooth") || l.contains(BLUEZ)).count();
    assert!(lines <= 8 && w.lines("org.bluez comes and goes") == 1, "{lines}");
}

#[test]
fn it_ends_with_the_bus() {
    let Some(mut w) = World::new() else { return };
    let nm = Stand::new(&w, NM);
    w.start();
    nm.agent();
    w.bus.kill().unwrap();
    let mut end = None;
    waits("the end", || {
        end = w.agent.as_mut().unwrap().try_wait().unwrap();
        end.is_some()
    });
    assert_eq!(end.unwrap().code(), Some(0), "nothing for the session to start again");
}
