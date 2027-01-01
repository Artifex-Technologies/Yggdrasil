//! minos-cloud: link local folders to cloud folders and verify they match.
//!
//!   minos-cloud link NAME LOCAL_DIR REMOTE     e.g. link docs ~/Documents/Github "proton:My files/Documents/Github"
//!   minos-cloud links
//!   minos-cloud verify [NAME]                  exit 0 only if every file was matched by hash
//!   minos-cloud unlink NAME
//!   minos-cloud park-uploads [UNIT]            before a cloud drive's mount: ask the cloud about the uploads that wait in rclone's cache,
//!                                              set aside those it has something against, and what was saved in the drive's folder while
//!                                              it was off
//!   minos-cloud resume-uploads [UNIT]          once it is mounted: look after the uploads that stayed with rclone, and send all that
//!                                              was set aside into the cloud
//!   minos-cloud put-back [UNIT]                after it ended: remove a mount that rclone left dead, and after a start that failed put
//!                                              what was saved in the drive's folder back there
//!   minos-cloud not-in NAME TYPE FOLDER        of a cloud drive that is to be removed: how many files are not in the cloud yet, and
//!                                              the folders they go to, as JSON
//!   minos-cloud move-out NAME TYPE FOLDER      moves them there: nothing is left that the next drive of that name would get
//!   minos-cloud proton-defaults                add replace_existing_draft = true to rclone's `proton` remote when it is missing
//!                                              (the config's contents are never printed)
//!
//! Those with an UNIT, and the last one, are run by a mount's unit: Proton Drive's own (data/proton-drive.service), and the UNIT of a
//! drive that Settings > Cloud Storage added (data/yggdrasil-cloud-.service.d). Settings runs those with a NAME and TYPE.
//!
//! Read-only: verification never changes either side. Needs `rclone` on PATH.

use std::cell::{OnceCell, RefCell};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use minos_core::cloud::{self, Link, Problem};
use minos_core::drives::{self, CloudDrive};
use minos_core::fileops;
use minos_core::held::{self, Drive, Traits};
use yggdrasil_clouddrives::{self as cd, Kind};

/// A drive as its unit mounts it.
struct Mounted<'a> {
    drive: &'a CloudDrive,
    start: Instant,
    /// Where it is told which files the person wants to be sent now: from the first wait on, when no other run is at work any more.
    wanted: OnceCell<Option<UnixDatagram>>,
}

impl Mounted<'_> {
    fn wanted_socket(&self) -> Option<&UnixDatagram> {
        let bind = || {
            let at = self.drive.wanted_socket();
            let _ = fs::remove_file(&at);
            UnixDatagram::bind(at).ok()
        };
        self.wanted.get_or_init(bind).as_ref()
    }
}

impl Drop for Mounted<'_> {
    fn drop(&mut self) {
        if self.wanted.take().flatten().is_some() {
            let _ = fs::remove_file(self.drive.wanted_socket());
        }
    }
}

impl Drive for Mounted<'_> {
    fn folder(&self) -> &Path {
        self.drive.folder()
    }

    fn remote(&self) -> &str {
        &self.drive.remote
    }

    fn traits(&self) -> Option<Traits> {
        self.drive.traits()
    }

    fn mounted(&self) -> bool {
        self.drive.mounted()
    }

    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<serde_json::Value, String> {
        serde_json::from_str(&cloud::rc_at(&self.drive.socket, call, with, Duration::from_secs(30))?).map_err(|e| e.to_string())
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn wait(&self, time: Duration) {
        // what is left of a millisecond counts: no time at all would ask again and again
        let ms = time.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        let heard = self.wanted_socket().map(|s| {
            let mut fd = libc::pollfd { fd: s.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one entry, as said, and it is there for as long as the call takes
            unsafe { libc::poll(&mut fd, 1, ms) }
        });
        // without the socket nobody can ask for anything
        if heard.is_none_or(|n| n < 0) {
            std::thread::sleep(time);
        }
    }

    fn wanted(&self) -> Vec<PathBuf> {
        let (mut all, mut name) = (vec![], vec![0; libc::PATH_MAX as usize]);
        if let Some(s) = self.wanted_socket().filter(|s| s.set_nonblocking(true).is_ok()) {
            while let Ok(len) = s.recv(&mut name) {
                all.push(OsStr::from_bytes(&name[..len]).into());
            }
            let _ = s.set_nonblocking(false);
        }
        all
    }

    fn tell(&self, text: &str) -> bool {
        self.drive.tell(text)
    }
}

/// An rclone of its own that asks the cloud before the mount starts. It has a control connection that only this account can open, in the
/// runtime folder, and it has ended when this is dropped: an account is never used by two at once.
struct Ahead<'a> {
    drive: &'a CloudDrive,
    rclone: RefCell<Child>,
    socket: PathBuf,
    start: Instant,
}

impl Ahead<'_> {
    fn start(drive: &CloudDrive) -> io::Result<Ahead<'_>> {
        let socket = drive.ahead_socket();
        // one that was killed leaves it behind, and rclone takes none that is there
        let _ = fs::remove_file(&socket);
        let addr = format!("unix://{}", socket.display());
        let rclone = Command::new("rclone").args(["rcd", "-q", "--rc-no-auth", "--rc-addr", &addr]).stdin(Stdio::null()).spawn();
        // without the system's number, which means that an upload cannot be set aside
        let rclone = rclone.map_err(|e| io::Error::other(e.to_string()))?;
        let ahead = Ahead { drive, rclone: rclone.into(), socket, start: Instant::now() };
        while !ahead.socket.exists() {
            if !ahead.mounted() || ahead.start.elapsed() > Duration::from_secs(15) {
                return Err(io::Error::other("rclone does not start"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(ahead)
    }
}

impl Drive for Ahead<'_> {
    fn folder(&self) -> &Path {
        Path::new("")
    }

    fn remote(&self) -> &str {
        &self.drive.remote
    }

    fn traits(&self) -> Option<Traits> {
        self.drive.traits()
    }

    fn step(&self) -> Duration {
        self.drive.step()
    }

    fn mounted(&self) -> bool {
        matches!(self.rclone.borrow_mut().try_wait(), Ok(None))
    }

    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<serde_json::Value, String> {
        serde_json::from_str(&cloud::rc_at(&self.socket, call, with, Duration::from_secs(10))?).map_err(|e| e.to_string())
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn tell(&self, _: &str) -> bool {
        false
    }
}

impl Drop for Ahead<'_> {
    fn drop(&mut self) {
        let rclone = self.rclone.get_mut();
        // SAFETY: a plain call. The number is still its own: nobody has waited for it
        unsafe { libc::kill(rclone.id() as libc::pid_t, libc::SIGTERM) };
        let asked = Instant::now();
        while matches!(rclone.try_wait(), Ok(None)) {
            if asked.elapsed() > Duration::from_secs(5) {
                let _ = rclone.kill();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = fs::remove_file(&self.socket);
    }
}

/// Before the mount starts. An error keeps it from starting.
fn park(drive: &CloudDrive) -> Result<(), String> {
    // nothing at all is touched when the folder may not be taken
    drive.check_folder().map_err(|e| e.to_string())?;
    // what the drive stands for, when that is not known or something would be taken from there: somebody may have changed it since
    let asked = drive.unknown() || !drive.left_behind().is_empty();
    let ahead = if asked { Ahead::start(drive).ok() } else { None };
    let told = ahead.as_ref().is_some_and(|ahead| drive.note_cache(&ahead.socket));
    let (left, why) = if asked && !told { (drive.left_behind().len(), None) } else { drive.take_over() };
    if left > 0 {
        let why = why.map_or("it is not known whether they are this drive's".into(), |e| fileops::reason(&e));
        eprintln!("{left} waiting uploads are still among the files of another drive, until the next start: {why}");
    }
    let (data, meta) = drive.cache().ok_or("no home folder")?;
    let parked = held::park(&data, &meta, &drive.places, || ahead.map_or_else(|| Ahead::start(drive), Ok));
    let (aside, stay, took) = parked
        .inspect_err(|e| drive.uploads_in_the_way(&data, e))
        .map_err(|e| format!("uploads that wait: {e}. The drive stays off until the next try"))?;
    if aside > 0 {
        println!("{aside} waiting uploads: set aside, they go into the cloud once the drive is on");
    }
    // rclone begins with the uploads it kept while it still looks up the others: they wait until it is mounted and `resume-uploads` has
    // seen to them
    let wait = if stay.is_empty() { String::new() } else { format!("RCLONE_VFS_WRITE_BACK={}s\n", 5 + took.as_secs()) };
    let cache = drive.cache_env();
    match drive.set_env(&(cache.clone() + &wait)) {
        // its rclone would be at work on the files of another drive
        Err(e) if !cache.is_empty() => return Err(format!("its rclone cannot be given a cache of its own: {e}")),
        _ => {}
    }
    let _ = fs::remove_file(drive.stay_file());
    if !stay.is_empty() {
        let noted = serde_json::to_vec(&stay).map_err(Into::into).and_then(|text| fs::write(drive.stay_file(), text));
        let _ = noted.inspect_err(|e| eprintln!("the uploads that stay with rclone: cannot be noted, so nobody looks after them: {e}"));
    }
    if drive.drive.is_proton() {
        let old = cloud::cache_root().map(|c| c.with_file_name("minos-parked-uploads")).unwrap_or_default();
        match held::move_old(&old, &drive.places) {
            Ok(n) if n > 0 => println!("{n} uploads parked by an earlier version: set aside"),
            Ok(_) => {}
            Err(e) => eprintln!("uploads parked by an earlier version: cannot be set aside: {e}"),
        }
    }
    match drive.take_folder() {
        Ok(true) => println!("files saved in the folder while the drive was off: set aside, they go into the cloud once it is on"),
        Ok(false) => {}
        Err(e) => return Err(format!("files saved in the folder while the drive was off: cannot be set aside: {e}")),
    }
    Ok(())
}

/// Once it is mounted. The unit's ExecStartPost must return at once, so the slow part runs as its own process.
fn resume(drive: &CloudDrive, unit: &[&str]) -> Result<(), String> {
    drive.note_cache(&drive.socket);
    if !drive.places.iter().any(|p| p.is_dir()) && drive.stay().is_empty() {
        return Ok(());
    }
    let run = std::env::current_exe().and_then(|exe| Command::new(exe).arg(RUN).args(unit).stdin(Stdio::null()).spawn());
    run.map(|_| ()).map_err(|e| format!("cannot start sending the waiting files into the cloud: {e}"))
}

const RUN: &str = "resume-uploads-run";

/// What is not in the cloud when a drive is removed, or when one is added under the name of an earlier one.
fn removal(args: &[&str]) -> Option<Result<(), String>> {
    let [what @ ("not-in" | "move-out"), name, provider, folder] = args else { return None };
    let kind = Kind::Remote { provider: provider.to_string(), mount: folder.into() };
    let drive = Some(cd::Drive { name: name.to_string(), kind }).filter(|d| cd::valid_name(name) && cd::valid_path(d.path()))?;
    let drive = CloudDrive::new(drive)?;
    if *what == "move-out" {
        return Some(drive.move_out().map_err(|e| fileops::reason(&e)));
    }
    let (files, to) = drive.not_in()?;
    println!("{}", serde_json::json!({ "files": files, "to": to.iter().map(|to| to.to_string_lossy()).collect::<Vec<_>>() }));
    Some(Ok(()))
}

/// The unit of a cloud drive's mount runs these around rclone.
fn unit_command(args: &[&str]) -> Option<Result<(), String>> {
    let (step, unit) = args.split_first().filter(|(step, _)| ["park-uploads", "resume-uploads", RUN, "put-back"].contains(step))?;
    if *step == "park-uploads" {
        // also of a unit that is not known: its rclone starts next
        let _ = drives::turn();
    }
    let drive = match unit {
        [] => CloudDrive::proton()?,
        [unit] => match CloudDrive::of_unit(unit) {
            Some(drive) => drive,
            // one that is not known is mounted as it would be without this program
            None => return Some(Ok(())),
        },
        _ => return None,
    };
    Some(match *step {
        "park-uploads" if drive.left_alone() => {
            let _ = fs::remove_file(drive.stay_file());
            if !drive.drive.is_proton() {
                let _ = drive.set_env("");
            }
            Ok(())
        }
        "park-uploads" => park(&drive),
        "resume-uploads" => resume(&drive, unit),
        RUN => {
            held::bring_in(&drive.places, &drive.stay(), &Mounted { drive: &drive, start: Instant::now(), wanted: OnceCell::new() });
            Ok(())
        }
        _ => {
            held::put_back(drive.folder(), &drive.places);
            Ok(())
        }
    })
}

fn main() -> ExitCode {
    // by these the mount's rclone opens its control connection, and any other rclone would try the same (`CloudDrive::set_env`)
    for name in ["RCLONE_RC", "RCLONE_RC_ADDR", "RCLONE_RC_NO_AUTH"] {
        std::env::remove_var(name);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["proton-defaults"] {
        return match cloud::ensure_proton_replace_draft() {
            Ok(changed) => {
                if changed {
                    println!("rclone's proton remote now replaces a stale upload draft (replace_existing_draft = true)");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        };
    }
    // these need no link file
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match unit_command(&words).or_else(|| removal(&words)) {
        Some(Ok(())) => return ExitCode::SUCCESS,
        Some(Err(e)) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
        None => {}
    }
    let Some(path) = cloud::links_path() else {
        eprintln!("no config directory on this system");
        return ExitCode::from(2);
    };
    let mut links = cloud::load_links(&path);

    match words.as_slice() {
        ["link", name, local, remote] => {
            let local = PathBuf::from(local);
            if !local.is_dir() {
                eprintln!("{} is not a folder", local.display());
                return ExitCode::from(2);
            }
            links.retain(|l| l.name != *name);
            links.push(Link { name: name.to_string(), local, remote: remote.to_string() });
            if let Err(e) = cloud::save_links(&path, &links) {
                eprintln!("cannot save links: {e}");
                return ExitCode::from(2);
            }
            println!("linked {name}");
            ExitCode::SUCCESS
        }
        ["unlink", name] => {
            links.retain(|l| l.name != *name);
            match cloud::save_links(&path, &links) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("cannot save links: {e}");
                    ExitCode::from(2)
                }
            }
        }
        ["links"] => {
            for l in &links {
                let state = cloud::last_report(&l.name).map(|r| r.summary()).unwrap_or_else(|| "not verified".into());
                println!("{}\t{} <-> {}\t{}", l.name, l.local.display(), l.remote, state);
            }
            ExitCode::SUCCESS
        }
        ["verify"] | ["verify", _] => {
            let wanted = args.get(1);
            let todo: Vec<&Link> = links.iter().filter(|l| wanted.is_none_or(|w| &l.name == w)).collect();
            if todo.is_empty() {
                eprintln!("no matching link (see `minos-cloud links`)");
                return ExitCode::from(2);
            }
            let mut all_ok = true;
            for l in todo {
                match cloud::verify_link(l) {
                    Ok(r) => {
                        println!("{}: {}", l.name, r.summary());
                        for p in r.problems.iter().take(50) {
                            match p {
                                Problem::MissingLocal(f) => println!("  missing locally:   {f}"),
                                Problem::MissingRemote(f) => println!("  not uploaded yet:  {f}"),
                                Problem::SizeDiffers(f) => println!("  size differs:      {f}"),
                                Problem::HashDiffers(f) => println!("  CONTENT differs:   {f}"),
                            }
                        }
                        if r.problems.len() > 50 {
                            println!("  ... and {} more", r.problems.len() - 50);
                        }
                        all_ok &= r.is_fully_verified();
                    }
                    Err(e) => {
                        eprintln!("{}: {e}", l.name);
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        _ => {
            eprintln!(
                "usage: minos-cloud link NAME LOCAL REMOTE | links | verify [NAME] | unlink NAME | park-uploads [UNIT] | resume-uploads [UNIT] | put-back [UNIT] | not-in NAME TYPE FOLDER | move-out NAME TYPE FOLDER | proton-defaults"
            );
            ExitCode::from(2)
        }
    }
}
