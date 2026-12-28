//! What plays (src/media.rs) and the media keys (yggdrasil-mediakey), with stand-in players on a bus of the test's own: proper
//! ones, and ones that never answer, talk nonsense, flood the bus or go in the middle of an answer. Nothing here knows the
//! session bus of the computer.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use async_io::Async;
use futures_lite::{future, StreamExt};
use zbus::blocking::{connection, Connection, MessageIterator};
use zbus::connection::socket::{ReadHalf, WriteHalf};
use zbus::message::{Flags, Message, Type};
use zbus::zvariant::{Endian, ObjectPath, SerializeValue, Value};
use zbus::MessageStream;

#[allow(dead_code)]
#[path = "../src/media.rs"]
mod media;
#[allow(dead_code)]
#[path = "../src/players.rs"]
mod players;

use media::{Media, Players, Song};
use players::{Said, CROWD, OBJECT, PLAYER};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Far longer than anything here takes, on a slow computer too.
const LONG: Duration = Duration::from_secs(30);

/// A session bus of the test's own, which lets as many questions wait for an answer as the session's does.
struct Bus {
    dir: PathBuf,
    daemon: Child,
}

impl Bus {
    fn new() -> Bus {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("ygg-media-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conf = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={}</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
<limit name="max_replies_per_connection">50000</limit>
</busconfig>"#,
            dir.join("bus").display()
        );
        std::fs::File::create(dir.join("conf")).unwrap().write_all(conf.as_bytes()).unwrap();
        Bus { daemon: Bus::daemon(&dir), dir }
    }

    fn daemon(dir: &Path) -> Child {
        let mut cmd = Command::new("dbus-daemon");
        cmd.arg(format!("--config-file={}", dir.join("conf").display())).arg("--nofork").env_clear().env("PATH", "/usr/bin:/bin");
        // it never outlives the test, however that ends
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            })
        };
        let daemon = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("dbus-daemon (the dbus package) runs");
        waits("the test's bus", || UnixStream::connect(dir.join("bus")).is_ok());
        daemon
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("bus")
    }

    fn connect(&self) -> connection::Builder<'static> {
        connection::Builder::async_io_unix_stream(UnixStream::connect(self.socket()).unwrap())
    }

    fn key(&self, what: &str) -> (Option<i32>, String) {
        key(&self.socket(), what)
    }

    /// This key makes each of these players do what is wanted of it. (Whoever does not answer within half a second is not waited
    /// for, and a busy computer can stand still for that long: so three tries.)
    fn presses(&self, what: &str, players: &[&Player], wanted: &[&str], when: &str) {
        for left in (0..3).rev() {
            let (key, told): (_, Vec<_>) = (self.key(what), players.iter().map(|p| p.told().join(" ")).collect());
            if key == (Some(0), String::new()) && told == wanted {
                return;
            }
            assert!(left > 0, "{when}, {what}: {key:?} {told:?}, and not {wanted:?}");
        }
    }
}

fn waits(what: &str, mut is: impl FnMut() -> bool) {
    let since = Instant::now();
    while !is() {
        assert!(since.elapsed() < LONG, "waited for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// yggdrasil-mediakey on the bus with this socket: its exit code and what it said.
fn key(bus: &Path, what: &str) -> (Option<i32>, String) {
    let address = format!("unix:path={}", bus.display());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yggdrasil-mediakey"));
    cmd.arg(what).env_clear().env("PATH", "/usr/bin:/bin").env("DBUS_SESSION_BUS_ADDRESS", address).stderr(Stdio::piped());
    let mut key = cmd.spawn().unwrap();
    waits("the key", || key.try_wait().unwrap().is_some());
    let out = key.wait_with_output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What a stand-in says of itself.
type Is = HashMap<&'static str, Value<'static>>;

/// The song of a proper one: its title, whether it plays, and where in it that began.
#[derive(Clone)]
struct Now {
    title: String,
    status: &'static str,
    us: i64,
    since: Instant,
    rate: f64,
}

impl Now {
    fn new(status: &'static str, title: &str) -> Now {
        Now { title: title.to_string(), status, us: 60_000_000, since: Instant::now(), rate: 1.0 }
    }

    fn place(&self) -> i64 {
        let gone = if self.status == "Playing" { self.since.elapsed().as_micros() as f64 * self.rate } else { 0.0 };
        self.us + gone as i64
    }

    fn is(&self) -> Is {
        let song: HashMap<String, Value> = HashMap::from([
            ("mpris:trackid".to_string(), ObjectPath::try_from("/track/1").unwrap().into()),
            ("xesam:title".to_string(), self.title.clone().into()),
            ("xesam:artist".to_string(), vec!["Example Band".to_string(), "A Guest".to_string()].into()),
            ("mpris:artUrl".to_string(), "https://example.org/cover".into()),
            ("mpris:length".to_string(), 180_000_000_i64.into()),
        ]);
        HashMap::from([
            ("PlaybackStatus", self.status.into()),
            ("Metadata", song.into()),
            ("Position", self.place().into()),
            ("Rate", self.rate.into()),
        ])
    }
}

/// How a stand-in takes the question what it plays.
enum Manner {
    Answers,
    /// it says this instead, whatever it is
    Says(Is),
    NeverAnswers,
    GoesInstead,
}

/// A music player (or another program that is asked things). It goes when it is dropped.
struct Player {
    name: String,
    conn: Connection,
    now: Arc<Mutex<Now>>,
    /// so often it was asked what it plays, and what it was told to do
    asked: Arc<AtomicUsize>,
    told: Arc<Mutex<Vec<String>>>,
    /// so many of these would have started it, had it been gone
    starts: Arc<AtomicUsize>,
}

impl Player {
    fn new(bus: &Bus, name: &str, now: Now, manner: Manner) -> Player {
        let name = if name.starts_with("org.") { name.to_string() } else { format!("org.mpris.MediaPlayer2.{name}") };
        let conn = bus.connect().build().unwrap();
        let now = Arc::new(Mutex::new(now));
        let p = Player { conn: conn.clone(), now, asked: Default::default(), told: Default::default(), starts: Default::default(), name };
        let (now, asked, told, starts) = (p.now.clone(), p.asked.clone(), p.told.clone(), p.starts.clone());
        let heard = MessageIterator::from(&conn);
        std::thread::spawn(move || {
            for m in heard.map_while(Result::ok).filter(|m| m.message_type() == Type::MethodCall) {
                let head = m.header();
                let answer = Message::method_return(&head).unwrap();
                let question = head.interface().is_some_and(|i| i.as_str() == PROPERTIES);
                // (held until it is said, so that an answer does not come after a later word of its own)
                let now = now.lock().unwrap();
                starts.fetch_add(usize::from(!m.primary_header().flags().contains(Flags::NoAutoStart)), Ordering::SeqCst);
                if question {
                    asked.fetch_add(1, Ordering::SeqCst);
                } else {
                    told.lock().unwrap().push(head.member().unwrap().to_string());
                }
                let answer = match &manner {
                    Manner::NeverAnswers => continue,
                    Manner::GoesInstead => return drop(conn.clone().close()),
                    Manner::Says(all) if question => answer.build(all),
                    _ if question => answer.build(&now.is()),
                    _ => answer.build(&()),
                };
                let _ = zbus::block_on(conn.inner().send(&answer.unwrap()));
            }
        });
        p.conn.request_name(p.name.as_str()).unwrap();
        p
    }

    fn proper(bus: &Bus, name: &str, status: &'static str, title: &str) -> Player {
        Player::new(bus, name, Now::new(status, title), Manner::Answers)
    }

    /// It is at this from now on, and says so of the properties `named`, as players do.
    fn becomes(&self, now: Now, named: &[&str]) {
        let changed: Is = now.is().into_iter().filter(|(k, _)| named.contains(k)).collect();
        let mut is = self.now.lock().unwrap();
        *is = now;
        self.says("PropertiesChanged", PROPERTIES, &(PLAYER, changed, Vec::<String>::new()));
    }

    fn says(&self, what: &str, of: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) {
        self.conn.emit_signal(None::<&str>, OBJECT, of, what, body).unwrap();
    }

    fn now(&self) -> Now {
        self.now.lock().unwrap().clone()
    }

    /// It begins a song.
    fn plays(&self, title: &str) {
        self.becomes(Now { us: 0, ..Now::new("Playing", title) }, &["PlaybackStatus", "Metadata"]);
    }

    /// It pauses, or goes on.
    fn turns(&self, status: &'static str) {
        let now = self.now();
        self.becomes(Now { us: now.place(), since: Instant::now(), status, ..now }, &["PlaybackStatus"]);
    }

    fn seeks(&self, us: i64) {
        let mut is = self.now.lock().unwrap();
        (is.us, is.since) = (us, Instant::now());
        self.says("Seeked", PLAYER, &us);
    }

    fn told(&self) -> Vec<String> {
        std::mem::take(&mut self.told.lock().unwrap())
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// Until it was asked more often than this.
    fn waits_for_question(&self, asked: usize) {
        waits(&format!("a question to {}", self.name), || self.asked() > asked);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.conn.clone().close();
    }
}

/// What the panel has of the players, and what it heard last.
struct Panel {
    players: Players,
    heard: mpsc::Receiver<Option<Song>>,
    last: Option<Song>,
    /// so often it was told of something
    times: usize,
}

impl Panel {
    fn new(bus: &Bus) -> Panel {
        let (tell, heard) = mpsc::channel();
        let socket = bus.socket();
        let connect = move || media::over(UnixStream::connect(&socket)?);
        Panel { players: media::follow(connect, move |song| drop(tell.send(song))), heard, last: None, times: 0 }
    }

    fn shows(&self) -> Option<Media> {
        self.last.as_ref().map(|s| s.now(Instant::now()))
    }

    /// The next thing it is told of.
    fn next(&mut self, what: &str) -> Option<Media> {
        self.last = self.heard.recv_timeout(LONG).unwrap_or_else(|_| panic!("{what}: it is still {:?}", self.shows()));
        self.times += 1;
        self.shows()
    }

    /// Waits until it shows this.
    fn waits(&mut self, what: &str, is: impl Fn(Option<&Media>) -> bool) -> Option<Media> {
        while !is(self.shows().as_ref()) {
            self.next(what);
        }
        self.shows()
    }

    fn hears(&mut self, what: &str, is: impl Fn(&Media) -> bool) -> Media {
        self.waits(what, |m| m.is_some_and(&is)).unwrap()
    }
}

/// What it is told of a player that was there before it. The song goes on by the clock, as fast as the player says, and stops at
/// its end.
#[test]
fn a_player_that_was_there_before_the_panel_is_told_of() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Playing", "Northern Lights");
    let mut panel = Panel::new(&bus);
    let song = panel.hears("the player", |_| true);
    assert_eq!((song.bus.as_str(), song.title.as_str(), song.playing), (player.name.as_str(), "Northern Lights", true));
    assert_eq!((song.artist.as_str(), song.art.as_deref()), ("Example Band, A Guest", Some("https://example.org/cover")));
    assert_eq!(song.len_us, 180_000_000);
    assert!((60_000_000..90_000_000).contains(&song.pos_us), "{song:?}");
    // where it is, and how far it gets in so many seconds from now
    let goes = |panel: &Panel, seconds: u64| {
        let (song, now) = (panel.last.as_ref().unwrap(), Instant::now());
        let (here, there) = (song.now(now).pos_us, song.now(now + Duration::from_secs(seconds)).pos_us);
        (there, there - here)
    };
    assert_eq!(goes(&panel, 10).1, 10_000_000, "it goes on by itself");
    assert_eq!(goes(&panel, 1000).0, 180_000_000, "and not beyond its end");
    player.becomes(Now { rate: 1.5, ..player.now() }, &["Rate"]);
    panel.next("another speed");
    assert_eq!(goes(&panel, 10).1, 15_000_000);
    // what plays and waits for the net, as a browser says it
    player.becomes(Now { rate: 0.0, ..player.now() }, &["Rate"]);
    panel.next("no speed");
    assert_eq!(goes(&panel, 10).1, 0, "it stands still");
}

/// A next song, a pause and a jump are told of; what changes nothing is not.
#[test]
fn only_what_changed_is_told_of() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    player.plays("Second");
    let song = panel.hears("its next song", |m| m.title == "Second");
    assert!(song.playing && song.pos_us < 30_000_000, "from its beginning: {song:?}");
    player.turns("Paused");
    panel.hears("a pause", |m| !m.playing && m.title == "Second");
    player.seeks(120_000_000);
    panel.hears("a jump", |m| m.pos_us == 120_000_000);
    // another song, and not a word which one: that is asked for (as it was at the start, for the next song and for the pause)
    player.waits_for_question(2);
    player.now.lock().unwrap().title = "Third".to_string();
    player.says("PropertiesChanged", PROPERTIES, &(PLAYER, Is::new(), vec!["Metadata"]));
    panel.hears("the song it did not name", |m| m.title == "Third");

    // the same song again, and its volume
    player.becomes(player.now(), &["Metadata", "PlaybackStatus", "Rate"]);
    player.says("PropertiesChanged", PROPERTIES, &(PLAYER, HashMap::from([("Volume", Value::from(0.5))]), Vec::<String>::new()));
    player.seeks(30_000_000);
    let next = panel.next("a jump back").unwrap();
    assert_eq!((next.title.as_str(), next.playing, next.pos_us), ("Third", false, 30_000_000), "nothing was told in between");
    player.seeks(33_000_000);
    assert_eq!(panel.next("a small jump").unwrap().pos_us, 33_000_000);
    player.turns("Playing");
    panel.hears("it goes on", |m| m.playing && (30_000_000..60_000_000).contains(&m.pos_us));
}

/// While nobody looks nobody is asked anything; whoever looks sees where the song is now.
#[test]
fn a_player_is_asked_when_somebody_looks() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Paused", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.pos_us == 60_000_000);
    // it is elsewhere, and does not say so
    player.now.lock().unwrap().us = 90_000_000;
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((player.asked(), panel.heard.try_recv().is_err()), (1, true), "nobody looked");
    panel.players.look();
    panel.hears("where it is", |m| m.pos_us == 90_000_000);
    assert_eq!(player.asked(), 2);
}

/// A player is asked one thing at a time. What it says before it answers may be newer than the answer, so it is asked once more
/// then; and one that owes an answer is asked anew when somebody looks, as it may be back.
#[test]
fn a_player_that_owes_an_answer_is_asked_again() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Paused", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    let holds = player.now.lock().unwrap();
    panel.players.look();
    player.says("PropertiesChanged", PROPERTIES, &(PLAYER, Is::new(), vec!["Metadata"]));
    drop(holds);
    player.waits_for_question(2);
    let stuck = Player::new(&bus, "stuck", Now::new("Playing", "Never told"), Manner::NeverAnswers);
    stuck.waits_for_question(0);
    panel.players.look();
    stuck.waits_for_question(1);
}

/// A player that goes takes its song with it, also one that goes instead of an answer; the next one with its name is another.
#[test]
fn a_player_that_goes_is_gone() {
    let bus = Bus::new();
    let first = Player::proper(&bus, "one", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    panel.players.press(&first.name, "Next");
    waits("a button", || !first.told.lock().unwrap().is_empty());
    assert_eq!(first.starts.load(Ordering::SeqCst), 0, "a question or a button that comes too late would start it again");
    drop(first);
    panel.waits("it is gone", |m| m.is_none());
    let goes = Player::new(&bus, "one", Now::new("Playing", "Never told"), Manner::GoesInstead);
    goes.waits_for_question(0);
    let _second = Player::proper(&bus, "one", "Playing", "Second");
    assert_eq!(panel.next("the next one").unwrap().title, "Second");
    assert_eq!(panel.players.counts(), goes.name);
}

/// The bus goes, and the players with it. Once it is there again they are heard again, and what was pressed meanwhile is forgotten.
#[test]
fn a_bus_that_comes_again_is_heard_again() {
    let mut bus = Bus::new();
    let first = Player::proper(&bus, "one", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    bus.daemon.kill().unwrap();
    bus.daemon.wait().unwrap();
    panel.waits("it is gone", |m| m.is_none());
    assert_eq!(panel.players.counts(), "");
    panel.players.press(&first.name, "Next");
    bus.daemon = Bus::daemon(&bus.dir);
    let second = Player::proper(&bus, "one", "Playing", "Second");
    panel.hears("the next one", |m| m.title == "Second");
    panel.players.press(&second.name, "Previous");
    waits("a button", || !second.told.lock().unwrap().is_empty());
    assert_eq!(second.told(), ["Previous"]);
}

/// A program cannot say of another that it went, or what it plays.
#[test]
fn nobody_speaks_for_another() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    let other = bus.connect().build().unwrap();
    let names = || other.call_method(Some("org.freedesktop.DBus"), "/", Some("org.freedesktop.DBus"), "ListNames", &()).unwrap();
    let names: Vec<String> = names().body().deserialize().unwrap();
    // to everyone, and so to the panel's own connection, which no rule holds off
    for to in names.iter().filter(|n| n.starts_with(':')) {
        let went = (player.name.as_str(), player.conn.unique_name().unwrap().as_str(), "");
        other.emit_signal(Some(to.as_str()), "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameOwnerChanged", &went).unwrap();
        let plays = (PLAYER, Now::new("Playing", "Never told").is(), Vec::<String>::new());
        other.emit_signal(Some(to.as_str()), OBJECT, PROPERTIES, "PropertiesChanged", &plays).unwrap();
    }
    // (the bus has passed all that on when it answers)
    other.call_method(Some("org.freedesktop.DBus"), "/", Some("org.freedesktop.DBus"), "GetId", &()).unwrap();
    player.plays("Second");
    assert_eq!(panel.next("its next song").unwrap().title, "Second");
}

/// A message that zbus cannot read, because of a flag it does not know, is passed over, and everybody else is heard on.
#[test]
fn what_cannot_be_read_is_passed_over() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    let names = |c: &Connection| {
        let all = c.call_method(Some("org.freedesktop.DBus"), "/", Some("org.freedesktop.DBus"), "ListNames", &()).unwrap();
        all.body().deserialize::<Vec<String>>().unwrap()
    };
    let known = [player.conn.unique_name().unwrap().to_string(), "org.freedesktop.DBus".to_string(), player.name.clone()];
    // (by hand: zbus does not write such a message either)
    let mut odd = UnixStream::connect(bus.socket()).unwrap();
    let user: String = unsafe { libc::getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
    odd.write_all(format!("\0AUTH EXTERNAL {user}\r\nBEGIN\r\n").as_bytes()).unwrap();
    let mut sends = |m: zbus::Result<Message>, flag: u8| {
        let mut bytes = m.unwrap().data().to_vec();
        bytes[2] |= flag;
        odd.write_all(&bytes).unwrap();
    };
    let bus_call = |what| Message::method_call("/org/freedesktop/DBus", what).unwrap().destination("org.freedesktop.DBus").unwrap();
    sends(bus_call("Hello").build(&()), 0);
    sends(bus_call("RequestName").build(&("org.example.Here", 4_u32)), 0);
    waits("the odd one", || names(&player.conn).iter().any(|n| n == "org.example.Here"));
    for to in names(&player.conn).into_iter().filter(|n| !known.contains(n)) {
        sends(Message::signal(OBJECT, PLAYER, "Seeked").unwrap().destination(to).unwrap().build(&5_i64), 0x80);
    }
    sends(bus_call("RequestName").build(&("org.example.Done", 4_u32)), 0);
    waits("all that is passed on", || names(&player.conn).iter().any(|n| n == "org.example.Done"));
    player.plays("Second");
    assert_eq!(panel.next("its next song").map(|m| m.title).as_deref(), Some("Second"));
}

/// A bus that is the test itself: what a connection to it hears of these messages, which come in one go with the last answer of
/// the beginning, and with this file.
fn hears_at_once(all: &[Vec<u8>], file: UnixStream) -> mpsc::Receiver<zbus::Result<i64>> {
    let (theirs, ours) = UnixStream::pair().unwrap();
    let (tell, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let conn = zbus::block_on(media::over(theirs).unwrap().internal_executor(false).build()).unwrap();
        let mut messages = MessageStream::from(&conn);
        let reads = async {
            loop {
                conn.executor().tick().await
            }
        };
        let hears = async {
            while let Some(m) = messages.next().await {
                let _ = tell.send(m.and_then(|m| m.body().deserialize()));
            }
        };
        zbus::block_on(future::or(hears, reads))
    });
    let mut asked = Vec::new();
    let mut reads = |end: &[u8]| {
        while !asked.windows(end.len()).any(|w| w == end) {
            let mut part = [0; 1024];
            let read = (&ours).read(&mut part).unwrap();
            asked.extend_from_slice(&part[..read]);
        }
    };
    reads(b"\r\n");
    (&ours).write_all(b"OK 0123456789abcdef0123456789abcdef\r\n").unwrap();
    reads(b"Hello");
    let hello = Message::method_call("/", "Hello").unwrap().build(&()).unwrap();
    let name = Message::method_return(&hello.header()).unwrap().build(&":1.7").unwrap();
    let all = [b"AGREE_UNIX_FD\r\n", &name.data()[..], &all.concat()].concat();
    let mut ours = Arc::new(Async::new(ours).unwrap());
    let sent = zbus::block_on(ours.sendmsg(&all, &[file.as_fd()])).unwrap();
    assert_eq!(sent, all.len());
    // (as long as somebody listens the bus is there)
    std::thread::spawn(move || zbus::block_on(ReadHalf::recvmsg(&mut ours, &mut [0])));
    heard
}

fn seeked(us: i64) -> Vec<u8> {
    Message::signal(OBJECT, PLAYER, "Seeked").unwrap().build(&us).unwrap().data().to_vec()
}

/// A file that comes while the connection is still being made is closed like any other. zbus would keep it for the next message
/// that says it has one, and read none that has none until then: when its own was passed over that was for ever.
#[test]
fn a_file_that_comes_early_is_closed_too() {
    let mut odd = seeked(1);
    // (no field of the header may have the number 0)
    odd[16] = 0;
    let (mut kept, sent) = UnixStream::pair().unwrap();
    let heard = hears_at_once(&[odd, seeked(2), seeked(3)], sent);
    for us in [2, 3] {
        assert_eq!(heard.recv_timeout(LONG).expect("what comes after it").unwrap(), us);
    }
    kept.set_read_timeout(Some(LONG)).unwrap();
    assert_eq!(kept.read(&mut [0]).unwrap(), 0, "nobody has the file");
}

/// The length of a message is read in its own byte order. One that has none, or that is longer than any may be, is the end of the
/// connection: nobody knows where the next one begins.
#[test]
fn a_message_without_a_length_ends_the_connection() {
    // (the first says in either order that much more belongs to it, and that never comes; the second is a byte too long)
    for odd in [b"x\x04\0\x01\0\x01\0\0\x01\0\0\0\0\0\0\0", b"l\x04\0\x01\xf1\xff\xff\x07\x01\0\0\0\0\0\0\0"] {
        let other = Message::signal(OBJECT, PLAYER, "Seeked").unwrap().endian(Endian::Big).build(&2_i64).unwrap();
        let heard = hears_at_once(&[seeked(1), other.data().to_vec(), odd.to_vec(), seeked(3)], UnixStream::pair().unwrap().0);
        for us in [1, 2] {
            assert_eq!(heard.recv_timeout(LONG).unwrap().unwrap(), us);
        }
        assert!(heard.recv_timeout(LONG).expect("an end").is_err());
    }
}

/// Between two songs many players say for a moment that they stopped, or name no song: the last one stays, and the card with it.
/// One that stops for good is told of all the same, and at once when another one plays.
#[test]
fn between_two_songs_the_last_one_stays() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    // one that keeps the title meanwhile, and one that does not
    for (title, named, next) in [("First", &["PlaybackStatus"][..], "Second"), ("", &["PlaybackStatus", "Metadata"], "Third")] {
        player.becomes(Now::new("Stopped", title), named);
        player.plays(next);
        assert_eq!(panel.next("the next song").map(|m| m.title).as_deref(), Some(next), "nothing in between");
    }
    let other = Player::proper(&bus, "other", "Playing", "Other");
    panel.hears("the one that began last", |m| m.title == "Other");
    other.becomes(Now::new("Stopped", "Other"), &["PlaybackStatus"]);
    other.plays("Another");
    for title in ["Third", "Another"] {
        assert_eq!(panel.next("the one that plays").map(|m| m.title).as_deref(), Some(title));
    }
    drop(other);
    player.becomes(Now::new("Stopped", ""), &["PlaybackStatus", "Metadata"]);
    panel.waits("it stopped", |m| m.is_none());
}

/// Two names of one program are one player, and playerctld, which repeats what others say, is none.
#[test]
fn a_program_is_one_player_and_a_stand_in_for_all_is_none() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Paused", "First");
    player.conn.request_name("org.mpris.MediaPlayer2.one.instance7").unwrap();
    let mut panel = Panel::new(&bus);
    let shown = panel.hears("the player", |m| m.title == "First").bus;
    let stand_in = Player::proper(&bus, "playerctld", "Playing", "First, repeated");
    stand_in.conn.request_name("org.mpris.MediaPlayer2.playerctld.instance7").unwrap();
    stand_in.plays("Second, repeated");
    player.plays("Second");
    assert_eq!(panel.next("its next song").unwrap().title, "Second");
    // (a question to the stand-in would be there before the one to the player, and be counted before this one is answered)
    player.waits_for_question(1);
    player.conn.call_method(Some(stand_in.name.as_str()), OBJECT, Some(PROPERTIES), "GetAll", &PLAYER).unwrap();
    assert_eq!(stand_in.asked(), 1, "nobody else asked the stand-in");
    // it gives up one of its names, and is the same one with the other
    player.conn.release_name(shown.as_str()).unwrap();
    assert!(panel.next("its other name").is_some_and(|m| m.bus != shown && m.title == "Second"));
}

/// What has the wrong type is as good as not said, and so is a speed no song can have.
#[test]
fn nonsense_is_not_taken_in() {
    let bus = Bus::new();
    let mut panel = Panel::new(&bus);
    let song = |title: Value<'static>, artist: Value<'static>, length: Value<'static>| -> Value<'static> {
        let all = [("xesam:title", title), ("xesam:artist", artist), ("mpris:length", length)];
        all.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<HashMap<String, Value>>().into()
    };
    let is = |status: Value<'static>, song: Value<'static>, place: Value<'static>, rate: Value<'static>| {
        HashMap::from([("PlaybackStatus", status), ("Metadata", song), ("Position", place), ("Rate", rate)])
    };
    // what it says, and the title, the artist and the length that are shown (none: the other player's song is)
    let all = [
        (is(7_u32.into(), "First".into(), "far".into(), true.into()), None),
        (is("Playing".into(), song(5_i64.into(), 6_i64.into(), "long".into()), (-9_i64).into(), "fast".into()), Some(("", "", 0))),
        (
            is("Playing".into(), song("A".into(), "One".into(), 5_000_000_000_u64.into()), 9_u64.into(), f64::NAN.into()),
            Some(("A", "One", 5_000_000_000)),
        ),
        (is("Playing".into(), song("B".into(), "".into(), (-5_i64).into()), "".into(), f64::INFINITY.into()), Some(("B", "", 0))),
    ];
    for (says, shown) in all {
        let other = Player::proper(&bus, "other", "Paused", "Other");
        panel.hears("the other one", |m| m.title == "Other");
        let player = Player::new(&bus, "one", Now::new("", ""), Manner::Says(says));
        player.waits_for_question(0);
        if let Some((title, artist, len)) = shown {
            let m = panel.hears("the player", |m| m.bus == player.name);
            assert_eq!((m.title.as_str(), m.artist.as_str(), m.len_us, m.playing), (title, artist, len, true));
            let (song, now) = (panel.last.as_ref().unwrap(), Instant::now());
            assert_eq!(song.now(now + Duration::from_secs(1)).pos_us - song.now(now).pos_us, 1_000_000, "at the usual speed");
        }
        drop(player);
        panel.hears("the other one again", |m| m.title == "Other");
        drop(other);
        panel.waits("both gone", |m| m.is_none());
    }
}

/// The same thing is said in more than one type, and not every song has everything.
#[test]
fn a_song_is_read_as_players_write_it() {
    let read = |what: &'static str, value: Value<'static>| {
        let song = Value::from(HashMap::from([(what, value)]));
        let m = Message::signal(OBJECT, PLAYER, "Said").unwrap().build(&HashMap::from([("Metadata", song)])).unwrap();
        players::read::<Said>(&m).unwrap().track.unwrap()
    };
    for length in [5_i64.into(), 5_u64.into(), 5_i32.into(), 5_u32.into()] {
        assert_eq!(read("mpris:length", length).length, 5);
    }
    for id in [ObjectPath::try_from("/a").unwrap().into(), "/a".into()] {
        assert_eq!(read("mpris:trackid", id).id, "/a");
    }
    for artist in ["One, Two".into(), vec!["One", "Two"].into()] {
        assert_eq!(read("xesam:artist", artist).artist, "One, Two");
    }
    let cover = |address: &str| read("mpris:artUrl", address.to_string().into()).art;
    assert_eq!(cover("file:///a.png").as_deref(), Some("file:///a.png"));
    assert_eq!((cover(""), cover(&"a".repeat(9000)), read("xesam:title", "A".into()).art), (None, None, None), "no cover");
}

/// A program may take names without end: only so many players are looked at, by the panel and by the key.
#[test]
fn a_crowd_is_not_asked_one_by_one() {
    let bus = Bus::new();
    let crowd: Vec<_> = (0..CROWD + 6).map(|n| Player::proper(&bus, &format!("p{n}"), "Playing", "One of many")).collect();
    let asked = |times| crowd.iter().filter(|p| p.asked() >= times).count();
    let panel = Panel::new(&bus);
    waits("the first question", || asked(1) >= CROWD);
    panel.players.look();
    waits("the second question", || asked(2) >= CROWD);
    assert_eq!(asked(1), CROWD);
    let all = || crowd.iter().map(Player::asked).sum::<usize>();
    let before = all();
    // (as above: more than one try)
    while all() == before {
        assert_eq!(bus.key("next"), (Some(0), String::new()));
    }
    waits("the key's questions", || all() >= before + CROWD);
    assert_eq!(all(), before + CROWD);
}

/// One that never answers and one that floods the bus hold up nobody: the proper one's songs are told of at once, and of the
/// flood no more than a part is listened to. Once it is over that player is heard again.
#[test]
fn a_bad_player_costs_nothing_but_itself() {
    let bus = Bus::new();
    let stuck = Player::new(&bus, "stuck", Now::new("Playing", "Never told"), Manner::NeverAnswers);
    let proper = Player::proper(&bus, "proper", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the proper one", |m| m.title == "First");
    stuck.waits_for_question(0);
    let noisy = Player::proper(&bus, "noisy", "Playing", "Noise");
    panel.hears("the noisy one, which began last", |m| m.title == "Noise");
    let before = panel.times;
    for n in 0..20_000 {
        noisy.plays(&format!("Noise {n}"));
    }
    noisy.turns("Paused");
    proper.plays("Second");
    panel.hears("the proper one's next song", |m| m.title == "Second");
    assert!(panel.times - before < 2_000, "told of {} times", panel.times - before);
    noisy.plays("Calm");
    panel.hears("the noisy one, once it is calm", |m| m.title == "Calm");
    drop((proper, noisy));
    // (the stuck one said nothing, so there is nothing to show of it)
    panel.waits("nothing to show", |m| m.is_none());
}

/// A browser tells some twenty things of each video, so whoever looks through short ones is past what one may say again and again.
/// It is never left out for long, however often that happens. A large message counts for many.
#[test]
fn one_that_says_much_is_soon_heard_again() {
    let bus = Bus::new();
    let player = Player::proper(&bus, "one", "Playing", "First");
    let mut panel = Panel::new(&bus);
    panel.hears("the player", |m| m.title == "First");
    // (once it is listened to again it is asked how it stands)
    for _ in 0..3 {
        player.says("Much", PLAYER, &"a".repeat(8_000_000));
    }
    player.waits_for_question(1);
    let since = Instant::now();
    for round in 0..8 {
        for n in 0..300 {
            player.plays(&format!("Video {n} of {round}"));
        }
        panel.hears("the last video", |m| m.title == format!("Video 299 of {round}"));
        assert!(since.elapsed() < LONG, "round {round}");
    }
}

/// A program that comes and goes without end is not listened to for a while. Whoever comes meanwhile is found afterwards, and of
/// the others it is known still which one played last.
#[test]
fn a_flood_of_names_ends_too() {
    let bus = Bus::new();
    let mut panel = Panel::new(&bus);
    let [first, _second] = ["First", "Second"].map(|title| Player::proper(&bus, title, "Paused", title));
    first.turns("Playing");
    panel.hears("one that plays", |m| m.title == "First" && m.playing);
    first.turns("Paused");
    panel.hears("the one that played last", |m| m.title == "First" && !m.playing);
    let other = Player::new(&bus, "other", Now::new("", ""), Manner::NeverAnswers);
    for _ in 0..1000 {
        other.conn.release_name(other.name.as_str()).unwrap();
        other.conn.request_name(other.name.as_str()).unwrap();
    }
    let third = Player::proper(&bus, "Third", "Playing", "Third");
    panel.hears("one that came meanwhile", |m| m.title == "Third");
    drop(third);
    assert_eq!(panel.next("the one that played last again").unwrap().title, "First");
    assert!(other.asked() < 500, "asked {} times", other.asked());
}

/// What a player says besides what is asked of it, however much, is read past: in the types of the bus's library each number of a
/// list takes 64 bytes, and this one's 8 MB would fill a gigabyte. Even more is not read at all.
#[test]
fn what_is_not_needed_takes_no_memory() {
    let says = |bytes: usize| {
        let much = vec![7_u8; bytes];
        Message::signal(OBJECT, PLAYER, "Said").unwrap().build(&HashMap::from([("xesam:lyrics", SerializeValue(&much))])).unwrap()
    };
    let m = says(8_000_000);
    let most = || {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap();
        line.trim().trim_end_matches(" kB").parse::<u64>().unwrap() / 1024
    };
    // (the most this program took so far is counted anew from here)
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = most();
    assert!(players::read::<Said>(&m).is_some());
    let more = most().saturating_sub(before);
    assert!(more < 200, "{more} MB more for a moment");
    assert!(players::read::<Said>(&says(9_000_000)).is_none());
}

/// Line breaks and other control characters are out, and what is too long is cut; a name written from right to left keeps its marks.
#[test]
fn a_title_is_one_line_and_has_an_end() {
    let bus = Bus::new();
    let mut panel = Panel::new(&bus);
    let long = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} ".repeat(2000);
    let cut = format!("{}\u{2026}", long.chars().take(299).collect::<String>());
    for (says, shown) in [
        ("One\nTwo\r\n\t Three\u{1b}[31m\u{2028}Four \u{85}", "One Two Three [31m Four"),
        ("\u{202b}\u{5e9}\u{5dc}\u{5d5}\u{5dd}\u{202c} \u{200f}!", "\u{202b}\u{5e9}\u{5dc}\u{5d5}\u{5dd}\u{202c} \u{200f}!"),
        (long.as_str(), cut.as_str()),
    ] {
        let _player = Player::proper(&bus, "one", "Playing", says);
        assert_eq!(panel.next("the player").unwrap().title, shown);
        drop(_player);
        panel.waits("it is gone", |m| m.is_none());
    }
}

/// The panel as the key's program asks it.
struct Shown(Players);

#[zbus::interface(name = "org.yggdrasil.Panel")]
impl Shown {
    fn media_player(&self) -> String {
        self.0.counts()
    }
}

/// The keys move the player the panel shows, whichever came first to the bus and whichever comes first by its name: of several that
/// play the one that began last, one that plays before one that is paused, and when none plays the one that played last.
#[test]
fn the_keys_and_the_panel_mean_the_same_player() {
    for (first, second) in [("abba", "zither"), ("zither", "abba")] {
        for early in [true, false] {
            let bus = Bus::new();
            let players = [first, second].map(|name| Player::proper(&bus, name, "Paused", name));
            // the panel is there from the start, or finds them there and one of them playing
            if !early {
                players[0].turns("Playing");
            }
            let mut panel = Panel::new(&bus);
            let served = bus.connect().name("org.yggdrasil.Panel").unwrap().serve_at("/Panel", Shown(panel.players.clone())).unwrap();
            let _served = served.build().unwrap();
            if early {
                panel.hears("one of them", |_| true);
                players[0].turns("Playing");
            }
            // what one of them does, and which one counts then
            let steps = [
                None,
                Some((1, "Playing", 1)),
                Some((1, "Paused", 0)),
                Some((0, "Paused", 0)),
                Some((1, "Playing", 1)),
                Some((1, "Paused", 1)),
            ];
            for (n, step) in steps.into_iter().enumerate() {
                let (does, counts) = step.map_or((None, 0), |(who, what, counts)| (Some((who, what)), counts));
                if let Some((who, what)) = does {
                    players[who].turns(what);
                }
                let plays = players[counts].now().status == "Playing";
                panel.hears("the one that counts", |m| m.bus == players[counts].name && m.playing == plays);
                let (key, method) = [("play-pause", "PlayPause"), ("next", "Next"), ("previous", "Previous")][n % 3];
                let mut wanted = ["", ""];
                wanted[counts] = method;
                bus.presses(key, &players.each_ref(), &wanted, &format!("{first}, {early}, step {n}"));
            }
        }
    }
}

/// Of two that play since before anybody listened nobody knows which began last. Then it is the one that came to the bus last, for
/// the panel, whoever answers it first, and for the key alone.
#[test]
fn two_from_before_are_told_apart_by_when_they_came() {
    let bus = Bus::new();
    let (first, second) = (Player::proper(&bus, "zither", "Playing", "First"), Player::proper(&bus, "abba", "Playing", "Second"));
    let holds = first.now.lock().unwrap();
    let mut panel = Panel::new(&bus);
    panel.hears("the one that answers first", |m| m.title == "Second");
    drop(holds);
    first.waits_for_question(0);
    // (once it is asked again its answer was sent)
    panel.players.look();
    first.waits_for_question(1);
    second.seeks(90_000_000);
    assert_eq!(panel.next("a jump").unwrap().title, "Second", "nothing was told in between");
    bus.presses("next", &[&first, &second], &["", "Next"], "the key alone");
}

/// Without a panel that answers, the keys go by what the players say themselves; one that is stuck holds them up for a moment only.
#[test]
fn the_keys_find_the_player_that_plays_by_themselves() {
    let bus = Bus::new();
    assert_eq!(key(&bus.dir.join("nobody"), "next"), (Some(0), String::new()), "no bus is no mistake");
    assert_eq!(bus.key("next"), (Some(0), String::new()), "neither is no player");
    let stuck = Player::new(&bus, "aaa", Now::new("Playing", ""), Manner::NeverAnswers);
    // (the paused one came last: who plays comes before that)
    let plays = Player::proper(&bus, "mmm", "Playing", "Second");
    let paused = Player::proper(&bus, "abba", "Paused", "First");
    let idle = Player::proper(&bus, "zither", "Stopped", "");
    let stand_in = Player::proper(&bus, "playerctld", "Playing", "Second, repeated");
    let all = [&stuck, &paused, &plays, &idle, &stand_in];
    bus.presses("play-pause", &all, &["", "", "PlayPause", "", ""], "no panel");
    // a panel that hangs, and one that knows of no player yet
    let hangs = Player::new(&bus, "org.yggdrasil.Panel", Now::new("", ""), Manner::NeverAnswers);
    bus.presses("next", &[&stuck, &paused, &plays, &hangs], &["", "", "Next", "MediaPlayer"], "a panel that hangs");
    drop(hangs);
    let served = bus.connect().name("org.yggdrasil.Panel").unwrap().serve_at("/Panel", Shown(Players::default())).unwrap();
    let _served = served.build().unwrap();
    bus.presses("stop", &all, &["", "", "Stop", "", ""], "a panel that knows none");
    // only the stuck one is left: the key is over all the same, and says that it did nothing
    drop((paused, plays, idle, stand_in));
    let (code, said) = bus.key("next");
    assert!(code == Some(1) && said.starts_with("yggdrasil-mediakey: org.mpris.MediaPlayer2.aaa: "), "{code:?} {said}");
}
