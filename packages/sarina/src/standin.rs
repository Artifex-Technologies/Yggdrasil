//! A stand-in for Sarina's host (`sarina app-host`), for the tests and for `--demo`: it listens on a socket, speaks the
//! same protocol 1.0 as the host (Sarina's docs/CONTRACTS.md "The app host"; `rust/sarina/src/app/wire.rs`) and plays
//! scripted runs instead of asking a model. Nothing in it reaches Sarina, a model or the network.
//!
//! What it keeps from the host: the hello both ways and its refusals, `ops` (the host's ten; the optional ones can be left
//! out), request ids (a whole number, else `"id": null`), answers in request order, the error codes, the event ring with
//! `missed` and `resync`, `at` on every event, `sessions_changed` (`run_id` "") after a run, one run at a time (`busy`),
//! a card's answer only from its own `choices` (a plan sent back needs a reason; every answer after the first is
//! `conflict`, before the run took the first and after, also once the card was put away, for the last 256 cards), an
//! answer past 16 MiB sent as `too_large` with its request's id, and a client line past 1 MiB closing the connection
//! with `closing` and no answer. Like the host, it bounds no event line. The prompt picks the run:
//!
//! - one that mentions "build": the plan's example, a file read, then a card before `cargo build`, its output, the answer
//! - "replace": an answer streamed, then replaced by the core's corrected one
//! - "error": a caution, then an error that ends the run
//! - "hidden": a card for a file write inside the workspace whose path holds a hidden character
//! - "notes": Sarina looks for a note, reads one, then a card before one is written
//! - anything else: a short answer
//!
//! Its conversations, notes, memory proposals and tiers are made up.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

mod notes;
use notes::Notes;

/// How the stand-in behaves.
#[derive(Clone, Debug)]
pub struct Options {
    /// the protocol version of its hello
    pub protocol: String,
    /// the time between two events of a run (none in the tests)
    pub pace: Duration,
    /// a run is already waiting on its card when the first client comes (the demo); FIRST is what was said to begin it
    pub preplay: bool,
    pub first: &'static str,
    /// the least number of notes in its vault
    pub notes: usize,
    /// the optional ops it answers and lists in its hello (`OPTIONAL_OPS`)
    pub ops: Vec<&'static str>,
    /// a conversation whose file is not this account's own: deleting it is `conflict`
    pub not_own: Option<&'static str>,
    /// the folder it says Sarina works in
    pub workspace: String,
    /// how many events its ring keeps (the host's: 4,000)
    pub ring: usize,
    /// how many clients it lets in at once (the host's: 8)
    pub max_clients: usize,
    /// whether it has a conversation open when it starts (a host that just started has none: its next run continues the
    /// newest saved one)
    pub open: bool,
}

/// The ops the window cannot do without.
const CORE_OPS: &[&str] = &["state", "sessions", "session", "start", "cancel", "approve", "events"];
/// The other ops of the host's hello, which the stand-in answers by default.
pub const OPTIONAL_OPS: &[&str] = &["session_delete", "memory", "memory_review", "tiers", "notes", "note", "note_save"];
/// The longest line taken from a client, without its newline (the host's `max_line`).
const MAX_LINE: usize = 1 << 20;
/// The longest answer sent, without its newline (the host's `max_out_line`); a longer one is `too_large`.
const MAX_ANSWER: usize = 16 << 20;
/// How many put-away cards are remembered, so a late answer to one is `conflict` (the host's: 256).
const DONE_CARDS: usize = 256;

impl Default for Options {
    fn default() -> Self {
        Options {
            protocol: "1.0".into(),
            pace: Duration::ZERO,
            preplay: false,
            first: "why did the build fail?",
            notes: 0,
            ops: OPTIONAL_OPS.to_vec(),
            not_own: None,
            workspace: "/home/example/Documents/Sarina".into(),
            ring: 4000,
            max_clients: 8,
            open: true,
        }
    }
}

impl Options {
    fn ops(&self) -> Vec<&'static str> {
        CORE_OPS.iter().chain(self.ops.iter()).copied().collect()
    }
}

struct Client {
    stream: UnixStream,
    outbox: VecDeque<String>,
    /// events after this sequence number are sent (None: not asked for)
    cursor: Option<i64>,
    closed: bool,
}

struct Hub {
    seq: i64,
    ring: Vec<(i64, String)>,
    clients: HashMap<u64, Client>,
    next_client: u64,
    /// the run going on: its id, its conversation, whether it waits on a card, and its stop switch
    run: Option<(String, String, bool, Arc<std::sync::atomic::AtomicBool>)>,
    next_run: u64,
    /// cards waiting: id -> (the card, where its answer goes, whether it was answered); a card stays until its run took
    /// the answer, so a second answer meanwhile is `conflict`
    cards: HashMap<String, (Value, Sender<String>, bool)>,
    /// cards put away (answered, timed out or cancelled), newest last: a late answer to one is `conflict`
    done_cards: VecDeque<String>,
    sessions: Vec<Value>,
    current: String,
    /// the conversation it had open was deleted: the next run that names none begins a new one
    begin_new: bool,
    memory: Vec<Value>,
    notes: Notes,
    /// every request taken, for the tests
    requests: Vec<Value>,
    stopping: bool,
}

struct Shared {
    hub: Mutex<Hub>,
    wake: Condvar,
    opts: Options,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, run_id: &str, event: &str, fields: Value) {
        let mut g = self.lock();
        g.seq += 1;
        let seq = g.seq;
        let mut m = fields.as_object().cloned().unwrap_or_default();
        m.insert("seq".into(), seq.into());
        m.insert("event".into(), event.into());
        m.insert("run_id".into(), run_id.into());
        m.insert("at".into(), "2026-12-10T10:00:05Z".into());
        g.ring.push((seq, Value::Object(m).to_string()));
        while g.ring.len() > self.opts.ring.max(1) {
            g.ring.remove(0);
        }
        drop(g);
        self.wake.notify_all();
    }

    fn bounds(g: &Hub) -> (i64, i64) {
        (g.ring.first().map_or(g.seq + 1, |e| e.0), g.seq)
    }
}

/// A stand-in host listening on a socket; it stops when dropped.
pub struct StandIn {
    path: PathBuf,
    shared: Arc<Shared>,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl StandIn {
    /// Listens at `path` (its folder made 0700, the socket 0600, as the host's).
    pub fn start(path: &Path, opts: Options) -> std::io::Result<StandIn> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        let t = now();
        let hub = Hub {
            seq: 0,
            ring: Vec::new(),
            clients: HashMap::new(),
            next_client: 0,
            run: None,
            next_run: 0,
            cards: HashMap::new(),
            done_cards: VecDeque::new(),
            sessions: vec![
                json!({"session_id": "s-build", "turns": 1, "tool_calls": 0, "preview": "what does this project build?", "modified_at": t - 600, "model": "local-model", "origin": "app"}),
                json!({"session_id": "s-tea", "turns": 2, "tool_calls": 0, "preview": "how long should green tea steep?", "modified_at": t - 3 * 3600, "model": "local-model", "origin": "voice"}),
                json!({"session_id": "s-backup", "turns": 5, "tool_calls": 4, "preview": "set up a backup of my documents", "modified_at": t - 30 * 3600, "model": "local-model", "origin": "app"}),
            ],
            current: if opts.open { "s-build".into() } else { String::new() },
            begin_new: false,
            memory: vec![
                json!({"entry_id": "m1", "session_id": "s-build", "scope": "user", "action": "add", "old_text": null, "content": "Prefers the exact commands to run in an answer.", "rationale": "Asked for the commands twice.", "created_at": "2026-12-10T09:00:00Z"}),
                json!({"entry_id": "m2", "session_id": "s-backup", "scope": "project", "action": "replace", "old_text": "Backups go to the USB disk.", "content": "Backups go to the second internal disk.", "rationale": "The backup target changed.", "created_at": "2026-12-09T18:00:00Z"}),
            ],
            notes: Notes::new(t, opts.notes),
            requests: Vec::new(),
            stopping: false,
        };
        let shared = Arc::new(Shared { hub: Mutex::new(hub), wake: Condvar::new(), opts });
        if shared.opts.preplay {
            start_run(&shared, shared.opts.first, Some("s-build".into()));
            // until the card is up
            let mut g = shared.lock();
            while g.cards.is_empty() {
                g = shared.wake.wait_timeout(g, Duration::from_millis(50)).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
            }
        }
        let s = shared.clone();
        std::thread::Builder::new().name("standin-accept".into()).spawn(move || {
            for conn in listener.incoming() {
                if s.lock().stopping {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let s2 = s.clone();
                let _ = std::thread::Builder::new().name("standin-client".into()).spawn(move || serve(&s2, conn));
            }
        })?;
        Ok(StandIn { path: path.to_path_buf(), shared })
    }

    /// Every request taken so far.
    pub fn requests(&self) -> Vec<Value> {
        self.shared.lock().requests.clone()
    }

    /// Lets every client go without a word, as a host that crashed (the socket stays).
    pub fn drop_clients(&self) {
        let mut g = self.shared.lock();
        for c in g.clients.values_mut() {
            c.closed = true;
            let _ = c.stream.shutdown(std::net::Shutdown::Both);
        }
        drop(g);
        self.shared.wake.notify_all();
    }

    /// An event as the host would send it, outside any run (a voice turn's end, a resync).
    pub fn emit(&self, run_id: &str, event: &str, fields: Value) {
        self.shared.emit(run_id, event, fields);
    }

    /// The note PATH written (TEXT) or removed (None), as if on the disk, and the event about it.
    pub fn change_note(&self, path: &str, text: Option<&str>) {
        let last = {
            let mut g = self.shared.lock();
            match text {
                Some(t) => g.notes.put(path, t, now()),
                None => g.notes.remove(path),
            }
            g.notes.last()
        };
        self.shared.emit("", "notes_changed", last);
    }

    /// The ring's last sequence number.
    pub fn last_seq(&self) -> i64 {
        self.shared.lock().seq
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        {
            let mut g = self.shared.lock();
            g.stopping = true;
            if let Some(run) = &g.run {
                run.3.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            for (_, tx, _) in g.cards.values() {
                let _ = tx.send(CANCEL.into());
            }
            for c in g.clients.values_mut() {
                c.closed = true;
                let _ = c.stream.shutdown(std::net::Shutdown::Both);
            }
        }
        self.shared.wake.notify_all();
        // the accept loop sees `stopping` at its next connection
        let _ = UnixStream::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// One connection: the hello both ways, then requests until it ends.
fn serve(s: &Arc<Shared>, conn: UnixStream) {
    let (Ok(read), Ok(write), Ok(kill)) = (conn.try_clone(), conn.try_clone(), conn.try_clone()) else { return };
    let id = {
        let mut g = s.lock();
        if g.stopping {
            return;
        }
        // the host's limit: the ninth is turned away before its hello
        if g.clients.len() >= s.opts.max_clients {
            drop(g);
            let mut w = write;
            let _ = w.write_all(format!("{}\n", json!({"closing": "too many clients are connected"})).as_bytes());
            let _ = w.shutdown(std::net::Shutdown::Both);
            return;
        }
        g.next_client += 1;
        let id = g.next_client;
        let (first, last) = Shared::bounds(&g);
        let hello =
            json!({"hello": "sarina", "protocol": s.opts.protocol, "first_seq": first, "last_seq": last, "ops": s.opts.ops()}).to_string();
        g.clients.insert(id, Client { stream: kill, outbox: VecDeque::from([hello]), cursor: None, closed: false });
        id
    };
    let sw = s.clone();
    let _ = std::thread::Builder::new().name("standin-writer".into()).spawn(move || writer(&sw, id, write));
    let mut lines = BufReader::new(read);
    let mut first = true;
    loop {
        let line = match read_line(&mut lines) {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(why) => {
                push(s, id, json!({"closing": why}).to_string());
                break;
            }
        };
        if first {
            first = false;
            if let Err(why) = check_hello(&line, &s.opts.protocol) {
                push(s, id, json!({"closing": why}).to_string());
                break;
            }
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let v = match serde_json::from_str::<Value>(&line) {
            Ok(v) if v.is_object() => v,
            _ => {
                push(
                    s,
                    id,
                    json!({"id": null, "ok": false, "error": {"code": "bad_request", "message": "a request is one JSON object"}})
                        .to_string(),
                );
                continue;
            }
        };
        s.lock().requests.push(v.clone());
        let Some(rid) = v.get("id").and_then(Value::as_u64).filter(|n| *n <= 1 << 53) else {
            let e = json!({"code": "bad_request", "message": "id must be a whole number from 0 to 2^53"});
            push(s, id, json!({"id": null, "ok": false, "error": e}).to_string());
            continue;
        };
        let op = v.get("op").and_then(Value::as_str).unwrap_or("");
        if op == "events" && s.opts.ops().contains(&op) {
            let after = match v.get("after") {
                None | Some(Value::Null) => None,
                Some(a) => match a.as_u64().filter(|n| *n <= 1 << 53) {
                    Some(n) => Some(n as i64),
                    None => {
                        let e = json!({"code": "bad_request", "message": "after must be a whole number"});
                        push(s, id, json!({"id": rid, "ok": false, "error": e}).to_string());
                        continue;
                    }
                },
            };
            let mut g = s.lock();
            let (first, last) = Shared::bounds(&g);
            let missed = after.is_some_and(|a| a < first - 1);
            let ok = json!({"id": rid, "ok": true, "result": {"first_seq": first, "last_seq": last, "missed": missed}}).to_string();
            if let Some(c) = g.clients.get_mut(&id) {
                c.outbox.push_back(ok);
                c.cursor = Some(after.map_or(last, |a| a.min(last)));
            }
            drop(g);
            s.wake.notify_all();
            continue;
        }
        let answer = match request(s, op, &v) {
            Ok(r) => json!({"id": rid, "ok": true, "result": r}),
            Err((code, msg)) => json!({"id": rid, "ok": false, "error": {"code": code, "message": msg}}),
        }
        .to_string();
        // as the host's `bounded_answer`: too long to send, the same id with `too_large`
        let answer = if answer.len() > MAX_ANSWER {
            json!({"id": rid, "ok": false, "error": {"code": "too_large", "message": "the answer is larger than a line may be"}})
                .to_string()
        } else {
            answer
        };
        push(s, id, answer);
    }
    // the closing line has a moment to go out
    std::thread::sleep(Duration::from_millis(50));
    let mut g = s.lock();
    if let Some(c) = g.clients.get_mut(&id) {
        c.closed = true;
        let _ = c.stream.shutdown(std::net::Shutdown::Both);
    }
    g.clients.remove(&id);
    drop(g);
    s.wake.notify_all();
}

/// One line from a client, without its newline: None at its end, the closing reason past `MAX_LINE`.
fn read_line(r: &mut BufReader<UnixStream>) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    loop {
        let chunk = r.fill_buf().map_err(|_| String::new())?;
        if chunk.is_empty() {
            return Ok(None);
        }
        let (take, done) = match chunk.iter().position(|&c| c == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        buf.extend_from_slice(&chunk[..take]);
        r.consume(if done { take + 1 } else { take });
        if buf.len() > MAX_LINE {
            return Err(format!("a line is longer than {MAX_LINE} bytes"));
        }
        if done {
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
    }
}

/// The host's check of a client's hello: `{"hello": NAME, "protocol": "1.x"}`; its reason when refused.
fn check_hello(line: &str, protocol: &str) -> Result<(), String> {
    let v: Value = serde_json::from_str(line).map_err(|_| "the first line must be a hello object".to_owned())?;
    if !v.get("hello").is_some_and(Value::is_string) {
        return Err("the first line must be a hello object".into());
    }
    let Some(p) = v.get("protocol").and_then(Value::as_str) else { return Err("the hello names no protocol version".into()) };
    if p.split('.').next() != protocol.split('.').next() {
        return Err(format!("protocol {p:?} is not spoken here; this host speaks {protocol}"));
    }
    Ok(())
}

fn push(s: &Shared, id: u64, line: String) {
    if let Some(c) = s.lock().clients.get_mut(&id) {
        c.outbox.push_back(line);
    }
    s.wake.notify_all();
}

fn writer(s: &Shared, id: u64, mut out: UnixStream) {
    loop {
        let mut lines = Vec::new();
        {
            let mut g = s.lock();
            loop {
                let (first, last) = Shared::bounds(&g);
                // a client behind the ring is told so (`resync`, no `seq`) before what the ring still holds
                let (resync, ring): (bool, Vec<(i64, String)>) = match g.clients.get(&id).and_then(|c| c.cursor) {
                    Some(cur) if last > cur => (cur < first - 1, g.ring.iter().filter(|e| e.0 > cur).cloned().collect()),
                    _ => (false, Vec::new()),
                };
                let Some(c) = g.clients.get_mut(&id) else { return };
                if c.closed && c.outbox.is_empty() {
                    return;
                }
                lines.extend(c.outbox.drain(..));
                if let Some(e) = ring.last() {
                    c.cursor = Some(e.0);
                }
                if resync {
                    lines.push(json!({"event": "resync", "first_seq": first, "last_seq": last}).to_string());
                }
                lines.extend(ring.into_iter().map(|e| e.1));
                if !lines.is_empty() {
                    break;
                }
                g = s.wake.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        }
        let mut buf = String::new();
        for l in lines {
            buf.push_str(&l);
            buf.push('\n');
        }
        if out.write_all(buf.as_bytes()).is_err() {
            return;
        }
    }
}

type Answer = Result<Value, (&'static str, String)>;

/// What a card's channel gets when the run is stopped.
const CANCEL: &str = "\u{0}cancel";

fn request(s: &Arc<Shared>, op: &str, v: &Value) -> Answer {
    if !s.opts.ops().contains(&op) {
        return Err(("unknown_op", "no such op".into()));
    }
    let str_of = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    match op {
        "state" => {
            let g = s.lock();
            let (first, last) = Shared::bounds(&g);
            let run = g.run.as_ref().map_or(Value::Null, |r| {
                json!({"run_id": r.0, "state": if r.2 { "waiting_approval" } else { "running" }, "session_id": r.1, "started_at": "2026-12-10T10:00:00Z"})
            });
            let pending: Vec<Value> = g.cards.values().map(|c| c.0.clone()).collect();
            let current = g.current.clone();
            Ok(json!({"run": run, "session_id": current, "pending_approvals": pending, "model": "local-model",
                "base_url": "", "access_tier": 2, "permissions": {"write": true, "shell": false}, "workspace": s.opts.workspace,
                "session_directory": "", "approval_timeout_seconds": 300, "first_seq": first, "last_seq": last}))
        }
        "sessions" => {
            let q = str_of("query").to_lowercase();
            let g = s.lock();
            let rows: Vec<Value> = g
                .sessions
                .iter()
                .filter(|r| {
                    q.is_empty()
                        || r["preview"].as_str().unwrap_or("").to_lowercase().contains(&q)
                        || r["session_id"].as_str().unwrap_or("").to_lowercase().contains(&q)
                })
                .map(|r| {
                    let mut r = r.clone();
                    r["current"] = (!g.current.is_empty() && r["session_id"] == g.current).into();
                    r
                })
                .collect();
            Ok(json!({"sessions": rows}))
        }
        "session" => {
            let id = str_of("session_id");
            let g = s.lock();
            let Some(row) = g.sessions.iter().find(|r| r["session_id"] == id.as_str()) else {
                return Err(("not_found", "session not found".into()));
            };
            Ok(json!({"session_id": id, "turns": row["turns"], "tool_calls": row["tool_calls"], "origin": row["origin"],
                "model": "local-model", "messages": transcript(&id), "usage": {}, "total_cost_usd": 0, "file_history": [],
                "plan": {"mode": "", "pending": "", "note": ""}}))
        }
        "session_delete" => {
            let id = str_of("session_id");
            let mut g = s.lock();
            // as the host's: a run whose conversation is not named yet may be using any of them
            if g.run.as_ref().is_some_and(|r| r.1.is_empty() || r.1 == id) {
                return Err(("busy", "a run is using that conversation (or has not named its own yet); stop it first".into()));
            }
            if !g.sessions.iter().any(|r| r["session_id"] == id.as_str()) {
                return Err(("not_found", "session not found".into()));
            }
            if s.opts.not_own == Some(id.as_str()) {
                let why = "the conversation's file is not a file of this account's own (a link is never followed); nothing was deleted";
                return Err(("conflict", why.into()));
            }
            g.sessions.retain(|r| r["session_id"] != id.as_str());
            let was_current = g.current == id;
            if was_current {
                g.current.clear();
                g.begin_new = true;
            }
            Ok(json!({"deleted": id, "notes_deleted": true, "was_current": was_current}))
        }
        "start" => {
            let prompt = str_of("prompt");
            if prompt.trim().is_empty() {
                return Err(("bad_request", "prompt must not be blank".into()));
            }
            let session = Some(str_of("session_id")).filter(|x| !x.is_empty());
            let new = v.get("new").and_then(Value::as_bool).unwrap_or(false);
            if new && session.is_some() {
                return Err(("bad_request", "give either session or new, not both".into()));
            }
            if let Some(id) = &session {
                if !s.lock().sessions.iter().any(|r| r["session_id"] == id.as_str()) {
                    return Err(("not_found", "session to resume not found".into()));
                }
            }
            if s.lock().run.is_some() {
                return Err(("busy", "a run is already in progress; stop it first".into()));
            }
            // the current conversation, else the newest saved one, else a new one ("")
            let session = if new { Some(String::new()) } else { session };
            let (run_id, sid) = start_run(s, &prompt, session);
            Ok(json!({"run_id": run_id, "session_id": sid, "resumed": !sid.is_empty()}))
        }
        "cancel" => {
            let g = s.lock();
            match &g.run {
                Some(r) => {
                    r.3.store(true, std::sync::atomic::Ordering::Relaxed);
                    let id = r.0.clone();
                    for (_, tx, _) in g.cards.values() {
                        let _ = tx.send(CANCEL.into());
                    }
                    drop(g);
                    s.wake.notify_all();
                    Ok(json!({"cancelled": true, "run_id": id}))
                }
                None => Ok(json!({"cancelled": false})),
            }
        }
        "approve" => {
            let id = str_of("approval_id");
            let decision = str_of("decision");
            let mut g = s.lock();
            if g.done_cards.contains(&id) {
                return Err(("conflict", "that approval was already answered, timed out or cancelled".into()));
            }
            let Some((card, tx, answered)) = g.cards.get_mut(&id) else {
                return Err(("not_found", "no pending approval with that id".into()));
            };
            // as the host's: a card answered once is `conflict` before anything else is checked
            if *answered {
                return Err(("conflict", "that card was already answered".into()));
            }
            let choices: Vec<String> =
                card["choices"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_owned)).collect();
            if !choices.contains(&decision) {
                return Err(("bad_request", format!("decision must be one of: {}", choices.join(", "))));
            }
            if card["kind"] == "plan" && decision == "revise" && str_of("reason").trim().is_empty() {
                return Err(("bad_request", "revising a plan needs feedback in reason".into()));
            }
            *answered = true;
            let _ = tx.send(decision.clone());
            Ok(json!({"approval_id": id, "decision": decision}))
        }
        "memory" => Ok(json!({"scopes": {"agent": {"entries": []}, "user": {"entries": ["Prefers short answers."]}},
            "pending_review": s.lock().memory, "limits": {"entry_chars": 1500, "scope_chars": 4000}})),
        "memory_review" => {
            let id = str_of("entry_id");
            let decision = str_of("decision");
            if decision != "approve" && decision != "reject" {
                return Err(("bad_request", "decision must be approve or reject".into()));
            }
            let mut g = s.lock();
            let before = g.memory.len();
            g.memory.retain(|m| m["entry_id"] != id.as_str());
            if g.memory.len() == before {
                return Err(("conflict", "no such proposal".into()));
            }
            Ok(if decision == "approve" {
                json!({"entry_id": id, "status": "approved", "scope": "user", "action": "add"})
            } else {
                json!({"entry_id": id, "status": "rejected"})
            })
        }
        "notes" => Ok(s.lock().notes.part(&str_of("index"), v.get("after").and_then(Value::as_u64).unwrap_or(0))),
        "note" => s.lock().notes.note(&str_of("path")).ok_or(("not_found", "no such note".into())),
        "note_save" => {
            let saved = s.lock().notes.save(&str_of("path"), &str_of("version"), &str_of("text"), now())?;
            let last = s.lock().notes.last();
            s.emit("", "notes_changed", last);
            Ok(saved)
        }
        "tiers" => {
            let tier = |name: &str, model: &str, enabled: bool, auto: bool, healthy: bool, why: &str, current: bool, data: &str| {
                json!({"name": name, "kind": "openai_compat", "base_url": "", "model": model, "api_key_env": "", "api_key_set": false,
                    "allow_data": data, "max_context": 0, "enabled": enabled, "auto": auto, "healthy": healthy, "why": why, "current": current})
            };
            Ok(json!({"configured": true, "config_path": "", "warnings": null, "tiers": [
                tier("local", "local-model", true, true, true, "", true, "all"),
                tier("larger", "larger-model", true, false, false, "not reachable", false, "public"),
                tier("council", "", false, false, false, "turned off", false, "none"),
            ]}))
        }
        "hello" => Err(("bad_request", "hello is only the first line".into())),
        _ => Err(("unknown_op", "no such op".into())),
    }
}

/// The saved messages of a made-up conversation.
fn transcript(id: &str) -> Value {
    match id {
        "s-build" => json!([
            {"role": "user", "content": "what does this project build?"},
            {"role": "assistant", "content": "A small command-line program, `demo`, from src/main.rs, linked against `libdemo`."}
        ]),
        "s-tea" => json!([
            {"role": "user", "content": "how long should green tea steep?"},
            {"role": "assistant", "content": "Two to three minutes, in water at about 80 °C."},
            {"role": "user", "content": "and black tea?"},
            {"role": "assistant", "content": "Three to five minutes, with water just off the boil."}
        ]),
        _ => json!([
            {"role": "user", "content": "set up a backup of my documents"},
            {"role": "assistant", "content": "", "tool_calls": [{"id": "b1", "type": "function", "function": {"name": "list_dir", "arguments": "{\"path\":\"/home/example/Documents\"}"}}]},
            {"role": "tool", "tool_call_id": "b1", "content": "{\"ok\":true}", "metadata": {"ok": true}},
            {"role": "assistant", "content": "Your documents are 2.1 GB; the second disk has room for them."}
        ]),
    }
}

/// One step of a scripted run.
enum Step {
    Emit(&'static str, Value),
    /// a card; then what follows an allow and what follows a deny
    Ask(Value, Vec<Step>, Vec<Step>),
}

fn script(prompt: &str, session: &str, run: &str) -> Vec<Step> {
    use Step::Emit;
    let p = prompt.to_lowercase();
    let start = Emit("run_start", json!({"prompt": prompt, "resumed": true, "session_id": session, "access_tier": 2}));
    let card = |id: &str, call: &str, tool: &str, effect: &str, args: Value, summary: &str, risk: &str, choices: &[&str]| {
        json!({"approval_id": id, "kind": "tool", "run_id": run, "session_id": session, "risk": risk, "created_at": "2026-12-10T10:00:05Z",
            "summary": summary, "choices": choices, "timeout_seconds": 300, "tool_name": tool, "tool_call_id": call, "effect": effect, "arguments": args})
    };
    // as the host's: the run's result, or null when it failed
    let done = |ok: bool| {
        let result = ok.then(
            || json!({"final_output": "", "session_id": session, "stop_reason": "stop", "turns": 1, "tool_calls": 0, "total_cost_usd": 0}),
        );
        Emit("done", json!({"result": result, "session_id": session, "ok": ok, "cancelled": false}))
    };
    if p.contains("build") {
        let answer = "The linker could not find `libdemo.so`: the `demo-libs` package is not installed. Install it and build again.";
        vec![
            start,
            Emit("turn_start", json!({"turn": 0})),
            Emit("text_delta", json!({"delta": "Let me look at the build "})),
            Emit("text_delta", json!({"delta": "first."})),
            Emit("assistant_message", json!({"turn": 0, "content": "Let me look at the build first.", "tool_calls": 2})),
            Emit("tool_call", json!({"tool_call_id": "c1", "name": "read_file", "effect": "read", "arguments": {"path": "src/main.rs"}})),
            Emit(
                "tool_result",
                json!({"tool_call_id": "c1", "name": "read_file", "ok": true, "content": "fn main() {\n    demo::run();\n}", "metadata": {}}),
            ),
            Emit("tool_call", json!({"tool_call_id": "c2", "name": "bash", "effect": "shell", "arguments": {"command": "cargo build"}})),
            Step::Ask(
                card(
                    "ap-1",
                    "c2",
                    "bash",
                    "shell",
                    json!({"command": "cargo build"}),
                    "run: cargo build",
                    "high: runs a command on this machine",
                    &["allow_once", "deny"],
                ),
                vec![
                    Emit("tool_delta", json!({"tool_call_id": "c2", "stream": "stderr", "delta": "   Compiling demo v0.1.0\n"})),
                    Emit(
                        "tool_delta",
                        json!({"tool_call_id": "c2", "stream": "stderr", "delta": "error: linking with `cc` failed: cannot find -ldemo\n"}),
                    ),
                    Emit(
                        "tool_result",
                        json!({"tool_call_id": "c2", "name": "bash", "ok": false, "content": "   Compiling demo v0.1.0\nerror: linking with `cc` failed: cannot find -ldemo\n", "metadata": {}}),
                    ),
                    Emit("turn_start", json!({"turn": 1})),
                    Emit("text_delta", json!({"delta": "The linker could not find `libdemo.so`: "})),
                    Emit("text_delta", json!({"delta": "the `demo-libs` package is not installed. Install it and build again."})),
                    Emit("assistant_message", json!({"turn": 1, "content": answer, "tool_calls": 0})),
                    Emit("claim_check", json!({"turn": 1})),
                    Emit("usage", json!({"usage": {}, "total_cost_usd": 0, "turns": 2, "tool_calls": 2})),
                    done(true),
                ],
                vec![
                    Emit(
                        "tool_result",
                        json!({"tool_call_id": "c2", "name": "bash", "ok": false, "content": "not run: denied", "metadata": {"error_kind": "denied"}}),
                    ),
                    Emit("turn_start", json!({"turn": 1})),
                    Emit(
                        "text_delta",
                        json!({"delta": "I did not run the build. The error is likely in the linking step; run `cargo build` and send me the output."}),
                    ),
                    Emit(
                        "assistant_message",
                        json!({"turn": 1, "content": "I did not run the build. The error is likely in the linking step; run `cargo build` and send me the output.", "tool_calls": 0}),
                    ),
                    done(true),
                ],
            ),
        ]
    } else if p.contains("notes") {
        let found = "Decisions/Backups go to the second disk.md  (Backups go to the second disk)  [keywords]\n  Backups go to the second disk\n\
                     Guides/Backups.md  (Backups)  [keywords, linked]\n  Backups\nGuides/Second disk.md  (Second disk)  [linked]\n  Second disk\n\
                     (A hit shows only the start of a note: read it with vault_read before you say what it contains.)";
        let new = json!({"path": "Guides/Restore a file.md", "mode": "append", "content": "The copies are on the second disk."});
        let saved = json!({"tool_call_id": "n3", "name": "vault_write", "ok": true, "content": "Updated Guides/Restore a file.md.", "metadata": {}});
        let not = json!({"tool_call_id": "n3", "name": "vault_write", "ok": false, "content": "not run: denied", "metadata": {}});
        vec![
            start,
            Emit("turn_start", json!({"turn": 0})),
            Emit(
                "tool_call",
                json!({"tool_call_id": "n1", "name": "vault_search", "effect": "read", "arguments": {"query": "where do backups go"}}),
            ),
            Emit("tool_result", json!({"tool_call_id": "n1", "name": "vault_search", "ok": true, "content": found, "metadata": {}})),
            Emit(
                "tool_call",
                json!({"tool_call_id": "n2", "name": "vault_read", "effect": "read", "arguments": {"path": "Restore a file"}}),
            ),
            Emit(
                "tool_result",
                json!({"tool_call_id": "n2", "name": "vault_read", "ok": true, "content": "Guides/Restore a file.md\n\n# Restore a file\n", "metadata": {}}),
            ),
            Emit("tool_call", json!({"tool_call_id": "n3", "name": "vault_write", "effect": "write", "arguments": new})),
            Step::Ask(
                card(
                    "ap-n",
                    "n3",
                    "vault_write",
                    "write",
                    new,
                    "vault_write on Guides/Restore a file.md",
                    "medium: changes files or saved state",
                    &["allow_once", "deny"],
                ),
                vec![Emit("tool_result", saved), done(true)],
                vec![Emit("tool_result", not), done(true)],
            ),
        ]
    } else if p.contains("replace") {
        vec![
            start,
            Emit("turn_start", json!({"turn": 0})),
            Emit("text_delta", json!({"delta": "Your disk is full because "})),
            Emit("text_delta", json!({"delta": "of old snapshots."})),
            Emit("assistant_message", json!({"turn": 0, "content": "Your disk is full because of old snapshots.", "tool_calls": 0})),
            Emit(
                "answer_replaced",
                json!({"turn": 0, "answer": "Your disk is 93% full. What I read does not show why, so I will not guess: Settings > Storage lists what takes the room."}),
            ),
            done(true),
        ]
    } else if p.contains("error") {
        vec![
            start,
            Emit("turn_start", json!({"turn": 0})),
            Emit("text_delta", json!({"delta": "Let me check that page."})),
            Emit("security_caution", json!({"turn": 0, "what": "The page asked Sarina to run a command; it was ignored."})),
            Emit("error", json!({"error": "the model did not answer in time", "error_type": "errorString"})),
            done(false),
        ]
    } else if p.contains("hidden") {
        vec![
            start,
            Emit("turn_start", json!({"turn": 0})),
            Emit(
                "tool_call",
                json!({"tool_call_id": "h1", "name": "write_file", "effect": "write", "arguments": {"path": "notes/\u{202e}txt.sh", "content": "echo hi\n"}}),
            ),
            Step::Ask(
                card(
                    "ap-h",
                    "h1",
                    "write_file",
                    "write",
                    json!({"path": "notes/\u{202e}txt.sh", "content": "echo hi\n"}),
                    "write_file on notes/\u{202e}txt.sh",
                    "medium: changes files or saved state",
                    &["allow_once", "allow_task", "deny"],
                ),
                vec![
                    Emit(
                        "tool_result",
                        json!({"tool_call_id": "h1", "name": "write_file", "ok": true, "content": "written", "metadata": {}}),
                    ),
                    done(true),
                ],
                vec![
                    Emit(
                        "tool_result",
                        json!({"tool_call_id": "h1", "name": "write_file", "ok": false, "content": "not written: denied", "metadata": {}}),
                    ),
                    done(true),
                ],
            ),
        ]
    } else {
        vec![
            start,
            Emit("turn_start", json!({"turn": 0})),
            Emit("text_delta", json!({"delta": "Hello. "})),
            Emit("text_delta", json!({"delta": "What should we look at?"})),
            Emit("assistant_message", json!({"turn": 0, "content": "Hello. What should we look at?", "tool_calls": 0})),
            done(true),
        ]
    }
}

/// Starts a scripted run on a thread of its own: its id and conversation.
fn start_run(s: &Arc<Shared>, prompt: &str, session: Option<String>) -> (String, String) {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (run_id, sid) = {
        let mut g = s.lock();
        g.next_run += 1;
        let run_id = format!("run-{}", g.next_run);
        let begin_new = std::mem::take(&mut g.begin_new);
        let sid = session.unwrap_or_else(|| {
            if begin_new {
                String::new()
            } else if g.current.is_empty() {
                g.sessions.first().map(|r| r["session_id"].as_str().unwrap_or("").to_owned()).unwrap_or_default()
            } else {
                g.current.clone()
            }
        });
        g.current = sid.clone();
        g.run = Some((run_id.clone(), sid.clone(), false, stop.clone()));
        (run_id, sid)
    };
    let steps = script(prompt, &sid, &run_id);
    let s2 = s.clone();
    let (r, sid2) = (run_id.clone(), sid.clone());
    let _ = std::thread::Builder::new().name("standin-run".into()).spawn(move || {
        play(&s2, &r, &sid2, steps, &stop);
        let mut g = s2.lock();
        g.run = None;
        g.cards.clear();
        if let Some(row) = g.sessions.iter_mut().find(|x| x["session_id"] == sid2.as_str()) {
            row["turns"] = (row["turns"].as_i64().unwrap_or(0) + 1).into();
            row["modified_at"] = now().into();
        }
        drop(g);
        s2.wake.notify_all();
        // the host's watch of the session folder: a conversation was saved
        if !sid2.is_empty() {
            s2.emit("", "sessions_changed", json!({}));
        }
    });
    (run_id, sid)
}

fn play(s: &Arc<Shared>, run: &str, session: &str, steps: Vec<Step>, stop: &std::sync::atomic::AtomicBool) {
    // as the host's: a stopped run did not fail
    let cancelled = |s: &Shared| {
        let result = json!({"final_output": "Interrupted.", "session_id": session, "stop_reason": "interrupted", "turns": 1, "tool_calls": 0, "total_cost_usd": 0});
        s.emit(run, "done", json!({"result": result, "session_id": session, "ok": true, "cancelled": true}));
    };
    for step in steps {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return cancelled(s);
        }
        if !s.opts.pace.is_zero() {
            std::thread::sleep(s.opts.pace);
        }
        match step {
            Step::Emit(name, fields) => s.emit(run, name, fields),
            Step::Ask(card, allowed, denied) => {
                let id = card["approval_id"].as_str().unwrap_or("").to_owned();
                let (tx, rx) = channel();
                {
                    let mut g = s.lock();
                    g.cards.insert(id.clone(), (card.clone(), tx, false));
                    if let Some(r) = g.run.as_mut() {
                        r.2 = true;
                    }
                }
                s.emit(run, "approval_request", json!({"approval": card}));
                // answered, cancelled, or the timeout (a deny)
                let (decision, answered) = match rx.recv_timeout(Duration::from_secs(300)) {
                    Ok(d) if d != CANCEL => (d, true),
                    Ok(_) | Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => ("deny".to_owned(), false),
                };
                {
                    let mut g = s.lock();
                    g.cards.remove(&id);
                    g.done_cards.push_back(id.clone());
                    if g.done_cards.len() > DONE_CARDS {
                        g.done_cards.pop_front();
                    }
                    if let Some(r) = g.run.as_mut() {
                        r.2 = false;
                    }
                }
                s.emit(run, "approval_resolved", json!({"approval_id": id, "decision": decision, "answered": answered}));
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    return cancelled(s);
                }
                let rest = if decision.starts_with("allow") { allowed } else { denied };
                return play(s, run, session, rest, stop);
            }
        }
    }
}
