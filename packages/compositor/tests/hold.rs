//! yggdrasil-logout while something holds the computer's shutdown (docs/CONTRACTS.md, "A hold while programs are updated"), on the
//! headless compositor: nothing is closed before the hold ends, the box says what is waited for, and "anyway" goes past it.
//!
//!   YGGDRASIL_TEST_LOGOUT  target/debug/yggdrasil-logout (packages/wm)
//!   YGGDRASIL_TEST_POLKIT  target/debug/yggdrasil-polkit, which draws the box
//!   YGGDRASIL_TEST_PANEL   target/debug/yggdrasil-panel, for Sleep in its start menu
//!   YGGDRASIL_TEST_IDLE    target/debug/yggdrasil-idle, for its sleep
//!
//! logind is a stand-in for `busctl` that prints the list a test wrote (the format was taken from busctl 262 with a made-up
//! logind on a private bus). systemctl, pkcheck, loginctl, notify-send and systemd-cat are stand-ins too, and the only programs on
//! the PATH: nothing here asks or stops anything of the computer.

mod common;

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::*;

const UPDATE: &str =
    r#""shutdown:sleep:handle-lid-switch" "Software update" "Programs are being installed, updated or removed." "block" 0 4711"#;

/// The program a variable names; None (a skipped test) without it, unless YGGDRASIL_TEST_APPS_REQUIRED is set.
fn program(var: &str) -> Option<PathBuf> {
    let p = std::env::var_os(var).map(PathBuf::from);
    assert!(p.is_some() || std::env::var_os("YGGDRASIL_TEST_APPS_REQUIRED").is_none(), "{var} is not set");
    if p.is_none() {
        eprintln!("skipped: {var} is not set");
    }
    p
}

/// A session with one window, whose program closes when it is asked to, and the made-up system around yggdrasil-logout.
struct World {
    comp: Compositor,
    client: Client,
    window: Option<Window>,
    logout: PathBuf,
}

impl World {
    fn new() -> Option<World> {
        let logout = program("YGGDRASIL_TEST_LOGOUT")?;
        let comp = Compositor::start(&["--size", "1280x720"]);
        let mut client = comp.connect();
        let window = client.window("test.editor", "notes.txt - Editor");
        client.draw(&window, (400, 300), 0xff0000ff);
        let w = World { comp, client, window: Some(window), logout };
        std::fs::create_dir_all(w.path("bin")).unwrap();
        // every stand-in writes down how it was called, and as which process
        let note = format!(
            "#!/bin/sh\nd='{}'\n{{ printf '%s %s' \"$$\" \"${{0##*/}}\"; for a in \"$@\"; do printf ' [%s]' \"$a\"; done; echo; }} >> \"$d/calls\"\n",
            w.comp.dir.display()
        );
        for t in ["systemd-cat", "notify-send", "loginctl", "systemctl"] {
            w.stand_in(t, &note);
        }
        w.stand_in("pkcheck", &format!("{note}case \"$2\" in *multiple*) [ ! -e \"$d/strict\" ] ;; *) [ -e \"$d/password\" ] ;; esac\n"));
        w.stand_in(
            "busctl",
            &format!(
                "#!/bin/sh\nd='{}'\necho >> \"$d/asked\"\n[ -e \"$d/slow\" ] && exec /usr/bin/sleep 60\nexec /usr/bin/cat \"$d/holds\"\n",
                w.comp.dir.display()
            ),
        );
        // the box: writes down what it is to show, and gives the answer a test left for it at any moment, or in `last` for the
        // one in which it is closed
        w.stand_in(
            "yggdrasil-polkit",
            &format!(
                "{}while :; do\nif IFS= read -r -t 0.05 l; then shown=$l; echo \"$l\" >> \"$d/box\"\n\
                 elif [ $? -lt 128 ]; then /usr/bin/cat \"$d/last\"; exit; fi\n\
                 if [ \"$shown\" ] && read -r a < \"$d/answer\"; then /usr/bin/rm \"$d/answer\"; echo \"$a\"; exit; fi\n\
                 done 2> /dev/null\n",
                note.replace("/bin/sh", "/bin/bash")
            ),
        );
        w.holds(&[]);
        w.write("state.json", r#"{"done":61,"packages":290,"text":"Updating 61/290","title":"Software update"}"#);
        w.write("pacman.log", COMPLETED);
        Some(w)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.comp.dir.join(name)
    }

    fn write(&self, name: &str, text: &str) {
        // whole at once, as the real ones are replaced
        std::fs::write(self.path("new"), text).unwrap();
        std::fs::rename(self.path("new"), self.path(name)).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    fn stand_in(&self, name: &str, text: &str) {
        // written by `install`: this process never holds it open for writing, which a parallel test's start would inherit
        self.write("text", text);
        let to = self.path("bin").join(name);
        assert!(Command::new("install").args(["-m", "755"]).arg(self.path("text")).arg(to).status().unwrap().success());
    }

    /// What logind lists from now on.
    fn holds(&self, entries: &[&str]) {
        self.write("holds", &format!("a(ssssuu) {} {}\n", entries.len(), entries.join(" ")));
    }

    /// yggdrasil-logout once it waits for an update that has come as far as `log` says.
    fn start_held(&mut self, verb: &str, log: &str) -> Child {
        self.holds(&[UPDATE]);
        self.write("pacman.log", log);
        let child = self.start(verb);
        self.until(10, "the box", |w| w.read("box").starts_with("Programs are being updated\t"));
        child
    }

    fn start(&self, verb: &str) -> Child {
        let mut cmd = Command::new(&self.logout);
        cmd.env_clear()
            .env("PATH", self.path("bin"))
            .env("HOME", self.path("home"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("WAYLAND_DISPLAY", self.comp.wayland.file_name().unwrap())
            .env("YGGDRASIL_HOLD_PROGRESS", self.path("state.json"))
            .env("YGGDRASIL_HOLD_LOG", self.path("pacman.log"))
            .env("YGGDRASIL_HOLD_LOCK", self.path("db.lck"))
            // for the box itself: drawn in software
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("__EGL_VENDOR_LIBRARY_FILENAMES", "/usr/share/glvnd/egl_vendor.d/50_mesa.json")
            .env("WGPU_BACKEND", "gl")
            .arg(verb)
            .stdin(Stdio::null());
        dies_with_test(&mut cmd).spawn().unwrap()
    }

    /// The window's program does what it is asked to.
    fn serve(&mut self) {
        let _ = self.client.queue.roundtrip(&mut self.client.state);
        if self.window.as_ref().is_some_and(|w| self.client.state.wins[w.index].close_asked) {
            let w = self.window.take().unwrap();
            w.toplevel.destroy();
            w.xdg.destroy();
            w.surface.destroy();
        }
        let _ = self.client.conn.flush();
    }

    fn until(&mut self, secs: u64, what: &str, mut done: impl FnMut(&World) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !done(self) {
            assert!(Instant::now() < end, "not in time: {what}\ncalls:\n{}box:\n{}", self.read("calls"), self.read("box"));
            self.serve();
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Nothing happens for this long: yggdrasil-logout goes on waiting and the window is not asked to close.
    fn waits(&mut self, secs: u64, child: &mut Child) {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            self.serve();
            assert!(self.window.is_some(), "the window is still open");
            assert!(child.try_wait().unwrap().is_none(), "it still waits");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn ends(&mut self, secs: u64, child: &mut Child) -> i32 {
        let mut code = None;
        self.until(secs, "yggdrasil-logout ends", |_| {
            code = child.try_wait().unwrap();
            code.is_some()
        });
        code.unwrap().code().unwrap()
    }

    fn after_session(&self) -> String {
        self.read("run/yggdrasil-after-session")
    }
}

/// pacman's log in the middle of an update, and after its last package.
const HALFWAY: &str = "[2026-12-22T18:00:01+0000] [ALPM] transaction started\n[2026-12-22T18:00:02+0000] [ALPM] removed linux (1-1)\n";
const COMPLETED: &str = "[2026-12-22T18:00:01+0000] [ALPM] transaction started\n[2026-12-22T18:00:09+0000] [ALPM] transaction completed\n\
                         [2026-12-22T18:00:10+0000] [ALPM] running '90-mkinitcpio-install.hook'...\n";

const BOX: &str = "Programs are being updated\t61 of 290 are done. The computer restarts when it is done.\t\
                   Restarting now can leave this computer unable to start.\tRestart anyway\t210\n";

#[test]
fn a_restart_waits_for_the_update_and_then_goes_on_by_itself() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "a restart waits");
    w.holds(&[UPDATE]);
    let mut child = w.start("reboot");
    w.until(10, "the box", |w| w.read("box").starts_with(BOX));
    w.waits(3, &mut child);
    // how far it is follows, and without the file only that is not known any more
    w.write("state.json", r#"{"done":290,"packages":290}"#);
    w.until(10, "the last steps", |w| w.read("box").contains("\tThe last steps are left. The computer restarts when it is done.\t"));
    std::fs::write(w.path("state.json"), "{\"done\":29").unwrap();
    w.until(10, "a damaged file", |w| w.read("box").contains("updated\tThe computer restarts when it is done.\t"));
    // between two transactions nothing holds for a moment: that is not the end
    w.holds(&[]);
    w.until(10, "the hold is gone", |w| w.read("box").contains("The update has ended\tThe computer restarts in a few seconds.\t"));
    w.holds(&[UPDATE]);
    w.waits(10, &mut child);
    assert_eq!(w.after_session(), "");
    w.holds(&[]);
    assert_eq!(w.ends(40, &mut child), 0);
    assert!(w.window.is_none(), "the window was asked to close, and only now");
    assert_eq!(w.after_session(), "reboot\n");
    let (calls, shown) = (w.read("calls"), w.read("box"));
    assert!(!calls.contains("systemctl") && !calls.contains("pkcheck"), "{calls}");
    // for whoever went on working on another desktop, each time the box says it
    let notice = "notify-send [-a] [Desktop] [-u] [critical] [-i] [dialog-warning] [The update has ended] [The computer restarts in a few seconds.]\n";
    assert_eq!((calls.matches(notice).count(), calls.matches("notify-send").count()), (2, 2), "{calls}");
    let lines: Vec<&str> = shown.lines().collect();
    assert!(lines.windows(2).all(|l| l[0] != l[1]), "a line is a picture drawn, so it comes only when it is new: {shown}");
    assert_eq!(calls.matches("yggdrasil-polkit [--wait]").count(), 1, "one box for the whole wait: {calls}");
    assert!(calls.contains("[echo] [reboot waits: Programs are being updated. 61 of 290 are done.]"), "{calls}");
}

#[test]
fn cancel_leaves_everything_as_it_is() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "cancel");
    w.holds(&[UPDATE]);
    w.write("answer", "cancel\n");
    let mut child = w.start("poweroff");
    assert_eq!(w.ends(20, &mut child), 1);
    assert!(w.window.is_some());
    assert!(w.read("box").contains("The computer shuts down when it is done.\tShutting down now can leave"), "{}", w.read("box"));
    assert!(!w.read("calls").contains("systemctl"));
    assert_eq!(w.after_session(), "");
}

#[test]
fn restart_anyway_asks_for_the_password_first_and_then_goes_past_the_hold() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "restart anyway");
    w.holds(&[UPDATE]);
    w.write("answer", "anyway\n");
    let mut child = w.start("reboot");
    let pid = child.id();
    // refused (no password, or the wrong one): everything is still there, and so is the question
    w.until(20, "a second box", |w| w.read("calls").matches("--wait").count() == 2);
    w.waits(3, &mut child);
    assert!(w.read("box").contains("An administrator has to allow that."), "{}", w.read("box"));
    // the password was right, but this computer has a second question while other people are signed in, and that was refused
    w.write("password", "");
    w.write("strict", "");
    w.write("answer", "anyway\n");
    w.until(20, "a third box", |w| w.read("calls").matches("--wait").count() == 3);
    w.waits(3, &mut child);
    std::fs::remove_file(w.path("strict")).unwrap();
    w.write("answer", "anyway\n");
    assert_eq!(w.ends(30, &mut child), 0);
    assert!(w.window.is_none(), "the window was asked to close");
    let calls = w.read("calls");
    // polkit keeps the answer for the process that asked, so the same one restarts the computer
    let asked = |action: &str| {
        let ask = format!("pkcheck [--action-id] [org.freedesktop.login1.{action}] [--process] [{pid}] [--allow-user-interaction]\n");
        calls.matches(&ask).count()
    };
    assert_eq!((asked("reboot-ignore-inhibit"), asked("reboot-multiple-sessions")), (3, 2), "{calls}");
    assert!(calls.ends_with(&format!("\n{pid} systemctl [reboot] [-i]\n")), "{calls}");
    assert_eq!(w.after_session(), "", "the session's start has nothing more to do");
}

#[test]
fn another_programs_hold_is_named_and_a_newer_call_takes_over() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "another program's hold");
    let me = std::fs::metadata("/proc/self").unwrap().uid();
    let copy = format!(r#""shutdown" "\342\200\256Mi\nnos" "Copying\t3 files\033[31m" "block" {me} 99"#);
    w.holds(&[&copy]);
    let mut first = w.start("poweroff");
    w.until(10, "the box", |w| {
        w.read("box").starts_with(
            "A program is still busy\tMi nos keeps the computer on: \"Copying 3 files [31m\". The computer shuts down when it is done.\t",
        )
    });
    w.waits(3, &mut first);
    // Log out chosen meanwhile: the person's own program ends with the session, so that waits too, and the first call gives way
    let mut second = w.start("logout");
    assert_eq!(w.ends(10, &mut first), 1);
    w.until(10, "the second box", |w| w.read("box").contains("You are logged out when it is done.\tLogging out now can stop it halfway."));
    w.waits(3, &mut second);
    // a service of the system goes on without the session: no reason to stay
    w.holds(&[&format!(r#""shutdown" "fwupd" "Firmware" "block" {} 12"#, me + 1)]);
    assert_eq!(w.ends(40, &mut second), 0);
    assert_eq!(w.after_session(), "");
    assert!(w.window.is_none());
}

#[test]
fn a_silent_logind_keeps_nobody() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "a silent logind");
    w.write("slow", "");
    let mut child = w.start("poweroff");
    let start = Instant::now();
    assert_eq!(w.ends(10, &mut child), 0);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    assert!(!w.read("asked").is_empty(), "it was asked");
    assert_eq!((w.after_session().as_str(), w.read("box").as_str()), ("poweroff\n", ""));
}

/// Once an update was seen, a logind that says nothing is no end of it: not after any time, not for a newer call either, and not
/// in the seconds before the computer goes on.
#[test]
fn a_logind_that_falls_silent_never_ends_the_wait_for_an_update() {
    let (Some(mut w), Some(mut other)) = (World::new(), World::new()) else { return };
    let _l = limit(170, "logind falls silent");
    let mut child = w.start_held("reboot", HALFWAY);
    let mut out = other.start_held("logout", HALFWAY);
    w.write("slow", "");
    other.write("slow", "");
    for _ in 0..24 {
        w.waits(1, &mut child);
        other.waits(1, &mut out);
    }
    assert_eq!((w.read("box").lines().count(), other.read("box").lines().count()), (1, 1), "{}{}", w.read("box"), other.read("box"));
    // Restart takes the log-out's place meanwhile: it asks logind for the first time, and still knows of the update
    let mut newer = other.start("reboot");
    assert_eq!(other.ends(20, &mut out), 1);
    other.until(10, "the newer call's box", |w| {
        w.read("box").contains("Programs are being updated\tThe computer restarts when it is done.\t")
    });
    other.waits(5, &mut newer);
    other.write("answer", "cancel\n");
    assert_eq!(other.ends(10, &mut newer), 1);
    // that call is over, and with it what it knew: nobody is kept by a silent logind now
    let mut last = other.start("poweroff");
    assert_eq!(other.ends(10, &mut last), 0);
    // logind answers: the update has ended. Silent once more, it does not say that nothing new began
    w.write("pacman.log", COMPLETED);
    w.holds(&[]);
    std::fs::remove_file(w.path("slow")).unwrap();
    w.until(10, "the end", |w| w.read("box").contains("restarts in a few seconds"));
    w.write("slow", "");
    w.waits(14, &mut child);
    assert!(
        w.read("box").lines().last().unwrap().starts_with("The update has ended\tWaiting for the system to answer.\t"),
        "{}",
        w.read("box")
    );
    std::fs::remove_file(w.path("slow")).unwrap();
    w.waits(6, &mut child);
    assert_eq!(w.ends(20, &mut child), 0);
    assert_eq!(w.after_session(), "reboot\n");
}

/// Cancel in the last look at logind, and in the moment in which the box is closed because the computer goes on.
#[test]
fn a_cancel_counts_for_as_long_as_there_is_a_box() {
    for late in [false, true] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(60, "a late cancel");
        let mut child = w.start_held("reboot", COMPLETED);
        if late {
            w.write("last", "cancel\n");
        } else {
            // pressed in the look that ends after the eight seconds without a hold
            let go = "now=$(/usr/bin/date +%s%3N)\n[ -e \"$d/free\" ] || echo $now > \"$d/free\"\nread -r since < \"$d/free\"\n\
                      [ $((now - since)) -lt 7200 ] || { echo cancel > \"$d/answer\"; /usr/bin/sleep 1; }";
            w.stand_in("busctl", &format!("#!/bin/sh\nd='{}'\n{go}\necho 'a(ssssuu) 0'\n", w.comp.dir.display()));
        }
        w.holds(&[]);
        assert_eq!(w.ends(30, &mut child), 1, "{}", w.read("calls"));
        assert!(w.window.is_some() && w.after_session().is_empty(), "{late}");
        assert!(w.read("calls").contains("[reboot cancelled while it waited]"), "{}", w.read("calls"));
    }
}

/// The driver is being replaced, say, and no box can draw.
#[test]
fn a_box_that_cannot_open_is_tried_again_with_a_pause_and_notices_say_what_it_would() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "no box");
    // the first one still opens, and its button is pressed; the password's box then fails too
    w.stand_in(
        "yggdrasil-polkit",
        &format!(
            "#!/bin/sh\nd='{}'\necho >> \"$d/boxes\"\n[ -e \"$d/first\" ] && exit 1\n: > \"$d/first\"\nread -r l; echo anyway\n",
            w.comp.dir.display()
        ),
    );
    w.holds(&[UPDATE]);
    let mut child = w.start("reboot");
    let boxes = |w: &World| w.read("boxes").lines().count();
    w.until(10, "the box after the refused password", |w| boxes(w) == 2);
    w.waits(7, &mut child);
    assert_eq!(boxes(&w), 2, "at once after the password, and then not again and again");
    w.until(10, "a third try", |w| boxes(w) == 3);
    let calls = w.read("calls");
    assert!(calls.contains("[Programs are being updated] [61 of 290 are done. The computer restarts when it is done.]\n"), "{calls}");
    // nobody would know why the computer stays on
    w.write("pacman.log", HALFWAY);
    w.holds(&[]);
    w.until(20, "a notice of the bad end", |w| {
        w.read("calls").contains("[The update may not have finished] [It seems to have stopped halfway.")
    });
    w.waits(3, &mut child);
    assert_eq!(w.read("calls").matches("notify-send").count(), 2, "each thing once: {}", w.read("calls"));
}

#[test]
fn a_long_list_does_not_hide_the_update() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "a long list");
    let long = format!(r#""shutdown" "Backup" "{}" "block" 1000 99"#, "x".repeat(2000));
    let mut all = vec![long.as_str(); 1000];
    all.push(UPDATE);
    w.holds(&all);
    let mut child = w.start("reboot");
    w.until(20, "the box", |w| w.read("box").starts_with(BOX));
    w.waits(3, &mut child);
}

/// Restart anyway, and while the password is asked for it Shut down is chosen instead, and cancelled: neither happens.
#[test]
fn a_newer_call_wins_while_the_password_is_asked() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "a newer call");
    let d = w.comp.dir.display().to_string();
    w.stand_in(
        "pkcheck",
        &format!("#!/bin/sh\necho pkcheck >> '{d}/calls'\nwhile [ ! -e '{d}/password' ]; do /usr/bin/sleep 0.05; done\n"),
    );
    let mut first = w.start_held("reboot", HALFWAY);
    w.write("answer", "anyway\n");
    w.until(10, "the password's box", |w| w.read("calls").contains("pkcheck"));
    let mut second = w.start("poweroff");
    assert_eq!(w.ends(10, &mut first), 1);
    w.write("answer", "cancel\n");
    assert_eq!(w.ends(10, &mut second), 1);
    w.write("password", "");
    w.serve();
    assert!(w.window.is_some() && !w.read("calls").contains("systemctl"), "{}", w.read("calls"));
}

/// The notes in the runtime folder cannot be written (it is full): Restart is still a restart.
#[test]
fn a_restart_is_not_lost_when_its_notes_cannot_be_written() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "no notes");
    std::os::unix::fs::symlink("/proc/version", w.path("run/yggdrasil-logout.pid")).unwrap();
    std::fs::create_dir(w.path("run/yggdrasil-after-session")).unwrap();
    let mut child = w.start_held("reboot", COMPLETED);
    let pid = child.id();
    w.waits(5, &mut child);
    w.holds(&[]);
    w.ends(30, &mut child);
    // the session's start would not know, so it is done from here
    assert!(w.window.is_none() && w.read("calls").ends_with(&format!("\n{pid} systemctl [reboot]\n")), "{}", w.read("calls"));
}

#[test]
fn after_an_update_that_broke_off_it_asks_and_without_the_box_a_notice_says_it() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(120, "an update that broke off");
    let gui = w.path("bin/yggdrasil-polkit");
    std::fs::rename(&gui, w.path("no-box")).unwrap();
    w.holds(&[UPDATE]);
    let mut child = w.start("reboot");
    w.until(10, "the notice", |w| w.read("calls").contains("notify-send"));
    let notice = w.read("calls");
    assert!(notice.contains("[Programs are being updated] [61 of 290 are done. The computer restarts when it is done.]\n"), "{notice}");
    std::fs::rename(w.path("no-box"), &gui).unwrap();
    w.until(20, "the box, tried again", |w| w.read("box").contains(BOX));
    // pacman was killed, or it gave up: a restart is the worst that can be done now
    w.write("pacman.log", HALFWAY);
    w.holds(&[]);
    w.until(20, "the question", |w| w.read("box").contains("The update may not have finished\tIt seems to have stopped halfway."));
    w.waits(10, &mut child);
    // killed in its last hooks, after the last package: only the lock it leaves behind tells
    w.write("db.lck", "");
    w.holds(&[UPDATE]);
    w.until(20, "a second update", |w| w.read("box").lines().last().unwrap().starts_with("Programs are being updated\t"));
    w.write("pacman.log", COMPLETED);
    w.holds(&[]);
    w.until(20, "the question again", |w| w.read("box").lines().last().unwrap().starts_with("The update may not have finished\t"));
    w.waits(12, &mut child);
    assert_eq!(w.read("calls").matches("notify-send").count(), 1);
    // nothing holds any more: no password is needed for what is asked now
    w.write("answer", "anyway\n");
    assert_eq!(w.ends(20, &mut child), 0);
    assert_eq!(w.after_session(), "reboot\n");
    assert!(!w.read("calls").contains("pkcheck"));
}

/// The login screen may not start on half of the graphics libraries, so signing out is no way on either.
#[test]
fn a_log_out_waits_for_a_systems_update_and_asks_after_one_that_broke_off() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "a log-out");
    let mut child = w.start_held("logout", HALFWAY);
    let warning = "Logging out now can end at a black screen and leave this computer unable to start.\tLog out anyway\t";
    assert!(w.read("box").contains(warning), "{}", w.read("box"));
    w.holds(&[]);
    w.until(10, "the question", |w| w.read("box").contains("Logging out now can end at a black screen.\tLog out anyway\t"));
    w.waits(12, &mut child);
    w.write("answer", "cancel\n");
    assert_eq!(w.ends(20, &mut child), 1);
    assert!(w.window.is_some());
}

/// Sleep in the start menu while an update holds it: logind refuses, and a notice says why.
#[test]
fn sleep_that_an_update_holds_says_so() {
    let (Some(w), Some(panel)) = (World::new(), program("YGGDRASIL_TEST_PANEL")) else { return };
    let _l = limit(90, "sleep");
    // the panel asks busctl for other things too: those reach the test's own bus, or none
    let list = format!("exec /usr/bin/cat '{}'", w.path("holds").display());
    w.stand_in("busctl", &format!("#!/bin/sh\ncase \"$*\" in *ListInhibitors) {list} ;; *) exec /usr/bin/busctl \"$@\" ;; esac\n"));
    let calls = w.path("calls").display().to_string();
    w.stand_in("systemctl", &format!("#!/bin/sh\necho \"systemctl $*\" >> '{calls}'\n[ \"$1\" != suspend ]\n"));
    w.holds(&[UPDATE]);
    // the start menu that the keyboard reaches everything in
    std::fs::write(w.path("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\nstart_theme = folders\n").unwrap();
    let bus = Bus::start(&w.comp.dir);
    let (path, state) = (format!("{}:/usr/bin", w.path("bin").display()), w.path("state.json"));
    let env = [("PATH", path.as_str()), ("YGGDRASIL_HOLD_PROGRESS", state.to_str().unwrap())];
    let mut p = App::start(&w.comp, &panel, Some(&bus), &env);
    wait_for(&w.comp, &mut p, 60, "the bar", |c| c.layers().iter().any(|l| l.namespace == "yggdrasil-panel"));
    wait_for(&w.comp, &mut p, 20, "the panel on the bus", |_| bus.has("org.yggdrasil.Panel"));
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ToggleStart"]).expect("ToggleStart");
    w.comp.wait(10, "the start menu", |c| c.focus().starts_with("layer\tyggdrasil-popup\t"));
    // Tab to the list and to the power choices, where Sleep is the second
    for key in ["Tab", "Tab", "Down", "Return"] {
        w.comp.must(&format!("key {key}"));
    }
    let notice = "notify-send [-a] [Desktop] [-i] [dialog-information] [The computer stays awake] \
                  [Programs are being updated. 61 of 290 are done.]\n";
    wait_for(&w.comp, &mut p, 15, "the notice", |_| w.read("calls").contains(notice));
    assert_eq!(w.read("calls").matches("systemctl suspend\n").count(), 1, "{}", w.read("calls"));
}

/// The idle watch's own sleep while an update holds it: the computer stays awake but locked, and it is tried again now and then
/// until it goes, with one line in the log for the wait.
#[test]
fn an_idle_computer_that_an_update_holds_awake_is_locked_and_sleeps_later() {
    let (Some(w), Some(idle)) = (World::new(), program("YGGDRASIL_TEST_IDLE")) else { return };
    let _l = limit(90, "idle");
    std::fs::write(w.path("home/.config/yggdrasil/idle.conf"), "mode = act\nsuspend = 2\nlights_off = no\n").unwrap();
    let (calls, held) = (w.path("calls").display().to_string(), w.path("held").display().to_string());
    w.stand_in("systemctl", &format!("#!/bin/sh\necho \"systemctl $*\" >> '{calls}'\n[ ! -e '{held}' ]\n"));
    w.write("held", "");
    w.holds(&[UPDATE]);
    let path = w.path("bin").display().to_string();
    let no_bus = format!("unix:path={}", w.path("no-system-bus").display());
    let env = [("PATH", path.as_str()), ("DBUS_SYSTEM_BUS_ADDRESS", &no_bus), ("YGGDRASIL_IDLE_AGAIN", "2")];
    let mut p = App::start(&w.comp, &idle, None, &env);
    let tries = |w: &World| w.read("calls").matches("systemctl suspend\n").count();
    wait_for(&w.comp, &mut p, 30, "a third try", |_| tries(&w) == 3);
    let log = || std::fs::read_to_string(w.path("home/.local/state/yggdrasil/idle.log")).unwrap();
    assert_eq!(w.read("calls").matches(" loginctl [lock-session]\n").count(), 1, "{}", w.read("calls"));
    assert_eq!(log().matches("suspend held back: Programs are being updated.").count(), 1, "{}", log());
    std::fs::remove_file(w.path("held")).unwrap();
    wait_for(&w.comp, &mut p, 10, "the sleep", |_| log().contains("suspend, now that nothing holds it"));
    // done once, and somebody who is back calls the next try off
    let done = tries(&w);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(tries(&w), done);
    w.write("held", "");
    w.comp.must("pointer 100 100");
    wait_for(&w.comp, &mut p, 20, "held again", |_| tries(&w) == done + 1);
    w.comp.must("pointer 200 200");
    std::thread::sleep(Duration::from_millis(1500));
    let back = tries(&w);
    assert!(back <= done + 2, "{back} {done}");
    assert!(p.running(), "{}", p.log());
}

/// The box itself, drawn: it shows what is waited for, Enter alone does nothing, its button answers and Escape cancels.
#[test]
fn the_box_shows_what_is_waited_for_and_answers() {
    let (Some(mut w), Some(polkit)) = (World::new(), program("YGGDRASIL_TEST_POLKIT")) else { return };
    let _l = limit(180, "the box");
    let shot = |w: &World, name: &str| {
        if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
            std::thread::sleep(Duration::from_secs(2));
            w.comp.screenshot("HEADLESS-1").save(&Path::new(&dir).join(format!("{name}.png")));
        }
    };
    let drawn = |w: &World| w.comp.window("yggdrasil-logout").is_some_and(|b| b.size == (480, 270));
    // it writes down what it says to the compositor
    let wire = format!("exec '{}' \"$@\" 2>> '{}'", polkit.display(), w.path("wire").display());
    w.stand_in("yggdrasil-polkit", &format!("#!/bin/sh\nexport WAYLAND_DEBUG=client\n{wire}\n"));
    w.holds(&[UPDATE]);
    let mut child = w.start("reboot");
    w.until(60, "the box, drawn", drawn);
    assert_eq!(w.comp.window("yggdrasil-logout").unwrap().title, "Programs are being updated");
    shot(&w, "hold-update");
    w.comp.must("key Return");
    w.waits(3, &mut child);
    // nothing new to say, nothing drawn
    let pictures = |w: &World| w.read("wire").matches(".commit()").count();
    let before = pictures(&w);
    w.waits(8, &mut child);
    assert_eq!(pictures(&w) - before, 0, "{}", w.read("wire").lines().rev().take(20).collect::<Vec<_>>().join("\n"));
    // the button at the bottom left: the box goes, polkit is asked (no password here), and the box is back
    let at = w.comp.window("yggdrasil-logout").unwrap().at;
    w.comp.must(&format!("pointer {} {}", at.0 + 70, at.1 + 230));
    w.comp.must("click left");
    w.until(20, "polkit is asked", |w| w.read("calls").contains("pkcheck"));
    w.until(60, "the box again", drawn);
    shot(&w, "hold-refused");
    let why = "why ".repeat(100);
    w.holds(&[&format!(r#""shutdown" "Another program with quite a long name for itself, much too long" "{why}" "block" 1000 99"#)]);
    shot(&w, "hold-other");
    w.write("pacman.log", HALFWAY);
    w.holds(&[]);
    // the dock and Alt+Tab show the window by its title
    let titled = |w: &World, title: &str| w.comp.window("yggdrasil-logout").is_some_and(|b| b.title == title);
    w.until(10, "the box's title", |w| titled(w, "The update may not have finished"));
    w.waits(12, &mut child);
    shot(&w, "hold-broke-off");
    w.write("pacman.log", COMPLETED);
    w.until(20, "the box's title at the end", |w| titled(w, "The update has ended"));
    shot(&w, "hold-ended");
    // cancelled in the last seconds
    w.comp.must("key Escape");
    assert_eq!(w.ends(20, &mut child), 1);
    assert!(w.window.is_some() && w.after_session().is_empty());
}
