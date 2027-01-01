//! yggdrasil-compositor-session with stand-ins for everything it starts: the compositor (it runs its `--run` program with a
//! display, leaves an after-session note when told to, and ends with the exit code it is told), systemctl, systemd-run,
//! systemd-cat, dbus-update-activation-environment, the sign-in animation and the system's reboot. Each notes how it was called; nothing of the real session or system is touched.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Held while a stand-in is written and while a program is started. A program started by another test (they run on threads
/// of this one process) inherits, between its fork and its exec, every file this process has open: a stand-in still open for
/// writing then is "busy" (ETXTBSY) for that moment, and the session's call of it fails as if it were not installed.
static FORK: Mutex<()> = Mutex::new(());

/// Start `c` with FORK held (it is let go once the program runs: `spawn` returns after the exec).
fn start(c: &mut Command) -> Child {
    let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
    c.spawn().expect("the program starts")
}

/// What the operating system leaves when this computer may not start again.
const NOTE: &str = r#"{"command":"run0 labyrinth-package-hold repair","packages":["linux"],"text":"The last update did not finish what linux starts with.","title":"This computer may not start again"}"#;

struct World {
    dir: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("own-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["bin", "log", "run", "home"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let w = World { dir };
        let log = w.dir.join("log");
        let l = log.display();
        let note = |name: &str| format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/{name}\n");
        w.tool("systemctl", &note("systemctl"));
        w.tool("systemd-run", &note("systemd-run"));
        w.tool("dbus-update-activation-environment", &note("dbus"));
        w.tool("yggdrasil-splash", &note("splash"));
        // it notes whether the session's programs were started before it
        w.tool(
            "ygg-theme",
            &format!(
                "#!/bin/sh\nprintf '%s %s\\n' \"$*\" \"$(grep -c 'start yggdrasil-session.target' {l}/systemctl)\" >> {l}/ygg-theme\n"
            ),
        );
        // the restart is refused while log/holds lists something; logind lists what stands there
        w.tool("fake-power", &format!("{}[ ! -s {l}/holds ]\n", note("power")));
        // (nothing while log/silent is there: a logind that hangs)
        w.tool("busctl", &format!("#!/bin/sh\n[ -e {l}/silent ] && exec sleep 60\ncat {l}/holds 2>/dev/null || echo 'a(ssssuu) 0'\n"));
        w.tool("fake-panel", "#!/bin/sh\n");
        w.tool("pkexec", &note("pkexec"));
        // systemd-cat -t TAG [PROGRAM ARGS...]: noted, then the program runs (its exit status is systemd-cat's)
        w.tool(
            "systemd-cat",
            &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/systemd-cat\nshift 2\n[ $# -gt 0 ] && exec \"$@\"\ncat >/dev/null\n"),
        );
        // the compositor: noted; runs the --run program with a display; leaves the note in log/plan-after; ends with log/plan-code
        w.tool(
            "fake-compositor",
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/compositor\n\
                 printf '%s\\n' \"QT=$QT_QPA_PLATFORMTHEME JAVA=$_JAVA_AWT_WM_NONREPARENTING\" >> {l}/compositor-env\n\
                 printf '%s\\n' \"$MANGOHUD_CONFIGFILE\" >> {l}/compositor-hud\n\
                 while [ $# -gt 0 ] && [ \"$1\" != --run ]; do shift; done\nshift\n\
                 WAYLAND_DISPLAY=wayland-test DISPLAY=:9 \"$@\"\n\
                 [ -f {l}/plan-after ] && cat {l}/plan-after > \"$XDG_RUNTIME_DIR/yggdrasil-after-session\"\n\
                 [ -f {l}/plan-once ] && : > \"$XDG_RUNTIME_DIR/yggdrasil-start-once\"\n\
                 exit $(cat {l}/plan-code 2>/dev/null || echo 0)\n"
            ),
        );
        w
    }

    fn tool(&self, name: &str, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = self.dir.join("bin").join(name);
        let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn plan(&self, code: i32, after: Option<&str>) {
        std::fs::write(self.dir.join("log/plan-code"), code.to_string()).unwrap();
        if let Some(a) = after {
            std::fs::write(self.dir.join("log/plan-after"), a).unwrap();
        }
    }

    /// The session, run to its end: its exit code.
    fn run(&self, extra: &[(&str, &Path)]) -> i32 {
        self.run_shown(extra).0
    }

    /// The same, with what it wrote on the screen (the console the compositor has given back).
    fn run_shown(&self, extra: &[(&str, &Path)]) -> (i32, String) {
        let o = start(&mut self.command(extra)).wait_with_output().expect("the session runs");
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn command(&self, extra: &[(&str, &Path)]) -> Command {
        let b = |n: &str| self.dir.join("bin").join(n);
        let mut c = Command::new(env!("CARGO_BIN_EXE_yggdrasil-compositor-session"));
        c.env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.dir.join("bin").display()))
            .env("HOME", self.dir.join("home"))
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("YGGDRASIL_COMPOSITOR", b("fake-compositor"))
            .env("YGGDRASIL_SYSTEMCTL", b("fake-power"))
            .env("YGGDRASIL_OWN_PANEL", self.dir.join("no-own-panel"))
            .env("YGGDRASIL_START_ONCE", "/usr/bin/os-start-once")
            .env("YGGDRASIL_HOLD_PROGRESS", self.dir.join("log/state.json"))
            .env("YGGDRASIL_HOLD_NOTE", self.dir.join("log/note.json"))
            .stdout(std::process::Stdio::piped());
        for (k, v) in extra {
            c.env(k, v);
        }
        c
    }

    /// Something holds the shutdown from now on.
    fn holds(&self, who: &str, uid: u32) {
        let hold = format!("a(ssssuu) 1 \"shutdown:sleep\" \"{who}\" \"Busy\" \"block\" {uid} 4711\n");
        std::fs::write(self.dir.join("log/holds"), hold).unwrap();
    }

    /// The lines of the journal that hold `word`.
    fn journal(&self, word: &str) -> Vec<String> {
        self.log("systemd-cat").into_iter().filter(|l| l.contains(word)).collect()
    }

    fn log(&self, name: &str) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("log").join(name)).unwrap_or_default().lines().map(str::to_string).collect()
    }
}

#[test]
fn a_session_starts_the_compositor_with_its_autostart_and_cleans_up_after() {
    let w = World::new("signout");
    w.plan(0, None);
    assert_eq!(w.run(&[]), 0);
    let comp = w.log("compositor");
    let me = env!("CARGO_BIN_EXE_yggdrasil-compositor-session");
    assert_eq!(comp, vec![format!("--drm --run {me} --autostart")], "the compositor on the hardware, the autostart its first program");
    // the autostart, in order: what is left stopped first, the environment handed on, then the session's programs
    let sc = w.log("systemctl");
    assert_eq!(sc[0], "--user stop graphical-session.target");
    assert_eq!(sc[1], "--user reset-failed");
    assert!(sc[2].starts_with("--user import-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP"), "{}", sc[2]);
    assert_eq!(sc[3], "--user start yggdrasil-session.target");
    assert_eq!(w.log("dbus"), ["--systemd --all"]);
    assert_eq!(w.log("splash").len(), 1, "the sign-in animation");
    assert_eq!(w.log("ygg-theme"), ["buttons 0"], "GTK's window buttons, once, before any program starts");
    // after the compositor: the session's programs stopped, its display taken back
    // (the own panel's unit in a call of its own: systemctl stops nothing at all when one unit it is given is not loaded, and
    // without an own panel build that unit is not)
    assert_eq!(sc[4], "--user stop yggdrasil-own-panel.service");
    assert_eq!(sc[5], "--user stop yggdrasil-session.target graphical-session.target");
    assert_eq!(sc[6], "--user unset-environment WAYLAND_DISPLAY DISPLAY");
    assert_eq!(sc.len(), 7);
    assert!(w.log("systemd-run").is_empty(), "no own panel installed: none started");
    assert!(w.log("power").is_empty(), "a sign-out is only a sign-out");
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("autostart started for Yggdrasil-Compositor:Yggdrasil on wayland-test"), "{journal}");
}

#[test]
fn a_compositor_that_fails_at_once_ends_the_session_and_nothing_else_starts() {
    let w = World::new("fails");
    w.plan(1, None);
    assert_eq!(w.run(&[]), 0, "the login screen comes back (its Safe Mode entries are the way in)");
    assert_eq!(w.log("compositor").len(), 1, "no second start, no loop");
    assert!(w.log("power").is_empty());
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("the compositor ended after 0 s (status 1)"), "{journal}");
}

#[test]
fn restart_from_the_session_happens_once_it_has_ended_and_an_old_note_is_no_order() {
    let w = World::new("reboot");
    w.plan(0, Some("reboot\n"));
    assert_eq!(w.run(&[]), 0);
    assert_eq!(w.log("power"), ["reboot"]);
    assert!(!w.dir.join("run/yggdrasil-after-session").exists(), "the note is used up");
    // a note left from a session that never read it: removed at the start, so this one only signs out
    let w = World::new("stale");
    w.plan(0, None);
    std::fs::write(w.dir.join("run/yggdrasil-after-session"), "poweroff").unwrap();
    assert_eq!(w.run(&[]), 0);
    assert!(w.log("power").is_empty(), "{:?}", w.log("power"));
}

/// A restart into a restore point that was chosen for the next start: when it does not come about, the choice is taken back.
#[test]
fn a_restart_into_a_restore_point_that_does_not_come_takes_the_choice_back() {
    const BACK: &str = "--disable-internal-agent /usr/bin/os-start-once cancel";
    // (the restart comes; a log-out, a shutdown or a compositor that ended came in its place; the restart is refused for good)
    for (after, refused, taken) in
        [(Some("reboot\n"), false, false), (None, false, true), (Some("poweroff\n"), false, true), (Some("reboot\n"), true, true)]
    {
        let w = World::new(&format!("once-{}-{refused}", after.unwrap_or("none").trim()));
        w.plan(0, after);
        std::fs::write(w.dir.join("log/plan-once"), "").unwrap();
        if refused {
            w.holds("Minos", 1000);
        }
        assert_eq!(w.run(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("1"))]), 0);
        assert_eq!(w.log("pkexec"), if taken { vec![BACK] } else { vec![] }, "{after:?} {refused}");
        assert_eq!(w.journal("restore point for the next start was taken back").len(), usize::from(taken));
        // (a restart that comes takes the folder with it)
        assert_eq!(w.dir.join("run/yggdrasil-start-once").exists(), !taken);
    }
    // what a session left that was cut short is taken back when the next one begins; any other restart leaves a choice alone. The panel says
    // in each session that this is an older version
    let w = World::new("once-stale");
    w.plan(0, Some("reboot\n"));
    w.holds("Minos", 1000);
    for left in ["yggdrasil-start-once", "yggdrasil-older-said"] {
        std::fs::write(w.dir.join("run").join(left), "").unwrap();
    }
    for _ in 0..2 {
        w.run(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("1"))]);
        assert_eq!(w.log("pkexec"), [BACK]);
    }
    assert_eq!(w.journal("reboot given up").len(), 2, "{:?}", w.log("systemd-cat"));
    assert!(!w.dir.join("run/yggdrasil-older-said").exists());
}

/// The console says that the computer stays on, and whoever reads it may switch the computer off: the choice is taken back by then. While
/// the restart is waited for, it is the session's start that sees to it.
#[test]
fn the_choice_is_taken_back_before_the_time_for_reading() {
    let w = World::new("once-reading");
    w.plan(0, Some("reboot\n"));
    std::fs::write(w.dir.join("log/plan-once"), "").unwrap();
    w.holds("Minos", 1000);
    let mut session = start(&mut w.command(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("4"))]));
    let until = Instant::now() + Duration::from_secs(60);
    let wait = |what: &str| {
        while w.log(what).is_empty() {
            assert!(Instant::now() < until, "no {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait("power");
    let of = std::fs::read_to_string(w.dir.join("run/yggdrasil-start-once")).unwrap();
    wait("pkexec");
    std::thread::sleep(Duration::from_secs(1));
    let reads = session.try_wait().unwrap().is_none();
    session.wait().unwrap();
    assert_eq!((of, reads), (session.id().to_string(), true));
}

/// What could not be taken back is tried again when the next session begins.
#[test]
fn a_choice_that_stays_is_taken_back_by_the_next_session() {
    let w = World::new("once-again");
    let mark = w.dir.join("run/yggdrasil-start-once");
    w.plan(0, None);
    std::fs::write(w.dir.join("log/plan-once"), "").unwrap();
    w.tool("pkexec", "#!/bin/sh\nexit 1\n");
    w.run(&[]);
    assert_eq!((w.journal("restore point for the next start stays chosen").len(), mark.exists()), (1, true));
    w.tool("pkexec", "#!/bin/sh\n");
    std::fs::remove_file(w.dir.join("log/plan-once")).unwrap();
    w.run(&[]);
    assert!(!mark.exists());
}

/// An update that began after the log-out looked: logind refuses the restart, and the session has ended already. It is waited
/// for (with it the login session goes on, and an update that was started in it), and then the computer restarts.
#[test]
fn a_restart_that_an_update_holds_up_happens_when_the_update_is_done() {
    let w = World::new("held");
    w.plan(0, Some("reboot\n"));
    w.holds("Software update", 0);
    std::fs::write(w.dir.join("log/state.json"), r#"{"packages":290,"done":61}"#).unwrap();
    let holds = w.dir.join("log/holds");
    let done = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(5));
        std::fs::remove_file(holds).unwrap();
    });
    let (code, shown) = w.run_shown(&[]);
    done.join().unwrap();
    assert_eq!(code, 0);
    assert_eq!(w.log("power"), ["reboot", "reboot"], "refused, waited for without asking again and again, and then done");
    assert_eq!(w.journal("waits"), ["-t yggdrasil-compositor-session echo reboot waits: Updates in progress. 61 of 290 complete."]);
    assert!(
        shown.contains("Updates in progress. 61 of 290 complete. Your computer will restart when the updates are finished."),
        "{shown}"
    );
}

/// logind says nothing for a while in the middle of the update (it hangs, or the disk is too busy for busctl), or what comes is cut
/// off. This program holds the login session the update may run in, so it neither ends nor says that the update did, and in the end
/// it says how to get on.
#[test]
fn a_logind_that_falls_silent_does_not_end_the_wait_for_an_update() {
    for odd in [None, Some("a(ssssuu) 1 \"shutdown:sleep\" \"Software up")] {
        let w = World::new(if odd.is_some() { "odd" } else { "silent" });
        w.plan(0, Some("reboot\n"));
        w.holds("Software update", 0);
        let log = w.dir.join("log");
        let done = std::thread::spawn(move || {
            let secs = |n| std::thread::sleep(std::time::Duration::from_secs(n));
            secs(3);
            match odd {
                Some(text) => std::fs::write(log.join("holds"), text).unwrap(),
                None => std::fs::write(log.join("silent"), "").unwrap(),
            }
            secs(12);
            std::fs::remove_file(log.join("holds")).unwrap();
            let _ = std::fs::remove_file(log.join("silent"));
        });
        let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("5"))]);
        done.join().unwrap();
        assert_eq!(code, 0);
        assert_eq!(w.log("power"), ["reboot", "reboot"], "{shown}");
        assert!(w.journal("given up").is_empty() && !shown.contains("stays on"), "{shown}");
        assert_eq!(shown.matches("hold the power button until your computer turns off.").count(), 1, "{shown}");
    }
}

/// An update is cut short, and at the next look its repair (or simply the next transaction) holds: that one is waited for too.
#[test]
fn a_repair_that_begins_at_once_is_waited_for() {
    let w = World::new("further");
    let log = w.dir.join("log");
    let l = log.display();
    w.plan(0, Some("reboot\n"));
    w.holds("Software update", 0);
    std::fs::write(log.join("next"), NOTE).unwrap();
    // held, held, nothing and the note is there, held
    w.tool(
        "busctl",
        &format!(
            "#!/bin/sh\necho >> {l}/looks\ncase $(wc -l < {l}/looks) in\n3) mv {l}/next {l}/note.json; echo 'a(ssssuu) 0' ;;\n\
             *) cat {l}/holds 2>/dev/null || echo 'a(ssssuu) 0' ;;\nesac\n"
        ),
    );
    let done = std::thread::spawn(move || {
        let looks = || std::fs::read_to_string(log.join("looks")).unwrap_or_default().lines().count();
        for _ in 0..300 {
            if looks() >= 5 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        std::fs::remove_file(log.join("note.json")).unwrap();
        std::fs::remove_file(log.join("holds")).unwrap();
    });
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("1"))]);
    done.join().unwrap();
    assert_eq!((code, w.log("power").len()), (0, 2), "{:?} {shown}", w.journal("given up"));
    assert!(!shown.contains("may not start again"), "{shown}");
}

/// Something was waited for, and when the restart is tried again it is refused and logind hangs: an update that has just begun, or
/// anything else. The time for a logind that does not answer begins with its last answer, however long the wait was before that,
/// and after an update nothing is tried before it answers.
#[test]
fn a_logind_that_hangs_when_the_restart_is_tried_again_has_its_time_from_then_on() {
    for (name, uid, tries) in [("Software update", 0, 3..=3), ("Minos", 1000, 3..=5)] {
        let w = World::new(&format!("again-{uid}"));
        let log = w.dir.join("log");
        let l = log.display();
        w.plan(0, Some("reboot\n"));
        w.holds(name, uid);
        w.tool(
            "fake-power",
            &format!(
                "#!/bin/sh\necho \"$*\" >> {l}/power\n[ $(wc -l < {l}/power) != 2 ] || : > {l}/silent\n\
                 [ ! -e {l}/holds ] && [ ! -e {l}/silent ]\n"
            ),
        );
        let done = std::thread::spawn(move || {
            let secs = |n| std::thread::sleep(std::time::Duration::from_secs(n));
            secs(4);
            std::fs::remove_file(log.join("holds")).unwrap();
            for _ in 0..300 {
                if log.join("silent").exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            secs(5);
            let _ = std::fs::remove_file(log.join("silent"));
        });
        let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("7"))]);
        done.join().unwrap();
        assert_eq!(code, 0);
        assert!(w.journal("given up").is_empty(), "{:?} {shown}", w.journal("given up"));
        assert!(tries.contains(&w.log("power").len()), "{name}: {:?}", w.log("power"));
    }
}

/// One that never answered has not said that anything holds: it is tried again for a time, and then said.
#[test]
fn a_logind_that_never_answers_is_not_waited_for_without_end() {
    let w = World::new("silent-from-the-start");
    w.plan(0, Some("poweroff\n"));
    std::fs::write(w.dir.join("log/silent"), "").unwrap();
    w.tool("fake-power", &format!("#!/bin/sh\necho x >> {}/power\nexit 1\n", w.dir.join("log").display()));
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("6"))]);
    assert_eq!(code, 0);
    assert!((2..=4).contains(&w.log("power").len()), "{:?}", w.log("power"));
    assert!(shown.contains("The system isn't responding. Trying again."), "{shown}");
    assert!(shown.contains("The system isn't responding. Your computer stays on."), "{shown}");
}

/// The note is there when the hold goes: the computer stays on, and the console says what the note says and how to repair it, the
/// command on a line of its own. It asks nothing, since nobody may be there to answer.
#[test]
fn an_update_that_broke_off_is_not_followed_by_a_restart() {
    let w = World::new("broke-off");
    w.plan(0, Some("reboot\n"));
    w.holds("Software update", 0);
    std::fs::write(w.dir.join("log/note.json"), NOTE).unwrap();
    let holds = w.dir.join("log/holds");
    let done = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::fs::remove_file(holds).unwrap();
    });
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("1"))]);
    done.join().unwrap();
    assert_eq!((code, w.log("power").len()), (0, 1), "{shown}");
    assert!(shown.contains("Updates in progress. Your computer will restart when the updates are finished."), "{shown}");
    let words = "This computer may not start again. The last update did not finish what linux starts with.";
    assert!(
        shown.contains(&format!(
            "{words}\nTo fix this, run this command in a terminal:\n\n    run0 labyrinth-package-hold repair\n\nYour computer stays on."
        )),
        "{shown}"
    );
    let given_up = format!("reboot given up: {words} To fix this, run this command in a terminal: run0 labyrinth-package-hold repair");
    assert_eq!(w.journal(&given_up).len(), 1, "{:?}", w.log("systemd-cat"));
}

/// The same while logind says nothing: a note that has come since the restart was chosen ends the tries.
#[test]
fn a_note_that_comes_while_logind_is_silent_is_not_followed_by_a_restart() {
    let w = World::new("broke-off-silent");
    w.plan(0, Some("reboot\n"));
    let log = w.dir.join("log");
    std::fs::write(log.join("silent"), "").unwrap();
    // refused until the note is there, as by a logind that is back then
    w.tool("fake-power", &format!("#!/bin/sh\necho x >> {l}/power\n[ -e {l}/note.json ] && : > {l}/done\n", l = log.display()));
    let done = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::fs::write(log.join("new"), NOTE).unwrap();
        std::fs::rename(log.join("new"), log.join("note.json")).unwrap();
    });
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("20"))]);
    done.join().unwrap();
    assert_eq!(code, 0);
    assert!(!w.dir.join("log/done").exists(), "restarted in spite of the note: {shown}");
    assert!(shown.contains("The system isn't responding. Trying again.") && shown.contains("may not start again"), "{shown}");
}

/// Restart anyway was chosen where it could be asked, before the session ended: nothing refuses it, and it is not asked again.
#[test]
fn a_restart_chosen_in_spite_of_the_note_happens() {
    let w = World::new("in-spite");
    w.plan(0, Some("reboot\n"));
    std::fs::write(w.dir.join("log/note.json"), NOTE).unwrap();
    let (code, shown) = w.run_shown(&[]);
    assert_eq!((code, w.log("power").len()), (0, 1));
    assert!(!shown.contains("may not start again"), "{shown}");
}

/// The same when another program holds it up for a moment, or the first try fails: the note has been answered.
#[test]
fn a_restart_chosen_in_spite_of_the_note_happens_after_a_short_hold_too() {
    let w = World::new("in-spite-held");
    w.plan(0, Some("reboot\n"));
    std::fs::write(w.dir.join("log/note.json"), NOTE).unwrap();
    w.holds("Backup", 0);
    let holds = w.dir.join("log/holds");
    let done = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::fs::remove_file(holds).unwrap();
    });
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("60"))]);
    done.join().unwrap();
    assert_eq!((code, w.log("power").len()), (0, 2), "{shown}");
    assert!(shown.contains("Backup: ") && !shown.contains("may not start again"), "{shown}");

    let w = World::new("in-spite-refused");
    w.plan(0, Some("reboot\n"));
    std::fs::write(w.dir.join("log/note.json"), NOTE).unwrap();
    let l = w.dir.join("log");
    w.tool("fake-power", &format!("#!/bin/sh\necho x >> {l}/power\n[ $(wc -l < {l}/power) -gt 1 ]\n", l = l.display()));
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("3"))]);
    assert_eq!((code, w.log("power").len()), (0, 2), "{shown}");
    assert!(!shown.contains("Your computer stays on"), "{shown}");
}

/// An update that began since then may have written it anew, with the same words.
#[test]
fn a_note_that_was_answered_counts_again_after_another_update() {
    let w = World::new("in-spite-update");
    w.plan(0, Some("reboot\n"));
    std::fs::write(w.dir.join("log/note.json"), NOTE).unwrap();
    w.holds("Software update", 0);
    let holds = w.dir.join("log/holds");
    let done = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::fs::remove_file(holds).unwrap();
    });
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("1"))]);
    done.join().unwrap();
    assert_eq!((code, w.log("power").len()), (0, 1), "{shown}");
    assert!(shown.contains("may not start again") && shown.contains("Your computer stays on."), "{shown}");
}

#[test]
fn another_programs_hold_and_a_refusal_without_one_are_not_waited_for_without_end() {
    let w = World::new("held-for-good");
    w.plan(0, Some("poweroff\n"));
    w.holds("Mi\\033[2Jnos", 1000);
    let (code, shown) = w.run_shown(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("4"))]);
    assert_eq!((code, w.log("power").len()), (0, 1));
    assert_eq!(w.journal("poweroff waits: Mi [2Jnos: Busy.").len(), 1, "{:?}", w.log("systemd-cat"));
    assert_eq!(w.journal("poweroff given up").len(), 1);
    assert!(shown.contains("Your computer will shut down when it's finished.") && !shown.contains("\u{1b}[2J"), "{shown}");
    // refused, and nothing that logind names holds it (polkit, or no logind at all): a few tries, then a line
    let w = World::new("refused");
    w.plan(0, Some("poweroff\n"));
    w.tool("fake-power", &format!("#!/bin/sh\necho x >> {}/power\nexit 1\n", w.dir.join("log").display()));
    assert_eq!(w.run(&[("YGGDRASIL_HOLD_PATIENCE", Path::new("1"))]), 0);
    assert_eq!((w.log("power").len(), w.journal("poweroff given up").len()), (3, 1), "{:?}", w.log("systemd-cat"));
}

#[test]
fn the_own_panel_build_takes_the_packaged_panels_place_and_a_test_leaves_the_user_manager_alone() {
    let w = World::new("panel");
    w.plan(0, None);
    let panel = w.dir.join("bin/fake-panel");
    w.run(&[("YGGDRASIL_OWN_PANEL", &panel), ("YGGDRASIL_SESSION_TEST", Path::new("1"))]);
    let sc = w.log("systemctl");
    assert!(sc.iter().any(|l| l == "--user stop app-yggdrasil*panel@autostart.service"), "{sc:?}");
    let run = w.log("systemd-run");
    assert_eq!(run.len(), 1);
    assert!(run[0].starts_with("--user --unit=yggdrasil-own-panel --collect -p PartOf=graphical-session.target"), "{}", run[0]);
    assert!(run[0].ends_with(&panel.display().to_string()));
    // YGGDRASIL_SESSION_TEST: nothing stopped at the end
    assert!(!sc.iter().any(|l| l.contains("yggdrasil-own-panel.service") || l.contains("unset-environment WAYLAND_DISPLAY")), "{sc:?}");
}

#[test]
fn check_lists_what_the_session_would_do_and_starts_nothing() {
    // what an installer runs before it trusts a build with a login: nothing is started, not the compositor, not a unit
    let w = World::new("check");
    let b = |n: &str| w.dir.join("bin").join(n);
    let mut c = Command::new(env!("CARGO_BIN_EXE_yggdrasil-compositor-session"));
    c.arg("--check")
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", w.dir.join("bin").display()))
        .env("HOME", w.dir.join("home"))
        .env("XDG_RUNTIME_DIR", w.dir.join("run"))
        .env("YGGDRASIL_COMPOSITOR", b("fake-compositor"))
        .env("YGGDRASIL_OWN_PANEL", w.dir.join("no-own-panel"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let o = start(&mut c).wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("XDG_CURRENT_DESKTOP=Yggdrasil-Compositor:Yggdrasil"), "{out}");
    assert!(out.contains("fake-compositor --drm --run") && out.contains("--autostart"), "{out}");
    assert!(out.contains("systemctl --user import-environment WAYLAND_DISPLAY DISPLAY"), "{out}");
    assert!(!out.to_lowercase().contains("hyprland"), "no way back to a session that is gone: {out}");
    for noted in ["compositor", "systemctl", "systemd-cat", "dbus", "splash", "ygg-theme"] {
        assert!(w.log(noted).is_empty(), "{noted} was started");
    }
}

#[test]
fn qt_programs_follow_the_desktops_look_unless_the_person_chose_another() {
    let w = World::new("qt");
    w.plan(0, None);
    assert_eq!(w.run(&[]), 0);
    assert_eq!(w.log("compositor-env"), ["QT=xdgdesktopportal JAVA=1"], "what every program of the session inherits");
    let sc = w.log("systemctl");
    assert!(sc[2].contains(" QT_QPA_PLATFORMTHEME") && sc[2].contains(" _JAVA_AWT_WM_NONREPARENTING"), "handed on too: {}", sc[2]);
    // a platform theme of the person's own choice (qt6ct, say) is left alone
    let w = World::new("qt-own");
    w.plan(0, None);
    assert_eq!(w.run(&[("QT_QPA_PLATFORMTHEME", Path::new("qt6ct"))]), 0);
    assert_eq!(w.log("compositor-env"), ["QT=qt6ct JAVA=1"]);
}

/// Game stats (MangoHud) get Yggdrasil's look for the session, unless the person has settings of their own for them.
#[test]
fn game_stats_get_the_desktops_look_unless_the_person_has_their_own() {
    let w = World::new("hud");
    w.plan(0, None);
    std::fs::create_dir_all(w.dir.join("home/.config/yggdrasil")).unwrap();
    std::fs::write(w.dir.join("home/.config/yggdrasil/appearance.conf"), "style = dark\naccent = 255,136,0\n").unwrap();
    assert_eq!(w.run(&[]), 0);
    let file = w.dir.join("run/yggdrasil-mangohud.conf");
    assert_eq!(w.log("compositor-hud"), [file.display().to_string()], "what every program of the session inherits");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.lines().any(|l| l == "cpu_color=ff8800") && text.lines().any(|l| l == "position=top-center"), "{text}");
    let sc = w.log("systemctl");
    assert!(sc[2].contains(" MANGOHUD_CONFIGFILE"), "handed on to the session's services too: {}", sc[2]);

    // settings of the person's own: nothing is written and nothing is named
    let w = World::new("hud-own");
    w.plan(0, None);
    std::fs::create_dir_all(w.dir.join("home/.config/MangoHud")).unwrap();
    std::fs::write(w.dir.join("home/.config/MangoHud/MangoHud.conf"), "fps\n").unwrap();
    assert_eq!(w.run(&[]), 0);
    assert_eq!(w.log("compositor-hud"), [""]);
    assert!(!w.dir.join("run/yggdrasil-mangohud.conf").exists());
    assert!(!w.log("systemctl")[2].contains("MANGOHUD"), "{}", w.log("systemctl")[2]);

    // a file they named themselves stays the one named
    let w = World::new("hud-named");
    w.plan(0, None);
    assert_eq!(w.run(&[("MANGOHUD_CONFIGFILE", Path::new("/home/example/hud.conf"))]), 0);
    assert_eq!(w.log("compositor-hud"), ["/home/example/hud.conf"]);
    assert!(!w.dir.join("run/yggdrasil-mangohud.conf").exists());
}
