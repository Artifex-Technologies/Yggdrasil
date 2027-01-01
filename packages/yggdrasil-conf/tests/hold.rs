//! `hold` against a made-up logind: a stand-in for `busctl` that prints a list (as busctl 262 does), waits, or is not there.
//! One test, because it sets this program's PATH; nothing here asks the computer's own logind.

use std::process::Command;
use std::time::{Duration, Instant};

use yggdrasil_conf::hold::{ask, ask_for, leave_the_unit, note, only_suspend, power_button, refused, sleep, Answer, Hold, Note, What};

/// The first of what holds.
fn held(answer: Answer) -> Hold {
    match answer {
        Answer::Held(mut h) => h.remove(0),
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
    std::env::set_var("YGGDRASIL_HOLD_NOTE", dir.join("note.json"));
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
    assert_eq!(held(ask(What::Shutdown)).says(), "Updates in progress. 61 of 290 are done.");
    assert_eq!(
        calls(),
        "busctl --system call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager ListInhibitors\n"
    );
    std::fs::write(dir.join("state.json"), [0xff, b'{', 0]).unwrap();
    assert_eq!(held(ask(What::Sleep)).says(), "Updates in progress.");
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
    assert_eq!(sleep("hibernate").unwrap_err(), "Updates in progress.");
    assert!(calls().contains("\nsystemctl suspend\n") && calls().contains("\nsystemctl hibernate\n"));

    // nothing holds; a logind that refuses to answer; one that answers too late, with a child that keeps the pipe open
    tool("busctl", "echo 'a(ssssuu) 0'");
    assert_eq!(ask(What::Shutdown), Answer::Free);
    assert_eq!(sleep("suspend").unwrap_err(), "The system refused it.");
    tool("busctl", "exit 1");
    assert_eq!(ask(What::Shutdown), Answer::Silent);
    assert_eq!(sleep("suspend").unwrap_err(), "The system does not answer.");
    // text that is no list, or not a whole one, is no answer either
    for odd in ["", "Failed", r#"a(ssssuu) 1 "shutdown:sleep" "Software up"#] {
        tool("busctl", &format!("echo '{odd}'"));
        assert_eq!(ask(What::Shutdown), Answer::Silent, "{odd}");
    }
    tool("busctl", "/usr/bin/sleep 20");
    let start = Instant::now();
    assert_eq!(ask(What::Shutdown), Answer::Silent);
    assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());

    // an update that left something to repair: said whenever nothing holds, also to who has seen no update, with the words of the
    // note (as serde_json writes them, one of them with every package of a computer)
    let packages = (0..20_000).map(|n| format!("\"package-{n}\"")).collect::<Vec<_>>().join(",");
    let words = r#""title":"An update was cut short","text":"Do not switch \"it\" off.","command":"run0 labyrinth-package-hold repair""#;
    let file = dir.join("note.json");
    std::fs::write(&file, format!("{{\"packages\":[{packages}],{words}}}\n")).unwrap();
    let left = |title: &str, text: &str, command: &str| Note { title: title.into(), text: text.into(), command: command.into() };
    let good = left("An update was cut short", "Do not switch \"it\" off.", "run0 labyrinth-package-hold repair");
    assert_eq!((ask(What::Shutdown), note()), (Answer::Silent, Some(good.clone())), "logind's silence is not the end of an update");
    tool("busctl", "echo 'a(ssssuu) 0'");
    assert_eq!(ask(What::Shutdown), Answer::Broken(good.clone()));
    // it is no reason of logind's
    assert_eq!((refused(What::Shutdown), sleep("hibernate")), ("The system refused it.".into(), Err("The system refused it.".into())));
    // its repair, and any other program: they come first, and one that does not matter to who asks hides nothing
    tool("busctl", r#"echo 'a(ssssuu) 1 "shutdown:sleep" "Software update" "x" "block" 0 5'"#);
    assert!(held(ask(What::Shutdown)).update);
    assert_eq!(ask_for(What::Shutdown, |h| !h.update), Answer::Broken(good));

    // what sleeps by itself only suspends then, a computer without a battery too; not when the battery is about to end it anyway
    let bat = dir.join("sys/class/power_supply/BAT0");
    assert!(only_suspend(&dir).is_some());
    std::fs::create_dir_all(&bat).unwrap();
    for (name, value) in [("type", "Battery"), ("status", "Discharging"), ("capacity", "6")] {
        std::fs::write(bat.join(name), format!("{value}\n")).unwrap();
    }
    assert!(only_suspend(&dir).is_some());
    std::fs::write(bat.join("capacity"), "5\n").unwrap();
    assert_eq!(only_suspend(&dir), None);

    // one that cannot be read is there all the same, in words of our own; so is a folder, and a link to a device or to nothing
    tool("busctl", "echo 'a(ssssuu) 0'");
    let unread = left(
        "This computer may not start again",
        "The last update left something to repair, and the note that says what cannot be read.",
        "",
    );
    for odd in ["", "\n", "null", "{}", r#"{"title":"x"}"#, &format!("{{{words}")] {
        std::fs::write(&file, odd).unwrap();
        assert_eq!(ask(What::Shutdown), Answer::Broken(unread.clone()), "{odd}");
    }
    std::fs::write(&file, format!("{{{words}{}}}", " ".repeat(2 << 20))).unwrap();
    assert_eq!(note(), Some(unread.clone()), "too long");
    std::fs::write(&file, [b'{', 0xff, b'}']).unwrap();
    assert_eq!(note(), Some(unread.clone()), "no text");
    std::fs::remove_file(&file).unwrap();
    for target in ["/dev/zero", "/nowhere"] {
        std::os::unix::fs::symlink(target, &file).unwrap();
        assert_eq!(note(), Some(unread.clone()), "{target}");
        std::fs::remove_file(&file).unwrap();
    }
    assert!(Command::new("/usr/bin/mkfifo").arg(&file).status().unwrap().success());
    assert_eq!(note(), Some(unread.clone()), "a pipe nobody writes to");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(note(), Some(unread));
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(bat.join("capacity"), "60\n").unwrap();
    assert_eq!((ask(What::Shutdown), only_suspend(&dir)), (Answer::Free, None));

    // the computer's power button: of use only while something holds the shutdown, logind is to switch off or restart with it, and
    // no other program has taken it over
    let update = r#""shutdown:sleep" "Software update" "x" "block" 0 5"#;
    let taken = r#""handle-power-key" "Another desktop" "x" "block" 1000 6"#;
    let button = |list: String, set: &str| {
        tool("busctl", &format!("case \"$*\" in\n*' ListInhibitors') echo '{list}' ;;\n*' HandlePowerKey') {set} ;;\nesac"));
        power_button().map(|(verb, held)| (verb, held.len(), held[0].update))
    };
    let one = format!("a(ssssuu) 1 {update}");
    assert_eq!(button(one.clone(), "echo 's \"poweroff\"'"), Some(("poweroff", 1, true)));
    assert_eq!(button(one.clone(), "echo 's \"reboot\"'"), Some(("reboot", 1, true)));
    for set in ["echo 's \"suspend\"'", "echo 's \"ignore\"'", "echo 'u 1'", "echo", "exit 1"] {
        assert_eq!(button(one.clone(), set), None, "{set}");
    }
    for list in ["a(ssssuu) 0".to_string(), "a(ssssuu) 1".into(), String::new(), format!("a(ssssuu) 2 {update} {taken}")] {
        assert_eq!(button(list.clone(), "echo 's \"poweroff\"'"), None, "{list}");
    }

    // this process as a unit of its own, which ends with the session; a user manager that does not answer is not waited for long
    leave_the_unit();
    let me = std::process::id();
    let asked = format!(
        "busctl --user call org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.systemd1.Manager StartTransientUnit \
         ssa(sv)a(sa(sv)) yggdrasil-logout-{me}.scope fail 3 PIDs au 1 {me} PartOf as 1 graphical-session.target \
         CollectMode s inactive-or-failed 0\n"
    );
    assert!(calls().ends_with(&asked), "{}", calls());
    tool("busctl", "/usr/bin/sleep 20");
    let start = Instant::now();
    leave_the_unit();
    assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());

    // a file of root's where the note is looked for, when this account is not root: not the note
    std::env::set_var("YGGDRASIL_HOLD_NOTE", "/etc/passwd");
    // SAFETY: geteuid cannot fail
    assert_eq!(note().is_some(), unsafe { libc::geteuid() } == 0);
    std::fs::remove_dir_all(&dir).unwrap();
}
