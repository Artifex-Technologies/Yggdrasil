//! The D-Bus side: registers with polkit as an authentication agent and answers `BeginAuthentication`.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use zbus::blocking::connection::Builder;
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

use crate::helper::{self, Outcome, Ui};
use crate::service::{Question, Service};

const OBJECT_PATH: &str = "/org/yggdrasil/PolicyKit1/AuthenticationAgent";
const POLKIT: &str = "org.freedesktop.PolicyKit1";

/// What the dialog is asked to do.
pub enum UiMsg {
    /// Start (or continue) a dialog for this request. `kind` is "admin" (polkit), "network" or "bluetooth"; `title` replaces the
    /// administrator heading for the other kinds.
    Begin {
        kind: String,
        title: String,
        message: String,
        action_id: String,
        user: String,
        program: String,
        command_line: String,
    },
    Prompt {
        text: String,
        echo: bool,
        reply: Sender<Option<String>>,
    },
    /// A yes-or-no question (Bluetooth pairing): `button` says yes, Cancel says no.
    Confirm {
        button: String,
        reply: Sender<bool>,
    },
    Message {
        text: String,
        error: bool,
    },
    /// The request is over (close the dialog).
    Done,
}

struct Agent {
    uid: u32,
    polkit: Arc<Service>,
}

/// The user name for a uid.
pub fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut res) };
    if rc != 0 || res.is_null() {
        return None;
    }
    Some(unsafe { std::ffi::CStr::from_ptr(pw.pw_name) }.to_string_lossy().into_owned())
}

/// Which identity to authenticate as: our own user when polkit offers it, else the first user it lists.
pub fn choose_identity(identities: &[(String, HashMap<String, OwnedValue>)], own_uid: u32) -> Option<u32> {
    let uids: Vec<u32> =
        identities.iter().filter(|(k, _)| k == "unix-user").filter_map(|(_, d)| d.get("uid").and_then(|v| u32::try_from(v).ok())).collect();
    if uids.contains(&own_uid) {
        Some(own_uid)
    } else {
        uids.first().copied()
    }
}

/// The password box runs as its own process, one per request (`yggdrasil-polkit --dialog`), talking JSON lines on its pipes:
/// requests go to its stdin, the typed answers come back on its stdout. When the request is over the process ends and its
/// window goes with it.
pub struct Bridge<'a> {
    question: &'a Question,
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
}

impl Bridge<'_> {
    /// Opens the question's box (a process of its own), which is closed when the service cancels the question or goes.
    pub fn open(question: &Question) -> std::io::Result<Bridge<'_>> {
        // the running program itself (/proc/self/exe), not its path: after a package update the path is a newer program (or, while
        // pacman replaces it, nothing), and a box opened from it must still speak this agent's protocol. It opened from the path
        // before, and an update left every administrator request failing without a password box.
        let exe = if std::path::Path::new("/proc/self/exe").exists() {
            std::path::PathBuf::from("/proc/self/exe")
        } else {
            std::env::current_exe()?
        };
        let mut child = question.open(
            std::process::Command::new(exe).arg("--dialog").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()),
        )?;
        let stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = std::io::BufReader::new(child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?);
        Ok(Bridge { question, child, stdin, stdout })
    }

    /// Ends the box, and the question with it.
    pub fn close(mut self) {
        self.send(serde_json::json!({"t": "done"}));
        drop(self.stdin);
        self.question.over(self.child);
    }

    /// Asks a yes-or-no question; false when cancelled or when the box was closed.
    pub fn confirm(&mut self, button: &str) -> bool {
        use std::io::BufRead;
        self.send(serde_json::json!({"t": "confirm", "button": button}));
        let mut line = String::new();
        if self.stdout.read_line(&mut line).unwrap_or(0) == 0 {
            return false;
        }
        serde_json::from_str::<serde_json::Value>(line.trim()).ok().and_then(|v| v.get("answer").and_then(|a| a.as_bool())).unwrap_or(false)
    }

    pub fn send(&mut self, v: serde_json::Value) {
        use std::io::Write;
        let _ = writeln!(self.stdin, "{v}");
        let _ = self.stdin.flush();
    }
}

impl Ui for Bridge<'_> {
    fn prompt(&mut self, text: &str, echo: bool) -> Option<String> {
        use std::io::BufRead;
        self.send(serde_json::json!({"t": "prompt", "text": text, "echo": echo}));
        let mut line = String::new();
        self.stdout.read_line(&mut line).ok()?;
        let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        v.get("answer").and_then(|a| a.as_str()).map(str::to_string)
    }
    fn message(&mut self, text: &str, error: bool) {
        self.send(serde_json::json!({"t": "message", "text": text, "error": error}));
    }
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    /// Runs on a thread of its own (the exchange with the password box blocks), so CancelAuthentication can be handled while it waits.
    #[allow(clippy::too_many_arguments)]
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let question = self.polkit.question(&hdr, &cookie).ok_or_else(not_polkit)?;
        let me = self.uid;
        // for pkexec, polkit's details name the program that will run (resolved by pkexec itself) and its command line
        let program = details.get("program").cloned().unwrap_or_default();
        let command_line = details.get("command_line").cloned().unwrap_or_default();
        blocking::unblock(move || authenticate(me, &question, action_id, message, program, command_line, cookie, identities)).await
    }

    /// polkit gave up on the request with this cookie (the program asking ended): close its box.
    fn cancel_authentication(&self, cookie: String, #[zbus(header)] hdr: zbus::message::Header<'_>) -> zbus::fdo::Result<()> {
        self.polkit.cancel(&hdr, &cookie).map(drop).ok_or_else(not_polkit)
    }
}

fn not_polkit() -> zbus::fdo::Error {
    zbus::fdo::Error::AccessDenied("only polkit may ask".into())
}

#[allow(clippy::too_many_arguments)]
fn authenticate(
    self_uid: u32,
    question: &Question,
    action_id: String,
    message: String,
    program: String,
    command_line: String,
    cookie: String,
    identities: Vec<(String, HashMap<String, OwnedValue>)>,
) -> zbus::fdo::Result<()> {
    {
        let Some(uid) = choose_identity(&identities, self_uid) else {
            return Err(zbus::fdo::Error::Failed("no user to authenticate as".into()));
        };
        let user = user_name(uid).ok_or_else(|| zbus::fdo::Error::Failed("unknown user".into()))?;
        let mut ui = Bridge::open(question).map_err(|e| {
            eprintln!("yggdrasil-polkit: cannot open the password box for {action_id}: {e}");
            zbus::fdo::Error::Failed(format!("cannot open the password box: {e}"))
        })?;
        ui.send(serde_json::json!({"t": "begin", "kind": "admin", "message": message, "action_id": action_id, "user": user, "program": program, "command_line": command_line}));
        // a wrong password gets three tries, each a new session with the helper (as the standard agents do)
        let mut result = Outcome::Failed;
        for attempt in 0..3 {
            result = match helper::authenticate(&user, &cookie, &mut ui) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("yggdrasil-polkit: the password check for {action_id} failed: {e}");
                    ui.close();
                    return Err(zbus::fdo::Error::Failed(e.to_string()));
                }
            };
            if result != Outcome::Failed {
                break;
            }
            if attempt < 2 {
                ui.message("Wrong password, try again.", true);
            }
        }
        ui.close();
        match result {
            Outcome::Authenticated => Ok(()),
            Outcome::Cancelled => Err(zbus::fdo::Error::Failed("org.freedesktop.PolicyKit1.Error.Cancelled".into())),
            Outcome::Failed => Err(zbus::fdo::Error::AuthFailed("authentication failed".into())),
        }
    }
}

/// Which session or process the agent serves.
pub enum Subject {
    Session(String),
    Process(u32),
}

fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // field 22, counted after the "(comm)" which may contain spaces
    let after = stat.rsplit_once(')')?.1;
    after.split_whitespace().nth(19)?.parse().ok()
}

/// Puts the agent on this connection, for polkit to ask about this session or process.
pub fn service(bus: Builder<'static>, subject: Subject) -> zbus::Result<(Builder<'static>, Arc<Service>)> {
    let (kind, details): (&str, HashMap<&str, Value>) = match subject {
        Subject::Session(id) => ("unix-session", HashMap::from([("session-id", Value::from(id))])),
        Subject::Process(pid) => {
            let start = process_start_time(pid).ok_or_else(|| zbus::Error::Failure("cannot read that process's start time".into()))?;
            ("unix-process", HashMap::from([("pid", Value::from(pid)), ("start-time", Value::from(start))]))
        }
    };
    let sign_up = move |conn: &Connection, polkit: &str| {
        let (path, authority) = ("/org/freedesktop/PolicyKit1/Authority", "org.freedesktop.PolicyKit1.Authority");
        let agent = ((kind, &details), "en_US.UTF-8", OBJECT_PATH);
        match conn.call_method(Some(polkit), path, Some(authority), "RegisterAuthenticationAgent", &agent) {
            Ok(_) => Ok(true),
            // another desktop's agent already answers password requests: not a failure; the other questions are still ours
            Err(e) if e.to_string().contains("already exists") => Ok(false),
            Err(e) => Err(e),
        }
    };
    let polkit = Service::new(POLKIT, "authentication agent", Box::new(sign_up));
    // SAFETY: getuid cannot fail
    let agent = Agent { uid: unsafe { libc::getuid() }, polkit: polkit.clone() };
    Ok((bus.serve_at(OBJECT_PATH, agent)?, polkit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(kind: &str, key: &str, v: u32) -> (String, HashMap<String, OwnedValue>) {
        (kind.to_string(), HashMap::from([(key.to_string(), OwnedValue::try_from(Value::from(v)).unwrap())]))
    }

    #[test]
    fn identity_prefers_the_current_user() {
        let ids = vec![id("unix-user", "uid", 0), id("unix-user", "uid", 1000), id("unix-group", "gid", 10)];
        assert_eq!(choose_identity(&ids, 1000), Some(1000));
        assert_eq!(choose_identity(&ids, 1234), Some(0));
        assert_eq!(choose_identity(&[id("unix-group", "gid", 10)], 1000), None);
    }

    /// polkit's cookie says which. (No test lets a question of polkit's get as far as its box: the computer's own helper would be
    /// asked to check a password.)
    #[test]
    fn a_cancel_is_for_the_question_with_its_cookie() {
        let polkit = Service::of(":1.5");
        let agent = Agent { uid: 0, polkit: polkit.clone() };
        let from = |sender: &str| zbus::message::Message::method_call("/", "Cancel").unwrap().sender(sender).unwrap().build(&()).unwrap();
        let (one, other) = (from(":1.5"), from(":1.6"));
        let [first, second] = ["1-a", "2-b"].map(|cookie| polkit.question(&one.header(), cookie).unwrap());
        assert!(agent.cancel_authentication("1-a".into(), other.header()).is_err());
        agent.cancel_authentication("1-a".into(), one.header()).unwrap();
        let opens = |question: &Question| question.open(&mut std::process::Command::new("/bin/true")).map(|mut c| c.wait()).is_ok();
        assert!(!opens(&first) && opens(&second));
    }

    #[test]
    fn root_has_a_name() {
        assert_eq!(user_name(0).as_deref(), Some("root"));
        assert!(process_start_time(std::process::id()).is_some());
    }
}
