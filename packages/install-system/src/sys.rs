//! What the program asks of the computer besides files: running programs (as subprocess.run with captured text output did),
//! following unsquashfs's progress, sleeping, random bytes, the account database, a FAT's free space, who it runs as, and its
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

pub trait System {
    /// subprocess.run(argv, input=stdin, capture_output=True, text=True): without `stdin` the program shares this one's (read
    /// to its end by then).
    fn run(&mut self, argv: &[String], stdin: Option<&str>) -> R<Output>;
    /// Several jobs at the same time, each a list of programs run one after the other (the next only when the one before it
    /// exited 0); waits for every job. The programs read nothing (standard input is /dev/null). Each job's outputs and time.
    fn together(&mut self, jobs: &[Vec<Vec<String>>]) -> R<Vec<Job>>;
    /// A program whose standard output is followed line by line: `line` gets each as it comes, and what it gives back is
    /// printed there and then (as out() prints); then its exit code and standard error.
    fn stream(&mut self, argv: &[String], line: &mut dyn FnMut(&str) -> R<Option<String>>) -> R<(i32, String)>;
    fn sleep_ms(&mut self, ms: u64);
    /// From now on this program (its thread) runs at the lowest priority: nice 19 and the idle I/O class.
    fn lower_priority(&mut self);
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
    /// The first `n` bytes a program writes on its standard output, and no more: once they have come it is stopped (a file
    /// of gigabytes is never read whole). It reads nothing (standard input is /dev/null). For ntfs.rs's look at the start of
    /// Windows' hibernation file and journal.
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

/// One program, its output captured: `stdin` its text, or (None) this program's own standard input when `share`, else
/// /dev/null.
fn run_one(argv: &[String], stdin: Option<&str>, share: bool) -> R<Output> {
    let mut c = command(argv)?;
    let input = match stdin {
        Some(_) => Stdio::piped(),
        None if share => Stdio::inherit(),
        None => Stdio::null(),
    };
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

impl System for Real {
    fn run(&mut self, argv: &[String], stdin: Option<&str>) -> R<Output> {
        run_one(argv, stdin, true)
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
                        let r = run_one(argv, None, false)?;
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

    fn stream(&mut self, argv: &[String], line: &mut dyn FnMut(&str) -> R<Option<String>>) -> R<(i32, String)> {
        let mut c = command(argv)?;
        c.stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(Stdio::piped());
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
        loop {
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
                if let Some(said) = line(&decode(&buf)?)? {
                    self.out(&said)?;
                }
                buf.clear();
            }
            if end {
                break;
            }
        }
        let err = universal(&decode(&errors.join().unwrap_or_default())?);
        let status = child.wait().map_err(|e| oserror(&e, &argv[0]))?;
        Ok((exit_code(status), err))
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
        let mut o = std::io::stdout().lock();
        writeln!(o, "{line}").and_then(|_| o.flush()).map_err(|e| {
            Fail::Crash(match e.raw_os_error() {
                Some(code) => format!("[Errno {code}] {}", crate::py::strerror(code)),
                None => e.to_string(),
            })
        })
    }

    fn err(&mut self, line: &str) {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
