//! The on-screen keyboard program (YGG-32): wvkbd's international layout, from the AUR through Agora's "On-screen keyboard". The
//! tablet watcher and yggdrasil-osk (packages/laptop) start and stop it; the password box (packages/polkit) offers its button
//! only while it is installed.

/// Where it is installed.
pub const PROGRAM: &str = "/usr/bin/wvkbd-mobintl";

/// It is installed.
pub fn installed() -> bool {
    std::path::Path::new(PROGRAM).exists()
}
