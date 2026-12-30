//! The pictures beside the one that is open, in the order the file manager has them by name.

use minos_core::listing::{self, Entry, Sort};
use std::path::{Path, PathBuf};

/// The endings of the pictures that are read here.
pub const ENDINGS: [&str; 27] = [
    "png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "tif", "tiff", "qoi", "ico", "tga", "pnm", "ppm", "pgm", "pbm",
    "jxl", "svg", "svgz", "heic", "heif", "heics", "hif", "avif", "avifs",
];

pub fn is_picture(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ENDINGS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The pictures in the folder of OPEN, and OPEN itself whatever its name is. Hidden ones are left out, but for that one.
pub fn beside(open: &Path) -> Vec<PathBuf> {
    let Some(dir) = open.parent() else { return vec![open.to_path_buf()] };
    let mut all: Vec<Entry> = listing::read_dir(dir).unwrap_or_default();
    all.retain(|e| !e.is_dir && (e.path == open || is_picture(&e.path) && !e.hidden));
    listing::sort_entries(&mut all, Sort::default());
    all.into_iter().map(|e| e.path).collect()
}

/// The one BY further on from OPEN in ALL, round at the ends. None: there is no other. When OPEN is gone from it, the one that has its place.
pub fn step<'a>(all: &'a [PathBuf], open: &Path, by: isize) -> Option<&'a PathBuf> {
    let n = all.len() as isize;
    match all.iter().position(|p| p == open) {
        _ if n == 0 => None,
        Some(_) if n == 1 => None,
        Some(i) => all.get((i as isize + by).rem_euclid(n) as usize),
        None => {
            let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            let next = all.iter().position(|p| name(p) > name(open)).unwrap_or(all.len()) as isize;
            all.get((if by > 0 { next } else { next - 1 }).rem_euclid(n) as usize)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_beside_it() {
        let d = std::env::temp_dir().join(format!("yggdrasil-pictures-folder-{}", std::process::id()));
        std::fs::create_dir_all(d.join("c.png")).unwrap();
        for f in ["b.JPG", "a.png", "notes.txt", ".hidden.png", "D.webp", "no ending"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let names = |open: &str| -> Vec<String> {
            beside(&d.join(open)).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
        };
        assert_eq!(names("a.png"), ["a.png", "b.JPG", "D.webp"]);
        assert_eq!(names("no ending"), ["a.png", "b.JPG", "D.webp", "no ending"], "the one that is open is always there");
        assert_eq!(names(".hidden.png")[0], ".hidden.png");
        let all = beside(&d.join("a.png"));
        let to = |open: &str, by| step(&all, &d.join(open), by).map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        assert_eq!((to("a.png", 1), to("a.png", -1), to("D.webp", 1)), (Some("b.JPG".into()), Some("D.webp".into()), Some("a.png".into())));
        // it was moved to the trash meanwhile
        assert_eq!(
            (to("b1.png", 1), to("b1.png", -1), to("z.png", 1)),
            (Some("D.webp".into()), Some("b.JPG".into()), Some("a.png".into()))
        );
        assert_eq!(step(&all[..1], &all[0], 1), None);
        assert_eq!(step(&[], &all[0], 1), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
