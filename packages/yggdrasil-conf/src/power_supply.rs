//! What powers the computer now, from the kernel's power supplies (`/sys/class/power_supply`): one rule for the installer (its
//! note to plug in, YGG-282), the battery watcher and Settings > Power (the power mode for each power source, YGG-506).
//! device-offers reads here whether the computer has a battery. `root` is "/" outside tests.

use std::path::{Path, PathBuf};

fn text(p: PathBuf) -> Option<String> {
    std::fs::read_to_string(p).map(|s| s.trim().to_lowercase()).ok()
}

/// The power supplies under `root` that are the computer's own (a mouse's, a headset's or a pen's battery says scope Device),
/// those that are batteries first and the chargers (type Mains, USB for a USB-C one, or Wireless) second.
fn supplies(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let all = std::fs::read_dir(root.join("sys/class/power_supply")).into_iter().flatten().flatten().map(|e| e.path());
    let own = all.filter(|d| text(d.join("scope")).as_deref() != Some("device"));
    let (batteries, others): (Vec<_>, Vec<_>) = own.partition(|d| text(d.join("type")).as_deref() == Some("battery"));
    let charger = |d: &PathBuf| text(d.join("type")).is_some_and(|t| t == "mains" || t == "wireless" || t.starts_with("usb"));
    (batteries, others.into_iter().filter(charger).collect())
}

/// Whether the computer has a battery that runs it.
pub fn has_battery(root: &Path) -> bool {
    !supplies(root).0.is_empty()
}

/// Whether a computer with a battery has its charger plugged in (true) or runs on the battery (false). None where that cannot be
/// told: no battery of its own (a desktop), or no charger listed at all (some ARM laptops) while the battery says neither that it
/// is charging nor that it is discharging.
pub fn plugged_in(root: &Path) -> Option<bool> {
    let (batteries, chargers) = supplies(root);
    if batteries.is_empty() {
        return None;
    }
    let says = |status: &str| batteries.iter().any(|d| text(d.join("status")).as_deref() == Some(status));
    // a USB-C charger that sets its own voltage says 2, not 1
    if chargers.iter().any(|d| text(d.join("online")).is_some_and(|o| o != "0")) || says("charging") {
        return Some(true);
    }
    (!chargers.is_empty() || says("discharging")).then_some(false)
}

/// Whether the computer runs on its battery now, as far as can be told (`plugged_in`).
pub fn on_battery(root: &Path) -> bool {
    plugged_in(root) == Some(false)
}

/// Whether it runs on a battery that is almost empty: 5 % and less, where the battery watch puts it to sleep and systemd's
/// suspend-then-hibernate hibernates.
pub fn almost_empty(root: &Path) -> bool {
    let left = |d: &PathBuf| text(d.join("capacity"))?.parse::<u32>().ok();
    on_battery(root) && supplies(root).0.iter().filter_map(left).max().is_some_and(|percent| percent <= 5)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `plugged_in` of a made-up computer with these power supplies.
    fn read(name: &str, supplies: &[(&str, &[(&str, &str)])]) -> Option<bool> {
        let (got, on) = with(name, supplies, |root| (plugged_in(root), on_battery(root)));
        assert_eq!(on, got == Some(false), "{name}");
        got
    }

    /// What `look` says of a made-up computer with these power supplies (each a name and its files).
    fn with<T>(name: &str, supplies: &[(&str, &[(&str, &str)])], look: impl Fn(&Path) -> T) -> T {
        let root = std::env::temp_dir().join(format!("ygg-power-supply-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (supply, files) in supplies {
            let dir = root.join("sys/class/power_supply").join(supply);
            std::fs::create_dir_all(&dir).unwrap();
            for (file, value) in *files {
                std::fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
        }
        let got = look(&root);
        std::fs::remove_dir_all(&root).unwrap();
        got
    }

    fn bat(status: &str) -> [(&'static str, &str); 3] {
        [("type", "Battery"), ("scope", "System"), ("status", status)]
    }
    fn ac(online: &str) -> [(&'static str, &str); 2] {
        [("type", "Mains"), ("online", online)]
    }
    fn usb_c(online: &str) -> [(&'static str, &str); 3] {
        [("type", "USB"), ("scope", "System"), ("online", online)]
    }

    #[test]
    fn on_battery_means_a_battery_of_its_own_and_no_charger() {
        let on_battery = Some(false);
        assert_eq!(read("unplugged", &[("AC", &ac("0")), ("BAT0", &bat("Discharging"))]), on_battery);
        assert_eq!(read("just-unplugged", &[("AC", &ac("0")), ("BAT0", &bat("Full"))]), on_battery, "a full battery is still a battery");
        assert_eq!(read("two-batteries", &[("AC", &ac("0")), ("BAT0", &bat("Not charging")), ("BAT1", &bat("Discharging"))]), on_battery);
        assert_eq!(read("usb-c-out", &[("ucsi-source-psy-1", &usb_c("0")), ("BAT0", &bat("Full"))]), on_battery);
        let wireless_off = [("type", "Wireless"), ("online", "0")];
        assert_eq!(read("wireless-off", &[("wireless", &wireless_off), ("BAT0", &bat("Full"))]), on_battery);
        assert_eq!(read("no-charger-listed", &[("BAT0", &bat("Discharging"))]), on_battery);
        // a phone or a headset on a laptop's port is no charger
        let phone = [("type", "USB"), ("scope", "Device"), ("online", "1")];
        assert_eq!(read("port", &[("ucsi-source-psy-1", &phone), ("BAT0", &bat("Discharging"))]), on_battery);
    }

    #[test]
    fn plugged_in_means_any_charger_by_cable_usb_c_or_wireless() {
        let plugged = Some(true);
        assert_eq!(read("plugged-in", &[("AC", &ac("1")), ("BAT0", &bat("Charging"))]), plugged);
        assert_eq!(read("weak-charger", &[("AC", &ac("1")), ("BAT0", &bat("Discharging"))]), plugged);
        assert_eq!(read("ac-not-told-yet", &[("AC", &ac("0")), ("BAT0", &bat("Charging"))]), plugged);
        assert_eq!(read("no-charger-listed-charging", &[("BAT0", &bat("Charging"))]), plugged);
        assert_eq!(
            read("usb-c", &[("AC", &ac("0")), ("ucsi-source-psy-1", &usb_c("1")), ("BAT0", &bat("Not charging"))]),
            plugged,
            "beside a mains supply that is not used"
        );
        assert_eq!(read("usb-c-pps", &[("ucsi-source-psy-1", &usb_c("2")), ("BAT0", &bat("Not charging"))]), plugged);
        let wireless = [("type", "Wireless"), ("online", "1")];
        assert_eq!(read("wireless", &[("wireless", &wireless), ("BAT0", &bat("Not charging"))]), plugged);
    }

    #[test]
    fn almost_empty_is_five_percent_of_every_battery_and_no_charger() {
        let at = |status, percent| [("type", "Battery"), ("status", status), ("capacity", percent)];
        let empty = |name, supplies: &[(&str, &[(&str, &str)])]| with(name, supplies, almost_empty);
        assert!(empty("low", &[("AC", &ac("0")), ("BAT0", &at("Discharging", "5"))]));
        assert!(!empty("six", &[("AC", &ac("0")), ("BAT0", &at("Discharging", "6"))]));
        assert!(!empty("low-plugged-in", &[("AC", &ac("1")), ("BAT0", &at("Charging", "2"))]));
        assert!(!empty("one-of-two", &[("BAT0", &at("Not charging", "1")), ("BAT1", &at("Discharging", "60"))]));
        assert!(!empty("not-said", &[("AC", &ac("0")), ("BAT0", &bat("Discharging"))]));
        assert!(!empty("no-battery", &[]));
    }

    #[test]
    fn a_desktop_and_a_silent_battery_cannot_be_told() {
        assert_eq!(read("desktop", &[]), None);
        assert_eq!(read("desktop-ac", &[("AC", &ac("0"))]), None);
        let mouse = [("type", "Battery"), ("scope", "Device"), ("status", "Discharging")];
        assert_eq!(read("mouse", &[("hidpp_battery_0", &mouse)]), None);
        // a desktop's USB-C port that powers other devices (scope Device), beside the mouse
        let port = [("type", "USB"), ("scope", "Device"), ("online", "0")];
        assert_eq!(read("mouse-and-port", &[("hidpp_battery_0", &mouse), ("ucsi-source-psy-1", &port)]), None);
        assert_eq!(read("no-charger-listed-full", &[("BAT0", &bat("Full"))]), None);
        assert_eq!(read("no-status", &[("BAT0", &[("type", "Battery")])]), None);
    }
}
