//! yggdrasil-appbytes: answers one question, how much each of the asker's apps received and sent since the computer started
//! (yggdrasil-appbytes.socket starts it with the connection as its input and output). It makes the table that counts when it is not
//! there. Whose apps are meant is what the kernel says of the connection, never what the asker says.

use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};

use labyrinth_appusage::appbytes::{answer, of_person, Counted, RULES, SETS, TABLE};
use labyrinth_appusage::counters::of_set;

const NFT: &str = "/usr/bin/nft";

/// The account at the other end of the connection on standard input.
fn asker() -> Option<u32> {
    let mut who: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let ok = unsafe { libc::getsockopt(0, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut who).cast(), &mut size) };
    (ok == 0).then_some(who.uid)
}

fn make() -> io::Result<()> {
    let mut nft = Command::new(NFT).args(["-f", "-"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?;
    let written = nft.stdin.take().map_or(Ok(()), |mut i| i.write_all(RULES.as_bytes()));
    nft.wait()?;
    written
}

fn counted(uid: u32) -> io::Result<Vec<Counted>> {
    let [received, sent] = SETS.map(|set| of_set(TABLE, set));
    let person = std::fs::metadata(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice"));
    // (somebody without a session has no apps)
    let person = person.map(|m| m.ino()).unwrap_or(0);
    Ok(of_person(&received?, &sent?, person))
}

fn main() {
    let Some(uid) = asker() else {
        eprintln!("yggdrasil-appbytes: started by yggdrasil-appbytes.socket, for one question");
        std::process::exit(2);
    };
    let all = match counted(uid) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => make().and_then(|()| counted(uid)),
        other => other,
    };
    match all {
        // (whoever asked may be gone)
        Ok(all) => drop(io::stdout().write_all(answer(&all).as_bytes())),
        Err(e) => {
            eprintln!("yggdrasil-appbytes: {e}");
            std::process::exit(1);
        }
    }
}
