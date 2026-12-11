//! The link to Sarina's host: one thread that connects, says hello and writes the app's lines, and a reader thread per
//! connection that hands every line from the host to the window and wakes it then. Nothing else wakes the window: while the
//! host says nothing, nothing is drawn.
//!
//! When the host is not there (Sarina is not installed or not running), the window is told once and the link waits: it
//! tries again after 2 seconds, then 4, 8 and so on up to a minute between tries, without waking the window, and at
//! once when "Try again" is pressed. A host that speaks another major version, or is not Sarina's app host, is not tried
//! again until then. A host that turns the window away before its hello (`{"closing": ...}`: too many windows, or this
//! window was started by one of Sarina's own runs) is tried again as a missing one. A link that was up for a while and
//! drops is tried again at once, then as above; one that drops soon after it came up waits as above.
//!
//! Before anything is written to the socket, the process at its other end must run as this account (SO_PEERCRED); a
//! socket served by another account is refused. A write the host does not take within `proto::LINE_TIME` ends the
//! connection (the host would close it then).
//!
//! A line is read in pieces and held only up to `proto::MAX_LINE`; a longer one ends the connection at once
//! (`Down::Overlong`), is not cut and read on, and costs no more memory than the cap. The link is made again at once,
//! and the window then follows events from past the line it could not take (model.rs).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::proto::{self, Incoming};

/// Why there is no link.
#[derive(Clone, Debug, PartialEq)]
pub enum Down {
    /// no host answers at the socket (no socket, or nothing listening)
    Missing,
    /// the host speaks a protocol this app does not, or what answers is not Sarina's app host: why
    Refused(String),
    /// the host turned this window away before its hello (`{"closing": ...}`): its reason
    Turned(String),
    /// the socket is not this account's (its folder, or the process serving it): why. Nothing was sent to it.
    Unsafe(String),
    /// the link was up and dropped, or the host let it go: why
    Lost(String),
    /// the host sent a line longer than `proto::MAX_LINE` (only an event can be, until Sarina's SAR-182 bounds them): the
    /// line was not read, the link is made again at once and the window goes on past it
    Overlong,
}

/// What the link hands the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Inbound {
    /// the hello was exchanged: the host's protocol, the sequence numbers its ring holds, and the ops it answers
    Up {
        protocol: String,
        first_seq: i64,
        last_seq: i64,
        ops: Vec<String>,
    },
    Line(Incoming),
    Down(Down),
}

enum Cmd {
    Send(String),
    Retry,
    /// the reader of connection `n` saw it end: why, and whether its hello had come
    Ended(u64, Down, bool),
    Quit,
}

/// The app's end of the link.
pub struct Client {
    cmd: Sender<Cmd>,
    pub rx: Receiver<Inbound>,
}

impl Client {
    /// Sends one request line (dropped while there is no link: the state asks again when it comes back).
    pub fn send(&self, line: String) {
        let _ = self.cmd.send(Cmd::Send(line));
    }

    /// Tries to connect now, whatever the wait.
    pub fn retry(&self) {
        let _ = self.cmd.send(Cmd::Retry);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Quit);
    }
}

/// The first wait after a failed try, and the longest.
const FIRST_WAIT: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// After a refusal only "Try again" tries again (or a day later).
const REFUSED_WAIT: Duration = Duration::from_secs(86_400);
/// How long a link must have been up for a drop to be tried again at once.
const STEADY: Duration = Duration::from_secs(10);
/// How long the host has for its hello.
const HELLO_TIME: Duration = Duration::from_secs(10);

/// Starts the link to the socket at `path`; `wake` is called after each thing handed to the window.
pub fn start(path: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> Client {
    let (cmd_tx, cmd_rx) = channel();
    let (in_tx, in_rx) = channel();
    let back = cmd_tx.clone();
    let _ = std::thread::Builder::new().name("sarina-link".into()).spawn(move || link(path, cmd_rx, back, in_tx, wake));
    Client { cmd: cmd_tx, rx: in_rx }
}

fn link(path: PathBuf, cmd: Receiver<Cmd>, back: Sender<Cmd>, to_app: Sender<Inbound>, wake: Arc<dyn Fn() + Send + Sync>) {
    let hand = |x: Inbound| {
        let ok = to_app.send(x).is_ok();
        wake();
        ok
    };
    let mut wait = Duration::ZERO;
    // what the window was last told, so a failed try that changes nothing does not wake it
    let mut told: Option<Down> = None;
    let mut conn_no = 0u64;
    loop {
        // waiting before a try: a command may cut it short
        if wait > Duration::ZERO {
            match cmd.recv_timeout(wait) {
                Ok(Cmd::Retry) => wait = Duration::ZERO,
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                // lines while down are dropped; an old reader's end is old news
                Ok(Cmd::Send(_)) | Ok(Cmd::Ended(..)) => continue,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        let stream = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(_) => {
                if told != Some(Down::Missing) {
                    told = Some(Down::Missing);
                    if !hand(Inbound::Down(Down::Missing)) {
                        return;
                    }
                }
                wait = next_wait(wait);
                continue;
            }
        };
        // the host must be this account's own process, before a word is written to it
        if let Err(why) = peer_is_me(&stream) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            let down = Down::Unsafe(why);
            if told.as_ref() != Some(&down) {
                told = Some(down.clone());
                if !hand(Inbound::Down(down)) {
                    return;
                }
            }
            wait = REFUSED_WAIT;
            continue;
        }
        let since = Instant::now();
        conn_no += 1;
        let Ok(read_half) = stream.try_clone() else {
            wait = next_wait(wait);
            continue;
        };
        let mut stream = stream;
        let _ = stream.set_write_timeout(Some(proto::LINE_TIME));
        if stream.write_all(format!("{}\n", proto::hello_line()).as_bytes()).is_err() {
            wait = next_wait(wait);
            continue;
        }
        let reader_to_app = to_app.clone();
        let reader_wake = wake.clone();
        let reader_back = back.clone();
        let n = conn_no;
        let _ = std::thread::Builder::new()
            .name("sarina-reader".into())
            .spawn(move || reader(n, read_half, reader_to_app, reader_wake, reader_back));
        // the reader says when the hello came, and when the connection ends
        let end = loop {
            match cmd.recv() {
                Ok(Cmd::Send(line)) => {
                    let mut out = line.into_bytes();
                    out.push(b'\n');
                    if stream.write_all(&out).is_err() {
                        break (Down::Lost("the connection to Sarina broke".into()), true);
                    }
                }
                Ok(Cmd::Retry) => {}
                Ok(Cmd::Ended(k, why, was_up)) if k == n => break (why, was_up),
                Ok(Cmd::Ended(..)) => {}
                Ok(Cmd::Quit) | Err(_) => {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    return;
                }
            }
        };
        let _ = stream.shutdown(std::net::Shutdown::Both);
        let (why, was_up) = end;
        wait = match why {
            Down::Refused(_) | Down::Unsafe(_) => REFUSED_WAIT,
            // the host is there and well; only one line was too long, and the window goes on past it
            Down::Overlong => Duration::from_millis(200),
            // dropped after it was up a while: once more at once (one that keeps dropping at once waits as a missing one)
            _ if was_up && since.elapsed() >= STEADY => Duration::from_millis(200),
            _ => next_wait(wait),
        };
        // a host that turns the window away again for the same reason wakes nothing (a link that was up was shown up)
        if was_up || told.as_ref() != Some(&why) {
            told = Some(why.clone());
            if !hand(Inbound::Down(why)) {
                return;
            }
        }
    }
}

fn next_wait(w: Duration) -> Duration {
    if w < FIRST_WAIT {
        FIRST_WAIT
    } else {
        (w * 2).min(LONGEST_WAIT)
    }
}

/// Reads connection `n` until it ends: the hello first (a host of another major version is refused), then every line.
fn reader(n: u64, stream: UnixStream, to_app: Sender<Inbound>, wake: Arc<dyn Fn() + Send + Sync>, back: Sender<Cmd>) {
    let _ = stream.set_read_timeout(Some(HELLO_TIME));
    let mut lines = BufReader::with_capacity(64 << 10, stream);
    let mut buf = Vec::new();
    let mut hello = false;
    let why = loop {
        buf.clear();
        // a long line read before is not kept in memory while the link idles
        if buf.capacity() > 1 << 20 {
            buf = Vec::new();
        }
        match read_line(&mut lines, &mut buf) {
            Ok(0) => break Down::Lost(if hello { "Sarina closed the connection" } else { "Sarina did not answer" }.into()),
            Ok(_) => {}
            Err(ReadErr::TooLong) if hello => break Down::Overlong,
            Err(ReadErr::TooLong) => break Down::Lost("Sarina sent a line too long to read".into()),
            Err(ReadErr::Io(e)) => break Down::Lost(e),
        }
        let text = String::from_utf8_lossy(&buf);
        let line = proto::parse_line(&text);
        match line {
            Incoming::Hello { name, protocol, first_seq, last_seq, ops } if !hello => {
                if name != proto::HOST_NAME {
                    break Down::Refused("what answered at Sarina's socket is not Sarina's app interface".into());
                }
                if !proto::speaks(&protocol) {
                    break Down::Refused(format!(
                        "Sarina speaks version {protocol} of its app interface; this app speaks {}. Update the app or Sarina.",
                        proto::PROTOCOL
                    ));
                }
                hello = true;
                let _ = lines.get_ref().set_read_timeout(None);
                let _ = to_app.send(Inbound::Up { protocol, first_seq, last_seq, ops });
            }
            Incoming::Closing(why) => {
                break if hello { Down::Lost(why) } else { Down::Turned(why) };
            }
            other if hello => {
                let _ = to_app.send(Inbound::Line(other));
            }
            // anything before the hello is not the host this app knows
            _ => break Down::Refused("what answered at Sarina's socket is not Sarina's app interface".into()),
        }
        wake();
    };
    let _ = lines.get_ref().shutdown(std::net::Shutdown::Both);
    let _ = back.send(Cmd::Ended(n, why, hello));
}

/// The account the process at the other end of `stream` runs as (SO_PEERCRED).
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `len` bytes into `cred`, which lives for the call
    let r = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len)
    };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.uid)
}

/// Whether the host at the other end runs as this account; the reason when not.
fn peer_is_me(stream: &UnixStream) -> Result<(), String> {
    // SAFETY: getuid cannot fail and touches no memory
    same_account(peer_uid(stream).ok(), unsafe { libc::getuid() })
}

/// [`peer_is_me`]'s rule: the peer's account is known and is `me`.
fn same_account(peer: Option<u32>, me: u32) -> Result<(), String> {
    match peer {
        Some(u) if u == me => Ok(()),
        Some(_) => Err("Sarina's socket is served by another account; this window does not talk to it".into()),
        None => Err("the account behind Sarina's socket could not be checked; this window does not talk to it".into()),
    }
}

/// Why a line was not read.
#[derive(Debug, PartialEq)]
enum ReadErr {
    /// longer than `proto::MAX_LINE` before its newline
    TooLong,
    Io(String),
}

/// One line (without its end) of at most `proto::MAX_LINE` bytes before its newline; Ok(0) at the end of the stream.
/// Read piece by piece: `buf` never holds more than the cap, however long the line is.
fn read_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> Result<usize, ReadErr> {
    loop {
        let chunk = r.fill_buf().map_err(|e| ReadErr::Io(format!("reading from Sarina failed: {e}")))?;
        if chunk.is_empty() {
            return Ok(buf.len());
        }
        let (take, done) = match chunk.iter().position(|&c| c == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        if buf.len() + take > proto::MAX_LINE {
            return Err(ReadErr::TooLong);
        }
        buf.extend_from_slice(&chunk[..take]);
        r.consume(if done { take + 1 } else { take });
        if done {
            return Ok(buf.len() + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_to_a_minute() {
        let mut w = Duration::ZERO;
        let mut seen = vec![];
        for _ in 0..8 {
            w = next_wait(w);
            seen.push(w.as_secs());
        }
        assert_eq!(seen, [2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[test]
    fn lines_are_bounded() {
        let mut r = BufReader::new(&b"one\ntwo"[..]);
        let mut b = Vec::new();
        assert_eq!(read_line(&mut r, &mut b), Ok(4));
        assert_eq!(b, b"one");
        b.clear();
        assert_eq!(read_line(&mut r, &mut b), Ok(3));
        b.clear();
        assert_eq!(read_line(&mut r, &mut b), Ok(0));
        let long = vec![b'x'; proto::MAX_LINE + 2];
        let mut r = BufReader::new(&long[..]);
        let mut b = Vec::new();
        assert_eq!(read_line(&mut r, &mut b), Err(ReadErr::TooLong));
        assert!(b.len() <= proto::MAX_LINE, "never more than the cap is held: {}", b.len());
        // the host's longest answer (16 MiB before its newline) is read whole
        let mut most = vec![b'x'; proto::MAX_LINE];
        most.push(b'\n');
        let mut r = BufReader::new(&most[..]);
        let mut b = Vec::new();
        assert_eq!(read_line(&mut r, &mut b), Ok(proto::MAX_LINE + 1));
        assert_eq!(b.len(), proto::MAX_LINE);
    }

    #[test]
    fn only_this_accounts_host_is_talked_to() {
        assert_eq!(same_account(Some(1000), 1000), Ok(()));
        assert!(same_account(Some(0), 1000).unwrap_err().contains("another account"));
        assert!(same_account(None, 1000).is_err());
        let (a, _b) = UnixStream::pair().unwrap();
        // SAFETY: getuid cannot fail
        assert_eq!(peer_uid(&a).unwrap(), unsafe { libc::getuid() });
        assert_eq!(peer_is_me(&a), Ok(()));
    }
}
