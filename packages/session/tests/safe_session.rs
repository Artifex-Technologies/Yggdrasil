//! yggdrasil-safe session with stand-ins for everything it starts: the compositor (in a kept copy or installed; it notes the
//! environment it got, runs its `--run` program with a display, leaves an after-session note when told to, and ends with the
//! exit codes it is told, one for each start), systemctl, systemd-run, systemd-cat, dbus-update-activation-environment, nmcli
//! and the system's reboot. Each notes how it was called; nothing of the real session, network or system is touched.

use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Mutex;

/// Held while a stand-in is written and while a program is started. A program started by another test (they run on threads
/// of this one process) inherits, between its fork and its exec, every file this process has open: a stand-in still open for
/// writing then is "busy" (ETXTBSY) for that moment, and the session's call of it fails as if it were not installed (the gate
/// asked 0 times on 2026-12-08). Writing and starting never overlap with this held.
static FORK: Mutex<()> = Mutex::new(());

/// Start `c` with FORK held (it is let go once the program runs: `spawn` returns after the exec).
fn start(c: &mut Command) -> Child {
    let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
    c.spawn().expect("the program starts")
}

struct World {
    dir: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const ME: &str = env!("CARGO_BIN_EXE_yggdrasil-safe");

impl World {
    /// `kept`: with a kept copy (its compositor, panel and idle watch); the password box is only installed.
    fn new(name: &str, kept: bool) -> World {
        let dir = std::env::temp_dir().join(format!("safe-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["bin", "log", "run", "home", "kept/usr/bin"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let w = World { dir };
        let l = w.dir.join("log").display().to_string();
        let note = |name: &str| format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/{name}\n");
        w.tool("bin", "systemctl", &note("systemctl"));
        w.tool("bin", "systemd-run", &note("systemd-run"));
        w.tool("bin", "pkexec", &note("pkexec"));
        w.tool("bin", "dbus-update-activation-environment", &note("dbus"));
        // the restart is refused while log/holds lists something; logind lists what stands there
        w.tool("bin", "fake-power", &format!("{}[ ! -s {l}/holds ]\n", note("power")));
        w.tool("bin", "busctl", &format!("#!/bin/sh\ncat {l}/holds 2>/dev/null || echo 'a(ssssuu) 0'\n"));
        w.tool(
            "bin",
            "systemd-cat",
            &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/systemd-cat\nshift 2\n[ $# -gt 0 ] && exec \"$@\"\ncat >/dev/null\n"),
        );
        // nmcli: `networking` says log/network (enabled when there is none), `networking on|off` is noted and sets it
        w.tool(
            "bin",
            "nmcli",
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/nmcli\ncase \"$2\" in\n on) echo enabled > {l}/network ;;\n off) echo disabled > {l}/network ;;\n \
                 *) cat {l}/network 2>/dev/null || echo enabled ;;\nesac\n"
            ),
        );
        // the compositor: where it runs from, its arguments and environment noted; its --run program run with a display; the
        // after-session note left; its exit code the next line of log/plan-codes (0 when there is none left)
        let compositor = |from: &str| {
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"{from} $*\" >> {l}/compositor\n\
                 printf '%s\\n' \"SAFE=$YGGDRASIL_SAFE RENDERER=$YGGDRASIL_COMPOSITOR_RENDERER GL=$LIBGL_ALWAYS_SOFTWARE CONFIG=$XDG_CONFIG_HOME \
                 PATH=$PATH NETWORK=$(cat {l}/network 2>/dev/null)\" >> {l}/compositor-env\n\
                 [ -d \"$XDG_CONFIG_HOME\" ] && [ -z \"$(ls -A \"$XDG_CONFIG_HOME\")\" ] && echo empty >> {l}/config-folder\n\
                 while [ $# -gt 0 ] && [ \"$1\" != --run ]; do shift; done\nshift\n\
                 n=$(( $(cat {l}/starts 2>/dev/null || echo 0) + 1 )); echo $n > {l}/starts\n\
                 code=$(sed -n \"${{n}}p\" {l}/plan-codes 2>/dev/null); code=${{code:-0}}\n\
                 [ \"$code\" = 0 ] && WAYLAND_DISPLAY=wayland-test DISPLAY=:9 \"$@\"\n\
                 [ -f {l}/plan-after ] && cat {l}/plan-after > \"$XDG_RUNTIME_DIR/yggdrasil-after-session\"\n\
                 [ -f {l}/plan-once ] && : > \"$XDG_RUNTIME_DIR/yggdrasil-start-once\"\n\
                 exit $code\n"
            )
        };
        // Heimdall's gate (never this computer's own): asked what it holds, it says nothing is held
        w.tool("bin", "heimdall-net-gate", &format!("{}echo '{{\"connect_before_signin\":true,\"gated\":false}}'\n", note("gate")));
        // the kernel's own records: a computer with a disk of its own
        w.kernel("proc/self/mountinfo", "24 1 0:22 / / rw - btrfs /dev/nvme0n1p2 rw\n");
        w.tool("bin", "yggdrasil-compositor", &compositor("installed"));
        for p in ["yggdrasil-panel", "yggdrasil-polkit", "yggdrasil-idle", "ghostty"] {
            w.tool("bin", p, "#!/bin/sh\n");
        }
        if kept {
            w.tool("kept/usr/bin", "yggdrasil-compositor", &compositor("kept"));
            w.tool("kept/usr/bin", "yggdrasil-panel", "#!/bin/sh\n");
            w.tool("kept/usr/bin", "yggdrasil-idle", "#!/bin/sh\n");
            std::fs::write(w.dir.join("kept/kept"), "when = 1700000000\nhow = proven\n").unwrap();
        }
        w
    }

    fn tool(&self, dir: &str, name: &str, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = self.dir.join(dir).join(name);
        let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// One of the kernel's files of the made-up computer.
    fn kernel(&self, path: &str, text: &str) {
        let p = self.dir.join("root").join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.join("log").join(name), text).unwrap();
    }

    /// The session, run to its end: its exit code.
    fn run(&self, args: &[&str]) -> i32 {
        let mut c = Command::new(ME);
        c.args(args)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.dir.join("bin").display()))
            .env("HOME", self.dir.join("home"))
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("XDG_SESSION_ID", "c7")
            .env("YGGDRASIL_SAFE_KEPT", self.dir.join("kept"))
            .env("YGGDRASIL_SAFE_ROOT", self.dir.join("root"))
            .env("YGGDRASIL_START_ONCE", "/usr/bin/os-start-once")
            .env("YGGDRASIL_HOLD_PATIENCE", "1")
            .env("YGGDRASIL_SYSTEMCTL", self.dir.join("bin/fake-power"));
        start(&mut c).wait().expect("the session runs").code().unwrap_or(-1)
    }

    fn log(&self, name: &str) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("log").join(name)).unwrap_or_default().lines().map(str::to_string).collect()
    }
}

#[test]
fn safe_mode_runs_the_kept_copy_with_default_settings_no_network_and_only_its_own_programs() {
    let w = World::new("kept", true);
    assert_eq!(w.run(&["session"]), 0);
    let kept_bin = w.dir.join("kept/usr/bin").display().to_string();
    assert_eq!(w.log("compositor"), [format!("kept --drm --run {ME} autostart")], "the kept compositor, on the hardware");
    let env = w.log("compositor-env").join("\n");
    assert!(env.contains("SAFE=1 RENDERER=pixman GL=1 "), "software drawing: {env}");
    assert!(env.contains(&format!("CONFIG={}", w.dir.join("run/yggdrasil-safe/config").display())), "{env}");
    assert!(env.contains(&format!("PATH={kept_bin}:")), "the kept copy first: {env}");
    assert!(env.ends_with("NETWORK=disabled"), "the network is off before the compositor starts: {env}");
    assert_eq!(w.log("config-folder"), ["empty"], "settings at their defaults: an empty folder");
    // the network: off for the session, back on after it, and the note gone
    assert_eq!(w.log("nmcli"), ["networking", "networking off", "networking on"]);
    assert!(!w.dir.join("home/.local/state/yggdrasil/safe-network-off").exists());
    // only the session's own programs: the kept ones where the copy has them, the installed password box
    let run = w.log("systemd-run");
    assert_eq!(run.len(), 4, "{run:?}");
    assert!(
        run[0].contains("--unit=yggdrasil-safe-panel -p Restart=on-failure") && run[0].ends_with(&format!(" {kept_bin}/yggdrasil-panel")),
        "{}",
        run[0]
    );
    assert!(run[1].ends_with(&format!(" {}", w.dir.join("bin/yggdrasil-polkit").display())), "{}", run[1]);
    assert!(run[2].ends_with(&format!(" {kept_bin}/yggdrasil-idle")), "{}", run[2]);
    assert!(run[3].contains("--unit=yggdrasil-safe-menu ") && run[3].ends_with(&format!("/ghostty -e {ME} menu")), "{}", run[3]);
    for r in &run {
        assert!(
            r.contains(&format!("--setenv=PATH={kept_bin}:"))
                && r.contains("--setenv=XDG_CONFIG_HOME=")
                && r.contains("--setenv=YGGDRASIL_SAFE=1"),
            "{r}"
        );
        assert!(r.contains("--setenv=LIBGL_ALWAYS_SOFTWARE=1") && !r.contains("RENDERER"), "{r}");
        // which login session it belongs to: without it the password box cannot register with polkit and ends at once (then
        // the undo asked in the terminal, for whichever administrator came first), and the idle watch cannot lock (YGG-543)
        assert!(r.contains("--setenv=XDG_SESSION_ID=c7 "), "{r}");
    }
    let sc = w.log("systemctl");
    // what an earlier session left is stopped first, each in a call of its own (systemctl stops nothing at all when one unit
    // it is given is not loaded); this session's units by a pattern, which may match nothing
    assert_eq!(sc[0], "--user stop yggdrasil-session.target");
    assert_eq!(sc[1], "--user stop graphical-session.target");
    assert_eq!(sc[2], "--user stop yggdrasil-safe-*.service");
    assert_eq!(sc[3], "--user reset-failed");
    assert!(sc[4].starts_with("--user import-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP"), "{}", sc[4]);
    assert_eq!(sc[5], "--user stop yggdrasil-safe-*.service");
    assert_eq!(sc[6], "--user unset-environment WAYLAND_DISPLAY DISPLAY");
    assert_eq!(sc.len(), 7, "the session target and the autostart folder are never started: {sc:?}");
    assert!(sc.iter().all(|l| !l.contains(" start ")));
    // (nor the session's number: the user manager outlives the session)
    for l in sc.iter().chain(&w.log("dbus")) {
        assert!(["XDG_CONFIG_HOME", "PATH", "XDG_SESSION_ID", "--all"].iter().all(|k| !l.contains(k)), "{l}");
    }
    assert!(!w.dir.join("run/yggdrasil-safe").exists(), "the empty settings folder is gone with the session");
    assert!(w.log("power").is_empty());
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("Safe Mode with the copy kept 2023-11-1") && journal.contains("(3 programs)"), "{journal}");
}

#[test]
fn with_network_nothing_is_switched_and_without_a_copy_the_installed_desktop_runs() {
    let w = World::new("network", false);
    assert_eq!(w.run(&["session", "--network"]), 0);
    assert_eq!(w.log("compositor"), [format!("installed --drm --run {ME} autostart")]);
    let env = w.log("compositor-env").join("\n");
    assert!(env.contains("SAFE=network RENDERER=pixman"), "{env}");
    assert!(env.contains(&format!("PATH={}:", w.dir.join("bin").display())), "no kept copy in PATH: {env}");
    assert!(w.log("nmcli").is_empty(), "the network is left as it is");
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("no copy has been kept yet"), "{journal}");
}

#[test]
fn a_network_that_was_off_before_stays_off_after() {
    let w = World::new("was-off", true);
    w.write("network", "disabled\n");
    assert_eq!(w.run(&["session"]), 0);
    assert_eq!(w.log("nmcli"), ["networking"], "asked, and nothing switched");
}

#[test]
fn when_software_drawing_cannot_start_the_graphics_driver_is_tried_once() {
    let w = World::new("retry", true);
    w.write("plan-codes", "1\n0\n");
    assert_eq!(w.run(&["session", "--network"]), 0);
    assert_eq!(w.log("compositor").len(), 2);
    let env = w.log("compositor-env");
    assert!(env[0].contains("RENDERER=pixman GL=1 "), "{}", env[0]);
    assert!(env[1].contains("SAFE=network RENDERER= GL= "), "still Safe Mode, with the driver: {}", env[1]);
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("once more with the graphics driver"), "{journal}");
    // and when that fails too, it ends: no third start, no loop
    let w = World::new("retry-fails", true);
    w.write("plan-codes", "1\n1\n");
    assert_eq!(w.run(&["session", "--network"]), 0);
    assert_eq!(w.log("compositor").len(), 2);
}

#[test]
fn restart_normally_restarts_once_the_session_has_ended() {
    let w = World::new("reboot", true);
    w.write("plan-after", "reboot\n");
    assert_eq!(w.run(&["session"]), 0);
    assert_eq!(w.log("power"), ["reboot"]);
    assert_eq!(w.log("nmcli").last().map(String::as_str), Some("networking on"), "the network is back on before the restart");
    // also when the desktop ended badly within its first seconds: no second one, which would restart whenever it ends
    let w = World::new("reboot-early", true);
    w.write("plan-after", "reboot\n");
    w.write("plan-codes", "1\n");
    assert_eq!(w.run(&["session"]), 0);
    assert_eq!((w.log("compositor").len(), w.log("power")), (1, vec!["reboot".to_string()]));
}

/// Settings runs in Safe Mode too, and so does a restart into a restore point that was chosen there.
#[test]
fn a_restart_into_a_restore_point_that_is_refused_takes_the_choice_back() {
    let w = World::new("once", true);
    w.write("plan-after", "reboot\n");
    w.write("plan-once", "");
    w.write("holds", "a(ssssuu) 1 \"shutdown\" \"Minos\" \"copies\" \"block\" 1000 42\n");
    assert_eq!(w.run(&["session"]), 0);
    assert_eq!(w.log("pkexec"), ["--disable-internal-agent /usr/bin/os-start-once cancel"], "{:?}", w.log("systemd-cat"));
    assert!(!w.dir.join("run/yggdrasil-start-once").exists());
}

#[test]
fn a_copy_others_could_change_is_not_run() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("untrusted", true);
    std::fs::set_permissions(w.dir.join("kept/usr/bin"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(w.run(&["session", "--network"]), 0);
    assert_eq!(w.log("compositor"), [format!("installed --drm --run {ME} autostart")]);
}

#[test]
fn the_menu_switches_the_network_and_sets_settings_aside_only_on_a_yes() {
    use std::io::Write;
    let w = World::new("menu", true);
    std::fs::create_dir_all(w.dir.join("home/.config/yggdrasil")).unwrap();
    std::fs::write(w.dir.join("home/.config/yggdrasil/monitors.lua"), "broken").unwrap();
    let mut c = Command::new(ME);
    c.arg("menu")
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", w.dir.join("bin").display()))
        .env("HOME", w.dir.join("home"))
        .env("XDG_RUNTIME_DIR", w.dir.join("run"))
        .env("YGGDRASIL_SAFE", "network")
        .env("YGGDRASIL_SAFE_KEPT", w.dir.join("kept"))
        .env("YGGDRASIL_SAFE_ROOT", w.dir.join("root"))
        .env("YGGDRASIL_SAFE_SETTINGS", w.dir.join("home/.config"))
        .env("XDG_CONFIG_HOME", w.dir.join("run/empty"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut c = start(&mut c);
    // the network off and on again; settings: first not confirmed, then confirmed; something that is no choice; close
    c.stdin.take().unwrap().write_all(b"2\n2\n4\nno\n4\nyes\n9\nq\n").unwrap();
    let out = c.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("Yggdrasil: Safe Mode") && text.contains("the last version of the desktop that worked, saved 2023-11-1"),
        "{text}"
    );
    assert!(text.contains("The network is off.") && text.contains("Not available: 9"), "{text}");
    let nm: Vec<String> = w.log("nmcli").into_iter().filter(|l| l != "networking").collect();
    assert_eq!(nm, ["networking off", "networking on"]);
    assert!(!w.dir.join("home/.config/yggdrasil").exists(), "set aside");
    let aside: Vec<_> =
        std::fs::read_dir(w.dir.join("home/.config")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(aside.len(), 1);
    assert!(aside[0].starts_with("yggdrasil.before-safe-mode-20"), "{aside:?}");
    assert_eq!(std::fs::read_to_string(w.dir.join("home/.config").join(&aside[0]).join("monitors.lua")).unwrap(), "broken", "kept whole");
}

/// In the desktop the menu runs in a terminal window, as a unit of its own: what it starts must outlive that window. The
/// careful log-out closes every window, the menu's among them, and the user manager then ends everything in the menu's unit.
#[test]
fn what_the_menu_starts_in_the_desktop_does_not_end_with_the_menus_window() {
    use std::io::Write;
    let w = World::new("menu-desktop", true);
    w.tool("bin", "yggdrasil-logout", "#!/bin/sh\n");
    let mut c = Command::new(ME);
    c.arg("menu")
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", w.dir.join("bin").display()))
        .env("HOME", w.dir.join("home"))
        .env("XDG_RUNTIME_DIR", w.dir.join("run"))
        .env("WAYLAND_DISPLAY", "wayland-test")
        .env("XDG_SESSION_ID", "c7")
        .env("YGGDRASIL_SAFE", "1")
        .env("XDG_CONFIG_HOME", w.dir.join("run/empty"))
        .env("YGGDRASIL_SAFE_KEPT", w.dir.join("kept"))
        .env("YGGDRASIL_SAFE_ROOT", w.dir.join("root"))
        .env("YGGDRASIL_SYSTEMCTL", w.dir.join("bin/fake-power"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    let mut c = start(&mut c);
    c.stdin.take().unwrap().write_all(b"3\n5\n").unwrap();
    assert!(c.wait().unwrap().success());
    let run = w.log("systemd-run");
    assert_eq!(run.len(), 2, "{run:?}");
    let bin = w.dir.join("bin").display().to_string();
    assert!(run[0].starts_with("--user --collect --quiet --setenv=PATH=") && run[0].ends_with(&format!(" {bin}/ghostty")), "{}", run[0]);
    assert!(
        run[0].contains("--setenv=XDG_CONFIG_HOME=") && run[0].contains("--setenv=YGGDRASIL_SAFE=1"),
        "Safe Mode's settings go along: {}",
        run[0]
    );
    assert!(run[1].ends_with(&format!(" {bin}/yggdrasil-logout reboot")), "{}", run[1]);
    assert!(run.iter().all(|r| r.contains(" --setenv=XDG_SESSION_ID=c7 ")), "the login session they belong to: {run:?}");
    assert!(w.log("power").is_empty(), "the restart is the careful log-out's, once every window has closed");
}

/// The menu on a console without the desktop, with these answers typed into it: what it said.
fn menu(w: &World, typed: &[u8]) -> String {
    use std::io::Write;
    let mut c = Command::new(ME);
    c.arg("menu")
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", w.dir.join("bin").display()))
        .env("HOME", w.dir.join("home"))
        .env("XDG_RUNTIME_DIR", w.dir.join("run"))
        .env("YGGDRASIL_SAFE_KEPT", w.dir.join("kept"))
        .env("YGGDRASIL_SAFE_ROOT", w.dir.join("root"))
        .env("YGGDRASIL_SYSTEMCTL", w.dir.join("bin/fake-power"))
        .env("YGGDRASIL_HOLD_PROGRESS", w.dir.join("log/state.json"))
        .env("YGGDRASIL_HOLD_NOTE", w.dir.join("log/note.json"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut c = start(&mut c);
    c.stdin.take().unwrap().write_all(typed).unwrap();
    String::from_utf8_lossy(&c.wait_with_output().unwrap().stdout).into_owned()
}

/// What the operating system leaves when this computer may not start again.
const NOTE: &str = r#"{"command":"run0 labyrinth-package-hold repair","packages":["linux"],"text":"The last update did not finish what linux starts with.","title":"This computer may not start again"}"#;

/// A restart from there that an update holds is refused, and the menu says why and stays, also while the note of the last update is
/// there. With a logind that does not answer it says that, and not that nothing holds.
#[test]
fn a_restart_from_the_console_that_an_update_holds_says_so() {
    for (name, why) in [("menu-held", "Updates in progress."), ("menu-silent", "The system isn't responding.")] {
        let w = World::new(name, true);
        w.write("holds", "a(ssssuu) 1 \"shutdown:sleep\" \"Software update\" \"Busy\" \"block\" 0 4711\n");
        if name == "menu-silent" {
            w.tool("bin", "busctl", "#!/bin/sh\nexit 1\n");
        } else {
            w.write("note.json", NOTE);
        }
        let text = menu(&w, b"5\nq\n");
        assert_eq!(w.log("power"), ["reboot"]);
        assert!(text.contains(&format!("Couldn't restart. {why}\n")), "{text}");
        assert_eq!(text.matches("Your choice: ").count(), 2, "the menu stays: {text}");
    }
}

/// The last update left something to repair: the menu says so, with the command to copy by hand, and restarts only on a yes.
#[test]
fn a_restart_from_the_console_asks_after_an_update_that_broke_off() {
    let w = World::new("menu-broken", true);
    w.write("note.json", NOTE);
    let text = menu(&w, b"5\n\nq\n");
    let words = "This computer may not start again. The last update did not finish what linux starts with.\n\
                 To fix this, run this command in a terminal:\n\n    run0 labyrinth-package-hold repair\n\n\
                 Type yes to restart anyway: ";
    assert!(text.contains(words), "{text}");
    assert!(w.log("power").is_empty() && text.matches("Your choice: ").count() == 2, "{text}");
    menu(&w, b"5\nyes\n");
    assert_eq!(w.log("power"), ["reboot"]);
    // refused for another reason than the note
    w.tool("bin", "fake-power", "#!/bin/sh\nexit 1\n");
    let text = menu(&w, b"5\nyes\nq\n");
    assert!(text.contains("Couldn't restart. The system didn't allow it.\n"), "{text}");
}

/// With "Connect before sign-in" off, Heimdall's gate holds networking off until a sign-in and switches it on a moment
/// after the session starts. Safe Mode without network waits for that, so the gate does not undo its switch.
#[test]
fn safe_mode_waits_for_the_sign_in_gate_before_it_switches_the_network_off() {
    let w = World::new("gate", true);
    let l = w.dir.join("log").display().to_string();
    w.write("network", "disabled\n");
    // the gate still holds for its first two answers; by the third it has switched networking on
    w.tool(
        "bin",
        "heimdall-net-gate",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/gate\nif [ \"$(wc -l < {l}/gate)\" -lt 3 ]; then echo '{{\"connect_before_signin\":false,\"gated\":true}}'\n\
             else echo enabled > {l}/network; echo '{{\"connect_before_signin\":false,\"gated\":false}}'; fi\n"
        ),
    );
    assert_eq!(w.run(&["session"]), 0);
    assert_eq!(w.log("gate"), ["get", "get", "get", "get"], "until it let go, and once before networking is switched back on");
    let env = w.log("compositor-env").join("\n");
    assert!(env.ends_with("NETWORK=disabled"), "off before the compositor starts, after the gate switched it on: {env}");
    assert_eq!(w.log("nmcli"), ["networking", "networking off", "networking on"]);
}

/// A gate that never lets go does not hold the session up for long, and the session with network asks nothing.
#[test]
fn a_gate_that_never_lets_go_is_not_waited_for_long() {
    let w = World::new("gate-stuck", true);
    let l = w.dir.join("log").display().to_string();
    w.tool("bin", "heimdall-net-gate", &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/gate\necho '{{\"gated\":true}}'\n"));
    let start = std::time::Instant::now();
    assert_eq!(w.run(&["session"]), 0);
    assert!(start.elapsed() < std::time::Duration::from_secs(8), "{:?}", start.elapsed());
    assert!(w.log("gate").len() > 5, "{:?}", w.log("gate").len());
    assert_eq!(w.log("nmcli"), ["networking", "networking off", "networking on"], "and the network is switched off all the same");

    let w = World::new("gate-network", true);
    assert_eq!(w.run(&["session", "--network"]), 0);
    assert!(w.log("gate").is_empty(), "{:?}", w.log("gate"));
}

/// A computer whose system disk is on the network freezes when NetworkManager's switch takes the disk's address: Safe Mode
/// without network leaves the network on there, and the menu says why and offers no switch.
#[test]
fn on_a_computer_with_a_disk_on_the_network_nothing_is_switched() {
    let w = World::new("netdisk", true);
    w.kernel("sys/class/iscsi_session/session1/state", "LOGGED_IN\n");
    assert_eq!(w.run(&["session"]), 0);
    assert_eq!(w.log("compositor").len(), 1, "Safe Mode runs all the same");
    assert!(w.log("nmcli").is_empty(), "{:?}", w.log("nmcli"));
    assert_eq!(w.log("gate"), ["get"], "asked once, and not waited for");
    assert!(!w.dir.join("home/.local/state/yggdrasil/safe-network-off").exists());
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("the network is left as it is: this computer uses a disk on it (an iSCSI disk (session1))"), "{journal}");
    let text = menu(&w, b"2\nq\n");
    assert!(text.contains("The network is on. It can't be turned off here because your computer uses a disk on the network."), "{text}");
    assert!(text.contains("Not available: 2"), "{text}");
    // off already (by hand, say): on again is no safer
    w.write("network", "disabled\n");
    let text = menu(&w, b"2\nq\n");
    assert!(text.contains("The network is off. It can't be turned on here"), "{text}");
    assert!(w.log("nmcli").iter().all(|l| l == "networking"), "asked only: {:?}", w.log("nmcli"));
}

/// The kept copy of Safe Mode's own program may be from before it knew of such disks: it does not run the session there.
#[test]
fn a_kept_safe_mode_does_not_run_on_a_computer_with_a_disk_on_the_network() {
    let w = World::new("netkept", true);
    let l = w.dir.join("log").display().to_string();
    w.tool("kept/usr/bin", "yggdrasil-safe", &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/kept-safe\n"));
    assert_eq!((w.run(&["session"]), w.log("kept-safe")), (0, vec!["session".to_string()]), "as on every other computer");
    assert!(w.log("compositor").is_empty());
    w.kernel("sys/class/iscsi_session/session1/state", "LOGGED_IN\n");
    for args in [&["session"][..], &["session", "--network"]] {
        assert_eq!(w.run(args), 0);
    }
    assert_eq!(w.log("kept-safe").len(), 1, "not asked again");
    assert_eq!(w.log("compositor"), vec![format!("kept --drm --run {ME} autostart"); 2], "the kept desktop, with the installed menu");
    assert!(w.log("nmcli").is_empty(), "{:?}", w.log("nmcli"));
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("the installed yggdrasil-safe runs this session"), "{journal}");
}

/// A disk that is connected while the menu waits: what was typed for the menu as it was is not done any more.
#[test]
fn the_menu_looks_again_before_it_switches_networking_on() {
    let w = World::new("netlate", true);
    w.write("network", "disabled\n");
    // (the disk is there when the gate is asked for the second time: the first was for the menu)
    let (l, root) = (w.dir.join("log").display().to_string(), w.dir.join("root").display().to_string());
    w.tool(
        "bin",
        "heimdall-net-gate",
        &format!("#!/bin/sh\n[ -f {l}/gate ] && mkdir -p {root}/sys/class/iscsi_session/session1\necho \"$*\" >> {l}/gate\n"),
    );
    let text = menu(&w, b"2\nq\n");
    assert!(text.contains("2  Turn on the network"), "{text}");
    assert!(w.log("nmcli").iter().all(|l| l == "networking"), "{:?}", w.log("nmcli"));
    assert!(text.contains("It can't be turned on here"), "the menu comes again, as it is now: {text}");
}

/// The account's home folder is on a server, and the disk that only the gate found.
#[test]
fn a_home_folder_on_a_server_and_what_the_gate_found_count_too() {
    let w = World::new("nethome", true);
    let home = w.dir.join("home").canonicalize().unwrap().display().to_string();
    w.kernel(
        "proc/self/mountinfo",
        &format!("24 1 0:22 / / rw - btrfs /dev/nvme0n1p2 rw\n60 24 0:61 / {home} rw - nfs4 192.0.2.7:/ada rw\n"),
    );
    assert_eq!(w.run(&["session"]), 0);
    assert!(w.log("nmcli").is_empty(), "{:?}", w.log("nmcli"));

    let w = World::new("netgate", true);
    let l = w.dir.join("log").display().to_string();
    let says = r#"{"gated":true,"disk":{"kept":["eth0"],"limited":true,"unclear":[]}}"#;
    w.tool("bin", "heimdall-net-gate", &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {l}/gate\necho '{says}'\n"));
    assert_eq!(w.run(&["session"]), 0);
    assert!(w.log("nmcli").is_empty(), "{:?}", w.log("nmcli"));
    assert_eq!(w.log("gate"), ["get"], "not waited for");
}

/// A note from a session before the disk was on the network: it is not acted on, and goes once networking is on anyway.
#[test]
fn a_note_from_before_does_not_switch_a_computer_with_a_disk_on_the_network() {
    let w = World::new("netnote", true);
    let note = w.dir.join("home/.local/state/yggdrasil/safe-network-off");
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "").unwrap();
    w.kernel("sys/class/nvme/nvme1/transport", "tcp\n");
    w.write("network", "disabled\n");
    assert_eq!(w.run(&["session"]), 0);
    assert_eq!(w.log("nmcli"), ["networking"], "asked, and nothing switched");
    assert!(note.exists());
    let journal = w.log("systemd-cat").join("\n");
    assert!(journal.contains("networking is not switched back on"), "{journal}");
    w.write("network", "enabled\n");
    assert_eq!(w.run(&["session"]), 0);
    assert!(w.log("nmcli").iter().all(|l| l == "networking") && !note.exists());
}
