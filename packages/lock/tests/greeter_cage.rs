//! greeter-cage (src/greeter_cage.rs) with a stand-in `cage` alone on its PATH: a script that only prints its arguments, the
//! XKB_* variables and the PATH it was given, so neither the real cage nor the greeter can start. greeter-cage becomes cage
//! (exec: its exit status is cage's) with the login screen's command line and this machine's layout as yggdrasil_conf::keyboard
//! reads it from /etc, or US when greeter-cage's standard error says xkb cannot build that layout, and inherited XKB_* variables
//! are replaced or taken out. PATH stays as it was: the login screen finds busctl and fc-match there. The layout expected comes
//! from /etc and that line, never from what cage was given, so on a machine set up with a layout other than US a greeter-cage
//! that ignores /etc fails here; on one set up with US, or with neither keyboard file, US is expected and such a greeter-cage
//! cannot be told apart.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use yggdrasil_conf::keyboard::{self, Layout};

/// What the stand-in prints for `l`: its arguments, then the three variables (`-` for one that is not set), its PATH and where it
/// looks for the pointer.
fn printed(l: &Layout, path: &Path) -> String {
    let or_unset = |s: &str| if s.is_empty() { "-".to_string() } else { s.to_string() };
    format!(
        "-s\n--\n/usr/bin/yggdrasil-greeter\nXKB_DEFAULT_LAYOUT={}\nXKB_DEFAULT_VARIANT={}\nXKB_DEFAULT_OPTIONS={}\nPATH={}\nXCURSOR_PATH=/usr/share/yggdrasil/pointer:/usr/share/icons\n",
        l.layout,
        or_unset(&l.variant),
        or_unset(&l.options),
        path.display()
    )
}

#[test]
fn greeter_cage_starts_cage_with_the_greeter_and_the_systems_layout() {
    let dir = std::env::temp_dir().join(format!("ygg-greeter-cage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let stand_in = dir.join("cage");
    // builtins only: the PATH holds nothing but this folder
    std::fs::write(
        &stand_in,
        "#!/bin/sh\nprintf '%s\\n' \"$@\"\nprintf 'XKB_DEFAULT_LAYOUT=%s\\nXKB_DEFAULT_VARIANT=%s\\nXKB_DEFAULT_OPTIONS=%s\\nPATH=%s\\nXCURSOR_PATH=%s\\n' \
         \"${XKB_DEFAULT_LAYOUT--}\" \"${XKB_DEFAULT_VARIANT--}\" \"${XKB_DEFAULT_OPTIONS--}\" \"$PATH\" \"${XCURSOR_PATH--}\"\nexit 7\n",
    )
    .unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_yggdrasil-greeter-cage"))
        .env_clear()
        .env("PATH", &dir)
        .env("XKB_DEFAULT_LAYOUT", "inherited")
        .env("XCURSOR_PATH", "inherited")
        .env("XKB_DEFAULT_VARIANT", "inherited")
        .env("XKB_DEFAULT_OPTIONS", "inherited:x")
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(7), "exec: cage's own exit status; stderr: {stderr}");
    // the system's layout, or US when xkb cannot build it: greeter-cage's line for that (src/greeter_cage.rs, main) names the
    // layout it read, so only a greeter-cage that read /etc can print it
    let system = keyboard::system(Path::new("/etc"));
    let fallback = format!("greeter-cage: xkb cannot build the system's keyboard layout {system:?}; the login screen types with US\n");
    let want = if stderr.contains(&fallback) { Layout::us() } else { system };
    assert_eq!(String::from_utf8_lossy(&out.stdout), printed(&want, &dir), "stderr: {stderr}");
}

#[test]
fn without_cage_on_path_it_ends_as_a_shell_would() {
    let dir = std::env::temp_dir().join(format!("ygg-greeter-cage-none-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_yggdrasil-greeter-cage")).env_clear().env("PATH", &dir).output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.status.code(), Some(127));
    assert!(out.stdout.is_empty());
}
