//! The sudo stand-in as a broker: the whole install is its child, and every request for administrator rights in it, whoever
//! makes it (the component command, yay under it), is made by the broker itself. polkit remembers a password for the one
//! program that asked, so the install asks once. pkexec is a stand-in that writes down who started it and with what.

use std::path::{Path, PathBuf};
use std::process::Command;

const SUDO: &str = env!("CARGO_BIN_EXE_agora-sudo");

fn world(tag: &str) -> PathBuf {
    let w = std::env::temp_dir().join(format!("agora-broker-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&w);
    std::fs::create_dir_all(w.join("bin")).unwrap();
    std::fs::create_dir_all(w.join("run")).unwrap();
    script(&w.join("bin/pkexec"), &format!("#!/bin/sh\necho \"$PPID|$*\" >> {}/asked\nexit ${{PKEXEC_RC:-0}}\n", w.display()));
    w
}

fn script(path: &Path, text: &str) {
    let src = path.with_extension("text");
    std::fs::write(&src, text).unwrap();
    assert!(Command::new("install").args(["-m", "755"]).arg(&src).arg(path).status().unwrap().success());
    let _ = std::fs::remove_file(&src);
}

fn run(w: &Path, args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
    let mut c = Command::new(SUDO);
    c.args(args)
        .env("PATH", format!("{}/bin:/usr/bin:/bin", w.display()))
        .env("XDG_RUNTIME_DIR", w.join("run"))
        .env("WORLD", w)
        .env("SUDO", SUDO)
        .env_remove("AGORA_CANCEL_FILE")
        .env_remove("AGORA_SUDO_BROKER");
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn asked(w: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(w.join("asked")).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('|')).map(|(p, a)| (p.to_string(), a.to_string())).collect()
}

#[test]
fn every_request_in_an_install_is_made_by_the_broker() {
    let w = world("one");
    // the "component command": asks itself, then starts a "yay" that asks twice, as the Razer install did
    script(
        &w.join("bin/os-apps"),
        "#!/bin/sh\necho $$ > $WORLD/apps-pid\n\"$SUDO\" pacman -S --needed base-devel || exit 1\n\
         sh -c 'echo $$ > $WORLD/yay-pid; \"$SUDO\" pacman -U -- /tmp/a.pkg.tar.zst && \"$SUDO\" pacman -D --asexplicit -- a' || exit 1\n\
         \"$SUDO\" systemctl enable x.service\nexit 7\n",
    );
    let o = run(&w, &["--broker", "--", w.join("bin/os-apps").to_str().unwrap(), "install", "razer"], &[]);
    assert_eq!(o.status.code(), Some(7), "the install's own exit code: {}", String::from_utf8_lossy(&o.stderr));
    let a = asked(&w);
    assert_eq!(a.len(), 4, "{a:?}");
    let askers: std::collections::BTreeSet<&str> = a.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(askers.len(), 1, "one program asked for all of them: {a:?}");
    let apps = std::fs::read_to_string(w.join("apps-pid")).unwrap();
    let yay = std::fs::read_to_string(w.join("yay-pid")).unwrap();
    assert!(!askers.contains(apps.trim()) && !askers.contains(yay.trim()), "and it is neither the command nor its yay");
    assert!(a[0].1.starts_with("/usr/lib/agora/pkg-root ") && a[0].1.ends_with(" pacman -S --needed base-devel"), "{}", a[0].1);
    assert!(a[1].1.ends_with(" pacman -U -- /tmp/a.pkg.tar.zst"), "{}", a[1].1);
    assert_eq!(a[3].1, "systemctl enable x.service", "anything else as before, from the broker all the same");
    // nothing is left in the runtime folder
    let left: Vec<_> = std::fs::read_dir(w.join("run/agora")).map(|d| d.flatten().collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn a_requests_own_exit_code_goes_back_to_who_asked() {
    let w = world("code");
    script(
        &w.join("bin/os-apps"),
        "#!/bin/sh\n\"$SUDO\" pacman -S x\necho \"got $?\" > $WORLD/got\n\"$SUDO\" -v\necho \"validate $?\" >> $WORLD/got\n",
    );
    let o = run(&w, &["--broker", "--", w.join("bin/os-apps").to_str().unwrap()], &[("PKEXEC_RC", "126")]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        std::fs::read_to_string(w.join("got")).unwrap(),
        "got 126\nvalidate 0\n",
        "a dismissed password box is 126; sudo -v asks nothing"
    );
    assert_eq!(asked(&w).len(), 1);
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn a_program_outside_the_install_gets_nothing_from_the_broker() {
    let w = world("outside");
    // the command stays until told to go, so the broker is up while this test, which is not its child, asks
    script(&w.join("bin/os-apps"), "#!/bin/sh\necho \"$AGORA_SUDO_BROKER\" > $WORLD/sock\nwhile [ ! -e $WORLD/go ]; do sleep 0.05; done\n");
    let tool = w.join("bin/os-apps");
    let (w2, tool2) = (w.clone(), tool.clone());
    let broker = std::thread::spawn(move || run(&w2, &["--broker", "--", tool2.to_str().unwrap()], &[]));
    let sock = loop {
        match std::fs::read_to_string(w.join("sock")) {
            Ok(s) if s.ends_with('\n') => break s.trim().to_string(),
            _ => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    let o = run(&w, &["pacman", "-S", "x"], &[("AGORA_SUDO_BROKER", &sock)]);
    assert_eq!(o.status.code(), Some(126), "refused: {}", String::from_utf8_lossy(&o.stderr));
    assert!(asked(&w).is_empty(), "and nothing was started for it");
    std::fs::write(w.join("go"), "").unwrap();
    assert_eq!(broker.join().unwrap().status.code(), Some(0));
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn without_a_broker_the_stand_in_asks_itself_as_before() {
    let w = world("plain");
    let o = run(&w, &["pacman", "-S", "x"], &[]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(asked(&w).len(), 1);
    // a broker that is gone (its socket's name left in the environment): asked directly, not lost
    let o = run(&w, &["pacman", "-S", "y"], &[("AGORA_SUDO_BROKER", w.join("run/gone.sock").to_str().unwrap())]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(asked(&w).len(), 2);
    assert_eq!(String::from_utf8_lossy(&run(&w, &["--can"], &[]).stdout).trim(), "broker", "what a caller of another package checks first");
    let _ = std::fs::remove_dir_all(&w);
}
