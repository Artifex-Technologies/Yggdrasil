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
//! While the security monitor's lock is there Sarina cannot start, so the window is told that instead of a missing host or a
//! dropped link, and the link tries again every `CONTAINED_WAIT`: it is up soon after the lock is gone and Sarina runs.
//!
//! Before anything is written to the socket, the process at its other end must run as this account (SO_PEERCRED); a
//! socket served by another account is refused. A write the host does not take within `proto::LINE_TIME` ends the
//! connection (the host would close it then).
//!
//! A line is read in pieces and held only up to `proto::MAX_LINE`; a longer one ends the connection at once
//! (`Down::Overlong`), is not cut and read on, and costs no more memory than the cap. The link is made again at once,
//! and the window then follows events from past the line it could not take (model.rs).
//!
//! What the window has not taken yet is bounded too (`MAX_UNREAD_BYTES`, `MAX_UNREAD_LINES`; YGG-411): the reader waits
//! until there is room, and the host waits with it once the socket is full. Only the reader ever waits for the window: the
//! link's own thread does not, so a window that closes and a connection that ends let a waiting reader go.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::proto::{self, Incoming};

/// Why there is no link.
#[derive(Clone, Debug, PartialEq)]
pub enum Down {
    /// the security monitor has contained Sarina (its lock is there), so no host starts: the lock's reason
    Contained(String),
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
    pub rx: Inbox,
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

/// The most the window may leave unread before the reader waits, in bytes of the lines as they came: one longest line.
pub const MAX_UNREAD_BYTES: usize = proto::MAX_LINE;
/// The same in lines, for many small ones: as many events as the host keeps. A window further behind than that reads the
/// conversation again anyway (`missed`, `resync`).
pub const MAX_UNREAD_LINES: usize = 4000;

/// What was handed to the window and not taken yet.
#[derive(Default)]
struct Unread {
    lines: usize,
    bytes: usize,
    /// the connection whose lines are taken (0: none, between two of them)
    conn: u64,
    /// the window is gone: nothing is taken any more
    closed: bool,
}

/// The way to the window, bounded for the readers.
struct Outlet {
    to_app: Sender<(Inbound, usize)>,
    unread: Mutex<Unread>,
    /// the window took something, or a waiting reader has nothing to wait for any more
    changed: Condvar,
}

impl Outlet {
    fn lock(&self) -> MutexGuard<'_, Unread> {
        self.unread.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// From here on only connection `n`'s lines are taken. A reader of an earlier one that still waits gives up, so none of its
    /// lines comes after the window was told that its connection ended.
    fn only(&self, n: u64) {
        self.lock().conn = n;
        self.changed.notify_all();
    }

    /// The window is gone.
    fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    fn put(&self, mut unread: MutexGuard<'_, Unread>, x: Inbound, bytes: usize) -> bool {
        unread.lines += 1;
        unread.bytes += bytes;
        self.to_app.send((x, bytes)).is_ok()
    }

    /// Hands the window what the link itself says, without waiting; false once the window is gone.
    fn tell(&self, x: Inbound) -> bool {
        let unread = self.lock();
        !unread.closed && self.put(unread, x, 0)
    }

    /// Hands over a line of connection `n`, `bytes` long, once there is room for it; a line longer than the whole bound goes
    /// when nothing else is unread. False when it is not wanted any more: the window is gone, or connection `n` ended.
    fn line(&self, n: u64, x: Inbound, bytes: usize) -> bool {
        let full =
            |u: &mut Unread| !u.closed && u.conn == n && u.lines > 0 && (u.lines >= MAX_UNREAD_LINES || u.bytes + bytes > MAX_UNREAD_BYTES);
        let unread = self.changed.wait_while(self.lock(), full).unwrap_or_else(|e| e.into_inner());
        !unread.closed && unread.conn == n && self.put(unread, x, bytes)
    }
}

/// The window's end of what the link hands over: taking something makes room for the reader.
pub struct Inbox {
    rx: Receiver<(Inbound, usize)>,
    outlet: Arc<Outlet>,
}

impl Inbox {
    pub fn try_recv(&self) -> Result<Inbound, TryRecvError> {
        self.rx.try_recv().map(|x| self.taken(x))
    }

    pub fn recv_timeout(&self, wait: Duration) -> Result<Inbound, RecvTimeoutError> {
        self.rx.recv_timeout(wait).map(|x| self.taken(x))
    }

    fn taken(&self, (x, bytes): (Inbound, usize)) -> Inbound {
        let mut unread = self.outlet.lock();
        unread.lines -= 1;
        unread.bytes -= bytes;
        drop(unread);
        self.outlet.changed.notify_all();
        x
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.outlet.close();
    }
}

/// An empty way to the window: the link's end and the window's.
fn outlet() -> (Arc<Outlet>, Inbox) {
    let (to_app, rx) = channel();
    let outlet = Arc::new(Outlet { to_app, unread: Mutex::default(), changed: Condvar::new() });
    (outlet.clone(), Inbox { rx, outlet })
}

/// The first wait after a failed try, and the longest.
const FIRST_WAIT: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// After a refusal only "Try again" tries again (or a day later).
const REFUSED_WAIT: Duration = Duration::from_secs(86_400);
/// While Sarina is contained: a try is a look for the socket and one for the lock.
const CONTAINED_WAIT: Duration = Duration::from_secs(5);
/// How long a link must have been up for a drop to be tried again at once.
const STEADY: Duration = Duration::from_secs(10);
/// How long the host has for its hello.
const HELLO_TIME: Duration = Duration::from_secs(10);

/// Starts the link to the socket at `path`; `lock` is the security monitor's (`yggdrasil_ui::contained::lock`); `wake` is called after each thing handed to the window.
pub fn start(path: PathBuf, lock: Option<PathBuf>, wake: Arc<dyn Fn() + Send + Sync>) -> Client {
    let (cmd_tx, cmd_rx) = channel();
    let (to_app, inbox) = outlet();
    let back = cmd_tx.clone();
    let _ = std::thread::Builder::new().name("sarina-link".into()).spawn(move || link(path, lock, cmd_rx, back, to_app, wake));
    Client { cmd: cmd_tx, rx: inbox }
}

fn link(
    path: PathBuf,
    lock: Option<PathBuf>,
    cmd: Receiver<Cmd>,
    back: Sender<Cmd>,
    to_app: Arc<Outlet>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let contained = || lock.as_deref().and_then(yggdrasil_ui::contained::why).map(Down::Contained);
    let hand = |x: Inbound| {
        let ok = to_app.tell(x);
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
                // (the window shows that it connects: it is told again what comes of it)
                Ok(Cmd::Retry) => (wait, told) = (Duration::ZERO, None),
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                // lines while down are dropped; an old reader's end is old news
                Ok(Cmd::Send(_)) | Ok(Cmd::Ended(..)) => continue,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        let stream = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(_) => {
                let down = contained().unwrap_or(Down::Missing);
                wait = match (&down, &told) {
                    (Down::Contained(_), _) => CONTAINED_WAIT,
                    // released a moment ago: Sarina is about to start
                    (_, Some(Down::Contained(_))) => FIRST_WAIT,
                    _ => next_wait(wait),
                };
                if told.as_ref() != Some(&down) {
                    told = Some(down.clone());
                    if !hand(Inbound::Down(down)) {
                        return;
                    }
                }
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
        to_app.only(n);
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
                        break (Down::Lost("The connection dropped".into()), true);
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
        // a write that failed ends the connection while its reader may still wait for room
        to_app.only(0);
        let (why, was_up) = end;
        // (the monitor lays its lock first, then it stops Sarina)
        let why = match why {
            Down::Lost(_) | Down::Turned(_) | Down::Missing => contained().unwrap_or(why),
            _ => why,
        };
        wait = match why {
            Down::Contained(_) => CONTAINED_WAIT,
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
fn reader(n: u64, stream: UnixStream, to_app: Arc<Outlet>, wake: Arc<dyn Fn() + Send + Sync>, back: Sender<Cmd>) {
    let _ = stream.set_read_timeout(Some(HELLO_TIME));
    let mut lines = BufReader::with_capacity(64 << 10, stream);
    let mut buf = Vec::new();
    let mut hello = false;
    let why = loop {
        buf.clear();
        match read_line(&mut lines, &mut buf) {
            Ok(0) => break Down::Lost(if hello { "Sarina closed the connection" } else { "Sarina didn't respond" }.into()),
            Ok(_) => {}
            Err(ReadErr::TooLong) if hello => break Down::Overlong,
            Err(ReadErr::TooLong) => break Down::Lost("Sarina sent something too long to read".into()),
            Err(ReadErr::Io(e)) => break Down::Lost(e),
        }
        let text = String::from_utf8_lossy(&buf);
        let line = proto::parse_line(&text);
        drop(text);
        let bytes = buf.len();
        // a long line read is not kept in memory beside what it said while the link idles or waits for the window
        if buf.capacity() > 1 << 20 {
            buf = Vec::new();
        }
        let wanted = match line {
            Incoming::Hello { name, protocol, first_seq, last_seq, ops } if !hello => {
                if name != proto::HOST_NAME {
                    break Down::Refused("Something other than Sarina's app interface answered at Sarina's socket".into());
                }
                if !proto::speaks(&protocol) {
                    break Down::Refused(format!(
                        "Sarina uses version {protocol} of its app interface, but this app uses {}. Update the app or Sarina.",
                        proto::PROTOCOL
                    ));
                }
                hello = true;
                let _ = lines.get_ref().set_read_timeout(None);
                to_app.line(n, Inbound::Up { protocol, first_seq, last_seq, ops }, bytes)
            }
            Incoming::Closing(why) => {
                break if hello { Down::Lost(why) } else { Down::Turned(why) };
            }
            other if hello => to_app.line(n, Inbound::Line(other), bytes),
            // anything before the hello is not the host this app knows
            _ => break Down::Refused("Something other than Sarina's app interface answered at Sarina's socket".into()),
        };
        // the window is gone, or the link has ended this connection: nobody waits to hear how it ends
        if !wanted {
            return;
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
        Some(_) => Err("Sarina's socket is run by another account, so this window won't connect to it".into()),
        None => Err("Couldn't check which account runs Sarina's socket, so this window won't connect to it".into()),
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
        let chunk = r.fill_buf().map_err(|e| ReadErr::Io(format!("Couldn't read from Sarina: {e}")))?;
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

    fn said(text: &str) -> Inbound {
        Inbound::Down(Down::Lost(text.into()))
    }

    /// Hands `bytes` over for connection `n` on a thread of its own; what came of it arrives at the receiver.
    fn hand_over(to_app: &Arc<Outlet>, n: u64, text: &'static str, bytes: usize) -> Receiver<bool> {
        let (tx, rx) = channel();
        let to_app = to_app.clone();
        std::thread::spawn(move || tx.send(to_app.line(n, said(text), bytes)));
        rx
    }

    const SOON: Duration = Duration::from_millis(200);
    const LONG: Duration = Duration::from_secs(10);

    /// YGG-411: the reader waits while the bytes or the lines unread are at their bound, and goes on as the window takes them; a
    /// line longer than the whole bound waits only until nothing else is unread.
    #[test]
    fn the_reader_waits_while_too_much_is_unread() {
        let (to_app, inbox) = outlet();
        to_app.only(1);
        assert!(to_app.line(1, said("a"), MAX_UNREAD_BYTES - 1));
        assert!(to_app.line(1, said("b"), 1), "exactly the bound");
        let third = hand_over(&to_app, 1, "c", MAX_UNREAD_BYTES * 2);
        assert_eq!(third.recv_timeout(SOON), Err(RecvTimeoutError::Timeout), "no room");
        // what the link itself says never waits
        assert!(to_app.tell(said("link")));
        assert_eq!(inbox.try_recv(), Ok(said("a")));
        assert_eq!(inbox.try_recv(), Ok(said("b")));
        assert_eq!(third.recv_timeout(SOON), Err(RecvTimeoutError::Timeout), "longer than the bound: only when it is alone");
        assert_eq!(inbox.try_recv(), Ok(said("link")));
        assert_eq!(third.recv_timeout(LONG), Ok(true));
        assert_eq!(inbox.try_recv(), Ok(said("c")));
        let left = {
            let unread = to_app.lock();
            (unread.lines, unread.bytes)
        };
        assert_eq!(left, (0, 0));
        for _ in 0..MAX_UNREAD_LINES {
            assert!(to_app.line(1, said("small"), 1));
        }
        let more = hand_over(&to_app, 1, "one more", 1);
        assert_eq!(more.recv_timeout(SOON), Err(RecvTimeoutError::Timeout), "that many lines are enough, however short");
        assert_eq!(inbox.try_recv(), Ok(said("small")));
        assert_eq!(more.recv_timeout(LONG), Ok(true));
    }

    /// YGG-411: a waiting reader is let go when its connection ends or the window closes; its line is not handed over.
    #[test]
    fn a_waiting_reader_is_let_go() {
        let (to_app, inbox) = outlet();
        to_app.only(1);
        assert!(to_app.line(1, said("a"), MAX_UNREAD_BYTES));
        let old = hand_over(&to_app, 1, "of the connection before", 1);
        assert_eq!(old.recv_timeout(SOON), Err(RecvTimeoutError::Timeout));
        to_app.only(2);
        assert_eq!(old.recv_timeout(LONG), Ok(false), "its connection ended");
        let new = hand_over(&to_app, 2, "b", 1);
        assert_eq!(new.recv_timeout(SOON), Err(RecvTimeoutError::Timeout));
        drop(inbox);
        assert_eq!(new.recv_timeout(LONG), Ok(false), "the window closed");
        assert!(!to_app.tell(said("link")));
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
