//! Appearance > the bar's page: a picture of one's own on the start button instead of the operating system's logo. The chosen file is
//! checked, scaled down and kept by /usr/lib/yggdrasil/start-picture (packages/settings-helpers); the panel follows at once.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui::{self, vec2};
use yggdrasil_conf::start_picture;
use yggdrasil_ui::theme::Palette;

use crate::{ui, wallpaper};

const MADE_UP: &str = "A made-up system (a fixture): nothing is changed.";
const HELPER: &str = "/usr/lib/yggdrasil/start-picture";

pub struct StartPicture {
    helper: String,
    file: PathBuf,
    /// The picture as it is kept, and as it is shown here.
    shown: Option<(Vec<u8>, egui::TextureHandle)>,
    read: bool,
    busy: bool,
    /// Why the last one could not be used.
    problem: Option<String>,
    tx: Sender<Result<(), String>>,
    rx: Receiver<Result<(), String>>,
}

impl Default for StartPicture {
    fn default() -> StartPicture {
        StartPicture::with(HELPER.into(), start_picture::path())
    }
}

impl StartPicture {
    fn with(helper: String, file: PathBuf) -> StartPicture {
        let (tx, rx) = channel();
        StartPicture { helper, file, shown: None, read: false, busy: false, problem: None, tx, rx }
    }

    /// The page opens: what is there now is read again.
    pub fn opens(&mut self) {
        (self.read, self.problem) = (false, None);
    }

    fn look(&mut self, ctx: &egui::Context) {
        self.read = true;
        let kept = if crate::fixture::get().is_some() { None } else { std::fs::read(&self.file).ok() };
        let kept = kept.filter(|d| start_picture::is_ours(d));
        if kept.as_ref() == self.shown.as_ref().map(|(d, _)| d) {
            return;
        }
        self.shown = kept.and_then(|data| {
            let p = image::load_from_memory(&data).ok()?.into_rgba8();
            let picture = egui::ColorImage::from_rgba_unmultiplied([p.width() as usize, p.height() as usize], &p);
            Some((data, ctx.load_texture("start-picture", picture, egui::TextureOptions::LINEAR)))
        });
    }

    fn start(&mut self, ctx: &egui::Context, work: impl FnOnce(&str) -> Result<(), String> + Send + 'static) {
        (self.busy, self.problem) = (true, None);
        let (tx, ctx, helper) = (self.tx.clone(), ctx.clone(), self.helper.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&helper));
            ctx.request_repaint();
        });
    }

    pub fn row(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        while let Ok(done) = self.rx.try_recv() {
            (self.busy, self.read, self.problem) = (false, false, done.err());
        }
        if !self.read {
            self.look(&ctx);
        }
        let line = match (&self.problem, &self.shown) {
            (Some(why), _) => why.as_str(),
            (None, Some(_)) => "Your own picture",
            (None, None) => "The system's logo. You can use your own picture (PNG, JPEG, WebP, or SVG).",
        };
        let (mut choose, mut reset) = (false, false);
        ui::row(ui, pal, true, "Start button picture", Some(line), |ui| {
            ui.add_enabled_ui(!self.busy, |ui| {
                choose = ui::quiet(ui, pal, "Choose…").clicked();
                if let Some((_, picture)) = &self.shown {
                    reset = ui::quiet(ui, pal, "Reset").on_hover_text("Go back to the system's logo").clicked();
                    ui.add(egui::Image::new(picture).fit_to_exact_size(vec2(22.0, 22.0)).alt_text("Current picture"));
                }
            });
        });
        if choose {
            self.start(&ctx, |helper| match picked()? {
                Some(file) => set(helper, &["set".as_ref(), &file]),
                None => Ok(()),
            });
        }
        if reset {
            self.start(&ctx, |helper| set(helper, &["reset".as_ref()]));
        }
    }
}

fn picked() -> Result<Option<PathBuf>, String> {
    match crate::fixture::get() {
        Some(_) => Err(MADE_UP.into()),
        None => wallpaper::pick("Choose a picture for the start button", wallpaper::Pick::Picture),
    }
}

/// Runs the helper: what it says is for the person when it says why, and one that ends in another way met a picture it could not read
/// (it has little memory and time).
fn set(helper: &str, args: &[&Path]) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err(MADE_UP.into());
    }
    let out = Command::new(helper).args(args).stdin(Stdio::null()).output().map_err(|e| format!("Couldn't change the picture: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(1) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        _ => Err("Couldn't open this picture. Try another one.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    type Texts = Vec<(String, egui::Rect)>;

    /// The row with a stand-in for the helper, which does what `set` and `reset` do to the kept picture, or what `script` says.
    fn rig(name: &str, script: &str) -> (StartPicture, PathBuf) {
        let dir = std::env::temp_dir().join(format!("settings-start-picture-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper");
        crate::testkit::write_script(&helper, &format!("#!/bin/sh\n{script}\n"));
        (StartPicture::with(helper.to_string_lossy().into_owned(), dir.join(start_picture::NAME)), dir)
    }

    fn draw(r: &mut StartPicture, ctx: &egui::Context, events: Vec<egui::Event>) -> Texts {
        ui::headless::frame(ctx, events, |ui| r.row(ui, &yggdrasil_ui::theme::palette(true)))
    }

    fn until(r: &mut StartPicture, ctx: &egui::Context, words: &str) -> Texts {
        let start = Instant::now();
        loop {
            let t = draw(r, ctx, vec![]);
            if !r.busy && t.iter().any(|(t, _)| t.contains(words)) {
                return t;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no {words:?}: {t:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_picture_in_use_is_shown_and_reset_brings_the_logo_back() {
        let ctx = egui::Context::default();
        let (mut r, dir) = rig("reset", "[ \"$1\" = reset ] && exec rm \"${0%/*}/start-button.png\"; exit 2");
        let t = until(&mut r, &ctx, "The system's logo");
        assert!(!t.iter().any(|(t, _)| t == "Reset"), "nothing to reset: {t:?}");
        // one is chosen, and the page opens again
        image::RgbaImage::from_pixel(32, 32, image::Rgba([1, 2, 3, 255])).save(&r.file).unwrap();
        r.opens();
        let t = until(&mut r, &ctx, "Your own picture");
        assert!(r.shown.is_some());
        ui::headless::click(ui::headless::at(&t, "Reset")).into_iter().for_each(|e| drop(draw(&mut r, &ctx, e)));
        until(&mut r, &ctx, "The system's logo");
        assert!(!r.file.exists() && r.shown.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn why_a_picture_cannot_be_used_is_said() {
        let file = Path::new("/a picture");
        for (script, words) in [
            ("echo 'This file is too large: 32 MB at most.' >&2; exit 1", "too large"),
            ("kill -ABRT $$", "Couldn't open this picture"),
            ("exit 2", "Couldn't open this picture"),
        ] {
            let ctx = egui::Context::default();
            let (mut r, dir) = rig("bad", script);
            assert!(set(&r.helper, &["set".as_ref(), file]).unwrap_err().contains(words), "{script}");
            r.start(&ctx, |helper| set(helper, &["set".as_ref(), Path::new("/a picture")]));
            until(&mut r, &ctx, words);
            // it is gone when the page opens again
            r.opens();
            until(&mut r, &ctx, "The system's logo");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
