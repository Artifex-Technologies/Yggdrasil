//! What the program asks of the computer besides files: running programs (as subprocess.run with captured text output did),
//! following a program as it prints, sleeping, random bytes, the account database, a FAT's free space, who it runs as, and its
//! two outputs.
//! `Real` is the computer; the tests use stand-ins that write down what they were asked.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

use crate::py::{decode, oserror, universal, Fail, R};

/// A clock in milliseconds that only moves forward (from any starting point), readable from any thread.
pub type Clock = std::sync::Arc<dyn Fn() -> u64 + Send + Sync>;

/// A job of `System::together`: its programs' outputs, as far as it got, and its milliseconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub outputs: Vec<Output>,
    pub ms: u64,
}

/// The first bytes a program wrote (`System::first_bytes`): those bytes, its exit code (None: it was stopped once they had
/// come) and its standard error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    pub bytes: Vec<u8>,
    pub code: Option<i32>,
    pub stderr: String,
}

/// What subprocess.run(..., capture_output=True, text=True) gave back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// A program running beside this one (`System::beside`).
pub trait Beside: Send {
    /// A line on its standard input. Nothing happens when it has ended.
    fn tell(&mut self, line: &str);
    /// Whether it still runs.
    fn runs(&mut self) -> bool;
    /// Closes its standard input and waits until it has ended.
    fn end(&mut self);
}

/// No program reads this one's standard input, through which the rest of a two-part plan comes: it has its own (`run`'s `stdin`) or
/// /dev/null.
pub trait System {
    /// subprocess.run(argv, input=stdin, capture_output=True, text=True)
    fn run(&mut self, argv: &[String], stdin: Option<&str>) -> R<Output>;
    /// Several jobs at the same time, each a list of programs run one after the other (the next only when the one before it
    /// exited 0); waits for every job. Each job's outputs and time.
    fn together(&mut self, jobs: &[Vec<Vec<String>>]) -> R<Vec<Job>>;
    /// A program whose standard output is followed line by line: `line` gets each as it comes, and None each time `quiet_ms`
    /// went by without one (when given, YGG-280); what it gives back is printed there and then (as out() prints). Then its exit
    /// code and standard error. It runs in English, whatever the session's language: its lines are read.
    fn stream(
        &mut self,
        argv: &[String],
        quiet_ms: Option<u64>,
        line: &mut dyn FnMut(Option<&str>) -> R<Option<String>>,
    ) -> R<(i32, String)>;
    /// Starts a program that runs beside this one: it prints where this one prints, and it has to end when its standard input
    /// closes (which it also does when this program is killed).
    fn beside(&mut self, argv: &[String]) -> R<Box<dyn Beside>>;
    fn sleep_ms(&mut self, ms: u64);
    /// From now on this program (its thread) runs at the lowest priority: nice 19 and the idle I/O class.
    fn lower_priority(&mut self);
    /// From now on this program (its thread, and every thread and program it starts) has a mount namespace of its own, each
    /// mount in it a slave of the live system's: what the live system mounts still comes in, nothing mounted here goes out.
    fn own_mounts(&mut self) -> std::io::Result<()>;
    /// Whether a partition's device node is ready: a block device whose number is the kernel's for that partition (in
    /// /sys/class/block), not a stale node udev has yet to replace.
    fn node_ready(&mut self, node: &str) -> bool;
    /// The clock the install is timed with (timing.rs).
    fn clock(&mut self) -> Clock;
    /// os.urandom(n)
    fn random(&mut self, n: usize) -> Vec<u8>;
    /// Whether pwd.getpwnam(login) finds an account.
    fn account_exists(&mut self, login: &str) -> bool;
    /// The free bytes on the FAT file system on a partition (esp.rs), None when it cannot be read: for the check of an EFI
    /// partition kept as it is.
    fn fat_free(&mut self, dev: &str) -> Option<i128>;
    /// Whether the file at `path` is on the FAT file system on a partition (esp.rs), None when it cannot be read.
    fn fat_holds(&mut self, dev: &str, path: &str) -> Option<bool>;
    /// Whether something has the disk or a part of it open for itself (a mount, an LVM, a RAID, an opened encrypted partition), so that
    /// its partition table cannot be changed. Nothing is written for the look.
    fn held(&mut self, disk: &str) -> bool;
    /// The first `n` bytes a program writes on its standard output, and no more: once they have come it is stopped (a file
    /// of gigabytes is never read whole). For ntfs.rs's look at the start of Windows' hibernation file and journal.
    fn first_bytes(&mut self, argv: &[String], n: usize) -> R<Head>;
    fn euid(&mut self) -> u32;
    /// print(line, flush=True)
    fn out(&mut self, line: &str) -> R<()>;
    /// A line on standard error (where the script's tracebacks went).
    fn err(&mut self, line: &str);
}

/// The computer itself.
pub struct Real;

/// Whether this system's account database (pwd.getpwnam: /etc/passwd and the other sources NSS asks) has an account of
/// that name. On the live medium these are the image's accounts and the live one; the installer window asks the same.
pub fn account_exists(login: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(login) else {
        return false;
    };
    // getpwnam's record is not kept: only whether there is one
    unsafe { !libc::getpwnam(name.as_ptr()).is_null() }
}

/// A program as Python started it: an argument with a NUL in it is a ValueError before anything runs.
fn command(argv: &[String]) -> R<Command> {
    if argv.iter().any(|a| a.contains('\0')) {
        return Err(Fail::Crash("embedded null byte".into()));
    }
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]);
    Ok(c)
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| -status.signal().unwrap_or(1))
}

/// A line on standard output (`out`), flushed. Standard output is the installer window's pipe; when the window is gone (killed
/// during the disk part) a write fails with EPIPE (Rust ignores SIGPIPE, so the program is not killed by it). That must not stop
/// the install half way without its cleanup (YGG-298): the first failure is noted, `gone` is set, and from then on every line
/// goes to `fallback` (the journal) instead, so the install finishes or stops as it would have, unmounting the new system.
pub fn say_line(out: &mut dyn Write, line: &str, gone: &std::sync::atomic::AtomicBool, fallback: &mut dyn FnMut(&str)) {
    use std::sync::atomic::Ordering;
    if !gone.load(Ordering::SeqCst) {
        match writeln!(out, "{line}").and_then(|_| out.flush()) {
            Ok(()) => return,
            Err(e) => {
                gone.store(true, Ordering::SeqCst);
                fallback(&format!(
                    "WARN standard output could not be written ({e}): the installer window has gone; the install goes on, its lines here"
                ));
            }
        }
    }
    fallback(line);
}

/// A line in the journal (syslog, which journald reads), under the program's name: where the install's lines go once the
/// window is gone. Nothing happens where there is no journal.
fn journal(line: &str) {
    static OPENED: std::sync::Once = std::sync::Once::new();
    OPENED.call_once(|| unsafe { libc::openlog(c"yggdrasil-install-system".as_ptr(), libc::LOG_PID, libc::LOG_USER) });
    let Ok(text) = std::ffi::CString::new(line.replace('\0', " ")) else { return };
    unsafe { libc::syslog(libc::LOG_NOTICE, c"%s".as_ptr(), text.as_ptr()) };
}

/// Whether a pipe has something to read, or has ended, within `ms` milliseconds.
fn readable(pipe: &impl std::os::fd::AsRawFd, ms: u64) -> bool {
    let mut fd = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    match unsafe { libc::poll(&mut fd, 1, ms as libc::c_int) } {
        0 => false,
        n if n > 0 => true,
        // an error the read will meet too
        _ => std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted,
    }
}

/// One program, its output captured: `stdin` its text, or nothing to read.
fn run_one(argv: &[String], stdin: Option<&str>) -> R<Output> {
    let mut c = command(argv)?;
    let input = if stdin.is_some() { Stdio::piped() } else { Stdio::null() };
    c.stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| oserror(&e, &argv[0]))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let text = text.to_string();
        // from a thread, so a program that writes a lot before it reads cannot block us both; one that never reads is fine
        std::thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let out = child.wait_with_output().map_err(|e| oserror(&e, &argv[0]))?;
    let stdout = universal(&decode(&out.stdout)?);
    let stderr = universal(&decode(&out.stderr)?);
    Ok(Output { code: exit_code(out.status), stdout, stderr })
}

struct Running {
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
}

impl Beside for Running {
    fn tell(&mut self, line: &str) {
        if let Some(input) = &mut self.input {
            let _ = writeln!(input, "{line}");
        }
    }

    fn runs(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn end(&mut self) {
        self.input = None;
        let _ = self.child.wait();
    }
}

impl System for Real {
    fn run(&mut self, argv: &[String], stdin: Option<&str>) -> R<Output> {
        run_one(argv, stdin)
    }

    fn together(&mut self, jobs: &[Vec<Vec<String>>]) -> R<Vec<Job>> {
        let threads: Vec<_> = jobs
            .iter()
            .cloned()
            .map(|job| {
                std::thread::spawn(move || -> R<Job> {
                    let from = std::time::Instant::now();
                    let mut outputs = vec![];
                    for argv in &job {
                        let r = run_one(argv, None)?;
                        let failed = r.code != 0;
                        outputs.push(r);
                        if failed {
                            break;
                        }
                    }
                    Ok(Job { outputs, ms: from.elapsed().as_millis() as u64 })
                })
            })
            .collect();
        // every job is waited for, also after one has failed
        let done: Vec<R<Job>> =
            threads.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(Fail::Crash("a program could not be followed".into())))).collect();
        done.into_iter().collect()
    }

    fn stream(
        &mut self,
        argv: &[String],
        quiet_ms: Option<u64>,
        line: &mut dyn FnMut(Option<&str>) -> R<Option<String>>,
    ) -> R<(i32, String)> {
        let mut c = command(argv)?;
        c.env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| oserror(&e, &argv[0]))?;
        let mut err_pipe = child.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let mut b = vec![];
            let _ = err_pipe.read_to_end(&mut b);
            b
        });
        let mut out = BufReader::new(child.stdout.take().unwrap());
        // lines as a text file in universal-newline mode gives them: ending at \n, \r\n or a lone \r
        let mut buf = vec![];
        let mut follow = || -> R<()> {
            loop {
                if let Some(ms) = quiet_ms {
                    while out.buffer().is_empty() && !readable(out.get_ref(), ms) {
                        if let Some(said) = line(None)? {
                            self.out(&said)?;
                        }
                    }
                }
                let mut byte = [0u8; 1];
                let n = out.read(&mut byte).map_err(|e| oserror(&e, &argv[0]))?;
                let end = n == 0;
                if !end {
                    match byte[0] {
                        b'\n' => {}
                        b'\r' => {
                            if out.fill_buf().map(|b| b.first() == Some(&b'\n')).unwrap_or(false) {
                                out.consume(1);
                            }
                        }
                        b => {
                            buf.push(b);
                            continue;
                        }
                    }
                    buf.push(b'\n');
                }
                if !buf.is_empty() {
                    if let Some(said) = line(Some(&decode(&buf)?))? {
                        self.out(&said)?;
                    }
                    buf.clear();
                }
                if end {
                    return Ok(());
                }
            }
        };
        if let Err(e) = follow() {
            // stopped part way: the program is not left running (an unsquashfs still writing into the new system would keep
            // it from being unmounted, YGG-298)
            let _ = child.kill();
            let _ = child.wait();
            let _ = errors.join();
            return Err(e);
        }
        let err = universal(&decode(&errors.join().unwrap_or_default())?);
        let status = child.wait().map_err(|e| oserror(&e, &argv[0]))?;
        Ok((exit_code(status), err))
    }

    fn beside(&mut self, argv: &[String]) -> R<Box<dyn Beside>> {
        let mut child = command(argv)?.stdin(Stdio::piped()).spawn().map_err(|e| oserror(&e, &argv[0]))?;
        let input = child.stdin.take();
        Ok(Box::new(Running { child, input }))
    }

    fn sleep_ms(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }

    fn lower_priority(&mut self) {
        // IOPRIO_WHO_PROCESS (this thread), IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT; both may fail, nothing depends on them
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, 0, 19);
            libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
        }
    }

    fn own_mounts(&mut self) -> std::io::Result<()> {
        // unshare moves this thread only; a thread started earlier (the one reading the rest of a two-part plan) mounts and
        // starts nothing. Right after it, before anything is mounted, every mount is made a slave: a shared one would otherwise
        // stay a peer of the live system's and carry this namespace's mounts back to it.
        if unsafe { libc::unshare(libc::CLONE_NEWNS) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let flags = libc::MS_REC | libc::MS_SLAVE;
        if unsafe { libc::mount(std::ptr::null(), c"/".as_ptr(), std::ptr::null(), flags, std::ptr::null()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn node_ready(&mut self, node: &str) -> bool {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let Ok(m) = std::fs::metadata(node) else { return false };
        let name = node.rsplit('/').next().unwrap_or("");
        let kernel = std::fs::read_to_string(format!("/sys/class/block/{name}/dev")).unwrap_or_default();
        let Some((major, minor)) = kernel.trim().split_once(':') else { return false };
        let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) else { return false };
        m.file_type().is_block_device() && m.rdev() == libc::makedev(major, minor)
    }

    fn clock(&mut self) -> Clock {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = *START.get_or_init(std::time::Instant::now);
        std::sync::Arc::new(move || start.elapsed().as_millis() as u64)
    }

    fn random(&mut self, n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        let mut got = 0;
        while got < n {
            let r = unsafe { libc::getrandom(b[got..].as_mut_ptr().cast(), n - got, 0) };
            if r > 0 {
                got += r as usize;
            } else if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                // never a key file of zeros
                panic!("no random bytes: {}", std::io::Error::last_os_error());
            }
        }
        b
    }

    fn account_exists(&mut self, login: &str) -> bool {
        account_exists(login)
    }

    fn fat_free(&mut self, dev: &str) -> Option<i128> {
        crate::esp::read_free(dev)
    }

    fn fat_holds(&mut self, dev: &str, path: &str) -> Option<bool> {
        crate::esp::read_holds(dev, path)
    }

    fn held(&mut self, disk: &str) -> bool {
        // the kernel gives a whole disk to one opener alone only while nobody has one of its partitions so
        use std::os::unix::fs::OpenOptionsExt;
        let alone = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_EXCL).open(disk);
        alone.is_err_and(|e| e.raw_os_error() == Some(libc::EBUSY))
    }

    fn first_bytes(&mut self, argv: &[String], n: usize) -> R<Head> {
        let mut c = command(argv)?;
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| oserror(&e, &argv[0]))?;
        let mut err_pipe = child.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let mut b = vec![];
            let _ = err_pipe.read_to_end(&mut b);
            b
        });
        let mut out = child.stdout.take().unwrap();
        let mut bytes = vec![0u8; n];
        let mut got = 0;
        while got < n {
            match out.read(&mut bytes[got..]) {
                Ok(0) => break,
                Ok(k) => got += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(oserror(&e, &argv[0])),
            }
        }
        bytes.truncate(got);
        // enough: the rest is not read, the program stopped (its output closed first, so it cannot wait on a full pipe)
        let stopped = got == n;
        drop(out);
        if stopped {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|e| oserror(&e, &argv[0]))?;
        let stderr = universal(&decode(&errors.join().unwrap_or_default())?);
        Ok(Head { bytes, code: if stopped { None } else { Some(exit_code(status)) }, stderr })
    }

    fn euid(&mut self) -> u32 {
        unsafe { libc::geteuid() }
    }

    fn out(&mut self, line: &str) -> R<()> {
        static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        say_line(&mut std::io::stdout().lock(), line, &GONE, &mut journal);
        Ok(())
    }

    fn err(&mut self, line: &str) {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whether_a_program_beside_this_one_still_runs() {
        let mut cat = Real.beside(&["cat".to_string()]).unwrap();
        assert!(cat.runs());
        cat.end();
        assert!(!cat.runs());
        // one that ends by itself, its input still open
        let mut short = Real.beside(&["true".to_string()]).unwrap();
        while short.runs() {
            Real.sleep_ms(5);
        }
        short.end();
    }

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// Harmless programs only: the jobs run side by side, each stops at its first failure, and none reads this one's input.
    #[test]
    fn jobs_together() {
        let from = std::time::Instant::now();
        let done = Real
            .together(&[
                vec![argv(&["sleep", "0.4"]), argv(&["sh", "-c", "echo one"])],
                vec![argv(&["sleep", "0.4"]), argv(&["false"]), argv(&["sh", "-c", "echo never"])],
                vec![argv(&["cat"])],
            ])
            .unwrap();
        assert!(from.elapsed() < std::time::Duration::from_millis(750), "side by side: {:?}", from.elapsed());
        assert_eq!(done[0].outputs.iter().map(|o| o.code).collect::<Vec<_>>(), [0, 0]);
        assert_eq!(done[0].outputs[1].stdout, "one\n");
        assert_eq!(done[1].outputs.iter().map(|o| o.code).collect::<Vec<_>>(), [0, 1], "stopped at the failure");
        assert_eq!(done[2].outputs[0], Output { code: 0, stdout: String::new(), stderr: String::new() }, "stdin is /dev/null");
        assert!(done[0].ms >= 400);
    }

    /// The rest of a two-part plan, with the password, comes through this program's standard input while programs run: one that reads
    /// gets nothing, and the plan arrives whole. (The test runs itself, to have an input of its own.)
    #[test]
    fn no_program_reads_the_plan() {
        const PLAN: &str = "{\"password\": \"made up\"}\n";
        const INSIDE: &str = "YGGDRASIL_TEST_PLAN_ON_STDIN";
        if std::env::var_os(INSIDE).is_some() {
            let cat = argv(&["cat"]);
            let ran = Real.run(&cat, None).unwrap();
            let mut lines = vec![];
            let followed = Real.stream(&cat, Some(50), &mut |l| {
                lines.extend(l.map(str::to_string));
                Ok(None)
            });
            assert_eq!((ran.code, ran.stdout.as_str()), (0, ""), "run");
            assert_eq!((followed.unwrap(), lines), ((0, String::new()), vec![]), "stream");
            assert_eq!(Real.run(&cat, Some("its own")).unwrap().stdout, "its own");
            let mut plan = String::new();
            std::io::stdin().read_line(&mut plan).unwrap();
            assert_eq!(plan, PLAN);
            return;
        }
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "sys::tests::no_program_reads_the_plan"]).env(INSIDE, "1");
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(PLAN.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    }

    /// YGG-298: the window's end of standard output closed. A write that fails is not an error of the install: the first
    /// failure is noted, and that line and every later one go to the fallback (the journal), never to the closed pipe again.
    #[test]
    fn a_closed_standard_output_is_not_fatal() {
        struct Closed(usize);
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                self.0 += 1;
                Err(std::io::Error::from_raw_os_error(libc::EPIPE))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let gone = std::sync::atomic::AtomicBool::new(false);
        let mut fallback = vec![];
        let mut open = vec![];
        say_line(&mut open, "STEP 1 10 0 Checking your computer", &gone, &mut |l| fallback.push(l.to_string()));
        assert_eq!(open, b"STEP 1 10 0 Checking your computer\n");
        assert!(fallback.is_empty());
        let mut closed = Closed(0);
        for line in ["INFO copied 40%", "ERROR stopped", "INFO unmounted"] {
            say_line(&mut closed, line, &gone, &mut |l| fallback.push(l.to_string()));
        }
        assert_eq!(closed.0, 1, "the closed pipe is tried once");
        assert!(fallback[0].starts_with("WARN standard output could not be written (Broken pipe"), "{fallback:?}");
        assert_eq!(fallback[1..], ["INFO copied 40%", "ERROR stopped", "INFO unmounted"]);
    }

    /// YGG-298: a followed program (unsquashfs) whose lines can no longer be handled is stopped, not left running: a stand-in
    /// that says a line and then would run for a minute is gone, and waited for, when stream returns.
    #[test]
    fn a_followed_program_is_not_left_running_when_its_lines_fail() {
        let dir = std::env::temp_dir().join(format!("install-system-stream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let script = format!("echo $$ > '{}'; echo 10; exec sleep 60", pid_file.display());
        let from = std::time::Instant::now();
        let r = Real.stream(&argv(&["sh", "-c", &script]), None, &mut |_| Err(Fail::Crash("[Errno 32] Broken pipe".into())));
        assert!(matches!(r, Err(Fail::Crash(_))));
        assert!(from.elapsed() < std::time::Duration::from_secs(10), "{:?}", from.elapsed());
        let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "the program is gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// YGG-301: the same for one that prints nothing at all, as a copy from a slow stick: who follows it is asked meanwhile, and
    /// the program is gone soon after they gave up.
    #[test]
    fn a_silent_program_is_ended_when_nobody_waits_for_it_any_more() {
        let (from, mut asked) = (std::time::Instant::now(), 0);
        let r = Real.stream(&argv(&["sleep", "60"]), Some(100), &mut |line| {
            assert!(line.is_none());
            asked += 1;
            if asked < 3 {
                return Ok(None);
            }
            Err(Fail::Stop("closed".into()))
        });
        assert!(matches!(r, Err(Fail::Stop(_))) && asked == 3);
        assert!(from.elapsed() < std::time::Duration::from_secs(5), "{:?}", from.elapsed());
    }

    /// YGG-280: a followed program that prints nothing for a while: its silences are told, its lines come whole and in order (one
    /// it had not ended is waited for), with its exit code and standard error, and it runs in English.
    #[test]
    fn a_followed_programs_silences_are_told() {
        let script = "echo \"one $LC_ALL\"; sleep 0.5; printf 'half a '; sleep 0.3; echo line; echo oops >&2; exit 3";
        let mut heard: Vec<Option<String>> = vec![];
        let r = Real.stream(&argv(&["sh", "-c", script]), Some(100), &mut |l| {
            heard.push(l.map(str::to_string));
            Ok(None)
        });
        assert_eq!(r.unwrap(), (3, "oops\n".to_string()));
        let lines: Vec<&str> = heard.iter().flatten().map(String::as_str).collect();
        assert_eq!(lines, ["one C.UTF-8\n", "half a line\n"]);
        let quiet = heard.iter().skip_while(|h| h.is_none()).skip(1).take_while(|h| h.is_none()).count();
        // 8 on an idle computer; a busy one may be late, but it never asks without waiting
        assert!((2..=40).contains(&quiet), "0.8 s of silence, told every 0.1 s: {heard:?}");
    }

    /// Harmless programs only: the first bytes of a long output and the program stopped, or all of a short one with its exit
    /// code and standard error.
    #[test]
    fn the_first_bytes_of_a_program_and_no_more() {
        let from = std::time::Instant::now();
        let head = Real.first_bytes(&argv(&["yes", "abc"]), 4096).unwrap();
        assert_eq!(head.bytes.len(), 4096);
        assert!(head.bytes.starts_with(b"abc\nabc\n"));
        assert_eq!(head.code, None, "stopped once they came");
        assert!(from.elapsed() < std::time::Duration::from_secs(5));
        let short = Real.first_bytes(&argv(&["sh", "-c", "printf HIBR; echo oops >&2; exit 3"]), 4096).unwrap();
        assert_eq!(short, Head { bytes: b"HIBR".to_vec(), code: Some(3), stderr: "oops\n".into() });
        let nothing = Real.first_bytes(&argv(&["cat"]), 16).unwrap();
        assert_eq!((nothing.bytes.len(), nothing.code), (0, Some(0)), "stdin is /dev/null");
    }

    /// Lines reach a program beside this one, and `end` closes its input and waits for it.
    #[test]
    fn a_program_beside_this_one() {
        let file = std::env::temp_dir().join(format!("install-system-beside-{}", std::process::id()));
        let mut running =
            Real.beside(&argv(&["sh", "-c", "cat > \"$1\"; sleep 0.2; echo ended >> \"$1\"", "sh", file.to_str().unwrap()])).unwrap();
        running.tell("one");
        running.tell("two");
        running.end();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\nended\n");
        // one that has ended already: a line for it is no reason to stop
        let mut gone = Real.beside(&argv(&["true"])).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        gone.tell("nobody reads this");
        gone.end();
        std::fs::remove_file(&file).unwrap();
        assert!(Real.beside(&argv(&["/nonexistent/program"])).is_err());
    }
}
