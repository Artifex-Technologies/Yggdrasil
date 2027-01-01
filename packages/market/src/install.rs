//! Installing, reinstalling, removing and updating inside the Marketplace, with progress. The command runs as the user, with its output
//! read line by line; anything that needs administrator rights asks through the desktop's own password box (pkexec / polkit), so no terminal
//! is needed. Only apps from the operating system's own (reviewed) catalog are installed this way: for anything else the Marketplace keeps opening a
//! terminal, where the prompts (an AUR package's build file, for instance) can be read before saying yes.
//!
//! A job is one command, or a few run one after the other (`Step`): removing an app with its add-ons removes the add-ons
//! first. The first step that does not end well ends the job. A full update (`update_steps`) is the repositories' update, by
//! pacman alone, whose end is the job's; then what joined the operating system (`install_joined`); then the apps from the AUR
//! (`update_aur`). What the last two cannot do is said, and the update before them is still done. A job that runs has a note of
//! its own (again.rs): when Agora ends in the middle, the next one goes on from there.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pkg_root::{broker, sudo};
use yggdrasil_updates::history;

use crate::again::{Note, Place};
use crate::catalog::{Entry, Joined, Outside, Source};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Install,
    Reinstall,
    Remove,
    UpdateAll,
}

impl Op {
    pub fn verb(self) -> &'static str {
        match self {
            Op::Install => "Installing",
            Op::Reinstall => "Reinstalling",
            Op::Remove => "Removing",
            Op::UpdateAll => "Updating",
        }
    }
    pub fn done(self) -> &'static str {
        match self {
            Op::Install => "installed",
            Op::Reinstall => "reinstalled",
            Op::Remove => "removed",
            Op::UpdateAll => "completed",
        }
    }
    /// What a cancelled job leaves, in words. A cancelled install is taken back; a removal is not: what was removed
    /// before the cancel (the add-ons of an app, removed before it) stays removed.
    pub fn cancelled(self) -> &'static str {
        match self {
            Op::Remove => "Anything already removed stays removed.",
            Op::UpdateAll => "Anything already updated stays updated.",
            _ => "Anything downloaded or installed was removed.",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Waiting for the job before it: one package operation runs at a time (they share the package database's lock).
    Queued,
    Running,
    Done,
    Failed(String),
    /// The user cancelled it; whatever it had downloaded or installed was removed.
    Cancelled,
}

impl Status {
    /// Running or waiting to run.
    pub fn active(&self) -> bool {
        matches!(self, Status::Queued | Status::Running)
    }
}

/// What the steps of a removal take away, by name: an app's add-ons, then the app (`catalog::removal`). Empty for any other
/// job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Names {
    /// what each step still to end removes
    pub left: Vec<Vec<String>>,
    /// what the steps that ended well removed, also in the run before a Retry
    pub gone: Vec<String>,
}

impl Names {
    /// The step that ran ended well: what it removes is gone.
    pub fn step_done(&mut self) {
        if !self.left.is_empty() {
            self.gone.extend(self.left.remove(0));
        }
    }

    /// Whether some of it is gone and some is not.
    pub fn partly(&self) -> bool {
        !self.gone.is_empty() && !self.left.is_empty()
    }
}

/// Names in a sentence ("Tarot, Ciphers, and Hardware bench"), and whether they are several.
pub fn listed(names: &[String]) -> (String, bool) {
    match names {
        [] => (String::new(), false),
        [one] => (one.clone(), false),
        [one, other] => (format!("{one} and {other}"), true),
        [first @ .., last] => (format!("{}, and {last}", first.join(", ")), true),
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    /// The entry's id (or "*update*").
    pub id: String,
    pub title: String,
    pub op: Op,
    pub log: Vec<String>,
    /// What it is doing now, in words.
    pub phase: String,
    /// How far along the step that runs is, when the tool says (otherwise the bar just moves); `whole` is the job's.
    pub frac: Option<f32>,
    /// Which of its steps it is on (from 0), and for each whether it has a share of the bar, all of them equal.
    pub step: usize,
    pub shares: Vec<bool>,
    /// For each step whether it asks the root helper several times (yay, a component's command): a cancel takes back only the
    /// request that runs.
    pub parts: Vec<bool>,
    /// What a removal in several steps removed, and what it did not yet (YGG-407).
    pub names: Names,
    pub status: Status,
    /// What a full update that is done could not do: install what joined the operating system (`joined_note`), update the apps
    /// from the AUR (`update_aur`). Empty: nothing.
    pub note: String,
    /// Whether that was the AUR's part, its last step: the next press may begin there (`again`).
    pub aur_left: bool,
    /// Its Agora ended before all of it was begun (again.rs): the rest, from `step` on once it is over, waits for a Retry.
    pub cut: bool,
    /// Progress of the downloading part and of the installing part (pacman does them one after the other).
    pub dl: Option<f32>,
    pub inst: Option<f32>,
    pub dl_files: usize,
    pub dl_done: usize,
    pub dl_current: String,
    /// An AUR build through yay: how many packages it builds (its "(n/m) Parsing SRCINFO" lines), how many it has started, and
    /// the one it is on. While it is known, the bar follows the builds, not pacman's installs between them.
    pub aur_total: usize,
    pub aur_started: usize,
    pub aur_current: String,
    /// The apps from the AUR that yay said it would update, with the version each had.
    pub aur_updates: Vec<(String, String)>,
    pub started: Instant,
    /// When it was over, in seconds since 1970.
    pub ended: i64,
    /// When the progress last moved (the bar creeps on slowly while a build gives no numbers).
    pub moved: Instant,
    /// When it last printed anything (YGG-194: a step that stops printing for STALL is shown as stalled).
    pub heard: Instant,
    pub cancel_requested: bool,
    pub cancel_file: PathBuf,
    pub pid: Option<i32>,
}

pub type Shared = Arc<Mutex<Job>>;

/// Agora's own broker (pkg_root::broker): every request for administrator rights from the install that runs (yay's and the
/// component command's sudo stand-in, which find it through AGORA_SUDO_BROKER) is answered by Agora, which starts pkexec
/// itself. polkit remembers a password a few minutes for the program that asked, and that is now always Agora: one password for
/// every install and update in those minutes, where before each install (a new stand-in or broker) asked again, and a yay
/// install asked once more for marking the package as installed on purpose.
mod own {
    use super::*;

    /// The install running now: its job (where what pkexec prints goes), its cancel file and how to repaint.
    #[derive(Clone)]
    pub(super) struct Current {
        pub job: Shared,
        pub cancel: PathBuf,
        pub repaint: Arc<dyn Fn() + Send + Sync>,
    }

    pub(super) static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

    /// The socket, listening from the first install on; None when it cannot (no runtime folder): each install then has its
    /// own broker or asks for itself, as before.
    pub(super) fn socket() -> Option<&'static Path> {
        static SOCKET: OnceLock<Option<PathBuf>> = OnceLock::new();
        // the tests' installs never listen in this computer's runtime folder (and never share CURRENT with the test of `answer`)
        if cfg!(test) {
            return None;
        }
        SOCKET.get_or_init(start).as_deref()
    }

    fn start() -> Option<PathBuf> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        let uid = std::fs::metadata("/proc/self").ok()?.uid();
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
        let path = broker::socket_path(&runtime, std::process::id());
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path.parent()?).ok()?;
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).ok()?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).ok()?;
        let me = std::process::id();
        std::thread::spawn(move || broker::serve(listener, me, Arc::new(|args: &[OsString], pid: u32| answer("pkexec", args, pid))));
        Some(path)
    }

    /// One request (a stand-in's own arguments, from the process `pid`), with `pkexec` the program that asks: pkexec started by
    /// this process for it, what it prints read into the running install, its exit code. Without an install running, nothing is
    /// started.
    pub(super) fn answer(pkexec: &str, args: &[OsString], pid: u32) -> i32 {
        let rest = sudo::command(args);
        if rest.is_empty() {
            return 0;
        }
        let Some(cur) = CURRENT.lock().unwrap().clone() else { return broker::REFUSED };
        let argv = sudo::asked(rest, Some(cur.cancel.clone().into_os_string()), pid);
        // pkg-root's requests go to the helper Agora keeps for a while (YGG-95): one password for every install in that time
        if argv.first().is_some_and(|a| a == sudo::PKG_ROOT) {
            if let Some(code) = held::run(pkexec, &argv[1..], &cur) {
                return code;
            }
        }
        let child = Command::new(pkexec).args(&argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 127,
            Err(_) => return 126,
        };
        let mut readers = vec![];
        if let Some(o) = child.stdout.take() {
            readers.push(read_into(Box::new(o), cur.job.clone(), cur.repaint.clone()));
        }
        if let Some(e) = child.stderr.take() {
            readers.push(read_into(Box::new(e), cur.job.clone(), cur.repaint.clone()));
        }
        let code = child.wait().map(sudo::exit_code).unwrap_or(126);
        for r in readers {
            let _ = r.join();
        }
        code
    }
}

/// The helper Agora keeps for a while (`pkg-root --serve`, packages/agora-helpers/src/serve.rs; YGG-95): started once through
/// pkexec (the one password), it runs every pkg-root request of Agora's installs until 15 minutes after the last one, 30 at
/// most, and ends with Agora. Its standard input and output are Agora's alone.
mod held {
    use super::*;
    use std::io::Write;
    use std::process::{Child, ChildStdin, ChildStdout};

    struct Held {
        child: Child,
        to: ChildStdin,
        from: BufReader<ChildStdout>,
    }

    static HELD: Mutex<Option<Held>> = Mutex::new(None);

    /// Held while the helper does a request.
    static ASKING: Mutex<()> = Mutex::new(());

    /// Waits until the helper is done with the request that it does.
    pub(super) fn settled() {
        drop(ASKING.lock());
    }

    /// The kept helper let go (its input closed, so it ends): tests start from none.
    #[cfg(test)]
    pub(super) fn forget() {
        *HELD.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// One pkg-root request (its own arguments) through the kept helper, what it prints read into the running install: its
    /// exit code; also when starting the helper was refused (the password box dismissed: 126). None when no helper can be
    /// had (one without --serve, from an older package): the caller asks as before.
    pub(super) fn run(pkexec: &str, args: &[OsString], cur: &own::Current) -> Option<i32> {
        let mut g = HELD.lock().unwrap_or_else(|e| e.into_inner());
        // a helper whose time was up (or that the request below found ended) is started again, once
        for _ in 0..2 {
            if g.as_mut().is_some_and(|h| h.child.try_wait().ok().flatten().is_some()) {
                *g = None;
            }
            if g.is_none() {
                match start(pkexec) {
                    Ok(h) => *g = Some(h),
                    Err(code) => return code,
                }
            }
            let h = g.as_mut()?;
            let _asking = ASKING.lock();
            // maybe while the password was asked for
            if cur.job.lock().unwrap().cancel_requested {
                return Some(130);
            }
            match ask(h, args, cur) {
                Some(code) => return Some(code),
                None => *g = None,
            }
        }
        None
    }

    /// The helper started and past its READY; Err(Some(code)) when pkexec refused (126, 127), Err(None) when it is no
    /// helper that serves.
    fn start(pkexec: &str) -> Result<Held, Option<i32>> {
        let mut child = Command::new(pkexec)
            .arg(sudo::PKG_ROOT)
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| None)?;
        let (Some(to), Some(out)) = (child.stdin.take(), child.stdout.take()) else { return Err(None) };
        let mut from = BufReader::new(out);
        let mut line = String::new();
        if from.read_line(&mut line).is_ok() && line == "READY\n" {
            return Ok(Held { child, to, from });
        }
        drop(to);
        let code = child.wait().map(sudo::exit_code).unwrap_or(1);
        Err(matches!(code, 126 | 127).then_some(code))
    }

    /// One request and its frames; None when the helper ended before its answer.
    fn ask(h: &mut Held, args: &[OsString], cur: &own::Current) -> Option<i32> {
        let body = broker::encode(args);
        h.to.write_all(format!("R {}\n", body.len()).as_bytes()).ok()?;
        h.to.write_all(&body).ok()?;
        h.to.flush().ok()?;
        let mut pending: Vec<u8> = Vec::new();
        let mut line = String::new();
        loop {
            line.clear();
            if h.from.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Some(n) = line.strip_prefix("O ").and_then(|n| n.trim().parse::<usize>().ok()) {
                let mut chunk = vec![0u8; n];
                h.from.read_exact(&mut chunk).ok()?;
                pending.extend_from_slice(&chunk);
                // whole lines go to the install's reader as they come (programs redraw with carriage returns too)
                while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                    let l: Vec<u8> = pending.drain(..=i).collect();
                    for part in String::from_utf8_lossy(&l).split('\r') {
                        read_line(&mut cur.job.lock().unwrap(), part);
                    }
                    (cur.repaint)();
                }
            } else {
                // the answer, or anything else (the helper is not well): None
                let code = line.strip_prefix("X ").and_then(|c| c.trim().parse::<i32>().ok())?;
                if !pending.is_empty() {
                    read_line(&mut cur.job.lock().unwrap(), &String::from_utf8_lossy(&pending));
                    (cur.repaint)();
                }
                return Some(code);
            }
        }
    }
}

/// What a job's program prints, read into the job line by line on a thread of its own (programs redraw progress with carriage
/// returns: both end a "line").
pub fn read_into(st: Box<dyn Read + Send>, j: Shared, repaint: Arc<dyn Fn() + Send + Sync>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut r = BufReader::new(st);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = r.read_until(b'\n', &mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            let text = String::from_utf8_lossy(&buf).into_owned();
            for part in text.split('\r') {
                read_line(&mut j.lock().unwrap(), part);
            }
            repaint();
        }
    })
}

/// With Agora's own broker listening, a component's command runs as it is (its stand-ins ask Agora); without it, under a
/// broker of its own (`under_broker`), as `command` gives it.
fn through_own_broker(prog: String, args: Vec<String>, own: bool) -> (String, Vec<String>) {
    if own && prog == SUDO_WRAPPER && args.len() > 2 && args[0] == "--broker" && args[1] == "--" {
        return (args[2].clone(), args[3..].to_vec());
    }
    // a repository install, reinstall or removal (`pkexec pkg-root CANCELFILE [SNAP_PAC_SKIP=y] pacman ...`) runs as the sudo
    // stand-in's pacman, which asks Agora with the same cancel file (AGORA_CANCEL_FILE): every root step then comes through one
    // place
    if own && prog == "pkexec" && args.len() > 2 && args[0] == ROOT_HELPER && (args[2] == "pacman" || args[2] == sudo::NO_SNAPSHOTS) {
        return (SUDO_WRAPPER.into(), args[2..].to_vec());
    }
    (prog, args)
}

/// A command run with the sudo stand-in as its broker: the stand-in asks for everything under it, the component command's own
/// steps and its yay's, so polkit, which remembers a password for the one program that asked, asks once for the whole install.
fn under_broker(cmd: Vec<String>) -> (String, Vec<String>) {
    let mut args = vec!["--broker".to_string(), "--".to_string()];
    args.extend(cmd);
    (SUDO_WRAPPER.into(), args)
}

/// A stand-in for `sudo` that asks through the desktop's password box (pkexec), for yay and for an OS's component command (AGORA_SUDO).
pub const SUDO_WRAPPER: &str = "/usr/lib/agora/sudo";
/// Runs one narrow pacman command as root and can cancel and clean it up (see packages/agora-helpers; the Python script it replaced is in git, packages/market/helpers/python/pkg-root until 2026-11-15).
const ROOT_HELPER: &str = "/usr/lib/agora/pkg-root";
/// Replaced by the job's cancel file when it starts.
const CANCEL: &str = "{CANCEL}";
/// Stands for what installs what joined the operating system, and for the update of the apps from the AUR (`update_steps`).
pub const JOINED: &str = "{JOINED}";
pub const AUR: &str = "{AUR}";

/// One command of a job: the program and its arguments.
pub type Step = (String, Vec<String>);

/// The command for an entry and operation, as program + arguments; None when it cannot be done here (a plugin).
pub fn command(e: &Entry, op: Op) -> Option<Step> {
    source_command(&e.source, op, crate::catalog::component_command())
}

/// The steps that do it: that command, after a full update where one has to come first (`catalog::lists_first`).
pub fn steps(e: &Entry, op: Op) -> Option<Vec<Step>> {
    let step = command(e, op)?;
    Some(if crate::catalog::lists_first(&e.source, op) { vec![repositories_update(), step] } else { vec![step] })
}

/// The commands that remove several things in the order given (`catalog::removal`: an app's installed add-ons, then the
/// app), one job's steps, with the names of what each removes; None when one of them cannot be removed here. Every root step
/// is one of the pacman calls the root helper already accepts (`pacman -Rs`), or the component command's own.
pub fn remove_steps(order: &[(Source, Vec<String>)]) -> Option<(Vec<Step>, Names)> {
    remove_steps_with(order, crate::catalog::component_command())
}

fn remove_steps_with(order: &[(Source, Vec<String>)], component: Option<Vec<String>>) -> Option<(Vec<Step>, Names)> {
    let steps: Option<Vec<Step>> = order.iter().map(|(s, _)| source_command(s, Op::Remove, component.clone())).collect();
    let names = Names { left: order.iter().map(|(_, names)| names.clone()).collect(), gone: vec![] };
    steps.filter(|s| !s.is_empty()).map(|s| (s, names))
}

/// The steps of a full update. The repositories' packages come first, by pacman alone, which takes nothing from the AUR: nothing
/// has to be held back from it, and an old package that a repository's one replaces is replaced. Then what joined the
/// operating system (`catalog::joined`) and the apps from the AUR, all in one job through the same helper, so with one
/// password. What there is of both is worked out when the step's turn comes, because the update before it fetches the
/// package lists and may bring the news; `joined` and `aur` are what was found before, for the bar.
pub fn update_steps(joined: Vec<String>, aur: Vec<String>) -> Vec<Step> {
    vec![repositories_update(), (JOINED.into(), joined), (AUR.into(), aur)]
}

/// The full update of the repositories' packages.
fn repositories_update() -> Step {
    request(&["pacman", "-Syu", "--noconfirm"].map(String::from))
}

/// The step that asks the root helper for one thing.
pub fn request(words: &[String]) -> Step {
    ("pkexec".into(), [ROOT_HELPER, CANCEL].map(String::from).iter().chain(words).cloned().collect())
}

/// `joined_install`, or a test's own.
type Install = Box<dyn Fn(&[String], bool) -> Option<Step> + Send>;

/// The command that step runs: one install, as of an app that was asked for, with snapshots of its own (snap-pac's) or without.
fn joined_install(names: &[String], snapshots: bool) -> Option<Step> {
    let (prog, mut args) = source_command(&Source::Pacman(names.to_vec()), Op::Install, None)?;
    if !snapshots {
        args.insert(2, sudo::NO_SNAPSHOTS.into());
    }
    Some((prog, args))
}

/// What the steps of `update_steps` and the job's note need of this computer; the tests have their own.
pub struct System {
    pub joined: Box<dyn Fn() -> Vec<Joined> + Send>,
    install: Install,
    /// `catalog::from_outside`
    pub outside: Box<dyn Fn() -> Option<Outside> + Send>,
    yay: String,
    /// the program asked what is installed (`still_there`)
    pacman: PathBuf,
    /// what pacman writes down of all it does
    log: PathBuf,
    place: Place,
}

impl System {
    pub fn here() -> System {
        System {
            joined: Box::new(crate::catalog::joined),
            install: Box::new(joined_install),
            outside: Box::new(crate::catalog::from_outside),
            yay: "yay".into(),
            pacman: "pacman".into(),
            log: history::LOG.into(),
            place: Place::here(),
        }
    }
}

/// pacman's log from where a job began: what the job did to the packages so far.
struct Since {
    log: PathBuf,
    from: u64,
}

impl Since {
    fn now(log: &Path) -> Since {
        Since { log: log.to_path_buf(), from: std::fs::metadata(log).map_or(0, |m| m.len()) }
    }

    /// What was written since; nothing when the log cannot be read. One shorter than it was has been cleared: all of it is new.
    fn text(&self) -> String {
        let read = || {
            let mut f = std::fs::File::open(&self.log)?;
            let from = if f.metadata()?.len() < self.from { 0 } else { self.from };
            f.seek(SeekFrom::Start(from))?;
            let mut new = vec![];
            f.read_to_end(&mut new).map(|_| new)
        };
        String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
    }

    /// Whether packages changed.
    fn changed(&self) -> bool {
        !history::parse(&self.text()).is_empty()
    }
}

/// What pacman's errors begin with. The root helper's pacman speaks English, whatever the session does.
const ERROR: &str = "error:";

/// What a hook said that stopped pacman before it changed anything: its last line. (An operating system has such hooks: no update
/// while a rollback waits for the restart, no kernel while /boot is not mounted.) pacman itself says only that one of them failed. Its
/// errors and what its hooks print can come in another order than they were written.
fn hooks_reason(said: &[String]) -> Option<String> {
    if pacmans_reason(said)? != "failed to run transaction hooks" {
        return None;
    }
    // "(1/6) Checking that /boot is mounted..."
    let step = |l: &String| {
        let counted = l.strip_prefix('(').and_then(|l| l.split_once(") ")?.0.split_once('/'));
        counted.is_some_and(|(n, m)| [n, m].iter().all(|x| x.trim().parse::<u32>().is_ok()))
    };
    let from = said.iter().rposition(step)? + 1;
    let own = |l: &&String| !l.trim().is_empty() && !l.contains(ERROR) && !l.starts_with("Errors occurred");
    let line = said[from..].iter().rfind(own)?.trim();
    // the program's name before it is nothing for a person
    let words = match line.split_once(": ") {
        Some((name, words)) if !name.contains(' ') => words,
        _ => line,
    };
    // one that the job's log has cut goes to its last whole sentence
    let whole = if line.chars().count() < LINE { words } else { words.rsplit_once(". ").map_or(words, |(whole, _)| whole) };
    Some(whole.trim_end_matches('.').to_string()).filter(|w| !w.is_empty())
}

/// pacman's own short reason in what it printed: what the brackets of its last error hold ("failed to commit transaction
/// (conflicting files)"), else that error's words ("target not found: x"). An error can follow a question on the same line.
fn pacmans_reason(said: &[String]) -> Option<String> {
    let errors: Vec<&str> = said.iter().filter_map(|l| l.rsplit_once(ERROR)).map(|(_, words)| words.trim()).collect();
    let reason = errors.iter().rev().find_map(|e| in_brackets(e)).or(errors.last().copied());
    reason.filter(|r| !r.is_empty()).map(str::to_string)
}

/// Whether a try failed because no server answered. pacman has a line for each file and server, with the reason in curl's own
/// words; no other error names a package's file without its folder.
fn no_answer(said: &[String]) -> bool {
    let file = |l: &&String| {
        let end = l.find(".pkg.tar").filter(|_| l.contains(ERROR));
        end.is_some_and(|end| !l[..end].rsplit([' ', '\'', '"']).next().is_some_and(|name| name.contains('/')))
    };
    let failed: Vec<_> = said.iter().filter(file).collect();
    !failed.is_empty() && !failed.iter().any(|l| l.contains("The requested URL returned error"))
}

/// What the brackets at the end of a line hold, others inside them kept ("invalid or corrupted package (checksum)").
fn in_brackets(line: &str) -> Option<&str> {
    let line = line.strip_suffix(')')?;
    let mut open = 1;
    let start = line.char_indices().rev().find(|(_, c)| {
        open += match c {
            ')' => 1,
            '(' => -1,
            _ => 0,
        };
        open == 0
    });
    start.map(|(i, _)| &line[i + 1..])
}

/// The second step of `update_steps`: what joined the operating system goes in, all in one go. When that fails each is tried by itself,
/// so that one that cannot be installed keeps none of the others away, until three tries in a row had no answer from any server:
/// each waits for every one of them, and the first by itself may be the only one with that trouble. The job's note names what stayed out, and why. `run` runs a command of the job.
fn install_joined(j: &Shared, system: &System, since: &Since, run: impl Fn(Step) -> Result<Option<i32>, String>) {
    let joined = (system.joined)();
    if joined.is_empty() {
        return;
    }
    let (all, os) = (joined.len(), crate::catalog::system_name());
    let mut tries = vec![joined];
    let mut out: Vec<(String, String)> = vec![];
    let mut unanswered = 0;
    while let Some(group) = tries.pop() {
        let heading = match &group[..] {
            [p] if all > 1 => format!("Installing {} by itself...", p.name),
            _ => format!("Installing new software for {os}..."),
        };
        {
            let mut g = j.lock().unwrap();
            push_log(&mut g, &heading);
            g.phase = heading.clone();
        }
        let names: Vec<String> = group.iter().map(|p| p.package.clone()).collect();
        // to undo it, a press of the button is one update: what changed the packages first took the snapshots of all of it
        let Some(step) = (system.install)(&names, !since.changed()) else { break };
        let end = run(step);
        if j.lock().unwrap().cancel_requested {
            return;
        }
        let (reason, hopeless) = match end {
            Ok(Some(0)) => {
                unanswered = 0;
                continue;
            }
            // another try would only ask for the password again, or not start either
            Ok(code @ Some(126 | 127)) => (why(code), true),
            Err(e) => (e, true),
            Ok(code) => {
                let g = j.lock().unwrap();
                let from = g.log.iter().rposition(|l| *l == heading).map_or(0, |i| i + 1);
                let said = &g.log[from..];
                unanswered = if no_answer(said) { unanswered + 1 } else { 0 };
                (hooks_reason(said).or_else(|| pacmans_reason(said)).unwrap_or_else(|| why(code)), unanswered > 2)
            }
        };
        if !hopeless && group.len() > 1 {
            tries.extend(group.into_iter().rev().map(|p| vec![p]));
            continue;
        }
        let rest = if hopeless { std::mem::take(&mut tries) } else { vec![] };
        out.extend(group.into_iter().chain(rest.into_iter().rev().flatten()).map(|p| (p.name, reason.clone())));
    }
    if !out.is_empty() {
        j.lock().unwrap().note = joined_note(os, all, &out);
    }
}

/// What stayed out (`out`: each one's name and the reason) of the `all` that joined the operating system, in words: those with
/// one reason together, and only the reason when it is the same for all of several.
fn joined_note(os: &str, all: usize, out: &[(String, String)]) -> String {
    let mut reasons: Vec<(&str, Vec<String>)> = vec![];
    for (name, reason) in out {
        match reasons.iter_mut().find(|(r, _)| r == reason) {
            Some((_, names)) => names.push(name.clone()),
            None => reasons.push((reason, vec![name.clone()])),
        }
    }
    let some: Vec<String> = reasons.iter().map(|(reason, names)| format!("{} ({reason})", listed(names).0)).collect();
    match &reasons[..] {
        _ if out.len() < all => format!("some of the new software for {os} couldn't be installed: {}", some.join("; ")),
        [(reason, names)] if names.len() > 1 => format!("the new software for {os} couldn't be installed: {reason}"),
        _ => format!("the new software for {os} couldn't be installed: {}", some.join("; ")),
    }
}

/// Why the AUR is not asked on a system where a repository has no package list: what came from there cannot be told from what
/// came from elsewhere then.
pub const NO_LISTS: &str = "a package list is missing";

/// What the job's note and the Updates page say of an AUR that could not be asked.
pub fn aur_unchecked(why: &str) -> String {
    format!("the apps from the AUR couldn't be checked: {why}")
}

/// The last step of `update_steps`: the apps from the AUR, by yay, which is not started when nothing here is the AUR's to
/// update. The update before it stands whatever happens here: the job's note names the apps that are not updated, or says why
/// the AUR could not be asked. `run` runs a command of the job.
fn update_aur(j: &Shared, system: &System, run: impl Fn(Step) -> Result<Option<i32>, String>) {
    let heading = "Updating apps from the AUR...";
    {
        let mut g = j.lock().unwrap();
        push_log(&mut g, heading);
        g.phase = heading.into();
    }
    let left = match (system.outside)() {
        None => aur_unchecked(NO_LISTS),
        Some(Outside { foreign, skip }) if foreign.iter().all(|p| skip.contains(p)) => return,
        Some(Outside { skip, .. }) => {
            let end = run((system.yay.clone(), aur_update(&skip)));
            let g = j.lock().unwrap();
            if g.cancel_requested || end == Ok(Some(0)) {
                return;
            }
            let from = g.log.iter().rposition(|l| *l == heading).map_or(0, |i| i + 1);
            let silent = aur_silent(&g.log[from..]);
            let (apps, _) = listed(&still_there(&system.pacman, &g.aur_updates));
            match (end, silent) {
                // yay ended with an error after all of them went in
                _ if apps.is_empty() && !g.aur_updates.is_empty() => return,
                (Err(e), _) => format!("the apps from the AUR couldn't be updated: {e}"),
                (Ok(_), Some(why)) if apps.is_empty() => aur_unchecked(why),
                // the system's word, not pkexec's: yay names the apps before it asks for any rights
                (Ok(Some(127)), _) if apps.is_empty() => "the apps from the AUR couldn't be updated: yay couldn't be started".into(),
                (Ok(code), _) if apps.is_empty() => format!("the apps from the AUR couldn't be updated: {}", why(code)),
                (Ok(code @ Some(126 | 127)), _) => format!("{apps} from the AUR couldn't be updated: {}", why(code)),
                (Ok(_), Some(why)) => format!("{apps} from the AUR couldn't be updated: {why}"),
                // yay's exit code tells nothing more, its words are under Show details
                (Ok(_), None) => format!("{apps} from the AUR couldn't be updated"),
            }
        }
    };
    let mut g = j.lock().unwrap();
    g.aur_left = true;
    g.note = if g.note.is_empty() { left } else { format!("{}; {left}", g.note) };
}

/// What yay is asked to install in this step, by name; empty for any other step. The build tools that go with it are no app.
pub fn aur_apps((prog, args): &Step) -> Vec<&str> {
    if prog != "yay" {
        return vec![];
    }
    let names = args.iter().map(String::as_str).filter(|a| !a.starts_with('-') && ![SUDO_WRAPPER, "base-devel"].contains(a));
    names.collect()
}

/// yay's arguments for the update of the apps from the AUR alone: it refreshes no package list and updates nothing of the
/// repositories. `skip` came from elsewhere, whatever the AUR has under those names.
fn aur_update(skip: &[String]) -> Vec<String> {
    let mut a = ["-Sua", "--noconfirm", "--sudo", SUDO_WRAPPER].map(String::from).to_vec();
    if !skip.is_empty() {
        a.extend(["--ignore".into(), skip.join(",")]);
    }
    a
}

/// Those of the packages given that are installed in the version given with them.
fn still_there(pacman: &Path, packages: &[(String, String)]) -> Vec<String> {
    if packages.is_empty() {
        return vec![];
    }
    let said = Command::new(pacman).arg("-Q").args(packages.iter().map(|(name, _)| name)).stdin(Stdio::null()).output();
    let said = said.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let here = |(name, version): &&(String, String)| said.lines().any(|l| l.split_once(' ') == Some((name, version)));
    packages.iter().filter(here).map(|(name, _)| name.clone()).collect()
}

/// A step as it is started: with the job's cancel file, the download limit for yay, and through Agora's own broker (`own`:
/// it listens).
fn ready((prog, args): Step, cancel_file: &Path, own: bool) -> Step {
    let args: Vec<String> = args.into_iter().map(|a| if a == CANCEL { cancel_file.to_string_lossy().into_owned() } else { a }).collect();
    let args = if prog == "yay" { with_download_limit(args) } else { args };
    through_own_broker(prog, args, own)
}

/// Why a step that did not end well stopped.
fn why(code: Option<i32>) -> String {
    match code {
        // pkexec: 126 = the password box was dismissed or the password was wrong, 127 = not authorised
        Some(126) | Some(127) => "administrator permission wasn't given".into(),
        Some(c) => format!("it stopped with an error (code {c})"),
        None => "it was stopped".into(),
    }
}

/// The command for one source; `component` is the operating system's component command, if it has one.
fn source_command(source: &Source, op: Op, component: Option<Vec<String>>) -> Option<Step> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let with = |mut base: Vec<String>, pk: &[String]| {
        base.extend(pk.iter().cloned());
        base
    };
    Some(match (source, op) {
        (Source::Pacman(p), Op::Install) => {
            ("pkexec".into(), with(s(&[ROOT_HELPER, CANCEL, "pacman", "-S", "--needed", "--noconfirm"]), p))
        }
        (Source::Pacman(p), Op::Reinstall) => ("pkexec".into(), with(s(&[ROOT_HELPER, CANCEL, "pacman", "-S", "--noconfirm"]), p)),
        (Source::Pacman(p), Op::Remove) | (Source::Aur(p), Op::Remove) => {
            ("pkexec".into(), with(s(&[ROOT_HELPER, CANCEL, "pacman", "-Rs", "--noconfirm"]), p))
        }
        // base-devel with it: a build needs the build tools, which an OS may leave off its image (Labyrinth does; --needed
        // makes it nothing where they are installed)
        (Source::Aur(p), Op::Install) => {
            ("yay".into(), with(s(&["-S", "--needed", "--noconfirm", "--sudo", SUDO_WRAPPER, "base-devel"]), p))
        }
        (Source::Aur(p), Op::Reinstall) => ("yay".into(), with(s(&["-S", "--noconfirm", "--sudo", SUDO_WRAPPER]), p)),
        (Source::Flatpak(a), Op::Install) => ("flatpak".into(), s(&["install", "--user", "-y", "--noninteractive", "flathub", a])),
        (Source::Flatpak(a), Op::Reinstall) => {
            ("flatpak".into(), s(&["install", "--user", "-y", "--noninteractive", "--reinstall", "flathub", a]))
        }
        (Source::Flatpak(a), Op::Remove) => ("flatpak".into(), s(&["uninstall", "--user", "-y", "--noninteractive", a])),
        (Source::Component(c), op) => {
            let mut cmd = component.filter(|c| !c.is_empty())?;
            cmd.extend(s(&[if op == Op::Remove { "remove" } else { "install" }, c]));
            under_broker(cmd)
        }
        // a full update is no app's: `update_steps`
        (_, Op::UpdateAll) | (Source::Plugin { .. }, _) => return None,
    })
}

/// Why yay could not ask the AUR, in the words of the job's note and the Updates page; None when it stopped at something else, or at
/// nothing. Its lines (yay 13.1, English in every language): "-> request failed: Get "https://...": dial tcp: ...", "-> AUR is
/// unavailable at this moment", "-> response decoding failed: ..." and "-> status 429: Rate limit reached". Only its last word counts:
/// it says the same when a question about a dependency got no answer, asks again and goes on.
pub fn aur_silent(said: &[String]) -> Option<&'static str> {
    let last = said.iter().rev().find_map(|l| l.strip_prefix("-> "))?;
    if last.starts_with("status 429") {
        return Some("it isn't accepting more requests from your internet connection for now");
    }
    let silent = ["request failed: ", "AUR is unavailable", "response decoding failed", "status "];
    silent.iter().any(|s| last.starts_with(s)).then_some("it didn't respond")
}

/// The overall progress from what is known: downloading and installing are two stretches (when there was a download, each is half).
fn overall(job: &Job) -> Option<f32> {
    match (job.dl, job.inst) {
        (Some(d), Some(i)) => Some(0.5 * d + 0.5 * i),
        (Some(d), None) => Some(0.5 * d),
        (None, Some(i)) => Some(i),
        (None, None) => None,
    }
}

fn set_progress(job: &mut Job) {
    let new = overall(job);
    if new != job.frac {
        // never backwards
        job.frac = match (job.frac, new) {
            (Some(old), Some(n)) if n < old => Some(old),
            (_, n) => n,
        };
        job.moved = Instant::now();
    }
}

/// The line without terminal colour codes (ESC [ ... letter).
pub fn plain(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                for x in chars.by_ref() {
                    if x.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// "(n/m)" somewhere in a line: (n, m).
fn count_in(line: &str) -> Option<(usize, usize)> {
    let (_, rest) = line.split_once('(')?;
    let (inner, _) = rest.split_once(')')?;
    let (n, m) = inner.split_once('/')?;
    Some((n.trim().parse().ok()?, m.trim().parse().ok()?))
}

/// The bar during an AUR build: the packages built so far plus how far the current one is (`stage`, 0 to 1), never backwards.
fn aur_progress(job: &mut Job, stage: f32) {
    let total = job.aur_total.max(job.aur_started).max(1) as f32;
    let v = ((job.aur_started.saturating_sub(1) as f32 + stage) / total * 0.97).clamp(0.0, 1.0);
    if job.frac.map(|f| v > f).unwrap_or(true) {
        job.frac = Some(v);
        job.moved = Instant::now();
    }
}

/// yay's line about an app it is going to update ("2  aur/spotify  1-1 -> 2-1 [1d]"): its name and the installed version.
fn aur_updated(line: &str) -> Option<(String, String)> {
    let mut words = line.split_whitespace().skip_while(|w| !w.starts_with("aur/"));
    let (name, version) = (words.next()?.strip_prefix("aur/")?, words.next()?);
    (words.next() == Some("->")).then(|| (name.to_string(), version.to_string()))
}

/// What yay and makepkg say about an AUR build; true when the line was one of theirs.
fn read_aur(job: &mut Job, line: &str) -> bool {
    if let Some(app) = aur_updated(line) {
        job.aur_updates.push(app);
        return true;
    }
    // yay: "(1/2) Parsing SRCINFO: name", "(1/2) Downloaded PKGBUILD: name" (with or without ":: " in front)
    if line.contains("Parsing SRCINFO") || line.contains("Downloaded PKGBUILD") || line.contains("Failed to download PKGBUILD") {
        if let Some((_, m)) = count_in(line) {
            job.aur_total = job.aur_total.max(m);
        }
        job.phase = "Downloading the build files".into();
        return true;
    }
    let named = |prefix: &str| {
        line.strip_prefix("==> ").and_then(|l| l.strip_prefix(prefix)).map(|r| r.split_whitespace().next().unwrap_or("").to_string())
    };
    let which = |job: &Job| {
        if job.aur_total > 1 {
            format!("{} ({} of {})", job.aur_current, job.aur_started.min(job.aur_total), job.aur_total)
        } else {
            job.aur_current.clone()
        }
    };
    if let Some(name) = named("Making package: ") {
        job.aur_started += 1;
        job.aur_current = name;
        job.phase = format!("Building {}", which(job));
        aur_progress(job, 0.02);
        return true;
    }
    if job.aur_current.is_empty() {
        return false;
    }
    for (needle, word, stage) in [
        ("==> Starting build()", "Building", 0.1),
        ("==> Starting package()", "Packaging", 0.7),
        ("==> Finished making:", "Installing", 0.85),
    ] {
        if line.starts_with(needle) {
            job.phase = format!("{word} {}", which(job));
            aur_progress(job, stage);
            return true;
        }
    }
    // makepkg's other steps ("==> Retrieving sources...", "  -> Removing libtool files...") keep the build's words, and a
    // source download's percentages are not the whole job's
    line.starts_with("==> ")
        || line.starts_with("-> ")
        || line.starts_with("% Total")
        || line.split_whitespace().next().is_some_and(|w| w.parse::<u32>().is_ok() && line.contains("--:--"))
}

/// Fold one line of output into the job: its phase, and its progress when the line says one.
pub fn read_line(job: &mut Job, raw: &str) {
    let line = plain(raw);
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    if read_aur(job, line) {
        push_log(job, line);
        return;
    }
    let percent = line
        .split_whitespace()
        .rev()
        .find_map(|w| w.strip_suffix('%').and_then(|n| n.parse::<f32>().ok()))
        .filter(|p| (0.0..=100.0).contains(p));
    // pacman: "Packages (3) a-1 b-2 c-3" says how many files may need downloading
    if let Some(rest) = line.strip_prefix("Packages (") {
        if let Some((n, _)) = rest.split_once(')') {
            if let Ok(n) = n.trim().parse::<usize>() {
                job.dl_files = n.max(1);
            }
        }
    }
    // a download bar: "krita-5.3-1-x86_64.pkg.tar.zst  64.1 MiB  9.5 MiB/s 00:07 [####] 45%"
    if line.contains(".pkg.tar") || (line.contains("MiB/s") || line.contains("KiB/s")) && percent.is_some() {
        let name = line.split_whitespace().next().unwrap_or("").to_string();
        if name != job.dl_current {
            if !job.dl_current.is_empty() {
                job.dl_done += 1;
            }
            job.dl_current = name;
        }
        if let Some(p) = percent {
            let files = job.dl_files.max(1) as f32;
            job.dl = Some(((job.dl_done as f32 + p / 100.0) / files).clamp(0.0, 1.0));
        }
        job.phase = "Downloading".into();
        if job.aur_total == 0 {
            set_progress(job);
        }
    } else if let Some(rest) = line.strip_prefix('(') {
        // pacman: "(2/5) installing foo" -- the download part is over by now
        if let Some((counts, text)) = rest.split_once(") ") {
            if let Some((n, m)) = counts.split_once('/') {
                if let (Ok(n), Ok(m)) = (n.trim().parse::<f32>(), m.trim().parse::<f32>()) {
                    if m > 0.0 {
                        if job.dl.is_some() {
                            job.dl = Some(1.0);
                        }
                        let within = percent.map(|p| p / 100.0).unwrap_or(0.0);
                        job.inst = Some(((n - 1.0 + within) / m).clamp(0.0, 1.0));
                        job.phase = text.split(" [").next().unwrap_or(text).trim().to_string();
                        if job.aur_total == 0 {
                            set_progress(job);
                        } else if !job.aur_current.is_empty() {
                            // a built package going in; the bar stays with the builds
                            aur_progress(job, 0.95);
                        }
                    }
                }
            }
        }
    } else {
        // yay / makepkg stages
        for (needle, phase, floor) in [
            ("Cloning", "Downloading the build files", 0.02),
            ("Downloading", "Downloading", 0.04),
            ("Making package", "Building", 0.08),
            ("Starting build()", "Building", 0.12),
            ("Starting package()", "Packaging", 0.6),
            ("Finished making", "Built, installing", 0.7),
            ("Installing", "Installing", 0.0),
            ("Removing", "Removing", 0.0),
            ("Updating", "Updating", 0.0),
        ] {
            if line.contains(needle) {
                job.phase = phase.to_string();
                if floor > 0.0 && job.frac.map(|f| f < floor).unwrap_or(true) {
                    job.frac = Some(floor);
                    job.moved = Instant::now();
                }
                break;
            }
        }
        // a lone percentage (flatpak, curl)
        if let Some(p) = percent {
            if job.dl.is_none() && job.inst.is_none() && !line.contains("memory") {
                let v = p / 100.0;
                if job.frac.map(|f| v >= f).unwrap_or(true) {
                    job.frac = Some(v);
                    job.moved = Instant::now();
                }
            }
        }
    }
    push_log(job, line);
}

/// The most letters of a line that a job's log keeps.
const LINE: usize = 300;

fn push_log(job: &mut Job, line: &str) {
    job.heard = Instant::now();
    if job.log.last().map(|l| l.as_str()) != Some(line) {
        job.log.push(line.chars().take(LINE).collect());
        if job.log.len() > 400 {
            job.log.remove(0);
        }
    }
}

/// Ask a running job to stop: the Marketplace's side is signalled, the administrator side is told through its cancel file.
pub fn request_cancel(job: &Shared) {
    let mut g = job.lock().unwrap();
    if g.status == Status::Queued {
        // nothing ran: it just leaves the queue
        g.status = Status::Cancelled;
        g.phase = "Canceled before it started".into();
        return;
    }
    if g.status != Status::Running || g.cancel_requested {
        return;
    }
    g.cancel_requested = true;
    g.phase = "Canceling and cleaning up. A package that's being installed right now will finish first...".into();
    let _ = std::fs::write(&g.cancel_file, b"cancel");
    if let Some(pid) = g.pid {
        // the user-level programs (yay, makepkg, flatpak ...) are in their own group
        unsafe { libc_killpg(pid, 15) };
    }
}

extern "C" {
    #[link_name = "killpg"]
    fn libc_killpg(pgrp: i32, sig: i32) -> i32;
}

fn cancel_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp")).join("agora")
}

/// What to undo when a job is cancelled, beyond what the administrator helper removes: folders the build left in the user's cache, and
/// a Flatpak that was not installed before.
#[derive(Default, Clone)]
pub struct Undo {
    pub dirs: Vec<PathBuf>,
    pub flatpak: Option<String>,
}

/// A job that waits (`Status::Queued`) until `run` starts it.
pub fn queued(id: &str, title: &str, op: Op) -> Shared {
    let _ = std::fs::create_dir_all(cancel_dir());
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let cancel_file = cancel_dir().join(format!("{safe}-{}.cancel", std::process::id()));
    let _ = std::fs::remove_file(&cancel_file);
    let now = Instant::now();
    Arc::new(Mutex::new(Job {
        id: id.to_string(),
        title: title.to_string(),
        op,
        log: vec![],
        phase: "Waiting for the previous one to finish".into(),
        frac: None,
        step: 0,
        shares: vec![true],
        parts: vec![],
        names: Names::default(),
        status: Status::Queued,
        note: String::new(),
        aur_left: false,
        cut: false,
        dl: None,
        inst: None,
        dl_files: 1,
        dl_done: 0,
        dl_current: String::new(),
        aur_total: 0,
        aur_started: 0,
        aur_current: String::new(),
        aur_updates: vec![],
        started: now,
        ended: 0,
        moved: now,
        heard: now,
        cancel_requested: false,
        cancel_file,
        pid: None,
    }))
}

/// Runs a job made by `queued` in the background: its steps one after the other, until one does not end well. It fills in
/// as it goes. `repaint` is called on every change, `done` at the end.
pub fn run(
    job: Shared,
    steps: Vec<Step>,
    undo: Undo,
    repaint: impl Fn() + Send + Sync + 'static,
    done: impl FnOnce(Status) + Send + 'static,
) {
    run_on(job, steps, undo, System::here(), repaint, done)
}

/// A job of these steps begins.
pub fn begin(g: &mut Job, steps: &[Step]) {
    g.status = Status::Running;
    g.phase = format!("{}...", g.op.verb());
    g.started = Instant::now();
    g.moved = g.started;
    g.heard = g.started;
    g.step = 0;
    g.parts = steps.iter().map(|(prog, _)| !["pkexec", "flatpak"].contains(&prog.as_str())).collect();
    // what a full update brings besides the repositories' has a share of the bar only when some is known by now
    g.shares = steps.iter().map(|(prog, known)| ![JOINED, AUR].contains(&prog.as_str()) || !known.is_empty()).collect();
    if !g.shares.contains(&true) {
        g.shares.fill(true);
    }
}

/// `run` on the computer given.
fn run_on(
    job: Shared,
    steps: Vec<Step>,
    undo: Undo,
    system: System,
    repaint: impl Fn() + Send + Sync + 'static,
    done: impl FnOnce(Status) + Send + 'static,
) {
    let cancel_file = {
        let mut g = job.lock().unwrap();
        begin(&mut g, &steps);
        g.cancel_file.clone()
    };
    let j = job;
    let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(repaint);
    let socket = own::socket();
    std::thread::spawn(move || {
        if socket.is_some() {
            *own::CURRENT.lock().unwrap() = Some(own::Current { job: j.clone(), cancel: cancel_file.clone(), repaint: repaint.clone() });
        }
        let mut note = cancel_file.file_stem().and_then(|name| Note::take(&system.place, name.to_str()?));
        let since = Since::now(&system.log);
        let run = |step: Step| run_step(&j, step, &cancel_file, socket, &repaint);
        let mut end = Ok(Some(0));
        let last = steps.len().saturating_sub(1);
        for (n, step) in steps.iter().enumerate() {
            let now = j.lock().unwrap().clone();
            // cancelled between two steps: the next one never starts
            if now.cancel_requested {
                break;
            }
            if let Some(note) = &mut note {
                note.step(&now, &steps, &undo);
            }
            match step.0.as_str() {
                JOINED => install_joined(&j, &system, &since, run),
                AUR => update_aur(&j, &system, run),
                _ => {
                    end = run(step.clone());
                    if end != Ok(Some(0)) {
                        break;
                    }
                    j.lock().unwrap().names.step_done();
                }
            }
            // it ended: the job is on the next one from here, whatever happens before that one starts (`Job::rest`)
            if n < last {
                j.lock().unwrap().next_step();
            }
        }
        if socket.is_some() {
            *own::CURRENT.lock().unwrap() = None;
        }
        // the helper looks for the cancel file now and then, and takes away what it did: both before the file goes
        if j.lock().unwrap().cancel_requested {
            held::settled();
        }
        let status = finish(&j, end, &undo, unix_now());
        if let Some(note) = note {
            note.over();
        }
        repaint();
        done(status);
    });
}

/// A job is over, since `ended`: `end` is the exit code of the step that ran last, or why there is none. What a cancel leaves
/// behind is taken away.
pub fn finish(j: &Shared, end: Result<Option<i32>, String>, undo: &Undo, ended: i64) -> Status {
    let (cancelled, cancel_file) = {
        let g = j.lock().unwrap();
        (g.cancel_requested, g.cancel_file.clone())
    };
    let status = if cancelled {
        // what the administrator helper could not reach: the build folders in the user's cache, a Flatpak
        for d in &undo.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        if let Some(app) = &undo.flatpak {
            let _ = Command::new("flatpak").args(["uninstall", "--user", "-y", "--noninteractive", app]).stdin(Stdio::null()).output();
        }
        Status::Cancelled
    } else {
        let g = j.lock().unwrap();
        match end {
            Ok(Some(0)) => Status::Done,
            Ok(code @ Some(126 | 127)) => g.failed(format!("Canceled: {}", why(code))),
            Ok(code) => g.failed(hooks_reason(&g.log).unwrap_or_else(|| why(code))),
            Err(e) => g.failed(e),
        }
    };
    let _ = std::fs::remove_file(&cancel_file);
    let mut g = j.lock().unwrap();
    g.status = status.clone();
    g.ended = ended;
    match status {
        Status::Done => {
            g.frac = Some(1.0);
            g.phase = "Finished".into();
        }
        Status::Cancelled => g.phase = format!("Canceled. {}", g.cancelled()),
        _ => {}
    }
    // what it printed, kept for Activity after Agora closes (YGG-194)
    keep_output(&g, &jobs_dir(), g.ended);
    status
}

/// Runs one command of a job to its end and reads what it prints into the job: its exit code (None: a signal ended it), or why
/// it could not start.
fn run_step(
    j: &Shared,
    step: Step,
    cancel_file: &Path,
    socket: Option<&Path>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) -> Result<Option<i32>, String> {
    let (prog, args) = ready(step, cancel_file, socket.is_some());
    let mut c = Command::new(&prog);
    if let Some(s) = socket {
        c.env(broker::ENV, s);
    }
    let child = c
        .args(args)
        .env("AGORA_SUDO", SUDO_WRAPPER)
        .env("AGORA_CANCEL_FILE", cancel_file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = child.map_err(|e| format!("couldn't start {prog}: {e}"))?;
    let pid = child.id() as i32;
    j.lock().unwrap().pid = Some(pid);
    // cancelled before the process existed
    if j.lock().unwrap().cancel_requested {
        unsafe { libc_killpg(pid, 15) };
    }
    let mut readers = vec![];
    if let Some(o) = child.stdout.take() {
        readers.push(read_into(Box::new(o), j.clone(), repaint.clone()));
    }
    if let Some(e) = child.stderr.take() {
        readers.push(read_into(Box::new(e), j.clone(), repaint.clone()));
    }
    let code = child.wait().ok().and_then(|s| s.code());
    for r in readers {
        let _ = r.join();
    }
    // the step's programs are gone: a cancel from here on signals nothing (the number may be another program's by then)
    j.lock().unwrap().pid = None;
    Ok(code)
}

/// makepkg's settings for Agora's yay runs (YGG-194): the system's, read in makepkg's own order (with `--config` it reads
/// only the file it is given), then curl told to give up on a download that sends under 1 KB/s for a minute, so a dead server
/// ends the step with an error (curl's own retries first) instead of a step that never ends.
pub const MAKEPKG_CONF: &str = r#"# Written by Agora for its yay runs: the system's makepkg settings and a low-speed limit on downloads.
source /etc/makepkg.conf
if [[ -d /etc/makepkg.conf.d ]]; then
    for c in /etc/makepkg.conf.d/*.conf; do [[ -r $c ]] && source "$c"; done
fi
if [[ -r "${XDG_CONFIG_HOME:-$HOME/.config}/pacman/makepkg.conf" ]]; then
    source "${XDG_CONFIG_HOME:-$HOME/.config}/pacman/makepkg.conf"
elif [[ -r "$HOME/.makepkg.conf" ]]; then
    source "$HOME/.makepkg.conf"
fi
for i in "${!DLAGENTS[@]}"; do
    case ${DLAGENTS[i]} in
        http::*curl*|https::*curl*)
            [[ ${DLAGENTS[i]} == *--speed-limit* ]] || DLAGENTS[i]=${DLAGENTS[i]/ -o %o %u/ --speed-limit 1024 --speed-time 60 -o %o %u} ;;
    esac
done
# makepkg stops when sourcing its settings returns an error: this file always ends well
true
"#;

/// yay's arguments with Agora's makepkg settings (MAKEPKG_CONF, written to the cache folder); as they were when the file
/// cannot be written.
fn with_download_limit(args: Vec<String>) -> Vec<String> {
    let path = yggdrasil_conf::dirs::cache().join("agora/makepkg.conf");
    let written = path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(&path, MAKEPKG_CONF).is_ok();
    if !written {
        return args;
    }
    let mut a = vec!["--makepkgconf".to_string(), path.to_string_lossy().into_owned()];
    a.extend(args);
    a
}

/// How long a running step may print nothing before it is shown as stalled (YGG-194: a download that stopped when the
/// internet dropped printed nothing and ran on for ever).
pub const STALL: Duration = Duration::from_secs(4 * 60);

impl Job {
    /// How far along the whole job is: the steps done and the running one's share (`frac`), of those that have one. A step that
    /// has none (what a full update brings that nobody knew of) leaves the bar where it is. With one share it is `frac`.
    pub fn whole(&self) -> Option<f32> {
        let count = |steps: &[bool]| steps.iter().filter(|share| **share).count();
        let (before, all) = (count(&self.shares[..self.step.min(self.shares.len())]), count(&self.shares));
        let frac = self.frac.filter(|_| self.shares.get(self.step) == Some(&true));
        match (before, all) {
            _ if before == all => Some(1.0),
            (0, _) => frac.map(|f| f / all as f32),
            _ => Some((before as f32 + frac.unwrap_or(0.0)) / all as f32),
        }
    }

    /// Whether a full update runs: the whole job, or the step an install began with (`steps`). pacman stopped half-way through one
    /// leaves the system half updated, so the card has no Cancel and no Retry then.
    pub fn full_update(&self) -> bool {
        let first = self.status == Status::Running && self.step == 0 && self.shares.len() > 1;
        self.op == Op::UpdateAll || first && matches!(self.op, Op::Install | Op::Reinstall)
    }

    /// What is left of `steps` (the ones this job was started with) when it is run again: the step it stopped at and
    /// those after it. The steps before it ended well and are not run twice: the add-ons that were removed are not there
    /// to remove again, and pacman would end the job at "target not found".
    pub fn rest<'a>(&self, steps: &'a [Step]) -> &'a [Step] {
        &steps[self.step.min(steps.len().saturating_sub(1))..]
    }

    /// What a Retry of this job runs (`rest`) and still has to name: what went before it stopped stays said.
    pub fn again(&self, steps: &[Step]) -> (Vec<Step>, Names) {
        (self.rest(steps).to_vec(), self.names.clone())
    }

    /// The end of a job that failed because of `why`: with some of a removal done, also what is gone and what is still there.
    fn failed(&self, why: String) -> Status {
        if !self.names.partly() {
            return Status::Failed(why);
        }
        let (gone, many) = listed(&self.names.gone);
        let (left, more) = listed(&self.names.left.concat());
        let (were, are) = (if many { "were" } else { "was" }, if more { "are" } else { "is" });
        Status::Failed(format!("{why}. {gone} {were} removed; {left} {are} still installed."))
    }

    /// What this job leaves when it is cancelled, in words; with some of a removal done, by name. The step it was stopped in
    /// may have got anywhere, so what it removes is not said to be still there.
    pub fn cancelled(&self) -> String {
        if !self.names.partly() {
            let install = matches!(self.op, Op::Install | Op::Reinstall);
            // an install that began with the system's update (`steps`)
            let after_update = install && self.shares.len() > 1;
            if after_update && self.step == 0 {
                return Op::UpdateAll.cancelled().into();
            }
            let undone = if install && self.parts.get(self.step) == Some(&true) {
                "What was being downloaded or installed was removed. What was installed before that stays."
            } else {
                self.op.cancelled()
            };
            return format!("{undone}{}", if after_update { " The system update that ran first stays installed." } else { "" });
        }
        let (gone, many) = listed(&self.names.gone);
        let (were, stay) = if many { ("were", "stay") } else { ("was", "stays") };
        format!("{gone} {were} removed and {stay} removed. The removal of {} was stopped.", listed(&self.names.left.concat()).0)
    }

    /// The next step begins: what was read of the one before (its downloads, its counts) is not the new one's.
    pub fn next_step(&mut self) {
        self.step += 1;
        self.frac = None;
        self.dl = None;
        self.inst = None;
        self.dl_files = 1;
        self.dl_done = 0;
        self.dl_current.clear();
        self.aur_total = 0;
        self.aur_started = 0;
        self.aur_current.clear();
        self.aur_updates.clear();
        self.moved = Instant::now();
    }

    /// How long it has printed nothing, when that is past STALL while it runs.
    pub fn stalled(&self, now: Instant) -> Option<Duration> {
        let quiet = now.saturating_duration_since(self.heard);
        (self.status == Status::Running && quiet >= STALL).then_some(quiet)
    }
}

/// How many jobs' output is kept.
pub const KEEP_JOBS: usize = 20;

/// Where Agora keeps what it needs of its jobs: ~/.local/state/yggdrasil/agora.
#[cfg(not(test))]
pub fn state_dir() -> PathBuf {
    yggdrasil_conf::restart::agora()
}

/// In the tests: a folder of their own, so the jobs they run leave nothing in the account's state folder (where they
/// would show under Activity, and push real jobs' outputs out of the KEEP_JOBS kept). One folder for every run, so it
/// never holds more than KEEP_JOBS files.
#[cfg(test)]
pub fn state_dir() -> PathBuf {
    std::env::temp_dir().join("agora-test")
}

/// Where each job's output is kept.
pub fn jobs_dir() -> PathBuf {
    state_dir().join("jobs")
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Writes a finished job's output into `dir` as `<seconds>-<id>.log` (its title, what it did and how it ended first), and
/// keeps only the newest KEEP_JOBS files there.
pub fn keep_output(job: &Job, dir: &Path, at: i64) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let safe: String = job.id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let how = match &job.status {
        Status::Done if !job.note.is_empty() => format!("finished, but {}", job.note),
        Status::Done => "finished".to_string(),
        Status::Failed(why) => format!("failed: {why}"),
        Status::Cancelled => "canceled".to_string(),
        Status::Running | Status::Queued => "stopped".to_string(),
    };
    let mut text = format!("{} ({}), {how}\n\n", job.title, job.op.verb().to_lowercase());
    for l in &job.log {
        text.push_str(l);
        text.push('\n');
    }
    // (written beside it: another window reads the list meanwhile, and would show a job without a name)
    let (file, part) = (dir.join(format!("{at}-{safe}.log")), dir.join(format!("{at}-{safe}.part-{}", std::process::id())));
    if std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &file)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
    let mut kept = kept_outputs(dir);
    while kept.len() > KEEP_JOBS {
        if let Some(old) = kept.pop() {
            let _ = std::fs::remove_file(old.path);
        }
    }
}

/// A job's kept output: the file, when it ended (seconds since 1970) and its first line.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub path: PathBuf,
    pub at: i64,
    pub title: String,
}

/// The kept outputs in `dir`, newest first.
pub fn kept_outputs(dir: &Path) -> Vec<Kept> {
    let mut v: Vec<Kept> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let at: i64 = name.strip_suffix(".log")?.split('-').next()?.parse().ok()?;
                    let title = std::fs::read_to_string(e.path()).ok()?.lines().next().unwrap_or("").to_string();
                    Some(Kept { path: e.path(), at, title })
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.at.cmp(&a.at).then(b.path.cmp(&a.path)));
    v
}

/// A job waiting to run, with what it runs.
pub struct Pending {
    pub job: Shared,
    pub steps: Vec<Step>,
    pub undo: Undo,
}

/// The jobs waiting their turn: one package operation at a time.
#[derive(Default)]
pub struct Queue {
    waiting: std::collections::VecDeque<Pending>,
}

fn running(jobs: &[Shared]) -> bool {
    jobs.iter().any(|j| j.lock().map(|g| g.status == Status::Running).unwrap_or(false))
}

impl Queue {
    /// Whether a new job has to wait: one runs, or others wait already.
    pub fn must_wait(&self, jobs: &[Shared]) -> bool {
        !self.waiting.is_empty() || running(jobs)
    }

    pub fn push(&mut self, p: Pending) {
        self.waiting.push_back(p);
    }

    /// The next job to run once none runs (those cancelled while waiting are dropped).
    pub fn next(&mut self, jobs: &[Shared]) -> Option<Pending> {
        if running(jobs) {
            return None;
        }
        while let Some(p) = self.waiting.pop_front() {
            if p.job.lock().map(|g| g.status == Status::Queued).unwrap_or(false) {
                return Some(p);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A job made and run at once (the tests' shorthand for `queued` and `run`).
    #[allow(clippy::too_many_arguments)]
    fn start(
        id: &str,
        title: &str,
        op: Op,
        prog: String,
        args: Vec<String>,
        undo: Undo,
        repaint: impl Fn() + Send + Sync + 'static,
        done: impl FnOnce(Status) + Send + 'static,
    ) -> Shared {
        let job = queued(id, title, op);
        run(job.clone(), vec![(prog, args)], undo, repaint, done);
        job
    }

    use crate::catalog::{parse_catalog, SAMPLE};

    fn job() -> Job {
        let now = Instant::now();
        Job {
            id: "x".into(),
            title: "X".into(),
            op: Op::Install,
            log: vec![],
            phase: String::new(),
            frac: None,
            step: 0,
            shares: vec![true],
            parts: vec![],
            names: Names::default(),
            status: Status::Running,
            note: String::new(),
            aur_left: false,
            cut: false,
            dl: None,
            inst: None,
            dl_files: 1,
            dl_done: 0,
            dl_current: String::new(),
            aur_total: 0,
            aur_started: 0,
            aur_current: String::new(),
            aur_updates: vec![],
            started: now,
            ended: 0,
            moved: now,
            heard: now,
            cancel_requested: false,
            cancel_file: PathBuf::new(),
            pid: None,
        }
    }

    /// A recorded AUR install (an AUR dependency built first): the bar says which package is being built, and follows the builds
    /// instead of jumping to full at the first pacman install.
    #[test]
    fn a_components_install_runs_under_the_broker_so_it_asks_once() {
        let (prog, args) = under_broker(["/usr/bin/os-apps", "install", "waydroid"].map(String::from).to_vec());
        assert_eq!(prog, SUDO_WRAPPER);
        assert_eq!(args, ["--broker", "--", "/usr/bin/os-apps", "install", "waydroid"]);
        // with Agora's own broker it runs as it is: its stand-ins ask Agora
        let own = through_own_broker(prog.clone(), args.clone(), true);
        assert_eq!(own, ("/usr/bin/os-apps".to_string(), ["install", "waydroid"].map(String::from).to_vec()));
        assert_eq!(through_own_broker(prog.clone(), args.clone(), false), (prog, args), "without it, a broker of its own");
        let yay = ("yay".to_string(), ["-S", "x"].map(String::from).to_vec());
        assert_eq!(through_own_broker(yay.0.clone(), yay.1.clone(), true), yay, "anything else as it is");
        // a repository install goes to the stand-in's pacman, so it reaches Agora's kept helper too
        let pac = ["/usr/lib/agora/pkg-root", "/run/user/1000/agora/x.cancel", "pacman", "-S", "--needed", "--noconfirm", "krita"]
            .map(String::from)
            .to_vec();
        assert_eq!(through_own_broker("pkexec".into(), pac.clone(), true), (SUDO_WRAPPER.to_string(), pac[2..].to_vec()));
        assert_eq!(through_own_broker("pkexec".into(), pac.clone(), false), ("pkexec".to_string(), pac));
    }

    /// A small program for a test, written by another one, so no thread here holds it open for writing (ETXTBSY when it is run).
    fn program(d: &Path, name: &str, body: &str) -> PathBuf {
        let (text, program) = (d.join(format!("{name}.txt")), d.join(name));
        std::fs::write(&text, body).unwrap();
        assert!(Command::new("install").args(["-m", "755"]).args([&text, &program]).status().unwrap().success());
        program
    }

    /// The tests of Agora's broker share its running install and its kept helper (process-wide): one at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// YGG-95: pkg-root's requests go to one kept helper: started once (the one password), asked again without a new start,
    /// what it prints read into the install; a refused start is the install's refusal, a helper that cannot serve (an older
    /// package) leaves the request to plain pkexec.
    #[test]
    fn the_kept_helper_is_started_once_and_answers_every_request() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        held::forget();
        let d = std::env::temp_dir().join(format!("agora-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let script = |name: &str, body: &str| program(&d, name, body).to_string_lossy().into_owned();
        // a stand-in for `pkexec pkg-root --serve`: counts its starts, answers each request with its arguments and code 7
        let serve = script(
            "pkexec",
            &format!(
                "#!/bin/sh\necho start >> '{0}/starts'\necho READY\nwhile IFS= read -r line; do\n  n=${{line#R }}\n  \
                 args=$(dd bs=1 count=\"$n\" 2>/dev/null | tr '\\000' ' ')\n  msg=\"asked: $args\"\n  \
                 printf 'O %d\\n%s\\n' $((${{#msg}} + 1)) \"$msg\"\n  printf 'X 7\\n'\ndone\n",
                d.display()
            ),
        );
        let job = queued("x", "X", Op::Install);
        let cur = own::Current { job: job.clone(), cancel: PathBuf::from("/run/user/1000/agora/x-1.cancel"), repaint: Arc::new(|| {}) };
        let args: Vec<OsString> =
            ["/run/user/1000/agora/x-1.cancel", "pacman", "-U", "--", "/tmp/a.pkg.tar.zst"].iter().map(OsString::from).collect();
        assert_eq!(held::run(&serve, &args, &cur), Some(7));
        assert_eq!(held::run(&serve, &args[..3], &cur), Some(7), "asked again");
        assert_eq!(std::fs::read_to_string(d.join("starts")).unwrap(), "start\n", "started once");
        let log = job.lock().unwrap().log.join("\n");
        assert!(log.contains("asked: /run/user/1000/agora/x-1.cancel pacman -U -- /tmp/a.pkg.tar.zst"), "{log}");
        assert!(log.contains("asked: /run/user/1000/agora/x-1.cancel pacman -U "), "{log}");
        held::forget();
        // the password box dismissed: the install's refusal, no second box
        let refused = script("refused", "#!/bin/sh\nexit 126\n");
        assert_eq!(held::run(&refused, &args, &cur), Some(126));
        // an older pkg-root without --serve takes it for a cancel file and refuses: plain pkexec asks instead
        let old = script("old", "#!/bin/sh\necho 'agora pkg-root: the cancel file must be in ...' >&2\nexit 2\n");
        assert_eq!(held::run(&old, &args, &cur), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A job that is cancelled is over when the helper has seen the cancel file and is done, and no request comes after that.
    #[test]
    fn a_cancel_is_over_when_the_helper_is_done_with_it() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        held::forget();
        let d = std::env::temp_dir().join(format!("agora-settled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // it looks for the cancel file now and then, as the helper does, and needs a while to take away what it did
        let look = "for i in 1 2 3 4 5 6 7 8 9; do sleep 0.2; [ -e \"$d/x.cancel\" ] && break; done";
        let body = "while IFS= read -r l; do dd bs=1 count=${l#R } >/dev/null 2>&1; echo asked >> \"$d/did\"";
        let serve = format!("#!/bin/sh\nd='{}'\necho READY\n{body}; {look}; echo undone >> \"$d/did\"; echo 'X 130'; done\n", d.display());
        let serve = program(&d, "pkexec", &serve).to_string_lossy().into_owned();
        let did = || std::fs::read_to_string(d.join("did")).unwrap_or_default();
        let job = queued("x", "X", Op::Install);
        job.lock().unwrap().cancel_file = d.join("x.cancel");
        run(job.clone(), vec![("sleep".into(), vec!["20".into()])], Undo::default(), || {}, |_| {});
        let cur = own::Current { job: job.clone(), cancel: d.join("x.cancel"), repaint: Arc::new(|| {}) };
        let ask = move || held::run(&serve, &["x.cancel".into(), "pacman".into()], &cur);
        std::thread::scope(|s| {
            let asked = s.spawn(&ask);
            while did().is_empty() || job.lock().unwrap().pid.is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            request_cancel(&job);
            assert_eq!(wait(&job).status, Status::Cancelled);
            assert_eq!(did(), "asked\nundone\n", "what the card says is so");
            assert_eq!(asked.join().unwrap(), Some(130));
        });
        assert_eq!((ask(), did().as_str()), (Some(130), "asked\nundone\n"), "the password was given after the cancel");
        held::forget();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Agora answers a stand-in's request itself: pkexec (here a stand-in that prints what it was given) is started by this
    /// process with pkg-root and the running install's cancel file, what it prints lands in that install, and its exit code
    /// goes back. With no install running, nothing is started.
    #[test]
    fn agora_answers_its_installs_requests_for_administrator_rights() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        held::forget();
        let d = std::env::temp_dir().join(format!("agora-own-broker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let fake = program(&d, "pkexec", "#!/bin/sh\necho \"asked: $*\"\nexit 3\n");
        let args: Vec<OsString> = ["-E", "pacman", "-U", "--", "/tmp/a.pkg.tar.zst"].iter().map(OsString::from).collect();
        assert_eq!(own::answer(fake.to_str().unwrap(), &args, 42), broker::REFUSED, "no install running");
        let job = queued("x", "X", Op::Install);
        let cancel = PathBuf::from("/run/user/1000/agora/x-1.cancel");
        *own::CURRENT.lock().unwrap() = Some(own::Current { job: job.clone(), cancel, repaint: Arc::new(|| {}) });
        assert_eq!(own::answer(fake.to_str().unwrap(), &args, 42), 3, "pkexec's exit code");
        assert_eq!(own::answer(fake.to_str().unwrap(), &[OsString::from("-v")], 42), 0, "no command: nothing to do");
        // an install without snapshots of its own keeps the word that says so (YGG-353)
        let (_, words) = ready(joined_install(&["notes".to_string()], false).unwrap(), Path::new("x"), true);
        let words: Vec<OsString> = words.iter().map(OsString::from).collect();
        assert_eq!(own::answer(fake.to_str().unwrap(), &words, 42), 3);
        *own::CURRENT.lock().unwrap() = None;
        let log = job.lock().unwrap().log.join("\n");
        let helper = "asked: /usr/lib/agora/pkg-root /run/user/1000/agora/x-1.cancel";
        assert!(log.contains(&format!("{helper} pacman -U -- /tmp/a.pkg.tar.zst")), "{log}");
        assert!(log.contains(&format!("{helper} SNAP_PAC_SKIP=y pacman -S --needed --noconfirm notes")), "{log}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_aur_build_says_which_package_it_is_on() {
        let mut j = job();
        let mut phases: Vec<String> = vec![];
        let mut fracs: Vec<f32> = vec![];
        for line in include_str!("../tests/fixtures/yay-aur-build.txt").lines().filter(|l| !l.starts_with('#')) {
            read_line(&mut j, line);
            if phases.last() != Some(&j.phase) {
                phases.push(j.phase.clone());
            }
            if let Some(f) = j.frac {
                if line.starts_with("(1/1) installing cmake") {
                    assert!(f < 0.05, "the make dependency's install is not the job: {f}");
                }
                if line.starts_with("==> Finished making: libexample") {
                    assert!((0.3..0.5).contains(&f), "one of two built: {f}");
                }
                fracs.push(f);
            }
        }
        assert_eq!(j.aur_total, 2);
        for want in [
            "Building libexample (1 of 2)",
            "Packaging libexample (1 of 2)",
            "Installing libexample (1 of 2)",
            "Building example-app (2 of 2)",
            "Packaging example-app (2 of 2)",
        ] {
            assert!(phases.iter().any(|p| p == want), "{want:?} not in {phases:?}");
        }
        // from the first build on, makepkg's own steps ("-> Removing libtool files", its source download) keep the build's words
        let builds = phases.iter().skip_while(|p| !p.starts_with("Building"));
        assert!(!builds.clone().any(|p| p == "Removing" || p == "Downloading"), "makepkg's own steps leaked: {phases:?}");
        assert!(fracs.windows(2).all(|w| w[1] >= w[0]), "{fracs:?}");
        assert!((0.9..=1.0).contains(fracs.last().unwrap()), "{fracs:?}");
        // a single AUR package is named without a count
        let mut one = job();
        for l in [":: (1/1) Parsing SRCINFO: tool", "==> Making package: tool 2.0-1 (date)", "\u{1b}[1;32m==>\u{1b}[0m Starting build()..."]
        {
            read_line(&mut one, l);
        }
        assert_eq!(one.phase, "Building tool");
    }

    #[test]
    fn pacman_counts_become_progress() {
        let mut j = job();
        read_line(&mut j, "(2/4) installing krita");
        assert_eq!(j.frac, Some(0.25));
        assert_eq!(j.phase, "installing krita");
        read_line(&mut j, "(4/4) running post-transaction hooks...");
        assert_eq!(j.frac, Some(0.75));
    }

    #[test]
    fn a_percentage_is_used_when_there_is_no_count() {
        let mut j = job();
        read_line(&mut j, "Installing org.kde.krita ━━━━━ 45%");
        assert_eq!(j.frac, Some(0.45));
        assert_eq!(j.phase, "Installing");
    }

    #[test]
    fn downloading_and_installing_share_the_bar() {
        let mut j = job();
        read_line(&mut j, "Packages (2) a-1 b-2");
        read_line(&mut j, "a-1-x86_64.pkg.tar.zst  10.0 MiB  5.0 MiB/s 00:02 [######] 100%");
        read_line(&mut j, "b-2-x86_64.pkg.tar.zst  10.0 MiB  5.0 MiB/s 00:01 [###---] 50%");
        // 1.5 of 2 files downloaded = three quarters of the first half
        assert!((j.frac.unwrap() - 0.375).abs() < 0.001, "{:?}", j.frac);
        read_line(&mut j, "(1/2) installing a");
        read_line(&mut j, "(2/2) installing b");
        assert!((j.frac.unwrap() - 0.75).abs() < 0.001, "{:?}", j.frac);
    }

    #[test]
    fn the_bar_never_goes_backwards() {
        let mut j = job();
        read_line(&mut j, "(3/4) installing c");
        let before = j.frac.unwrap();
        read_line(&mut j, "(1/4) installing a");
        assert!(j.frac.unwrap() >= before);
    }

    #[test]
    fn build_stages_set_the_phase() {
        let mut j = job();
        read_line(&mut j, "==> Making package: pdfcraft-bin 0.8.0-1 (Sat Oct 17)");
        assert_eq!(j.phase, "Building pdfcraft-bin");
        read_line(&mut j, "==> Starting package()...");
        assert_eq!(j.phase, "Packaging pdfcraft-bin");
    }

    fn wait(job: &Shared) -> Job {
        for _ in 0..100 {
            let j = job.lock().unwrap().clone();
            if j.status != Status::Running {
                return j;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the job did not finish");
    }

    #[test]
    fn a_second_install_waits_for_the_first_and_both_finish() {
        let log = std::env::temp_dir().join(format!("agora-queue-{}", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let cmd =
            |name: &str| vec!["-c".to_string(), format!("echo start-{name} >> '{0}'; sleep 0.3; echo end-{name} >> '{0}'", log.display())];
        let mut q = Queue::default();
        let mut jobs: Vec<Shared> = vec![];
        let first = queued("a", "A", Op::Install);
        jobs.push(first.clone());
        assert!(!q.must_wait(&jobs));
        run(first.clone(), vec![("sh".into(), cmd("a"))], Undo::default(), || {}, |_| {});
        let second = queued("b", "B", Op::Install);
        jobs.push(second.clone());
        assert!(q.must_wait(&jobs), "the first runs");
        q.push(Pending { job: second.clone(), steps: vec![("sh".into(), cmd("b"))], undo: Undo::default() });
        let third = queued("c", "C", Op::Install);
        jobs.push(third.clone());
        q.push(Pending { job: third.clone(), steps: vec![("sh".into(), cmd("c"))], undo: Undo::default() });
        request_cancel(&third);
        assert_eq!(third.lock().unwrap().status, Status::Cancelled, "cancelled while it waited: nothing ran");
        assert_eq!(second.lock().unwrap().status, Status::Queued);
        assert!(q.next(&jobs).is_none(), "not while the first runs");
        assert_eq!(wait(&first).status, Status::Done);
        let p = q.next(&jobs).expect("the second's turn");
        run(p.job, p.steps, p.undo, || {}, |_| {});
        assert_eq!(wait(&second).status, Status::Done);
        assert!(q.next(&jobs).is_none(), "the cancelled one is dropped");
        let lines = std::fs::read_to_string(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        assert_eq!(lines.lines().collect::<Vec<_>>(), ["start-a", "end-a", "start-b", "end-b"], "one after the other");
    }

    /// YGG-402: a job of several steps runs them one after the other and its bar gives each a share; a step that fails ends
    /// the job, and the ones after it never start.
    #[test]
    fn a_jobs_steps_run_in_order_and_stop_at_the_first_that_fails() {
        let log = std::env::temp_dir().join(format!("agora-steps-{}", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let step = |text: &str, code: u8| -> Step {
            ("sh".into(), vec!["-c".into(), format!("echo {text} >> '{}'; echo '(1/1) removing {text}'; exit {code}", log.display())])
        };
        let job = queued("steps", "Steps", Op::Remove);
        run(job.clone(), vec![step("add-on", 0), step("parent", 0)], Undo::default(), || {}, |_| {});
        let j = wait(&job);
        assert_eq!(j.status, Status::Done);
        assert_eq!((j.step, j.shares.len(), j.whole()), (1, 2, Some(1.0)));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "add-on\nparent\n", "the add-on first");
        assert!(j.log.iter().any(|l| l.contains("removing add-on")) && j.log.iter().any(|l| l.contains("removing parent")));
        let _ = std::fs::remove_file(&log);
        let job = queued("steps", "Steps", Op::Remove);
        run(job.clone(), vec![step("add-on", 4), step("parent", 0)], Undo::default(), || {}, |_| {});
        let j = wait(&job);
        assert!(matches!(j.status, Status::Failed(ref w) if w.contains("code 4")), "{:?}", j.status);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "add-on\n", "the parent's removal never started");
        let _ = std::fs::remove_file(&log);
        // it waits its turn as one job and then runs whole; cancelled while it waits, nothing of it runs
        let mut q = Queue::default();
        let (kept, dropped) = (queued("steps", "Steps", Op::Remove), queued("other", "Other", Op::Remove));
        q.push(Pending { job: dropped.clone(), steps: vec![step("never", 0), step("never", 0)], undo: Undo::default() });
        q.push(Pending { job: kept.clone(), steps: vec![step("add-on", 0), step("parent", 0)], undo: Undo::default() });
        request_cancel(&dropped);
        assert_eq!(dropped.lock().unwrap().status, Status::Cancelled);
        let p = q.next(&[dropped, kept.clone()]).expect("the one that still waits");
        assert_eq!(p.steps.len(), 2);
        run(p.job, p.steps, p.undo, || {}, |_| {});
        assert_eq!(wait(&kept).status, Status::Done);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "add-on\nparent\n");
        let _ = std::fs::remove_file(&log);
    }

    /// YGG-402: a job that stopped is run again (Retry) from the step it stopped at. The steps before it ended well: an
    /// app's add-ons that were removed are not removed a second time, which pacman would end with "target not found".
    #[test]
    fn a_job_run_again_starts_at_the_step_it_stopped_at() {
        let log = std::env::temp_dir().join(format!("agora-again-{}", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let step =
            |text: &str, code: u8| -> Step { ("sh".into(), vec!["-c".into(), format!("echo {text} >> '{}'; exit {code}", log.display())]) };
        // the add-ons went, then the app's own removal failed
        let steps = vec![step("add-on", 0), step("parent", 3)];
        let job = queued("again", "Again", Op::Remove);
        run(job.clone(), steps.clone(), Undo::default(), || {}, |_| {});
        let j = wait(&job);
        assert!(matches!(j.status, Status::Failed(ref w) if w.contains("code 3")), "{:?}", j.status);
        assert_eq!(j.step, 1, "it stopped at the second step");
        assert_eq!(j.rest(&steps), &steps[1..]);
        let again = queued("again", "Again", Op::Remove);
        run(again.clone(), j.rest(&steps).to_vec(), Undo::default(), || {}, |_| {});
        assert_eq!(wait(&again).shares.len(), 1);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "add-on\nparent\nparent\n", "the add-on's step ran once");
        let _ = std::fs::remove_file(&log);
        // the first step is the one that failed: all of it again
        let steps = vec![step("add-on", 3), step("parent", 0)];
        let job = queued("again", "Again", Op::Remove);
        run(job.clone(), steps.clone(), Undo::default(), || {}, |_| {});
        let j = wait(&job);
        assert_eq!(j.step, 0);
        assert_eq!(j.rest(&steps), &steps[..]);
        let _ = std::fs::remove_file(&log);
        // one step, as every job but such a removal has: that step; and nothing of nothing
        let one = vec![step("only", 0)];
        let mut j = self::job();
        assert_eq!(j.rest(&one), &one[..]);
        assert!(j.rest(&[]).is_empty());
        // a step count that does not fit the steps given never reaches past them
        j.step = 7;
        assert_eq!(j.rest(&steps), &steps[1..]);
    }

    /// YGG-407: an app and its add-ons removed in two steps, the second failing: the end says what is gone and what is still
    /// there, by name, also when the rest is run again (Retry) and fails there; a first step that fails left everything.
    #[test]
    fn a_removal_that_fails_part_way_names_what_is_gone_and_what_is_not() {
        let step = |code: u8| -> Step { ("sh".into(), vec!["-c".into(), format!("exit {code}")]) };
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let names = |addons: &[&str]| Names { left: vec![v(addons), v(&["Sarina"])], gone: vec![] };
        let ends = |steps: Vec<Step>, names: Names| {
            let job = queued("partly", "Sarina and its add-ons", Op::Remove);
            job.lock().unwrap().names = names;
            let (tx, rx) = std::sync::mpsc::channel();
            run(
                job.clone(),
                steps,
                Undo::default(),
                || {},
                move |s| {
                    let _ = tx.send(s);
                },
            );
            let told = rx.recv_timeout(Duration::from_secs(5)).expect("the job ends");
            let j = wait(&job);
            assert_eq!(told, j.status, "the desktop is told what the card says");
            j
        };
        let failed = |why: &str| Status::Failed(why.into());
        let j = ends(vec![step(0), step(3)], names(&["Tarot", "Ciphers"]));
        let text = "it stopped with an error (code 3). Tarot and Ciphers were removed; Sarina is still installed.";
        assert_eq!(j.status, failed(text));
        assert!(j.names.partly());
        // run again from the step it stopped at: what went before is still said
        let (rest, names_again) = j.again(&[step(0), step(126)]);
        assert_eq!(rest, [step(126)]);
        let j = ends(rest, names_again);
        let text = "Canceled: administrator permission wasn't given. Tarot and Ciphers were removed; Sarina is still installed.";
        assert_eq!(j.status, failed(text));
        let j = ends(vec![step(0)], j.names);
        assert_eq!(j.status, Status::Done);
        assert!(!j.names.partly());
        // a command that is not there
        let j = ends(vec![step(0), ("/nowhere/os-apps".into(), vec![])], names(&["Tarot"]));
        let Status::Failed(why) = &j.status else { panic!("{:?}", j.status) };
        assert!(why.starts_with("couldn't start /nowhere/os-apps"), "{why}");
        assert!(why.ends_with(". Tarot was removed; Sarina is still installed."), "{why}");
        // nothing is gone: the words of any job
        let j = ends(vec![step(3), step(0)], names(&["Tarot"]));
        assert_eq!(j.status, failed("it stopped with an error (code 3)"));
        assert!(!j.names.partly());
    }

    /// YGG-407: a cancel after the add-ons went names them, and the app whose removal was stopped.
    #[test]
    fn a_removal_cancelled_part_way_names_what_is_gone() {
        let job = queued("partly-stop", "Sarina and its add-ons", Op::Remove);
        job.lock().unwrap().names = Names { left: vec![vec!["Tarot".into()], vec!["Sarina".into()]], gone: vec![] };
        let steps =
            vec![("sh".into(), vec!["-c".into(), "exit 0".into()]), ("sh".into(), vec!["-c".into(), "echo second; exec sleep 30".into()])];
        let seen = job.clone();
        let cancel_once_heard = move || {
            let heard = seen.lock().unwrap().log.iter().any(|l| l == "second");
            if heard {
                request_cancel(&seen);
            }
        };
        run(job.clone(), steps, Undo::default(), cancel_once_heard, |_| {});
        let j = wait(&job);
        assert_eq!(j.status, Status::Cancelled);
        assert_eq!(j.phase, "Canceled. Tarot was removed and stays removed. The removal of Sarina was stopped.");
    }

    /// YGG-402: a cancel stops the step that runs and starts no further one, and a cancelled removal does not say that
    /// anything was put back: what the steps before it removed stays removed.
    #[test]
    fn a_cancel_stops_the_running_step_and_starts_no_other() {
        let marker = std::env::temp_dir().join(format!("agora-cancel-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let first: Step = ("sh".into(), vec!["-c".into(), "echo started; exec sleep 30".into()]);
        let second: Step = ("sh".into(), vec!["-c".into(), format!("echo second > '{}'", marker.display())]);
        let job = queued("stop", "Stop", Op::Remove);
        run(job.clone(), vec![first, second], Undo::default(), || {}, |_| {});
        for _ in 0..100 {
            if job.lock().unwrap().log.iter().any(|l| l == "started") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        request_cancel(&job);
        let j = wait(&job);
        assert_eq!(j.status, Status::Cancelled);
        assert_eq!(j.step, 0);
        assert!(!marker.exists(), "the second step never started");
        assert_eq!(j.phase, "Canceled. Anything already removed stays removed.");
        assert_eq!(Op::Install.cancelled(), "Anything downloaded or installed was removed.", "an install is taken back");
        // cancelled while the first step was ending (it takes no signal and ends well): the second never starts, and the
        // job stands at the second, so run again it does not repeat the first
        let first: Step = ("sh".into(), vec!["-c".into(), "trap '' TERM; echo first; sleep 0.3".into()]);
        let second: Step = ("sh".into(), vec!["-c".into(), format!("echo second > '{}'", marker.display())]);
        let steps = vec![first, second];
        let job = queued("stop", "Stop", Op::Remove);
        let seen = job.clone();
        let cancel_once_heard = move || {
            let heard = seen.lock().unwrap().log.iter().any(|l| l == "first");
            if heard {
                request_cancel(&seen);
            }
        };
        run(job.clone(), steps.clone(), Undo::default(), cancel_once_heard, |_| {});
        let j = wait(&job);
        assert_eq!(j.status, Status::Cancelled);
        assert!(!marker.exists(), "cancelled between the two: the second never started");
        assert_eq!(j.step, 1, "the first ended well");
        assert_eq!(j.rest(&steps), &steps[1..]);
    }

    /// The jobs the tests run keep their output in a folder of the tests' own, not in the account's state folder (where
    /// Agora's Activity page would list them and real jobs' outputs would be pushed out).
    #[test]
    fn a_test_jobs_output_stays_out_of_the_accounts_state_folder() {
        assert!(jobs_dir().starts_with(std::env::temp_dir()));
        let (tx, rx) = std::sync::mpsc::channel();
        let job = queued("kept-apart", "Kept apart", Op::Install);
        run(
            job,
            vec![("sh".into(), vec!["-c".into(), "echo done".into()])],
            Undo::default(),
            || {},
            move |s| {
                let _ = tx.send(s);
            },
        );
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(Status::Done));
        assert!(jobs_dir().is_dir(), "written where the tests say");
    }

    /// The bar of a job with several steps: each step an equal share, and one step is the step's own progress as before.
    #[test]
    fn each_step_is_a_share_of_the_bar() {
        let mut j = job();
        assert_eq!(j.whole(), None);
        j.frac = Some(0.4);
        assert_eq!(j.whole(), Some(0.4), "one step: its own progress");
        j.shares = vec![true; 2];
        assert_eq!(j.whole(), Some(0.2));
        j.dl = Some(1.0);
        j.next_step();
        assert_eq!((j.step, j.frac, j.dl), (1, None, None), "the step before's numbers are not this one's");
        assert_eq!(j.whole(), Some(0.5), "the first step is done");
        j.frac = Some(1.0);
        assert_eq!(j.whole(), Some(1.0));
        // a step without a share of its own, last or between two others, leaves the bar where the one before it did (YGG-542)
        (j.shares, j.frac) = (vec![true, false], None);
        assert_eq!(j.whole(), Some(1.0));
        j.shares = vec![true, false, true];
        assert_eq!(j.whole(), Some(0.5));
        j.frac = Some(0.9);
        assert_eq!(j.whole(), Some(0.5));
        j.next_step();
        assert_eq!(j.whole(), Some(0.5));
        j.frac = Some(0.5);
        assert_eq!(j.whole(), Some(0.75));
    }

    /// A computer for the tests of a full update (YGG-353): a folder with stand-ins for pacman, which answers and writes its log as
    /// the real one does, and for yay. The file `waits` holds the updates that wait, `installed` what is installed of the
    /// AUR's apps (`NAME VERSION` a line), `foreign` what came from outside the repositories and `not-aurs` what of it is not
    /// the AUR's (no `foreign`: a package list is missing), and `did` what was run and asked, in order.
    struct Computer(PathBuf);

    /// The stand-in for pacman. A file `no-NAME` holds what it prints instead of installing that package, `no-update` lets a full
    /// update end with the update still waiting, `no-lists` before it began, and `no-rights` is a dismissed password box.
    const PACMAN: &str = r#"#!/bin/sh
cd "$(dirname "$0")"
log() { echo "[2026-12-22T10:00:00+0100] $*" >> pacman.log; }
case "$*" in
"-Q ?") echo "error: package '?' was not found" >&2; exit 1 ;;
-Q*) shift; for name; do grep "^$name " installed || code=1; done; exit $code ;;
esac
echo "$*" >> did
[ ! -e no-rights ] || exit 126
if [ "$2" = -Syu ]; then
    log '[PACMAN] synchronizing package lists'
    [ ! -e no-lists ] || exit 1
    log '[PACMAN] starting full system upgrade'
    [ -s waits ] || exit 0
    [ ! -e no-update ] || exit 1
    : > waits
else
    while [ "$1" != --noconfirm ]; do shift; done
    shift
    for name; do [ ! -e "no-$name" ] || { cat "no-$name"; exit 1; }; done
    for name; do echo "(1/$#) installing $name"; done
fi
log '[ALPM] transaction started'
"#;

    /// The stand-in for yay: it prints the file `aur-says` and ends with the code in `aur-ends`.
    const YAY: &str = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho \"yay $*\" >> did\ncat aur-says\nexit \"$(cat aur-ends)\"\n";

    /// What a press of Update all did when all of it was done: the repositories' update, what joined the operating system
    /// (`joined`, the install of it when there is any) and the apps from the AUR.
    fn all_done(joined: Option<String>) -> Vec<String> {
        let yay = format!("yay -Sua --noconfirm --sudo {SUDO_WRAPPER}");
        ["pacman -Syu --noconfirm".into(), "joined?".into()].into_iter().chain(joined).chain(["outside?".into(), yay]).collect()
    }

    impl Computer {
        fn new(name: &str) -> Computer {
            let d = std::env::temp_dir().join(format!("agora-computer-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let c = Computer(d);
            c.has("pacman.log", "[2026-12-01T10:00:00+0100] [ALPM] transaction started\n");
            for (file, text) in [("waits", ""), ("installed", "spotify 1-1\n"), ("foreign", "spotify"), ("not-aurs", "")] {
                c.has(file, text);
            }
            c.aur(0, "");
            program(&c.0, "pacman", PACMAN);
            program(&c.0, "yay", YAY);
            c
        }

        fn has(&self, file: &str, text: &str) {
            std::fs::write(self.0.join(file), text).unwrap();
        }

        /// How yay ends from now on, and what it says.
        fn aur(&self, ends: u8, says: &str) {
            self.has("aur-ends", &ends.to_string());
            self.has("aur-says", says);
        }

        /// This computer for a job on which `joined` joined the operating system.
        fn system(&self, joined: &[&str]) -> System {
            let joined: Vec<Joined> =
                joined.iter().map(|p| Joined { package: p.to_string(), name: p.to_uppercase(), line: String::new() }).collect();
            let (d, pacman) = (self.0.clone(), self.0.join("pacman").to_string_lossy().into_owned());
            let asked = move |what: &str| {
                let before = std::fs::read_to_string(d.join("did")).unwrap();
                std::fs::write(d.join("did"), format!("{before}{what}\n")).unwrap();
            };
            let (d, ask) = (self.0.clone(), asked.clone());
            let names = move |file: &str| {
                let text = std::fs::read_to_string(d.join(file)).ok()?;
                Some(text.split_whitespace().map(String::from).collect::<Vec<_>>())
            };
            System {
                joined: Box::new(move || {
                    asked("joined?");
                    joined.clone()
                }),
                // what Agora asks of its helper, asked of the stand-in
                install: Box::new(move |names, snapshots| {
                    let (_, args) = joined_install(names, snapshots)?;
                    Some((pacman.clone(), args[2..].to_vec()))
                }),
                outside: Box::new(move || {
                    ask("outside?");
                    Some(Outside { foreign: names("foreign")?, skip: names("not-aurs")? })
                }),
                yay: self.0.join("yay").to_string_lossy().into_owned(),
                pacman: self.0.join("pacman"),
                log: self.0.join("pacman.log"),
                place: Place { run: self.0.join("run"), state: self.0.join("state"), uid: 1000 },
            }
        }

        /// The steps of a full update that knows `joined` and `aur` before it begins, for this computer.
        fn steps(&self, joined: &[&str], aur: &[&str]) -> Vec<Step> {
            let known = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
            let mut steps = update_steps(known(joined), known(aur));
            steps[0] = (self.0.join("pacman").to_string_lossy().into_owned(), steps[0].1[2..].to_vec());
            steps
        }

        /// A press of Update all on a computer where `joined` joined the operating system, of which `known` was found before: the
        /// job as it ended, what was done in which order, and every place the bar was at.
        fn update(&self, known: &[&str], joined: &[&str]) -> (Job, Vec<String>, Vec<Option<f32>>) {
            self.press(Op::UpdateAll, self.steps(known, &[]), joined)
        }

        /// A job of these steps.
        fn press(&self, op: Op, steps: Vec<Step>, joined: &[&str]) -> (Job, Vec<String>, Vec<Option<f32>>) {
            self.has("did", "");
            let job = queued("joined", "All updates", op);
            let bar = Arc::new(Mutex::new(vec![]));
            let (drawn, at) = (job.clone(), bar.clone());
            let moved = move || at.lock().unwrap().push(drawn.lock().unwrap().whole());
            run_on(job.clone(), steps, Undo::default(), self.system(joined), moved, |_| {});
            let j = wait(&job);
            let did = std::fs::read_to_string(self.0.join("did")).unwrap().lines().map(String::from).collect();
            let bar = bar.lock().unwrap().clone();
            assert!(bar.windows(2).all(|w| w[0] <= w[1]), "the bar never goes back: {bar:?}");
            (j, did, bar)
        }
    }

    impl Drop for Computer {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The install of these packages as the stand-in for pacman writes it down, with snapshots of its own or without.
    fn installs(names: &str, snapshots: bool) -> String {
        format!("{}pacman -S --needed --noconfirm {names}", if snapshots { "" } else { "SNAP_PAC_SKIP=y " })
    }

    /// YGG-353: what joined the operating system is installed after the update of the repositories, in the same job. What that is
    /// gets asked only then, because the update may have brought the news, and not at all when the update did not go through.
    #[test]
    fn what_joined_the_system_is_asked_for_after_the_update_and_installed_with_it() {
        let c = Computer::new("joined");
        for known in [&["notes"][..], &[]] {
            c.has("waits", "mesa 1-1 -> 2-1\n");
            let (j, did, _) = c.update(known, &["notes", "viewer"]);
            assert_eq!(did, all_done(Some(installs("notes viewer", false))));
            assert_eq!((&j.status, j.note.as_str(), j.whole()), (&Status::Done, "", Some(1.0)));
            assert_eq!(j.shares, [true, !known.is_empty(), false], "it has a share of the bar when some of it is known before");
        }
        // most updates bring no news
        let (j, did, _) = c.update(&[], &[]);
        assert_eq!((did, &j.status, j.note.as_str()), (all_done(None), &Status::Done, ""));
        c.has("waits", "mesa 2-1 -> 3-1\n");
        c.has("no-update", "");
        let (j, did, _) = c.update(&["notes"], &["notes"]);
        assert_eq!(did, ["pacman -Syu --noconfirm"]);
        assert_eq!(j.status, Status::Failed("it stopped with an error (code 1)".into()));
    }

    /// YGG-353: to undo it, a press of Update all is one update: what changes the packages first has snap-pac's snapshots and
    /// what follows none of its own. When only new packages waited, their install is the first.
    #[test]
    fn what_joined_the_system_has_snapshots_only_when_the_update_changed_nothing() {
        let c = Computer::new("snapshots");
        c.has("waits", "mesa 1-1 -> 2-1\n");
        assert_eq!(c.update(&[], &["notes"]).1[2], installs("notes", false));
        assert_eq!(c.update(&[], &["notes"]).1[2], installs("notes", true), "only new packages waited");
        // the first that goes in by itself has them for the others of its press
        c.has("no-limbo", "error: failed to commit transaction (conflicting files)\n");
        let (_, did, _) = c.update(&[], &["limbo", "notes", "viewer"]);
        let tried = [("limbo notes viewer", true), ("limbo", true), ("notes", true), ("viewer", false)];
        assert_eq!(did[2..6], tried.map(|(names, snapshots)| installs(names, snapshots)));
        // a log that was cleared meanwhile still tells; without one that can be read the install has its own
        let since = Since::now(&c.0.join("pacman.log"));
        assert!(!since.changed());
        c.has("pacman.log", "[2026-12-22T10:00:00+0100] [ALPM] transaction started\n");
        assert!(since.changed());
        std::fs::remove_file(c.0.join("pacman.log")).unwrap();
        assert!(!since.changed());
    }

    /// YGG-353: one new package that cannot be installed keeps none of the others away. The update stays done, and the job says
    /// what stayed out with pacman's own reason, here and among the kept outputs.
    #[test]
    fn one_new_package_that_cannot_be_installed_keeps_no_other_away() {
        let c = Computer::new("one-by-one");
        let os = crate::catalog::system_name();
        c.has(
            "no-limbo",
            "error: failed to commit transaction (conflicting files)\nlimbo: /usr/bin/limbo exists in filesystem (owned by here)\n",
        );
        c.has("waits", "mesa 1-1 -> 2-1\n");
        let (j, did, _) = c.update(&["limbo", "notes", "viewer"], &["limbo", "notes", "viewer"]);
        assert_eq!(did[2..6], ["limbo notes viewer", "limbo", "notes", "viewer"].map(|names| installs(names, false)));
        assert_eq!(j.status, Status::Done);
        assert_eq!(j.note, format!("some of the new software for {os} couldn't be installed: LIMBO (conflicting files)"));
        assert!(j.log.iter().any(|l| l == "Installing NOTES by itself..."), "the output says which try it is");
        let d = c.0.join("jobs");
        keep_output(&j, &d, 1000);
        assert_eq!(kept_outputs(&d)[0].title, format!("All updates (updating), finished, but {}", j.note));
        // those with one reason together
        let needs = ":: Do you want to skip the above package for this upgrade? [y/N] error: failed to prepare transaction \
                     (could not satisfy dependencies)\n:: unable to satisfy dependency 'x' required by it\n";
        c.has("no-notes", needs);
        c.has("no-gimp", needs);
        let (j, _, _) = c.update(&[], &["limbo", "notes", "viewer", "gimp"]);
        let out = "LIMBO (conflicting files); NOTES and GIMP (could not satisfy dependencies)";
        assert_eq!(j.note, format!("some of the new software for {os} couldn't be installed: {out}"));
        // none of it: by name, or the reason alone when it is one for all of several
        let none = format!("the new software for {os} couldn't be installed");
        let (j, did, _) = c.update(&[], &["limbo"]);
        assert_eq!((did.len(), j.note), (all_done(None).len() + 1, format!("{none}: LIMBO (conflicting files)")), "one package is one try");
        assert_eq!(c.update(&[], &["notes", "gimp"]).0.note, format!("{none}: could not satisfy dependencies"));
        assert_eq!(
            c.update(&[], &["limbo", "gimp"]).0.note,
            format!("{none}: LIMBO (conflicting files); GIMP (could not satisfy dependencies)")
        );
        // no word of pacman's: what is known, and not the reason of the try before it
        c.has("no-gimp", "");
        assert_eq!(
            c.update(&[], &["limbo", "gimp"]).0.note,
            format!("{none}: LIMBO (conflicting files); GIMP (it stopped with an error (code 1))")
        );
    }

    /// YGG-353: with the network gone every try waits for every server again (24 of them, ten seconds each), so the tries end with
    /// the second by itself that fails like that. A server that answers is no reason to stop, nor is a package that is broken.
    #[test]
    fn without_a_network_the_tries_end() {
        let c = Computer::new("no-network");
        let os = crate::catalog::system_name();
        // as the real one says it: no answer, no name found, not on that server, a broken package
        let file =
            |name: &str, why: &str| format!("error: failed retrieving file '{name}-1-1-any.pkg.tar.zst' from mirror.example : {why}\n");
        let slow = "Operation too slow. Less than 1 bytes/sec transferred the last 10 seconds";
        let end = "warning: failed to retrieve some files\nerror: failed to commit transaction";
        let all = ["limbo", "notes", "viewer"];
        // the installs that were tried: what lies between the question what joined and the one what is foreign
        let installs_of = |did: Vec<String>| did[2..did.len() - 2].to_vec();
        let tried = |c: &Computer| {
            let last = |l: &String| l.rsplit(' ').next().unwrap().to_string();
            installs_of(c.update(&[], &all).1).iter().map(last).collect::<Vec<_>>()
        };
        for (why, reason) in [(slow, "download library error"), ("Could not resolve host: mirror.example", "invalid url for server")] {
            all.iter().for_each(|n| c.has(&format!("no-{n}"), &format!("{}{end} ({reason})\n", file(n, why))));
            let (j, did, _) = c.update(&[], &all);
            assert_eq!(installs_of(did), ["limbo notes viewer", "limbo", "notes"].map(|names| installs(names, true)), "{why}");
            assert_eq!((&j.status, j.note), (&Status::Done, format!("the new software for {os} couldn't be installed: {reason}")));
        }
        // it went away only after the first of them
        c.has("no-limbo", "error: failed to commit transaction (conflicting files)\n");
        assert_eq!(tried(&c), ["viewer", "limbo", "notes", "viewer"], "the network went away after the first of them");
        // only the first has the trouble (its server is gone, or sends more than the list says)
        c.has("no-limbo", &format!("{}{end} (download library error)\n", file("limbo", "Maximum file size exceeded")));
        ["notes", "viewer"].iter().for_each(|n| std::fs::remove_file(c.0.join(format!("no-{n}"))).unwrap());
        assert_eq!(tried(&c), ["viewer", "limbo", "notes", "viewer"], "the others are tried");
        for go_on in [
            format!("{}{end} (failed to retrieve some files)\n", file("limbo", "The requested URL returned error: 404")),
            "error: could not open file /var/cache/pacman/pkg/limbo-1-1-any.pkg.tar.zst: Unrecognized archive format\n\
             error: failed to commit transaction (invalid or corrupted package)\n"
                .into(),
        ] {
            all.iter().for_each(|n| c.has(&format!("no-{n}"), &go_on));
            assert_eq!(tried(&c), ["viewer", "limbo", "notes", "viewer"], "{go_on}");
        }
        // one server without an answer and one that has it not: the network is there
        let mixed = file("limbo", slow) + &file("limbo", "The requested URL returned error: 404");
        assert!(!no_answer(&mixed.lines().map(String::from).collect::<Vec<_>>()));
        assert!(no_answer(&[file("limbo", slow)]) && !no_answer(&[]));
    }

    /// YGG-353: `run` and the look for updates ask the computer itself: what its own integration files name is found and
    /// installed, its own pacman log says that the update changed packages, and without package lists nothing is asked of the
    /// AUR (no stand-in for yay is there to start) and an app's install begins with the full update (YGG-542). The test runs
    /// itself again in a user and mount namespace (`unshare -rm`) with a /usr/share, /var/log and /etc/yggdrasil of its own, where stand-ins are the only programs
    /// to find. Left out where that is not allowed (some containers).
    #[test]
    fn what_joined_the_system_is_asked_of_the_computer_itself() {
        let name = "install::tests::what_joined_the_system_is_asked_of_the_computer_itself";
        if std::env::var_os("AGORA_MADE_UP").is_none() {
            let d = std::env::temp_dir().join(format!("agora-made-up-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            program(&d, "pacman", "#!/bin/sh\n[ \"$1\" != -Si ] || printf 'Name        : %s\\nDescription : Notes\\n' \"$2\"\n");
            let log = "transaction started\n[ALPM] upgraded mesa (1-1 -> 2-1)\n[ALPM] transaction completed\n";
            let log = format!("[ALPM] {log}").replace("[ALPM]", "[2026-12-22T10:00:00+0100] [ALPM]");
            program(&d, "pacman-conf", "#!/bin/sh\nprintf '[options]\\nDBPath = %s/\\n[os]\\nUsage = All\\n' \"$HOME\"\n");
            program(&d, "pkexec", &format!("#!/bin/sh\necho \"$*\" >> \"$HOME/did\"\nprintf '%s' '{log}' >> /var/log/pacman.log\n"));
            let own = "blank() { /usr/bin/mkdir -p \"$1\" && /usr/bin/mount -t tmpfs tmpfs \"$1\" || exit 77; }\n\
                       blank /usr/share; blank /var/log; [ ! -e /etc/yggdrasil ] || blank /etc/yggdrasil\nexec \"$0\" \"$@\"";
            let mut again = Command::new("/usr/bin/unshare");
            again.args(["-rm", "/bin/sh", "-c", own]).arg(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]);
            let out =
                again.env_clear().envs(["PATH", "HOME", "TMPDIR", "XDG_RUNTIME_DIR"].map(|v| (v, &d))).env("AGORA_MADE_UP", "1").output();
            let _ = std::fs::remove_dir_all(&d);
            match out {
                Ok(o) if o.status.success() => assert!(String::from_utf8_lossy(&o.stdout).contains("1 passed"), "{o:?}"),
                // a test that fails ends with 101
                Ok(o) if o.status.code() == Some(101) => panic!("{}", String::from_utf8_lossy(&[o.stdout, o.stderr].concat())),
                other => eprintln!("no computer of its own here, left out: {other:?}"),
            }
            return;
        }
        std::fs::create_dir_all("/usr/share/yggdrasil/integrations").unwrap();
        std::fs::write("/usr/share/yggdrasil/integrations/os.conf", "kind = packages\njoined = /bin/echo notes\n").unwrap();
        let found: Vec<String> = crate::catalog::check_updates().joined.into_iter().map(|p| p.package).collect();
        assert_eq!(found, ["notes"], "the look for updates");
        let job = queued("made-up", "All updates", Op::UpdateAll);
        run(job.clone(), update_steps(found, vec![]), Undo::default(), || {}, |_| {});
        let j = wait(&job);
        assert_eq!((&j.status, j.note.as_str()), (&Status::Done, aur_unchecked(NO_LISTS).as_str()));
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let did = std::fs::read_to_string(home.join("did")).unwrap();
        let last = did.lines().last().unwrap();
        let app = |source| crate::names::tests::entry("app", "App", true, "", source);
        let (repo, aur) = (app(Source::Pacman(vec!["app".into()])), app(Source::Aur(vec!["app".into()])));
        let begins = |e: &Entry, op| steps(e, op).unwrap()[0] == repositories_update();
        assert!([&repo, &aur].iter().all(|e| begins(e, Op::Install) && begins(e, Op::Reinstall) && !begins(e, Op::Remove)));
        assert!(!begins(&app(Source::Flatpak("org.example.App".into())), Op::Install), "Flathub has lists of its own");
        std::fs::create_dir(home.join("sync")).unwrap();
        std::fs::write(home.join("sync/os.db"), "a list").unwrap();
        assert!(!begins(&repo, Op::Install) && !begins(&aur, Op::Install), "the lists are there");
        assert!(did.lines().count() == 2 && last.ends_with(&installs("notes", false)), "{did} {:?} {}", j.status, j.note);
    }

    /// YGG-353: without administrator rights, or without the helper, no further package is tried, which would ask for the
    /// password once more each; the update before it stays done.
    #[test]
    fn a_refused_password_ends_the_tries() {
        let c = Computer::new("refused");
        let refused = move |after: usize| {
            let (job, done) = (queued("refused", "All updates", Op::UpdateAll), std::cell::Cell::new(0));
            let joined = ["limbo", "notes", "viewer"].map(|p| Joined { package: p.into(), name: p.to_uppercase(), line: String::new() });
            let system = System { joined: Box::new(move || joined.to_vec()), ..c.system(&[]) };
            install_joined(&job, &system, &Since::now(&system.log), |_| {
                done.set(done.get() + 1);
                Ok(Some(if done.get() > after { 126 } else { 1 }))
            });
            let note = job.lock().unwrap().note.clone();
            (done.get(), note)
        };
        let none = format!("the new software for {} couldn't be installed", crate::catalog::system_name());
        assert_eq!(refused(0), (1, format!("{none}: administrator permission wasn't given")));
        // given for the first tries and not after them
        let late = "LIMBO (it stopped with an error (code 1)); NOTES and VIEWER (administrator permission wasn't given)";
        assert_eq!(refused(2), (3, format!("{none}: {late}")));
    }

    /// YGG-552: when yay cannot ask the AUR it ends with an error, although the repositories' part is in. That is an update, and its
    /// note says what was not checked, after what else could not be done; the next press may begin with the AUR.
    #[test]
    fn an_aur_that_does_not_answer_does_not_make_the_update_a_failure() {
        let c = Computer::new("silent-aur");
        let limit = "it isn't accepting more requests from your internet connection for now";
        for (said, why) in [
            ("-> request failed: Get \"https://aur.archlinux.org/rpc?arg%5B%5D=spotify\": dial tcp: no route", "it didn't respond"),
            ("-> AUR is unavailable at this moment", "it didn't respond"),
            ("-> response decoding failed: invalid character '<' looking for beginning of value", "it didn't respond"),
            ("-> status 429: Rate limit reached", limit),
        ] {
            c.has("waits", "mesa 1-1 -> 2-1\n");
            c.aur(1, said);
            let (j, did, _) = c.update(&[], &["notes"]);
            assert_eq!((&j.status, &j.note, j.whole()), (&Status::Done, &aur_unchecked(why), Some(1.0)), "{said}");
            assert_eq!(did, all_done(Some(installs("notes", false))));
            let steps = c.steps(&[], &[]);
            assert!(j.aur_left);
            assert_eq!(j.again(&steps).0, steps[2..], "the AUR's step alone");
        }
        let os = crate::catalog::system_name();
        c.has("no-notes", "error: failed to commit transaction (conflicting files)\n");
        let out = format!("the new software for {os} couldn't be installed: NOTES (conflicting files); ");
        assert_eq!(c.update(&[], &["notes"]).0.note, out + &aur_unchecked(limit));
        // yay is not there
        let mut system = c.system(&[]);
        system.yay = "/nowhere/yay".into();
        let job = queued("no-yay", "All updates", Op::UpdateAll);
        run_on(job.clone(), c.steps(&[], &[]), Undo::default(), system, || {}, |_| {});
        let j = wait(&job);
        assert_eq!(j.status, Status::Done);
        assert!(j.note.starts_with("the apps from the AUR couldn't be updated: couldn't start /nowhere/yay"), "{}", j.note);
    }

    /// YGG-542: an app from the AUR that is not updated does not take the update back: the job is done and says which app it is, by
    /// what is installed afterwards and not by yay's words, which are in the session's language; and why, when that is known.
    #[test]
    fn an_app_from_the_aur_that_is_not_updated_is_named() {
        let c = Computer::new("aur-app");
        c.has("installed", "spotify 1-1\nzoom 2-1\nslack 3:1-1\n");
        let both = ":: 2 packages to upgrade/install.\n2  aur/spotify  1-1 -> 2-1 [1d]\n1  \u{1b}[1maur/\u{1b}[0mzoom  1-1 -> 2-1 [3h]\n";
        let built = "==> Erstelle Paket: spotify 2-1\n==> FEHLER: Ein Fehler geschah in build().\n-> Fehler beim Erstellen: spotify";
        for (ends, said, why) in [
            (1, built, ""),
            (1, "-> could not find all required packages: dep-a", ""),
            (1, "-> error fetching spotify: Cloning into 'spotify'...", ""),
            (1, "-> error installing repo packages", ""),
            (126, "exit status 126", ": administrator permission wasn't given"),
            (1, "==> Making package: spotify 2-1\n-> request failed: Get \"https://aur.archlinux.org/x\"", ": it didn't respond"),
        ] {
            c.has("waits", "mesa 1-1 -> 2-1\n");
            // it asked again about a dependency and got further: only its last word counts
            c.aur(ends, &format!("-> status 429: Rate limit reached\n{both}{said}"));
            let (j, _, _) = c.update(&[], &["notes"]);
            assert_eq!(j.status, Status::Done, "{said}");
            assert_eq!((j.note, j.aur_left), (format!("spotify from the AUR couldn't be updated{why}"), true), "{said}");
        }
        c.aur(1, &format!("{both}3  aur/slack  3:1-1 -> 3:2-1\n-> error"));
        assert_eq!(c.update(&[], &[]).0.note, "spotify and slack from the AUR couldn't be updated");
        // all of them are in, whatever it stopped at afterwards; and an end before it said what it would update
        c.has("installed", "spotify 2-1\nzoom 2-1\n");
        c.aur(1, both);
        let (j, _, _) = c.update(&[], &[]);
        assert_eq!((j.status, j.note.as_str(), j.aur_left), (Status::Done, "", false));
        let refused = "administrator permission wasn't given";
        for (ends, why) in [(4, "it stopped with an error (code 4)"), (126, refused), (127, "yay couldn't be started")] {
            c.aur(ends, "-> something else");
            assert_eq!(c.update(&[], &[]).0.note, format!("the apps from the AUR couldn't be updated: {why}"));
        }
    }

    /// YGG-353, YGG-542: the update of the repositories comes first and decides: when it did not go through, or its lists could not
    /// be fetched, or the password box was dismissed, nothing else is installed or asked. What it left out because pacman.conf
    /// ignores it holds nothing up, and neither does what the AUR says afterwards.
    #[test]
    fn nothing_else_runs_when_the_repositories_part_failed() {
        let c = Computer::new("first");
        c.has("waits", "mesa 1-1 -> 2-1\n");
        let error = "it stopped with an error (code 1)";
        for (file, why) in [("no-update", error), ("no-lists", error), ("no-rights", "Canceled: administrator permission wasn't given")] {
            c.has(file, "");
            let (j, did, _) = c.update(&["notes"], &["notes"]);
            assert_eq!((did, &j.status), (vec!["pacman -Syu --noconfirm".into()], &Status::Failed(why.into())), "{file}");
            assert_eq!((j.step, j.aur_left, j.note.as_str()), (0, false, ""));
            std::fs::remove_file(c.0.join(file)).unwrap();
        }
        c.aur(4, "");
        assert_eq!(c.update(&[], &["notes"]).1, all_done(Some(installs("notes", false))), "the AUR comes last");
    }

    /// YGG-542: yay is started only when something here is the AUR's to update, by the lists the update has just fetched, and is
    /// told what is not. Without the lists all that is installed would pass for the AUR's, so nothing is asked and the note says why.
    #[test]
    fn the_aur_is_asked_only_when_something_came_from_it() {
        let c = Computer::new("asked");
        let asked = |foreign: &str, not_aurs: &str| {
            c.has("foreign", foreign);
            c.has("not-aurs", not_aurs);
            let (j, did, _) = c.update(&[], &[]);
            assert_eq!((&j.status, j.note.as_str(), j.aur_left), (&Status::Done, "", false));
            did[3..].join(" ")
        };
        let yay = all_done(None).pop().unwrap();
        assert_eq!(asked("", ""), "");
        assert_eq!(asked("mine own-git", "mine own-git"), "");
        assert_eq!(asked("mine spotify own-git", "mine own-git"), format!("{yay} --ignore mine,own-git"));
        assert_eq!(asked("spotify", ""), yay);
        std::fs::remove_file(c.0.join("foreign")).unwrap();
        let (j, did, _) = c.update(&[], &[]);
        assert_eq!(did, all_done(None)[..3], "no yay");
        assert_eq!((&j.status, &j.note, j.aur_left), (&Status::Done, &aur_unchecked(NO_LISTS), true));
    }

    /// The bar of a full update: a share for the repositories, and one each for what joined the operating system and for the apps from
    /// the AUR when some of it was found before; it never goes back (`press`), and the AUR's part alone has all of it.
    #[test]
    fn a_full_updates_steps_have_their_shares_of_the_bar() {
        let c = Computer::new("bar");
        c.aur(0, "1  aur/spotify  1-1 -> 2-1\n:: (1/1) Parsing SRCINFO: spotify\n==> Making package: spotify 2-1\n==> Starting build()\n");
        let steps = c.steps(&["notes"], &["spotify"]);
        let (j, _, bar) = c.press(Op::UpdateAll, steps.clone(), &["notes"]);
        assert_eq!((j.shares, j.step), (vec![true; 3], 2));
        let build = 2.0 / 3.0 + 0.1 * 0.97 / 3.0;
        assert!(bar.contains(&Some(1.0 / 3.0)) && bar.iter().flatten().any(|at| (at - build).abs() < 0.001), "{bar:?}");
        assert_eq!(c.press(Op::UpdateAll, c.steps(&[], &["spotify"]), &["notes"]).0.shares, [true, false, true]);
        for alone in [&steps[2..], &c.steps(&[], &[])[2..]] {
            let (j, did, bar) = c.press(Op::UpdateAll, alone.to_vec(), &[]);
            assert_eq!((j.shares, did), (vec![true], all_done(None)[2..].to_vec()));
            assert!(bar.iter().flatten().any(|at| (at - 0.1 * 0.97).abs() < 0.001), "{bar:?}");
        }
    }

    /// A cancel stops a full update in whichever step it is, and nothing of the later ones runs; what is in stays, and that is said.
    #[test]
    fn a_cancel_stops_a_full_update_in_every_step() {
        let c = Computer::new("cancel");
        let waits = |name: &str| program(&c.0, name, "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho \"$*\" >> did\necho here; exec sleep 30\n");
        for step in 0..3 {
            c.has("did", "");
            let mut steps = c.steps(&[], &[]);
            let mut system = c.system(&["notes"]);
            let stuck = waits("stuck").to_string_lossy().into_owned();
            match step {
                0 => steps[0].0 = stuck,
                1 => system.install = Box::new(move |_, _| Some((stuck.clone(), vec![]))),
                _ => system.yay = stuck,
            }
            let job = queued("cancel", "All updates", Op::UpdateAll);
            let seen = job.clone();
            let cancel_once_heard = move || {
                let heard = seen.lock().unwrap().log.iter().any(|l| l == "here");
                if heard {
                    request_cancel(&seen);
                }
            };
            run_on(job.clone(), steps, Undo::default(), system, cancel_once_heard, |_| {});
            let j = wait(&job);
            assert_eq!((j.status, j.phase.as_str()), (Status::Cancelled, "Canceled. Anything already updated stays updated."));
            let did = std::fs::read_to_string(c.0.join("did")).unwrap().lines().count();
            assert_eq!(did, [1, 3, 5][step], "step {step}");
            assert_eq!((j.note.as_str(), j.aur_left), ("", false));
        }
    }

    /// YGG-542: on a system where a repository has no package list, an app's install begins with the full update that fetches them;
    /// the app is not there when its own step fails, whatever yay says of the AUR (YGG-552). What a cancel leaves is said for both.
    #[test]
    fn an_install_that_began_with_the_systems_update() {
        let c = Computer::new("first-lists");
        let app = |says: &str| {
            c.aur(1, says);
            vec![c.steps(&[], &[]).remove(0), (c.0.join("yay").to_string_lossy().into_owned(), vec!["-S".into(), "spotify".into()])]
        };
        let steps = app("-> status 429: Rate limit reached");
        for op in [Op::Install, Op::Reinstall] {
            let (j, did, _) = c.press(op, steps.clone(), &[]);
            assert_eq!(did, ["pacman -Syu --noconfirm", "yay -S spotify"]);
            assert_eq!(j.status, Status::Failed("it stopped with an error (code 1)".into()));
            assert_eq!((j.step, j.note.as_str()), (1, ""), "again: the app alone");
        }
        let mut j = job();
        assert_eq!(j.cancelled(), "Anything downloaded or installed was removed.");
        j.shares = vec![true; 2];
        assert_eq!(j.cancelled(), "Anything already updated stays updated.");
        j.step = 1;
        assert_eq!(j.cancelled(), "Anything downloaded or installed was removed. The system update that ran first stays installed.");
    }

    /// YGG-583: yay and a component's command ask the helper several times, and a cancel takes back only the request that runs:
    /// what the ones before it installed stays, and is not said to be gone.
    #[test]
    fn a_cancel_does_not_say_that_the_parts_before_it_are_gone() {
        let stays = "What was being downloaded or installed was removed. What was installed before that stays.";
        let update = ("pkexec".to_string(), vec![]);
        for (prog, op, first, words) in [
            ("yay", Op::Install, false, stays.to_string()),
            (SUDO_WRAPPER, Op::Install, false, stays.into()),
            (SUDO_WRAPPER, Op::Remove, false, Op::Remove.cancelled().into()),
            ("pkexec", Op::Install, false, Op::Install.cancelled().into()),
            ("flatpak", Op::Reinstall, false, Op::Install.cancelled().into()),
            ("yay", Op::Reinstall, true, format!("{stays} The system update that ran first stays installed.")),
        ] {
            let step = (prog.to_string(), vec![]);
            let steps = if first { vec![update.clone(), step] } else { vec![step] };
            let mut j = job();
            j.op = op;
            begin(&mut j, &steps);
            j.step = steps.len() - 1;
            assert_eq!(j.cancelled(), words, "{prog} {op:?}");
        }
    }

    /// YGG-353: pacman's own short reason, from what the real one printed when an install failed: after a question on the same
    /// line, before details that end in brackets too, with brackets inside.
    #[test]
    fn a_failed_install_gives_pacmans_own_reason() {
        let reason = |said: &str| pacmans_reason(&said.lines().map(String::from).collect::<Vec<_>>());
        for (said, why) in [
            (
                "checking for file conflicts...\nerror: failed to commit transaction (conflicting files)\n\
                 notes: /usr/bin/notes exists in filesystem (owned by here)\nErrors occurred, no packages were upgraded.",
                "conflicting files",
            ),
            (
                ":: a-1-1 and b-1-1 are in conflict. Remove b? [y/N] error: unresolvable package conflicts detected\n\
                 error: failed to prepare transaction (conflicting dependencies)\n:: a-1-1 and b-1-1 are in conflict",
                "conflicting dependencies",
            ),
            (
                ":: Do you want to skip the above package for this upgrade? [y/N] error: failed to prepare transaction (could not \
                 satisfy dependencies)\n:: unable to satisfy dependency 'nowhere' required by needs",
                "could not satisfy dependencies",
            ),
            (
                "error: failed to init transaction (unable to lock database)\nerror: could not lock database: File exists\n  if you're \
                 sure a package manager is not already\n  running, you can remove /var/lib/pacman/db.lck",
                "unable to lock database",
            ),
            (
                "error: notes: signature from \"X (key) <x@example.org>\" is invalid\nerror: failed to commit transaction (invalid or \
                 corrupted package (PGP signature))",
                "invalid or corrupted package (PGP signature)",
            ),
            ("error: target not found: notes", "target not found: notes"),
        ] {
            assert_eq!(reason(said).as_deref(), Some(why));
        }
        assert_eq!((reason("agora pkg-root: refused"), reason("error:")), (None, None));
    }

    /// YGG-723: a hook that stops pacman says why, and pacman only that one of them did.
    #[test]
    fn a_hook_that_stops_pacman_is_heard() {
        let reason = |said: &str| {
            let j = queued("hook", "All updates", Op::UpdateAll);
            said.lines().for_each(|l| push_log(&mut j.lock().unwrap(), l));
            let g = j.lock().unwrap();
            hooks_reason(&g.log)
        };
        let ends = "error: command failed to execute correctly\nerror: failed to commit transaction (failed to run transaction hooks)\n\
                    Errors occurred, no packages were upgraded.\n";
        let boot = "/boot is not mounted, so nothing is changed. Mount it with `run0 mount /boot` and try again";
        let hook = format!(":: Running pre-transaction hooks...\n(1/6) Checking that /boot is mounted...\nlabyrinth-boot-keeper: {boot}\n");
        assert_eq!(reason(&format!("{hook}{ends}")).as_deref(), Some(boot));
        assert_eq!(reason(&format!("{ends}{hook}")).as_deref(), Some(boot), "pacman's errors came first");
        // the first one may go through, and a line that is too long for the log ends with a whole sentence
        let long = format!("restart first: a rollback waits for the restart. Until then {}", "x".repeat(300));
        let second = format!("(1/6) Checking...\n(2/6) Checking that no rollback waits...\nlabyrinth-boot-keeper: {long}\n{ends}");
        assert_eq!(reason(&second).as_deref(), Some("restart first: a rollback waits for the restart"));
        // one without a word, an error of another kind, and a hook after the packages, which stops nothing
        assert_eq!(reason(&format!("(1/6) Checking...\n{ends}")), None);
        assert_eq!(reason("(1/2) Checking...\nx: some words\nerror: failed to commit transaction (conflicting files)"), None);
        assert_eq!(reason("(1/2) Arming...\nx: some words\nerror: command failed to execute correctly"), None);
        // the job says it in the place of pacman's exit code
        let j = queued("hook-end", "All updates", Op::UpdateAll);
        format!("{hook}{ends}").lines().for_each(|l| push_log(&mut j.lock().unwrap(), l));
        assert_eq!(finish(&j, Ok(Some(1)), &Undo::default(), 0), Status::Failed(boot.into()));
    }

    /// YGG-353: what joined the operating system is one install of plain names that the root helper accepts, asked of the
    /// same helper as the update's own steps; without snapshots of its own the word that says so goes with it.
    #[test]
    fn what_joined_the_system_is_one_install_through_the_same_helper() {
        let names = ["saga-git", "gparted"].map(String::from);
        let cancel = "/run/user/1000/agora/_update_-1.cancel";
        for (snapshots, words) in [(true, "pacman"), (false, "SNAP_PAC_SKIP=y pacman")] {
            let words = format!("{words} -S --needed --noconfirm saga-git gparted");
            let step = joined_install(&names, snapshots).unwrap();
            assert_eq!(step.0, "pkexec");
            assert_eq!(step.1.join(" "), format!("{ROOT_HELPER} {CANCEL} {words}"));
            let alone = ready(step.clone(), Path::new(cancel), false);
            let plan = pkg_root::plan(&alone.1[1..], "1000", &|_| false).expect("pkg-root accepts it");
            assert_eq!(plan.args, ["-S", "--needed", "--noconfirm", "saga-git", "gparted"]);
            assert_eq!(plan.no_snapshots, !snapshots);
            // with Agora's own broker both ask through the sudo stand-in, so the helper that is kept answers both
            assert_eq!(ready(step, Path::new(cancel), true), (SUDO_WRAPPER.into(), words.split(' ').map(String::from).collect()));
        }
    }

    /// YGG-402: removing an app that has installed add-ons: the add-ons' packages go first, in a pacman call the root helper
    /// already accepts, then the app, by its own command; from the repositories both are one transaction.
    #[test]
    fn an_apps_add_ons_are_removed_before_it() {
        let os = Some(vec!["/usr/bin/os-apps".to_string()]);
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let order = [
            (Source::Pacman(v(&["sarina-tarot-git", "sarina-extra"])), v(&["Tarot", "Extra"])),
            (Source::Component("sarina".into()), v(&["Sarina"])),
        ];
        let (steps, names) = remove_steps_with(&order, os.clone()).unwrap();
        assert_eq!(steps.len(), 2);
        // each step with the names of what it removes (YGG-407)
        assert_eq!((&names.left, names.gone.len()), (&vec![v(&["Tarot", "Extra"]), v(&["Sarina"])], 0));
        assert_eq!(steps[0].0, "pkexec");
        assert_eq!(steps[0].1.join(" "), format!("{ROOT_HELPER} {CANCEL} pacman -Rs --noconfirm sarina-tarot-git sarina-extra"));
        assert_eq!(steps[1], under_broker(["/usr/bin/os-apps", "remove", "sarina"].map(String::from).to_vec()));
        // the root helper's own check takes the first step as it is (a cancel file of the invoking user's, plain names)
        let mut asked: Vec<String> = steps[0].1[1..].to_vec();
        asked[0] = "/run/user/1000/agora/sarina-1.cancel".into();
        let plan = pkg_root::plan(&asked, "1000", &|_| false).expect("pkg-root accepts it");
        assert_eq!(plan.args, ["-Rs", "--noconfirm", "sarina-tarot-git", "sarina-extra"]);
        assert!(!plan.installing);
        // an operating system without a component command cannot remove a component: no job at all, not half of one
        assert_eq!(remove_steps_with(&order, None), None);
        assert_eq!(remove_steps_with(&[], os.clone()), None);
        assert_eq!(remove_steps_with(&[(Source::Plugin { repo: "https://example.org/x".into() }, vec![])], os.clone()), None);
        // an app from the repositories: one call, the add-on's package named first
        let (one, _) = remove_steps_with(&[(Source::Pacman(v(&["krita-brushes", "krita"])), v(&["Brushes", "Krita"]))], os).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].1.join(" "), format!("{ROOT_HELPER} {CANCEL} pacman -Rs --noconfirm krita-brushes krita"));
    }

    #[test]
    fn a_job_reads_the_output_and_reports_the_end() {
        let job = start(
            "x",
            "X",
            Op::Install,
            "sh".into(),
            vec!["-c".into(), "echo '(1/2) installing a'; printf '(2/2) installing b\\r(2/2) done\\n'; exit 0".into()],
            Undo::default(),
            || {},
            |_| {},
        );
        let j = wait(&job);
        assert_eq!(j.status, Status::Done);
        assert_eq!(j.frac, Some(1.0));
        assert!(j.log.iter().any(|l| l.contains("installing a")));
    }

    #[test]
    fn a_dismissed_password_box_is_a_cancel_not_a_crash() {
        let job = start("x", "X", Op::Install, "sh".into(), vec!["-c".into(), "exit 126".into()], Undo::default(), || {}, |_| {});
        match wait(&job).status {
            Status::Failed(why) => assert!(why.starts_with("Canceled")),
            other => panic!("{other:?}"),
        }
        let job =
            start("y", "Y", Op::Install, "sh".into(), vec!["-c".into(), "echo oops >&2; exit 3".into()], Undo::default(), || {}, |_| {});
        let j = wait(&job);
        assert!(matches!(j.status, Status::Failed(ref w) if w.contains("code 3")));
        assert!(j.log.iter().any(|l| l == "oops"), "errors are read too");
    }

    /// YGG-542: a full update asks for every root step through the one helper, so for one password: the repositories' update is a
    /// request of pacman's that it accepts, with nothing held back, and yay is given the same sudo stand-in.
    #[test]
    fn a_full_update_asks_through_the_one_helper() {
        let steps = update_steps(vec!["notes".into()], vec![]);
        assert_eq!(steps[1..], [(JOINED.into(), vec!["notes".into()]), (AUR.into(), vec![])]);
        let cancel = "/run/user/1000/agora/_update_-1.cancel";
        let (prog, args) = ready(steps[0].clone(), Path::new(cancel), false);
        assert_eq!((prog.as_str(), args[0].as_str()), ("pkexec", ROOT_HELPER));
        let plan = pkg_root::plan(&args[1..], "1000", &|_| false).expect("pkg-root accepts it");
        assert_eq!(plan.args, ["-Syu", "--noconfirm"]);
        assert!(!plan.installing, "a cancel removes nothing of an update");
        let own = ready(steps[0].clone(), Path::new(cancel), true);
        assert_eq!((own.0.as_str(), own.1.join(" ")), (SUDO_WRAPPER, "pacman -Syu --noconfirm".into()));
        assert_eq!(aur_update(&[]), ["-Sua", "--noconfirm", "--sudo", SUDO_WRAPPER], "no shell, no plain sudo");
    }

    #[test]
    fn commands_for_each_kind_of_source() {
        let c = parse_catalog(SAMPLE, "Sample", true).unwrap();
        let find = |id: &str| c.apps.iter().find(|a| a.id == id).unwrap().clone();
        let (p, a) = command(&find("krita"), Op::Install).unwrap();
        assert_eq!((p.as_str(), a.join(" ")), ("pkexec", format!("{ROOT_HELPER} {CANCEL} pacman -S --needed --noconfirm krita")));
        assert_eq!(
            command(&find("krita"), Op::Reinstall).unwrap().1.join(" "),
            format!("{ROOT_HELPER} {CANCEL} pacman -S --noconfirm krita")
        );
        let (p, a) = command(&find("pdfcraft"), Op::Install).unwrap();
        assert_eq!(p, "yay");
        assert!(a.contains(&"--noconfirm".to_string()) && a.contains(&"pdfcraft-bin".to_string()) && a.contains(&SUDO_WRAPPER.to_string()));
        assert!(
            a.contains(&"base-devel".to_string()) && a.contains(&"--needed".to_string()),
            "the build tools come with the first AUR app"
        );
        assert_eq!(
            command(&find("krita"), Op::Remove).unwrap().1.join(" "),
            format!("{ROOT_HELPER} {CANCEL} pacman -Rs --noconfirm krita")
        );
    }

    /// YGG-194: a running step that prints nothing for STALL is stalled; a line makes it heard again; a job that waits or
    /// has ended is never stalled.
    #[test]
    fn a_step_that_prints_nothing_for_minutes_is_stalled() {
        let j = queued("stall-test", "Waydroid", Op::Install);
        let mut g = j.lock().unwrap();
        g.status = Status::Running;
        let now = g.heard;
        assert_eq!(g.stalled(now + Duration::from_secs(60)), None);
        assert_eq!(g.stalled(now + STALL), Some(STALL));
        push_log(&mut g, "Downloading vendor image 41%");
        assert_eq!(g.stalled(now + STALL), None, "heard again");
        let later = g.heard + STALL;
        g.status = Status::Done;
        assert_eq!(g.stalled(later), None);
        let _ = std::fs::remove_file(&g.cancel_file);
    }

    /// YGG-194: each finished job's output is kept, newest first, the newest KEEP_JOBS only.
    #[test]
    fn a_finished_jobs_output_is_kept_and_old_ones_go() {
        let d = std::env::temp_dir().join(format!("agora-jobs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let j = queued("waydroid", "Waydroid", Op::Install);
        let mut g = j.lock().unwrap().clone();
        g.status = Status::Failed("it stopped with an error (code 1)".into());
        g.log = vec!["Downloading vendor image".into(), "error: no network".into()];
        keep_output(&g, &d, 1000);
        let k = kept_outputs(&d);
        assert_eq!(k.len(), 1);
        assert_eq!(k[0].title, "Waydroid (installing), failed: it stopped with an error (code 1)");
        assert_eq!(std::fs::read_to_string(&k[0].path).unwrap().lines().last(), Some("error: no network"));
        g.status = Status::Done;
        for at in 1001..1001 + KEEP_JOBS as i64 {
            keep_output(&g, &d, at);
        }
        let k = kept_outputs(&d);
        assert_eq!(k.len(), KEEP_JOBS);
        assert_eq!(k[0].at, 1000 + KEEP_JOBS as i64, "newest first");
        assert!(k.iter().all(|x| x.at > 1000), "the oldest went");
        let _ = std::fs::remove_file(&g.cancel_file);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// YGG-737: another window that reads the list while an output is written finds it whole or not at all.
    #[test]
    fn a_list_read_while_an_output_is_written_has_every_name() {
        let d = std::env::temp_dir().join(format!("agora-jobs-meanwhile-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut g = queued("krita", "Krita", Op::Install).lock().unwrap().clone();
        g.status = Status::Done;
        let (writes, dir) = (std::sync::atomic::AtomicBool::new(true), &d);
        std::thread::scope(|s| {
            s.spawn(|| {
                (0..2000).for_each(|n| keep_output(&g, dir, 1000 + n % 3));
                writes.store(false, std::sync::atomic::Ordering::SeqCst);
            });
            while writes.load(std::sync::atomic::Ordering::SeqCst) {
                assert!(kept_outputs(dir).iter().all(|k| k.title == "Krita (installing), finished"), "{:?}", kept_outputs(dir));
            }
        });
        let files = std::fs::read_dir(&d).unwrap().count();
        assert_eq!((files, kept_outputs(&d).len()), (3, 3), "and nothing else is left there");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// YGG-194: Agora's makepkg settings keep the system's and add the low-speed limit to curl's http and https agents only
    /// (sourced by bash here as makepkg does; where there is no /etc/makepkg.conf, nothing to check).
    #[test]
    fn yays_downloads_give_up_on_a_dead_server() {
        if !Path::new("/etc/makepkg.conf").exists() {
            return;
        }
        let d = std::env::temp_dir().join(format!("agora-makepkg-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("makepkg.conf");
        std::fs::write(&f, MAKEPKG_CONF).unwrap();
        // an empty home: no account's own makepkg.conf is read into the test
        let out = Command::new("bash")
            .args(["-c", "source \"$1\"; printf '%s\\n' \"${DLAGENTS[@]}\"; printf 'CARCH=%s\\n' \"$CARCH\"", "sh"])
            .arg(&f)
            .env("HOME", &d)
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap();
        assert!(out.status.success(), "sourcing it ends well (makepkg stops otherwise)");
        let text = String::from_utf8_lossy(&out.stdout);
        let agents: Vec<&str> = text.lines().filter(|l| l.contains("::")).collect();
        assert!(agents.iter().any(|a| a.starts_with("https::")), "{text}");
        for a in &agents {
            let limited = a.contains("--speed-limit 1024 --speed-time 60 -o %o %u");
            assert_eq!(limited, (a.starts_with("http::") || a.starts_with("https::")) && a.contains("curl"), "{a}");
        }
        assert!(text.lines().any(|l| l.starts_with("CARCH=") && l.len() > 6), "the system's settings are there: {text}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
