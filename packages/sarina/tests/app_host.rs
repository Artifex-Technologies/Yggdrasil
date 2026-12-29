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
    for d in ["home", "run", "ws", "sessions"] {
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
    assert_eq!(model.ops, proto::HOST_OPS);
    until(&mut model, "the newest conversation", &|m| m.session_id == "s-voice" && !m.items.is_empty());
    assert_eq!(model.origin, Origin::Voice);
    assert_eq!(model.items[0], Item::Me("what is in the notes folder?".into()));
    assert_eq!(model.access_tier, Some(0));
    assert_eq!(model.workspace, host.top.join("ws").to_str().unwrap());
    assert!(model.send("/help"));
    until(&mut model, "the help run", &|m| {
        m.run.is_none()
            && !m.starting
            && m.items.iter().any(|i| matches!(i, Item::Sarina { text, .. } if text.starts_with("# Slash Commands")))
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
    until(&mut model, "a second delete", &|m| m.notice.as_deref() == Some("That conversation was already gone."));
}
