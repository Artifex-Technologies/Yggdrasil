//! What the sudo stand-in (/usr/lib/agora/sudo) makes of a request, shared with Agora, which answers its own installs'
//! requests itself (pkexec started by Agora, so polkit's remembered password covers every install while Agora is open): the
//! command after sudo's options, pkexec's arguments for it (pacman and a component's setup through pkg-root), an exit code.

use std::ffi::OsString;
use std::path::PathBuf;

/// pkexec's arguments for a command (not empty) asked for by the process `pid`, on this system, with the install's cancel file
/// (AGORA_CANCEL_FILE; none outside an Agora install).
pub fn asked(rest: &[OsString], cancel: Option<OsString>, pid: u32) -> Vec<OsString> {
    // SAFETY: getuid has no preconditions and cannot fail
    let uid = unsafe { libc::getuid() };
    // the component command is looked up (in the integration files) only for what could be its setup or teardown
    let component = (rest.len() >= 3 && (rest[1] == "setup" || rest[1] == "teardown"))
        .then(|| crate::component_command(&crate::INTEGRATIONS.map(PathBuf::from), 0).ok())
        .flatten();
    pkexec_args(rest, cancel, component, uid, pid)
}

/// A program's exit code, or 128 plus the signal that ended it.
pub fn exit_code(s: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

pub const PKG_ROOT: &str = "/usr/lib/agora/pkg-root";

/// Before `pacman`, where sudo takes a variable: the install takes no snapshots of its own. It is the word of snap-pac's
/// manual, and goes as an argument all the way to pkg-root because pkexec hands on nothing of the caller's environment.
pub const NO_SNAPSHOTS: &str = "SNAP_PAC_SKIP=y";

/// pkexec's arguments for `rest`: pacman (also after `NO_SNAPSHOTS`), or the component command's setup or teardown
/// (`component setup|teardown ID...`), through pkg-root with Agora's cancel file, or without one (unset or empty) a file in
/// the user's runtime folder named after this process, which nothing makes; anything else as it is.
pub fn pkexec_args(rest: &[OsString], cancel: Option<OsString>, component: Option<PathBuf>, uid: u32, pid: u32) -> Vec<OsString> {
    let setup = rest.len() >= 3 && component.is_some_and(|c| rest[0] == c.as_os_str()) && (rest[1] == "setup" || rest[1] == "teardown");
    let program = if rest[0] == NO_SNAPSHOTS { rest.get(1) } else { rest.first() };
    if program.is_none_or(|p| p != "pacman") && !setup {
        return rest.to_vec();
    }
    let cancel = cancel.filter(|c| !c.is_empty()).unwrap_or_else(|| format!("/run/user/{uid}/agora/sudo-{pid}.cancel").into());
    let mut v = vec![OsString::from(PKG_ROOT), cancel];
    if setup {
        v.push("component".into());
        v.extend_from_slice(&rest[1..]);
    } else {
        v.extend_from_slice(rest);
    }
    v
}

/// The command after sudo's options: everything up to `--` (dropped) or the first word not starting with `-`.
pub fn command(args: &[OsString]) -> &[OsString] {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_encoded_bytes();
        if a == b"--" {
            return &args[i + 1..];
        }
        if !a.starts_with(b"-") {
            break;
        }
        i += 1;
    }
    &args[i..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(a: &[&str]) -> Vec<String> {
        let v: Vec<OsString> = a.iter().map(OsString::from).collect();
        command(&v).iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn options_before_the_command_are_skipped() {
        assert_eq!(cmd(&["-v"]), Vec::<String>::new());
        assert_eq!(cmd(&[]), Vec::<String>::new());
        assert_eq!(cmd(&["pacman", "-S", "x"]), ["pacman", "-S", "x"]);
        assert_eq!(cmd(&["-E", "-k", "pacman", "-U", "--", "f"]), ["pacman", "-U", "--", "f"]);
        assert_eq!(cmd(&["-E", "--", "-weird", "a"]), ["-weird", "a"]);
        assert_eq!(cmd(&["-", "x"]), ["x"]);
        assert_eq!(cmd(&["--", "--"]), ["--"]);
    }

    fn pkexec(rest: &[&str], cancel: Option<&str>) -> Vec<String> {
        with_component(rest, cancel, None)
    }

    fn with_component(rest: &[&str], cancel: Option<&str>, component: Option<&str>) -> Vec<String> {
        let rest: Vec<OsString> = rest.iter().map(OsString::from).collect();
        pkexec_args(&rest, cancel.map(OsString::from), component.map(PathBuf::from), 1000, 42)
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_components_setup_and_teardown_go_through_pkg_root_too() {
        let os = Some("/usr/bin/os-apps");
        assert_eq!(
            with_component(&["/usr/bin/os-apps", "setup", "waydroid", "razer"], None, os),
            ["/usr/lib/agora/pkg-root", "/run/user/1000/agora/sudo-42.cancel", "component", "setup", "waydroid", "razer"]
        );
        assert_eq!(
            with_component(&["/usr/bin/os-apps", "teardown", "waydroid"], Some("/run/user/1000/agora/x.cancel"), os),
            ["/usr/lib/agora/pkg-root", "/run/user/1000/agora/x.cancel", "component", "teardown", "waydroid"]
        );
        // anything else of it, another program's setup, or a system without a component command: as they are
        for rest in [&["/usr/bin/os-apps", "install", "x"][..], &["/usr/bin/other", "setup", "x"], &["/usr/bin/os-apps", "setup"]] {
            assert_eq!(with_component(rest, None, os), rest, "{rest:?}");
        }
        assert_eq!(with_component(&["/usr/bin/os-apps", "setup", "x"], None, None), ["/usr/bin/os-apps", "setup", "x"]);
    }

    #[test]
    fn pacman_always_goes_through_pkg_root_so_the_password_is_asked_once() {
        // Agora's own install: its cancel file
        assert_eq!(
            pkexec(&["pacman", "-U", "--", "a.pkg.tar.zst"], Some("/run/user/1000/agora/x.cancel")),
            ["/usr/lib/agora/pkg-root", "/run/user/1000/agora/x.cancel", "pacman", "-U", "--", "a.pkg.tar.zst"]
        );
        // device offers, the first login's components, makepkg: no cancel file, so one that is never made
        for cancel in [None, Some("")] {
            let a = pkexec(&["pacman", "-S", "--needed", "x"], cancel);
            assert_eq!(a[0], "/usr/lib/agora/pkg-root");
            assert_eq!(&a[2..], ["pacman", "-S", "--needed", "x"]);
            assert_eq!(a[1], "/run/user/1000/agora/sudo-42.cancel");
            assert!(crate::valid_cancel_file(&a[1], "1000"), "pkg-root takes it: {}", a[1]);
        }
        // without snapshots, as snap-pac's manual has sudo asked for it: pkg-root gets the word and checks the rest
        let a = pkexec(&["SNAP_PAC_SKIP=y", "pacman", "-S", "x"], Some("/run/user/1000/agora/x.cancel"));
        assert_eq!(a, ["/usr/lib/agora/pkg-root", "/run/user/1000/agora/x.cancel", "SNAP_PAC_SKIP=y", "pacman", "-S", "x"]);
        // anything else is pkexec COMMAND as before
        for rest in [&["SNAP_PAC_SKIP=y", "sh"][..], &["SNAP_PAC_SKIP=y"], &["LD_PRELOAD=/x.so", "pacman", "-S", "x"]] {
            assert_eq!(pkexec(rest, None), rest);
        }
        assert_eq!(pkexec(&["systemctl", "enable", "x.service"], None), ["systemctl", "enable", "x.service"]);
        assert_eq!(pkexec(&["/usr/bin/pacman", "-S", "x"], None), ["/usr/bin/pacman", "-S", "x"]);
    }
}
