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

/// The rest of the stand-in for `busctl`: the user manager, which writes down the process that it takes out of its unit (after that
/// the update ends, when a test left `ends_then`), and what logind does with the computer's power button.
const MANAGERS: &str = r#"case "$*" in
--user*" StartTransientUnit "*" PIDs au 1 "*) echo "${14}" >> "$d/moved"
    [ -e "$d/ends_then" ] && echo 'a(ssssuu) 0' > "$d/holds"; exit 0 ;;
*" HandlePowerKey") exec /usr/bin/cat "$d/button" ;;
esac
"#;

/// The box's title once nothing is in the way any more.
fn ready(verb: &str) -> &'static str {
    match verb {
        "logout" => "Ready to log out",
        "poweroff" => "Ready to shut down",
        _ => "Ready to restart",
    }
}

/// A session with one window, whose program closes when it is asked to, and the made-up system around yggdrasil-logout.
struct World {
    comp: Compositor,
    client: Client,
    window: Option<Window>,
    /// Its program takes its time to close.
    busy: bool,
    logout: PathBuf,
}

impl World {
    fn new() -> Option<World> {
        World::on("1280x720")
    }

    /// The same on a screen of this size.
    fn on(size: &str) -> Option<World> {
        let logout = program("YGGDRASIL_TEST_LOGOUT")?;
        let comp = Compositor::start(&["--size", size]);
        let mut client = comp.connect();
        let window = client.window("test.editor", "notes.txt - Editor");
        client.draw(&window, (400, 300), 0xff0000ff);
        let w = World { comp, client, window: Some(window), busy: false, logout };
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
                "#!/bin/sh\nd='{}'\n{MANAGERS}echo >> \"$d/asked\"\n[ -e \"$d/slow\" ] && exec /usr/bin/sleep 60\nexec /usr/bin/cat \"$d/holds\"\n",
                w.comp.dir.display()
            ),
        );
        // the box: writes down what it is to show, and gives the answer a test left for it at any moment, or in `last` for the
        // one in which it is closed. (On a busy computer the time runs out in the middle of a line.)
        w.stand_in(
            "yggdrasil-polkit",
            &format!(
                "{}while :; do\nif IFS= read -r -t 0.05 l; then shown=$part$l; part=; echo \"$shown\" >> \"$d/box\"\n\
                 elif [ $? -lt 128 ]; then /usr/bin/cat \"$d/last\"; exit; else part=$part$l; fi\n\
                 if [ \"$shown\" ] && read -r a < \"$d/answer\"; then /usr/bin/rm \"$d/answer\"; echo \"$a\"; exit; fi\n\
                 done 2> /dev/null\n",
                note.replace("/bin/sh", "/bin/bash")
            ),
        );
        w.holds(&[]);
        w.write("state.json", r#"{"done":61,"packages":290,"text":"Updating 61/290","title":"Software update"}"#);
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

    /// The last update left something to repair, or no longer does.
    fn broken(&self, is: bool) {
        if is {
            self.write("note.json", NOTE);
        } else {
            std::fs::remove_file(self.path("note.json")).unwrap();
        }
    }

    /// The person presses a button of the box.
    fn press(&self, button: &str) {
        self.write("answer", &format!("{button}\n"));
    }

    /// How many boxes there have been.
    fn boxes(&self) -> usize {
        self.read("calls").matches("yggdrasil-polkit [--wait]").count()
    }

    /// The box's newest line begins with `title`.
    fn says(&self, title: &str) -> bool {
        self.read("box").lines().last().is_some_and(|l| l.starts_with(&format!("{title}\t")))
    }

    /// yggdrasil-logout once it waits for an update.
    fn start_held(&mut self, verb: &str) -> Child {
        self.holds(&[UPDATE]);
        let child = self.start(verb);
        self.until(10, "the box", |w| w.read("box").starts_with("Updates in progress\t"));
        child
    }

    /// yggdrasil-logout once it asks because the last update left something to repair.
    fn start_broken(&mut self, verb: &str) -> Child {
        self.broken(true);
        let child = self.start(verb);
        self.until(10, "the question", |w| w.read("box").starts_with(BROKEN));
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
            .env("YGGDRASIL_HOLD_NOTE", self.path("note.json"))
            .env("YGGDRASIL_START_ONCE", "/usr/bin/os-start-once")
            // for the box itself: drawn in software
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("__EGL_VENDOR_LIBRARY_FILENAMES", "/usr/share/glvnd/egl_vendor.d/50_mesa.json")
            .env("WGPU_BACKEND", "gl")
            .arg(verb)
            .stdin(Stdio::null());
        dies_with_test(&mut cmd).spawn().unwrap()
    }

    fn close_asked(&self) -> bool {
        self.window.as_ref().is_some_and(|w| self.client.state.wins[w.index].close_asked)
    }

    /// The window's program does what it is asked to.
    fn serve(&mut self) {
        let _ = self.client.queue.roundtrip(&mut self.client.state);
        if !self.busy && self.close_asked() {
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
        let (end, open) = (Instant::now() + Duration::from_secs(secs), self.window.is_some());
        while Instant::now() < end {
            self.serve();
            assert!(self.window.is_some() == open, "the window is still open");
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

/// What the operating system leaves when this computer may not start again, as it writes it, and how the box begins that shows it.
const NOTE: &str = r#"{"command":"run0 labyrinth-package-hold repair","packages":["linux"],"text":"The last update did not finish what linux starts with. Please do not restart, switch off or hibernate before that is repaired.","title":"This computer may not start again"}"#;
const BROKEN: &str = "This computer may not start again\tThe last update did not finish what linux starts with. \
                      Please do not restart, switch off or hibernate before that is repaired.\trun0 labyrinth-package-hold repair\t";

const BOX: &str = "Updates in progress\t61 of 290 complete. Your computer will restart when the updates are finished.\t\t\
                   If you restart now, your computer might not start again.\tRestart anyway\t210\n";

/// The box's width at the usual text size; it is as high as its words.
const WIDTH: i32 = 480;

/// A program of this person's that holds the shutdown and sleep.
fn copy() -> String {
    format!(r#""shutdown:sleep" "Minos" "Copying 3 files" "block" {} 99"#, std::fs::metadata("/proc/self").unwrap().uid())
}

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
    w.until(10, "the last steps", |w| {
        w.read("box").contains("\tFinishing up. Your computer will restart when the updates are finished.\t")
    });
    std::fs::write(w.path("state.json"), "{\"done\":29").unwrap();
    w.until(10, "a damaged file", |w| w.read("box").contains("progress\tYour computer will restart when the updates are finished.\t"));
    // between two transactions nothing holds for a moment: that is not the end
    w.holds(&[]);
    w.until(10, "the hold is gone", |w| w.read("box").contains("Ready to restart\tYour computer will restart in a few seconds.\t"));
    w.holds(&[UPDATE]);
    w.waits(10, &mut child);
    assert_eq!(w.after_session(), "");
    w.holds(&[]);
    assert_eq!(w.ends(40, &mut child), 0);
    assert!(w.window.is_none(), "the window was asked to close, and only now");
    assert_eq!(w.after_session(), "reboot\n");
    let (calls, shown) = (w.read("calls"), w.read("box"));
    assert!(!calls.contains("systemctl") && !calls.contains("pkcheck"), "{calls}");
    // for whoever went on working on another desktop: once, though the box said it after the first transaction too
    let notice = "notify-send [-a] [Desktop] [-u] [critical] [-i] [dialog-warning] [--] [Ready to restart] [Your computer will restart in a few seconds.]\n";
    assert_eq!((calls.matches(notice).count(), calls.matches("notify-send").count()), (1, 1), "{calls}");
    assert_eq!(shown.matches("Ready to restart\t").count(), 2, "{shown}");
    let lines: Vec<&str> = shown.lines().collect();
    assert!(lines.windows(2).all(|l| l[0] != l[1]), "a line is a picture drawn, so it comes only when it is new: {shown}");
    assert_eq!(calls.matches("yggdrasil-polkit [--wait]").count(), 1, "one box for the whole wait: {calls}");
    assert!(calls.contains("[echo] [reboot waits: Updates in progress. 61 of 290 complete.]"), "{calls}");
}

/// The update that a restart into a restore point waits for takes that one out of the boot menu: nothing says before that the computer
/// restarts.
#[test]
fn a_restart_into_a_restore_point_promises_nothing_before_the_boot_menu_was_asked() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "a restart into a restore point");
    w.stand_in(
        "pkexec",
        &format!("#!/bin/sh\necho \"pkexec $*\" >> '{}/calls'\necho '{{\"points\":[7],\"chosen\":null}}'\n", w.comp.dir.display()),
    );
    let mut child = w.start_held("reboot-once");
    w.holds(&[]);
    let text = "Your computer will restart in a few seconds if the restore point is still in the boot menu.";
    w.until(10, "the hold is gone", |w| w.read("box").contains(&format!("Checking your restore point\t{text}\t")));
    assert_eq!(w.ends(40, &mut child), 1);
    assert!(w.window.is_some() && !w.close_asked() && w.after_session().is_empty());
    let (calls, shown) = (w.read("calls"), w.read("box"));
    assert!(!calls.contains("Ready to restart") && !shown.contains("Ready to restart"), "{calls}{shown}");
    assert_eq!(calls.matches("[--] [Checking your restore point]").count(), 1, "{calls}");
    assert_eq!(calls.matches("[--] [Your computer wasn't restarted]").count(), 1, "{calls}");
    assert!(calls.contains("os-start-once cancel"), "{calls}");
}

/// The copy has ended, which a notice said, and then an update takes the hold: that this has ended too is told again.
#[test]
fn each_thing_that_has_ended_is_told() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "each end");
    let copy = copy();
    let told = |w: &World| w.read("calls").matches("[--] [Ready to restart]").count();
    w.holds(&[&copy]);
    let mut child = w.start("reboot");
    w.until(10, "the copy", |w| w.says("Waiting for Minos"));
    w.holds(&[]);
    w.until(10, "its end is told", |w| told(w) == 1);
    w.holds(&[UPDATE]);
    w.until(10, "the update", |w| w.says("Updates in progress"));
    w.holds(&[]);
    w.until(10, "its end is told too", |w| told(w) == 2);
    assert_eq!(w.ends(40, &mut child), 0);
    assert_eq!(told(&w), 2, "{}", w.read("calls"));
}

/// No box can draw and logind is silent: a notice says that the system is asked, once.
#[test]
fn without_a_box_a_silent_logind_is_told() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "no box, silent");
    w.stand_in("yggdrasil-polkit", "#!/bin/sh\nexit 1\n");
    w.holds(&[UPDATE]);
    let mut first = w.start("reboot");
    w.until(10, "the update", |w| w.read("calls").contains("[--] [Updates in progress]"));
    w.holds(&[]);
    w.until(10, "its end", |w| w.read("calls").contains("[--] [Ready to restart]"));
    w.write("slow", "");
    let mut next = w.start("poweroff");
    let asks = "[--] [Checking if it's safe to shut down] [Waiting for the system to respond.]";
    w.until(40, "the silence", |w| w.read("calls").contains(asks));
    w.waits(6, &mut next);
    assert_eq!(w.read("calls").matches(asks).count(), 1, "{}", w.read("calls"));
    assert_eq!(w.ends(20, &mut first), 1, "the newer call counts");
    std::fs::remove_file(w.path("slow")).unwrap();
    w.ends(40, &mut next);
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
    assert!(
        w.read("box").contains("Your computer will shut down when the updates are finished.\t\tIf you shut down now, your computer"),
        "{}",
        w.read("box")
    );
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
    assert!(w.read("box").contains("Only an administrator can restart now."), "{}", w.read("box"));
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
        w.read("box").starts_with("Waiting for Mi nos\tCopying 3 files [31m. Your computer will shut down when it's finished.\t")
    });
    w.waits(3, &mut first);
    // Log out chosen meanwhile: the person's own program ends with the session, so that waits too, and the first call gives way
    let mut second = w.start("logout");
    assert_eq!(w.ends(10, &mut first), 1);
    w.until(10, "the second box", |w| {
        w.read("box")
            .contains("You'll be logged out when it's finished.\t\tIf you log out now, it might not finish and you could lose work.")
    });
    w.waits(3, &mut second);
    // a service of the system goes on without the session: no reason to stay
    w.holds(&[&format!(r#""shutdown" "fwupd" "Firmware" "block" {} 12"#, me + 1)]);
    // (that one is still busy)
    w.until(10, "the end of the copy", |w| w.says("Ready to log out\tYou'll be logged out in a few seconds."));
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
/// in the seconds before the computer goes on. The box then says no more than what logind last said.
#[test]
fn a_logind_that_falls_silent_never_ends_the_wait_for_an_update() {
    let (Some(mut w), Some(mut other)) = (World::new(), World::new()) else { return };
    let _l = limit(170, "logind falls silent");
    let mut child = w.start_held("reboot");
    let mut out = other.start_held("logout");
    w.write("slow", "");
    other.write("slow", "");
    for _ in 0..24 {
        w.waits(1, &mut child);
        other.waits(1, &mut out);
    }
    let shown = w.read("box");
    let silent =
        "The system isn't responding\tLast status: Updates in progress. 61 of 290 complete. Your computer will restart when the updates are finished.\t\t";
    assert!(shown.lines().count() == 2 && shown.lines().last().unwrap().starts_with(silent), "{shown}");
    assert_eq!(other.read("box").lines().count(), 2, "{}", other.read("box"));
    // Restart takes the log-out's place meanwhile: it asks logind for the first time, and still knows of the update
    let mut newer = other.start("reboot");
    assert_eq!(other.ends(20, &mut out), 1);
    other.until(10, "the newer call's box", |w| {
        w.says("The system isn't responding\tLast status: Updates in progress. Your computer will restart when the updates are finished.")
    });
    other.waits(5, &mut newer);
    other.press("cancel");
    assert_eq!(other.ends(10, &mut newer), 1);
    // that call is over, and with it what it knew: nobody is kept by a silent logind now
    let mut last = other.start("poweroff");
    assert_eq!(other.ends(10, &mut last), 0);
    // logind answers: the update has ended. Silent once more, it does not say that nothing new began
    w.holds(&[]);
    std::fs::remove_file(w.path("slow")).unwrap();
    w.until(10, "the end", |w| w.read("box").contains("will restart in a few seconds"));
    w.write("slow", "");
    w.waits(14, &mut child);
    assert!(w.says("Checking if it's safe to restart\tWaiting for the system to respond."), "{}", w.read("box"));
    std::fs::remove_file(w.path("slow")).unwrap();
    w.waits(6, &mut child);
    assert_eq!(w.ends(20, &mut child), 0);
    assert_eq!(w.after_session(), "reboot\n");
}

/// The way on when logind never answers again. The button goes past a hold only where the box has named an update; else logind
/// has the last word, when it is back.
#[test]
fn with_a_silent_logind_the_button_is_the_way_on() {
    for (held, past) in [(UPDATE.to_string(), true), (copy(), false), (String::new(), false)] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(90, "a silent logind and the button");
        w.write("password", "");
        let mut child = w.start_held("reboot");
        w.holds(&if held.is_empty() { vec![] } else { vec![held.as_str()] });
        w.until(10, "what logind says last", |w| past || w.says("Waiting for Minos") || held.is_empty() && w.says("Ready to restart"));
        w.write("slow", "");
        // pressed before the box says so: it says so first
        w.press("anyway");
        w.until(20, "the box again", |w| w.boxes() == 2 && w.read("box").lines().last().unwrap().contains("respond"));
        // (that the system is only asked once more is no news)
        assert!(!w.read("calls").contains("[Checking if"), "{}", w.read("calls"));
        w.waits(3, &mut child);
        assert!(!w.read("calls").contains("pkcheck"), "{}", w.read("calls"));
        w.press("anyway");
        assert_eq!(w.ends(40, &mut child), 0);
        let calls = w.read("calls");
        assert_eq!((calls.contains("pkcheck"), calls.contains("systemctl [reboot] [-i]")), (past, past), "{calls}");
        assert_eq!(w.after_session(), if past { "" } else { "reboot\n" });
    }
}

/// Cancel in the last look at logind, and in the moment in which the box is closed because the computer goes on.
#[test]
fn a_cancel_counts_for_as_long_as_there_is_a_box() {
    for late in [false, true] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(60, "a late cancel");
        let mut child = w.start_held("reboot");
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
        assert!(w.read("calls").contains("[reboot canceled while it waited]"), "{}", w.read("calls"));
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
    assert!(
        calls.contains("[Updates in progress] [61 of 290 complete. Your computer will restart when the updates are finished.]\n"),
        "{calls}"
    );
    // nobody would know why the computer stays on
    w.broken(true);
    w.holds(&[]);
    let notice = "[This computer may not start again] [The last update did not finish what linux starts with. Please do not restart, \
                  switch off or hibernate before that is repaired. To fix this, run this command in a terminal: run0 labyrinth-package-hold repair]\n";
    w.until(20, "a notice of what is left to repair", |w| w.read("calls").contains(notice));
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
    let shown = "Updates in progress\t61 of 290 complete. Also waiting for Backup. Your computer will restart when they're finished.\t";
    w.until(20, "the box", |w| w.read("box").starts_with(shown));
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
    let mut first = w.start_held("reboot");
    w.press("anyway");
    w.until(10, "the password's box", |w| w.read("calls").contains("pkcheck"));
    let mut second = w.start("poweroff");
    assert_eq!(w.ends(10, &mut first), 1);
    w.write("answer", "cancel\n");
    assert_eq!(w.ends(10, &mut second), 1);
    w.write("password", "");
    w.serve();
    assert!(w.window.is_some() && !w.read("calls").contains("systemctl"), "{}", w.read("calls"));
}

/// Shut down takes the place of a waiting Restart just as the update stops holding: what follows may be one more part of it, so the
/// newer call gives it the same few seconds.
#[test]
fn a_newer_call_keeps_the_pause_after_an_update() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "the pause of a newer call");
    let mut first = w.start_held("reboot");
    // (while logind keeps the first one waiting it has not seen the end)
    w.write("slow", "");
    w.waits(3, &mut first);
    w.holds(&[]);
    std::fs::remove_file(w.path("slow")).unwrap();
    let mut second = w.start("poweroff");
    assert_eq!(w.ends(10, &mut first), 1);
    w.until(10, "the pause", |w| w.says("Ready to shut down\tYour computer will shut down in a few seconds."));
    w.waits(5, &mut second);
    assert_eq!(w.ends(20, &mut second), 0);
    assert_eq!(w.after_session(), "poweroff\n");
}

/// The notes in the runtime folder cannot be written (it is full): Restart is still a restart.
#[test]
fn a_restart_is_not_lost_when_its_notes_cannot_be_written() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "no notes");
    std::os::unix::fs::symlink("/proc/version", w.path("run/yggdrasil-logout.pid")).unwrap();
    std::fs::create_dir(w.path("run/yggdrasil-after-session")).unwrap();
    let mut child = w.start_held("reboot");
    let pid = child.id();
    w.waits(5, &mut child);
    w.holds(&[]);
    w.ends(30, &mut child);
    // the session's start would not know, so it is done from here
    assert!(w.window.is_none() && w.read("calls").ends_with(&format!("\n{pid} systemctl [reboot]\n")), "{}", w.read("calls"));
}

/// The box says what the operating system says of it, the command on its own, and goes on only when it is repaired or by its button.
#[test]
fn after_an_update_that_broke_off_it_asks_and_without_the_box_a_notice_says_it() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(150, "an update that broke off");
    let gui = w.path("bin/yggdrasil-polkit");
    std::fs::rename(&gui, w.path("no-box")).unwrap();
    w.holds(&[UPDATE]);
    let mut child = w.start("reboot");
    // (the stand-in writes a line piece by piece)
    let notice = "[Updates in progress] [61 of 290 complete. Your computer will restart when the updates are finished.]\n";
    w.until(10, "the notice", |w| w.read("calls").contains(notice));
    std::fs::rename(w.path("no-box"), &gui).unwrap();
    w.until(20, "the box, tried again", |w| w.read("box").contains(BOX));
    // (the note is there before the hold goes)
    w.broken(true);
    w.waits(3, &mut child);
    assert!(!w.read("box").contains(BROKEN), "an update still holds: {}", w.read("box"));
    w.holds(&[]);
    let question = format!("{BROKEN}If you restart now, your computer might not start again.\tRestart anyway\t\n");
    w.until(20, "the question", |w| w.read("box").ends_with(&question));
    w.waits(10, &mut child);
    // the repair, which ends as badly
    w.holds(&[UPDATE]);
    w.until(20, "a second update", |w| w.says("Updates in progress"));
    w.waits(3, &mut child);
    w.holds(&[]);
    w.until(20, "the question again", |w| w.read("box").ends_with(&question));
    w.waits(12, &mut child);
    let calls = w.read("calls");
    let notice = "[This computer may not start again] [The last update did not finish what linux starts with.";
    assert_eq!((calls.matches(notice).count(), calls.matches("notify-send").count()), (1, 2), "each thing once: {calls}");
    // nothing holds any more: no password is needed for what is asked now
    w.press("anyway");
    assert_eq!(w.ends(20, &mut child), 0);
    assert_eq!(w.after_session(), "reboot\n");
    assert!(!w.read("calls").contains("pkcheck") && !w.read("calls").contains("systemctl"), "{}", w.read("calls"));
}

/// Restart chosen long after that update, by a call that has seen none: it asks all the same, and the repair is waited for.
#[test]
fn a_restart_chosen_after_a_broken_update_asks_and_goes_on_once_it_is_repaired() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "asked at the first look");
    let mut child = w.start_broken("poweroff");
    w.waits(10, &mut child);
    assert!(!w.read("calls").contains("notify-send"), "the box is there: {}", w.read("calls"));
    w.holds(&[UPDATE]);
    w.until(10, "the repair", |w| {
        w.says("Updates in progress\t61 of 290 complete. Your computer will shut down when the updates are finished.")
    });
    w.broken(false);
    w.holds(&[]);
    w.until(10, "its end", |w| w.says("Ready to shut down\tYour computer will shut down in a few seconds."));
    assert_eq!(w.ends(30, &mut child), 0);
    assert_eq!(w.after_session(), "poweroff\n");
    // gone without an update: somebody looked again, or went back to the version before
    let Some(mut w) = World::new() else { return };
    let mut child = w.start_broken("logout");
    w.broken(false);
    w.until(10, "nothing in the way", |w| w.says("Ready to log out\tYou'll be logged out in a few seconds."));
    assert_eq!(w.ends(30, &mut child), 0);
}

/// The note does not need logind: a silent one keeps nobody, and still the box asks. And a note that cannot be read is one.
#[test]
fn the_note_counts_with_a_silent_logind_and_when_it_cannot_be_read() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "a silent logind and the note");
    w.write("slow", "");
    w.broken(true);
    let mut child = w.start("reboot");
    w.until(10, "the question", |w| {
        w.read("box").contains(" hibernate before that is repaired. The system isn't responding.\trun0 labyrinth-package-hold repair\t")
    });
    w.waits(5, &mut child);
    std::fs::remove_file(w.path("slow")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", w.path("new")).unwrap();
    std::fs::rename(w.path("new"), w.path("note.json")).unwrap();
    w.until(10, "words of our own", |w| {
        w.says("Your computer might not start\tThe last update didn't finish correctly, and its details couldn't be read.\t")
    });
    w.waits(3, &mut child);
    w.press("anyway");
    assert_eq!(w.ends(20, &mut child), 0);
    assert_eq!(w.after_session(), "reboot\n");
}

/// A pacman that was killed before a look saw it hold: the note is there in the seconds before the computer would go on.
#[test]
fn an_update_killed_unseen_is_asked_about_too() {
    for verb in ["reboot", "logout"] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(60, "killed unseen");
        let mut child = w.start_held(verb);
        w.holds(&[]);
        w.until(20, "the pause", |w| w.says(ready(verb)));
        w.broken(true);
        w.until(5, "the question", |w| w.says("This computer may not start again"));
        w.waits(12, &mut child);
        assert!(!w.read("box").contains("Waiting for the system"), "it answered all the time: {}", w.read("box"));
    }
}

/// The box says that nothing holds, names what the last update left or only a copy, and since its last look an update has begun:
/// the button counts for what the box named, so the box names the new thing first. (Two of these warn with the same sentence.)
#[test]
fn a_button_does_not_end_the_session_against_an_update_the_box_has_not_named() {
    let titles = |verb| ["This computer may not start again", ready(verb), "Waiting for Minos"];
    for (verb, title) in ["reboot", "poweroff", "logout"].into_iter().flat_map(|verb| titles(verb).map(|t| (verb, t))) {
        let Some(mut w) = World::new() else { return };
        let _l = limit(60, "an update the box has not named");
        w.write("password", "");
        let mut child = w.start_held(verb);
        match title {
            "Waiting for Minos" => w.holds(&[&copy()]),
            _ => {
                w.write(if title == titles(verb)[0] { "note.json" } else { "no-note" }, NOTE);
                w.holds(&[]);
            }
        }
        w.until(20, "what the box says", |w| w.says(title));
        w.holds(&[UPDATE]);
        w.press("anyway");
        w.until(10, "a box that says so", |w| w.boxes() == 2 && w.says("Updates in progress"));
        w.waits(3, &mut child);
        assert!(!w.read("calls").contains("pkcheck"), "{verb}, {title}: {}", w.read("calls"));
        // pressed again, now that it says what holds
        w.press("anyway");
        assert_eq!(w.ends(20, &mut child), 0);
        let calls = w.read("calls");
        assert_eq!(calls.contains(&format!("systemctl [{verb}] [-i]")), verb != "logout", "{calls}");
    }
}

/// An update begins after the press, while the password is typed or the windows close: the box has not named it, so nothing goes
/// past it, and the box is back.
#[test]
fn an_update_that_begins_after_the_press_is_not_cut_off() {
    for (verb, closing) in [("reboot", false), ("poweroff", true), ("logout", true)] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(90, "an update after the press");
        let d = w.comp.dir.display().to_string();
        w.stand_in(
            "pkcheck",
            &format!("#!/bin/sh\necho pkcheck >> '{d}/calls'\nwhile [ ! -e '{d}/password' ]; do /usr/bin/sleep 0.05; done\n"),
        );
        w.holds(&[&copy()]);
        w.busy = true;
        let mut child = w.start(verb);
        w.until(10, "the box", |w| w.says("Waiting for Minos"));
        w.press("anyway");
        if verb != "logout" {
            w.until(10, "the password's box", |w| w.read("calls").contains("pkcheck"));
        }
        if closing {
            w.write("password", "");
            w.until(10, "the windows close", |w| w.close_asked());
        }
        w.holds(&[&copy(), UPDATE]);
        w.write("password", "");
        w.busy = false;
        let shown = "Updates in progress\t61 of 290 complete. Also waiting for Minos. ";
        w.until(10, "a box that names it", |w| w.boxes() == 2 && w.read("box").lines().last().unwrap().starts_with(shown));
        w.waits(3, &mut child);
        assert_eq!((w.window.is_none(), w.after_session().as_str()), (closing, ""));
        assert!(!w.read("calls").contains("systemctl") && !w.read("calls").contains("past the hold"), "{}", w.read("calls"));
        // it goes on by itself, as it was chosen
        w.holds(&[]);
        assert_eq!(w.ends(40, &mut child), 0);
        assert_eq!(w.after_session(), if verb == "logout" { "".into() } else { format!("{verb}\n") });
    }
}

/// Pressed in the pause between two parts of an update, right before the second one holds.
#[test]
fn a_press_in_a_pause_is_no_way_past_what_begins_then() {
    for verb in ["reboot", "logout"] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(60, "pressed in the pause");
        w.write("password", "");
        w.busy = true;
        let mut child = w.start_held(verb);
        w.holds(&[]);
        w.until(20, "the pause", |w| w.says(ready(verb)));
        w.press("anyway");
        w.until(10, "the windows close", |w| w.close_asked());
        w.holds(&[UPDATE]);
        w.busy = false;
        w.until(10, "a box that names it", |w| w.boxes() == 2 && w.says("Updates in progress"));
        w.waits(3, &mut child);
        let calls = w.read("calls");
        assert!(w.after_session().is_empty() && !calls.contains("pkcheck") && !calls.contains("systemctl"), "{calls}");
    }
}

/// What holds ends while the password is typed: nothing is passed then, and the session's end is the usual one.
/// logind takes a moment to answer, and the button is pressed in that moment: the box still says the old thing.
#[test]
fn a_press_while_logind_is_asked_counts_for_what_the_box_says() {
    let copy = copy();
    for (verb, title, holds) in [("logout", ready("logout"), vec![]), ("poweroff", "Waiting for Minos", vec![copy.as_str()])] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(90, "a press while logind is asked");
        w.write("password", "");
        let mut child = w.start_held(verb);
        w.holds(&holds);
        w.until(10, "the old words", |w| w.says(title));
        // it says what is so when it answers
        let d = w.comp.dir.display().to_string();
        w.stand_in("busctl", &format!("#!/bin/sh\necho >> '{d}/asked'\n/usr/bin/sleep 0.5\nexec /usr/bin/cat '{d}/holds'\n"));
        w.holds(&[UPDATE]);
        let asked = w.read("asked").lines().count();
        w.until(10, "the next look", |w| w.read("asked").lines().count() > asked);
        w.press("anyway");
        w.until(10, "a box that names it", |w| w.boxes() == 2 && w.says("Updates in progress"));
        w.waits(2, &mut child);
        assert!(!w.read("calls").contains("systemctl"), "{}", w.read("calls"));
        w.press("cancel");
        assert_eq!(w.ends(10, &mut child), 1);
    }
}

/// logind says nothing when Log out is chosen, and is back while the windows close.
#[test]
fn a_logind_that_was_silent_is_asked_again_once_the_windows_have_closed() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "asked again");
    w.busy = true;
    // it is known from the call before this one that an update holds
    let mut child = w.start_held("reboot");
    w.write("slow", "");
    let mut newer = w.start("logout");
    assert_eq!(w.ends(10, &mut child), 1);
    w.until(20, "the silence is named", |w| w.says("The system isn't responding"));
    w.press("anyway");
    w.until(20, "the windows close", |w| w.close_asked());
    std::fs::remove_file(w.path("slow")).unwrap();
    w.holds(&[&copy(), UPDATE]);
    w.busy = false;
    w.until(20, "a box that names what holds by now", |w| {
        w.says("Updates in progress") && w.read("box").contains("Also waiting for Minos.")
    });
    w.waits(2, &mut newer);
    w.press("cancel");
    assert_eq!(w.ends(10, &mut newer), 1);
    assert!(w.comp.ctl("windows").is_ok(), "the session goes on");
}

/// The same with nothing known before: no box has come, and the session does not end against an update either.
#[test]
fn a_log_out_chosen_while_logind_is_silent_does_not_cut_an_update_off() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "a silent moment");
    w.busy = true;
    w.holds(&[UPDATE]);
    w.write("slow", "");
    let mut child = w.start("logout");
    w.until(20, "the windows close", |w| w.close_asked());
    std::fs::remove_file(w.path("slow")).unwrap();
    w.busy = false;
    w.until(20, "a box that names it", |w| w.says("Updates in progress"));
    w.waits(2, &mut child);
    w.holds(&[]);
    assert_eq!(w.ends(40, &mut child), 0);
}

/// Something else is chosen while the windows of the first choice close, one of them slowly: the newer one counts, also cancelled.
#[test]
fn what_is_chosen_while_the_windows_close_counts() {
    for cancel in [false, true] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(90, "chosen while the windows close");
        w.busy = true;
        let mut first = w.start_held("reboot");
        w.holds(&[]);
        w.until(30, "the windows close", |w| w.close_asked());
        let boxes = w.boxes();
        let mut second = w.start("poweroff");
        assert_eq!(w.ends(5, &mut first), 1, "the first gives way at once");
        w.until(10, "the newer box", |w| w.boxes() > boxes);
        if cancel {
            w.press("cancel");
        } else {
            w.busy = false;
        }
        assert_eq!(w.ends(30, &mut second), i32::from(cancel));
        assert_eq!(w.after_session(), if cancel { "" } else { "poweroff\n" });
        assert_eq!(w.comp.ctl("windows").is_ok(), cancel, "the session");
        assert!(!w.read("calls").contains("Couldn't"), "{}", w.read("calls"));
    }
}

/// The copy ends as the button is pressed, so no password is asked, and another one of the same program begins while the windows close.
#[test]
fn a_way_past_a_hold_needs_the_password_that_was_asked_for_it() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "a way past");
    w.busy = true;
    let copy = copy();
    w.holds(&[&copy]);
    let mut child = w.start("reboot");
    w.until(10, "the box", |w| w.says("Waiting for Minos"));
    w.press("anyway");
    w.until(10, "refused", |w| w.read("box").contains("Only an administrator can restart now."));
    w.holds(&[]);
    w.until(10, "nothing holds", |w| w.says("Ready to restart"));
    assert!(!w.read("box").lines().last().unwrap().contains("administrator"), "{}", w.read("box"));
    w.holds(&[&copy]);
    w.until(10, "it is named again", |w| w.says("Waiting for Minos"));
    w.write("password", "");
    w.holds(&[]);
    w.press("anyway");
    w.until(20, "the windows close", |w| w.close_asked());
    w.holds(&[&copy]);
    let boxes = w.boxes();
    w.busy = false;
    w.until(20, "a box that names it", |w| w.boxes() > boxes && w.says("Waiting for Minos"));
    assert!(!w.read("calls").contains("systemctl"), "{}", w.read("calls"));
    w.press("cancel");
    assert_eq!(w.ends(10, &mut child), 1);
}

#[test]
fn a_hold_that_ends_meanwhile_needs_no_way_past_it() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "the hold ends meanwhile");
    let d = w.comp.dir.display().to_string();
    w.stand_in("pkcheck", &format!("#!/bin/sh\necho pkcheck >> '{d}/calls'\necho 'a(ssssuu) 0' > '{d}/holds'\n"));
    let mut child = w.start_held("reboot");
    w.press("anyway");
    assert_eq!(w.ends(20, &mut child), 0);
    assert_eq!(w.after_session(), "reboot\n");
    assert!(w.read("calls").contains("pkcheck") && !w.read("calls").contains("systemctl"), "{}", w.read("calls"));
}

/// Every program that holds is named, and one that comes while the box names only the other is no part of the press.
#[test]
fn a_second_program_is_named_before_the_button_goes_past_it() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "a second program");
    w.write("password", "");
    let backup = r#""shutdown" "Backup" "Saving" "block" 0 12"#;
    w.holds(&[&copy()]);
    let mut child = w.start("reboot");
    w.until(10, "the box", |w| w.says("Waiting for Minos"));
    w.holds(&[&copy(), backup]);
    w.press("anyway");
    let shown = "Minos: Copying 3 files. Backup: Saving. Your computer will restart when they're finished.";
    w.until(10, "a box that names both", |w| w.boxes() == 2 && w.says(&format!("Waiting for 2 apps\t{shown}")));
    w.waits(3, &mut child);
    assert!(!w.read("calls").contains("pkcheck"), "{}", w.read("calls"));
    // what the last update left comes with it, which the restart would find too
    w.broken(true);
    w.until(10, "the note, and what holds", |w| {
        w.read("box").lines().last().unwrap().contains("before that is repaired. Minos: Copying 3 files. Also waiting for Backup.")
    });
    w.press("anyway");
    assert_eq!(w.ends(20, &mut child), 0);
    assert!(w.read("calls").contains("systemctl [reboot] [-i]"), "{}", w.read("calls"));
}

/// Restart chosen once more while the box asks: the new box asks too.
#[test]
fn chosen_again_after_an_update_that_broke_off_it_asks_again() {
    for verb in ["reboot", "logout"] {
        let Some(mut w) = World::new() else { return };
        let _l = limit(60, "chosen again");
        let mut first = w.start_held(verb);
        w.broken(true);
        w.holds(&[]);
        w.until(20, "the question", |w| w.says("This computer may not start again"));
        let lines = w.read("box").lines().count();
        let mut second = w.start(verb);
        w.until(20, "the newer call's box", |w| w.read("box").lines().count() > lines);
        assert!(w.says("This computer may not start again"), "{}", w.read("box"));
        assert_eq!(w.ends(10, &mut first), 1);
        w.waits(5, &mut second);
        assert_eq!(w.read("calls").matches("notify-send").count(), 1, "the box is new, the news is not: {}", w.read("calls"));
        w.press("anyway");
        assert_eq!(w.ends(20, &mut second), 0);
    }
}

/// busctl ends well and prints nothing, other words, or a list that is cut off in the update's entry.
#[test]
fn text_that_is_no_list_does_not_end_the_wait() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "no list");
    let mut child = w.start_held("reboot");
    let copy = r#""shutdown" "Minos" "Copying" "block" 1000 5"#;
    for odd in ["", "Failed\n", &format!("a(ssssuu) 2 {copy} \"shutdown:sleep\" \"Softwa")] {
        w.write("holds", odd);
        w.waits(5, &mut child);
        assert_eq!(w.read("box").lines().count(), 1, "{odd:?}: {}", w.read("box"));
        // (an answer in between: a silence of ten seconds the box would say)
        w.holds(&[UPDATE]);
        w.waits(3, &mut child);
    }
}

/// The login screen may not start on half of the graphics libraries, so signing out is no way on either.
#[test]
fn a_log_out_waits_for_a_systems_update_and_asks_after_one_that_broke_off() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(60, "a log-out");
    let mut child = w.start_held("logout");
    let warning = "If you log out now, you might get a black screen, and your computer might not start again.\tLog out anyway\t";
    assert!(w.read("box").contains(warning), "{}", w.read("box"));
    w.broken(true);
    w.holds(&[]);
    w.until(10, "the question", |w| {
        w.read("box").contains(&format!("{BROKEN}If you log out now, you might get a black screen.\tLog out anyway\t"))
    });
    w.until(5, "a notice of it", |w| w.read("calls").contains("[This computer may not start again]"));
    w.waits(12, &mut child);
    w.press("cancel");
    assert_eq!(w.ends(20, &mut child), 1);
    assert!(w.window.is_some());
}

/// Hibernate in the start menu asks through this too: a hibernated computer has to start again. Nothing is closed for it.
#[test]
fn hibernate_asks_after_an_update_that_broke_off_and_closes_nothing() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(90, "hibernate");
    let mut child = w.start_broken("hibernate");
    assert!(
        w.read("box").contains("\tIf you hibernate now, your computer might not start again.\tHibernate anyway\t"),
        "{}",
        w.read("box")
    );
    w.holds(&[UPDATE]);
    w.until(10, "the repair", |w| {
        w.says("Updates in progress\t61 of 290 complete. Your computer will hibernate when the updates are finished.")
    });
    w.broken(false);
    w.holds(&[]);
    w.until(10, "its end", |w| w.says("Ready to hibernate\tYour computer will hibernate in a few seconds."));
    assert_eq!(w.ends(30, &mut child), 0);
    assert!(w.window.is_some() && !w.close_asked());
    assert!(w.read("calls").ends_with(" systemctl [hibernate]\n"), "{}", w.read("calls"));
    // its button, and a film that holds sleep by then: logind refuses, and a notice says why
    let d = w.comp.dir.display().to_string();
    w.stand_in("systemctl", &format!("#!/bin/sh\necho \"systemctl $*\" >> '{d}/calls'\nexit 1\n"));
    let mut child = w.start_broken("hibernate");
    w.press("anyway");
    assert_eq!(w.ends(20, &mut child), 1);
    let calls = w.read("calls");
    assert!(calls.contains("\nsystemctl hibernate\n"), "{calls}");
    assert!(
        calls.ends_with("notify-send [-a] [Desktop] [-i] [dialog-information] [--] [Couldn't hibernate] [The system didn't allow it.]\n"),
        "{calls}"
    );
    assert!(w.window.is_some() && !w.close_asked() && w.after_session().is_empty());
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
    let notice = "notify-send [-a] [Desktop] [-i] [dialog-information] [Couldn't go to sleep] \
                  [Updates in progress. 61 of 290 complete.]\n";
    wait_for(&w.comp, &mut p, 15, "the notice", |_| w.read("calls").contains(notice));
    assert_eq!(w.read("calls").matches("systemctl suspend\n").count(), 1, "{}", w.read("calls"));
}

/// What systemd does when the panel's unit ends: the panel and all it started are killed, except what was taken out of the unit.
fn end_unit(w: &World, p: &mut App) {
    let moved: Vec<u32> = w.read("moved").lines().map(|l| l.parse().unwrap()).collect();
    let stat = |e: std::fs::DirEntry| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
        Some((pid, stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse::<u32>().ok()?))
    };
    let all: Vec<(u32, u32)> = std::fs::read_dir("/proc").unwrap().flatten().filter_map(stat).collect();
    let mut unit = vec![p.child.id()];
    let mut i = 0;
    while i < unit.len() {
        let of = unit[i];
        unit.extend(all.iter().filter(|(pid, parent)| *parent == of && !moved.contains(pid)).map(|(pid, _)| *pid));
        i += 1;
    }
    let _ = Command::new("/usr/bin/kill").arg("-KILL").args(unit.iter().map(u32::to_string)).stderr(Stdio::null()).status();
    let _ = p.child.wait();
}

/// Restart chosen in the panel during an update, and the panel started anew while that waits: it goes on waiting, and restarts once.
/// When the person cancelled it, a new panel brings nothing of it back.
#[test]
fn a_restart_goes_on_waiting_when_the_panel_is_started_anew() {
    for cancelled in [false, true] {
        let (Some(mut w), Some(panel)) = (World::new(), program("YGGDRASIL_TEST_PANEL")) else { return };
        let _l = limit(180, "the panel is started anew");
        // the panel asks busctl for other things too: those reach the test's own bus, or none
        let (d, list) = (w.comp.dir.display().to_string(), w.path("holds").display().to_string());
        let others = format!("case \"$*\" in *ListInhibitors) exec /usr/bin/cat '{list}' ;; *) exec /usr/bin/busctl \"$@\" ;; esac");
        w.stand_in("busctl", &format!("#!/bin/sh\nd='{d}'\n{MANAGERS}{others}\n"));
        w.stand_in("yggdrasil-logout", &format!("#!/bin/sh\nexec '{}' \"$@\"\n", w.logout.display()));
        w.holds(&[UPDATE]);
        let bus = Bus::start(&w.comp.dir);
        let (path, state, note) = (format!("{}:/usr/bin", w.path("bin").display()), w.path("state.json"), w.path("note.json"));
        let env = [
            ("PATH", path.as_str()),
            ("YGGDRASIL_HOLD_PROGRESS", state.to_str().unwrap()),
            ("YGGDRASIL_HOLD_NOTE", note.to_str().unwrap()),
        ];
        let start = |w: &World| {
            let mut p = App::start(&w.comp, &panel, Some(&bus), &env);
            wait_for(&w.comp, &mut p, 60, "the bar", |c| c.layers().iter().any(|l| l.namespace == "yggdrasil-panel"));
            wait_for(&w.comp, &mut p, 20, "the panel on the bus", |_| bus.has("org.yggdrasil.Panel"));
            p
        };
        let mut p = start(&w);
        bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "Restart"]).expect("Restart");
        w.comp.wait(10, "the countdown", |c| c.focus().starts_with("layer\tyggdrasil-confirm\t"));
        w.comp.must("key Return");
        w.until(20, "the box", |w| w.read("box").starts_with(BOX));
        let pid = w.read("run/yggdrasil-logout.pid").split(' ').next().unwrap().to_string();
        let runs = || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "));
        assert!(runs());
        if cancelled {
            w.press("cancel");
            w.until(10, "the cancel", |_| !runs());
        }
        end_unit(&w, &mut p);
        let _p = start(&w);
        assert_eq!(runs(), !cancelled, "{}", w.read("calls"));
        assert!(w.window.is_some() && w.after_session().is_empty());
        w.holds(&[]);
        if cancelled {
            // (one that waits goes on eight seconds after the update)
            let end = Instant::now() + Duration::from_secs(12);
            while Instant::now() < end {
                w.serve();
                std::thread::sleep(Duration::from_millis(30));
            }
            assert!(w.window.is_some() && w.after_session().is_empty(), "{}", w.read("calls"));
        } else {
            w.until(30, "the restart", |w| w.after_session() == "reboot\n");
            assert!(w.window.is_none(), "the window was asked to close");
        }
        let calls = w.read("calls");
        assert_eq!((calls.matches("[reboot waits: ").count(), w.boxes()), (1, 1), "one restart, one box: {calls}");
        assert!(!calls.contains(" systemctl"), "{calls}");
    }
}

/// The computer's own power button, which logind refuses without a word while an update holds: the box that Shut down brings.
#[test]
fn the_power_button_brings_the_same_box_during_an_update() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(120, "the power button");
    w.write("button", "s \"poweroff\"\n");
    let mut chosen = w.start_held("poweroff");
    let menu = w.read("box");
    w.press("cancel");
    assert_eq!(w.ends(10, &mut chosen), 1);
    w.write("box", "");
    let mut button = w.start_held("power-button");
    assert_eq!(w.read("box"), menu);
    w.waits(3, &mut button);
    w.holds(&[]);
    assert_eq!(w.ends(40, &mut button), 0);
    assert!(w.window.is_none(), "the window was asked to close");
    assert_eq!(w.after_session(), "poweroff\n");
    assert!(!w.read("calls").contains(" systemctl"), "{}", w.read("calls"));
}

/// With nothing in the way logind has switched off by itself, and a logind that is silent or does something else with the button
/// gets no help. An update that ends right after the press has the same seconds to cancel in as any other.
#[test]
fn the_power_button_does_nothing_by_itself_and_ends_nothing_at_once() {
    let Some(mut w) = World::new() else { return };
    let _l = limit(120, "the power button");
    for (holds, button) in
        [("a(ssssuu) 0\n".to_string(), "poweroff"), ("nothing".into(), "poweroff"), (format!("a(ssssuu) 1 {UPDATE}\n"), "suspend")]
    {
        w.write("holds", &holds);
        w.write("button", &format!("s \"{button}\"\n"));
        let mut child = w.start("power-button");
        assert_eq!(w.ends(10, &mut child), 0);
        assert!(w.window.is_some() && !w.close_asked() && w.after_session().is_empty());
        assert_eq!((w.read("calls").as_str(), w.read("moved").as_str()), ("", ""), "{holds} {button}");
    }
    w.holds(&[UPDATE]);
    w.write("button", "s \"poweroff\"\n");
    w.write("ends_then", "");
    let mut child = w.start("power-button");
    w.until(10, "the box", |w| w.says(ready("poweroff")));
    w.waits(4, &mut child);
    w.press("cancel");
    assert_eq!(w.ends(10, &mut child), 1);
    assert!(w.window.is_some() && !w.close_asked() && w.after_session().is_empty());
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
    assert_eq!(log().matches("suspend held back: Updates in progress.").count(), 1, "{}", log());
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

/// While something is left to repair, an idle computer sleeps and does not hibernate: it would have to start again.
#[test]
fn an_idle_computer_only_suspends_while_something_is_left_to_repair() {
    let (Some(w), Some(idle)) = (World::new(), program("YGGDRASIL_TEST_IDLE")) else { return };
    let _l = limit(60, "idle, and something to repair");
    std::fs::write(w.path("home/.config/yggdrasil/idle.conf"), "mode = act\nhibernate = 2\nlights_off = no\n").unwrap();
    w.broken(true);
    let (path, note) = (w.path("bin").display().to_string(), w.path("note.json").display().to_string());
    let no_bus = format!("unix:path={}", w.path("no-system-bus").display());
    let env = [("PATH", path.as_str()), ("DBUS_SYSTEM_BUS_ADDRESS", &no_bus), ("YGGDRASIL_HOLD_NOTE", &note)];
    let mut p = App::start(&w.comp, &idle, None, &env);
    wait_for(&w.comp, &mut p, 30, "the sleep", |_| w.read("calls").contains(" systemctl ["));
    assert!(w.read("calls").contains(" systemctl [suspend]\n"), "{}", w.read("calls"));
    let log = std::fs::read_to_string(w.path("home/.local/state/yggdrasil/idle.log")).unwrap();
    assert!(log.contains("suspend instead of hibernate: This computer may not start again"), "{log}");
    // repaired: it hibernates again
    w.broken(false);
    w.comp.must("pointer 100 100");
    wait_for(&w.comp, &mut p, 20, "the hibernation", |_| w.read("calls").contains(" systemctl [hibernate]\n"));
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
    let drawn = |w: &World| w.comp.window("yggdrasil-logout").is_some_and(|b| b.size.0 == WIDTH && (120..=340).contains(&b.size.1));
    // it writes down what it says to the compositor
    let wire = format!("exec '{}' \"$@\" 2>> '{}'", polkit.display(), w.path("wire").display());
    w.stand_in("yggdrasil-polkit", &format!("#!/bin/sh\nexport WAYLAND_DEBUG=client\n{wire}\n"));
    w.holds(&[UPDATE]);
    let mut child = w.start("reboot");
    w.until(60, "the box, drawn", drawn);
    assert_eq!(w.comp.window("yggdrasil-logout").unwrap().title, "Updates in progress");
    shot(&w, "hold-update");
    w.comp.must("key Return");
    w.waits(3, &mut child);
    // nothing new to say, nothing drawn
    let pictures = |w: &World| w.read("wire").matches(".commit()").count();
    let still = |w: &mut World, child: &mut Child| {
        let before = pictures(w);
        w.waits(8, child);
        assert_eq!(pictures(w) - before, 0, "{}", w.read("wire").lines().rev().take(20).collect::<Vec<_>>().join("\n"));
    };
    still(&mut w, &mut child);
    // the button at the bottom right: the box goes, polkit is asked (no password here), and the box is back
    let b = w.comp.window("yggdrasil-logout").unwrap();
    w.comp.must(&format!("pointer {} {}", b.at.0 + b.size.0 - 94, b.at.1 + b.size.1 - 38));
    w.comp.must("click left");
    w.until(20, "polkit is asked", |w| w.read("calls").contains("pkcheck"));
    w.until(60, "the box again", drawn);
    shot(&w, "hold-refused");
    let why = "why ".repeat(100);
    w.holds(&[&format!(r#""shutdown" "Another program with quite a long name for itself, much too long" "{why}" "block" 1000 99"#)]);
    shot(&w, "hold-other");
    w.broken(true);
    w.holds(&[]);
    // the dock and Alt+Tab show the window by its title
    let titled = |w: &World, title: &str| w.comp.window("yggdrasil-logout").is_some_and(|b| b.title == title);
    w.until(10, "the box's title", |w| titled(w, "This computer may not start again"));
    w.waits(3, &mut child);
    still(&mut w, &mut child);
    shot(&w, "hold-broken");
    // more than there is room for: nothing is drawn while it stands still, and the buttons stay
    w.write("note.json", &NOTE.replace("what linux starts", &format!("what {}linux starts", "linux-with-a-long-name, ".repeat(30))));
    w.waits(3, &mut child);
    still(&mut w, &mut child);
    shot(&w, "hold-broken-long");
    w.broken(false);
    w.until(20, "the box's title at the end", |w| titled(w, "Ready to restart"));
    shot(&w, "hold-ended");
    // cancelled in the last seconds
    w.comp.must("key Escape");
    assert_eq!(w.ends(20, &mut child), 1);
    assert!(w.window.is_some() && w.after_session().is_empty());
}

/// The text made larger while the box is open: it grows, and all of it stays on the screen, so that its buttons can be pressed.
#[test]
fn the_box_stays_on_the_screen_when_the_text_size_changes() {
    for (width, height) in [(1920.0, 1080.0), (1280.0, 720.0)] {
        let (Some(mut w), Some(polkit)) = (World::on(&format!("{width}x{height}")), program("YGGDRASIL_TEST_POLKIT")) else { return };
        let _l = limit(120, "another text size");
        w.stand_in("yggdrasil-polkit", &format!("#!/bin/sh\nexec '{}' \"$@\"\n", polkit.display()));
        w.holds(&[UPDATE]);
        let mut child = w.start("reboot");
        w.until(60, "the box", |w| w.comp.window("yggdrasil-logout").is_some_and(|b| b.size.0 == WIDTH));
        let first = w.comp.window("yggdrasil-logout").unwrap();
        w.waits(2, &mut child);
        w.write("home/.config/yggdrasil/panel.conf", "reduce_motion = yes\ntext_scale = 200\n");
        // (something new to say: it draws)
        w.write("state.json", r#"{"done":62,"packages":290}"#);
        w.until(20, "a larger box", |w| w.comp.window("yggdrasil-logout").is_some_and(|b| b.size.0 > WIDTH * 3 / 2));
        w.waits(3, &mut child);
        let b = w.comp.window("yggdrasil-logout").unwrap();
        println!("{width}x{height}: {:?} {:?} -> {:?} {:?}", first.at, first.size, b.at, b.size);
        let [x, y, bw, bh] = [b.at.0, b.at.1, b.size.0, b.size.1].map(f64::from);
        assert!(x >= 0.0 && y >= 0.0 && x + bw <= width && y + bh <= height, "{bw}x{bh} at {x},{y} on {width}x{height}");
        let drawn = bw / f64::from(WIDTH);
        w.comp.must(&format!("pointer {} {}", (x + bw - 220.0 * drawn).round(), (y + bh - 38.0 * drawn).round()));
        w.comp.must("click left");
        assert_eq!(w.ends(20, &mut child), 1);
    }
}

/// The largest text there is, where there is room for it, on a laptop's screen and on one that is too small for it: both buttons
/// are in sight and answer, below a note with its command too.
#[test]
fn the_boxs_buttons_are_on_the_screen_with_the_largest_text() {
    for (width, height) in [(1920.0, 1080.0), (1280.0, 720.0), (800.0, 480.0)] {
        let (Some(mut w), Some(polkit)) = (World::on(&format!("{width}x{height}")), program("YGGDRASIL_TEST_POLKIT")) else { return };
        let _l = limit(120, "the largest text");
        std::fs::write(w.path("home/.config/yggdrasil/panel.conf"), "text_scale = 250\n").unwrap();
        let wire = w.path("wire");
        let text = format!("#!/bin/sh\nexport WAYLAND_DEBUG=client\nexec '{}' \"$@\" 2>> '{}'\n", polkit.display(), wire.display());
        w.stand_in("yggdrasil-polkit", &text);
        w.holds(&[UPDATE]);
        let mut child = w.start("reboot");
        for answer in ["anyway", "cancel"] {
            w.until(60, "the box", |w| w.comp.window("yggdrasil-logout").is_some_and(|b| b.size.0 > 0));
            w.waits(3, &mut child);
            if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
                w.comp.screenshot("HEADLESS-1").save(&Path::new(&dir).join(format!("hold-250-{width}x{height}-{answer}.png")));
            }
            let b = w.comp.window("yggdrasil-logout").unwrap();
            let [x, y, bw, bh] = [b.at.0, b.at.1, b.size.0, b.size.1].map(f64::from);
            assert!(x >= 0.0 && y >= 0.0 && x + bw <= width && y + bh <= height, "{bw}x{bh} at {x},{y} on {width}x{height}");
            // all of it is as large as fits; the middle of each button, from the bottom right
            let drawn = bw / f64::from(WIDTH);
            let across = if answer == "anyway" { x + bw - 94.0 * drawn } else { x + bw - 220.0 * drawn };
            w.comp.must(&format!("pointer {} {}", across.round(), (y + bh - 38.0 * drawn).round()));
            w.comp.must("click left");
            if answer == "anyway" {
                w.until(20, "polkit is asked", |w| w.read("calls").contains("pkcheck"));
                w.broken(true);
                w.holds(&[]);
            } else {
                assert_eq!(w.ends(20, &mut child), 1);
            }
        }
        // where there is room it has that width from its first frame on, and one height for each thing it says: the
        // update, that an administrator has to allow it, and the note
        let wire = w.read("wire");
        let sizes: Vec<&str> = wire.lines().filter_map(|l| l.split_once("set_window_geometry").map(|(_, size)| size)).collect();
        assert!(!sizes.is_empty(), "nothing on the wire");
        if height >= 1080.0 {
            let wide = format!("(0, 0, {}, ", f64::from(WIDTH) * 2.5);
            assert!(sizes.iter().all(|s| s.starts_with(&wide)), "another width: {sizes:?}");
            let heights: std::collections::BTreeSet<&&str> = sizes.iter().collect();
            assert!(heights.len() <= 3, "it grew or shrank while it said the same: {sizes:?}");
        }
    }
}
