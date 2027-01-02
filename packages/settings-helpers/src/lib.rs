//! Settings' on-demand helpers in Rust, replacing the Python scripts at the same paths with the same interface (commands,
//! arguments, JSON, files, exit codes, messages):
//!
//!   account     /usr/lib/yggdrasil/account     Settings > Users, through pkexec: list, groups, add, admin, remove, name,
//!                                              password, login, sudo, group
//!   bootscreen  /usr/lib/yggdrasil/bootscreen  Settings > Appearance > Boot screen: get, and set through pkexec
//!   fontconf    /usr/lib/yggdrasil/fontconf    Settings > Appearance > Fonts: the login screen's font, through pkexec
//!   game-fix    /usr/lib/yggdrasil/game-fix    Settings > Games > Game fixes: list, apply, undo
//!   gpu-run     /usr/bin/yggdrasil-gpu-run     Settings > Games: a program on a chosen graphics card (a Steam launch option)
//!   battery     /usr/lib/yggdrasil/battery     The top bar's battery and its drop-down, low-battery warnings, the charge
//!                                              limit (set-limit and restore through pkexec / at boot)
//!   gpuunlock   /usr/lib/yggdrasil/gpuunlock   Settings > Power > Graphics card unlock, as root through pkexec and its two
//!                                              services; `grub-entry` for /etc/grub.d/41_gpu_unlock
//!   autozone    /usr/lib/yggdrasil/autozone    Settings > Date & time: set the time zone from where the computer is, by its IP
//!                                              address (no Python script before it)
//!   start-picture  /usr/lib/yggdrasil/start-picture  Settings > Appearance: a picture of one's own on the start button
//!
//! Where a script would have stopped with a traceback (exit code 1), the Rust one stops too, with exit code 1 and a line on
//! standard error. The few places where one is stricter than its script are said in its module.
//!
//! `loader` tells bootscreen and gpuunlock which boot loader the system starts through.

pub mod account;
pub mod autozone;
pub mod battery;
pub mod bootscreen;
pub mod fontconf;
pub mod gamefix;
pub mod gpurun;
pub mod gpuunlock;
pub mod loader;
pub mod py;
pub mod startpicture;

#[cfg(test)]
pub mod testutil;
