//! Files saved in ~/ProtonDrive while the drive is off, from one start of the mount's service to the next. The unit's own lines
//! (data/proton-drive.service) are run in systemd's order, with stand-ins for rclone, fusermount3 and notify-send: no real mount,
//! service, rclone configuration or cache is touched, everything is in a temporary folder.
//!
//! The stand-in rclone refuses a folder that is not empty, as the real one does, and "mounts" by putting the drive's files into
//! the folder and a line into the copy of the mount table that MINOS_MOUNTINFO names. Its control connection is answered here, and so
//! is that of the rclone that asks the cloud before the mount.

#[path = "rclone/mod.rs"]
mod rclone;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use minos_core::fmt::{datetime, seconds};
use rclone::Rclone;

const RCLONE: &str = r#"#!/bin/bash
case "$1" in
  rcd)
    echo $$ > "$STANDIN/asking"
    ln -s "$STANDIN/cloud.sock" "${5#unix://}"
    exec sleep 60
    ;;
  mount)
    echo "$RCLONE_VFS_WRITE_BACK $RCLONE_VFS_HANDLE_CACHING" > "$STANDIN/settings"
    [ -e "$STANDIN/asking" ] && kill -0 "$(cat "$STANDIN/asking")" && { echo "Fatal error: two at once" >&2; exit 1; }
    [ -e "$STANDIN/no-login" ] && { echo "Fatal error: couldn't connect: login failed" >&2; exit 1; }
    # what a program saves while rclone signs in
    [ -e "$STANDIN/late" ] && mv "$STANDIN/late" "$3/late.txt"
    [ -z "$(ls -A "$3")" ] || { echo "Fatal error: directory is not empty: $3" >&2; exit 1; }
    cp -a "$STANDIN/drive/." "$3/"
    echo "40 22 0:99 / $3 rw,nosuid shared:20 - fuse.rclone $2 rw,user_id=1000" > "$MINOS_MOUNTINFO"
    ;;
  listremotes) sed -n 's/^\[\(.*\)\]$/\1:/p' "$HOME/.config/rclone/rclone.conf" ;;
esac
"#;

const FUSERMOUNT: &str = r#"#!/bin/bash
dir="${@: -1}"
[ -s "$MINOS_MOUNTINFO" ] || { echo "fusermount3: entry for $dir not found" >&2; exit 1; }
find "$dir" -mindepth 1 -delete
: > "$MINOS_MOUNTINFO"
"#;

// as the real one, it takes what starts with "-" for an option of its own up to a "--"
const NOTIFY: &str = r#"#!/bin/bash
[[ "$5" = -- || "$6" != -* ]] || { echo "Unknown option $6" >&2; exit 1; }
{ for a in "$@"; do printf '[%s]' "$a"; done; echo; } >> "$STANDIN/told"
"#;

/// Answers one question to rclone's control connection, and returns what was asked for.
fn answer(mut s: UnixStream, rclone: &mut Rclone) -> String {
    let mut asked = vec![];
    let (head, form) = loop {
        let mut part = [0; 4096];
        let n = s.read(&mut part).unwrap();
        asked.extend_from_slice(&part[..n]);
        let text = String::from_utf8(asked.clone()).unwrap();
        let whole = text.split_once("\r\n\r\n").filter(|(head, form)| head.ends_with(&format!("Content-Length: {}", form.len())));
        match whole {
            Some((head, form)) => break (head.to_string(), form.to_string()),
            None => assert!(n > 0, "{text}"),
        }
    };
    let bytes = |v: &str| v.split('%').skip(1).map(|b| u8::from_str_radix(b, 16).unwrap()).collect::<Vec<u8>>();
    let with: BTreeMap<String, OsString> = form
        .split('&')
        .filter_map(|f| f.split_once('='))
        .map(|(name, value)| (name.to_string(), OsString::from_vec(bytes(value))))
        .collect();
    let call = head.strip_prefix("POST /").and_then(|h| h.split(' ').next()).unwrap();
    let _ = match rclone.ask(call, &with) {
        Ok(v) => write!(s, "HTTP/1.0 200 OK\r\n\r\n{v}"),
        Err(e) => write!(s, "HTTP/1.0 500 Internal Server Error\r\n\r\n{}", serde_json::json!({ "error": e })),
    };
    call.to_string()
}

const CACHE: &str = ".cache/rclone";

struct World {
    dir: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("minos-folder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["bin", "standin/drive", "run", "home/.config/rclone", "home/ProtonDrive"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for (prog, body) in [("rclone", RCLONE), ("fusermount3", FUSERMOUNT), ("notify-send", NOTIFY)] {
            write_script(&dir.join("bin").join(prog), body);
        }
        fs::write(dir.join("mountinfo"), "").unwrap();
        let w = World { dir };
        w.remote(true);
        let (socket, no_login) = (UnixListener::bind(w.standin("cloud.sock")).unwrap(), w.standin("no-login"));
        let mut rclone = Rclone::new(&w.standin("drive"), &w.folder());
        std::thread::spawn(move || {
            for s in socket.incoming() {
                rclone.down = no_login.exists().then_some("couldn't connect: login failed");
                answer(s.unwrap(), &mut rclone);
            }
        });
        w
    }

    /// Whether rclone has the `proton` remote.
    fn remote(&self, there: bool) {
        let conf = if there { "[backup]\ntype = local\n\n[proton]\ntype = protondrive\n" } else { "[backup]\ntype = local\n" };
        fs::write(self.home().join(".config/rclone/rclone.conf"), conf).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn folder(&self) -> PathBuf {
        self.home().join("ProtonDrive")
    }

    fn standin(&self, name: &str) -> PathBuf {
        self.dir.join("standin").join(name)
    }

    fn save(&self, rel: &str, text: &str) {
        let p = self.folder().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// A change to a file of the drive that had the text `from`. rclone did not upload it before it ended, and its cache keeps it.
    fn unsent(&self, rel: &str, from: &str, text: &str) {
        let from = format!("{},1970-01-01 00:00:00 +0000 UTC", from.len());
        let record = format!(r#"{{"Size":{0},"Rs":[{{"Pos":0,"Size":{0}}}],"Fingerprint":"{from}","Dirty":true}}"#, text.len());
        for (part, text) in [("vfs", text), ("vfsMeta", record.as_str())] {
            let p = self.home().join(CACHE).join(part).join("proton").join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
    }

    /// What rclone's cache holds: the files and their records.
    fn cached(&self) -> Vec<String> {
        tree(&self.home().join(CACHE))
    }

    fn on_the_drive(&self, rel: &str, text: &str) {
        let p = self.standin("drive").join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        fs::File::options().write(true).open(p).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    }

    /// Whether the cloud has this file, and the folder shows it.
    fn has(&self, rel: &str, text: &str) -> bool {
        [self.standin("drive"), self.folder()].iter().all(|dir| fs::read_to_string(dir.join(rel)).is_ok_and(|t| t == text))
    }

    /// Runs the unit's lines of one kind in order; false when one without a leading "-" failed.
    fn lines(&self, kind: &str) -> bool {
        let unit = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("data/proton-drive.service")).unwrap();
        let unit = unit.replace("%h", &self.home().to_string_lossy()).replace("%t", &self.dir.join("run").to_string_lossy());
        for line in unit.lines().filter_map(|l| l.strip_prefix(kind)?.strip_prefix('=')) {
            let (may_fail, line) = line.strip_prefix('-').map_or((false, line), |l| (true, l));
            // read anew for each command
            let env = unit.lines().find_map(|l| l.strip_prefix("EnvironmentFile=-")).and_then(|p| fs::read_to_string(p).ok());
            let always = unit.lines().filter_map(|l| l.strip_prefix("Environment="));
            let mut words = line.split_whitespace();
            let prog = Path::new(words.next().unwrap());
            let bin = match prog.file_name().unwrap().to_str().unwrap() {
                "minos-cloud" => PathBuf::from(env!("CARGO_BIN_EXE_minos-cloud")),
                n @ ("rclone" | "fusermount3") => self.dir.join("bin").join(n),
                _ => prog.to_path_buf(),
            };
            let ok = Command::new(bin)
                .args(words)
                .env_clear()
                .env("HOME", self.home())
                .env("XDG_RUNTIME_DIR", self.dir.join("run"))
                .env("PATH", format!("{}:/usr/bin:/bin", self.dir.join("bin").display()))
                .env("STANDIN", self.dir.join("standin"))
                .env("MINOS_MOUNTINFO", self.dir.join("mountinfo"))
                .envs(always.chain(env.iter().flat_map(|e| e.lines())).filter_map(|l| l.split_once('=')))
                .stdin(std::process::Stdio::null())
                .status()
                .unwrap()
                .success();
            if !ok && !may_fail {
                return false;
            }
        }
        true
    }

    /// `systemctl start`: whether the drive came up.
    fn start(&self) -> bool {
        let up = self.lines("ExecStartPre") && self.lines("ExecStart");
        if up {
            // until the next start, which removes the socket
            let socket = UnixListener::bind(self.dir.join("run/rclone-proton.sock")).unwrap();
            let mut rclone = Rclone::new(&self.standin("drive"), &self.folder());
            rclone.queue = self.cached().iter().filter_map(|f| f.strip_prefix("vfs/proton/")).map(String::from).collect();
            let asked = self.standin("asked");
            std::thread::spawn(move || {
                for s in socket.incoming() {
                    let call = answer(s.unwrap(), &mut rclone);
                    if let Ok(mut f) = fs::File::options().create(true).append(true).open(&asked) {
                        let _ = writeln!(f, "{call}");
                    }
                }
            });
            self.lines("ExecStartPost");
        } else {
            self.lines("ExecStopPost");
        }
        up
    }

    fn stop(&self) {
        self.lines("ExecStop");
        self.lines("ExecStopPost");
    }

    /// The notifications shown once there are `n` (they come from a process of their own).
    fn told(&self, n: usize) -> Vec<String> {
        let t = Instant::now();
        loop {
            let v: Vec<String> = fs::read_to_string(self.standin("told")).unwrap_or_default().lines().map(String::from).collect();
            if v.len() >= n || t.elapsed() > Duration::from_secs(20) {
                assert_eq!(v.len(), n, "{v:?}, the home has {:?}", tree(&self.home()));
                return v;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether no file is in the home but the drive's own and the settings, once the process that brings them in is through.
    fn nothing_aside(&self) {
        let t = Instant::now();
        loop {
            let files = tree(&self.home()).into_iter().filter(|n| self.home().join(n).is_file());
            let left: Vec<String> = files.filter(|n| !n.starts_with("ProtonDrive/") && !n.starts_with(".config/")).collect();
            if left.is_empty() {
                return;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "{left:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Every file and empty folder below `dir`.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) && fs::read_dir(e.path()).is_ok_and(|mut d| d.next().is_some()) {
                walk(&e.path(), base, out);
            } else {
                out.push(e.path().strip_prefix(base).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn files_saved_while_the_drive_was_off_are_in_it_once_it_is_on() {
    let w = World::new("in");
    w.on_the_drive("there.txt", "on the drive");
    w.on_the_drive("Docs/report.txt", "the drive's report");
    w.on_the_drive("Docs/same.txt", "the same");
    w.save("Docs/report.txt", "my report");
    w.save("Docs/same.txt", "the same");
    w.save("Docs/new.txt", "new");
    fs::create_dir_all(w.folder().join("Empty/Folder")).unwrap();

    assert!(w.start(), "the drive comes up though something was saved in its folder");
    let told = w.told(1);
    assert!(w.has("there.txt", "on the drive"));
    assert!(w.has("Docs/new.txt", "new"));
    assert!(w.has("Docs/report.txt", "the drive's report"), "nothing on the drive is replaced");
    let beside: Vec<String> = tree(&w.folder()).into_iter().filter(|n| n.contains("(conflict from ")).collect();
    assert_eq!(beside.len(), 1, "only the file that differs is there twice: {beside:?}");
    assert!(w.has(&beside[0], "my report"));
    assert!(w.folder().join("Empty/Folder").is_dir(), "whole, with its folders");
    assert!(told[0].contains("[Proton Drive]") && told[0].contains("3 files"), "{told:?}");
    // nothing is left aside, and nothing of it is in the way of the next start
    w.nothing_aside();
    assert!(w.lines("ExecStartPre"));
    assert!(w.has("there.txt", "on the drive"), "a drive that is on is no folder to be emptied");
    w.stop();
    assert!(w.start());
    assert!(w.has("Docs/new.txt", "new"));
    w.told(1);
}

#[test]
fn a_file_whose_name_looks_like_an_option_is_told_too() {
    let w = World::new("dash");
    w.save("-notes.txt", "my notes");
    assert!(w.start());
    assert!(w.told(1)[0].ends_with("[-notes.txt is in the drive now. You saved it while the drive was off.]"));
}

#[test]
fn a_start_that_fails_leaves_the_files_where_they_were_saved() {
    let w = World::new("fails");
    w.save("Docs/report.txt", "my report");
    fs::write(w.standin("no-login"), "").unwrap();
    // three starts in a row, as Restart=on-failure makes them
    for _ in 0..3 {
        assert!(!w.start());
        assert_eq!(tree(&w.folder()), ["Docs/report.txt"], "still there to be opened while the drive is off");
    }
    fs::remove_file(w.standin("no-login")).unwrap();
    assert!(w.start());
    w.told(1);
    assert!(w.has("Docs/report.txt", "my report"));
}

#[test]
fn a_file_saved_during_a_start_goes_in_with_the_next_one() {
    let w = World::new("late");
    w.save("first.txt", "first");
    fs::write(w.standin("late"), "late").unwrap();
    assert!(!w.start(), "rclone finds the folder not empty again");
    assert!(w.start());
    let told = w.told(1);
    assert!(w.has("first.txt", "first") && w.has("late.txt", "late"));
    assert!(told[0].contains("2 files"), "{told:?}");
}

#[test]
fn an_upload_that_rclone_did_not_finish_stays_with_it_when_the_cloud_still_has_what_was_changed() {
    let w = World::new("stays");
    w.on_the_drive("Docs/report.txt", "the old report");
    w.unsent("Docs/report.txt", "the old report", "the new report");
    assert!(w.start(), "the rclone that asked the cloud has ended before the mount starts");
    assert_eq!(w.cached(), ["vfs/proton/Docs/report.txt", "vfsMeta/proton/Docs/report.txt"]);
    assert_eq!(fs::read_to_string(w.standin("settings")).unwrap(), "5s 0\n", "none goes up before the drive is on");
    assert!(fs::symlink_metadata(w.dir.join("run/rclone-proton-ahead.sock")).is_err(), "nothing is left of the one that asked");
    // though nothing else waits, somebody looks after it: rclone would show it with its old length once it is up
    let t = Instant::now();
    while !fs::read_to_string(w.standin("asked")).unwrap_or_default().contains("vfs/queue-set-expiry") {
        assert!(t.elapsed() < Duration::from_secs(20), "nobody opens it");
        std::thread::sleep(Duration::from_millis(50));
    }
    w.told(0);
    w.stop();
    // nothing waits any more: nobody is asked, and the drive uploads as it always does
    fs::remove_dir_all(w.home().join(CACHE)).unwrap();
    fs::remove_file(w.standin("asking")).unwrap();
    assert!(w.start());
    assert!(!w.standin("asking").exists());
    assert_eq!(fs::read_to_string(w.standin("settings")).unwrap(), " 0\n");
}

/// Each of the unit's commands gets this time. When it is over while many uploads wait on a bad line, the drive never comes on.
#[test]
fn the_unit_gives_a_slow_start_its_time() {
    let unit = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("data/proton-drive.service")).unwrap();
    let time = unit.lines().find_map(|l| l.strip_prefix("TimeoutStartSec=")?.strip_suffix("min")?.parse::<u32>().ok());
    assert!(time.is_some_and(|min| min >= 10), "{time:?}");
}

#[test]
fn an_upload_that_rclone_did_not_finish_goes_in_beside_what_another_computer_saved() {
    let w = World::new("beside");
    w.on_the_drive("Docs/report.txt", "the report of another computer");
    w.unsent("Docs/report.txt", "the old report", "the new report");
    assert!(w.start());
    assert!(w.told(1)[0].contains(r#"1 file got "conflict" in the name"#));
    assert!(w.has("Docs/report.txt", "the report of another computer"));
    let beside: Vec<String> = tree(&w.folder()).into_iter().filter(|n| n.contains("(conflict from ")).collect();
    assert!(beside.len() == 1 && w.has(&beside[0], "the new report"), "{beside:?}");
    w.nothing_aside();
}

#[test]
fn while_the_cloud_cannot_be_asked_the_uploads_stay_as_they_are_and_the_drive_off() {
    let w = World::new("no-answer");
    w.on_the_drive("Docs/report.txt", "the report of another computer");
    w.unsent("Docs/report.txt", "the old report", "the new report");
    w.save("Docs/note.txt", "saved while the drive was off");
    fs::write(w.standin("no-login"), "").unwrap();
    let before = tree(&w.home());
    for _ in 0..2 {
        assert!(!w.start());
        assert_eq!(tree(&w.home()), before);
        assert!(!w.standin("settings").exists(), "rclone would upload it over the other one");
    }
    fs::remove_file(w.standin("no-login")).unwrap();
    assert!(w.start());
    w.nothing_aside();
    assert!(w.has("Docs/report.txt", "the report of another computer") && w.has("Docs/note.txt", "saved while the drive was off"));
}

#[test]
fn a_synced_copy_without_the_remote_is_never_touched() {
    let w = World::new("synced");
    w.remote(false);
    w.save("Docs/report.txt", "kept in sync by another program");
    assert!(!w.start(), "rclone does not mount over it, and that is right");
    assert_eq!(tree(&w.folder()), ["Docs/report.txt"]);
    w.nothing_aside();
}

/// Writes an executable script with `install -m 755`, a program of its own: another test's program started meanwhile would inherit
/// a handle this process has open for writing, and running the script then fails with "Text file busy" (ETXTBSY).
fn write_script(path: &Path, text: &str) {
    let src = path.with_extension("script-text");
    fs::write(&src, text).unwrap();
    let ok = Command::new("install").args(["-m", "755"]).arg(&src).arg(path).status().is_ok_and(|s| s.success());
    let _ = fs::remove_file(&src);
    assert!(ok, "install could not write {}", path.display());
}
