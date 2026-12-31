//! `pkg-root --serve`: one password for every install for a while (YGG-95; my wish of 2026-11-20, a window of 15 to 30
//! minutes; polkit alone keeps a password about five). Agora starts it once through pkexec and keeps it as its child, with
//! its standard input and output as the only way in and out; nothing else can reach it.
//!
//! - A request is one pkg-root command line, exactly as `pkexec pkg-root ARGS...` would get it: `R N\n` and N bytes, the
//!   arguments each ended by a zero byte. Each is run as a fresh `pkg-root ARGS...` (this program, as root), so every rule
//!   of the one-shot helper holds as it is: only pacman and the component's setup, the cancel file, the clean-up.
//! - What it prints comes back as `O N\n` and N bytes (standard output and error together, in order), then `X CODE\n`.
//! - It answers one request at a time, ends 15 minutes after the last one finished, 30 minutes after it started whatever
//!   happens, and at once when Agora closes its input (Agora ended).
//! - It says `READY\n` first, so Agora knows the password was given (pkexec's own refusal ends it before that).

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How long it waits for the next request after one finished.
pub const IDLE: Duration = Duration::from_secs(15 * 60);
/// How long it lives at most.
pub const AT_MOST: Duration = Duration::from_secs(30 * 60);
/// The largest request (a pkg-root command line): yay's -U with many package files stays far below it.
const MAX_REQUEST: usize = 1 << 20;

/// The serve loop: requests from `input`, answers to `output`; each request runs `exe` with its arguments. Returns when the
/// input ends, nothing came for `idle` after the last answer, or `at_most` has passed since the start.
pub fn serve(exe: &Path, input: impl Read + Send + 'static, mut output: impl Write, idle: Duration, at_most: Duration) -> i32 {
    let started = Instant::now();
    let (tx, rx) = channel::<Option<Vec<OsString>>>();
    // the input is read on a thread of its own, so the timers run while nothing comes
    std::thread::spawn(move || {
        let mut r = BufReader::new(input);
        let mut line = String::new();
        loop {
            line.clear();
            let request = match r.read_line(&mut line) {
                Ok(n) if n > 0 => line.strip_prefix("R ").and_then(|n| n.trim().parse::<usize>().ok()).filter(|n| *n <= MAX_REQUEST),
                _ => None,
            };
            let Some(n) = request else {
                let _ = tx.send(None);
                return;
            };
            let mut body = vec![0u8; n];
            if r.read_exact(&mut body).is_err() {
                let _ = tx.send(None);
                return;
            }
            let mut parts: Vec<&[u8]> = body.split(|b| *b == 0).collect();
            parts.pop();
            if tx.send(Some(parts.into_iter().map(|p| OsString::from_vec(p.to_vec())).collect())).is_err() {
                return;
            }
        }
    });
    if output.write_all(b"READY\n").and_then(|()| output.flush()).is_err() {
        return 1;
    }
    let mut last = Instant::now();
    loop {
        let left = idle.saturating_sub(last.elapsed()).min(at_most.saturating_sub(started.elapsed()));
        if left.is_zero() {
            return 0;
        }
        let args = match rx.recv_timeout(left) {
            Ok(Some(a)) => a,
            Ok(None) | Err(RecvTimeoutError::Disconnected) => return 0,
            Err(RecvTimeoutError::Timeout) => return 0,
        };
        let code = if args.is_empty() || args[0] == "--serve" { 2 } else { run_one(exe, &args, &mut output) };
        if output.write_all(format!("X {code}\n").as_bytes()).and_then(|()| output.flush()).is_err() {
            return 1;
        }
        last = Instant::now();
    }
}

/// One request: `exe ARGS...` with its output relayed as `O` frames; its exit code.
fn run_one(exe: &Path, args: &[OsString], output: &mut impl Write) -> i32 {
    let Ok((reader, writer)) = std::io::pipe() else { return 1 };
    let Ok(writer2) = writer.try_clone() else { return 1 };
    let child = Command::new(exe).args(args).stdin(Stdio::null()).stdout(writer).stderr(writer2).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(_) => return 127,
    };
    let mut r = reader;
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let _ = output.write_all(format!("O {n}\n").as_bytes());
                let _ = output.write_all(&buf[..n]);
                let _ = output.flush();
            }
        }
    }
    match child.wait() {
        Ok(s) => crate::sudo::exit_code(s),
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn request(args: &[&str]) -> Vec<u8> {
        let body: Vec<u8> = args.iter().flat_map(|a| a.bytes().chain([0u8])).collect();
        let mut r = format!("R {}\n", body.len()).into_bytes();
        r.extend(body);
        r
    }

    /// The stand-in below, in a folder of its own that is deleted when this is dropped.
    struct StandIn(std::path::PathBuf);

    impl std::ops::Deref for StandIn {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    /// A stand-in for pkg-root: prints its arguments and exits with the number in its last one.
    fn stand_in(tag: &str) -> StandIn {
        let d = std::env::temp_dir().join(format!("agora-serve-test-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let text = d.join("stand-in.txt");
        std::fs::write(&text, "#!/bin/sh\necho \"ran: $*\"\necho \"to stderr\" >&2\nfor a; do last=$a; done\nexit \"$last\"\n").unwrap();
        let p = d.join("stand-in");
        // written by another program, so no thread here holds it open for writing (ETXTBSY when it is run)
        assert!(Command::new("install").args(["-m", "755"]).arg(&text).arg(&p).status().unwrap().success());
        StandIn(p)
    }

    #[test]
    fn each_request_runs_once_and_its_output_and_code_come_back_in_frames() {
        let mut input = request(&["/run/user/1000/agora/x.cancel", "pacman", "-S", "3"]);
        input.extend(request(&["c", "pacman", "-D", "0"]));
        input.extend(request(&["--serve"]));
        let mut out = Vec::new();
        let code = serve(&stand_in("frames"), Cursor::new(input), &mut out, IDLE, AT_MOST);
        assert_eq!(code, 0, "the input ended: it ends");
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("READY\n"), "{text}");
        assert!(text.contains("ran: /run/user/1000/agora/x.cancel pacman -S 3"), "{text}");
        assert!(text.contains("to stderr"), "both streams: {text}");
        let codes: Vec<&str> = text.lines().filter(|l| l.starts_with("X ")).collect();
        assert_eq!(codes, ["X 3", "X 0", "X 2"], "a request to serve again is refused: {text}");
    }

    #[test]
    fn it_ends_when_nothing_comes_or_its_time_is_up() {
        // a reader that never ends and never sends: only the timers end it
        struct Silent;
        impl Read for Silent {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_secs(3600));
                Ok(0)
            }
        }
        let t = Instant::now();
        assert_eq!(serve(&stand_in("timers"), Silent, &mut Vec::new(), Duration::from_millis(200), AT_MOST), 0);
        assert!(t.elapsed() < Duration::from_secs(2), "idle: {:?}", t.elapsed());
        let t = Instant::now();
        assert_eq!(serve(&stand_in("timers"), Silent, &mut Vec::new(), IDLE, Duration::from_millis(200)), 0);
        assert!(t.elapsed() < Duration::from_secs(2), "at most: {:?}", t.elapsed());
        // a broken request ends it too
        let mut out = Vec::new();
        assert_eq!(serve(&stand_in("timers"), Cursor::new(b"R 99999999999\n".to_vec()), &mut out, IDLE, AT_MOST), 0);
        assert_eq!(String::from_utf8_lossy(&out), "READY\n");
    }
}
