//! `hold` against a made-up logind: a stand-in for `busctl` that prints a list (as busctl 262 does), waits, or is not there.
//! One test, because it sets this program's PATH; nothing here asks the computer's own logind.

use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use yggdrasil_conf::hold::{ask, ask_for, sleep, update_broke_off, Answer, Hold, What};

fn held(answer: Answer) -> Hold {
    match answer {
        Answer::Held(h) => h,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_made_up_logind_is_asked_and_a_silent_one_is_not_waited_for() {
    let dir = std::env::temp_dir().join(format!("yggdrasil-hold-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::env::set_var("PATH", dir.join("bin"));
    std::env::set_var("YGGDRASIL_HOLD_PROGRESS", dir.join("state.json"));
    std::env::set_var("YGGDRASIL_HOLD_LOG", dir.join("pacman.log"));
    std::env::set_var("YGGDRASIL_HOLD_LOCK", dir.join("db.lck"));
    let tool = |name: &str, body: &str| {
        let p = dir.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho \"{name} $*\" >> {}/calls\n{body}\n", dir.display())).unwrap();
        assert!(Command::new("/usr/bin/chmod").arg("755").arg(&p).status().unwrap().success());
    };
    let calls = || std::fs::read_to_string(dir.join("calls")).unwrap_or_default();

    // no busctl at all: not known, within a moment, and that is not "nothing holds"
    let start = Instant::now();
    assert_eq!(ask(What::Shutdown), Answer::Silent);
    assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());

    // an update, how far it is, and the same with a damaged file, a folder and no file in the progress file's place
    tool("busctl", r#"echo 'a(ssssuu) 1 "shutdown:sleep" "Software update" "Programs are being updated" "block" 0 5'"#);
    std::fs::write(dir.join("state.json"), r#"{"packages":290,"done":61}"#).unwrap();
    assert_eq!(held(ask(What::Shutdown)).says(), "Programs are being updated. 61 of 290 are done.");
    assert_eq!(
        calls(),
        "busctl --system call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager ListInhibitors\n"
    );
    std::fs::write(dir.join("state.json"), [0xff, b'{', 0]).unwrap();
    assert_eq!(held(ask(What::Sleep)).says(), "Programs are being updated.");
    std::fs::write(dir.join("state.json"), format!("{{\"packages\":290,\"done\":61{}}}", " ".repeat(100_000))).unwrap();
    assert_eq!(held(ask(What::Shutdown)).far, None, "longer than a bar item's file may be");
    std::fs::remove_file(dir.join("state.json")).unwrap();
    std::fs::create_dir(dir.join("state.json")).unwrap();
    assert_eq!(held(ask(What::Shutdown)).far, None);

    // what does not matter to who asks is passed over
    assert_eq!(ask_for(What::Shutdown, |h| !h.update), Answer::Free);

    // a list of several MiB (logind takes long reasons from any program), written as busctl does, and the update at its end
    let long = format!("\"shutdown\" \"Backup\" \"{}\" \"block\" 1000 9 ", "x".repeat(100_000)).repeat(50);
    let list = format!("a(ssssuu) 51 {long}\"shutdown:sleep\" \"Software update\" \"x\" \"block\" 0 5\n");
    std::fs::write(dir.join("list"), list).unwrap();
    tool("busctl", &format!("exec /usr/bin/cat {}/list", dir.display()));
    assert!(held(ask(What::Shutdown)).update);

    // sleep: done, or refused with the reason
    tool("systemctl", "");
    assert_eq!(sleep("suspend"), Ok(()));
    tool("systemctl", "exit 1");
    assert_eq!(sleep("hibernate").unwrap_err().why(), "Programs are being updated.");
    assert!(calls().contains("\nsystemctl suspend\n") && calls().contains("\nsystemctl hibernate\n"));

    // nothing holds; a logind that refuses to answer; one that answers too late, with a child that keeps the pipe open
    tool("busctl", "echo 'a(ssssuu) 0'");
    assert_eq!(ask(What::Shutdown), Answer::Free);
    assert_eq!(sleep("suspend").unwrap_err().why(), "The system refused it.");
    tool("busctl", "exit 1");
    assert_eq!(ask(What::Shutdown), Answer::Silent);
    assert_eq!(sleep("suspend").unwrap_err().why(), "The system does not answer.");
    tool("busctl", "/usr/bin/sleep 20");
    let start = Instant::now();
    assert_eq!(ask(What::Shutdown), Answer::Silent);
    assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());

    // the log: none, and one whose last update broke off after more lines than are read
    let now = SystemTime::now();
    assert!(!update_broke_off(now));
    let old = "[2026-12-22T18:00:01+0000] [ALPM] transaction completed\n".repeat(30_000);
    std::fs::write(dir.join("pacman.log"), &old).unwrap();
    assert!(!update_broke_off(now));
    std::fs::write(dir.join("pacman.log"), format!("{old}[2026-12-22T19:00:01+0000] [ALPM] transaction started\n")).unwrap();
    assert!(update_broke_off(now));

    // the lock of a pacman that was killed after its last package, and one made since the update was last seen: another pacman's
    std::fs::write(dir.join("pacman.log"), &old).unwrap();
    std::fs::write(dir.join("db.lck"), "").unwrap();
    assert!(update_broke_off(SystemTime::now() + Duration::from_secs(1)));
    assert!(!update_broke_off(now));
    std::fs::remove_dir_all(&dir).unwrap();
}
