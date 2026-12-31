//! The next keys pressed, told to a program that asks for them (`next-keys` and `next-keys plain` on the control socket): Settings
//! records a shortcut or a key with it. A shortcut's keys never reach a program, and a toolkit does not say every key.
//!
//! Only the program whose window has the keyboard is told, which would hear those keys anyway but for the shortcuts: nothing can
//! listen to what is typed elsewhere. The first keys end it, as does the program closing the connection, another window or a panel
//! getting the keyboard, and the lock.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;

use smithay::backend::input::KeyState;
use smithay::input::keyboard::Keycode;
use smithay::reexports::wayland_server::Resource;

use crate::shortcuts::{self, Mods};
use crate::state::App;

pub struct NextKeys {
    to: UnixStream,
    pid: i32,
    /// One key by itself, as the keyboard has it (before any of it is changed), instead of a shortcut.
    plain: bool,
}

impl NextKeys {
    /// The program still waits for them.
    fn waits(&mut self) -> bool {
        matches!(self.to.read(&mut [0; 8]), Err(e) if e.kind() == ErrorKind::WouldBlock)
    }

    fn tell(mut self, line: String) {
        let _ = self.to.write_all(line.as_bytes());
    }
}

impl App {
    /// The process of the Wayland window that has the keyboard.
    fn pid_with_keyboard(&self) -> Option<i32> {
        if self.locked {
            return None;
        }
        let surface = self.focused_window()?.toplevel()?.wl_surface().clone();
        Some(surface.client()?.get_credentials(&self.display_handle).ok()?.pid)
    }

    /// `next-keys`: `to` is told the next keys. An error: who asks may not know them.
    pub fn tell_next_keys(&mut self, to: UnixStream, plain: bool) -> Result<(), (UnixStream, &'static str)> {
        let who = rustix::net::sockopt::socket_peercred(&to).map(|c| c.pid.as_raw_nonzero().get()).ok();
        let Some(pid) = who.filter(|who| self.pid_with_keyboard() == Some(*who)) else {
            return Err((to, "only for the program whose window has the keyboard"));
        };
        if to.set_nonblocking(true).is_err() {
            return Err((to, "the connection cannot wait"));
        }
        self.next_keys = Some(NextKeys { to, pid, plain });
        Ok(())
    }

    /// Whether a program waits for the next keys; one that may not have them any more is let go.
    fn wanted(&mut self, plain: bool) -> bool {
        let Some(n) = &self.next_keys else { return false };
        let right = self.pid_with_keyboard() == Some(n.pid);
        if !right || !self.next_keys.as_mut().is_some_and(NextKeys::waits) {
            self.next_keys = None;
        }
        self.next_keys.as_ref().is_some_and(|n| n.plain == plain)
    }

    /// A real keyboard's key went to who asked for one (nobody else hears of it, also not that it was let go).
    pub fn key_told(&mut self, code: Keycode, state: KeyState) -> bool {
        let n = u32::from(code);
        if state == KeyState::Released {
            let Some(i) = self.keys_told.iter().position(|k| *k == n) else { return false };
            self.keys_told.remove(i);
            self.input_seen();
            return true;
        }
        if self.next_keys.is_none() || !self.wanted(true) {
            return false;
        }
        self.keys_told.push(n);
        self.input_seen();
        if let Some(to) = self.next_keys.take() {
            to.tell(format!("key\t{}\n", n.saturating_sub(8)));
        }
        true
    }

    /// A shortcut's keys went to who asked for them. The modifiers alone are none yet.
    pub fn shortcut_told(&mut self, mods: Mods, sym: u32) -> bool {
        if self.next_keys.is_none() || !self.wanted(false) {
            return false;
        }
        if shortcuts::is_modifier(sym) || sym == 0 {
            return true;
        }
        if let Some(to) = self.next_keys.take() {
            to.tell(format!("shortcut\t{}\n", shortcuts::combo_text(mods, sym)));
        }
        true
    }
}
