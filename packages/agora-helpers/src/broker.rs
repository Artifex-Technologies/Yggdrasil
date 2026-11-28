//! The sudo stand-in as a broker: one program that makes every request for administrator rights in an install.
//!
//! polkit remembers a password for the one program that asked. A component's install has two that ask (the operating system's
//! component command, and the yay it starts for parts from the AUR), so it asked twice. Run as `sudo --broker -- COMMAND...`,
//! the stand-in starts COMMAND as its child with AGORA_SUDO_BROKER naming a socket in the user's runtime folder; every stand-in
//! started under it sends its arguments there instead of asking itself, and the broker starts pkexec for it and gives back
//! pkexec's exit code. So one program asks for the whole install, and the password box comes up once.
//!
//! Only programs of the install may ask: the socket is the user's alone, and a request is served only when it comes from the
//! same user and from a program started (however far down) by the broker's own command. Anything else gets 126 and nothing is
//! started. What is asked for is checked as always: pacman and a component's setup go through pkg-root.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The environment variable that names the broker's socket.
pub const ENV: &str = "AGORA_SUDO_BROKER";

/// The exit code of a request the broker did not serve (pkexec's own for "not authorised").
pub const REFUSED: i32 = 126;

/// A request on the wire: each argument followed by a zero byte.
pub fn encode(args: &[OsString]) -> Vec<u8> {
    let mut out = vec![];
    for a in args {
        out.extend_from_slice(a.as_bytes());
        out.push(0);
    }
    out
}

pub fn decode(bytes: &[u8]) -> Vec<OsString> {
    let mut parts: Vec<&[u8]> = bytes.split(|b| *b == 0).collect();
    parts.pop(); // what follows the last zero byte: nothing
    parts.into_iter().map(|p| OsString::from_vec(p.to_vec())).collect()
}

/// The parent's process id in a /proc/PID/stat line (the name before it is in brackets and may hold brackets and spaces).
pub fn parent_in(stat: &str) -> Option<u32> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

fn parent_of(pid: u32) -> Option<u32> {
    parent_in(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// Whether `pid` was started, however far down, by `ancestor` (and is not it).
pub fn descends(pid: u32, ancestor: u32, parent: &dyn Fn(u32) -> Option<u32>) -> bool {
    let mut at = pid;
    for _ in 0..64 {
        match parent(at) {
            Some(p) if p == ancestor => return true,
            Some(p) if p > 1 => at = p,
            _ => return false,
        }
    }
    false
}

/// Where a broker with this process id listens: in the user's runtime folder (`runtime`).
pub fn socket_path(runtime: &Path, pid: u32) -> PathBuf {
    runtime.join("agora").join(format!("broker-{pid}.sock"))
}

/// The process and user at the other end.
fn peer(stream: &UnixStream) -> Option<(u32, u32)> {
    use std::os::fd::AsRawFd;
    let mut c = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: c is a ucred and len its size, as SO_PEERCRED fills them
    let rc =
        unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut c as *mut libc::ucred).cast(), &mut len) };
    (rc == 0 && c.pid > 0).then_some((c.pid as u32, c.uid))
}

/// Sends a request to the broker and waits for its exit code. None: no broker answers there (ask directly instead).
pub fn ask(socket: &Path, args: &[OsString]) -> Option<i32> {
    let mut s = UnixStream::connect(socket).ok()?;
    // from here on a broker is there: whatever goes wrong is its refusal, never a reason to ask without it
    let mut answer = String::new();
    let went = s.write_all(&encode(args)).and_then(|()| s.shutdown(std::net::Shutdown::Write)).and_then(|()| s.read_to_string(&mut answer));
    Some(went.ok().and_then(|_| answer.trim().parse().ok()).unwrap_or(REFUSED))
}

/// What a served request runs: its arguments and the asking process's id in, an exit code out.
pub type Run = Arc<dyn Fn(&[OsString], u32) -> i32 + Send + Sync>;

/// Serves requests until the program ends: each from the same user and from a program under `under` is given to `run` (its
/// arguments, its process id), whose exit code goes back; any other gets `REFUSED`.
pub fn serve(listener: UnixListener, under: u32, run: Run) {
    // SAFETY: getuid has no preconditions
    let me = unsafe { libc::getuid() };
    for stream in listener.incoming().flatten() {
        let run = run.clone();
        std::thread::spawn(move || {
            let mut stream = stream;
            // the request is read whoever sent it: closing on unread bytes would reach the other end as an error, not as the refusal
            let mut request = vec![];
            let read = (&stream).take(1 << 20).read_to_end(&mut request).is_ok();
            let code = match peer(&stream) {
                Some((pid, uid)) if read && uid == me && descends(pid, under, &parent_of) => run(&decode(&request), pid),
                _ => REFUSED,
            };
            let _ = stream.write_all(code.to_string().as_bytes());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn os(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_request_is_its_arguments_one_after_the_other() {
        for args in [&["pacman", "-S", "--needed", "krita"][..], &["-v"], &[], &["a b", "c\nd", ""], &["--", "x"]] {
            assert_eq!(decode(&encode(&os(args))), os(args), "{args:?}");
        }
    }

    #[test]
    fn the_parent_is_read_past_a_name_with_brackets_and_spaces() {
        assert_eq!(parent_in("4242 (yay) S 4000 4242 4000 0 -1"), Some(4000));
        assert_eq!(parent_in("7 (a) b) (c) R 1 7 7"), Some(1));
        assert_eq!(parent_in("7 (x"), None);
        assert_eq!(parent_in(""), None);
    }

    #[test]
    fn only_the_installs_own_programs_may_ask() {
        // 300 (the stand-in) <- 200 (yay) <- 100 (the component command) <- 50 (the broker) <- 1
        let parent = |p: u32| match p {
            300 => Some(200),
            200 => Some(100),
            100 => Some(50),
            50 => Some(1),
            900 => Some(1),
            _ => None,
        };
        assert!(descends(300, 50, &parent));
        assert!(descends(100, 50, &parent));
        assert!(!descends(900, 50, &parent), "another program of the same user");
        assert!(!descends(50, 50, &parent), "not the broker itself");
        assert!(!descends(12345, 50, &parent), "a program that is gone");
        // a chain that never ends is given up on
        assert!(!descends(7, 50, &|p| Some(p)));
    }
}
