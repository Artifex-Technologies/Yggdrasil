//! The app's state logic against the stand-in host over a real socket, in a runtime folder of the test's own: the scripted
//! runs (a card answered, an answer replaced, an error), a host that is missing and then comes, a link dropped in the middle
//! of a run and picked up after its last event, events that left the host's ring (`missed`, `resync`), a host of another
//! major version, something at the socket that is not Sarina, a host that turns the window away, the lists and
//! `sessions_changed`, a host with no conversation open yet, a host that offers fewer ops, a message too long to send, a
//! line past the cap (skipped: the link is made again once, past it), a card answered twice (`conflict`), and a host that sends
//! faster than the window takes (it waits), also when the window closes or the link drops meanwhile.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use yggdrasil_sarina::client::{self, Client, Down, Inbound};
use yggdrasil_sarina::model::{self, Item, Link, Model, NoteKind};
use yggdrasil_sarina::proto::{self, Incoming, Origin};
use yggdrasil_sarina::standin::{self, Options, StandIn};
use yggdrasil_sarina::visible;

/// A runtime folder of the test's own, removed at the end.
struct Runtime(PathBuf);

impl Runtime {
    fn new(name: &str) -> Runtime {
        let d = std::env::temp_dir().join(format!("ygg-sarina-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Runtime(d)
    }
    fn socket(&self) -> PathBuf {
        proto::socket_in(&self.0)
    }
    /// Where the security monitor's lock would be.
    fn lock(&self) -> PathBuf {
        self.0.join("contained")
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The model and the link, how often the link woke the window, how many things it handed over, and every time the link went
/// down.
struct App {
    model: Model,
    client: Client,
    wakes: Arc<AtomicUsize>,
    taken: usize,
    downs: Vec<Down>,
}

impl App {
    fn new(rt: &Runtime) -> App {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let client = client::start(
            rt.socket(),
            Some(rt.lock()),
            Arc::new(move || {
                w.fetch_add(1, Ordering::Relaxed);
            }),
        );
        App { model: Model::new(), client, wakes, taken: 0, downs: Vec::new() }
    }

    /// Hands lines both ways until `done` holds (at most 10 seconds).
    fn until(&mut self, what: &str, done: impl Fn(&Model) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            for line in self.model.take_outbox() {
                self.client.send(line);
            }
            if done(&self.model) {
                return;
            }
            let left = end.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}; the model: {:#?}", self.model);
            if let Ok(x) = self.client.rx.recv_timeout(left.min(Duration::from_millis(200))) {
                self.take(x);
            }
        }
    }

    fn take(&mut self, x: Inbound) {
        self.taken += 1;
        if let Inbound::Down(d) = &x {
            self.downs.push(d.clone());
        }
        self.model.on_inbound(x);
    }

    /// Takes what came in the next `wait` without waiting for anything in particular.
    fn settle(&mut self, wait: Duration) {
        let end = Instant::now() + wait;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            for line in self.model.take_outbox() {
                self.client.send(line);
            }
            if let Ok(x) = self.client.rx.recv_timeout(left.min(Duration::from_millis(50))) {
                self.take(x);
            }
        }
    }

    /// How often the link woke the window, once the wake of everything taken so far is counted. The link wakes the window
    /// after it hands a thing over, so that wake can come just after the thing was taken here (YGG-463).
    fn wakes_so_far(&self) -> usize {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let n = self.wakes.load(Ordering::Relaxed);
            if n >= self.taken {
                return n;
            }
            assert!(Instant::now() < end, "{} things taken but {n} wakes", self.taken);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn up(&mut self) {
        self.until("the link and the first lists", |m| m.link == Link::Up && !m.sessions.is_empty() && m.tiers.is_some());
    }

    fn send(&mut self, prompt: &str) {
        assert!(self.model.send(prompt), "not sendable: {:#?}", self.model);
    }
}

fn texts(m: &Model) -> Vec<String> {
    m.items
        .iter()
        .filter_map(|i| match i {
            Item::Sarina { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn idle(m: &Model) -> bool {
    m.run.is_none() && !m.starting
}

/// The plan's example: Sarina reads a file, asks before `cargo build`, I allow it once, its output comes and the answer
/// follows. The first connection shows the conversation Sarina has open.
#[test]
fn a_scripted_run_with_a_card_answered_once() {
    let rt = Runtime::new("card");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the open conversation", |m| m.session_id == "s-build" && !m.items.is_empty());
    assert_eq!(app.model.items[0], Item::Me("what does this project build?".into()));
    assert_eq!(app.model.access_tier, Some(2));
    app.send("why did the build fail?");
    app.until("the card", |m| m.cards.contains_key("ap-1"));
    let card = &app.model.cards["ap-1"];
    assert_eq!(card.approval.text(), "cargo build");
    assert_eq!(card.offers(), ["allow_once", "deny"], "a command is asked every time");
    assert!(app.model.items.contains(&Item::Me("why did the build fail?".into())));
    assert!(app.model.items.iter().any(|i| matches!(i, Item::Tool { name, ok: Some(true), .. } if name == "read_file")));
    assert!(app.model.items.iter().any(|i| matches!(i, Item::Tool { name, running: true, .. } if name == "bash")));
    assert!(!app.model.can_send(), "one run at a time");
    assert!(app.model.answer("ap-1", "allow_once", ""));
    app.until("the run's end", idle);
    let card = &app.model.cards["ap-1"];
    assert_eq!(card.resolved, Some(("allow_once".into(), true)));
    let bash = app.model.items.iter().find(|i| matches!(i, Item::Tool { name, .. } if name == "bash")).unwrap();
    let Item::Tool { output, ok, running, .. } = bash else { unreachable!() };
    assert!(output.contains("cannot find -ldemo"), "{output}");
    assert_eq!((*ok, *running), (Some(false), false));
    assert!(texts(&app.model).last().unwrap().starts_with("The linker could not find"), "{:?}", texts(&app.model));
    assert!(app.model.items.contains(&Item::Note(NoteKind::Check, "A claim in this answer was checked.".into())));
    // nothing streamed is left as a draft
    assert!(!app.model.items.iter().any(|i| matches!(i, Item::Sarina { draft: true, .. })));
    let approve: Vec<Value> = host.requests().into_iter().filter(|r| r["op"] == "approve").collect();
    assert_eq!(approve.len(), 1);
    assert_eq!(approve[0]["decision"], "allow_once");
    assert!(app.model.can_send());
}

/// A denied card: the run goes on without the command.
#[test]
fn a_denied_card_is_shown_denied() {
    let rt = Runtime::new("deny");
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.send("the build again");
    app.until("the card", |m| m.cards.contains_key("ap-1"));
    assert!(app.model.answer("ap-1", "deny", ""));
    app.until("the run's end", idle);
    assert_eq!(app.model.cards["ap-1"].resolved, Some(("deny".into(), true)));
    assert!(texts(&app.model).last().unwrap().starts_with("I did not run the build"));
}

/// The answer streamed so far is swapped in place by the core's corrected one: one answer on screen, the corrected one.
#[test]
fn a_replaced_answer_is_swapped_in_place() {
    let rt = Runtime::new("replace");
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the open conversation", |m| !m.items.is_empty());
    let before = texts(&app.model).len();
    app.send("please replace this");
    app.until("the run's end", |m| idle(m) && m.items.iter().any(|i| matches!(i, Item::Sarina { replaced: true, .. })));
    let t = texts(&app.model);
    assert_eq!(t.len(), before + 1, "the draft is replaced, not kept beside: {t:?}");
    assert!(t.last().unwrap().starts_with("Your disk is 93% full"), "{t:?}");
    assert!(!t.iter().any(|x| x.contains("old snapshots")), "{t:?}");
    assert!(app.model.items.iter().any(|i| matches!(i, Item::Note(NoteKind::Check, n) if n.contains("corrected"))));
}

/// An error ends the run with a note; the caution before it is shown too, and a new message can be sent.
#[test]
fn an_error_ends_the_run_with_a_note() {
    let rt = Runtime::new("error");
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.send("show me an error");
    app.until("the run's end", |m| idle(m) && m.items.iter().any(|i| matches!(i, Item::Note(NoteKind::Error, _))));
    assert!(app.model.items.contains(&Item::Note(NoteKind::Error, "the model did not answer in time".into())));
    assert!(app.model.items.iter().any(|i| matches!(i, Item::Note(NoteKind::Caution, n) if n.contains("ignored"))));
    assert!(app.model.can_send());
}

/// A card whose path holds a direction mark: the text is written out, the card says so, and "for the rest of this task"
/// is offered because the host offers it for this workspace write.
#[test]
fn hidden_characters_on_a_card_are_written_out() {
    let rt = Runtime::new("hidden");
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.send("hidden write");
    app.until("the card", |m| m.cards.contains_key("ap-h"));
    let c = &app.model.cards["ap-h"];
    assert_eq!(c.offers(), ["allow_once", "allow_task", "deny"]);
    let shown = visible::written_out(&c.approval.text());
    assert!(shown.contains(r"notes/\u{202e}txt.sh"), "{shown}");
    assert!(!shown.contains('\u{202e}'));
    assert!(c.approval.strings().iter().any(|s| visible::has_hidden(s)));
    assert!(app.model.answer("ap-h", "allow_task", ""));
    app.until("the run's end", idle);
}

/// Stop: the run ends, the waiting card is denied without an answer, and the app says it stopped.
#[test]
fn stop_ends_the_run() {
    let rt = Runtime::new("stop");
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.send("why did the build fail?");
    app.until("the card", |m| m.cards.contains_key("ap-1"));
    app.model.stop();
    app.until("the run's end", idle);
    assert_eq!(app.model.cards["ap-1"].resolved, Some(("deny".into(), false)));
    assert!(app.model.items.contains(&Item::Note(NoteKind::Info, "Stopped.".into())));
}

/// While the security monitor's lock is there the window says that and why, whether Sarina was never there or was just stopped. It
/// is not woken while nothing changes, and it connects by itself soon after the lock is gone and Sarina runs.
#[test]
fn a_contained_sarina_is_said_and_picked_up_after_the_release() {
    let rt = Runtime::new("contained");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    std::fs::write(rt.lock(), r#"{"since": "2026-11-10T19:30:00Z", "reason": "planted skill", "level": "contained"}"#).unwrap();
    assert_eq!(app.model.link, Link::Up, "a lock beside a Sarina that still answers says nothing");
    drop(host);
    let planted = Link::Down(Down::Contained("planted skill".into()));
    app.until("contained", |m| m.link == planted);
    assert_eq!(app.downs, [Down::Contained("planted skill".into())], "never a lost connection");
    let woken = app.wakes_so_far();
    std::thread::sleep(Duration::from_millis(5500));
    assert_eq!(app.wakes.load(Ordering::Relaxed), woken, "the window was woken while nothing changed");
    // released: Sarina takes a while to start
    std::fs::remove_file(rt.lock()).unwrap();
    app.until("no lock, no Sarina yet", |m| m.link == Link::Down(Down::Missing));
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    app.up();

    // a window opened while the lock is there
    drop((app, _host));
    std::fs::write(rt.lock(), "").unwrap();
    let mut app = App::new(&rt);
    app.until("contained", |m| m.link == Link::Down(Down::Contained("no reason given".into())));
}

/// No host: a calm "not running", no busy retries (the window is told once), and the link comes up once the host is
/// there and "Try again" is pressed.
#[test]
fn a_missing_host_is_said_calmly_and_picked_up_later() {
    let rt = Runtime::new("missing");
    let mut app = App::new(&rt);
    app.until("down", |m| m.link == Link::Down(Down::Missing));
    let woken = app.wakes_so_far();
    std::thread::sleep(Duration::from_millis(2500));
    // a failed try every few seconds wakes nothing
    assert_eq!(app.wakes.load(Ordering::Relaxed), woken, "the window was woken while nothing changed");
    // asked for, a try that fails again is answered
    app.model.link = Link::Connecting;
    app.client.retry();
    app.until("still missing", |m| m.link == Link::Down(Down::Missing));
    assert!(!app.model.send("hello"));
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    app.client.retry();
    app.up();
}

/// The link drops in the middle of a run (the host lets go without a word): the app connects again and asks for the
/// events after the last one it saw; the run's end arrives once, nothing twice.
#[test]
fn a_dropped_link_resubscribes_after_the_last_event() {
    let rt = Runtime::new("resub");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.send("why did the build fail?");
    app.until("the card", |m| m.cards.contains_key("ap-1"));
    let seen = app.model.last_seq.unwrap();
    assert_eq!(seen, host.last_seq());
    host.drop_clients();
    app.until("the drop", |m| matches!(m.link, Link::Down(_)));
    app.until("up again", |m| m.link == Link::Up);
    app.until("the resubscription", |_| host.requests().iter().filter(|r| r["op"] == "events").count() >= 2);
    let events: Vec<Value> = host.requests().into_iter().filter(|r| r["op"] == "events").collect();
    assert_eq!(events.last().unwrap()["after"], seen, "{events:?}");
    // the card is still there to answer, once
    assert_eq!(app.model.items.iter().filter(|i| **i == Item::Card("ap-1".into())).count(), 1);
    assert!(app.model.answer("ap-1", "allow_once", ""));
    app.until("the run's end", idle);
    let me = app.model.items.iter().filter(|i| **i == Item::Me("why did the build fail?".into())).count();
    assert_eq!(me, 1, "{:#?}", app.model.items);
    assert_eq!(texts(&app.model).iter().filter(|t| t.starts_with("The linker")).count(), 1);
}

/// The window opened while a run waits on its card: the run is shown from its start and the card can be answered.
#[test]
fn a_run_in_progress_is_shown_from_its_start() {
    let rt = Runtime::new("join");
    let host = StandIn::start(&rt.socket(), Options { preplay: true, ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.up();
    let last = host.last_seq();
    app.until("the replayed run and the saved turns", |m| {
        m.last_seq == Some(last)
            && m.items.contains(&Item::Me("what does this project build?".into()))
            && m.items.contains(&Item::Card("ap-1".into()))
    });
    assert!(app.model.items.contains(&Item::Me("why did the build fail?".into())));
    assert!(app.model.items.contains(&Item::Me("what does this project build?".into())), "the saved turns too");
    // the card stands where it came in the run: after the call it asks about, not where `state` first showed it
    let at = |want: &dyn Fn(&Item) -> bool| app.model.items.iter().position(want).unwrap();
    let bash = at(&|i| matches!(i, Item::Tool { name, .. } if name == "bash"));
    let card = at(&|i| *i == Item::Card("ap-1".into()));
    let saved = at(&|i| *i == Item::Me("what does this project build?".into()));
    assert!(saved < bash && bash < card, "{:#?}", app.model.items);
    assert!(app.model.run.is_some());
    assert!(app.model.answer("ap-1", "allow_once", ""));
    app.until("the run's end", idle);
}

/// A host of another major version is not used: the app says why and does not try again by itself.
#[test]
fn another_major_version_is_refused() {
    let rt = Runtime::new("major");
    let host = StandIn::start(&rt.socket(), Options { protocol: "2.0".into(), ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.until("refused", |m| matches!(m.link, Link::Down(Down::Refused(_))));
    let Link::Down(Down::Refused(why)) = &app.model.link else { unreachable!() };
    assert!(why.contains("2.0") && why.contains(proto::PROTOCOL), "{why}");
    std::thread::sleep(Duration::from_millis(2500));
    assert!(host.requests().is_empty(), "no request reaches a host it does not speak to");
    assert!(matches!(app.model.link, Link::Down(Down::Refused(_))));
}

/// The conversations list: spoken ones marked, search, continue (the next message goes to it); memory kept and dropped;
/// the tiers read.
#[test]
fn the_lists_search_continue_and_review() {
    let rt = Runtime::new("lists");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    let tea = app.model.sessions.iter().find(|s| s.id == "s-tea").unwrap();
    assert_eq!(tea.origin, Origin::Voice);
    app.model.search("tea");
    app.until("the search", |m| m.sessions.len() == 1);
    app.model.continue_session("s-tea");
    app.until("the spoken conversation", |m| m.session_id == "s-tea" && m.items.len() == 4);
    assert_eq!(app.model.origin, Origin::Voice);
    app.send("thanks");
    app.until("the run's end", |m| idle(m) && texts(m).last().is_some_and(|t| t.starts_with("Hello.")));
    let start = host.requests().into_iter().find(|r| r["op"] == "start").unwrap();
    assert_eq!(start["session_id"], "s-tea", "the picked conversation is continued: {start}");
    app.model.search("");
    app.until("the whole list", |m| m.sessions.len() == 3);
    assert_eq!(app.model.memory.len(), 2);
    app.model.review_memory("m1", true);
    app.until("the review", |m| m.memory.len() == 1 && m.memory[0].id == "m2");
    app.model.review_memory("m2", false);
    app.until("the queue empty", |m| m.memory.is_empty());
    let reviews: Vec<Value> = host.requests().into_iter().filter(|r| r["op"] == "memory_review").collect();
    assert_eq!((reviews[0]["decision"].as_str(), reviews[1]["decision"].as_str()), (Some("approve"), Some("reject")));
    let tiers = app.model.tiers.as_ref().unwrap();
    assert_eq!(tiers.list.iter().filter(|t| t.current).count(), 1);
    // nothing outside protocol 1.0's ops was asked
    for r in host.requests() {
        let op = r["op"].as_str().unwrap_or("");
        assert!(proto::HOST_OPS.contains(&op), "{r}: the notes are asked for only once a page wants them");
    }
}

/// Deleting the conversation the host has open leaves an empty window, and the next message begins a new one; one shown but not open
/// at the host gives way to the one the next message goes to; one from the list changes nothing else.
#[test]
fn a_deleted_conversation_leaves_the_list_and_the_window() {
    let rt = Runtime::new("delete");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the open conversation", |m| m.session_id == "s-build" && !m.items.is_empty() && m.sessions.len() == 3);
    // shown, but the host has s-build open: that one is where the next message goes, so it is shown
    app.model.continue_session("s-tea");
    app.until("the spoken conversation", |m| m.session_id == "s-tea" && m.items.len() == 4 && m.origin == Origin::Voice);
    app.model.delete_session("s-tea");
    app.until("the host's open one", |m| m.session_id == "s-build" && !m.items.is_empty() && m.sessions.len() == 2);
    assert_eq!((app.model.chosen.as_deref(), app.model.origin), (None, Origin::App));

    // the host's open one: nothing takes its place, and one deleted from the list changes nothing either
    app.model.delete_session("s-build");
    app.until("an empty window", |m| m.session_id.is_empty() && m.items.is_empty() && m.sessions.len() == 1);
    let since = Instant::now();
    app.until("a moment", |_| since.elapsed() > Duration::from_millis(300));
    assert!(app.model.session_id.is_empty() && app.model.items.is_empty(), "{:?}", app.model.items);
    app.model.delete_session("s-backup");
    app.until("the one from the list gone", |m| m.sessions.is_empty());
    assert!(app.model.session_id.is_empty() && app.model.items.is_empty() && app.model.notice.is_none(), "{:?}", app.model.items);
    app.send("hello again");
    app.until("the new conversation's run", |m| idle(m) && texts(m).last().is_some_and(|t| t.starts_with("Hello.")));
    let start = host.requests().into_iter().find(|r| r["op"] == "start").unwrap();
    assert_eq!(start.get("session_id"), None, "no conversation is named: {start}");
}

/// What the host refuses is said in plain words, and nothing leaves the list; one deleted elsewhere meanwhile leaves it.
#[test]
fn a_refused_delete_says_why() {
    let rt = Runtime::new("refused");
    let _host = StandIn::start(&rt.socket(), Options { preplay: true, not_own: Some("s-tea"), ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.until("the run on its card", |m| m.waiting_cards() == 1 && m.sessions.len() == 3);
    app.model.delete_session("s-build");
    app.until("busy", |m| m.notice.as_deref().is_some_and(|n| n.contains("Sarina is working")));
    assert_eq!((app.model.sessions.len(), app.model.session_id.as_str()), (3, "s-build"));
    app.model.delete_session("s-tea");
    app.until("conflict", |m| m.notice.as_deref().is_some_and(|n| n.contains("not a file of this account's own")));
    assert_eq!(app.model.sessions.len(), 3);
    app.model.delete_session("s-elsewhere");
    app.until("gone already", |m| m.notice.as_deref() == Some("That conversation was already deleted."));
    app.model.delete_session("s-backup");
    app.until("another one deleted while the run goes on", |m| m.sessions.len() == 2 && m.notice.is_none());
    assert!(app.model.run.is_some() && app.model.waiting_cards() == 1);
}

/// A host whose hello lists none of the optional ops (the first host): nothing is asked of it that it did not list, and a
/// delete is not sent.
#[test]
fn a_host_is_asked_only_what_its_hello_lists() {
    let rt = Runtime::new("older");
    let host = StandIn::start(&rt.socket(), Options { ops: vec![], ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.until("the link and the list", |m| m.link == Link::Up && !m.sessions.is_empty() && !m.items.is_empty());
    assert!(app.model.ops.iter().all(|o| !standin::OPTIONAL_OPS.contains(&o.as_str())), "{:?}", app.model.ops);
    app.model.delete_session("s-backup");
    app.model.review_memory("m1", true);
    app.model.refresh_lists();
    app.until("the requests sent", |_| true);
    std::thread::sleep(Duration::from_millis(300));
    let asked: Vec<String> = host.requests().iter().map(|r| r["op"].as_str().unwrap_or("").to_owned()).collect();
    for op in ["memory", "memory_review", "tiers", "session_delete"] {
        assert!(!asked.iter().any(|a| a == op), "{op} was asked: {asked:?}");
    }
    assert!(app.model.tiers.is_none());
    assert_eq!(app.model.sessions.len(), 3);
}

/// A line longer than the cap ends the connection: it is not cut and read on, and the link says why.
#[test]
fn a_line_past_the_cap_ends_the_link() {
    use std::io::{BufRead, BufReader, Write};
    let rt = Runtime::new("long");
    std::fs::create_dir_all(rt.socket().parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(rt.socket()).unwrap();
    let host = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut r = BufReader::new(stream.try_clone().unwrap());
        let mut hello = String::new();
        r.read_line(&mut hello).unwrap();
        let mut w = stream;
        let _ = w.write_all(b"{\"hello\":\"sarina\",\"protocol\":\"1.0\",\"first_seq\":0,\"last_seq\":0,\"ops\":[]}\n");
        // an event line that never ends
        let _ = w.write_all(b"{\"seq\":1,\"event\":\"text\",\"text\":\"");
        let _ = w.write_all(&vec![b'x'; proto::MAX_LINE + 16]);
        // whether the link ended: the app's end closes, so reading gives the end
        let mut rest = Vec::new();
        let _ = std::io::Read::read_to_end(&mut r, &mut rest);
    });
    let mut app = App::new(&rt);
    app.until("the link", |m| m.link == Link::Up);
    app.until("the link dropped on the long line", |m| m.link == Link::Down(Down::Overlong));
    host.join().unwrap();
}

/// A host that does nothing but send: what each connection gets after the hellos is `lines(connection from 0)`, and `sent`
/// counts the bytes the socket took. A connection whose lines are all out, or whose other end closed, stays open until `cut`
/// says so.
struct Flood {
    sent: Arc<AtomicUsize>,
    /// every connection's own end, to cut it
    conns: Arc<std::sync::Mutex<Vec<std::os::unix::net::UnixStream>>>,
    /// how many connections have nothing more to send
    ended: Arc<AtomicUsize>,
}

impl Flood {
    fn start(rt: &Runtime, lines: fn(usize) -> Vec<String>) -> Flood {
        use std::io::{BufRead, BufReader, Write};
        std::fs::create_dir_all(rt.socket().parent().unwrap()).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(rt.socket()).unwrap();
        let flood = Flood { sent: Arc::default(), conns: Arc::default(), ended: Arc::default() };
        let (sent, conns, ended) = (flood.sent.clone(), flood.conns.clone(), flood.ended.clone());
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { return };
                conns.lock().unwrap().push(stream.try_clone().unwrap());
                let (sent, ended) = (sent.clone(), ended.clone());
                std::thread::spawn(move || {
                    let mut hello = String::new();
                    let _ = BufReader::new(stream.try_clone().unwrap()).read_line(&mut hello);
                    let _ = stream.write_all(b"{\"hello\":\"sarina\",\"protocol\":\"1.0\",\"first_seq\":1,\"last_seq\":0,\"ops\":[]}\n");
                    'lines: for l in lines(n) {
                        for piece in l.as_bytes().chunks(64 << 10) {
                            if stream.write_all(piece).is_err() {
                                break 'lines;
                            }
                            sent.fetch_add(piece.len(), Ordering::Relaxed);
                        }
                    }
                    ended.fetch_add(1, Ordering::Relaxed);
                });
            }
        });
        flood
    }

    /// Waits until no byte more is taken for a while: how many were.
    fn stuck_at(&self) -> usize {
        let end = Instant::now() + Duration::from_secs(20);
        let mut last = (self.sent.load(Ordering::Relaxed), Instant::now());
        loop {
            std::thread::sleep(Duration::from_millis(20));
            let now = self.sent.load(Ordering::Relaxed);
            if now != last.0 {
                last = (now, Instant::now());
            } else if now > 0 && last.1.elapsed() > Duration::from_millis(700) {
                return now;
            }
            assert!(Instant::now() < end, "the host still sends: {now} bytes");
        }
    }

    fn cut(&self, n: usize) {
        self.conns.lock().unwrap()[n].shutdown(std::net::Shutdown::Both).unwrap();
    }
}

/// `count` events of a mebibyte each, numbered from `first`.
fn big_events(first: usize, count: usize) -> Vec<String> {
    let text = "x".repeat(1 << 20);
    (first..first + count).map(|seq| format!("{{\"seq\":{seq},\"event\":\"notice\",\"run_id\":\"\",\"text\":\"{text}\"}}\n")).collect()
}

/// What the link hands over next, in a word: "up", "down", or an event's number.
fn next(client: &Client) -> String {
    match client.rx.recv_timeout(Duration::from_secs(10)).expect("the link hands something over") {
        Inbound::Up { .. } => "up".into(),
        Inbound::Down(_) => "down".into(),
        Inbound::Line(Incoming::Event { seq: Some(n), .. }) => n.to_string(),
        other => panic!("{other:?}"),
    }
}

/// The most the host can have sent while the window takes nothing: the bound, the line the reader holds, and what the
/// socket and the reader's own buffer take.
const MOST_SENT: usize = client::MAX_UNREAD_BYTES + (2 << 20) + (1 << 20);

/// YGG-411: a host that sends 64 MiB while the window takes nothing is stopped at the bound (the reader waits, so the host does),
/// and once the window takes them every line comes, in order.
#[test]
fn a_host_faster_than_the_window_waits() {
    let rt = Runtime::new("flood");
    let host = Flood::start(&rt, |_| big_events(1, 64));
    let client = client::start(rt.socket(), None, Arc::new(|| {}));
    let sent = host.stuck_at();
    assert!(sent <= MOST_SENT, "{sent} bytes were taken from the host with none read by the window");
    assert!(sent > client::MAX_UNREAD_BYTES - (2 << 20), "the bound is used: {sent}");
    assert_eq!(next(&client), "up");
    for seq in 1..=64 {
        assert_eq!(next(&client), seq.to_string());
    }
    // (the last line is here a moment before the host counts itself as done)
    let end = Instant::now() + Duration::from_secs(10);
    while host.ended.load(Ordering::Relaxed) == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(host.ended.load(Ordering::Relaxed), 1, "all of it was sent");
}

/// YGG-411: the window closes while the reader waits for it: the connection is let go, and nothing hangs.
#[test]
fn a_window_that_closes_lets_a_waiting_reader_go() {
    let rt = Runtime::new("flood-close");
    let host = Flood::start(&rt, |_| big_events(1, 64));
    let client = client::start(rt.socket(), None, Arc::new(|| {}));
    let sent = host.stuck_at();
    drop(client);
    let end = Instant::now() + Duration::from_secs(5);
    while host.ended.load(Ordering::Relaxed) == 0 {
        assert!(Instant::now() < end, "the host still waits for a window that is gone");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(host.sent.load(Ordering::Relaxed) < sent + (2 << 20), "nothing more was read");
}

/// YGG-411: the connection drops while the reader waits. The link notices at its next write, tells the window and connects again;
/// the reader of the dropped connection hands over nothing after that.
#[test]
fn a_link_that_drops_while_the_reader_waits_is_made_again() {
    let rt = Runtime::new("flood-drop");
    let host = Flood::start(&rt, |n| if n == 0 { big_events(1, 64) } else { big_events(1001, 2) });
    let client = client::start(rt.socket(), None, Arc::new(|| {}));
    host.stuck_at();
    host.cut(0);
    client.send("{\"id\":1,\"op\":\"state\"}".into());
    // the second connection is there while the window has still taken nothing (a link this young waits 2 seconds first)
    let end = Instant::now() + Duration::from_secs(10);
    while host.conns.lock().unwrap().len() < 2 {
        assert!(Instant::now() < end, "the link was not made again");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut got = vec![next(&client)];
    while got.last().unwrap() != "1002" {
        got.push(next(&client));
    }
    let first = got.iter().position(|x| x == "down").expect("the drop was said") - 1;
    let mut want = vec!["up".to_string()];
    want.extend((1..=first).map(|n| n.to_string()));
    want.extend(["down", "up", "1001", "1002"].map(String::from));
    assert_eq!(got, want);
    assert!(first >= 10, "what was unread of the first connection still came: {got:?}");
}

/// One event longer than the cap (Sarina bounds no event line yet, SAR-182): the window shows a calm notice, makes the
/// link again once and asks for the events after the skipped one (`after` = its seq), so it is not fetched again; it
/// reads the state and the open conversation again exactly once (a skipped answer or tool output is in the saved
/// conversation), gets the event after the skipped one, and works on.
#[test]
fn an_event_past_the_cap_is_skipped_and_the_link_made_again_once() {
    let rt = Runtime::new("overlong");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the open conversation", |m| m.session_id == "s-build" && !m.items.is_empty());
    app.settle(Duration::from_millis(300));
    let asked = |op: &str| host.requests().iter().filter(|r| r["op"] == op).count();
    let (states, sessions, events) = (asked("state"), asked("session"), asked("events"));
    let seen = app.model.last_seq.unwrap();
    assert_eq!(seen, host.last_seq());
    assert!(app.downs.is_empty(), "{:?}", app.downs);
    // one event a byte past the cap, then an ordinary one
    host.emit("", "notice", serde_json::json!({"text": "x".repeat(proto::MAX_LINE)}));
    let skipped = host.last_seq();
    assert_eq!(skipped, seen + 1);
    host.emit("", "notice", serde_json::json!({"text": "after the long one"}));
    let after = Item::Note(NoteKind::Info, "after the long one".into());
    app.until("up again with the next event", |m| m.link == Link::Up && m.items.contains(&after));
    app.until("the state and the conversation read again", |_| asked("state") > states && asked("session") > sessions);
    app.settle(Duration::from_millis(1500));
    assert_eq!(app.downs, [Down::Overlong], "the link was made again once");
    assert_eq!(app.model.link, Link::Up);
    assert_eq!(app.model.notice.as_deref(), Some(model::OVERLONG));
    let subs: Vec<Value> = host.requests().into_iter().filter(|r| r["op"] == "events").skip(events).collect();
    assert_eq!(subs.len(), 1, "{subs:?}");
    assert_eq!(subs[0]["after"], skipped, "followed from past the long event: {subs:?}");
    assert_eq!(asked("state"), states + 1, "the state is read again once");
    assert_eq!(asked("session"), sessions + 1, "the open conversation is read again once");
    // the event after it was shown when it came (the conversation read again may since have replaced the screen with the
    // saved turns, where a host notice is not kept), and never twice
    assert!(app.model.items.iter().filter(|i| **i == after).count() <= 1, "{:#?}", app.model.items);
    assert!(app.model.items.iter().all(|i| !matches!(i, Item::Note(_, n) if n.len() > 1000)), "the long event was not kept");
    assert_eq!(app.model.last_seq, Some(host.last_seq()));
    // the window works on
    app.send("hello again");
    app.until("the run's end", |m| idle(m) && texts(m).last().is_some_and(|t| t.starts_with("Hello.")));
    assert_eq!(app.downs, [Down::Overlong]);
}

/// A card answered twice: the first answer counts, the second is `conflict`, and the card shows the first.
#[test]
fn a_second_answer_to_a_card_is_conflict() {
    let rt = Runtime::new("conflict");
    let host = StandIn::start(&rt.socket(), Options { preplay: true, ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the card", |m| m.cards.contains_key("ap-1"));
    // another window answers first, straight on the socket
    let mut other = App::new(&rt);
    other.up();
    other.until("the card there too", |m| m.cards.contains_key("ap-1"));
    assert!(other.model.answer("ap-1", "deny", ""));
    other.until("its answer taken", |m| m.cards["ap-1"].resolved.is_some());
    assert!(app.model.answer("ap-1", "allow_once", ""));
    app.until("the card resolved", |m| m.cards["ap-1"].resolved.as_ref().is_some_and(|r| r.0 == "deny"));
    app.until("the run's end", idle);
    app.settle(Duration::from_millis(200));
    assert!(app.model.notice.is_none(), "a card answered elsewhere is no failure: {:?}", app.model.notice);
    let approves: Vec<Value> = host.requests().into_iter().filter(|r| r["op"] == "approve").collect();
    assert_eq!(approves.len(), 2);
    // and the stand-in answers a late answer `conflict`, as the host does, also once the card was put away
    use std::io::{BufRead, BufReader, Write};
    let mut s = std::os::unix::net::UnixStream::connect(rt.socket()).unwrap();
    s.write_all(
        b"{\"hello\":\"test\",\"protocol\":\"1.0\"}\n{\"id\":1,\"op\":\"approve\",\"approval_id\":\"ap-1\",\"decision\":\"deny\"}\n",
    )
    .unwrap();
    let mut r = BufReader::new(s);
    let (mut hello, mut answer) = (String::new(), String::new());
    r.read_line(&mut hello).unwrap();
    r.read_line(&mut answer).unwrap();
    let v: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!((v["id"].as_u64(), v["error"]["code"].as_str()), (Some(1), Some("conflict")), "{answer}");
}

/// Nothing wakes the window while nothing happens: once the first lists are in, an idle host means no wake.
#[test]
fn an_idle_link_wakes_nothing() {
    let rt = Runtime::new("idle");
    let _host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the conversation and the memory", |m| !m.items.is_empty() && !m.memory.is_empty());
    // drain what is in flight
    std::thread::sleep(Duration::from_millis(300));
    while let Ok(x) = app.client.rx.try_recv() {
        app.take(x);
    }
    let woken = app.wakes_so_far();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(app.wakes.load(Ordering::Relaxed), woken);
}

/// Events that left the host's ring while the link was down: the host answers `missed` and sends `resync` before what its
/// ring still holds; the app takes both as one gap (one note), reads the state and the open conversation again, and goes
/// on with the events after it.
#[test]
fn events_that_left_the_ring_are_read_again() {
    let rt = Runtime::new("resync");
    let host = StandIn::start(&rt.socket(), Options { ring: 4, ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the open conversation", |m| m.session_id == "s-build" && !m.items.is_empty());
    let asked = |op: &str| host.requests().iter().filter(|r| r["op"] == op).count();
    let (states, sessions) = (asked("state"), asked("session"));
    host.drop_clients();
    app.until("the drop", |m| matches!(m.link, Link::Down(_)));
    // while the window is away, more happens than the ring keeps
    for _ in 0..10 {
        host.emit("", "info", serde_json::json!({"name": "session_notes"}));
    }
    app.until("up again and caught up", |m| m.link == Link::Up && m.last_seq == Some(host.last_seq()));
    app.until("the state and the conversation read again", |_| asked("state") > states && asked("session") > sessions);
    let missed = |m: &Model| m.items.iter().filter(|i| matches!(i, Item::Note(NoteKind::Info, n) if n.contains("missed"))).count();
    app.until("the note", |m| missed(m) >= 1);
    std::thread::sleep(Duration::from_millis(300));
    while let Ok(x) = app.client.rx.try_recv() {
        app.take(x);
    }
    assert_eq!(missed(&app.model), 1, "`missed` and `resync` are one gap: {:#?}", app.model.items);
    // the window still works after it
    app.send("hello again");
    app.until("the run's end", |m| idle(m) && texts(m).last().is_some_and(|t| t.starts_with("Hello.")));
}

/// `sessions_changed` (a conversation saved by a run or by the voice path) reads the list again.
#[test]
fn a_changed_conversation_reads_the_list_again() {
    let rt = Runtime::new("changed");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    let lists = || host.requests().iter().filter(|r| r["op"] == "sessions").count();
    let before = lists();
    host.emit("", "sessions_changed", serde_json::json!({}));
    app.until("the list asked again", |_| lists() > before);
}

/// A host that has no conversation open yet (it just started) continues the newest saved one with its next run, so the
/// window shows that one, and its next message names none.
#[test]
fn a_host_with_nothing_open_shows_the_newest_conversation() {
    let rt = Runtime::new("newest");
    let host = StandIn::start(&rt.socket(), Options { open: false, ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.up();
    app.until("the newest conversation", |m| m.session_id == "s-build" && !m.items.is_empty());
    assert!(app.model.chosen.is_none());
    app.send("and now?");
    app.until("the run's end", idle);
    let start = host.requests().into_iter().find(|r| r["op"] == "start").unwrap();
    assert!(start.get("session_id").is_none(), "{start}");
    assert_eq!(app.model.session_id, "s-build");
}

/// Something at the socket whose hello is not Sarina's: refused, and nothing but the app's hello is sent to it.
#[test]
fn what_is_not_sarina_is_not_talked_to() {
    use std::io::{BufRead, BufReader, Write};
    let rt = Runtime::new("other");
    std::fs::create_dir_all(rt.socket().parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(rt.socket()).unwrap();
    let peer = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut w = stream.try_clone().unwrap();
        let _ = w.write_all(b"{\"hello\":\"other\",\"protocol\":\"1.0\",\"ops\":[\"state\"],\"first_seq\":1,\"last_seq\":0}\n");
        let mut lines = Vec::new();
        for l in BufReader::new(stream).lines() {
            match l {
                Ok(l) => lines.push(l),
                Err(_) => break,
            }
        }
        lines
    });
    let mut app = App::new(&rt);
    app.until("refused", |m| matches!(m.link, Link::Down(Down::Refused(_))));
    let Link::Down(Down::Refused(why)) = &app.model.link else { unreachable!() };
    assert!(why.contains("other than Sarina's"), "{why}");
    let got = peer.join().unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("\"hello\":\"yggdrasil-sarina\""), "{got:?}");
}

/// A host that turns the window away before its hello (too many windows): said so, tried again later without waking the
/// window while the answer stays the same.
#[test]
fn a_host_that_turns_the_window_away_is_tried_again_quietly() {
    let rt = Runtime::new("turned");
    let _host = StandIn::start(&rt.socket(), Options { max_clients: 0, ..Default::default() }).unwrap();
    let mut app = App::new(&rt);
    app.until("turned away", |m| matches!(m.link, Link::Down(Down::Turned(_))));
    let Link::Down(Down::Turned(why)) = &app.model.link else { unreachable!() };
    assert!(why.contains("too many clients"), "{why}");
    let woken = app.wakes_so_far();
    // the next try comes after 2 seconds and is turned away the same way
    std::thread::sleep(Duration::from_millis(2600));
    assert_eq!(app.wakes.load(Ordering::Relaxed), woken, "the window was woken while nothing changed");
}

/// A message longer than the host takes in one line is not sent (the host would close the connection); the window says so.
#[test]
fn a_message_too_long_is_not_sent() {
    let rt = Runtime::new("toolong");
    let host = StandIn::start(&rt.socket(), Options::default()).unwrap();
    let mut app = App::new(&rt);
    app.up();
    let long = "x".repeat(proto::MAX_REQUEST);
    assert!(!app.model.send(&long));
    assert!(app.model.notice.as_deref().is_some_and(|n| n.contains("too long")), "{:?}", app.model.notice);
    assert!(app.model.can_send());
    app.until("nothing sent", |_| true);
    std::thread::sleep(Duration::from_millis(200));
    assert!(!host.requests().iter().any(|r| r["op"] == "start"));
    assert_eq!(app.model.link, Link::Up);
}
