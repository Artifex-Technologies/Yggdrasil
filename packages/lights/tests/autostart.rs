//! The lighting service starts by itself only in Yggdrasil's session (YGG-353): its package also reaches computers with
//! another desktop, and there nobody chose these colours for the keyboard and the mouse.

use std::path::Path;
use std::process::Command;

/// What starts the autostart folder's entries: systemd makes a unit of each.
const GENERATOR: &str = "/usr/lib/systemd/user-generators/systemd-xdg-autostart-generator";

#[test]
fn the_service_starts_by_itself_only_in_yggdrasils_session() {
    let recipe = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../pkgbuilds/yggdrasil-lights/PKGBUILD")).unwrap();
    let entry = recipe.split("/etc/xdg/autostart/yggdrasil-lights.desktop\" <<'EOT'\n").nth(1).and_then(|e| e.split("EOT").next());
    // it makes no unit for a program that is not installed
    let entry = entry.expect("the recipe has the entry").replace("/usr/bin/yggdrasil-lights", "/usr/bin/true");
    if !Path::new(GENERATOR).exists() {
        assert!(std::env::var_os("YGGDRASIL_TEST_SYSTEMD_REQUIRED").is_none(), "{GENERATOR} is not installed");
        eprintln!("skipped: no systemd here ({GENERATOR})");
        return;
    }
    let d = std::env::temp_dir().join(format!("lights-autostart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let units = ["normal", "early", "late"].map(|f| d.join(f));
    units.iter().chain([&d.join("autostart")]).for_each(|f| std::fs::create_dir_all(f).unwrap());
    std::fs::write(d.join("autostart/yggdrasil-lights.desktop"), entry).unwrap();
    let made = Command::new(GENERATOR).args(&units).env_clear().env("HOME", &d).env("XDG_CONFIG_DIRS", &d).status().unwrap();
    let unit = std::fs::read_to_string(units[2].join(r"app-yggdrasil\x2dlights@autostart.service"));
    let _ = std::fs::remove_dir_all(&d);
    let unit = unit.unwrap_or_else(|e| panic!("no unit was made ({made}): {e}"));
    let condition = unit.lines().find_map(|l| l.strip_prefix("ExecCondition="));
    let starts = |desktop: &str| {
        let asked = condition.map(|c| Command::new("sh").args(["-c", c]).env("XDG_CURRENT_DESKTOP", desktop).status().unwrap());
        asked.is_none_or(|end| end.success())
    };
    assert!(starts("Yggdrasil-Compositor:Yggdrasil"), "Yggdrasil's session (packages/session names it so)");
    for other in ["KDE", "Hyprland", "GNOME"] {
        assert!(!starts(other), "{other}: {unit}");
    }
}
