//! The keyboard's Num Lock and Caps Lock lights at the login screen (YGG-371).
//!
//! cage owns the keyboard and lights it by its own Num Lock, which is off when it starts, while the login screen has it on
//! (greeter.rs, `NumLock`). cage takes nothing from a client that would change that. But the virtual terminal the login screen
//! runs on can light the keyboards too (console_ioctl(2), KDSETLED), and no right is needed for that on one's own terminal. What
//! was written last counts, and cage writes before it tells its client of the change.
//!
//! Where there is no such terminal (Yggdrasil's own compositor in a test, a terminal window) nothing happens.

use std::fs::File;
use std::os::fd::AsRawFd;

const KDSETLED: libc::c_ulong = 0x4B32;
const NUM: libc::c_ulong = 2;
const CAPS: libc::c_ulong = 4;
/// Any other value than the three lights': the terminal's own locks light them again.
const ITS_OWN: libc::c_ulong = 0xff;

#[derive(Default)]
pub struct Lights {
    /// The terminal, the lights written last, and the compositor's Num Lock then.
    set: Option<(File, libc::c_ulong, bool)>,
}

impl Lights {
    /// Lights Num Lock and Caps Lock as the login screen has them; `theirs` is the compositor's own Num Lock: when that changes, it
    /// has written its lights.
    pub fn show(&mut self, num: bool, caps: bool, theirs: bool) {
        let want = if num { NUM } else { 0 } | if caps { CAPS } else { 0 };
        if self.set.as_ref().is_some_and(|(_, was, then)| (*was, *then) == (want, theirs)) {
            return;
        }
        let Some(tty) = self.set.take().map(|(tty, ..)| tty).or_else(|| File::options().read(true).write(true).open("/dev/tty").ok())
        else {
            return;
        };
        // The kernel passes on only what differs from what the terminal wrote before, and cage has written since: so Num Lock's
        // is written the other way round first. (The kernel does it a moment after the call.)
        if write(&tty, want ^ NUM) {
            std::thread::sleep(std::time::Duration::from_millis(3));
            write(&tty, want);
        }
        self.set = Some((tty, want, theirs));
    }

    /// The login screen ends: the terminal's lights are its own again.
    pub fn leave(&mut self) {
        if let Some((tty, ..)) = self.set.take() {
            write(&tty, ITS_OWN);
        }
    }
}

fn write(tty: &File, lights: libc::c_ulong) -> bool {
    // SAFETY: KDSETLED takes a number, and the descriptor is open
    unsafe { libc::ioctl(tty.as_raw_fd(), KDSETLED as _, lights) == 0 }
}
