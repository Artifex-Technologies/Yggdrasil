//! The part of pkg-root that does not end with the desktop. pkexec opens no session of its own, so a pacman that it starts is
//! killed with the session of the person who asked, two minutes after a crash or a sign-out at the latest: a full update cut off
//! in the middle, and maybe a computer that does not start any more. So pkg-root is two programs in one. The front is what pkexec
//! starts: it writes the request down, has systemd start `UNIT`@ID.service for it, and prints what that prints. The service is
//! `pkg-root --run ID` in that unit (data/): it does the work, with nothing of the session's. Without systemd, or when the service
//! does not come, the front does the work itself.
//!
//! A transaction is these files in `RUN`, a folder that only root writes to and everybody may read (docs/CONTRACTS.md):
//! - ID.asked: the request. Whoever takes this file away does the work: the service, which gives it its next name, or the front
//!   when it gives the service up. Only one of them can.
//! - ID.json: the same from then on, with the exit code and the time once it is over (`Transaction`).
//! - ID.log: what it prints. ID.err: its standard error, where the front has a place of its own for that.
//! - ID.alive: a named pipe that the service holds open for writing while it runs (`alive`).

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pycompat::json::{self, json};

/// Where the transactions stand.
pub const RUN: &str = "/run/agora";
/// There while systemd runs the system (sd_booted).
const BOOTED: &str = "/run/systemd/system";
const UNIT: &str = "yggdrasil-agora-packages";
/// How long the service may take to begin.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often the front looks for more to print.
const LOOK: Duration = Duration::from_millis(100);
/// The code of a program that SIGKILL ended (`exit_of`).
const KILLED: i32 = 256 - libc::SIGKILL;

/// A transaction as its file says.
#[derive(Clone, Debug, PartialEq)]
pub struct Transaction {
    pub id: String,
    /// Who asked, by PKEXEC_UID.
    pub uid: u32,
    /// pkg-root's arguments: the cancel file, then the command.
    pub argv: Vec<String>,
    /// When, in milliseconds since 1970.
    pub began: i64,
    /// The exit code and when it ended, once it is over.
    pub end: Option<(i32, i64)>,
}

fn file(dir: &Path, id: &str, kind: &str) -> PathBuf {
    dir.join(format!("{id}.{kind}"))
}

/// What ID.asked or ID.json says; None for one that is not there, cut or odd.
fn read(dir: &Path, id: &str, kind: &str) -> Option<Transaction> {
    let v = json::loads(&fs::read_to_string(file(dir, id, kind)).ok()?).ok()?;
    let words = v.get("words")?.as_array()?.iter();
    let argv: Option<Vec<String>> = std::iter::once(v.get("cancel")?).chain(words).map(|w| w.as_str().map(str::to_string)).collect();
    let number = |key: &str| v.get(key).and_then(|n| n.as_i64());
    let end = number("code").and_then(|c| i32::try_from(c).ok()).zip(number("ended"));
    Some(Transaction { id: id.into(), uid: number("uid")?.try_into().ok()?, argv: argv?, began: number("began")?, end })
}

/// Written whole under another name first: nobody ever reads half of it.
fn write(dir: &Path, t: &Transaction, kind: &str) -> io::Result<()> {
    let mut v = json!({"uid": t.uid, "cancel": t.argv[0], "words": t.argv[1..], "began": t.began});
    if let Some((code, at)) = t.end {
        v["code"] = code.into();
        v["ended"] = at.into();
    }
    let new = file(dir, &t.id, "new");
    fs::write(&new, json::dumps(&v))?;
    fs::rename(new, file(dir, &t.id, kind))
}

/// Every transaction that stands in `dir`, the oldest first.
pub fn all(dir: &Path) -> Vec<Transaction> {
    let names = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
    let mut all: Vec<Transaction> = names.filter_map(|name| read(dir, name.strip_suffix(".json")?, "json")).collect();
    all.sort_by(|a, b| a.id.cmp(&b.id));
    all
}

/// Whether the service of a transaction runs: a pipe that nobody holds open for writing is at its end, and only root can hold
/// this one. Not asked of systemd, which an update of systemd starts anew in the middle, nor of /proc, which may hide root's
/// programs. In doubt it runs.
pub fn alive(dir: &Path, id: &str) -> bool {
    let pipe = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(file(dir, id, "alive"));
    pipe.and_then(|mut p| p.read(&mut [0])).is_err_and(|e| e.kind() != io::ErrorKind::NotFound)
}

fn forget(dir: &Path, id: &str) {
    for kind in ["new", "asked", "json", "log", "err", "alive"] {
        let _ = fs::remove_file(file(dir, id, kind));
    }
}

fn now() -> i64 {
    (crate::now() * 1000.0) as i64
}

/// The files of transactions that are over go. The last one stays, for an Agora that did not see its end, and so does one that
/// ended this minute: its front may be reading it.
fn clean(dir: &Path) {
    // read once more after the look at its pipe: one that has ended since was not killed
    let killed = |id: &str| !alive(dir, id) && read(dir, id, "json").is_some_and(|t| t.end.is_none());
    let mut over: Vec<Transaction> = all(dir).into_iter().filter(|t| t.end.is_some() || killed(&t.id)).collect();
    over.pop();
    for t in over.iter().filter(|t| t.end.is_none_or(|(_, at)| at < now() - 60_000)) {
        forget(dir, &t.id);
    }
}

/// The front's part: has the service do what `argv` asks for, and prints what that prints. None when there is no service.
pub(crate) fn ask(argv: &[String], uid: &str) -> Option<i32> {
    if !Path::new(BOOTED).is_dir() || io::stdin().is_terminal() {
        return None;
    }
    let dir = Path::new(RUN);
    let id = request(dir, argv, uid.parse().ok()?)?;
    start(dir, &id).then(|| follow(dir, &id, io::stdout().lock(), io::stderr().lock()))
}

/// Writes the request down, and makes the files that the service fills; its ID. None when that cannot be, as for one who is not root.
fn request(dir: &Path, argv: &[String], uid: u32) -> Option<String> {
    // pkexec hands on the person's own umask: with an open one, everybody could write here
    // SAFETY: umask cannot fail
    unsafe { libc::umask(0o022) };
    let _ = fs::create_dir(dir);
    if !crate::owners_only(dir, 0) {
        return None;
    }
    clean(dir);
    let began = now();
    let t = Transaction { id: format!("{began}-{}", std::process::id()), uid, argv: argv.to_vec(), began, end: None };
    let pipe = CString::new(file(dir, &t.id, "alive").to_str()?).ok()?;
    // one file for both outputs where the front has one for both: what they say stays in order
    let place = |fd: &str| fs::metadata(fd).map(|m| (m.dev(), m.ino())).ok();
    let apart = place("/dev/stdout") != place("/dev/stderr");
    // SAFETY: mkfifo reads the path, which a zero byte ends
    let made = unsafe { libc::mkfifo(pipe.as_ptr(), 0o644) } == 0
        && File::create(file(dir, &t.id, "log")).is_ok()
        && (!apart || File::create(file(dir, &t.id, "err")).is_ok())
        && write(dir, &t, "asked").is_ok();
    if !made {
        forget(dir, &t.id);
    }
    made.then_some(t.id)
}

/// Has systemd start the service; whether that took the request. When it does not in time the request is taken back, so that a
/// service that comes later finds nothing to do.
fn start(dir: &Path, id: &str) -> bool {
    let until = Instant::now() + PATIENCE;
    let mut c = Command::new("systemctl");
    c.args(["start", &format!("{UNIT}@{id}.service")]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let started = c.spawn().and_then(|mut systemctl| pycompat::process::wait_timeout(&mut systemctl, PATIENCE));
    let started = started.ok().flatten().is_some_and(|s| s.success());
    let asked = file(dir, id, "asked");
    while started && asked.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    // whatever systemctl said: the request is gone when the service has it
    let taken = fs::remove_file(asked).is_err();
    if !taken {
        forget(dir, id);
    }
    taken
}

/// Prints what a transaction prints, from its beginning and as it comes, until it is over; its exit code. One whose service is
/// gone without a word about its end was killed.
pub fn follow(dir: &Path, id: &str, mut out: impl Write, mut err: impl Write) -> i32 {
    let (mut log, mut errors) = (File::open(file(dir, id, "log")), File::open(file(dir, id, "err")));
    loop {
        // in this order: a service writes its end before it goes, and prints nothing after that
        let runs = alive(dir, id);
        let end = read(dir, id, "json").and_then(|t| t.end);
        // maybe nobody reads this any more; the transaction goes on all the same
        let _ = log.as_mut().map(|l| io::copy(l, &mut out).and_then(|_| out.flush()));
        let _ = errors.as_mut().map(|e| io::copy(e, &mut err));
        match end {
            Some((code, _)) => return code,
            None if !runs => {
                let _ = writeln!(err, "agora pkg-root: it was killed before it was done");
                return KILLED;
            }
            None => std::thread::sleep(LOOK),
        }
    }
}

/// The service's part, `--run ID`: takes the request, and does it by the same rules as the front.
pub(crate) fn run(id: &str) -> i32 {
    let dir = Path::new(RUN);
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    let Some(mut t) = plain.then(|| read(dir, id, "asked")).flatten() else {
        eprintln!("agora pkg-root: no such request");
        return 2;
    };
    // SAFETY: the handler only sets an atomic
    unsafe { libc::signal(libc::SIGTERM, told_to_stop as *const () as libc::sighandler_t) };
    // held to the end (`alive`), and by nothing that this program starts
    let Ok(_held) = OpenOptions::new().read(true).write(true).open(file(dir, id, "alive")) else { return 1 };
    let append = |kind: &str| OpenOptions::new().append(true).open(file(dir, id, kind));
    let Ok(log) = append("log") else { return 1 };
    if fs::rename(file(dir, id, "asked"), file(dir, id, "json")).is_err() {
        return 0; // the front has taken it back
    }
    // what this program and pacman print goes into the log from here on
    // SAFETY: both descriptors are open
    unsafe {
        libc::dup2(append("err").as_ref().unwrap_or(&log).as_raw_fd(), 2);
        libc::dup2(log.as_raw_fd(), 1);
    }
    let uid = t.uid.to_string();
    std::env::set_var("PKEXEC_UID", &uid);
    let code = crate::answer(&t.argv, &uid, true);
    t.end = Some((code, now()));
    let written = write(dir, &t, "json");
    // a pipe left there would hold up whoever reads every file of the folder
    let _ = fs::remove_file(file(dir, id, "alive"));
    // a pacman that ended with an error is no failure of the unit
    i32::from(written.is_err())
}

/// Whether systemd stops the service: at a shutdown, or for `systemctl stop`.
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn told_to_stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

pub(crate) fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

/// Whether pacman (the process `pid`) has changed nothing yet. Then it stands still from here on, until a SIGCONT.
pub(crate) fn held_before_changes(pid: i32) -> bool {
    // this program's standard output is the log
    held_while(pid, || fs::read("/proc/self/fd/1").is_ok_and(|log| nothing_changed(&String::from_utf8_lossy(&log))))
}

fn held_while(pid: i32, mut early: impl FnMut() -> bool) -> bool {
    if !early() {
        return false;
    }
    // it may have been about to begin: what counts is what it has said once it stands still
    // SAFETY: a child of this program that nobody has waited for yet; with WNOWAIT that stays so
    unsafe {
        libc::kill(pid, libc::SIGSTOP);
        let mut info: libc::siginfo_t = std::mem::zeroed();
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WSTOPPED | libc::WEXITED | libc::WNOWAIT);
    }
    let still = early();
    // SIGHUP waits for the SIGCONT too, and pacman ends there. SIGINT is not enough: while a download program runs (XferCommand)
    // pacman does not hear it, and would go on with the next server and to its changes
    // SAFETY: as above
    unsafe { libc::kill(pid, if still { libc::SIGHUP } else { libc::SIGCONT }) };
    still
}

/// pacman's words (in English) for all that comes before its first change. It says a thing before it does it (a download: after).
const BEFORE: [&str; 14] = [
    ":: Synchronizing package databases",
    ":: Starting full system upgrade",
    "loading package",
    "resolving dependencies",
    "looking for conflicting packages",
    "checking dependencies",
    ":: Proceed with installation?",
    ":: Do you want to remove these packages?",
    ":: Retrieving packages",
    "downloading required keys",
    "checking keyring",
    "checking package integrity",
    "checking for file conflicts",
    "checking available disk space",
];

/// Whether what pacman said so far shows that it has not begun to change anything. Its hooks before the packages are changes too:
/// one takes the old kernel's start-up image away. In doubt, at words that are not known here, it has begun.
fn nothing_changed(log: &str) -> bool {
    let begun = |l: &str| l.starts_with(":: Running pre-transaction hooks") || l.starts_with(":: Processing package changes");
    let before = |l: &str| l.ends_with(" downloading...") || BEFORE.iter().any(|b| l.starts_with(b));
    // complaints about a server come between the downloads
    let last = log.lines().rfind(|l| !l.is_empty() && !l.starts_with("error: ") && !l.starts_with("warning: "));
    !log.lines().any(begun) && last.is_none_or(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, gone with it.
    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dir(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("agora-service-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn transaction(id: &str, end: Option<(i32, i64)>) -> Transaction {
        let argv = ["/run/user/1000/agora/a \"b\"\n\u{e9}.cancel", "pacman", "-S", "--noconfirm", "krita"].map(String::from).to_vec();
        Transaction { id: id.into(), uid: 1000, argv, began: 1_766_500_000_123, end }
    }

    #[test]
    fn a_transaction_is_read_as_it_was_written_or_not_at_all() {
        let d = dir("read");
        for t in [transaction("1-1", None), transaction("1-2", Some((247, 1_766_500_060_000)))] {
            write(&d.0, &t, "json").unwrap();
            assert_eq!(read(&d.0, &t.id, "json"), Some(t.clone()));
            let whole = fs::read_to_string(file(&d.0, &t.id, "json")).unwrap();
            for n in 0..whole.len() {
                fs::write(file(&d.0, "1-3", "json"), &whole.as_bytes()[..n]).unwrap();
                assert_eq!(read(&d.0, "1-3", "json"), None, "cut after {n} bytes");
            }
        }
        for odd in [
            r#"{"uid": -1, "cancel": "c", "words": ["pacman"], "began": 1}"#,
            r#"{"uid": 4294967296, "cancel": "c", "words": ["pacman"], "began": 1}"#,
            r#"{"uid": "1000", "cancel": "c", "words": ["pacman"], "began": 1}"#,
            r#"{"uid": 1000, "words": ["pacman"], "began": 1}"#,
            r#"{"uid": 1000, "cancel": "c", "words": "pacman -S x", "began": 1}"#,
            r#"{"uid": 1000, "cancel": "c", "words": ["pacman", ["-S"]], "began": 1}"#,
            r#"["pacman"]"#,
            "",
        ] {
            fs::write(file(&d.0, "1-3", "json"), odd).unwrap();
            assert_eq!(read(&d.0, "1-3", "json"), None, "{odd}");
        }
        assert_eq!(all(&d.0).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["1-1", "1-2"], "an odd one is none");
        assert_eq!(all(&d.0.join("none")), []);
    }

    /// The pipe of a transaction, and what its service holds it with.
    fn pipe(d: &Dir, id: &str) -> File {
        let path = file(&d.0, id, "alive");
        let name = CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: a path that a zero byte ends
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o644) }, 0);
        OpenOptions::new().read(true).write(true).open(path).unwrap()
    }

    /// Whether it is over, now or soon: a child that another test forks at that moment has a copy of the pipe until its exec.
    fn over(d: &Dir, id: &str) -> bool {
        let until = Instant::now() + Duration::from_secs(5);
        while alive(&d.0, id) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        !alive(&d.0, id)
    }

    #[test]
    fn a_service_runs_as_long_as_it_holds_its_pipe() {
        let d = dir("alive");
        assert!(!alive(&d.0, "1-1"), "no pipe: it is over");
        let held = pipe(&d, "1-1");
        assert!(alive(&d.0, "1-1"));
        // another who has it open, as everybody may, changes nothing
        let other = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(file(&d.0, "1-1", "alive")).unwrap();
        assert!(alive(&d.0, "1-1"));
        drop(held);
        assert!(over(&d, "1-1"), "gone, whoever else has it open");
        drop(other);
        fs::create_dir(file(&d.0, "1-2", "alive")).unwrap();
        assert!(alive(&d.0, "1-2"), "one that cannot be read tells nothing");
    }

    #[test]
    fn the_files_of_what_is_over_go_but_for_the_last_one() {
        let d = dir("clean");
        let (long_ago, just_now) = (now() - 61_000, now() - 5_000);
        let running = pipe(&d, "1-1");
        drop(pipe(&d, "1-2")); // killed
        assert!(over(&d, "1-2"));
        for (id, end) in [("1-1", None), ("1-2", None), ("1-3", Some(long_ago)), ("1-4", Some(just_now)), ("1-5", Some(long_ago))] {
            write(&d.0, &transaction(id, end.map(|at| (0, at))), "json").unwrap();
            fs::write(file(&d.0, id, "log"), "").unwrap();
        }
        let left = || {
            clean(&d.0);
            let mut names: Vec<String> = fs::read_dir(&d.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names.join(" ")
        };
        assert_eq!(left(), "1-1.alive 1-1.json 1-1.log 1-4.json 1-4.log 1-5.json 1-5.log");
        drop(running);
        assert!(over(&d, "1-1"));
        assert_eq!(left(), "1-4.json 1-4.log 1-5.json 1-5.log", "killed since");
    }

    /// One that ends while another's request looks at it was not killed: its front has yet to read how it ended.
    #[test]
    fn the_files_of_one_that_ends_at_this_moment_stay() {
        let d = dir("moment");
        write(&d.0, &transaction("1-9", Some((0, now()))), "json").unwrap(); // so that it is not the last one
        for n in 0..2000 {
            let service = pipe(&d, "1-1");
            write(&d.0, &transaction("1-1", None), "json").unwrap();
            std::thread::scope(|s| {
                s.spawn(|| {
                    write(&d.0, &transaction("1-1", Some((0, now()))), "json").unwrap();
                    drop(service);
                });
                clean(&d.0);
            });
            assert!(file(&d.0, "1-1", "json").exists(), "gone, the {n}th time");
            forget(&d.0, "1-1");
        }
    }

    /// One that begins between the look at its words and the stop goes on.
    #[test]
    fn a_pacman_that_has_just_begun_is_not_held() {
        for (said, held) in [([true, true], true), ([true, false], false), ([false, true], false)] {
            let mut child = Command::new("sleep").arg("30").spawn().unwrap();
            let (pid, mut said) = (child.id() as i32, said.into_iter());
            assert_eq!(held_while(pid, || said.next().unwrap()), held);
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            assert_eq!(stat.contains(") T "), held, "{stat}");
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    /// Each line of what pacman 7.1 printed for an update, an install of a file and a removal, up to its first change.
    #[test]
    fn pacmans_words_tell_whether_anything_has_changed() {
        let update = ":: Synchronizing package databases...\n core downloading...\nerror: failed retrieving file 'extra.db' from mirror\n\
            warning: too many errors from mirror, skipping for the remainder of this transaction\n:: Starting full system upgrade...\n\
            resolving dependencies...\nlooking for conflicting packages...\n:: Proceed with installation? [Y/n] \n\
            :: Retrieving packages...\n linux-7.3.8-1-x86_64 downloading...\nchecking keyring...\nchecking package integrity...\n\
            loading package files...\nchecking for file conflicts...\nchecking available disk space...\n";
        let file = "loading packages...\nresolving dependencies...\nlooking for conflicting packages...\n";
        let removal = "checking dependencies...\n:: Do you want to remove these packages? [Y/n] \n";
        for said in [update, file, removal] {
            for (n, _) in said.match_indices('\n') {
                assert!(nothing_changed(&said[..=n]), "{}", &said[..n]);
            }
            for change in [":: Running pre-transaction hooks...", ":: Processing package changes..."] {
                let begun = format!("{said}{change}\n");
                assert!(!nothing_changed(&begun), "{begun}");
                // whatever a hook or a package's script prints after it
                for later in ["(1/1) Removing linux initcpios...", "checking keyring...", "warning: x", " x downloading..."] {
                    assert!(!nothing_changed(&format!("{begun}{later}\n")), "{later}");
                }
            }
        }
        assert!(nothing_changed(""), "it has said nothing yet");
        for unknown in ["Transaktion wird gestartet...", "installing krita...", "(1/3) installing krita", "\u{1b}[1m:: Running"] {
            assert!(!nothing_changed(&format!("{update}{unknown}\n")), "{unknown}");
        }
    }
}
