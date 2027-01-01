//! The lock screen's design: the ones there are (yggdrasil-lock draws them, Settings > Appearance > Lock screen shows them), and the
//! chosen one in ~/.config/yggdrasil/lock.conf (`design = split`).

/// A design: its name in lock.conf, its name in Settings, and what it looks like.
pub struct Design {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
}

/// All of them, in the order Settings shows them.
pub const DESIGNS: [Design; 7] = [
    Design {
        id: "characters",
        name: "Falling characters",
        about: "Characters fall in the accent color around the logo, the clock, and the password field",
    },
    Design { id: "doors", name: "Paper doors", about: "Paper doors stand open to the wallpaper, and slide away when you sign in" },
    Design { id: "split", name: "Split", about: "Wallpaper on the left, a frosted sign-in panel on the right" },
    Design { id: "classic", name: "Classic", about: "Clock and password field, centered on a dark background" },
    Design { id: "mist", name: "Mist", about: "Blurred wallpaper, with the clock at the top and the sign-in at the bottom" },
    Design { id: "zen", name: "Zen", about: "The wallpaper, a small clock, and a simple password field" },
    Design { id: "poster", name: "Poster", about: "A huge stacked clock, with the password field tucked in the corner" },
];

/// The one that is drawn when none is chosen, or none of these.
pub const DEFAULT: &str = "split";

fn path() -> std::path::PathBuf {
    crate::dirs::config().join("lock.conf")
}

/// The name in lock.conf of the design that is drawn.
pub fn chosen() -> &'static str {
    chosen_in(&crate::conffile::text(&path()))
}

fn chosen_in(text: &str) -> &'static str {
    let named = text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == "design").and_then(|(_, v)| of(v));
    named.map_or(DEFAULT, |d| d.id)
}

/// The design of this name, in capitals or not.
pub fn of(name: &str) -> Option<&'static Design> {
    DESIGNS.iter().find(|d| d.id.eq_ignore_ascii_case(name.trim()))
}

const HEAD: &str = "# Which lock screen design yggdrasil-lock draws (set in Settings > Appearance > Lock screen)";

pub fn choose(id: &str) -> std::io::Result<()> {
    crate::conffile::change(&path(), |old| with(old, id))
}

fn with(old: &[u8], id: &str) -> Vec<u8> {
    crate::conffile::set(old, HEAD, &[("design", id.into())], |k| k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_design_is_one_that_there_is() {
        for (text, id) in [
            ("", DEFAULT),
            ("# a word\ndesign = zen\n", "zen"),
            ("design=Characters", "characters"),
            ("other = zen\ndesign = no-such-design\n", DEFAULT),
            ("designer = zen\ndark = poster\ndesign = doors\n", "doors"),
        ] {
            assert_eq!(chosen_in(text), id, "{text}");
        }
        assert!(of(DEFAULT).is_some());
        for d in &DESIGNS {
            let old = "# mine\ndesign = no-such-design\nblur = 4\n";
            let new = String::from_utf8(with(old.as_bytes(), d.id)).unwrap();
            assert_eq!(chosen_in(&new), d.id, "chosen in Settings");
            assert_eq!(new, old.replace("no-such-design", d.id), "all else in the file stays");
        }
    }
}
