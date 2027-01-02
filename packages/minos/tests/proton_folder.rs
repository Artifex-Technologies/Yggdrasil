//! Files saved in the folder of a cloud drive while it is off, from one start of the mount's service to the next: of Proton Drive
//! (data/proton-drive.service), and of a drive that Settings added (the unit it writes, and Minos' data/yggdrasil-cloud-.service.d for
//! all of them). The unit's own lines are run in systemd's order, with stand-ins for rclone, fusermount3 and notify-send: no real mount,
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
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use minos_core::drives::CloudDrive;
use minos_core::fmt::{datetime, seconds};
use minos_core::uploads;
use rclone::Rclone;
use yggdrasil_clouddrives::{self as cd, Drive, Kind};

const RCLONE: &str = r#"#!/bin/bash
case "$1" in
  rcd)
    [ -z "$RCLONE_RC$RCLONE_RC_ADDR$RCLONE_RC_NO_AUTH" ] || { echo "CRITICAL: Don't supply --rc flag when using rcd" >&2; exit 1; }
    [ -e "$STANDIN/asking" ] && kill -0 "$(cat "$STANDIN/asking")" && { echo "CRITICAL: two at once" >&2; exit 1; }
    echo $$ > "$STANDIN/asking"
    # what the person does while the cloud is asked
    [ -e "$STANDIN/meanwhile" ] && (cd "$HOME" && bash "$STANDIN/meanwhile")
    ln -s "$STANDIN/cloud.sock" "${5#unix://}"
    exec sleep 60
    ;;
  mount)
    echo "$RCLONE_VFS_WRITE_BACK $RCLONE_VFS_HANDLE_CACHING" > "$STANDIN/settings"
    echo "$RCLONE_RC $RCLONE_RC_ADDR $RCLONE_RC_NO_AUTH" > "$STANDIN/connection"
    [ -e "$STANDIN/asking" ] && kill -0 "$(cat "$STANDIN/asking")" && { echo "Fatal error: two at once" >&2; exit 1; }
    [ -e "$STANDIN/no-login" ] && { echo "Fatal error: couldn't connect: login failed" >&2; exit 1; }
    # what a program saves while rclone signs in
    [ -e "$STANDIN/late" ] && mv "$STANDIN/late" "$3/late.txt"
    [ -z "$(ls -A "$3")" ] || { echo "Fatal error: directory is not empty: $3" >&2; exit 1; }
    cp -a "$STANDIN/drive/." "$3/"
    echo "$RCLONE_CACHE_DIR" > "$STANDIN/cache"
    # an alias is called by what it stands for
    [ -e "$STANDIN/source" ] && source=$(cat "$STANDIN/source")
    echo "40 22 0:99 / $(readlink -f "$3") rw,nosuid shared:20 - fuse.rclone ${source:-$2} rw,user_id=$EUID" > "$MINOS_MOUNTINFO"
    ;;
  listremotes) sed -n 's/^\[\(.*\)\]$/\1:/p' "$HOME/.config/rclone/rclone.conf" ;;
esac
"#;

const FUSERMOUNT: &str = r#"#!/bin/bash
dir="${@: -1}"
[ -s "$MINOS_MOUNTINFO" ] || { echo "fusermount3: entry for $dir not found" >&2; exit 1; }
find -H "$dir" -mindepth 1 -delete
: > "$MINOS_MOUNTINFO"
"#;

// as the real one, it takes what starts with "-" for an option of its own up to a "--"
const NOTIFY: &str = r#"#!/bin/bash
[[ "$5" = -- || "$6" != -* ]] || { echo "Unknown option $6" >&2; exit 1; }
printf -v said '[%s]' "$@"
# (in one piece: a test may read it at any moment)
printf '%s\n' "$said" >> "$STANDIN/told"
"#;

/// Only `systemctl --user show -p Id -p ActiveState -p UnitFileState UNIT...`. A test writes the state of a unit into a file.
const SYSTEMCTL: &str = r#"#!/bin/bash
[ "$2" = show ] || exit 1
for unit in "${@:9}"; do
  printf 'Id=%s\nActiveState=%s\nUnitFileState=\n\n' "$unit" "$(cat "$STANDIN/$unit" 2>/dev/null || echo inactive)"
done
"#;

/// Answers one question to rclone's control connection, and writes down in `log` what was asked for.
fn answer(mut s: UnixStream, rclone: &mut Rclone, log: &Path) {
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
    // before the answer: the program that asked may be through with it, and a test reads this then
    if let Ok(mut f) = fs::File::options().create(true).append(true).open(log) {
        let _ = writeln!(f, "{call}");
    }
    let _ = match rclone.ask(call, &with) {
        Ok(v) => write!(s, "HTTP/1.0 200 OK\r\n\r\n{v}"),
        Err(e) => write!(s, "HTTP/1.0 500 Internal Server Error\r\n\r\n{}", serde_json::json!({ "error": e })),
    };
}

const CACHE: &str = ".cache/rclone";
/// In there: the cache of a drive that is an alias, and what rclone calls the files of [`World::alias`].
const OWN: &str = "minos-cloud-caches/a_b-c";
const SHARED: &str = "big/Team/Shared";

/// A new folder on another file system than `w` is on.
fn other_disk(w: &World, name: &str) -> Option<PathBuf> {
    let disk = PathBuf::from(format!("/dev/shm/minos-{name}-{}", std::process::id()));
    if fs::create_dir(&disk).is_err() || fs::metadata(&disk).unwrap().dev() == fs::metadata(&w.dir).unwrap().dev() {
        eprintln!("skipped: there is no second file system");
        let _ = fs::remove_dir(&disk);
        return None;
    }
    Some(disk)
}

struct World {
    dir: PathBuf,
    drive: Drive,
    /// What its cloud can that Proton Drive cannot, and the other way round.
    can: fn(&mut Rclone),
}

impl World {
    fn new(name: &str) -> World {
        let w = World::with(name, cd::proton_drive, |_| {});
        fs::create_dir_all(w.folder()).unwrap();
        w
    }

    /// A drive that Settings added and mounted once: its folder is ~/`folder`, and its unit is there.
    fn other(name: &str, folder: &str, can: fn(&mut Rclone)) -> World {
        let folder = folder.to_string();
        let mount = move |home: &Path| Kind::Remote { provider: "drive".into(), mount: home.join(folder) };
        let w = World::with(name, |home| Drive { name: NAME.into(), kind: mount(home) }, can);
        cd::save(&w.paths(), std::slice::from_ref(&w.drive)).unwrap();
        // every program of the desktop writes this at its first start
        fs::write(w.paths().list.with_file_name(".moved-from-labyrinth"), "2\n").unwrap();
        w.write_unit();
        w
    }

    /// The same for an alias of a folder of the remote "big".
    fn alias(name: &str) -> World {
        let mut w = World::other(name, STANDARD, |r| r.alias = Some(("big", "/Team/Shared")));
        w.drive.kind = Kind::Remote { provider: "alias".into(), mount: w.folder() };
        cd::save(&w.paths(), std::slice::from_ref(&w.drive)).unwrap();
        fs::write(w.standin("source"), "big:Team/Shared").unwrap();
        w
    }

    /// That remote as a drive.
    fn big(&self) -> Drive {
        Drive { name: "big".into(), kind: Kind::Remote { provider: "drive".into(), mount: self.home().join("Cloud/big") } }
    }

    fn with(name: &str, drive: impl FnOnce(&Path) -> Drive, can: fn(&mut Rclone)) -> World {
        let dir = std::env::temp_dir().join(format!("minos-folder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["bin", "standin/drive", "run", "home/.config/rclone"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for (prog, body) in [("rclone", RCLONE), ("fusermount3", FUSERMOUNT), ("notify-send", NOTIFY), ("systemctl", SYSTEMCTL)] {
            write_script(&dir.join("bin").join(prog), body);
        }
        fs::write(dir.join("mountinfo"), "").unwrap();
        let w = World { drive: drive(&dir.join("home")), dir, can };
        w.remote(true);
        w.answers();
        w
    }

    /// From now on the rclone that asks the cloud before the mount is answered for this drive.
    fn answers(&self) {
        let _ = fs::remove_file(self.standin("cloud.sock"));
        let socket = UnixListener::bind(self.standin("cloud.sock")).unwrap();
        let (no_login, log, mut rclone) = (self.standin("no-login"), self.standin("asked-login"), self.rclone());
        std::thread::spawn(move || {
            for s in socket.incoming() {
                rclone.down = no_login.exists().then_some("couldn't connect: login failed");
                answer(s.unwrap(), &mut rclone, &log);
            }
        });
    }

    fn rclone(&self) -> Rclone {
        let mut rclone = Rclone::new(&self.standin("drive"), &self.folder());
        rclone.name = self.drive.name.clone();
        (self.can)(&mut rclone);
        rclone
    }

    fn paths(&self) -> cd::Paths {
        let config = self.home().join(".config");
        let list = config.join("yggdrasil").join(cd::LIST_FILE);
        cd::Paths { list, units: config.join("systemd/user"), home: self.home(), run: self.dir.join("run") }
    }

    fn write_unit(&self) {
        cd::write_unit(&self.paths(), &self.drive, Path::new("/usr/bin/rclone"), Path::new("/usr/bin/fusermount3")).unwrap();
    }

    /// The unit as systemd reads it, with the lines of Minos' drop-in after its own.
    fn unit(&self) -> String {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let unit = self.drive.unit().unwrap();
        let text = if self.drive.is_proton() {
            fs::read_to_string(data.join(&unit)).unwrap()
        } else {
            let drop_in = fs::read_dir(data.join("yggdrasil-cloud-.service.d")).into_iter().flatten().flatten();
            let drop_in = drop_in.map(|e| fs::read_to_string(e.path()).unwrap()).collect::<String>();
            fs::read_to_string(self.paths().units.join(&unit)).unwrap() + &drop_in
        };
        let text = text.replace("%h", &self.home().to_string_lossy()).replace("%t", &self.dir.join("run").to_string_lossy());
        text.replace("%p", unit.strip_suffix(".service").unwrap()).replace("/usr/bin/minos-cloud", env!("CARGO_BIN_EXE_minos-cloud"))
    }

    /// A program with the unit's environment, and everything else in here.
    fn command(&self, program: &str) -> Command {
        let program = Path::new(program);
        let mut c = Command::new(match program.file_name().unwrap().to_str().unwrap() {
            n @ ("rclone" | "fusermount3") => self.dir.join("bin").join(n),
            _ => program.to_path_buf(),
        });
        c.env_clear()
            .env("HOME", self.home())
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.dir.join("bin").display()))
            .env("STANDIN", self.dir.join("standin"))
            .env("MINOS_MOUNTINFO", self.dir.join("mountinfo"))
            .stdin(std::process::Stdio::null());
        c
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
        self.drive.path().to_path_buf()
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
        self.unsent_in("", &self.drive.name, rel, from, text);
    }

    /// The same in the cache `cache`, where the drive's files have this name. A new file is from nothing.
    fn unsent_in(&self, cache: &str, name: &str, rel: &str, from: &str, text: &str) {
        let from = if from.is_empty() { String::new() } else { format!("{},1970-01-01 00:00:00 +0000 UTC", from.len()) };
        let record = format!(r#"{{"Size":{0},"Rs":[{{"Pos":0,"Size":{0}}}],"Fingerprint":"{from}","Dirty":true}}"#, text.len());
        for (part, text) in [("vfs", text), ("vfsMeta", record.as_str())] {
            let p = self.home().join(CACHE).join(cache).join(part).join(name).join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
    }

    /// A copy in rclone's cache of what the cloud has: `OWN/` before its name is in the drive's own.
    fn seen(&self, file: &str) {
        let (cache, file) = file.strip_prefix(OWN).map_or(("", file), |file| (OWN, &file[1..]));
        for (part, text) in [("vfs", "a film"), ("vfsMeta", r#"{"Size":6,"Rs":[{"Pos":0,"Size":6}],"Dirty":false}"#)] {
            let p = self.home().join(CACHE).join(cache).join(part).join(file);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
    }

    /// The cache that the mount's rclone was told to take, the last time. Empty: the usual one.
    fn rclones_cache(&self) -> PathBuf {
        fs::read_to_string(self.standin("cache")).unwrap().trim_end().into()
    }

    /// What rclone's cache holds: the files and their records.
    fn cached(&self) -> Vec<String> {
        tree(&self.home().join(CACHE))
    }

    /// The files and records in the cache that all drives share, without those of an alias.
    fn shared(&self) -> Vec<String> {
        let mut all = self.cached();
        all.retain(|f| !f.starts_with("minos-") && self.home().join(CACHE).join(f).is_file());
        all
    }

    fn cache_is_empty(&self) -> bool {
        self.cached().iter().all(|f| self.home().join(CACHE).join(f).is_dir())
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
        let unit = self.unit();
        for line in unit.lines().filter_map(|l| l.strip_prefix(kind)?.strip_prefix('=')) {
            let (may_fail, line) = line.strip_prefix('-').map_or((false, line), |l| (true, l));
            // read anew for each command
            let env = unit.lines().find_map(|l| l.strip_prefix("EnvironmentFile=-")).and_then(|p| fs::read_to_string(p).ok());
            let always = unit.lines().filter_map(|l| l.strip_prefix("Environment="));
            let words = words(line);
            let ok = self
                .command(&words[0])
                .args(&words[1..])
                .envs(always.chain(env.iter().flat_map(|e| e.lines())).filter_map(|l| l.split_once('=')))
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
            let name = if self.drive.is_proton() { "rclone-proton.sock".into() } else { format!("yggdrasil-cloud-{NAME}.sock") };
            let socket = UnixListener::bind(self.dir.join("run").join(name)).unwrap();
            let mut rclone = self.rclone();
            let cache = [format!("vfs/{}/", self.drive.name), format!("{OWN}/vfs/{SHARED}/")];
            let queued = |f: &String| cache.iter().find_map(|c| f.strip_prefix(c)).map(String::from);
            if rclone.queue.is_empty() {
                rclone.queue = self.cached().iter().filter_map(queued).collect();
            }
            let asked = self.standin("asked");
            std::thread::spawn(move || {
                for s in socket.incoming() {
                    answer(s.unwrap(), &mut rclone, &asked);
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
        // systemd ends whatever is left of the unit then
        let ours = format!("STANDIN={}", self.dir.join("standin").display());
        for p in fs::read_dir("/proc").unwrap().flatten() {
            let env = fs::read(p.path().join("environ")).unwrap_or_default();
            if let (true, Ok(pid)) = (env.split(|b| *b == 0).any(|v| v == ours.as_bytes()), p.file_name().to_string_lossy().parse()) {
                // SAFETY: a plain call
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
        self.lines("ExecStopPost");
    }

    /// Waits until the process that brings the files in `place` in has begun: a drive that is stopped before that puts them back.
    fn begun(&self, place: &Path) {
        let t = Instant::now();
        while place.join("saved").exists() {
            assert!(t.elapsed() < Duration::from_secs(20), "{:?}", tree(place));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The notifications shown once there are `n` (they come from a process of their own).
    fn told(&self, n: usize) -> Vec<String> {
        let t = Instant::now();
        loop {
            let told = fs::read_to_string(self.standin("told")).unwrap_or_default();
            let v: Vec<String> = told.split_inclusive('\n').filter_map(|l| l.strip_suffix('\n')).map(String::from).collect();
            if v.len() >= n || t.elapsed() > Duration::from_secs(20) {
                assert_eq!(v.len(), n, "{v:?}, the home has {:?}", tree(&self.home()));
                return v;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether no file is in the home but the drive's own, the settings and the note of a drive that Settings added, once the process
    /// that brings them in is through.
    fn nothing_aside(&self) {
        let (t, folder) = (Instant::now(), self.folder());
        let known = [&*folder, Path::new(".config"), Path::new(".local/state/yggdrasil/minos-drive-a_b-c.json")];
        loop {
            let files = tree(&self.home()).into_iter().filter(|n| self.home().join(n).is_file());
            let left: Vec<String> = files.filter(|n| !known.iter().any(|k| self.home().join(n).starts_with(self.home().join(k)))).collect();
            if left.is_empty() {
                return;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "{left:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The computer as Settings sees it, with the `minos-cloud` that was built here.
impl cd::Sys for World {
    fn run(&self, cmd: &str, args: &[&str]) -> Option<String> {
        assert_eq!(cmd, "minos-cloud");
        let out = self.command(env!("CARGO_BIN_EXE_minos-cloud")).args(args).output().unwrap();
        out.status.success().then(|| String::from_utf8(out.stdout).unwrap())
    }

    fn act(&self, cmd: &str, args: &[&str]) -> Result<(), String> {
        match (cmd, args) {
            ("systemctl", ["--user", "stop", _]) => self.stop(),
            ("minos-cloud", _) => {
                let out = self.command(env!("CARGO_BIN_EXE_minos-cloud")).args(args).output().unwrap();
                return if out.status.success() { Ok(()) } else { Err(String::from_utf8(out.stderr).unwrap().trim().into()) };
            }
            _ => {}
        }
        Ok(())
    }

    fn mountinfo(&self) -> String {
        fs::read_to_string(self.dir.join("mountinfo")).unwrap()
    }

    fn find(&self, program: &str) -> Option<PathBuf> {
        Some(Path::new("/usr/bin").join(program))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The name of the drive that Settings added.
const NAME: &str = "a_b-c";

/// The words of a unit's command line.
fn words(line: &str) -> Vec<String> {
    let (mut out, mut quote) = (vec![String::new()], None);
    for c in line.chars() {
        match (c, quote) {
            (c, Some(q)) if c == q => quote = None,
            ('"' | '\'', None) => quote = Some(c),
            (' ', None) => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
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
    assert!(w.told(1)[0].ends_with("[-notes.txt is now in the drive. You saved it while the drive was disconnected.]"));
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

// ---- a drive that Settings added

const STANDARD: &str = "Cloud/a_b-c";

#[test]
fn files_saved_while_another_drive_was_off_are_in_it_once_it_is_on() {
    let w = World::other("other", STANDARD, |_| {});
    w.on_the_drive("there.txt", "on the drive");
    w.on_the_drive("Docs/report.txt", "the drive's report");
    assert!(w.start(), "its folder is not there yet");
    w.stop();
    w.save("Docs/report.txt", "my report");
    w.save("Docs/new.txt", "new");
    assert!(w.start(), "the drive comes up though something was saved in its folder");
    let told = w.told(1);
    assert!(told[0].contains("[a_b-c]") && told[0].contains("2 files are now in the drive"), "{told:?}");
    assert!(w.has("there.txt", "on the drive") && w.has("Docs/new.txt", "new"));
    assert!(w.has("Docs/report.txt", "the drive's report"), "nothing on the drive is replaced");
    w.nothing_aside();
    let socket = format!("true unix://{}/yggdrasil-cloud-a_b-c.sock true\n", w.dir.join("run").display());
    assert_eq!(fs::read_to_string(w.standin("connection")).unwrap(), socket);
    assert_eq!(fs::read_to_string(w.standin("settings")).unwrap(), " 0\n");
    // a drive that is on is no folder to be emptied
    assert!(w.lines("ExecStartPre") && w.has("there.txt", "on the drive"));
    w.stop();
    assert!(!w.dir.join("run/yggdrasil-cloud-a_b-c.sock").exists());
}

/// The steps that Minos adds keep no drive off, and none waiting for longer than before.
#[test]
fn a_drive_starts_as_before_while_minos_is_being_updated_and_while_its_cloud_is_silent() {
    let unit = World::other("steps", STANDARD, |_| {}).unit();
    assert!(!unit.contains("TimeoutStartSec"), "each step has the time that systemd gives it");
    let park = unit.lines().find_map(|l| l.strip_prefix("ExecStartPre=").filter(|l| l.contains("park-uploads"))).unwrap();
    let run = |program: &str| {
        let line = words(&park.replace(env!("CARGO_BIN_EXE_minos-cloud"), program));
        Command::new(&line[0]).args(&line[1..]).status().unwrap().success()
    };
    assert_eq!([run("/nowhere/minos-cloud"), run("/usr/bin/false")], [true, false]);
}

/// rclone opens no control connection where there is one already, and leaves its own behind when it is killed.
#[test]
fn a_control_connection_that_was_left_behind_is_not_in_the_way() {
    let w = World::other("socket", STANDARD, |_| {});
    drop(UnixListener::bind(w.dir.join("run/yggdrasil-cloud-a_b-c.sock")).unwrap());
    assert!(w.start());
}

/// The drives that were set up earlier: one file in the folder has kept them off for weeks, and nobody noted that it was empty before.
#[test]
fn the_folder_that_the_unit_made_is_the_drives_own_from_the_first_start_on() {
    let w = World::other("standard", STANDARD, |_| {});
    w.save("report.txt", "saved while it was off");
    assert!(w.start());
    w.told(1);
    assert!(w.has("report.txt", "saved while it was off"));
    w.nothing_aside();
}

/// What a person kept in a folder all along is never sent into a cloud, whatever the folder is called.
#[test]
fn a_folder_that_was_not_empty_under_the_drive_is_left_alone() {
    // a folder that the person chose, and one that was in the standard place before the unit was
    for (n, folder) in ["Stuff", STANDARD].into_iter().enumerate() {
        let w = World::other(&format!("mine{n}"), folder, |_| {});
        w.save("Taxes/2025.pdf", "private");
        w.unsent("Docs/edit.txt", "old", "an edit");
        std::thread::sleep(Duration::from_millis(20));
        fs::remove_file(w.paths().units.join(w.drive.unit().unwrap())).unwrap();
        w.write_unit();
        let (before, inode) = (tree(&w.home()), fs::metadata(w.folder()).unwrap().ino());
        for _ in 0..3 {
            assert!(!w.start(), "{folder}");
            assert_eq!((tree(&w.home()), fs::metadata(w.folder()).unwrap().ino()), (before.clone(), inode), "nothing is touched");
        }
        assert!(!w.standin("asking").exists() && !w.standin("settings").exists(), "rclone was not even started");
        let told = w.told(1);
        let why = format!("~/{folder} isn't empty, and Minos can't tell if its files are for this drive.");
        assert!(told[0].contains("[a_b-c]") && told[0].contains(&why), "{told:?}");
        assert!(cd::why(&w.paths(), &w.drive).is_some_and(|w| w.starts_with(&why)));
        // the person does what helps
        fs::rename(w.folder().join("Taxes"), w.home().join("Taxes")).unwrap();
        w.on_the_drive("Docs/edit.txt", "old");
        fs::write(w.standin("no-login"), "").unwrap();
        assert!(!w.start());
        assert_eq!(cd::why(&w.paths(), &w.drive), None, "it is the cloud by now, and not the folder");
        fs::remove_file(w.standin("no-login")).unwrap();
        assert!(w.start());
        assert_eq!(cd::why(&w.paths(), &w.drive), None);
        w.stop();
        // from now on it is the drive's
        w.save("new.txt", "saved while it was off");
        assert!(w.start());
        w.told(2);
        assert!(w.has("new.txt", "saved while it was off") && w.home().join("Taxes/2025.pdf").is_file());
    }
}

/// Without a desktop nobody sees the notification: it comes with a later try.
#[test]
fn why_it_stays_off_is_told_once_there_is_a_desktop() {
    let w = World::other("nodesktop", "Stuff", |_| {});
    w.save("mine.txt", "mine");
    let notify = w.dir.join("bin/notify-send");
    fs::rename(&notify, w.dir.join("bin/off")).unwrap();
    assert!(!w.start() && cd::why(&w.paths(), &w.drive).is_some());
    w.told(0);
    fs::rename(w.dir.join("bin/off"), &notify).unwrap();
    assert!(!w.start() && !w.start());
    w.told(1);
}

#[test]
fn a_folder_that_was_made_anew_is_another_one() {
    for (n, folder) in ["Stuff", STANDARD].into_iter().enumerate() {
        let w = World::other(&format!("anew{n}"), folder, |_| {});
        assert!(w.start());
        w.stop();
        fs::remove_dir(w.folder()).unwrap();
        w.save("mine.txt", "mine");
        // a file system may give the number of the old one to the new one
        let note = w.home().join(".local/state/yggdrasil/minos-drive-a_b-c.json");
        let mut known: serde_json::Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
        known["empty"][0][0] = fs::metadata(w.folder()).unwrap().ino().into();
        fs::write(&note, known.to_string()).unwrap();
        assert!(!w.start(), "{folder}");
        assert_eq!(tree(&w.folder()), ["mine.txt"]);
        w.told(1);
    }
}

/// The cloud may take a minute to be asked about the uploads.
#[test]
fn a_folder_that_is_another_one_once_the_cloud_was_asked_is_left_alone() {
    let w = World::other("swapped", "Stuff", |_| {});
    assert!(w.start());
    w.stop();
    w.save("for the drive.txt", "saved while it was off");
    w.unsent("new.txt", "", "an upload");
    fs::create_dir_all(w.home().join("Documents")).unwrap();
    fs::write(w.home().join("Documents/mine.txt"), "mine").unwrap();
    fs::write(w.standin("meanwhile"), "mv Stuff Old && mv Documents Stuff").unwrap();
    assert!(!w.start());
    assert_eq!((tree(&w.folder()), tree(&w.home().join("Old"))), (vec!["mine.txt".into()], vec!["for the drive.txt".into()]));
    w.told(1);
}

#[test]
fn a_folder_that_is_a_link_is_known_by_what_it_leads_to() {
    let w = World::other("link", "Stuff", |_| {});
    let disk = w.home().join("disk/Drive");
    fs::create_dir_all(&disk).unwrap();
    std::os::unix::fs::symlink(&disk, w.folder()).unwrap();
    assert!(w.start());
    w.stop();
    w.save("a.txt", "a");
    assert!(w.start());
    w.told(1);
    assert!(w.has("a.txt", "a") && w.folder().is_symlink());
    w.stop();
    // the same link to another folder, that is the person's
    let mine = w.home().join("Documents");
    fs::create_dir_all(&mine).unwrap();
    fs::write(mine.join("mine.txt"), "mine").unwrap();
    fs::remove_file(w.folder()).unwrap();
    std::os::unix::fs::symlink(&mine, w.folder()).unwrap();
    assert!(!w.start() && tree(&mine) == ["mine.txt"]);
    w.told(2);
    // back to the first one, once the drive had yet another: by now that is a folder like any other
    let third = w.home().join("Third");
    fs::create_dir_all(&third).unwrap();
    for (to, up) in [(&third, true), (&disk, false)] {
        fs::write(disk.join("mine.txt"), "mine").unwrap();
        fs::remove_file(w.folder()).unwrap();
        std::os::unix::fs::symlink(to, w.folder()).unwrap();
        assert_eq!(w.start(), up);
        w.stop();
    }
    assert_eq!(tree(&disk), ["mine.txt"]);
    w.told(3);

    // nor is a link in the standard place a folder that the unit made
    let w = World::other("link2", STANDARD, |_| {});
    let mine = w.home().join("Documents");
    fs::create_dir_all(&mine).unwrap();
    fs::write(mine.join("mine.txt"), "mine").unwrap();
    fs::create_dir_all(w.home().join("Cloud")).unwrap();
    std::os::unix::fs::symlink(&mine, w.folder()).unwrap();
    assert!(!w.start() && tree(&mine) == ["mine.txt"]);
    w.told(1);
}

/// The disk went along when the folder was set aside, and all that is on it into the cloud.
#[test]
fn a_disk_in_the_folder_of_proton_drive_stays_where_it_is() {
    let w = World::new("protondisk");
    w.save("usb/photo.jpg", "on a stick");
    w.save("mine.txt", "mine");
    fs::write(w.dir.join("mountinfo"), format!("41 22 8:17 / {} rw shared:21 - ext4 /dev/sdb1 rw\n", w.folder().join("usb").display()))
        .unwrap();
    assert!(!w.start() && !w.start());
    assert_eq!(tree(&w.folder()), ["mine.txt", "usb/photo.jpg"]);
    let why = "The drive's folder has another disk in it, mounted at ~/ProtonDrive/usb.";
    assert!(w.told(1)[0].contains(why) && cd::why(&w.paths(), &w.drive).is_some_and(|w| w.starts_with(why)));
    fs::write(w.dir.join("mountinfo"), "").unwrap();
    assert!(w.start() && cd::why(&w.paths(), &w.drive).is_none());
    w.told(2);
}

#[test]
fn a_folder_with_another_disk_in_it_is_left_alone() {
    let w = World::other("disk", STANDARD, |_| {});
    assert!(w.start());
    w.stop();
    w.save("usb/photo.jpg", "on a stick");
    let mount = |point: &Path| format!("41 22 8:17 / {} rw shared:21 - ext4 /dev/sdb1 rw\n", point.display());
    fs::write(w.dir.join("mountinfo"), mount(&w.folder().join("usb"))).unwrap();
    assert!(!w.start());
    assert_eq!(tree(&w.folder()), ["usb/photo.jpg"]);
    let told = w.told(1);
    assert!(told[0].contains("~/Cloud/a_b-c/usb"), "{told:?}");
    // nor is the disk that has the folder's own place
    fs::write(w.dir.join("mountinfo"), mount(&w.folder())).unwrap();
    assert!(!w.start());
    assert!(w.told(2)[1].contains("mounted at ~/Cloud/a_b-c."));
    // beside it is not in it
    fs::write(w.dir.join("mountinfo"), mount(&w.home().join("Cloud/a_b-c2"))).unwrap();
    assert!(w.start());
    w.told(3);
}

/// The person has it mounted by hand somewhere else: that rclone is at work on the uploads.
#[test]
fn a_drive_that_is_mounted_elsewhere_is_left_alone() {
    let w = World::other("elsewhere2", STANDARD, |_| {});
    w.on_the_drive("edit.txt", "the text of another computer");
    w.unsent("edit.txt", "old", "my edit");
    let before = w.cached();
    fs::write(w.dir.join("mountinfo"), "40 22 0:98 / /mnt/x rw shared:20 - fuse.rclone a_b-c:Documents rw\n").unwrap();
    assert!(w.lines("ExecStartPre"));
    assert_eq!(w.cached(), before);
    assert!(!w.standin("asking").exists());
    let env = fs::read_to_string(w.dir.join("run/yggdrasil-cloud-a_b-c.env")).unwrap();
    assert!(env.contains("RCLONE_RC=true\n"), "its own mount has a control connection all the same");
}

/// The files cannot be moved out of a folder that nobody may write to.
#[test]
fn why_the_files_cannot_be_set_aside_is_told() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: a plain call. The administrator may write everywhere
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let w = World::other("locked", "locked/Drive", |_| {});
    assert!(w.start());
    w.stop();
    w.save("a.txt", "a");
    let locked = |mode| fs::set_permissions(w.home().join("locked"), fs::Permissions::from_mode(mode)).unwrap();
    locked(0o500);
    let up = w.start() || w.start();
    locked(0o700);
    assert!(!up);
    assert_eq!(tree(&w.folder()), ["a.txt"]);
    let why = "The files saved in ~/locked/Drive while the drive was disconnected can't be set aside: Permission denied.";
    assert!(w.told(1)[0].contains(why) && cd::why(&w.paths(), &w.drive).is_some_and(|w| w.starts_with(why)));
    assert!(w.start());
    assert!(w.told(2)[1].contains("a.txt is now in the drive"));
}

/// Nothing is copied to another disk: they wait beside the folder that the link leads to.
#[test]
fn files_of_a_folder_on_another_disk_wait_on_that_disk() {
    let w = World::other("linkdisk", STANDARD, |r| r.refuses = Some("no space left"));
    let Some(disk) = other_disk(&w, "folder") else { return };
    fs::create_dir(disk.join("Drive")).unwrap();
    fs::create_dir_all(w.home().join("Cloud")).unwrap();
    std::os::unix::fs::symlink(disk.join("Drive"), w.folder()).unwrap();
    let up = w.start();
    w.stop();
    w.save("a.txt", "a");
    let (again, place) = (w.start(), disk.join(".waiting for a_b-c"));
    w.begun(&place);
    w.stop();
    let waits = tree(&place);
    fs::remove_dir_all(&disk).unwrap();
    assert!(up && again && waits.iter().any(|f| f.ends_with("/a.txt")), "{up} {again} {waits:?}");
}

/// Only the person can help then. When the cloud gives no answer, the next try may get one.
#[test]
fn why_an_upload_cannot_be_set_aside_is_told() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: a plain call. The administrator may write everywhere
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let w = World::other("lockedcache", STANDARD, |_| {});
    w.on_the_drive("a.txt", "changed by another computer");
    w.unsent("a.txt", "old", "my edit");
    fs::write(w.standin("no-login"), "").unwrap();
    assert!(!w.start() && cd::why(&w.paths(), &w.drive).is_none());
    fs::remove_file(w.standin("no-login")).unwrap();
    let locked = |mode| fs::set_permissions(w.home().join(CACHE).join("vfs/a_b-c"), fs::Permissions::from_mode(mode)).unwrap();
    locked(0o500);
    let up = w.start() || w.start();
    locked(0o700);
    assert!(!up);
    let why = "Files that aren't uploaded yet can't be set aside: Permission denied. They're in ~/.cache/rclone/vfs/a_b-c.";
    assert!(w.told(1)[0].contains(why) && cd::why(&w.paths(), &w.drive).is_some_and(|w| w.starts_with(why)));
    assert!(w.start() && cd::why(&w.paths(), &w.drive).is_none());
    assert!(w.told(2)[1].contains("conflict"));
}

/// Nobody can say for which of the two it was saved.
#[test]
fn what_is_in_the_folder_of_two_drives_is_left_alone() {
    for (n, other) in ["Cloud", STANDARD, "Cloud/a_b-c/in it"].into_iter().enumerate() {
        let w = World::other(&format!("two{n}"), STANDARD, |_| {});
        let mount = Kind::Remote { provider: "box".into(), mount: w.home().join(other) };
        cd::save(&w.paths(), &[w.drive.clone(), Drive { name: "other".into(), kind: mount }]).unwrap();
        assert!(w.start(), "an empty folder is no question");
        w.stop();
        w.save("a.txt", "a");
        assert!(!w.start());
        assert_eq!(tree(&w.folder()), ["a.txt"]);
        let told = w.told(1);
        assert!(told[0].contains("the folder of other"), "{told:?}");
    }
}

#[test]
fn a_start_of_another_drive_that_fails_leaves_the_files_where_they_were_saved() {
    let w = World::other("otherfails", "Stuff", |_| {});
    assert!(w.start());
    w.stop();
    w.save("Docs/report.txt", "my report");
    fs::write(w.standin("no-login"), "").unwrap();
    for _ in 0..4 {
        assert!(!w.start());
        assert_eq!(tree(&w.folder()), ["Docs/report.txt"], "still there to be opened while the drive is off");
    }
    fs::remove_file(w.standin("no-login")).unwrap();
    fs::write(w.standin("late"), "late").unwrap();
    assert!(!w.start(), "something is saved in the folder that was just made");
    assert!(w.start(), "and that one is the drive's too");
    w.told(1);
    assert!(w.has("Docs/report.txt", "my report") && w.has("late.txt", "late"));
}

/// The computer goes off in the middle of a start, and the next one finds no cloud.
#[test]
fn a_folder_that_a_start_took_is_still_the_drives_when_a_later_one_puts_it_back() {
    for (n, folder) in ["Stuff", STANDARD].into_iter().enumerate() {
        let w = World::other(&format!("cutoff{n}"), folder, |_| {});
        assert!(w.start());
        w.stop();
        w.save("a.txt", "a");
        assert!(w.lines("ExecStartPre"));
        fs::write(w.standin("no-login"), "").unwrap();
        assert!(!w.start());
        assert_eq!(tree(&w.folder()), ["a.txt"], "back where it was saved");
        fs::remove_file(w.standin("no-login")).unwrap();
        assert!(w.start(), "{folder}");
        w.told(1);
        assert!(w.has("a.txt", "a"));
    }
}

#[test]
fn the_uploads_of_another_drive_are_asked_about_first() {
    let w = World::other("otheruploads", STANDARD, |r| r.sums = "quickxor");
    w.on_the_drive("stays.txt", "old");
    w.on_the_drive("beside.txt", "the text of another computer");
    w.unsent("stays.txt", "old", "an edit");
    w.unsent("beside.txt", "old", "my edit");
    assert!(w.start(), "the rclone that asked has no control connection of the mount, and has ended");
    assert_eq!(w.cached(), ["vfs/a_b-c/stays.txt", "vfsMeta/a_b-c/stays.txt"]);
    assert_eq!(fs::read_to_string(w.standin("settings")).unwrap(), "5s 0\n");
    assert!(w.told(1)[0].contains(r#"1 file got "conflict" in the name"#));
    assert!(w.has("beside.txt", "the text of another computer"));
    // (the locks of the disks are for all of Minos, and the one that looks after them may be listening by now)
    let left = tree(&w.dir.join("run")).into_iter().filter(|f| !f.starts_with("minos-") && !f.ends_with(".wanted")).collect::<Vec<_>>();
    let ours = ["yggdrasil-cloud-a_b-c.env", "yggdrasil-cloud-a_b-c.sock", "yggdrasil-cloud-a_b-c.stay"];
    assert_eq!(left, ours, "nothing is left of the one that asked");
}

/// rclone's folder shows two names where the cloud has one file, so Minos has to know it.
#[test]
fn it_is_known_of_a_drive_that_capitals_do_not_count_there() {
    for fold in [false, true] {
        let w = World::other(&format!("fold{fold}"), STANDARD, if fold { |r| r.fold = true } else { |_| {} });
        assert!(w.start());
        let (state, mounts) = (w.home().join(".local/state/yggdrasil"), fs::read_to_string(w.dir.join("mountinfo")).unwrap());
        let known = |dir: &Path| minos_core::drives::fold(&state, &mounts, dir);
        assert_eq!((known(&w.folder()), known(&w.folder().join("Docs")), known(&w.home())), (fold, fold, false));
        w.stop();
    }
}

/// An alias stands for a folder of another remote, and rclone's cache has its files under that one's name: those of both would be in the
/// same place.
#[test]
fn a_drive_that_is_an_alias_has_a_cache_of_its_own() {
    let w = World::alias("alias");
    w.on_the_drive("beside.txt", "the text of another computer");
    assert!(w.start());
    assert_eq!(w.rclones_cache(), w.home().join(CACHE).join(OWN), "from its first start");
    w.stop();
    w.unsent_in(OWN, SHARED, "beside.txt", "old", "my edit");
    w.unsent_in(OWN, SHARED, "new.txt", "", "new");
    assert_eq!(cd::not_in(&w, &w.drive).unwrap().files, 2);
    assert!(w.start());
    assert!(w.told(1)[0].contains(r#"1 file got "conflict" in the name"#));
    assert!(w.has("beside.txt", "the text of another computer"));
    assert_eq!(w.cached(), [format!("{OWN}/vfs/{SHARED}/new.txt"), format!("{OWN}/vfsMeta/{SHARED}/new.txt")]);
    w.stop();
    // any other drive stays where it is
    let other = World::other("noalias", STANDARD, |_| {});
    assert!(other.start());
    assert_eq!(other.rclones_cache(), Path::new(""));
}

/// The steps of its unit get the drive's own cache from the environment, as its rclone does. What waits beside the cache is beside the one
/// that all share.
#[test]
fn what_waits_beside_the_cache_goes_into_an_alias_too() {
    let w = World::alias("besidecache");
    let waits = w.home().join(CACHE).join("minos-cloud-waiting/a_b-c/saved 2026-12-22 18-50-07");
    fs::create_dir_all(&waits).unwrap();
    fs::write(waits.join("note.txt"), "a note").unwrap();
    assert!(w.start());
    w.told(1);
    assert!(w.has("note.txt", "a note") && !waits.exists());
}

/// Somebody made an alias of the remote with rclone itself: the list of drives does not say so, and its rclone does.
#[test]
fn a_remote_that_became_an_alias_gets_a_cache_of_its_own_with_the_next_start() {
    let w = World::other("became", STANDARD, |r| r.alias = Some(("big", "/Team/Shared")));
    fs::write(w.standin("source"), "big:Team/Shared").unwrap();
    assert!(w.start());
    assert_eq!(w.rclones_cache(), Path::new(""));
    w.on_the_drive("edit.txt", "old");
    w.unsent_in("", SHARED, "edit.txt", "old", "my edit");
    w.stop();
    assert_eq!(cd::not_in(&w, &w.drive).unwrap().files, 1);
    assert!(w.start());
    assert_eq!(w.rclones_cache(), w.home().join(CACHE).join(OWN));
    assert!(w.shared().is_empty() && w.cached().contains(&format!("{OWN}/vfs/{SHARED}/edit.txt")));
}

/// They are from before the drive had a cache of its own: nobody lost them, and nobody would look for them there any more.
#[test]
fn the_uploads_of_an_alias_go_along_into_its_own_cache() {
    // also when it was not noted yet where they are: an earlier version did not
    for noted in [true, false] {
        let w = World::alias(&format!("along{noted}"));
        if noted {
            assert!(w.start());
            w.stop();
            fs::remove_dir_all(w.home().join(CACHE)).unwrap_or_default();
        }
        w.on_the_drive("Docs/edit.txt", "old");
        w.unsent_in("", SHARED, "Docs/edit.txt", "old", "my edit");
        // rclone fetches what is missing before it uploads this one
        w.on_the_drive("part.bin", "123456");
        w.unsent_in("", SHARED, "part.bin", "123456", "12");
        let record = w.home().join(CACHE).join("vfsMeta").join(SHARED).join("part.bin");
        fs::write(&record, fs::read_to_string(&record).unwrap().replace(r#"{"Size":2,"#, r#"{"Size":6,"#)).unwrap();
        fs::File::options().write(true).open(w.home().join(CACHE).join("vfs").join(SHARED).join("part.bin")).unwrap().set_len(6).unwrap();
        // a copy of what the cloud has, and the files of the other drive
        w.seen(&format!("{SHARED}/seen.mkv"));
        w.unsent_in("", "big", "Other/mine.txt", "old", "of the other drive");
        let before = fs::read(&record).unwrap();
        assert!(w.start());
        let own = |part: &str, rel: &str| format!("{OWN}/{part}/{SHARED}/{rel}");
        let all = ["vfs", "vfsMeta"].map(|part| [own(part, "Docs/edit.txt"), own(part, "part.bin")]).concat();
        assert_eq!(w.cached().into_iter().filter(|f| f.starts_with(OWN)).collect::<Vec<_>>(), all, "{noted}");
        assert_eq!(w.shared(), ["vfs/big/Other/mine.txt", "vfsMeta/big/Other/mine.txt"], "{noted}");
        assert_eq!(fs::read(w.home().join(CACHE).join(own("vfsMeta", "part.bin"))).unwrap(), before);
        assert_eq!(w.rclones_cache(), w.home().join(CACHE).join(OWN));
        let stay = fs::read_to_string(w.dir.join("run/yggdrasil-cloud-a_b-c.stay")).unwrap();
        assert!(stay.contains("Docs/edit.txt") && stay.contains("part.bin"), "and the cloud was asked about them: {stay}");
    }
}

/// Its rclone is at work on them, or it will be in a moment.
#[test]
fn what_another_drive_may_have_at_work_is_left_to_it() {
    let w = World::alias("leftto");
    assert!(w.start());
    w.stop();
    let big = w.big();
    cd::save(&w.paths(), &[w.drive.clone(), big.clone()]).unwrap();
    w.unsent_in("", SHARED, "edit.txt", "old", "my edit");
    let there = ["vfs", "vfsMeta"].map(|part| format!("{part}/{SHARED}/edit.txt"));
    let unit = w.standin(&big.unit().unwrap());
    // (systemd says nothing of it in the last case)
    for state in ["activating", "active", "deactivating", ""] {
        fs::write(&unit, state).unwrap();
        assert!(w.start(), "both may be on together");
        assert_eq!(w.rclones_cache(), w.home().join(CACHE).join(OWN));
        assert_eq!(w.shared(), there, "{state}");
        w.stop();
    }
    fs::write(&unit, "inactive").unwrap();
    // mounted by hand, as the whole remote or a folder in there. (Another account's is not this one's.)
    for source in ["big:", "big:Team", "big:Team/Shared/Docs"] {
        fs::write(w.dir.join("mountinfo"), format!("41 22 0:98 / /mnt/x rw - fuse.rclone {source} rw\n")).unwrap();
        assert!(w.lines("ExecStartPre"));
        assert_eq!(w.shared(), there, "{source}");
    }
    let others = "41 22 0:98 / /mnt/x rw - fuse.rclone big:Team/Sharedx rw\n42 22 0:98 / /mnt/y rw - fuse.rclone big: rw,user_id=4242\n";
    fs::write(w.dir.join("mountinfo"), others).unwrap();
    w.on_the_drive("edit.txt", "old");
    assert!(w.start());
    assert_eq!(w.shared(), Vec::<String>::new());
    assert!(w.cached().contains(&format!("{OWN}/vfs/{SHARED}/edit.txt")));
}

/// Two aliases of one folder both start when the person signs in. Each has a cache of its own, so one of them takes what is there.
#[test]
fn another_alias_that_starts_at_the_same_time_keeps_nothing_back() {
    let w = World::alias("aliases");
    assert!(w.start());
    w.stop();
    let twin = Drive { name: "twin".into(), kind: Kind::Remote { provider: "alias".into(), mount: w.home().join("Cloud/twin") } };
    cd::save(&w.paths(), &[w.drive.clone(), twin.clone()]).unwrap();
    fs::write(w.standin(&twin.unit().unwrap()), "activating").unwrap();
    w.on_the_drive("edit.txt", "old");
    w.unsent_in("", SHARED, "edit.txt", "old", "my edit");
    let here = || w.cached().contains(&format!("vfs/{SHARED}/edit.txt"));
    // a unit of its own that is not known: nobody knows which cache that one has
    assert!(w.start() && here());
    w.stop();
    cd::write_unit(&w.paths(), &twin, Path::new("/usr/bin/rclone"), Path::new("/usr/bin/fusermount3")).unwrap();
    assert!(w.start() && !here());
    assert!(w.cached().contains(&format!("{OWN}/vfs/{SHARED}/edit.txt")));
}

/// Who takes files over has seen that the other drive is off. So that one must not start before it is done.
#[test]
fn a_start_waits_while_another_drive_takes_files_over() {
    let w = World::other("waits", STANDARD, |_| {});
    fs::create_dir_all(w.folder()).unwrap();
    let turn = fs::File::create(w.dir.join("run/minos-cloud.lock")).unwrap();
    turn.lock().unwrap();
    for name in ["yggdrasil-cloud-a_b-c", "yggdrasil-cloud-not-known"] {
        let mut start = w.command(env!("CARGO_BIN_EXE_minos-cloud")).args(["park-uploads", name]).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(start.try_wait().unwrap().is_none(), "{name}");
        turn.unlock().unwrap();
        assert!(start.wait().unwrap().success());
        turn.lock().unwrap();
    }
}

/// An alias of the other drive's folder is no reason any more to leave that one's uploads unasked.
#[test]
fn a_drive_with_an_alias_into_it_starts_as_any_other_while_that_is_on() {
    let w = World::alias("bothon");
    let big = World { dir: w.dir.clone(), drive: w.big(), can: |_| {} };
    cd::save(&w.paths(), &[w.drive.clone(), big.drive.clone()]).unwrap();
    big.write_unit();
    assert!(w.start());
    big.on_the_drive("Docs/edit.txt", "the text of another computer");
    big.unsent("Docs/edit.txt", "old", "my edit");
    let env = w.dir.join("run/yggdrasil-cloud-a_b-c.env");
    let text = fs::read_to_string(&env).unwrap();
    // one that an earlier version started has its files in the same place
    fs::write(&env, text.lines().filter(|l| !l.contains("CACHE_DIR")).collect::<Vec<_>>().join("\n")).unwrap();
    assert!(big.lines("ExecStartPre"));
    assert!(big.cached().contains(&"vfs/big/Docs/edit.txt".to_string()), "it is left alone");
    fs::write(&env, text).unwrap();
    big.answers();
    assert!(big.lines("ExecStartPre"));
    assert!(!big.cached().iter().any(|f| f.ends_with("edit.txt")), "the cloud was asked, and has another one");
    assert_eq!(moved_out(&w.home().join(".local/share/minos/cloud-waiting/big")), ["uploads/Docs/edit.txt"]);
    assert!(!fs::read_to_string(w.dir.join("run/yggdrasil-cloud-big.env")).unwrap().contains("CACHE_DIR"));
}

/// Somebody changed it with rclone itself. In its own cache nobody would send the other drive's uploads any more.
#[test]
fn an_alias_that_stands_for_another_folder_now_takes_nothing_from_the_old_one() {
    let w = World::alias("moved");
    assert!(w.start());
    w.stop();
    w.unsent_in("", SHARED, "edit.txt", "old", "an edit in the other drive");
    let there = ["vfs", "vfsMeta"].map(|part| format!("{part}/{SHARED}/edit.txt"));
    let w = World { can: |r| r.alias = Some(("big", "/Plans")), dir: w.dir.clone(), drive: w.drive.clone() };
    w.answers();
    // nor while nobody can say what it stands for
    fs::write(w.standin("no-login"), "").unwrap();
    assert!(w.lines("ExecStartPre"));
    assert_eq!(w.shared(), there);
    fs::remove_file(w.standin("no-login")).unwrap();
    assert!(w.start());
    assert_eq!(w.shared(), there);
}

/// That one has the cache that all drives share, whatever the drive's own rclone had before.
#[test]
fn a_mount_by_hand_at_the_folder_of_an_alias_is_not_taken_for_its_own() {
    let w = World::alias("byhand");
    let big = World { dir: w.dir.clone(), drive: w.big(), can: |_| {} };
    cd::save(&w.paths(), &[w.drive.clone(), big.drive.clone()]).unwrap();
    big.write_unit();
    assert!(w.start());
    w.stop();
    big.on_the_drive("Team/Shared/edit.txt", "the text of another computer");
    big.unsent("Team/Shared/edit.txt", "old", "my edit");
    let by_hand = format!("41 22 0:98 / {} rw - fuse.rclone big:Team/Shared rw\n", w.folder().display());
    fs::write(w.dir.join("mountinfo"), by_hand).unwrap();
    big.answers();
    assert!(big.lines("ExecStartPre"));
    assert_eq!(w.shared(), ["vfs", "vfsMeta"].map(|part| format!("{part}/{SHARED}/edit.txt")), "its rclone has it at work");
}

/// Its rclone would be at work on the files of the other drive.
#[test]
fn an_alias_that_cannot_be_given_its_cache_stays_off() {
    let w = World::alias("noenv");
    // as with a full runtime folder
    let env = w.dir.join("run/yggdrasil-cloud-a_b-c.env");
    fs::create_dir(&env).unwrap();
    assert!(!w.start() && !w.standin("cache").exists());
    fs::remove_dir(&env).unwrap();
    assert!(w.start());
}

/// Their cloud has one file for both names, and its mount has the name of the other remote.
#[test]
fn it_is_known_of_an_alias_too_that_capitals_do_not_count_there() {
    let w = World::alias("aliasfold");
    let w = World { can: |r| (r.alias, r.fold) = (Some(("big", "/Team/Shared")), true), dir: w.dir.clone(), drive: w.drive.clone() };
    w.answers();
    assert!(w.start());
    let (state, mounts) = (w.home().join(".local/state/yggdrasil"), fs::read_to_string(w.dir.join("mountinfo")).unwrap());
    assert!(mounts.contains("big:Team/Shared"));
    assert!(minos_core::drives::fold(&state, &mounts, &w.folder()) && !minos_core::drives::fold(&state, &mounts, &w.home()));
}

/// It starts as it did before there was a step of Minos, and nothing is taken.
#[test]
fn a_unit_that_is_not_known_is_left_alone() {
    type Change = fn(&World);
    let cases: [(&str, Change); 4] = [
        ("unlisted", |w| cd::save(&w.paths(), &[]).unwrap()),
        ("byhand", |w| {
            let file = w.paths().units.join(w.drive.unit().unwrap());
            fs::write(&file, fs::read_to_string(&file).unwrap().replace("--dir-cache-time 5m", "--dir-cache-time 5m --read-only")).unwrap();
        }),
        // with `systemctl --user edit`
        ("edited", |w| {
            let dir = w.paths().units.join(w.drive.unit().unwrap() + ".d");
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("override.conf"), "[Service]\nEnvironment=RCLONE_READ_ONLY=true\n").unwrap();
        }),
        ("elsewhere", |w| {
            let mount = Kind::Remote { provider: "drive".into(), mount: w.home().join("Other") };
            cd::save(&w.paths(), &[Drive { kind: mount, ..w.drive.clone() }]).unwrap();
        }),
    ];
    for (name, change) in cases {
        let w = World::other(name, STANDARD, |_| {});
        // it was a drive like the others before
        assert!(w.start());
        w.stop();
        change(&w);
        assert!(w.start(), "{name}");
        let connection = fs::read_to_string(w.standin("connection")).unwrap();
        assert_eq!(connection.trim(), "", "{name}: one of its own keeps its password");
        w.stop();
        w.save("a.txt", "a");
        assert!(!w.start(), "{name}: rclone refuses a folder that is not empty");
        assert_eq!(tree(&w.folder()), ["a.txt"], "{name}");
        w.told(0);
        if ["byhand", "edited"].contains(&name) {
            assert_eq!(cd::remove(&w, &w.paths(), &w.drive), Ok(None), "{name}");
            assert_eq!(tree(&w.folder()), ["a.txt"], "{name}: nor is anything taken when it is removed");
        }
    }
}

// ---- a drive that is removed, and one that gets its name

/// The files in the folder for what was not uploaded, without the date they were set aside.
fn moved_out(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> =
        tree(dir).iter().map(|f| f.split_once('/').unwrap()).map(|(b, f)| format!("{}/{f}", &b[..b.find(' ').unwrap()])).collect();
    all.sort();
    all
}

/// rclone and Minos would send it into the next drive of that name, whoever's that is.
#[test]
fn what_waits_for_a_drive_that_is_removed_is_moved_to_where_the_person_finds_it() {
    let w = World::other("removed", STANDARD, |r| r.refuses = Some("no space left"));
    assert!(w.start());
    w.stop();
    w.save("Docs/refused.txt", "the cloud does not take it");
    assert!(w.start());
    w.begun(&w.home().join(".local/share/minos/cloud-waiting/a_b-c"));
    w.unsent("Docs/edit.txt", "old", "not uploaded yet");
    // both at once is one file
    w.unsent("Docs/refused.txt", "old", "saved in the drive");
    let out = w.home().join("Cloud/a_b-c (not uploaded)");
    let left = |files| cd::Left { files, to: vec![out.clone()] };
    assert_eq!(cd::not_in(&w, &w.drive), Some(left(2)), "what the drive shows is in the cloud");
    w.stop();
    w.save("later.txt", "saved while it was off");
    fs::create_dir_all(w.folder().join("Empty")).unwrap();
    assert_eq!(cd::not_in(&w, &w.drive), Some(left(3)));
    assert_eq!(cd::remove(&w, &w.paths(), &w.drive), Ok(Some(left(3))));
    assert_eq!(
        moved_out(&out),
        ["saved/Docs/refused.txt", "saved/Empty", "saved/later.txt", "uploads/Docs/edit.txt", "uploads/Docs/refused.txt"]
    );
    let home: Vec<String> = tree(&w.home()).into_iter().filter(|f| w.home().join(f).is_file()).collect();
    let rest: Vec<&String> = home.iter().filter(|f| !f.starts_with(".config/") && !f.starts_with("Cloud/a_b-c (not uploaded)/")).collect();
    assert!(rest.is_empty() && !w.folder().exists(), "nothing of it is left: {rest:?}");

    // another account, under the same name
    assert_eq!(cd::add(&w, &w.paths(), w.drive.clone()), Ok(None));
    w.write_unit();
    fs::remove_file(w.standin("asked")).unwrap();
    assert!(w.start());
    assert_eq!(fs::read_to_string(w.standin("asked")).unwrap(), "operations/fsinfo\n", "there is nothing to send");
    w.stop();
    // that is removed as well, and what was moved out before stays
    w.save("later.txt", "another one");
    assert_eq!(cd::remove(&w, &w.paths(), &w.drive), Ok(Some(left(1))));
    assert_eq!(moved_out(&out).iter().filter(|f| *f == "saved/later.txt").count(), 2);
}

/// rclone's cache grows big, so a person moves it to another disk and leaves a link.
#[test]
fn an_upload_is_set_aside_on_the_disk_that_rclones_cache_is_on() {
    let w = World::other("cachedisk", STANDARD, |r| r.refuses = Some("no space left"));
    let Some(disk) = other_disk(&w, "cache") else { return };
    fs::create_dir_all(w.home().join(".cache")).unwrap();
    std::os::unix::fs::symlink(&disk, w.home().join(CACHE)).unwrap();
    w.on_the_drive("a.txt", "changed by another computer");
    w.unsent("a.txt", "old", "my edit");
    let up = w.start();
    w.stop();
    let left = cd::remove(&w, &w.paths(), &w.drive);
    let out = left.iter().flatten().flat_map(|l| &l.to).flat_map(|to| moved_out(to)).collect::<Vec<_>>();
    fs::remove_dir_all(&disk).unwrap();
    assert!(up, "the drive stays off");
    assert_eq!((left.map(|l| l.map(|l| l.files)), out), (Ok(Some(1)), vec!["uploads/a.txt".to_string()]));
}

/// By a name with a path in it one would get at the files that wait for another drive.
#[test]
fn only_what_waits_for_a_drive_can_be_moved_out() {
    let w = World::other("names", STANDARD, |_| {});
    let waits = w.home().join(".local/share/minos/proton-waiting/saved 2026-12-20 10-00-00");
    fs::create_dir_all(&waits).unwrap();
    fs::write(waits.join("a.txt"), "for Proton Drive").unwrap();
    let before = tree(&w.home());
    for (name, folder) in [("../proton-waiting", w.folder()), ("", w.folder()), ("a_b-c", "Cloud".into())] {
        for what in ["not-in", "move-out"] {
            let said = w.command(env!("CARGO_BIN_EXE_minos-cloud")).args([what, name, "drive"]).arg(&folder).output().unwrap();
            assert!(!said.status.success() && said.stdout.is_empty(), "{what} {name:?} {folder:?}: {said:?}");
        }
    }
    assert_eq!(tree(&w.home()), before);
}

/// Of a drive that an older Settings removed everything is still there.
#[test]
fn a_new_drive_of_an_old_name_begins_with_nothing() {
    let w = World::other("again", STANDARD, |_| {});
    w.unsent("Docs/edit.txt", "old", "of another account");
    let aside = w.home().join(".local/share/minos/cloud-waiting/a_b-c/saved 2026-12-22 18-50-07");
    fs::create_dir_all(&aside).unwrap();
    fs::write(aside.join("note.txt"), "of another account").unwrap();
    cd::save(&w.paths(), &[]).unwrap();
    let left = cd::add(&w, &w.paths(), w.drive.clone()).unwrap().unwrap();
    let out = w.home().join("Cloud/a_b-c (not uploaded)");
    assert_eq!(left, cd::Left { files: 2, to: vec![out.clone()] });
    assert_eq!(moved_out(&out), ["saved/note.txt", "uploads/Docs/edit.txt"]);
    assert!(w.start() && w.cache_is_empty() && tree(&w.standin("drive")).is_empty());
    assert_eq!(fs::read_to_string(w.standin("asked")).unwrap(), "operations/fsinfo\n", "there is nothing to send");
}

#[test]
fn what_a_person_keeps_in_a_folder_stays_there_when_the_drive_is_removed() {
    let w = World::other("staysthere", "Stuff", |_| {});
    w.save("mine.txt", "mine");
    assert_eq!(cd::remove(&w, &w.paths(), &w.drive), Ok(None));
    assert_eq!(tree(&w.folder()), ["mine.txt"]);
}

/// In the folder of another drive it would go into that one's cloud.
#[test]
fn what_is_moved_out_is_in_no_other_drives_folder() {
    let w = World::other("nextdoor", "Stuff", |_| {});
    let mount = Kind::Remote { provider: "box".into(), mount: w.home().join("Cloud") };
    cd::save(&w.paths(), &[w.drive.clone(), Drive { name: "other".into(), kind: mount }]).unwrap();
    assert!(w.start());
    w.stop();
    w.save("a.txt", "a");
    let left = cd::remove(&w, &w.paths(), &w.drive).unwrap().unwrap();
    assert_eq!(left, cd::Left { files: 1, to: vec![w.home().join("a_b-c (not uploaded)")] });
    assert_eq!(moved_out(&left.to[0]), ["saved/a.txt"]);
}

#[test]
fn a_drive_that_is_mounted_elsewhere_is_not_removed_while_something_waits() {
    let w = World::other("inuse", STANDARD, |_| {});
    w.unsent("edit.txt", "old", "my edit");
    let before = tree(&w.home());
    fs::write(w.dir.join("mountinfo"), "40 22 0:98 / /mnt/x rw shared:20 - fuse.rclone a_b-c: rw\n").unwrap();
    let args = ["move-out", "a_b-c", "drive", w.drive.path().to_str().unwrap()];
    assert_eq!(cd::Sys::act(&w, "minos-cloud", &args), Err("it's still connected".into()));
    assert_eq!(tree(&w.home()), before);
}

/// They stayed in rclone's cache for good: nobody mounts that name again.
#[test]
fn the_copies_of_what_the_cloud_has_go_with_the_drive() {
    let seen = |w: &World, file: &str, dirty: &str| {
        for (part, text) in [("vfs", "a film"), ("vfsMeta", &*format!(r#"{{"Size":6,"Rs":[{{"Pos":0,"Size":6}}]{dirty}}}"#))] {
            let file = w.home().join(CACHE).join(part).join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
    };
    let left = |w: &World| w.cached().into_iter().filter(|f| f.starts_with("vfs/")).collect::<Vec<_>>();
    let w = World::other("copies", STANDARD, |_| {});
    seen(&w, "a_b-c/Films/seen.mkv", r#","Dirty":false"#);
    seen(&w, "a_b-c/nobody knows.mkv", "");
    seen(&w, "another/seen.mkv", r#","Dirty":false"#);
    w.unsent("edit.txt", "old", "my edit");
    let to = cd::remove(&w, &w.paths(), &w.drive).unwrap().unwrap().to;
    assert_eq!(moved_out(&to[0]), ["uploads/edit.txt"]);
    assert_eq!(left(&w), ["vfs/a_b-c/nobody knows.mkv", "vfs/another/seen.mkv"]);

    // a program has one open
    let w = World::other("copyopen", STANDARD, |_| {});
    seen(&w, "a_b-c/seen.mkv", r#","Dirty":false"#);
    let film = fs::File::open(w.home().join(CACHE).join("vfs/a_b-c/seen.mkv")).unwrap();
    let mut plays = Command::new("sleep").arg("100").stdin(film).spawn().unwrap();
    assert_eq!(cd::remove(&w, &w.paths(), &w.drive), Ok(None));
    let _ = (plays.kill(), plays.wait());
    assert_eq!(left(&w), ["vfs/a_b-c/seen.mkv"]);
}

/// What is in the other drive's place goes up with that one.
#[test]
fn of_a_drive_that_is_an_alias_into_another_one_nothing_of_that_one_goes() {
    let w = World::alias("aliasout");
    cd::save(&w.paths(), &[w.drive.clone(), w.big()]).unwrap();
    assert!(w.start());
    w.stop();
    w.unsent_in(OWN, SHARED, "edit.txt", "old", "my edit");
    w.seen(&format!("{OWN}/{SHARED}/seen.mkv"));
    w.unsent_in("", SHARED, "theirs.txt", "old", "an edit in the other drive");
    w.seen(&format!("{SHARED}/seen.mkv"));
    // also while that one is on
    fs::write(w.dir.join("mountinfo"), format!("40 22 0:98 / {} rw - fuse.rclone big: rw\n", w.big().path().display())).unwrap();
    let left = cd::remove(&w, &w.paths(), &w.drive).unwrap().unwrap();
    assert_eq!((left.files, moved_out(&left.to[0])), (1, vec!["uploads/edit.txt".to_string()]));
    let theirs = ["vfs", "vfsMeta"].map(|part| ["seen.mkv", "theirs.txt"].map(|f| format!("{part}/{SHARED}/{f}"))).concat();
    assert_eq!(w.shared(), theirs);
    assert!(!w.home().join(CACHE).join(OWN).exists());
}

/// Nobody else would send them.
#[test]
fn the_uploads_that_an_alias_never_took_over_are_moved_out_when_it_is_removed() {
    let w = World::alias("aliasnever");
    assert!(w.start());
    w.stop();
    w.unsent_in(OWN, SHARED, "edit.txt", "old", "my edit");
    w.unsent_in("", SHARED, "edit.txt", "old", "an older edit");
    w.unsent_in("", SHARED, "before.txt", "old", "my edit");
    w.seen(&format!("{SHARED}/seen.mkv"));
    let left = cd::remove(&w, &w.paths(), &w.drive).unwrap().unwrap();
    assert_eq!(left.files, 2);
    assert_eq!(moved_out(&left.to[0]), ["uploads/before.txt", "uploads/edit.txt", "uploads/edit.txt"]);
    assert_eq!(w.cached().iter().filter(|f| f.ends_with("seen.mkv")).count(), 2, "the other remote may be mounted by hand");
}

/// A new file name cannot be given on another disk: what has all its parts waits in the usual place instead.
#[test]
fn an_upload_that_cannot_go_along_is_set_aside_and_goes_into_the_cloud() {
    let w = World::alias("otherdisk");
    let Some(disk) = other_disk(&w, "own-cache") else { return };
    assert!(w.start());
    w.stop();
    let caches = w.home().join(CACHE).join("minos-cloud-caches");
    fs::remove_dir_all(&caches).unwrap_or_default();
    fs::create_dir_all(w.home().join(CACHE)).unwrap();
    std::os::unix::fs::symlink(&disk, &caches).unwrap();
    w.on_the_drive("edit.txt", "old");
    w.unsent_in("", SHARED, "edit.txt", "old", "my edit");
    let (up, t) = (w.start(), Instant::now());
    while !w.has("edit.txt", "my edit") && t.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let (has, left) = (w.has("edit.txt", "my edit"), w.cached());
    fs::remove_dir_all(&disk).unwrap();
    assert!(up && has && !left.iter().any(|f| f.ends_with("edit.txt")), "{up} {has} {left:?}");
}

/// The table of mounts has those of every account of this computer.
#[test]
fn the_drive_of_another_account_with_the_same_name_is_not_ours() {
    let w = World::other("neighbour", STANDARD, |_| {});
    assert!(w.start());
    w.stop();
    let table = w.dir.join("mountinfo");
    let theirs = "41 22 0:98 / /home/other/Cloud/a_b-c rw shared:20 - fuse.rclone a_b-c: rw,user_id=4242,group_id=4242\n";
    w.save("a.txt", "a");
    fs::write(&table, theirs).unwrap();
    assert!(w.start(), "what was saved in the folder is taken");
    w.told(1);
    assert!(w.has("a.txt", "a"));
    w.stop();
    w.save("b.txt", "b");
    fs::write(&table, theirs).unwrap();
    let out = w.home().join("Cloud/a_b-c (not uploaded)");
    assert_eq!(cd::not_in(&w, &w.drive), Some(cd::Left { files: 1, to: vec![out.clone()] }));
    let args = ["move-out", "a_b-c", "drive", w.drive.path().to_str().unwrap()];
    assert_eq!(cd::Sys::act(&w, "minos-cloud", &args), Ok(()));
    assert_eq!(moved_out(&out), ["saved/b.txt"]);
}

#[test]
fn proton_drive_is_removed_the_same_way() {
    let w = World::new("protonout");
    w.save("a.txt", "saved while it was off");
    w.unsent("b.txt", "old", "not uploaded yet");
    // a synced copy that another program keeps is none of it
    w.remote(false);
    assert_eq!(cd::not_in(&w, &w.drive).unwrap().files, 1);
    w.remote(true);
    let left = cd::Left { files: 2, to: vec![w.home().join("Cloud/Proton Drive (not uploaded)")] };
    assert_eq!(cd::remove(&w, &w.paths(), &w.drive), Ok(Some(left.clone())));
    assert_eq!(moved_out(&left.to[0]), ["saved/a.txt", "uploads/b.txt"]);
    assert!(w.cache_is_empty() && !w.folder().exists());
}

// ---- the list of what waits (uploads.rs)

/// Runs inside of a [`World`], with its home folder and programs: this test, called by [`World::uploads`].
#[test]
fn in_a_world() {
    let Some(what) = std::env::var_os("MINOS_TEST_UPLOADS").map(|w| w.into_string().unwrap()) else { return };
    let drive = if std::env::var_os("MINOS_TEST_PROTON").is_some() {
        CloudDrive::proton().unwrap()
    } else {
        CloudDrive::new(cd::load(&cd::Paths::user()).remove(0)).unwrap()
    };
    let list = uploads::list(&drive, true);
    let said = match what.split_once(' ') {
        None => {
            let can = |u: &uploads::Upload| {
                [u.retry.then_some("retry"), u.keep.as_ref().map(|_| "keep")].into_iter().flatten().collect::<Vec<_>>()
            };
            let line = |u: &uploads::Upload| format!("{} {} {:?} {:?}", u.name.display(), u.size, u.state, can(u));
            assert!(list.uploads.iter().all(|u| u.since.is_some()), "{list:?}");
            list.uploads.iter().map(line).collect::<Vec<_>>().join("\n")
        }
        Some(("retry", name)) => format!("{:?}", uploads::retry(&drive, &[name.into()])),
        Some((_, name)) => {
            let upload = list.uploads.iter().find(|u| u.name == Path::new(name)).unwrap();
            let at = if what.starts_with("keep-cached") { uploads::At::Cache } else { upload.at.clone() };
            format!("{:?}", uploads::keep_here(&drive, &uploads::Upload { at, ..upload.clone() }))
        }
    };
    fs::write(std::env::var_os("MINOS_TEST_SAID").unwrap(), said).unwrap();
}

impl World {
    /// What the window shows ("list"), and what its buttons do: "retry NAME", "keep NAME".
    fn uploads(&self, what: &str) -> String {
        let said = self.dir.join("said");
        let _ = fs::remove_file(&said);
        let mut c = self.command(std::env::current_exe().unwrap().to_str().unwrap());
        c.args(["in_a_world", "--exact"]).env("MINOS_TEST_UPLOADS", what).env("MINOS_TEST_SAID", &said);
        if self.drive.is_proton() {
            c.env("MINOS_TEST_PROTON", "1");
        }
        let out = c.output().unwrap();
        fs::read_to_string(&said).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stdout)))
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let t = Instant::now();
        while !done() {
            assert!(t.elapsed() < Duration::from_secs(20), "{what}: {}", self.uploads("list"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn asked(&self, call: &str) -> usize {
        fs::read_to_string(self.standin("asked")).unwrap_or_default().lines().filter(|l| *l == call).count()
    }
}

/// YGG-330: they were seen nowhere, and "Retry sync" said that the time was over.
#[test]
fn a_refused_upload_is_listed_with_its_cause_and_goes_up_again_at_once() {
    let mut w = World::new("listed");
    w.can = |r| {
        r.queue = vec!["Docs/b.txt".into()];
        (r.tries, r.ended) = (3, vec![("Docs/b.txt", "a draft exist - usually this means a file is being uploaded at another client")]);
    };
    assert!(w.start());
    w.unsent("Docs/b.txt", "old", "text");
    assert_eq!(w.uploads("list"), r#"Docs/b.txt 0 Failed(Draft) ["retry"]"#, "it cannot be taken from a running rclone");
    assert_eq!(w.uploads("retry Docs/b.txt"), "Ok(1)");
    assert_eq!(w.asked("vfs/queue-set-expiry"), 1);
    assert!(w.uploads("retry Docs/c.txt").contains("nothing is waiting there anymore"));
    // also when the window did not see yet that the drive is on
    let before = w.cached();
    assert!(w.uploads("keep-cached Docs/b.txt").contains("Nothing was changed: Proton Drive is connected"));
    assert_eq!(w.cached(), before);
}

#[test]
fn what_was_set_aside_is_sent_again_by_the_one_who_asks_the_cloud_first() {
    let w = World::other("again", STANDARD, |r| r.refuses = Some("insufficient_space"));
    assert!(w.start());
    w.stop();
    w.save("Docs/a.txt", "my work");
    assert!(w.start());
    w.until("the cloud refuses it", || w.uploads("list").contains("Failed"));
    assert_eq!(w.uploads("list"), r#"Docs/a.txt 7 Failed(Full) ["retry", "keep"]"#);
    let sent = w.asked("operations/copyfile");
    assert_eq!(w.uploads("retry Docs/a.txt"), "Ok(1)");
    // by itself it would be tried after half a minute
    let t = Instant::now();
    w.until("it is sent again", || w.asked("operations/copyfile") > sent);
    assert!(t.elapsed() < Duration::from_secs(15), "{:?}", t.elapsed());

    let out = w.home().join("Cloud/a_b-c (not uploaded)/Docs/a.txt");
    assert_eq!(w.uploads("keep Docs/a.txt"), format!("Ok({out:?})"));
    assert_eq!((fs::read_to_string(&out).unwrap(), w.uploads("list")), ("my work".into(), String::new()));
    w.stop();
    // nobody is there who would ask
    fs::create_dir_all(w.home().join(".local/share/minos/cloud-waiting/a_b-c/saved 2026-12-20 10-00-00")).unwrap();
    fs::write(w.home().join(".local/share/minos/cloud-waiting/a_b-c/saved 2026-12-20 10-00-00/b.txt"), "b").unwrap();
    assert!(w.uploads("retry b.txt").starts_with("Err("));
}

#[test]
fn an_upload_is_taken_out_of_rclones_cache_only_while_the_drive_is_off() {
    let w = World::other("keepcached", STANDARD, |_| {});
    assert!(w.start());
    w.stop();
    w.unsent("Docs/a.txt", "old", "my work");
    w.save("b.txt", "saved while it was off");
    assert_eq!(w.uploads("list"), "Docs/a.txt 7 Waiting [\"keep\"]\nb.txt 22 Waiting []");
    let unit = w.drive.unit().unwrap();
    let before = w.cached();
    for state in ["activating", "active", "deactivating", "reloading", ""] {
        fs::write(w.standin(&unit), state).unwrap();
        assert!(w.uploads("keep Docs/a.txt").contains("Nothing was changed"), "{state}");
        assert_eq!(w.cached(), before, "{state}");
    }
    // another rclone that somebody started by hand has the same cache
    fs::write(w.standin(&unit), "inactive").unwrap();
    let hand =
        format!("41 22 0:98 / {} rw - fuse.rclone a_b-c: rw,user_id={}\n", w.home().join("hand").display(), unsafe { libc::geteuid() });
    fs::write(w.dir.join("mountinfo"), hand).unwrap();
    assert!(w.uploads("keep Docs/a.txt").contains("Nothing was changed"));
    assert_eq!(w.cached(), before);
    fs::write(w.dir.join("mountinfo"), "").unwrap();
    let out = w.home().join("Cloud/a_b-c (not uploaded)/Docs/a.txt");
    assert_eq!(w.uploads("keep Docs/a.txt"), format!("Ok({out:?})"));
    assert_eq!(fs::read_to_string(&out).unwrap(), "my work");
    assert!(w.cache_is_empty(), "{:?}", w.cached());
    assert!(w.start());
    w.told(1);
    assert!(w.has("b.txt", "saved while it was off"));
    assert!(!w.standin("drive").join("Docs/a.txt").exists(), "it is not uploaded");
}

/// An rclone that begins in the same moment would show the file as zeros, or forget the upload.
#[test]
fn an_upload_is_not_taken_out_while_a_start_has_the_turn_or_another_drive_has_the_cache() {
    let w = World::other("keepturn", STANDARD, |_| {});
    assert!(w.start());
    w.stop();
    w.unsent("a.txt", "old", "my work");
    let before = w.cached();
    // nobody knows of an alias that was never on what it stands for
    let twin = Drive { name: "twin".into(), kind: Kind::Remote { provider: "alias".into(), mount: w.home().join("Cloud/twin") } };
    cd::save(&w.paths(), &[w.drive.clone(), twin.clone()]).unwrap();
    fs::write(w.standin(&twin.unit().unwrap()), "activating").unwrap();
    assert!(w.uploads("keep a.txt").contains("Nothing was changed: another drive that may have the same files is connected"));
    assert_eq!(w.cached(), before);
    fs::write(w.standin(&twin.unit().unwrap()), "inactive").unwrap();

    let turn = fs::File::create(w.dir.join("run/minos-cloud.lock")).unwrap();
    turn.lock().unwrap();
    std::thread::scope(|s| {
        let kept = s.spawn(|| w.uploads("keep a.txt"));
        std::thread::sleep(Duration::from_millis(500));
        let (waits, cached) = (!kept.is_finished(), w.cached());
        // the drive is about to be on by then
        fs::write(w.standin(&w.drive.unit().unwrap()), "activating").unwrap();
        drop(turn);
        assert!(waits && kept.join().unwrap().contains("Nothing was changed"));
        assert_eq!((&cached, &w.cached()), (&before, &before));
    });
}

/// The line under the drive counts them, and the list said that there is nothing.
#[test]
fn the_uploads_of_an_alias_among_the_files_of_another_drive_are_listed_too() {
    let w = World::alias("listedalias");
    assert!(w.start());
    w.stop();
    let big = w.big();
    cd::save(&w.paths(), &[w.drive.clone(), big.clone()]).unwrap();
    w.unsent_in("", SHARED, "Docs/edit.txt", "old", "my edit");
    assert_eq!(w.uploads("list"), "Docs/edit.txt 7 Waiting []");
    // that one may be at work on them in a moment: they stay there
    fs::write(w.standin(&big.unit().unwrap()), "active").unwrap();
    assert!(w.start());
    assert_eq!(w.uploads("list"), "Docs/edit.txt 7 Waiting []");
}

/// rclone alone would put it over what another computer saved since.
#[test]
fn an_upload_that_stayed_is_sent_again_only_by_the_one_who_asks_the_cloud_first() {
    let w = World::new("keptagain");
    w.on_the_drive("a.txt", "the old text");
    w.unsent("a.txt", "the old text", "the new text");
    assert!(w.start());
    let listens = w.dir.join("run/proton-drive.wanted");
    w.until("it is looked after", || listens.exists());
    assert_eq!(w.uploads("retry a.txt"), "Ok(1)");
    fs::remove_file(listens).unwrap();
    assert!(w.uploads("retry a.txt").contains("isn't running"), "{}", w.uploads("retry a.txt"));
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
