//! Reads the two sets of appbytes.rs's table from the kernel itself. `nft list` could do it too, but it gives folders by their path,
//! and for each folder that is gone it looks through the whole cgroup tree: a timer that runs a program every minute would make the
//! answer take longer than anybody waits. Here a folder is its number, and there is nothing to look for.
//!
//! The messages are nfnetlink's (linux/netfilter/nfnetlink.h, nf_tables.h): attributes of a length, a kind and a value, on four
//! bytes, some with attributes inside.

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// NFNL_SUBSYS_NFTABLES in the upper byte.
const NFTABLES: u16 = 10 << 8;
const NEW_ELEMENTS: u16 = NFTABLES | 12;
const GET_ELEMENTS: u16 = NFTABLES | 13;
const REQUEST_DUMP: u16 = (libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16;
/// The upper two bits of an attribute's kind say how to read it, not what it is.
const KIND: u16 = 0x3fff;
/// NLM_F_DUMP_INTR: the set changed so much meanwhile that the list may have holes.
const INTERRUPTED: u16 = 0x10;

/// A person's folder and the app's folder, by number.
pub type Key = (u64, u64);

fn attribute(kind: u16, value: &[u8]) -> Vec<u8> {
    let mut a = ((4 + value.len()) as u16).to_ne_bytes().to_vec();
    a.extend(kind.to_ne_bytes());
    a.extend(value);
    a.resize(a.len().next_multiple_of(4), 0);
    a
}

/// The attributes in `bytes`, as kind and value; what is cut off or odd ends the list.
fn attributes(mut bytes: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let head = bytes.first_chunk::<4>()?;
        let (len, kind) = (u16::from_ne_bytes([head[0], head[1]]) as usize, u16::from_ne_bytes([head[2], head[3]]));
        let value = bytes.get(4..len)?;
        bytes = bytes.get(len.next_multiple_of(4)..).unwrap_or_default();
        Some((kind & KIND, value))
    })
}

fn find(bytes: &[u8], kind: u16) -> Option<&[u8]> {
    attributes(bytes).find(|(k, _)| *k == kind).map(|(_, v)| v)
}

/// One element: its key and its counter's bytes.
fn element(e: &[u8]) -> Option<(Key, u64)> {
    let key = find(find(e, 1)?, 1)?;
    let number = |at: usize| key.get(at..at + 8)?.try_into().ok().map(u64::from_ne_bytes);
    // (one expression stands by itself, several in a list)
    let expressions = find(e, 7).into_iter().chain(find(e, 11).into_iter().flat_map(attributes).map(|(_, x)| x));
    let counter = expressions.into_iter().find(|x| find(x, 1).is_some_and(|n| n.starts_with(b"counter")))?;
    let bytes = find(find(counter, 2)?, 1)?.try_into().ok().map(u64::from_be_bytes)?;
    Some(((number(0)?, number(8)?), bytes))
}

/// Reads one packet of answers into `out`. True when it was the last one.
fn read(mut packet: &[u8], out: &mut HashMap<Key, u64>) -> io::Result<bool> {
    while let Some(head) = packet.first_chunk::<16>() {
        let len = u32::from_ne_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let (kind, flags) = (u16::from_ne_bytes([head[4], head[5]]), u16::from_ne_bytes([head[6], head[7]]));
        let body = packet.get(16..len).ok_or(io::ErrorKind::InvalidData)?;
        if flags & INTERRUPTED != 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match kind as i32 {
            libc::NLMSG_ERROR | libc::NLMSG_DONE => {
                let error = body.first_chunk().map_or(0, |e| i32::from_ne_bytes(*e));
                return if error < 0 { Err(io::Error::from_raw_os_error(-error)) } else { Ok(true) };
            }
            _ if kind == NEW_ELEMENTS => {
                let list = body.get(4..).and_then(|b| find(b, 3)).unwrap_or_default();
                out.extend(attributes(list).filter_map(|(_, e)| element(e)));
            }
            _ => {}
        }
        packet = packet.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
    Ok(false)
}

fn once(socket: &OwnedFd, table: &str, set: &str) -> io::Result<HashMap<Key, u64>> {
    // (an inet table, nfnetlink's version 0)
    let mut body = vec![libc::NFPROTO_INET as u8, 0, 0, 0];
    body.extend(attribute(1, &[table.as_bytes(), b"\0"].concat()));
    body.extend(attribute(2, &[set.as_bytes(), b"\0"].concat()));
    let mut message = ((16 + body.len()) as u32).to_ne_bytes().to_vec();
    message.extend(GET_ELEMENTS.to_ne_bytes());
    message.extend(REQUEST_DUMP.to_ne_bytes());
    message.extend([0; 8]);
    message.extend(body);
    let fd = socket.as_raw_fd();
    if unsafe { libc::send(fd, message.as_ptr().cast(), message.len(), 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let (mut out, mut packet) = (HashMap::new(), vec![0u8; 64 << 10]);
    loop {
        let n = unsafe { libc::recv(fd, packet.as_mut_ptr().cast(), packet.len(), 0) };
        if n <= 0 {
            return Err(io::Error::last_os_error());
        }
        if read(&packet[..n as usize], &mut out)? {
            return Ok(out);
        }
    }
}

/// The bytes of every element of a set of the inet table `table`. NotFound when there is no such table.
pub fn of_set(table: &str, set: &str) -> io::Result<HashMap<Key, u64>> {
    let mut last = io::ErrorKind::Interrupted.into();
    for _ in 0..5 {
        // (a socket for each try: what is left of an interrupted list goes with it)
        let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_NETFILTER) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        match once(&unsafe { OwnedFd::from_raw_fd(fd) }, table, set) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => last = e,
            other => return other,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(kind: u16, flags: u16, body: &[u8]) -> Vec<u8> {
        let mut m = ((16 + body.len()) as u32).to_ne_bytes().to_vec();
        m.extend([kind.to_ne_bytes(), flags.to_ne_bytes()].concat());
        m.extend([0; 8]);
        m.extend(body);
        m
    }

    fn an_element(key: Key, bytes: u64, several: bool) -> Vec<u8> {
        let key = attribute(1, &attribute(1, &[key.0.to_ne_bytes(), key.1.to_ne_bytes()].concat()));
        let counter = attribute(2, &[attribute(2, &9u64.to_be_bytes()), attribute(1, &bytes.to_be_bytes())].concat());
        let counter = [attribute(1, b"counter\0"), counter].concat();
        let counter = if several { attribute(11, &attribute(1, &counter)) } else { attribute(7, &counter) };
        attribute(1, &[key, counter].concat())
    }

    #[test]
    fn the_kernels_answer_is_read() {
        let list = [an_element((1, 2), 3000, false), an_element((1, 1 << 40), 5, true)].concat();
        let body = [vec![1, 0, 0, 0], attribute(1, b"t\0"), attribute(2, b"s\0"), attribute(3 | 0x8000, &list)].concat();
        let (part, end) = (message(NEW_ELEMENTS, 2, &body), message(libc::NLMSG_DONE as u16, 2, &[0; 4]));
        let mut out = HashMap::new();
        assert!(!read(&part, &mut out).unwrap());
        assert_eq!(out, HashMap::from([((1, 2), 3000), ((1, 1 << 40), 5)]));
        assert!(read(&[part.clone(), end].concat(), &mut out).unwrap(), "the end is in the same packet");
        // refused, interrupted, and cut off anywhere
        let error = message(libc::NLMSG_ERROR as u16, 0, &(-libc::ENOENT).to_ne_bytes());
        assert_eq!(read(&error, &mut out).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(read(&message(NEW_ELEMENTS, 2 | INTERRUPTED, &body), &mut out).unwrap_err().kind(), io::ErrorKind::Interrupted);
        for n in 0..part.len() {
            let _ = read(&part[..n], &mut HashMap::new());
            let _ = element(&list[..n.min(list.len())]);
        }
    }
}
