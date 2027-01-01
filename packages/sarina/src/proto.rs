//! Every detail of Sarina's local interface lives here and nowhere else: the socket's path, the hello, the requests and
//! their fields, the answers and the events. The rest of the app speaks in the types below, so a change of the contract
//! (Sarina's docs/CONTRACTS.md, "The app host", protocol 1.0; its code is `rust/sarina/src/app/wire.rs` and `host.rs`) is
//! a change of this file.
//!
//! The wire: one JSON object per line, both ways. The host's first line is its hello
//! `{"hello": "sarina", "protocol": "1.0", "ops": [...], "first_seq": F, "last_seq": L}`, the app's first line its own
//! `{"hello": "yggdrasil-sarina", "protocol": "1.0"}`. The app then sends requests `{"id": n, "op": "...", ...}` and gets
//! answers `{"id": n, "ok": true, "result": ...}` or `{"id": n, "ok": false, "error": {"code": ..., "message": ...}}`, in
//! the order it sent them; only a line the host could not use (not a JSON object, no usable id) is answered with
//! `"id": null`, and every other answer, `too_large` too, carries its request's id. Events come as
//! `{"seq": n, "event": "...", "run_id": "...", "at": "...", ...}` once `events` asked for them, and
//! `{"event": "resync", ...}` (no `seq`) when some were missed. The host's last line before it lets a connection go is
//! `{"closing": reason}`. Fields, events and result keys this app does not know are ignored.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

/// The protocol this app speaks; a host whose major version differs is not used.
pub const PROTOCOL: &str = "1.0";
/// How the app names itself in its hello.
pub const CLIENT_NAME: &str = "yggdrasil-sarina";
/// How the host names itself in its hello; anything else at the socket is not Sarina's app host.
pub const HOST_NAME: &str = "sarina";
/// The longest line taken from the host, without its newline: one cap for every line, the host's own bound. Sarina's
/// docs/CONTRACTS.md, "The app host", Bounds: "An answer is at most 16 MiB (an event line has no bound, above)" (wire.rs
/// `bounded_answer`, host.rs `max_out_line`: a longer answer is sent as `too_large` with its id). So no answer passes
/// this; an event can, until Sarina's row SAR-182 bounds events too. A longer line is not cut and read on: the link is
/// made again and the window goes on past it (client.rs `Down::Overlong`, model.rs).
pub const MAX_LINE: usize = 16 << 20;
/// The longest line the app may send, without its newline: the host closes the connection past 1 MiB, so a request that
/// long is not sent at all.
pub const MAX_REQUEST: usize = 1 << 20;
/// The longest text of a note that Sarina's host takes, in bytes (its `MAX_NOTE_BYTES`).
pub const MAX_NOTE: usize = 512 << 10;
/// The time the host gives a line from its first byte to its newline; the app's writes give up after it.
pub const LINE_TIME: std::time::Duration = std::time::Duration::from_secs(30);

/// The socket in a runtime folder: `labyrinth-sarina/app.sock`.
pub fn socket_in(runtime: &Path) -> PathBuf {
    runtime.join("labyrinth-sarina").join("app.sock")
}

/// The host's socket for this account: `$XDG_RUNTIME_DIR/labyrinth-sarina/app.sock`, taken from the runtime folder only.
/// Refused (with the reason) when the variable is unset or relative, or the folder is not this account's own.
pub fn socket_path() -> Result<PathBuf, String> {
    // SAFETY: getuid cannot fail and touches no memory
    socket_from(std::env::var_os("XDG_RUNTIME_DIR"), unsafe { libc::getuid() })
}

/// [`socket_path`] for a given value of `XDG_RUNTIME_DIR` and account.
pub fn socket_from(runtime: Option<std::ffi::OsString>, uid: u32) -> Result<PathBuf, String> {
    use std::os::unix::fs::MetadataExt;
    let Some(dir) = runtime.map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()) else {
        return Err("XDG_RUNTIME_DIR isn't set, so Sarina can't be found".into());
    };
    if !dir.is_absolute() {
        return Err("XDG_RUNTIME_DIR isn't an absolute path, so this window won't look for Sarina there".into());
    }
    match std::fs::metadata(&dir) {
        Ok(m) if m.is_dir() && m.uid() == uid => Ok(socket_in(&dir)),
        Ok(_) => {
            Err("The runtime folder (XDG_RUNTIME_DIR) doesn't belong to your account, so this window won't look for Sarina there".into())
        }
        Err(_) => Err("The runtime folder (XDG_RUNTIME_DIR) doesn't exist".into()),
    }
}

/// The client's hello line.
pub fn hello_line() -> String {
    json!({"hello": CLIENT_NAME, "protocol": PROTOCOL}).to_string()
}

/// Whether a host's protocol version is one this app speaks (the same major version).
pub fn speaks(protocol: &str) -> bool {
    protocol.split('.').next() == PROTOCOL.split('.').next()
}

/// A plan card's answers and a tool card's, as the host names them.
pub const ALLOW_ONCE: &str = "allow_once";
pub const ALLOW_TASK: &str = "allow_task";
pub const DENY: &str = "deny";
pub const PLAN_APPROVE: &str = "approve";
pub const PLAN_REVISE: &str = "revise";
pub const PLAN_REJECT: &str = "reject";

/// What a tool call does, as the host says it (`effect`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Read,
    Write,
    Shell,
    Other,
}

impl Effect {
    fn parse(s: &str) -> Effect {
        match s {
            "read" => Effect::Read,
            "write" => Effect::Write,
            "shell" => Effect::Shell,
            _ => Effect::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Effect::Read => "read",
            Effect::Write => "write",
            Effect::Shell => "shell",
            Effect::Other => "other",
        }
    }
}

/// A request the app sends.
#[derive(Clone, Debug, PartialEq)]
pub enum Req {
    State,
    Sessions {
        query: String,
    },
    Session {
        id: String,
    },
    /// a prompt, continuing `session` (None: the conversation the host has open)
    Start {
        prompt: String,
        session: Option<String>,
    },
    Cancel,
    Approve {
        approval: String,
        decision: String,
        reason: String,
    },
    /// follow events after this sequence number (None: from now)
    Events {
        after: Option<i64>,
    },
    Memory,
    /// keep (true) or drop one proposal of the review queue
    MemoryReview {
        entry: String,
        keep: bool,
    },
    Tiers,
    /// delete a saved conversation and its notes
    DeleteSession {
        id: String,
    },
    /// which notes Sarina has: what changed after number `after` of the list `index` (None: all of them)
    Notes {
        after: Option<(String, u64)>,
    },
    /// one note with its text
    Note {
        path: String,
    },
    /// a changed note: `text` in the place of what had the version `version`
    NoteSave {
        path: String,
        version: String,
        text: String,
    },
}

/// The optional ops a view stands on: each is shown only when the host lists it in its hello's `ops`.
pub const OP_MEMORY: &str = "memory";
pub const OP_MEMORY_REVIEW: &str = "memory_review";
pub const OP_TIERS: &str = "tiers";
/// Hosts from before 2026-12-11 do not list it.
pub const OP_SESSION_DELETE: &str = "session_delete";
/// All three only when Sarina has a vault (`SARINA_VAULT`), and not by hosts from before 2026-12-30.
pub const OP_NOTES: &str = "notes";
pub const OP_NOTE: &str = "note";
pub const OP_NOTE_SAVE: &str = "note_save";

/// The ops a protocol 1.0 host without a vault lists in its hello (Sarina's `app::wire::OPS`). Installed add-ons are not an op of 1.0.
pub const HOST_OPS: [&str; 11] =
    ["state", "sessions", "session", OP_SESSION_DELETE, "start", "cancel", "approve", "events", OP_MEMORY, OP_MEMORY_REVIEW, OP_TIERS];

impl Req {
    /// The line for this request with id `id`.
    pub fn line(&self, id: u64) -> String {
        let mut m = Map::new();
        m.insert("id".into(), id.into());
        m.insert("op".into(), self.op().into());
        let mut put = |k: &str, v: Value| {
            m.insert(k.into(), v);
        };
        match self {
            Req::Sessions { query } if !query.trim().is_empty() => put("query", query.trim().into()),
            Req::Session { id } | Req::DeleteSession { id } => put("session_id", id.as_str().into()),
            Req::Start { prompt, session } => {
                put("prompt", prompt.as_str().into());
                if let Some(s) = session {
                    put("session_id", s.as_str().into());
                }
            }
            Req::Approve { approval, decision, reason } => {
                put("approval_id", approval.as_str().into());
                put("decision", decision.as_str().into());
                if !reason.is_empty() {
                    put("reason", reason.as_str().into());
                }
            }
            Req::Events { after: Some(a) } => put("after", (*a).max(0).into()),
            Req::Notes { after: Some((index, last)) } => {
                put("index", index.as_str().into());
                put("after", (*last).into());
            }
            Req::Note { path } => put("path", path.as_str().into()),
            Req::NoteSave { path, version, text } => {
                put("path", path.as_str().into());
                put("version", version.as_str().into());
                put("text", text.as_str().into());
            }
            Req::MemoryReview { entry, keep } => {
                put("entry_id", entry.as_str().into());
                put("decision", if *keep { "approve" } else { "reject" }.into());
            }
            _ => {}
        }
        Value::Object(m).to_string()
    }

    pub fn op(&self) -> &'static str {
        match self {
            Req::State => "state",
            Req::Sessions { .. } => "sessions",
            Req::Session { .. } => "session",
            Req::Start { .. } => "start",
            Req::Cancel => "cancel",
            Req::Approve { .. } => "approve",
            Req::Events { .. } => "events",
            Req::Memory => "memory",
            Req::MemoryReview { .. } => "memory_review",
            Req::Tiers => "tiers",
            Req::DeleteSession { .. } => OP_SESSION_DELETE,
            Req::Notes { .. } => OP_NOTES,
            Req::Note { .. } => OP_NOTE,
            Req::NoteSave { .. } => OP_NOTE_SAVE,
        }
    }
}

/// An error the host answered. Its codes: `bad_request`, `unknown_op`, `not_found`, `busy`, `conflict` (a card already
/// answered, timed out or cancelled, while the host remembers it: its last 256; a memory decision the queue refused),
/// `failed` (the run could not be built), `too_large` (an answer longer than a host line may be; with the request's id).
#[derive(Clone, Debug, PartialEq)]
pub struct WireError {
    pub code: String,
    pub message: String,
}

impl WireError {
    /// A run is already going (or the host is ending).
    pub fn busy(&self) -> bool {
        self.code == "busy"
    }
    /// What it asked for is not there any more: a conversation removed (`not_found`), or a card already answered here,
    /// by another window, by its timeout or by a cancel (`conflict`, every answer after the first; `not_found` once the
    /// host no longer remembers the card).
    pub fn not_found(&self) -> bool {
        self.code == "not_found" || self.code == "conflict"
    }
    /// The answer was longer than the host sends in one line.
    pub fn too_large(&self) -> bool {
        self.code == "too_large"
    }
}

/// One line from the host.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// `name`: what the host calls itself (`sarina`); `ops`: the op names it answers (empty when its hello lists none)
    Hello {
        name: String,
        protocol: String,
        first_seq: i64,
        last_seq: i64,
        ops: Vec<String>,
    },
    /// the host lets the connection go, and why
    Closing(String),
    /// an answer; `id` None for `"id": null` (the host could not use a line: not one this app sends)
    Answer {
        id: Option<u64>,
        result: Result<Value, WireError>,
    },
    Event {
        seq: Option<i64>,
        run_id: String,
        event: Event,
    },
    /// a line this app does not understand (ignored)
    Other,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn i(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or(0)
}

fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

/// One line from the host, read.
pub fn parse_line(line: &str) -> Incoming {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { return Incoming::Other };
    if !v.is_object() {
        return Incoming::Other;
    }
    if let Some(why) = v.get("closing") {
        return Incoming::Closing(why.as_str().unwrap_or("Sarina closed the connection").to_owned());
    }
    if v.get("hello").is_some() {
        let ops = v
            .get("ops")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        return Incoming::Hello {
            name: s(&v, "hello"),
            protocol: s(&v, "protocol"),
            first_seq: i(&v, "first_seq"),
            last_seq: i(&v, "last_seq"),
            ops,
        };
    }
    // an event first: `done` and `tool_result` carry an `ok` of their own
    if let Some(name) = v.get("event").and_then(Value::as_str) {
        return Incoming::Event { seq: v.get("seq").and_then(Value::as_i64), run_id: s(&v, "run_id"), event: Event::parse(name, &v) };
    }
    if let Some(ok) = v.get("ok").and_then(Value::as_bool) {
        let id = v.get("id").and_then(Value::as_u64);
        let result = if ok {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else {
            let e = v.get("error").cloned().unwrap_or(Value::Null);
            Err(WireError { code: s(&e, "code"), message: s(&e, "message") })
        };
        return Incoming::Answer { id, result };
    }
    Incoming::Other
}

/// An approval card as the host sends it (in `state` and in `approval_request`).
#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub id: String,
    /// a tool call, or a plan
    pub plan: bool,
    pub run_id: String,
    pub tool: String,
    /// the call it holds up; empty for a plan, and from a host older than 2026-12-11
    pub call: String,
    pub effect: Effect,
    pub arguments: Value,
    pub summary: String,
    pub plan_text: String,
    pub risk: String,
    /// the answers the host offers, in its order
    pub choices: Vec<String>,
    pub timeout_seconds: i64,
}

impl Approval {
    pub fn parse(v: &Value) -> Approval {
        Approval {
            id: s(v, "approval_id"),
            plan: s(v, "kind") == "plan",
            run_id: s(v, "run_id"),
            tool: s(v, "tool_name"),
            call: s(v, "tool_call_id"),
            effect: Effect::parse(&s(v, "effect")),
            arguments: v.get("arguments").cloned().unwrap_or(Value::Null),
            summary: s(v, "summary"),
            plan_text: s(v, "plan"),
            risk: s(v, "risk"),
            choices: v
                .get("choices")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default(),
            timeout_seconds: i(v, "timeout_seconds"),
        }
    }

    /// The text the card shows as it would be sent: a shell command as it is, a plan as it is, any other call's
    /// arguments as JSON.
    pub fn text(&self) -> String {
        if self.plan {
            return self.plan_text.clone();
        }
        if let Some(c) = self.arguments.get("command").and_then(Value::as_str) {
            return c.to_owned();
        }
        match &self.arguments {
            Value::Null => self.summary.clone(),
            a => serde_json::to_string_pretty(a).unwrap_or_default(),
        }
    }

    /// Every string the call carries (its arguments' strings, the plan, the summary), for the hidden-character check.
    pub fn strings(&self) -> Vec<String> {
        fn walk(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::String(t) => out.push(t.clone()),
                Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
                Value::Object(o) => o.iter().for_each(|(k, x)| {
                    out.push(k.clone());
                    walk(x, out)
                }),
                _ => {}
            }
        }
        let mut out = vec![self.summary.clone(), self.plan_text.clone()];
        walk(&self.arguments, &mut out);
        out
    }
}

/// What the host says is going on (`state`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// the run in progress and its id
    pub run: Option<String>,
    /// the conversation the host has open ("" none yet)
    pub session_id: String,
    pub pending: Vec<Approval>,
    pub model: String,
    pub access_tier: Option<i64>,
    pub may_write: bool,
    pub may_shell: bool,
    /// the folder Sarina works in
    pub workspace: String,
    pub first_seq: i64,
    pub last_seq: i64,
}

impl State {
    pub fn parse(v: &Value) -> State {
        let run = v.get("run").filter(|r| r.is_object()).filter(|r| s(r, "state") != "finished").map(|r| s(r, "run_id"));
        let perms = v.get("permissions").cloned().unwrap_or(Value::Null);
        State {
            run,
            session_id: s(v, "session_id"),
            pending: v
                .get("pending_approvals")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(Approval::parse).collect())
                .unwrap_or_default(),
            model: s(v, "model"),
            access_tier: v.get("access_tier").and_then(Value::as_i64),
            may_write: b(&perms, "write"),
            may_shell: b(&perms, "shell"),
            workspace: s(v, "workspace"),
            first_seq: i(v, "first_seq"),
            last_seq: i(v, "last_seq"),
        }
    }
}

/// Where a conversation's last turn came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    App,
    Voice,
}

fn origin(v: &Value) -> Origin {
    if s(v, "origin") == "voice" {
        Origin::Voice
    } else {
        Origin::App
    }
}

/// One saved conversation in the list (`sessions`).
#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub turns: i64,
    pub preview: String,
    /// seconds since 1970
    pub modified: i64,
    pub origin: Origin,
    pub current: bool,
}

pub fn parse_sessions(v: &Value) -> Vec<SessionRow> {
    v.get("sessions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|r| SessionRow {
                    id: s(r, "session_id"),
                    turns: i(r, "turns"),
                    preview: s(r, "preview"),
                    modified: i(r, "modified_at"),
                    origin: origin(r),
                    current: b(r, "current"),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One message of a saved conversation (`session`).
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Me(String),
    Sarina(String),
    /// a tool call Sarina made: its id, name and arguments (as sent)
    Call {
        id: String,
        name: String,
        arguments: String,
    },
    /// a tool's output, by the call's id
    Output {
        id: String,
        content: String,
        ok: Option<bool>,
    },
}

/// A saved conversation: its id, where it came from, and its messages.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    pub id: String,
    pub origin: Origin,
    pub messages: Vec<Message>,
}

pub fn parse_transcript(v: &Value) -> Transcript {
    let mut messages = Vec::new();
    for m in v.get("messages").and_then(Value::as_array).into_iter().flatten() {
        let content = s(m, "content");
        match s(m, "role").as_str() {
            // a reminder the core adds to a user turn is not something I said
            "user" if !content.trim_start().starts_with("<system-reminder>") => messages.push(Message::Me(content)),
            "assistant" => {
                if !content.trim().is_empty() {
                    messages.push(Message::Sarina(content));
                }
                for c in m.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    let f = c.get("function").cloned().unwrap_or(Value::Null);
                    messages.push(Message::Call { id: s(c, "id"), name: s(&f, "name"), arguments: s(&f, "arguments") });
                }
            }
            "tool" => {
                let ok = m.get("metadata").and_then(|md| md.get("ok")).and_then(Value::as_bool);
                messages.push(Message::Output { id: s(m, "tool_call_id"), content, ok });
            }
            _ => {}
        }
    }
    Transcript { id: s(v, "session_id"), origin: origin(v), messages }
}

/// One proposal in the memory review queue (`memory`).
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryEntry {
    pub id: String,
    pub scope: String,
    /// add, replace or remove
    pub action: String,
    /// "" when the host sends null (a `remove` has no content)
    pub content: String,
    /// "" when the host sends null (an `add` has no old text)
    pub old_text: String,
    pub rationale: String,
}

/// The review queue, or why it could not be read.
pub fn parse_memory(v: &Value) -> (Vec<MemoryEntry>, Option<String>) {
    let list = v
        .get("pending_review")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|e| MemoryEntry {
                    id: s(e, "entry_id"),
                    scope: s(e, "scope"),
                    action: s(e, "action"),
                    content: s(e, "content"),
                    old_text: s(e, "old_text"),
                    rationale: s(e, "rationale"),
                })
                .collect()
        })
        .unwrap_or_default();
    let err = v.get("pending_review_error").and_then(Value::as_str).map(str::to_owned);
    (list, err)
}

/// One compute tier (`tiers`).
#[derive(Clone, Debug, PartialEq)]
pub struct Tier {
    pub name: String,
    pub kind: String,
    pub model: String,
    pub enabled: bool,
    pub healthy: bool,
    pub current: bool,
    pub why: String,
    /// what data may go to it
    pub allow_data: String,
}

/// The tiers as the host reads them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tiers {
    pub configured: bool,
    pub list: Vec<Tier>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub pressure: Option<String>,
}

pub fn parse_tiers(v: &Value) -> Tiers {
    let strs = |k: &str| -> Vec<String> {
        v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
    };
    Tiers {
        configured: b(v, "configured"),
        list: v
            .get("tiers")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|t| Tier {
                        name: s(t, "name"),
                        kind: s(t, "kind"),
                        model: s(t, "model"),
                        enabled: b(t, "enabled"),
                        healthy: b(t, "healthy"),
                        current: b(t, "current"),
                        why: s(t, "why"),
                        allow_data: s(t, "allow_data"),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        warnings: strs("warnings"),
        error: v.get("error").and_then(Value::as_str).map(str::to_owned),
        pressure: v.get("pressure").and_then(Value::as_str).map(str::to_owned),
    }
}

/// One of Sarina's notes, without its text (`notes`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    /// inside the vault, with `.md`; what `note` is asked with
    pub path: String,
    /// "" at the top
    pub folder: String,
    pub title: String,
    pub tags: Vec<String>,
    /// seconds since 1970
    pub modified: i64,
    /// the paths of the notes it links to, each once
    pub links: Vec<String>,
    /// how many links more it has than are listed
    pub more_links: i64,
}

impl Note {
    fn parse(v: &Value) -> Note {
        Note {
            path: s(v, "path"),
            folder: s(v, "folder"),
            title: s(v, "title"),
            tags: strs(v, "tags"),
            modified: i(v, "modified_at"),
            links: strs(v, "links"),
            more_links: i(v, "more_links"),
        }
    }
}

fn strs(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// A part of the changes in Sarina's notes (`notes`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NotesPart {
    pub index: String,
    /// this part begins anew: what the window has is dropped
    pub reset: bool,
    pub last: u64,
    pub more: bool,
    pub total: i64,
    pub notes: Vec<Note>,
    pub removed: Vec<String>,
}

pub fn parse_notes(v: &Value) -> NotesPart {
    NotesPart {
        index: s(v, "index"),
        reset: b(v, "reset"),
        last: v.get("last").and_then(Value::as_u64).unwrap_or(0),
        more: b(v, "more"),
        total: i(v, "total"),
        notes: v.get("notes").and_then(Value::as_array).map(|a| a.iter().map(Note::parse).collect()).unwrap_or_default(),
        removed: strs(v, "removed"),
    }
}

/// One note with its text (`note`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteText {
    pub note: Note,
    pub text: String,
    /// something secret was taken out of `text`
    pub redacted: bool,
    /// each link as it is written, and the path it means
    pub targets: Vec<(String, String)>,
    pub linked_from: Vec<String>,
    /// one of the notes that Sarina's programs never change
    pub protected: bool,
    /// the host takes a changed text of it
    pub editable: bool,
    /// what tells this content from any other
    pub version: String,
    /// where its file is
    pub file: String,
}

pub fn parse_note(v: &Value) -> NoteText {
    NoteText {
        note: Note::parse(v),
        text: s(v, "text"),
        redacted: b(v, "redacted"),
        targets: v
            .get("targets")
            .and_then(Value::as_object)
            .map(|o| o.iter().filter_map(|(k, x)| Some((k.clone(), x.as_str()?.to_owned()))).collect())
            .unwrap_or_default(),
        linked_from: strs(v, "linked_from"),
        protected: b(v, "protected"),
        editable: b(v, "editable"),
        version: s(v, "version"),
        file: s(v, "file"),
    }
}

/// A run's event.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    RunStart {
        prompt: String,
        session_id: String,
        access_tier: Option<i64>,
    },
    TurnStart,
    TextDelta(String),
    /// `tool_calls` (a count) is not kept: each call comes as its own `tool_call` event
    AssistantMessage {
        content: String,
    },
    ToolCall {
        id: String,
        name: String,
        effect: Effect,
        arguments: Value,
    },
    ToolDelta {
        id: String,
        delta: String,
    },
    ToolResult {
        id: String,
        ok: Option<bool>,
        content: String,
    },
    ApprovalRequest(Box<Approval>),
    ApprovalResolved {
        id: String,
        decision: String,
        answered: bool,
    },
    /// the answer streamed so far is replaced by this one (`answer_replaced`, `nudge_withdrawn`)
    AnswerReplaced {
        answer: String,
        withdrawn: bool,
    },
    ClaimCheck,
    SecretHidden,
    ExfilRemoved {
        blocks: i64,
    },
    SecurityCaution {
        what: String,
    },
    /// a tier event (`tier_escalation`, `tier_refused`, ...) or a notice: a line to show
    Note(String),
    Error(String),
    Done {
        session_id: String,
        ok: bool,
        cancelled: bool,
    },
    /// a saved conversation changed (by a run, or by the voice path; its `run_id` is ""): the list is read again
    SessionsChanged,
    /// Sarina's notes changed: there is more to ask for
    NotesChanged,
    /// events were missed (the host's ring moved on): what is shown must be read again
    Resync,
    /// an event this app shows nothing for (`usage`, `info`, one it does not know)
    Quiet,
}

impl Event {
    fn parse(name: &str, v: &Value) -> Event {
        match name {
            "run_start" => Event::RunStart {
                prompt: s(v, "prompt"),
                session_id: s(v, "session_id"),
                access_tier: v.get("access_tier").and_then(Value::as_i64),
            },
            "turn_start" => Event::TurnStart,
            "text_delta" => Event::TextDelta(s(v, "delta")),
            "assistant_message" => Event::AssistantMessage { content: s(v, "content") },
            "tool_call" => Event::ToolCall {
                id: s(v, "tool_call_id"),
                name: s(v, "name"),
                effect: Effect::parse(&s(v, "effect")),
                arguments: v.get("arguments").cloned().unwrap_or(Value::Null),
            },
            "tool_delta" => Event::ToolDelta { id: s(v, "tool_call_id"), delta: s(v, "delta") },
            "tool_result" => {
                Event::ToolResult { id: s(v, "tool_call_id"), ok: v.get("ok").and_then(Value::as_bool), content: s(v, "content") }
            }
            "approval_request" => Event::ApprovalRequest(Box::new(Approval::parse(v.get("approval").unwrap_or(&Value::Null)))),
            "approval_resolved" => {
                Event::ApprovalResolved { id: s(v, "approval_id"), decision: s(v, "decision"), answered: b(v, "answered") }
            }
            "answer_replaced" => Event::AnswerReplaced { answer: s(v, "answer"), withdrawn: false },
            "nudge_withdrawn" => Event::AnswerReplaced { answer: s(v, "answer"), withdrawn: true },
            "claim_check" => Event::ClaimCheck,
            "secret_hidden" => Event::SecretHidden,
            "exfil_removed" => Event::ExfilRemoved { blocks: i(v, "blocks") },
            "security_caution" => Event::SecurityCaution { what: s(v, "what") },
            "notice" => Event::Note(s(v, "text")),
            n if n.starts_with("tier_") => Event::Note(s(v, "text")),
            "error" => Event::Error(s(v, "error")),
            "done" => Event::Done { session_id: s(v, "session_id"), ok: b(v, "ok"), cancelled: b(v, "cancelled") },
            "sessions_changed" => Event::SessionsChanged,
            "notes_changed" => Event::NotesChanged,
            "resync" => Event::Resync,
            _ => Event::Quiet,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_one_line_each_with_their_fields() {
        let is = |line: String, want: &str| {
            assert!(!line.contains('\n'), "{line}");
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), serde_json::from_str::<Value>(want).unwrap(), "{line}");
        };
        is(Req::State.line(1), r#"{"id":1,"op":"state"}"#);
        is(Req::Events { after: Some(41) }.line(2), r#"{"id":2,"op":"events","after":41}"#);
        is(Req::Events { after: None }.line(3), r#"{"id":3,"op":"events"}"#);
        is(
            Req::Start { prompt: "a\nb".into(), session: Some("s1".into()) }.line(4),
            r#"{"id":4,"op":"start","prompt":"a\nb","session_id":"s1"}"#,
        );
        is(
            Req::MemoryReview { entry: "m1".into(), keep: false }.line(5),
            r#"{"id":5,"op":"memory_review","entry_id":"m1","decision":"reject"}"#,
        );
        is(Req::Sessions { query: "  ".into() }.line(6), r#"{"id":6,"op":"sessions"}"#);
        is(
            Req::Approve { approval: "a1".into(), decision: "deny".into(), reason: String::new() }.line(7),
            r#"{"id":7,"op":"approve","approval_id":"a1","decision":"deny"}"#,
        );
    }

    #[test]
    fn lines_are_read() {
        assert_eq!(
            parse_line(r#"{"hello":"sarina","protocol":"1.0","first_seq":3,"last_seq":9}"#),
            Incoming::Hello { name: "sarina".into(), protocol: "1.0".into(), first_seq: 3, last_seq: 9, ops: vec![] }
        );
        assert_eq!(parse_line(r#"{"closing":"no hello line in time"}"#), Incoming::Closing("no hello line in time".into()));
        assert_eq!(
            parse_line(r#"{"id":7,"ok":false,"error":{"code":"busy","message":"a run"}}"#),
            Incoming::Answer { id: Some(7), result: Err(WireError { code: "busy".into(), message: "a run".into() }) }
        );
        assert!(matches!(
            parse_line(r#"{"seq":5,"event":"text_delta","run_id":"r1","delta":"hi"}"#),
            Incoming::Event { seq: Some(5), event: Event::TextDelta(ref t), .. } if t == "hi"
        ));
        assert!(matches!(
            parse_line(r#"{"seq":9,"event":"done","run_id":"r1","ok":true,"cancelled":false,"session_id":"s"}"#),
            Incoming::Event { event: Event::Done { ok: true, .. }, .. }
        ));
        assert_eq!(parse_line("not json"), Incoming::Other);
        assert_eq!(parse_line("[1]"), Incoming::Other);
        assert!(speaks("1.7") && !speaks("2.0") && !speaks(""));
        assert!(matches!(
            parse_line(r#"{"hello":"sarina","protocol":"1.0","ops":["state","tiers",3]}"#),
            Incoming::Hello { ref ops, .. } if ops == &["state", "tiers"]
        ));
        assert_eq!(Req::DeleteSession { id: "s-1".into() }.line(6), r#"{"id":6,"op":"session_delete","session_id":"s-1"}"#);
        assert!(matches!(
            parse_line(r#"{"id":4,"ok":false,"error":{"code":"too_large","message":"the answer is larger than a line may be"}}"#),
            Incoming::Answer { id: Some(4), result: Err(ref e) } if e.too_large()
        ));
        assert!(matches!(
            parse_line(r#"{"seq":3,"event":"sessions_changed","run_id":"","at":"2026-12-10T10:00:00Z"}"#),
            Incoming::Event { seq: Some(3), ref run_id, event: Event::SessionsChanged } if run_id.is_empty()
        ));
        assert!(matches!(
            parse_line(r#"{"seq":4,"event":"assistant_message","run_id":"r","turn":0,"content":"hi","tool_calls":2}"#),
            Incoming::Event { event: Event::AssistantMessage { ref content }, .. } if content == "hi"
        ));
    }

    /// The contract's nulls in a memory proposal: no old text for an `add`, no content for a `remove`.
    #[test]
    fn memory_nulls_read_as_empty() {
        let v = json!({"pending_review": [
            {"entry_id": "m1", "scope": "user", "action": "add", "old_text": null, "content": "likes tea", "rationale": "said so"},
            {"entry_id": "m2", "scope": "user", "action": "remove", "old_text": "likes coffee", "content": null, "rationale": "changed"}
        ]});
        let (list, err) = parse_memory(&v);
        assert!(err.is_none());
        assert_eq!((list[0].old_text.as_str(), list[0].content.as_str()), ("", "likes tea"));
        assert_eq!((list[1].old_text.as_str(), list[1].content.as_str()), ("likes coffee", ""));
    }

    /// (a): the socket comes only from XDG_RUNTIME_DIR, and is refused when that is unset, empty, relative, missing or not
    /// this account's.
    #[test]
    fn the_socket_comes_only_from_this_accounts_runtime_folder() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("ygg-sarina-rt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let me = std::fs::metadata(&dir).unwrap().uid();
        assert_eq!(socket_from(Some(dir.clone().into()), me), Ok(dir.join("labyrinth-sarina/app.sock")));
        assert!(socket_from(None, me).unwrap_err().contains("isn't set"));
        assert!(socket_from(Some("".into()), me).unwrap_err().contains("isn't set"));
        assert!(socket_from(Some("run/user/1000".into()), me).unwrap_err().contains("absolute"));
        assert!(socket_from(Some(dir.clone().into()), me + 1).unwrap_err().contains("doesn't belong"));
        assert!(socket_from(Some(dir.join("gone").into()), me).unwrap_err().contains("doesn't exist"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
