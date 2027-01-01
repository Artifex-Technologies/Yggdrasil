//! Where you are inside a page, and the way back: one header over every page, as on a tablet.
//!
//! A page's sub-pages are kept in its own fields (`app_sub`, `key_sub`, `net_open`, ...). This module reads them as one stack:
//! `path()` is the page and every level opened under it, `back()` takes the top level off (one at a time), and
//! `rewind()` takes them all off (a click on the sidebar row of the page). The header above the page draws the path
//! ("Appearance › Wallpaper") with a Back button, which stays put while the page scrolls; the mouse's back button and Alt+Left
//! go back too.

use eframe::egui::{self, RichText};
use yggdrasil_ui::theme::Palette;

use crate::{icons::Icon, peripherals, ui, App, AppSub, KeySub, Page, SecSub};

impl App {
    /// The page's name as the sidebar shows it.
    pub(crate) fn page_title(&self, page: Page) -> String {
        if page == Page::Assistant {
            if let Some(n) = yggdrasil_conf::integrations::first("assistant").and_then(|i| i.get("name").map(str::to_string)) {
                return n;
            }
        }
        crate::PAGES.iter().find(|(p, ..)| *p == page).map(|(_, n, ..)| n.to_string()).unwrap_or_default()
    }

    /// The open page, then each level opened under it, outermost first.
    pub(crate) fn path(&self) -> Vec<String> {
        let mut path: Vec<String> = crate::parent(self.page).map(|p| self.page_title(p)).into_iter().collect();
        path.push(self.page_title(self.page));
        path.extend(self.levels());
        path
    }

    /// The levels opened under the page, outermost first (empty on the page's first level).
    fn levels(&self) -> Vec<String> {
        let mut l: Vec<String> = Vec::new();
        match self.page {
            Page::Network => {
                if self.multilink.is_some() {
                    l.push("Several connections at once".into());
                }
                let net = self.data.network.as_ref();
                if self.wifi_history || self.net_open.is_some() && self.net_from_history {
                    l.push("Previously connected networks".into());
                }
                if let Some(uuid) = &self.net_open {
                    let p = net.and_then(|n| n.saved.iter().find(|p| &p.uuid == uuid));
                    l.push(match p {
                        Some(p) if p.wifi && !p.ssid.is_empty() => p.ssid.clone(),
                        Some(p) => p.name.clone(),
                        None => "Network".into(),
                    });
                } else if let Some(k) = &self.wifi_air {
                    l.push(if k.ssid.is_empty() { "Hidden network".into() } else { k.ssid.clone() });
                }
                if self.lan_open {
                    l.push("Devices".into());
                    if let Some(key) = &self.lan_dev {
                        let list = net.and_then(|n| {
                            let uuid = self.net_open.clone().or_else(|| n.lan.as_ref().map(|(u, _)| u.clone()))?;
                            self.lan_shown(n, &uuid)
                        });
                        let d = list.as_ref().and_then(|l| l.devices.iter().find(|d| &crate::devices::key(d) == key));
                        l.push(d.map(|d| crate::devices::shown_name(d, &self.lan_names)).unwrap_or_else(|| "Device".into()));
                    }
                } else if self.wifi_check_open {
                    l.push("Wi-Fi checks".into());
                }
            }
            Page::Vpn => {
                if self.vpn_add {
                    l.push("Add VPN Configuration".into());
                }
            }
            Page::SoftwareUpdate => match self.upd_sub {
                crate::sysupdate::Sub::Main => {}
                crate::sysupdate::Sub::Available => l.push("Available Updates".into()),
                crate::sysupdate::Sub::History => l.push("Update History".into()),
                crate::sysupdate::Sub::Firmware => l.push("Firmware".into()),
            },
            Page::Storage => {
                if self.free_up {
                    l.push(crate::cleanup_ui::TITLE.into());
                    l.extend(self.cleanup.as_ref().and_then(|p| p.open_label()));
                } else if self.map_open {
                    l.push(crate::drivemap_ui::TITLE.into());
                    l.extend(self.drive_map.iter().flat_map(|p| p.levels()));
                }
            }
            Page::Bluetooth => {
                if let Some(mac) = &self.bt_open {
                    let d = self.data.bluetooth.as_ref().and_then(|b| b.devices.iter().find(|d| &d.mac == mac));
                    l.push(d.map(|d| d.name.clone()).unwrap_or_else(|| "Device".into()));
                }
            }
            Page::Appearance => {
                // the bar's page is named after the layout in use: Top bar and dock, or Taskbar
                let layout = self.data.appearance.as_ref().map(|a| a.panel.layout).unwrap_or(yggdrasil_conf::DesktopLayout::MacOs);
                l.extend(appearance_levels(self.app_sub, layout).iter().map(|s| s.to_string()))
            }
            Page::Power => {
                if self.power_fans {
                    l.push("Cooling".into());
                } else if self.power_gpu {
                    l.push("Graphics card".into());
                } else if self.power_cpu {
                    l.push("Processor".into());
                }
            }
            Page::Security => {
                let t = match self.sec_sub {
                    SecSub::Main => None,
                    SecSub::Monitor => Some(
                        yggdrasil_conf::integrations::security().map(crate::security::monitor_name).unwrap_or_else(|| "Monitor".into()),
                    ),
                    SecSub::Logins => Some("Login history".into()),
                    SecSub::Sudo => Some("Sudo history".into()),
                    SecSub::Distress => Some("Distress password".into()),
                    SecSub::Limbo => Some("Limbo".into()),
                };
                l.extend(t);
            }
            Page::CloudStorage => l.extend(self.cloud_panel.as_ref().and_then(|p| p.open_label())),
            Page::Apps => {
                if self.app_tab == 1 {
                    l.push("Optional software".into());
                }
                if let Some(id) = &self.app_sel {
                    let name = self
                        .data
                        .installed
                        .as_ref()
                        .and_then(|a| a.iter().find(|a| &a.id == id))
                        .map(|a| yggdrasil_ui::lookalike::visible(&a.name));
                    l.push(name.unwrap_or_else(|| id.clone()));
                }
            }
            Page::Peripherals => match self.peri.sub {
                peripherals::Sub::Main => match self.media {
                    Some(crate::media::Sub::Camera) => l.push("Camera".into()),
                    Some(crate::media::Sub::Microphone) => l.push("Microphone".into()),
                    None => {}
                },
                peripherals::Sub::Mouse => l.push("Mouse".into()),
                peripherals::Sub::Lighting => l.push("Lighting".into()),
                peripherals::Sub::Keyboard => {
                    l.push("Keyboard".into());
                    match self.key_sub {
                        KeySub::Main => {}
                        KeySub::Shortcuts => l.push("Shortcuts".into()),
                        KeySub::Spelling => l.push("Spelling and languages".into()),
                        KeySub::SpellDownload => {
                            l.push("Spelling and languages".into());
                            l.push("Download more languages".into());
                        }
                    }
                }
            },
            _ => {}
        }
        l
    }

    /// Back one level (from a page inside another, such as General > About, to that page). False when there is nowhere to go.
    pub(crate) fn back(&mut self) -> bool {
        if self.levels().is_empty() {
            let Some(up) = crate::parent(self.page) else { return false };
            self.page = up;
            self.status.clear();
            return true;
        }
        match self.page {
            Page::Network => {
                if self.multilink.is_some() {
                    self.multilink = None;
                } else if self.lan_dev.is_some() {
                    self.lan_dev = None;
                    self.lan_rename = None;
                } else if self.lan_open {
                    self.lan_open = false;
                } else if self.wifi_check_open {
                    self.wifi_check_open = false;
                } else if self.net_open.is_some() {
                    self.net_open = None;
                    self.net_draft = None;
                    self.net_forget = false;
                    // back to the list it was opened from
                    self.wifi_history = self.net_from_history;
                    self.net_from_history = false;
                } else if self.wifi_air.is_some() {
                    self.wifi_air = None;
                } else {
                    self.wifi_history = false;
                }
            }
            Page::Vpn => {
                self.vpn_add = false;
                self.vpn_form.clear();
            }
            Page::Bluetooth => {
                self.bt_open = None;
                self.bt_forget = false;
            }
            Page::Appearance => self.app_sub = appearance_up(self.app_sub),
            Page::SoftwareUpdate => self.upd_sub = crate::sysupdate::Sub::Main,
            // from a kind's list to the kinds, then to Storage
            Page::Storage if self.free_up => self.free_up = self.cleanup.as_mut().is_some_and(|p| p.close_list()),
            // from a folder to the one it is in, then to Storage
            Page::Storage => self.map_open = self.drive_map.as_mut().is_some_and(|p| p.up()),
            Page::Power => {
                self.power_fans = false;
                self.power_gpu = false;
                self.power_cpu = false;
                self.unlock_confirm = None;
            }
            Page::Security => {
                self.sec_sub = SecSub::Main;
                self.distress.close();
            }
            Page::Apps => {
                if self.app_sel.is_some() {
                    self.app_sel = None;
                    self.app_confirm = None;
                } else {
                    self.app_tab = 0;
                }
            }
            Page::CloudStorage => {
                if let Some(p) = self.cloud_panel.as_mut() {
                    p.close_drive();
                }
            }
            Page::Peripherals => match (self.peri.sub, self.key_sub) {
                (peripherals::Sub::Keyboard, KeySub::SpellDownload) => self.key_sub = KeySub::Spelling,
                (peripherals::Sub::Keyboard, KeySub::Shortcuts | KeySub::Spelling) => self.key_sub = KeySub::Main,
                (peripherals::Sub::Main, _) => self.media = None,
                _ => self.peri.sub = peripherals::Sub::Main,
            },
            _ => {}
        }
        self.status.clear();
        true
    }

    /// Every level of `page` closed: the page as it first opens (its sidebar row was clicked).
    pub(crate) fn rewind(&mut self, page: Page) {
        match page {
            Page::Network => {
                self.multilink = None;
                self.net_open = None;
                self.net_draft = None;
                self.net_forget = false;
                self.net_from_history = false;
                self.wifi_air = None;
                self.wifi_history = false;
                self.lan_open = false;
                self.lan_dev = None;
                self.lan_rename = None;
                self.wifi_check_open = false;
            }
            Page::Vpn => {
                self.vpn_add = false;
                self.vpn_form.clear();
            }
            Page::Bluetooth => {
                self.bt_open = None;
                self.bt_forget = false;
                self.pad_sel = None;
                self.pad_add = None;
            }
            Page::Appearance => self.app_sub = AppSub::Main,
            Page::SoftwareUpdate => self.upd_sub = crate::sysupdate::Sub::Main,
            Page::Storage => self.free_up = false,
            Page::Restore => self.once_ask = None,
            Page::Power => {
                self.power_fans = false;
                self.power_gpu = false;
                self.power_cpu = false;
                self.unlock_confirm = None;
            }
            Page::Security => {
                self.sec_sub = SecSub::Main;
                self.sec_open = None;
            }
            Page::Apps => {
                self.app_sel = None;
                self.app_confirm = None;
                self.app_tab = 0;
            }
            Page::CloudStorage => {
                if let Some(p) = self.cloud_panel.as_mut() {
                    p.close_drive();
                }
            }
            Page::Peripherals => {
                self.peri.sub = peripherals::Sub::Main;
                self.key_sub = KeySub::Main;
                self.media = None;
            }
            Page::Games => self.games.reload(),
            _ => {}
        }
        // nothing secret (the distress password's boxes) stays in memory after its page is left
        self.distress.close();
    }

    /// The mouse's back button or Alt+Left, taken from this frame's input (not while a text box has the keyboard: there
    /// Alt+Left is the text's own).
    pub(crate) fn back_pressed(ctx: &egui::Context) -> bool {
        let typing = ctx.text_edit_focused();
        let mouse = ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1));
        let keys = !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft));
        mouse || keys
    }

    /// The header in the window's top strip: Back (on a sub-page) and the path, the last part strong. Whether Back was clicked, and whether
    /// the page's own name is in the path: where there is no room for all of it the page begins with it (`page_name`).
    pub(crate) fn nav_header(ui: &mut egui::Ui, pal: &Palette, path: &[String]) -> (bool, bool) {
        let (mut back, mut named) = (false, true);
        ui.horizontal(|ui| {
            ui.set_min_height(32.0);
            if path.len() > 1 {
                let parent = &path[path.len() - 2];
                if ui::icon_button(ui, pal, Icon::Back, &format!("Back to {parent} (Alt+Left)"), true, false).clicked() {
                    back = true;
                }
                ui.add_space(2.0);
            }
            // too long for the window (large text): the outermost parts give way, never the page's own name
            let fits = |job: &egui::text::LayoutJob| ui.painter().layout_job(job.clone()).size().x <= ui.available_width();
            let mut from = 0;
            let mut job = path_job(ui, pal, path, from);
            while from + 1 < path.len() && !fits(&job) {
                from += 1;
                job = path_job(ui, pal, path, from);
            }
            named = fits(&job);
            if named {
                let name = ui.add(egui::Label::new(job).selectable(false).extend());
                yggdrasil_ui::chrome::drag_by(ui, name.rect, "path");
            }
        });
        (back, named)
    }

    /// The name of the page at its top, on as many lines as it needs, when the header has no room for it.
    pub(crate) fn page_name(ui: &mut egui::Ui, path: &[String]) {
        ui.add(egui::Label::new(RichText::new(path.last().map_or("", |p| p)).size(20.0)).wrap());
        ui.add_space(6.0);
    }
}

/// The header's text: the parts of the path from the `from`th on, "…" for those left out before it, the last one large.
fn path_job(ui: &egui::Ui, pal: &Palette, path: &[String], from: usize) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut add = |text: &str, size: f32, color| {
        let text = RichText::new(text).size(size).color(color);
        text.append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    };
    if from > 0 {
        add("\u{2026}", 15.0, pal.dim);
        add(NEXT_LEVEL, 15.0, pal.dim);
    }
    for (i, p) in path.iter().enumerate().skip(from) {
        if i + 1 == path.len() {
            add(p, 20.0, pal.text);
        } else {
            add(p, 15.0, pal.dim);
            add(NEXT_LEVEL, 15.0, pal.dim);
        }
    }
    job
}

/// Between two levels in the header.
const NEXT_LEVEL: &str = "  \u{203a}  ";

/// The levels of an Appearance page, outermost first: "Fonts", then "Text" for Fonts > Text.
fn appearance_levels(sub: AppSub, layout: yggdrasil_conf::DesktopLayout) -> Vec<&'static str> {
    match sub {
        AppSub::Main => vec![],
        AppSub::Font => vec!["Fonts"],
        AppSub::FontText => vec!["Fonts", crate::fonts_ui::TEXT_TITLE],
        AppSub::FontCode => vec!["Fonts", crate::fonts_ui::CODE_TITLE],
        AppSub::Icons => vec!["Icons"],
        AppSub::Bar => vec![crate::bar_page_title(layout)],
        AppSub::Notifs => vec!["Notifications"],
        AppSub::Wallpaper => vec!["Wallpaper"],
        AppSub::Lock => vec!["Lock screen"],
        AppSub::Workspaces => vec!["Workspaces"],
        AppSub::Boot => vec!["Boot screen"],
    }
}

/// One level up from an Appearance page: Fonts > Text back to Fonts, the rest to Appearance itself.
fn appearance_up(sub: AppSub) -> AppSub {
    match sub {
        AppSub::FontText | AppSub::FontCode => AppSub::Font,
        _ => AppSub::Main,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Page;

    fn app() -> App {
        App::bare()
    }

    /// In a narrow window (large text) the header drops the outermost levels, and the page's own name stays whole.
    #[test]
    fn a_path_too_long_keeps_its_end() {
        let path = ["General", "Storage", "Free up space", "Browser and app caches"].map(String::from);
        let pal = yggdrasil_ui::theme::palette(true);
        let shown = |width: f32| {
            let texts = ui::headless::frame(&egui::Context::default(), vec![], |ui| {
                ui.set_max_width(width);
                App::nav_header(ui, &pal, &path);
            });
            let (text, rect) = texts.into_iter().max_by_key(|t| t.0.len()).unwrap();
            assert!(rect.right() <= width + 10.0, "{text}: {rect}");
            text
        };
        assert_eq!(shown(760.0), "General  \u{203a}  Storage  \u{203a}  Free up space  \u{203a}  Browser and app caches");
        assert_eq!(shown(400.0), "\u{2026}  \u{203a}  Free up space  \u{203a}  Browser and app caches");
        assert_eq!(shown(300.0), "\u{2026}  \u{203a}  Browser and app caches");
    }

    #[test]
    fn a_page_on_its_first_level_has_nowhere_to_go_back_to() {
        let mut a = app();
        a.page = Page::Sound;
        assert_eq!(a.path(), ["Sound"]);
        assert!(!a.back());
        assert_eq!(a.path(), ["Sound"]);
    }

    #[test]
    fn back_goes_up_one_level_at_a_time() {
        let mut a = app();
        a.page = Page::Peripherals;
        a.peri.sub = peripherals::Sub::Keyboard;
        a.key_sub = KeySub::SpellDownload;
        assert_eq!(a.path(), ["Peripherals", "Keyboard", "Spelling and languages", "Download more languages"]);
        assert!(a.back());
        assert_eq!(a.path(), ["Peripherals", "Keyboard", "Spelling and languages"]);
        assert!(a.back());
        assert_eq!(a.path(), ["Peripherals", "Keyboard"]);
        assert!(a.back());
        assert_eq!(a.path(), ["Peripherals"]);
        assert!(!a.back());
    }

    #[test]
    fn the_network_pages_go_back_the_way_they_came() {
        let mut a = app();
        a.page = Page::Network;
        // Previously connected networks > a network > Devices > one device
        a.wifi_history = true;
        a.net_open = Some("uuid-1".into());
        a.net_from_history = true;
        a.wifi_history = false;
        a.lan_open = true;
        a.lan_dev = Some("02:00:00:00:00:01".into());
        assert_eq!(a.path(), ["Wi-Fi & Network", "Previously connected networks", "Network", "Devices", "Device"]);
        let mut seen = vec![a.path().len()];
        while a.back() {
            seen.push(a.path().len());
        }
        assert_eq!(seen, [5, 4, 3, 2, 1]);
        assert!(a.net_open.is_none() && !a.wifi_history && !a.lan_open);
        // Wi-Fi checks, opened from the connected network's page
        a.net_open = Some("uuid-1".into());
        a.wifi_check_open = true;
        assert_eq!(a.path(), ["Wi-Fi & Network", "Network", "Wi-Fi checks"]);
        a.back();
        assert_eq!(a.path(), ["Wi-Fi & Network", "Network"]);
    }

    #[test]
    fn the_sidebar_row_of_the_open_page_returns_to_its_first_level() {
        let mut a = app();
        a.page = Page::Appearance;
        a.app_sub = AppSub::Wallpaper;
        assert_eq!(a.path(), ["Appearance", "Wallpaper"]);
        a.rewind(Page::Appearance);
        assert_eq!(a.path(), ["Appearance"]);
        a.page = Page::Power;
        a.power_gpu = true;
        assert_eq!(a.path(), ["Power", "Graphics card"]);
        a.rewind(Page::Power);
        assert_eq!(a.path(), ["Power"]);
        a.page = Page::Security;
        a.sec_sub = SecSub::Logins;
        a.back();
        assert_eq!(a.path(), ["Security"]);
    }

    #[test]
    fn a_page_inside_general_goes_back_to_general() {
        let mut a = app();
        a.page = Page::DateTime;
        assert_eq!(a.path(), ["General", "Date & Time"]);
        assert!(a.back());
        assert_eq!(a.page, Page::General);
        assert_eq!(a.path(), ["General"]);
        assert!(!a.back());
    }

    #[test]
    fn the_font_pages_go_back_to_fonts() {
        let mut a = app();
        a.page = Page::Appearance;
        a.app_sub = AppSub::FontText;
        assert_eq!(a.path(), ["Appearance", "Fonts", "Text"]);
        assert!(a.back());
        assert_eq!(a.path(), ["Appearance", "Fonts"]);
        assert!(a.back());
        assert_eq!(a.path(), ["Appearance"]);
        a.app_sub = AppSub::FontCode;
        assert_eq!(a.path(), ["Appearance", "Fonts", "Code and terminals"]);
        a.rewind(Page::Appearance);
        assert_eq!(a.path(), ["Appearance"]);
    }

    /// The bar's page is named after the layout in use, and goes back to Appearance.
    #[test]
    fn the_bar_page_is_named_after_the_layout() {
        let mut a = app();
        a.page = Page::Appearance;
        a.app_sub = AppSub::Bar;
        assert_eq!(a.path(), ["Appearance", "Top bar and dock"], "the macOS-style layout until read");
        let panel = yggdrasil_conf::PanelConf { layout: yggdrasil_conf::DesktopLayout::Windows, ..Default::default() };
        a.data.appearance = Some(crate::sys::Appearance { panel, ..Default::default() });
        assert_eq!(a.path(), ["Appearance", "Taskbar"]);
        assert!(a.back());
        assert_eq!(a.path(), ["Appearance"]);
    }

    #[test]
    fn every_page_has_a_title() {
        let a = app();
        for (p, ..) in crate::PAGES {
            assert!(!a.page_title(p).is_empty(), "{p:?}");
        }
    }
}
