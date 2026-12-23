//! yggdrasil-logout logout|reboot|poweroff: ends Yggdrasil's session the careful way (the panel runs it when its countdown ends).
//! Every window is asked to close first, so programs can save; after up to 10 seconds, if all have closed, the session ends (or
//! the computer restarts or shuts down, once the compositor has ended). If one has not (it may be asking whether to save),
//! nothing ends: the screen locks, so a computer left alone is not left open, and a notification says which program is still
//! there. On whichever compositor runs (yggdrasil-wm).
//!
//! Before any of that it looks for a program that holds the shutdown, above all an update of programs: ended now, that can leave
//! a computer that does not start any more. Then a box says so, and it goes on by itself once nothing holds (`wait`).
//! logind alone says that: one that does not answer ends no wait for an update, only the box's button does.

use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

use yggdrasil_conf::hold::{self, Answer, Hold, What};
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
/// How long after a box that could not open, or that ended by itself, the next one is tried.
const BOX_AGAIN: Duration = Duration::from_secs(10);

/// Whether a hold on the shutdown is one for a sign-out too, which logind itself never refuses. An update is, whoever runs it: a
/// pacman that was started from the desktop ends with the session, and while the graphics libraries are half replaced the login
/// screen cannot start. So is any other program of this person's (a copy that runs). What a service of the system does goes on
/// without the session, and another person's programs do too.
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

/// What ending now can do while an update runs.
fn risk(what: &str) -> String {
    let screen = if what == "logout" { "end at a black screen and " } else { "" };
    format!("{} can {screen}leave this computer unable to start.", words(what)[1])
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
        return Shown { title: "Programs are being updated", text, warning: risk(what), button, part };
    }
    let warning = format!("{now} can stop it halfway.");
    Shown { title: "A program is still busy", text: format!("{} {then}", h.says()), warning, button, part: None }
}

/// In the moment after the last hold ended. (That an update is done or that it went well is more than anybody knows here.)
fn soon(what: &str, updated: bool) -> Shown {
    let [soon, _, button] = words(what);
    let title = if updated { "The update has ended" } else { "No program is busy any more" };
    Shown { title, text: soon.into(), warning: String::new(), button, part: Some(1000) }
}

/// The same when logind does not answer any more: something may hold again by now.
fn unanswered(what: &str, updated: bool) -> Shown {
    Shown { text: "Waiting for the system to answer.".into(), part: None, ..soon(what, updated) }
}

/// After an update that seems to have stopped halfway: the one case that asks, because this restart may be the one that does not
/// come back.
fn broke_off(what: &str) -> Shown {
    let [_, now, button] = words(what);
    Shown {
        title: "The update may not have finished",
        text: "It seems to have stopped halfway. Start it again first.".into(),
        warning: if what == "logout" { format!("{now} can end at a black screen.") } else { risk(what) },
        button,
        part: None,
    }
}

/// The same as a notice, for whoever does not see the box. A critical one, which comes through on a full screen too. On a thread:
/// a notification service that hangs holds nothing up.
fn tell(s: &Shown) {
    let (title, text) = (s.title, s.text.clone());
    std::thread::spawn(move || run("notify-send", &["-a", "Desktop", "-u", "critical", "-i", "dialog-warning", title, &text]));
}

/// The box on the screen: `yggdrasil-polkit --wait` (its src/wait.rs), which is there without the panel too, in Safe Mode.
struct WaitBox {
    child: Child,
    answers: Receiver<String>,
    /// The line it shows. It draws for each line it gets, so it gets only one that differs.
    shows: String,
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
        Some(WaitBox { child, answers, shows: String::new() })
    }

    fn show(&mut self, s: &Shown, refused: bool) {
        let part = s.part.map(|p| p.to_string()).unwrap_or_default();
        let more = if refused { "An administrator has to allow that." } else { "" };
        let warning = [s.warning.as_str(), more].join(" ");
        let line = format!("{}\t{}\t{}\t{}\t{part}\n", s.title, s.text, warning.trim(), s.button);
        if line == self.shows {
            return;
        }
        if let Some(to) = &mut self.child.stdin {
            let _ = to.write_all(line.as_bytes());
        }
        self.shows = line;
    }

    /// Closes the box: whatever was pressed until it was gone.
    fn close(mut self) -> Option<String> {
        self.child.stdin = None;
        self.answers.recv_timeout(Duration::from_secs(1)).ok()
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

/// After the process number of a call that has seen an update (`Turn`).
const SAW_UPDATE: &str = " update";

/// Which call is the newest, since that one counts: Shut down chosen while Restart still waits. Each writes its process number
/// into one file, and `SAW_UPDATE` after it once that is so.
struct Turn {
    file: std::path::PathBuf,
    me: String,
    /// The number could be written. Where it cannot (a full folder), another number there says nothing.
    written: bool,
}

impl Turn {
    fn take() -> Turn {
        Turn { file: runtime_dir().join("yggdrasil-logout.pid"), me: std::process::id().to_string(), written: false }
    }

    fn write(&mut self, update: bool) {
        self.written = std::fs::write(&self.file, format!("{}{}", self.me, if update { SAW_UPDATE } else { "" })).is_ok();
    }

    /// Whether the call that has its number there waits for an update right now.
    fn other_waits_for_update(&self) -> bool {
        let note = std::fs::read_to_string(&self.file).unwrap_or_default();
        // (the kernel keeps 15 letters of a program's name)
        let name = |pid| std::fs::read_to_string(format!("/proc/{pid}/comm"));
        note.strip_suffix(SAW_UPDATE).is_some_and(|pid| pid != self.me && name(pid).is_ok_and(|n| n.trim_end() == "yggdrasil-logou"))
    }

    /// A newer call took over.
    fn over(&self) -> bool {
        self.written && std::fs::read_to_string(&self.file).is_ok_and(|t| t.strip_suffix(SAW_UPDATE).unwrap_or(&t) != self.me)
    }
}

/// Waits while something holds the shutdown, with a box that says so. None: the person cancelled, or a newer call took over.
/// The restart was chosen before, so it goes on by itself: whoever walked away finds the computer restarted.
fn wait(what: &str) -> Option<Go> {
    let me = uid();
    let look = || hold::ask_for(What::Shutdown, |h| matters(what, h, me));
    let cancelled = || -> Option<Go> {
        note(&format!("{what} cancelled while it waited"));
        None
    };
    let mut turn = Turn::take();
    let known = turn.other_waits_for_update();
    let mut asked = SystemTime::now();
    let first = match look() {
        Answer::Held(h) => Some(h),
        // the call before this one saw an update, and nobody has said that it ended
        Answer::Silent if known => Some(Hold { who: String::new(), why: String::new(), uid: 0, update: true, far: None }),
        // (at a first look a logind that does not answer keeps nobody)
        _ => None,
    };
    turn.write(first.as_ref().is_some_and(|h| h.update));
    let Some(first) = first else { return Some(Go::On) };
    note(&format!("{what} waits: {}", first.says()));

    let mut shown = held(what, &first);
    // when an update was last seen to hold, whether logind's last answer was that nothing does, and since when it has been
    let (mut update, mut clear, mut free) = (first.update.then_some(asked), false, None::<Instant>);
    let (mut the_box, mut next_box) = (WaitBox::open(), Instant::now() + BOX_AGAIN);
    let (mut broken, mut refused, mut told) = (false, false, "");
    loop {
        if let Some(b) = &mut the_box {
            b.show(&shown, refused);
        }
        let answer = match &the_box {
            Some(b) => b.answers.recv_timeout(if broken { LOOK_SELDOM } else { LOOK }),
            None => {
                std::thread::sleep(LOOK);
                Err(RecvTimeoutError::Disconnected)
            }
        };
        if turn.over() || Desk::detect().is_none() {
            return None;
        }
        match answer.as_deref() {
            Ok("anyway") => {
                the_box = None; // out of the way of the password's
                if what == "logout" || clear {
                    return Some(Go::On);
                }
                if allowed(what, &turn)? {
                    note(&format!("{what}: past the hold, as an administrator allowed"));
                    return Some(Go::Past);
                }
                (refused, next_box) = (true, Instant::now());
            }
            Ok(_) => return cancelled(),
            Err(RecvTimeoutError::Timeout) => {}
            // no box: a notice says once what it would show, and the box is tried again
            Err(RecvTimeoutError::Disconnected) => {
                if the_box.take().is_some() {
                    next_box = Instant::now() + BOX_AGAIN;
                }
                if told != shown.title {
                    told = shown.title;
                    tell(&shown);
                }
            }
        }
        if the_box.is_none() && Instant::now() >= next_box {
            (the_box, next_box) = (WaitBox::open(), Instant::now() + BOX_AGAIN);
        }

        asked = SystemTime::now();
        match look() {
            Answer::Held(h) => {
                (clear, free, broken) = (false, None, false);
                if h.update {
                    // (never over the number of a newer call)
                    if update.is_none() && !turn.over() {
                        turn.write(true);
                    }
                    update = Some(asked);
                }
                shown = held(what, &h);
            }
            // nothing is known now: what was seen last still counts, and nothing goes on by itself
            Answer::Silent => {
                clear = false;
                if free.take().is_some() {
                    shown = unanswered(what, update.is_some());
                }
            }
            Answer::Free => {
                (clear, refused) = (true, false);
                broken = update.is_some_and(hold::update_broke_off);
                if broken {
                    (free, shown) = (None, broke_off(what));
                } else if free.is_none() {
                    (free, shown) = (Some(Instant::now()), soon(what, update.is_some()));
                    told = shown.title;
                    tell(&shown);
                } else if free.is_some_and(|since| since.elapsed() >= FREE) {
                    note(&format!("{what}: nothing holds any more"));
                    // Cancel counts for as long as there is a box to press it in
                    let last = the_box.and_then(WaitBox::close);
                    return if last.is_some_and(|a| a != "anyway") { cancelled() } else { Some(Go::On) };
                }
            }
        }
    }
}

/// Asks polkit whether this process may go past the hold: the administrator's password, in the desktop's own box. polkit keeps
/// the answer for this very process, so it is asked before the programs are closed and the same process then calls systemctl.
/// While other people are signed in logind wants a second permission, which polkit gives whoever sits at the computer without a
/// question; where an administrator made that stricter, it is asked now too. None: a newer call took over, and the question goes.
fn allowed(what: &str, turn: &Turn) -> Option<bool> {
    let verb = if what == "reboot" { "reboot" } else { "power-off" };
    for more in ["ignore-inhibit", "multiple-sessions"] {
        let mut ask = Command::new("pkcheck");
        ask.args(["--action-id", &format!("org.freedesktop.login1.{verb}-{more}"), "--process", &turn.me, "--allow-user-interaction"]);
        let Ok(mut ask) = ask.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return Some(false) };
        let done = loop {
            if turn.over() {
                let _ = ask.kill();
                let _ = ask.wait();
                return None;
            }
            match ask.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(250)),
                done => break done,
            }
        };
        if !done.is_ok_and(|s| s.is_some_and(|s| s.success())) {
            return Some(false);
        }
    }
    Some(true)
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
    // the compositor ends first, cleanly; the session's start then restarts or shuts down (it reads what to do from this file)
    let after = || std::fs::write(runtime_dir().join("yggdrasil-after-session"), format!("{what}\n"));
    if go == Go::Past || (what != "logout" && after().is_err()) {
        // from here: past the hold (-i), or because that file cannot be written (a full folder). The session ends with the
        // computer; systemctl itself, as this process, says so if it is refused
        let past = (go == Go::Past).then_some("-i");
        let e = Command::new("systemctl").arg(&what).args(past).stdin(Stdio::null()).exec();
        note(&format!("{what}: systemctl: {e}"));
        std::process::exit(1);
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
        let s = held("logout", &h);
        assert_eq!((s.text.as_str(), s.part), ("You are logged out when it is done.", None));
        assert_eq!(s.warning, "Logging out now can end at a black screen and leave this computer unable to start.");
        let copy = Hold { who: "Minos".into(), why: "Copying 3 files".into(), uid: 1000, update: false, far: None };
        let s = held("poweroff", &copy);
        assert_eq!(s.text, "Minos keeps the computer on: \"Copying 3 files\". The computer shuts down when it is done.");
        assert_eq!((s.warning.as_str(), s.button), ("Shutting down now can stop it halfway.", "Shut down anyway"));
        assert_eq!((soon("reboot", true).title, soon("reboot", false).title), ("The update has ended", "No program is busy any more"));
        assert_eq!(broke_off("reboot").warning, "Restarting now can leave this computer unable to start.");
        assert_eq!(broke_off("logout").warning, "Logging out now can end at a black screen.");
    }
}
