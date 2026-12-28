//! Appearance > Style, Match wallpaper: light or dark, and the accent, that go with the desktop's picture. A choice here is a line in
//! appearance.conf; the panel does what follows from it (packages/panel/src/follow.rs). Here is what the rows say and show about it,
//! and there is nothing of it when the panel does not draw the wallpaper.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Pos2, Sense, Stroke};
use yggdrasil_conf::scaler::Picture;
use yggdrasil_conf::scheme::Rgb;
use yggdrasil_conf::wallcolours;
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_conf::wallpapers::Light;
use yggdrasil_ui::theme::Palette;

use crate::sys;

pub const NAME: &str = "Match wallpaper";

/// How large the place of an accent is, in points.
pub const SPOT: f32 = 26.0;

/// The picture's accent, worked out on a thread. None until it is known, and for a picture that cannot be read; the inner None: the
/// picture has no colour, so it is the usual accent.
#[derive(Default)]
pub struct Accent {
    of: PathBuf,
    coming: Option<Receiver<Option<Option<Rgb>>>>,
    known: Option<Option<Rgb>>,
}

impl Accent {
    pub fn of(&mut self, picture: &Path, ctx: &egui::Context) -> Option<Option<Rgb>> {
        if self.of != picture {
            let (tx, coming) = channel();
            let (path, ctx) = (picture.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(look(&path));
                ctx.request_repaint();
            });
            *self = Accent { of: picture.into(), coming: Some(coming), known: None };
        }
        if let Some(found) = self.coming.as_ref().and_then(|c| c.try_recv().ok()) {
            (self.known, self.coming) = (found, None);
        }
        self.known
    }
}

fn look(picture: &Path) -> Option<Option<Rgb>> {
    let said = wallcolours::said(&Facts::of(picture)).map(Some);
    said.or_else(|| wallcolours::found(picture, || decoded(picture)).map(|f| f.accent))
}

fn decoded(path: &Path) -> Option<Picture> {
    let picture = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let (w, h, alpha) = (picture.width() as usize, picture.height() as usize, picture.color().has_alpha());
    let mut data = if alpha { picture.into_rgba8().into_raw() } else { picture.into_rgb8().into_raw() };
    if alpha {
        for [r, g, b, a] in data.as_chunks_mut::<4>().0 {
            [*r, *g, *b] = [*r, *g, *b].map(|c| ((u32::from(c) * u32::from(*a) + 127) / 255) as u8);
        }
    }
    Some(Picture { w, h, alpha, data })
}

/// The line below Look while it goes with the wallpaper: what makes it light or dark.
pub fn style_line(a: &sys::Appearance) -> &'static str {
    let light = a.wall_current.as_deref().map_or(Light::Follows, |p| a.wall_conf.light(p));
    if a.wall_conf.slideshow || a.wall_day && light == Light::Follows {
        return "Light while the sun is up, dark after sunset";
    }
    match light {
        _ if !a.wall_day => "Light with a bright picture, dark with a dark one",
        Light::Follows | Light::Day => "Light, because the wallpaper stays in the light of day",
        Light::Sunrise => "Dark, because the wallpaper stays at sunrise",
        Light::Sunset => "Dark, because the wallpaper stays at sunset",
        Light::Night => "Dark, because the wallpaper stays at night",
    }
}

/// The line below Accent color while it goes with the wallpaper.
pub fn accent_line(found: Option<Option<Rgb>>) -> &'static str {
    if found == Some(None) {
        "The picture has no colors, so it is the usual accent"
    } else {
        "From the picture's colors"
    }
}

/// One accent to choose: a round spot, which `sign` draws on; one of a set to screen readers, a radio button named `name`. True when it
/// was clicked.
pub fn spot(ui: &mut egui::Ui, pal: &Palette, name: &str, colour: Color32, chosen: bool, sign: impl FnOnce(&egui::Painter, Pos2)) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(SPOT, SPOT), Sense::click());
    ui.painter().circle_filled(rect.center(), 10.0, colour);
    sign(ui.painter(), rect.center());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, name));
    if chosen {
        ui.painter().circle_stroke(rect.center(), 12.5, Stroke::new(2.0, pal.text));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, CornerRadius::same(6), yggdrasil_ui::focus::stroke(pal), egui::StrokeKind::Outside);
    }
    resp.on_hover_text(name).clicked()
}

/// The first accent: the wallpaper's own, with a small picture on it (two hills and a sun). True when it was clicked and is not in use.
pub fn accent_spot(ui: &mut egui::Ui, pal: &Palette, found: Option<Option<Rgb>>, usual: Rgb, chosen: bool) -> bool {
    // (not known: a quiet spot, no colour that it may not turn out to be)
    let colour = found.map_or(pal.field, |c| {
        let [r, g, b] = c.unwrap_or(usual);
        Color32::from_rgb(r, g, b)
    });
    let sign = |p: &egui::Painter, c: Pos2| {
        let ink = if found.is_some() { pal.on(colour) } else { pal.dim };
        if found.is_none() {
            p.circle_stroke(c, 9.5, Stroke::new(1.0, pal.dim));
        }
        let at = |x: f32, y: f32| pos2(c.x + x, c.y + y);
        p.circle_filled(at(2.8, -3.0), 1.5, ink);
        for hill in [[at(-6.5, 4.0), at(-2.0, -2.5), at(2.5, 4.0)], [at(0.5, 4.0), at(3.5, 0.5), at(6.5, 4.0)]] {
            p.add(egui::Shape::convex_polygon(hill.to_vec(), ink, Stroke::NONE));
        }
    };
    spot(ui, pal, NAME, colour, chosen, sign) && !chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Chosen};
    use eframe::egui::{accesskit::Toggled, Event, Key as K, Modifiers};
    use std::time::{Duration, Instant};
    use yggdrasil_conf::appearance::Part;
    use yggdrasil_conf::wallpapers::Settings;

    fn packaged(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../wallpapers").join(name)
    }

    /// Settings with the panel's wallpaper `picture`.
    fn look(picture: PathBuf) -> sys::Appearance {
        let wall_day = crate::wallday::lives(&picture);
        sys::Appearance { dark: true, wall_ours: true, wall_day, wall_current: Some(picture), ..Default::default() }
    }

    struct Rig {
        ctx: egui::Context,
        app: App,
        width: f32,
    }

    /// A choice to a screen reader: its name, whether it is made, and where it is.
    type Radio = (String, bool, Pos2);

    impl Rig {
        fn new(a: sys::Appearance) -> Rig {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = App::bare();
            app.data.appearance = Some(a);
            Rig { ctx, app, width: 1000.0 }
        }

        fn a(&self) -> &sys::Appearance {
            self.app.data.appearance.as_ref().unwrap()
        }

        /// One frame of the group: nothing is applied, no program is run.
        fn frame(&mut self, events: Vec<Event>) -> (Chosen, Vec<Radio>, String) {
            let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(self.width, 2400.0));
            let (pal, a) = (yggdrasil_ui::theme::palette(true), self.a().clone());
            let mut chosen = Chosen::default();
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = self.ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                chosen = self.app.style_group(ui, &pal, &ctx, &a);
            });
            let nodes: Vec<_> = out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.clone()).collect();
            out.drop_without_applying_deltas();
            let radios = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::RadioButton);
            let radios = radios.map(|(_, n)| {
                let b = n.bounds().unwrap();
                let at = pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
                (n.label().unwrap_or_default().to_string(), n.toggled() == Some(Toggled::True), at)
            });
            let words = nodes.iter().filter_map(|(_, n)| n.value().or(n.label())).collect::<Vec<_>>().join("\n");
            (chosen, radios.collect(), words)
        }

        /// The two choices named Match wallpaper, the upper one first.
        fn matches(&mut self) -> Vec<Radio> {
            let mut both: Vec<Radio> = self.frame(vec![]).1.into_iter().filter(|r| r.0 == NAME).collect();
            both.sort_by(|a, b| a.2.y.total_cmp(&b.2.y));
            both
        }

        fn click(&mut self, at: Pos2) -> Vec<Chosen> {
            crate::ui::headless::click(at).map(|events| self.frame(events).0).into_iter().collect()
        }

        /// Whether the choice `name` is made.
        fn made(&mut self, name: &str) -> bool {
            self.radio(name).1
        }

        fn radio(&mut self, name: &str) -> Radio {
            self.frame(vec![]).1.into_iter().find(|r| r.0 == name).unwrap_or_else(|| panic!("no {name}"))
        }

        /// Draws until the picture's accent is known.
        fn known(&mut self) -> Option<Rgb> {
            let end = Instant::now() + Duration::from_secs(120);
            loop {
                self.frame(vec![]);
                if let Some(found) = self.app.wall_accent.known {
                    return found;
                }
                assert!(Instant::now() < end, "the picture's accent does not come");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn match_wallpaper_is_chosen_for_the_look_and_for_the_accent() {
        let mut rig = Rig::new(look(packaged("himeji.png")));
        assert_eq!(rig.known(), Some(wallcolours::fit([0xf7, 0x8f, 0xb0])), "its text file's");
        let both = rig.matches();
        assert_eq!(both.iter().map(|r| r.1).collect::<Vec<_>>(), [false, false]);
        assert!(rig.made("Dark") && rig.made("Purple"));
        // the look: shown at once
        let follows: Vec<_> = rig.click(both[0].2).into_iter().filter_map(|c| c.follows).collect();
        assert!(matches!(follows[..], [Part::Style]) && rig.a().style_follows && !rig.a().accent_follows);
        let (_, _, words) = rig.frame(vec![]);
        assert!(words.contains("Light while the sun is up, dark after sunset") && !words.contains("From the picture"), "{words}");
        // the accent, the first of its row
        let (purple, both) = (rig.radio("Purple").2, rig.matches());
        assert!(both[1].2.x < purple.x && (both[1].2.y - purple.y).abs() < 1.0, "{both:?} {purple:?}");
        let follows: Vec<_> = rig.click(both[1].2).into_iter().filter_map(|c| c.follows).collect();
        assert!(matches!(follows[..], [Part::Accent]) && rig.a().accent_follows);
        assert!(rig.frame(vec![]).2.contains("From the picture's colors"));
        assert!(!rig.made("Purple") && !rig.made("Dark"), "both are the wallpaper's now");
        assert!(rig.matches().iter().all(|r| r.1));
        // a second click on either changes nothing
        for place in rig.matches() {
            assert!(rig.click(place.2).iter().all(|c| c.follows.is_none() && c.style.is_none() && c.accent.is_none()));
        }
        // by hand again
        let light = rig.radio("Light").2;
        assert!(rig.click(light).iter().any(|c| c.style == Some(false)));
        assert!(!rig.a().style_follows && !rig.a().dark && rig.a().accent_follows);
        assert!(rig.click(purple).iter().any(|c| c.accent.is_some()) && !rig.a().accent_follows);
        // a scheme takes the accent away too, and it can be the wallpaper's again
        let place = rig.matches()[1].2;
        rig.click(place);
        assert!(rig.a().accent_follows);
        rig.app.data.appearance.as_mut().unwrap().scheme = "aizome";
        let own = rig.radio("Aizome's own");
        assert!(!own.1, "the scheme's own accent is not the one in use");
        assert!(rig.click(own.2).iter().any(|c| c.scheme.is_some()) && !rig.a().accent_follows);
    }

    #[test]
    fn the_keyboard_reaches_it() {
        let mut rig = Rig::new(look(packaged("himeji.png")));
        rig.known();
        let key = |key| {
            let of = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            vec![of(true), of(false)]
        };
        // Tab through the group, and Space on each; what the other choices do is taken back
        let mut got = (false, false);
        for _ in 0..30 {
            rig.frame(key(K::Tab));
            let was = rig.a().clone();
            rig.frame(key(K::Space));
            rig.frame(vec![]);
            got = (got.0 || rig.a().style_follows, got.1 || rig.a().accent_follows);
            if got == (true, true) {
                return;
            }
            rig.app.data.appearance = Some(was);
        }
        panic!("the keyboard does not reach both: {got:?}");
    }

    /// Also where the accents need more than one line, the wallpaper's is the first of them.
    #[test]
    fn it_is_the_first_accent_at_every_width() {
        for width in [1000.0, 560.0, 380.0, 273.0] {
            let mut rig = Rig::new(sys::Appearance { scheme: "aizome", ..look(packaged("himeji.png")) });
            rig.width = width;
            rig.frame(vec![]);
            let all = rig.frame(vec![]).1;
            let first = rig.matches()[1].2;
            let accents = sys::ACCENTS.iter().map(|a| a.0).chain(["Aizome's own"]);
            let places: Vec<Pos2> = accents.map(|name| all.iter().find(|r| r.0 == name).unwrap().2).collect();
            assert!(places.iter().all(|p| p.y > first.y + 1.0 || p.y > first.y - 1.0 && p.x > first.x), "{width}: {first:?} {places:?}");
            let below = places.iter().any(|p| p.y > first.y + 1.0);
            assert!(width == 560.0 || below == (width < 560.0), "{width}: {places:?}");
        }
    }

    /// Without a wallpaper of the panel's there is nothing to match: neither choice is there, and what is in force is shown as it is.
    #[test]
    fn it_is_not_there_without_the_panels_wallpaper() {
        let there = look(packaged("himeji.png"));
        for a in [sys::Appearance { wall_ours: false, ..there.clone() }, sys::Appearance { wall_current: None, ..there.clone() }] {
            let mut rig = Rig::new(sys::Appearance { style_follows: true, accent_follows: true, ..a });
            assert!(rig.matches().is_empty() && rig.made("Dark") && rig.made("Purple"));
            let words = rig.frame(vec![]).2;
            assert!(!words.contains("wallpaper") && !words.contains("picture") && words.contains("Selections, switches"), "{words}");
        }
        assert_eq!(Rig::new(there).matches().len(), 2);
    }

    #[test]
    fn the_line_says_what_the_look_goes_by() {
        let day = look(packaged("himeji.png"));
        let with = |light| {
            let mut a = day.clone();
            a.wall_conf.set_light(&packaged("himeji.png"), light);
            style_line(&a)
        };
        assert_eq!(with(Light::Follows), "Light while the sun is up, dark after sunset");
        assert!(with(Light::Day).starts_with("Light,"));
        for (light, word) in [(Light::Sunrise, "sunrise"), (Light::Sunset, "sunset"), (Light::Night, "night")] {
            assert!(with(light).starts_with("Dark,") && with(light).ends_with(word), "{}", with(light));
        }
        let photo = sys::Appearance { wall_day: false, ..day.clone() };
        assert_eq!(style_line(&photo), "Light with a bright picture, dark with a dark one");
        let show = Settings { slideshow: true, ..Settings::default() };
        assert_eq!(style_line(&sys::Appearance { wall_conf: show, ..photo }), "Light while the sun is up, dark after sunset");
        assert_eq!((accent_line(None), accent_line(Some(Some([1, 2, 3])))), ("From the picture's colors", "From the picture's colors"));
        assert!(accent_line(Some(None)).contains("usual accent"));
    }

    /// A picture without a text file is decoded; its accent is the one the panel finds, with what one can see through it left out.
    #[test]
    fn a_picture_of_ones_own_is_looked_at() {
        let dir = std::env::temp_dir().join(format!("ygg-wallmatch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (solid, clear) = (dir.join("solid.png"), dir.join("clear.png"));
        let red = |x: u32| if x < 40 { [200, 40, 30] } else { [90, 90, 90] };
        image::RgbImage::from_fn(200, 100, |x, _| image::Rgb(red(x))).save(&solid).unwrap();
        // (its green cannot be seen)
        image::RgbaImage::from_fn(200, 100, |x, _| {
            let [r, g, b] = red(x);
            image::Rgba(if x > 100 { [0, 255, 0, 0] } else { [r, g, b, 255] })
        })
        .save(&clear)
        .unwrap();
        for file in [&solid, &clear] {
            let found = wallcolours::of(&decoded(file).unwrap()).accent.unwrap();
            assert!(found[0] > 2 * found[1] && found[0] > 2 * found[2], "{file:?}: {found:?}");
        }
        assert!(decoded(&dir.join("none.png")).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
