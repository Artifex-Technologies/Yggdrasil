//! yggdrasil-logout and a compositor that does not answer, has ended, or answers what cannot be read: a made-up one on a control
//! socket of the test's own. (With the real compositor: packages/compositor/tests/apps.rs and hold.rs.)
//!
//! systemd-cat, notify-send, loginctl, systemctl, busctl and pkexec are stand-ins, and the only programs on the PATH.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const NOTES: &str = "7\teditor\tnotes.txt\t0,0\t400x300\t1\t-\tDP-1\t0\n";

/// What the made-up compositor does with a command.
enum Does {
    Says(String),
    /// Keeps the connection and says nothing.
    Nothing,
    /// Is gone, with its socket's file left there (as after a crash).
    Dies,
    /// Is gone, with its socket's file.
    Ends,
}

fn says(lines: &str) -> Does {
    Does::Says(format!("{lines}ok\n"))
}

struct World {
    dir: PathBuf,
    heard: Receiver<String>,
    /// A Wayland socket that stays when the control socket goes.
    _wayland: Option<UnixListener>,
}

impl World {
    /// `does`: what the compositor does with each command, and how many of that kind came before it.
    fn new(name: &str, mut does: impl FnMut(&str, usize) -> Does + Send + 'static) -> World {
        let dir = std::env::temp_dir().join(format!("ygg-logout-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        for t in ["systemd-cat", "notify-send", "loginctl", "systemctl", "busctl", "pkexec"] {
            let p = dir.join("bin").join(t);
            // (busctl: logind, with nothing that holds the shutdown)
            let mut body = match t {
                "busctl" => "echo 'a(ssssuu) 0'\n".to_string(),
                _ => format!("l={t}; for a in \"$@\"; do l=\"$l [$a]\"; done; echo \"$l\" >> '{}/calls'\n", dir.display()),
            };
            if t == "pkexec" {
                // (its last word is `list` or `cancel`; a test may have a file for what it does then)
                body += &format!("[ ! -e '{0}/'$3 ] || . '{0}/'$3\n", dir.display());
            }
            // written by `install`: this process never holds it open for writing, which a parallel test's start would inherit
            let text = dir.join("text");
            std::fs::write(&text, format!("#!/bin/sh\n{body}")).unwrap();
            assert!(Command::new("install").args(["-m", "755"]).args([&text, &p]).status().unwrap().success());
        }
        let (ctl, display) = (dir.join("yggdrasil-compositor-wayland-9.ctl"), dir.join("wayland-9"));
        let listener = UnixListener::bind(&ctl).unwrap();
        let wayland = UnixListener::bind(&display).unwrap();
        let (tell, heard): (Sender<String>, _) = channel();
        std::thread::spawn(move || {
            // (it goes when this thread does)
            let _wayland = wayland;
            let mut before: Vec<String> = vec![];
            let mut kept: Vec<UnixStream> = vec![];
            while let Ok((mut c, _)) = listener.accept() {
                let mut line = String::new();
                let _ = BufReader::new(&c).read_line(&mut line);
                let line = line.trim().to_string();
                let word = line.split(' ').next().unwrap().to_string();
                let n = before.iter().filter(|w| **w == word).count();
                before.push(word);
                let _ = tell.send(line.clone());
                match does(&line, n) {
                    Does::Says(answer) => drop(c.write_all(answer.as_bytes())),
                    Does::Nothing => kept.push(c),
                    Does::Dies => return,
                    Does::Ends => return [&ctl, &display].iter().for_each(|p| std::fs::remove_file(p).unwrap()),
                }
            }
        });
        World { dir, heard, _wayland: None }
    }

    /// It ends before it is asked anything.
    fn end(&self) {
        drop(UnixStream::connect(self.dir.join("yggdrasil-compositor-wayland-9.ctl")).unwrap());
        while self.dir.join("wayland-9").exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// One whose control socket is gone while the compositor runs on.
    fn without_control(name: &str) -> World {
        let mut w = World::new(name, |_, _| Does::Ends);
        w.end();
        w._wayland = Some(UnixListener::bind(w.dir.join("wayland-9")).unwrap());
        w
    }

    /// What the operating system's program for a start of a restore point does when it is asked `word`, in the shell's words.
    fn once(&self, word: &str, does: &str) {
        std::fs::write(self.dir.join(word), does).unwrap();
    }

    /// Runs `yggdrasil-logout VERB` to its end: its exit code, and the programs it ran.
    fn run(&self, verb: &str) -> (Option<i32>, String) {
        self.end_of(self.start(verb, &[]))
    }

    fn start(&self, verb: &str, more: &[(&str, &str)]) -> Child {
        Command::new(env!("CARGO_BIN_EXE_yggdrasil-logout"))
            .env_clear()
            .env("PATH", self.dir.join("bin"))
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", "wayland-9")
            .env("YGGDRASIL_HOLD_NOTE", self.dir.join("no-note"))
            .env("YGGDRASIL_START_ONCE", "/usr/bin/os-start-once")
            .envs(more.iter().copied())
            .arg(verb)
            .stdin(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn end_of(&self, mut child: Child) -> (Option<i32>, String) {
        let until = Instant::now() + Duration::from_secs(90);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > until {
                let _ = child.kill();
                panic!("yggdrasil-logout does not end; it ran: {}", self.calls());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (child.wait().unwrap().code(), self.calls())
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default()
    }

    /// The commands the compositor got.
    fn heard(&self) -> Vec<String> {
        self.heard.try_iter().collect()
    }

    /// What the session's start is to do once the compositor has ended.
    fn after(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("yggdrasil-after-session")).ok()
    }

    /// Nothing was ended: the notice says why, and the screen locks.
    fn nothing_ended(&self, verb: &str) {
        let (code, calls) = self.run(verb);
        assert_eq!(code, Some(1), "{calls}");
        assert!(!self.heard().contains(&"exit".to_string()), "the compositor is not told to end");
        assert_eq!(self.after(), None);
        assert!(!calls.contains("every window closed") && !calls.contains("systemctl ["), "{calls}");
        assert!(
            calls.contains("[The desktop isn't responding, so your apps couldn't be checked for unsaved work. You're still signed in"),
            "{calls}"
        );
        assert!(!calls.contains("Still open"), "it does not say that a window is open: {calls}");
        assert!(calls.contains("loginctl [lock-session]"), "{calls}");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_compositor_that_never_answers_ends_nothing() {
    World::new("never", |_, _| Does::Nothing).nothing_ended("poweroff");
}

#[test]
fn one_that_falls_silent_while_the_windows_close_ends_nothing() {
    let w = World::new("closing", |c, n| match c {
        "clients" if n == 0 => says(NOTES),
        "clients" => Does::Nothing,
        _ => says(""),
    });
    w.nothing_ended("logout");
}

#[test]
fn an_answer_that_cannot_be_read_is_none() {
    // one readable window beside one that is not, words of another kind, an answer that breaks off, and none at all
    let half = format!("{NOTES}8\tplayer\n\nok\n");
    let answers = [("half", half.as_str()), ("words", "error: unknown command\n"), ("broken", "7\ted"), ("empty", "")];
    std::thread::scope(|s| {
        for (name, answer) in answers.map(|(n, a)| (n, a.to_string())) {
            s.spawn(move || World::new(name, move |_, _| Does::Says(answer.clone())).nothing_ended("reboot"));
        }
    });
}

#[test]
fn one_missed_answer_is_asked_for_again() {
    let w = World::new("again", |c, n| match (c, n) {
        ("clients", 0) => Does::Nothing,
        ("clients", 1) => says(NOTES),
        ("clients", 2) => Does::Nothing,
        _ => says(""),
    });
    let (code, calls) = w.run("poweroff");
    assert_eq!((code, calls.as_str()), (Some(0), "systemd-cat [-t] [yggdrasil-session] [echo] [poweroff: every window closed]\n"));
    let heard = w.heard();
    assert!(heard.contains(&"close 7".to_string()), "the window it told of later is asked to close: {heard:?}");
    assert_eq!(heard.last().map(String::as_str), Some("exit"));
    assert_eq!(w.after().as_deref(), Some("poweroff\n"));
}

#[test]
fn a_silence_after_the_windows_closed_leaves_the_end_to_the_compositor() {
    let w = World::new("exit", |c, _| if c == "exit" { Does::Nothing } else { says("") });
    let (code, calls) = w.run("poweroff");
    assert_eq!(code, Some(1));
    // every window had closed: it ends when it reads that, and the computer with it
    assert_eq!(w.after().as_deref(), Some("poweroff\n"));
    assert!(!calls.contains("systemctl ["), "{calls}");
}

#[test]
fn what_was_chosen_is_done_when_the_compositor_ends_by_itself() {
    // before it told of its windows, while they close, and right when it is to end; with its socket's file left there and without
    std::thread::scope(|s| {
        for (name, at, word) in [("before", 0, "clients"), ("while", 1, "clients"), ("last", 0, "exit")] {
            for leaves in [true, false] {
                s.spawn(move || {
                    let w = World::new(&format!("ended-{name}-{leaves}"), move |c, n| match c {
                        _ if c == word && n == at && leaves => Does::Dies,
                        _ if c == word && n == at => Does::Ends,
                        "clients" if word == "clients" => says(NOTES),
                        _ => says(""),
                    });
                    let (_, calls) = w.run("poweroff");
                    // the session's start does it: this program ends with the panel
                    assert_eq!(w.after().as_deref(), Some("poweroff\n"), "{name} {leaves}: {calls}");
                    assert!(!calls.contains("systemctl [") && !calls.contains("notify-send"), "{name} {leaves}: {calls}");
                });
            }
        }
    });
}

#[test]
fn a_session_that_goes_on_has_no_order_waiting() {
    // not even while the windows close: this program may end with the panel in between
    let (tell, seen) = channel();
    let order = std::env::temp_dir().join(format!("ygg-logout-{}-stays/yggdrasil-after-session", std::process::id()));
    let w = World::new("stays", move |c, _| {
        let _ = tell.send(order.exists());
        says(if c == "clients" { NOTES } else { "" })
    });
    let (code, calls) = w.run("reboot");
    assert_eq!(code, Some(1));
    assert!(seen.try_iter().all(|there| !there));
    assert_eq!(w.heard().iter().filter(|c| *c == "close 7").count(), 1, "asked once");
    assert!(calls.contains("[Couldn't restart] [Still open: notes.txt"), "{calls}");
    assert_eq!(w.after(), None);
}

#[test]
fn a_call_that_was_overtaken_leaves_the_newer_ones_order_and_says_nothing() {
    // the newer call comes while the older one waits for its last answer
    let dir = std::env::temp_dir().join(format!("ygg-logout-{}-overtaken", std::process::id()));
    let mut start = None::<Instant>;
    let w = World::new("overtaken", move |_, _| {
        if start.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(8100) {
            std::fs::write(dir.join("yggdrasil-logout.pid"), "1").unwrap();
            std::fs::write(dir.join("yggdrasil-after-session"), "poweroff\n").unwrap();
        }
        Does::Nothing
    });
    let (code, calls) = w.run("reboot");
    assert_eq!((code, w.after().as_deref()), (Some(1), Some("poweroff\n")), "{calls}");
    assert!(!calls.contains("notify-send") && !calls.contains("loginctl"), "{calls}");
}

#[test]
fn an_older_order_does_not_outlive_a_log_out() {
    let w = World::new("older", |_, _| says(""));
    std::fs::write(w.dir.join("yggdrasil-after-session"), "reboot\n").unwrap();
    assert_eq!(w.run("logout").0, Some(0));
    assert_eq!(w.after(), None);
}

#[test]
fn a_slow_compositor_with_many_windows_is_waited_for() {
    // about a second for each answer; the windows close when they are asked
    let mut open: Vec<u32> = (1..=11).collect();
    let w = World::new("slow", move |c, _| {
        std::thread::sleep(Duration::from_millis(1000));
        if let Some(n) = c.strip_prefix("close ") {
            open.retain(|w| w.to_string() != n);
        }
        if c == "clients" {
            says(&open.iter().map(|n| NOTES.replacen('7', &n.to_string(), 1)).collect::<String>())
        } else {
            says("")
        }
    });
    let (code, calls) = w.run("poweroff");
    assert_eq!((code, calls.contains("every window closed")), (Some(0), true), "{calls}");
}

#[test]
fn a_log_out_from_a_compositor_that_has_ended_ends_nothing_more() {
    let w = World::new("logout-ended", |_, _| Does::Dies);
    let (code, calls) = w.run("logout");
    assert_eq!(code, Some(0));
    assert!(!calls.contains("systemctl [") && !calls.contains("notify-send") && !calls.contains("loginctl"), "{calls}");
}

#[test]
fn without_its_desktop_it_ends_nothing() {
    // the control socket alone is gone (or it is another desktop), and all of it (this one's session is over; another may run)
    let some = World::without_control("other");
    let all = World::new("gone", |_, _| Does::Ends);
    all.end();
    for w in [some, all] {
        let (code, calls) = w.run("poweroff");
        assert_eq!((code, calls.as_str(), w.after()), (Some(1), "", None));
    }
}

/// Set for the restart that `reboot-once` starts.
const ONCE: (&str, &str) = ("YGGDRASIL_REBOOT_ONCE", "1");

const TAKEN_BACK: &str = "pkexec [--disable-internal-agent] [/usr/bin/os-start-once] [cancel]";

#[test]
fn a_restart_into_a_restore_point_is_a_restart_like_any() {
    let w = World::new("once", |_, _| says(""));
    let (code, calls) = w.run("reboot-once");
    assert_eq!((code, w.after().as_deref()), (Some(0), Some("reboot\n")), "{calls}");
    assert!(!calls.contains(TAKEN_BACK), "{calls}");
    assert!(w.dir.join("yggdrasil-start-once").exists(), "the session's start takes the choice back when the restart is refused");
}

#[test]
fn a_restart_into_a_restore_point_that_does_not_come_takes_the_choice_back() {
    // a window stays open, and the desktop is not there
    let stays = World::new("once-stays", |c, _| says(if c == "clients" { NOTES } else { "" }));
    let gone = World::without_control("once-gone");
    for w in [&stays, &gone] {
        let (code, calls) = w.run("reboot-once");
        assert_eq!((code, w.after()), (Some(1), None), "{calls}");
        assert_eq!(calls.matches(TAKEN_BACK).count(), 1, "{calls}");
        assert!(calls.contains("[no restart: the restore point for the next start was taken back]"), "{calls}");
        assert!(!w.dir.join("yggdrasil-start-once").exists());
    }
    // a restart that somebody calls off later leaves a choice alone that was made before
    let (code, calls) = stays.run("reboot");
    assert_eq!((code, calls.matches(TAKEN_BACK).count()), (Some(1), 1), "{calls}");
}

/// A second restore point was chosen while this call waited: its choice is the newer call's, whose number is in the mark.
#[test]
fn a_newer_restart_into_a_restore_point_keeps_its_choice() {
    let mark = |name: &str| std::env::temp_dir().join(format!("ygg-logout-{}-{name}/yggdrasil-start-once", std::process::id()));
    let newer = mark("once-newer");
    let w = World::new("once-newer", move |c, _| {
        if c == "clients" {
            std::fs::write(&newer, "1").unwrap();
        }
        says(if c == "clients" { NOTES } else { "" })
    });
    let (code, calls) = w.run("reboot-once");
    assert_eq!((code, calls.matches(TAKEN_BACK).count()), (Some(1), 0), "{calls}");
    assert_eq!(std::fs::read_to_string(mark("once-newer")).unwrap(), "1");
}

/// The mark of a newer one came while this call took its choice back.
#[test]
fn the_mark_goes_only_when_it_is_the_same_still() {
    let w = World::without_control("once-between");
    let mark = w.dir.join("yggdrasil-start-once");
    w.once("cancel", &format!("echo 1 > '{}'", mark.display()));
    assert_eq!(w.run("reboot-once").0, Some(1));
    assert_eq!(std::fs::read_to_string(&mark).unwrap(), "1\n");
}

/// Every process of a restart into a restore point was killed. The restart or the shutdown that somebody chooses later is one of the system
/// itself. (A shutdown past a hold ends the computer before the session's start can see to it.)
#[test]
fn a_later_restart_or_shutdown_takes_back_what_a_killed_one_left() {
    for verb in ["reboot", "poweroff"] {
        let w = World::new(&format!("once-lost-{verb}"), |_, _| says(""));
        let mark = w.dir.join("yggdrasil-start-once");
        for left in ["1", ""] {
            std::fs::write(&mark, left).unwrap();
            let _ = std::fs::remove_file(w.dir.join("calls"));
            let (code, calls) = w.run(verb);
            assert_eq!((code, w.after(), calls.matches(TAKEN_BACK).count()), (Some(0), Some(format!("{verb}\n")), 1), "{calls}");
            assert!(!mark.exists());
        }
    }
}

/// Restart is chosen while the restart into a restore point waits, which lives: this one is into the system itself, too.
#[test]
fn a_restart_in_place_of_one_into_a_restore_point_takes_the_choice_back() {
    let w = World::new("once-replaced", |c, n| if c == "clients" && n == 0 { Does::Nothing } else { says("") });
    let first = w.start("reboot-once", &[]);
    while w.heard.recv_timeout(Duration::from_secs(60)).unwrap() != "clients" {}
    let (code, calls) = w.run("reboot");
    assert_eq!((code, w.after().as_deref(), calls.matches(TAKEN_BACK).count()), (Some(0), Some("reboot\n"), 1), "{calls}");
    assert!(!w.dir.join("yggdrasil-start-once").exists());
    let (code, calls) = w.end_of(first);
    assert_eq!((code, w.after().as_deref(), calls.matches(TAKEN_BACK).count()), (Some(1), Some("reboot\n"), 1), "{calls}");
}

/// The session ends while the choice is taken back, and every process of this ends with it: the mark is there for the session's start. So it
/// is when the choice could not be taken back.
#[test]
fn the_mark_stays_until_the_choice_is_taken_back() {
    let w = World::without_control("once-cut");
    let (mark, hangs) = (w.dir.join("yggdrasil-start-once"), w.dir.join("hangs"));
    w.once("cancel", &format!("echo $$ > '{}'; exec /usr/bin/sleep 100", hangs.display()));
    let mut once = w.start("reboot-once", &[]);
    let until = Instant::now() + Duration::from_secs(60);
    let cancels = loop {
        match std::fs::read_to_string(&hangs).ok().filter(|t| t.ends_with('\n')) {
            Some(pid) => break pid.trim().to_string(),
            None => assert!(Instant::now() < until, "the choice is not taken back: {}", w.calls()),
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    once.kill().unwrap();
    once.wait().unwrap();
    assert!(Command::new("kill").args(["-9", &cancels]).status().unwrap().success());
    assert!(mark.exists());
    w.once("cancel", "exit 1");
    let (code, calls) = w.run("reboot-once");
    assert!(code == Some(1) && mark.exists() && calls.contains("the restore point for the next start stays chosen]"), "{calls}");
}

const LEFT: &str = "[Your computer wasn't restarted] [The restore point you chose is no longer in the boot menu because software was installed, updated, or removed.";

/// Packages were changed while the restart waited, and the restore point went out of the boot menu with that.
#[test]
fn a_restart_into_a_restore_point_that_has_left_the_menu_is_not_done() {
    let answer = |chosen: &str| format!("echo '{{\"points\":[9,7],\"why\":null,\"chosen\":{chosen},\"password\":false}}'");
    let w = World::new("once-left", |_, _| says(""));
    w.once("list", &answer("null"));
    let (code, calls) = w.run("reboot-once");
    assert_eq!((code, w.after(), calls.matches(TAKEN_BACK).count()), (Some(1), None, 1), "{calls}");
    assert!(calls.find(TAKEN_BACK) < calls.find(LEFT), "the notice comes when it is true in Settings as well: {calls}");
    assert!(calls.contains(LEFT) && !calls.contains("every window closed") && !calls.contains("lock-session"), "{calls}");
    assert_eq!(w.heard(), [""; 0], "no window is asked to close");
    // it is chosen still; the program gives no answer, and one that says nothing of it, and it fails after one; any other restart does not ask
    for does in [&answer("7"), "", "echo '{\"points\":[9,7]}'", &format!("{}; exit 1", answer("null"))] {
        w.once("list", does);
        let (code, calls) = w.run("reboot-once");
        assert_eq!((code, w.after().as_deref(), calls.matches(LEFT).count()), (Some(0), Some("reboot\n"), 1), "{does}: {calls}");
        std::fs::remove_file(w.dir.join("yggdrasil-after-session")).unwrap();
    }
    w.once("list", &answer("null"));
    let (code, calls) = w.run("reboot");
    assert_eq!((code, calls.matches(LEFT).count()), (Some(0), 1), "{calls}");
}

/// While the operating system writes its boot menu anew, the entry can be missing for a moment.
#[test]
fn a_restore_point_that_is_missing_for_a_moment_is_started_all_the_same() {
    let w = World::new("once-moment", |_, _| says(""));
    let first = w.dir.join("first");
    w.once(
        "list",
        &format!("c=7; [ -e '{0}' ] || {{ : > '{0}'; c=null; }}; echo \"{{\\\"points\\\":[7],\\\"chosen\\\":$c}}\"", first.display()),
    );
    let (code, calls) = w.run("reboot-once");
    assert_eq!((code, w.after().as_deref(), calls.contains(LEFT)), (Some(0), Some("reboot\n"), false), "{calls}");
    assert_eq!(calls.matches("[list]").count(), 2, "{calls}");
}

/// One that was taken back by hand while the restart waits has no mark any more, and the restart goes on as its box says.
#[test]
fn a_choice_taken_back_by_hand_leaves_a_restart() {
    let w = World::new("once-by-hand", |_, _| says(""));
    w.once("list", "echo '{\"points\":[7],\"why\":null,\"chosen\":null,\"password\":false}'");
    let (code, calls) = w.end_of(w.start("reboot", &[ONCE]));
    assert_eq!((code, w.after().as_deref(), calls.contains(LEFT)), (Some(0), Some("reboot\n"), false), "{calls}");
}

/// So it is when that happens while the program is asked.
#[test]
fn a_choice_taken_back_by_hand_in_the_last_moment_leaves_a_restart() {
    let w = World::new("once-by-hand-late", |_, _| says(""));
    let mark = w.dir.join("yggdrasil-start-once");
    w.once("list", &format!("/usr/bin/rm '{}'; echo '{{\"points\":[7],\"chosen\":null}}'", mark.display()));
    let (code, calls) = w.run("reboot-once");
    assert_eq!((code, w.after().as_deref(), calls.contains(LEFT)), (Some(0), Some("reboot\n"), false), "{calls}");
    assert!(!mark.exists());
}

/// A program that hangs does not keep an ordinary restart either: the choice stays, and so does the mark for the next one that looks.
#[test]
fn a_choice_that_is_not_taken_back_in_time_keeps_no_restart() {
    let w = World::new("once-cancel-hangs", |_, _| says(""));
    let (mark, hangs) = (w.dir.join("yggdrasil-start-once"), w.dir.join("hangs"));
    std::fs::write(&mark, "1").unwrap();
    w.once("cancel", &format!("echo $$ > '{}'; exec /usr/bin/sleep 100", hangs.display()));
    let (code, calls) = w.run("reboot");
    assert_eq!((code, w.after().as_deref(), mark.exists()), (Some(0), Some("reboot\n"), true), "{calls}");
    assert!(calls.contains("[reboot: the restore point for the next start stays chosen]"), "{calls}");
    let pid = std::fs::read_to_string(&hangs).unwrap();
    assert!(Command::new("kill").args(["-9", pid.trim()]).status().unwrap().success(), "it was not asked");
}

/// A program that does not come back with its answer does not keep the restart.
#[test]
fn an_answer_that_does_not_come_is_not_waited_for() {
    let w = World::new("once-silent", |_, _| says(""));
    let hangs = w.dir.join("hangs");
    w.once("list", &format!("echo $$ > '{}'; exec /usr/bin/sleep 100", hangs.display()));
    let (code, calls) = w.run("reboot-once");
    assert_eq!((code, w.after().as_deref()), (Some(0), Some("reboot\n")), "{calls}");
    let pid = std::fs::read_to_string(&hangs).unwrap();
    assert!(Command::new("kill").args(["-9", pid.trim()]).status().unwrap().success(), "it was not asked");
}

#[test]
fn a_restart_into_a_restore_point_that_is_killed_takes_the_choice_back() {
    let w = World::new("once-killed", |_, _| Does::Nothing);
    let file = w.dir.join("yggdrasil-logout.pid");
    let killed = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(20);
        // (the process that restarts writes its number there)
        let pid = loop {
            match std::fs::read_to_string(&file).ok().and_then(|t| t.split(' ').next()?.parse::<u32>().ok()) {
                Some(pid) => break pid,
                None => assert!(Instant::now() < until, "no restart began"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
    });
    let (code, calls) = w.run("reboot-once");
    killed.join().unwrap();
    assert_eq!((code, calls.matches(TAKEN_BACK).count()), (Some(1), 1), "{calls}");
}

/// Settings was started from a terminal, and that is one of the windows that close: its hang-up ends none of this.
#[test]
fn a_terminal_that_closes_does_not_end_the_restart() {
    let dir = std::env::temp_dir().join(format!("ygg-logout-{}-once-hangup", std::process::id()));
    let w = World::new("once-hangup", move |c, n| {
        if c == "clients" && n == 0 {
            for file in ["yggdrasil-start-once", "yggdrasil-logout.pid"] {
                let text = std::fs::read_to_string(dir.join(file)).unwrap();
                let pid = text.split(' ').next().unwrap().trim();
                assert!(Command::new("kill").args(["-HUP", pid]).status().unwrap().success());
            }
        }
        says("")
    });
    let (code, calls) = w.run("reboot-once");
    assert_eq!((code, w.after().as_deref(), calls.matches(TAKEN_BACK).count()), (Some(0), Some("reboot\n"), 0), "{calls}");
}

/// The runtime folder was full: the mark is there, and the number did not go into it. The restart that `once` started leaves it alone.
#[test]
fn a_mark_without_a_number_is_the_restart_s_own() {
    let w = World::new("once-empty", |_, _| says(""));
    let mark = w.dir.join("yggdrasil-start-once");
    std::fs::write(&mark, "").unwrap();
    let (code, calls) = w.end_of(w.start("reboot", &[ONCE]));
    assert_eq!((code, calls.matches(TAKEN_BACK).count(), mark.exists()), (Some(0), 0, true), "{calls}");
}
