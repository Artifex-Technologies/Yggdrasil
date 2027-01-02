//! yggdrasil-logout logout|reboot|poweroff|hibernate: ends Yggdrasil's session the careful way (the panel runs it when its
//! countdown ends). Every window is asked to close first, so programs can save; after up to 10 seconds, if all have closed, the
//! session ends (or the computer restarts or shuts down, once the compositor has ended). If one has not (it may be asking whether
//! to save), nothing ends: the screen locks, so a computer left alone is not left open, and a notification says which program is
//! still there. On whichever compositor runs (yggdrasil-wm). Hibernate closes nothing and is only asked about here.
//!
//! Before any of that it looks for what is in the way: a program that holds the shutdown, above all an update of programs, or
//! what an update left that has to be repaired before this computer starts again. Then a box says so, and it goes on by itself
//! once nothing is in the way (`Call::wait`). The box's button goes past exactly what the box names, and nothing else.
//! logind alone says what holds: one that does not answer ends no wait for an update, only the button does.
//!
//! yggdrasil-logout power-button: the computer's own power button was pressed (the compositor runs it). logind answers that button
//! by itself, and only while something holds the shutdown it refuses without a word: then this is the call for what the button is
//! set to do, with the same box. With nothing in the way it does nothing.
//!
//! yggdrasil-logout reboot-once: a restart into the restore point that was chosen for the next start (yggdrasil_conf::start_once). It is
//! `reboot`, and when that does not come about, for whatever reason, the choice is taken back: `once`. Any other restart or shutdown that is
//! chosen meanwhile is one of the system itself, and takes the choice back too.
//!
//! A call may wait for a long time, so it leaves the panel's unit first: a panel that is started anew does not end it.
//!
//! A compositor that does not answer (it hangs, or the computer is very busy) says nothing of its windows, so nothing ends then
//! either: what it was told would be done once it goes on, with programs open that nobody asked.

use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use yggdrasil_conf::hold::{self, Answer, Hold, Note, What};
use yggdrasil_conf::start_once;
use yggdrasil_wm::{Desk, Window};

/// The apps still open, for the notification: the first three titles (else the class), "and others" after that.
fn names(windows: &[Window]) -> String {
    let mut seen: Vec<String> = vec![];
    for w in windows {
        let n = [w.title.as_str(), w.class.as_str()].into_iter().find(|s| !s.is_empty()).unwrap_or("an app").to_string();
        if !seen.contains(&n) {
            seen.push(n);
        }
    }
    if seen.is_empty() {
        return String::new();
    }
    let mut s = seen.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if seen.len() > 3 {
        s.push_str(", and others");
    }
    s
}

/// A program of the system, run for its effect (its output is not read).
fn run(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// A line in the journal.
fn journal(line: &str) {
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
/// Nothing must hold for this long before a held call goes on: an update may be several transactions with a gap between them, and
/// somebody at the computer gets to read what comes.
const FREE: Duration = Duration::from_secs(8);
/// How long after a box that could not open, or that ended by itself, the next one is tried.
const BOX_AGAIN: Duration = Duration::from_secs(10);
/// How long logind may be silent before the box says so by itself: an update may be replacing busctl or a library of it.
const SILENCE: Duration = Duration::from_secs(10);

/// Whether a hold on the shutdown is one for a sign-out too, which logind itself never refuses. An update is, whoever runs it: a
/// pacman that was started from the desktop ends with the session, and while the graphics libraries are half replaced the login
/// screen cannot start. So is any other program of this person's (a copy that runs). What a service of the system does goes on
/// without the session, and another person's programs do too.
fn matters(what: &str, h: &Hold, uid: u32) -> bool {
    what != "logout" || h.update || h.uid == uid
}

/// The words for each way to end: what it is called, the button that does it, and the same while something is in the way.
fn words(what: &str) -> [&'static str; 3] {
    match what {
        "reboot" => ["restart", "Restart now", "Restart anyway"],
        "poweroff" => ["shut down", "Shut down now", "Shut down anyway"],
        "hibernate" => ["hibernate", "Hibernate now", "Hibernate anyway"],
        _ => ["log out", "Log out now", "Log out anyway"],
    }
}

/// What is in the way.
#[derive(Clone, Debug, Default, PartialEq)]
struct InTheWay {
    /// What holds, an update first. While logind is silent: what it said last.
    held: Vec<Hold>,
    /// What the last update left to repair. Not while one holds: how that ends is not known.
    note: Option<Note>,
    /// logind does not answer.
    silent: bool,
}

impl InTheWay {
    /// Something is, as far as is known.
    fn is(&self) -> bool {
        self.note.is_some() || !self.held.is_empty()
    }

    fn update(&self) -> bool {
        self.held.first().is_some_and(|h| h.update)
    }
}

/// What the box shows: its title, the text, a command to copy (or none), what the button can do, the button, and how far it is in
/// thousandths.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    title: String,
    text: String,
    command: String,
    warning: String,
    button: &'static str,
    part: Option<u32>,
}

/// The box for what is in the way now, or for the moment after something was. `once`: the restart is for a restore point, which the
/// changes that were waited for may have taken out of the boot menu. That is looked up at the end, so nothing is promised before.
fn shown(what: &str, now: &InTheWay, once: bool) -> Shown {
    let [name, now_then, anyway] = words(what);
    let line = |parts: &[&str]| parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" ");
    let (holds, then) = (hold::says(&now.held), hold::when_done(what, &now.held));
    // what ending now can do
    let warning = match (what, now.held.len()) {
        ("logout", _) if now.note.is_some() => format!("If you {name} now, you might get a black screen."),
        ("logout", _) if now.update() => {
            format!("If you {name} now, you might get a black screen, and your computer might not start again.")
        }
        _ if now.note.is_some() || now.update() => format!("If you {name} now, your computer might not start again."),
        (_, 0) => String::new(),
        (_, n) => {
            let it = if n == 1 { "it" } else { "they" };
            // (the memory is kept: what goes on there is only cut off)
            let lost = if what == "hibernate" { "" } else { " and you could lose work" };
            format!("If you {name} now, {it} might not finish{lost}.")
        }
    };
    let last_said = match now.held.first() {
        None => String::new(),
        Some(h) if h.update => format!("Last status: {holds}"),
        Some(_) => {
            let (title, text) = hold::titled(&now.held);
            line(&[&hold::ended(&format!("Last status: {title}")), &text])
        }
    };
    let (title, text) = match (&now.note, now.held.first(), now.silent) {
        (Some(note), _, false) => (note.title.clone(), line(&[&note.text, &holds])),
        (Some(note), _, true) => (note.title.clone(), line(&[&note.text, hold::NOT_RESPONDING, &last_said])),
        (_, Some(_), true) => (hold::NOT_RESPONDING.trim_end_matches('.').into(), line(&[&last_said, &then])),
        (_, Some(_), _) => {
            let (title, text) = hold::titled(&now.held);
            (title, line(&[&text, &then]))
        }
        (_, None, silent) => {
            // (something may hold again by now)
            if silent {
                (format!("Checking if it's safe to {name}"), "Waiting for the system to respond.".into())
            } else if once {
                let text = "Your computer will restart in a few seconds if the restore point is still in the boot menu.";
                ("Checking your restore point".into(), text.into())
            } else {
                (format!("Ready to {name}"), format!("{} in a few seconds.", hold::goes(what)))
            }
        }
    };
    let part = match now.held.first() {
        _ if now.silent || now.note.is_some() => None,
        Some(h) => h.far.map(|(done, all)| (u64::from(done) * 1000 / u64::from(all)) as u32),
        None => Some(1000),
    };
    let command = now.note.as_ref().map(|n| n.command.clone()).unwrap_or_default();
    let button = if now.is() || now.silent { anyway } else { now_then };
    Shown { title, text, command, warning, button, part }
}

/// How to end the session or the computer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Go {
    On,
    /// Past the hold, which an administrator has to allow this process.
    Past,
}

/// What a press counts for, when the box named `named` and a look since then found `now`. None: something is in the way that the
/// box has not named, so it does that first.
fn press(what: &str, named: &InTheWay, now: &InTheWay) -> Option<Go> {
    let was_named = |h: &Hold| named.held.iter().any(|n| (n.update, n.uid, &n.who) == (h.update, h.uid, &h.who));
    if now.silent && !named.silent || !now.held.iter().all(was_named) || now.note.is_some() && now.note != named.note {
        return None;
    }
    // a silent logind is passed by force only for an update; else it has the last word, when it is back
    let holds = if now.silent { now.update() } else { !now.held.is_empty() };
    // (a log-out it never refuses)
    Some(if holds && what != "logout" { Go::Past } else { Go::On })
}

/// The same as a notice, for whoever does not see the box. A critical one, which comes through on a full screen too. On a thread:
/// a notification service that hangs holds nothing up.
fn tell(s: &Shown) {
    let mut words = vec![s.text.as_str()];
    if !s.command.is_empty() {
        words.extend([hold::TO_FIX, &s.command]);
    }
    let (title, text) = (s.title.clone(), words.join(" "));
    std::thread::spawn(move || run("notify-send", &["-a", "Desktop", "-u", "critical", "-i", "dialog-warning", "--", &title, &text]));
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

    /// `refused`: what was pressed and then not allowed ("restart").
    fn show(&mut self, s: &Shown, refused: Option<&str>) {
        let part = s.part.map(|p| p.to_string()).unwrap_or_default();
        let more = refused.map(|name| format!("Only an administrator can {name} now.")).unwrap_or_default();
        let warning = [s.warning.as_str(), &more].join(" ");
        let line = format!("{}\t{}\t{}\t{}\t{}\t{part}\n", s.title, s.text, s.command, warning.trim(), s.button);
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

/// What a call knows of an update, after its process number in the file of `Turn`: one holds, or one has ended.
const UPDATE: &str = " update";
const ENDED: &str = " ended";

/// Which call is the newest, since that one counts: Shut down chosen while Restart still waits. Each writes its process number
/// into one file, and what it knows of an update.
struct Turn {
    file: std::path::PathBuf,
    me: String,
    knows: &'static str,
    /// The number could be written. Where it cannot (a full folder), another number there says nothing.
    written: bool,
}

impl Turn {
    /// The turn of this call, not taken yet (`write`), and what the call that has it now knows, if it still waits.
    fn new() -> (Turn, &'static str) {
        let file = runtime_dir().join("yggdrasil-logout.pid");
        let other = || {
            let text = std::fs::read_to_string(&file).ok()?;
            let (pid, knows) = [UPDATE, ENDED].iter().find_map(|k| Some((text.strip_suffix(k)?, *k)))?;
            // (the kernel keeps 15 letters of a program's name)
            std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().filter(|n| n.trim_end() == "yggdrasil-logou")?;
            Some(knows)
        };
        let knows = other().unwrap_or_default();
        (Turn { file, me: std::process::id().to_string(), knows, written: false }, knows)
    }

    fn write(&mut self) {
        self.written = std::fs::write(&self.file, format!("{}{}", self.me, self.knows)).is_ok();
    }

    /// Whether an update holds, by the last look: written when that is new, and never over the number of a newer call.
    fn update(&mut self, holds: bool) {
        let knows = match self.knows {
            _ if holds => UPDATE,
            "" => "",
            _ => ENDED,
        };
        if knows != std::mem::replace(&mut self.knows, knows) && !self.over() {
            self.write();
        }
    }

    /// A newer call took over.
    fn over(&self) -> bool {
        self.written && std::fs::read_to_string(&self.file).is_ok_and(|t| t.split(' ').next() != Some(&self.me))
    }
}

/// One call of this program, from its first look at what is in the way to its last.
struct Call {
    what: String,
    /// A restart for a restore point (`ONCE`).
    once: bool,
    me: u32,
    turn: Turn,
    /// What the last look found.
    now: InTheWay,
    /// What the box says of it: a press counts for this.
    named: InTheWay,
    /// What was in the way last, if anything was.
    last: Option<InTheWay>,
    /// When logind last answered.
    heard: Instant,
    /// What the notices so far were about (`about`): each comes once.
    told: Vec<String>,
}

impl Call {
    /// With the first look done. `held`: what was found to hold before this call began.
    fn new(what: &str, once: bool, held: Vec<Hold>) -> Call {
        let (turn, knows) = Turn::new();
        let mut call = Call {
            what: what.into(),
            once,
            me: uid(),
            turn,
            now: InTheWay::default(),
            named: InTheWay::default(),
            last: None,
            heard: Instant::now(),
            told: vec![],
        };
        // what the call before this one knows: its update may go on in a moment, and a silent logind does not say that it ended
        let update = Hold { who: hold::UPDATE.into(), why: String::new(), uid: 0, update: true, far: None };
        let found = !held.is_empty();
        let known = InTheWay { held: if found { held } else { vec![update] }, ..InTheWay::default() };
        if found || knows == UPDATE {
            call.now = known.clone();
        }
        call.last = (found || !knows.is_empty()).then_some(known);
        call.look();
        call.turn.write();
        call
    }

    /// Looks what is in the way now.
    fn look(&mut self) {
        let what = if self.what == "hibernate" { What::Sleep } else { What::Shutdown };
        let answer = hold::ask_for(what, |h| matters(&self.what, h, self.me));
        let silent = answer == Answer::Silent;
        let held = match answer {
            Answer::Held(held) => held,
            Answer::Silent => std::mem::take(&mut self.now.held),
            Answer::Broken(_) | Answer::Free => vec![],
        };
        if !silent {
            self.heard = Instant::now();
        }
        self.now = InTheWay { held, note: None, silent };
        if !self.now.update() {
            self.now.note = hold::note();
        }
        if self.now.is() {
            self.last = Some(self.now.clone());
        }
        self.turn.update(self.now.update());
    }

    /// Something is in the way or was, so logind's silence counts. (One that has said nothing of anything keeps nobody.)
    fn known(&self) -> bool {
        self.now.is() || self.last.is_some()
    }

    /// Looks once more before it goes past something or ends the session. A silence the box has not named is asked about again.
    fn look_well(&mut self) {
        for _ in 0..3 {
            self.look();
            if !self.now.silent || self.named.silent || !self.known() {
                break;
            }
        }
    }

    fn cancelled(&self) -> Option<Go> {
        journal(&format!("{} canceled while it waited", self.what));
        None
    }

    /// What a notice is about, whatever names and numbers stand in it: that a copy has ended is another one than that an update has.
    fn about(&self) -> String {
        let named = &self.named;
        match (&named.note, named.held.len(), named.silent) {
            (Some(note), ..) => format!("note: {}", note.title),
            (_, 0, true) => "asks".into(),
            (_, 0, _) => match &self.last {
                Some(last) if last.note.is_some() => "ready after a note".into(),
                Some(last) if last.update() => "ready after an update".into(),
                _ => "ready after an app".into(),
            },
            (_, _, true) => "silent".into(),
            _ if named.update() => "an update".into(),
            (_, 1, _) => "an app".into(),
            _ => "apps".into(),
        }
    }

    /// The notice of what the box says, once.
    fn tell_once(&mut self, s: &Shown) {
        let about = self.about();
        if !self.told.contains(&about) {
            self.told.push(about);
            tell(s);
        }
    }

    /// Waits while something is in the way, with a box that says so. None: the person cancelled, or a newer call took over.
    /// The restart was chosen before, so it goes on by itself: whoever walked away finds the computer restarted. Only what an
    /// update left is a question: that restart may be the one that does not come back.
    fn wait(&mut self) -> Option<Go> {
        self.named = self.now.clone();
        if !self.known() {
            return Some(Go::On);
        }
        let mut shows = shown(&self.what, &self.named, self.once);
        let why = self.now.note.as_ref().map_or_else(|| hold::says(&self.now.held), Note::says);
        journal(&format!("{} waits: {}", self.what, if why.is_empty() { &shows.text } else { &why }));

        // since when nothing is in the way
        let mut free = None::<Instant>;
        let (mut the_box, mut next_box) = (WaitBox::open(), Instant::now() + BOX_AGAIN);
        let mut refused = false;
        loop {
            if let Some(b) = &mut the_box {
                b.show(&shows, refused.then(|| words(&self.what)[0]));
            }
            let answer = match &the_box {
                Some(b) => b.answers.recv_timeout(LOOK),
                None => {
                    std::thread::sleep(LOOK);
                    Err(RecvTimeoutError::Disconnected)
                }
            };
            if self.turn.over() || Desk::detect().is_none() || yggdrasil_wm::ended() {
                return None;
            }
            let mut pressed = false;
            match answer.as_deref() {
                Ok("anyway") => {
                    the_box = None; // out of the way of the password's
                    pressed = true;
                }
                Ok(_) => return self.cancelled(),
                Err(RecvTimeoutError::Timeout) => {}
                // no box: a notice says once what it would show, and the box is tried again
                Err(RecvTimeoutError::Disconnected) => {
                    if the_box.take().is_some() {
                        next_box = Instant::now() + BOX_AGAIN;
                    }
                    self.tell_once(&shows);
                }
            }

            self.look();
            // pressed while logind was asked: that was for what the box says still, not for what this look found
            match the_box.as_ref().and_then(|b| b.answers.try_recv().ok()).as_deref() {
                Some("anyway") => {
                    the_box = None;
                    pressed = true;
                }
                Some(_) => return self.cancelled(),
                None => {}
            }
            if pressed {
                next_box = Instant::now();
                match press(&self.what, &self.named, &self.now) {
                    Some(Go::Past) if allowed(&self.what, &self.turn)? => {
                        // the password took its time
                        self.look_well();
                        if let Some(go) = press(&self.what, &self.named, &self.now) {
                            return Some(go);
                        }
                    }
                    Some(Go::Past) => refused = true,
                    Some(Go::On) => return Some(Go::On),
                    None => {}
                }
            }

            // a short silence is not worth a word, unless somebody acts on what the box says
            let short = self.now.is() && !self.named.silent && !pressed && self.heard.elapsed() < SILENCE;
            self.named = InTheWay { silent: self.now.silent && !short, ..self.now.clone() };
            let before = std::mem::replace(&mut shows, shown(&self.what, &self.named, self.once));
            refused &= press(&self.what, &self.named, &self.named) == Some(Go::Past);
            // (that the system is only asked once more is no news while a box says it)
            if shows.title != before.title && (self.named.note.is_some() || !self.named.is() && !self.named.silent) {
                self.tell_once(&shows);
            }
            if self.now.is() || self.now.silent {
                free = None;
            } else if free.get_or_insert_with(Instant::now).elapsed() >= FREE {
                journal(&format!("{}: nothing is in the way any more", self.what));
                // Cancel counts for as long as there is a box to press it in
                let last = the_box.and_then(WaitBox::close);
                return if last.is_some_and(|a| a != "anyway") { self.cancelled() } else { Some(Go::On) };
            }
            if the_box.is_none() && Instant::now() >= next_box {
                (the_box, next_box) = (WaitBox::open(), Instant::now() + BOX_AGAIN);
            }
        }
    }

    /// The last look, right before the end: how it may end now. None: there is something that the box has not named.
    fn last_look(&mut self, go: Go) -> Option<Go> {
        self.look_well();
        if !self.known() {
            return Some(go);
        }
        // (past a hold only with the password that was asked for it)
        press(&self.what, &self.named, &self.now).filter(|now| *now == Go::On || go == Go::Past)
    }
}

/// Asks polkit whether this process may go past the hold: the administrator's password, in the desktop's own box. polkit keeps
/// the answer for this very process, so it is asked before the programs are closed and the same process then calls systemctl.
/// While other people are signed in logind wants a second permission, which polkit gives whoever sits at the computer without a
/// question; where an administrator made that stricter, it is asked now too. None: a newer call took over, and the question goes.
fn allowed(what: &str, turn: &Turn) -> Option<bool> {
    let verb = if what == "poweroff" { "power-off" } else { what };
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

/// What the session's start is to do, in the runtime folder.
const AFTER: &str = "yggdrasil-after-session";

/// Tells the session's start what to do once the compositor has ended (packages/session): "reboot" or "poweroff" in this file,
/// nothing for a log-out. Only when nothing is left to ask: in a session that goes on, it would be done whenever that ends.
fn order(what: &str) -> std::io::Result<()> {
    let file = runtime_dir().join(AFTER);
    match (what, std::fs::remove_file(&file)) {
        ("logout", Err(e)) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        ("logout", _) => Ok(()),
        _ => std::fs::write(&file, format!("{what}\n")),
    }
}

/// How long the windows get to close once they were asked, and how long a compositor may be silent.
const CLOSING: Duration = Duration::from_secs(10);

/// Asks every window to close and gives them time for it. Where one stays, or the compositor does not say whether one does, the
/// call ends here: the screen is locked.
fn close_windows(desk: &Desk, what: &str, turn: &Turn) {
    // the windows that are still to be asked, once the compositor has told of them
    let mut ask = None::<Vec<String>>;
    let mut until = Instant::now() + CLOSING;
    let left = loop {
        if turn.over() {
            std::process::exit(1); // something else was chosen while the windows closed
        }
        let open = desk.try_windows();
        match &open {
            Some(open) if open.is_empty() => {
                return journal(&format!("{what}: every window closed"));
            }
            Some(open) => {
                let ask = ask.get_or_insert_with(|| open.iter().map(|w| w.id.clone()).collect());
                ask.retain(|id| open.iter().any(|w| w.id == *id));
                // (one that is not taken: that one and the others at the next look)
                let asked = ask.iter().take_while(|id| desk.close_window(id)).count();
                if asked > 0 {
                    ask.drain(..asked);
                    until = Instant::now() + CLOSING;
                }
            }
            None if yggdrasil_wm::ended() => {
                // no window is left to ask. The session's start reads the order in a moment, and this program ends with the session:
                // too late, and the login screen comes, with its own Restart and Shut down.
                let _ = order(what);
                journal(&format!("{what}: the compositor has ended by itself"));
                std::process::exit(0);
            }
            None => {}
        }
        if Instant::now() >= until {
            break open;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    if turn.over() {
        std::process::exit(1);
    }
    let (why, text) = match left {
        Some(left) => {
            let left = names(&left);
            let text = "Check for unsaved work, close any open windows, and try again. Your screen was locked in the meantime.";
            (format!("still open: {left}"), format!("{} {text}", hold::ended(&format!("Still open: {left}"))))
        }
        None => {
            let (command, does) = match what {
                "poweroff" => ("systemctl poweroff", "shut down"),
                _ => ("systemctl reboot", "restart"),
            };
            let text = format!(
                "The desktop isn't responding, so your apps couldn't be checked for unsaved work. You're still signed in, and your \
                 screen was locked. Try again in a moment. If that doesn't work, run {command} in a terminal to {does} without saving."
            );
            ("the compositor does not answer".into(), text)
        }
    };
    journal(&format!("{what} stopped: {why}"));
    run("notify-send", &["-a", "Desktop", "-u", "critical", "-i", "dialog-warning", "--", &format!("Couldn't {}", words(what)[0]), &text]);
    run("loginctl", &["lock-session"]);
    std::process::exit(1);
}

/// systemctl as this process, which is the one polkit allowed to go past the hold (`-i`).
fn systemctl(what: &str, past: bool) -> ! {
    if past {
        journal(&format!("{what}: past the hold, as an administrator allowed"));
    }
    let e = Command::new("systemctl").arg(what).args(past.then_some("-i")).stdin(Stdio::null()).exec();
    journal(&format!("{what}: systemctl: {e}"));
    std::process::exit(1);
}

/// Set for the `reboot` that `once` starts: the choice is for this one.
const ONCE: &str = "YGGDRASIL_REBOOT_ONCE";
/// How that one ends when the restore point has left the boot menu (`needless`).
const LEFT: i32 = 3;

/// The restart into an older version, in a process of its own: one that is called off, refused or killed ends, and this one takes the
/// choice back. A second restore point that is chosen while this waits has a call of its own, and that one sees to it. Once the order for
/// the session's start is there, that one sees to it (packages/session: its `power` may be refused too).
fn once() -> ! {
    hold::leave_the_unit();
    start_once::begin();
    let me = std::env::current_exe().unwrap_or_else(|_| "yggdrasil-logout".into());
    let went = Command::new(me).arg("reboot").env(ONCE, "1").stdin(Stdio::null()).status();
    let (went, left) = went.map_or((false, false), |s| (s.success(), s.code() == Some(LEFT)));
    let ordered = || std::fs::read_to_string(runtime_dir().join(AFTER)).is_ok_and(|what| what.trim() == "reboot");
    if went || ordered() {
        std::process::exit(i32::from(!went));
    }
    if let Some(done) = start_once::called_off(true) {
        journal(&format!("no restart: {done}"));
        // (only now: Settings reads its page again when this ends, and shows no choice any more beside the notice)
        if left {
            let text = "The restore point you chose is no longer in the boot menu because software was installed, updated, or removed. To \
                        choose another one, go to Settings > Restore points.";
            run("notify-send", &["-a", "Desktop", "-u", "critical", "-i", "dialog-warning", "--", "Your computer wasn't restarted", text]);
        }
    }
    std::process::exit(1)
}

/// The restore point that this restart is for has left the boot menu, as the older of the two in it does when programs are changed: the
/// restart would come up with the system itself, so it is not done. (One whose mark is gone was taken back by hand or by a newer restart, also
/// while the question was asked: this one goes on, or ends because of the newer one.)
fn needless() -> bool {
    if !start_once::left_the_menu() || !start_once::on_its_way() {
        return false;
    }
    journal("reboot stopped: the restore point for it has left the boot menu");
    true
}

fn main() {
    let mut what = std::env::args().nth(1).unwrap_or_else(|| "logout".into());
    if !["logout", "reboot", "reboot-once", "poweroff", "hibernate", "power-button"].contains(&what.as_str()) {
        eprintln!("usage: yggdrasil-logout logout|reboot|reboot-once|poweroff|hibernate|power-button");
        std::process::exit(2);
    }
    if what == "reboot-once" {
        once();
    }
    let for_once = what == "reboot" && std::env::var_os(ONCE).is_some();
    let mut held = vec![];
    if what == "power-button" {
        let Some((set, holds)) = hold::power_button() else { return };
        (what, held) = (set.into(), holds);
    }
    // in place of a restart into a restore point, which may wait still or was killed: the next start is the system's own. (A log-out leaves
    // that to the session's start. These two can end the computer without it.)
    if !for_once && ["reboot", "poweroff"].contains(&what.as_str()) {
        if let Some(done) = start_once::called_off(false) {
            journal(&format!("{what}: {done}"));
        }
    }
    let desk = Desk::detect();
    let go = desk.as_ref().map_or(Go::On, |desk| {
        hold::leave_the_unit();
        let mut call = Call::new(&what, for_once, held);
        loop {
            let Some(go) = call.wait() else { std::process::exit(1) };
            if for_once && needless() {
                std::process::exit(LEFT);
            }
            if what != "hibernate" {
                close_windows(desk, &what, &call.turn);
            }
            let last = call.last_look(go);
            if call.turn.over() {
                std::process::exit(1); // something else was chosen while the windows closed
            }
            if let Some(go) = last {
                return go;
            }
        }
    });
    if go == Go::Past {
        systemctl(&what, true); // the session ends with the computer
    }
    if what == "hibernate" {
        if let Err(why) = hold::sleep(&what) {
            run("notify-send", &["-a", "Desktop", "-i", "dialog-information", "--", "Couldn't hibernate", &why]);
            std::process::exit(1);
        }
        return;
    }
    let Some(desk) = desk else {
        eprintln!("yggdrasil-logout: Yggdrasil's desktop does not run here");
        std::process::exit(1);
    };
    // the compositor ends first, cleanly; the session's start then restarts or shuts down
    if order(&what).is_err() && what != "logout" {
        systemctl(&what, false); // from here, since the session's start would not hear of it (a full folder)
    }
    if !desk.exit() {
        // (it hangs, with every window closed: it ends when it goes on)
        journal(&format!("{what}: the compositor did not say that it ends"));
        std::process::exit(1);
    }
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
        assert_eq!(names(&[w("notes.txt", "editor"), w("", "player"), w("", ""), w("notes.txt", "editor")]), "notes.txt, player, an app");
        assert_eq!(names(&[w("a", ""), w("b", ""), w("c", ""), w("d", "")]), "a, b, c, and others");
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

    fn way(held: &[&Hold]) -> InTheWay {
        InTheWay { held: held.iter().map(|h| (*h).clone()).collect(), ..InTheWay::default() }
    }

    fn update(far: Option<(u32, u32)>) -> Hold {
        Hold { who: hold::UPDATE.into(), why: "x".into(), uid: 0, update: true, far }
    }

    fn program(who: &str) -> Hold {
        Hold { who: who.into(), why: "Copying 3 files".into(), uid: 1000, update: false, far: None }
    }

    fn left(title: &str) -> InTheWay {
        let note = Note { title: title.into(), text: "Repair it first.".into(), command: "run0 repair".into() };
        InTheWay { note: Some(note), ..InTheWay::default() }
    }

    fn silent(way: InTheWay) -> InTheWay {
        InTheWay { silent: true, ..way }
    }

    #[test]
    fn the_box_says_what_goes_on_and_what_going_on_now_can_do() {
        let all = |what: &str, now: &InTheWay| {
            let s = shown(what, now, false);
            [s.title, s.text, s.command, s.warning].join("|") + &s.part.map(|p| format!("|{p}")).unwrap_or_default()
        };
        let (known, unknown) = (way(&[&update(Some((61, 290)))]), way(&[&update(None)]));
        assert_eq!(
            all("reboot", &known),
            "Updates in progress|61 of 290 complete. Your computer will restart when the updates are finished.||\
             If you restart now, your computer might not start again.|210"
        );
        assert_eq!(
            all("logout", &unknown),
            "Updates in progress|You'll be logged out when the updates are finished.||\
             If you log out now, you might get a black screen, and your computer might not start again."
        );
        assert_eq!(
            all("poweroff", &way(&[&program("Minos")])),
            "Waiting for Minos|Copying 3 files. Your computer will shut down when it's finished.||\
             If you shut down now, it might not finish and you could lose work."
        );
        assert_eq!(all("hibernate", &way(&[&program("Minos")])).split('|').nth(3), Some("If you hibernate now, it might not finish."));
        let two = way(&[&program("Minos"), &program("Backup")]);
        assert_eq!(
            all("poweroff", &two),
            "Waiting for 2 apps|Minos: Copying 3 files. Backup: Copying 3 files. Your computer will shut down when they're \
             finished.||If you shut down now, they might not finish and you could lose work."
        );
        // what an update left: the operating system's words and its command, and what holds besides
        assert_eq!(
            all("hibernate", &left("May not start")),
            "May not start|Repair it first.|run0 repair|If you hibernate now, your computer might not start again."
        );
        let both = InTheWay { held: way(&[&program("Minos")]).held, ..left("May not start") };
        assert_eq!(
            all("logout", &both),
            "May not start|Repair it first. Minos: Copying 3 files.|run0 repair|\
             If you log out now, you might get a black screen."
        );
        // a silent logind: what it said last, as that
        assert_eq!(
            all("reboot", &silent(known.clone())),
            "The system isn't responding|Last status: Updates in progress. 61 of 290 complete. Your computer will restart when the \
             updates are finished.||If you restart now, your computer might not start again."
        );
        assert_eq!(
            all("reboot", &silent(both.clone())),
            "May not start|Repair it first. The system isn't responding. Last status: Waiting for Minos. Copying 3 files.\
             |run0 repair|If you restart now, your computer might not start again."
        );
        // nothing any more
        let once = shown("reboot", &way(&[]), true);
        let text = "Your computer will restart in a few seconds if the restore point is still in the boot menu.";
        assert_eq!((once.title.as_str(), once.text.as_str(), once.button), ("Checking your restore point", text, "Restart now"));
        assert_eq!(shown("reboot", &way(&[&program("Minos")]), true), shown("reboot", &way(&[&program("Minos")]), false));
        for (what, ready, then) in [
            ("reboot", "Ready to restart", "Your computer will restart in a few seconds."),
            ("poweroff", "Ready to shut down", "Your computer will shut down in a few seconds."),
            ("hibernate", "Ready to hibernate", "Your computer will hibernate in a few seconds."),
            ("logout", "Ready to log out", "You'll be logged out in a few seconds."),
        ] {
            assert_eq!(all(what, &way(&[])), format!("{ready}|{then}|||1000"));
            let checks = format!("Checking if it's safe to {}|Waiting for the system to respond.||", words(what)[0]);
            assert_eq!(all(what, &silent(way(&[]))), checks);
        }
    }

    #[test]
    fn a_press_counts_for_what_the_box_named_and_for_nothing_else() {
        let (u, copy, backup) = (update(Some((61, 290))), program("Minos"), program("Backup"));
        // the same update a little further on, and the same name from another account
        let (later, other) = (update(Some((70, 290))), Hold { uid: 1001, ..program("Minos") });
        let (a, b) = (left("a"), left("b"));
        let with = |note: &InTheWay, held: &[&Hold]| InTheWay { note: note.note.clone(), ..way(held) };
        for (named, now, go) in [
            (way(&[&u]), way(&[&later]), Some(Go::Past)),
            (way(&[&u]), way(&[]), Some(Go::On)),
            (way(&[&u, &copy]), way(&[&copy]), Some(Go::Past)),
            (way(&[]), way(&[]), Some(Go::On)),
            (a.clone(), a.clone(), Some(Go::On)),
            (a.clone(), way(&[]), Some(Go::On)),
            (with(&a, &[&copy]), with(&a, &[&copy]), Some(Go::Past)),
            // more than it named
            (way(&[]), way(&[&copy]), None),
            (way(&[&copy]), way(&[&u]), None),
            (way(&[&copy]), way(&[&copy, &backup]), None),
            (way(&[&copy]), way(&[&other]), None),
            // (these two warn with the same words)
            (a.clone(), way(&[&u]), None),
            (way(&[&u]), a.clone(), None),
            (a.clone(), b.clone(), None),
            (a.clone(), with(&a, &[&copy]), None),
            // logind falls silent, which the box has to say, or is back
            (way(&[&u]), silent(way(&[&u])), None),
            (way(&[]), silent(way(&[])), None),
            (silent(way(&[&u])), silent(way(&[&u])), Some(Go::Past)),
            (silent(way(&[&copy])), silent(way(&[&copy])), Some(Go::On)),
            (silent(way(&[])), silent(way(&[])), Some(Go::On)),
            (silent(a.clone()), silent(a.clone()), Some(Go::On)),
            (silent(way(&[&copy])), way(&[&copy]), Some(Go::Past)),
            (silent(way(&[&copy])), way(&[&u]), None),
        ] {
            assert_eq!(press("reboot", &named, &now), go, "{named:?}\n{now:?}");
            // logind refuses no log-out, so there is nothing to go past
            assert_eq!(press("logout", &named, &now), go.map(|_| Go::On), "{named:?}\n{now:?}");
        }
    }
}
