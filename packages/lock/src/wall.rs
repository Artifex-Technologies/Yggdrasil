//! The wallpaper behind the lock screen and the login screen: the picture, and what its text file says of how it lies on a screen
//! (yggdrasil_conf::wallfacts), so that both show the part of it that the desktop shows, enlarged in the same way.

use crate::design;
use std::path::Path;
use tiny_skia::Pixmap;
use yggdrasil_conf::scaler::{self, Picture};
use yggdrasil_conf::wallfacts::Facts;

pub struct Wall {
    pub picture: Pixmap,
    pub facts: Facts,
}

impl Wall {
    pub fn load(path: &Path) -> Option<Wall> {
        Some(Wall { picture: design::load_picture(path)?, facts: Facts::of(path) })
    }

    /// The picture filling `w` x `h`, which the compositor enlarges to the screen's own `real` points.
    pub fn cover(&self, w: u32, h: u32, real: (u32, u32)) -> Option<Pixmap> {
        if !self.facts.laid() {
            return design::cover(&self.picture, w, h);
        }
        let size = (self.picture.width() as usize, self.picture.height() as usize);
        let picture = Picture { w: size.0, h: size.1, alpha: true, data: self.picture.data() };
        let mut out = Pixmap::new(w, h)?;
        let (w, h) = (w as usize, h as usize);
        let real = (real.0 as usize, real.1 as usize);
        let place = self.facts.place(size, real).drawn_smaller(real, (w, h));
        scaler::cover(&picture, &place, out.data_mut(), w, h, || false);
        // (it gives blue first, as a screen's memory has it)
        out.data_mut().as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::ColorU8;

    #[test]
    fn a_picture_with_facts_lies_as_on_the_desktop_and_another_as_it_did() {
        let dir = std::env::temp_dir().join(format!("ygg-lock-wall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // no two of its points are alike: red counts the columns, green the rows
        let mut picture = Pixmap::new(86, 36).unwrap();
        for (i, p) in picture.pixels_mut().iter_mut().enumerate() {
            *p = ColorU8::from_rgba((i % 86) as u8 * 2, (i / 86) as u8 * 7, 9, 255).premultiply();
        }
        for name in ["photo.png", "points.png"] {
            picture.save_png(dir.join(name)).unwrap();
        }
        std::fs::write(dir.join("points.txt"), "enlarge = whole\nmiddle = 45\nmiddle_down = 14\n").unwrap();
        let (photo, points) = (Wall::load(&dir.join("photo.png")).unwrap(), Wall::load(&dir.join("points.png")).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        // three times as large on a wide screen (64 of its columns, from 14 on), six times on an upright one (18, from 37 on)
        for ((w, h), k, left) in [((192, 108), 3, 14), ((108, 192), 6, 37)] {
            for (i, p) in points.cover(w, h, (w, h)).unwrap().pixels().iter().enumerate() {
                let (x, y) = (i as u32 % w / k + left, i as u32 / w / k);
                let p = (p.red(), p.green(), p.blue(), p.alpha());
                assert_eq!(p, (x as u8 * 2, y as u8 * 7, 9, 255), "{w}x{h}: point {i}");
            }
            assert_eq!(photo.cover(w, h, (w, h)), design::cover(&picture, w, h), "{w}x{h}");
        }
        // at a scale of 1.5 the same part as on the desktop, not the one a screen of these fewer points would show: 192 x 180
        // points are five times as large, 38 of the columns, from 26 on
        let small = points.cover(128, 120, (192, 180)).unwrap();
        let column = |x: u32| small.pixel(x, 60).unwrap().red() as i32 / 2;
        assert!((column(0) - 26).abs() <= 1 && (column(127) - 64).abs() <= 1, "columns {} to {}", column(0), column(127));
        assert!(Wall::load(Path::new("/nothing/here.png")).is_none());
    }
}
