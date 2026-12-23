//! yggdrasil-logout logout|reboot|poweroff: ends Yggdrasil's session the careful way (the panel runs it when its countdown ends).
//! Every window is asked to close first, so programs can save; after up to 10 seconds, if all have closed, the session ends (or
//! the computer restarts or shuts down, once the compositor has ended). If one has not (it may be asking whether to save),
//! nothing ends: the screen locks, so a computer left alone is not left open, and a notification says which program is still
//! there. On whichever compositor runs (yggdrasil-wm).
//!
//! Before any of that it looks for a program that holds the shutdown, above all an update of programs: ended now, that can leave
//! a computer that does not start any more. Then a box says so, and it goes on by itself once nothing holds (`wait`).

use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use yggdrasil_conf::hold::{self, Hold, What};
use yggdrasil_wm::{Desk, Window};

/// The programs still open, for the notification: the first three titles (else the class), "and others" after that.
fn names(windows: &[Window]) -> String {
    let mut seen: Vec<String> = vec![];
    for w in windows {
        let n = [w.title.as_str(), w.class.as_str()].into_iter().find(|s| !s.is_empty()).unwrap_or("a program").to_string();
        if !seen.contains(&n) {
            seen.push(n);
        }
    }
    if seen.is_empty() {
        return String::new();
    }
    let mut s = seen.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if seen.len() > 3 {
        s.push_str(" and others");
    }
    s
}

/// A program of the system, run for its effect (its output is not read).
fn run(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// A line in the journal.
fn note(line: &str) {
    run("systemd-cat", &["-t", "yggdrasil-session", "echo", line]);
}

fn uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").map_or(0, |m| m.uid())
}

fn runtime_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(format!("/run/user/{}", uid())))
}

/// How often a held call looks again.
const LOOK: Duration = Duration::from_secs(2);
/// The same while only an answer is waited for, after an update that broke off.
const LOOK_SELDOM: Duration = Duration::from_secs(10);
/// Nothing must hold for this long before a held call goes on: an update may be several transactions with a gap between them, and
/// somebody at the computer gets to read what comes.
const FREE: Duration = Duration::from_secs(8);
/// A logind that was silent for this long while something held is not waited for any longer.
const SILENT: Duration = Duration::from_secs(30);

/// Whether a hold on the shutdown is one for a sign-out too, which logind itself never refuses. An update is: a pacman that was
/// started from the desktop ends with the session. So is any other program of this person's (a copy that runs). What a service of
/// the system does goes on without the session, and another person's programs do too.
fn matters(what: &str, h: &Hold, uid: u32) -> bool {
    what != "logout" || h.update || h.uid == uid
}

/// The words for each way to end: the same as `hold::when_done` in a few seconds, what it is to do it now, and the button that does.
fn words(what: &str) -> [&'static str; 3] {
    match what {
        "reboot" => ["The computer restarts in a few seconds.", "Restarting now", "Restart anyway"],
        "poweroff" => ["The computer shuts down in a few seconds.", "Shutting down now", "Shut down anyway"],
        _ => ["You are logged out in a few seconds.", "Logging out now", "Log out anyway"],
    }
}

/// What the box shows (its title, the text, what the button can do, the button, and how far it is in thousandths).
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    title: &'static str,
    text: String,
    warning: String,
    button: &'static str,
    part: Option<u32>,
}

/// While something holds.
fn held(what: &str, h: &Hold) -> Shown {
    let ([_, now, button], then) = (words(what), hold::when_done(what));
    if h.update {
        let part = h.far.map(|(done, all)| (u64::from(done) * 1000 / u64::from(all)) as u32);
        let text = format!("{} {then}", h.how_far()).trim_start().to_string();
        let warning = format!("{now} can leave this computer unable to start.");
        return Shown { title: "Programs are being updated", text, warning, button, part };
    }
    let warning = format!("{now} can stop it halfway.");
    Shown { title: "A program is still busy", text: format!("{} {then}", h.says()), warning, button, part: None }
}

/// In the moment after the last hold ended.
fn soon(what: &str, updated: bool) -> Shown {
    let [soon, _, button] = words(what);
    let title = if updated { "The update is done" } else { "No program is busy any more" };
    Shown { title, text: soon.into(), warning: String::new(), button, part: Some(1000) }
}

/// After an update that stopped halfway: the one case that asks, because this restart may be the one that does not come back.
fn broke_off(what: &str) -> Shown {
    let [_, now, button] = words(what);
    Shown {
        title: "The update did not finish",
        text: "It stopped before all programs were in place. Start the update again first.".into(),
        warning: format!("{now} can leave this computer unable to start."),
        button,
        part: None,
    }
}

/// The box on the screen: `yggdrasil-polkit --wait` (its src/wait.rs), which is there without the panel too, in Safe Mode.
struct WaitBox {
    child: Child,
    answers: Receiver<String>,
}

impl WaitBox {
    fn open() -> Option<WaitBox> {
        let mut child = Command::new("yggdrasil-polkit").arg("--wait").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
        let out = child.stdout.take()?;
        let (tx, answers) = channel();
        std::thread::spawn(move || {
            // its end (a crash, an old version that does not know --wait) is seen as the closed channel
            for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        Some(WaitBox { child, answers })
    }

    fn show(&mut self, s: &Shown, refused: bool) {
        let part = s.part.map(|p| p.to_string()).unwrap_or_default();
        let more = if refused { " An administrator has to allow that." } else { "" };
        if let Some(to) = &mut self.child.stdin {
            let _ = writeln!(to, "{}\t{}\t{}{more}\t{}\t{part}", s.title, s.text, s.warning, s.button);
        }
    }
}

impl Drop for WaitBox {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// How to end the session or the computer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Go {
    On,
    /// Past the hold, which an administrator has allowed this process.
    Past,
}

/// Waits while something holds the shutdown, with a box that says so. None: the person cancelled, or a newer call took over.
/// The restart was chosen before, so it goes on by itself: whoever walked away finds the computer restarted.
fn wait(what: &str) -> Option<Go> {
    let look = || hold::ask(What::Shutdown).map(|all| all.into_iter().find(|h| matters(what, h, uid())));
    // the newest call counts: Shut down chosen while Restart still waits
    let (mine, turn) = (std::process::id().to_string(), runtime_dir().join("yggdrasil-logout.pid"));
    let _ = std::fs::write(&turn, &mine);
    // (a logind that does not answer keeps nobody)
    let Some(Some(first)) = look() else { return Some(Go::On) };
    note(&format!("{what} waits: {}", first.says()));

    let mut shown = held(what, &first);
    let (mut updated, mut broken) = (first.update, false);
    let (mut free, mut silent) = (None::<Instant>, None::<Instant>);
    let (mut the_box, mut opened, mut told, mut refused) = (WaitBox::open(), Instant::now(), false, false);
    loop {
        if let Some(b) = &mut the_box {
            b.show(&shown, refused);
        }
        let answer = match &the_box {
            Some(b) => b.answers.recv_timeout(if broken { LOOK_SELDOM } else { LOOK }),
            None => {
                std::thread::sleep(LOOK);
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
            }
        };
        if std::fs::read_to_string(&turn).is_ok_and(|t| t != mine) || Desk::detect().is_none() {
            return None;
        }
        match answer.as_deref() {
            Ok("anyway") => {
                the_box = None; // out of the way of the password's
                if what == "logout" || free.is_some() {
                    return Some(Go::On);
                }
                if allowed(what) {
                    note(&format!("{what}: past the hold, as an administrator allowed"));
                    return Some(Go::Past);
                }
                refused = true;
            }
            Ok(_) => {
                note(&format!("{what} cancelled while it waited"));
                return None;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            // no box: a notice says it once, and the box is tried again
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                the_box = None;
                if !told {
                    told = true;
                    run("notify-send", &["-a", "Desktop", "-i", "dialog-warning", shown.title, &shown.text]);
                }
            }
        }
        if the_box.is_none() && (refused || opened.elapsed() > Duration::from_secs(10)) {
            (the_box, opened) = (WaitBox::open(), Instant::now());
        }

        match look() {
            Some(Some(h)) => {
                (free, silent, broken) = (None, None, false);
                updated |= h.update;
                shown = held(what, &h);
            }
            None if silent.get_or_insert_with(Instant::now).elapsed() < SILENT => {}
            _ => {
                refused = false;
                let since = *free.get_or_insert_with(|| {
                    broken = updated && what != "logout" && hold::update_broke_off();
                    Instant::now()
                });
                if broken {
                    shown = broke_off(what);
                } else if since.elapsed() < FREE {
                    shown = soon(what, updated);
                } else {
                    note(&format!("{what}: nothing holds any more"));
                    return Some(Go::On);
                }
            }
        }
    }
}

/// Asks polkit whether this process may go past the hold: the administrator's password, in the desktop's own box. polkit keeps
/// the answer for this very process, so it is asked before the programs are closed and the same process then calls systemctl.
fn allowed(what: &str) -> bool {
    let action = if what == "reboot" { "reboot-ignore-inhibit" } else { "power-off-ignore-inhibit" };
    let me = std::process::id().to_string();
    run("pkcheck", &["--action-id", &format!("org.freedesktop.login1.{action}"), "--process", &me, "--allow-user-interaction"])
}

fn main() {
    let what = std::env::args().nth(1).unwrap_or_else(|| "logout".into());
    if !["logout", "reboot", "poweroff"].contains(&what.as_str()) {
        eprintln!("usage: yggdrasil-logout logout|reboot|poweroff");
        std::process::exit(2);
    }
    let desk = Desk::detect();
    let go = if desk.is_some() { wait(&what) } else { Some(Go::On) };
    let Some(go) = go else { std::process::exit(1) };
    let windows = || desk.as_ref().map(|d| d.windows()).unwrap_or_default();
    if let Some(d) = &desk {
        for w in windows() {
            d.close_window(&w.id);
        }
    }
    for _ in 0..40 {
        if windows().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let left = names(&windows());
    if !left.is_empty() {
        note(&format!("{what} stopped: still open: {left}"));
        run(
            "notify-send",
            &[
                "-a",
                "Desktop",
                "-u",
                "critical",
                "-i",
                "dialog-warning",
                "Still signed in",
                &format!(
                    "{left} did not close (it may be asking whether to save). The screen was locked instead; close it, then try again."
                ),
            ],
        );
        run("loginctl", &["lock-session"]);
        std::process::exit(1);
    }
    note(&format!("{what}: every window closed"));
    if go == Go::Past {
        // -i: past the hold. The session ends with the computer; systemctl itself, as this process, says so if it is refused
        let e = Command::new("systemctl").args([what.as_str(), "-i"]).stdin(Stdio::null()).exec();
        note(&format!("{what}: systemctl: {e}"));
        std::process::exit(1);
    }
    // the compositor ends first, cleanly; the session's start then restarts or shuts down (it reads what to do from this file)
    if what != "logout" {
        let _ = std::fs::write(runtime_dir().join("yggdrasil-after-session"), format!("{what}\n"));
    }
    std::process::exit(if desk.is_some_and(|d| d.exit()) { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_programs_still_open_are_named() {
        let w = |title: &str, class: &str| {
            yggdrasil_wm::own::parse_client(&format!("1\t{class}\t{title}\t0,0\t100x100\t1\t-\tDP-1\t0")).unwrap()
        };
        assert_eq!(names(&[]), "");
        assert_eq!(
            names(&[w("notes.txt", "editor"), w("", "player"), w("", ""), w("notes.txt", "editor")]),
            "notes.txt, player, a program"
        );
        assert_eq!(names(&[w("a", ""), w("b", ""), w("c", ""), w("d", "")]), "a, b, c and others");
    }

    #[test]
    fn a_sign_out_waits_only_for_what_would_end_with_it() {
        let hold = |uid, update| Hold { who: "Minos".into(), why: "Copying".into(), uid, update, far: None };
        let (update, mine, service, other) = (hold(0, true), hold(1000, false), hold(0, false), hold(1001, false));
        for h in [&update, &mine, &service, &other] {
            assert!(matters("reboot", h, 1000) && matters("poweroff", h, 1000), "{h:?}");
        }
        assert!(matters("logout", &update, 1000) && matters("logout", &mine, 1000));
        assert!(!matters("logout", &service, 1000) && !matters("logout", &other, 1000));
    }

    #[test]
    fn the_box_says_what_goes_on_and_what_going_on_now_can_do() {
        let mut h = Hold { who: "Software update".into(), why: "x".into(), uid: 0, update: true, far: Some((61, 290)) };
        let s = held("reboot", &h);
        assert_eq!(
            (s.title, s.text.as_str()),
            ("Programs are being updated", "61 of 290 are done. The computer restarts when it is done.")
        );
        assert_eq!((s.warning.as_str(), s.part), ("Restarting now can leave this computer unable to start.", Some(210)));
        h.far = None;
        assert_eq!(held("logout", &h).text, "You are logged out when it is done.");
        assert_eq!(held("logout", &h).part, None);
        let copy = Hold { who: "Minos".into(), why: "Copying 3 files".into(), uid: 1000, update: false, far: None };
        let s = held("poweroff", &copy);
        assert_eq!(s.text, "Minos keeps the computer on: \"Copying 3 files\". The computer shuts down when it is done.");
        assert_eq!((s.warning.as_str(), s.button), ("Shutting down now can stop it halfway.", "Shut down anyway"));
        assert_eq!((soon("reboot", true).title, soon("reboot", false).title), ("The update is done", "No program is busy any more"));
    }
}
