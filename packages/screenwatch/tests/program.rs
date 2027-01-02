//! The program itself, on a runtime folder of the test's own: a made-up note, a made-up control socket, and stand-ins for busctl
//! and notify-send, the only programs on the PATH. "The compositor" is a copy of `sleep` that has its name.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct World {
    dir: PathBuf,
    compositor: Child,
    watcher: Option<Child>,
    heard: Arc<Mutex<Vec<String>>>,
    /// what stands at the end of HDMI-A-1's line in `outputs`, and what `power` is answered
    word: Arc<Mutex<&'static str>>,
    power: Arc<Mutex<&'static str>>,
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("ygg-screenwatch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let calls = dir.join("calls");
        let busctl = format!(
            "case \"$*\" in\n*GetSessionByPID*) echo 'o \"/org/freedesktop/login1/session/_33\"';;\n*Active) echo 'b true';;\n\
             *PreparingForSleep) echo 'b false';;\n*) echo \"busctl $*\" >> '{}';;\nesac\n",
            calls.display()
        );
        // the notice's first button, at once
        let notify = format!(
            "echo \"notify-send $*\" >> '{0}/calls'\ncase \"$*\" in *-A*) if [ -e '{0}/waits' ]; then trap 'echo taken back >> {0}/calls; exit 1' INT; \
             while :; do /usr/bin/sleep 0.05; done; elif [ -e '{0}/again' ]; then case \"$*\" in *again=*) echo again;; *) echo later;; esac; \
             else echo restart; fi;; esac\n",
            dir.display()
        );
        // written by `install`: this process never holds a program open for writing, which a parallel test's start would inherit
        let install = |from: &str, to: &str| {
            assert!(Command::new("install").args(["-m", "755", from]).arg(dir.join("bin").join(to)).status().unwrap().success());
        };
        for (name, body) in [("busctl", busctl), ("notify-send", notify)] {
            let text = dir.join("text");
            std::fs::write(&text, format!("#!/bin/sh\n{body}")).unwrap();
            install(text.to_str().unwrap(), name);
        }
        install("/usr/bin/sleep", "yggdrasil-compositor");
        // (called `sleep`, for a sleep that is one of many programs in one file)
        let mut compositor = Command::new(dir.join("bin/yggdrasil-compositor"));
        std::os::unix::process::CommandExt::arg0(&mut compositor, "sleep");
        let compositor = compositor.arg("600").spawn().unwrap();
        let heard = Arc::new(Mutex::new(vec![]));
        let (word, power) = (Arc::new(Mutex::new("")), Arc::new(Mutex::new("ok\n")));
        let (words, answers) = (word.clone(), power.clone());
        let (listener, list) = (UnixListener::bind(dir.join("yggdrasil-compositor-wayland-9.ctl")).unwrap(), heard.clone());
        std::thread::spawn(move || {
            while let Ok((mut c, _)) = listener.accept() {
                let mut line = String::new();
                let _ = BufReader::new(&c).read_line(&mut line);
                let answer = match line.trim() {
                    "main" => "DP-1\nok\n".to_string(),
                    "locker" => "unlocked\nok\n".into(),
                    "outputs" => format!(
                        "DP-1 3440x1440 scale=1 at=0,0 logical=3440x1440\nHDMI-A-1 1920x1080 scale=1 at=3440,0 logical=1920x1080{}\n\
                         HDMI-A-2 1920x1080 scale=1 at=0,0 logical=1920x1080 copies=DP-1\nok\n",
                        words.lock().unwrap()
                    ),
                    "clients" => "7\teditor\tnotes.txt\t0,0\t400x300\t1\t-\tDP-1\t0\nok\n".into(),
                    l if l.starts_with("power ") => {
                        // (one that waits for the driver is longer about it than for a question)
                        std::thread::sleep(Duration::from_secs(3));
                        answers.lock().unwrap().to_string()
                    }
                    _ => "ok\n".into(),
                };
                list.lock().unwrap().push(line.trim().to_string());
                let _ = c.write_all(answer.as_bytes());
            }
        });
        World { dir, compositor, watcher: None, heard, word, power }
    }

    /// The compositor's note, as it writes it: beside its place and moved there.
    fn note(&self, screens: &str) {
        let new = self.dir.join("new");
        std::fs::write(&new, format!("pid\t{}\n{screens}", self.compositor.id())).unwrap();
        std::fs::rename(new, self.dir.join("yggdrasil-compositor-stuck")).unwrap();
    }

    fn program(&self, args: &[&str]) -> Command {
        // (tests that run behind a script's `&` have SIGINT ignored, and a shell sets no trap for it then)
        let mut c = Command::new("/usr/bin/env");
        c.args(["--default-signal=INT", env!("CARGO_BIN_EXE_yggdrasil-screenwatch")]);
        c.args(args).env_clear().env("PATH", self.dir.join("bin")).env("XDG_RUNTIME_DIR", &self.dir);
        c.env("XDG_STATE_HOME", self.dir.join("state")).env("WAYLAND_DISPLAY", "wayland-9").stdin(Stdio::null());
        c
    }

    fn watch(&mut self) {
        self.watcher = Some(self.program(&[]).stderr(Stdio::piped()).spawn().unwrap());
    }

    fn status(&self) -> String {
        String::from_utf8(self.program(&["status"]).output().unwrap().stdout).unwrap()
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default()
    }

    fn record(&self) -> String {
        std::fs::read_to_string(self.dir.join("state/yggdrasil/screenwatch")).unwrap_or_default()
    }

    fn until(&self, what: &str, is: impl Fn(&World) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !is(self) {
            assert!(Instant::now() < end, "{what} did not come; calls: {}; record: {}", self.calls(), self.record());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Ends the watcher and gives what it wrote to the journal.
    fn journal(&mut self) -> String {
        let mut w = self.watcher.take().unwrap();
        let _ = w.kill();
        let mut text = String::new();
        w.stderr.take().unwrap().read_to_string(&mut text).unwrap();
        let _ = w.wait();
        text
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for c in self.watcher.iter_mut().chain([&mut self.compositor]) {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_frozen_screen_is_written_down_told_and_comes_back() {
    let mut w = World::new("whole");
    w.watch();
    w.note("HDMI-A-1\t40.0\n");
    w.until("the restart", |w| w.calls().contains("org.yggdrasil.Panel Restart"));
    assert!(w.record().contains("screen = HDMI-A-1\nwindow = notes.txt\n"), "{}", w.record());
    assert!(w.calls().contains("A screen is frozen The screen HDMI-A-1 is frozen because the graphics driver"), "{}", w.calls());
    let status = w.status();
    assert!(status.contains("HDMI-A-1: no new frame for ") && status.contains("DP-1: no known problems"), "{status}");
    assert!(status.contains("last seen frozen at") && status.contains("Open at") && status.contains("systemctl reboot"), "{status}");
    assert!(status.contains("`yggdrasil-compositor ctl power HDMI-A-1 off`"), "{status}");

    std::fs::remove_file(w.dir.join("yggdrasil-compositor-stuck")).unwrap();
    w.until("its end", |w| w.record().contains("end = back"));
    let status = w.status();
    assert!(
        status.contains("HDMI-A-1: no known problems") && status.contains("it recovered.") && !status.contains("systemctl"),
        "{status}"
    );
    // nothing but questions went to the compositor
    let heard = w.heard.lock().unwrap().clone();
    assert!(heard.iter().all(|c| ["main", "locker", "clients", "outputs"].contains(&c.as_str())), "{heard:?}");
    let journal = w.journal();
    assert!(journal.contains("The screen HDMI-A-1 stands still for ") && journal.contains("shows frames again after"), "{journal}");
}

/// What the compositor was told to do with its screens.
fn powers(w: &World) -> Vec<String> {
    w.heard.lock().unwrap().iter().filter(|c| c.starts_with("power")).cloned().collect()
}

#[test]
fn the_button_turns_that_one_screen_off_and_on_once() {
    let mut w = World::new("again");
    std::fs::write(w.dir.join("again"), "").unwrap();
    *w.word.lock().unwrap() = " again";
    w.watch();
    w.note("HDMI-A-1\t40.0\n");
    w.until("the press", |w| !powers(w).is_empty());
    assert!(w.calls().contains("-A again=Turn off and on -A restart=Restart -A later=Not now A screen is frozen"), "{}", w.calls());
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(w.calls().matches("notify-send").count(), 1, "a late answer is none: {}", w.calls());
    // (HDMI carries the screen's sound, which the driver stops meanwhile)
    assert!(w.calls().contains("for a minute and its sound cuts out. Save your work before you restart."), "{}", w.calls());
    let status = w.status();
    assert!(status.contains("run `yggdrasil-compositor ctl power HDMI-A-1 again`. Everything"), "{status}");
    std::fs::remove_file(w.dir.join("yggdrasil-compositor-stuck")).unwrap();
    w.until("its end", |w| w.record().contains("end = back"));
    assert_eq!(powers(&w), ["power HDMI-A-1 again"]);
    assert!(!w.calls().contains("Restart\n"), "{}", w.calls());
    let journal = w.journal();
    assert!(journal.contains("HDMI-A-1: to be turned off and on"), "{journal}");
}

#[test]
fn a_screen_that_the_compositor_does_not_turn_off_gets_a_notice_that_says_so() {
    let mut w = World::new("refused");
    std::fs::write(w.dir.join("again"), "").unwrap();
    *w.word.lock().unwrap() = " again";
    *w.power.lock().unwrap() = "error: HDMI-A-1 is being recorded or streamed\n";
    w.watch();
    w.note("HDMI-A-1\t40.0\n");
    w.until("the second notice", |w| w.calls().contains("couldn't be turned off and on because it's being recorded or streamed. Save"));
    let calls = w.calls();
    assert_eq!((calls.matches("notify-send").count(), calls.matches("again=").count(), powers(&w).len()), (2, 1, 1), "{calls}");
    let journal = w.journal();
    assert!(journal.contains("HDMI-A-1: HDMI-A-1 is being recorded or streamed"), "{journal}");
}

#[test]
fn a_screen_without_the_word_gets_no_button_and_unasked_nothing_is_turned_off() {
    for word in ["", " again"] {
        let mut w = World::new(if word.is_empty() { "wordless" } else { "unasked" });
        *w.word.lock().unwrap() = word;
        std::fs::write(w.dir.join("waits"), "").unwrap();
        w.watch();
        w.note("HDMI-A-1\t40.0\n");
        w.until("the notice", |w| w.calls().contains("A screen is frozen"));
        assert_eq!(w.calls().contains("again="), !word.is_empty(), "{}", w.calls());
        std::thread::sleep(Duration::from_millis(1500));
        assert!(powers(&w).is_empty(), "{:?}", powers(&w));
    }
}

#[test]
fn a_notice_nobody_answered_goes_when_the_screen_is_back() {
    let mut w = World::new("taken");
    std::fs::write(w.dir.join("waits"), "").unwrap();
    w.watch();
    w.note("HDMI-A-1\t40.0\n");
    w.until("the notice", |w| w.calls().contains("A screen is frozen"));
    std::fs::remove_file(w.dir.join("yggdrasil-compositor-stuck")).unwrap();
    w.until("its end", |w| w.calls().contains("taken back"));
    assert!(!w.calls().contains("Restart\n") && w.record().contains("end = back"), "{}\n{}", w.calls(), w.record());
}

#[test]
fn the_next_sign_in_tells_of_a_freeze_and_of_nothing_else() {
    let mut w = World::new("next");
    // a compositor that ended with its session: an ordinary crash, with a leftover note
    std::fs::write(w.dir.join("yggdrasil-compositor-stuck"), "pid\t4000000\nHDMI-A-1\t40.0\n").unwrap();
    w.watch();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((w.calls().as_str(), w.record().as_str()), ("", ""));
    let journal = w.journal();
    assert_eq!(journal, "");
    // a freeze, and then the computer was switched off at its button
    std::fs::create_dir_all(w.dir.join("state/yggdrasil")).unwrap();
    let before = "since = 1798700000\nlast = 1798700060\nboot = before\npid = 1\nend = open\ntold = false\nasked = 0\nscreen = DP-1\n";
    std::fs::write(w.dir.join("state/yggdrasil/screenwatch"), before).unwrap();
    w.watch();
    w.until("the notice", |w| w.record().contains("told = true"));
    assert!(w.calls().contains("The screen DP-1 froze on ") && w.calls().contains("Safe Mode"), "{}", w.calls());
    w.journal();
    w.watch();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(w.calls().matches("notify-send").count(), 1, "told once");
}

#[test]
fn a_copy_is_set_up_again_with_the_screen_it_shows() {
    let w = World::new("copy");
    w.note("HDMI-A-2\t40.0\n");
    let status = w.status();
    assert!(status.contains("HDMI-A-2: no new frame") && status.contains("`yggdrasil-compositor ctl power DP-1 off`"), "{status}");
}

#[test]
fn status_without_a_desktop_or_an_answer() {
    let w = World::new("none");
    std::fs::remove_file(w.dir.join("yggdrasil-compositor-wayland-9.ctl")).unwrap();
    assert_eq!(w.status(), "No desktop is running.\n");
    let quiet = UnixListener::bind(w.dir.join("yggdrasil-compositor-wayland-9.ctl")).unwrap();
    assert_eq!(w.status(), "The desktop isn't responding, so the state of its screens isn't known.\n");
    drop(quiet);
    assert_eq!(w.program(&["end"]).stderr(Stdio::null()).status().unwrap().code(), Some(2));
}
