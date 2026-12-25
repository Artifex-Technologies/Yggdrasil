//! What a picture says of itself: a small text file beside it with the same name (`himeji.txt` for `himeji.png`), in plain
//! `key = value` lines. Any wallpaper can have one, and none has to: without it a picture is a photo with no name but its file's.
//!
//!   title = Himeji                       the picture's name
//!   place = Himeji, Hyogo Prefecture     the real place it shows
//!   figure = Osakabe                     whose tale it tells
//!   about = The great white keep ...     a sentence or two for a person who asks what they see
//!   maker = Artifex Technologies         who made it
//!   license = MPL-2.0
//!   source = https://example.org         where the facts come from, a line for each
//!   enlarge = whole                      a picture of painter's points: they stay points, however large it is shown
//!   middle = 558                         the column that stays in the middle where a screen is too narrow for all of it
//!   middle_down = 143                    the row, where a screen is too wide
//!   tint = #101b42                       colours that go with it: a ground, one that stands out on it, and a stronger one
//!   accent = #ffc6d6
//!   strong = #f78fb0
//!   day = himeji.day                     the file beside it with which it goes through the day (packages/daylight)
//!
//! The panel, the lock screen, the login screen and Settings all read it here, and `Facts::place` tells each of them which part of
//! the picture a screen shows.

use crate::hold::plain;
use crate::integrations::hex;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// As much as is read of a text file; a longer one is none of ours.
const MOST: u64 = 16 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub title: String,
    pub place: String,
    pub figure: String,
    pub about: String,
    pub maker: String,
    pub license: String,
    pub sources: Vec<String>,
    /// A picture of painter's points, which are never smoothed.
    pub whole: bool,
    /// The column and the row, in the picture's own points, that stay in the middle of the screen where the picture is cut.
    pub middle: Option<u32>,
    pub middle_down: Option<u32>,
    pub tint: Option<[u8; 3]>,
    pub accent: Option<[u8; 3]>,
    pub strong: Option<[u8; 3]>,
    /// The name of its day file, as it stands there; empty for a picture without one. Whoever opens it checks it (`Day::beside`).
    pub day: String,
}

/// Where a picture lies on a screen that it fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// A point of the screen is as wide as `n / q` of one of the picture's.
    pub n: i64,
    pub q: i64,
    /// Where the screen begins in the picture, counted in the 2q-th parts of one of its points.
    pub left: i64,
    pub top: i64,
    /// The picture's points stay points when they are enlarged.
    pub points: bool,
}

impl Place {
    /// The part of the picture that a screen of this size shows: its first column and row, its width and its height, in the
    /// picture's own points.
    pub fn part(&self, (w, h): (usize, usize)) -> [f64; 4] {
        let at = |v: i64| v as f64 / (2 * self.q) as f64;
        [at(self.left), at(self.top), at(2 * self.n * w as i64), at(2 * self.n * h as i64)]
    }

    /// The same part of the picture for who draws it `w` x `h` points large and leaves it to the compositor to enlarge that to
    /// the screen's own `real` points: worked out for those, so that it is what a program sees that draws in them itself.
    pub fn drawn_smaller(self, real: (usize, usize), (w, h): (usize, usize)) -> Place {
        let [rw, rh, w, h] = [real.0, real.1, w, h].map(|v| v.max(1) as i64);
        // (a scale leaves half a point over on one side: the smaller of the two never reaches past the picture)
        let (up, down) = if rw * h <= rh * w { (rw, w) } else { (rh, h) };
        let (n, q) = (self.n * up, self.q * down);
        Place { n, q, left: self.left * down, top: self.top * down, points: self.points && n <= q }
    }
}

impl Facts {
    /// The text file beside a picture. One that is missing, too long, not text or no plain file says nothing.
    pub fn of(picture: &Path) -> Facts {
        // (opening a pipe would wait for somebody to write into it)
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(picture.with_extension("txt"));
        let Some(file) = file.ok().filter(|f| f.metadata().is_ok_and(|m| m.is_file())) else { return Facts::default() };
        let mut text = vec![];
        let read = file.take(MOST + 1).read_to_end(&mut text);
        if read.is_err() || text.len() as u64 > MOST {
            return Facts::default();
        }
        std::str::from_utf8(&text).map(Facts::parse).unwrap_or_default()
    }

    pub fn parse(text: &str) -> Facts {
        let mut f = Facts::default();
        // (some editors begin a file with an invisible mark)
        for line in text.trim_start_matches('\u{feff}').lines() {
            // (a remark is a line whose key nobody knows)
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "title" => f.title = plain(v, 60),
                "place" => f.place = plain(v, 120),
                "figure" => f.figure = plain(v, 120),
                "about" => f.about = plain(v, 600),
                "maker" => f.maker = plain(v, 120),
                "license" => f.license = plain(v, 120),
                "source" => f.sources.extend(Some(plain(v, 300)).filter(|s| !s.is_empty())),
                "enlarge" => f.whole = v.trim() == "whole",
                "middle" => f.middle = v.trim().parse().ok(),
                "middle_down" => f.middle_down = v.trim().parse().ok(),
                "tint" => f.tint = hex(v),
                "accent" => f.accent = hex(v),
                "strong" => f.strong = hex(v),
                "day" => f.day = plain(v, 255),
                _ => {}
            }
        }
        f
    }

    /// Whether the picture lies on a screen in another way than a photo does.
    pub fn laid(&self) -> bool {
        self.whole || self.middle.is_some() || self.middle_down.is_some()
    }

    /// Where a picture of this size lies on a screen: as large as it must be to leave no edge, and cut around its middle. A
    /// picture of points is enlarged by a whole number where that costs no more than an eighth of its height or width.
    pub fn place(&self, picture: (usize, usize), screen: (usize, usize)) -> Place {
        let [pw, ph, w, h] = [picture.0, picture.1, screen.0, screen.1].map(|v| v.max(1) as i64);
        // the side of the picture that just fits: the other one is cut
        let (mut n, mut q) = if w * ph >= h * pw { (pw, w) } else { (ph, h) };
        let points = self.whole && q >= n;
        if points {
            // (at some scales, 1.75 for one, the picture is made one point larger than the screen: that one is never seen)
            let k = ((q + n - 2) / n).max(1);
            if 8 * (n * k - q) <= n * k {
                (n, q) = (1, k);
            }
        }
        let first = |s: i64, d: i64, middle: Option<u32>| {
            // half of what is over, in the 2q-th parts of a point
            let over = (s * q - d * n).max(0);
            middle.map_or(over, |m| ((2 * m as i64 + 1) * q - d * n).clamp(0, 2 * over))
        };
        let (mut left, mut top) = (first(pw, w, self.middle), first(ph, h, self.middle_down));
        if points {
            // from a whole column and row on, so that all points are cut alike
            let whole = |first: i64, s: i64, d: i64| ((first + q) / (2 * q)).min((s * q - d * n) / q) * 2 * q;
            (left, top) = (whole(left, pw, w), whole(top, ph, h));
        }
        Place { n, q, left, top, points }
    }
}

/// What a picture is called where it is named: its title, or its file's name.
pub fn name(picture: &Path) -> String {
    let title = Facts::of(picture).title;
    if title.is_empty() {
        return picture.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A folder of its own that goes with the test.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("ygg-wallfacts-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        /// What the picture `name.png` says when this is what lies beside it.
        fn says(&self, name: &str, text: impl AsRef<[u8]>) -> Facts {
            std::fs::write(self.0.join(format!("{name}.txt")), text).unwrap();
            Facts::of(&self.0.join(format!("{name}.png")))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_text_file_beside_the_picture_is_read() {
        let dir = Dir::new("read");
        let facts = dir.says(
            "himeji",
            "# a remark\ntitle = Himeji\n place=Himeji, Hyogo Prefecture \nfigure = Osakabe\nabout = A castle = a keep.\n\
             maker = Somebody\nlicense = MPL-2.0\nsource = https://a.example/x=1\nsource = https://b.example\nenlarge = whole\n\
             middle = 558\nmiddle_down = 143\ntint = #101b42\naccent = #ffc6d6\nstrong = F78FB0\nday = himeji.day\n",
        );
        assert_eq!(
            facts,
            Facts {
                title: "Himeji".into(),
                place: "Himeji, Hyogo Prefecture".into(),
                figure: "Osakabe".into(),
                about: "A castle = a keep.".into(),
                maker: "Somebody".into(),
                license: "MPL-2.0".into(),
                sources: vec!["https://a.example/x=1".into(), "https://b.example".into()],
                whole: true,
                middle: Some(558),
                middle_down: Some(143),
                tint: Some([0x10, 0x1b, 0x42]),
                accent: Some([0xff, 0xc6, 0xd6]),
                strong: Some([0xf7, 0x8f, 0xb0]),
                day: "himeji.day".into(),
            }
        );
        // its name is the title, for the picture whatever kind of file it is; with none it is the file's name
        assert_eq!(name(&dir.0.join("himeji.png")), "Himeji");
        assert_eq!(name(&dir.0.join("himeji.jpg")), "Himeji");
        assert_eq!(name(&dir.0.join("my.walk.png")), "my.walk");
        dir.says("my.walk", "about = no title here\ntitle =   \n");
        assert_eq!(name(&dir.0.join("my.walk.png")), "my.walk");
    }

    #[test]
    fn odd_lines_are_left_out_and_the_rest_counts() {
        let facts = Facts::parse(
            "title\nTITLE = loud\nnight = himeji.day\ntitle = One\ntitle = T\u{1b}[31mwo\u{202e}\u{7}\nmiddle = -4\nmiddle_down = 1e3\n\
             enlarge = half\ntint = red\naccent = #12345\nstrong = #1234567\nsource =\n#maker = nobody\r\nplace = A\ttown\r\n= x\n",
        );
        assert_eq!(facts, Facts { title: "T [31mwo".into(), place: "A town".into(), ..Facts::default() }, "the last one of two counts");
        assert_eq!(Facts::parse("\u{feff}title = Marked").title, "Marked");
        // no page of a novel where a line is shown
        let long = Facts::parse(&format!("title = {0}\nabout = {0}", "word ".repeat(900)));
        assert_eq!((long.title.chars().count(), long.about.chars().count()), (60, 600));
    }

    #[test]
    fn a_file_that_is_none_of_ours_says_nothing() {
        let dir = Dir::new("odd");
        let said = |name: &str| Facts::of(&dir.0.join(format!("{name}.png")));
        assert_eq!(dir.says("fine", "title = Fine").title, "Fine", "(the others are read the same way)");
        assert_eq!(said("missing"), Facts::default());
        // as much as may be read, and one byte more
        let filled = |n: usize| format!("title = Long\n#{}", "x".repeat(n - 14));
        assert_eq!(dir.says("full", filled(16384)).title, "Long");
        assert_eq!(dir.says("long", filled(16385)), Facts::default());
        assert_eq!(dir.says("binary", b"title = Bin\xff\xfe\x00\nmaker = x"), Facts::default());
        assert_eq!(dir.says("empty", ""), Facts::default());
        std::fs::create_dir(dir.0.join("folder.txt")).unwrap();
        assert_eq!(said("folder"), Facts::default());
        // a link to a pipe nobody writes into: whoever waits for it waits for ever
        let pipe = std::ffi::CString::new(dir.0.join("pipe").to_str().unwrap()).unwrap();
        // SAFETY: a path that ends in a zero
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        std::os::unix::fs::symlink(dir.0.join("pipe"), dir.0.join("piped.txt")).unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        let picture = dir.0.join("piped.png");
        std::thread::spawn(move || drop(tell.send(Facts::of(&picture))));
        assert_eq!(told.recv_timeout(std::time::Duration::from_secs(60)), Ok(Facts::default()));
        // and what somebody wrote into one is no text file either
        let _reader = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(dir.0.join("pipe")).unwrap();
        std::fs::write(dir.0.join("pipe"), "title = Pipe").unwrap();
        assert_eq!(said("piped"), Facts::default());
        std::os::unix::fs::symlink("/dev/zero", dir.0.join("zero.txt")).unwrap();
        assert_eq!(said("zero"), Facts::default());
        // a link to a text file is one
        std::os::unix::fs::symlink(dir.0.join("fine.txt"), dir.0.join("linked.txt")).unwrap();
        assert_eq!(said("linked").title, "Fine");
    }

    const PAINTED: (usize, usize) = (860, 360);
    /// From 800 x 600 to 8K, very wide ones, upright ones, and what a scale of 1.25 leaves.
    const SCREENS: [(usize, usize); 30] = [
        (800, 600),
        (1024, 768),
        (1280, 720),
        (1280, 800),
        (1366, 768),
        (1440, 900),
        (1600, 900),
        (1680, 1050),
        (1920, 1080),
        (1920, 1200),
        (2256, 1504),
        (2560, 1080),
        (2560, 1440),
        (2560, 1600),
        (2880, 1800),
        (3440, 1440),
        (3840, 1080),
        (3840, 1600),
        (3840, 2160),
        (5120, 1440),
        (5120, 2160),
        (7680, 2160),
        (7680, 4320),
        (600, 800),
        (750, 1334),
        (1080, 1920),
        (1200, 1920),
        (1440, 3440),
        (2160, 3840),
        (1537, 961),
    ];

    fn painted(middle: u32, middle_down: u32) -> Facts {
        Facts { whole: true, middle: Some(middle), middle_down: Some(middle_down), ..Facts::default() }
    }

    #[test]
    fn a_screen_shows_the_picture_around_its_middle_and_nothing_beside_it() {
        for size in [PAINTED, (90, 700), (7, 3), (1, 1), (4000, 3000)] {
            for (middle, down) in [(0, 0), (558, 143), (859, 359), (u32::MAX, u32::MAX)] {
                for facts in [painted(middle, down), Facts { whole: false, ..painted(middle, down) }] {
                    for screen in SCREENS {
                        let place = facts.place(size, screen);
                        let [x, y, w, h] = place.part(screen);
                        let what = format!("{size:?} on {screen:?} around {middle}, {down}: {place:?}");
                        for (at, wide, all, middle) in [(x, w, size.0, middle), (y, h, size.1, down)] {
                            let all = all as f64;
                            // (a point of the screen may be there twice at the end)
                            let one = place.n as f64 / place.q as f64;
                            assert!(at >= 0.0 && at + wide <= all + if place.points { one } else { 0.0 } + 1e-9, "{what}");
                            // the middle of that column in the middle of the screen, as near as whole points and the edges let it
                            let wish = (middle as f64 + 0.5 - wide / 2.0).clamp(0.0, (all - wide).max(0.0));
                            assert!((at - wish).abs() <= 1.0, "{what}: begins at {at}, not {wish}");
                        }
                        // no point of the screen is wider than it is high, and one side of a photo is there as a whole
                        assert!(facts.whole || (w - size.0 as f64).abs() < 1e-9 || (h - size.1 as f64).abs() < 1e-9, "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_picture_of_points_is_enlarged_by_a_whole_number_where_that_costs_little() {
        let facts = painted(558, 143);
        let whole = |k: i64| (1, k);
        for (screen, scale) in [
            ((3440, 1440), whole(4)),
            ((1920, 1080), whole(3)),
            ((2560, 1440), whole(4)),
            ((2560, 1080), whole(3)),
            ((2560, 1600), whole(5)),
            ((3840, 2160), whole(6)),
            ((7680, 4320), whole(12)),
            ((5120, 1440), whole(6)),
            ((1080, 1920), whole(6)),
            ((860, 360), whole(1)),
            // one point larger than the screen, as a scale of 1.75 leaves it
            ((2881, 1801), whole(5)),
            ((3441, 1440), whole(4)),
            ((5121, 2881), whole(8)),
            // an eighth lost, and no more than that
            ((1000, 630), whole(2)),
            ((1000, 629), (360, 629)),
            // too much would be lost: as large as it must be, and no larger
            ((1366, 768), (360, 768)),
            ((1920, 1200), (360, 1200)),
            ((1600, 900), (360, 900)),
            ((1200, 750), (360, 750)),
            ((600, 200), (860, 600)),
        ] {
            let place = facts.place(PAINTED, screen);
            assert_eq!((place.n, place.q), scale, "{screen:?}");
            assert_eq!(place.points, place.q >= place.n, "{screen:?}");
        }
        for screen in SCREENS {
            let place = facts.place(PAINTED, screen);
            let must = f64::max(screen.0 as f64 / 860.0, screen.1 as f64 / 360.0);
            let scale = place.q as f64 / place.n as f64;
            assert!(scale >= must - 1e-9 && scale * 7.0 / 8.0 <= must + 1e-9, "{screen:?}: {scale} where {must} would do");
            // the first column and row are whole ones, so that all points are cut alike
            assert_eq!((place.left % (2 * place.q), place.top % (2 * place.q)), (0, 0), "{screen:?}");
        }
        // cut where the middle says: 640 of its 860 columns
        assert_eq!(facts.place(PAINTED, (1920, 1080)).part((1920, 1080)), [220.0, 0.0, 640.0, 360.0]);
        assert_eq!(facts.place(PAINTED, (1080, 1920)).part((1080, 1920)), [469.0, 0.0, 180.0, 320.0]);
    }

    #[test]
    fn a_picture_without_facts_lies_as_it_always_did() {
        for screen in SCREENS {
            for size in [PAINTED, (4000, 3000), (861, 361)] {
                let place = Facts::parse("title = A photo").place(size, screen);
                let [x, y, w, h] = place.part(screen);
                assert!(!place.points);
                for (at, wide, all) in [(x, w, size.0), (y, h, size.1)] {
                    assert!(
                        (2.0 * at + wide - all as f64).abs() < 1e-9,
                        "{size:?} on {screen:?}: as much is cut on the left as on the right"
                    );
                }
            }
        }
    }
}
