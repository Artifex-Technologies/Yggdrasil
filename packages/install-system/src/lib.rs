//! yggdrasil-install-system: installs the operating system from its live medium (archiso) onto a disk. Yggdrasil's installer
//! window runs it as root (pkexec) and shows what it says; it can also be run by hand. Nothing is asked here: the choices come
//! as one JSON object on standard input, so passwords never appear on a command line.
//!
//! ```text
//! {"disk": "/dev/nvme0n1", "mode": "erase",
//!  "encrypt": true, "encrypt_password": "...",          (LUKS2; one password at start-up, its key slot the only one on systemd-boot)
//!  "user": {"name": "Full Name", "login": "me", "password": "..."},
//!  "hostname": "my-pc", "timezone": "Europe/Berlin", "locale": "en_US.UTF-8", "keymap": "us", "keymap_variant": "",
//!  "browsers": ["vivaldi", "librewolf"], "default_browser": "vivaldi",      (optional; ids from the OS's browser list)
//!  "extras": ["heimdall"],                                                  (optional; ids from the OS's optional parts)
//!  "font": "lexend", "font_mono": "opendyslexic-mono",     (optional; yggdrasil-conf's font list: /etc/fonts/conf.d/56-yggdrasil-font.conf)
//!  "layout": "windows"}                                     (optional; macos, the default, or windows: the new account's panel.conf)
//!
//! Partitions chosen by hand instead of the whole disk ("mode": "manual"; only on the disks the plan names):
//! {"disk": "/dev/nvme0n1", "mode": "manual", "new_table": false,
//!  "delete": [4],                                       (partition numbers, removed first)
//!  "create": [{"id": "a", "start": 512110190592, "size": 214748364800, "kind": "linux"}],   (bytes; kind linux|efi|xbootldr|swap)
//!  "use": [{"part": "/dev/nvme0n1p1", "mount": "/boot/efi", "format": null},                  (an existing EFI partition, kept)
//!          {"part": "new:a", "mount": "/", "format": "btrfs"}],
//!  "encrypt": true, "encrypt_password": "...", ...}    (/ and every other partition that is formatted, but for /boot/efi and /boot)
//! An encrypted partition is kept as /home, /var, /srv or /opt with its password (src/key_slots.rs: what becomes of its keys):
//!          {"part": "/dev/sda1", "mount": "/home", "format": null, "password": "..."}
//! On systemd-boot (the OS's `boot_loader`) a plan may add a boot partition, always formatted, at least 1 GiB, and needed
//! beside a kept EFI partition: {"part": "new:b", "mount": "/boot", "format": "vfat"} with a new partition of kind xbootldr.
//! The EFI partition ("/boot/efi" in the plan) is then mounted at /efi, or at /boot without one (install.rs, `Layout`;
//! src/systemd_boot.rs).
//! (The window's "Install beside Windows" is such a plan, made for the person: src/beside.rs.)
//! With too little free space beside Windows, the plan can shrink Windows' NTFS partition first, to a size in bytes (its end on
//! a MiB boundary), and put the new partition in the room made (src/ntfs.rs):
//!  "shrink": {"part": "/dev/nvme0n1p3", "size": 644245094400}
//! Partitions on more than one disk (YGG-310): "disk" is the one / goes on, and each further disk is named with what changes there
//! (nothing: its partitions are used as they are); "use" stays one list, and the new partitions' ids are unique over all disks:
//!  "more_disks": [{"disk": "/dev/sda", "new_table": true, "delete": [], "create": [{"id": "h", ...}], "shrink": {...}}]
//!
//! yggdrasil-install-system --check < plan.json      only check the plan, change nothing
//! yggdrasil-install-system --preflight              step 1's checks and nothing else (root, with the plan or a two-part plan's first
//!                                                    line on standard input: the medium, the disk, a manual layout; with nothing on
//!                                                    standard input and no root: whether the computer started with UEFI): `DONE`, or
//!                                                    `ERROR why`; changes nothing on a disk, but closes an encryption
//!                                                    that an earlier try left open
//! yggdrasil-install-system --disks                  the disks it could install onto (JSON), with their partitions and free space
//! yggdrasil-install-system --probe DISK             one of them read as root (JSON, as --disks writes a disk): a FAT's free
//!                                                    space, and whether each NTFS partition can be shrunk and how far
//!                                                    (src/ntfs.rs); reads only
//! yggdrasil-install-system --prefetch < choices      fetch beforehand what the install will download (src/prefetch.rs):
//!                                                    {"browsers": [...], "extras": [...]} on one line; stops when stdin closes
//! yggdrasil-install-system --updates                started by the install itself (src/updates.rs): fetches the updates since
//!                                                    the medium was made onto the new disk; ends when stdin closes
//! yggdrasil-install-system --secure-boot-enroll    on an installed system, run once by its unit after the first start: enrolls
//!                                                    the Secure Boot keys the install made (src/secure_boot.rs); exit 0 enrolled
//!                                                    or nothing to do, 1 not enrolled (it says why); never asks, never installs
//! yggdrasil-install-system --unattended             virtual-machine tests only: the plan from a drive of its own
//!                                                    (src/unattended.rs)
//! yggdrasil-install-system --check-medium           read and check the medium's image while the pages are answered
//!                                                    (src/medium.rs); stops when stdin closes
//! ```
//!
//! What it prints, one line each (the installer reads these): `STEP n N ms text` (step n of N has started, ms milliseconds
//! after the program did), `PROGRESS n P text` (P percent of step n is done, and what it is doing: src/progress.rs),
//! `INFO text` (something worth knowing), `WARN text` (something went wrong but the install goes on), `SAID program: line` (for
//! the log only: the last lines of a program that failed in step 8, src/failure.rs),
//! `UPDATES ...` (the updates being fetched, from a program beside the install: src/updates.rs),
//! `ERROR text` (the install stopped; nothing after this), `READY` (a two-part plan's first part is done), `TIMING {...}` (the
//! timing record it also writes into the new system, src/timing.rs), `DONE ms` (finished: the computer can restart into the
//! new system; `--check` says `DONE` alone). Exit codes: 0 done, 2 a plan that is refused (nothing was done), 1 the install
//! stopped (or it was not run as root). One install at a time: it holds a lock for its whole run (src/lock.rs), and a second
//! refuses. When the window is gone, its lines go to the journal instead (sys.rs, `say_line`) and the install goes on.
//!
//! The steps, what belongs to the operating system (its installer integration file and /etc/os-release) and the contract
//! with the window are described in docs/INSTALLER.md.

pub mod beside;
pub mod boot_files;
pub mod catalog;
pub mod conf;
pub mod disks;
pub mod esp;
pub mod failure;
pub mod install;
pub mod key_slots;
pub mod lock;
pub mod medium;
pub mod ntfs;
pub mod plan;
pub mod prefetch;
pub mod progress;
pub mod py;
pub mod pyjson;
pub mod secure_boot;
pub mod sys;
pub mod systemd_boot;
pub mod timing;
pub mod unattended;
pub mod updates;

use std::io::Read;

use install::{Ctx, Host};
use py::{Fail, R};
use pyjson::{loads, Py, PLAN_NESTING};
use sys::System;

/// YGGDRASIL_INSTALL_SFS and YGGDRASIL_INSTALL_TARGET (the system to copy and where it goes), when set.
#[derive(Clone, Debug, Default)]
pub struct Env {
    pub sfs: Option<String>,
    pub target: Option<String>,
}

impl Env {
    pub fn from_process() -> Env {
        let var = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
        Env { sfs: var("YGGDRASIL_INSTALL_SFS"), target: var("YGGDRASIL_INSTALL_TARGET") }
    }
}

const PROG: &str = "yggdrasil-install-system";

/// Where the script stopped with a traceback: one line on standard error, exit code 1.
fn traceback(sys: &mut dyn System, e: Fail) -> i32 {
    let m = match e {
        Fail::Stop(m) | Fail::Crash(m) => m,
    };
    sys.err(&format!("{PROG}: unexpected error: {m}"));
    1
}

/// The plan from standard input: Err(()) when it is not JSON (not UTF-8, not JSON as json.loads reads it, a lone surrogate,
/// nested deeper than a plan is).
pub fn read_plan(bytes: &[u8]) -> Result<Py, pyjson::NotJson> {
    let text = std::str::from_utf8(bytes).map_err(|_| pyjson::NotJson)?;
    loads(if text.is_empty() { "{}" } else { text }, PLAN_NESTING)
}

/// `--secure-boot-enroll` (secure_boot.rs): the first start's one try at enrolling the keys the install made. Returns the exit code.
pub fn secure_boot_enroll_main(host: &Host, sys: &mut dyn System) -> i32 {
    secure_boot::enroll_main("", host, sys)
}

/// `--prefetch`: the choices on the first line of `stdin`; the rest of it is watched on a thread of its own, and its end (the
/// window closing it, or going away) stops the fetching. Returns the exit code.
pub fn prefetch_main(stdin: Box<dyn std::io::BufRead + Send>, env: &Env, host: Host, sys: &mut dyn System) -> i32 {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut stdin = stdin;
    let mut line = String::new();
    let _ = stdin.read_line(&mut line);
    let stopped = std::sync::Arc::new(AtomicBool::new(false));
    let flag = stopped.clone();
    std::thread::spawn(move || {
        let mut rest = vec![];
        let _ = stdin.read_to_end(&mut rest);
        flag.store(true, Ordering::SeqCst);
    });
    prefetch_with(&line, env, host, sys, &|| stopped.load(Ordering::SeqCst))
}

/// `--prefetch` with the choices' line in hand and `stop` saying when to stop.
pub fn prefetch_with(line: &str, env: &Env, host: Host, sys: &mut dyn System, stop: &dyn Fn() -> bool) -> i32 {
    let conf = conf::installer_integration(&host.integration_dirs.iter().map(String::as_str).collect::<Vec<_>>());
    let release = conf::os_release(&host.os_release);
    let os = match conf::configure(&conf, &release, env.sfs.as_deref(), env.target.as_deref()) {
        Ok(os) => os,
        Err(e) => return traceback(sys, e),
    };
    let dir = host.prefetch.clone();
    let mut ctx = Ctx::new(os, host, sys);
    let Ok(choices) = read_plan(line.trim().as_bytes()) else {
        return match ctx.say("ERROR", "the choices are not JSON") {
            Ok(()) => 2,
            Err(e) => traceback(ctx.sys, e),
        };
    };
    match ctx.prefetch(&choices, &dir, stop) {
        Ok(code) => code,
        Err(e) => traceback(ctx.sys, e),
    }
}

/// `--updates`: the choices on the first line of `stdin`; later lines say that the new system's package database is whole
/// (`whole`), or have the choices anew. The end of `stdin` ends this program at once, and with it everything it started (it is its process namespace's first process).
pub fn updates_main(mut stdin: Box<dyn std::io::BufRead + Send>, env: &Env, host: Host, sys: &mut dyn System) -> i32 {
    let mut line = String::new();
    let _ = stdin.read_line(&mut line);
    let (tell, news) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        while stdin.read_line(&mut line).is_ok_and(|n| n > 0) {
            let _ = tell.send(updates::News::of(line.trim()));
            line.clear();
        }
        std::process::exit(0);
    });
    updates_with(&line, env, host, sys, &news)
}

/// `--updates` with the choices' line in hand; what comes later is in `news`.
pub fn updates_with(line: &str, env: &Env, host: Host, sys: &mut dyn System, news: &std::sync::mpsc::Receiver<updates::News>) -> i32 {
    let conf = conf::installer_integration(&host.integration_dirs.iter().map(String::as_str).collect::<Vec<_>>());
    let release = conf::os_release(&host.os_release);
    let os = match conf::configure(&conf, &release, env.sfs.as_deref(), env.target.as_deref()) {
        Ok(os) => os,
        Err(e) => return traceback(sys, e),
    };
    let mut ctx = Ctx::new(os, host, sys);
    let code = match read_plan(line.trim().as_bytes()) {
        Ok(choices) => ctx.updates(choices, news),
        Err(_) => ctx.say("UPDATES", "OFF the choices are not JSON").map(|()| 2),
    };
    code.unwrap_or_else(|e| traceback(ctx.sys, e))
}

/// `--check-medium`: stdin is watched on a thread of its own, and its end (the window closing it, or going away) stops the
/// reading. Returns the exit code.
pub fn medium_main(stdin: Box<dyn std::io::Read + Send>, env: &Env, host: Host, sys: &mut dyn System) -> i32 {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stopped = std::sync::Arc::new(AtomicBool::new(false));
    let flag = stopped.clone();
    std::thread::spawn(move || {
        let mut stdin = stdin;
        let mut rest = vec![];
        let _ = stdin.read_to_end(&mut rest);
        flag.store(true, Ordering::SeqCst);
    });
    medium_with(env, host, sys, &|| stopped.load(Ordering::SeqCst))
}

/// `--check-medium` with `stop` saying when to stop.
pub fn medium_with(env: &Env, host: Host, sys: &mut dyn System, stop: &dyn Fn() -> bool) -> i32 {
    let conf = conf::installer_integration(&host.integration_dirs.iter().map(String::as_str).collect::<Vec<_>>());
    let release = conf::os_release(&host.os_release);
    let os = match conf::configure(&conf, &release, env.sfs.as_deref(), env.target.as_deref()) {
        Ok(os) => os,
        Err(e) => return traceback(sys, e),
    };
    let mut ctx = Ctx::new(os, host, sys);
    match ctx.check_medium(stop) {
        Ok(code) => code,
        Err(e) => traceback(ctx.sys, e),
    }
}

/// A two-part plan's second line, read on a thread of its own as soon as it comes (the Install click, timed), and taken once
/// steps 1 to 7 are done (`READY` says so): the whole plan, checked, and with every value of the first part unchanged (the
/// disk is prepared for those). Standard input closing first (the window closed) stops the install before its next step
/// (`Ctx::step`), or here when it closes while READY waits.
/// `meanwhile`: what the install does while it waits (the updates), called now and then until it gives false.
fn rest_of_plan(
    ctx: &mut Ctx,
    first: &Py,
    rest: &std::sync::mpsc::Receiver<(String, u64)>,
    meanwhile: &mut dyn FnMut(&mut Ctx) -> R<bool>,
) -> R<Py> {
    use std::sync::mpsc::RecvTimeoutError;
    const LOOK: std::time::Duration = std::time::Duration::from_millis(250);
    let ready = ctx.timing.now();
    ctx.say("READY", "")?;
    let (line, at) = loop {
        match rest.recv_timeout(LOOK) {
            Ok(came) => break came,
            Err(RecvTimeoutError::Disconnected) => break Default::default(),
            Err(RecvTimeoutError::Timeout) => {
                if !meanwhile(ctx)? {
                    break rest.recv().unwrap_or_default();
                }
            }
        }
    };
    let came = ctx.timing.since_start(at);
    ctx.timing.ready(ready, came);
    if line.trim().is_empty() {
        return install::stop(install::CLOSED);
    }
    let Ok(p) = read_plan(line.trim().as_bytes()) else {
        return install::stop("the rest of the plan is not JSON");
    };
    let problem = {
        let Ctx { os, host, sys, .. } = ctx;
        let mut exists = |login: &str| sys.account_exists(login);
        plan::check_plan(&p, os, &mut plan::Ask { zoneinfo: &host.zoneinfo, account_exists: &mut exists })
    };
    if let Some(problem) = problem {
        return install::stop(problem);
    }
    if let Some(d) = first.as_dict() {
        if d.iter().any(|(k, v)| k != "stage" && p.get(k) != Some(v)) {
            return install::stop("the disk's choices changed after it was prepared");
        }
    }
    Ok(p)
}

/// The program: its arguments (without its own name), standard input, environment, the live system's places and the
/// computer. Returns the exit code.
pub fn main_with(args: &[String], stdin: Box<dyn Read + Send>, env: &Env, host: Host, sys: &mut dyn System) -> i32 {
    let conf = conf::installer_integration(&host.integration_dirs.iter().map(String::as_str).collect::<Vec<_>>());
    let release = conf::os_release(&host.os_release);
    let os = match conf::configure(&conf, &release, env.sfs.as_deref(), env.target.as_deref()) {
        Ok(os) => os,
        Err(e) => return traceback(sys, e),
    };
    let mut ctx = Ctx::new(os, host, sys);
    let first = args.first().map(String::as_str);
    if first == Some("--disks") {
        return match ctx.disks() {
            Ok(found) => match ctx.sys.out(&Py::List(found.iter().map(|d| d.to_py()).collect()).dumps()) {
                Ok(()) => 0,
                Err(e) => traceback(ctx.sys, e),
            },
            Err(e) => traceback(ctx.sys, e),
        };
    }
    if first == Some("--probe") {
        if ctx.sys.euid() != 0 {
            return match ctx.say("ERROR", &format!("{PROG} --probe needs root")) {
                Ok(()) => 1,
                Err(e) => traceback(ctx.sys, e),
            };
        }
        let disk = args.get(1).cloned().unwrap_or_default();
        return match ctx.probe(&disk) {
            Ok(Some(d)) => match ctx.sys.out(&d.to_py().dumps()) {
                Ok(()) => 0,
                Err(e) => traceback(ctx.sys, e),
            },
            Ok(None) => match ctx.say("ERROR", &format!("{disk} is not a disk it could install onto")) {
                Ok(()) => 2,
                Err(e) => traceback(ctx.sys, e),
            },
            Err(e) => traceback(ctx.sys, e),
        };
    }
    // the plan: the whole of standard input, or a two-part plan's first line (`"stage": "disk"`) with the rest to come
    let mut input = std::io::BufReader::new(stdin);
    let mut bytes = vec![];
    let _ = std::io::BufRead::read_until(&mut input, b'\n', &mut bytes);
    if read_plan(&bytes).is_err() {
        let _ = input.read_to_end(&mut bytes);
    }
    let say = |ctx: &mut Ctx, kind: &str, text: &str, code: i32| match ctx.say(kind, text) {
        Ok(()) => code,
        Err(e) => traceback(ctx.sys, e),
    };
    // `--preflight` with nothing on standard input: the checks that need no root and no plan (legacy boot)
    if first == Some("--preflight") && bytes.iter().all(u8::is_ascii_whitespace) {
        return match ctx.uefi_problem() {
            Some(problem) => say(&mut ctx, "ERROR", &problem, 2),
            None => say(&mut ctx, "DONE", "", 0),
        };
    }
    let Ok(plan) = read_plan(&bytes) else {
        return say(&mut ctx, "ERROR", "the plan is not JSON", 2);
    };
    let problem = {
        let Ctx { os, host, sys, .. } = &mut ctx;
        let mut exists = |login: &str| sys.account_exists(login);
        plan::check_plan(&plan, os, &mut plan::Ask { zoneinfo: &host.zoneinfo, account_exists: &mut exists })
    };
    if let Some(problem) = problem {
        return say(&mut ctx, "ERROR", &problem, 2);
    }
    if first == Some("--check") {
        return say(&mut ctx, "DONE", "", 0);
    }
    if ctx.sys.euid() != 0 {
        return say(&mut ctx, "ERROR", &format!("{PROG} needs root"), 1);
    }
    // the install's step 1 alone, changing nothing on a disk: the window asks it before the question that starts the disk work
    if first == Some("--preflight") {
        // an install still running (its window killed, YGG-299): said before anything is agreed
        if let Some(pid) = lock::holder(&ctx.host.install_lock) {
            return say(&mut ctx, "ERROR", &lock::already_running(pid), 1);
        }
        return match ctx.preflight(&plan) {
            Ok(()) => say(&mut ctx, "DONE", "", 0),
            Err(Fail::Stop(m)) => say(&mut ctx, "ERROR", &m, 1),
            Err(Fail::Crash(m)) => say(&mut ctx, "ERROR", &format!("unexpected: {m}"), 1),
        };
    }
    // one install at a time, held until this program ends (YGG-299): a second refuses before anything runs
    let _lock = match lock::take(&ctx.host.install_lock) {
        Ok(lock::Taken::Ours(held)) => held,
        Ok(lock::Taken::Theirs(pid)) => return say(&mut ctx, "ERROR", &lock::already_running(pid), 1),
        Err(e) => {
            let path = ctx.host.install_lock.clone();
            return say(&mut ctx, "ERROR", &format!("the install's lock {path} could not be taken: {e}"), 1);
        }
    };
    let two_part = plan.at("stage").as_str() == Some("disk");
    let first = plan.clone();
    // the rest of a two-part plan: read as it comes, and when it came on the program's clock
    let came = two_part.then(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let clock = ctx.timing.clock();
        // standard input closing without the rest (the window closed): the install stops before its next step (YGG-268), the copy at once (YGG-301)
        let hung_up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        ctx.hung_up = Some(hung_up.clone());
        let clicked = ctx.clicked.clone();
        let fetching = ctx.fetching.clone();
        // this thread only reads: it starts before the install's own mount namespace (own_mounts() moves the thread that
        // calls it, and what that thread starts later), so whatever it mounted or started would reach the live system
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::BufRead::read_line(&mut input, &mut line);
            // choices changed on the pages meanwhile, for the updates' download (a pipe, written to here)
            while updates::told(&fetching, &line) {
                line.clear();
                let _ = std::io::BufRead::read_line(&mut input, &mut line);
            }
            let what = if line.trim().is_empty() { hung_up } else { clicked };
            what.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = tx.send((line, clock()));
        });
        rx
    });
    let mut rest = |ctx: &mut Ctx, meanwhile: &mut dyn FnMut(&mut Ctx) -> R<bool>| -> R<Py> {
        match &came {
            Some(rx) => rest_of_plan(ctx, &first, rx, meanwhile),
            // nobody at a window (`--unattended`)
            None => {
                ctx.wait_for_updates()?;
                Ok(first.clone())
            }
        }
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ctx.install(&plan, &mut rest)));
    let message = match outcome {
        Ok(Ok(())) => return 0,
        Ok(Err(Fail::Stop(m))) => m,
        Ok(Err(Fail::Crash(m))) => format!("unexpected: {m}"),
        Err(panic) => format!(
            "unexpected: {}",
            panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
        ),
    };
    // the new system is unmounted whether or not the line could be said (YGG-298: the window may have gone)
    let said = ctx.say("ERROR", &message);
    let unmounted = ctx.unmount_all();
    // what stays behind until a restart, said as after an install; whether this line can be said changes nothing here
    if let Ok(Some(left)) = &unmounted {
        let _ = ctx.say("WARN", left);
    }
    match said.and(unmounted.map(|_| ())) {
        Ok(()) => 1,
        Err(e) => traceback(ctx.sys, e),
    }
}
