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
//! - Sticky, slow and bounce keys and mouse keys (input.conf's, which the compositor reads as they are changed: its
//!   packages/compositor/src/accesskeys.rs).
//! - Mono audio: WirePlumber's own setting for every output (`wpctl settings`), at once and kept by it.
//! - Links to key repeat (Keyboard) and the on-screen keyboard (tablet mode, Displays).
//! - "Use these at the login screen too": the login screen cannot read anyone's home folder, so this hands it the text size
//!   and high contrast (yggdrasil_conf::greeter) through the root helper the panel already uses for the login screen's main
//!   display (`pkexec /usr/lib/yggdrasil/greeter-display --accessibility SIZE on|off`; polkit: yes without a password for an
//!   account signed in here), again whenever either changes while it is on; off removes the login screen's copy.

use eframe::egui;
use yggdrasil_conf::greeter::{self, Access};
use yggdrasil_conf::ColorFilter;
use yggdrasil_ui::theme::Palette;
use yggdrasil_wm::input::{InputConf, Keys, DEFAULT_KEY_WAIT};

use crate::{loading, peripherals, sys, ui, App, Page};

/// A colour filter's title and what it is for.
pub fn filter_words(f: ColorFilter) -> (&'static str, &'static str) {
    match f {
        ColorFilter::None => ("Off", "For color blindness, or to see the screen in gray"),
        ColorFilter::Greyscale => ("Grayscale", "Shades of gray only"),
        ColorFilter::Protanopia => ("Red-green (protanopia)", "Makes reds easier to tell from greens"),
        ColorFilter::Deuteranopia => ("Green-red (deuteranopia)", "Makes greens easier to tell from reds"),
        ColorFilter::Tritanopia => ("Blue-yellow (tritanopia)", "Makes blues easier to tell from yellows"),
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
        None => Err("Zoom isn't available right now.".into()),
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
    /// The login screen's copy of these settings, when someone shared theirs (the latest one wins).
    pub greeter: Option<Access>,
    pub keys: Keys,
    /// Both channels in both ears; None where the sound server has no such setting.
    pub mono: Option<bool>,
}

/// WirePlumber's setting for mono outputs.
const MONO: &str = "node.features.audio.mono";

/// Its value from `wpctl settings KEY`: "Value: true (Saved: true)".
fn mono_from(out: &str) -> Option<bool> {
    out.lines().find_map(|l| l.trim().strip_prefix("Value:")).and_then(|v| v.split_whitespace().next()).and_then(|v| v.parse().ok())
}

/// Puts the keys' settings into input.conf as it is now, and the compositor reads it again.
fn set_keys(keys: Keys) -> Result<(), String> {
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is changed.".into());
    }
    InputConf { keys, ..InputConf::load() }.save()?;
    sys::desk().map_or(Ok(()), |d| d.reload())
}

/// A switch for a key that waits, and its time in milliseconds while it is on.
fn wait_row(ui: &mut egui::Ui, pal: &Palette, title: &str, about: &str, wait: &mut Option<u32>) -> bool {
    let mut changed = false;
    ui::row(ui, pal, false, title, Some(about), |ui| {
        let mut on = wait.is_some();
        if ui::switch(ui, pal, &mut on).changed() {
            *wait = on.then_some(DEFAULT_KEY_WAIT);
            changed = true;
        }
    });
    if let Some(ms) = *wait {
        ui::row(ui, pal, false, &format!("{title}: time"), None, |ui| {
            let mut v = ms as f32;
            let r = ui::slider_range(ui, pal, &mut v, 100.0..=1000.0, " ms");
            if peripherals::released(&r) {
                *wait = Some(v.round() as u32);
                changed = true;
            }
        });
    }
    changed
}

/// This account's choice as the login screen takes it: its look, and what is heard of its keyboard. (Mouse keys are not among it:
/// the login screen has no pointer of its own to move, and needs none.)
fn for_login_screen(conf: &yggdrasil_conf::PanelConf, keys: Keys) -> Access {
    let ms = |w: Option<u32>| w.and_then(|ms| u16::try_from(ms).ok());
    Access { sticky_keys: keys.sticky, slow_keys: ms(keys.slow), bounce_keys: ms(keys.bounce), ..Access::of(conf) }
}

/// What hands the login screen this account's choice (`Some`), or takes it back (`None`): pkexec, the login screen's root helper
/// and its arguments.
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
        keys: InputConf::load().keys,
        mono: sys::run("wpctl", &["settings", MONO]).as_deref().and_then(mono_from),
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
        let mut mono: Option<bool> = None;
        let (mut keys, mut keys_changed) = (st.keys, false);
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
                Some("Applies to the desktop's own apps (Settings, Minos, Calculator, the password box), the bar and its menus (up to 175%), and the lock screen"),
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
                Some("Black and white with strong lines in the desktop's own apps, the bar and its menus, and the lock screen. The accent color is adjusted so it's easy to read."),
                |ui| {
                    if ui::switch(ui, pal, &mut conf.high_contrast).changed() {
                        conf_changed = true;
                        look_changed = true;
                        contrast_changed = true;
                    }
                },
            );
            let (title, about) = filter_words(conf.color_filter);
            ui::row(ui, pal, false, "Color filters", Some(about), |ui| {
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
                    Some(
                        "Magnifies the area around the pointer. Press Win + Alt + = to zoom in, Win + Alt + - to zoom out, and Win + Alt + 0 to turn it off.",
                    ),
                    |ui| {
                        let mut z = self.zoom_drag.unwrap_or(st.zoom);
                        // half steps, shown as they are (2.5×), as Super+Alt+= and - step
                        let r = ui
                            .scope(|ui| {
                                ui.spacing_mut().slider_width = (ui.available_width() * 0.55).clamp(120.0, 260.0);
                                let v = &mut ui.style_mut().visuals;
                                v.widgets.inactive.bg_fill = pal.hover;
                                ui::accent_fill(v, pal);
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
                Some("Turns off window animations, and fades and slides in the desktop's own apps and the bar's menus"),
                |ui| {
                    if ui::switch(ui, pal, &mut conf.reduce_motion).changed() {
                        conf_changed = true;
                        reload = true;
                    }
                },
            );
            let mut calm = conf.calm != yggdrasil_conf::Calm::Off;
            let why = if conf.calm == yggdrasil_conf::Calm::Saver {
                "On because you're using Power saver. Stops decorative motion: music bars, growing icons, and moving screensavers."
            } else {
                "Stops decorative motion: music bars, growing icons, and moving screensavers. Also in quick settings."
            };
            ui::row(ui, pal, false, "Calm mode", Some(why), |ui| {
                if ui::switch(ui, pal, &mut calm).changed() {
                    conf.calm = if calm { yggdrasil_conf::Calm::On } else { yggdrasil_conf::Calm::Off };
                    conf_changed = true;
                    reload = true;
                }
            });
            ui::row(
                ui,
                pal,
                false,
                "Calm mode with Power saver",
                Some("Turns on automatically with Power saver, and turns off again with it"),
                |ui| {
                    if ui::switch(ui, pal, &mut conf.calm_with_saver).changed() {
                        conf_changed = true;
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
                Some("Uses your text size, high contrast, and sticky, slow, and bounce keys for everyone at the login screen. If more than one person turns this on, the latest one applies."),
                |ui| {
                    if ui::switch(ui, pal, &mut on).changed() {
                        login_screen = Some(on);
                    }
                },
            );
        });
        if let Some(was) = st.mono {
            ui::group(ui, pal, Some("Hearing"), |ui| {
                let mut on = was;
                let about = "Plays left and right together in both ears, for hearing with one ear or using a single earbud";
                ui::row(ui, pal, true, "Mono audio", Some(about), |ui| {
                    if ui::switch(ui, pal, &mut on).changed() {
                        mono = Some(on);
                    }
                });
            });
        }
        let mut open: Option<Page> = None;
        ui::group(ui, pal, Some("Keyboard"), |ui| {
            let about = "Press Shift, Ctrl, Alt, or Win once to use it with the next key or click. Press Shift, Ctrl, or Alt twice to \
                         keep it on until you press it again. Pressing Win twice opens the start menu.";
            ui::row(ui, pal, true, "Sticky keys", Some(about), |ui| {
                keys_changed |= ui::switch(ui, pal, &mut keys.sticky).changed();
            });
            let about = "A key only works after you hold it for a moment, so brushing one by mistake does nothing";
            keys_changed |= wait_row(ui, pal, "Slow keys", about, &mut keys.slow);
            let about = "Ignores a key that's pressed again right after you let it go, for hands that tremble";
            keys_changed |= wait_row(ui, pal, "Bounce keys", about, &mut keys.bounce);
            let about = "When Num Lock is off, the number pad moves the pointer. 5 clicks, + double-clicks, 0 holds the button down, and \
                         the decimal point releases it. /, *, and - choose the left, middle, or right button";
            ui::row(ui, pal, false, "Mouse keys", Some(about), |ui| {
                keys_changed |= ui::switch(ui, pal, &mut keys.mouse).changed();
            });
            if ui::nav_row(ui, pal, false, "Key repeat", Some("How soon and how fast a held key repeats, in Keyboard"), |_| {}) {
                open = Some(Page::Peripherals);
            }
            if st.osk
                && ui::nav_row(
                    ui,
                    pal,
                    false,
                    "On-screen keyboard",
                    Some("Appears in tablet mode when no keyboard is plugged in. Set this in Displays."),
                    |_| {},
                )
            {
                open = Some(Page::Displays);
            }
        });
        // the screen reader's key is said only where Orca is installed
        let reader =
            if crate::tools_ui::installed("orca") { " Press Win + Alt + S to turn the screen reader (Orca) on or off." } else { "" };
        ui::footnote(
            ui,
            pal,
            &format!(
                "Color filters need the graphics card, so they don't work in Safe Mode or when the desktop is drawn in software.{reader}"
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
                    share_with_login_screen(Some(&for_login_screen(&conf, keys)))?;
                }
                // the window buttons GTK programs draw themselves have a high-contrast look too
                if contrast_changed {
                    sys::act("ygg-theme", &["buttons"])?;
                }
                Ok(())
            });
        }
        if let Some(on) = login_screen {
            let a = for_login_screen(&conf, keys);
            self.change(ctx, move || share_with_login_screen(on.then_some(&a)));
        }
        if keys_changed {
            if let Some(a) = self.data.access.as_mut() {
                a.keys = keys;
            }
            // the login screen follows these too
            let share = (st.greeter.is_some() && login_screen.is_none()).then(|| for_login_screen(&conf, keys));
            self.change(ctx, move || {
                set_keys(keys)?;
                share.map_or(Ok(()), |a| share_with_login_screen(Some(&a)))
            });
        }
        if let Some(on) = mono {
            self.change(ctx, move || sys::act("wpctl", &["settings", "--save", MONO, if on { "true" } else { "false" }]));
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
        let a = Access { text_scale: 150, high_contrast: true, ..Access::default() };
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
        let keys = Keys { sticky: true, slow: None, bounce: Some(300), mouse: true };
        let a = for_login_screen(&c, keys);
        assert_eq!(a, Access { text_scale: 200, sticky_keys: true, bounce_keys: Some(300), ..Access::default() });
        assert_eq!(login_screen_command(Some(&a))[2..], ["--accessibility", "200", "off", "on", "off", "300"]);
    }

    #[test]
    fn wireplumbers_answers_are_read() {
        assert_eq!(mono_from("Value: false\n"), Some(false));
        assert_eq!(mono_from("Value: true (Saved: true)\n"), Some(true));
        assert_eq!(mono_from("Value: false (Saved: true)\n"), Some(false));
        assert_eq!(mono_from("Setting 'node.features.audio.mono' not found\n"), None, "an older WirePlumber: no row");
    }

    #[test]
    fn every_colour_filter_has_a_title_of_its_own_and_says_what_it_is_for() {
        let titles: std::collections::HashSet<&str> = ColorFilter::ALL.iter().map(|f| filter_words(*f).0).collect();
        assert_eq!(titles.len(), ColorFilter::ALL.len());
        assert!(ColorFilter::ALL.iter().all(|f| !filter_words(*f).1.is_empty()));
        assert_eq!(filter_words(ColorFilter::None).0, "Off");
    }
}
