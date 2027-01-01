//! /usr/lib/yggdrasil/greeter-display MAKE MODEL CONNECTOR: hands an account's main display to the login screen.
//!
//! The login screen runs as the `greeter` account and cannot read home folders, so the panel runs this through pkexec at each
//! sign-in and when the choice changes (polkit action org.yggdrasil.greeter.main-display: yes, without a password, for an account
//! signed in at this computer; no for anyone else, so it never asks). As root it writes the three values, and nothing else, to
//! /var/lib/yggdrasil/greeter/display.conf (yggdrasil_conf::display::SYSTEM_PATH), readable by all. Values the login screen would
//! not accept are refused here already (yggdrasil_conf::display::system_text). An empty maker and model with a connector is a
//! choice by connector alone.
//!
//! /usr/lib/yggdrasil/greeter-display --accessibility SIZE on|off [STICKY SLOW BOUNCE]: the login screen's text size (100 to 250
//! percent), high contrast, and sticky (on|off), slow and bounce keys (off, or 50 to 2000 milliseconds), from Settings >
//! Accessibility when "Use these at the login screen too" is ticked (YGG-34), written to
//! /var/lib/yggdrasil/greeter/accessibility.conf (yggdrasil_conf::greeter); `--accessibility off` removes that file (unticked).
//! The same polkit action: it never asks.
//!
//! /usr/lib/yggdrasil/greeter-display --numlock on|off: Num Lock at the login screen, from Settings > Keyboard > Num Lock at sign-in
//! when it changes (YGG-371), written to /var/lib/yggdrasil/greeter/numlock.conf. The same polkit action.
//!
//! Exit status: 0 written, 1 could not write (or not run as root), 2 refused (the arguments).

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use yggdrasil_conf::display::{system_text, MainDisplay, SYSTEM_PATH};
use yggdrasil_conf::greeter;

/// Writes the copy at `path`: the folder made for it if missing (0755), the text written beside and renamed over the old one
/// (so the login screen never reads half a file), 0644 whatever the umask.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
    if !std::fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::other("not a folder"));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
    let name = path.file_name().ok_or_else(|| std::io::Error::other("no file name"))?.to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
    let done = f
        .write_all(text.as_bytes())
        .and_then(|_| f.set_permissions(std::fs::Permissions::from_mode(0o644)))
        .and_then(|_| f.sync_all())
        .and_then(|_| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// `--accessibility SIZE on|off [STICKY SLOW BOUNCE]` (write) or `--accessibility off` (remove).
fn accessibility(a: &[String]) -> ! {
    let Some(choice) = greeter::from_helper_args(a) else {
        eprintln!(
            "usage: greeter-display --accessibility SIZE on|off [STICKY SLOW BOUNCE]   (SIZE 100 to 250; STICKY on|off; SLOW and \
             BOUNCE off or 50 to 2000), or --accessibility off"
        );
        std::process::exit(2);
    };
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("greeter-display: only through pkexec");
        std::process::exit(1);
    }
    let path = Path::new(greeter::SYSTEM_PATH);
    let done = match choice.as_ref().map(greeter::text) {
        Some(Some(text)) => write(path, &text),
        Some(None) => Err(std::io::Error::other("not a choice the login screen can use")),
        // the link itself, were it one: never what it points to
        None => std::fs::remove_file(path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    };
    if let Err(e) = done {
        eprintln!("greeter-display: {}: {e}", greeter::SYSTEM_PATH);
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// `--numlock on|off`.
fn numlock(a: &[String]) -> ! {
    let Some(on) = greeter::numlock_from_args(a) else {
        eprintln!("usage: greeter-display --numlock on|off");
        std::process::exit(2);
    };
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("greeter-display: only through pkexec");
        std::process::exit(1);
    }
    if let Err(e) = write(Path::new(greeter::NUMLOCK_PATH), &greeter::numlock_text(on)) {
        eprintln!("greeter-display: {}: {e}", greeter::NUMLOCK_PATH);
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().is_some_and(|f| f == "--numlock") {
        numlock(&a);
    }
    if a.first().is_some_and(|f| f == "--accessibility") {
        accessibility(&a);
    }
    let [make, model, connector] = a.as_slice() else {
        eprintln!("usage: greeter-display MAKE MODEL CONNECTOR");
        std::process::exit(2);
    };
    let c = MainDisplay { make: make.clone(), model: model.clone(), connector: connector.clone() };
    let Some(text) = system_text(&c) else {
        eprintln!("greeter-display: not a display the login screen can use");
        std::process::exit(2);
    };
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("greeter-display: only through pkexec");
        std::process::exit(1);
    }
    if let Err(e) = write(Path::new(SYSTEM_PATH), &text) {
        eprintln!("greeter-display: {SYSTEM_PATH}: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn the_copy_is_written_whole_and_readable_by_all() {
        let d = std::env::temp_dir().join(format!("ygg-greeter-display-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let f = d.join("greeter/display.conf");
        let c = MainDisplay { make: "Example Display".into(), model: "UW34".into(), connector: "DP-1".into() };
        let old = unsafe { libc::umask(0o077) };
        write(&f, &system_text(&c).unwrap()).unwrap();
        unsafe { libc::umask(old) };
        assert_eq!(std::fs::metadata(&f).unwrap().mode() & 0o777, 0o644, "whatever the umask");
        assert_eq!(std::fs::metadata(f.parent().unwrap()).unwrap().mode() & 0o777, 0o755);
        let me = unsafe { libc::geteuid() };
        assert_eq!(yggdrasil_conf::display::load_system(&f, me), Some(c));
        // the latest one wins, and nothing is left beside it
        let c2 = MainDisplay { connector: "DP-3".into(), ..Default::default() };
        write(&f, &system_text(&c2).unwrap()).unwrap();
        assert_eq!(yggdrasil_conf::display::load_system(&f, me), Some(c2));
        assert_eq!(std::fs::read_dir(f.parent().unwrap()).unwrap().count(), 1);
        // the accessibility copy goes beside it, by the same writing
        let acc = greeter::Access { text_scale: 150, high_contrast: true, sticky_keys: true, ..Default::default() };
        let g = f.with_file_name("accessibility.conf");
        write(&g, &greeter::text(&acc).unwrap()).unwrap();
        assert_eq!(std::fs::metadata(&g).unwrap().mode() & 0o777, 0o644);
        assert_eq!(greeter::load(&g, me), Some(acc));
        // and Num Lock's
        let n = f.with_file_name("numlock.conf");
        write(&n, &greeter::numlock_text(false)).unwrap();
        assert_eq!(greeter::load_numlock(&n, me), Some(false));
        assert_eq!(greeter::load_numlock(&n, me.wrapping_add(1)), None, "another owner's is not read");
        assert_eq!(std::fs::read_dir(f.parent().unwrap()).unwrap().count(), 3, "no half-written file left");
        let _ = std::fs::remove_dir_all(&d);
    }
}
