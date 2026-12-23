//! `hold` against a made-up logind: a stand-in for `busctl` that prints a list (as busctl 262 does), waits, or is not there.
//! One test, because it sets this program's PATH; nothing here asks the computer's own logind.

use std::process::Command;
use std::time::{Duration, Instant};

use yggdrasil_conf::hold::{ask, first, sleep, update_broke_off, What};

#[test]
fn a_made_up_logind_is_asked_and_a_silent_one_is_not_waited_for() {
    let dir = std::env::temp_dir().join(format!("yggdrasil-hold-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::env::set_var("PATH", dir.join("bin"));
    std::env::set_var("YGGDRASIL_HOLD_PROGRESS", dir.join("state.json"));
    std::env::set_var("YGGDRASIL_HOLD_LOG", dir.join("pacman.log"));
    let tool = |name: &str, body: &str| {
        let p = dir.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho \"{name} $*\" >> {}/calls\n{body}\n", dir.display())).unwrap();
        assert!(Command::new("/usr/bin/chmod").arg("755").arg(&p).status().unwrap().success());
    };
    let calls = || std::fs::read_to_string(dir.join("calls")).unwrap_or_default();

    // no busctl at all: not known, within a moment
    let start = Instant::now();
    assert_eq!(ask(What::Shutdown), None);
    assert!(first(What::Sleep).is_none() && start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());

    // an update, how far it is, and the same with a damaged file, a folder and no file in the progress file's place
    tool("busctl", r#"echo 'a(ssssuu) 1 "shutdown:sleep" "Software update" "Programs are being updated" "block" 0 5'"#);
    std::fs::write(dir.join("state.json"), r#"{"packages":290,"done":61}"#).unwrap();
    assert_eq!(first(What::Shutdown).unwrap().says(), "Programs are being updated. 61 of 290 are done.");
    assert_eq!(
        calls(),
        "busctl --system call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager ListInhibitors\n"
    );
    std::fs::write(dir.join("state.json"), [0xff, b'{', 0]).unwrap();
    assert_eq!(first(What::Sleep).unwrap().says(), "Programs are being updated.");
    std::fs::write(dir.join("state.json"), format!("{{\"packages\":290,\"done\":61{}}}", " ".repeat(100_000))).unwrap();
    assert_eq!(first(What::Shutdown).unwrap().far, None, "longer than a bar item's file may be");
    std::fs::remove_file(dir.join("state.json")).unwrap();
    std::fs::create_dir(dir.join("state.json")).unwrap();
    assert_eq!(first(What::Shutdown).unwrap().far, None);

    // sleep: done, or refused with the reason
    tool("systemctl", "");
    assert_eq!(sleep("suspend"), Ok(()));
    tool("systemctl", "exit 1");
    assert!(sleep("hibernate").unwrap_err().is_some_and(|h| h.update));
    assert!(calls().contains("\nsystemctl suspend\n") && calls().contains("\nsystemctl hibernate\n"));

    // nothing holds; a logind that refuses to answer; one that answers too late, with a child that keeps the pipe open
    tool("busctl", "echo 'a(ssssuu) 0'");
    assert_eq!(ask(What::Shutdown), Some(vec![]));
    assert_eq!(sleep("suspend"), Err(None));
    tool("busctl", "exit 1");
    assert_eq!(ask(What::Shutdown), None);
    tool("busctl", "/usr/bin/sleep 20");
    let start = Instant::now();
    assert_eq!(ask(What::Shutdown), None);
    assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());

    // the log: none, and one whose last update broke off after more lines than are read
    assert!(!update_broke_off());
    let old = "[2026-12-22T18:00:01+0000] [ALPM] transaction completed\n".repeat(30_000);
    std::fs::write(dir.join("pacman.log"), format!("{old}[2026-12-22T19:00:01+0000] [ALPM] transaction started\n")).unwrap();
    assert!(update_broke_off());
    std::fs::remove_dir_all(&dir).unwrap();
}
