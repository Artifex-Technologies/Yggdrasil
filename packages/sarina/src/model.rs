//! What the window shows, and the requests that keep it current: built from the link's lines (client.rs) and the window's
//! clicks, with no drawing in it, so the tests drive it against the stand-in host over a real socket.
//!
//! The app is one ongoing conversation: at the first connection it reads the conversation Sarina has open (`state`, then
//! `session`; when the host has none open yet, the newest saved one, which is the one its next run continues) and follows
//! its events; a conversation picked from the list is continued in place of it. After a reconnection it follows the
//! events after the last sequence number it saw, so nothing is shown twice and nothing is missed while the host's ring
//! still holds it; when the ring has moved on (`missed`, `resync`) the state and the conversation are read again.
//!
//! A line longer than `proto::MAX_LINE` (client.rs `Down::Overlong`) can only be an event (the host bounds its answers
//! to the same 16 MiB), and events come in `seq` order, so it is the event right after the last one seen. After the
//! link is made again the window asks `events` with `after` = that seq + 1, so the host starts past it and it is not
//! fetched again; skipping it counts as a missed event, so the state and the open conversation are read again once
//! (the skipped text, a long answer or a tool's output, is in the saved conversation), and a calm notice says so.

use std::collections::HashMap;

use crate::client::{Down, Inbound};
use crate::proto::{self, Approval, Effect, Event, Incoming, MemoryEntry, Message, Origin, Req, SessionRow, Tiers, WireError};
use crate::vault::Vault;

/// The link as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Connecting,
    Up,
    Down(Down),
}

/// A small note in the conversation: a check, a caution, a line from the core, an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Check,
    Caution,
    Info,
    Error,
}

/// One thing in the conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Me(String),
    Sarina {
        text: String,
        /// still streaming
        draft: bool,
        /// the streamed draft was replaced by the core (an answer corrected, a nudge taken back)
        replaced: bool,
    },
    Tool {
        id: String,
        name: String,
        effect: Option<Effect>,
        /// what it was asked (a command, a path, the arguments)
        what: String,
        output: String,
        ok: Option<bool>,
        running: bool,
    },
    Note(NoteKind, String),
    /// an approval card, by id (`Model::cards`)
    Card(String),
}

/// An approval card and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub approval: Approval,
    /// the answer given (by this window, another, or the timeout), and whether a person gave it
    pub resolved: Option<(String, bool)>,
    /// sent, not yet confirmed
    pub sending: bool,
}

impl Card {
    /// The answers this window offers: the host's own, and never more. "For the rest of this task" only for a file
    /// write (the host offers it only inside the workspace); nothing is offered that the host did not list.
    pub fn offers(&self) -> Vec<&str> {
        let known: &[&str] = if self.approval.plan {
            &[proto::PLAN_APPROVE, proto::PLAN_REVISE, proto::PLAN_REJECT]
        } else {
            &[proto::ALLOW_ONCE, proto::ALLOW_TASK, proto::DENY]
        };
        known
            .iter()
            .copied()
            .filter(|c| self.approval.choices.iter().any(|h| h == c))
            .filter(|c| *c != proto::ALLOW_TASK || self.approval.effect == Effect::Write)
            .collect()
    }
}

/// What a sent request was for.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    State {
        first: bool,
        /// asked after a message was sent and before its run's start came, so the host had the message first
        starting: bool,
    },
    Sessions,
    Session,
    Start,
    Cancel,
    Approve(String),
    Events,
    Memory,
    MemoryReview(String),
    Tiers,
    Delete(String),
    Notes,
    Note(String),
    NoteSave(String),
}

#[derive(Debug)]
pub struct Model {
    pub link: Link,
    /// the ops the host answers, from its hello: a view or control that needs another is not shown
    pub ops: Vec<String>,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    /// the lines to send (the window hands them to the link)
    outbox: Vec<String>,
    /// the newest event seen; after a reconnection events are followed from it
    pub last_seq: Option<i64>,
    /// while the first connection replays the run in progress: its id, and the last event of the replay
    replay: Option<(String, i64)>,
    /// the host has no conversation open yet: the newest saved one is shown once the list comes
    open_newest: bool,
    /// the conversation shown was deleted and the host has another one open: that one is shown once the state comes
    reopen: bool,
    /// a resync is being handled (the host's `missed` answer and its `resync` line are one gap); cleared by the next event
    resyncing: bool,
    /// the link dropped on a line past the cap: the next connection follows from past it
    skip_overlong: bool,
    /// the conversation is read again when the run in progress ends (events of it were missed)
    reread_after_run: bool,
    /// the note that events were missed goes after the conversation once it is read again
    missed_note: bool,
    /// the conversation shown
    pub items: Vec<Item>,
    pub cards: HashMap<String, Card>,
    /// the conversation shown and where it came from ("" a new one)
    pub session_id: String,
    pub origin: Origin,
    /// a conversation picked from the list: the next message continues it
    pub chosen: Option<String>,
    /// the run in progress, if any
    pub run: Option<String>,
    /// a message sent and not yet started
    pub starting: bool,
    pub model_name: String,
    pub access_tier: Option<i64>,
    pub may_write: bool,
    pub may_shell: bool,
    /// the folder Sarina works in ("" not known yet)
    pub workspace: String,
    pub sessions: Vec<SessionRow>,
    pub query: String,
    pub memory: Vec<MemoryEntry>,
    pub memory_error: Option<String>,
    pub tiers: Option<Tiers>,
    /// Sarina's notes, once a page asked for them
    pub vault: Vault,
    /// the notes Sarina found, read or wrote in the last run, as its tools named them, each once
    pub used: Vec<String>,
    /// a short line about the last thing that did not work (shown under the message field)
    pub notice: Option<String>,
}

impl Default for Model {
    fn default() -> Self {
        Model::new()
    }
}

impl Model {
    pub fn new() -> Model {
        Model {
            link: Link::Connecting,
            ops: Vec::new(),
            next_id: 1,
            pending: HashMap::new(),
            outbox: Vec::new(),
            last_seq: None,
            replay: None,
            open_newest: false,
            reopen: false,
            resyncing: false,
            skip_overlong: false,
            reread_after_run: false,
            missed_note: false,
            items: Vec::new(),
            cards: HashMap::new(),
            session_id: String::new(),
            origin: Origin::App,
            chosen: None,
            run: None,
            starting: false,
            model_name: String::new(),
            access_tier: None,
            may_write: false,
            may_shell: false,
            workspace: String::new(),
            sessions: Vec::new(),
            query: String::new(),
            memory: Vec::new(),
            memory_error: None,
            tiers: None,
            vault: Vault::default(),
            used: Vec::new(),
            notice: None,
        }
    }

    /// The lines to send now.
    pub fn take_outbox(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outbox)
    }

    /// Queues a request; false when it is not sent (no link, or a line longer than the host takes).
    fn ask(&mut self, req: Req, what: Pending) -> bool {
        if self.link != Link::Up {
            return false;
        }
        let id = self.next_id;
        let line = req.line(id);
        if line.len() > proto::MAX_REQUEST {
            self.notice = Some("That is too long to send to Sarina: a message may be at most 1 MiB.".into());
            return false;
        }
        self.next_id += 1;
        self.outbox.push(line);
        self.pending.insert(id, what);
        true
    }

    /// Whether the host answers `op` (its hello lists it).
    pub fn offers(&self, op: &str) -> bool {
        self.link == Link::Up && self.ops.iter().any(|o| o == op)
    }

    /// Whether a message can be sent: up, nothing running and nothing starting.
    pub fn can_send(&self) -> bool {
        self.link == Link::Up && self.run.is_none() && !self.starting
    }

    /// Cards waiting for an answer.
    pub fn waiting_cards(&self) -> usize {
        self.cards.values().filter(|c| c.resolved.is_none()).count()
    }

    /// The tool calls that wait on an open card: the one the card names, whatever its tool (a helper's card names the `agent`
    /// call that started the helper). An older host's card names none: it belongs to the nearest running call of its tool
    /// before it in the conversation (its `tool_call` event comes right before its `approval_request`). Such a call is not
    /// running yet; it runs once the card is allowed.
    pub fn waiting_tools(&self) -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        for (at, item) in self.items.iter().enumerate() {
            let Item::Card(cid) = item else { continue };
            let Some(c) = self.cards.get(cid).filter(|c| c.resolved.is_none() && !c.approval.plan) else { continue };
            let its = |id: &String, name: &String| match c.approval.call.as_str() {
                "" => *name == c.approval.tool && !out.contains(id),
                call => id == call,
            };
            let call = self.items[..at].iter().rev().find_map(|i| match i {
                Item::Tool { id, name, running: true, .. } if its(id, name) => Some(id.clone()),
                _ => None,
            });
            out.extend(call);
        }
        out
    }

    // ---- the link ---------------------------------------------------------------------------------------------------

    pub fn on_inbound(&mut self, x: Inbound) {
        match x {
            Inbound::Up { last_seq, ops, .. } => {
                self.ops = ops;
                self.connected(last_seq)
            }
            Inbound::Down(why) => {
                // only a link that was up and had followed events has an event to go past
                self.skip_overlong = why == Down::Overlong && self.last_seq.is_some();
                self.link = Link::Down(why);
                self.pending.clear();
                self.outbox.clear();
                self.starting = false;
                self.vault.link_lost();
            }
            Inbound::Line(Incoming::Answer { id: Some(id), result }) => {
                if let Some(what) = self.pending.remove(&id) {
                    self.answered(what, result);
                }
            }
            // `"id": null`: a line the host could not use (not a JSON object, no usable id). This app sends none, so no
            // request is waiting for it; its reason is shown, and every request keeps waiting for its own answer
            Inbound::Line(Incoming::Answer { id: None, result: Err(e) }) => self.notice = Some(e.message),
            Inbound::Line(Incoming::Answer { id: None, result: Ok(_) }) => {}
            Inbound::Line(Incoming::Event { seq, run_id, event }) => self.event(seq, &run_id, event),
            Inbound::Line(_) => {}
        }
    }

    fn connected(&mut self, host_last: i64) {
        self.link = Link::Up;
        self.notice = None;
        match self.last_seq {
            // again after a line past the cap: follow from past it (the event right after the last one seen), and read
            // the state and the conversation again, as after any missed event
            Some(after) if std::mem::take(&mut self.skip_overlong) => {
                let past = after + 1;
                self.last_seq = Some(past);
                self.ask(Req::Events { after: Some(past) }, Pending::Events);
                // one gap: a `missed` answer or `resync` line about it reads nothing a second time
                self.resyncing = true;
                self.ask(Req::State, Pending::State { first: false, starting: false });
                if self.run.is_some() {
                    // the run's saved turns come with its end
                    self.reread_after_run = true;
                } else {
                    self.reread();
                }
                self.notice = Some(OVERLONG.into());
            }
            // again after a drop: what came since, and the state (a card may have been answered elsewhere)
            Some(after) => {
                self.ask(Req::Events { after: Some(after) }, Pending::Events);
                self.ask(Req::State, Pending::State { first: false, starting: false });
            }
            // the first time: the state decides where to follow from
            None => {
                self.last_seq = Some(host_last);
                self.ask(Req::State, Pending::State { first: true, starting: false });
            }
        }
        self.refresh_lists();
    }

    /// The list asked again, and memory and tiers when the host answers them.
    pub fn refresh_lists(&mut self) {
        self.ask_sessions();
        self.ask_memory();
        self.ask_notes();
        if self.offers(proto::OP_TIERS) {
            self.ask(Req::Tiers, Pending::Tiers);
        }
    }

    fn ask_sessions(&mut self) {
        self.ask(Req::Sessions { query: self.query.clone() }, Pending::Sessions);
    }

    fn ask_memory(&mut self) {
        if self.offers(proto::OP_MEMORY) {
            self.ask(Req::Memory, Pending::Memory);
        }
    }

    /// Sarina's notes are wanted from now on: they are read once, and what changes after that comes by itself. Again after an error.
    pub fn want_notes(&mut self) {
        self.vault.wanted = true;
        self.ask_notes();
    }

    fn ask_notes(&mut self) {
        if self.vault.wanted && self.offers(proto::OP_NOTES) {
            if let Some(after) = self.vault.question() {
                self.ask(Req::Notes { after }, Pending::Notes);
            }
        }
    }

    /// Opens a note; its text comes with the answer.
    pub fn open_note(&mut self, path: &str) {
        if self.offers(proto::OP_NOTE) {
            self.vault.opened(path);
            self.ask(Req::Note { path: path.to_owned() }, Pending::Note(path.to_owned()));
        }
    }

    /// Saves the draft of a note over the text it began with; what became of it is in the draft, or in the note that comes back.
    pub fn save_note(&mut self) {
        if !self.offers(proto::OP_NOTE_SAVE) {
            return;
        }
        let Some((path, version, text)) = self.vault.save() else { return };
        if text.len() > proto::MAX_NOTE || !self.ask(Req::NoteSave { path: path.clone(), version, text }, Pending::NoteSave(path.clone())) {
            let message = "it is too long: a note may be at most 512 KiB".into();
            self.vault.saved(&path, Err(WireError { code: "too_large".into(), message }));
        }
    }

    fn answered(&mut self, what: Pending, result: Result<serde_json::Value, WireError>) {
        let v = match result {
            Ok(v) => v,
            Err(e) => return self.refused(what, e),
        };
        match what {
            Pending::State { first, starting } => {
                let st = proto::State::parse(&v);
                self.model_name = st.model.clone();
                self.access_tier = st.access_tier;
                self.may_write = st.may_write;
                self.may_shell = st.may_shell;
                self.workspace = st.workspace.clone();
                for a in &st.pending {
                    self.card(a.clone());
                }
                // nothing else was opened since the shown conversation was deleted: what the host has open, else the newest
                if std::mem::take(&mut self.reopen) && !first && self.session_id.is_empty() && self.chosen.is_none() {
                    if !st.session_id.is_empty() {
                        self.ask(Req::Session { id: st.session_id.clone() }, Pending::Session);
                    } else if st.run.is_none() {
                        self.open_newest = true;
                    }
                }
                if first {
                    if !st.session_id.is_empty() {
                        self.ask(Req::Session { id: st.session_id.clone() }, Pending::Session);
                    } else if st.run.is_none() {
                        // none open yet: the host's next run continues the newest saved one, so that one is shown
                        self.open_newest = true;
                    }
                    // a run in progress is shown from its start: the ring is replayed and only its events are kept
                    let after = match &st.run {
                        Some(run) => {
                            self.replay = Some((run.clone(), st.last_seq));
                            self.run = Some(run.clone());
                            st.first_seq - 1
                        }
                        None => self.last_seq.unwrap_or(st.last_seq).max(st.last_seq),
                    };
                    self.last_seq = Some(after);
                    self.ask(Req::Events { after: Some(after) }, Pending::Events);
                } else if st.run.is_none() && (self.run.is_some() || (starting && self.starting)) {
                    // the run ended while the link was down or behind, and its end left the ring (a message's whole run
                    // can: the host took it before this was asked, so no run now means it is over)
                    self.run_ended();
                }
            }
            Pending::Sessions => {
                self.sessions = proto::parse_sessions(&v);
                if std::mem::take(&mut self.open_newest) && self.session_id.is_empty() && self.run.is_none() && self.chosen.is_none() {
                    if let Some(newest) = self.sessions.first().map(|s| s.id.clone()) {
                        self.ask(Req::Session { id: newest }, Pending::Session);
                    }
                }
            }
            Pending::Session => self.show_transcript(proto::parse_transcript(&v)),
            Pending::Start => {}
            Pending::Cancel => {}
            Pending::Approve(_) => {}
            Pending::Events => {
                // the host sends `resync` before the next event too; both are one gap
                if v.get("missed").and_then(serde_json::Value::as_bool) == Some(true) {
                    self.resync();
                }
            }
            Pending::Memory => {
                let (list, err) = proto::parse_memory(&v);
                self.memory = list;
                self.memory_error = err;
            }
            Pending::MemoryReview(id) => {
                self.memory.retain(|m| m.id != id);
                self.ask_memory();
            }
            Pending::Tiers => self.tiers = Some(proto::parse_tiers(&v)),
            Pending::Notes => {
                if self.vault.take(proto::parse_notes(&v)) {
                    // the open note is another one now
                    if let Some(path) = self.vault.open.as_ref().map(|o| o.path.clone()) {
                        self.ask(Req::Note { path: path.clone() }, Pending::Note(path));
                    }
                }
                self.ask_notes();
            }
            Pending::Note(path) => self.vault.text(&path, Ok(proto::parse_note(&v))),
            Pending::NoteSave(path) => {
                self.vault.saved(&path, Ok(proto::parse_note(&v)));
            }
            Pending::Delete(id) => {
                let was_current = v.get("was_current").and_then(serde_json::Value::as_bool).unwrap_or(false);
                self.deleted(&id, was_current)
            }
        }
    }

    fn refused(&mut self, what: Pending, e: WireError) {
        match what {
            Pending::Start => {
                self.starting = false;
                self.notice = Some(if e.busy() {
                    "Sarina is already working on something. Stop it first, or wait for it to finish.".into()
                } else if e.code == "not_found" {
                    // the conversation picked from the list is no longer saved: the next message goes to the open one
                    self.chosen = None;
                    "That conversation is no longer saved. Send again to continue the open one.".into()
                } else {
                    format!("Sarina did not start: {}", e.message)
                });
            }
            Pending::Approve(id) => {
                if let Some(c) = self.cards.get_mut(&id) {
                    c.sending = false;
                    if e.not_found() {
                        // answered elsewhere, or the timeout came first
                        c.resolved.get_or_insert(("answered".into(), false));
                    }
                }
                if !e.not_found() {
                    self.notice = Some(format!("The answer did not reach Sarina: {}", e.message));
                }
            }
            Pending::Session if e.not_found() => self.notice = Some("That conversation is gone.".into()),
            Pending::Session if e.too_large() => {
                self.notice = Some("That conversation is too long for Sarina to send to this window.".into())
            }
            Pending::MemoryReview(_) => {
                self.notice = Some(format!("Sarina did not take that: {}", e.message));
                self.ask_memory();
            }
            Pending::Delete(_) if e.busy() => {
                // a run whose conversation is not named yet holds every one of them
                self.notice = Some(
                    "Nothing was deleted: Sarina is working and may be using that conversation. Stop the run, or wait for it to finish."
                        .into(),
                )
            }
            Pending::Delete(id) if e.code == "not_found" => {
                self.notice = Some("That conversation was already gone.".into());
                self.deleted(&id, false);
            }
            Pending::Delete(_) => {
                self.notice = Some(format!("The conversation could not be deleted: {}.", e.message.trim_end_matches('.')));
                self.ask_sessions();
            }
            Pending::Notes => self.vault.failed(e.message),
            Pending::Note(path) => self.vault.text(&path, Err(e.message)),
            Pending::NoteSave(path) => {
                if self.vault.saved(&path, Err(e)) {
                    self.ask(Req::Note { path: path.clone() }, Pending::Note(path));
                }
            }
            _ => self.notice = Some(e.message),
        }
    }

    // ---- the window's actions -----------------------------------------------------------------------------------------

    /// Sends a message: it continues the conversation picked from the list, else the one Sarina has open.
    pub fn send(&mut self, prompt: &str) -> bool {
        if prompt.trim().is_empty() || !self.can_send() {
            return false;
        }
        self.notice = None;
        self.starting = self.ask(Req::Start { prompt: prompt.to_owned(), session: self.chosen.clone() }, Pending::Start);
        self.starting
    }

    pub fn stop(&mut self) {
        if self.run.is_some() || self.starting {
            self.ask(Req::Cancel, Pending::Cancel);
        }
    }

    /// Answers a card with one of the answers it offers (anything else is not sent); `reason` for a plan sent back.
    pub fn answer(&mut self, approval: &str, decision: &str, reason: &str) -> bool {
        let Some(card) = self.cards.get(approval) else { return false };
        if card.resolved.is_some() || card.sending || !card.offers().contains(&decision) {
            return false;
        }
        if decision == proto::PLAN_REVISE && reason.trim().is_empty() {
            return false;
        }
        if let Some(c) = self.cards.get_mut(approval) {
            c.sending = true;
        }
        self.ask(
            Req::Approve { approval: approval.to_owned(), decision: decision.to_owned(), reason: reason.trim().to_owned() },
            Pending::Approve(approval.to_owned()),
        );
        true
    }

    /// Shows a saved conversation; the next message continues it.
    pub fn continue_session(&mut self, id: &str) {
        if self.run.is_some() {
            self.notice = Some("Wait for Sarina to finish, or stop the run, before switching conversations.".into());
            return;
        }
        self.chosen = Some(id.to_owned());
        self.ask(Req::Session { id: id.to_owned() }, Pending::Session);
    }

    /// Deletes a saved conversation and its notes, when the host answers that. The host refuses one a run is using.
    pub fn delete_session(&mut self, id: &str) {
        if !self.offers(proto::OP_SESSION_DELETE) {
            return;
        }
        self.notice = None;
        self.ask(Req::DeleteSession { id: id.to_owned() }, Pending::Delete(id.to_owned()));
    }

    pub fn search(&mut self, query: &str) {
        self.query = query.to_owned();
        self.ask(Req::Sessions { query: query.to_owned() }, Pending::Sessions);
    }

    /// Keeps (true) or drops a memory proposal.
    pub fn review_memory(&mut self, id: &str, keep: bool) {
        if !self.offers(proto::OP_MEMORY_REVIEW) {
            return;
        }
        self.notice = None;
        self.ask(Req::MemoryReview { entry: id.to_owned(), keep }, Pending::MemoryReview(id.to_owned()));
    }

    // ---- what is shown ------------------------------------------------------------------------------------------------

    /// A conversation is gone: out of the list, and off the window when it was the one shown. `was_current`: it was the one
    /// the host had open, so the next message begins a new one and the window stays empty. Otherwise the next message
    /// goes to the one the host still has open, so that one is shown.
    fn deleted(&mut self, id: &str, was_current: bool) {
        self.sessions.retain(|s| s.id != id);
        if self.chosen.as_deref() == Some(id) {
            self.chosen = None;
        }
        if self.session_id == id {
            self.items.clear();
            self.cards.retain(|_, c| c.resolved.is_none());
            self.session_id.clear();
            self.origin = Origin::App;
            if !was_current {
                self.reopen = true;
                self.ask(Req::State, Pending::State { first: false, starting: false });
            }
        }
        self.ask_sessions();
    }

    fn show_transcript(&mut self, t: proto::Transcript) {
        // a run of this conversation going on now (replayed) stays below its saved turns
        let live: Vec<Item> = if self.run.is_some() { std::mem::take(&mut self.items) } else { Vec::new() };
        self.items.clear();
        if self.run.is_none() {
            self.cards.retain(|_, c| c.resolved.is_none());
        }
        self.session_id = t.id;
        self.origin = t.origin;
        for m in t.messages {
            match m {
                Message::Me(text) => self.items.push(Item::Me(text)),
                Message::Sarina(text) => self.items.push(Item::Sarina { text, draft: false, replaced: false }),
                Message::Call { id, name, arguments } => {
                    let what = serde_json::from_str::<serde_json::Value>(&arguments).map(|v| what_of(&v)).unwrap_or(arguments);
                    self.items.push(Item::Tool { id, name, effect: None, what, output: String::new(), ok: None, running: false });
                }
                Message::Output { id, content, ok } => {
                    if let Some(Item::Tool { output, ok: o, .. }) = self.tool_mut(&id) {
                        *output = content;
                        *o = ok;
                    }
                }
            }
        }
        self.items.extend(live);
        if std::mem::take(&mut self.missed_note) {
            self.note(NoteKind::Info, MISSED);
        }
        // cards still waiting stay at the end
        let mut waiting: Vec<String> = self.cards.iter().filter(|(_, c)| c.resolved.is_none()).map(|(k, _)| k.clone()).collect();
        waiting.sort();
        for id in waiting {
            if !self.items.contains(&Item::Card(id.clone())) {
                self.items.push(Item::Card(id));
            }
        }
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut Item> {
        self.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { id: t, .. } if t == id))
    }

    fn card(&mut self, a: Approval) {
        let id = a.id.clone();
        if id.is_empty() {
            return;
        }
        if !self.cards.contains_key(&id) {
            self.cards.insert(id.clone(), Card { approval: a, resolved: None, sending: false });
        }
        if !self.items.contains(&Item::Card(id.clone())) {
            self.items.push(Item::Card(id));
        }
    }

    fn note(&mut self, kind: NoteKind, text: impl Into<String>) {
        self.items.push(Item::Note(kind, text.into()));
    }

    fn end_run(&mut self) {
        self.run = None;
        self.starting = false;
        for i in &mut self.items {
            match i {
                Item::Sarina { draft, .. } => *draft = false,
                Item::Tool { running, .. } => *running = false,
                _ => {}
            }
        }
    }

    /// Events were lost (the host's ring moved on): the state is read again, and the conversation now, or when the run
    /// in progress ends (its saved turns come with its end). A message sent whose run's start has not come counts as a run
    /// in progress: its start may be among the lost events.
    fn resync(&mut self) {
        if std::mem::replace(&mut self.resyncing, true) {
            return;
        }
        self.ask(Req::State, Pending::State { first: false, starting: self.starting });
        if self.run.is_some() || self.starting {
            self.reread_after_run = true;
            self.missed_note = true;
        } else if !self.session_id.is_empty() {
            self.missed_note = true;
            self.reread();
        } else {
            self.note(NoteKind::Info, MISSED);
        }
    }

    fn reread(&mut self) {
        if !self.session_id.is_empty() {
            let id = self.session_id.clone();
            self.ask(Req::Session { id }, Pending::Session);
        }
    }

    /// The run is over: nothing streams any more, and a conversation that missed events is read again.
    fn run_ended(&mut self) {
        self.end_run();
        if std::mem::take(&mut self.reread_after_run) {
            self.reread();
        }
    }

    fn event(&mut self, seq: Option<i64>, run_id: &str, ev: Event) {
        if let Some(s) = seq {
            if self.last_seq.is_some_and(|l| s <= l) {
                // already seen (a resubscription that overlaps)
                return;
            }
            self.last_seq = Some(s);
            self.resyncing = false;
            if let Some((run, until)) = &self.replay {
                let keep = run_id == run;
                if s >= *until {
                    self.replay = None;
                }
                if !keep {
                    return;
                }
            }
        }
        match ev {
            Event::RunStart { prompt, session_id, access_tier } => {
                self.starting = false;
                self.used.clear();
                self.run = Some(run_id.to_owned());
                if !session_id.is_empty() && session_id != self.session_id {
                    // a run in another conversation (by voice, or another window): it is shown here from now on
                    if !self.session_id.is_empty() {
                        self.items.clear();
                        self.cards.retain(|_, c| c.resolved.is_none());
                    }
                    self.session_id = session_id;
                }
                if access_tier.is_some() {
                    self.access_tier = access_tier;
                }
                self.items.push(Item::Me(prompt));
            }
            Event::TurnStart => self.settle_draft(),
            Event::TextDelta(d) => match self.items.last_mut() {
                Some(Item::Sarina { text, draft: true, .. }) => text.push_str(&d),
                _ => self.items.push(Item::Sarina { text: d, draft: true, replaced: false }),
            },
            Event::AssistantMessage { content } => {
                // the message as the core keeps it takes the place of what was streamed
                let draft = self.items.iter().rposition(|i| matches!(i, Item::Sarina { draft: true, .. }));
                match (draft, content.trim().is_empty()) {
                    (Some(at), false) => self.items[at] = Item::Sarina { text: content, draft: false, replaced: false },
                    (Some(at), true) => {
                        if matches!(&self.items[at], Item::Sarina { text, .. } if text.trim().is_empty()) {
                            self.items.remove(at);
                        } else {
                            self.settle_draft();
                        }
                    }
                    (None, false) => self.items.push(Item::Sarina { text: content, draft: false, replaced: false }),
                    (None, true) => {}
                }
            }
            Event::ToolCall { id, name, effect, arguments } => {
                self.settle_draft();
                self.items.push(Item::Tool {
                    id,
                    name,
                    effect: Some(effect),
                    what: what_of(&arguments),
                    output: String::new(),
                    ok: None,
                    running: true,
                });
            }
            Event::ToolDelta { id, delta } => {
                if let Some(Item::Tool { output, .. }) = self.tool_mut(&id) {
                    output.push_str(&delta);
                }
            }
            Event::ToolResult { id, ok, content } => {
                if let (Some(Item::Tool { name, .. }), true) = (self.tool_mut(&id), ok != Some(false)) {
                    for path in crate::vault::named(name, &content) {
                        if !self.used.contains(&path) {
                            self.used.push(path);
                        }
                    }
                }
                if let Some(Item::Tool { output, ok: o, running, .. }) = self.tool_mut(&id) {
                    if !content.is_empty() || output.is_empty() {
                        *output = content;
                    }
                    *o = ok;
                    *running = false;
                }
            }
            Event::ApprovalRequest(a) => {
                self.settle_draft();
                // the event puts the card where it came in the run (`state` may have shown it already, at the end)
                let id = Item::Card(a.id.clone());
                self.items.retain(|i| *i != id);
                self.card(*a);
            }
            Event::ApprovalResolved { id, decision, answered } => {
                if let Some(c) = self.cards.get_mut(&id) {
                    c.resolved = Some((decision, answered));
                    c.sending = false;
                }
            }
            Event::AnswerReplaced { answer, withdrawn } => {
                // the answer streamed last is swapped in place: what was on screen is not left standing
                match self.items.iter().rposition(|i| matches!(i, Item::Sarina { .. })) {
                    Some(at) => self.items[at] = Item::Sarina { text: answer, draft: false, replaced: true },
                    None => self.items.push(Item::Sarina { text: answer, draft: false, replaced: true }),
                }
                self.note(
                    NoteKind::Check,
                    if withdrawn {
                        "Sarina took back a nudge and answered again."
                    } else {
                        "Sarina corrected this answer after checking it."
                    },
                );
            }
            Event::ClaimCheck => self.note(NoteKind::Check, "A claim in this answer was checked."),
            Event::SecretHidden => self.note(NoteKind::Caution, "A secret was hidden from this answer."),
            Event::ExfilRemoved { blocks } => self.note(
                NoteKind::Caution,
                if blocks == 1 {
                    "1 part that would have sent data off this computer was removed.".to_owned()
                } else {
                    format!("{blocks} parts that would have sent data off this computer were removed.")
                },
            ),
            Event::SecurityCaution { what } => self.note(NoteKind::Caution, what),
            Event::Note(text) if !text.trim().is_empty() => self.note(NoteKind::Info, text),
            Event::Note(_) => {}
            Event::Error(e) => self.note(NoteKind::Error, e),
            Event::Done { session_id, ok: _, cancelled } => {
                if cancelled {
                    self.note(NoteKind::Info, "Stopped.");
                }
                if !session_id.is_empty() {
                    self.session_id = session_id.clone();
                    if self.chosen.is_some() {
                        self.chosen = Some(session_id);
                    }
                }
                self.run_ended();
                // the list shows this conversation's new turn (a host's `sessions_changed` follows too, when it is saved)
                self.ask_sessions();
                self.ask_memory();
            }
            Event::SessionsChanged => self.ask_sessions(),
            Event::NotesChanged => {
                self.vault.changed();
                self.ask_notes();
            }
            Event::Resync => self.resync(),
            Event::Quiet => {}
        }
    }

    /// The text streamed so far stands as it is (a tool call or a card comes after it).
    fn settle_draft(&mut self) {
        if let Some(Item::Sarina { draft, .. }) = self.items.last_mut() {
            *draft = false;
        }
    }
}

/// The notice after an event too long for the window was skipped.
pub const OVERLONG: &str =
    "Sarina sent something too long for this window (over 16 MiB), so it was skipped and the conversation read again.";

/// The note after a gap in the events.
const MISSED: &str = "Part of the run was missed while the window was away; the conversation was read again.";

/// What a tool call was asked, in a line: the command, the path, or the arguments.
pub fn what_of(args: &serde_json::Value) -> String {
    for k in ["command", "path", "query", "url"] {
        if let Some(s) = args.get(k).and_then(serde_json::Value::as_str) {
            return s.to_owned();
        }
    }
    match args {
        serde_json::Value::Null => String::new(),
        serde_json::Value::Object(o) if o.is_empty() => String::new(),
        a => a.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(choices: &[&str], effect: &str, plan: bool) -> Card {
        let v = json!({"approval_id": "a", "kind": if plan { "plan" } else { "tool" }, "effect": effect, "choices": choices});
        Card { approval: Approval::parse(&v), resolved: None, sending: false }
    }

    /// The app never widens what the host offers: nothing it did not list, and "for the rest of this task" only on a
    /// file write, even if a host offered it for a command.
    #[test]
    fn a_card_offers_only_what_the_host_offers() {
        assert_eq!(card(&["allow_once", "deny"], "shell", false).offers(), ["allow_once", "deny"]);
        assert_eq!(card(&["allow_once", "allow_task", "deny"], "write", false).offers(), ["allow_once", "allow_task", "deny"]);
        assert_eq!(card(&["allow_once", "allow_task", "deny"], "shell", false).offers(), ["allow_once", "deny"]);
        assert_eq!(card(&["allow_always", "deny", "sudo"], "other", false).offers(), ["deny"]);
        assert_eq!(card(&["approve", "revise", "reject"], "read", true).offers(), ["approve", "revise", "reject"]);
        let mut m = Model::new();
        m.link = Link::Up;
        m.cards.insert("a".into(), card(&["allow_once", "deny"], "shell", false));
        assert!(!m.answer("a", "allow_task", ""));
        assert!(!m.answer("a", "allow_always", ""));
        assert!(m.take_outbox().is_empty());
        assert!(m.answer("a", "deny", ""));
        assert!(!m.answer("a", "deny", ""), "one answer per card");
        assert_eq!(m.take_outbox().len(), 1);
    }

    /// A conversation picked from the list that is no longer saved: the host answers `not_found`, and the next message
    /// goes to the open conversation instead.
    #[test]
    fn a_picked_conversation_that_is_gone_is_let_go() {
        let mut m = Model::new();
        m.on_inbound(Inbound::Up { protocol: "1.0".into(), first_seq: 1, last_seq: 0, ops: vec![] });
        m.take_outbox();
        m.continue_session("s-gone");
        m.take_outbox();
        assert!(m.send("hello"));
        let line = m.take_outbox().pop().unwrap();
        assert!(line.contains(r#""session_id":"s-gone""#), "{line}");
        let id = serde_json::from_str::<serde_json::Value>(&line).unwrap()["id"].as_u64().unwrap();
        let err = format!(r#"{{"id":{id},"ok":false,"error":{{"code":"not_found","message":"session to resume not found"}}}}"#);
        m.on_inbound(Inbound::Line(proto::parse_line(&err)));
        assert!(m.chosen.is_none() && m.can_send());
        assert!(m.notice.as_deref().is_some_and(|n| n.contains("no longer saved")), "{:?}", m.notice);
    }

    /// A call whose card is open waits for an answer; once the card is allowed it runs, and a call with no card runs.
    #[test]
    fn a_call_waits_while_its_card_is_open() {
        let mut m = Model::new();
        m.on_inbound(Inbound::Up { protocol: "1.0".into(), first_seq: 1, last_seq: 0, ops: vec![] });
        let feed = |m: &mut Model, line: &str| m.on_inbound(Inbound::Line(proto::parse_line(line)));
        feed(&mut m, r#"{"seq":1,"event":"run_start","run_id":"r","prompt":"p","session_id":"s"}"#);
        feed(
            &mut m,
            r#"{"seq":2,"event":"tool_call","run_id":"r","tool_call_id":"c1","name":"read_file","effect":"read","arguments":{"path":"a"}}"#,
        );
        feed(
            &mut m,
            r#"{"seq":3,"event":"tool_call","run_id":"r","tool_call_id":"c2","name":"bash","effect":"shell","arguments":{"command":"ls"}}"#,
        );
        assert!(m.waiting_tools().is_empty(), "no card yet: both run");
        feed(
            &mut m,
            r#"{"seq":4,"event":"approval_request","run_id":"r","approval":{"approval_id":"a1","kind":"tool","tool_name":"bash","effect":"shell","arguments":{"command":"ls"},"choices":["allow_once","deny"]}}"#,
        );
        assert_eq!(m.waiting_tools(), std::collections::HashSet::from(["c2".to_owned()]));
        feed(&mut m, r#"{"seq":5,"event":"approval_resolved","run_id":"r","approval_id":"a1","decision":"allow_once","answered":true}"#);
        assert!(m.waiting_tools().is_empty(), "allowed: it runs");
        assert!(m.items.iter().any(|i| matches!(i, Item::Tool { id, running: true, .. } if id == "c2")));
    }

    /// A card holds up the call it names: not a later one of the same tool, and whatever the tool is (a helper's card names the
    /// `agent` call). One that names none (an older host's) is matched by its tool.
    #[test]
    fn a_card_holds_up_the_call_that_it_names() {
        let waiting = |tool: &str, call: &str| {
            let mut m = Model::new();
            m.on_inbound(Inbound::Up { protocol: "1.0".into(), first_seq: 1, last_seq: 0, ops: vec![] });
            feed(&mut m, r#"{"seq":1,"event":"run_start","run_id":"r","prompt":"p","session_id":"s"}"#);
            for (seq, id, name) in [(2, "c0", "agent"), (3, "c1", "bash"), (4, "c2", "bash")] {
                let call = json!({"seq": seq, "event": "tool_call", "run_id": "r", "tool_call_id": id, "name": name, "effect": "shell", "arguments": {}});
                feed(&mut m, &call.to_string());
            }
            let mut card = json!({"approval_id": "a1", "kind": "tool", "tool_name": tool, "effect": "shell", "arguments": {}, "choices": ["allow_once", "deny"]});
            if !call.is_empty() {
                card["tool_call_id"] = call.into();
            }
            feed(&mut m, &json!({"seq": 5, "event": "approval_request", "run_id": "r", "approval": card}).to_string());
            m.waiting_tools().into_iter().collect::<Vec<_>>()
        };
        assert_eq!(waiting("bash", "c1"), ["c1"]);
        assert_eq!(waiting("bash", "c2"), ["c2"]);
        assert_eq!(waiting("write_file", "c0"), ["c0"], "a helper's");
        assert!(waiting("bash", "c9").is_empty(), "a call that is not shown is not another one");
        assert_eq!(waiting("bash", ""), ["c2"], "an older host's");
    }

    fn feed(m: &mut Model, line: &str) {
        m.on_inbound(Inbound::Line(proto::parse_line(line)));
    }

    /// The ops of the requests waiting to go out, and the id of the last `state` among them.
    fn asked(m: &mut Model) -> (Vec<String>, Option<u64>) {
        let lines: Vec<serde_json::Value> = m.take_outbox().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        let state = lines.iter().rev().find(|v| v["op"] == "state").and_then(|v| v["id"].as_u64());
        (lines.iter().map(|v| v["op"].as_str().unwrap_or("").to_owned()).collect(), state)
    }

    fn up_in(session: &str) -> Model {
        let mut m = Model::new();
        m.on_inbound(Inbound::Up { protocol: "1.0".into(), first_seq: 1, last_seq: 0, ops: vec![] });
        m.take_outbox();
        m.session_id = session.into();
        m
    }

    /// A gap (`resync`) after a message was sent and before its run's start came: the run is under way, so the
    /// conversation is read again after its end, not over what it streams (YGG-463).
    #[test]
    fn a_gap_before_the_runs_start_is_read_again_after_its_end() {
        let mut m = up_in("s");
        assert!(m.send("hello"));
        m.take_outbox();
        feed(&mut m, r#"{"event":"resync","first_seq":5,"last_seq":8}"#);
        let (ops, _) = asked(&mut m);
        assert!(!ops.contains(&"session".to_owned()), "read again while the run streams: {ops:?}");
        feed(&mut m, r#"{"seq":7,"event":"assistant_message","run_id":"r","content":"Hello."}"#);
        feed(&mut m, r#"{"seq":8,"event":"done","run_id":"r","session_id":"s","ok":true,"cancelled":false}"#);
        assert!(m.can_send());
        assert!(matches!(m.items.last(), Some(Item::Sarina { text, .. }) if text == "Hello."), "{:?}", m.items);
        let (ops, _) = asked(&mut m);
        assert!(ops.contains(&"session".to_owned()), "read again after the run: {ops:?}");
    }

    /// A run lost whole in a gap (its start and its end left the ring): the state asked after the gap has no run, so the
    /// window can send again and the conversation is read again.
    #[test]
    fn a_run_lost_whole_in_a_gap_is_ended_by_the_state() {
        let mut m = up_in("s");
        assert!(m.send("hello"));
        m.take_outbox();
        feed(&mut m, r#"{"event":"resync","first_seq":5,"last_seq":8}"#);
        let (_, state) = asked(&mut m);
        let id = state.expect("the state asked again");
        feed(&mut m, &format!(r#"{{"id":{id},"ok":true,"result":{{"run":null,"session_id":"s","first_seq":5,"last_seq":8}}}}"#));
        assert!(m.can_send(), "still starting: {m:#?}");
        let (ops, _) = asked(&mut m);
        assert!(ops.contains(&"session".to_owned()), "read again: {ops:?}");
    }

    /// A state asked before the message was sent (after a reconnection) has no run yet: the message is still starting.
    #[test]
    fn a_state_asked_before_the_message_does_not_end_it() {
        let mut m = up_in("s");
        m.on_inbound(Inbound::Down(Down::Lost("dropped".into())));
        m.on_inbound(Inbound::Up { protocol: "1.0".into(), first_seq: 1, last_seq: 4, ops: vec![] });
        let (_, state) = asked(&mut m);
        let id = state.expect("the state asked on connecting again");
        assert!(m.send("hello"));
        feed(&mut m, &format!(r#"{{"id":{id},"ok":true,"result":{{"run":null,"session_id":"s","first_seq":1,"last_seq":4}}}}"#));
        assert!(m.starting && !m.can_send(), "{m:#?}");
    }

    #[test]
    fn nothing_is_sent_while_down() {
        let mut m = Model::new();
        m.on_inbound(Inbound::Down(Down::Missing));
        assert!(!m.send("hello"));
        m.refresh_lists();
        assert!(m.take_outbox().is_empty());
    }

    #[test]
    fn what_a_call_asked_reads_in_a_line() {
        assert_eq!(what_of(&json!({"command": "cargo build"})), "cargo build");
        assert_eq!(what_of(&json!({"path": "src/main.rs", "limit": 5})), "src/main.rs");
        assert_eq!(what_of(&json!({"a": 1})), r#"{"a":1}"#);
        assert_eq!(what_of(&json!({})), "");
    }
}
