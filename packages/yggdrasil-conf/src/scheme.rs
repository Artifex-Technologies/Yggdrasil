//! The colour schemes (YGG-603): the grounds, texts and signs of the panel, the lock screen and the apps, each for the dark and the
//! light style. The chosen one is `scheme = ID` in appearance.conf, "yggdrasil" without that line. An accent that somebody chose goes
//! before a scheme's own, and high contrast before every scheme. The three from old Japan take their names and most of their colours
//! from the traditional ones; what lies between those (hover, lines, the darker grounds) is mixed from them.

pub type Rgb = [u8; 3];

/// One look: plain numbers, so that every program reads the same table, whatever it draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colours {
    /// A window's ground, the ground of a list at its side, and of the strip with tabs.
    pub page: Rgb,
    pub side: Rgb,
    pub strip: Rgb,
    /// Fields, cards and menus, which lie over the page.
    pub field: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    /// The scheme's own accent; none: the operating system's.
    pub accent: Option<Rgb>,
    /// The row or button under the pointer, and every second row.
    pub hover: Rgb,
    pub row_alt: Rgb,
    pub folder: Rgb,
    pub file: Rgb,
    pub drive: Rgb,
    pub green: Rgb,
    pub amber: Rgb,
    pub red: Rgb,
    /// What is picked on a map or a chart, set apart from the accent; none: the operating system's.
    pub highlight: Option<Rgb>,
}

pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    /// What it is, under its name in Settings.
    pub about: &'static str,
    /// For the dark style, and for the light one.
    looks: [Colours; 2],
}

impl Scheme {
    pub fn colours(&self, dark: bool) -> &Colours {
        &self.looks[usize::from(!dark)]
    }

    /// Whether these are the usual colours. A program can have more of its own beside them.
    pub fn is_usual(&self) -> bool {
        std::ptr::eq(self, &SCHEMES[0])
    }
}

/// `share` of `over` laid over `under`.
pub fn mix(under: Rgb, over: Rgb, share: f32) -> Rgb {
    [0, 1, 2].map(|i| (f32::from(under[i]) + (f32::from(over[i]) - f32::from(under[i])) * share).round() as u8)
}

/// The scheme of this name; the first one for a name that is none.
pub fn of(id: &str) -> &'static Scheme {
    SCHEMES.iter().find(|s| s.id == id).unwrap_or(&SCHEMES[0])
}

#[rustfmt::skip]
pub static SCHEMES: [Scheme; 4] = [
    Scheme {
        id: "yggdrasil",
        name: "Yggdrasil",
        about: "The usual colors",
        looks: [
            Colours {
                page: [16, 17, 22],
                side: [14, 15, 20],
                strip: [11, 12, 16],
                field: [24, 25, 32],
                border: [38, 40, 52],
                text: [232, 233, 238],
                dim: [140, 143, 157],
                accent: None,
                hover: [32, 34, 44],
                row_alt: [19, 20, 26],
                folder: [240, 196, 64],
                file: [190, 194, 206],
                drive: [176, 180, 194],
                green: [58, 158, 94],
                amber: [201, 146, 58],
                red: [232, 92, 106],
                highlight: None,
            },
            Colours {
                page: [250, 250, 252],
                side: [243, 243, 247],
                strip: [232, 232, 238],
                field: [255, 255, 255],
                border: [214, 214, 224],
                text: [28, 29, 36],
                dim: [100, 103, 118],
                accent: None,
                hover: [232, 232, 240],
                row_alt: [244, 244, 248],
                folder: [232, 178, 40],
                file: [120, 126, 142],
                drive: [110, 116, 132],
                green: [35, 118, 64],
                amber: [150, 90, 0],
                red: [190, 50, 60],
                highlight: None,
            },
        ],
    },
    Scheme {
        id: "aizome",
        name: "Aizome",
        about: "Indigo and unbleached cloth",
        looks: [
            Colours {
                page: [8, 19, 44],
                side: [7, 17, 39],
                strip: [6, 13, 31],
                field: [15, 35, 80],
                border: [46, 63, 101],
                text: [251, 250, 245],
                dim: [175, 175, 176],
                accent: Some([0, 163, 175]),
                hover: [32, 50, 92],
                row_alt: [10, 25, 57],
                folder: [240, 196, 64],
                file: [198, 199, 201],
                drive: [183, 185, 189],
                green: [58, 158, 94],
                amber: [201, 146, 58],
                red: [202, 115, 123],
                highlight: Some([235, 97, 1]),
            },
            Colours {
                page: [251, 250, 245],
                side: [244, 244, 240],
                strip: [232, 233, 232],
                field: [255, 255, 255],
                border: [213, 216, 219],
                text: [15, 35, 80],
                dim: [39, 74, 120],
                accent: Some([22, 94, 131]),
                hover: [232, 233, 232],
                row_alt: [245, 245, 241],
                folder: [232, 178, 40],
                file: [109, 121, 146],
                drive: [100, 112, 139],
                green: [39, 119, 68],
                amber: [150, 90, 0],
                red: [190, 50, 60],
                highlight: Some([183, 40, 46]),
            },
        ],
    },
    Scheme {
        id: "urushi",
        name: "Shu-urushi",
        about: "Vermilion lacquer and ink",
        looks: [
            Colours {
                page: [13, 0, 21],
                side: [11, 0, 18],
                strip: [9, 0, 15],
                field: [31, 18, 34],
                border: [59, 47, 61],
                text: [243, 243, 242],
                dim: [175, 175, 176],
                accent: Some([235, 97, 1]),
                hover: [46, 34, 49],
                row_alt: [19, 6, 26],
                folder: [240, 196, 64],
                file: [192, 190, 193],
                drive: [179, 175, 180],
                green: [58, 158, 94],
                amber: [201, 146, 58],
                red: [196, 99, 108],
                highlight: Some([230, 180, 34]),
            },
            Colours {
                page: [243, 243, 242],
                side: [237, 236, 235],
                strip: [226, 226, 223],
                field: [255, 255, 252],
                border: [210, 208, 205],
                text: [36, 26, 8],
                dim: [89, 88, 87],
                accent: Some([143, 46, 20]),
                hover: [226, 226, 223],
                row_alt: [238, 238, 236],
                folder: [232, 178, 40],
                file: [119, 113, 102],
                drive: [111, 104, 92],
                green: [37, 112, 64],
                amber: [142, 86, 0],
                red: [185, 49, 58],
                highlight: Some([25, 47, 96]),
            },
        ],
    },
    Scheme {
        id: "momiji",
        name: "Momiji",
        about: "Maple leaves and blue hills",
        looks: [
            Colours {
                page: [23, 17, 5],
                side: [20, 15, 4],
                strip: [16, 12, 4],
                field: [36, 26, 8],
                border: [64, 54, 34],
                text: [255, 241, 207],
                dim: [163, 163, 162],
                accent: Some([237, 109, 61]),
                hover: [51, 41, 22],
                row_alt: [28, 20, 6],
                folder: [240, 196, 64],
                file: [204, 192, 163],
                drive: [190, 178, 150],
                green: [58, 158, 94],
                amber: [201, 146, 58],
                red: [197, 103, 112],
                highlight: Some([132, 145, 195]),
            },
            Colours {
                page: [248, 244, 230],
                side: [242, 237, 223],
                strip: [231, 227, 212],
                field: [255, 255, 252],
                border: [214, 209, 194],
                text: [36, 26, 8],
                dim: [111, 81, 76],
                accent: Some([183, 40, 46]),
                hover: [231, 227, 212],
                row_alt: [243, 239, 224],
                folder: [232, 178, 40],
                file: [121, 113, 97],
                drive: [112, 104, 88],
                green: [37, 112, 64],
                amber: [146, 88, 0],
                red: [185, 49, 58],
                highlight: Some([25, 47, 96]),
            },
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contrast::{ratio, text_on, LINES, STATUS};

    /// Every pair that is drawn, in both styles.
    #[test]
    fn what_is_written_reads_in_every_scheme() {
        for s in &SCHEMES {
            for dark in [true, false] {
                let c = s.colours(dark);
                let least = |what: &str, fore: Rgb, grounds: &[Rgb], level: f32| {
                    for g in grounds {
                        let r = ratio(fore, *g);
                        assert!(r >= level, "{}, dark {dark}: {what} {fore:?} on {g:?} is {r:.2}:1", s.id);
                    }
                };
                let grounds = [c.page, c.side, c.strip, c.field, c.row_alt, c.hover];
                least("text", c.text, &grounds, 7.0);
                least("dim text", c.dim, &grounds, 4.5);
                // (the usual ones have the branding's)
                for (what, own) in [("the accent", c.accent), ("the highlight", c.highlight)] {
                    assert_eq!(own.is_none(), s.is_usual());
                    own.into_iter().for_each(|own| least(what, own, &grounds, LINES));
                }
                least("a file's sign", c.file, &grounds, LINES);
                least("amber words", c.amber, &grounds, STATUS);
                least("green", c.green, &grounds, LINES);
                least("words on red", text_on(c.red), &[c.red], STATUS);
                // (red words stand on every ground but the one under the pointer)
                least("red words", c.red, &grounds[..5], STATUS);
            }
        }
    }

    #[test]
    fn a_name_that_is_none_gives_the_usual_colours() {
        assert_eq!((of("aizome").name, of("no-such-scheme").id, of("").id), ("Aizome", "yggdrasil", "yggdrasil"));
        for (i, s) in SCHEMES.iter().enumerate() {
            assert!(SCHEMES[..i].iter().all(|o| o.id != s.id && o.name != s.name), "{} is there twice", s.id);
        }
        // light and dark are what they are called
        assert!(SCHEMES.iter().all(|s| ratio(s.colours(true).page, [255; 3]) > 15.0 && ratio(s.colours(false).page, [0; 3]) > 15.0));
    }
}
