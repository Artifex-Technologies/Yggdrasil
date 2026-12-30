//! The wallpaper of the lock screen in its light (packages/daylight): that of the moment or the one chosen for it, as on the desktop.
//! It is read on a thread that starts before anything else, while the fonts are looked for, so a day costs the lock no time. While
//! a screen is lit the light goes on, made on a thread again; the lock screen answers meanwhile, whatever is wrong with the file.

use crate::design;
use crate::wall::Wall;
use std::path::{Path, PathBuf};
use tiny_skia::Pixmap;
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_conf::wallpapers::Settings;
use yggdrasil_daylight::{Day, Moment, View};

/// The picture in the light of a moment.
pub struct Lit {
    pub path: PathBuf,
    pub wall: Wall,
    made: Moment,
    /// When it looks different; None: never.
    again: Option<i64>,
}

/// The picture filling a screen, and its blurred copy when a design shows that (made when it is first needed).
pub type Pictures = (Pixmap, Option<Pixmap>);

/// The wallpaper in another light, with the pictures for each screen there is; None: it is gone.
pub type Renewed = Option<Box<(Lit, Vec<([u32; 4], Pictures)>)>>;

impl Lit {
    pub fn load(path: PathBuf) -> Option<Lit> {
        let (made, facts) = (Moment::now(), Facts::of(&path));
        if !facts.day.is_empty() {
            match Day::beside(&path, &facts.day) {
                Ok(day) => {
                    let (look, again) = day.lit(Settings::load().light(&path), &made);
                    let (w, h) = day.size();
                    let mut picture = Pixmap::new(w as u32, h as u32)?;
                    day.paint(&look, &View::new(1, 0, 0, w, h), picture.data_mut()).ok()?;
                    // (it gives blue first, as a screen's memory has it)
                    picture.data_mut().as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
                    return Some(Lit { path, wall: Wall { picture, facts }, made, again });
                }
                Err(why) => eprintln!("yggdrasil-lock: {} does not go through the day: {}: {why}", path.display(), facts.day),
            }
        }
        Some(Lit { wall: Wall::load(&path)?, path, made, again: None })
    }

    /// Whether it looks different by now. (Where the computer is, is looked up once a minute.)
    pub fn is_past(&self, looked: &mut i64) -> bool {
        let Some(again) = self.again else { return false };
        let minute = Moment::clock().div_euclid(60);
        std::mem::replace(looked, minute) != minute && self.made.is_past(again, &Moment::now())
    }
}

/// The picture filling a screen; `soft`: with its blurred copy.
pub fn make(wall: &Wall, key: [u32; 4], soft: bool) -> Option<Pictures> {
    let picture = wall.cover(key[0], key[1], (key[2], key[3]))?;
    let blurred = if soft { Some(design::blur(&picture)?) } else { None };
    Some((picture, blurred))
}

/// The light of now for these screens. (One whose text file no longer names a day is as good as gone: a package may be just
/// replacing it. It keeps its light and is looked at again in a minute.)
pub fn renew(path: &Path, keys: Vec<[u32; 4]>, soft: bool) -> Renewed {
    let lit = Lit::load(path.into()).filter(|lit| !lit.wall.facts.day.is_empty())?;
    let made = keys.into_iter().filter_map(|key| Some((key, make(&lit.wall, key, soft)?))).collect();
    Some(Box::new((lit, made)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yggdrasil_daylight::sky::Place;

    /// The castle at noon and by night, 24 October 2026 in Athens.
    #[test]
    fn the_words_read_over_a_day() {
        let Some(fonts) = crate::draw::Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../wallpapers/himeji.png");
        let day = Day::beside(&path, "himeji.day").unwrap();
        let (w, h) = day.size();
        for (what, time) in [("noon", 1792832400), ("half past ten in the evening", 1792870200)] {
            let look = day.look(time, Place::new(37.98, 23.73).unwrap(), 3.0);
            let mut picture = Pixmap::new(w as u32, h as u32).unwrap();
            day.paint(&look, &View::new(1, 0, 0, w, h), picture.data_mut()).unwrap();
            picture.data_mut().as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
            let wall = Wall { picture, facts: Facts::of(&path) }.cover(1280, 720, (1280, 720)).unwrap();
            crate::readable::tests::everything_reads(&fonts, &wall, what);
        }
    }
}
