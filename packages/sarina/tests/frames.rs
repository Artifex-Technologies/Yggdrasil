//! Real lines from Sarina's own app host, replayed into the app's state: every line the host sent in two recorded
//! sessions (tests/fixtures/app-host-1.0-*.txt, recorded from `sarina app-host` at Sarina main commit df8fb77; the files say
//! how) is read as the contract says, and the app's requests are answered with the host's own answers and events, in
//! the order the host sent them. Where the app's request ids differ from the recording's, the recorded answer is given
//! the app's id; nothing else in a line is changed.

use std::collections::VecDeque;

use serde_json::Value;
use yggdrasil_sarina::client::Inbound;
use yggdrasil_sarina::model::{Item, Link, Model, NoteKind};
use yggdrasil_sarina::proto::{self, Event, Incoming, Origin};

const REQUESTS: &str = include_str!("fixtures/app-host-1.0-requests.txt");
const RUNS: &str = include_str!("fixtures/app-host-1.0-runs.txt");

/// The host's lines of a recording (`<< `), up to `== stop` when given.
fn host_lines<'a>(rec: &'a str, stop: Option<&str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    for l in rec.lines() {
        if stop.is_some_and(|s| l.starts_with(s)) {
            break;
        }
        if let Some(x) = l.strip_prefix("<< ") {
            out.push(x);
        }
    }
    out
}

/// The recorded answer to request `id` on the first connection.
fn answer(rec: &str, id: u64) -> Value {
    host_lines(rec, Some("== another"))
        .into_iter()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|v| v.get("ok").is_some() && v.get("event").is_none() && v["id"].as_u64() == Some(id))
        .unwrap_or_else(|| panic!("no answer {id} in the recording"))
}

/// The recorded events `from..=to`, each the first time it was sent.
fn events(rec: &str, from: i64, to: i64) -> Vec<&str> {
    let mut seen = std::collections::HashSet::new();
    host_lines(rec, Some("== another"))
        .into_iter()
        .filter(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            let seq = v["seq"].as_i64().unwrap_or(0);
            v.get("event").is_some() && (from..=to).contains(&seq) && seen.insert(seq)
        })
        .collect()
}

/// The app's state, with the host's side played from a recording.
struct Replay {
    model: Model,
    /// the app's requests not answered yet
    sent: VecDeque<Value>,
}

impl Replay {
    /// The app up on the host's recorded hello.
    fn new(hello: &str) -> Replay {
        let Incoming::Hello { name, protocol, first_seq, last_seq, ops } = proto::parse_line(hello) else { panic!("{hello}") };
        assert_eq!(name, proto::HOST_NAME);
        let mut model = Model::new();
        model.on_inbound(Inbound::Up { protocol, first_seq, last_seq, ops });
        Replay { model, sent: VecDeque::new() }
    }

    fn feed(&mut self, line: &str) {
        self.model.on_inbound(Inbound::Line(proto::parse_line(line)));
    }

    fn take(&mut self) {
        for l in self.model.take_outbox() {
            self.sent.push_back(serde_json::from_str(&l).unwrap());
        }
    }

    /// Whether the app has asked `op` and not had its answer.
    fn asked(&mut self, op: &str) -> bool {
        self.take();
        self.sent.iter().any(|r| r["op"] == op)
    }

    /// The app's oldest unanswered `op` request answered with `recorded` (its id made the request's); the request.
    fn reply(&mut self, op: &str, mut recorded: Value) -> Value {
        self.take();
        let at = self.sent.iter().position(|r| r["op"] == op).unwrap_or_else(|| panic!("the app did not ask {op}: {:?}", self.sent));
        let req = self.sent.remove(at).unwrap();
        recorded["id"] = req["id"].clone();
        self.feed(&recorded.to_string());
        req
    }

    fn play(&mut self, lines: Vec<&str>) {
        assert!(!lines.is_empty());
        for l in lines {
            self.feed(l);
        }
    }

    fn texts(&self) -> Vec<String> {
        self.model
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Sarina { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn idle(&self) -> bool {
        self.model.run.is_none() && !self.model.starting
    }
}

/// Every line the host sent is one the app reads: the hellos, the closings, every answer (with its id, or `null` for a line
/// the host could not use), every event; the error codes are the contract's.
#[test]
fn every_line_of_the_real_host_is_read() {
    let mut events_seen = std::collections::BTreeSet::new();
    let mut codes = std::collections::BTreeSet::new();
    for rec in [REQUESTS, RUNS] {
        for l in host_lines(rec, None) {
            let v: Value = serde_json::from_str(l).unwrap();
            match proto::parse_line(l) {
                Incoming::Hello { name, protocol, ops, .. } => {
                    assert_eq!((name.as_str(), proto::speaks(&protocol)), ("sarina", true));
                    // the recordings are older than deleting a conversation
                    let then: Vec<&str> = proto::HOST_OPS.into_iter().filter(|o| *o != proto::OP_SESSION_DELETE).collect();
                    assert_eq!(ops, then, "{l}");
                }
                Incoming::Closing(why) => assert!(!why.is_empty()),
                Incoming::Answer { id, result } => {
                    assert_eq!(id, v["id"].as_u64(), "{l}");
                    if let Err(e) = result {
                        codes.insert(e.code);
                    }
                }
                Incoming::Event { seq, run_id, event } => {
                    assert_eq!(seq, v["seq"].as_i64());
                    assert_eq!(run_id, v["run_id"].as_str().unwrap_or(""));
                    let name = v["event"].as_str().unwrap();
                    // only the usage line has nothing to show
                    assert_eq!(event == Event::Quiet, name == "usage", "{l}");
                    events_seen.insert(name.to_owned());
                }
                Incoming::Other => panic!("not read: {l}"),
            }
        }
    }
    let want = [
        "approval_request",
        "approval_resolved",
        "assistant_message",
        "claim_check",
        "done",
        "run_start",
        "sessions_changed",
        "text_delta",
        "tool_call",
        "tool_delta",
        "tool_result",
        "turn_start",
        "usage",
    ];
    assert_eq!(events_seen.into_iter().collect::<Vec<_>>(), want);
    let contract = ["bad_request", "busy", "conflict", "failed", "not_found", "too_large", "unknown_op"];
    assert!(codes.iter().all(|c| contract.contains(&c.as_str())), "{codes:?}");
    assert!(codes.contains("unknown_op") && codes.contains("busy") && codes.contains("not_found"), "{codes:?}");
    // the ops the contract leaves out are answered as made-up ones
    for id in [15, 16] {
        assert_eq!(answer(REQUESTS, id)["error"]["code"], "unknown_op");
    }
    // the refusals of a hello, and of a line too long
    let closings: Vec<String> = host_lines(REQUESTS, None)
        .into_iter()
        .filter_map(|l| match proto::parse_line(l) {
            Incoming::Closing(w) => Some(w),
            _ => None,
        })
        .collect();
    assert_eq!(closings.len(), 3, "{closings:?}");
    assert!(closings[0].contains("not spoken here"), "{closings:?}");
    // a client line past 1 MiB: the connection is closed, and the line gets no answer
    assert!(closings[2].contains("longer than"), "{closings:?}");
    assert!(!host_lines(REQUESTS, None).iter().any(|l| l.starts_with(r#"{"id":51"#)));
}

/// A host that just started has no conversation open: the app shows the newest saved one (spoken, with a core reminder
/// that is not shown, a tool call and its output), reads memory and tiers, and a `/help` run the host answers itself
/// streams in and ends.
#[test]
fn a_real_host_with_a_saved_conversation_and_a_help_run() {
    let lines = host_lines(REQUESTS, None);
    let mut r = Replay::new(lines[0]);
    r.reply("state", answer(REQUESTS, 1));
    r.reply("sessions", answer(REQUESTS, 2));
    r.reply("memory", answer(REQUESTS, 12));
    r.reply("tiers", answer(REQUESTS, 30));
    let ev = r.reply("events", answer(REQUESTS, 6));
    assert_eq!(ev["after"], 0, "{ev}");
    let asked = r.reply("session", answer(REQUESTS, 4));
    assert_eq!(asked["session_id"], "s-voice", "the newest saved conversation is shown");
    let m = &r.model;
    assert_eq!((m.session_id.as_str(), m.origin), ("s-voice", Origin::Voice));
    assert_eq!(m.items[0], Item::Me("what is in the notes folder?".into()), "the core's reminder is not shown: {:#?}", m.items);
    assert!(
        matches!(&m.items[1], Item::Tool { name, what, ok: Some(true), output, .. } if name == "list_dir" && what == "notes" && output.contains("a.md"))
    );
    assert_eq!(m.items[2], Item::Sarina { text: "One file, a.md.".into(), draft: false, replaced: false });
    assert_eq!(m.items.len(), 3);
    assert_eq!((m.access_tier, m.may_write, m.may_shell), (Some(0), false, false));
    assert!(m.memory.is_empty() && m.memory_error.is_none());
    let tiers = m.tiers.as_ref().unwrap();
    assert!(!tiers.configured && tiers.warnings.is_empty());
    assert_eq!((tiers.list[0].name.as_str(), tiers.list[0].current, tiers.list[0].healthy), ("local", true, false));
    let row = &m.sessions[0];
    assert_eq!((row.id.as_str(), row.turns, row.origin, row.current), ("s-voice", 1, Origin::Voice, false));

    assert!(r.model.send("/help"));
    r.take();
    let start = r.sent.iter().find(|q| q["op"] == "start").cloned().unwrap();
    assert!(start.get("session_id").is_none(), "the host's own choice, the newest: {start}");
    // the run's events came before the answer to `start`
    r.play(events(REQUESTS, 1, 3));
    r.reply("start", answer(REQUESTS, 7));
    assert!(r.idle());
    assert!(r.texts().last().unwrap().starts_with("# Slash Commands"), "{:?}", r.texts());
    assert!(r.asked("sessions"), "the list is read again after a run");
    // after `/help` the host's state names the conversation its run_start named
    let after_help = proto::State::parse(&answer(REQUESTS, 19)["result"]);
    assert_eq!((after_help.session_id.as_str(), after_help.run.is_none()), ("s-voice", true));
}

/// The host's runs, replayed: the window opens while a run waits on a card (the ring replayed from its start), a write
/// inside the workspace allowed for the task, a command denied, a plan rejected, a streamed answer, and a run stopped
/// while its card waits.
#[test]
fn real_runs_replayed() {
    let lines = host_lines(RUNS, None);
    let mut r = Replay::new(lines[0]);
    // the window opens here: a run waits on its card
    r.reply("state", answer(RUNS, 3));
    r.reply("sessions", answer(RUNS, 16));
    r.reply("memory", answer(REQUESTS, 12));
    r.reply("tiers", answer(REQUESTS, 30));
    let ev = r.reply("events", answer(RUNS, 1));
    assert_eq!(ev["after"], 0, "the run in progress is replayed from the ring's start: {ev}");
    r.play(events(RUNS, 1, 5));
    let m = &r.model;
    assert_eq!(m.run.as_deref(), Some("098a9829f4d8"));
    assert!(!m.can_send());
    assert_eq!((m.access_tier, m.may_write, m.may_shell), (Some(3), true, true));
    let card = &m.cards["a1-1dcfc8d1"];
    assert_eq!(card.offers(), ["allow_once", "allow_task", "deny"]);
    assert_eq!(card.approval.tool, "write_file");
    assert_eq!(card.approval.risk, "medium: changes files or saved state");
    assert!(card.approval.text().contains("\"path\": \"a.txt\""), "{}", card.approval.text());
    assert_eq!(card.approval.timeout_seconds, 300);
    let at = |want: &Item| m.items.iter().position(|i| i == want);
    let call = m.items.iter().position(|i| matches!(i, Item::Tool { name, running: true, .. } if name == "write_file")).unwrap();
    assert!(call < at(&Item::Card("a1-1dcfc8d1".into())).unwrap(), "{:#?}", m.items);
    assert_eq!(m.items.iter().filter(|i| **i == Item::Card("a1-1dcfc8d1".into())).count(), 1, "state and the event: one card");

    // allowed for the rest of the task: the second write is not asked about
    assert!(r.model.answer("a1-1dcfc8d1", "allow_task", ""));
    let sent = r.reply("approve", answer(RUNS, 4));
    assert_eq!((sent["decision"].as_str(), sent.get("reason")), (Some("allow_task"), None));
    r.play(events(RUNS, 6, 23));
    assert!(r.idle());
    assert_eq!(r.model.cards["a1-1dcfc8d1"].resolved, Some(("allow_task".into(), true)));
    let writes: Vec<_> = r
        .model
        .items
        .iter()
        .filter(|i| matches!(i, Item::Tool { name, ok: Some(true), running: false, .. } if name == "write_file"))
        .collect();
    assert_eq!(writes.len(), 2, "{:#?}", r.model.items);
    assert_eq!(r.texts().last().map(String::as_str), Some("Done."));
    assert!(!r.model.items.iter().any(|i| matches!(i, Item::Sarina { draft: true, .. })));
    assert!(r.model.items.contains(&Item::Note(NoteKind::Check, "A claim in this answer was checked.".into())));
    assert_eq!(r.model.session_id, "d3e472d9a2bd4be48c697959f3528a47", "the new conversation's id comes with `done`");
    assert!(r.asked("sessions"));

    // a command: asked every time, never for the task; denied
    assert!(r.model.send("SCRIPT-SHELL"));
    r.reply("start", answer(RUNS, 6));
    r.play(events(RUNS, 24, 28));
    let card = &r.model.cards["a2-e0b71881"];
    assert_eq!(card.offers(), ["allow_once", "deny"]);
    assert_eq!(card.approval.text(), "echo hi");
    assert!(!r.model.answer("a2-e0b71881", "allow_task", ""), "not offered, not sent");
    assert!(r.model.answer("a2-e0b71881", "deny", ""));
    r.reply("approve", answer(RUNS, 8));
    r.play(events(RUNS, 29, 41));
    assert!(r.idle());
    let bash = r.model.items.iter().rev().find(|i| matches!(i, Item::Tool { name, .. } if name == "bash")).unwrap();
    assert!(matches!(bash, Item::Tool { ok: Some(false), output, .. } if output == "denied by the operator: not now"), "{bash:?}");

    // a plan: approve, send back (only with a reason) or reject
    assert!(r.model.send("SCRIPT-PLAN"));
    r.reply("start", answer(RUNS, 9));
    r.play(events(RUNS, 42, 52));
    let card = &r.model.cards["a3-ccb1e22c"];
    assert_eq!(card.offers(), ["approve", "revise", "reject"]);
    assert_eq!(card.approval.text(), "1. Read the notes. 2. Write the summary.");
    assert!(!r.model.answer("a3-ccb1e22c", "revise", " "), "a plan is sent back only with a reason");
    assert!(r.model.answer("a3-ccb1e22c", "reject", ""));
    r.reply("approve", answer(RUNS, 11));
    r.play(events(RUNS, 53, 60));
    assert!(r.idle());
    assert_eq!(r.model.cards["a3-ccb1e22c"].resolved, Some(("reject".into(), true)));

    // a streamed answer: one answer on screen, the whole one
    let before = r.texts().len();
    assert!(r.model.send("SCRIPT-STREAM"));
    r.reply("start", answer(RUNS, 12));
    r.play(events(RUNS, 61, 65));
    assert_eq!(r.model.items.last(), Some(&Item::Sarina { text: "Hello, world.".into(), draft: true, replaced: false }));
    r.play(events(RUNS, 66, 69));
    assert_eq!(r.texts().len(), before + 1);
    assert_eq!(r.model.items.last(), Some(&Item::Sarina { text: "Hello, world.".into(), draft: false, replaced: false }));

    // stopped while a card waits: the card is a deny no one gave, and the run ends
    assert!(r.model.send("SCRIPT-HOLD"));
    r.reply("start", answer(RUNS, 13));
    r.play(events(RUNS, 70, 74));
    r.model.stop();
    r.reply("cancel", answer(RUNS, 15));
    r.play(events(RUNS, 75, 80));
    assert!(r.idle());
    assert_eq!(r.model.cards["a4-4ef22948"].resolved, Some(("deny".into(), false)));
    assert!(r.model.items.contains(&Item::Note(NoteKind::Info, "Stopped.".into())));
    assert_eq!(r.model.link, Link::Up);
    assert!(r.model.notice.is_none(), "{:?}", r.model.notice);
}

/// The host's error answers, as the app takes them: `busy` for a second run, `conflict` for a card already answered (the
/// second of two answers, even before the run took the first), `bad_request` for an answer the card does not offer,
/// `too_large` with the request's id, and `"id": null` only for a line the host could not use.
#[test]
fn real_error_answers() {
    let busy = proto::parse_line(&answer(RUNS, 14).to_string());
    assert!(matches!(busy, Incoming::Answer { result: Err(ref e), .. } if e.busy()));
    let gone = proto::parse_line(&answer(RUNS, 5).to_string());
    assert!(matches!(gone, Incoming::Answer { result: Err(ref e), .. } if e.code == "conflict" && e.not_found()));
    // an answer too large for a line keeps its request's id (recorded on a connection of its own)
    let too_large = host_lines(REQUESTS, None).into_iter().find(|l| l.contains("too_large")).unwrap();
    assert!(matches!(proto::parse_line(too_large), Incoming::Answer { id: Some(41), result: Err(ref e) } if e.too_large()));
    // only the two lines the host could not use are answered `"id": null`
    let nulls = host_lines(REQUESTS, None).into_iter().filter(|l| l.starts_with(r#"{"id":null"#)).count();
    assert_eq!(nulls, 2);
    let not_offered = proto::parse_line(&answer(RUNS, 7).to_string());
    assert!(matches!(not_offered, Incoming::Answer { result: Err(ref e), .. } if e.code == "bad_request"));

    // a card answered twice: the second answer is `conflict`; the card shows it answered until the host's own record
    let lines = host_lines(RUNS, None);
    let mut r = Replay::new(lines[0]);
    r.reply("state", answer(RUNS, 3));
    r.reply("events", answer(RUNS, 1));
    r.play(events(RUNS, 1, 5));
    assert!(r.model.answer("a1-1dcfc8d1", "deny", ""));
    r.reply("approve", answer(RUNS, 5));
    assert_eq!(r.model.cards["a1-1dcfc8d1"].resolved, Some(("answered".into(), false)));
    assert!(r.model.notice.is_none());
    r.play(events(RUNS, 6, 6));
    assert_eq!(r.model.cards["a1-1dcfc8d1"].resolved, Some(("allow_task".into(), true)), "the host's own record wins");

    // `"id": null` (a line the host could not use; this app sends none) takes no request's place: its reason is shown,
    // and every request still gets its own answer
    let null = host_lines(REQUESTS, None).into_iter().find(|l| l.starts_with(r#"{"id":null"#)).unwrap();
    let mut r = Replay::new(host_lines(REQUESTS, None)[0]);
    r.feed(null);
    assert_eq!(r.model.notice.as_deref(), Some("a request is one JSON object"));
    r.reply("state", answer(REQUESTS, 1));
    assert!(r.asked("events"), "the state's own answer was taken");
    r.reply("sessions", answer(REQUESTS, 2));
    assert_eq!(r.model.sessions.len(), 1);
}
