//! Keys that act as another one (`key.N = M` in input.conf, Settings > Peripherals > Keyboard): what a keyboard sends, by the
//! kernel's numbers, becomes something else before anything of the desktop hears of it.

use std::collections::BTreeMap;

/// The keys held down and what each is taken for. A key stays what it was pressed as until it is let go, whatever is changed in
/// the settings meanwhile, so nothing is left held.
#[derive(Default)]
pub struct Acting {
    down: Vec<(u32, u32)>,
}

impl Acting {
    /// What a key pressed (or let go) is heard as; None: not at all. Two keys that are the same one are held until both are let go.
    pub fn heard(&mut self, conf: &BTreeMap<u32, u32>, key: u32, down: bool) -> Option<u32> {
        if conf.is_empty() && self.down.is_empty() {
            return Some(key);
        }
        let was = self.down.iter().position(|(k, _)| *k == key).map(|i| self.down.remove(i).1);
        let to = match (down, was) {
            (true, _) => conf.get(&key).copied().unwrap_or(key),
            (false, Some(to)) => to,
            // pressed before any key acted as another
            (false, None) => key,
        };
        let held = self.down.iter().any(|(_, t)| *t == to);
        if down {
            self.down.push((key, to));
        }
        (to != NOTHING && !held).then_some(to)
    }
}

/// A key that does nothing.
pub const NOTHING: u32 = 0;
/// The numbers a key can have (KEY_MAX).
pub const KEYS: std::ops::RangeInclusive<u32> = 1..=0x2ff;

/// The keys that are called the same on every layout, in the order in which a list offers them.
pub const NAMED: &[(u32, &str)] = &[
    (1, "Esc"),
    (15, "Tab"),
    (58, "Caps Lock"),
    (29, "Left Ctrl"),
    (97, "Right Ctrl"),
    (42, "Left Shift"),
    (54, "Right Shift"),
    (56, "Left Alt"),
    (100, "Right Alt"),
    (125, "Left Win"),
    (126, "Right Win"),
    (127, "Menu"),
    (57, "Space"),
    (28, "Enter"),
    (14, "Backspace"),
    (111, "Delete"),
    (110, "Insert"),
    (102, "Home"),
    (107, "End"),
    (104, "Page Up"),
    (109, "Page Down"),
    (103, "Up arrow"),
    (108, "Down arrow"),
    (105, "Left arrow"),
    (106, "Right arrow"),
    (99, "Print Screen"),
    (70, "Scroll Lock"),
    (119, "Pause"),
    (113, "Mute"),
    (114, "Volume down"),
    (115, "Volume up"),
    (164, "Play or pause"),
    (165, "Previous track"),
    (163, "Next track"),
    (166, "Stop"),
    (224, "Brightness down"),
    (225, "Brightness up"),
    (158, "Back"),
    (159, "Forward"),
    (217, "Search"),
    (140, "Calculator"),
    (59, "F1"),
    (60, "F2"),
    (61, "F3"),
    (62, "F4"),
    (63, "F5"),
    (64, "F6"),
    (65, "F7"),
    (66, "F8"),
    (67, "F9"),
    (68, "F10"),
    (87, "F11"),
    (88, "F12"),
    (183, "F13"),
    (184, "F14"),
    (185, "F15"),
    (186, "F16"),
    (187, "F17"),
    (188, "F18"),
    (189, "F19"),
    (190, "F20"),
    (191, "F21"),
    (192, "F22"),
    (193, "F23"),
    (194, "F24"),
    (69, "Num Lock"),
    (82, "Number pad 0"),
    (79, "Number pad 1"),
    (80, "Number pad 2"),
    (81, "Number pad 3"),
    (75, "Number pad 4"),
    (76, "Number pad 5"),
    (77, "Number pad 6"),
    (71, "Number pad 7"),
    (72, "Number pad 8"),
    (73, "Number pad 9"),
    (83, "Number pad ."),
    (78, "Number pad +"),
    (74, "Number pad −"),
    (55, "Number pad *"),
    (98, "Number pad /"),
    (96, "Number pad Enter"),
    (117, "Number pad ="),
    (121, "Number pad ,"),
    (142, "Sleep"),
    (116, "Power"),
    (143, "Wake up"),
    (152, "Lock screen"),
    (155, "Mail"),
    (172, "Browser"),
    (173, "Reload"),
    (161, "Eject"),
    (248, "Microphone off"),
    (247, "Airplane mode"),
    (227, "Display"),
    (228, "Keyboard light on or off"),
    (229, "Keyboard light down"),
    (230, "Keyboard light up"),
    (171, "Media player"),
    (156, "Favorites"),
];

/// What a key is called, if that does not depend on the layout.
pub fn named(key: u32) -> Option<&'static str> {
    NAMED.iter().find(|(k, _)| *k == key).map(|(_, n)| *n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPS: u32 = 58;
    const CTRL: u32 = 29;
    const ESC: u32 = 1;

    #[test]
    fn a_key_acts_as_another_until_it_is_let_go() {
        let mut a = Acting::default();
        let conf = BTreeMap::from([(CAPS, CTRL), (ESC, CAPS), (99, NOTHING)]);
        assert_eq!(a.heard(&conf, CAPS, true), Some(CTRL));
        assert_eq!(a.heard(&conf, 30, true), Some(30), "the others are themselves");
        assert_eq!(a.heard(&conf, 30, false), Some(30));
        // the settings change while it is held
        assert_eq!(a.heard(&BTreeMap::new(), CAPS, false), Some(CTRL), "what was pressed is let go");
        assert_eq!(a.heard(&BTreeMap::new(), CAPS, true), Some(CAPS));
        assert_eq!(a.heard(&conf, CAPS, false), Some(CAPS));
        // no chain: one acts as the other key, not as what that one acts as
        assert_eq!((a.heard(&conf, ESC, true), a.heard(&conf, ESC, false)), (Some(CAPS), Some(CAPS)));
        assert_eq!((a.heard(&conf, 99, true), a.heard(&conf, 99, false)), (None, None));
        assert!(a.down.is_empty());
    }

    #[test]
    fn two_keys_that_are_one_are_held_until_both_are_let_go() {
        let mut a = Acting::default();
        let conf = BTreeMap::from([(CAPS, CTRL)]);
        assert_eq!(a.heard(&conf, CAPS, true), Some(CTRL));
        assert_eq!(a.heard(&conf, CTRL, true), None);
        assert_eq!(a.heard(&conf, CAPS, false), None);
        assert_eq!(a.heard(&conf, CTRL, false), Some(CTRL));
        // one whose release was never heard comes right with the next press
        assert_eq!(a.heard(&conf, CAPS, true), Some(CTRL));
        assert_eq!(a.heard(&conf, CAPS, true), Some(CTRL));
        assert_eq!(a.heard(&conf, CAPS, false), Some(CTRL));
        assert!(a.down.is_empty());
    }

    #[test]
    fn every_name_is_there_once() {
        for (i, (k, n)) in NAMED.iter().enumerate() {
            assert!(KEYS.contains(k) && NAMED[..i].iter().all(|(o, m)| o != k && m != n), "{k} {n}");
        }
    }
}
