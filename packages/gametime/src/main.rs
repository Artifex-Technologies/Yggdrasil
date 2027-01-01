//! yggdrasil-gametime: background chores wait while a game runs and catch up afterwards (see lib.rs for how a game is found);
//! those that download wait on an untrusted Wi-Fi network without a VPN too, a day at most (network.rs).
//!
//!   yggdrasil-gametime status [--json] [--proc DIR]   is a game running, and why; what is waiting. Exit 0: a game, 1: none
//!   yggdrasil-gametime no-game [--network] UNIT        for ExecCondition=. Exit 0: no game, UNIT runs now. During a game UNIT
//!                                                      is noted and the exit is 100: systemd skips this run, not a failure.
//!                                                      --network: the same on an untrusted network without a VPN
//!   yggdrasil-gametime catch-up [--system|--user]      afterwards, starts what waited (a timer, every 5 minutes)
//!   yggdrasil-gametime network wait|run                root's: whether they wait on an untrusted network at all (Settings
//!                                                      runs it through pkexec)
//!
//! The system manager's chores are noted in /run/yggdrasil-gametime, a user manager's in $XDG_RUNTIME_DIR/yggdrasil-gametime.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;
use yggdrasil_gametime::network::{self, Since};
use yggdrasil_gametime::*;

/// ExecCondition='s "skip this run". Any of 1-254 skips, unless the unit lists the code in SuccessExitStatus=, and then the
/// chore runs after all: the weather units list 1. 100 is in nobody's list.
const SKIP: i32 = 100;

extern "C" {
    fn geteuid() -> u32;
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail
    unsafe { geteuid() }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    System,
    User,
}

/// --system or --user when given; otherwise a per-user manager (it sets $MANAGERPID) or an ordinary account is a user's,
/// and root is the system's.
fn scope(flags: &[String]) -> Scope {
    if flags.iter().any(|f| f == "--system") {
        Scope::System
    } else if flags.iter().any(|f| f == "--user") || std::env::var_os("MANAGERPID").is_some() || euid() != 0 {
        Scope::User
    } else {
        Scope::System
    }
}

fn user_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", euid())))
        .join("yggdrasil-gametime")
}

fn waitlist(scope: Scope) -> Waitlist {
    match scope {
        Scope::System => Waitlist::new(SYSTEM_DIR),
        Scope::User => Waitlist::new(user_dir()),
    }
}

/// Since when chores wait for a better network. None: an account without a home folder, whose chores do not wait for one.
fn since(scope: Scope) -> Option<Since> {
    let var = |k| std::env::var_os(k).map(PathBuf::from);
    match scope {
        Scope::System => Some(Since::new(network::SYSTEM_SINCE)),
        Scope::User => network::user_since(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref()).map(Since::new),
    }
}

fn config() -> String {
    std::fs::read_to_string(CONFIG).unwrap_or_default()
}

/// Whether chores that download wait for a better network now.
fn network_waits() -> bool {
    !network::switched_off(&config()) && network::waits()
}

fn names() -> Vec<String> {
    game_names(&config())
}

fn game_now(proc_root: &Path) -> Option<Game> {
    find_game(proc_root, &names(), std::process::id())
}

/// ExecCondition=: never stops a chore by mistake. Only a game or an untrusted network that was found, and a note that was
/// written, give SKIP; any trouble (a wrong command line, an unwritable folder) lets the chore run now, saying why.
fn no_game(args: &[String]) -> i32 {
    let (flags, rest): (Vec<String>, Vec<String>) = args.iter().cloned().partition(|a| a.starts_with("--"));
    let unit = match rest.as_slice() {
        [u] if valid_unit(u) => u.clone(),
        _ => {
            println!("yggdrasil-gametime no-game: expected one service name (ExecCondition=+/usr/bin/yggdrasil-gametime no-game %n), got {rest:?}; it runs now");
            return 0;
        }
    };
    let scope = scope(&flags);
    let Some(game) = game_now(Path::new("/proc")) else {
        return if flags.iter().any(|f| f == "--network") { good_network(&unit, scope) } else { 0 };
    };
    let wl = waitlist(scope);
    match wl.add(&unit) {
        Ok(_) => {
            println!("{unit} waits until the game is over: {}. It runs within 5 minutes of the game ending.", game.reason());
            SKIP
        }
        Err(e) => {
            println!("{unit} runs now although {}: it could not be noted for later in {} ({e})", game.reason(), wl.dir.display());
            0
        }
    }
}

/// The second half of `no-game --network`: UNIT downloads, and waits on an untrusted network without a VPN, a day at most.
fn good_network(unit: &str, scope: Scope) -> i32 {
    let Some(since) = since(scope) else { return 0 };
    if !network_waits() {
        since.end(unit);
        return 0;
    }
    if since.over(unit, SystemTime::now()) {
        since.end(unit);
        println!("{unit} runs now although this is an {}: it has waited for a day", network::REASON);
        return 0;
    }
    match since.begin(unit).and_then(|()| waitlist(scope).add(unit)) {
        Ok(_) => {
            println!("{unit} waits: {}. It runs within 5 minutes of a better network or a VPN, and after a day anyway.", network::REASON);
            SKIP
        }
        Err(e) => {
            println!("{unit} runs now although this is an {}: it could not be noted for later ({e})", network::REASON);
            0
        }
    }
}

/// Starts what waited, once no game runs; what waits for a better network stays listed until there is one or its day is over.
/// With nothing waiting it is one stat and exit.
fn catch_up(args: &[String]) -> i32 {
    let scope = scope(args);
    let wl = waitlist(scope);
    if !wl.has_any() {
        return 0;
    }
    if game_now(Path::new("/proc")).is_some() {
        return 0;
    }
    let since = since(scope);
    let still = |u: &str| since.as_ref().is_some_and(|s| s.has(u) && !s.over(u, SystemTime::now()));
    // asked only when something waits for a network
    let held = wl.list().iter().any(|u| still(u)) && network_waits();
    if held && wl.list().iter().all(|u| still(u)) {
        return 0;
    }
    let units = match wl.take() {
        Ok(u) => u,
        Err(e) => {
            eprintln!("yggdrasil-gametime catch-up: cannot take the list in {}: {e}", wl.dir.display());
            return 1;
        }
    };
    for unit in &units {
        if held && still(unit) {
            if let Err(e) = wl.add(unit) {
                eprintln!("{unit}: could not be noted again ({e}); its own timer runs it next time");
            }
            continue;
        }
        let mut cmd = Command::new("systemctl");
        if scope == Scope::User {
            cmd.arg("--user");
        }
        cmd.args(["start", "--no-block", "--", unit]).stdin(Stdio::null());
        match cmd.status() {
            Ok(s) if s.success() => println!("{unit}: it no longer has to wait, started now"),
            Ok(s) => eprintln!("{unit}: could not be started ({s}); its own timer runs it next time"),
            Err(e) => eprintln!("{unit}: could not run systemctl ({e}); its own timer runs it next time"),
        }
    }
    if let Err(e) = wl.done() {
        eprintln!("yggdrasil-gametime catch-up: cannot clear the list in {}: {e}", wl.dir.display());
    }
    0
}

fn status(args: &[String]) -> i32 {
    let mut json = false;
    let mut proc_root = PathBuf::from("/proc");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--proc" => match it.next() {
                Some(d) => proc_root = PathBuf::from(d),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let game = game_now(&proc_root);
    let untrusted = network_waits();
    let system = Waitlist::new(SYSTEM_DIR).list();
    // root with no session of its own has no user list
    let user = if euid() != 0 || std::env::var_os("XDG_RUNTIME_DIR").is_some() { Waitlist::new(user_dir()).list() } else { Vec::new() };
    if json {
        println!("{}", status_json(game.as_ref(), untrusted, &system, &user));
    } else {
        match &game {
            Some(g) => println!("A game is running: {}.", g.reason()),
            None => println!("No game is running."),
        }
        if untrusted {
            println!("Updates are waiting: {}. Each runs after a day anyway.", network::REASON);
        }
        if system.is_empty() && user.is_empty() {
            println!("No background tasks are waiting.");
        } else {
            println!("Waiting (they start within 5 minutes of the game's end, or of a better network or a VPN):");
            if !system.is_empty() {
                println!("  the computer's: {}", system.join(", "));
            }
            if !user.is_empty() {
                println!("  this account's: {}", user.join(", "));
            }
        }
    }
    if game.is_some() {
        0
    } else {
        1
    }
}

/// `network wait|run`: Settings' switch.
fn set_network(args: &[String]) -> i32 {
    let wait = match args {
        [w] if w == "wait" => true,
        [w] if w == "run" => false,
        _ => return usage(),
    };
    match network::set(Path::new(CONFIG), wait) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("yggdrasil-gametime network: {CONFIG} was not changed: {e}");
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!(
        "usage: yggdrasil-gametime status [--json] [--proc DIR]   is a game running (exit 0) or not (exit 1), and what waits
       yggdrasil-gametime no-game [--network] UNIT        for ExecCondition=: 0 = run now, 100 = a game runs, UNIT waits;
                                                          with --network also on an untrusted network without a VPN
       yggdrasil-gametime catch-up [--system|--user]      start what waited, once nothing holds it
       yggdrasil-gametime network wait|run                as root: chores wait on an untrusted network, or never
Games: Steam (its reaper with an AppId), gamescope, Lutris, and `games = name, name` in {CONFIG}.
`network = run` there: chores never wait for a network."
    );
    2
}

fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("status") => status(&args[1..]),
        Some("no-game") => no_game(&args[1..]),
        Some("catch-up") => catch_up(&args[1..]),
        Some("network") => set_network(&args[1..]),
        Some("-h" | "--help" | "help") => {
            usage();
            0
        }
        _ => usage(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A panic exits 101, which ExecCondition= would take as "skip": for no-game it must mean "run it" instead.
    let on_panic = if args.first().map(String::as_str) == Some("no-game") { 0 } else { 2 };
    let code = std::panic::catch_unwind(|| run(&args)).unwrap_or(on_panic);
    std::process::exit(code);
}
