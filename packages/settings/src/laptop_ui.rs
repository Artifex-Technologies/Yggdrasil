//! A laptop's rows: Displays > Tablet mode (a 2-in-1's rotation lock and on-screen keyboard) and Users > Fingerprint (enrol,
//! remove, and fingerprint for sudo, off until turned on). Both read their helper's `json` (packages/laptop) and change things
//! through it: `tablet lock|keyboard on|off` as you, `fingerprint enroll|delete` as you (fprintd asks for your password), and
//! `fingerprint sudo on|off` through pkexec (an administrator's password every time).

use eframe::egui::{self, RichText};
use yggdrasil_ui::theme::Palette;

use crate::ui;

pub const TABLET: &str = "/usr/lib/yggdrasil/tablet";
pub const FINGERPRINT: &str = "/usr/lib/yggdrasil/fingerprint";

/// `tablet json`: None on a computer with neither an accelerometer nor a tablet-mode switch (the group is left out).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tablet {
    pub accelerometer: bool,
    pub switch: bool,
    pub lock: bool,
    pub keyboard: bool,
    pub keyboard_installed: bool,
}

pub fn parse_tablet(json: &str) -> Option<Tablet> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let t = Tablet {
        accelerometer: v["accelerometer"].as_bool().unwrap_or(false),
        switch: v["tablet_switch"].as_bool().unwrap_or(false),
        lock: v["lock"].as_bool().unwrap_or(false),
        keyboard: v["keyboard"].as_bool().unwrap_or(true),
        keyboard_installed: v["keyboard_installed"].as_bool().unwrap_or(false),
    };
    (t.accelerometer || t.switch).then_some(t)
}

pub fn tablet() -> Option<Tablet> {
    crate::sys::run(TABLET, &["json"]).and_then(|s| parse_tablet(&s))
}

/// `fingerprint json`: None when fprintd has no reader (or is not installed: the group is left out, Agora offers it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fingerprint {
    pub reader: String,
    pub fingers: Vec<String>,
    pub sudo: bool,
    /// Secure Boot is on, and the system disk is encrypted: until both, a finger cannot be added and sudo cannot take one
    /// (the helper refuses too).
    pub secure_boot: bool,
    /// The firmware holds the certificate this install signed its boot files with (None: not known, as the firmware cannot be
    /// asked). Without it the system would not start with Secure Boot on: then nothing here asks for that.
    pub keys_enrolled: Option<bool>,
    pub encrypted: bool,
}

impl Fingerprint {
    pub fn trusted(&self) -> bool {
        self.secure_boot && self.encrypted
    }
}

pub fn parse_fingerprint(json: &str) -> Option<Fingerprint> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let reader = v["reader"].as_str()?.to_string();
    let fingers = v["fingers"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(str::to_string)).collect()).unwrap_or_default();
    Some(Fingerprint {
        reader,
        fingers,
        sudo: v["sudo"].as_bool().unwrap_or(false),
        secure_boot: v["secure_boot"].as_bool().unwrap_or(false),
        keys_enrolled: v["keys_enrolled"].as_bool(),
        encrypted: v["encrypted"].as_bool().unwrap_or(false),
    })
}

pub fn fingerprint() -> Option<Fingerprint> {
    crate::sys::run(FINGERPRINT, &["json"]).and_then(|s| parse_fingerprint(&s))
}

/// "right-index-finger" -> "Right index finger".
pub fn finger_name(f: &str) -> String {
    let s = f.replace('-', " ");
    let mut c = s.chars();
    c.next().map(|first| first.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// What a row asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// tablet lock on|off, tablet keyboard on|off
    Tablet(&'static str, bool),
    Enroll,
    DeleteFingers,
    Sudo(bool),
}

impl Action {
    /// The helper and its arguments.
    pub fn command(&self) -> (&'static str, Vec<String>) {
        let w = |b: bool| if b { "on" } else { "off" }.to_string();
        match self {
            Action::Tablet(what, on) => (TABLET, vec![what.to_string(), w(*on)]),
            Action::Enroll => (FINGERPRINT, vec!["enroll".into()]),
            Action::DeleteFingers => (FINGERPRINT, vec!["delete".into()]),
            Action::Sudo(on) => ("pkexec", vec![FINGERPRINT.into(), "sudo".into(), w(*on)]),
        }
    }

    pub fn run(&self) -> Result<(), String> {
        let (cmd, args) = self.command();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        crate::sys::act(cmd, &args)
    }
}

/// Displays > Tablet mode. The on-screen keyboard's switch only with the keyboard installed; with nothing to show, no group.
pub fn tablet_group(ui: &mut egui::Ui, pal: &Palette, t: &Tablet) -> Option<Action> {
    let keyboard = t.switch && t.keyboard_installed;
    if !t.accelerometer && !keyboard {
        return None;
    }
    let mut out = None;
    ui::group(ui, pal, Some("Tablet mode"), |ui| {
        let mut first = true;
        if t.accelerometer {
            let mut lock = t.lock;
            let note = if t.switch {
                "Keeps the screen from rotating when you turn the device in tablet mode"
            } else {
                "Keeps the screen from rotating when you turn the device"
            };
            ui::row(ui, pal, true, "Lock rotation", Some(note), |ui| {
                if ui::switch(ui, pal, &mut lock).changed() {
                    out = Some(Action::Tablet("lock", lock));
                }
            });
            first = false;
        }
        if keyboard {
            let mut kb = t.keyboard;
            let note = "Appears when the screen is folded back and no keyboard is connected";
            ui::row(ui, pal, first, "On-screen keyboard", Some(note), |ui| {
                if ui::switch(ui, pal, &mut kb).changed() {
                    out = Some(Action::Tablet("keyboard", kb));
                }
            });
        }
    });
    out
}

/// Users > Fingerprint, for your own account. `busy`: an enrolment is waiting for your finger.
pub fn fingerprint_group(ui: &mut egui::Ui, pal: &Palette, fp: &Fingerprint, busy: bool) -> Option<Action> {
    let mut out = None;
    ui::group(ui, pal, Some("Fingerprint"), |ui| {
        let enrolled = if fp.fingers.is_empty() {
            "No fingerprints added".to_string()
        } else {
            fp.fingers.iter().map(|f| finger_name(f)).collect::<Vec<_>>().join(", ")
        };
        if !fp.trusted() {
            // visible, greyed out: a fingerprint is only as safe as the system that checks it
            let safe = "Fingerprints are only as secure as the system that checks them";
            let (why, note) = match (fp.secure_boot, fp.keys_enrolled, fp.encrypted) {
                (false, Some(false), _) => (
                    "The reader can't be used on this system yet",
                    "Fingerprints are only as secure as the system that checks them, and nothing checks this system when it starts",
                ),
                (false, None, _) => (
                    "The reader can't be used on this system yet",
                    "Fingerprints are only as secure as the system that checks them. The firmware's keys can't be read, so it isn't known \
                     whether this system would start with Secure Boot on.",
                ),
                (false, Some(true), false) => ("Turned off until Secure Boot is on and the system disk is encrypted", safe),
                (false, Some(true), true) => ("Turned off until Secure Boot is on", safe),
                _ => ("Turned off until the system disk is encrypted", safe),
            };
            ui::row(ui, pal, true, why, Some(note), |_| {});
        }
        ui::row(ui, pal, fp.trusted(), &fp.reader, Some(&enrolled), |ui| {
            if busy {
                ui.label(RichText::new("Keep touching the reader until it's finished").color(pal.dim));
            } else {
                if ui.add_enabled_ui(fp.trusted(), |ui| ui::action(ui, pal, "Add a fingerprint")).inner.clicked() {
                    out = Some(Action::Enroll);
                }
                if !fp.fingers.is_empty() && ui::quiet(ui, pal, "Remove all").clicked() {
                    out = Some(Action::DeleteFingers);
                }
            }
        });
        let mut sudo = fp.sudo;
        let note = if fp.fingers.is_empty() && !fp.sudo {
            "Add a fingerprint first. This is off until you turn it on, and your password always works too."
        } else {
            "Use your fingerprint instead of your password in the terminal. Your password always works too. Changing this needs an \
             administrator's password."
        };
        ui::row(ui, pal, false, "Use for sudo", Some(note), |ui| {
            // turning it off always works; on waits for a finger, Secure Boot and an encrypted disk
            let can = !busy && (fp.sudo || (!fp.fingers.is_empty() && fp.trusted()));
            if ui.add_enabled_ui(can, |ui| ui::switch(ui, pal, &mut sudo)).inner.changed() {
                out = Some(Action::Sudo(sudo));
            }
        });
        ui::row(ui, pal, false, "Lock screen and password prompts", Some("Password only for now (fingerprint is planned)"), |_| {});
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helpers_answers_are_read() {
        let t = parse_tablet(r#"{"accelerometer":true,"tablet_switch":true,"lock":false,"keyboard":true,"keyboard_installed":false}"#);
        assert_eq!(t, Some(Tablet { accelerometer: true, switch: true, lock: false, keyboard: true, keyboard_installed: false }));
        assert_eq!(parse_tablet(r#"{"accelerometer":false,"tablet_switch":false}"#), None, "a desktop: no group");
        assert_eq!(parse_tablet("off"), None);
        let f = parse_fingerprint(r#"{"installed":true,"reader":"Synaptics Sensors","fingers":["right-index-finger"],"sudo":false}"#);
        assert_eq!(
            f,
            Some(Fingerprint {
                reader: "Synaptics Sensors".into(),
                fingers: vec!["right-index-finger".into()],
                sudo: false,
                secure_boot: false,
                keys_enrolled: None,
                encrypted: false
            })
        );
        let t = parse_fingerprint(r#"{"installed":true,"reader":"R","fingers":[],"sudo":false,"secure_boot":true,"encrypted":true}"#);
        assert!(t.is_some_and(|f| f.trusted()));
        let t = parse_fingerprint(r#"{"reader":"R","fingers":[],"sudo":false,"secure_boot":false,"keys_enrolled":true,"encrypted":true}"#);
        assert!(t.is_some_and(|f| f.keys_enrolled == Some(true) && !f.trusted()));
        assert_eq!(parse_fingerprint(r#"{"installed":true,"reader":null,"fingers":[],"sudo":false}"#), None, "no reader: no group");
        assert_eq!(parse_fingerprint(r#"{"installed":false,"reader":null}"#), None);
        assert_eq!(finger_name("right-index-finger"), "Right index finger");
        assert_eq!(finger_name(""), "");
    }

    #[test]
    fn the_on_screen_keyboards_switch_is_there_only_with_the_keyboard() {
        let ctx = eframe::egui::Context::default();
        let pal = yggdrasil_ui::theme::palette(true);
        let draw = |t: Tablet| -> Vec<String> {
            ui::headless::frame(&ctx, vec![], |ui| {
                tablet_group(ui, &pal, &t);
            })
            .into_iter()
            .map(|(s, _)| s)
            .collect()
        };
        let t = Tablet { accelerometer: true, switch: true, lock: false, keyboard: true, keyboard_installed: false };
        let texts = draw(t.clone());
        assert!(texts.iter().any(|s| s == "Lock rotation"), "{texts:?}");
        assert!(!texts.iter().any(|s| s.contains("keyboard") || s.contains("Agora")), "not installed: not drawn, nothing said: {texts:?}");
        assert!(draw(Tablet { keyboard_installed: true, ..t.clone() }).iter().any(|s| s == "On-screen keyboard"));
        assert_eq!(draw(Tablet { accelerometer: false, ..t }), Vec::<String>::new(), "nothing to show: no group");
    }

    #[test]
    fn a_system_without_its_keys_enrolled_is_never_told_to_switch_secure_boot_on() {
        let ctx = eframe::egui::Context::default();
        let pal = yggdrasil_ui::theme::palette(true);
        let draw = |secure_boot: bool, keys_enrolled: Option<bool>, encrypted: bool| -> Vec<String> {
            let fp = Fingerprint { reader: "R".into(), secure_boot, keys_enrolled, encrypted, ..Default::default() };
            ui::headless::frame(&ctx, vec![], |ui| {
                fingerprint_group(ui, &pal, &fp, false);
            })
            .into_iter()
            .map(|(s, _)| s)
            .collect()
        };
        for encrypted in [false, true] {
            let texts = draw(false, Some(false), encrypted);
            assert!(texts.iter().any(|s| s == "The reader can't be used on this system yet"), "{texts:?}");
            assert!(!texts.iter().any(|s| s.contains("Secure Boot")), "the unsigned boot loader would not start: {texts:?}");
            let texts = draw(false, None, encrypted);
            assert!(texts.iter().any(|s| s == "The reader can't be used on this system yet"), "{texts:?}");
            assert!(texts.iter().any(|s| s.contains("isn't known")) && !texts.iter().any(|s| s.starts_with("Turned off")), "{texts:?}");
        }
        for (secure_boot, encrypted, why) in [
            (false, false, "Turned off until Secure Boot is on and the system disk is encrypted"),
            (false, true, "Turned off until Secure Boot is on"),
            (true, false, "Turned off until the system disk is encrypted"),
        ] {
            let texts = draw(secure_boot, Some(true), encrypted);
            assert!(texts.iter().any(|s| s == why), "with keys: {texts:?}");
        }
        assert!(!draw(true, None, true).iter().any(|s| s.contains("Turned off") || s.contains("can't be used")));
    }

    #[test]
    fn only_sudo_goes_through_pkexec() {
        assert_eq!(Action::Sudo(true).command(), ("pkexec", vec![FINGERPRINT.to_string(), "sudo".into(), "on".into()]));
        assert_eq!(Action::Enroll.command(), (FINGERPRINT, vec!["enroll".to_string()]));
        assert_eq!(Action::DeleteFingers.command().0, FINGERPRINT);
        assert_eq!(Action::Tablet("lock", true).command(), (TABLET, vec!["lock".to_string(), "on".into()]));
        assert_eq!(Action::Tablet("keyboard", false).command(), (TABLET, vec!["keyboard".to_string(), "off".into()]));
    }
}
