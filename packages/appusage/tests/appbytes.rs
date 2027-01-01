//! yggdrasil-appbytes with the real nft and the kernel's own counting, in a network of the test's own: `unshare` starts this test
//! program again inside it. Skipped where that is not possible (no nft or user namespaces, or no session's cgroup folder).

use std::io::Read;
use std::net::UdpSocket;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};

/// One question, as the socket's service gets it: the connection is its input and output.
fn asked() -> serde_json::Value {
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    let theirs = OwnedFd::from(theirs);
    let mut helper = Command::new(env!("CARGO_BIN_EXE_yggdrasil-appbytes"))
        .stdin(Stdio::from(theirs.try_clone().unwrap()))
        .stdout(Stdio::from(theirs))
        .spawn()
        .unwrap();
    assert!(helper.wait().unwrap().success());
    let mut said = String::new();
    ours.read_to_string(&mut said).unwrap();
    serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"))
}

/// The number of the fifth folder of this process's place in the cgroup tree, when it is in a person's session.
fn folder() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let parts: Vec<&str> = text.trim().strip_prefix("0::/")?.split('/').collect();
    let mine = format!("user-{}.slice", unsafe { libc::getuid() });
    let own = parts.len() >= 5 && parts[0] == "user.slice" && parts[1] == mine;
    std::fs::metadata(format!("/sys/fs/cgroup/{}", parts[..5.min(parts.len())].join("/"))).ok().filter(|_| own).map(|m| m.ino())
}

#[test]
fn the_kernel_counts_what_an_app_sends() {
    let own_network = ["--user", "--map-current-user", "--keep-caps", "--net"];
    let possible =
        Command::new("unshare").args(own_network).args(["nft", "list", "ruleset"]).stderr(Stdio::null()).stdout(Stdio::null()).status();
    if folder().is_none() || !possible.is_ok_and(|s| s.success()) {
        eprintln!("skipped: no session's cgroup folder, or no network of our own with nft");
        return;
    }
    let me = std::env::current_exe().unwrap();
    let ran = Command::new("unshare").args(own_network).arg(me).args(["--exact", "inside", "--ignored", "--nocapture"]).output().unwrap();
    assert!(ran.status.success(), "{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
}

#[test]
#[ignore = "the part of the test above that runs in its own network"]
fn inside() {
    for args in ["link set lo up", "link add out0 type dummy", "addr add 10.0.0.1/24 dev out0", "link set out0 up"] {
        assert!(Command::new("ip").args(args.split(' ')).status().unwrap().success(), "ip {args}");
    }
    let first = asked();
    assert_eq!(first, serde_json::json!([]), "the table is made, and nothing was sent yet");
    let out = UdpSocket::bind("10.0.0.1:0").unwrap();
    let send = |to: &str| (0..50).for_each(|_| assert_eq!(out.send_to(&[7; 1000], to).unwrap(), 1000));
    // (the neighbour is not there: a second address of the interface's own network would wait for it, so it is named by hand)
    let known = ["neigh", "add", "10.0.0.2", "lladdr", "02:00:00:00:00:02", "dev", "out0"];
    assert!(Command::new("ip").args(known).status().unwrap().success());
    send("10.0.0.2:9");
    // what stays in the computer does not count
    send("10.0.0.1:9");
    let all = asked();
    let mine = all.as_array().unwrap().iter().find(|c| c[0].as_u64() == folder()).unwrap_or_else(|| panic!("{all}"));
    // each with its headers: 20 for the address, 8 for the port
    assert_eq!((&mine[1], &mine[2]), (&0.into(), &(50 * 1028).into()), "{mine}");
    send("10.0.0.2:9");
    assert_eq!(asked()[0][2], 100 * 1028, "one table, counted once, that goes on");
}
