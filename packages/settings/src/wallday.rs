//! Appearance > Wallpaper for a picture that goes through the day (packages/daylight): whether it does or stays in one light, each
//! choice with a small picture of it, and when the sun rises and sets where the computer is. All of it is reckoned here, nothing is
//! asked over a network, and the place stands in this one line only.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::SystemTime;

use eframe::egui::{self, pos2, vec2, Align2, Color32, ColorImage, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, TextureHandle};
use jiff::{tz::TimeZone, Timestamp};
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_conf::wallpapers::Light;
use yggdrasil_daylight::place::{self, Files, Source};
use yggdrasil_daylight::{sky, Day, Moment};
use yggdrasil_ui::theme::Palette;

use crate::ui;

/// The choices in their order, as a person reads them.
const CHOICES: [(Light, &str); 5] = [
    (Light::Follows, "Follows the day"),
    (Light::Sunrise, "Sunrise"),
    (Light::Day, "Day"),
    (Light::Sunset, "Sunset"),
    (Light::Night, "Night"),
];

/// A small picture's size in points of its own; it is shown at half of that.
pub const SMALL: (usize, usize) = (224, 126);

/// Whether a picture goes through the day, as far as its text file and the folder say (its day file is not opened for that).
pub fn lives(picture: &Path) -> bool {
    let day = Facts::of(picture).day;
    !day.contains('/') && picture.with_file_name(day).symlink_metadata().is_ok_and(|m| m.is_file())
}

/// What the row is made for: when any of it changes, it is made again.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    picture: PathBuf,
    clock_24h: bool,
    today: jiff::civil::Date,
    /// When the weather's place and the time zone were last written.
    place: [Option<SystemTime>; 2],
}

impl Key {
    fn now(picture: &Path, clock_24h: bool) -> Key {
        Key::at(picture, clock_24h, &Files::system(), at(Moment::clock(), &TimeZone::system()).date())
    }

    fn at(picture: &Path, clock_24h: bool, files: &Files, today: jiff::civil::Date) -> Key {
        let written = |p: &Path| p.symlink_metadata().and_then(|m| m.modified()).ok();
        Key { picture: picture.into(), clock_24h, today, place: [written(&files.weather), written(&files.localtime)] }
    }
}

/// The small pictures and the line below them; None for a picture whose day file is of no use, which the desktop shows as it is.
type Made = Option<([ColorImage; 5], String)>;

/// The row's state.
pub struct Row {
    key: Key,
    coming: Receiver<Made>,
    shown: Option<(Vec<TextureHandle>, String)>,
}

impl Row {
    /// Makes the pictures in the background. Those `before` stay until then, or the page would jump under the pointer.
    fn start(key: Key, before: Option<Row>, ctx: &egui::Context) -> Row {
        let (tx, coming) = channel();
        let (k, ctx) = (key.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(small_pictures(&k.picture).map(|pictures| (pictures, sun_today(k.clock_24h))));
            ctx.request_repaint();
        });
        Row { key, coming, shown: before.and_then(|row| row.shown) }
    }
}

fn at(time: i64, tz: &TimeZone) -> jiff::Zoned {
    Timestamp::from_second(time).unwrap_or_default().to_zoned(tz.clone())
}

fn small_pictures(picture: &Path) -> Option<[ColorImage; 5]> {
    let facts = Facts::of(picture);
    let day = Day::beside(picture, &facts.day).ok()?;
    let screen = (1920, 1080);
    let place = facts.place(day.size(), screen).drawn_smaller(screen, SMALL);
    let now = Moment::now();
    let mut lights = CHOICES.iter().skip(1).map(|(light, _)| {
        let mut out = vec![0; SMALL.0 * SMALL.1 * 4];
        day.cover(&day.lit(*light, &now).0, &place, &mut out, SMALL.0, SMALL.1, || false);
        ColorImage::new([SMALL.0, SMALL.1], out.as_chunks::<4>().0.iter().map(|p| Color32::from_rgb(p[2], p[1], p[0])).collect())
    });
    let four: [ColorImage; 4] = std::array::from_fn(|_| lights.next().unwrap_or_default());
    // the whole day in one: a strip of each light
    let strips = (0..SMALL.0 * SMALL.1).map(|i| four[i % SMALL.0 * four.len() / SMALL.0].pixels()[i]).collect();
    let [sunrise, day, sunset, night] = four;
    Some([ColorImage::new([SMALL.0, SMALL.1], strips), sunrise, day, sunset, night])
}

/// When the sun rises and sets today, and for which place.
fn sun_today(clock_24h: bool) -> String {
    let now = Moment::now();
    sun_on(&now, &TimeZone::system(), place::find(&Files::system(), now.hours).1, clock_24h)
}

fn sun_on(now: &Moment, tz: &TimeZone, from: Source, clock_24h: bool) -> String {
    let midnight = |days: i64| at(now.time, tz).date().checked_add(jiff::Span::new().days(days)).ok()?.to_zoned(tz.clone()).ok();
    let (Some(first), Some(last)) = (midnight(0), midnight(1)) else { return String::new() };
    let sun = sky::daylight(first.timestamp().as_second(), last.timestamp().as_second(), now.place);
    // (without a sunrise and a sunset it is the same all day)
    let up = sky::sun(now.time, now.place).height > 0.0;
    let clock = |t: i64| at(t, tz).strftime(if clock_24h { "%H:%M" } else { "%-I:%M %p" }).to_string();
    let line = sun_line(sun.rise.map(clock), sun.set.map(clock), up, from);
    if elsewhere(now.place.longitude(), now.hours) && (sun.rise.is_some() || sun.set.is_some()) {
        format!("{line} The times are by this computer's clock.")
    } else {
        line
    }
}

/// Whether the clocks go otherwise there than on this computer, `hours` ahead of UTC: the sun is then not at its highest around
/// noon by this one. (Where a clock is furthest from its own sun, in the west of China, that is three hours.)
fn elsewhere(longitude: f64, hours: f64) -> bool {
    ((longitude / 15.0 - hours + 12.0).rem_euclid(24.0) - 12.0).abs() > 3.5
}

fn sun_line(rise: Option<String>, set: Option<String>, up: bool, from: Source) -> String {
    let sun = match (rise, set) {
        (Some(rise), Some(set)) => format!("Sunrise {rise}, sunset {set}"),
        (Some(rise), None) => format!("Sunrise {rise}, no sunset today"),
        (None, Some(set)) => format!("Sunset {set}, no sunrise today"),
        (None, None) if up => "The sun stays up all day".into(),
        (None, None) => "The sun stays down all day".into(),
    };
    const EXACT: &str = "Choose a city in Weather for exact times.";
    match from {
        Source::Chosen(name) => {
            // ("Athens, Attica, Greece": the city is enough)
            let city: String = name.split(',').next().unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(40).collect();
            if city.is_empty() {
                format!("{sun} at the place you chose in Weather.")
            } else {
                format!("{sun} in {city}, your weather city.")
            }
        }
        Source::Zone(zone) => {
            let city = zone.rsplit('/').next().unwrap_or("").replace('_', " ");
            format!("{sun} in {city}, the main city of your time zone. {EXACT}")
        }
        Source::Clock => format!("{sun}, judging by your time zone. {EXACT}"),
    }
}

/// The row for the wallpaper in use, whose light is `now`: the light that was clicked. `row` is its state, kept while the page is
/// open. Nothing is drawn for a picture without a day.
pub fn row(ui: &mut egui::Ui, pal: &Palette, row: &mut Option<Row>, picture: &Path, now: Light, clock_24h: bool) -> Option<Light> {
    let key = Key::now(picture, clock_24h);
    if row.as_ref().is_none_or(|r| r.key != key) {
        *row = Some(Row::start(key, row.take(), ui.ctx()));
    }
    let row = row.as_mut()?;
    if let Ok(made) = row.coming.try_recv() {
        let named = |(i, p)| ui.ctx().load_texture(format!("wallpaper light {i}"), p, egui::TextureOptions::LINEAR);
        row.shown = made.map(|(pictures, sun)| (pictures.into_iter().enumerate().map(named).collect(), sun));
    }
    let (pictures, sun) = row.shown.as_ref()?;
    let mut clicked = None;
    ui::group(ui, pal, Some("Light"), |ui| {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, 10.0);
            for ((light, name), picture) in CHOICES.iter().zip(pictures) {
                if choice(ui, pal, picture, name, *light == now).clicked() && *light != now {
                    clicked = Some(*light);
                }
            }
        });
        if !sun.is_empty() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(egui::RichText::new(sun).size(12.5).color(pal.dim)).wrap());
        }
        ui.add_space(4.0);
    });
    clicked
}

/// One light (or scene of the screensaver): its picture with the name below, a radio button to screen readers.
pub fn choice(ui: &mut egui::Ui, pal: &Palette, picture: &TextureHandle, name: &str, chosen: bool) -> egui::Response {
    let size = vec2(SMALL.0 as f32, SMALL.1 as f32) / 2.0;
    let words = ui.painter().layout_no_wrap(name.into(), FontId::proportional(12.5), if chosen { pal.text } else { pal.dim });
    let whole = vec2(size.x.max(words.size().x), size.y + 6.0 + words.size().y);
    let (all, resp) = ui.allocate_exact_size(whole, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, name));
    let r = Rect::from_min_size(pos2(all.center().x - size.x / 2.0, all.top()), size);
    let p = ui.painter();
    egui::Image::from_texture(picture).fit_to_exact_size(size).corner_radius(8).paint_at(ui, r);
    if chosen {
        in_use(p, pal, r);
    } else if resp.hovered() {
        p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, pal.dim), StrokeKind::Outside);
    }
    p.galley(pos2(all.center().x - words.size().x / 2.0, r.bottom() + 6.0), words, pal.text);
    resp
}

/// The picture in use: an outline in the accent just outside it, and a tick in its corner.
pub fn in_use(p: &egui::Painter, pal: &Palette, r: Rect) {
    p.rect_stroke(r.expand(3.0), CornerRadius::same(10), Stroke::new(2.5, pal.accent), StrokeKind::Inside);
    let c = pos2(r.right() - 13.0, r.top() + 13.0);
    p.circle_filled(c, 9.0, pal.accent);
    let tick = [c + vec2(-4.0, 0.3), c + vec2(-1.2, 3.0), c + vec2(4.0, -2.6)];
    p.add(egui::Shape::line(tick.to_vec(), Stroke::new(1.8, pal.on_accent())));
}

/// On a picture in the list that goes through the day: a small sun on the horizon, and what the picture is called.
pub fn sign(ui: &egui::Ui, r: Rect, name: &str) {
    let p = ui.painter_at(r);
    let ink = Color32::WHITE;
    let line = |r: f32, a: f32| vec2(a.to_radians().cos(), -a.to_radians().sin()) * r;
    // (a name too long for one line gets a second; a longer one is cut with a sign for it, as the text file may have 60 letters:
    // the whole name is in the tooltip)
    let mut line_of = egui::text::LayoutJob::simple_singleline(name.into(), FontId::proportional(12.5), ink);
    line_of.wrap = egui::text::TextWrapping { max_width: r.width() - 36.0, max_rows: 2, ..Default::default() };
    let name = p.layout_job(line_of);
    let high = name.size().y.max(16.0) + 6.0;
    let strip = Rect::from_min_max(pos2(r.left(), r.bottom() - high), r.max);
    p.rect_filled(strip, CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 }, Color32::from_black_alpha(170));
    let c = pos2(strip.left() + 15.0, strip.center().y + 3.0);
    p.with_clip_rect(Rect::from_min_max(strip.min, pos2(strip.right(), c.y))).circle_filled(c, 3.5, ink);
    let thin = Stroke::new(1.3, ink);
    for a in [25.0, 90.0, 155.0] {
        p.line_segment([c + line(5.5, a), c + line(8.0, a)], thin);
    }
    p.line_segment([c - vec2(8.0, -1.5), c + vec2(8.0, 1.5)], thin);
    let at = pos2(strip.left() + 29.0, strip.center().y);
    p.galley(Align2::LEFT_CENTER.anchor_size(at, name.size()).min, name, ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key as K, Modifiers};

    fn packaged(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../wallpapers").join(name)
    }

    /// The state with a plain colour for each picture, made already.
    fn made(ctx: &egui::Context, picture: &Path) -> Option<Row> {
        let shown = (0..5)
            .map(|i| ctx.load_texture(format!("{i}"), ColorImage::filled([2, 2], Color32::from_gray(i * 40)), Default::default()))
            .collect();
        Some(Row { key: Key::now(picture, false), coming: channel().1, shown: Some((shown, "Sunrise 7:21 AM.".into())) })
    }

    #[test]
    fn the_line_says_when_the_sun_rises_and_where() {
        let t = |s: &str| Some(s.to_string());
        let athens = || Source::Chosen("Athens, Attica, Greece".into());
        assert_eq!(sun_line(t("7:21 AM"), t("4:52 PM"), true, athens()), "Sunrise 7:21 AM, sunset 4:52 PM in Athens, your weather city.");
        assert_eq!(
            sun_line(t("7:21 AM"), t("4:52 PM"), true, Source::Zone("America/Phoenix".into())),
            "Sunrise 7:21 AM, sunset 4:52 PM in Phoenix, the main city of your time zone. Choose a city in Weather for exact times."
        );
        assert!(sun_line(t("7:21"), t("16:52"), true, Source::Zone("America/Argentina/Rio_Gallegos".into())).contains(" in Rio Gallegos,"));
        assert_eq!(
            sun_line(t("06:10"), t("18:20"), false, Source::Clock),
            "Sunrise 06:10, sunset 18:20, judging by your time zone. Choose a city in Weather for exact times."
        );
        assert_eq!(
            sun_line(t("06:10"), t("18:20"), true, Source::Chosen(" ".into())),
            "Sunrise 06:10, sunset 18:20 at the place you chose in Weather."
        );
        // the far north, and the days on which that begins and ends
        assert_eq!(sun_line(None, None, true, athens()), "The sun stays up all day in Athens, your weather city.");
        assert_eq!(sun_line(None, None, false, athens()), "The sun stays down all day in Athens, your weather city.");
        assert_eq!(sun_line(t("00:40"), None, true, athens()), "Sunrise 00:40, no sunset today in Athens, your weather city.");
        assert_eq!(sun_line(None, t("00:40"), true, athens()), "Sunset 00:40, no sunrise today in Athens, your weather city.");
        // a name of any length and with anything in it
        let long = sun_line(t("1"), t("2"), true, Source::Chosen("a\nb".repeat(1000)));
        assert!(long.len() < 100 && !long.contains('\n'), "{long:?}");
    }

    #[test]
    fn a_living_picture_is_told_by_the_file_beside_it() {
        assert!(lives(&packaged("himeji.png")));
        assert!(!lives(&packaged("nothing.png")));
        let dir = std::env::temp_dir().join(format!("ygg-set-day-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (picture, text) = (dir.join("p.png"), dir.join("p.txt"));
        let named = |day: &str| {
            std::fs::write(&text, format!("day = {day}\n")).unwrap();
            lives(&picture)
        };
        std::fs::write(dir.join("p.day"), "x").unwrap();
        std::os::unix::fs::symlink(dir.join("p.day"), dir.join("link.day")).unwrap();
        let found = [named("p.day"), named("gone.day"), named("link.day"), named("../p.day"), named(dir.join("p.day").to_str().unwrap())];
        std::fs::write(&text, "title = No day\n").unwrap();
        let none = lives(&picture);
        // of no use, the row has nothing to show
        let small = {
            named("p.day");
            small_pictures(&picture).is_none()
        };
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [true, false, false, false, false]);
        assert!(!none && small);
    }

    #[test]
    fn the_small_pictures_are_the_lights() {
        let all = small_pictures(&packaged("himeji.png")).unwrap();
        let mean = |p: &ColorImage| {
            p.pixels().iter().map(|c| c.r() as usize + c.g() as usize + c.b() as usize).sum::<usize>() / p.pixels().len() / 3
        };
        let [_, sunrise, day, sunset, night] = &all;
        assert!(mean(day) > mean(sunrise) && mean(day) > mean(sunset) && mean(sunrise) > mean(night) && mean(sunset) > mean(night));
        // the first has a strip of each
        for (x, of) in [(10, sunrise), (70, day), (130, sunset), (200, night)] {
            let column = |p: &ColorImage| (0..SMALL.1).map(|y| p.pixels()[y * SMALL.0 + x]).collect::<Vec<_>>();
            assert_eq!(column(&all[0]), column(of), "column {x}");
        }
    }

    #[test]
    fn a_light_is_chosen_with_the_pointer_and_with_the_keyboard() {
        let (ctx, pal, picture) = (egui::Context::default(), yggdrasil_ui::theme::palette(true), packaged("himeji.png"));
        let mut state = made(&ctx, &picture);
        let mut now = Light::Follows;
        let mut frame = |events: Vec<Event>, now: &mut Light| {
            let mut clicked = None;
            let texts = ui::headless::frame(&ctx, events, |ui| clicked = clicked.or(row(ui, &pal, &mut state, &picture, *now, false)));
            *now = clicked.unwrap_or(*now);
            (clicked, texts)
        };
        let (_, texts) = frame(vec![], &mut now);
        let words: Vec<&str> = texts.iter().map(|(t, _)| t.as_str()).collect();
        for word in CHOICES.iter().map(|c| c.1).chain(["Light", "Sunrise 7:21 AM."]) {
            assert!(words.contains(&word), "{word}: {words:?}");
        }
        for (light, name) in CHOICES.iter().rev() {
            let at = texts.iter().find(|(t, _)| t == name).unwrap().1;
            // (on the picture over the word)
            let clicked = ui::headless::click(at.center() - vec2(0.0, 40.0)).map(|e| frame(e, &mut now).0);
            assert_eq!(clicked.into_iter().flatten().collect::<Vec<_>>(), [*light], "{name}");
        }
        // Tab goes to the first, and on; Enter and Space choose
        let key = |key| {
            let of = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            vec![of(true), of(false)]
        };
        let mut press = |k| {
            let clicked = frame(key(k), &mut now).0;
            clicked.or(frame(vec![], &mut now).0)
        };
        // (the first one has just been clicked: it is chosen already)
        assert_eq!([press(K::Tab), press(K::Enter)], [None, None]);
        assert_eq!([press(K::Tab), press(K::Enter)], [None, Some(Light::Sunrise)]);
        assert_eq!([press(K::Tab), press(K::Tab), press(K::Space)], [None, None, Some(Light::Sunset)]);
    }

    #[test]
    fn a_screen_reader_hears_five_choices_and_which_one_is_made() {
        let (ctx, pal, picture) = (egui::Context::default(), yggdrasil_ui::theme::palette(true), packaged("himeji.png"));
        let mut state = made(&ctx, &picture);
        ctx.enable_accesskit();
        let out = ctx.run_ui(Default::default(), |ui| {
            row(ui, &pal, &mut state, &picture, Light::Night, false);
        });
        let nodes = out.platform_output.accesskit_update.iter().flat_map(|u| &u.nodes);
        let heard: Vec<(String, bool)> = nodes
            .filter(|(_, n)| n.role() == egui::accesskit::Role::RadioButton)
            .map(|(_, n)| (n.label().unwrap_or_default().to_string(), n.toggled() == Some(egui::accesskit::Toggled::True)))
            .collect();
        out.drop_without_applying_deltas();
        let mut want: Vec<(String, bool)> = CHOICES.iter().map(|(light, name)| (name.to_string(), *light == Light::Night)).collect();
        let mut heard = heard;
        heard.sort();
        want.sort();
        assert_eq!(heard, want);
    }

    #[test]
    fn the_sun_of_a_day_is_told_by_this_clock() {
        let on = |time: i64, (lat, lon): (f64, f64), hours: i8, clock_24h: bool| {
            let now = Moment { time, place: sky::Place::new(lat, lon).unwrap(), hours: f64::from(hours) };
            sun_on(&now, &TimeZone::fixed(jiff::tz::offset(hours)), Source::Chosen("X".into()), clock_24h)
        };
        // noon on 24 October 2026 in Athens
        let (athens, noon) = ((37.98, 23.73), 1_792_832_400);
        assert_eq!(on(noon, athens, 3, true), "Sunrise 07:42, sunset 18:35 in X, your weather city.");
        assert_eq!(on(noon, athens, 3, false), "Sunrise 7:42 AM, sunset 6:35 PM in X, your weather city.");
        // Tromsø on 21 June and on 21 December
        let tromso = (69.65, 18.96);
        assert_eq!(on(1_782_036_000, tromso, 2, true), "The sun stays up all day in X, your weather city.");
        assert_eq!(on(1_797_850_800, tromso, 1, true), "The sun stays down all day in X, your weather city.");
    }

    /// Made anew for another picture, clock, day, place and time zone, and for nothing else.
    #[test]
    fn the_row_is_made_for_what_it_shows() {
        let d = std::env::temp_dir().join(format!("ygg-wallday-key-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let files = Files { weather: d.join("weather.json"), localtime: d.join("localtime"), ..Files::system() };
        let day = jiff::civil::date(2026, 10, 24);
        let key = |clock_24h, day| Key::at(Path::new("/a.png"), clock_24h, &files, day);
        let first = key(false, day);
        assert_eq!(key(false, day), first);
        assert_ne!(key(true, day), first);
        assert_ne!(key(false, day.tomorrow().unwrap()), first);
        assert_ne!(Key::at(Path::new("/b.png"), false, &files, day), first);
        std::fs::write(&files.weather, "{}").unwrap();
        let second = key(false, day);
        assert_ne!(second, first);
        std::os::unix::fs::symlink("/usr/share/zoneinfo/UTC", &files.localtime).unwrap();
        assert_ne!(key(false, day), second);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_city_with_other_clocks_is_told() {
        // Athens in summer, Kashgar by Beijing's clock, Kiritimati (14 hours ahead, on the western half), Fiji, Sydney
        for (longitude, hours) in [(23.73, 3.0), (75.99, 8.0), (-157.4, 14.0), (178.4, 13.0), (151.21, 11.0)] {
            assert!(!elsewhere(longitude, hours), "{longitude}");
        }
        // Sydney and New York from Athens
        assert!(elsewhere(151.21, 3.0) && elsewhere(-74.0, 3.0));
    }

    /// Another picture is chosen: the row keeps its place while the small pictures of that one are made.
    #[test]
    fn the_row_stays_while_another_picture_comes() {
        let (ctx, pal, picture) = (egui::Context::default(), yggdrasil_ui::theme::palette(true), packaged("himeji.png"));
        let mut state = made(&ctx, &picture);
        let mut texts = |picture: &Path| {
            ui::headless::frame(&ctx, vec![], |ui| {
                row(ui, &pal, &mut state, picture, Light::Follows, false);
            })
        };
        let before = texts(&picture);
        assert_eq!(texts(&packaged("tono.png")), before);
        // and goes when that one's day is of no use
        while !texts(&packaged("nothing.png")).is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn a_long_name_gets_a_second_line_and_a_longer_one_is_cut() {
        let r = Rect::from_min_size(pos2(20.0, 20.0), vec2(160.0, 67.0));
        let height = |name: &str| {
            let texts = ui::headless::frame_in(&egui::Context::default(), vec2(400.0, 400.0), vec![], |ui| sign(ui, r, name));
            let (_, at) = &texts[0];
            assert!(at.right() <= r.right(), "{name}: {at:?}");
            at.height()
        };
        let one = height("Miho");
        assert_eq!(height("Hillside town"), one);
        assert_eq!(height("An island in the evening fog"), 2.0 * one);
        assert_eq!(height(&"W".repeat(60)), 2.0 * one);
    }

    #[test]
    fn it_fits_a_narrow_window() {
        let (ctx, pal, picture) = (egui::Context::default(), yggdrasil_ui::theme::palette(true), packaged("himeji.png"));
        ctx.set_pixels_per_point(1.0);
        let mut state = made(&ctx, &picture);
        for width in [260.0, 360.0, 700.0] {
            let texts = ui::headless::frame_in(&ctx, vec2(width, 2000.0), vec![], |ui| {
                row(ui, &pal, &mut state, &picture, Light::Day, false);
            });
            assert!(texts.len() >= 7 && texts.iter().all(|(_, r)| r.left() >= 0.0 && r.right() <= width), "{width}: {texts:?}");
        }
    }
}
