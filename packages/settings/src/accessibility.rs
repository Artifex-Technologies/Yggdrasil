//! Settings > Accessibility: what Yggdrasil can really do today, in its compositor and in its own apps.
//!
//! - Text and control size, High contrast (a black-and-white palette for the egui apps) and Reduce motion (panel.conf: the
//!   egui apps within a second, the panel as the file is written, the lock screen as it locks; Reduce motion also turns the
//!   compositor's window animations off).
//! - Zoom: the magnifier around the pointer (the compositor's `zoom`, through yggdrasil-wm), the same one Super+Alt+= / - / 0
//!   change.
//! - Pointer size (`ygg-theme cursor-size`: the compositor at once, programs as they start, everything at the next sign-in).
//! - Colour filters: greyscale and three for colour blindness (panel.conf's `color_filter`), which the compositor draws every
//!   screen through as the file is written (its packages/compositor/src/filter.rs: the GPU's own colour matrix where it has
//!   one, else a shader). Software drawing (Safe Mode) shows none: the page says so.
//! - Links to key repeat (Keyboard) and the on-screen keyboard (tablet mode, Displays).
//! - "Use these at the login screen too": the login screen cannot read anyone's home folder, so this hands it the text size
//!   and high contrast (yggdrasil_conf::greeter) through the root helper the panel already uses for the login screen's main
//!   display (`pkexec /usr/lib/yggdrasil/greeter-display --accessibility SIZE on|off`; polkit: yes without a password for an
//!   account signed in here), again whenever either changes while it is on; off removes the login screen's copy.
//!
//! Left out because nothing can do them yet: sticky, slow and bounce keys, mono audio (PipeWire needs a filter chain set up for
//! it).

use eframe::egui;
use yggdrasil_conf::greeter::{self, Access};
use yggdrasil_conf::ColorFilter;
use yggdrasil_ui::theme::Palette;

use crate::{loading, peripherals, sys, ui, App, Page};

/// A colour filter's title and what it is for.
pub fn filter_words(f: ColorFilter) -> (&'static str, &'static str) {
    match f {
        ColorFilter::None => ("Off", "For colour blindness, or to see the screen in grey"),
        ColorFilter::Greyscale => ("Greyscale", "Shades of grey only"),
        ColorFilter::Protanopia => ("Red-green (protanopia)", "Reds made easier to tell from greens"),
        ColorFilter::Deuteranopia => ("Green-red (deuteranopia)", "Greens made easier to tell from reds"),
        ColorFilter::Tritanopia => ("Blue-yellow (tritanopia)", "Blues made easier to tell from yellows"),
    }
}

/// The pointer sizes ygg-theme takes.
pub const CURSOR_SIZES: [u32; 5] = [24, 32, 48, 64, 96];

/// The magnifier's zoom around the pointer, now (the compositor's, through yggdrasil-wm).
pub fn set_zoom(z: f32) -> Result<(), String> {
    match sys::desk() {
        Some(d) => {
            d.set_zoom(z);
            Ok(())
        }
        None => Err("No compositor to zoom with.".into()),
    }
}

/// What the page reads when it opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The magnifier works: Yggdrasil's compositor runs (with a fixture: as if it did).
    pub zoom_works: bool,
    pub zoom: f32,
    pub cursor_size: u32,
    /// The on-screen keyboard (wvkbd) is installed.
    pub osk: bool,
    /// The login screen's copy of the text size and high contrast, when someone shared theirs (the latest one wins).
    pub greeter: Option<Access>,
}

/// What hands the login screen this account's text size and high contrast (`Some`), or takes them back (`None`): pkexec,
/// the login screen's root helper and its arguments.
pub fn login_screen_command(a: Option<&Access>) -> Vec<String> {
    let mut cmd = vec!["pkexec".to_string(), yggdrasil_conf::display::SYSTEM_HELPER.to_string()];
    cmd.extend(greeter::helper_args(a));
    cmd
}

/// Runs `login_screen_command`.
pub fn share_with_login_screen(a: Option<&Access>) -> Result<(), String> {
    let cmd = login_screen_command(a);
    let args: Vec<&str> = cmd[1..].iter().map(String::as_str).collect();
    sys::act(&cmd[0], &args)
}

pub fn load() -> State {
    let fixture = crate::fixture::get().is_some();
    let (zoom_works, zoom) = match sys::desk() {
        Some(d) => (true, d.zoom().unwrap_or(1.0)),
        None => (fixture, 1.0),
    };
    State {
        zoom_works,
        zoom,
        cursor_size: sys::run("ygg-theme", &["cursor-size"]).and_then(|s| s.trim().parse().ok()).unwrap_or(24),
        osk: std::path::Path::new("/usr/bin/wvkbd-mobintl").exists(),
        greeter: greeter::load(std::path::Path::new(greeter::SYSTEM_PATH), 0),
    }
}

impl App {
    pub(crate) fn page_accessibility(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(st) = self.data.access.clone() else { return loading(ui) };
        let was = yggdrasil_conf::PanelConf::load();
        let mut conf = was;
        let mut conf_changed = false;
        // the compositor is to read the file again at once (reduce motion: its window animations; a colour filter)
        let mut reload = false;
        // the text size or high contrast changed (what the login screen's copy holds)
        let mut look_changed = false;
        let mut contrast_changed = false;
        let mut login_screen: Option<bool> = None;
        let mut zoom: Option<f32> = None;
        let mut size: Option<u32> = None;
        ui::group(ui, pal, Some("Vision"), |ui| {
            let sizes = ["100%", "125%", "150%", "200%"];
            let cur = match conf.text_scale {
                0..=112 => 0,
                113..=137 => 1,
                138..=174 => 2,
                _ => 3,
            };
            ui::row(
                ui,
                pal,
                true,
                "Text and control size",
                Some("Everything in the desktop's own apps (Settings, Minos, Calculator, the password box), the bar and its menus (up to 175 %), and the lock screen"),
                |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &sizes, cur) {
                        conf.text_scale = [100, 125, 150, 200][i];
                        conf_changed = true;
                        look_changed = true;
                    }
                },
            );
            ui::row(
                ui,
                pal,
                false,
                "High contrast",
                Some("Black and white with strong lines in the desktop's own apps, the bar and its menus, and the lock screen; the accent is made bright or dark enough to read"),
                |ui| {
                    if ui::switch(ui, pal, &mut conf.high_contrast).changed() {
                        conf_changed = true;
                        look_changed = true;
                        contrast_changed = true;
                    }
                },
            );
            let (title, about) = filter_words(conf.color_filter);
            ui::row(ui, pal, false, "Colour filters", Some(about), |ui| {
                egui::ComboBox::from_id_salt("colour-filter").selected_text(title).width(220.0_f32.min(ui.available_width())).show_ui(
                    ui,
                    |ui| {
                        for f in ColorFilter::ALL {
                            if ui.selectable_label(f == conf.color_filter, filter_words(f).0).clicked() && f != conf.color_filter {
                                conf.color_filter = f;
                                conf_changed = true;
                                reload = true;
                            }
                        }
                    },
                );
            });
            ui::row(ui, pal, false, "Pointer size", None, |ui| {
                let labels: Vec<String> = CURSOR_SIZES.iter().map(|s| s.to_string()).collect();
                let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                let sel = CURSOR_SIZES.iter().position(|&s| s == st.cursor_size).unwrap_or(0);
                if let Some(i) = ui::segmented(ui, pal, &labels, sel) {
                    size = Some(CURSOR_SIZES[i]);
                }
            });
            if st.zoom_works {
                ui::row(
                    ui,
                    pal,
                    false,
                    "Zoom",
                    Some("Magnifies around the pointer. Super+Alt+= zooms in, Super+Alt+- out, Super+Alt+0 off"),
                    |ui| {
                        let mut z = self.zoom_drag.unwrap_or(st.zoom);
                        // half steps, shown as they are (2.5×), as Super+Alt+= and - step
                        let r = ui
                            .scope(|ui| {
                                ui.spacing_mut().slider_width = (ui.available_width() * 0.55).clamp(120.0, 260.0);
                                let v = &mut ui.style_mut().visuals;
                                v.widgets.inactive.bg_fill = pal.hover;
                                v.selection.bg_fill = pal.accent;
                                ui.add(egui::Slider::new(&mut z, 1.0..=8.0).step_by(0.5).trailing_fill(true).fixed_decimals(1).suffix("×"))
                            })
                            .inner;
                        if r.changed() {
                            self.zoom_drag = Some((z * 2.0).round() / 2.0);
                        }
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            zoom = Some((z * 2.0).round() / 2.0);
                        }
                    },
                );
            }
        });
        ui::group(ui, pal, Some("Motion"), |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Reduce motion",
                Some("No fades or slides in the desktop's own apps and the bar's menus, and no window animations"),
                |ui| {
                    if ui::switch(ui, pal, &mut conf.reduce_motion).changed() {
                        conf_changed = true;
                        reload = true;
                    }
                },
            );
        });
        ui::group(ui, pal, Some("Login screen"), |ui| {
            let mut on = st.greeter.is_some();
            ui::row(
                ui,
                pal,
                true,
                "Use these at the login screen too",
                Some("Your text size and high contrast for everyone at the login screen; the latest one to turn this on wins"),
                |ui| {
                    if ui::switch(ui, pal, &mut on).changed() {
                        login_screen = Some(on);
                    }
                },
            );
        });
        let mut open: Option<Page> = None;
        ui::group(ui, pal, Some("Keyboard"), |ui| {
            if ui::nav_row(ui, pal, true, "Key repeat", Some("How soon and how fast a held key repeats: under Keyboard"), |_| {}) {
                open = Some(Page::Peripherals);
            }
            if st.osk
                && ui::nav_row(
                    ui,
                    pal,
                    false,
                    "On-screen keyboard",
                    Some("Shows in tablet mode while no keyboard is plugged in: under Displays"),
                    |_| {},
                )
            {
                open = Some(Page::Displays);
            }
        });
        // the screen reader's key is said only where Orca is installed
        let reader = if crate::tools_ui::installed("orca") { " Super+Alt+S starts or stops the screen reader (Orca)." } else { "" };
        ui::footnote(
            ui,
            pal,
            &format!(
                "Colour filters need the graphics card's drawing: in Safe Mode, or wherever the desktop draws in software, they \
                 are not shown. Not here yet: sticky, slow and bounce keys, and mono audio.{reader}"
            ),
        );
        // while the login screen uses this account's choice, it follows each change
        let reshare = look_changed && st.greeter.is_some() && login_screen.is_none();
        if conf_changed {
            self.change(ctx, move || {
                conf.save(&was)?;
                // the compositor reads the file again now (it would within a tenth of a second by itself)
                if reload {
                    if let Some(d) = sys::desk() {
                        d.reload()?;
                    }
                }
                if reshare {
                    share_with_login_screen(Some(&Access::of(&conf)))?;
                }
                // the window buttons GTK programs draw themselves have a high-contrast look too
                if contrast_changed {
                    sys::act("ygg-theme", &["buttons"])?;
                }
                Ok(())
            });
        }
        if let Some(on) = login_screen {
            let a = Access::of(&conf);
            self.change(ctx, move || share_with_login_screen(on.then_some(&a)));
        }
        if let Some(n) = size {
            let arg = n.to_string();
            self.change(ctx, move || sys::act("ygg-theme", &["cursor-size", &arg]));
        }
        if let Some(z) = zoom {
            self.zoom_drag = None;
            self.change(ctx, move || set_zoom(z));
        }
        match open {
            Some(Page::Peripherals) => {
                self.rewind(Page::Peripherals);
                self.peri.sub = peripherals::Sub::Keyboard;
                self.open_page(Page::Peripherals, ctx);
            }
            Some(p) => self.open_page(p, ctx),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_screen_gets_the_text_size_and_contrast_through_its_helper() {
        let a = Access { text_scale: 150, high_contrast: true };
        assert_eq!(
            login_screen_command(Some(&a)),
            ["pkexec", "/usr/lib/yggdrasil/greeter-display", "--accessibility", "150", "on"].map(String::from)
        );
        assert_eq!(
            login_screen_command(None),
            ["pkexec", "/usr/lib/yggdrasil/greeter-display", "--accessibility", "off"].map(String::from)
        );
        let mut c = yggdrasil_conf::PanelConf::default();
        (c.text_scale, c.high_contrast) = (200, false);
        assert_eq!(Access::of(&c), Access { text_scale: 200, high_contrast: false });
    }

    #[test]
    fn every_colour_filter_has_a_title_of_its_own_and_says_what_it_is_for() {
        let titles: std::collections::HashSet<&str> = ColorFilter::ALL.iter().map(|f| filter_words(*f).0).collect();
        assert_eq!(titles.len(), ColorFilter::ALL.len());
        assert!(ColorFilter::ALL.iter().all(|f| !filter_words(*f).1.is_empty()));
        assert_eq!(filter_words(ColorFilter::None).0, "Off");
    }
}
