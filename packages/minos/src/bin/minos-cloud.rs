//! minos-cloud: link local folders to cloud folders and verify they match.
//!
//!   minos-cloud link NAME LOCAL_DIR REMOTE     e.g. link docs ~/Documents/Github "proton:My files/Documents/Github"
//!   minos-cloud links
//!   minos-cloud verify [NAME]                  exit 0 only if every file was matched by hash
//!   minos-cloud unlink NAME
//!   minos-cloud park-uploads                   before Proton Drive's mount: ask the cloud about the uploads that wait in rclone's cache,
//!                                              set aside those it has something against, and what was saved in ~/ProtonDrive while
//!                                              the drive was off
//!   minos-cloud resume-uploads                 once it is mounted: look after the uploads that stayed with rclone, and send all that
//!                                              was set aside into the cloud
//!   minos-cloud put-back                       after it ended: remove a mount that rclone left dead, and after a start that failed put
//!                                              what was saved in ~/ProtonDrive back there
//!   minos-cloud proton-defaults                add replace_existing_draft = true to rclone's `proton` remote when it is missing
//!                                              (the config's contents are never printed)
//!
//! The last four are run by the mount's unit, data/proton-drive.service.
//!
//! Read-only: verification never changes either side. Needs `rclone` on PATH.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use minos_core::cloud::{self, Link, Problem};
use minos_core::held::{self, Drive};
use minos_core::places;

/// Proton Drive as the unit mounts it.
struct Mounted {
    folder: PathBuf,
    start: Instant,
}

impl Drive for Mounted {
    fn folder(&self) -> &Path {
        &self.folder
    }

    fn mounted(&self) -> bool {
        places::mounted_at(&places::mountinfo(), &self.folder).is_some_and(|m| m.is_proton())
    }

    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<serde_json::Value, String> {
        serde_json::from_str(&cloud::rc(call, with, Duration::from_secs(30))?).map_err(|e| e.to_string())
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn tell(&self, text: &str) -> bool {
        // the text can start with a file's name, and that with a "-"
        let args = ["-a", "Minos", "-i", "minos", "--", "Proton Drive", text];
        Command::new("notify-send").args(args).stdin(Stdio::null()).status().is_ok_and(|s| s.success())
    }
}

/// An rclone of its own that asks the cloud before the mount starts. It has a control connection that only this account can open, in the
/// runtime folder, and it has ended when this is dropped: an account is never used by two at once.
struct Ahead {
    rclone: RefCell<Child>,
    socket: PathBuf,
    start: Instant,
}

impl Ahead {
    fn start(mount: &Path) -> io::Result<Ahead> {
        let socket = mount.with_file_name("rclone-proton-ahead.sock");
        // one that was killed leaves it behind, and rclone takes none that is there
        let _ = fs::remove_file(&socket);
        let addr = format!("unix://{}", socket.display());
        let rclone = Command::new("rclone").args(["rcd", "-q", "--rc-no-auth", "--rc-addr", &addr]).stdin(Stdio::null()).spawn()?;
        let ahead = Ahead { rclone: rclone.into(), socket, start: Instant::now() };
        while !ahead.socket.exists() {
            if !ahead.mounted() || ahead.start.elapsed() > Duration::from_secs(15) {
                return Err(io::Error::other("rclone does not start"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(ahead)
    }
}

impl Drive for Ahead {
    fn folder(&self) -> &Path {
        Path::new("")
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

impl Drop for Ahead {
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
fn park(folder: &Path, cache: &Path, waiting: &[PathBuf], socket: &Path) -> Result<(), String> {
    let (data, meta) = (cache.join("vfs").join("proton"), cache.join("vfsMeta").join("proton"));
    let ahead = || Ahead::start(socket);
    let (aside, stay, took) =
        held::park(&data, &meta, waiting, ahead).map_err(|e| format!("uploads that wait: {e}. The drive stays off until the next try"))?;
    if aside > 0 {
        println!("{aside} waiting uploads: set aside, they go into the cloud once the drive is on");
    }
    // rclone begins with the uploads it kept while it still looks up the others: they wait until it is mounted and `resume-uploads` has
    // seen to them
    let _ = match stay {
        0 => fs::remove_file(env_file(socket)),
        n => fs::write(env_file(socket), format!("RCLONE_VFS_WRITE_BACK={}s\n{STAY}{n}\n", 5 + took.as_secs())),
    };
    match held::move_old(&cache.with_file_name("minos-parked-uploads"), waiting) {
        Ok(n) if n > 0 => println!("{n} uploads parked by an earlier version: set aside"),
        Ok(_) => {}
        Err(e) => eprintln!("uploads parked by an earlier version: cannot be set aside: {e}"),
    }
    match held::take_folder(folder, waiting) {
        Ok(true) => println!("files saved in the folder while the drive was off: set aside, they go into the cloud once it is on"),
        Ok(false) => {}
        Err(e) => return Err(format!("files saved in the folder while the drive was off: cannot be set aside: {e}")),
    }
    Ok(())
}

/// Settings for the mount's rclone, read by the unit. It is there when uploads stayed with rclone, and says how many.
fn env_file(socket: &Path) -> PathBuf {
    socket.with_file_name("proton-drive.env")
}

const STAY: &str = "MINOS_UPLOADS_STAY=";

fn stay(socket: &Path) -> u64 {
    let text = fs::read_to_string(env_file(socket)).unwrap_or_default();
    text.lines().find_map(|l| l.strip_prefix(STAY)?.parse().ok()).unwrap_or(0)
}

/// The Proton Drive mount's unit runs these around rclone; they need no link file.
fn unit_command(args: &[&str]) -> Option<ExitCode> {
    let (folder, cache, socket) = (dirs::home_dir()?.join("ProtonDrive"), cloud::cache_root()?, cloud::rc_socket()?);
    let waiting = held::waiting_places(&folder);
    match args {
        ["park-uploads"] => {
            // mounted already: nothing is in the way, and rclone has its cache in use. Without the remote the folder is somebody's
            // synced copy, which another program keeps
            if places::mounted_at(&places::mountinfo(), &folder).is_some() || !cloud::proton_configured() {
                return Some(ExitCode::SUCCESS);
            }
            Some(match park(&folder, &cache, &waiting, &socket) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            })
        }
        ["put-back"] => {
            held::put_back(&folder, &waiting);
            Some(ExitCode::SUCCESS)
        }
        // the unit's ExecStartPost must return at once, so the slow part runs as its own process
        ["resume-uploads"] => {
            if !waiting.iter().any(|p| p.is_dir()) && stay(&socket) == 0 {
                return Some(ExitCode::SUCCESS);
            }
            let exe = std::env::current_exe().ok()?;
            Some(match Command::new(exe).arg("resume-uploads-run").stdin(Stdio::null()).spawn() {
                Ok(_) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("cannot start sending the waiting files into the cloud: {e}");
                    ExitCode::from(1)
                }
            })
        }
        ["resume-uploads-run"] => {
            held::bring_in(&waiting, stay(&socket), &Mounted { folder, start: Instant::now() });
            Some(ExitCode::SUCCESS)
        }
        _ => None,
    }
}

fn main() -> ExitCode {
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
    if let Some(code) = unit_command(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        return code;
    }
    let Some(path) = cloud::links_path() else {
        eprintln!("no config directory on this system");
        return ExitCode::from(2);
    };
    let mut links = cloud::load_links(&path);

    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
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
                "usage: minos-cloud link NAME LOCAL REMOTE | links | verify [NAME] | unlink NAME | park-uploads | resume-uploads | put-back | proton-defaults"
            );
            ExitCode::from(2)
        }
    }
}
