//! pkg-root as Agora runs it (the Python script's tests/test_agora_pkg_root.py, carried over): its refusals, and the exact
//! shapes yay sends through the sudo stand-in, against a stand-in pacman that writes down its arguments. Then a cancel, in a
//! user and mount namespace of its own (tests/sandbox.sh): pacman stopped, what it installed removed, its downloads deleted.
//! The cancel tests skip themselves where `unshare -rm` is not allowed.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pkg-root");
const GOOD: &str = "/run/user/1000/agora/x.cancel";

fn run(args: &[&str], uid: &str) -> Output {
    Command::new(BIN).args(args).env("PKEXEC_UID", uid).output().unwrap()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

// ---- Refusals

#[test]
fn test_needs_pacman_and_arguments() {
    assert_eq!(code(&run(&[GOOD, "ls", "-S", "krita"], "1000")), 2);
    assert_eq!(code(&run(&[GOOD], "1000")), 2);
}

#[test]
fn test_cancel_file_must_be_the_invoking_users_runtime_folder() {
    assert_eq!(code(&run(&["/etc/passwd", "pacman", "-S", "krita"], "1000")), 2);
    assert_eq!(code(&run(&["/run/user/1000/agora/../../0/x", "pacman", "-S", "krita"], "1000")), 2);
    assert_eq!(code(&run(&["/run/user/1001/agora/x", "pacman", "-S", "krita"], "1000")), 2);
    assert_eq!(code(&run(&[GOOD, "pacman", "-S", "krita"], "")), 2);
}

#[test]
fn test_a_components_setup_takes_only_its_verb_and_plain_ids() {
    // each is refused before anything of the system is read: the component command itself is never started from a test
    let usage = "usage: pkg-root CANCELFILE component setup|teardown";
    for (bad, said) in [
        (&[GOOD, "component", "install", "waydroid"][..], usage),
        (&[GOOD, "component", "setup"], usage),
        (&[GOOD, "component", "setup", "a;b"], "odd component id"),
        (&[GOOD, "component", "setup", "--root=/"], "odd component id"),
        (&[GOOD, "component", "teardown", "../x"], "odd component id"),
        (&["/etc/passwd", "component", "setup", "waydroid"], "the cancel file must be"),
    ] {
        let r = run(bad, "1000");
        assert_eq!(code(&r), 2, "{bad:?}: {}", err(&r));
        assert!(err(&r).starts_with(&format!("agora pkg-root: {said}")), "{bad:?}: {}", err(&r));
    }
}

#[test]
fn test_options_outside_the_short_list_are_refused() {
    for bad in ["--root", "--config", "--hookdir", "--sysroot", "-Sy", "--overwrite", "--dbpath"] {
        let r = run(&[GOOD, "pacman", "-S", bad, "krita"], "1000");
        assert_eq!(code(&r), 2, "{bad}");
        assert!(err(&r).contains("not allowed") || err(&r).contains("may only name"), "{}", err(&r));
    }
}

#[test]
fn test_odd_package_names_are_refused() {
    for bad in ["krita;ls", "$(id)", "a b", "`x`"] {
        assert_eq!(code(&run(&[GOOD, "pacman", "-S", bad], "1000")), 2, "{bad}");
    }
}

#[test]
fn test_ignore_takes_a_plain_list_and_syu_is_allowed() {
    assert_eq!(code(&run(&[GOOD, "pacman", "-Syu", "--ignore", "a b"], "1000")), 2);
    assert_eq!(code(&run(&[GOOD, "pacman", "-Syu", "--ignore", "x;y"], "1000")), 2);
    assert_eq!(code(&run(&[GOOD, "pacman", "-Syu", "--ignore"], "1000")), 2);
}

#[test]
fn test_only_install_and_remove() {
    assert_eq!(code(&run(&[GOOD, "pacman", "--needed", "krita"], "1000")), 2);
}

// ---- WhatYaySends: yay installs what it built through the sudo stand-in; these exact shapes must pass, and nothing wider

struct Yay {
    d: PathBuf,
    log: PathBuf,
    pkg: String,
}

impl Drop for Yay {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.d);
    }
}

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("pkg-root-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn yay() -> Yay {
    let d = tmp("yay");
    let log = d.join("pacman.log");
    // a stand-in pacman: records its arguments, lists nothing as installed
    write_script(&d.join("pacman"), &format!("#!/bin/sh\n[ \"$1\" = -Qq ] && exit 0\necho \"$*\" >> {}\n", log.display()));
    let pkg = d.join("cadcraft-bin-0.12.0-1-x86_64.pkg.tar.zst");
    fs::write(&pkg, "").unwrap();
    Yay { d, log, pkg: pkg.to_string_lossy().into_owned() }
}

impl Yay {
    fn go(&self, args: &[&str]) -> Output {
        let path = format!("{}:{}", self.d.display(), std::env::var("PATH").unwrap_or_default());
        Command::new(BIN).arg(GOOD).arg("pacman").args(args).env("PKEXEC_UID", "1000").env("PATH", path).output().unwrap()
    }
    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }
}

#[test]
fn test_installing_built_packages_passes() {
    let y = yay();
    let r = y.go(&["-U", "--ignore", "klassy", "--ignore", "sarina-git", "--noconfirm", "--config", "/etc/pacman.conf", "--", &y.pkg]);
    assert_eq!(code(&r), 0, "{}", err(&r));
    assert!(y.log().contains("-U --ignore klassy"));
}

#[test]
fn test_marking_install_reasons_passes() {
    let y = yay();
    assert_eq!(code(&y.go(&["-D", "--asdeps", "--config", "/etc/pacman.conf", "--", "somelib"])), 0);
    // exactly what yay sends after installing what it built
    assert_eq!(
        code(&y.go(&["-D", "-q", "--asexplicit", "--noconfirm", "--config", "/etc/pacman.conf", "--", "deckcraft-bin", "gridcraft-bin"])),
        0
    );
    assert_eq!(code(&y.go(&["-D", "--", "somelib"])), 2, "-D without --asdeps/--asexplicit");
}

#[test]
fn test_another_config_file_is_refused() {
    let y = yay();
    let r = y.go(&["-U", "--noconfirm", "--config", "/tmp/evil.conf", "--", &y.pkg]);
    assert_eq!(code(&r), 2);
    assert!(err(&r).contains("--config"));
}

#[test]
fn test_install_from_file_needs_a_real_package_file() {
    let y = yay();
    let missing = y.d.join("missing-1-x86_64.pkg.tar.zst").to_string_lossy().into_owned();
    for bad in ["https://example.com/x.pkg.tar.zst", "/etc/passwd", missing.as_str()] {
        assert_eq!(code(&y.go(&["-U", "--noconfirm", "--", bad])), 2, "{bad}");
    }
}

#[test]
fn test_a_refresh_is_always_a_full_upgrade() {
    let y = yay();
    let r = y.go(&["-S", "-y", "--ignore", "klassy", "--noconfirm", "--config", "/etc/pacman.conf", "--"]);
    assert_eq!(code(&r), 0, "{}", err(&r));
    let ran = y.log();
    let words: Vec<&str> = ran.split_whitespace().collect();
    assert!(words.contains(&"-Syu"));
    assert!(!words.contains(&"-y"));
    assert_eq!(code(&y.go(&["-S", "-y", "--noconfirm", "--", "krita"])), 2, "refresh, then install one package: a partial upgrade");
}

#[test]
fn test_options_after_the_separator_are_not_options() {
    let y = yay();
    let r = y.go(&["-U", "--noconfirm", "--", &y.pkg, "-S"]);
    assert_eq!(code(&r), 2, "a second operation hidden after --");
    assert_eq!(code(&y.go(&["--noconfirm", "--", "-S", "krita"])), 2, "no operation before --");
}

/// YGG-353: snap-pac's hooks read its word in the environment they have from pacman; an install without it leaves theirs alone.
#[test]
fn an_install_without_snapshots_tells_snap_pac_so() {
    let y = yay();
    let said = "#!/bin/sh\n[ \"$1\" = -Qq ] && exit 0\necho \"${SNAP_PAC_SKIP-unset} $*\" >> ";
    write_script(&y.d.join("pacman"), &format!("{said}{}\n", y.log.display()));
    let path = format!("{}:{}", y.d.display(), std::env::var("PATH").unwrap_or_default());
    for words in [&["SNAP_PAC_SKIP=y", "pacman"][..], &["pacman"]] {
        let mut c = Command::new(BIN);
        c.arg(GOOD).args(words).args(["-S", "--needed", "krita"]).env("PKEXEC_UID", "1000").env("PATH", &path);
        let r = c.env_remove("SNAP_PAC_SKIP").output().unwrap();
        assert_eq!(code(&r), 0, "{}", err(&r));
    }
    assert_eq!(y.log(), "y -S --needed krita\nunset -S --needed krita\n");
}

// ---- more: pacman's own exit code, and a cancel

#[test]
fn pacmans_exit_code_is_given_back() {
    let y = yay();
    write_script(&y.d.join("pacman"), "#!/bin/sh\n[ \"$1\" = -Qq ] && exit 0\nexit 3\n");
    assert_eq!(code(&y.go(&["-S", "--noconfirm", "krita"])), 3);
    write_script(&y.d.join("pacman"), "#!/bin/sh\n[ \"$1\" = -Qq ] && exit 0\nkill -TERM $$\n");
    assert_eq!(code(&y.go(&["-S", "--noconfirm", "krita"])), 241, "killed by SIGTERM: sys.exit(-15)");
}

#[test]
fn a_pacman_that_cannot_be_started_is_one_line_after_its_name() {
    // it added "the Python script stopped here with a traceback" (YGG-487): there is no script. No pacman on its PATH at all
    let y = yay();
    fs::remove_file(y.d.join("pacman")).unwrap();
    let r = Command::new(BIN).args([GOOD, "pacman", "-S", "krita"]).env("PKEXEC_UID", "1000").env("PATH", &y.d).output().unwrap();
    assert_eq!((code(&r), err(&r).as_str()), (1, "agora pkg-root: unexpected error: pacman: No such file or directory (os error 2)\n"));
}

/// Whether the sandbox works here: a user and mount namespace, and the mounts tests/sandbox.sh makes in it (a container or a
/// build chroot may allow neither).
fn namespaces() -> bool {
    let w = tmp("probe");
    fs::create_dir_all(w.join("agora")).unwrap();
    fs::create_dir_all(w.join("cache")).unwrap();
    let ok = Command::new("unshare")
        .args(["-rm", "sh", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sandbox.sh")])
        .arg(&w)
        .arg("true")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let _ = fs::remove_dir_all(&w);
    ok
}

/// A world for a cancel: a stand-in pacman whose install adds "newpkg", downloads a file and then takes its time.
fn cancel_world() -> PathBuf {
    let w = tmp("cancel");
    for d in ["agora", "cache", "bin"] {
        fs::create_dir_all(w.join(d)).unwrap();
    }
    fs::write(w.join("installed"), "base\nkrita\n").unwrap();
    fs::write(w.join("cache/old-1-1-x86_64.pkg.tar.zst"), "old").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options().write(true).open(w.join("cache/old-1-1-x86_64.pkg.tar.zst")).unwrap().set_modified(old).unwrap();
    let wd = w.display();
    write_script(
        &w.join("bin/pacman"),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = -Qq ]; then cat {wd}/installed; exit 0; fi\n\
             echo \"${{SNAP_PAC_SKIP:+no snapshots: }}pacman $*\" >> {wd}/calls\n\
             case \"$1\" in -Rns) exit 0 ;; esac\necho newpkg >> {wd}/installed\necho x > /var/cache/pacman/pkg/newpkg-1-1-x86_64.pkg.tar.zst\n\
             echo x > /var/cache/pacman/pkg/other.pkg.tar.zst.part\nexec sleep 30\n"
        ),
    );
    w
}

/// An install stopped while pacman is at it, asked for with `words`: what pacman was started for.
fn cancelled_install(words: &[&str]) -> String {
    let w = cancel_world();
    let sandbox = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sandbox.sh");
    let path = format!("{}:/usr/bin:/bin", w.join("bin").display());
    let child = Command::new("unshare")
        .args(["-rm", "sh", sandbox])
        .arg(&w)
        .args([BIN, GOOD])
        .args(words)
        .args(["-S", "--noconfirm", "newpkg"])
        .env("PKEXEC_UID", "1000")
        .env("PATH", &path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(800));
    fs::write(w.join("agora/x.cancel"), "").unwrap();
    let start = std::time::Instant::now();
    let o = child.wait_with_output().unwrap();
    assert!(start.elapsed().as_secs() < 10, "pacman was stopped, not waited for");
    assert_eq!(o.status.code(), Some(130), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "Removing what this install added: newpkg\n");
    let mut left: Vec<String> =
        fs::read_dir(w.join("cache")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, vec!["old-1-1-x86_64.pkg.tar.zst".to_string()], "only this run's downloads go");
    let calls = fs::read_to_string(w.join("calls")).unwrap();
    let _ = fs::remove_dir_all(&w);
    calls
}

#[test]
fn a_cancel_stops_pacman_and_undoes_the_install() {
    if !namespaces() {
        eprintln!("skipped: no user namespaces here");
        return;
    }
    assert_eq!(cancelled_install(&["pacman"]), "pacman -S --noconfirm newpkg\npacman -Rns --noconfirm newpkg\n");
    // an install without snapshots is undone without any (YGG-353)
    let calls = cancelled_install(&["SNAP_PAC_SKIP=y", "pacman"]);
    assert_eq!(calls, "no snapshots: pacman -S --noconfirm newpkg\nno snapshots: pacman -Rns --noconfirm newpkg\n");
}

#[test]
fn a_remove_that_is_cancelled_is_not_undone() {
    if !namespaces() {
        eprintln!("skipped: no user namespaces here");
        return;
    }
    let w = cancel_world();
    // the cancel file is there before it starts: pacman is stopped at the first look
    fs::write(w.join("agora/x.cancel"), "").unwrap();
    let sandbox = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sandbox.sh");
    let o = Command::new("unshare")
        .args(["-rm", "sh", sandbox])
        .arg(&w)
        .args([BIN, GOOD, "pacman", "-R", "--noconfirm", "krita"])
        .env("PKEXEC_UID", "1000")
        .env("PATH", format!("{}:/usr/bin:/bin", w.join("bin").display()))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(130));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "");
    assert!(w.join("cache/old-1-1-x86_64.pkg.tar.zst").exists());
    let _ = fs::remove_dir_all(&w);
}

/// Writes an executable script with `install -m 755`, a program of its own, so that no thread of this test process ever holds
/// it open for writing: another test's program started meanwhile would inherit that handle until its exec, and running the
/// script then fails with "Text file busy" (ETXTBSY).
fn write_script(path: &std::path::Path, text: &str) {
    let src = path.with_extension("script-text");
    std::fs::write(&src, text).unwrap();
    let ok = std::process::Command::new("install").args(["-m", "755"]).arg(&src).arg(path).status().is_ok_and(|s| s.success());
    let _ = std::fs::remove_file(&src);
    assert!(ok, "install could not write {}", path.display());
}

// ---- a component's setup, the whole way: the sudo stand-in, pkexec, pkg-root reading the integration, the component command

const SUDO: &str = env!("CARGO_BIN_EXE_agora-sudo");

/// Runs `agora-sudo ARGS...` (`{W}` in them: the world's folder) in the sandbox, with a scratch integration folder over the
/// system's, this build of pkg-root over the installed one and a stand-in pkexec (PKEXEC_UID 0: inside the namespace everything
/// here is root's); with systemd's stand-in when there is a `service`. The world's folder and the output, or None where the
/// sandbox or the paths it covers are missing (a container: the test skips).
fn through_the_stand_in(args: &[&str], service: bool) -> Option<(PathBuf, Output)> {
    let (ints, helper) = ("/usr/share/yggdrasil/integrations", "/usr/lib/agora/pkg-root");
    if !namespaces() || !std::path::Path::new(ints).is_dir() || !std::path::Path::new(helper).is_file() {
        return None;
    }
    let w = tmp("setup");
    for d in ["agora", "cache", "bin", "integrations", if service { "run/systemd/system" } else { "run" }] {
        fs::create_dir_all(w.join(d)).unwrap();
    }
    let wd = w.display().to_string();
    fs::write(w.join("integrations/os-packages.conf"), format!("kind = packages\nname = OS\ncomponent = {wd}/bin/os-apps\n")).unwrap();
    write_script(&w.join("bin/os-apps"), &format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {wd}/args\nenv > {wd}/env\n"));
    write_script(&w.join("bin/other"), "#!/bin/sh\nexit 0\n");
    write_script(&w.join("bin/systemctl"), &format!("#!/bin/sh\n{}\n", starts()).replace("{W}", &wd));
    write_script(&w.join("bin/pkexec"), &format!("#!/bin/sh\necho \"$*\" >> {wd}/pkexec\nPKEXEC_UID=0 exec \"$@\"\n"));
    let inner = format!("mount --bind {wd}/integrations {ints} && mount --bind {BIN} {helper} && exec \"$0\" \"$@\"");
    let args: Vec<String> = args.iter().map(|a| a.replace("{W}", &wd)).collect();
    let o = Command::new("unshare")
        .args(["-rm", "sh", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sandbox.sh")])
        .arg(&w)
        .args(["sh", "-c", &inner, SUDO])
        .args(&args)
        .env("PATH", format!("{wd}/bin:/usr/bin:/bin"))
        .env("CALLERS_OWN", "not passed on")
        .env_remove("AGORA_CANCEL_FILE")
        .output()
        .unwrap();
    Some((w, o))
}

#[test]
fn a_components_setup_goes_from_the_sudo_stand_in_through_pkg_root_to_its_command() {
    a_components_setup(false);
}

#[test]
fn a_components_setup_is_the_services_to_do_as_well() {
    a_components_setup(true);
}

fn a_components_setup(service: bool) {
    let Some((w, o)) = through_the_stand_in(&["{W}/bin/os-apps", "setup", "waydroid", "razer"], service) else {
        eprintln!("skipped: no user namespaces, or no installed integration folder and pkg-root to cover");
        return;
    };
    assert_eq!(code(&o), 0, "{}", err(&o));
    let done: Vec<_> = stand(&w).iter().map(|t| (t.argv[1..].join(" "), t.end.map(|e| e.0))).collect();
    assert_eq!(done, if service { vec![("component setup waydroid razer".to_string(), Some(0))] } else { vec![] });
    let asked = fs::read_to_string(w.join("pkexec")).unwrap();
    assert!(asked.starts_with("/usr/lib/agora/pkg-root /run/user/0/agora/sudo-"), "through pkg-root: {asked}");
    assert!(asked.ends_with(".cancel component setup waydroid razer\n"), "{asked}");
    assert_eq!(fs::read_to_string(w.join("args")).unwrap(), "setup\nwaydroid\nrazer\n");
    let env = fs::read_to_string(w.join("env")).unwrap();
    assert!(env.lines().any(|l| l == "SUDO_USER=root"), "{env}");
    assert!(env.lines().any(|l| l == "PATH=/usr/local/sbin:/usr/local/bin:/usr/bin"), "{env}");
    assert!(!env.contains("CALLERS_OWN"), "nothing of the caller's environment: {env}");
    let _ = fs::remove_dir_all(&w);

    // another program's "setup" is not the component command's: plain pkexec, asked every time
    let Some((w, o)) = through_the_stand_in(&["{W}/bin/other", "setup", "waydroid"], service) else { return };
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read_to_string(w.join("pkexec")).unwrap(), format!("{}/bin/other setup waydroid\n", w.display()));
    assert!(!w.join("args").exists());
    let _ = fs::remove_dir_all(&w);
}

// ---- the service: where systemd runs, what changes packages is no part of who asked for it. A stand-in for systemctl starts the
// service's part itself, as the unit does (data/yggdrasil-agora-packages@.service): in a session of its own, with nothing of who asked

/// A world with `pacman` as its pacman (the rest of a shell script, {W}: the world's folder) and `systemctl` as its systemctl.
/// None where the sandbox does not work: the test skips.
fn world(pacman: &str, systemctl: &str) -> Option<PathBuf> {
    if !namespaces() {
        eprintln!("skipped: no user namespaces here");
        return None;
    }
    let w = tmp("service");
    for d in ["agora", "cache", "bin", "run/systemd/system"] {
        fs::create_dir_all(w.join(d)).unwrap();
    }
    fs::write(w.join("installed"), "base\n").unwrap();
    let wd = w.display().to_string();
    let head = "#!/bin/sh\n[ \"$1\" = -Qq ] && { cat {W}/installed; exit 0; }\necho \"$*\" >> {W}/calls\n";
    write_script(&w.join("bin/pacman"), &format!("{head}{pacman}\n").replace("{W}", &wd));
    write_script(&w.join("bin/systemctl"), &format!("#!/bin/sh\necho \"$*\" >> {{W}}/systemctl\n{systemctl}\n").replace("{W}", &wd));
    Some(w)
}

/// What systemd does when it is asked: the service's part begins, and its process id is written down. (A shell has what it puts in
/// the background ignore SIGINT; systemd does not.)
const STARTS: &str = "id=${2#yggdrasil-agora-packages@}\n\
    env -i --default-signal HOME=/root PATH=\"$PATH\" setsid {BIN} --run \"${id%.service}\" < /dev/null > /dev/null 2>&1 &\n\
    echo $! > {W}/service";

fn starts() -> String {
    STARTS.replace("{BIN}", BIN)
}

/// pkg-root in the world, as pkexec starts it.
fn asked(w: &std::path::Path, args: &[&str]) -> Command {
    let mut c = Command::new("unshare");
    c.args(["-rm", "sh", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sandbox.sh")]).arg(w).arg(BIN).args(args);
    c.env("PKEXEC_UID", "1000").env("PATH", format!("{}:/usr/bin:/bin", w.join("bin").display())).env("CALLERS_OWN", "not passed on");
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    // Under nohup these tests ignore SIGHUP, and a shell cannot trap what is ignored when it starts. pacman itself always can.
    // SAFETY: signal is async-signal-safe, as pre_exec requires
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut c, || {
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            Ok(())
        });
    }
    c
}

fn text(w: &std::path::Path, name: &str) -> String {
    fs::read_to_string(w.join(name)).unwrap_or_default()
}

/// Looks until `found` finds it, ten seconds at most.
fn wait_for<T>(what: &str, found: impl Fn() -> Option<T>) -> T {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(t) = found() {
            return t;
        }
        assert!(std::time::Instant::now() < until, "never came: {what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The transactions that stand in the world's /run/agora.
fn stand(w: &std::path::Path) -> Vec<pkg_root::service::Transaction> {
    pkg_root::service::all(&w.join("run/agora"))
}

/// The exit code of the world's one transaction, once it is over.
fn ended(w: &std::path::Path) -> i32 {
    wait_for("the end of the transaction", || stand(w).first().and_then(|t| t.end)).0
}

/// Prints on both outputs in turn, as pacman does, with a question that no line ends.
const TALKS: &str = "printf ':: Proceed with installation? [Y/n] '; sleep 0.15; echo; echo 'error: one' >&2; echo two\n\
    sleep 0.15; echo 'warning: three' >&2; printf four; exit 3";

#[test]
fn who_asks_sees_the_same_with_the_service_as_without() {
    for service in [true, false] {
        let Some(w) = world(TALKS, &starts()) else { return };
        if !service {
            fs::remove_dir(w.join("run/systemd/system")).unwrap();
        }
        // two outputs, as Settings and a plain pkexec have them
        let o = asked(&w, &[GOOD, "pacman", "-S", "--noconfirm", "krita"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), ":: Proceed with installation? [Y/n] \ntwo\nfour", "service: {service}");
        assert_eq!((err(&o).as_str(), code(&o)), ("error: one\nwarning: three\n", 3), "service: {service}");
        // one for both, as `--serve` and a log have it: the order between them is kept
        let (mut from, to) = std::io::pipe().unwrap();
        let mut c = asked(&w, &[GOOD, "pacman", "-S", "--noconfirm", "krita"]);
        let mut child = c.stdout(to.try_clone().unwrap()).stderr(to).spawn().unwrap();
        drop(c);
        let mut all = String::new();
        std::io::Read::read_to_string(&mut from, &mut all).unwrap();
        assert_eq!(all, ":: Proceed with installation? [Y/n] \nerror: one\ntwo\nwarning: three\nfour", "service: {service}");
        assert_eq!(child.wait().unwrap().code(), Some(3));
        assert_eq!(text(&w, "calls"), "-S --noconfirm krita\n".repeat(2), "once for each");
        // what stands there afterwards: the last one, and how it ended
        let transactions = stand(&w);
        assert_eq!(text(&w, "systemctl").lines().count(), if service { 2 } else { 0 });
        assert_eq!(w.join("run/agora").exists(), service);
        if service {
            let t = transactions.last().unwrap();
            assert_eq!((t.uid, t.argv.join(" ")), (1000, format!("{GOOD} pacman -S --noconfirm krita")));
            assert_eq!(t.end.unwrap().0, 3);
            assert!(text(&w, "systemctl").ends_with(&format!("start yggdrasil-agora-packages@{}.service\n", t.id)));
        }
        let _ = fs::remove_dir_all(&w);
    }
}

#[test]
fn the_services_pacman_has_a_fixed_environment() {
    let Some(w) = world("env > {W}/env", &starts()) else { return };
    assert_eq!(code(&asked(&w, &[GOOD, "SNAP_PAC_SKIP=y", "pacman", "-S", "--noconfirm", "krita"]).output().unwrap()), 0);
    let env = text(&w, "env");
    for has in ["LC_ALL=C.UTF-8", "HOME=/root", "PKEXEC_UID=1000", "SNAP_PAC_SKIP=y"] {
        assert!(env.lines().any(|l| l == has), "{has}: {env}");
    }
    assert!(!env.contains("CALLERS_OWN"), "{env}");
    let _ = fs::remove_dir_all(&w);
}

/// Says that it has begun, and goes on once the test lets it. After 20 seconds in any case: a test that fails, or that is done with it
/// before it looks again, leaves nothing behind that never ends.
const WAITS: &str = "echo begun; for i in $(seq 400); do [ -e {W}/go ] && break; sleep 0.05; done; echo 'the last line'";

/// The point of it all: the desktop's end takes who asked, and pacman goes on.
#[test]
fn pacman_goes_on_when_who_asked_for_it_is_killed() {
    let Some(w) = world(WAITS, &starts()) else { return };
    let mut front = asked(&w, &[GOOD, "pacman", "-Syu", "--noconfirm"]).spawn().unwrap();
    let id = wait_for("the transaction", || stand(&w).first().map(|t| t.id.clone()));
    let log = format!("run/agora/{id}.log");
    wait_for("pacman's first line", || (text(&w, &log) == "begun\n").then_some(()));
    front.kill().unwrap();
    front.wait_with_output().unwrap();
    fs::write(w.join("go"), "").unwrap();
    assert_eq!(ended(&w), 0);
    assert_eq!(text(&w, &log), "begun\nthe last line\n");
    let _ = fs::remove_dir_all(&w);
}

#[test]
fn a_cancel_reaches_a_pacman_whose_asker_is_gone() {
    let Some(w) = world("[ \"$1\" = -Rns ] && exit 0; echo newpkg >> {W}/installed; echo begun; exec sleep 30", &starts()) else { return };
    let mut front = asked(&w, &[GOOD, "pacman", "-S", "--noconfirm", "newpkg"]).spawn().unwrap();
    wait_for("the install", || text(&w, "installed").contains("newpkg").then_some(()));
    front.kill().unwrap();
    front.wait_with_output().unwrap();
    fs::write(w.join("agora/x.cancel"), "").unwrap();
    assert_eq!(ended(&w), 130);
    assert_eq!(text(&w, "calls"), "-S --noconfirm newpkg\n-Rns --noconfirm newpkg\n");
    let log = format!("run/agora/{}.log", stand(&w)[0].id);
    assert_eq!(text(&w, &log), "begun\nRemoving what this install added: newpkg\n");
    let _ = fs::remove_dir_all(&w);
}

/// An install never fails because of the service: when systemd does not start it, pkg-root is what it was before.
#[test]
fn where_the_service_does_not_start_pkg_root_does_it_itself() {
    let Some(w) = world(TALKS, "exit 5") else { return };
    let o = asked(&w, &[GOOD, "pacman", "-S", "--noconfirm", "krita"]).output().unwrap();
    assert_eq!((code(&o), err(&o).as_str()), (3, "error: one\nwarning: three\n"));
    assert_eq!((text(&w, "calls").as_str(), text(&w, "systemctl").lines().count()), ("-S --noconfirm krita\n", 1));
    assert_eq!(fs::read_dir(w.join("run/agora")).unwrap().count(), 0, "nothing of the request is left");
    let _ = fs::remove_dir_all(&w);
}

/// systemd said yes and the service did not come: pkg-root takes the request back, so one that comes later finds none.
#[test]
fn a_service_that_comes_too_late_finds_nothing_to_do() {
    let Some(w) = world("exit 0", "exit 0") else { return };
    let o = asked(&w, &[GOOD, "pacman", "-S", "--noconfirm", "krita"]).output().unwrap();
    assert_eq!((code(&o), text(&w, "calls").as_str()), (0, "-S --noconfirm krita\n"));
    let unit = text(&w, "systemctl");
    let id = unit.trim().strip_prefix("start yggdrasil-agora-packages@").unwrap().strip_suffix(".service").unwrap();
    let late = asked(&w, &["--run", id]).env_remove("PKEXEC_UID").output().unwrap();
    assert_eq!((code(&late), err(&late).as_str()), (2, "agora pkg-root: no such request\n"));
    assert_eq!(text(&w, "calls"), "-S --noconfirm krita\n", "once");
    let _ = fs::remove_dir_all(&w);
}

/// The folder is root's alone to write, whatever umask came along with pkexec, and one that is not has no transaction.
#[test]
fn only_root_writes_where_the_transactions_stand() {
    use std::os::unix::{fs::PermissionsExt, process::CommandExt};
    let install = [GOOD, "pacman", "-S", "--noconfirm", "krita"];
    for umask in [0o000, 0o077] {
        let Some(w) = world("exit 0", &starts()) else { return };
        let mut c = asked(&w, &install);
        // SAFETY: umask is async-signal-safe
        unsafe {
            c.pre_exec(move || {
                libc::umask(umask);
                Ok(())
            })
        };
        assert_eq!(code(&c.output().unwrap()), 0);
        let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(w.join("run/agora")), 0o755, "umask {umask:03o}");
        for f in fs::read_dir(w.join("run/agora")).unwrap() {
            assert_eq!(mode(f.unwrap().path()), 0o644, "umask {umask:03o}");
        }
        fs::set_permissions(w.join("run/agora"), fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(code(&asked(&w, &install).output().unwrap()), 0);
        assert_eq!((text(&w, "calls").lines().count(), text(&w, "systemctl").lines().count()), (2, 1), "the second did it itself");
        let _ = fs::remove_dir_all(&w);
    }
}

/// What may ask something, and what changes no package, has no service.
#[test]
fn a_question_and_a_mark_stay_with_who_asked() {
    let Some(w) = world("exit 0", &starts()) else { return };
    for words in [&["-S", "krita"][..], &["-S", "--", "krita", "--noconfirm"], &["-D", "--asexplicit", "--noconfirm", "krita"]] {
        let mut args = vec![GOOD, "pacman"];
        args.extend(words);
        assert_eq!(code(&asked(&w, &args).output().unwrap()), 0, "{words:?}");
    }
    assert_eq!((text(&w, "calls").lines().count(), text(&w, "systemctl").as_str()), (3, ""));
    let _ = fs::remove_dir_all(&w);
}

#[test]
fn the_helper_that_agora_keeps_answers_in_the_same_frames() {
    let Some(w) = world(TALKS, &starts()) else { return };
    let mut c = asked(&w, &["--serve"]);
    let mut child = c.stdin(std::process::Stdio::piped()).spawn().unwrap();
    let body = pkg_root::broker::encode(&[GOOD, "pacman", "-S", "--noconfirm", "krita"].map(std::ffi::OsString::from));
    let mut input = child.stdin.take().unwrap();
    for _ in 0..2 {
        std::io::Write::write_all(&mut input, format!("R {}\n", body.len()).as_bytes()).unwrap();
        std::io::Write::write_all(&mut input, &body).unwrap();
    }
    drop(input);
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    // frames of any size: what they hold, and the code after them
    let mut said = String::new();
    let mut rest = out.strip_prefix("READY\n").unwrap();
    while let Some((head, after)) = rest.split_once('\n') {
        let n = head.strip_prefix("O ").map_or(0, |n| n.parse().unwrap());
        said += if n == 0 { head } else { &after[..n] };
        rest = &after[n..];
    }
    assert_eq!(said, ":: Proceed with installation? [Y/n] \nerror: one\ntwo\nwarning: three\nfourX 3".repeat(2));
    assert_eq!(text(&w, "systemctl").lines().count(), 2, "each has a service of its own");
    let _ = fs::remove_dir_all(&w);
}

/// The service's part is systemd's to start: who comes through pkexec has no way to it, whatever the id.
#[test]
fn nobody_reaches_the_services_part_through_pkexec() {
    for id in ["1766500000000-42", "../x", ""] {
        let r = run(&["--run", id], "1000");
        assert_eq!(code(&r), 2, "{id}");
        assert!(err(&r).starts_with("agora pkg-root: usage: "), "{}", err(&r));
    }
}

/// A request that root did not write whole, or that the rules refuse, starts nothing.
#[test]
fn the_service_checks_the_request_again() {
    let request = |uid: u32, words: &str| format!(r#"{{"uid": {uid}, "cancel": "{GOOD}", "words": [{words}], "began": 1}}"#);
    let good = request(1000, r#""pacman", "-S", "--noconfirm", "krita""#);
    let refused = "agora pkg-root: option not allowed: --root\n";
    for (id, asked_for, code, said) in [
        ("1-1", good.as_str(), Some(0), ""),
        ("1-2", &good[..good.len() - 1], None, ""),
        ("1-3", &good.replace("krita\"", "krita\", 7"), None, ""),
        ("1-4", &request(1001, r#""pacman", "-S", "--noconfirm", "krita""#), Some(2), "agora pkg-root: the cancel file must be"),
        ("1-5", &request(1000, r#""pacman", "-S", "--noconfirm", "--root", "/", "krita""#), Some(2), refused),
        ("../agora/1-6", &good, None, ""),
        ("1-7/../1-7", &good, None, ""),
    ] {
        let Some(w) = world("exit 0", "exit 0") else { return };
        fs::create_dir_all(w.join("run/agora/1-7")).unwrap();
        for kind in ["asked", "log", "alive"] {
            fs::write(w.join("run/agora").join(format!("{id}.{kind}")), if kind == "asked" { asked_for } else { "" }).unwrap();
        }
        let o = asked(&w, &["--run", id]).env_remove("PKEXEC_UID").output().unwrap();
        assert_eq!(stand(&w).first().and_then(|t| t.end).map(|e| e.0), code, "{id}: {}", err(&o));
        assert_eq!(text(&w, "calls").is_empty(), code != Some(0), "{id}");
        assert!(text(&w, &format!("run/agora/{id}.log")).starts_with(said), "{id}");
        let _ = fs::remove_dir_all(&w);
    }
}

/// The front takes its request back when the service is late: whoever cannot have it does nothing, or pacman would run twice.
#[test]
fn a_request_that_cannot_be_taken_is_not_done() {
    let Some(w) = world("exit 0", "exit 0") else { return };
    // it can be read, and not get its next name
    fs::create_dir_all(w.join("run/agora/1-1.json/x")).unwrap();
    let request = format!(r#"{{"uid": 1000, "cancel": "{GOOD}", "words": ["pacman", "-S", "--noconfirm", "krita"], "began": 1}}"#);
    for (kind, text) in [("asked", request.as_str()), ("log", ""), ("alive", "")] {
        fs::write(w.join(format!("run/agora/1-1.{kind}")), text).unwrap();
    }
    let o = asked(&w, &["--run", "1-1"]).env_remove("PKEXEC_UID").output().unwrap();
    assert_eq!((code(&o), text(&w, "calls").as_str()), (0, ""), "{}", err(&o));
    let _ = fs::remove_dir_all(&w);
}

/// A slip in the unit fails no install, as the front does the work then: the end of the desktop would be pacman's end again, and
/// nobody would see that before it happens.
#[test]
fn the_unit_is_what_pkg_root_counts_on() {
    let unit = concat!(env!("CARGO_MANIFEST_DIR"), "/data/yggdrasil-agora-packages@.service");
    let unit = fs::read_to_string(unit).unwrap();
    let after = "After=network.target nss-lookup.target remote-fs.target boot.mount efi.mount boot-efi.mount";
    let run = "ExecStart=/usr/lib/agora/pkg-root --run %i";
    let with = "Environment=PATH=/usr/sbin:/usr/bin HOME=/root LC_ALL=C.UTF-8";
    for line in [run, with, "KillMode=mixed", "TimeoutStopSec=30min", after, "IgnoreOnIsolate=yes", "OOMPolicy=continue"] {
        assert!(unit.lines().any(|l| l == line), "{line}");
    }
}

/// pacman while a download program that pacman.conf names runs (XferCommand): it does not hear SIGINT, which ends that program alone,
/// and goes on with the next server. SIGHUP it always hears.
const DEAF: &str = "trap '' INT; trap 'echo let go of the lock; exit 129' HUP";

#[test]
fn a_cancel_ends_a_pacman_that_does_not_hear_sigint() {
    for service in [true, false] {
        let waits = "echo begun; : > {W}/begun; for i in $(seq 400); do sleep 0.05; done";
        let Some(w) = world(&format!("{DEAF}; {waits}"), &starts()) else { return };
        if !service {
            fs::remove_dir(w.join("run/systemd/system")).unwrap();
        }
        let front = asked(&w, &[GOOD, "pacman", "-S", "--noconfirm", "krita"]).spawn().unwrap();
        wait_for("pacman", || w.join("begun").exists().then_some(()));
        let start = std::time::Instant::now();
        fs::write(w.join("agora/x.cancel"), "").unwrap();
        let o = front.wait_with_output().unwrap();
        assert!(start.elapsed().as_secs() < 10, "it was killed at last, service: {service}");
        assert_eq!((code(&o), String::from_utf8_lossy(&o.stdout).as_ref()), (130, "begun\nlet go of the lock\n"), "service: {service}");
        let _ = fs::remove_dir_all(&w);
    }
}

/// Stopped by systemd (`systemctl stop`, a shutdown): with nothing changed yet pacman is stopped as by a cancel; from its first
/// hook on it is waited for.
#[test]
fn a_stop_waits_for_a_pacman_that_has_begun_to_change_packages() {
    let early = ":: Retrieving packages...";
    let begun = "checking available disk space...\n:: Running pre-transaction hooks...\n(1/1) Taking a snapshot...";
    for (hears, said, code) in [("", early, 130), (DEAF, early, 130), (DEAF, begun, 0)] {
        let goes_on = WAITS.strip_prefix("echo begun; ").unwrap();
        let Some(w) = world(&format!("{hears}\ncat <<'X'\n{said}\nX\n{goes_on}"), &starts()) else { return };
        let front = asked(&w, &[GOOD, "pacman", "-Syu", "--noconfirm"]).spawn().unwrap();
        let id = wait_for("the transaction", || stand(&w).first().map(|t| t.id.clone()));
        let log = format!("run/agora/{id}.log");
        wait_for("pacman's words", || (text(&w, &log) == format!("{said}\n")).then_some(()));
        let pid: i32 = text(&w, "service").trim().parse().unwrap();
        // SAFETY: a signal to the service that this test's stand-in started
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        std::thread::sleep(std::time::Duration::from_millis(700));
        assert_eq!(stand(&w)[0].end.map(|e| e.0), (code == 130).then_some(130), "{said}");
        fs::write(w.join("go"), "").unwrap();
        assert_eq!(ended(&w), code, "{said}");
        assert_eq!(text(&w, &log).ends_with("the last line\n"), code == 0, "{said}");
        assert_eq!(front.wait_with_output().unwrap().status.code(), Some(code));
        let _ = fs::remove_dir_all(&w);
    }
}

/// A service that was killed wrote no end: who follows it says so, with the code of a killed pacman.
#[test]
fn a_service_that_was_killed_is_not_waited_for() {
    let Some(w) = world(WAITS, &starts()) else { return };
    let front = asked(&w, &[GOOD, "pacman", "-Syu", "--noconfirm"]).spawn().unwrap();
    wait_for("pacman's first line", || stand(&w).first().filter(|t| text(&w, &format!("run/agora/{}.log", t.id)) == "begun\n").map(|_| ()));
    let pid: i32 = text(&w, "service").trim().parse().unwrap();
    // SAFETY: as above; the group is the service's own (setsid), its pacman is in another and ends by itself
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let o = front.wait_with_output().unwrap();
    assert_eq!((code(&o), err(&o).as_str()), (247, "agora pkg-root: it was killed before it was done\n"));
    assert_eq!(stand(&w)[0].end, None);
    fs::write(w.join("go"), "").unwrap();
    let _ = fs::remove_dir_all(&w);
}
