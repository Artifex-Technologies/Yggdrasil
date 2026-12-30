//! The pictures of the lock screen's designs on Appearance > Lock screen: each is the lock's own drawing (`yggdrasil-lock --preview`,
//! nothing locked), kept from one visit to the next.
//!
//! The page shows a picture as soon as its file is there, and egui keeps what it read, which could be half a picture. So a new one is
//! made under another name and takes its place when it is whole (YGG-768).

use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui;

/// Where the picture of design `id` is.
pub fn file(id: &str) -> PathBuf {
    folder().join(format!("{id}.png"))
}

fn folder() -> PathBuf {
    yggdrasil_conf::dirs::cache().join("lock-previews")
}

/// Makes all of them again, in the background; each shows once it is done.
pub fn start(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(folder());
        for d in yggdrasil_conf::lock::DESIGNS {
            let out = file(d.id);
            if make(&out, |to| draw(d.id, to)) {
                ctx.forget_image(&format!("file://{}", out.display()));
                ctx.request_repaint();
            }
        }
    });
}

fn draw(id: &str, to: &Path) -> bool {
    let done = Command::new("yggdrasil-lock").args(["--preview", id, "--size", "1920x1080", "--typed", "6", "--out"]).arg(to).status();
    done.is_ok_and(|s| s.success())
}

/// The picture that DRAW writes to the path it is given, small, as OUT. False, and OUT as it was, when that did not work.
fn make(out: &Path, draw: impl FnOnce(&Path) -> bool) -> bool {
    let new = out.with_extension("new.png");
    // twice the size it is shown at: drawn from the whole picture, the logo and the thin lines break up
    let small = |whole: image::DynamicImage| whole.resize(448, 252, image::imageops::FilterType::Triangle).save(&new).is_ok();
    let done = draw(&new) && image::open(&new).is_ok_and(small) && std::fs::rename(&new, out).is_ok();
    if !done {
        let _ = std::fs::remove_file(&new);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_never_finds_half_a_picture() {
        let dir = std::env::temp_dir().join(format!("lock-previews-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("mist.png");
        let picture = |shade: u8| image::RgbImage::from_pixel(1920, 1080, image::Rgb([shade; 3]));
        let shade = || image::open(&out).ok().map(|p| (p.width(), p.height(), p.to_rgb8().get_pixel(9, 9)[0]));
        // while the first one is drawn there is none
        let half = |to: &Path| {
            std::fs::write(to, b"\x89PNG\r\n\x1a\n and no more yet").unwrap();
            assert!(!out.exists() && to != out);
            picture(40).save(to).is_ok()
        };
        assert!(make(&out, half));
        assert_eq!(shade(), Some((448, 252, 40)));
        // while the next one is drawn the one before it stays, and also when that one comes to nothing
        for (drawn, then) in [(true, 80), (false, 80)] {
            let was = shade();
            let again = |to: &Path| {
                std::fs::write(to, b"half").unwrap();
                assert_eq!(shade(), was);
                drawn && picture(80).save(to).is_ok()
            };
            assert_eq!(make(&out, again), drawn);
            assert_eq!(shade(), Some((448, 252, then)));
        }
        // the lock says that it is done, and it is no picture
        assert!(!make(&out, |to| std::fs::write(to, b"half").is_ok()));
        assert_eq!(shade().map(|s| s.2), Some(80));
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name()).collect();
        assert_eq!(left, ["mist.png"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
