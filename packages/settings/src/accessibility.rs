//! Settings > Accessibility: what Yggdrasil can really do today, in its compositor and in its own apps.
//!
//! - Text and control size, High contrast (a black-and-white palette for the egui apps) and Reduce motion (panel.conf: the
//!   egui apps within a second; Reduce motion also turns the compositor's window animations off).
//! - Zoom: the magnifier around the pointer (the compositor's `zoom`, through yggdrasil-wm), the same one Super+Alt+= / - / 0
//!   change.
//! - Pointer size (`ygg-theme cursor-size`: the compositor at once, programs as they start, everything at the next sign-in).
//! - Links to key repeat (Keyboard) and the on-screen keyboard (tablet mode, Displays).
//!
//! Left out because nothing can do them yet: colour filters (the compositor has none; they were Hyprland's screen shaders
//! until 2026-11-29), sticky, slow and bounce keys, mono audio (PipeWire needs a filter chain set up for it).

use eframe::egui;
use yggdrasil_ui::theme::Palette;

use crate::{loading, peripherals, sys, ui, App, Page};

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
    }
}

impl App {
    pub(crate) fn page_accessibility(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(st) = self.data.access.clone() else { return loading(ui) };
        let mut conf = yggdrasil_conf::PanelConf::load();
        let mut conf_changed = false;
        let mut motion_changed = false;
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
                Some("Everything in the desktop's own apps (Settings, Minos, Calculator, the password box)"),
                |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &sizes, cur) {
                        conf.text_scale = [100, 125, 150, 200][i];
                        conf_changed = true;
                    }
                },
            );
            ui::row(
                ui,
                pal,
                false,
                "High contrast",
                Some("Black and white with strong lines in the desktop's own apps; the accent is made bright or dark enough to read"),
                |ui| {
                    if ui::switch(ui, pal, &mut conf.high_contrast).changed() {
                        conf_changed = true;
                    }
                },
            );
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
            ui::row(ui, pal, true, "Reduce motion", Some("No fades or slides in the desktop's own apps, and no window animations"), |ui| {
                if ui::switch(ui, pal, &mut conf.reduce_motion).changed() {
                    conf_changed = true;
                    motion_changed = true;
                }
            });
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
        ui::footnote(
            ui,
            pal,
            "Not here yet: colour filters, sticky, slow and bounce keys, and mono audio. \
             Super+Alt+S starts or stops the screen reader (Orca) when it is installed.",
        );
        if conf_changed {
            self.change(ctx, move || {
                conf.save()?;
                // the compositor reads the setting again, so its window animations follow
                if motion_changed {
                    if let Some(d) = sys::desk() {
                        d.reload()?;
                    }
                }
                Ok(())
            });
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
