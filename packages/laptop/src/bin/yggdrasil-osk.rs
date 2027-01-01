//! yggdrasil-osk: shows the on-screen keyboard, or hides it when it shows (YGG-32): Super+Ctrl+O and the top bar's keyboard
//! button. The keyboard is wvkbd, Agora's "On-screen keyboard"; without it a notification says where to get it.
//!
//!   yggdrasil-osk          show or hide it: the tablet watcher does it when one runs (laptop::tablet, a 2-in-1), else this
//!                          program shows it and keeps it until the next press
//!   yggdrasil-osk --bar    the top bar add-on's JSON (yggdrasil-osk.conf): the button, hidden while wvkbd is not installed
//!
//! Exit status: 0 done, 1 not installed or something went wrong (said on stderr).

use std::path::{Path, PathBuf};

use laptop::tablet::{self, Osk};

fn main() {
    let installed = Path::new(tablet::OSK).exists();
    if std::env::args().nth(1).as_deref() == Some("--bar") {
        println!("{}", tablet::bar_json(installed));
        return;
    }
    if !installed {
        // one line, naming what to install where (as yggdrasil-screen-reader does for Orca); notify-send's own failure is
        // only that: the line is on stderr too
        eprintln!("yggdrasil-osk: {} isn't installed. Install \"On-screen keyboard\" from Agora", tablet::OSK);
        let _ = std::process::Command::new("notify-send")
            .args(["-a", "Accessibility", "No on-screen keyboard is installed. Install \"On-screen keyboard\" from Agora"])
            .status();
        std::process::exit(1);
    }
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()) else {
        eprintln!("yggdrasil-osk: XDG_RUNTIME_DIR is not set");
        std::process::exit(1);
    };
    let r = match tablet::tell(&run, "osk toggle") {
        Ok(true) => Ok(()),
        // no watcher (no tablet mode on this computer): this program holds the keyboard
        Ok(false) => tablet::hold(&run, Osk::new(vec![tablet::OSK.into()])),
        Err(e) => Err(e),
    };
    if let Err(e) = r {
        eprintln!("yggdrasil-osk: {e}");
        std::process::exit(1);
    }
}
