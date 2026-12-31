//! A guest of Limbo's in the lists of windows (YGG-747). The compositor gives every window of a guest the app id
//! `guest/NAME/COLOUR` in place of the one its program chose, so that the dock, the taskbar and the switcher show the guest, and
//! no program in it can put its window under an app of this computer. No other program's app id begins that way there.

/// How such an app id begins.
pub const BEGINS: &str = "guest/";

/// The colours a guest can have, by the words Limbo uses.
pub const COLOURS: [(&str, [u8; 3]); 8] = [
    ("blue", [61, 132, 245]),
    ("teal", [38, 162, 158]),
    ("green", [52, 168, 83]),
    ("yellow", [230, 176, 30]),
    ("orange", [240, 120, 40]),
    ("red", [224, 60, 70]),
    ("pink", [220, 90, 160]),
    ("purple", [124, 84, 214]),
];
/// The colour of a guest whose own is not known here (a Limbo newer than this).
pub const GREY: [u8; 3] = [140, 140, 150];

/// The colour a word stands for.
pub fn colour(word: &str) -> [u8; 3] {
    COLOURS.iter().find(|(w, _)| *w == word).map_or(GREY, |(_, c)| *c)
}

/// The app id of the windows of the guest `name`.
pub fn app_id(name: &str, colour: [u8; 3]) -> String {
    let word = COLOURS.iter().find(|(_, c)| *c == colour).map_or("grey", |(w, _)| w);
    format!("{BEGINS}{name}/{word}")
}

/// The name and the colour of the guest that a window's app id stands for; None: a program of this computer.
pub fn of(app_id: &str) -> Option<(&str, [u8; 3])> {
    let (name, word) = app_id.strip_prefix(BEGINS)?.rsplit_once('/')?;
    (!name.is_empty()).then(|| (name, colour(word)))
}

/// The picture that stands for a guest: a small window in its frame, the guest's first letter in it. This is where the inside
/// begins, in parts of the picture's side: from the left, the right and the bottom, and from the top.
pub const INSIDE: (f32, f32) = (0.1, 0.24);
/// The inside, and the letter on it.
pub const GROUND: [u8; 3] = [24, 22, 32];
pub const LETTER: [u8; 3] = [244, 242, 250];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guests_app_id_is_read_as_it_was_written() {
        for (word, c) in COLOURS {
            assert_eq!(of(&app_id("lab", c)), Some(("lab", c)), "{word}");
        }
        assert_eq!(app_id("lab", GREY), "guest/lab/grey");
        assert_eq!(of("guest/a Limbo guest/grey"), Some(("a Limbo guest", GREY)));
        for own in ["", "code", "guest", "guest/", "guest/lab", "guest//red", "org.guest/lab/red"] {
            assert_eq!(of(own), None, "{own}");
        }
    }

    #[test]
    fn the_letter_is_read_on_its_ground() {
        assert!(crate::contrast::ratio(LETTER, GROUND) >= 7.0);
    }
}
