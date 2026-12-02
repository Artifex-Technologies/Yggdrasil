//! /usr/lib/agora/sudo: a stand-in for `sudo` that asks through the desktop's password box (polkit) instead of a terminal prompt.
//! Agora gives it to `yay --sudo` and to an operating system's component command (AGORA_SUDO) so installs can run without a
//! terminal. `sudo -v` and other options do nothing.
//!
//! Options before the command are skipped (`--` ends them) and no command at all is success. `pacman ...` always goes through
//! pkg-root, which checks the command and whose password polkit remembers a few minutes for the program that asked
//! (org.yggdrasil.agora.packages), so one yay run asks once: with Agora's cancel file (AGORA_CANCEL_FILE) the install can be
//! cancelled and cleaned up; without one (device offers, the first login's components, makepkg) it gets a cancel file in the
//! user's runtime folder that nothing makes. The operating system's component command with `setup ID...` or `teardown ID...` (its
//! root steps beside the packages) goes through pkg-root the same way, so a component's whole install asks once. Anything else is
//! `pkexec COMMAND...`, asked every time. This process becomes pkexec.
//!
//! `sudo --broker -- COMMAND...` runs COMMAND with this program as the one that asks for everything under it (pkg_root::broker:
//! a component's install then asks for the password once, not once for the component command and once for its yay). Under a
//! broker (AGORA_SUDO_BROKER) the stand-in hands its request to it and exits with what it answers. `sudo --can` prints `broker`,
//! for a caller from another package to check before it uses that.

use std::ffi::OsString;

use pkg_root::sudo::{asked, command, exit_code};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("--can") => {
            println!("broker");
            return;
        }
        Some("--broker") => std::process::exit(broker(&args[1..])),
        _ => {}
    }
    let rest = command(&args);
    if rest.is_empty() {
        std::process::exit(0);
    }
    // under a broker, it asks; one that is gone (no answer at its socket) leaves the request to this program
    let socket = std::env::var_os(pkg_root::broker::ENV).filter(|s| !s.is_empty());
    if let Some(code) = socket.and_then(|s| pkg_root::broker::ask(std::path::Path::new(&s), &args)) {
        std::process::exit(code);
    }
    let e = Command::new("pkexec").args(asked(rest, std::env::var_os("AGORA_CANCEL_FILE"), std::process::id())).exec();
    if e.kind() == std::io::ErrorKind::NotFound {
        eprintln!("/usr/lib/agora/sudo: pkexec: not found");
        std::process::exit(127)
    }
    eprintln!("/usr/lib/agora/sudo: pkexec: {e}");
    std::process::exit(126)
}

/// `--broker [--] COMMAND...`: COMMAND runs as this program's child, and every stand-in under it asks through this program.
/// The exit code is COMMAND's.
fn broker(args: &[OsString]) -> i32 {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let cmd = if args.first().is_some_and(|a| a == "--") { &args[1..] } else { args };
    let Some(program) = cmd.first() else {
        eprintln!("usage: /usr/lib/agora/sudo --broker -- COMMAND...");
        return 2;
    };
    // SAFETY: getuid has no preconditions and cannot fail
    let uid = unsafe { libc::getuid() };
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    let socket = pkg_root::broker::socket_path(&runtime, std::process::id());
    let listening = socket.parent().map_or(Ok(()), |d| std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)).and_then(|()| {
        let _ = std::fs::remove_file(&socket);
        let l = std::os::unix::net::UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        Ok(l)
    });
    let mut c = Command::new(program);
    c.args(&cmd[1..]);
    match listening {
        Ok(listener) => {
            c.env(pkg_root::broker::ENV, &socket);
            let mut child = match c.spawn() {
                Ok(child) => child,
                Err(e) => {
                    let _ = std::fs::remove_file(&socket);
                    eprintln!("/usr/lib/agora/sudo: {}: {e}", program.to_string_lossy());
                    return 127;
                }
            };
            let under = child.id();
            std::thread::spawn(move || pkg_root::broker::serve(listener, under, std::sync::Arc::new(serve_one)));
            let code = child.wait().map(exit_code).unwrap_or(1);
            let _ = std::fs::remove_file(&socket);
            code
        }
        // no socket (no runtime folder): the command runs all the same, and each stand-in under it asks for itself
        Err(e) => {
            eprintln!("/usr/lib/agora/sudo: no broker ({e}); each step asks for itself");
            c.status().map(exit_code).unwrap_or(127)
        }
    }
}

/// One request to the broker (a stand-in's own arguments, from the process `pid`): pkexec started for it, its exit code.
fn serve_one(args: &[OsString], pid: u32) -> i32 {
    let rest = command(args);
    if rest.is_empty() {
        return 0;
    }
    match Command::new("pkexec").args(asked(rest, std::env::var_os("AGORA_CANCEL_FILE"), pid)).stdin(std::process::Stdio::null()).status() {
        Ok(s) => exit_code(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 127,
        Err(_) => 126,
    }
}
