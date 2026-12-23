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
        w.stand_in("pkcheck", &format!("{note}[ -e \"$d/password\" ]\n"));
        w.stand_in(
            "busctl",
            &format!(
                "#!/bin/sh\nd='{}'\necho >> \"$d/asked\"\n[ -e \"$d/slow\" ] && exec /usr/bin/sleep 60\nexec /usr/bin/cat \"$d/holds\"\n",
                w.comp.dir.display()
            ),
        );
        // the box: writes down what it is to show, and gives the answer a test left for it
        w.stand_in(
            "yggdrasil-polkit",
            &format!(
                "{note}while read -r l; do echo \"$l\" >> \"$d/box\"\n\
                 if read -r a < \"$d/answer\"; then /usr/bin/rm \"$d/answer\"; echo \"$a\"; exit; fi 2> /dev/null; done\n"
            ),
        );
        w.holds(&[]);
        w.write("state.json", r#"{"done":61,"packages":290,"text":"Updating 61/290","title":"Software update"}"#);
        w.write(
            "pacman.log",
            "[2026-12-22T18:00:01+0000] [ALPM] transaction started\n[2026-12-22T18:00:09+0000] [ALPM] transaction completed\n",
        );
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

    fn start(&self, verb: &str) -> Child {
        let mut cmd = Command::new(&self.logout);
        cmd.env_clear()
            .env("PATH", self.path("bin"))
            .env("HOME", self.path("home"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("WAYLAND_DISPLAY", self.comp.wayland.file_name().unwrap())
            .env("YGGDRASIL_HOLD_PROGRESS", self.path("state.json"))
            .env("YGGDRASIL_HOLD_LOG", self.path("pacman.log"))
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
    w.until(10, "the hold is gone", |w| w.read("box").contains("restarts in a few seconds"));
    w.holds(&[UPDATE]);
    w.waits(10, &mut child);
    assert_eq!(w.after_session(), "");
    w.holds(&[]);
    assert_eq!(w.ends(40, &mut child), 0);
    assert!(w.window.is_none(), "the window was asked to close, and only now");
    assert_eq!(w.after_session(), "reboot\n");
    let calls = w.read("calls");
    assert!(!calls.contains("systemctl") && !calls.contains("notify-send") && !calls.contains("pkcheck"), "{calls}");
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
    w.write("password", "");
    w.write("answer", "anyway\n");
    assert_eq!(w.ends(30, &mut child), 0);
    assert!(w.window.is_none(), "the window was asked to close");
    let calls = w.read("calls");
    // polkit keeps the answer for the process that asked, so the same one restarts the computer
    let ask =
        format!("pkcheck [--action-id] [org.freedesktop.login1.reboot-ignore-inhibit] [--process] [{pid}] [--allow-user-interaction]\n");
    assert_eq!(calls.matches(&ask).count(), 2, "{calls}");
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
    w.write("pacman.log", "[2026-12-22T18:00:01+0000] [ALPM] transaction started\n[2026-12-22T18:00:02+0000] [ALPM] removed linux (1-1)\n");
    w.holds(&[]);
    w.until(20, "the question", |w| w.read("box").contains("The update did not finish\t"));
    w.waits(10, &mut child);
    assert_eq!(w.read("calls").matches("notify-send").count(), 1);
    // nothing holds any more: no password is needed for what is asked now
    w.write("answer", "anyway\n");
    assert_eq!(w.ends(20, &mut child), 0);
    assert_eq!(w.after_session(), "reboot\n");
    assert!(!w.read("calls").contains("pkcheck"));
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
    std::fs::remove_file(w.path("bin/yggdrasil-polkit")).unwrap();
    std::os::unix::fs::symlink(&polkit, w.path("bin/yggdrasil-polkit")).unwrap();
    w.holds(&[UPDATE]);
    let mut child = w.start("reboot");
    w.until(60, "the box, drawn", drawn);
    assert_eq!(w.comp.window("yggdrasil-logout").unwrap().title, "Programs are being updated");
    shot(&w, "hold-update");
    w.comp.must("key Return");
    w.waits(3, &mut child);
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
    w.write("pacman.log", "[2026-12-22T18:00:01+0000] [ALPM] transaction started\n");
    w.holds(&[]);
    w.waits(12, &mut child);
    shot(&w, "hold-broke-off");
    w.comp.must("key Escape");
    assert_eq!(w.ends(20, &mut child), 1);
    assert!(w.window.is_some() && w.after_session().is_empty());
}
