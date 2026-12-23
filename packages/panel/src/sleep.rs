//! Sleep and Hibernate from the power choices. logind refuses both at once while a program holds sleep (an update of programs, a
//! film, a copy); then a notice says why, since nothing else happens on the screen.

use std::process::{Command, Stdio};

use yggdrasil_conf::hold;

/// `suspend` or `hibernate`, and the notice when it was refused.
pub fn go(verb: &'static str) {
    std::thread::spawn(move || {
        let Err(held) = hold::sleep(verb) else { return };
        let _ = Command::new("notify-send")
            .args(["-a", "Desktop", "-i", "dialog-information", "The computer stays awake", &hold::why(&held)])
            .stdin(Stdio::null())
            .status();
    });
}
