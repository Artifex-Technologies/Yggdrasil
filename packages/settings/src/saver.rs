//! Power > Screensaver: the falling characters or one of the scenes made of characters (yggdrasil-scenes), each with a small picture.

use eframe::egui::{self, vec2, Color32, ColorImage, TextureHandle};
use yggdrasil_scenes::Kind;
use yggdrasil_ui::theme::Palette;

use crate::{ui, wallday};

const CHOICES: [Option<Kind>; 4] = [None, Some(Kind::Shore), Some(Kind::Moon), Some(Kind::Aurora)];

fn name(scene: Option<Kind>) -> &'static str {
    scene.map_or("Falling characters", Kind::name)
}

/// The small pictures, made the first time they are seen and again in another accent.
fn pictures(ctx: &egui::Context, accent: Color32) -> Vec<TextureHandle> {
    let id = egui::Id::unique(("screensaver pictures", accent));
    if let Some(made) = ctx.data(|d| d.get_temp::<Vec<TextureHandle>>(id)) {
        return made;
    }
    let size = wallday::SMALL;
    let made: Vec<TextureHandle> = CHOICES
        .iter()
        .map(|&scene| {
            let points = yggdrasil_scenes::small(scene, size, [accent.r(), accent.g(), accent.b()]);
            let picture = ColorImage::new([size.0, size.1], points.iter().map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect());
            ctx.load_texture(format!("screensaver {}", name(scene)), picture, egui::TextureOptions::LINEAR)
        })
        .collect();
    ctx.data_mut(|d| d.insert_temp(id, made.clone()));
    made
}

/// The group with the choice, `now` the one in use: what was clicked. `on`: a time is set after which it comes.
pub fn group(ui: &mut egui::Ui, pal: &Palette, now: Option<Kind>, on: bool) -> Option<Option<Kind>> {
    let pictures = pictures(ui.ctx(), pal.accent);
    let mut clicked = None;
    ui::group(ui, pal, Some("Screensaver"), |ui| {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, 10.0);
            for (scene, picture) in CHOICES.into_iter().zip(&pictures) {
                if wallday::choice(ui, pal, picture, name(scene), scene == now).clicked() && scene != now {
                    clicked = Some(scene);
                }
            }
        });
        if !on {
            ui.add_space(6.0);
            let words = "The screensaver is off. To turn it on, choose a time for “Screensaver after”.";
            ui.add(egui::Label::new(egui::RichText::new(words).size(12.5).color(pal.dim)).wrap());
        }
        ui.add_space(4.0);
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_is_chosen_by_its_picture() {
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette(true));
        let frame = |events, now, on| {
            let mut clicked = None;
            let texts = ui::headless::frame(&ctx, events, |ui| clicked = clicked.or(group(ui, &pal, now, on)));
            (clicked, texts)
        };
        let off = |texts: &[(String, egui::Rect)]| texts.iter().any(|(t, _)| t.starts_with("The screensaver is off."));
        assert!(off(&frame(vec![], None, false).1));
        let (_, texts) = frame(vec![], None, true);
        assert!(!off(&texts));
        for scene in CHOICES {
            let at = texts.iter().find(|(t, _)| t == name(scene)).unwrap().1;
            // (on the picture over the word)
            let clicked = ui::headless::click(at.center() - vec2(0.0, 40.0)).map(|e| frame(e, None, true).0);
            // (the falling characters are in use already)
            assert_eq!(
                clicked.into_iter().flatten().collect::<Vec<_>>(),
                scene.map(Some).into_iter().collect::<Vec<_>>(),
                "{}",
                name(scene)
            );
        }
    }
}
