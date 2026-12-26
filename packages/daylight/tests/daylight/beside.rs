//! The day file beside a picture, and the picture of a day laid on a screen.

use crate::files::{pack, Draft, SMALL};
use std::path::{Path, PathBuf};
use yggdrasil_conf::scaler::{self, Picture};
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_conf::wallpapers::Light;
use yggdrasil_daylight::{sky::Place, Day, Moment, Phase, View};

/// A folder of its own that goes with the test.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("ygg-beside-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    /// A picture of this size.
    fn picture(&self, name: &str, (w, h): (u32, u32)) -> PathBuf {
        let path = self.0.join(name);
        let mut png = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
        png.set_color(png::ColorType::Grayscale);
        png.write_header().unwrap().write_image_data(&vec![90; (w * h) as usize]).unwrap();
        path
    }

    fn holds(&self, name: &str, bytes: impl AsRef<[u8]>) {
        std::fs::write(self.0.join(name), bytes).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[track_caller]
fn refused(picture: &Path, name: &str, why: &str) {
    let said = Day::beside(picture, name).err().unwrap_or_else(|| panic!("{name} was read"));
    assert!(said.contains(why), "{name}: {said}");
}

#[test]
fn a_day_is_read_from_beside_its_picture_only() {
    let dir = Dir::new("only");
    let picture = dir.picture("town.png", (64, 40));
    dir.holds("town.day", SMALL);
    assert_eq!(Day::beside(&picture, "town.day").unwrap().size(), (64, 40));
    // a picture that is itself a link has its day beside the link, as its text file
    std::os::unix::fs::symlink(&picture, dir.0.join("linked.png")).unwrap();
    assert!(Day::beside(&dir.0.join("linked.png"), "town.day").is_ok());

    std::fs::create_dir(dir.0.join("sub")).unwrap();
    dir.holds("sub/town.day", SMALL);
    let full = dir.0.join("town.day");
    for path in ["sub/town.day", "./town.day", "town.day/", "..", ".", "", "../town.day", full.to_str().unwrap()] {
        refused(&picture, path, "it is no plain file name");
    }
    refused(&picture, "gone.day", "No such file");
    refused(&picture, "sub", "it is not a file");
    std::os::unix::fs::symlink(&full, dir.0.join("link.day")).unwrap();
    refused(&picture, "link.day", "it is a link");
    let pipe = std::ffi::CString::new(dir.0.join("pipe.day").to_str().unwrap()).unwrap();
    // SAFETY: a path that ends in a zero
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let (tell, told) = std::sync::mpsc::channel();
    let from = picture.clone();
    std::thread::spawn(move || drop(tell.send(Day::beside(&from, "pipe.day").err())));
    let said = told.recv_timeout(std::time::Duration::from_secs(60)).expect("nobody waits for a pipe");
    assert_eq!(said.as_deref(), Some("it is not a file"));
}

#[test]
fn a_day_that_does_not_fit_its_picture_is_refused() {
    let dir = Dir::new("fit");
    let picture = dir.picture("town.png", (64, 40));
    dir.holds("other.day", pack(&Draft::new().raw()));
    refused(&picture, "other.day", "it has 16 x 10 points, and the picture 64 x 40");
    dir.holds("half.day", &SMALL[..SMALL.len() / 2]);
    refused(&picture, "half.day", "it ends too early");
    dir.holds("town.day", SMALL);
    dir.holds("text.png", "no picture");
    refused(&dir.0.join("text.png"), "town.day", "its picture is no PNG");
    refused(&dir.0.join("gone.png"), "town.day", "its picture is no PNG");
    let huge = std::fs::File::create(dir.0.join("huge.day")).unwrap();
    huge.set_len(1 << 40).unwrap();
    refused(&picture, "huge.day", "it has more than 32 MB");
}

#[test]
fn the_days_of_the_package_belong_to_their_pictures() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../wallpapers");
    let mut days = 0;
    for picture in yggdrasil_conf::wallpapers::pictures_in(&folder) {
        let name = Facts::of(&picture).day;
        if !name.is_empty() {
            assert_eq!(Day::beside(&picture, &name).map(|d| d.size()), Ok((860, 360)), "{name}");
            days += 1;
        }
    }
    assert!(days >= 12, "{days} pictures have a day");
}

#[test]
fn it_lies_on_every_screen_as_the_still_picture_does() {
    let day = Day::read(SMALL).unwrap();
    let look = day.still(Phase::Sunset);
    let mut drawn = vec![0; 64 * 40 * 4];
    day.paint(&look, &View::new(1, 0, 0, 64, 40), &mut drawn).unwrap();
    let data: Vec<u8> = drawn.as_chunks::<4>().0.iter().flat_map(|[b, g, r, _]| [*r, *g, *b]).collect();
    let still = Picture { w: 64, h: 40, alpha: false, data };
    // whole numbers, the point more that some scales leave, large steps in between, smaller than it is, and a photo's way
    for (w, h) in [(64, 40), (128, 80), (192, 100), (129, 81), (100, 71), (90, 20), (40, 200), (33, 21), (7, 90)] {
        for facts in ["enlarge = whole", "enlarge = whole\nmiddle = 50\nmiddle_down = 3", ""] {
            let place = Facts::parse(facts).place((64, 40), (w, h));
            let (mut wanted, mut is) = (vec![0; w * h * 4], vec![0; w * h * 4]);
            assert!(scaler::cover(&still, &place, &mut wanted, w, h, || false));
            assert!(day.cover(&look, &place, &mut is, w, h, || false));
            assert!(is == wanted, "{w} x {h} with {facts:?}: {place:?}");
        }
    }
    // nobody wants it any more
    let place = Facts::default().place((64, 40), (100, 71));
    assert!(!day.cover(&look, &place, &mut vec![0; 100 * 71 * 4], 100, 71, || true));
}

#[test]
fn a_picture_is_out_of_date_by_the_clock_and_by_the_place() {
    let place = |lat, lon| Place::new(lat, lon).unwrap();
    // three in the morning in Athens
    let made = Moment { time: crate::unix(2026, 10, 24, 3, 0), place: place(37.98, 23.73), hours: 3.0 };
    let again = made.time + 180;
    let at = |time| Moment { time, ..made };
    for (now, wanted) in [
        (made, false),
        (at(again - 1), false),
        (at(again), true),
        // the computer slept
        (at(made.time + 9 * 3600), true),
        // the clock was set back
        (at(made.time - 1), true),
        (Moment { hours: 2.0, ..made }, true),
        (Moment { place: place(33.45, -112.07), ..made }, true),
    ] {
        assert_eq!(made.is_past(again, &now), wanted, "{now:?}");
    }
}

#[test]
fn the_light_is_the_one_that_was_chosen() {
    let day = Day::read(SMALL).unwrap();
    let drawn = |look: &yggdrasil_daylight::Look| {
        let mut out = vec![0; 64 * 40 * 4];
        day.paint(look, &View::new(1, 0, 0, 64, 40), &mut out).unwrap();
        out
    };
    let at = Moment { time: crate::unix(2026, 10, 24, 3, 0), place: Place::new(37.98, 23.73).unwrap(), hours: 3.0 };
    let (look, again) = day.lit(Light::Follows, &at);
    assert!(drawn(&look) == drawn(&day.look(at.time, at.place, at.hours)));
    assert_eq!(again, Some(day.next(at.time, at.place, at.hours)));
    let phases = [(Light::Sunrise, Phase::Sunrise), (Light::Day, Phase::Day), (Light::Sunset, Phase::Sunset), (Light::Night, Phase::Night)];
    for (light, phase) in phases {
        let (look, again) = day.lit(light, &at);
        assert!(drawn(&look) == drawn(&day.still(phase)), "{light:?}");
        assert_eq!(again, None, "{light:?} stays");
    }
}

#[test]
fn now_is_the_computers_own_clock() {
    let clock = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let (before, now, after) = (clock(), Moment::now(), clock());
    assert!((before..=after).contains(&now.time) && now.hours.abs() <= 14.0, "{now:?}");
}
