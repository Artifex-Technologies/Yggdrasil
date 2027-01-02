//! Appearance > Wallpaper's preview, as on a tablet: the lock screen and the desktop side by side, in the current wallpaper,
//! style (light or dark), accent colour, icon pack and lock screen design.
//!
//! The lock screen is the lock's own drawing (`yggdrasil-lock --preview`, the design in use, nothing locked); until it is
//! ready a likeness drawn here stands in. The desktop is drawn here: the wallpaper, the top bar, a window with the accent's
//! border, and the dock with the first pinned apps in the icon pack. Both are made again only when one of those changes. Below
//! them stands what the picture says of itself, if it has a text file (`yggdrasil_conf::wallfacts`).
//!
//! Under it the pictures to choose from (the one in use outlined in the accent with a tick), the folders they come from (the
//! built-in ones and folders of my own, added with the desktop's file chooser and removed again) and the slideshow: the same
//! settings file as the notch's Wallpaper section (`yggdrasil_conf::wallpapers`, wallpapers.conf), which the panel runs.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke};
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_ui::theme::Palette;

use crate::{appmgr, lock_previews, sys, ui, wallday, App};

/// What the preview is drawn from: when any of it changes, it is made again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Key {
    pub wallpaper: Option<String>,
    pub dark: bool,
    pub accent: Option<[u8; 3]>,
    pub scheme: &'static str,
    pub icon_theme: String,
    pub design: String,
}

/// The dock's apps (desktop id, icon file), found in the background.
type DockIcons = Arc<Mutex<Vec<(String, Option<PathBuf>)>>>;

/// The preview's state: the key it was made for, the lock's picture once drawn, the dock's icons.
pub struct Preview {
    pub key: Key,
    /// What the wallpaper says of itself.
    facts: Facts,
    lock_png: PathBuf,
    lock_ready: Arc<AtomicBool>,
    icons: DockIcons,
    ctx: egui::Context,
}

impl Drop for Preview {
    /// The lock's picture leaves memory with the page.
    fn drop(&mut self) {
        self.ctx.forget_image(&format!("file://{}", self.lock_png.display()));
    }
}

impl Preview {
    /// Starts making the pictures for `key` in the background.
    pub fn start(key: Key, ctx: &egui::Context) -> Preview {
        let dir = yggdrasil_conf::dirs::cache().join("wallpaper-preview");
        let lock_png = dir.join("lock.png");
        let lock_ready = Arc::new(AtomicBool::new(false));
        let icons: DockIcons = Default::default();
        let (ready, ic, out, c, k) = (lock_ready.clone(), icons.clone(), lock_png.clone(), ctx.clone(), key.clone());
        std::thread::spawn(move || {
            // the dock: the first pinned apps, each in the icon pack
            let dirs = appmgr::desktop_dirs();
            let icon = |id: &str| appmgr::icon_path(&appmgr::icon_name(id, &dirs), &k.icon_theme);
            let found: Vec<(String, Option<PathBuf>)> =
                yggdrasil_conf::dock::pinned().into_iter().take(6).map(|id| (id.clone(), icon(&id))).collect();
            *ic.lock().unwrap_or_else(|e| e.into_inner()) = found;
            c.request_repaint();
            let _ = std::fs::create_dir_all(&dir);
            let ok = lock_previews::make(&out, [640, 360], |to| lock_previews::draw(&k.design, &["--size", "1280x720"], to));
            c.forget_image(&format!("file://{}", out.display()));
            ready.store(ok, Ordering::Release);
            c.request_repaint();
        });
        let facts = key.wallpaper.as_deref().map(|w| Facts::of(std::path::Path::new(w))).unwrap_or_default();
        Preview { key, facts, lock_png, lock_ready, icons, ctx: ctx.clone() }
    }
}

/// The part of a picture of this size that the preview's desktop shows, counted from 0 to 1 each way.
fn part(facts: &Facts, size: (usize, usize)) -> Rect {
    // (the preview has the shape of this screen)
    let screen = (1920, 1080);
    let [x, y, w, h] = facts.place(size, screen).part(screen);
    let (across, down) = (|v: f64| (v / size.0.max(1) as f64) as f32, |v: f64| (v / size.1.max(1) as f64) as f32);
    Rect::from_min_size(pos2(across(x), down(y)), vec2(across(w), down(h)))
}

/// What the picture's text file says for a person to read, in lines `w` wide in the middle of the card.
fn said(ui: &mut egui::Ui, pal: &Palette, facts: &Facts, w: f32) {
    let maker = Some(&facts.maker).filter(|m| !m.is_empty()).map(|m| format!("Made by {m}")).unwrap_or_default();
    let text = |t: &str, size, color| egui::RichText::new(t).size(size).color(color);
    let lines = [
        text(&facts.title, 14.0, pal.text),
        text(&facts.place, 12.5, pal.dim),
        text(&facts.about, 12.5, pal.text),
        text(&maker, 12.5, pal.dim),
    ];
    let lines: Vec<_> = lines.into_iter().filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
        ui.vertical(|ui| {
            ui.set_max_width(w);
            for line in lines {
                ui.add(egui::Label::new(line).wrap());
            }
        });
    });
}

/// The wallpaper filling `r` (cropped to cover it), or the style's background without one.
fn wallpaper(ui: &egui::Ui, r: Rect, wall: Option<&str>, facts: &Facts, pal: &Palette) {
    let there = wall.filter(|w| std::path::Path::new(w).is_file());
    cover(ui, r, 10, there.unwrap_or_default(), facts, pal);
}

/// The picture at the path `wall` filling `r`, which has the screen's shape: what is over is cut as on the desktop. Until it is
/// loaded (and without one) there is the plain ground.
fn cover(ui: &egui::Ui, r: Rect, radius: u8, wall: &str, facts: &Facts, pal: &Palette) {
    ui.painter_at(r).rect_filled(r, CornerRadius::same(radius), pal.strip);
    if wall.is_empty() {
        return;
    }
    let image = egui::Image::new(format!("file://{wall}")).maintain_aspect_ratio(false).fit_to_exact_size(r.size()).corner_radius(radius);
    if let Ok(egui::load::TexturePoll::Ready { texture }) = image.load_for_size(ui.ctx(), r.size()) {
        image.uv(part(facts, (texture.size.x as usize, texture.size.y as usize))).paint_at(ui, r);
    }
}

fn clock(h24: bool) -> (String, String) {
    let tz = jiff::tz::TimeZone::system();
    let now = jiff::Timestamp::now().to_zoned(tz);
    (now.strftime(if h24 { "%H:%M" } else { "%-I:%M %p" }).to_string(), now.strftime(yggdrasil_conf::dates::long()).to_string())
}

/// What a file chooser is opened for.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Pick {
    Folder,
    Picture,
}

/// The desktop's file chooser (the FileChooser portal; in Yggdrasil it is Minos): Ok(None) when nothing was chosen.
pub(crate) fn pick(title: &str, what: Pick) -> Result<Option<PathBuf>, String> {
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedValue, Value};
    let unreachable = |_| "Couldn't open the file chooser.".to_string();
    let conn = zbus::blocking::Connection::session().map_err(unreachable)?;
    let token = format!("settings_pick_{}_{}", if what == Pick::Folder { "folder" } else { "picture" }, std::process::id());
    let sender = conn.unique_name().ok_or("No name on the session bus.")?.trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let proxy = zbus::blocking::Proxy::new(&conn, "org.freedesktop.portal.Desktop", request, "org.freedesktop.portal.Request")
        .map_err(unreachable)?;
    let mut answers = proxy.receive_signal("Response").map_err(unreachable)?;
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    if what == Pick::Folder {
        opts.insert("directory", Value::from(true));
        opts.insert("accept_label", Value::from("Add"));
    } else {
        let kinds = ["png", "jpg", "jpeg", "webp", "svg", "svgz"];
        let globs: Vec<(u32, String)> =
            kinds.iter().flat_map(|k| [format!("*.{k}"), format!("*.{}", k.to_uppercase())]).map(|g| (0, g)).collect();
        opts.insert("filters", Value::from(vec![("Pictures", globs)]));
        opts.insert("accept_label", Value::from("Use"));
    }
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.FileChooser"),
        "OpenFile",
        &("", title, opts),
    )
    .map_err(unreachable)?;
    let Some(msg) = answers.next() else { return Ok(None) };
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(|e| e.to_string())?;
    if code != 0 {
        return Ok(None);
    }
    let uris: Vec<String> = results.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok()).unwrap_or_default();
    Ok(yggdrasil_ui::dnd::parse_uri_list(&uris.join("\n")).into_iter().next())
}

/// The slideshow's times as the page offers them.
const EVERY_LABELS: [&str; 5] = ["5 min", "15 min", "30 min", "1 hour", "1 day"];

impl App {
    /// Appearance > Wallpaper under the preview: the pictures (the one in use marked), the folders they come from, and the
    /// slideshow. Gives the picture clicked; the folders and the slideshow are written here (wallpapers.conf).
    pub(crate) fn wallpaper_choices(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        ctx: &egui::Context,
        a: &sys::Appearance,
    ) -> Option<String> {
        let mut chosen = None;
        let mut conf = a.wall_conf.clone();
        let mut changed = false;
        let mut add = false;
        if let Some(p) = a.wall_current.as_deref().filter(|p| wallday::lives(p)) {
            if let Some(light) = wallday::row(ui, pal, &mut self.wall_light, p, conf.light(p), a.panel.clock_24h) {
                conf.set_light(p, light);
                changed = true;
            }
        }
        ui::group(ui, pal, Some("Wallpaper"), |ui| {
            ui.add_space(6.0);
            if a.wallpapers.is_empty() {
                ui.label(egui::RichText::new("No wallpapers found. Add a folder of your own below.").color(pal.dim));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
                let none = Facts::default();
                for (i, ((p, name), lives)) in a.wallpapers.iter().zip(&a.wall_names).zip(&a.wall_lives).enumerate() {
                    // (each as large from the start, whatever shape its picture has: the page would jump while they are loaded)
                    let (r, resp) = ui.allocate_exact_size(vec2(160.0, 90.0), Sense::click());
                    if ui.is_rect_visible(r) {
                        cover(ui, r, 8, &p.to_string_lossy(), a.wall_facts.get(i).unwrap_or(&none), pal);
                    }
                    let current = a.wall_current.as_deref() == Some(p.as_path());
                    resp.widget_info(|| {
                        let name = if *lives { format!("{name}, changes with the time of day") } else { name.clone() };
                        egui::WidgetInfo::selected(
                            egui::Role::Button,
                            true,
                            current,
                            if current { format!("{name}, current") } else { name },
                        )
                    });
                    if *lives {
                        wallday::sign(ui, resp.rect, name);
                    }
                    if current {
                        wallday::in_use(ui.painter(), pal, resp.rect);
                    }
                    if resp.on_hover_text(if current { format!("{name} (in use)") } else { name.clone() }).clicked() {
                        chosen = Some(p.display().to_string());
                    }
                }
            });
            ui.add_space(6.0);
        });
        let on = conf.slideshow;
        ui::group(ui, pal, Some("Folders"), |ui| {
            // with the slideshow on, a switch on each folder: whether the slideshow takes its pictures
            let in_show = |ui: &mut egui::Ui, conf: &mut yggdrasil_conf::wallpapers::Settings, f: Option<&std::path::Path>| {
                let mut inside = conf.in_slideshow(f);
                let changed = ui::switch(ui, pal, &mut inside).on_hover_text("Show these pictures in the slideshow").changed();
                ui.label(egui::RichText::new("In the slideshow").color(pal.dim));
                if changed {
                    conf.set_in_slideshow(f, inside);
                }
                changed
            };
            ui::row(ui, pal, true, "Built-in pictures", Some("The pictures that come with the system"), |ui| {
                if on && in_show(ui, &mut conf, None) {
                    changed = true;
                }
            });
            for f in a.wall_conf.folders.clone() {
                let there = f.is_dir();
                let detail = if there { f.display().to_string() } else { format!("Not found: {}", f.display()) };
                ui::row(ui, pal, false, &yggdrasil_conf::wallpapers::folder_label(&f), Some(&detail), |ui| {
                    if ui::icon_button(ui, pal, crate::icons::Icon::Trash, "Remove this folder", true, false).clicked() {
                        conf.remove_folder(&f);
                        changed = true;
                    }
                    if on && in_show(ui, &mut conf, Some(&f)) {
                        changed = true;
                    }
                });
            }
            ui::row(ui, pal, false, "Add a folder", Some("Its pictures appear with the built-in ones"), |ui| {
                if ui::quiet(ui, pal, "Add a folder…").clicked() {
                    add = true;
                }
            });
        });
        ui::group(ui, pal, Some("Slideshow"), |ui| {
            let sub = if on {
                "Changes the picture automatically, using the folders turned on above"
            } else {
                "Changes the picture automatically"
            };
            ui::row(ui, pal, true, "Slideshow", Some(sub), |ui| {
                if ui::switch(ui, pal, &mut conf.slideshow).changed() {
                    changed = true;
                }
            });
            if on {
                ui::row(ui, pal, false, "Change the picture every", Some("Waits while a game is running"), |ui| {
                    let at = yggdrasil_conf::wallpapers::EVERY.iter().position(|e| *e == conf.every).unwrap_or(2);
                    if let Some(i) = ui::segmented(ui, pal, &EVERY_LABELS, at) {
                        conf.every = yggdrasil_conf::wallpapers::EVERY[i];
                        changed = true;
                    }
                });
            }
        });
        if changed {
            if let Some(ap) = self.data.appearance.as_mut() {
                ap.wall_conf = conf.clone(); // shown at once; read again once it is written
            }
            let was = a.wall_conf.clone();
            self.change(ctx, move || conf.save(&was));
        }
        if add {
            self.change(ctx, || {
                let Some(dir) = pick("Add a folder of wallpapers", Pick::Folder)? else { return Ok(()) };
                let was = yggdrasil_conf::wallpapers::Settings::load();
                let mut c = was.clone();
                if c.add_folder(&dir) {
                    c.save(&was)
                } else {
                    Err(format!("Couldn't add {}. It's already listed, or it isn't a folder.", dir.display()))
                }
            });
        }
        chosen
    }

    /// The preview card at the top of Appearance > Wallpaper.
    pub(crate) fn wallpaper_preview(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, a: &sys::Appearance) {
        let key = Key {
            wallpaper: yggdrasil_conf::wallpaper(),
            dark: a.dark,
            accent: a.accent,
            scheme: a.scheme,
            icon_theme: a.icon_theme.clone(),
            design: yggdrasil_conf::lock::chosen().into(),
        };
        if self.wall_preview.as_ref().is_none_or(|p| p.key != key) {
            self.wall_preview = Some(Preview::start(key.clone(), ctx));
        }
        let Some(pv) = &self.wall_preview else { return };
        let accent = pal.accent;
        let (time, date) = clock(a.panel.clock_24h);
        ui::group(ui, pal, None, |ui| {
            ui.add_space(10.0);
            let gap = 16.0;
            let w = ((ui.available_width() - gap) / 2.0).min(330.0);
            let size = vec2(w, w * 9.0 / 16.0);
            ui.horizontal(|ui| {
                let total = 2.0 * w + gap;
                ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                // the lock screen: the lock's own drawing once made, a likeness until then
                ui.vertical(|ui| {
                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                    if pv.lock_ready.load(Ordering::Acquire) && pv.lock_png.is_file() {
                        egui::Image::new(format!("file://{}", pv.lock_png.display()))
                            .fit_to_exact_size(size)
                            .corner_radius(10)
                            .paint_at(ui, r);
                    } else {
                        wallpaper(ui, r, key.wallpaper.as_deref(), &pv.facts, pal);
                        let p = ui.painter_at(r);
                        p.rect_filled(r, CornerRadius::same(10), Color32::from_black_alpha(90));
                        // (it is a picture: a font with high lines does not make its words larger)
                        let font = |size: f32| {
                            let line = ui.fonts_mut(|f| f.row_height(&FontId::proportional(size)));
                            FontId::proportional(size * (size * 1.2 / line).min(1.0))
                        };
                        p.text(r.center_top() + vec2(0.0, r.height() * 0.32), Align2::CENTER_CENTER, &time, font(w * 0.14), Color32::WHITE);
                        p.text(
                            r.center_top() + vec2(0.0, r.height() * 0.46),
                            Align2::CENTER_CENTER,
                            &date,
                            font(w * 0.04),
                            Color32::from_white_alpha(220),
                        );
                        let field = Rect::from_center_size(r.center_top() + vec2(0.0, r.height() * 0.68), vec2(w * 0.42, w * 0.06));
                        p.rect_filled(field, CornerRadius::same(20), Color32::from_black_alpha(110));
                        p.rect_stroke(field, CornerRadius::same(20), Stroke::new(1.5, accent), egui::StrokeKind::Inside);
                    }
                    ui.add_space(4.0);
                    ui.allocate_ui(vec2(w, 18.0), |ui| {
                        ui.centered_and_justified(|ui| ui.label(egui::RichText::new("Lock screen").size(12.5).color(pal.dim)));
                    });
                });
                ui.add_space(gap);
                // the desktop: wallpaper, top bar, a window with the accent's border, the dock
                ui.vertical(|ui| {
                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                    wallpaper(ui, r, key.wallpaper.as_deref(), &pv.facts, pal);
                    let p = ui.painter_at(r);
                    let bar = Rect::from_min_size(r.min, vec2(r.width(), r.height() * 0.06));
                    p.rect_filled(bar, CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }, pal.bg.gamma_multiply(0.85));
                    p.circle_filled(pos2(bar.left() + bar.height() * 0.9, bar.center().y), bar.height() * 0.28, accent);
                    p.text(
                        pos2(bar.right() - 8.0, bar.center().y),
                        Align2::RIGHT_CENTER,
                        &time,
                        FontId::proportional(bar.height() * 0.6),
                        pal.text,
                    );
                    let win =
                        Rect::from_min_size(r.min + vec2(r.width() * 0.2, r.height() * 0.17), vec2(r.width() * 0.6, r.height() * 0.52));
                    p.rect_filled(win, CornerRadius::same(6), pal.bg);
                    let side = Rect::from_min_size(win.min, vec2(win.width() * 0.28, win.height()));
                    p.rect_filled(side, CornerRadius { nw: 6, ne: 0, sw: 6, se: 0 }, pal.sidebar);
                    p.rect_stroke(win, CornerRadius::same(6), Stroke::new(1.5, accent), egui::StrokeKind::Inside);
                    let pill = Rect::from_min_size(side.min + vec2(4.0, 10.0), vec2(side.width() - 8.0, win.height() * 0.1));
                    p.rect_filled(pill, CornerRadius::same(4), accent);
                    for k in 0..3 {
                        let row = Rect::from_min_size(
                            win.min + vec2(side.width() + 8.0, 10.0 + k as f32 * win.height() * 0.22),
                            vec2(win.width() * 0.62, win.height() * 0.16),
                        );
                        p.rect_filled(row, CornerRadius::same(4), pal.field);
                    }
                    let icons = pv.icons.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let n = icons.len().max(4) as f32;
                    let cell = r.height() * 0.1;
                    let dock =
                        Rect::from_center_size(pos2(r.center().x, r.bottom() - cell * 0.9), vec2(n * cell * 1.2 + cell * 0.4, cell * 1.3));
                    p.rect_filled(dock, CornerRadius::same(8), pal.bg.gamma_multiply(0.85));
                    for (i, (id, icon)) in icons.iter().enumerate() {
                        let c = pos2(dock.left() + cell * 0.2 + cell * 1.2 * (i as f32 + 0.5), dock.center().y);
                        let ir = Rect::from_center_size(c, vec2(cell, cell));
                        match icon {
                            Some(path) => {
                                egui::Image::new(format!("file://{}", path.display())).fit_to_exact_size(ir.size()).paint_at(ui, ir)
                            }
                            None => {
                                let fill = pal.bg.blend(accent.gamma_multiply(0.6));
                                p.rect_filled(ir, CornerRadius::same(4), fill);
                                let l: String = id.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                                p.text(c, Align2::CENTER_CENTER, l, FontId::proportional(cell * 0.55), pal.on(fill));
                            }
                        }
                    }
                    ui.add_space(4.0);
                    ui.allocate_ui(vec2(w, 18.0), |ui| {
                        ui.centered_and_justified(|ui| ui.label(egui::RichText::new("Desktop").size(12.5).color(pal.dim)));
                    });
                });
            });
            said(ui, pal, &pv.facts, 2.0 * w + gap);
            ui.add_space(6.0);
        });
        ui::footnote(
            ui,
            pal,
            "These previews use your wallpaper, style, accent color, icons, and lock screen design. They update when you change one of \
             them.",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texts a drawing of `facts` gives, top to bottom.
    fn drawn(facts: &Facts) -> Vec<String> {
        let pal = yggdrasil_ui::theme::palette(true);
        let texts = ui::headless::frame(&egui::Context::default(), vec![], |ui| said(ui, &pal, facts, 676.0));
        texts.into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn what_a_picture_says_of_itself_stands_below_the_preview() {
        let facts = Facts::parse(
            "title = Himeji\nplace = Himeji, Hyogo Prefecture\nfigure = Osakabe\nabout = A white castle.\nmaker = Somebody\nmiddle = 5",
        );
        assert_eq!(drawn(&facts), ["Himeji", "Himeji, Hyogo Prefecture", "A white castle.", "Made by Somebody"]);
        // what is not said takes no line, and nothing at all is there without a word
        assert_eq!(drawn(&Facts::parse("about = A white castle.")), ["A white castle."]);
        assert_eq!(drawn(&Facts::parse("enlarge = whole\nmiddle = 5\nlicense = MPL-2.0")), [""; 0]);
    }

    /// A preview made before, for the same key: nothing is started.
    fn made(a: &sys::Appearance, ctx: &egui::Context) -> Preview {
        Preview {
            key: Key {
                wallpaper: yggdrasil_conf::wallpaper(),
                dark: a.dark,
                accent: a.accent,
                scheme: a.scheme,
                icon_theme: a.icon_theme.clone(),
                design: yggdrasil_conf::lock::chosen().into(),
            },
            facts: Facts::parse("title = Himeji\nabout = A white castle."),
            lock_png: "/nothing/lock.png".into(),
            lock_ready: Default::default(),
            icons: Default::default(),
            ctx: ctx.clone(),
        }
    }

    /// The preview's clock is the bar's: 24-hour time, or with AM and PM.
    #[test]
    fn the_previews_clock_is_the_one_chosen() {
        for clock_24h in [true, false] {
            let (mut app, pal, ctx) = (App::bare(), yggdrasil_ui::theme::palette(true), egui::Context::default());
            let mut a = sys::Appearance::default();
            a.panel.clock_24h = clock_24h;
            app.wall_preview = Some(made(&a, &ctx));
            let out = ctx.run_ui(Default::default(), |ui| {
                let c = ui.ctx().clone();
                app.wallpaper_preview(ui, &pal, &c, &a);
            });
            let texts: Vec<String> = out
                .shapes
                .iter()
                .filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None })
                .collect();
            out.drop_without_applying_deltas();
            let halves = texts.iter().any(|t| t.contains(" AM") || t.contains(" PM"));
            assert_eq!(halves, !clock_24h, "{texts:?}");
        }
    }

    /// The small window's border goes around all of it: nothing of the window is drawn over it.
    #[test]
    fn the_previews_window_has_its_border_all_round() {
        let (mut app, pal, ctx) = (App::bare(), yggdrasil_ui::theme::palette(true), egui::Context::default());
        let a = sys::Appearance::default();
        app.wall_preview = Some(made(&a, &ctx));
        let out = ctx.run_ui(Default::default(), |ui| {
            let c = ui.ctx().clone();
            app.wallpaper_preview(ui, &pal, &c, &a);
        });
        let rects: Vec<_> =
            out.shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = &s.shape { Some(r.clone()) } else { None }).collect();
        out.drop_without_applying_deltas();
        let border = rects.iter().rposition(|r| r.stroke == Stroke::new(1.5, pal.accent)).unwrap();
        let over =
            rects[border + 1..].iter().find(|r| r.rect.left() < rects[border].rect.left() + 1.0 && r.rect.intersects(rects[border].rect));
        assert!(over.is_none(), "{over:?} is over {:?}", rects[border].rect);
        let side = rects.iter().position(|r| r.fill == pal.sidebar && r.rect.min == rects[border].rect.min);
        assert!(side.is_some_and(|i| i < border), "the window's own list is there, and under the border");
    }

    #[test]
    fn the_page_shows_what_the_picture_in_use_says_of_itself() {
        let (mut app, pal, ctx) = (App::bare(), yggdrasil_ui::theme::palette(true), egui::Context::default());
        let a = sys::Appearance::default();
        app.wall_preview = Some(made(&a, &ctx));
        let texts = ui::headless::frame(&ctx, vec![], |ui| {
            let c = ui.ctx().clone();
            app.wallpaper_preview(ui, &pal, &c, &a);
        });
        for said in ["Himeji", "A white castle."] {
            assert!(texts.iter().any(|(t, _)| t == said), "{texts:?}");
        }
    }

    #[test]
    fn the_previews_desktop_shows_the_part_of_the_picture_a_screen_shows() {
        let of = |facts: &str, size| {
            let r = part(&Facts::parse(facts), size);
            [r.left() * size.0 as f32, r.top() * size.1 as f32, r.width() * size.0 as f32, r.height() * size.1 as f32].map(f32::round)
        };
        assert_eq!(of("enlarge = whole\nmiddle = 558\nmiddle_down = 143", (860, 360)), [220.0, 0.0, 640.0, 360.0]);
        // a photo is cut on both sides alike, and never pressed together
        assert_eq!(of("", (4000, 3000)), [0.0, 375.0, 4000.0, 2250.0]);
        assert_eq!(of("", (3440, 1440)), [440.0, 0.0, 2560.0, 1440.0]);
        assert_eq!(of("", (1600, 900)), [0.0, 0.0, 1600.0, 900.0]);
        // and that part is what is painted
        let (ctx, facts) = (egui::Context::default(), Facts::parse("middle = 558"));
        ctx.add_texture_loader(Arc::new(Painted));
        let out = ctx.run_ui(Default::default(), |ui| {
            let pal = yggdrasil_ui::theme::palette(true);
            wallpaper(
                ui,
                Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 180.0)),
                Some(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")),
                &facts,
                &pal,
            );
        });
        let uv = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Rect(r) => r.brush.as_ref().map(|b| b.uv),
            _ => None,
        });
        out.drop_without_applying_deltas();
        assert_eq!(uv, Some(part(&facts, (860, 360))));
    }

    /// Says of every picture that it is there, 860 x 360 points large.
    struct Painted;

    impl egui::load::TextureLoader for Painted {
        fn id(&self) -> &str {
            "painted"
        }
        fn load(&self, _: &egui::Context, _: &str, _: egui::TextureOptions, _: egui::SizeHint) -> egui::load::TextureLoadResult {
            Ok(egui::load::TexturePoll::Ready { texture: (egui::TextureId::default(), vec2(860.0, 360.0)).into() })
        }
        fn forget(&self, _: &str) {}
        fn forget_all(&self) {}
        fn byte_size(&self) -> usize {
            0
        }
    }

    #[test]
    fn the_pictures_go_by_what_they_are_called() {
        let a = sys::Appearance {
            wallpapers: ["/w/himeji.png", "/w/sea.jpg"].map(PathBuf::from).to_vec(),
            wall_names: ["Himeji Castle", "sea"].map(String::from).to_vec(),
            wall_lives: vec![true, false],
            wall_current: Some("/w/himeji.png".into()),
            ..Default::default()
        };
        let (mut app, pal, ctx) = (App::bare(), yggdrasil_ui::theme::palette(true), egui::Context::default());
        ctx.enable_accesskit();
        let out = ctx.run_ui(Default::default(), |ui| {
            let c = ui.ctx().clone();
            assert_eq!(app.wallpaper_choices(ui, &pal, &c, &a), None);
        });
        let labels: Vec<String> =
            out.platform_output.accesskit_update.iter().flat_map(|u| &u.nodes).filter_map(|(_, n)| n.label().map(str::to_owned)).collect();
        out.drop_without_applying_deltas();
        for name in ["Himeji Castle, changes with the time of day, current", "sea"] {
            assert!(labels.contains(&name.into()), "{labels:?}");
        }
    }

    #[test]
    fn a_picture_has_the_same_place_before_and_after_it_is_loaded() {
        let names: Vec<String> = (0..9).map(|i| format!("Picture {i}")).collect();
        let a = sys::Appearance {
            wallpapers: names.iter().map(|n| PathBuf::from(format!("/w/{n}.png"))).collect(),
            wall_lives: vec![false; names.len()],
            wall_names: names,
            ..Default::default()
        };
        let places = |loaded: bool| {
            let (mut app, pal, ctx) = (App::bare(), yggdrasil_ui::theme::palette(true), egui::Context::default());
            ctx.enable_accesskit();
            if loaded {
                ctx.add_texture_loader(Arc::new(Painted));
            }
            let out = ctx.run_ui(Default::default(), |ui| {
                let c = ui.ctx().clone();
                app.wallpaper_choices(ui, &pal, &c, &a);
            });
            let nodes = out.platform_output.accesskit_update.iter().flat_map(|u| &u.nodes);
            let at: Vec<_> = nodes
                .filter(|(_, n)| n.label().is_some_and(|l| l.starts_with("Picture ")))
                .map(|(_, n)| n.bounds().map(|b| [b.x0, b.y0, b.x1 - b.x0, b.y1 - b.y0]).unwrap())
                .collect();
            out.drop_without_applying_deltas();
            at
        };
        let before = places(false);
        assert!(before.len() == 9 && before.iter().all(|r| r[2..] == [160.0, 90.0]), "{before:?}");
        assert_eq!(places(true), before);
    }

    #[test]
    fn a_picture_with_a_day_has_its_lights_and_a_sign_and_another_looks_as_before() {
        let (mut app, pal, ctx) = (App::bare(), yggdrasil_ui::theme::palette(true), egui::Context::default());
        let packaged = |n: &str| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../wallpapers")).join(n);
        let mut a = sys::Appearance {
            wallpapers: ["himeji.png", "tono.png"].map(packaged).to_vec(),
            wall_names: ["Himeji Castle", "Tono"].map(String::from).to_vec(),
            wall_lives: vec![true, false],
            wall_current: Some(packaged("tono.png")),
            ..Default::default()
        };
        let mut words = |a: &sys::Appearance| -> Vec<String> {
            let texts = ui::headless::frame(&ctx, vec![], |ui| {
                let c = ui.ctx().clone();
                assert_eq!(app.wallpaper_choices(ui, &pal, &c, a), None);
            });
            texts.into_iter().map(|(t, _)| t).collect()
        };
        let before = words(&a);
        // the title stands on the one that lives
        assert!(before.contains(&"Himeji Castle".into()) && !before.contains(&"Tono".into()), "{before:?}");
        assert!(!before.contains(&"Light".into()), "{before:?}");
        a.wall_current = Some(packaged("himeji.png"));
        // (its small pictures are made on another thread)
        while !words(&a).contains(&"Follows the day".into()) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(words(&a)
            .iter()
            .any(|w| w.contains("Choose a city in Weather") || w.contains("weather city") || w.contains("in Weather.")));
    }

    #[test]
    fn a_change_to_any_part_makes_the_preview_again() {
        let a = Key { design: "zen".into(), ..Default::default() };
        assert_ne!(a, Key { accent: Some([1, 2, 3]), ..a.clone() });
        assert_ne!(a, Key { scheme: "aizome", ..a.clone() });
    }

    /// Drawn as small as it is shown, the parts of the lock screen stood elsewhere than on a screen: the picture is a screen's, made
    /// small. (In a process of its own, which finds a stand-in for the lock.)
    #[test]
    fn the_previews_lock_screen_is_a_screens() {
        const APART: &str = "YGG_SETTINGS_WALL_PREVIEW";
        if let Some(dir) = std::env::var_os(APART) {
            let pv = Preview::start(Key { design: "split".into(), ..Key::default() }, &egui::Context::default());
            let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !pv.lock_ready.load(Ordering::Acquire) && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(image::image_dimensions(&pv.lock_png).unwrap(), (640, 360));
            let asked = std::fs::read_to_string(PathBuf::from(dir).join("asked")).unwrap();
            assert!(asked.starts_with("--preview split --size 1280x720 --out "), "{asked}");
            return;
        }
        let dir = std::env::temp_dir().join(format!("yggdrasil-settings-wall-preview-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        image::RgbImage::new(1280, 720).save(dir.join("screen.png")).unwrap();
        let (text, lock) = (dir.join("text"), dir.join("bin/yggdrasil-lock"));
        let script = "#!/bin/sh\necho \"$@\" > \"$HOME/asked\"\nfor to; do :; done\n/usr/bin/cp \"$HOME/screen.png\" \"$to\"\n";
        std::fs::write(&text, script).unwrap();
        // (this process never holds it open for writing, which a parallel test's start would inherit)
        assert!(std::process::Command::new("install").args(["-m", "755"]).args([&text, &lock]).status().unwrap().success());
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "wallpaper::tests::the_previews_lock_screen_is_a_screens", "--nocapture"])
            .env_clear()
            .envs([(APART, dir.clone()), ("HOME", dir.clone()), ("PATH", dir.join("bin"))])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
