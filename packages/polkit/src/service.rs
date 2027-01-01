//! A service of the system bus whose questions this program answers: polkit, NetworkManager, BlueZ. Each knows its agent only as
//! long as it runs: one that starts anew (an update, a crash) or for the first time (Bluetooth, with an adapter that is plugged in
//! later) has to be told again. The bus says when a service comes or goes, so nothing here looks at a clock while nothing happens.
//!
//! Who owns the service's name is the only one who may ask. The bus's policy says who may take such a name.

use std::process::{Child, Command};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::{Header, Type};
use zbus::MatchRule;

const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

/// The pauses before each try to sign up: a service can have its name a moment before its object answers.
const PAUSES: [Duration; 5] =
    [Duration::ZERO, Duration::from_millis(100), Duration::from_millis(300), Duration::from_secs(1), Duration::from_secs(3)];

/// Tells the service with this name on the bus (`:1.5`) that the agent is here. False: another program is its agent already.
type SignUp = Box<dyn Fn(&Connection, &str) -> zbus::Result<bool> + Send + Sync>;

pub struct Service {
    name: &'static str,
    /// What this program is to it, for the journal.
    role: &'static str,
    sign_up: SignUp,
    now: Mutex<Now>,
    lines: Mutex<Lines>,
}

#[derive(Default)]
struct Now {
    /// The connection that has the service's name (`:1.5`).
    owner: Option<String>,
    /// The open boxes (their pids).
    boxes: Vec<u32>,
}

impl Service {
    pub fn new(name: &'static str, role: &'static str, sign_up: SignUp) -> Arc<Service> {
        Arc::new(Service { name, role, sign_up, now: Mutex::default(), lines: Mutex::default() })
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap()
    }

    /// A question that came with this message; None when it is not from the service.
    pub fn question(self: &Arc<Service>, hdr: &Header<'_>) -> Option<Question> {
        let from = hdr.sender()?.as_str();
        (self.now().owner.as_deref() == Some(from)).then(|| Question { service: self.clone(), from: from.to_string() })
    }

    /// The service does not wait for the answer any more: closes the box, the last one when there are more.
    pub fn cancel(&self) {
        if let Some(pid) = self.now().boxes.pop() {
            close(pid);
        }
    }

    /// Signs up with the service whenever its name has a new owner. Returns when the bus is gone.
    fn follows(self: &Arc<Service>, conn: &Connection) -> zbus::Result<()> {
        // First hear of each change, then ask who is there, so that none falls in between. Only what the bus itself says about this
        // name gets into the queue: any program may send signals, and a full queue would keep the bus's answers back.
        let rule = MatchRule::builder().msg_type(Type::Signal).sender(BUS)?.interface(BUS)?.member("NameOwnerChanged")?;
        let changes = MessageIterator::for_match_rule(rule.add_arg(self.name)?.build(), conn, None)?;
        let (owner, known) = match conn.call_method(Some(BUS), BUS_PATH, Some(BUS), "GetNameOwner", &self.name) {
            Ok(m) => (Some(m.body().deserialize::<String>()?), m.recv_position()),
            Err(zbus::Error::MethodError(_, _, m)) => (None, m.recv_position()),
            Err(e) => return Err(e),
        };
        if owner.is_none() {
            let (service, conn) = (self.clone(), conn.clone());
            std::thread::spawn(move || service.starts(&conn));
        }
        self.belongs_to(conn, owner);
        for msg in changes {
            let msg = msg?;
            // (one from before the answer is in it)
            if msg.recv_position() > known {
                let (_, _, owner) = msg.body().deserialize::<(String, String, String)>()?;
                self.belongs_to(conn, Some(owner).filter(|o| !o.is_empty()));
            }
        }
        Ok(())
    }

    /// The service's name has a new owner, or none. Nobody waits for an answer to the last one's questions.
    fn belongs_to(self: &Arc<Service>, conn: &Connection, owner: Option<String>) {
        let open = {
            let mut now = self.now();
            now.owner = owner.clone();
            std::mem::take(&mut now.boxes).into_iter().map(close).count()
        };
        if open > 0 {
            self.say(&format!("{} went while it asked: its question is closed", self.name));
        }
        if let Some(owner) = owner {
            let (service, conn) = (self.clone(), conn.clone());
            std::thread::spawn(move || service.signs_up(&conn, &owner));
        }
    }

    /// Signs up with this owner of the name, and with no other: the next one has its own turn.
    fn signs_up(&self, conn: &Connection, owner: &str) {
        let is_there = || self.now().owner.as_deref() == Some(owner);
        let mut why = String::new();
        for pause in PAUSES {
            std::thread::sleep(pause);
            if !is_there() {
                return;
            }
            match (self.sign_up)(conn, owner) {
                Ok(true) => return self.say(&format!("registered as the {}", self.role)),
                Ok(false) => return self.say(&format!("another {} is already running; the questions are left to it", self.role)),
                Err(e) => why = e.to_string(),
            }
        }
        if is_there() {
            self.say(&format!("could not register as the {}: {why}", self.role));
        }
    }

    /// Has the bus start the service, which can take until the bus gives up. Once it has its name, the sign-up follows by itself.
    fn starts(&self, conn: &Connection) {
        if let Err(e) = conn.call_method(Some(BUS), BUS_PATH, Some(BUS), "StartServiceByName", &(self.name, 0u32)) {
            if self.now().owner.is_none() {
                self.say(&format!("{} is not running; this registers as the {} when it starts ({e})", self.name, self.role));
            }
        }
    }

    fn say(&self, what: &str) {
        match self.lines.lock().unwrap().next(Instant::now()) {
            ..Lines::MANY => eprintln!("yggdrasil-polkit: {what}"),
            Lines::MANY => {
                eprintln!(
                    "yggdrasil-polkit: {what} ({} comes and goes: no more lines about it until a minute passes without one)",
                    self.name
                );
            }
            _ => {}
        }
    }
}

/// How many lines the journal got about a service with less than a minute between them: one that starts again and again does not
/// fill it.
#[derive(Default)]
struct Lines {
    last: Option<Instant>,
    count: u32,
}

impl Lines {
    const MANY: u32 = 8;

    fn next(&mut self, now: Instant) -> u32 {
        if self.last.replace(now).is_some_and(|last| now.duration_since(last) >= Duration::from_secs(60)) {
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        self.count
    }
}

/// A question of the service, from the connection that had its name as it asked.
pub struct Question {
    service: Arc<Service>,
    from: String,
}

impl Question {
    /// Starts the question's box, unless the service went meanwhile (it cannot go between the look and the start).
    pub fn open(&self, program: &mut Command) -> std::io::Result<Child> {
        let mut now = self.service.now();
        if now.owner.as_ref() != Some(&self.from) {
            return Err(std::io::Error::other(format!("{} went", self.service.name)));
        }
        let child = program.spawn()?;
        now.boxes.push(child.id());
        Ok(child)
    }

    /// The box with this pid has ended.
    pub fn closed(&self, pid: u32) {
        self.service.now().boxes.retain(|b| *b != pid);
    }
}

fn close(pid: u32) {
    // SAFETY: only a signal, to a box this program started
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
}

/// Signs up with each service, now and whenever it starts anew. Returns when the bus is gone.
pub fn serve(conn: &Connection, services: [Arc<Service>; 3]) -> zbus::Result<()> {
    let (end, ended) = channel();
    for service in services {
        let (conn, end) = (conn.clone(), end.clone());
        std::thread::spawn(move || end.send(service.follows(&conn)));
    }
    ended.recv().unwrap_or(Ok(()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use zbus::blocking::connection::Builder;
    use zbus::message::Message;

    use super::*;

    /// What changed just before the bus said who has the name comes first, and is in that answer already.
    #[test]
    fn a_change_older_than_the_bus_s_answer_is_left_out() {
        let (ours, its) = UnixStream::pair().unwrap();
        let bus = std::thread::spawn(move || {
            let bus = Builder::async_io_unix_stream(its).server(zbus::Guid::generate()).unwrap().p2p().build().unwrap();
            let call = MessageIterator::from(&bus).next().unwrap().unwrap();
            let change = Message::signal(BUS_PATH, BUS, "NameOwnerChanged").unwrap().sender(BUS).unwrap();
            bus.send(&change.build(&("org.example", ":1.3", ":1.4")).unwrap()).unwrap();
            bus.reply(&call.header(), &":1.5").unwrap();
        });
        let conn = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let service = Service::new("org.example", "agent", Box::new(|_, _| Ok(true)));
        assert!(service.follows(&conn).is_err(), "the bus has gone");
        bus.join().unwrap();
        assert_eq!(service.now().owner.as_deref(), Some(":1.5"));
    }

    #[test]
    fn no_box_opens_for_a_service_that_went_since_it_asked() {
        let service = Service::new("org.example", "agent", Box::new(|_, _| Ok(true)));
        let question = Question { service: service.clone(), from: ":1.5".into() };
        service.now().owner = Some(":1.5".into());
        let mut open = question.open(&mut Command::new("/bin/true")).unwrap();
        assert_eq!(service.now().boxes, [open.id()]);
        open.wait().unwrap();
        question.closed(open.id());
        service.now().owner = Some(":1.6".into());
        assert!(question.open(&mut Command::new("/bin/true")).is_err());
        assert!(service.now().boxes.is_empty());
    }

    #[test]
    fn a_service_that_comes_and_goes_is_written_about_again_after_a_quiet_minute() {
        let (mut lines, start) = (Lines::default(), Instant::now());
        let mut at = |s: u64| lines.next(start + Duration::from_secs(s));
        assert_eq!((at(0), at(59), at(118)), (1, 2, 3), "each within a minute of the last");
        assert_eq!((at(178), at(179)), (1, 2), "a minute without one");
    }
}
