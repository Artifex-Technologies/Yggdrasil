//! The app against Sarina's own `sarina app-host`, when one is given: `YGG_SARINA_APP_HOST` names a `sarina-rs` built
//! from Sarina's rust/ with its `testhook` feature (`cargo build --features testhook`; that build reads Heimdall's lock
//! from SARINA_CONTAINED_PATH, which points at nothing here). Without the variable the test says so and passes: this
//! repository does not build Sarina.
//!
//! The host runs with HOME and XDG_RUNTIME_DIR in a folder of the test's own, no model (OPENAI_BASE_URL is the discard
//! port on loopback, which is never asked: the only run is `/help`, which the host answers itself), and is killed at
//! the end. Nothing of the real Sarina, Sarina's socket or saved conversations is touched.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yggdrasil_sarina::client;
use yggdrasil_sarina::model::{Item, Link, Model};
use yggdrasil_sarina::proto::{self, Origin};

struct Host {
    child: Child,
    top: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

#[test]
fn the_app_against_sarinas_own_host() {
    let Some(bin) = std::env::var_os("YGG_SARINA_APP_HOST").filter(|b| !b.is_empty()) else {
        eprintln!("skipped: YGG_SARINA_APP_HOST does not name a sarina-rs built with the testhook feature");
        return;
    };
    let top = std::env::temp_dir().join(format!("ygg-sarina-apphost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    for d in ["home", "run", "ws", "sessions", "vault/Guides", "vault/.git"] {
        std::fs::create_dir_all(top.join(d)).unwrap();
    }
    std::fs::set_permissions(top.join("run"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    // one saved conversation, spoken (the voice path's marker in its system prompt)
    let saved = serde_json::json!({
        "session_id": "s-voice", "model_config": {"model": "m"}, "runtime_config": {"cwd": "/w"},
        "system_prompt_parts": ["Your answer is spoken aloud, so keep it short."], "user_context": {}, "system_context": {},
        "messages": [
            {"role": "user", "content": "what is in the notes folder?"},
            {"role": "assistant", "content": "One file, a.md."}
        ],
        "turns": 1, "tool_calls": 0
    });
    std::fs::write(top.join("sessions/s-voice.json"), saved.to_string()).unwrap();
    // and three notes, one of them hidden
    std::fs::write(top.join("vault/Home.md"), "# Home\n\nSee [[Second disk]].\n").unwrap();
    std::fs::write(top.join("vault/Guides/Second disk.md"), "---\ntags: [backup]\n---\n# Second disk\n\nIt spins.\n").unwrap();
    std::fs::write(top.join("vault/.git/no.md"), "# No\n").unwrap();
    let child = Command::new(&bin)
        .args(["app-host", "--idle-exit", "60", "--cwd"])
        .arg(top.join("ws"))
        .arg("--session-dir")
        .arg(top.join("sessions"))
        .env_clear()
        .env("HOME", top.join("home"))
        .env("XDG_RUNTIME_DIR", top.join("run"))
        .env("PATH", "/usr/bin:/bin")
        .env("SARINA_CONTAINED_PATH", top.join("no-lock"))
        .env("OPENAI_BASE_URL", "http://127.0.0.1:9/v1")
        .env("OPENAI_MODEL", "made-up-model")
        .env("SARINA_VAULT", top.join("vault"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let host = Host { child, top };
    let socket = proto::socket_in(&host.top.join("run"));
    let link = client::start(socket, None, Arc::new(|| {}));
    let mut model = Model::new();
    let until = |model: &mut Model, what: &str, done: &dyn Fn(&Model) -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            for l in model.take_outbox() {
                link.send(l);
            }
            if done(model) {
                return;
            }
            assert!(Instant::now() < end, "timed out waiting for {what}: {model:#?}");
            if let Ok(x) = link.rx.recv_timeout(Duration::from_millis(100)) {
                model.on_inbound(x);
            } else if matches!(model.link, Link::Down(_)) {
                link.retry();
            }
        }
    };
    until(&mut model, "the link", &|m| m.link == Link::Up && m.tiers.is_some());
    let (notes, others): (Vec<&str>, Vec<&str>) =
        model.ops.iter().map(String::as_str).partition(|o| [proto::OP_NOTES, proto::OP_NOTE, proto::OP_NOTE_SAVE].contains(o));
    assert_eq!((others.as_slice(), notes.len()), (&proto::HOST_OPS[..], 3));
    until(&mut model, "the newest conversation", &|m| m.session_id == "s-voice" && !m.items.is_empty());
    assert_eq!(model.origin, Origin::Voice);
    assert_eq!(model.items[0], Item::Me("what is in the notes folder?".into()));
    assert_eq!(model.access_tier, Some(0));
    assert_eq!(model.workspace, host.top.join("ws").to_str().unwrap());
    assert!(model.send("/help"));
    until(&mut model, "the help run", &|m| {
        m.run.is_none()
            && !m.starting
            && m.items.iter().any(|i| matches!(i, Item::Sarina { text, .. } if text.to_lowercase().starts_with("# slash commands")))
    });
    assert!(model.notice.is_none(), "{:?}", model.notice);
    let open = model.session_id.clone();
    model.delete_session("s-voice");
    until(&mut model, "the spoken one deleted", &|m| !m.sessions.iter().any(|s| s.id == "s-voice"));
    assert!(!host.top.join("sessions/s-voice.json").exists());
    assert_eq!(model.notice, None);
    if open == "s-voice" {
        assert!(model.session_id.is_empty() && model.items.is_empty(), "{model:#?}");
    }
    model.delete_session("s-voice");
    until(&mut model, "a second delete", &|m| m.notice.as_deref() == Some("That conversation was already deleted."));

    // the notes: each with its folder, tags and links; a changed one comes by itself, and so does its text while it is open
    let settle = |model: &mut Model, what: &str, done: &dyn Fn(&Model) -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(model) {
            assert!(Instant::now() < end, "timed out waiting for {what}: {:#?}", model.vault);
            model.want_notes();
            for l in model.take_outbox() {
                link.send(l);
            }
            if let Ok(x) = link.rx.recv_timeout(Duration::from_millis(100)) {
                model.on_inbound(x);
            }
        }
    };
    settle(&mut model, "the notes", &|m| m.vault.read);
    assert_eq!(model.vault.notes.keys().collect::<Vec<_>>(), ["Guides/Second disk.md", "Home.md"]);
    assert_eq!(model.vault.notes["Home.md"].links, ["Guides/Second disk.md"]);
    let disk = &model.vault.notes["Guides/Second disk.md"];
    assert_eq!((disk.title.as_str(), disk.folder.as_str(), disk.tags.as_slice()), ("Second disk", "Guides", &["backup".to_owned()][..]));
    let shows = |m: &Model, words: &str| matches!(&m.vault.open, Some(o) if matches!(&o.text, Some(Ok(t)) if t.text.contains(words)));
    model.open_note("Guides/Second disk.md");
    settle(&mut model, "a note's text", &|m| shows(m, "It spins."));
    std::fs::write(host.top.join("vault/Guides/Second disk.md"), "# Second disk\n\nIt stands still now.\n").unwrap();
    settle(&mut model, "the changed text", &|m| shows(m, "It stands still now."));
    // changed in the window: the file has it, with the link the text names
    let file = |name: &str| std::fs::read_to_string(host.top.join("vault").join(name)).unwrap();
    let write = |m: &mut Model, words: &str| m.vault.draft.as_mut().unwrap().text.push_str(words);
    model.vault.edit();
    write(&mut model, "\nBack to [[Home]].\n");
    model.save_note();
    settle(&mut model, "the saved text", &|m| m.vault.draft.is_none() && shows(m, "Back to [[Home]]."));
    assert_eq!(file("Guides/Second disk.md"), "# Second disk\n\nIt stands still now.\n\nBack to [[Home]].\n");
    settle(&mut model, "its new link", &|m| m.vault.notes["Guides/Second disk.md"].links == ["Home.md"]);
    // changed by somebody else in between: nothing is written until the person says so
    model.vault.edit();
    write(&mut model, "Mine.\n");
    std::fs::write(host.top.join("vault/Guides/Second disk.md"), "# Second disk\n\nSomebody else's.\n").unwrap();
    model.save_note();
    settle(&mut model, "the refusal", &|m| m.vault.meanwhile() && shows(m, "Somebody else's."));
    assert_eq!(file("Guides/Second disk.md"), "# Second disk\n\nSomebody else's.\n");
    model.vault.over();
    model.save_note();
    settle(&mut model, "mine over it", &|m| m.vault.draft.is_none() && shows(m, "Mine."));
    assert!(file("Guides/Second disk.md").ends_with("Back to [[Home]].\nMine.\n"));
    // a protected note is shown, and not offered for a change
    model.open_note("Home.md");
    settle(&mut model, "the protected note", &|m| m.vault.shown().is_some_and(|t| t.protected && !t.editable));
    model.vault.edit();
    assert!(model.vault.draft.is_none());
    std::fs::remove_file(host.top.join("vault/Home.md")).unwrap();
    settle(&mut model, "the note gone", &|m| m.vault.notes.len() == 1);
}
