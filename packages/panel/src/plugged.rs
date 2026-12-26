//! What udev says of a drive that has just come, as libudev hears it: on a socket of the kernel's, without a program or a library in
//! between, and open to every account. The kernel gives this thread only what udev says of block devices, so it sleeps until one comes.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// The group in which udev sends each event on when it has looked at the device (the kernel's own come in the first).
const UDEV: u32 = 2;
/// How udev writes "block" into a message's head (systemd's string_hash32), by which who listens can have the rest left out.
const BLOCK: u32 = 0xf003_1db7;
/// Where that is in the head.
const SUBSYSTEM: u32 = 24;
/// A stick's partitions come one after the other: they are told together once it was quiet for this long.
const QUIET_MS: i32 = 500;

/// Tells `came` of the drives with a file system that come, by their names in /dev (`/dev/sdb1`). Gives up only when there is nothing to
/// listen to.
pub fn listen(came: impl Fn(Vec<String>)) -> io::Result<()> {
    let socket = open()?;
    let mut buffer = vec![0; 65536];
    loop {
        let mut devices: Vec<String> = vec![];
        // (sixteen are a hub full of sticks; more than that is told in turns)
        while devices.len() < 16 && (devices.is_empty() || soon(&socket)) {
            devices.extend(next(&socket, &mut buffer)?);
        }
        came(devices);
    }
}

fn open() -> io::Result<OwnedFd> {
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_KOBJECT_UEVENT) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    let step = |code: u32, k: u32, jf: u8| libc::sock_filter { code: code as u16, jt: 0, jf, k };
    let mut steps = [
        step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, SUBSYSTEM, 0),
        step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, BLOCK, 1),
        step(libc::BPF_RET | libc::BPF_K, u32::MAX, 0),
        step(libc::BPF_RET | libc::BPF_K, 0, 0),
    ];
    let filter = libc::sock_fprog { len: steps.len() as u16, filter: steps.as_mut_ptr() };
    let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    (address.nl_family, address.nl_groups) = (libc::AF_NETLINK as u16, UDEV);
    let size = |n: usize| n as libc::socklen_t;
    // (the filter first: nothing else is ever in the queue)
    let ready = unsafe {
        let filter = (&raw const filter).cast();
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_ATTACH_FILTER, filter, size(size_of::<libc::sock_fprog>())) == 0
            && libc::bind(fd, (&raw const address).cast(), size(size_of::<libc::sockaddr_nl>())) == 0
    };
    if ready {
        Ok(socket)
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Whether something more comes before it was quiet for `QUIET_MS`.
fn soon(socket: &OwnedFd) -> bool {
    let mut one = libc::pollfd { fd: socket.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut one, 1, QUIET_MS) > 0 }
}

/// Waits for the next message; the drive in it, if it says that one came.
fn next(socket: &OwnedFd, buffer: &mut [u8]) -> io::Result<Option<String>> {
    let n = unsafe { libc::recv(socket.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len(), 0) };
    if n >= 0 {
        return Ok(drive(&buffer[..n as usize]));
    }
    match io::Error::last_os_error() {
        // (more came at once than the queue has room for: the drives in it are told when the next one comes)
        e if e.kind() == io::ErrorKind::Interrupted || e.raw_os_error() == Some(libc::ENOBUFS) => Ok(None),
        e => Err(e),
    }
}

/// The name in /dev of the drive with a file system that a message says has come, or was put into a reader that stays. (`udevadm trigger`
/// says "add" of what is there: such an event has SYNTH_UUID.)
fn drive(message: &[u8]) -> Option<String> {
    let number = |at: usize| Some(u32::from_ne_bytes(message.get(at..at + 4)?.try_into().ok()?) as usize);
    if !message.starts_with(b"libudev\0\xfe\xed\xca\xfe") {
        return None;
    }
    let (from, length) = (number(16)?, number(20)?);
    let lines: Vec<&str> =
        message.get(from..from.checked_add(length)?)?.split(|b| *b == 0).filter_map(|l| str::from_utf8(l).ok()).collect();
    let is = |line: &str| lines.contains(&line);
    let comes = is("ACTION=add") || is("ACTION=change") && is("DISK_MEDIA_CHANGE=1");
    let synthetic = lines.iter().any(|l| l.starts_with("SYNTH_UUID="));
    if !comes || synthetic || !is("SUBSYSTEM=block") || !is("ID_FS_USAGE=filesystem") {
        return None;
    }
    lines.iter().find_map(|l| l.strip_prefix("DEVNAME=")).map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message as udev sends it (struct monitor_netlink_header in systemd's device-monitor.c), with these lines.
    fn message(lines: &[&str]) -> Vec<u8> {
        let text: String = lines.iter().map(|l| format!("{l}\0")).collect();
        let mut b = b"libudev\0\xfe\xed\xca\xfe".to_vec();
        [40, 40, text.len() as u32].iter().for_each(|n| b.extend(n.to_ne_bytes()));
        b.extend(BLOCK.to_be_bytes());
        b.resize(40, 0);
        b.extend(text.as_bytes());
        b
    }

    const STICK: [&str; 5] =
        ["ACTION=add", "DEVPATH=/devices/x/block/sdb/sdb1", "SUBSYSTEM=block", "DEVNAME=/dev/sdb1", "ID_FS_USAGE=filesystem"];

    #[test]
    fn a_stick_that_comes_is_named() {
        assert_eq!(drive(&message(&STICK)).as_deref(), Some("/dev/sdb1"));
        let with = |line: usize, new: &str| {
            let mut lines = STICK.to_vec();
            lines[line] = new;
            drive(&message(&lines))
        };
        // a card put into a reader that stays, and other changes
        assert_eq!(with(0, "ACTION=change"), None);
        let card = [&["ACTION=change", "DISK_MEDIA_CHANGE=1"], &STICK[1..]].concat();
        assert_eq!(drive(&message(&card)).as_deref(), Some("/dev/sdb1"));
        assert_eq!(with(0, "ACTION=remove"), None);
        assert_eq!(with(2, "SUBSYSTEM=net"), None);
        // nothing to open on it: the disk that the partitions are on, swap, an encrypted one
        assert_eq!(with(4, "ID_PART_TABLE_TYPE=gpt"), None);
        assert_eq!(with(4, "ID_FS_USAGE=crypto"), None);
        // somebody asked udev for all there is
        assert_eq!(drive(&message(&[&STICK[..], &["SYNTH_UUID=0"]].concat())), None);
    }

    #[test]
    fn what_is_no_message_of_udevs_is_nothing() {
        let whole = message(&STICK);
        for n in 0..whole.len() {
            assert_eq!(drive(&whole[..n]), None, "cut at {n}");
        }
        assert_eq!(drive(b"add@/devices/x/block/sdb/sdb1\0ACTION=add\0SUBSYSTEM=block\0DEVNAME=sdb1\0"), None, "the kernel's own");
        for at in [16, 20] {
            let mut wild = whole.clone();
            wild[at..at + 4].fill(0xff);
            assert_eq!(drive(&wild), None);
        }
    }
}
