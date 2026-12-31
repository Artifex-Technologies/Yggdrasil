//! Network per process, without root and without eBPF. The kernel's socket diagnostics (sock_diag netlink: INET_DIAG with
//! INET_DIAG_INFO) give each TCP socket's byte counters (struct tcp_info: tcpi_bytes_acked, what it sent and the other
//! end confirmed, and tcpi_bytes_received), the account it belongs to and its inode; /proc/PID/fd shows which process holds
//! which socket (`socket:[INODE]`), and Linux shows that only for your own processes. A process's rate is how much its
//! sockets' counters grew between two looks.
//!
//! Only TCP: Linux keeps no byte counters per UDP socket there, so QUIC (HTTP/3) and other UDP traffic is not seen.
//! Connections inside the computer (to 127.0.0.1 or ::1) are left out. Another account's processes are unknown (None).
//!
//! Kept light: the dump is one netlink request for IPv4 and IPv6 together (the kernel walks its whole table of connections
//! for it, about 3 ms on a PC with much memory, whose table is large; far less on a small machine); which process holds a
//! socket is looked for only when the dump shows a socket of yours that no process is known to hold, and then only in the
//! processes whose number of open files changed (the size of /proc/PID/fd), with a walk through all of them at most every
//! 10 seconds.

use crate::procs::Proc;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// One TCP socket from the dump.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sock {
    pub inode: u64,
    pub uid: u32,
    /// The other end is inside the computer (loopback).
    pub local: bool,
    /// Bytes sent and confirmed by the other end, and bytes received, since the socket opened.
    pub sent: u64,
    pub received: u64,
}

// linux/netlink.h, linux/sock_diag.h, linux/inet_diag.h
const NETLINK_SOCK_DIAG: libc::c_int = 4;
/// The older request (struct inet_diag_req): it takes both address families in one walk.
const TCPDIAG_GETSOCK: u16 = 18;
/// The newer one (struct inet_diag_req_v2), one family at a time: used when the older is refused.
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLM_F_REQUEST: u16 = 1;
const NLM_F_DUMP: u16 = 0x300;
pub const INET_DIAG_INFO: u16 = 2;
const NLA_TYPE_MASK: u16 = 0x3fff;
/// struct nlmsghdr
const NLMSG_HDR: usize = 16;
/// struct inet_diag_msg: family, state, timer, retrans, the socket id (48 bytes), expires, rqueue, wqueue, uid, inode.
const DIAG_MSG: usize = 72;
/// Where tcpi_bytes_acked and tcpi_bytes_received sit in struct tcp_info (linux/tcp.h; both since Linux 4.1).
const TCPI_BYTES_ACKED: usize = 120;
const TCPI_BYTES_RECEIVED: usize = 128;
/// Every TCP state except LISTEN (no data; connections.rs adds it), TIME_WAIT and the two SYN_RECV ones (no socket of a process, inode 0).
pub const STATES: u32 = (1 << 1) | (1 << 2) | (1 << 4) | (1 << 5) | (1 << 7) | (1 << 8) | (1 << 9) | (1 << 11);

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// (bytes sent and acknowledged, bytes received) from a struct tcp_info; None from a kernel too old to count them.
pub fn parse_tcp_info(b: &[u8]) -> Option<(u64, u64)> {
    Some((u64_at(b, TCPI_BYTES_ACKED)?, u64_at(b, TCPI_BYTES_RECEIVED)?))
}

/// The attributes after an inet_diag_msg (what each is, and its bytes); None for a message that is cut off.
pub fn attributes(b: &[u8]) -> Option<Vec<(u16, &[u8])>> {
    let mut at = DIAG_MSG;
    let mut all = vec![];
    b.get(..at)?;
    while let (Some(len), Some(kind)) = (u16_at(b, at), u16_at(b, at + 2)) {
        let Some(own) = b.get(at + 4..at + len as usize) else { break };
        all.push((kind & NLA_TYPE_MASK, own));
        at += align4(len as usize);
    }
    Some(all)
}

/// One inet_diag_msg with its attributes; None without a tcp_info.
pub fn parse_diag_msg(b: &[u8]) -> Option<Sock> {
    let (_, info) = attributes(b)?.into_iter().find(|(kind, _)| *kind == INET_DIAG_INFO)?;
    let (sent, received) = parse_tcp_info(info)?;
    let dst = &b[24..40];
    let local = match b[0] as libc::c_int {
        libc::AF_INET => dst[0] == 127,
        // ::1, or an IPv4 loopback address mapped (::ffff:127.x.x.x)
        libc::AF_INET6 => {
            dst[..15].iter().all(|&x| x == 0) && dst[15] == 1
                || dst[..10].iter().all(|&x| x == 0) && dst[10] == 0xff && dst[11] == 0xff && dst[12] == 127
        }
        _ => false,
    };
    Some(Sock { inode: u32_at(b, 68)? as u64, uid: u32_at(b, 64)?, local, sent, received })
}

/// What one read from the netlink socket held.
#[derive(Debug, PartialEq)]
pub enum Step {
    More,
    Done,
    Failed(i32),
}

/// The messages of one read: sockets go into `out`, each as `one` reads it; Done at the end of the dump.
pub fn parse_messages<T>(buf: &[u8], out: &mut Vec<T>, one: fn(&[u8]) -> Option<T>) -> Step {
    let mut at = 0;
    while at + NLMSG_HDR <= buf.len() {
        let (Some(len), Some(kind)) = (u32_at(buf, at), u16_at(buf, at + 4)) else { break };
        let len = len as usize;
        if len < NLMSG_HDR || at + len > buf.len() {
            return Step::Failed(libc::EBADMSG);
        }
        let body = &buf[at + NLMSG_HDR..at + len];
        match kind {
            NLMSG_DONE => return Step::Done,
            NLMSG_ERROR => {
                let e = u32_at(body, 0).map(|e| e as i32).unwrap_or(-libc::EBADMSG);
                return if e == 0 { Step::Done } else { Step::Failed(-e) };
            }
            TCPDIAG_GETSOCK | SOCK_DIAG_BY_FAMILY => out.extend(one(body)),
            _ => {}
        }
        at += align4(len);
    }
    Step::More
}

fn header(r: &mut [u8], kind: u16) {
    let len = r.len() as u32;
    r[0..4].copy_from_slice(&len.to_ne_bytes());
    r[4..6].copy_from_slice(&kind.to_ne_bytes());
    r[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_ne_bytes());
    r[8..12].copy_from_slice(&1u32.to_ne_bytes());
}

/// The request for every TCP socket, IPv4 and IPv6, with its tcp_info (struct inet_diag_req: family 0 is both, length of
/// the addresses, which extras, the socket id (all zero: every socket), the states, the tables (unused)).
fn request_both(states: u32) -> [u8; NLMSG_HDR + 60] {
    let mut r = [0u8; NLMSG_HDR + 60];
    header(&mut r, TCPDIAG_GETSOCK);
    r[NLMSG_HDR + 3] = 1 << (INET_DIAG_INFO - 1);
    r[NLMSG_HDR + 52..NLMSG_HDR + 56].copy_from_slice(&states.to_ne_bytes());
    r
}

/// The request for every TCP socket of one address family (struct inet_diag_req_v2: family, protocol, which extras, pad,
/// the states, the socket id).
fn request(family: u8, states: u32) -> [u8; NLMSG_HDR + 56] {
    let mut r = [0u8; NLMSG_HDR + 56];
    header(&mut r, SOCK_DIAG_BY_FAMILY);
    r[NLMSG_HDR] = family;
    r[NLMSG_HDR + 1] = libc::IPPROTO_TCP as u8;
    r[NLMSG_HDR + 2] = 1 << (INET_DIAG_INFO - 1);
    r[NLMSG_HDR + 4..NLMSG_HDR + 8].copy_from_slice(&states.to_ne_bytes());
    r
}

/// Sends one request and reads its answer to the end.
fn ask<T>(fd: &std::os::fd::OwnedFd, req: &[u8], buf: &mut [u8], out: &mut Vec<T>, one: fn(&[u8]) -> Option<T>) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut to: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    to.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    let sent = unsafe {
        libc::sendto(
            fd.as_raw_fd(),
            req.as_ptr() as *const libc::c_void,
            req.len(),
            0,
            &to as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    };
    if sent < 0 {
        return Err(std::io::Error::last_os_error());
    }
    loop {
        let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        match parse_messages(&buf[..n as usize], out, one) {
            Step::More if n > 0 => {}
            Step::More | Step::Done => return Ok(()),
            Step::Failed(e) => return Err(std::io::Error::from_raw_os_error(e)),
        }
    }
}

/// Every TCP socket with its byte counters.
pub fn dump() -> std::io::Result<Vec<Sock>> {
    dump_as(STATES, parse_diag_msg)
}

/// Every TCP socket in these states that the kernel lists, IPv4 and IPv6, each as `one` reads it: one walk with the older request, else
/// one per family.
pub fn dump_as<T>(states: u32, one: fn(&[u8]) -> Option<T>) -> std::io::Result<Vec<T>> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let raw = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, NETLINK_SOCK_DIAG) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // never hang the sampler: a reply that does not come in half a second is given up
    let tv = libc::timeval { tv_sec: 0, tv_usec: 500_000 };
    unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            &tv as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    let mut out = Vec::with_capacity(256);
    let mut buf = vec![0u8; 64 * 1024];
    if ask(&fd, &request_both(states), &mut buf, &mut out, one).is_ok() {
        return Ok(out);
    }
    out.clear();
    for family in [libc::AF_INET as u8, libc::AF_INET6 as u8] {
        ask(&fd, &request(family, states), &mut buf, &mut out, one)?;
    }
    Ok(out)
}

/// The inode of a `socket:[INODE]` link.
pub fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

/// What a process's fd folder held at the last look.
struct Scan {
    /// Its number of open files then (the size of /proc/PID/fd; 0 on Linux before 6.2).
    count: u64,
    sockets: Vec<u64>,
    /// Linux let us read it (not for another account's processes, nor for ones that made themselves undumpable).
    readable: bool,
}

/// A process: its pid and when it started (a pid that comes back later is another process).
type Key = (u32, u64);

fn key(p: &Proc) -> Key {
    (p.pid, p.started.to_bits())
}

/// How much a socket's counters grew since the last look: all of it when it opened since then.
pub fn grown(before: Option<u64>, now: u64) -> u64 {
    before.map_or(now, |b| now.saturating_sub(b))
}

/// Bytes over seconds; nothing over no time.
pub fn per_second(bytes: u64, secs: f64) -> f64 {
    if secs > 0.0 {
        bytes as f64 / secs
    } else {
        0.0
    }
}

pub struct NetSampler {
    /// Where the processes are (/proc; a made-up folder in the tests).
    root: PathBuf,
    /// Socket inode -> its bytes (sent + received) at the last look.
    prev: HashMap<u64, u64>,
    at: Option<Instant>,
    /// Socket inode -> the process that holds it.
    owner: HashMap<u64, Key>,
    scans: HashMap<Key, Scan>,
    /// Sockets of yours that no process showed in a walk through all of them, and after a second one: not looked for again. (A
    /// program that started between the list of the processes and the list of the sockets is only seen at the next look.)
    missed: HashSet<u64>,
    unowned: HashSet<u64>,
    /// The sockets of the last look.
    last: HashSet<u64>,
    walked_all_at: Option<Instant>,
}

impl Default for NetSampler {
    fn default() -> Self {
        Self::with_root("/proc")
    }
}

impl NetSampler {
    pub fn with_root(root: impl Into<PathBuf>) -> NetSampler {
        NetSampler {
            root: root.into(),
            prev: HashMap::new(),
            at: None,
            owner: HashMap::new(),
            scans: HashMap::new(),
            missed: HashSet::new(),
            unowned: HashSet::new(),
            last: HashSet::new(),
            walked_all_at: None,
        }
    }

    /// Each process's network rate now (bytes per second, sent and received); None where it cannot be known.
    pub fn sample(&mut self, procs: &[Proc], me: u32) -> HashMap<u32, Option<f64>> {
        match dump() {
            Ok(socks) => self.attribute(&socks, procs, me, Instant::now()),
            Err(_) => {
                // the next look starts afresh rather than counting a socket's whole life as new
                self.at = None;
                procs.iter().map(|p| (p.pid, None)).collect()
            }
        }
    }

    /// Looks at the sockets' owners again: (re)reads a process's fd folder.
    fn scan(&mut self, k: Key, count: u64) {
        let (sockets, readable) = match std::fs::read_dir(self.root.join(k.0.to_string()).join("fd")) {
            Ok(dir) => (
                dir.flatten()
                    .filter_map(|e| std::fs::read_link(e.path()).ok())
                    .filter_map(|t| t.to_str().and_then(socket_inode))
                    .collect::<Vec<u64>>(),
                true,
            ),
            Err(e) => (vec![], e.kind() != std::io::ErrorKind::PermissionDenied),
        };
        if let Some(old) = self.scans.get(&k) {
            let now: HashSet<&u64> = sockets.iter().collect();
            for i in &old.sockets {
                if self.owner.get(i) == Some(&k) && !now.contains(i) {
                    self.owner.remove(i);
                }
            }
        }
        for &i in &sockets {
            self.owner.insert(i, k);
            self.unowned.remove(&i);
        }
        self.scans.insert(k, Scan { count, sockets, readable });
    }

    /// The process that holds this socket, as far as `find_owners` found it.
    pub fn owner_of(&self, inode: u64) -> Option<u32> {
        self.owner.get(&inode).map(|k| k.0)
    }

    /// Looks for the processes that hold these sockets of yours (their inodes).
    pub fn find_owners(&mut self, socks: &[u64], procs: &[Proc], me: u32, now: Instant) {
        let eligible: Vec<Key> = procs.iter().filter(|p| !p.kernel && (me == 0 || p.uid == me)).map(key).collect();
        let live: HashSet<Key> = eligible.iter().copied().collect();
        let present: HashSet<u64> = socks.iter().copied().collect();
        self.scans.retain(|k, _| live.contains(k));
        // a process that closed a socket may hold a new one with as many files open as before: its count says nothing now
        for i in self.last.iter().filter(|i| !present.contains(i)) {
            if let Some(s) = self.owner.get(i).and_then(|k| self.scans.get_mut(k)) {
                s.count = u64::MAX;
            }
        }
        // the holder ended, and its socket is still there: another process has it as well
        let left = present.iter().any(|i| self.owner.get(i).is_some_and(|k| !live.contains(k)));
        // every socket a process held at its last look stays known (one not connected yet shows in the dump later)
        self.owner.retain(|_, k| live.contains(k));
        self.missed.retain(|i| present.contains(i));
        self.unowned.retain(|i| present.contains(i));
        let unknown = |s: &Self| socks.iter().any(|i| !s.owner.contains_key(i) && !s.unowned.contains(i));
        if unknown(self) {
            // a new socket: looked for in the processes that opened or closed files since their last look, and new ones
            for &k in &eligible {
                let count = std::fs::metadata(self.root.join(k.0.to_string()).join("fd")).map(|m| m.len()).unwrap_or(0);
                if self.scans.get(&k).is_none_or(|s| s.count != count) {
                    self.scan(k, count);
                }
            }
            // still not found (one closed a file as it opened a socket, or Linux before 6.2 gives no count): all of them,
            // at most every 10 seconds, or when a holder ended
            if unknown(self) && (left || self.walked_all_at.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(10))) {
                for &k in &eligible {
                    let count = self.scans.get(&k).map_or(0, |s| s.count);
                    self.scan(k, count);
                }
                self.walked_all_at = Some(now);
                for &i in socks.iter().filter(|i| !self.owner.contains_key(i)) {
                    if !self.missed.insert(i) {
                        self.unowned.insert(i);
                    }
                }
            }
        }
        self.last = present;
    }

    /// The rates from a dump: which process holds each socket, and how much its counters grew since the last look.
    pub fn attribute(&mut self, socks: &[Sock], procs: &[Proc], me: u32, now: Instant) -> HashMap<u32, Option<f64>> {
        let mine = |uid: u32| me == 0 || uid == me;
        let socks: Vec<&Sock> = socks.iter().filter(|s| s.inode != 0 && !s.local && mine(s.uid)).collect();
        let inodes: Vec<u64> = socks.iter().map(|s| s.inode).collect();
        self.find_owners(&inodes, procs, me, now);
        // a look after a long gap (another tab was open) starts afresh instead of spreading the gap's traffic over now
        let secs = self.at.map(|t| now.duration_since(t).as_secs_f64()).filter(|&s| s <= 10.0).unwrap_or(0.0);
        let mut bytes: HashMap<u32, u64> = HashMap::new();
        let mut prev = HashMap::with_capacity(socks.len());
        for s in &socks {
            let total = s.sent + s.received;
            if secs > 0.0 {
                if let Some(k) = self.owner.get(&s.inode) {
                    *bytes.entry(k.0).or_default() += grown(self.prev.get(&s.inode).copied(), total);
                }
            }
            prev.insert(s.inode, total);
        }
        self.prev = prev;
        self.at = Some(now);
        procs
            .iter()
            .map(|p| {
                let known = !p.kernel && mine(p.uid) && self.scans.get(&key(p)).is_none_or(|s| s.readable);
                (p.pid, known.then(|| per_second(bytes.get(&p.pid).copied().unwrap_or(0), secs)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up struct tcp_info with these counters (the rest zero), as long as Linux 6.x sends it.
    fn tcp_info(acked: u64, received: u64) -> Vec<u8> {
        let mut b = vec![0u8; 248];
        b[TCPI_BYTES_ACKED..TCPI_BYTES_ACKED + 8].copy_from_slice(&acked.to_ne_bytes());
        b[TCPI_BYTES_RECEIVED..TCPI_BYTES_RECEIVED + 8].copy_from_slice(&received.to_ne_bytes());
        b
    }

    /// A made-up netlink message with one inet_diag_msg (and its tcp_info attribute when given).
    fn diag(family: i32, dst: &[u8], uid: u32, inode: u32, info: Option<Vec<u8>>) -> Vec<u8> {
        let mut m = vec![0u8; DIAG_MSG];
        m[0] = family as u8;
        m[1] = 1; // ESTABLISHED
        m[4..6].copy_from_slice(&443u16.to_be_bytes());
        m[24..24 + dst.len()].copy_from_slice(dst);
        m[64..68].copy_from_slice(&uid.to_ne_bytes());
        m[68..72].copy_from_slice(&inode.to_ne_bytes());
        // an attribute the parser skips first (INET_DIAG_SHUTDOWN, one byte, padded)
        m.extend_from_slice(&5u16.to_ne_bytes());
        m.extend_from_slice(&8u16.to_ne_bytes());
        m.extend_from_slice(&[0, 0, 0, 0]);
        if let Some(info) = info {
            m.extend_from_slice(&((info.len() + 4) as u16).to_ne_bytes());
            m.extend_from_slice(&INET_DIAG_INFO.to_ne_bytes());
            m.extend_from_slice(&info);
            m.resize(align4(m.len()), 0);
        }
        nl(SOCK_DIAG_BY_FAMILY, &m)
    }

    fn nl(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; NLMSG_HDR];
        h[0..4].copy_from_slice(&((NLMSG_HDR + body.len()) as u32).to_ne_bytes());
        h[4..6].copy_from_slice(&kind.to_ne_bytes());
        h.extend_from_slice(body);
        h.resize(align4(h.len()), 0);
        h
    }

    #[test]
    fn tcp_info_from_a_made_up_answer() {
        let mut answer = diag(libc::AF_INET, &[93, 184, 216, 34], 1000, 4242, Some(tcp_info(1_500, 98_000)));
        answer.extend(diag(libc::AF_INET, &[127, 0, 0, 1], 1000, 4243, Some(tcp_info(10, 20))));
        let mut v6 = [0u8; 16];
        v6[15] = 1;
        answer.extend(diag(libc::AF_INET6, &v6, 1000, 4244, Some(tcp_info(1, 2))));
        let mut mapped = [0u8; 16];
        mapped[10..16].copy_from_slice(&[0xff, 0xff, 127, 0, 0, 53]);
        answer.extend(diag(libc::AF_INET6, &mapped, 0, 4245, Some(tcp_info(3, 4))));
        let mut far = [0u8; 16];
        far[0..2].copy_from_slice(&[0x20, 0x01]);
        answer.extend(diag(libc::AF_INET6, &far, 0, 4246, Some(tcp_info(7, 8))));
        // no tcp_info (an old kernel): not counted
        answer.extend(diag(libc::AF_INET, &[1, 1, 1, 1], 1000, 4247, None));
        let mut out = vec![];
        assert_eq!(parse_messages(&answer, &mut out, parse_diag_msg), Step::More);
        assert_eq!(
            out,
            vec![
                Sock { inode: 4242, uid: 1000, local: false, sent: 1_500, received: 98_000 },
                Sock { inode: 4243, uid: 1000, local: true, sent: 10, received: 20 },
                Sock { inode: 4244, uid: 1000, local: true, sent: 1, received: 2 },
                Sock { inode: 4245, uid: 0, local: true, sent: 3, received: 4 },
                Sock { inode: 4246, uid: 0, local: false, sent: 7, received: 8 },
            ]
        );
        assert_eq!(parse_messages(&nl(NLMSG_DONE, &[0, 0, 0, 0]), &mut out, parse_diag_msg), Step::Done);
        assert_eq!(parse_messages(&nl(NLMSG_ERROR, &(-libc::EACCES).to_ne_bytes()), &mut out, parse_diag_msg), Step::Failed(libc::EACCES));
        // a message that says it is longer than the read: refused, not read past the end
        let mut cut = diag(libc::AF_INET, &[8, 8, 8, 8], 1000, 1, Some(tcp_info(1, 1)));
        cut.truncate(40);
        assert_eq!(parse_messages(&cut, &mut out, parse_diag_msg), Step::Failed(libc::EBADMSG));
        // a tcp_info from a kernel before 4.1 ends before the byte counters
        assert_eq!(parse_tcp_info(&[0u8; 104]), None);
    }

    #[test]
    fn the_requests_ask_for_tcp_info() {
        let r = request_both(STATES);
        assert_eq!((u32_at(&r, 0), u16_at(&r, 4), u16_at(&r, 6)), (Some(76), Some(TCPDIAG_GETSOCK), Some(0x301)));
        assert_eq!((r[16], r[19]), (0, 2), "both families, with tcp_info");
        assert_eq!(u32_at(&r, 68), Some(STATES));
        let r = request(libc::AF_INET6 as u8, STATES);
        assert_eq!(u32_at(&r, 0), Some(72));
        assert_eq!(u16_at(&r, 4), Some(SOCK_DIAG_BY_FAMILY));
        assert_eq!((r[16], r[17], r[18]), (libc::AF_INET6 as u8, libc::IPPROTO_TCP as u8, 2));
        assert_eq!(u32_at(&r, 20), Some(STATES));
        assert_eq!(STATES & (1 << 10), 0, "no listening sockets");
    }

    #[test]
    fn rate_maths() {
        assert_eq!(grown(Some(1_000), 4_000), 3_000);
        assert_eq!(grown(None, 2_500), 2_500, "a socket opened since the last look: all of it");
        assert_eq!(grown(Some(5_000), 10), 0, "a counter never goes back: no negative rate");
        assert_eq!(per_second(3_000, 0.5), 6_000.0);
        assert_eq!(per_second(3_000, 0.0), 0.0);
        assert_eq!(socket_inode("socket:[12345]"), Some(12345));
        assert_eq!(socket_inode("pipe:[12345]"), None);
        assert_eq!(socket_inode("/dev/null"), None);
    }

    fn p(pid: u32, uid: u32) -> Proc {
        Proc { pid, uid, started: pid as f64, ..Default::default() }
    }

    /// A made-up /proc: each process's fd folder with links like the kernel's.
    fn fixture(procs: &[(u32, &[&str])]) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!("ygg72-net-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&root);
        for (pid, links) in procs {
            let fd = root.join(pid.to_string()).join("fd");
            std::fs::create_dir_all(&fd).unwrap();
            for (i, l) in links.iter().enumerate() {
                std::os::unix::fs::symlink(l, fd.join(i.to_string())).unwrap();
            }
        }
        root
    }

    fn sock(inode: u64, uid: u32, sent: u64, received: u64) -> Sock {
        Sock { inode, uid, local: false, sent, received }
    }

    #[test]
    fn sockets_go_to_the_processes_that_hold_them() {
        let root = fixture(&[
            (100, &["/dev/null", "socket:[501]", "pipe:[9]", "socket:[502]"]),
            (200, &["socket:[601]", "anon_inode:[eventfd]"]),
            (300, &["/dev/null"]),
        ]);
        let procs = vec![p(100, 1000), p(200, 1000), p(300, 1000), p(400, 0)];
        let mut ns = NetSampler::with_root(&root);
        let t0 = Instant::now();
        let first = vec![sock(501, 1000, 100, 1_000), sock(502, 1000, 0, 0), sock(601, 1000, 50, 50), sock(701, 0, 9, 9)];
        let r = ns.attribute(&first, &procs, 1000, t0);
        assert_eq!(r[&100], Some(0.0), "the first look has nothing to compare with");
        assert_eq!(r[&400], None, "another account's process: unknown");
        assert_eq!(ns.owner.get(&501), Some(&(100, 100f64.to_bits())));
        assert_eq!(ns.owner.get(&601), Some(&(200, 200f64.to_bits())));
        assert!(!ns.owner.contains_key(&701), "another account's socket is not looked for");
        // half a second later: 100 sent 500 and got 2000 more, 200 got 1000, and a new socket of 300 appeared
        let second = vec![sock(501, 1000, 600, 3_000), sock(502, 1000, 0, 0), sock(601, 1000, 50, 1_050), sock(801, 1000, 10, 90)];
        std::os::unix::fs::symlink("socket:[801]", root.join("300/fd/5")).unwrap();
        let r = ns.attribute(&second, &procs, 1000, t0 + Duration::from_millis(500));
        assert_eq!(r[&100], Some(5_000.0));
        assert_eq!(r[&200], Some(2_000.0));
        assert_eq!(r[&300], Some(200.0), "a socket opened since the last look counts whole");
        assert_eq!(r[&400], None);
        // a socket no process shows (a process that hides its files): after two walks through all of them (at most every 10
        // seconds) it is left alone
        let third = vec![sock(501, 1000, 600, 3_000), sock(901, 1000, 1, 1)];
        ns.attribute(&third, &procs, 1000, t0 + Duration::from_millis(10_600));
        assert!(!ns.unowned.contains(&901), "its program may only have been too new for the list of processes");
        ns.attribute(&third, &procs, 1000, t0 + Duration::from_millis(20_700));
        assert!(ns.unowned.contains(&901));
        let walked = ns.walked_all_at;
        let r = ns.attribute(&third, &procs, 1000, t0 + Duration::from_millis(21_200));
        assert_eq!(ns.walked_all_at, walked, "not walked again for it");
        assert_eq!(r[&100], Some(0.0));
        assert_eq!(r[&300], Some(0.0), "its socket closed: nothing more");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Between two walks through all processes: who closed one socket and opened another, who started just now, and who has a socket
    /// together with one that ended.
    #[test]
    fn a_new_holder_is_found_at_the_next_look() {
        let root =
            fixture(&[(100, &["socket:[501]", "/dev/null"]), (200, &["socket:[601]"]), (300, &["socket:[601]"]), (400, &["socket:[701]"])]);
        let link = |to: &str, at: &str| {
            let _ = std::fs::remove_file(root.join(at));
            std::os::unix::fs::symlink(to, root.join(at)).unwrap();
        };
        let mut ns = NetSampler::with_root(&root);
        let (all, t0) = ([p(100, 1000), p(200, 1000), p(300, 1000), p(400, 1000)], Instant::now());
        let at = |ms| t0 + Duration::from_millis(ms);
        // 400 has started since the processes were listed
        ns.find_owners(&[501, 601, 701], &all[..3], 1000, at(0));
        assert_eq!((ns.owner_of(501), ns.owner_of(701)), (Some(100), None));
        ns.find_owners(&[501, 601, 701], &all, 1000, at(1000));
        assert_eq!(ns.owner_of(701), Some(400));
        // 100 has as many files open as before
        link("socket:[502]", "100/fd/0");
        ns.find_owners(&[502, 601, 701], &all, 1000, at(2000));
        assert_eq!(ns.owner_of(502), Some(100));
        // the one of 200 and 300 that was taken for the holder ends
        let ended = ns.owner_of(601).unwrap();
        let rest: Vec<Proc> = [100, 200, 300, 400].into_iter().filter(|pid| *pid != ended).map(|pid| p(pid, 1000)).collect();
        ns.find_owners(&[502, 601, 701], &rest, 1000, at(3000));
        assert_eq!(ns.owner_of(601), Some(500 - ended));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_long_gap_starts_afresh() {
        let root = fixture(&[(100, &["socket:[501]"])]);
        let procs = vec![p(100, 1000)];
        let mut ns = NetSampler::with_root(&root);
        let t0 = Instant::now();
        ns.attribute(&[sock(501, 1000, 0, 0)], &procs, 1000, t0);
        let r = ns.attribute(&[sock(501, 1000, 0, 60_000_000)], &procs, 1000, t0 + Duration::from_secs(60));
        assert_eq!(r[&100], Some(0.0), "a minute on another tab is not shown as now");
        let r = ns.attribute(&[sock(501, 1000, 0, 60_001_000)], &procs, 1000, t0 + Duration::from_secs(61));
        assert_eq!(r[&100], Some(1_000.0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_hidden_process_is_unknown_not_zero() {
        use std::os::unix::fs::PermissionsExt;
        let root = fixture(&[(100, &["socket:[501]"]), (200, &[])]);
        // a folder that cannot be read, as /proc/PID/fd of a process that made itself undumpable (not as root: it reads all)
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        std::fs::set_permissions(root.join("200/fd"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let procs = vec![p(100, 1000), p(200, 1000)];
        let mut ns = NetSampler::with_root(&root);
        let r = ns.attribute(&[sock(501, 1000, 1, 1), sock(502, 1000, 1, 1)], &procs, 1000, Instant::now());
        std::fs::set_permissions(root.join("200/fd"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!((r[&100], r[&200]), (Some(0.0), None));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_own_sockets_are_listed() {
        // a connection of this test's own (to a listener of its own on loopback): seen in the dump, marked local
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let inode = std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read_link(e.path()).ok())
            .filter_map(|t| t.to_str().and_then(socket_inode))
            .collect::<HashSet<u64>>();
        let Ok(socks) = dump() else { return }; // a sandbox without netlink
        let mine: Vec<&Sock> = socks.iter().filter(|s| inode.contains(&s.inode)).collect();
        assert!(!mine.is_empty(), "the test's own connection is in the dump");
        assert!(mine.iter().all(|s| s.local && s.uid == unsafe { libc::getuid() }));
        // the newer request, one family at a time, finds it too
        use std::os::fd::FromRawFd;
        let raw = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, NETLINK_SOCK_DIAG) };
        let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
        let (mut buf, mut v4) = (vec![0u8; 64 * 1024], vec![]);
        ask(&fd, &request(libc::AF_INET as u8, STATES), &mut buf, &mut v4, parse_diag_msg).unwrap();
        assert!(v4.iter().any(|s| inode.contains(&s.inode)));
        drop(c);
    }
}
