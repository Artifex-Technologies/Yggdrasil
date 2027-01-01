//! A service of the system bus whose questions this program answers: polkit, NetworkManager, BlueZ. Each knows its agent only as
//! long as it runs: one that starts anew (an update, a crash) or for the first time (Bluetooth, with an adapter that is plugged in
//! later) has to be told again. The bus says when a service comes or goes, so nothing here looks at a clock while nothing happens.
//!
//! Who owns the service's name is the only one who may ask, and take a question back. The bus's policy says who may take such a name.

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
    /// The questions that wait for an answer, the oldest first.
    open: Vec<Open>,
    /// How many there have been: the last one's number.
    count: u64,
}

struct Open {
    number: u64,
    /// What the service calls it when it takes it back.
    key: String,
    /// The pid of its box, once that is there.
    shown: Option<u32>,
}

impl Now {
    fn is_from_owner(&self, hdr: &Header<'_>) -> bool {
        hdr.sender().is_some_and(|from| self.owner.as_deref() == Some(from.as_str()))
    }

    /// The name has another owner, or none: nobody waits for an answer to the last one's questions. Says how many those were.
    fn belongs_to(&mut self, owner: Option<String>) -> usize {
        self.owner = owner;
        std::mem::take(&mut self.open).iter().map(Open::close).count()
    }
}

impl Open {
    fn close(&self) {
        if let Some(pid) = self.shown {
            // SAFETY: only a signal, to a box this program started; its pid is its own as long as it is here (`Question::over`)
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
    }
}

impl Service {
    pub fn new(name: &'static str, role: &'static str, sign_up: SignUp) -> Arc<Service> {
        Arc::new(Service { name, role, sign_up, now: Mutex::default(), lines: Mutex::default() })
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap()
    }

    /// A question that came with this message; None when it is not from the service. `key` is what `cancel` knows it by. To be
    /// called before the handler waits for anything: zbus starts the handlers in the order of the messages, so a cancel right
    /// behind its question finds it.
    pub fn question(self: &Arc<Service>, hdr: &Header<'_>, key: &str) -> Option<Question> {
        let mut now = self.now();
        if !now.is_from_owner(hdr) {
            return None;
        }
        now.count += 1;
        let number = now.count;
        now.open.push(Open { number, key: key.to_string(), shown: None });
        Some(Question { service: self.clone(), number })
    }

    /// The service takes back its questions with this key. An open box closes, one that is not there yet does not open. Says how
    /// many those were; None when the message is not from the service.
    pub fn cancel(&self, hdr: &Header<'_>, key: &str) -> Option<usize> {
        let mut now = self.now();
        if !now.is_from_owner(hdr) {
            return None;
        }
        Some(now.open.extract_if(.., |o| o.key == key).map(|o| o.close()).count())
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

    /// The service's name has a new owner, or none.
    fn belongs_to(self: &Arc<Service>, conn: &Connection, owner: Option<String>) {
        let open = self.now().belongs_to(owner.clone());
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

/// A question of the service, which waits for an answer until this is dropped.
pub struct Question {
    service: Arc<Service>,
    number: u64,
}

impl Question {
    /// Starts the question's box, unless the service took the question back or went (it cannot between the look and the start).
    pub fn open(&self, program: &mut Command) -> std::io::Result<Child> {
        let mut now = self.service.now();
        let Some(open) = now.open.iter_mut().find(|o| o.number == self.number) else {
            return Err(std::io::Error::other(format!("{} does not wait for an answer any more", self.service.name)));
        };
        let child = program.spawn()?;
        open.shown = Some(child.id());
        Ok(child)
    }

    /// Waits for the end of the question's box; the question ends with it. The box's pid is given back last: before, a cancel could
    /// still be sent to it, and it may be another program's by then.
    pub fn over(&self, mut shown: Child) {
        // SAFETY: `info` is this function's own; the kernel only writes to it
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, shown.id(), &mut info, libc::WEXITED | libc::WNOWAIT);
        }
        self.ends();
        let _ = shown.wait();
    }

    fn ends(&self) {
        self.service.now().open.retain(|o| o.number != self.number);
    }
}

impl Drop for Question {
    fn drop(&mut self) {
        self.ends();
    }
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
impl Service {
    /// One whose name this connection has.
    pub fn of(owner: &str) -> Arc<Service> {
        let service = Service::new("org.example", "agent", Box::new(|_, _| Ok(true)));
        service.now().belongs_to(Some(owner.into()));
        service
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::ExitStatusExt;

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

    fn message(from: &str) -> Message {
        Message::method_call("/", "Ask").unwrap().sender(from).unwrap().build(&()).unwrap()
    }

    /// A box that stays until it is closed, or for a minute.
    fn shows(question: &Question) -> std::io::Result<Child> {
        question.open(Command::new("/bin/sleep").arg("60"))
    }

    fn was_closed(mut shown: Child) -> bool {
        shown.wait().unwrap().signal() == Some(libc::SIGTERM)
    }

    #[test]
    fn no_box_opens_for_a_service_that_went_since_it_asked() {
        let service = Service::of(":1.5");
        let (one, other) = (message(":1.5"), message(":1.6"));
        let [shown, waits] = ["a", "b"].map(|key| service.question(&one.header(), key).unwrap());
        let open = shows(&shown).unwrap();
        assert_eq!(service.now().belongs_to(Some(":1.6".into())), 2);
        assert!(was_closed(open));
        assert!(shows(&waits).is_err());
        assert!(service.question(&one.header(), "c").is_none());
        // the old ones end without a word about the next one's
        let next = service.question(&other.header(), "a").unwrap();
        drop((shown, waits));
        assert_eq!(service.now().open.len(), 1);
        drop(next);
        assert!(service.now().open.is_empty());
    }

    #[test]
    fn a_question_is_taken_back_by_its_key_and_no_other() {
        let service = Service::of(":1.5");
        let (one, other) = (message(":1.5"), message(":1.6"));
        let [first, second, third] = ["first", "second", "third"].map(|key| service.question(&one.header(), key).unwrap());
        let [a, mut b] = [&first, &second].map(|q| shows(q).unwrap());
        assert_eq!(service.cancel(&other.header(), "first"), None, "somebody else");
        assert_eq!(service.now().open.len(), 3);
        assert_eq!(service.cancel(&one.header(), "first"), Some(1));
        assert!(was_closed(a));
        // one that is not there any more, one that never was, and one whose box is not open yet
        assert_eq!(["first", "fourth", "third"].map(|key| service.cancel(&one.header(), key)), [Some(0), Some(0), Some(1)]);
        assert!(shows(&third).is_err());
        let left: Vec<String> = service.now().open.iter().map(|o| o.key.clone()).collect();
        assert_eq!(left, ["second"], "nothing is kept of the others");
        assert!(b.try_wait().unwrap().is_none());
        assert_eq!(service.cancel(&one.header(), "second"), Some(1));
        assert!(was_closed(b));
        drop((first, second, third));
    }

    /// Its pid may be another program's as soon as it is given back.
    #[test]
    fn a_box_that_has_ended_keeps_its_pid_while_a_cancel_could_be_sent_to_it() {
        let service = Service::of(":1.5");
        let question = service.question(&message(":1.5").header(), "a").unwrap();
        let shown = shows(&question).unwrap();
        let pid = shown.id() as i32;
        // SAFETY: signals to the box of this test
        let signal = |signal| unsafe { libc::kill(pid, signal) } == 0;
        let now = service.now();
        std::thread::scope(|all| {
            all.spawn(|| question.over(shown));
            signal(libc::SIGKILL);
            std::thread::sleep(Duration::from_millis(200));
            let (listed, kept) = (now.open.len(), signal(0));
            drop(now);
            assert_eq!((listed, kept), (1, true));
        });
        assert!(service.now().open.is_empty() && !signal(0));
    }

    #[test]
    fn a_service_that_comes_and_goes_is_written_about_again_after_a_quiet_minute() {
        let (mut lines, start) = (Lines::default(), Instant::now());
        let mut at = |s: u64| lines.next(start + Duration::from_secs(s));
        assert_eq!((at(0), at(59), at(118)), (1, 2, 3), "each within a minute of the last");
        assert_eq!((at(178), at(179)), (1, 2), "a minute without one");
    }
}
