//! Whether a hibernated system has a disk open, asked before Minos opens it (YGG-560). Such a system comes back with its file
//! systems as its memory knew them, and what was changed in them meanwhile damages it; opening a disk is enough for that. The
//! operating system's `labyrinth-hibernated` knows the answer (docs/CONTRACTS.md). Where it is not installed nothing is asked.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

/// It answers within nine seconds, or says itself that a disk does not.
const PATIENCE: Duration = Duration::from_secs(15);
/// More bytes than any answer has. What comes after them is not read.
const LONGEST: u64 = 64 << 10;
/// How many characters of a reason are shown.
const REASON: usize = 300;

/// Why a disk is not simply opened, with the reason ("" when the program gave none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doubt {
    /// A hibernated system has it open: it must not be opened here.
    InUse(String),
    /// It cannot be told, so the person is asked.
    Unknown(String),
}

/// The system's program (`MINOS_HIBERNATED` names another, for tests).
fn program() -> PathBuf {
    std::env::var_os("MINOS_HIBERNATED").map_or_else(|| "/usr/bin/labyrinth-hibernated".into(), PathBuf::from)
}

/// Whether anything is asked on this system.
pub fn asks() -> bool {
    program().exists()
}

/// Whether the disk `device` may be opened, which can take `PATIENCE` to say. It must not be mounted yet.
pub fn ask(device: &Path) -> Result<(), Doubt> {
    ask_with(Path::new("pkexec"), &program(), device, PATIENCE)
}

fn ask_with(pkexec: &Path, program: &Path, device: &Path, patience: Duration) -> Result<(), Doubt> {
    if !program.exists() {
        return Ok(());
    }
    let mut look = Command::new(pkexec);
    look.arg("--disable-internal-agent").args([program, device]);
    let mut look = match look.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(e) => return Err(Doubt::Unknown(format!("pkexec could not be started: {e}"))),
    };
    let (tell, told) = channel();
    // pkexec is root by then and cannot be stopped from here: this thread stays until it ends, also when nobody waits any more
    std::thread::spawn(move || {
        let mut said = vec![];
        if let Some(out) = look.stdout.take() {
            let _ = out.take(LONGEST).read_to_end(&mut said);
        }
        let code = look.wait().ok().and_then(|s| s.code());
        let _ = tell.send((code, said));
    });
    match told.recv_timeout(patience) {
        Ok((code, said)) => read(code, &String::from_utf8_lossy(&said)),
        Err(_) => Err(Doubt::Unknown(format!("the check took longer than {} seconds", PATIENCE.as_secs()))),
    }
}

/// What it said: a word on the first line and the reason on the second. Anything but its four words, or an end that was not a good
/// one, is no answer.
fn read(code: Option<i32>, said: &str) -> Result<(), Doubt> {
    let mut lines = said.lines();
    let (word, why) = (lines.next(), plain(lines.next().unwrap_or_default()));
    match (code, word) {
        (Some(0), Some("none" | "other")) => Ok(()),
        (Some(0), Some("image")) => Err(Doubt::InUse(why)),
        (Some(0), Some("unknown")) => Err(Doubt::Unknown(why)),
        (Some(0), _) => Err(Doubt::Unknown("the check gave an answer that Minos does not know".into())),
        (Some(code), _) => Err(Doubt::Unknown(format!("the check ended with exit code {code}"))),
        (None, _) => Err(Doubt::Unknown("the check was stopped".into())),
    }
}

/// A reason as it is shown. The names in it come from the disk, so they can hold anything.
fn plain(why: &str) -> String {
    let words = why.split(|c: char| c.is_control() || c.is_whitespace()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    match words.char_indices().nth(REASON) {
        Some((end, _)) => format!("{}…", &words[..end]),
        None => words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::script;
    use std::time::Instant;

    fn unknown(why: &str) -> Result<(), Doubt> {
        Err(Doubt::Unknown(why.into()))
    }

    #[test]
    fn every_answer_is_read_as_the_contract_has_it() {
        let why = "the system on it is hibernated: /dev/sdb3 holds what was open";
        assert_eq!(read(Some(0), "none\n"), Ok(()));
        assert_eq!(read(Some(0), "other\n"), Ok(()));
        assert_eq!(read(Some(0), "other"), Ok(()));
        assert_eq!(read(Some(0), &format!("image\n{why}\n")), Err(Doubt::InUse(why.into())));
        assert_eq!(read(Some(0), &format!("unknown\n{why}\nand more\n")), unknown(why));
        assert_eq!(read(Some(0), "image"), Err(Doubt::InUse("".into())), "the reason is missing");
        assert_eq!(read(Some(0), "unknown\n"), unknown(""));
        for said in ["", "\n", "\nnone\n", "None\n", "nonesuch\n", "none of them\n", " other\n", "noneother", "\0none\n", "error: none\n"] {
            assert_eq!(read(Some(0), said), unknown("the check gave an answer that Minos does not know"), "{said:?}");
        }
        assert_eq!(read(Some(0), &"none".repeat(100_000)), unknown("the check gave an answer that Minos does not know"));
        // what is said counts only when it ended well: 2 for something that is no disk, 126 and 127 from pkexec
        for code in 1..=255 {
            for said in ["none\n", "other\n", "image\nx\n", ""] {
                assert_eq!(read(Some(code), said), unknown(&format!("the check ended with exit code {code}")), "{said:?}");
            }
        }
        assert_eq!(read(None, "none\n"), unknown("the check was stopped"));
    }

    #[test]
    fn a_reason_is_plain_text_and_not_too_long() {
        assert_eq!(read(Some(0), "unknown\n  a\tb\u{1b}[31m\u{0}c  \n"), unknown("a b [31m c"));
        let Err(Doubt::InUse(why)) = read(Some(0), &format!("image\n{}\n", "ü".repeat(100_000))) else { panic!("it is in use") };
        assert_eq!(why, "ü".repeat(300) + "…");
        assert_eq!(read(Some(0), &format!("unknown\n{}\n", "x".repeat(300))), unknown(&"x".repeat(300)));
    }

    /// A folder of its own for a stand-in for pkexec, which does `body`; the program it is to start is there too.
    fn stand_in(name: &str, body: &str) -> (PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("minos-hibernated-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("labyrinth-hibernated"), "").unwrap();
        let pkexec = script(&d, "pkexec", &format!("#!/bin/sh\n[ \"$1\" = settle ] && exit\ncd \"${{0%/*}}\"\n{body}\n"));
        (d, pkexec)
    }

    #[test]
    fn it_is_asked_as_the_contract_says() {
        let (d, pkexec) = stand_in("call", "echo \"$# $*\" > asked; cat > input; echo 'said here' >&2; echo image; echo \"it is $3\"");
        let program = d.join("labyrinth-hibernated");
        let said = ask_with(&pkexec, &program, Path::new("/dev/sdb1"), Duration::from_secs(15));
        assert_eq!(said, Err(Doubt::InUse("it is /dev/sdb1".into())));
        let asked = std::fs::read_to_string(d.join("asked")).unwrap();
        assert_eq!(asked, format!("3 --disable-internal-agent {} /dev/sdb1\n", program.display()));
        assert_eq!(std::fs::read(d.join("input")).unwrap(), b"", "it gets no input");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_the_program_nothing_is_asked_and_without_pkexec_nothing_is_known() {
        let (d, pkexec) = stand_in("none", "echo x > asked; echo image");
        assert_eq!(ask_with(&pkexec, &d.join("not-installed"), Path::new("/dev/sdb1"), Duration::from_secs(15)), Ok(()));
        assert!(!d.join("asked").exists(), "pkexec was started");
        let Err(Doubt::Unknown(why)) =
            ask_with(&d.join("no-pkexec"), &d.join("labyrinth-hibernated"), Path::new("/dev/sdb1"), Duration::from_secs(15))
        else {
            panic!("nothing is known")
        };
        assert!(why.starts_with("pkexec could not be started: "), "{why}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Waits until the stand-in that wrote its process id into `d` is gone: one that has ended and that nobody collects stays.
    fn gone(d: &Path) {
        let t = Instant::now();
        let mut state = "it did not start".to_string();
        while t.elapsed() < Duration::from_secs(20) {
            if let Some(pid) = std::fs::read_to_string(d.join("pid")).ok().filter(|p| p.ends_with('\n')) {
                match std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())) {
                    Ok(s) => state = s,
                    Err(_) => return,
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("it stays: {state}");
    }

    #[test]
    fn nobody_waits_longer_than_that_and_it_is_collected_all_the_same() {
        let (d, pkexec) = stand_in("slow", "echo $$ > pid; sleep 3; echo none");
        let t = Instant::now();
        let said = ask_with(&pkexec, &d.join("labyrinth-hibernated"), Path::new("/dev/sdb1"), Duration::from_millis(200));
        assert!(t.elapsed() < Duration::from_millis(2500), "it was waited for: {} ms", t.elapsed().as_millis());
        assert_eq!(said, unknown("the check took longer than 15 seconds"));
        gone(&d);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_answer_without_end_is_not_read_to_its_end() {
        let (d, pkexec) = stand_in("endless", "echo $$ > pid; exec yes none");
        let said = ask_with(&pkexec, &d.join("labyrinth-hibernated"), Path::new("/dev/sdb1"), Duration::from_secs(15));
        assert_eq!(said, unknown("the check was stopped"));
        gone(&d);
        let _ = std::fs::remove_dir_all(&d);
    }
}
