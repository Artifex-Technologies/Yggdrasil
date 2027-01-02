//! Settings: the everyday settings in one clean app, in the style of GNOME Settings,
//! with the same look as Minos (yggdrasil-ui). It changes the system through the usual command-line
//! tools and Yggdrasil's own settings files (sys.rs).
//!
//! Reading the system can be slow (Wi-Fi scans, Bluetooth), so every page loads on a background
//! thread and every change runs on one too; the window never freezes.

mod accessibility;
mod acting_ui;
mod appmgr;
mod apps_ui;
mod battery;
mod bluetooth_ui;
mod cleanup_past;
mod cleanup_ui;
mod clouddrives_ui;
mod controls;
mod cpu;
mod curve;
mod defaults;
mod devices;
mod displays;
mod displays_ui;
mod distress;
mod dnsnames_ui;
mod drivemap_ui;
mod fans;
mod firmware;
mod fixture;
mod flatpak;
mod fontlib;
mod fonts_ui;
mod games;
mod general;
mod ghostty;
mod gpu;
mod holds_ui;
mod icons;
mod keys;
mod laptop_ui;
mod limbo_ui;
mod lock_previews;
mod media;
mod multilink_ui;
mod nav;
mod netconf;
mod netgate;
mod netwait_ui;
mod noaddress;
mod peripherals;
mod printers;
mod privmic;
mod privpack;
mod quit;
use lights::razer;
mod readout;
mod refresh;
mod report_ui;
mod restore;
mod security;
mod shortcuts_ui;
mod single;
// (it lays out made-up systems, which only a debug build reads: a package is tested as a release build)
mod saver;
#[cfg(all(test, debug_assertions))]
mod sizes;
mod spelling;
mod starkey;
mod start_picture;
mod sys;
mod sysupdate;
mod tools_ui;
mod tune;
mod ui;
mod users;
mod vpn;
mod wallday;
mod wallmatch;
mod wallpaper;
mod weather_ui;
mod wifi_live;
mod wifi_ui;
mod wifihealth;
mod wifijoin;
mod wifimem;
mod wifitrust;
mod workspaces;
mod zones_ui;

/// Tests that change HOME or XDG_* (process-wide) take this lock, so they run one at a time.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, CornerRadius, Margin, RichText, Sense};
use icons::Icon;
use theme::Palette;
use yggdrasil_conf::appearance::Part;
use yggdrasil_conf::nightlight;
use yggdrasil_conf::scheme::Scheme;
use yggdrasil_conf::size::human_size;
use yggdrasil_ui::{chrome, focus, smallwin, theme, winsize};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    /// About, Software update, Storage, Date & time, Keyboard, Language & region (general.rs); Settings opens here.
    General,
    /// Inside General: each disk's use.
    Storage,
    /// Inside General: the system's package updates (sysupdate.rs), and a row to Agora's app updates.
    SoftwareUpdate,
    /// Inside General: the system's language and region.
    Language,
    /// Inside General, only with the weather installed: its place and units (weather_ui.rs).
    Weather,
    /// A computer with a battery only (battery.rs).
    Battery,
    /// NetworkManager's VPN and WireGuard connections, and Tailscale (vpn.rs).
    Vpn,
    /// Text size, pointer size, zoom, color filters, reduce motion (accessibility.rs).
    Accessibility,
    Network,
    Bluetooth,
    Displays,
    Sound,
    Appearance,
    Power,
    Users,
    Security,
    Restore,
    Firewall,
    DateTime,
    Apps,
    Printers,
    DefaultApps,
    /// The assistant the operating system provides (only when it has one: its assistant integration).
    Assistant,
    /// The cloud drives Minos lists under Cloud storage: add, mount, unmount, remove (clouddrives_ui.rs).
    CloudStorage,
    /// The mouse and the keyboard (peripherals.rs), the keyboard's shortcuts and spelling inside it.
    Peripherals,
    About,
    /// Shown under About while Developer options are on.
    Developer,
    /// Graphics cards for games, and frame generation (games.rs).
    Games,
    /// The system's tools gathered, as Windows Tools: Task Manager, Event Viewer (tools_ui.rs).
    Tools,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SecSub {
    Main,
    /// The operating system's security monitor (its `security` integration).
    Monitor,
    Logins,
    Sudo,
    Distress,
    /// Limbo's sandboxes (limbo_ui.rs).
    Limbo,
}

/// The pages inside Peripherals > Keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeySub {
    Main,
    Shortcuts,
    Spelling,
    /// Spelling and languages > Download more languages
    SpellDownload,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AppSub {
    Main,
    Font,
    /// Fonts > Text and Fonts > Code and terminals: the choices for each.
    FontText,
    FontCode,
    Icons,
    Bar,
    Notifs,
    Wallpaper,
    Lock,
    Workspaces,
    Boot,
}

// The sidebar, in groups (a heading is drawn where the group changes): Connections, Devices, then Personal with General at its
// top. Settings opens on General all the same. The words after the name are
// what the search also finds the page by: what is inside it, not only its title. A page with a parent (`parent`) is a row on
// that page instead of in the sidebar; the search still finds it.
const PAGES: [(Page, &str, Icon, &str, &str); 29] = [
    (Page::Network, "Wi-Fi & network", Icon::Wifi, "Connections", "internet ethernet proxy"),
    (Page::Bluetooth, "Bluetooth", Icon::Bluetooth, "Connections", "headphones controller pair"),
    (Page::Vpn, "VPN", Icon::Key, "Connections", "vpn wireguard openvpn ikev2 tailscale tunnel"),
    (Page::Displays, "Displays", Icon::Display, "Devices", "monitor screen resolution refresh night light scale x11 blurry small older programs software drawing graphics card driver flicker empty"),
    (Page::Sound, "Sound", Icon::Sound, "Devices", "audio volume speaker microphone output input"),
    (
        Page::Peripherals,
        "Peripherals",
        Icon::Keyboard,
        "Devices",
        "mouse keyboard pointer speed acceleration scrolling left-handed buttons repeat numlock num lock layout lights rgb color colour razer logitech corsair \
         dpi polling rate battery shortcuts keys hotkeys remap caps lock typing spelling spell check languages dictionary words find my mouse \
         color picker screen ruler measure pixels copy text from the screen ocr",
    ),
    (Page::Printers, "Printers", Icon::Printer, "Devices", "print scanner"),
    (Page::Power, "Power", Icon::Power, "Devices", "battery sleep suspend graphics card gpu processor cpu fans pump cooling"),
    (Page::Battery, "Battery", Icon::Battery, "Devices", "charge health charge limit usage laptop"),
    (Page::General, "General", Icon::Gear, "Personal", "about software update storage disk date time keyboard language region"),
    (
        Page::Accessibility,
        "Accessibility",
        Icon::Accessibility,
        "Personal",
        "text size larger zoom magnifier pointer cursor size colour color filters greyscale grayscale colour color blind reduce motion animations sticky slow bounce mouse keys mono audio hearing",
    ),
    (
        Page::Appearance,
        "Appearance",
        Icon::Appearance,
        "Personal",
        "theme dark light accent color scheme colour yggdrasil aizome indigo urushi vermilion momiji maple japanese wallpaper icons font typeface dyslexia dyslexic hyperlegible lexend layout macos windows taskbar dock top bar add-ons plugins notifications lock screen workspaces boot",
    ),
    (
        Page::CloudStorage,
        "Cloud storage",
        Icon::Cloud,
        "Personal",
        "cloud drives google drive onedrive dropbox box proton drive nextcloud webdav s3 rclone mount sync minos",
    ),
    (Page::Apps, "Apps", Icon::Apps, "Apps", "installed optional software uninstall"),
    (
        Page::Games,
        "Games",
        Icon::Gamepad,
        "Apps",
        "gaming steam proton graphics card gpu second card frame generation lossless scaling lsfg launch options",
    ),
    (
        Page::Security,
        "Security",
        Icon::Shield,
        "Privacy & security",
        "password login sudo monitor distress limbo sandbox virtual machine guest windows license",
    ),
    (Page::Firewall, "Firewall", Icon::Shield, "Privacy & security", "ports network block"),
    (Page::Restore, "Restore points", Icon::Restart, "Privacy & security", "snapshot backup rollback undo"),
    (Page::Users, "Users", Icon::User, "System", "account people"),
    (Page::Assistant, "Assistant", Icon::Sound, "System", "voice"),
    (
        Page::Tools,
        "Tools",
        Icon::Tools,
        "System",
        "tools event viewer task manager windows tools administrative tools system tools logs journal events errors warnings \
         processes performance services",
    ),
    (Page::Developer, "Developer mode", Icon::Keyboard, "System", "developer options"),
    (Page::DefaultApps, "Default apps", Icon::Apps, "Apps", "browser mail music video open with"),
    (Page::About, "About", Icon::Info, "General", "version system information hardware"),
    (Page::DateTime, "Date & time", Icon::Clock, "General", "clock timezone"),
    (
        Page::Storage,
        "Storage",
        Icon::Gear,
        "General",
        "disk space free used free up space disk cleanup clean up cache caches trash temporary old downloads build folders node_modules target big large old files duplicates duplicate copies shaders system files old packages pacman logs journal crash reports restore points storage analyzer what takes the space map drive biggest folders files treemap",
    ),
    (Page::SoftwareUpdate, "Software update", Icon::Gear, "General", "updates upgrade packages pacman version firmware bios fwupd lvfs"),
    (Page::Language, "Language & region", Icon::Keyboard, "General", "locale formats country"),
    (Page::Weather, "Weather", Icon::Cloud, "General", "location place city temperature celsius fahrenheit units forecast"),
];

/// What this computer has that decides which pages show: a battery, and the programs a page is for. A page whose program is
/// not installed is not in the list at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Computer {
    battery: bool,
    /// CUPS (Printers).
    printing: bool,
    /// ufw (Firewall).
    firewall: bool,
    /// Snapper, set up for the system disk (Restore points).
    restore: bool,
    /// The weather in the top bar (Weather).
    weather: bool,
}

impl Computer {
    fn here() -> Computer {
        Computer {
            battery: battery::present(),
            printing: tools_ui::installed("lpstat"),
            firewall: tools_ui::installed("ufw"),
            restore: restore::set_up(),
            weather: weather_ui::installed(),
        }
    }
}

/// Whether the sidebar's search `q` (lower case) finds a page: in its name, or in the words it is also found by.
fn search_finds(name: &str, words: &str, q: &str) -> bool {
    name.to_lowercase().contains(q) || words.contains(q)
}

/// Whether a page has a place on this computer (Battery only with a battery of its own; Printers, Firewall, Restore points
/// and Weather only with their programs).
fn shown(page: Page, c: Computer) -> bool {
    match page {
        Page::Battery => c.battery,
        Page::Printers => c.printing,
        Page::Firewall => c.firewall,
        Page::Restore => c.restore,
        Page::Weather => c.weather,
        _ => true,
    }
}

/// Where `yggdrasil-settings PAGE` opens when PAGE has no place here: Power for Battery (its rows are there too), else General.
fn instead(page: Page) -> Page {
    if page == Page::Battery {
        Page::Power
    } else {
        Page::General
    }
}

#[cfg(test)]
pub(crate) mod testkit {
    /// Writes an executable script with `install -m 755`, a program of its own, so that no thread of this test process ever holds
    /// it open for writing: another test's program started meanwhile would inherit that handle until its exec, and running the
    /// script then fails with "Text file busy" (ETXTBSY).
    pub(crate) fn write_script(path: &std::path::Path, text: &str) {
        let src = path.with_extension("script-text");
        std::fs::write(&src, text).unwrap();
        let ok = std::process::Command::new("install").args(["-m", "755"]).arg(&src).arg(path).status().is_ok_and(|s| s.success());
        let _ = std::fs::remove_file(&src);
        assert!(ok, "install could not write {}", path.display());
    }

    /// A folder of a test's own in the temporary one, deleted when dropped, also by a test that fails.
    pub(crate) struct Scratch(std::path::PathBuf);

    impl Scratch {
        pub(crate) fn new(what: &str) -> Self {
            let d = std::env::temp_dir().join(format!("ygg-settings-{what}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Scratch(d)
        }

        /// Kept until this program ends, for a folder the environment goes on naming: every test reads that, and one that finds
        /// no folder there makes it again.
        pub(crate) fn until_the_end(self) {
            static KEPT: std::sync::Mutex<Vec<Scratch>> = std::sync::Mutex::new(Vec::new());
            extern "C" fn gone() {
                if let Ok(mut all) = KEPT.lock() {
                    all.clear();
                }
            }
            KEPT.lock().unwrap().push(self);
            // SAFETY: `gone` takes nothing, returns nothing and does not unwind out
            unsafe { libc::atexit(gone) };
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Scratch {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.0
        }
    }
}

#[cfg(test)]
mod accent_tests {
    use super::*;

    #[test]
    fn an_accent_picked_is_applied_once_it_has_come_to_rest() {
        let long_ago = Instant::now() - ACCENT_SETTLE * 2;
        assert_eq!(accent_settled(None, false, false), None);
        assert_eq!(accent_settled(Some(([1, 2, 3], Instant::now())), false, false), None, "just changed");
        assert_eq!(accent_settled(Some(([1, 2, 3], long_ago)), true, false), None, "a code still being typed");
        assert_eq!(accent_settled(Some(([1, 2, 3], long_ago)), false, true), None, "a drag in the picker");
        assert_eq!(accent_settled(Some(([1, 2, 3], long_ago)), false, false), Some([1, 2, 3]));
    }

    /// One frame of the row alone (never the whole page: nothing is applied here, no program is run).
    fn frame(ctx: &egui::Context, app: &mut App, now: [u8; 3], events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        let pal = yggdrasil_ui::theme::palette(true);
        ui::headless::frame(ctx, events, |ui| {
            let c = ui.ctx().clone();
            assert_eq!(app.accent_own_row(ui, &pal, &c, Some(now), false), None, "nothing comes to rest in a frame or two");
        })
    }

    /// Appearance has Lighting's picker for the accent: its field shows the accent in use (and follows a preset), takes a code
    /// as people write one, and holds back while the code is being typed.
    #[test]
    fn appearance_has_the_lighting_pages_picker_for_the_accent() {
        let ctx = egui::Context::default();
        let mut app = App::bare();
        let purple = [0x7c, 0x54, 0xd6];
        let texts = frame(&ctx, &mut app, purple, vec![]);
        assert!(texts.iter().any(|(t, _)| t == "Custom color") && texts.iter().any(|(t, _)| t == ACCENT_CODES));
        assert_eq!(app.accent_text, "#7c54d6", "the accent in use");
        // a preset chosen meanwhile: the field follows it
        let texts = frame(&ctx, &mut app, [224, 60, 70], vec![]);
        assert_eq!(app.accent_text, "#e03c46");
        // a code typed: picked, held back while the field has the keyboard
        for events in ui::headless::click(ui::headless::at(&texts, "#e03c46")) {
            frame(&ctx, &mut app, [224, 60, 70], events);
        }
        let all =
            egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        frame(&ctx, &mut app, [224, 60, 70], vec![all, egui::Event::Text("hsl(120 100% 25%)".into())]);
        assert_eq!(app.accent_pick.map(|p| p.0), Some([0, 128, 0]));
        assert_eq!(app.accent_text, "hsl(120 100% 25%)", "what is typed stays as typed");
        frame(&ctx, &mut app, [224, 60, 70], vec![]);
        assert_eq!(app.accent_pick.map(|p| p.0), Some([0, 128, 0]), "still waiting: the code is being typed");
    }
}

#[cfg(test)]
mod about_tests {
    use super::*;

    /// A white logo on the light page (Labyrinth OS's) has the color of the words; without a logo there is a disc with the initial.
    #[test]
    fn the_logo_is_seen_in_both_styles() {
        let file = std::env::temp_dir().join(format!("settings-logo-{}.svg", std::process::id()));
        std::fs::write(
            &file,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><path d="M0 0h8v8H0z" fill="#fff"/></svg>"##,
        )
        .unwrap();
        for dark in [true, false] {
            let ctx = egui::Context::default();
            yggdrasil_ui::theme::apply(&ctx, dark, None);
            let mut app = App::bare();
            for logo in [file.to_str().unwrap(), ""] {
                app.data.about = Some(sys::About { os: "Some OS".into(), logo: logo.into(), ..Default::default() });
                let mut out = ctx.run_ui(Default::default(), |ui| app.page_about(ui, &yggdrasil_ui::theme::palette(dark), &ctx));
                let pictures = out.textures_delta.set.values().flatten().filter_map(|t| match &t.image {
                    egui::ImageData::Color(c) if c.resolution() == [96, 96] => Some(c[(48, 48)]),
                    _ => None,
                });
                let page = ctx.global_style().visuals.panel_fill;
                let seen: Vec<bool> = pictures.map(|c| yggdrasil_ui::theme::contrast(c, page) >= 7.0).collect();
                out.textures_delta.clear();
                let initial = out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "S"));
                assert_eq!((seen, initial), if logo.is_empty() { (vec![], true) } else { (vec![true], false) }, "dark {dark}");
            }
        }
        let _ = std::fs::remove_file(&file);
    }
}

#[cfg(test)]
mod scheme_tests {
    use super::*;

    fn page(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        let pal = yggdrasil_ui::theme::palette(true);
        ui::headless::frame(ctx, events, |ui| {
            let c = ui.ctx().clone();
            app.page_appearance(ui, &pal, &c);
        })
    }

    /// YGG-603: every scheme is there by its name, and picked it is shown at once, with its own accent.
    #[test]
    fn a_scheme_is_picked_on_the_appearance_page() {
        let ctx = egui::Context::default();
        let mut app = App::bare();
        (app.page, app.app_sub, app.bar_addons) = (Page::Appearance, AppSub::Main, Some(vec![]));
        app.data.appearance = Some(sys::Appearance { accent: Some([1, 2, 3]), dark: true, ..Default::default() });
        let texts = page(&ctx, &mut app, vec![]);
        for s in &yggdrasil_conf::scheme::SCHEMES {
            assert!(texts.iter().any(|(t, _)| t == s.name) && texts.iter().any(|(t, _)| t == s.about), "{}", s.name);
        }
        assert_eq!(app.accent_text, "#010203");
        let alone = |ctx: &egui::Context, events, now: &str| {
            let mut picked = None;
            let texts = ui::headless::frame(ctx, events, |ui| {
                picked = scheme_choice(ui, &yggdrasil_ui::theme::palette(true), true, yggdrasil_conf::scheme::of(now));
            });
            (texts, picked.map(|s| s.id))
        };
        for (now, want) in [("", Some("urushi")), ("urushi", None)] {
            let ctx = egui::Context::default();
            let at = ui::headless::at(&alone(&ctx, vec![], now).0, "Shu-urushi");
            let picks: Vec<_> = ui::headless::click(at).into_iter().filter_map(|e| alone(&ctx, e, now).1).collect();
            assert_eq!(picks, Vec::from_iter(want), "in use: {now:?}");
        }
        // the accent in use is the scheme's own
        app.data.appearance = Some(sys::Appearance { scheme: "aizome", dark: true, ..Default::default() });
        page(&ctx, &mut app, vec![]);
        assert_eq!(app.accent_text, "#00a3af");
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use yggdrasil_conf::{DesktopLayout, PanelConf, TaskbarAlign, TaskbarEdge};

    fn texts(ctx: &egui::Context, events: Vec<egui::Event>, draw: impl FnMut(&mut egui::Ui)) -> Vec<(String, egui::Rect)> {
        ui::headless::frame(ctx, events, draw)
    }

    /// Appearance in a layout, on its first level or on the bar's page: the texts drawn (nothing is clicked, nothing written).
    fn page(layout: DesktopLayout, sub: AppSub) -> Vec<String> {
        let mut app = App::bare();
        app.page = Page::Appearance;
        app.app_sub = sub;
        app.bar_addons = Some(vec![]);
        app.data.appearance = Some(sys::Appearance { panel: PanelConf { layout, ..PanelConf::default() }, ..Default::default() });
        let pal = yggdrasil_ui::theme::palette(true);
        texts(&egui::Context::default(), vec![], |ui| {
            let c = ui.ctx().clone();
            app.page_appearance(ui, &pal, &c);
        })
        .into_iter()
        .map(|(t, _)| t)
        .collect()
    }

    /// The macOS-style layout has the Dock and the Top bar; the Windows-style one a Taskbar section in their place, never both.
    /// Appearance's first level offers both layouts and names the bar's page after the one in use.
    #[test]
    fn the_bar_page_follows_the_layout() {
        let has = |t: &[String], s: &str| t.iter().any(|x| x == s);
        let mac = page(DesktopLayout::MacOs, AppSub::Bar);
        assert!(has(&mac, "Dock") && has(&mac, "Top bar") && !has(&mac, "Taskbar"), "{mac:?}");
        assert!(has(&mac, "Distance from edge") && has(&mac, "Auto-hide") && !has(&mac, "Lock the taskbar"));
        let win = page(DesktopLayout::Windows, AppSub::Bar);
        assert!(has(&win, "Taskbar") && !has(&win, "Dock") && !has(&win, "Top bar"), "{win:?}");
        for row in ["Position", "Alignment", "Lock the taskbar", "Auto-hide", "Background", "Start menu", "Clipboard history"] {
            assert!(has(&win, row), "{row}: {win:?}");
        }
        assert!(!has(&win, "Distance from edge") && !has(&win, "Icon size"), "the dock's own rows are not the taskbar's");
        assert!(has(&mac, "Icons grow under the pointer") && has(&mac, "Enlarged size") && !has(&win, "Icons grow under the pointer"));
        for layout in [DesktopLayout::MacOs, DesktopLayout::Windows] {
            let first = page(layout, AppSub::Main);
            assert!(has(&first, "Layout") && has(&first, "macOS-style") && has(&first, "Windows-style"), "{first:?}");
            assert!(has(&first, bar_page_title(layout)), "{layout:?}: {first:?}");
        }
        assert_eq!((bar_page_title(DesktopLayout::MacOs), bar_page_title(DesktopLayout::Windows)), ("Top bar and dock", "Taskbar"));
        // the right-hand pane is the macOS-style layout's (the notification centre is in its place)
        assert!(has(&page(DesktopLayout::MacOs, AppSub::Notifs), "Notification Center pane"));
        assert!(!has(&page(DesktopLayout::Windows, AppSub::Notifs), "Notification Center pane"));
    }

    /// The bar's add-ons have a switch each, but for the battery and the signs of what a person must see, which cannot be hidden.
    #[test]
    fn a_sign_has_no_switch() {
        let item = |id: &str, name: &str| {
            let file = format!("/x/{id}.conf");
            let text = format!("kind = bar-item\nname = {name}\ntext = 1\n");
            yggdrasil_conf::integrations::Integration::parse(std::path::Path::new(&file), &text).unwrap()
        };
        let all = vec![
            item("agents", "Agents"),
            item("screen-sharing", "Screen sharing"),
            item("yggdrasil-battery", "Battery"),
            item("weather", "Weather"),
        ];
        let hidden = ["screen-sharing", "weather"].map(String::from);
        let want = [("agents", "Agents", true), ("weather", "Weather", false)].map(|(id, name, on)| (id.to_string(), name.to_string(), on));
        assert_eq!(bar_addons(all, &hidden), want);
    }

    /// Proton VPN has a switch of its own there, on or off as it was left, and none at all without the app.
    #[test]
    fn proton_vpn_has_a_switch_while_its_app_is_installed() {
        let dir = std::env::temp_dir().join(format!("ygg-bar-vpn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dirs = [dir.join("none"), dir.clone()];
        assert_eq!(bar_vpn(&dirs, &[]), None);
        for app in yggdrasil_conf::proton::VPN_APPS {
            let entry = dir.join(format!("{app}.desktop"));
            std::fs::write(&entry, "[Desktop Entry]\n").unwrap();
            assert_eq!(bar_vpn(&dirs, &["weather".into()]), Some(("proton-vpn".into(), "Proton VPN".into(), true)), "{app}");
            assert_eq!(bar_vpn(&dirs, &["proton-vpn".into()]).map(|v| v.2), Some(false));
            std::fs::remove_file(&entry).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
        // switched off it does not stop anything, as an add-on's switch does
        let mut app = App::bare();
        (app.page, app.app_sub) = (Page::Appearance, AppSub::Bar);
        app.bar_addons = Some(vec![("proton-vpn".into(), "Proton VPN".into(), true)]);
        app.data.appearance = Some(sys::Appearance::default());
        let pal = yggdrasil_ui::theme::palette(true);
        let texts = texts(&egui::Context::default(), vec![], |ui| {
            let c = ui.ctx().clone();
            app.page_appearance(ui, &pal, &c);
        });
        let there = |want: &str| texts.iter().any(|(t, _)| t.replace('\n', " ").contains(want));
        assert!(there("Proton VPN") && there("doesn't affect the VPN itself") && !there("also stops it"), "{texts:?}");
    }

    /// YGG-499: after a switch with a GTK program open, a line under the layouts says when such a program follows; without one, none.
    #[test]
    fn a_switch_says_that_open_programs_follow_later() {
        let mut app = App::bare();
        app.page = Page::Appearance;
        app.data.appearance = Some(sys::Appearance::default());
        let pal = yggdrasil_ui::theme::palette(true);
        for later in [false, true, false] {
            let ctx = egui::Context::default();
            app.tx.send(Msg::LayoutLater(later)).unwrap();
            app.receive(&ctx);
            let said = texts(&ctx, vec![], |ui| {
                let ctx = ui.ctx().clone();
                app.page_appearance(ui, &pal, &ctx);
            });
            let said = said.iter().any(|(t, _)| t.replace('\n', " ").contains("Some open apps won't change until you reopen them."));
            assert_eq!(said, later);
        }
    }

    /// YGG-749: the side of the window buttons is under the layouts, on the side in use; a click on the other one is a choice, and
    /// one on the layout's own side takes it back.
    #[test]
    fn the_window_buttons_side_is_chosen_under_the_layouts() {
        use yggdrasil_conf::ButtonSide::{Left, Right};
        for layout in [DesktopLayout::MacOs, DesktopLayout::Windows] {
            assert!(page(layout, AppSub::Main).iter().any(|t| t == "Window buttons"));
        }
        let pal = yggdrasil_ui::theme::palette(true);
        let ctx = egui::Context::default();
        let mut conf = PanelConf::default();
        let mut click = |label: &str| {
            let shown = texts(&ctx, vec![], |ui| {
                buttons_row(ui, &pal, &mut conf);
            });
            let at = shown.iter().find(|(t, _)| t == label).unwrap().1.center();
            let mut changed = false;
            for events in ui::headless::click(at) {
                texts(&ctx, events, |ui| changed |= buttons_row(ui, &pal, &mut conf));
            }
            (changed, conf.window_buttons, conf.buttons())
        };
        assert_eq!(click("Right"), (true, Some(Right), Right));
        assert_eq!(click("Left"), (true, None, Left));
    }

    /// `yggdrasil-settings appearance:taskbar` (the taskbar's "Taskbar settings") opens the bar's page, which is the Taskbar
    /// section in the Windows-style layout.
    #[test]
    fn taskbar_settings_opens_the_bar_page() {
        assert_eq!(page_from("appearance:taskbar"), Page::Appearance);
        for sub in ["taskbar", "dock", "bar"] {
            assert_eq!(app_sub_from(sub), AppSub::Bar, "{sub}");
        }
        assert_eq!(app_sub_from(""), AppSub::Main);
    }

    /// The Taskbar section: the alignment's start is Left on a bottom or top taskbar and Top on a side one; a click on an edge,
    /// the alignment or the lock changes what is written to panel.conf.
    #[test]
    fn the_taskbar_section_names_its_alignment_by_the_edge_and_changes_the_conf() {
        let pal = yggdrasil_ui::theme::palette(true);
        let ctx = egui::Context::default();
        for (edge, start) in
            [(TaskbarEdge::Bottom, "Left"), (TaskbarEdge::Top, "Left"), (TaskbarEdge::Left, "Top"), (TaskbarEdge::Right, "Top")]
        {
            let mut conf = PanelConf { layout: DesktopLayout::Windows, taskbar_edge: edge, ..PanelConf::default() };
            let t: Vec<String> = texts(&ctx, vec![], |ui| {
                taskbar_rows(ui, &pal, &mut conf);
            })
            .into_iter()
            .map(|(t, _)| t)
            .collect();
            let at = t.iter().position(|x| x == "Alignment").unwrap();
            let after: Vec<&String> = t[at..].iter().filter(|x| *x == start || *x == "Center").collect();
            assert_eq!(after.len(), 2, "{edge:?}: {t:?}");
            let other = if start == "Left" { "Top" } else { "Left" };
            // the edges' row has all four words; the alignment row only its own
            assert_eq!(t.iter().filter(|x| *x == other).count(), 1, "{edge:?}: {t:?}");
        }
        // clicks: the Top edge, then the alignment's start (now Left, a top taskbar), then the lock
        let mut conf = PanelConf { layout: DesktopLayout::Windows, ..PanelConf::default() };
        let click = |label: &str, nth: usize, conf: &mut PanelConf| {
            let shown = texts(&ctx, vec![], |ui| {
                taskbar_rows(ui, &pal, conf);
            });
            let at = shown.iter().filter(|(t, _)| t == label).nth(nth).unwrap_or_else(|| panic!("{label}: {shown:?}")).1.center();
            let mut changed = false;
            for events in ui::headless::click(at) {
                texts(&ctx, events, |ui| changed |= taskbar_rows(ui, &pal, conf));
            }
            changed
        };
        assert!(click("Top", 0, &mut conf));
        assert_eq!(conf.taskbar_edge, TaskbarEdge::Top);
        assert!(click("Left", 1, &mut conf), "the alignment's Left, after the edges' Left");
        assert_eq!(conf.taskbar_align, TaskbarAlign::Start);
        assert!(conf.taskbar_locked);
        let shown = texts(&ctx, vec![], |ui| {
            taskbar_rows(ui, &pal, &mut conf);
        });
        // the lock's switch sits at the right end of its row (where the edges' words end), in the middle of its two lines
        let find = |label: &str| shown.iter().find(|(t, _)| t.starts_with(label)).unwrap().1;
        let y = (find("Lock the taskbar").top() + find("Keeps it from being moved").bottom()) / 2.0;
        let x = shown.iter().map(|(_, r)| r.right()).fold(0.0f32, f32::max);
        let mut changed = false;
        for events in ui::headless::click(egui::pos2(x - 10.0, y)) {
            texts(&ctx, events, |ui| changed |= taskbar_rows(ui, &pal, &mut conf));
        }
        assert!(changed && !conf.taskbar_locked, "unlocked");
        let text = conf.to_text();
        for line in [
            "layout = windows",
            "taskbar_edge = top",
            "taskbar_align = start",
            "taskbar_locked = no",
            "taskbar_autohide = no",
            "taskbar_bin = yes",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}: {text}");
        }
        assert_eq!(PanelConf::parse(&text), conf);
    }

    /// The Tiling switch beside the layout choice, in both layouts: a click on it turns the default of workspaces.conf to
    /// tiling and back to standard, the exceptions stay, and "Ask each time" shows as off and says where it is chosen.
    #[test]
    fn the_tiling_switch_writes_the_default_of_workspaces_conf() {
        use workspaces::{Conf, Default as Dflt, Profile};
        let pal = yggdrasil_ui::theme::palette(true);
        let ctx = egui::Context::default();
        for layout in [DesktopLayout::MacOs, DesktopLayout::Windows] {
            let first = page(layout, AppSub::Main);
            assert!(first.iter().any(|t| t == "Tiling"), "{layout:?}: {first:?}");
        }
        let flip = |c: &mut Conf| {
            let shown = texts(&ctx, vec![], |ui| {
                tiling_card(ui, &pal, c);
            });
            let title = shown.iter().find(|(t, _)| t == "Tiling").unwrap().1;
            let lowest = shown.iter().map(|(_, r)| r.bottom()).fold(0.0f32, f32::max);
            let at = egui::pos2(title.left() + 22.0, lowest + 20.0);
            let mut flipped = false;
            for events in ui::headless::click(at) {
                texts(&ctx, events, |ui| flipped |= tiling_card(ui, &pal, c));
            }
            flipped
        };
        let mut c = Conf { default: Dflt::Fixed(Profile::Standard), per: [Some(Profile::Standard), None, None, Some(Profile::Tiling)] };
        assert!(flip(&mut c));
        assert_eq!(c.default, Dflt::Fixed(Profile::Tiling));
        assert_eq!(c.per, [Some(Profile::Standard), None, None, Some(Profile::Tiling)], "the exceptions stay");
        let ask = Conf { default: Dflt::Ask, per: [None; 4] };
        let new = |c: &Conf| String::from_utf8(workspaces::written(c, &ask, b"default = ask\n")).unwrap();
        let text = new(&c);
        assert!(text.lines().any(|l| l == "default = tiling"), "{text}");
        assert_eq!(workspaces::parse(&text), c);
        assert!(flip(&mut c));
        assert_eq!(c.default, Dflt::Fixed(Profile::Standard));
        assert!(new(&c).lines().any(|l| l == "default = standard"));
        // Ask each time: the card says where it is chosen, and turning the switch on makes it tiling
        let mut c = Conf { default: Dflt::Ask, per: [None; 4] };
        let shown = texts(&ctx, vec![], |ui| {
            tiling_card(ui, &pal, &mut c);
        });
        assert!(shown.iter().any(|(t, _)| t.contains("set to Ask each time")), "{shown:?}");
        assert!(flip(&mut c));
        assert_eq!(c.default, Dflt::Fixed(Profile::Tiling));
    }
}

#[cfg(test)]
mod visibility_tests {
    use super::*;

    #[test]
    fn the_lighting_page_opens_by_its_name() {
        for arg in ["lighting", "lights", "rgb", "peripherals:lighting", "Lighting"] {
            assert_eq!(page_from(arg), Page::Peripherals, "{arg}");
            assert_eq!(peripheral_from(arg), peripherals::Sub::Lighting, "{arg}");
        }
        assert_eq!(peripheral_from("peripherals"), peripherals::Sub::Main);
    }

    #[test]
    fn a_trusted_network_that_is_not_home_says_how_to_list_its_devices() {
        let body = r#"{"networks":[],"status":"not_home","status_uuid":"u1","status_time":"2026-11-24T01:00:00Z"}"#;
        let mut l = devices::parse(body, "u1");
        l.monitor = "Heimdall".into();
        assert_eq!(l.status, "not_home");
        assert_eq!(lan_summary(&l, 0), "Only on your home network");
        let note = lan_note(&l).unwrap();
        assert!(note.contains("only on your home network") && note.contains("trust --home"), "{note}");
        assert!(note.contains(wifitrust::WIRED_HOME_TITLE), "{note}");
    }

    #[test]
    fn the_search_finds_tools_by_what_is_on_it() {
        let (_, name, _, group, words) = PAGES.iter().find(|(p, ..)| *p == Page::Tools).copied().unwrap();
        assert_eq!(group, "System");
        for q in ["tools", "event viewer", "task manager", "tools event viewer task manager", "journal", "logs"] {
            assert!(search_finds(name, words, q), "{q}");
        }
        let found: Vec<Page> = PAGES.iter().filter(|(_, n, _, _, w)| search_finds(n, w, "event viewer")).map(|(p, ..)| *p).collect();
        assert_eq!(found, [Page::Tools], "the Event Viewer is found on Tools alone");
        assert!(!search_finds(name, words, "bluetooth"));
        assert_eq!(page_from("tools"), Page::Tools, "yggdrasil-settings tools opens it");
    }

    #[test]
    fn battery_shows_only_on_a_computer_with_one() {
        let desktop = Computer { battery: false, ..Computer::default() };
        let laptop = Computer { battery: true, ..Computer::default() };
        assert!(!shown(Page::Battery, desktop));
        assert!(shown(Page::Battery, laptop));
        assert!(shown(Page::Power, desktop) && shown(Page::General, desktop));
        assert_eq!(instead(Page::Battery), Page::Power);
    }

    fn texts(draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
        ui::headless::frame(&egui::Context::default(), vec![], draw).into_iter().map(|(t, _)| t).collect()
    }

    /// Security > the monitor: the malware scan only with ClamAV, which does it (nothing said without it).
    #[test]
    fn the_malware_scan_is_there_only_with_clamav() {
        let pal = yggdrasil_ui::theme::palette(true);
        let draw = |clamav| {
            let mut app = App::bare();
            app.data.security =
                Some(security::Overview { name: "Monitor".into(), has_scan: true, clamav, ..security::Overview::default() });
            texts(|ui| {
                let c = ui.ctx().clone();
                app.page_monitor(ui, &pal, &c);
            })
        };
        assert!(draw(true).iter().any(|t| t == "Malware scan"));
        let without = draw(false);
        assert!(without.iter().any(|t| t == "Monitor"), "the monitor's page is there: {without:?}");
        assert!(!without.iter().any(|t| t == "Malware scan" || t.contains("ClamAV")), "{without:?}");
    }

    /// Security > the monitor: each alert says how serious it is in words, not by its dot's colour alone (YGG-503).
    #[test]
    fn an_alert_says_its_severity_in_words() {
        let pal = yggdrasil_ui::theme::palette(false);
        let alert = |severity: &str| security::Alert {
            time: 0,
            detector: format!("check-{severity}"),
            severity: severity.into(),
            summary: "Something happened".into(),
            process: String::new(),
            remote: String::new(),
            explain: None,
            attack: vec![],
        };
        let mut app = App::bare();
        app.sec_filter = 0; // everything
        let alerts = ["critical", "warning", "info"].map(alert).to_vec();
        app.data.security = Some(security::Overview { name: "Monitor".into(), running: true, alerts, ..security::Overview::default() });
        let drawn = texts(|ui| {
            let c = ui.ctx().clone();
            app.page_monitor(ui, &pal, &c);
        });
        for line in ["Critical · check-critical", "Warning · check-warning", "Note · check-info"] {
            assert!(drawn.iter().any(|t| t.starts_with(line)), "{line:?} not drawn: {drawn:?}");
        }
    }

    /// The Privacy card: a row only for what is installed (Heimdall's private microphone, its guard and clean copies, the
    /// apps' network rules); the look-alike warnings are Yggdrasil's own and always there.
    #[test]
    fn the_privacy_card_has_rows_only_for_what_is_installed() {
        let pal = yggdrasil_ui::theme::palette(true);
        let draw = |mic: privmic::Mic, pack: Option<privpack::Pack>| {
            let mut app = App::bare();
            app.data.private_mic = Some(Some(mic));
            app.data.privacy_pack = pack;
            texts(|ui| {
                let c = ui.ctx().clone();
                app.private_mic_group(ui, &pal, &c, pack.is_some());
            })
        };
        let none = privmic::Mic::default();
        assert_eq!(draw(none, None), Vec::<String>::new(), "Peripherals > Microphone without the program: no card at all");
        let only_own = draw(none, Some(privpack::Pack::default()));
        assert!(only_own.iter().any(|t| t == privpack::LOOKALIKE_TITLE), "{only_own:?}");
        for gone in ["Private microphone", privpack::GUARD_TITLE, privpack::FOLDERS_TITLE, privpack::STRIP_TITLE, privpack::VIEWERS_TITLE] {
            assert!(!only_own.iter().any(|t| t == gone), "{gone:?}: {only_own:?}");
        }
        assert!(!only_own.iter().any(|t| t.contains("Not installed") || t.contains("Not available")), "{only_own:?}");
        let all = privpack::Pack {
            guard_installed: true,
            strip_installed: true,
            viewers: Some(privpack::Viewers { on: true, apps: 3 }),
            ..privpack::Pack::default()
        };
        let every = draw(privmic::Mic { installed: true, enforce: true, node: true, ..none }, Some(all));
        for title in ["Private microphone", privpack::GUARD_TITLE, privpack::FOLDERS_TITLE, privpack::STRIP_TITLE, privpack::VIEWERS_TITLE]
        {
            assert!(every.iter().any(|t| t == title), "{title:?}: {every:?}");
        }
    }

    /// An open drop-down closes as Tab goes on from it, whatever page it is on: a key would change what lies under it, unseen.
    #[test]
    fn a_drop_down_closes_as_the_keyboard_leaves_it() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = App::bare();
        app.page = Page::Accessibility;
        app.data.access = Some(accessibility::State::default());
        let mut frame = eframe::Frame::_new_kittest();
        // some frames after a key: whether a list is open, and whether a drop-down has the keyboard
        let mut press = |key| {
            let mut at_one = false;
            for n in 0..4 {
                let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 760.0)));
                let events = if n == 0 { vec![event] } else { vec![] };
                let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
                    eframe::App::ui(&mut app, ui, &mut frame);
                });
                out.textures_delta.clear();
                let tree = out.platform_output.accesskit_update.expect("AccessKit is on");
                at_one = tree.nodes.iter().any(|(id, node)| *id == tree.focus && node.role() == egui::accesskit::Role::ComboBox);
            }
            (egui::Popup::is_any_open(&ctx), at_one)
        };
        assert!((0..150).any(|_| press(egui::Key::Tab).1), "Tab comes to a drop-down");
        assert_eq!(press(egui::Key::Enter), (true, true), "Enter opens it");
        // (Tab goes through its lines first)
        assert!((0..20).any(|_| !press(egui::Key::Tab).0), "Tab went on, and it is still open");
    }

    #[test]
    fn a_page_for_a_program_that_is_not_installed_is_not_listed() {
        let pages = [Page::Printers, Page::Firewall, Page::Restore, Page::Weather];
        for p in pages {
            assert!(!shown(p, Computer::default()), "{p:?} without its program");
            assert_eq!(instead(p), Page::General, "{p:?}");
        }
        let all = Computer { battery: false, printing: true, firewall: true, restore: true, weather: true };
        assert!(pages.into_iter().all(|p| shown(p, all)));
        assert!(!shown(Page::Printers, Computer { printing: false, ..all }) && shown(Page::Firewall, Computer { printing: false, ..all }));
    }
}

/// The page a page is a row on (it is not in the sidebar of its own).
fn parent(page: Page) -> Option<Page> {
    match page {
        Page::About | Page::DateTime | Page::Storage | Page::SoftwareUpdate | Page::Language | Page::Weather => Some(Page::General),
        Page::DefaultApps => Some(Page::Apps),
        _ => None,
    }
}

/// Under the layouts after a switch, while a program is open that it does not reach (GTK reads its stylesheet once).
const LAYOUT_LATER: &str = "Some open apps won't change until you reopen them.";

#[derive(Debug)]
enum Msg {
    /// Another `yggdrasil-settings PAGE` was started: turn to that page and come to the front (single.rs)
    Open(String),
    About(sys::About),
    Network(Box<sys::Network>),
    Bluetooth(sys::Bluetooth),
    Displays(sys::Displays),
    Sound(sys::Sound),
    Appearance(sys::Appearance),
    Power(Box<sys::Power>),
    Firewall(bool),
    Account(users::Account, String, Vec<users::Account>, Vec<(String, String)>),
    AccountDone(Result<String, String>),
    /// After another layout was chosen: whether a program is open that shows it only once it is started again.
    LayoutLater(bool),
    Security(security::Overview),
    Restore(restore::View),
    Scan(security::ScanReport),
    Logins((Vec<security::LogEntry>, Vec<security::LogEntry>)),
    SudoLog(Vec<security::LogEntry>),
    Password(Result<(), String>),
    Time(sys::Time),
    Weather(weather_ui::Weather),
    /// The weather's answer to a choice or a search made on its page.
    WeatherAnswer(Result<weather_ui::Weather, String>),
    Storage(general::Storage),
    /// Software update: the kept answer (true: read when the page opened) or a check's.
    SysUpdates(sysupdate::State, bool),
    /// Software update > Update history: the newest transactions in pacman's log.
    UpdHistory(Vec<yggdrasil_updates::history::Transaction>),
    Battery(battery::Info),
    Vpn(vpn::State),
    Media(media::Info),
    Access(accessibility::State),
    Language(general::Language),
    Apps(Vec<sys::Component>),
    Installed(Vec<appmgr::AppInfo>),
    /// Displays > Tablet mode (a 2-in-1 only) and Users > Fingerprint (a reader only), sent ahead of their page's data.
    Tablet(Option<laptop_ui::Tablet>),
    Fingerprint(Option<laptop_ui::Fingerprint>),
    /// Security and Peripherals > Microphone: the private microphone (None: its state could not be read), sent ahead of their page's data.
    PrivateMic(Option<privmic::Mic>),
    PrivacyPack(privpack::Pack),
    Defaults(Vec<defaults::Row>),
    Assistant(Vec<controls::State>),
    Printers(printers::State),
    AppSizes(std::collections::HashMap<String, u64>),
    DirSize(std::path::PathBuf, u64),
    /// What this Flatpak app may see (None: Flatpak does not know it).
    Flatpak(String, Option<flatpak::Access>),
    /// A language was downloaded or removed (Keyboard > Spelling and languages), or why not.
    Spell(Result<String, String>),
    /// Wi-Fi & network > Wi-Fi checks finished (the security monitor's report), or why not.
    WifiHealth(Result<wifihealth::Report, String>),
    /// A look at a network that is not home finished (the connection, what it heard or why not; devices.rs).
    LanLook(String, Result<devices::List, String>),
    /// "Connect before sign-in" was changed, and what the gate warned of; or why it wasn't
    NetGate(Result<Vec<String>, String>),
    /// A saved Wi-Fi network's Heimdall level and discoverable switch were read (after a change: why it did not take).
    WifiTrust(wifitrust::Trust, Option<String>),
    /// A saved wired network's Heimdall state was read (after a change: why it did not take).
    WiredTrust(wifitrust::Wired, Option<String>),
    /// Wi-Fi & network: the Wi-Fi lists read again after a scan (wifi_live.rs).
    WifiAir(sys::Air),
    Done(Page, Result<(), String>),
}

#[derive(Default)]
struct Data {
    accounts: Option<Vec<users::Account>>,
    /// The optional groups this system has: (name, what it allows).
    opt_groups: Vec<(String, String)>,
    restore: Option<restore::View>,
    security: Option<security::Overview>,
    account: Option<(users::Account, String)>,
    about: Option<sys::About>,
    network: Option<sys::Network>,
    bluetooth: Option<sys::Bluetooth>,
    displays: Option<sys::Displays>,
    sound: Option<sys::Sound>,
    appearance: Option<sys::Appearance>,
    power: Option<sys::Power>,
    firewall: Option<bool>,
    time: Option<sys::Time>,
    storage: Option<general::Storage>,
    sys_updates: Option<sysupdate::State>,
    battery: Option<battery::Info>,
    vpn: Option<vpn::State>,
    access: Option<accessibility::State>,
    language: Option<general::Language>,
    weather: Option<weather_ui::Weather>,
    apps: Option<Vec<sys::Component>>,
    installed: Option<Vec<appmgr::AppInfo>>,
    tablet: Option<laptop_ui::Tablet>,
    fingerprint: Option<laptop_ui::Fingerprint>,
    defaults: Option<Vec<defaults::Row>>,
    assistant: Option<Vec<controls::State>>,
    printers: Option<printers::State>,
    /// None until read; Some(None) when it could not be read.
    private_mic: Option<Option<privmic::Mic>>,
    /// The privacy pack's switches (Security > Privacy), None until read.
    privacy_pack: Option<privpack::Pack>,
}

/// A row of the privacy pack: title, grey line, the note instead of a switch, the switch's state, the pref it sets (None: the
/// viewers' rule).
type PackRow = (&'static str, &'static str, Option<&'static str>, bool, Option<&'static str>);

/// A switch of the privacy pack that was moved: one of the person's prefs, or the viewers' rule (with the password).
enum PackChange {
    Pref(&'static str, bool),
    Viewers(bool),
}

#[derive(Default)]
struct AddForm {
    open: bool,
    full: String,
    login: String,
    /// The login name was typed by hand: stop suggesting one from the full name.
    login_touched: bool,
    admin: bool,
    pw: String,
    pw2: String,
}

/// What the accent's code field takes.
const ACCENT_CODES: &str = "Choose a color or type a code: #7c54d6, 124,84,214, rgb(124 84 214), hsl(258 62% 59%)";
/// How long a colour picked for the accent must stay put before it is applied (every program's colours are made again).
const ACCENT_SETTLE: Duration = Duration::from_millis(600);

/// The accent colour picked, once it has come to rest: not changed for `ACCENT_SETTLE`, no code still being typed (a code is
/// applied when the field is left or Enter is pressed), no button held (a drag in the picker). None: nothing to apply yet.
fn accent_settled(pick: Option<([u8; 3], Instant)>, typing: bool, pointer_down: bool) -> Option<[u8; 3]> {
    let (colour, at) = pick?;
    (!typing && !pointer_down && at.elapsed() >= ACCENT_SETTLE).then_some(colour)
}

struct App {
    page: Page,
    search: String,
    /// A narrow window's list of pages is open over the page.
    pages_open: bool,
    /// Esc closed that list: the keyboard goes back to its button in the next frame (this one still keeps it to the list).
    pages_closed: bool,
    /// The page whose row the list of pages has brought into view, how far down the list that is and how high the list: it does so once
    /// for each (a new window gets its size and its fonts a moment later), and scrolls with the person from then on.
    listed: Option<(Page, egui::Vec2)>,
    data: Data,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    loading: Option<Page>,
    status: String,
    /// Another layout was chosen while a GTK program was open (Appearance > Layout says what that means).
    layout_later: bool,
    /// The join window: a secured network's password, or a hidden network's name, security and password (wifi_ui).
    wifi_join: Option<yggdrasil_netjoin::join::Request>,
    /// A saved network heard only from routers never joined, whose join is being asked about (its profile's id; YGG-221).
    wifi_confirm: Option<String>,
    /// Restore points: the one asked to be started once, waiting for its answer.
    once_ask: Option<u64>,
    /// Wi-Fi & network: the saved network whose own page is open (its profile's id), what is being changed on it, and
    /// whether "Forget" was asked.
    net_open: Option<String>,
    net_draft: Option<netconf::Profile>,
    net_forget: bool,
    /// What Heimdall's gate warned of when "Connect before sign-in" was turned off (netgate.rs).
    gate_warned: Vec<String>,
    /// The open saved Wi-Fi network's Heimdall level and discoverable switch (wifitrust.rs), and the profile being read or
    /// changed (the switch waits meanwhile: a change waits for the password).
    wifi_trust: Option<wifitrust::Trust>,
    wifi_trust_busy: Option<String>,
    /// The open saved wired network's Heimdall state, and the "Keep my real hardware address" choice for making it home.
    wired_trust: Option<wifitrust::Wired>,
    wired_real: bool,
    /// The saved network's page was opened from Previously connected networks (its back button returns there).
    net_from_history: bool,
    /// Wi-Fi & network: a network that is not saved, whose page is open (wifi_ui.rs).
    wifi_air: Option<wifi_ui::AirKey>,
    /// The Wi-Fi lists as shown, in a steady order (wifi_live.rs), and the thread that scans while they are on screen (none in
    /// the tests: nothing is ever scanned there)
    wifi_shown: wifi_live::Shown,
    wifi_scan: Option<wifi_live::Scanner>,
    /// Wi-Fi & network > Previously connected networks is open.
    wifi_history: bool,
    /// `yggdrasil-settings network:wifi=NAME`: that network's page, opened once the list is read.
    wifi_start: Option<String>,
    /// The Wi-Fi switch as turned, until the change has run: a read of the page that was under way kept the old state and
    /// turned the switch back for a moment, as if it had switched itself off.
    wifi_wish: Option<bool>,
    /// Wi-Fi & network > Devices: the list is open; the device whose page is open (its hardware address); the owner's own
    /// names; the name being typed.
    lan_open: bool,
    lan_dev: Option<String>,
    lan_names: std::collections::BTreeMap<String, String>,
    lan_rename: Option<String>,
    /// A network's page: the look at it while the page is open (HEI-74): the connection, and what it heard (None: still
    /// listening). It goes when the page does; nothing of it is kept.
    lan_look: Option<(String, Option<Result<devices::List, String>>)>,
    /// Wi-Fi & network > Wi-Fi checks: the page is open, a check is running, the last result.
    wifi_check_open: bool,
    /// Wi-Fi & network > Several connections at once, while it is open (multilink_ui.rs)
    multilink: Option<multilink_ui::Panel>,
    wifi_check_running: bool,
    /// Software update: the repositories are being asked (a check runs on a thread of its own), the part open, Update
    /// History's transactions (read when it opens) and the clock's format for "Checked 10:42".
    sys_checking: bool,
    upd_sub: sysupdate::Sub,
    /// Software update > Firmware (fwupd): its own state, read when it is opened.
    firmware: firmware::State,
    sys_history: Option<Vec<yggdrasil_updates::history::Transaction>>,
    sys_clock24: bool,
    /// Until when automatic checks are paused (yggdrasil_updates::pause), read when the page opens.
    sys_paused: Option<i64>,
    wifi_check: Option<Result<wifihealth::Report, String>>,
    // Security page
    sec_filter: usize,
    /// The alert whose explanation is open (its time and detector).
    sec_open: Option<(i64, String)>,
    sec_sub: SecSub,
    demo_scroll: u32,
    demo_offset: f32,
    distress: distress::State,
    games: games::State,
    /// Password logs: (sign-ins, failed attempts) and sudo history, read when the page opens.
    logins: Option<(Vec<security::LogEntry>, Vec<security::LogEntry>)>,
    sudo_log: Option<Vec<security::LogEntry>>,
    log_busy: bool,
    scan_busy: bool,
    scan_report: Option<security::ScanReport>,
    /// Settings > Security: the exclusion being typed for the automatic scans.
    scan_exclude_new: String,
    // Users page: the password form
    pw_open: bool,
    pw_cur: String,
    pw_new: String,
    pw_confirm: String,
    pw_msg: Option<(String, bool)>,
    pw_busy: bool,
    // Users page: adding and removing other accounts
    acct_form: AddForm,
    acct_busy: bool,
    /// Users > Fingerprint: an enrolment is waiting for a finger (cleared by its thread).
    fp_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    acct_msg: Option<(String, bool)>,
    /// The account asked to be removed (waiting for the confirmation) and whether its home folder goes too.
    acct_remove: Option<(String, bool)>,
    /// The account shown in detail on the Users page (None: your own).
    acct_sel: Option<String>,
    /// Setting another account's password: open, the new one twice.
    other_pw: (bool, String, String),
    /// The full name being edited: (account, text).
    name_edit: Option<(String, String)>,
    /// Date & time's map and list of time zones (made when the page is first shown).
    zone_picker: Option<yggdrasil_tzpicker::Picker>,
    /// General > Weather: the search being typed and what it found (weather_ui.rs).
    weather: weather_ui::State,
    /// What the icon-pack install box holds: a folder, an archive or a link.
    icon_src: String,
    /// Appearance > Fonts: the fonts to choose from as found here (None: look again on the next visit).
    font_found: Option<Vec<yggdrasil_ui::fonts::Found>>,
    /// Appearance > Fonts: adding fonts and the installed ones.
    font_lib: fonts_ui::Library,
    /// Files dropped on the window from other programs (winit has none on Wayland; yggdrasil-ui's dnd), for the Fonts page.
    dnd: Option<yggdrasil_ui::dnd::Dnd>,
    dnd_tried: bool,
    // Apps page
    app_tab: usize,
    /// Which part of Appearance is open.
    app_sub: AppSub,
    /// Appearance: the accent colour picker's code field (and whether it had the keyboard in the last frame), and a colour
    /// picked there that waits to come to rest (with when it was last changed) before it is applied.
    accent_text: String,
    accent_typing: bool,
    accent_pick: Option<([u8; 3], Instant)>,
    /// Appearance > Top bar and dock (Taskbar in the Windows-style layout): the bar add-ons (id, name, shown), read when the page
    /// is first shown.
    bar_addons: Option<Vec<(String, String, bool)>>,
    /// The start button's own picture, on the same page (start_picture.rs).
    start_picture: start_picture::StartPicture,
    key_sub: KeySub,
    shortcuts: shortcuts_ui::State,
    /// Peripherals: its Mouse and Keyboard pages (peripherals.rs).
    peri: peripherals::State,
    spell: spelling::State,
    /// The lock screen previews are being (or have been) drawn for this visit to the page.
    lock_previews_started: bool,
    /// Appearance > Boot screen: what `bootscreen get` said (and when), the picture being chosen, and a change under way.
    boot_info: Option<(std::time::Instant, serde_json::Value)>,
    boot_pic: String,
    splash_pic: String,
    /// Bluetooth: the search for devices nearby (only while the page is open), the paired device whose page is open and whether
    /// Forget was asked on it, and the device being paired or connected.
    bt_scan: Option<bluetooth_ui::Scanner>,
    /// VPN > Add VPN Configuration is open, and its form (wiped when it closes: a pasted configuration holds a key).
    vpn_add: bool,
    vpn_form: vpn::Form,
    /// Peripherals > Camera or Microphone while open, what they read, and the preview and level meter (only while shown).
    media: Option<media::Sub>,
    media_info: Option<media::Info>,
    cam_pick: Option<std::path::PathBuf>,
    cam_preview: Option<media::Preview>,
    mic_meter: Option<media::Meter>,
    /// Appearance > Wallpaper's preview of the lock screen and the desktop (dropped when that page is left).
    wall_preview: Option<wallpaper::Preview>,
    wall_light: Option<wallday::Row>,
    wall_accent: wallmatch::Accent,
    /// The style in force (appearance.conf), also when no page that shows it is open.
    dark: bool,
    /// Accessibility > Zoom while its slider is dragged (applied when let go).
    zoom_drag: Option<f32>,
    bt_open: Option<String>,
    bt_forget: bool,
    bt_pairing: Option<String>,
    bt_pairing_done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Bluetooth > Controllers: the controller whose options are open (its address or serial), and Add a controller: None when
    /// not adding, Some(None) while picking the kind, Some(Some(model)) while looking for it.
    pad_sel: Option<String>,
    pad_add: Option<Option<gamepads::Model>>,
    boot_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ws_conf: workspaces::Conf,
    app_sort: usize,
    app_sel: Option<String>,
    /// Settings > Apps marks names that imitate others (the privacy pack's lookalike_warnings, read when the page opens).
    lookalike_warn: bool,
    /// What you decided for the open app in Ask mode, refreshed every few seconds.
    ask_cache: Option<(std::time::Instant, String, Vec<appmgr::Decision>)>,
    // Developer options: logo clicks (while the ` key is held) toward the unlock, and its confirmation
    dev_clicks: u8,
    dev_last: std::time::Instant,
    dev_prompt: bool,
    /// About > Report a problem's window.
    report_ui: report_ui::ReportUi,
    /// Power > Graphics card: its own page while open (`power:gpu` opens on it), and the panel it shows (dropped, with its
    /// readout, when the page is left).
    power_gpu: bool,
    gpu_panel: Option<gpu::Panel>,
    /// Power > Processor: the same for the processor (`power:cpu`).
    power_cpu: bool,
    cpu_panel: Option<cpu::Panel>,
    /// Power > Cooling: the case fans and pumps (`power:cooling`; `power:fans` too).
    power_fans: bool,
    fans_panel: Option<fans::Panel>,
    /// Security > Limbo (`security:limbo`): dropped when the page is left.
    limbo_panel: Option<limbo_ui::Panel>,
    /// Security's Remote-access holds group (Heimdall's): read when the page opens, dropped when it is left.
    holds_panel: Option<holds_ui::Panel>,
    /// The monitor's Names beside addresses (Heimdall's switch): read when the page opens, dropped when it is left.
    dns_names_panel: Option<dnsnames_ui::Panel>,
    /// A Wi-Fi network's switch for updates that wait: read when the page opens, dropped when it is left.
    net_wait: Option<netwait_ui::Panel>,
    /// Cloud storage (`yggdrasil-settings cloud`, Minos's sidebar opens it): dropped when the page is left.
    cloud_panel: Option<clouddrives_ui::Panel>,
    /// Storage > Free up space (`storage:cleanup`).
    free_up: bool,
    /// Its counting and cleaning: dropped when the page is left, so that nothing is counted any more.
    cleanup: Option<cleanup_ui::Panel>,
    /// Storage > Storage analyzer (`storage:map`), and the drive it shows (drivemap_ui.rs).
    map_open: bool,
    drive_map: Option<drivemap_ui::Panel>,
    /// Power > Graphics card: the unlock's confirmation while open (with the date of Sarina's last backup), and its checkbox.
    unlock_confirm: Option<Option<String>>,
    unlock_read: bool,
    app_filter: String,
    app_system: bool,
    app_folder: String,
    app_confirm: Option<apps_ui::Confirm>,
    app_sizes: std::collections::HashMap<String, u64>,
    dir_sizes: std::collections::HashMap<std::path::PathBuf, u64>,
    /// What the Flatpak app whose page is open may see: read when it opens (None until then).
    flatpak: Option<(String, Option<flatpak::Access>)>,
    owners: std::collections::HashMap<String, Option<(String, bool)>>,
    /// The shape and colouring chosen for the Liki pack (indexes into BRAND_SHAPES and BRAND_STYLES).
    brand_shape: usize,
    brand_style: usize,
    /// The open page read again now and then on a thread of its own, waking the window only for a change (refresh.rs; none
    /// in the tests)
    refresher: Option<refresh::Refresher>,
    /// A file in the settings folder was written (refresh::watch_config): the text size and the look are read again
    config_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Displays > Night light: its settings, whether it is on now, and the thread that keeps the tint (read when first shown).
    night: Option<(nightlight::Settings, bool, Sender<nightlight::Cmd>)>,
    /// Settings > Displays: the display selected, a drag in the arrangement box, "Keep these display settings?".
    displays_ui: displays_ui::State,
    /// The path shown in the last frame (nav.rs), to start a level just opened at its top.
    last_path: Vec<String>,
    levels: keys::Levels,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let mut app = App::bare();
        app.refresher = Some(refresh::Refresher::start(app.tx.clone(), ctx.clone()));
        app.wifi_scan = Some(wifi_live::Scanner::start(app.tx.clone(), ctx.clone()));
        refresh::apply_accessibility(ctx);
        refresh::watch_config(ctx.clone(), app.config_changed.clone());
        app.load(app.page, ctx);
        // the pages later `yggdrasil-settings PAGE` hand to this one (single.rs)
        let (tx, ctx2) = (app.tx.clone(), ctx.clone());
        single::listen(move |arg| {
            let _ = tx.send(Msg::Open(arg));
            ctx2.request_repaint();
        });
        app
    }

    /// The app before anything is read (the tests start from here).
    fn bare() -> Self {
        let (tx, rx) = channel();
        let mut app = App {
            page: start_page(),
            search: String::new(),
            pages_open: false,
            pages_closed: false,
            listed: None,
            data: Data::default(),
            tx,
            rx,
            loading: None,
            status: String::new(),
            layout_later: false,
            wifi_join: None,
            wifi_confirm: None,
            once_ask: None,
            net_open: None,
            net_draft: None,
            gate_warned: vec![],
            wifi_trust: None,
            wifi_trust_busy: None,
            wired_trust: None,
            wired_real: false,
            net_forget: false,
            net_from_history: false,
            wifi_air: None,
            wifi_shown: wifi_live::Shown::default(),
            wifi_scan: None,
            // `yggdrasil-settings network:known` opens Previously connected networks
            wifi_history: start_sub() == "known",
            wifi_wish: None,
            wifi_start: std::env::args().nth(1).and_then(|a| {
                let at = "network:wifi=".len();
                (a.len() > at && a.is_char_boundary(at) && a[..at].eq_ignore_ascii_case("network:wifi=")).then(|| a[at..].to_string())
            }),
            // `yggdrasil-settings network:devices` (the link in a new-device alert)
            lan_open: start_sub() == "devices",
            lan_dev: None,
            lan_names: devices::read_names(),
            lan_rename: None,
            lan_look: None,
            wifi_check_open: start_sub() == "checks",
            multilink: None,
            wifi_check_running: false,
            sys_checking: false,
            upd_sub: if start_sub() == "firmware" { sysupdate::Sub::Firmware } else { sysupdate::Sub::Main },
            firmware: Default::default(),
            sys_history: None,
            sys_clock24: true,
            sys_paused: None,
            wifi_check: None,
            sec_filter: 1,
            sec_open: None,
            // a debug build may start scrolled down by $YGGDRASIL_SETTINGS_SCROLL pixels (screenshots of a long page)
            demo_scroll: if start_sub().starts_with("distress-demo-") || debug_scroll().is_some() { 8 } else { 0 },
            demo_offset: debug_scroll().unwrap_or(if start_sub() == "distress-demo-warn" { 100_000.0 } else { 430.0 }),
            sec_sub: match start_sub().as_str() {
                "monitor" | "heimdall" => SecSub::Monitor,
                "logins" => SecSub::Logins,
                "sudo" => SecSub::Sudo,
                "distress-demo" | "distress-demo-warn" | "distress-demo-mid" | "distress" => SecSub::Distress,
                "limbo" => SecSub::Limbo,
                _ => SecSub::Main,
            },
            games: games::State::default(),
            distress: match start_sub().as_str() {
                "distress-demo" => distress::State::demo(false),
                "distress-demo-warn" => distress::State::demo(true),
                "distress-demo-mid" => distress::State::demo(false),
                _ => distress::State::default(),
            },
            logins: None,
            sudo_log: None,
            log_busy: false,
            scan_busy: false,
            scan_report: None,
            scan_exclude_new: String::new(),
            pw_open: false,
            pw_cur: String::new(),
            pw_new: String::new(),
            pw_confirm: String::new(),
            pw_msg: None,
            pw_busy: false,
            acct_form: AddForm::default(),
            acct_busy: false,
            fp_busy: Default::default(),
            acct_msg: None,
            acct_remove: None,
            acct_sel: None,
            other_pw: (false, String::new(), String::new()),
            name_edit: None,
            zone_picker: None,
            weather: Default::default(),
            icon_src: String::new(),
            font_found: None,
            font_lib: Default::default(),
            dnd: None,
            dnd_tried: false,
            app_tab: 0,
            accent_text: String::new(),
            accent_typing: false,
            accent_pick: None,
            bar_addons: None,
            start_picture: Default::default(),
            app_sub: app_sub_from(&start_sub()),
            // `yggdrasil-settings keyboard:shortcuts`, and the old `yggdrasil-settings shortcuts`, open the list itself
            shortcuts: Default::default(),
            key_sub: if start_sub() == "shortcuts" || std::env::args().nth(1).is_some_and(|a| a.eq_ignore_ascii_case("shortcuts")) {
                KeySub::Shortcuts
            } else if start_sub() == "spelling" {
                KeySub::Spelling
            } else {
                KeySub::Main
            },
            peri: peripherals::State::on(start_peripheral()),
            spell: Default::default(),
            lock_previews_started: false,
            boot_info: None,
            boot_pic: String::new(),
            splash_pic: String::new(),
            bt_scan: None,
            // `yggdrasil-settings vpn:add` opens Add VPN Configuration
            vpn_add: start_page() == Page::Vpn && start_sub() == "add",
            vpn_form: Default::default(),
            // `yggdrasil-settings peripherals:camera` / `peripherals:microphone`
            media: match (start_page(), start_sub().as_str()) {
                (Page::Peripherals, "camera") => Some(media::Sub::Camera),
                (Page::Peripherals, "microphone" | "mic") => Some(media::Sub::Microphone),
                _ => None,
            },
            media_info: None,
            cam_pick: None,
            cam_preview: None,
            mic_meter: None,
            wall_preview: None,
            wall_light: None,
            wall_accent: Default::default(),
            dark: true,
            zoom_drag: None,
            bt_open: None,
            bt_forget: false,
            bt_pairing: None,
            bt_pairing_done: Default::default(),
            pad_sel: None,
            pad_add: None,
            boot_busy: Default::default(),
            ws_conf: workspaces::load(),
            app_sort: 0,
            app_sel: None,
            lookalike_warn: true,
            ask_cache: None,
            dev_clicks: 0,
            dev_last: std::time::Instant::now(),
            dev_prompt: false,
            report_ui: report_ui::ReportUi::default(),
            power_gpu: start_sub() == "gpu",
            gpu_panel: None,
            power_cpu: start_sub() == "cpu",
            cpu_panel: None,
            power_fans: matches!(start_sub().as_str(), "cooling" | "fans"),
            fans_panel: None,
            limbo_panel: None,
            holds_panel: None,
            dns_names_panel: None,
            net_wait: None,
            cloud_panel: None,
            free_up: start_page() == Page::Storage && start_sub() == cleanup_ui::SUB,
            cleanup: None,
            map_open: start_page() == Page::Storage && start_sub() == drivemap_ui::SUB,
            drive_map: None,
            unlock_confirm: None,
            unlock_read: false,
            app_filter: String::new(),
            app_system: false,
            app_folder: String::new(),
            app_confirm: None,
            app_sizes: Default::default(),
            dir_sizes: Default::default(),
            flatpak: None,
            owners: Default::default(),
            brand_shape: 0,
            brand_style: 0,
            refresher: None,
            config_changed: Default::default(),
            night: None,
            displays_ui: Default::default(),
            last_path: Vec::new(),
            levels: Default::default(),
        };
        // `yggdrasil-settings apps:ID` opens that app's own page (links from the dock or the notch)
        if let Some(id) = std::env::args().nth(1).and_then(|a| a.strip_prefix("apps:").map(String::from)).filter(|s| !s.is_empty()) {
            app.app_sel = Some(id);
        }
        app
    }

    /// Read a page's state on a background thread.
    fn load(&mut self, page: Page, ctx: &egui::Context) {
        if page == Page::Peripherals {
            self.peri.open(ctx);
        }
        if page == Page::SoftwareUpdate && self.upd_sub == sysupdate::Sub::Firmware {
            self.firmware.open(ctx);
        }
        if page == Page::Apps {
            self.lookalike_warn = privpack::pref(yggdrasil_ui::privacy_prefs::LOOKALIKE_WARNINGS);
        }
        self.loading = Some(page);
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let shown = self.refresher.clone();
        std::thread::spawn(move || {
            let msgs = read_page(page, &tx);
            if msgs.is_empty() {
                return;
            }
            // what the page shows now: reading it again wakes the window only when that changes
            if let Some(r) = &shown {
                r.seen(&page_key(page), &msgs);
            }
            for m in msgs {
                let _ = tx.send(m);
            }
            ctx.request_repaint();
        });
    }

    /// Run a change on a background thread, then reload the page.
    /// Files dragged over the window and dropped on it: for Appearance > Fonts only (elsewhere a drop does nothing).
    fn pump_dnd(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if !self.dnd_tried {
            self.dnd_tried = true;
            self.dnd = yggdrasil_ui::dnd::init(frame, ctx);
        }
        let on_fonts = self.page == Page::Appearance && self.app_sub == AppSub::Font;
        let Some(dnd) = &mut self.dnd else { return };
        while let Ok(ev) = dnd.events.try_recv() {
            match ev {
                yggdrasil_ui::dnd::DndEvent::Hover(_) => self.font_lib.hover = on_fonts,
                yggdrasil_ui::dnd::DndEvent::Leave => self.font_lib.hover = false,
                yggdrasil_ui::dnd::DndEvent::Drop { paths, .. } => {
                    self.font_lib.hover = false;
                    if on_fonts {
                        self.font_lib.dropped.extend(paths);
                    }
                }
                yggdrasil_ui::dnd::DndEvent::Finished => dnd.finished(),
            }
        }
    }

    fn change(&mut self, ctx: &egui::Context, f: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let tx = self.tx.clone();
        let page = self.page;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = f();
            let _ = tx.send(Msg::Done(page, r));
            ctx.request_repaint();
        });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Open(arg) => {
                    if !arg.is_empty() {
                        self.page = page_from(&arg);
                        if self.page == Page::Peripherals {
                            self.peri = peripherals::State::on(peripheral_from(&arg));
                        }
                        // `yggdrasil-settings appearance:taskbar` (the taskbar's "Taskbar settings") with Settings already open
                        if self.page == Page::Appearance {
                            self.app_sub =
                                app_sub_from(&arg.to_lowercase().split_once(':').map(|(_, s)| s.to_string()).unwrap_or_default());
                        }
                        self.power_gpu = false;
                        self.power_cpu = false;
                        self.power_fans = false;
                        // `storage:cleanup` with Settings already open
                        let sub = |s: &str| self.page == Page::Storage && arg.to_lowercase().ends_with(&format!(":{s}"));
                        (self.free_up, self.map_open) = (sub(cleanup_ui::SUB), sub(drivemap_ui::SUB));
                        let page = self.page;
                        self.load(page, ctx);
                    }
                    // to the front: Wayland lets the compositor do it, not the window itself
                    std::thread::spawn(|| {
                        if let Some(d) = yggdrasil_wm::Desk::detect() {
                            d.focus_class("yggdrasil-settings");
                        }
                    });
                }
                Msg::About(v) => self.data.about = Some(v),
                Msg::Network(mut v) => {
                    self.wifi_shown.update(std::time::Instant::now(), &v);
                    if let Some(on) = self.wifi_wish {
                        v.wifi_on = on;
                    }
                    self.data.network = Some(*v);
                }
                Msg::Bluetooth(v) => self.data.bluetooth = Some(v),
                Msg::Displays(v) => self.data.displays = Some(v),
                Msg::Sound(v) => self.data.sound = Some(v),
                Msg::Appearance(v) => self.data.appearance = Some(v),
                Msg::Power(v) => self.data.power = Some(*v),
                Msg::Firewall(v) => self.data.firewall = Some(v),
                Msg::Account(a, k, all, groups) => {
                    self.data.account = Some((a, k));
                    self.data.accounts = Some(all);
                    self.data.opt_groups = groups;
                }
                Msg::AccountDone(r) => {
                    self.acct_busy = false;
                    match r {
                        Ok(m) => {
                            self.acct_msg = Some((m, true));
                            self.acct_form = AddForm::default();
                            self.acct_remove = None;
                            self.name_edit = None;
                            self.load(Page::Users, ctx);
                        }
                        Err(e) => self.acct_msg = Some((e, false)),
                    }
                    continue;
                }
                Msg::Security(o) => self.data.security = Some(o),
                Msg::Logins(l) => {
                    self.logins = Some(l);
                    self.log_busy = false;
                }
                Msg::SudoLog(l) => {
                    self.sudo_log = Some(l);
                    self.log_busy = false;
                }
                Msg::Restore(r) => self.data.restore = Some(r),
                Msg::Defaults(r) => self.data.defaults = Some(r),
                Msg::Assistant(a) => self.data.assistant = Some(a),
                Msg::Printers(p) => self.data.printers = Some(p),
                Msg::LayoutLater(later) => {
                    self.layout_later = later;
                    continue;
                }
                Msg::Scan(r) => {
                    self.scan_busy = false;
                    self.scan_report = Some(r);
                    continue;
                }
                Msg::Password(r) => {
                    self.pw_busy = false;
                    match r {
                        Ok(()) => {
                            self.pw_msg = Some(("Password changed. Your keyring uses the new password too.".into(), true));
                            self.pw_open = false;
                            self.load(Page::Users, ctx);
                        }
                        Err(e) => self.pw_msg = Some((e, false)),
                    }
                    continue;
                }
                Msg::Time(v) => self.data.time = Some(v),
                Msg::Storage(v) => self.data.storage = Some(v),
                Msg::UpdHistory(h) => self.sys_history = Some(h),
                Msg::SysUpdates(v, opened) => {
                    let now = yggdrasil_updates::pause::now();
                    if opened {
                        self.sys_paused = yggdrasil_updates::pause::until(now);
                    }
                    // on opening, an old answer is asked again (only then: nothing is checked while the page is closed), unless
                    // updates are paused
                    let again = opened && v.stale(now) && self.sys_paused.is_none();
                    if !opened {
                        self.sys_checking = false;
                    }
                    self.data.sys_updates = Some(v);
                    self.sys_clock24 = yggdrasil_conf::PanelConf::load().clock_24h;
                    if again {
                        self.check_sys_updates(ctx);
                    }
                }
                Msg::Battery(v) => self.data.battery = Some(v),
                Msg::Vpn(v) => self.data.vpn = Some(v),
                Msg::Access(v) => self.data.access = Some(v),
                Msg::Media(v) => self.media_info = Some(v),
                Msg::Language(v) => self.data.language = Some(v),
                Msg::Weather(v) => self.data.weather = Some(v),
                Msg::WeatherAnswer(v) => self.weather_answered(v),
                Msg::Apps(v) => self.data.apps = Some(v),
                Msg::Installed(v) => self.data.installed = Some(v),
                Msg::Tablet(v) => {
                    self.data.tablet = v;
                    continue;
                }
                Msg::Fingerprint(v) => {
                    self.data.fingerprint = v;
                    continue;
                }
                Msg::PrivateMic(v) => {
                    self.data.private_mic = Some(v);
                    continue;
                }
                Msg::PrivacyPack(v) => {
                    self.data.privacy_pack = Some(v);
                    continue;
                }
                Msg::AppSizes(m) => {
                    self.app_sizes = m;
                    continue;
                }
                Msg::Flatpak(id, access) => {
                    // (the answer about an app whose page was left meanwhile is of no use)
                    if self.flatpak.as_ref().is_some_and(|(open, _)| *open == id) {
                        self.flatpak = Some((id, access));
                    }
                    continue;
                }
                Msg::DirSize(p, n) => {
                    self.dir_sizes.insert(p, n);
                    continue;
                }
                Msg::NetGate(r) => {
                    let r = r.map(|warned| self.gate_warned = warned);
                    let _ = self.tx.send(Msg::Done(Page::Network, r));
                    continue;
                }
                Msg::WifiTrust(t, err) => {
                    self.wifi_trust_busy = None;
                    if let Some(e) = err {
                        self.status = e;
                    }
                    self.wifi_trust = Some(t);
                    continue;
                }
                Msg::WiredTrust(w, err) => {
                    self.wifi_trust_busy = None;
                    if let Some(e) = err {
                        self.status = e;
                    }
                    self.wired_trust = Some(w);
                    continue;
                }
                Msg::WifiAir(a) => {
                    if let Some(n) = self.data.network.as_mut() {
                        n.take_air(a);
                        self.wifi_shown.update(std::time::Instant::now(), n);
                    }
                    continue;
                }
                Msg::WifiHealth(r) => {
                    self.wifi_check_running = false;
                    self.wifi_check = Some(r);
                    continue;
                }
                Msg::LanLook(uuid, r) => {
                    // only for the page still open, and only the look it is waiting for
                    if let Some((u, slot)) = self.lan_look.as_mut() {
                        if *u == uuid && slot.is_none() {
                            *slot = Some(r);
                        }
                    }
                    continue;
                }
                Msg::Spell(r) => {
                    self.spell.busy = None;
                    self.spell.note = match r {
                        Ok(s) => s,
                        Err(e) => e,
                    };
                    self.spell.reload();
                    continue;
                }
                Msg::Done(page, r) => {
                    // the change has run, so what is read from now on is the truth
                    self.wifi_wish = None;
                    self.status = match r {
                        Ok(()) => String::new(),
                        Err(e) if e.is_empty() => "Couldn't make that change.".into(),
                        Err(e) => e,
                    };
                    self.load(page, ctx);
                    continue;
                }
            }
            self.loading = None;
        }
    }
}

/// Debug builds only: how far down to start ($YGGDRASIL_SETTINGS_SCROLL, pixels), for screenshots of long pages.
fn debug_scroll() -> Option<f32> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("YGGDRASIL_SETTINGS_SCROLL").ok().and_then(|v| v.parse().ok())
}

/// `yggdrasil-settings security:monitor` (or `appearance:icons`) opens a page inside the page.
/// The Appearance page an argument's part after the colon names (`appearance:fonts`); `taskbar` and `dock` are the page of the
/// layout in use (Taskbar or Top bar and dock), which the taskbar's "Taskbar settings" opens.
fn app_sub_from(sub: &str) -> AppSub {
    match sub {
        "icons" => AppSub::Icons,
        "font" | "fonts" => AppSub::Font,
        "font-text" | "fonts-text" => AppSub::FontText,
        "font-code" | "fonts-code" => AppSub::FontCode,
        "bar" | "taskbar" | "dock" => AppSub::Bar,
        "notifs" => AppSub::Notifs,
        "wallpaper" => AppSub::Wallpaper,
        "lock" => AppSub::Lock,
        "workspaces" => AppSub::Workspaces,
        "boot" => AppSub::Boot,
        _ => AppSub::Main,
    }
}

/// What was clicked in Appearance's first group.
#[derive(Default)]
struct Chosen {
    style: Option<bool>,
    scheme: Option<&'static Scheme>,
    accent: Option<[u8; 3]>,
    /// What goes with the wallpaper from now on.
    follows: Option<Part>,
}

/// The colour schemes: a card for each with a small window in its colours for the style in use, its name and what it is, the one in use
/// outlined in the accent. Returns the scheme clicked when it is not the one in use. To screen readers each is a radio button.
fn scheme_choice(ui: &mut egui::Ui, pal: &Palette, dark: bool, current: &'static Scheme) -> Option<&'static Scheme> {
    let mut out = None;
    // four beside each other where they fit, else as many as do at their usual width
    let quarter = ((ui.available_width() - 3.0 * 10.0) / 4.0).floor();
    let width = if quarter >= 160.0 { quarter.min(172.0) } else { 172.0 };
    let inner = width - 24.0;
    // (as many lines as a wide font needs; the cards are as high as the longest of them)
    let words = |text: &str, size: f32, colour| {
        let mut job = egui::text::LayoutJob::simple(text.into(), egui::FontId::proportional(size), colour, inner);
        job.halign = egui::Align::Center;
        ui.painter().layout_job(job)
    };
    let cards = yggdrasil_conf::scheme::SCHEMES.iter().map(|s| (s, words(s.name, 14.0, pal.text), words(s.about, 12.0, pal.dim)));
    let cards: Vec<_> = cards.collect();
    let height = cards.iter().map(|(_, name, about)| 12.0 + 54.0 + 6.0 + name.size().y + 2.0 + about.size().y + 10.0).fold(126.0, f32::max);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        for (s, name, about) in cards {
            let on = std::ptr::eq(s, current);
            let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, format!("{}: {}", s.name, s.about)));
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(10), if resp.hovered() && !on { pal.hover } else { pal.field });
            let edge = if on { egui::Stroke::new(2.0, pal.accent) } else { egui::Stroke::new(1.0, pal.border) };
            p.rect_stroke(rect, CornerRadius::same(10), edge, egui::StrokeKind::Inside);
            let r = egui::Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(inner, 54.0));
            scheme_picture(p, r, &yggdrasil_ui::theme::palette_of(s, dark, None));
            let below = r.bottom() + 6.0 + name.size().y + 2.0;
            p.galley(egui::pos2(rect.center().x, r.bottom() + 6.0), name, pal.text);
            p.galley(egui::pos2(rect.center().x, below), about, pal.dim);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !on {
                out = Some(s);
            }
        }
    });
    ui.add_space(8.0);
    out
}

/// A small window in the colours of `c`: its list at the side with a chosen row, text, a field and a button.
fn scheme_picture(p: &egui::Painter, r: egui::Rect, c: &Palette) {
    let part = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(r.min + vec2(x, y), vec2(w, h));
    let bar = |rect, colour| p.rect_filled(rect, CornerRadius::same(2), colour);
    p.rect_filled(r, CornerRadius::same(6), c.bg);
    p.rect_filled(part(0.0, 0.0, 44.0, r.height()), CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, c.sidebar);
    bar(part(5.0, 8.0, 34.0, 9.0), c.select);
    for (i, w) in [22.0, 26.0, 18.0].into_iter().enumerate() {
        bar(part(9.0, 11.0 + 13.0 * i as f32, w, 3.0), if i == 0 { c.text } else { c.dim });
    }
    bar(part(54.0, 10.0, 56.0, 4.0), c.text);
    bar(part(54.0, 19.0, 74.0, 3.0), c.dim);
    bar(part(54.0, 30.0, 48.0, 14.0), c.field);
    p.rect_stroke(part(54.0, 30.0, 48.0, 14.0), CornerRadius::same(2), egui::Stroke::new(1.0, c.border), egui::StrokeKind::Inside);
    p.rect_filled(part(108.0, 30.0, 28.0, 14.0), CornerRadius::same(4), c.accent);
    bar(part(115.0, 35.5, 14.0, 3.0), c.on_accent());
    p.rect_stroke(r, CornerRadius::same(6), egui::Stroke::new(1.0, c.border), egui::StrokeKind::Inside);
}

/// The Tiling switch beside the layout choice (both layouts): on makes tiling the default of every workspace, off makes it
/// standard; the exceptions for workspaces 1 to 4 stay as they are, and "Ask each time" is chosen on the Workspaces page, which
/// the card says while it is set. True when the switch was flipped (`c` is then to be written).
fn tiling_card(ui: &mut egui::Ui, pal: &Palette, c: &mut workspaces::Conf) -> bool {
    let mut on = c.default == workspaces::Default::Fixed(workspaces::Profile::Tiling);
    let ask = c.default == workspaces::Default::Ask;
    let mut flipped = false;
    egui::Frame::new()
        .fill(pal.field)
        .corner_radius(egui::CornerRadius::same(10))
        .stroke(egui::Stroke::new(1.0, pal.border))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width().min(170.0));
                ui.set_min_height(120.0);
                ui.label(RichText::new("Tiling").size(14.0).color(pal.text));
                let what = if ask {
                    "Currently set to Ask each time in Workspaces"
                } else {
                    "New windows tile on every workspace instead of floating"
                };
                ui.label(RichText::new(what).size(12.0).color(pal.dim));
                ui.add_space(8.0);
                let sw = ui::switch(ui, pal, &mut on);
                // named after the card (the shared switch has no name of its own: a row's label names it elsewhere)
                let state = on;
                sw.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, state, "Tiling"));
                if sw.changed() {
                    flipped = true;
                }
            });
        });
    if flipped {
        c.default = workspaces::Default::Fixed(if on { workspaces::Profile::Tiling } else { workspaces::Profile::Standard });
    }
    flipped
}

/// The title of Appearance's page for the bar, the dock and the start menu: the macOS-style layout's top bar and dock, or the
/// Windows-style layout's taskbar (its Taskbar section takes the Dock's place, never both).
pub(crate) fn bar_page_title(layout: yggdrasil_conf::DesktopLayout) -> &'static str {
    match layout {
        yggdrasil_conf::DesktopLayout::MacOs => "Top bar and dock",
        yggdrasil_conf::DesktopLayout::Windows => "Taskbar",
    }
}

/// The bar's add-ons that can be hidden: their ids, their names and whether each shows. Not among them are the battery, which has a
/// place of its own on the bar, and the signs of what a person must see (yggdrasil_conf::signs): hiding one of those does nothing.
fn bar_addons(all: Vec<yggdrasil_conf::integrations::Integration>, hidden: &[String]) -> Vec<(String, String, bool)> {
    all.into_iter()
        .map(|i| (i.id(), i))
        .filter(|(id, _)| id != "yggdrasil-battery" && yggdrasil_conf::signs::of(id).is_none())
        .filter(|(_, i)| i.programs_installed(&yggdrasil_conf::integrations::BAR_ITEM_PROGRAMS))
        .map(|(id, i)| {
            let shown = !hidden.contains(&id);
            (id, i.get("name").unwrap_or("Add-on").to_string(), shown)
        })
        .collect()
}

/// Proton VPN's state on the bar, among them while its app is installed: the panel shows it by itself, without an add-on.
fn bar_vpn(dirs: &[std::path::PathBuf], hidden: &[String]) -> Option<(String, String, bool)> {
    use yggdrasil_conf::proton::{VPN_APPS, VPN_ITEM};
    let installed = VPN_APPS.iter().any(|id| dirs.iter().any(|d| d.join(format!("{id}.desktop")).is_file()));
    installed.then(|| (VPN_ITEM.into(), "Proton VPN".into(), !hidden.iter().any(|h| h == VPN_ITEM)))
}

const BAR_VPN: &str = "Shows whether you're connected, and to which country. Turning this off doesn't affect the VPN itself.";

/// The side of the window buttons; true when it changed.
fn buttons_row(ui: &mut egui::Ui, pal: &Palette, conf: &mut yggdrasil_conf::PanelConf) -> bool {
    let sides = [yggdrasil_conf::ButtonSide::Left, yggdrasil_conf::ButtonSide::Right];
    let now = sides.iter().position(|s| *s == conf.buttons()).unwrap_or(0);
    let mut chosen = None;
    ui::row(ui, pal, false, "Window buttons", Some("The side of a window with Close, Minimize, and Maximize"), |ui| {
        chosen = ui::segmented(ui, pal, &["Left", "Right"], now);
    });
    if let Some(i) = chosen {
        conf.set_buttons(sides[i]);
    }
    chosen.is_some()
}

/// The Windows-style layout's Taskbar section: the edge, the alignment (its start called Left on a bottom or top taskbar and Top
/// on a side one), the lock, auto-hide, and the background it shares with the dock. True when something changed.
fn taskbar_rows(ui: &mut egui::Ui, pal: &Palette, conf: &mut yggdrasil_conf::PanelConf) -> bool {
    use yggdrasil_conf::{TaskbarAlign, TaskbarEdge};
    let mut changed = false;
    let edges = TaskbarEdge::ALL;
    let names = ["Bottom", "Left", "Right", "Top"];
    let at = edges.iter().position(|e| *e == conf.taskbar_edge).unwrap_or(0);
    ui::row(ui, pal, true, "Position", Some("Which edge of the screen. You can also drag it there when it's unlocked."), |ui| {
        if let Some(i) = ui::segmented(ui, pal, &names, at) {
            conf.taskbar_edge = edges[i];
            changed = true;
        }
    });
    let aligns = [TaskbarAlign::start_name(conf.taskbar_edge), "Center"];
    let at = if conf.taskbar_align == TaskbarAlign::Center { 1 } else { 0 };
    ui::row(ui, pal, false, "Alignment", Some("Where the start button and your apps appear on the taskbar"), |ui| {
        if let Some(i) = ui::segmented(ui, pal, &aligns, at) {
            conf.taskbar_align = if i == 1 { TaskbarAlign::Center } else { TaskbarAlign::Start };
            changed = true;
        }
    });
    ui::row(ui, pal, false, "Lock the taskbar", Some("Keeps it from being moved to another edge, by dragging or from its menu"), |ui| {
        if ui::switch(ui, pal, &mut conf.taskbar_locked).changed() {
            changed = true;
        }
    });
    ui::row(
        ui,
        pal,
        false,
        "Auto-hide",
        Some("Windows can fill the whole screen. The taskbar appears when you move the pointer to its edge."),
        |ui| {
            if ui::switch(ui, pal, &mut conf.taskbar_autohide).changed() {
                changed = true;
            }
        },
    );
    ui::row(ui, pal, false, "Recycle Bin", Some("Shown on the taskbar. Right-click it to empty it."), |ui| {
        if ui::switch(ui, pal, &mut conf.taskbar_bin).changed() {
            changed = true;
        }
    });
    let mut opacity = conf.dock_opacity as f32;
    ui::row(ui, pal, false, "Background", Some("Opacity of the taskbar. At 0%, you only see its buttons."), |ui| {
        let r = ui::slider(ui, pal, &mut opacity);
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            conf.dock_opacity = opacity as u32;
            changed = true;
        }
    });
    let modes = ["Match theme", "Dark / light"];
    let at = if conf.dock_color == yggdrasil_conf::ColorMode::Theme { 0 } else { 1 };
    ui::row(ui, pal, false, "Color", Some("Use the color scheme's colors, or plain dark or light"), |ui| {
        if let Some(i) = ui::segmented(ui, pal, &modes, at) {
            conf.dock_color = if i == 0 { yggdrasil_conf::ColorMode::Theme } else { yggdrasil_conf::ColorMode::Neutral };
            changed = true;
        }
    });
    changed
}

fn start_sub() -> String {
    std::env::args().nth(1).unwrap_or_default().to_lowercase().split_once(':').map(|(_, s)| s.to_string()).unwrap_or_default()
}

/// Which page inside Peripherals to open on: `yggdrasil-settings mouse`, `keyboard` (`keyboard:shortcuts`, `shortcuts`),
/// `peripherals:mouse`, `peripherals:keyboard`.
fn start_peripheral() -> peripherals::Sub {
    peripheral_from(&std::env::args().nth(1).unwrap_or_default())
}

fn peripheral_from(arg: &str) -> peripherals::Sub {
    let arg = arg.to_lowercase();
    let (page, sub) = arg.split_once(':').unwrap_or((arg.as_str(), ""));
    match (page, sub) {
        ("mouse", _) | ("peripherals", "mouse") => peripherals::Sub::Mouse,
        ("lighting" | "lights" | "rgb", _) | ("peripherals", "lighting") => peripherals::Sub::Lighting,
        ("keyboard" | "shortcuts", _) | ("peripherals", "keyboard" | "shortcuts" | "spelling") => peripherals::Sub::Keyboard,
        _ => peripherals::Sub::Main,
    }
}

/// `yggdrasil-settings displays` opens on a page (for links from the top bar or other apps).
fn start_page() -> Page {
    page_from(&std::env::args().nth(1).unwrap_or_default())
}

/// The room around the words in a search field.
pub(crate) const FIELD: Margin = Margin::symmetric(8, 6);

/// Under this width there is no sidebar beside the page.
const NARROW: f32 = 800.0;
/// The sidebar's width.
const SIDEBAR: f32 = 250.0;
/// Room kept free in a narrow window's top line, to move the window by.
const DRAG: f32 = 40.0;

/// The page an argument names (`displays`, `bluetooth`, `apps:ID`...), as `yggdrasil-settings PAGE` takes it.
fn page_from(arg: &str) -> Page {
    let arg = arg.to_lowercase();
    let arg = arg.split(':').next().unwrap_or_default().to_string();
    // the old page names (Keyboard Shortcuts became Keyboard, and Keyboard went into Peripherals with Mouse), and Lighting
    if matches!(arg.as_str(), "shortcuts" | "keyboard" | "mouse" | "lighting" | "lights" | "rgb") {
        return Page::Peripherals;
    }
    // Software update > Firmware: `firmware`, or `softwareupdate:firmware`
    if arg == "firmware" {
        return Page::SoftwareUpdate;
    }
    PAGES
        .iter()
        .find(|(p, name, ..)| format!("{p:?}").to_lowercase() == arg || name.to_lowercase().starts_with(&arg) && !arg.is_empty())
        .map(|(p, ..)| *p)
        .map(|p| if shown(p, Computer::here()) { p } else { instead(p) })
        .unwrap_or(Page::General)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.pump_dnd(ui.ctx(), frame);
        SIZES.keep(ui.ctx());
        self.window(ui);
    }

    /// The window closed (its button, Super+Q, or SIGTERM: quit.rs): the next Settings starts as the open one.
    fn on_exit(&mut self) {
        single::stop();
    }
}

impl App {
    /// Everything in the window, for one frame (what only a real window has, the files dropped on it, comes before).
    fn window(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.config_changed.swap(false, std::sync::atomic::Ordering::AcqRel) {
            refresh::apply_accessibility(&ctx);
        }
        self.receive(&ctx);
        if self.page == Page::Peripherals {
            self.peri.poll(&ctx);
        }
        // Read the open page again every few seconds, so a change made somewhere else (Fylgja's dark mode, the
        // panel, a command) shows up without closing Settings. Not while something is being dragged or typed, not
        // for pages that are slow to read (Wi-Fi scans, Bluetooth discovery, the package list), and not when
        // the window is in the background. Read on a thread of its own (refresh.rs), which wakes the window only when what it
        // read differs from what the page shows.
        let refreshable = matches!(
            self.page,
            Page::About
                | Page::Displays
                | Page::Sound
                | Page::Appearance
                | Page::Firewall
                | Page::DateTime
                | Page::Weather
                | Page::Security
        ) || self.page == Page::Vpn && !self.vpn_add
            || self.page == Page::Power && !self.power_gpu && !self.power_cpu && !self.power_fans;
        // a sub-page's panel (and its once-a-second reader) lives only while it is shown
        if !(self.page == Page::Power && self.power_gpu) {
            self.gpu_panel = None;
        }
        if !(self.page == Page::Power && self.power_cpu) {
            self.cpu_panel = None;
        }
        if !(self.page == Page::Power && self.power_fans) {
            self.fans_panel = None;
        }
        // the camera and the microphone are read only while their page is on screen
        let media_open = |m| self.page == Page::Peripherals && self.peri.sub == peripherals::Sub::Main && self.media == Some(m);
        if !media_open(media::Sub::Camera) {
            self.cam_preview = None;
        }
        if !media_open(media::Sub::Microphone) {
            self.mic_meter = None;
        }
        if !(self.page == Page::Appearance && self.app_sub == AppSub::Wallpaper) {
            self.wall_preview = None;
            self.wall_light = None;
        }
        if self.page != Page::Vpn && self.vpn_add {
            self.vpn_add = false;
            self.vpn_form.clear();
        }
        // devices nearby are looked for only while the Bluetooth page is open and Bluetooth is on; leaving it ends the search
        let scan = self.page == Page::Bluetooth && self.data.bluetooth.as_ref().is_some_and(|b| b.present && b.powered);
        if !scan {
            self.bt_scan = None;
        } else if self.bt_scan.is_none() {
            self.bt_scan = Some(bluetooth_ui::Scanner::start(&ctx));
        }
        if !(self.page == Page::Security && self.sec_sub == SecSub::Limbo) {
            self.limbo_panel = None;
        }
        if !(self.page == Page::Security && self.sec_sub == SecSub::Main) {
            self.holds_panel = None;
        }
        if !(self.page == Page::Security && self.sec_sub == SecSub::Monitor) {
            self.dns_names_panel = None;
        }
        if self.page != Page::CloudStorage {
            self.cloud_panel = None;
        }
        self.free_up &= self.page == Page::Storage;
        self.keep_cleanup(&ctx);
        self.keep_drive_map(&ctx);
        // a look belongs to its network's page: it goes when the page does
        if self.lan_look.as_ref().is_some_and(|(u, _)| self.page != Page::Network || self.net_open.as_deref() != Some(u.as_str())) {
            self.lan_look = None;
        }
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        // (something has the keyboard on every page opened with it: only a text box, or a key held down, holds the reading up)
        let typing = ctx.text_edit_focused() || ctx.input(|i| !i.keys_down.is_empty());
        let background = ctx.input(|i| i.viewport().focused == Some(false) || i.viewport().minimized == Some(true));
        // Wi-Fi networks are looked for only while the list or a Wi-Fi network's own page is on screen, the window is in front
        // and no network is being joined (wifi_live.rs); otherwise the scanning thread waits and nothing runs
        if let Some(s) = &self.wifi_scan {
            let n = self.data.network.as_ref();
            let adapters: Vec<String> =
                n.map(|n| n.devices.iter().filter(|d| d.kind == "wifi").map(|d| d.device.clone()).collect()).unwrap_or_default();
            let wifi_page = !self.lan_open
                && !self.wifi_check_open
                && self.multilink.is_none()
                && !self.wifi_history
                && self.net_open.as_ref().is_none_or(|u| n.is_some_and(|n| n.saved.iter().any(|p| &p.uuid == u && p.wifi)));
            let on = self.page == Page::Network
                && wifi_page
                && n.is_some_and(|n| n.wifi_on)
                && !adapters.is_empty()
                && !background
                && self.wifi_join.is_none();
            s.set(on, adapters);
        }
        // its live figures are read only while its page is open and the window is in front
        if let Some(p) = &self.multilink {
            p.pause(background);
        }
        let page = self.page;
        let every = |secs| Duration::from_secs(secs);
        let read_page: refresh::Read = std::sync::Arc::new(move |tx| read_page(page, tx));
        let (want, paused) = if refreshable {
            (Some((page_key(page), every(4), read_page)), pointer_down || typing || background)
        } else if page == Page::Battery {
            // the charge, the history and the apps' share: again every 30 seconds while the page is open, never otherwise
            (Some((page_key(page), every(30), read_page)), background)
        } else if page == Page::Bluetooth && self.data.bluetooth.as_ref().is_some_and(|b| !b.pads.is_empty() || !b.paired_pads.is_empty()) {
            // controllers listed: their battery (and whether they are connected) stays current
            (Some((page_key(page), every(5), read_page)), pointer_down || background)
        } else if page == Page::Restore
            && self.data.restore.as_ref().is_some_and(|r| r.once.chosen.is_some())
            && yggdrasil_conf::start_once::on_its_way()
        {
            // the restart for it waits, behind its own window: what it waits for can take the restore point out of the boot menu
            (Some((page_key(page), every(10), read_page)), false)
        } else if page == Page::Apps && self.app_tab == 0 && self.app_confirm.is_none() {
            // the app list: running or not, new launches, and changes made from the command line
            let list: refresh::Read = std::sync::Arc::new(|_| vec![Msg::Installed(appmgr::list_apps(&sys::current_icon_theme()))]);
            (Some(("app-list".to_string(), every(4), list)), pointer_down || typing || background)
        } else {
            (None, false)
        };
        if let Some(r) = &self.refresher {
            r.pause(paused || self.loading.is_some());
            r.want(want);
        }
        chrome::resize_edges(&ctx);
        let accent = theme::system_accent();
        // it changes by itself too (Match wallpaper), whatever page or window is in front. What was just clicked is shown until the
        // file says it
        if theme::settings_changed(&ctx, "style") {
            self.dark = theme::system_dark();
            if let Some(a) = self.data.appearance.as_mut() {
                a.dark = self.dark;
            }
        }
        let dark = self.data.appearance.as_ref().map_or(self.dark, |a| a.dark);
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);

        // No header bar: the search box tops the sidebar and the window buttons sit above it or at the top right
        // of the page; empty space at the top moves the window (like Ghostty's single row).
        // A narrow window has no room for the sidebar beside a page: a button at the top left opens the list over it.
        let narrow = ui.available_width() < NARROW;
        if !narrow {
            self.pages_open = false;
            // Sidebar: search, then the pages.
            egui::Panel::left("pages")
                .default_size(SIDEBAR)
                .resizable(false)
                .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(Margin::symmetric(10, 10)))
                .show(ui, |ui| {
                    chrome::sidebar_start(ui, &pal);
                    self.pages_list(ui, &pal, &ctx, false)
                });
        } else {
            // egui counts the parts of a window: what follows stays the same thing, so a list keeps its place and a text box the
            // keyboard when the window gets narrow
            ui.skip_ahead_auto_ids(1);
        }

        let (left, right) = if narrow { (8, 8) } else { (32, 12) };
        if let Some(p) = self.cleanup.as_mut().filter(|_| self.free_up) {
            p.bar(ui, &pal, left);
        }
        let mut list = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin { left, right, top: 6, bottom: if narrow { 6 } else { 18 } }))
            .show(ui, |ui| {
                ui::roomy(ui);
                // the page's path and its Back button, above the scrolling part so they never scroll out of reach
                let path = self.path();
                let (mut back, mut named) = (false, true);
                self.levels.page(ui, &self.last_path, &path);
                ui.horizontal(|ui| {
                    // in one line with the window's buttons, in a wide window too: the page begins right below
                    ui.set_min_height(32.0);
                    if narrow {
                        chrome::strip_start(ui, &pal);
                        list = Some(self.pages_button(ui, &pal));
                    } else {
                        ui.skip_ahead_auto_ids(1);
                    }
                    ui.vertical(|ui| {
                        ui.set_max_width(ui.available_width() - chrome::end_width(ui) - DRAG);
                        (back, named) = App::nav_header(ui, &pal, &path);
                    });
                    chrome::strip_end(ui, &pal);
                });
                if (back || !self.pages_open && App::back_pressed(&ctx)) && self.back() {
                    ctx.request_repaint();
                }
                ui.add_space(2.0);
                // each level scrolls on its own: a level just opened starts at its top, and Back finds the one below where it was
                let went_back = self.last_path.starts_with(&path);
                let mut area =
                    egui::ScrollArea::vertical().id_salt(("page", path.join("/"))).auto_shrink([false, false]).min_scrolled_height(0.0);
                if !went_back {
                    area = area.vertical_scroll_offset(0.0);
                }
                self.last_path = path.clone();
                if self.demo_scroll > 0 {
                    // the preview for pictures: start scrolled to the bottom
                    self.demo_scroll -= 1;
                    area = area.vertical_scroll_offset(self.demo_offset);
                    ctx.request_repaint();
                }
                area.show(ui, |ui| {
                    // Room for the scroll bar on the right, so cards are never cut off under it.
                    ui.set_max_width((ui.available_width() - 20.0).min(760.0));
                    if named {
                        ui.skip_ahead_auto_ids(1);
                    } else {
                        App::page_name(ui, &path);
                    }
                    if !self.status.is_empty() {
                        ui.colored_label(pal.red, &self.status);
                    }
                    if self.page != Page::Restore {
                        self.once_ask = None; // (a question is not there any more when its page is opened again)
                    }
                    match self.page {
                        Page::General => self.page_general(ui, &pal),
                        Page::Storage => match self.cleanup.as_mut().filter(|_| self.free_up) {
                            Some(p) => p.show(ui, &pal),
                            None => match self.drive_map.as_mut().filter(|_| self.map_open) {
                                Some(p) => p.show(ui, &pal),
                                None => self.page_storage(ui, &pal),
                            },
                        },
                        Page::SoftwareUpdate => self.page_software_update(ui, &pal, &ctx),
                        Page::Battery => self.page_battery(ui, &pal, &ctx),
                        Page::Vpn => self.page_vpn(ui, &pal, &ctx),
                        Page::Accessibility => self.page_accessibility(ui, &pal, &ctx),
                        Page::Language => self.page_language(ui, &pal, &ctx),
                        Page::Weather => self.page_weather(ui, &pal, &ctx),
                        Page::About => self.page_about(ui, &pal, &ctx),
                        Page::Network => self.page_network(ui, &pal, &ctx),
                        Page::Bluetooth => self.page_bluetooth(ui, &pal, &ctx),
                        Page::Displays => self.page_displays(ui, &pal, &ctx),
                        Page::Sound => self.page_sound(ui, &pal, &ctx),
                        Page::Appearance => self.page_appearance(ui, &pal, &ctx),
                        Page::Power => self.page_power(ui, &pal, &ctx),
                        Page::Firewall => self.page_firewall(ui, &pal, &ctx),
                        Page::Users => self.page_users(ui, &pal, &ctx),
                        Page::Security => self.page_security(ui, &pal, &ctx),
                        Page::Restore => self.page_restore(ui, &pal, &ctx),
                        Page::DefaultApps => self.page_default_apps(ui, &pal, &ctx),
                        Page::Assistant => self.page_assistant(ui, &pal, &ctx),
                        Page::CloudStorage => match self.cloud_panel.as_mut() {
                            Some(p) => p.show(ui, &pal, &ctx),
                            None => self.cloud_panel = Some(clouddrives_ui::Panel::new(&ctx)),
                        },
                        Page::Printers => self.page_printers(ui, &pal, &ctx),
                        Page::DateTime => self.page_time(ui, &pal, &ctx),
                        Page::Apps => self.page_apps(ui, &pal, &ctx),
                        Page::Peripherals => self.page_peripherals(ui, &pal, &ctx),
                        Page::Developer => self.page_developer(ui, &pal, &ctx),
                        Page::Games => {
                            self.full_screen_group(ui, &pal, &ctx);
                            self.games.page(ui, &pal, &ctx)
                        }
                        Page::Tools => {
                            if let Err(e) = tools_ui::page(ui, &pal) {
                                self.status = e;
                            }
                        }
                    }
                    focus::follow(ui);
                });
            });

        if let Some(button) = list {
            self.pages_over(&pal, &ctx, &button);
        }
        self.wifi_dialog(&ctx, &pal);
        // on top of any page: a display change waits for its answer wherever one goes meanwhile
        displays_ui::prompt(&ctx, &pal, &mut self.displays_ui);
        self.levels.drawn(&ctx);
        keys::windows_closed(&ctx);
        focus::ring(&ctx, &pal);
        chrome::outline(&ctx, &pal);
    }

    /// The search box and the pages it finds. True when one was chosen. `typing`: the keyboard goes to the box.
    fn pages_list(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, typing: bool) -> bool {
        ui.add_space(4.0);
        let search = ui
            .add(egui::TextEdit::singleline(&mut self.search).hint_text("Search settings").desired_width(f32::INFINITY).margin(FIELD))
            .accessible_name("Search settings");
        if typing {
            search.request_focus();
            self.listed = None;
        }
        let mut chosen = false;
        ui.add_space(8.0);
        let q = self.search.to_lowercase();
        let developer_on = yggdrasil_conf::PanelConf::load().developer;
        let hw = Computer::here();
        // the list scrolls on its own (the search box stays put), so a short window still reaches every page
        egui::ScrollArea::vertical().id_salt("pages-list").auto_shrink([false, false]).min_scrolled_height(0.0).show(ui, |ui| {
            let mut last_group = "";
            for (p, name, icon, group, words) in PAGES {
                let assistant_name = if p == Page::Assistant {
                    yggdrasil_conf::integrations::first("assistant").and_then(|i| i.get("name").map(str::to_string))
                } else {
                    None
                };
                let name: &str = assistant_name.as_deref().unwrap_or(name);
                if p == Page::Developer && !developer_on
                    || p == Page::Assistant && yggdrasil_conf::integrations::first("assistant").is_none()
                {
                    continue;
                }
                // a page inside another is found by the search; otherwise it is a row on its parent page
                if q.is_empty() && parent(p).is_some() || !shown(p, hw) {
                    continue;
                }
                if !q.is_empty() && !search_finds(name, words, &q) {
                    continue;
                }
                if q.is_empty() && group != last_group {
                    ui.add_space(if last_group.is_empty() { 2.0 } else { 10.0 });
                    if !group.is_empty() {
                        ui.label(RichText::new(group).size(12.0).color(pal.dim));
                        ui.add_space(2.0);
                    }
                }
                last_group = group;
                // the open page's row is a filled pill in the accent colour (a page inside it lights its parent's)
                let sel = self.page == p || q.is_empty() && parent(self.page) == Some(p);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
                // to screen readers a button named after the page, selected while its page is open
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, sel, name));
                if sel {
                    ui.painter().rect_filled(rect, CornerRadius::same(10), pal.accent);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(10), pal.hover);
                }
                let ink = if sel { pal.on_accent() } else { pal.text };
                let icon_rect = egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, rect.center().y), vec2(18.0, 18.0));
                // Sarina gets the S of her own icon; another assistant keeps the general one
                let icon = if assistant_name.as_deref() == Some("Sarina") { Icon::Constellation } else { icon };
                icons::paint(ui.painter(), icon_rect, icon, ink);
                ui.painter().text(
                    egui::pos2(rect.left() + 40.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    name,
                    egui::FontId::proportional(14.0),
                    ink,
                );
                let place = vec2(rect.top() - ui.min_rect().top(), ui.clip_rect().height());
                if sel && q.is_empty() && self.listed.is_none_or(|(page, at)| page != self.page || (at - place).length() > 1.0) {
                    self.listed = Some((self.page, place));
                    // (clear of the list's ends, where it fades away)
                    let clear = rect.expand2(vec2(0.0, ui.spacing().scroll.fade.size));
                    ui.scroll_to_rect_animation(clear, None, egui::style::ScrollAnimation::none());
                }
                if resp.clicked() {
                    // the page as it first opens: a click on the open page's row is the way back to its start
                    self.rewind(p);
                    self.open_page(p, ctx);
                    chosen = true;
                    // (a row that is in sight stays where it is)
                    if q.is_empty() && ui.clip_rect().contains_rect(rect) {
                        self.listed = Some((p, place));
                    }
                }
            }
            focus::show(ui);
        });
        chosen
    }

    /// A narrow window's button for the list of pages.
    fn pages_button(&mut self, ui: &mut egui::Ui, pal: &Palette) -> egui::Response {
        let r = ui::icon_button(ui, pal, Icon::List, "Pages and search", true, false);
        ui.ctx().accesskit_node_builder(r.id, |node| node.set_expanded(self.pages_open));
        r
    }

    /// The list of pages over the page. Choosing one closes it, and so do Esc and a click beside it.
    fn pages_over(&mut self, pal: &Palette, ctx: &egui::Context, button: &egui::Response) {
        if std::mem::take(&mut self.pages_closed) {
            button.request_focus();
        }
        let opened = button.clicked();
        self.pages_open |= opened;
        if !self.pages_open {
            return;
        }
        let frame = egui::Frame::new().fill(pal.sidebar).inner_margin(Margin::symmetric(10, 10));
        let shown = ui::modal(egui::Id::unique("pages-over"), "Pages", frame).at_the_side().show(ctx, |ui| {
            ui.set_width(230.0);
            ui.set_height(ui.available_height());
            self.pages_list(ui, pal, ctx, opened)
        });
        // (`should_close` takes the key)
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if !shown.inner && !shown.should_close() {
            return;
        }
        self.pages_open = false;
        self.search.clear();
        self.pages_closed = esc;
        ctx.request_repaint();
    }
}

/// The key a page's looks go by (refresh.rs).
fn page_key(page: Page) -> String {
    format!("{page:?}")
}

/// What a page shows, read (on a thread of its own: some pages take a while): its messages, a part of the page first where it
/// has one (Displays' tablet mode, Users' fingerprint reader, the private microphone). The installed apps' sizes come later on
/// `tx` from a thread of their own.
fn read_page(page: Page, tx: &Sender<Msg>) -> Vec<Msg> {
    let mut ahead = vec![];
    let msg = match page {
        Page::About => Msg::About(sys::about()),
        Page::Network => Msg::Network(Box::new(sys::network())),
        Page::Bluetooth => Msg::Bluetooth(sys::bluetooth()),
        Page::Displays => {
            ahead.push(Msg::Tablet(laptop_ui::tablet()));
            Msg::Displays(sys::displays())
        }
        Page::Sound => Msg::Sound(sys::sound()),
        Page::Appearance => Msg::Appearance(sys::appearance()),
        Page::Power => Msg::Power(Box::new(sys::power())),
        Page::Firewall => Msg::Firewall(sys::firewall_on()),
        Page::Users => {
            ahead.push(Msg::Fingerprint(laptop_ui::fingerprint()));
            let me = users::account();
            let (all, groups) = users::all();
            Msg::Account(me, users::keyring_state(), all, groups)
        }
        Page::Security => {
            ahead.push(Msg::PrivateMic(privmic::load()));
            ahead.push(Msg::PrivacyPack(privpack::load()));
            Msg::Security(security::overview())
        }
        Page::Restore => Msg::Restore(restore::view()),
        Page::DateTime => Msg::Time(sys::time()),
        Page::Storage => Msg::Storage(general::storage()),
        Page::SoftwareUpdate => Msg::SysUpdates(sysupdate::kept(), true),
        Page::Battery => Msg::Battery(battery::load()),
        Page::Vpn => Msg::Vpn(vpn::load()),
        Page::Accessibility => Msg::Access(accessibility::load()),
        Page::Peripherals => {
            ahead.push(Msg::PrivateMic(privmic::load()));
            Msg::Media(media::load())
        }
        Page::Language => Msg::Language(general::language()),
        Page::Weather => Msg::Weather(weather_ui::load().unwrap_or_default()),
        Page::Apps => {
            ahead.push(Msg::Installed(load_installed(tx)));
            Msg::Apps(sys::apps())
        }
        Page::DefaultApps => Msg::Defaults(defaults::load()),
        Page::Assistant => {
            Msg::Assistant(controls::load(yggdrasil_conf::integrations::first("assistant").map(|i| i.controls()).unwrap_or_default()))
        }
        Page::Printers => Msg::Printers(printers::load()),
        Page::Developer | Page::Games | Page::General | Page::CloudStorage | Page::Tools => return vec![],
    };
    ahead.push(msg);
    ahead
}

/// The installed apps, and (in the background) how much space each takes.
fn load_installed(tx: &std::sync::mpsc::Sender<Msg>) -> Vec<appmgr::AppInfo> {
    let theme = sys::current_icon_theme();
    let apps = appmgr::list_apps(&theme);
    let (tx, list) = (tx.clone(), apps.clone());
    std::thread::spawn(move || {
        let sizes =
            list.iter().map(|a| (a.id.clone(), appmgr::data_dirs(a).iter().map(|(p, _)| appmgr::dir_size(p)).sum::<u64>())).collect();
        let _ = tx.send(Msg::AppSizes(sizes));
    });
    apps
}

const BRAND_SHAPES: [(&str, &str); 5] =
    [("glyph", "Logo only"), ("squircle", "Squircle"), ("rounded", "Rounded square"), ("circle", "Circle"), ("hexagon", "Hexagon")];
const BRAND_STYLES: [(&str, &str); 3] = [("brand", "Brand colors"), ("dark", "Dark tile"), ("purple", "Accent color")];

fn loading(ui: &mut egui::Ui) {
    ui.add_space(40.0);
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label("Loading…");
    });
}

impl App {
    /// Appearance > Workspaces: the default profile and one for each workspace.
    fn workspaces_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        use workspaces::{Default as Dflt, Profile};
        let mut c = self.ws_conf.clone();
        ui::group(ui, pal, None, |ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Standard: windows float, and you move and resize them. Tiling: windows are arranged side by side automatically.",
                )
                .size(12.5)
                .color(pal.dim),
            );
            ui.add_space(6.0);
        });
        ui::group(ui, pal, Some("Default"), |ui| {
            let sel = match c.default {
                Dflt::Fixed(Profile::Standard) => 0,
                Dflt::Fixed(Profile::Tiling) => 1,
                Dflt::Ask => 2,
            };
            ui::row(
                ui,
                pal,
                true,
                "Every workspace starts as",
                Some("Ask each time lets you choose when you open an empty workspace"),
                |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &["Standard", "Tiling", "Ask each time"], sel) {
                        c.default = [Dflt::Fixed(Profile::Standard), Dflt::Fixed(Profile::Tiling), Dflt::Ask][i];
                    }
                },
            );
        });
        ui::group(ui, pal, Some("Each workspace"), |ui| {
            for (n, per) in c.per.iter_mut().enumerate().take(4) {
                let label = |p: Option<Profile>| match p {
                    None => "Use the default",
                    Some(Profile::Standard) => "Always standard",
                    Some(Profile::Tiling) => "Always tiling",
                };
                ui::row(ui, pal, n == 0, &format!("Workspace {}", n + 1), None, |ui| {
                    egui::ComboBox::from_id_salt(("ws", n)).selected_text(label(*per)).show_ui(ui, |ui| {
                        for p in [None, Some(Profile::Standard), Some(Profile::Tiling)] {
                            if ui.selectable_label(*per == p, label(p)).clicked() {
                                *per = p;
                            }
                        }
                    });
                });
            }
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "On a tiling workspace, press Win + T to float or tile the active window. Press Win + Ctrl + 1 to 4 to switch workspaces.",
            )
            .size(12.0)
            .color(pal.dim),
        );
        if c != self.ws_conf {
            let was = std::mem::replace(&mut self.ws_conf, c.clone());
            self.change(ctx, move || workspaces::save(&c, &was));
        }
    }

    /// Appearance > Lock screen: the designs, each drawn by yggdrasil-lock into a picture (nothing is locked), and which one is in use.
    /// Appearance > Boot screen: the operating system's animation, the start-up messages as text, or your own picture (Plymouth).
    fn boot_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        use std::sync::atomic::Ordering;
        const HELPER: &str = "/usr/lib/yggdrasil/bootscreen";
        let busy = self.boot_busy.load(Ordering::Acquire);
        if !busy && self.boot_info.as_ref().map(|(t, _)| t.elapsed() > std::time::Duration::from_secs(5)).unwrap_or(true) {
            let v: serde_json::Value = sys::run(HELPER, &["get"]).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            self.boot_info = Some((std::time::Instant::now(), v));
        }
        let info = self.boot_info.as_ref().map(|(_, v)| v.clone()).unwrap_or_default();
        if info.is_null() && busy {
            ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, "Changing the boot screen", Some("This takes about a minute"), |_| {}));
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            return;
        }
        if info.is_null() {
            // no Plymouth: nothing about the boot screen, only the screen after signing in (Yggdrasil's own, it needs no Plymouth)
            self.splash_section(ui, pal);
            return;
        }
        let ready = info["ready"].as_bool().unwrap_or(false);
        let anim = info["animation"].as_str().unwrap_or("spinner").to_string();
        let idx = match info["choice"].as_str() {
            Some("messages") => 1,
            Some("picture") => 2,
            _ => 0,
        };
        let mut pick: Option<usize> = None;
        ui::group(ui, pal, None, |ui| {
            // until Plymouth is switched on nothing is chosen yet: any of the three switches it on
            let shown = if ready { idx } else { usize::MAX };
            ui::row(
                ui,
                pal,
                true,
                "While your computer starts",
                Some(match shown {
                    1 => "Startup messages, as text",
                    2 => "Your own picture",
                    0 => "An animation",
                    _ => "Not set up yet. Choose one.",
                }),
                |ui| {
                    if !busy {
                        pick = ui::segmented(ui, pal, &["Animation", "Messages", "Your picture"], shown);
                    }
                },
            );
            let preview = std::path::Path::new("/usr/share/plymouth/themes").join(&anim).join("preview.png");
            if preview.is_file() {
                ui.add_space(6.0);
                let width = ui.available_width().min(320.0);
                let picture = egui::Image::new(format!("file://{}", preview.display()));
                ui.add(picture.fit_to_exact_size(vec2(width, width * 9.0 / 16.0)).corner_radius(8));
            }
            ui.add_space(6.0);
            ui::beside(ui, |ui| {
                ui::field(ui, pal, &mut self.boot_pic, "Your picture: /home/you/Pictures/boot.png", 340.0, false)
                    .accessible_name("Your picture");
                let ok = std::path::Path::new(self.boot_pic.trim()).is_file();
                if ui.add_enabled(ok && !busy, egui::Button::new("Use this picture")).clicked() {
                    pick = Some(3);
                }
            });
        });
        ui.add_space(4.0);
        let note = if busy {
            "Changing the boot screen. This takes about a minute…"
        } else if !ready {
            "The first change turns on the boot screen. You'll be asked for your password, and it takes about a minute. You'll see it the next time your computer starts."
        } else {
            "You'll see changes the next time your computer starts. Press Esc while the boot screen is showing to see the messages."
        };
        ui.label(RichText::new(note).color(pal.dim));
        // the same choice once more: brings a newer Settings' boot set-up into the start-up image (e.g. NVIDIA's early start,
        // the picture theme's password prompt); the picture is the one set before (4: `set picture` with no file)
        if ready
            && !busy
            && ui::quiet(ui, pal, "Apply again")
                .on_hover_text("Set up the boot screen again with this choice (takes about a minute)")
                .clicked()
        {
            pick = Some(if idx == 2 { 4 } else { idx });
        }
        if let Some(k) = pick {
            let args: Vec<String> = match k {
                0 => vec!["animation".into()],
                1 => vec!["messages".into()],
                2 if !std::path::Path::new(self.boot_pic.trim()).is_file() => {
                    self.status = "Enter the path to a picture first, then choose Use this picture".into();
                    vec![]
                }
                4 => vec!["picture".into()],
                _ => vec!["picture".into(), self.boot_pic.trim().to_string()],
            };
            if !args.is_empty() {
                let flag = self.boot_busy.clone();
                flag.store(true, Ordering::Release);
                self.boot_info = None;
                self.change(ctx, move || {
                    let mut a: Vec<&str> = vec![HELPER, "set"];
                    a.extend(args.iter().map(String::as_str));
                    let r = sys::act("pkexec", &a);
                    flag.store(false, Ordering::Release);
                    r
                });
            }
        }
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        self.splash_section(ui, pal);
    }

    /// Appearance > Boot screen > After signing in: what shows until the desktop is ready (yggdrasil-splash reads
    /// ~/.config/yggdrasil/splash.conf; no password needed, it is yours).
    fn splash_section(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let file = sys::config_dir().join("yggdrasil").join("splash.conf");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let get = |k: &str| sys::ini_get(&format!("[x]\n{text}"), "x", k).map(|v| v.split('#').next().unwrap_or("").trim().to_string());
        let idx = match get("mode").as_deref() {
            Some("messages") => 1,
            Some("picture") => 2,
            Some("off") => 3,
            _ => 0,
        };
        if self.splash_pic.is_empty() {
            self.splash_pic = get("picture").unwrap_or_default();
        }
        let mut write: Option<(&str, String)> = None;
        ui.add_space(10.0);
        ui::group(ui, pal, Some("After you sign in"), |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Until the desktop is ready",
                Some(match idx {
                    1 => "What's starting, as text",
                    2 => "Your own picture",
                    3 => "A black screen",
                    _ => "An animation",
                }),
                |ui| {
                    if let Some(k) = ui::segmented(ui, pal, &["Animation", "Messages", "Your picture", "Nothing"], idx) {
                        let mode = ["animation", "messages", "picture", "off"][k];
                        if k == 2 && !std::path::Path::new(self.splash_pic.trim()).is_file() {
                            self.status = "Enter the path to a picture first, then choose Use this picture".into();
                        } else {
                            write = Some((mode, self.splash_pic.trim().to_string()));
                        }
                    }
                },
            );
            ui.add_space(6.0);
            ui::beside(ui, |ui| {
                ui::field(ui, pal, &mut self.splash_pic, "Your picture: /home/you/Pictures/start.png", 340.0, false)
                    .accessible_name("Your picture");
                let ok = std::path::Path::new(self.splash_pic.trim()).is_file();
                if ui.add_enabled(ok, egui::Button::new("Use this picture")).clicked() {
                    write = Some(("picture", self.splash_pic.trim().to_string()));
                }
            });
        });
        if let Some((mode, pic)) = write {
            let body = format!(
                "# What shows between signing in and the desktop (Settings > Appearance > Boot screen)\nmode = {mode}\npicture = {pic}\n"
            );
            self.status = match std::fs::create_dir_all(file.parent().unwrap_or(std::path::Path::new("/")))
                .and_then(|_| std::fs::write(&file, body))
            {
                Ok(()) => "You'll see this the next time you sign in".into(),
                Err(e) => format!("Couldn't save the change: {e}"),
            };
        }
    }

    fn lock_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        use yggdrasil_conf::lock::{self, Design, DESIGNS};
        let current = lock::chosen();
        if !self.lock_previews_started {
            self.lock_previews_started = true;
            lock_previews::start(ctx);
        }
        ui::group(ui, pal, None, |ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Choose how the lock screen looks. Press Win + L to lock the screen.").color(pal.dim));
            ui.add_space(6.0);
        });
        for Design { id, name, about } in DESIGNS {
            ui::group(ui, pal, None, |ui| {
                let design = |ui: &mut egui::Ui| {
                    let img = lock_previews::file(id);
                    let width = ui.available_width().min(224.0);
                    let (r, _) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(8), pal.bg);
                    if img.is_file() {
                        ui.put(r, egui::Image::new(format!("file://{}", img.display())).fit_to_exact_size(r.size()).corner_radius(8));
                    }
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(name).size(16.0).strong());
                        ui.add(egui::Label::new(RichText::new(about).size(12.5).color(pal.dim)).wrap());
                        ui.add_space(8.0);
                        if current == id {
                            ui.label(RichText::new("In use").color(pal.accent));
                        } else if ui::action(ui, pal, "Use").clicked() {
                            let _ = lock::choose(id);
                        }
                    });
                };
                // the words under the picture where there is no room for them beside it
                if ui.available_width() < 400.0 {
                    ui.vertical(design);
                } else {
                    ui.horizontal(design);
                }
            });
        }
    }

    /// Developer mode: the developer options.
    fn page_developer(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        ui::group(ui, pal, None, |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Developer options",
                Some(
                    "On. Adds technical settings to Power (limits for each power mode) and Apps (which kind of connection an app can use).",
                ),
                |ui| {
                    if ui::quiet(ui, pal, "Turn off").clicked() {
                        let was = yggdrasil_conf::PanelConf::load();
                        let c = yggdrasil_conf::PanelConf { developer: false, ..was };
                        self.page = Page::About;
                        self.change(ctx, move || c.save(&was));
                    }
                },
            );
        });
    }

    fn page_about(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(a) = self.data.about.clone() else { return loading(ui) };
        let developer = yggdrasil_conf::PanelConf::load().developer;
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            // Five clicks on the logo while the ` key is held offer Developer options, like tapping the build number on Android.
            // the system's logo (LOGO in os-release); without one, a disc with its initial
            let (rect, logo) = ui.allocate_exact_size(vec2(96.0, 96.0), Sense::click());
            if !yggdrasil_ui::sysicon::paint_logo(ui.painter(), rect, std::path::Path::new(&a.logo)) {
                ui.painter().circle_filled(rect.center(), 46.0, pal.accent);
                let initial = a.os.chars().next().unwrap_or('L').to_uppercase().to_string();
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, initial, egui::FontId::proportional(44.0), pal.on_accent());
            }
            // a picture to screen readers, named after the system (its clicks are the hidden way to Developer options)
            logo.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, format!("{} logo", a.os)));
            if logo.clicked() {
                if ctx.input(|i| i.key_down(egui::Key::Backtick)) {
                    if self.dev_last.elapsed() > std::time::Duration::from_secs(3) {
                        self.dev_clicks = 0;
                    }
                    self.dev_clicks += 1;
                    self.dev_last = std::time::Instant::now();
                    if self.dev_clicks >= 5 {
                        self.dev_clicks = 0;
                        self.dev_prompt = !developer;
                    }
                } else {
                    self.dev_clicks = 0;
                }
            }
            ui.label(RichText::new(if a.os.is_empty() { "Linux" } else { &a.os }).size(22.0).strong());
            ui.label(RichText::new("Desktop: Yggdrasil").size(13.0).color(pal.dim));
        });
        if self.dev_prompt {
            let mut answer = None;
            let escaped = ui::dialog("Turn on Developer options?").width(400.0).show(ctx, |ui| {
                ui.label("This adds technical settings: processor and graphics limits for each power mode in Power, and which kind of connection an app can use in Apps. Nothing changes until you use them.");
                answer = smallwin::answers(ui, pal, [smallwin::quiet("Not now", false), smallwin::main("Turn on", true)]);
            });
            self.dev_prompt = answer.is_none() && !escaped;
            if answer == Some(true) {
                let was = yggdrasil_conf::PanelConf::load();
                let c = yggdrasil_conf::PanelConf { developer: true, ..was };
                self.change(ctx, move || c.save(&was));
            }
        }
        if developer {
            ui::group(ui, pal, None, |ui| {
                ui::row(ui, pal, true, "Developer options", Some("On. Adds technical settings to Power and Apps."), |ui| {
                    if ui::quiet(ui, pal, "Turn off").clicked() {
                        let was = yggdrasil_conf::PanelConf::load();
                        let c = yggdrasil_conf::PanelConf { developer: false, ..was };
                        self.change(ctx, move || c.save(&was));
                    }
                });
            });
        }
        ui::group(ui, pal, None, |ui| {
            ui::row(ui, pal, true, "Device name", None, |ui| {
                ui.label(&a.hostname);
            });
            ui::row(ui, pal, false, "Processor", None, |ui| {
                ui.label(&a.cpu);
            });
            ui::row(ui, pal, false, "Memory", None, |ui| {
                ui.label(format!("{:.0} GB", a.memory_gib));
            });
            for (i, g) in a.gpus.iter().enumerate() {
                ui::row(ui, pal, false, if i == 0 { "Graphics" } else { "" }, None, |ui| {
                    ui.label(g);
                });
            }
            ui::row(ui, pal, false, "Disk", None, |ui| {
                ui.label(format!("{} free of {}", human_size(a.disk_free), human_size(a.disk_total)));
            });
            ui::row(ui, pal, false, "Kernel", None, |ui| {
                ui.label(&a.kernel);
            });
        });
        ui::group(ui, pal, None, |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Report a problem",
                Some("Something not working? Create a report you can send, with the details needed to fix it."),
                |ui| {
                    if ui::quiet(ui, pal, "Report a problem").clicked() {
                        self.report_ui.start();
                    }
                },
            );
        });
        self.report_ui.window(ctx, pal);
    }

    /// The device list a network's page shows for connection `uuid`: the kept list on a home network, else the look at it
    /// (still listening, what it heard, or why it could not), else what the monitor said about the network.
    pub(crate) fn lan_shown(&self, n: &sys::Network, uuid: &str) -> Option<devices::List> {
        let kept = n.lan.as_ref().filter(|(u, _)| u == uuid).map(|(_, l)| l.clone());
        if kept.as_ref().is_some_and(|l| l.status == "scanned") {
            return kept;
        }
        match &self.lan_look {
            Some((u, r)) if u == uuid => Some(match r {
                None => devices::List { status: "looking".into(), monitor: devices::monitor_name(), ..Default::default() },
                Some(Ok(l)) => l.clone(),
                Some(Err(e)) => {
                    devices::List { status: "look_failed".into(), monitor: devices::monitor_name(), error: e.clone(), ..Default::default() }
                }
            }),
            _ => kept,
        }
    }

    /// Starts a look at connection `uuid` when its page opens (`again`: Listen again), unless the monitor keeps a list for it
    /// (home) or a look is already listening. Never with made-up systems (the fixtures): a look reads this computer's network.
    pub(crate) fn lan_look_start(&mut self, ctx: &egui::Context, n: &sys::Network, uuid: &str, again: bool) {
        if !devices::can_look()
            || crate::fixture::get().is_some()
            || n.lan.as_ref().is_some_and(|(u, l)| u == uuid && l.status == "scanned")
        {
            return;
        }
        match &self.lan_look {
            Some((u, None)) if u == uuid => return,
            Some((u, _)) if u == uuid && !again => return,
            _ => {}
        }
        self.lan_look = Some((uuid.to_string(), None));
        let (tx, ctx, uuid) = (self.tx.clone(), ctx.clone(), uuid.to_string());
        std::thread::spawn(move || {
            let r = devices::look(&uuid, sys::unix_now());
            let _ = tx.send(Msg::LanLook(uuid, r));
            ctx.request_repaint();
        });
    }

    /// Wi-Fi & network > Devices: every device the security monitor found on this network, router and this computer first;
    /// on a network that is not home, what the look heard.
    fn devices_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, n: &sys::Network) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let uuid = self.net_open.clone().or_else(|| n.lan.as_ref().map(|(u, _)| u.clone()));
        let Some(l) = uuid.as_deref().and_then(|u| self.lan_shown(n, u)) else {
            self.lan_open = false;
            return;
        };
        if let Some(key) = self.lan_dev.clone() {
            if let Some(d) = l.devices.iter().find(|d| devices::key(d) == key) {
                return self.device_page(ui, pal, ctx, d, &l, now);
            }
            self.lan_dev = None;
        }
        let looked = l.status == "looked";
        let on = if l.ssid.is_empty() { "This network".to_string() } else { l.ssid.clone() };
        ui.label(RichText::new(format!("{on} · {}", lan_summary(&l, now))).size(12.0).color(pal.dim));
        ui.add_space(8.0);
        let note = lan_note(&l);
        if l.status == "looking" {
            ui::group(ui, pal, None, |ui| {
                ui::row(ui, pal, true, "Listening…", Some(&format!("About {} seconds. Nothing is sent.", devices::LOOK_SECONDS)), |ui| {
                    ui.spinner();
                });
            });
            ui.add_space(8.0);
        }
        if let Some(t) = note {
            ui::group(ui, pal, None, |ui| {
                ui.add(egui::Label::new(RichText::new(t).color(pal.dim)).wrap());
            });
            ui.add_space(8.0);
        }
        let mut open: Option<String> = None;
        if !l.asked.is_empty() {
            ui::group(ui, pal, Some("Asked about your computer"), |ui| {
                for (i, a) in l.asked.iter().enumerate() {
                    let d = l.devices.iter().find(|d| d.ip == a.ip);
                    let name = d
                        .map(|d| devices::shown_name(d, &self.lan_names))
                        .unwrap_or_else(|| self.lan_names.get(&a.mac.to_uppercase()).cloned().unwrap_or_else(|| "A device".into()));
                    let sub = format!("{} · {} · {}", a.what, a.ip, yggdrasil_conf::dates::ago(a.time, now));
                    match d {
                        Some(d) => {
                            if ui::nav_row(ui, pal, i == 0, &name, Some(&sub), |_| {}) {
                                open = Some(devices::key(d));
                            }
                        }
                        None => ui::row(ui, pal, i == 0, &name, Some(&sub), |_| {}),
                    }
                }
                ui::row(ui, pal, false, "Your computer didn't respond", Some("It doesn't answer these questions on networks other than your home network, and its firewall blocks incoming connections"), |_| {});
            });
            ui.add_space(8.0);
        }
        let fresh = |d: &devices::Device| {
            !looked && security::parse_time(&d.first_seen).is_some_and(|t| now - t < 86_400 && t - first_scan(&l) > 60)
        };
        let online = |d: &devices::Device| looked || security::parse_time(&d.last_seen).is_some_and(|t| l.last_scan - t < 60);
        let (on, off): (Vec<&devices::Device>, Vec<&devices::Device>) = l.devices.iter().partition(|d| online(d));
        for (title, list) in [(if looked { "Found just now" } else { "Here now" }, &on), ("Seen before", &off)] {
            if list.is_empty() {
                continue;
            }
            ui::group(ui, pal, Some(title), |ui| {
                for (i, d) in list.iter().enumerate() {
                    let name = devices::shown_name(d, &self.lan_names);
                    // the router and this computer are already named for what they are
                    let mut sub = if matches!(devices::shown_kind(d), "router" | "this") {
                        vec![]
                    } else {
                        vec![devices::kind_name(devices::shown_kind(d)).to_string()]
                    };
                    if !d.vendor.is_empty() && !name.contains(&d.vendor) {
                        sub.push(d.vendor.clone());
                    }
                    sub.push(d.ip.clone());
                    if !online(d) {
                        if let Some(t) = security::parse_time(&d.last_seen) {
                            sub.push(format!("seen {}", yggdrasil_conf::dates::ago(t, now)));
                        }
                    }
                    let title = if fresh(d) { format!("{name}  ·  New") } else { name };
                    if ui::nav_row(ui, pal, i == 0, &title, Some(&sub.join(" · ")), |_| {}) {
                        open = Some(devices::key(d));
                    }
                }
            });
            ui.add_space(8.0);
        }
        if matches!(l.status.as_str(), "looked" | "look_failed" | "offline") {
            if ui::quiet(ui, pal, "Listen again").clicked() {
                if let Some(u) = &uuid {
                    self.lan_look_start(ctx, n, u, true);
                }
            }
        } else if !matches!(l.status.as_str(), "unavailable" | "looking") && ui::quiet(ui, pal, "Scan now").clicked() {
            self.change(ctx, devices::scan_now);
        }
        if let Some(m) = open {
            self.lan_dev = Some(m);
            self.lan_rename = None;
        }
    }

    /// Wi-Fi & network > Wi-Fi checks: run the security monitor's check and show what it found, the likely cause first.
    fn wifi_check_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        ui.label(RichText::new("Tests your connection for about 10 seconds. Nothing is changed.").size(12.0).color(pal.dim));
        ui.add_space(8.0);
        let mut start: Option<bool> = None;
        ui::group(ui, pal, None, |ui| {
            if self.wifi_check_running {
                ui::row(ui, pal, true, "Checking…", Some("Signal, channel, router, and internet"), |ui| {
                    ui.spinner();
                });
            } else {
                ui::row(ui, pal, true, "Check this connection", Some("About 10 seconds"), |ui| {
                    if ui::action(ui, pal, "Check").clicked() {
                        start = Some(false);
                    }
                });
                ui::row(
                    ui,
                    pal,
                    false,
                    "Check with a speed test",
                    Some("About 20 seconds. Downloads data from the update server."),
                    |ui| {
                        if ui::quiet(ui, pal, "Check and test speed").clicked() {
                            start = Some(true);
                        }
                    },
                );
            }
        });
        if let Some(speed) = start {
            self.wifi_check_running = true;
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Msg::WifiHealth(wifihealth::run(speed)));
                ctx.request_repaint();
            });
        }
        let Some(result) = &self.wifi_check else { return };
        ui.add_space(8.0);
        let r = match result {
            Ok(r) => r.clone(),
            Err(e) => {
                ui.colored_label(pal.red, e);
                return;
            }
        };
        let colour = |s: &str| match s {
            "bad" => pal.red,
            "warn" => pal.amber,
            "good" => pal.green,
            _ => pal.dim,
        };
        ui::group(ui, pal, None, |ui| {
            let summary = |ui: &mut egui::Ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 6.0, colour(&r.verdict));
                ui.add(egui::Label::new(RichText::new(&r.summary).size(16.0).strong()).wrap());
            };
            // (the point is beside the first of its lines)
            if ui::width_of(ui, &r.summary, 16.0) < ui.available_width() - 24.0 {
                ui.horizontal(summary);
            } else {
                ui.horizontal_top(summary);
            }
            if r.connected {
                let l = &r.link;
                ui.label(
                    RichText::new(format!(
                        "{} · {} channel {} ({} MHz) · {} dBm · {:.0} Mbps down / {:.0} up link rate",
                        l.ssid, l.band, l.channel, l.width, l.signal_dbm, l.rx_mbps, l.tx_mbps
                    ))
                    .size(12.0)
                    .color(pal.dim),
                );
            }
        });
        ui.add_space(8.0);
        // problems first, then the rest in the order the check gave
        let mut findings = r.findings.clone();
        findings.sort_by_key(|f| match f.status.as_str() {
            "bad" => 0,
            "warn" => 1,
            _ => 2,
        });
        ui::group(ui, pal, Some("Results"), |ui| {
            for (i, f) in findings.iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 4.5, colour(&f.status));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&f.title).strong());
                        if !f.detail.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&f.detail).color(pal.dim)).wrap());
                        }
                    });
                });
            }
        });
    }

    /// One device: its name (the owner may give it one), what it is (the owner may correct the guess), its addresses,
    /// services, first and last seen.
    fn device_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, d: &devices::Device, l: &devices::List, now: i64) {
        let name = devices::shown_name(d, &self.lan_names);
        ui.label(RichText::new(devices::kind_name(devices::shown_kind(d))).size(12.0).color(pal.dim));
        ui.add_space(8.0);
        if d.mac.is_empty() {
            // heard over multicast DNS only: no hardware address to keep a name or a kind under
            ui::group(ui, pal, None, |ui| {
                ui.add(egui::Label::new(RichText::new(
                    "This device announced itself, but your computer has never communicated with it, so its hardware address isn't known. Without one, you can't rename it or change its type here.",
                ).color(pal.dim)).wrap());
            });
            ui.add_space(8.0);
        }
        let mut rename = self.lan_rename.take();
        let mut save: Option<String> = None;
        ui::group(ui, pal, Some("Name"), |ui| {
            let own = self.lan_names.contains_key(&d.mac.to_uppercase());
            match rename.as_mut() {
                Some(text) => {
                    ui::row(ui, pal, true, "Your name for it", None, |ui| {
                        if ui::action(ui, pal, "Save").clicked() {
                            save = Some(text.trim().to_string());
                        }
                        ui.add_space(6.0);
                        ui::field(ui, pal, text, &name, 220.0, false);
                    });
                }
                None if d.mac.is_empty() => {
                    ui::row(ui, pal, true, &name, None, |_| {});
                }
                None => {
                    let sub = if own { "Your name for it. Only your computer uses it." } else { "Rename it to remember whose it is" };
                    ui::row(ui, pal, true, &name, Some(sub), |ui| {
                        if own && ui::quiet(ui, pal, "Use its own name").clicked() {
                            save = Some(String::new());
                        }
                        if ui::quiet(ui, pal, "Rename").clicked() {
                            rename = Some(if own { name.clone() } else { String::new() });
                        }
                    });
                }
            }
            if !d.name.is_empty() && d.name != name {
                ui::row(ui, pal, false, "Its own name", None, |ui| {
                    ui.add(egui::Label::new(RichText::new(&d.name).color(pal.dim)).selectable(true));
                });
            }
        });
        if let Some(new) = save {
            let key = d.mac.to_uppercase();
            if new.is_empty() {
                self.lan_names.remove(&key);
            } else {
                self.lan_names.insert(key, new.chars().filter(|c| !c.is_control()).take(64).collect());
            }
            if let Err(e) = devices::write_names(&self.lan_names) {
                self.status = format!("Couldn't save the name: {e}");
            }
            rename = None;
        }
        self.lan_rename = rename;
        if d.kind != "this" && !d.mac.is_empty() {
            ui.add_space(8.0);
            let mut choose: Option<&'static str> = None;
            ui::group(ui, pal, Some("What it is"), |ui| {
                let own = devices::OWNER_KINDS.contains(&d.owner_kind.as_str());
                let can = devices::can_set_kind();
                let sub = match (own, can) {
                    (true, _) => format!("Your choice. {}'s guess was {}.", l.monitor, devices::kind_name(&d.kind).to_lowercase()),
                    (false, true) => format!("{}'s guess. Change it if it's wrong.", l.monitor),
                    (false, false) => format!("{}'s guess. It can't be changed.", l.monitor),
                };
                ui::row(ui, pal, true, "This device is", Some(&sub), |ui| {
                    let shown = devices::kind_name(devices::shown_kind(d));
                    if !can {
                        ui.label(RichText::new(shown).color(pal.dim));
                        return;
                    }
                    egui::ComboBox::from_id_salt(("device-kind", &d.mac))
                        .selected_text(shown)
                        .width(200.0_f32.min(ui.available_width()))
                        .show_ui(ui, |ui| {
                            for k in devices::OWNER_KINDS {
                                if ui.selectable_label(own && d.owner_kind == k, devices::kind_name(k)).clicked()
                                    && !(own && d.owner_kind == k)
                                {
                                    choose = Some(k);
                                }
                            }
                            if own {
                                ui.separator();
                                if ui.selectable_label(false, format!("{}'s guess", l.monitor)).clicked() {
                                    choose = Some("guess");
                                }
                            }
                        });
                });
            });
            if let Some(k) = choose {
                let mac = d.mac.clone();
                self.change(ctx, move || devices::set_kind(&mac, k));
            }
        }
        ui.add_space(8.0);
        ui::group(ui, pal, Some("About"), |ui| {
            let mut first = true;
            let mut show = |ui: &mut egui::Ui, k: &str, v: String| {
                if v.is_empty() {
                    return;
                }
                ui::row(ui, pal, first, k, None, |ui| {
                    ui.add(egui::Label::new(RichText::new(v).color(pal.dim)).selectable(true).extend());
                });
                first = false;
            };
            show(
                ui,
                "Manufacturer",
                if d.vendor.is_empty() && d.private_mac { "Unknown (private address)".into() } else { d.vendor.clone() },
            );
            show(ui, "Model", d.model.clone());
            show(ui, "IP address", d.ip.clone());
            show(ui, "Hardware address", d.mac.clone());
            let services: Vec<&str> = d.services.iter().filter_map(|s| devices::service_name(s)).collect();
            show(ui, "Services", services.join(", "));
            let when = |t: &str| security::parse_time(t).map(|t| yggdrasil_conf::dates::ago(t, now)).unwrap_or_default();
            let last = security::parse_time(&d.last_seen).unwrap_or(0);
            if l.status == "looked" {
                show(ui, "Last seen", "Just now".into());
            } else {
                show(ui, "First seen", when(&d.first_seen));
                show(ui, "Last seen", if l.last_scan - last < 60 { "Here now".into() } else { when(&d.last_seen) });
            }
        });
        if d.private_mac {
            ui.add_space(8.0);
            ui::group(ui, pal, None, |ui| {
                ui.add(egui::Label::new(RichText::new(
                    "This device uses a private address, so its manufacturer isn't known. Phones, tablets, and laptops create a different one for each network. It stays the same on this network unless the owner resets it.",
                ).color(pal.dim)).wrap());
            });
        }
    }

    fn wifi_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let n = self.data.network.clone().unwrap_or_default();
        let Some(r) = &mut self.wifi_join else { return };
        let Some(ok) = wifi_ui::password_window(ctx, pal, r, &n) else { return };
        if let Some(r) = self.wifi_join.take().filter(|_| ok) {
            // over D-Bus: on nmcli's command line every program could read the password (/proc/PID/cmdline)
            self.change(ctx, move || wifijoin::join(&r));
        }
    }

    fn page_displays(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(d) = self.data.displays.clone() else { return loading(ui) };
        let session = sys::session();
        match displays_ui::page(ui, pal, &d, &mut self.displays_ui) {
            Some(displays_ui::Act::Change(c)) => self.display_change(ctx, c),
            Some(displays_ui::Act::MakeMain(o)) => self.change(ctx, move || sys::set_main_display(&o)),
            Some(displays_ui::Act::Tiling(name, on)) => self.change(ctx, move || sys::set_tiling(&name, on)),
            Some(displays_ui::Act::Stretch(on)) => self.change(ctx, move || sys::set_stretch(on)),
            Some(displays_ui::Act::Software(on)) => self.change(ctx, move || sys::set_software_drawing(on)),
            Some(displays_ui::Act::Identify(list)) => self.change(ctx, move || sys::identify(&list)),
            None => {}
        }
        // a 2-in-1: the rotation lock and the on-screen keyboard in tablet mode
        if let Some(t) = self.data.tablet.clone() {
            if let Some(a) = laptop_ui::tablet_group(ui, pal, &t) {
                self.change(ctx, move || a.run());
            }
        }
        if session {
            self.night_light(ui, pal);
            zones_ui::group(ui, pal);
        }
    }

    /// A change on Settings > Displays. One that can leave a screen black (resolution, refresh rate, orientation, Extend,
    /// Duplicate, Disconnect) is put back after displays::KEEP_SECS unless "Keep changes" is pressed: a thread of its own waits
    /// for the answer, so it is put back even when this window is on the screen that went black and draws nothing.
    fn display_change(&mut self, ctx: &egui::Context, c: displays::Change) {
        use displays_ui::{KEPT, OVER, PUT_BACK, WAITING};
        use std::sync::atomic::{AtomicU8, Ordering};
        if !c.needs_keep() {
            self.change(ctx, move || sys::set_screens(|outs| c.apply(outs)).map(|_| ()));
            return;
        }
        if self.displays_ui.prompt.is_some() {
            return; // one change waits for its answer at a time
        }
        let answer = std::sync::Arc::new(AtomicU8::new(WAITING));
        let keep = displays::Keep::start(std::time::Instant::now());
        self.displays_ui.prompt = Some(displays_ui::Prompt { keep, answer: answer.clone() });
        let (tx, page, ctx) = (self.tx.clone(), self.page, ctx.clone());
        std::thread::spawn(move || {
            let done = |r: Result<(), String>| {
                let _ = tx.send(Msg::Done(page, r));
                ctx.request_repaint();
            };
            let before = match sys::set_screens(|outs| c.apply(outs)) {
                Ok(b) => b,
                Err(e) => {
                    answer.store(OVER, Ordering::Release);
                    return done(Err(e));
                }
            };
            done(Ok(())); // the page shows the change while the question waits
            let a = loop {
                let a = answer.load(Ordering::Acquire);
                if a != WAITING {
                    break a;
                }
                if keep.expired(std::time::Instant::now()) {
                    break PUT_BACK;
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            answer.store(OVER, Ordering::Release);
            done(if a == KEPT { Ok(()) } else { sys::restore_screens(before) });
        });
    }

    /// Displays > Night light: the same settings as the notch's drop-down; yggdrasil_conf::nightlight writes them and sets the tint.
    fn night_light(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        use nightlight::{fmt_time, MAX_FADE, MAX_TEMP, MIN_FADE, MIN_TEMP};
        let (n, on, tx) = self.night.get_or_insert_with(|| {
            (
                nightlight::load(),
                nightlight::is_on(),
                nightlight::spawn(Box::new(|m| yggdrasil_wm::Desk::detect().is_some_and(|d| d.set_tint(m)))),
            )
        });
        let before = n.clone();
        let mut toggled = None;
        ui::group(ui, pal, Some("Night light"), |ui| {
            ui::row(ui, pal, true, "Night light", Some("Warmer colors that are easier on your eyes in the evening"), |ui| {
                if ui::switch(ui, pal, on).changed() {
                    toggled = Some(*on);
                }
            });
            let sub = if n.schedule {
                format!("On from {} to {}", fmt_time(n.on), fmt_time(n.off))
            } else {
                "Off. Night light stays on or off until you change it.".to_string()
            };
            ui::row(ui, pal, false, "Schedule", Some(&sub), |ui| {
                ui::switch(ui, pal, &mut n.schedule);
            });
            ui.add_enabled_ui(n.schedule, |ui| {
                ui::row(ui, pal, false, "Turns on", None, |ui| time_field(ui, &mut n.on));
                ui::row(ui, pal, false, "Turns off", None, |ui| time_field(ui, &mut n.off));
            });
            ui::row(ui, pal, false, "Temperature", Some("Lower is warmer"), |ui| {
                let mut t = n.temp as f32;
                if ui::slider_range(ui, pal, &mut t, MIN_TEMP as f32..=MAX_TEMP as f32, " K").changed() {
                    n.temp = ((t / 100.0).round() * 100.0) as u32;
                }
            });
            ui.add_enabled_ui(n.schedule, |ui| {
                ui::row(ui, pal, false, "Gradual fade", Some("Fades in from the turn-on time and out from the turn-off time"), |ui| {
                    ui::switch(ui, pal, &mut n.fade);
                });
                ui.add_enabled_ui(n.fade, |ui| {
                    ui::row(ui, pal, false, "Duration", None, |ui| {
                        let mut m = n.minutes as f32;
                        if ui::slider_range(ui, pal, &mut m, MIN_FADE as f32..=MAX_FADE as f32, " min").changed() {
                            n.minutes = ((m / 5.0).round() * 5.0) as u32;
                        }
                    });
                });
            });
            // the two ramps, painted in the colours the screen goes through
            if let Some(ramps) = nightlight::ramps(n) {
                for (i, (from_t, to_t, from_k, to_k)) in ramps.into_iter().enumerate() {
                    let title = if i == 0 { "Fading in" } else { "Fading out" };
                    ui::row(ui, pal, false, title, Some(&format!("{} to {}", fmt_time(from_t), fmt_time(to_t))), |ui| {
                        ramp_bar(ui, pal, from_k, to_k)
                    });
                }
            }
        });
        if let Some(on) = toggled {
            let _ = tx.send(nightlight::Cmd::Toggle(on));
            if !n.schedule {
                n.light = on;
            }
        }
        if *n != before {
            if n.schedule != before.schedule {
                // without a schedule the light stays as it is now
                n.light = *on;
            }
            let _ = tx.send(nightlight::Cmd::Set(n.clone()));
        }
    }

    fn page_sound(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(s) = self.data.sound.clone() else { return loading(ui) };
        let mut cmds: Vec<Vec<String>> = vec![];
        {
            let (title, devices, default, kind) = ("Output", &s.outputs, &s.default_output, "sink");
            ui::group(ui, pal, Some(title), |ui| {
                if devices.is_empty() {
                    ui::row(ui, pal, true, "No devices", None, |_| {});
                    return;
                }
                let cur = devices.iter().find(|d| &d.name == default).or(devices.first()).unwrap();
                ui::row(ui, pal, true, "Device", None, |ui| {
                    egui::ComboBox::from_id_salt(format!("dev-{kind}"))
                        .selected_text(&cur.description)
                        .width((ui.available_width() * 0.6).clamp(160.0, 320.0))
                        .show_ui(ui, |ui| {
                            for d in devices {
                                if ui.selectable_label(d.name == cur.name, &d.description).clicked() {
                                    cmds.push(vec![format!("set-default-{kind}"), d.name.clone()]);
                                }
                            }
                        });
                });
                let mut vol = cur.volume as f32;
                ui::row(ui, pal, false, "Volume", None, |ui| {
                    let r = ui::slider(ui, pal, &mut vol);
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        cmds.push(vec![format!("set-{kind}-volume"), cur.name.clone(), format!("{}%", vol as u32)]);
                    }
                });
                let mut muted = cur.muted;
                ui::row(ui, pal, false, "Mute", None, |ui| {
                    if ui::switch(ui, pal, &mut muted).changed() {
                        cmds.push(vec![format!("set-{kind}-mute"), cur.name.clone(), if muted { "1".into() } else { "0".into() }]);
                    }
                });
            });
        }
        // the input moved to Peripherals > Microphone (with a level meter there)
        let mut mic = false;
        if !s.inputs.is_empty() {
            ui::group(ui, pal, Some("Input"), |ui| {
                let cur = s.inputs.iter().find(|d| d.name == s.default_input).unwrap_or(&s.inputs[0]);
                mic = ui::nav_row(ui, pal, true, "Microphone", Some("Input device, level, and volume are in Peripherals"), |ui| {
                    ui.label(RichText::new(&cur.description).color(pal.dim));
                });
            });
        }
        if mic {
            self.rewind(Page::Peripherals);
            self.media = Some(media::Sub::Microphone);
            self.open_page(Page::Peripherals, ctx);
        }
        if !cmds.is_empty() {
            self.change(ctx, move || {
                for c in cmds {
                    let a: Vec<&str> = c.iter().map(String::as_str).collect();
                    sys::act("pactl", &a)?;
                }
                Ok(())
            });
        }
    }

    /// Appearance's "A color of your own": the same picker as Peripherals > Lighting's, for the accent (`now`: the one
    /// chosen, None for the system's). The colour to apply, once it has come to rest (`accent_settled`); the one in use as well while
    /// it goes with the wallpaper (`follows`), which it then no longer does.
    fn accent_own_row(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        ctx: &egui::Context,
        now: Option<[u8; 3]>,
        follows: bool,
    ) -> Option<[u8; 3]> {
        let now = now.unwrap_or_else(yggdrasil_conf::integrations::default_accent);
        let mut own = self.accent_pick.map_or(now, |p| p.0);
        let mut text = std::mem::take(&mut self.accent_text);
        // nothing picked and nothing being typed: the field shows the accent in use (it changes with a preset too)
        if !self.accent_typing && self.accent_pick.is_none() {
            text = yggdrasil_conf::lighting::hex(now);
        }
        let mut typing = false;
        ui::row(ui, pal, false, "Custom color", Some(ACCENT_CODES), |ui| {
            let picked = ui::colour_picker(ui, "accent", &mut own, &mut text, &[]);
            if picked.changed {
                self.accent_pick = Some((own, Instant::now()));
            }
            typing = picked.typing;
        });
        (self.accent_text, self.accent_typing) = (text, typing);
        match accent_settled(self.accent_pick, typing, ctx.input(|i| i.pointer.any_down())) {
            Some(c) => {
                self.accent_pick = None;
                (c != now || follows).then_some(c)
            }
            None => {
                if self.accent_pick.is_some() {
                    ctx.request_repaint_after(ACCENT_SETTLE);
                }
                None
            }
        }
    }

    /// Light or dark, the scheme and the accent. What is clicked is shown at once (the settings are read again once it is applied).
    fn style_group(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, a: &sys::Appearance) -> Chosen {
        let Chosen { mut style, mut scheme, mut accent, mut follows } = Chosen::default();
        ui::group(ui, pal, Some("Style"), |ui| {
            let picture = a.wall_current.as_deref().filter(|_| a.wall_ours);
            let (style_follows, accent_follows) = (a.style_follows && picture.is_some(), a.accent_follows && picture.is_some());
            let line = style_follows.then(|| wallmatch::style_line(a));
            ui::row(ui, pal, true, "Look", line, |ui| {
                let looks = ["Light", "Dark", wallmatch::NAME];
                let looks = if picture.is_some() { &looks[..] } else { &looks[..2] };
                match ui::segmented(ui, pal, looks, if style_follows { 2 } else { usize::from(a.dark) }) {
                    Some(2) => follows = Some(Part::Style),
                    Some(i) => style = Some(i == 1),
                    None => {}
                }
            });
            ui::row(ui, pal, false, "Color scheme", Some("Used across the desktop, the lock screen, and apps"), |_| {});
            scheme = scheme_choice(ui, pal, a.dark, yggdrasil_conf::scheme::of(a.scheme));
            let own = yggdrasil_conf::scheme::of(a.scheme).colours(a.dark).accent;
            // the one in use, unless it is the wallpaper's or the scheme's own, which have places of their own
            let usual = own.unwrap_or_else(yggdrasil_conf::integrations::default_accent);
            let picked = a.accent.or_else(|| own.is_none().then_some(usual)).filter(|_| !accent_follows);
            let found = picture.and_then(|p| self.wall_accent.of(p, ctx));
            let line = if accent_follows { wallmatch::accent_line(found) } else { "Selections, switches, and the active window's border" };
            ui::row(ui, pal, false, "Accent color", Some(line), |ui| {
                let colour = |[r, g, b]: [u8; 3]| egui::Color32::from_rgb(r, g, b);
                // the wallpaper's first, then the scheme's own
                let first = usize::from(picture.is_some());
                let before = first + usize::from(own.is_some());
                ui::spots(ui, before + sys::ACCENTS.len(), wallmatch::SPOT, |ui, i| {
                    if let Some((name, rgb)) = i.checked_sub(before).map(|i| &sys::ACCENTS[i]) {
                        if wallmatch::spot(ui, pal, name, colour(*rgb), picked == Some(*rgb), |_, _| {}) {
                            accent = Some(*rgb);
                        }
                    } else if i < first {
                        if wallmatch::accent_spot(ui, pal, found, usual, accent_follows) {
                            follows = Some(Part::Accent);
                        }
                    } else {
                        let name = format!("{}'s own", yggdrasil_conf::scheme::of(a.scheme).name);
                        if wallmatch::spot(ui, pal, &name, colour(usual), a.accent.is_none() && !accent_follows, |_, _| {}) {
                            scheme = Some(yggdrasil_conf::scheme::of(a.scheme));
                        }
                    }
                });
            });
            // (what was clicked goes before a colour of my own that comes to rest with that click)
            let mine = self.accent_own_row(ui, pal, ctx, a.accent.or(own), accent_follows);
            if let Some(c) = mine.filter(|_| accent.is_none() && scheme.is_none() && follows.is_none()) {
                accent = Some(c);
            }
        });
        if let Some(c) = accent {
            // a preset clicked or a colour of my own come to rest: no pick waits any more, and the page shows the new
            // accent at once (the settings are read again once it is applied)
            self.accent_pick = None;
            if let Some(ap) = self.data.appearance.as_mut() {
                (ap.accent, ap.accent_follows) = (Some(c), false);
            }
        } else if let Some(s) = scheme {
            // it comes with its own accent
            self.accent_pick = None;
            if let Some(ap) = self.data.appearance.as_mut() {
                (ap.scheme, ap.accent, ap.accent_follows) = (s.id, None, false);
            }
        }
        if let Some(ap) = self.data.appearance.as_mut() {
            if let Some(dark) = style {
                (ap.dark, ap.style_follows) = (dark, false);
            }
            match follows {
                Some(Part::Style) => ap.style_follows = true,
                Some(Part::Accent) => (ap.accent_follows, self.accent_pick) = (true, None),
                None => {}
            }
        }
        Chosen { style, scheme, accent, follows }
    }

    fn page_appearance(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(a) = self.data.appearance.clone() else { return loading(ui) };
        let (mut style, mut scheme, mut accent, mut follows) = (None, None, None, None);
        let mut wallpaper: Option<String> = None;
        let mut icon_use: Option<String> = None;
        let mut icon_remove: Option<String> = None;
        let mut cursor_use: Option<String> = None;
        let mut icon_install: Option<String> = None;
        let mut brand_build = false;
        let was = a.panel;
        let mut conf = was;
        let mut conf_changed = false;
        let mut layout_changed = false;
        let mut open_access = false;
        if self.app_sub == AppSub::Main {
            Chosen { style, scheme, accent, follows } = self.style_group(ui, pal, ctx, &a);
        }
        let windows = conf.layout == yggdrasil_conf::DesktopLayout::Windows;
        if self.app_sub == AppSub::Main {
            // the arrangement: the top bar and the dock, or the taskbar (the panel follows panel.conf at once)
            ui::group(ui, pal, Some("Layout"), |ui| {
                ui.add_space(8.0);
                let cards = |ui: &mut egui::Ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if let Some(l) = yggdrasil_ui::widgets::layout_choice(ui, pal, conf.layout) {
                        conf.layout = l;
                        conf_changed = true;
                        layout_changed = true;
                    }
                    let mut ws = self.ws_conf.clone();
                    if tiling_card(ui, pal, &mut ws) {
                        let was = std::mem::replace(&mut self.ws_conf, ws.clone());
                        self.change(ctx, move || workspaces::save(&ws, &was));
                    }
                };
                // the two pictures and the card are 566 wide in one line
                if ui.available_width() < 566.0 {
                    ui.vertical(cards);
                } else {
                    ui.horizontal(cards);
                }
                ui.add_space(8.0);
                if buttons_row(ui, pal, &mut conf) {
                    conf_changed = true;
                    layout_changed = true;
                }
            });
            if self.layout_later {
                ui::footnote(ui, pal, LAYOUT_LATER);
            }
        }
        if self.app_sub == AppSub::Main {
            ui::group(ui, pal, None, |ui| {
                let sub = if windows {
                    "Taskbar position and behavior, the start menu, and the clipboard"
                } else {
                    "How the bar, the dock, the start menu, and the notch look and behave"
                };
                if ui::nav_row(ui, pal, true, bar_page_title(conf.layout), Some(sub), |_| {}) {
                    self.app_sub = AppSub::Bar;
                }
                if ui::nav_row(
                    ui,
                    pal,
                    false,
                    "Fonts",
                    Some("Change the system font (some are easier to read with low vision or dyslexia), and add or remove fonts"),
                    |_| {},
                ) {
                    self.app_sub = AppSub::Font;
                    self.font_found = None;
                    self.font_lib.list = None;
                    self.font_lib.guard = None;
                    self.font_lib.textures.clear();
                }
                if ui::nav_row(ui, pal, false, "Icons", Some("Icon packs and the mouse pointer"), |_| {}) {
                    self.app_sub = AppSub::Icons;
                }
                if ui::nav_row(ui, pal, false, "Notifications", Some("Pop-ups, the Notification Center, and Do not disturb"), |_| {}) {
                    self.app_sub = AppSub::Notifs;
                }
                if ui::nav_row(ui, pal, false, "Wallpaper", Some("Your desktop picture"), |_| {}) {
                    self.app_sub = AppSub::Wallpaper;
                }
                if ui::nav_row(ui, pal, false, "Lock screen", Some("What your screen looks like when it's locked"), |_| {}) {
                    self.app_sub = AppSub::Lock;
                    self.lock_previews_started = false;
                }
                if ui::nav_row(ui, pal, false, "Workspaces", Some("Whether windows float or tile automatically on each workspace"), |_| {})
                {
                    self.app_sub = AppSub::Workspaces;
                    self.ws_conf = workspaces::load();
                }
                if ui::nav_row(ui, pal, false, "Boot screen", Some("What you see while your computer starts and after you sign in"), |_| {})
                {
                    self.app_sub = AppSub::Boot;
                    self.boot_info = None;
                }
            });
        }
        if self.app_sub == AppSub::Lock {
            self.lock_page(ui, pal, ctx);
        }
        if matches!(self.app_sub, AppSub::Font | AppSub::FontText | AppSub::FontCode) {
            self.font_page(ui, pal, ctx);
        }
        if self.app_sub == AppSub::Workspaces {
            self.workspaces_page(ui, pal, ctx);
        }
        if self.app_sub == AppSub::Boot {
            self.boot_page(ui, pal, ctx);
        }
        if self.app_sub == AppSub::Icons {
            ui::group(ui, pal, Some("Icons"), |ui| {
                for (i, pack) in a.icon_packs.iter().enumerate() {
                    let current = pack.id == a.icon_theme;
                    let sub = if pack.user { "Installed by you" } else { "Comes with the system" };
                    ui::row(ui, pal, i == 0, &pack.name, Some(sub), |ui| {
                        if current {
                            ui.label(RichText::new("In use").color(pal.accent));
                        } else if ui::action(ui, pal, "Use").clicked() {
                            icon_use = Some(pack.id.clone());
                        }
                        if pack.user && !current && ui::quiet(ui, pal, "Remove").clicked() {
                            icon_remove = Some(pack.id.clone());
                        }
                        for p in pack.preview.iter().rev() {
                            let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                            yggdrasil_ui::sysicon::paint_file(ui.painter(), r, p);
                        }
                    });
                }
                ui::row(ui, pal, a.icon_packs.is_empty(), "Liki", Some("Yggdrasil's own icon pack: app logos from Simple Icons in the shape and colors you choose. Apps without a logo get the default app icon. Create it, then choose it above."), |ui| {
                if ui::action(ui, pal, "Create").clicked() {
                    brand_build = true;
                }
                egui::ComboBox::from_id_salt("brand-style").selected_text(BRAND_STYLES[self.brand_style].1).show_ui(ui, |ui| {
                    for (i, (_, l)) in BRAND_STYLES.iter().enumerate() {
                        if ui.selectable_label(i == self.brand_style, *l).clicked() {
                            self.brand_style = i;
                        }
                    }
                });
                egui::ComboBox::from_id_salt("brand-shape").selected_text(BRAND_SHAPES[self.brand_shape].1).show_ui(ui, |ui| {
                    for (i, (_, l)) in BRAND_SHAPES.iter().enumerate() {
                        if ui.selectable_label(i == self.brand_shape, *l).clicked() {
                            self.brand_shape = i;
                        }
                    }
                });
            });
                ui::row(ui, pal, false, "Install an icon pack", Some("A folder, an archive (.tar.gz, .tar.xz, .zip), an Android icon pack (.apk), or an https link. It's added to your own icons folder, so you don't need a password. An .apk is only read, never run, and provides icons for your installed apps."), |ui| {
                if ui::action(ui, pal, "Install").clicked() && !self.icon_src.trim().is_empty() {
                    icon_install = Some(self.icon_src.trim().to_string());
                }
                ui.add(egui::TextEdit::singleline(&mut self.icon_src).hint_text("~/Downloads/pack.tar.gz, pack.apk or https://…").desired_width((ui.available_width() - 10.0).clamp(160.0, 340.0))).accessible_name("Icon pack to install");
            });
            });
            ui::group(ui, pal, Some("Pointer"), |ui| {
                for (i, c) in a.cursors.iter().enumerate() {
                    let current = c.id == a.cursor;
                    let sub = if c.id == sys::DEFAULT_CURSOR {
                        "Yggdrasil's own"
                    } else if c.user {
                        "Installed by you"
                    } else {
                        "Comes with the system"
                    };
                    ui::row(ui, pal, i == 0, &c.name, Some(sub), |ui| {
                        if current {
                            ui.label(RichText::new("In use").color(pal.accent));
                        } else if ui::action(ui, pal, "Use").clicked() {
                            cursor_use = Some(c.id.clone());
                        }
                    });
                }
                if a.cursors.len() < 2 {
                    ui.label(RichText::new("Other pointer themes appear here after you install them, as a package or as a folder in ~/.local/share/icons that contains a cursors folder.").size(12.5).color(pal.dim));
                }
            });
        }
        let modes = ["Match theme", "Dark / light"];
        let mode_index = |m: yggdrasil_conf::ColorMode| if m == yggdrasil_conf::ColorMode::Theme { 0 } else { 1 };
        let mode_of = |i: usize| if i == 0 { yggdrasil_conf::ColorMode::Theme } else { yggdrasil_conf::ColorMode::Neutral };
        if self.app_sub == AppSub::Bar && windows {
            ui::group(ui, pal, Some("Taskbar"), |ui| {
                if taskbar_rows(ui, pal, &mut conf) {
                    conf_changed = true;
                }
            });
        }
        if self.app_sub == AppSub::Bar && !windows {
            ui::group(ui, pal, Some("Dock"), |ui| {
                let positions = ["Bottom", "Left", "Right"];
                let pos_index = match conf.dock_pos {
                    yggdrasil_conf::DockPos::Bottom => 0,
                    yggdrasil_conf::DockPos::Left => 1,
                    yggdrasil_conf::DockPos::Right => 2,
                };
                ui::row(ui, pal, true, "Position", Some("Which edge of the screen. On the left or right, the dock is vertical."), |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &positions, pos_index) {
                        conf.dock_pos = [yggdrasil_conf::DockPos::Bottom, yggdrasil_conf::DockPos::Left, yggdrasil_conf::DockPos::Right][i];
                        conf_changed = true;
                    }
                });
                let mut gap = conf.dock_gap as f32;
                ui::row(ui, pal, false, "Distance from edge", Some("Space between the dock and the edge of the screen"), |ui| {
                    let r = ui::slider_range(ui, pal, &mut gap, 0.0..=yggdrasil_conf::DOCK_GAP_MAX as f32, " px");
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        conf.dock_gap = gap as u32;
                        conf_changed = true;
                    }
                });
                ui::row(
                    ui,
                    pal,
                    false,
                    "Auto-hide",
                    Some("Windows can fill the whole screen. The dock appears when you move the pointer to its edge."),
                    |ui| {
                        if ui::switch(ui, pal, &mut conf.dock_autohide).changed() {
                            conf_changed = true;
                        }
                    },
                );
                let mut size = conf.dock_icon as f32;
                ui::row(ui, pal, false, "Icon size", None, |ui| {
                    let r = ui::slider_range(
                        ui,
                        pal,
                        &mut size,
                        yggdrasil_conf::DOCK_ICON_MIN as f32..=yggdrasil_conf::DOCK_ICON_MAX as f32,
                        " px",
                    );
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        conf.dock_icon = size as u32;
                        conf_changed = true;
                    }
                });
                let mut grows = conf.dock_grow > 100;
                ui::row(
                    ui,
                    pal,
                    false,
                    "Icons grow under the pointer",
                    Some("Doesn't apply when you use touch or when Reduce motion is on"),
                    |ui| {
                        if ui::switch(ui, pal, &mut grows).changed() {
                            conf.dock_grow = if grows { yggdrasil_conf::PanelConf::default().dock_grow } else { 100 };
                            conf_changed = true;
                        }
                    },
                );
                if grows {
                    let mut grow = conf.dock_grow as f32;
                    ui::row(ui, pal, false, "Enlarged size", Some("The icon under the pointer, compared with its usual size"), |ui| {
                        let r = ui::slider_range(ui, pal, &mut grow, 110.0..=yggdrasil_conf::DOCK_GROW_MAX as f32, "%");
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            conf.dock_grow = grow as u32;
                            conf_changed = true;
                        }
                    });
                }
                let mut opacity = conf.dock_opacity as f32;
                ui::row(ui, pal, false, "Background", Some("Opacity of the dock's shelf. At 0%, you only see the icons."), |ui| {
                    let r = ui::slider(ui, pal, &mut opacity);
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        conf.dock_opacity = opacity as u32;
                        conf_changed = true;
                    }
                });
                ui::row(ui, pal, false, "Color", Some("Use the color scheme's colors, or plain dark or light"), |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &modes, mode_index(conf.dock_color)) {
                        conf.dock_color = mode_of(i);
                        conf_changed = true;
                    }
                });
            });
        }
        if self.app_sub == AppSub::Bar && !windows {
            ui::group(ui, pal, Some("Top bar"), |ui| {
                let mut opacity = conf.bar_opacity as f32;
                ui::row(ui, pal, true, "Background", Some("Opacity of the bar. At 0%, you only see its text."), |ui| {
                    let r = ui::slider(ui, pal, &mut opacity);
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        conf.bar_opacity = opacity as u32;
                        conf_changed = true;
                    }
                });
                ui::row(ui, pal, false, "Color", Some("Use the color scheme's colors, or plain dark or light"), |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &modes, mode_index(conf.bar_color)) {
                        conf.bar_color = mode_of(i);
                        conf_changed = true;
                    }
                });
            });
        }
        if self.app_sub == AppSub::Bar {
            // the add-ons in the top bar (installed from Agora's Plugins, say): each can be hidden without removing it
            let list = self.bar_addons.get_or_insert_with(|| {
                let hidden = yggdrasil_conf::bar_hidden::load();
                let mut list = bar_addons(yggdrasil_conf::integrations::of_kind("bar-item"), &hidden);
                list.extend(bar_vpn(&appmgr::desktop_dirs(), &hidden));
                list
            });
            let mut toggled: Option<(String, bool)> = None;
            if !list.is_empty() {
                // the add-ons sit at the taskbar's far end in the Windows-style layout
                let (title, sub) = if windows {
                    ("Taskbar add-ons", "Shown on the taskbar. Turning it off also stops it, but doesn't remove it.")
                } else {
                    ("Top bar add-ons", "Shown in the top bar. Turning it off also stops it, but doesn't remove it.")
                };
                ui::group(ui, pal, Some(title), |ui| {
                    for (k, (id, name, shown)) in list.iter_mut().enumerate() {
                        let sub = if id == yggdrasil_conf::proton::VPN_ITEM { BAR_VPN } else { sub };
                        ui::row(ui, pal, k == 0, name, Some(sub), |ui| {
                            if ui::switch(ui, pal, shown).changed() {
                                toggled = Some((id.clone(), *shown));
                            }
                        });
                    }
                });
            }
            if let Some((id, shown)) = toggled {
                self.change(ctx, move || yggdrasil_conf::bar_hidden::set(&id, !shown));
            }
        }
        if self.app_sub != AppSub::Bar {
            self.start_picture.opens();
        } else {
            ui::group(ui, pal, Some("Start button"), |ui| self.start_picture.row(ui, pal));
        }
        if self.app_sub == AppSub::Bar {
            ui::group(ui, pal, Some("Start menu"), |ui| {
                let themes = ["Windows", "Folders"];
                let current = if conf.start_theme == yggdrasil_conf::StartTheme::Folders { 1 } else { 0 };
                ui::row(
                    ui,
                    pal,
                    true,
                    "Theme",
                    Some(
                        "Windows: pinned apps and a list of all apps. Folders: a narrow menu with apps in folders by type, and a power \
                         button.",
                    ),
                    |ui| {
                        if let Some(i) = ui::segmented(ui, pal, &themes, current) {
                            conf.start_theme =
                                if i == 1 { yggdrasil_conf::StartTheme::Folders } else { yggdrasil_conf::StartTheme::Windows };
                            conf_changed = true;
                        }
                    },
                );
            });
        }
        if self.app_sub == AppSub::Main {
            // text size and reduce motion moved to their own page, Accessibility
            ui::group(ui, pal, None, |ui| {
                if ui::nav_row(
                    ui,
                    pal,
                    true,
                    "Accessibility",
                    Some("Text size, pointer size, zoom, color filters, and reduced motion"),
                    |_| {},
                ) {
                    open_access = true;
                }
            });
        }
        if self.app_sub == AppSub::Bar {
            ui::group(ui, pal, Some("Clipboard"), |ui| {
                ui::row(ui, pal, true, "Clipboard history", Some("Keeps what you copy (text and a few pictures) so you can copy it again from the Clipboard window (Win + V). It's only kept in memory, and it's cleared when you log out or turn this off. Password managers are skipped. Snippets in that window are always kept."), |ui| {
                if ui::switch(ui, pal, &mut conf.clipboard_history).changed() {
                    conf_changed = true;
                }
            });
            });
        }
        if self.app_sub == AppSub::Notifs {
            ui::group(ui, pal, Some("Notifications"), |ui| {
                ui::row(ui, pal, true, "Pop-ups", Some("New notifications appear at the bottom right for a few seconds, and questions stay until you answer them. Over a full-screen game or video, only critical alerts and questions appear, for a few seconds. Everything is kept in the Notification Center."), |ui| {
                if ui::switch(ui, pal, &mut conf.notify_toasts).changed() {
                    conf_changed = true;
                }
            });
                ui::row(ui, pal, false, "Do not disturb", Some("Hides pop-ups, except critical alerts and questions that need an answer. You can also turn this on at the bottom of the notification list. Everything is still kept."), |ui| {
                if ui::switch(ui, pal, &mut conf.notify_dnd).changed() {
                    // by hand: on until turned off, and off ends a Focus (the notification centre's) with it
                    conf.notify_dnd_until = 0;
                    conf_changed = true;
                }
            });
                ui::row(ui, pal, false, "Sound", Some("Plays a short sound with each pop-up. There's no sound when Do not disturb, quiet hours, or a full-screen window hides the pop-up, or when an app asks for silence."), |ui| {
                if ui::switch(ui, pal, &mut conf.notify_sound).changed() {
                    conf_changed = true;
                }
            });
                // the Windows-style layout has the notification centre in its place
                if !windows {
                    ui::row(ui, pal, false, "Notification Center pane", Some("On: notifications are in a pane on the right, which opens with the calendar (click the date). Off: they're in Fylgja's Notifications section."), |ui| {
                    if ui::switch(ui, pal, &mut conf.notify_pane).changed() {
                        conf_changed = true;
                    }
                });
                }
                let levels = ["Off", "Critical", "Warnings", "Everything"];
                let cur = match conf.security_alerts {
                    yggdrasil_conf::AlertLevel::Off => 0,
                    yggdrasil_conf::AlertLevel::Critical => 1,
                    yggdrasil_conf::AlertLevel::Warning => 2,
                    yggdrasil_conf::AlertLevel::Info => 3,
                };
                if let Some(monitor) = yggdrasil_conf::integrations::security().map(security::monitor_name) {
                    ui::row(ui, pal, false, &format!("{monitor} alerts"), Some(&format!("Which of {monitor}'s security alerts show as notifications. Everything includes each new place an app connects to.")), |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &levels, cur) {
                        conf.security_alerts = [yggdrasil_conf::AlertLevel::Off, yggdrasil_conf::AlertLevel::Critical, yggdrasil_conf::AlertLevel::Warning, yggdrasil_conf::AlertLevel::Info][i];
                        conf_changed = true;
                    }
                });
                }
            });
            notify_rules(ui, pal);
        }
        if self.app_sub == AppSub::Wallpaper {
            self.wallpaper_preview(ui, pal, ctx, &a);
            wallpaper = self.wallpaper_choices(ui, pal, ctx, &a);
        }
        if layout_changed {
            self.layout_later = false;
            let (tx, ctx2) = (self.tx.clone(), ctx.clone());
            self.change(ctx, move || {
                conf.save(&was)?;
                let _ = tx.send(Msg::LayoutLater(sys::gtk_window_open()));
                ctx2.request_repaint();
                // the window buttons GTK programs draw themselves
                sys::act("ygg-theme", &["buttons"])
            });
        } else if conf_changed {
            self.change(ctx, move || conf.save(&was));
        }
        if open_access {
            self.open_page(Page::Accessibility, ctx);
        }
        if let Some(dark) = style {
            self.change(ctx, move || {
                // Yggdrasil's own colour scheme and GTK colours (ygg-theme), in the accent already chosen
                sys::act("ygg-theme", &["apply", if dark { "--dark" } else { "--light" }])?;
                // Minos's icon follows: its dark or light version
                let _ = std::process::Command::new("liki-minos-icon").args(["-", if dark { "dark" } else { "light" }]).status();
                // and the Liki pack, when the accent is another one now
                if yggdrasil_conf::appearance::load().accent_follows_style() {
                    let _ = std::process::Command::new("liki-build").arg("--rebuild").status();
                }
                Ok(())
            });
        }
        if let Some(part) = follows {
            // (the panel reads the line and sees to the rest)
            self.change(ctx, move || yggdrasil_conf::appearance::follow_wallpaper(part).map_err(|e| e.to_string()));
        }
        if let Some([r, g, b]) = accent {
            self.change(ctx, move || {
                let rgb = format!("{r},{g},{b}");
                // the desktop's record of the choice, the colour scheme and the GTK colours in the new accent (ygg-theme writes them all)
                sys::act("ygg-theme", &["apply", "--accent", &rgb])?;
                // Minos's icon takes the new accent (when another pack is in use), and so does the Liki pack
                let _ = std::process::Command::new("liki-minos-icon").args([format!("{r},{g},{b}"), String::new()]).status();
                let _ = std::process::Command::new("liki-build").arg("--rebuild").status();
                Ok(())
            });
        }
        if let (Some(s), None) = (scheme, accent) {
            self.change(ctx, move || {
                sys::act("ygg-theme", &["apply", "--scheme", s.id])?;
                // (the accent is the scheme's now)
                let _ = std::process::Command::new("liki-minos-icon").status();
                let _ = std::process::Command::new("liki-build").arg("--rebuild").status();
                Ok(())
            });
        }
        if let Some(p) = wallpaper {
            // the panel draws the wallpaper: the picture named in ~/.config/yggdrasil/wallpaper
            self.change(ctx, move || yggdrasil_conf::set_wallpaper(&p));
        }
        if brand_build {
            let (shape, style) = (BRAND_SHAPES[self.brand_shape].0, BRAND_STYLES[self.brand_style].0);
            self.change(ctx, move || sys::build_brand_pack(shape, style));
        }
        if let Some(id) = icon_use {
            self.change(ctx, move || sys::set_icon_pack(&id));
        }
        if let Some(id) = icon_remove {
            self.change(ctx, move || sys::remove_icon_pack(&id));
        }
        if let Some(id) = cursor_use {
            self.change(ctx, move || sys::set_cursor(&id));
        }
        if let Some(src) = icon_install {
            self.icon_src.clear();
            self.change(ctx, move || sys::install_icon_pack(&src).map(|_| ()));
        }
    }

    fn page_power(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        if self.power_fans {
            if let Some(p) = self.fans_panel.as_mut() {
                p.show(ui, pal, ctx);
            } else {
                self.fans_panel = Some(fans::Panel::new(ctx));
            }
            return;
        }
        if self.power_gpu || self.power_cpu {
            let kind = if self.power_gpu { readout::Kind::Gpu } else { readout::Kind::Cpu };
            ui.horizontal(|ui| {
                if ui::icon_button(ui, pal, Icon::PopOut, "Open in a separate window that stays open when you close Settings", true, false)
                    .clicked()
                {
                    readout::pop_out(kind);
                }
            });
            ui.add_space(6.0);
            match kind {
                readout::Kind::Gpu => self.gpu_panel.get_or_insert_with(|| gpu::Panel::new(ctx)).show(ui, pal, ctx),
                readout::Kind::Cpu => self.cpu_panel.get_or_insert_with(|| cpu::Panel::new(ctx)).show(ui, pal, ctx),
            }
            return;
        }
        let Some(p) = self.data.power.clone() else { return loading(ui) };
        let mut source_mode: Option<(bool, String)> = None;
        // A laptop's battery (only on a computer with one): its own page now, with the health and the charge limit
        if let Some(b) = &p.battery {
            let mut open = false;
            ui::group(ui, pal, None, |ui| {
                open = ui::nav_row(
                    ui,
                    pal,
                    true,
                    "Battery",
                    Some("Charge and history, which apps use the battery, its health, and the charge limit"),
                    |ui| {
                        ui.label(RichText::new(format!("{}% · {}", b.percent, b.status)).color(pal.dim));
                    },
                );
            });
            if open {
                self.open_page(Page::Battery, ctx);
            }
            ui.add_space(8.0);
        }
        // A laptop's cooling: the firmware runs the fans (no manual control: the owner's choice, 2026-11-13); shown so you can see
        // what it does, and the power mode below switches the firmware's thermal profile with it
        if let (Some(c), false) = (&p.laptop_cooling, fans::installed()) {
            ui::group(ui, pal, Some("Cooling"), |ui| {
                let mut first = true;
                for (i, rpm) in c.fans.iter().enumerate() {
                    let title = if c.fans.len() > 1 { format!("Fan {}", i + 1) } else { "Fan".to_string() };
                    let note = if *rpm == 0 { "Stopped" } else { "Controlled by your laptop's firmware" };
                    ui::row(ui, pal, first, &title, Some(note), |ui| {
                        ui.label(format!("{rpm} RPM"));
                    });
                    first = false;
                }
                if let Some(t) = c.cpu_temp {
                    ui::row(ui, pal, first, "Processor", None, |ui| {
                        ui.label(format!("{t} °C"));
                    });
                    first = false;
                }
                let profile = match c.thermal.as_deref() {
                    Some("low-power") => Some("Quiet: the firmware keeps the fans low"),
                    Some("balanced") => Some("Balanced"),
                    Some("performance") => Some("Performance: the firmware lets the fans run faster"),
                    _ => None,
                };
                if let Some(pr) = profile {
                    ui::row(ui, pal, first, "Thermal profile", Some("Follows the power mode below"), |ui| {
                        ui.label(pr);
                    });
                }
            });
            ui.add_space(8.0);
        }
        let mut profile: Option<String> = None;
        // Developer options add the selected mode's limits under the mode itself: the processor's clock, then the graphics
        // card's power (and, on a card in the unlock's support table, the unlock). Choosing another mode shows that mode's.
        let mut limit: Option<(String, &'static str, Option<i64>)> = None;
        let mut unlock: Option<&'static str> = None;
        let mut open_gpu = false;
        let mut open_cpu = false;
        if !p.profiles.is_empty() {
            ui::group(ui, pal, Some("Power mode"), |ui| {
                let name = |x: &str| match x {
                    "performance" => "Performance".to_string(),
                    "balanced" => "Balanced".into(),
                    "power-saver" => "Power saver".into(),
                    o => o.to_string(),
                };
                let labels: Vec<String> = p.profiles.iter().map(|x| name(x)).collect();
                let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                let sel = p.profiles.iter().position(|x| *x == p.profile).unwrap_or(0);
                ui::row(
                    ui,
                    pal,
                    true,
                    "Mode",
                    Some("Performance is best for games and demanding work. Power saver is quieter and uses less power."),
                    |ui| {
                        if let Some(i) = ui::segmented(ui, pal, &refs, sel) {
                            profile = Some(p.profiles[i].clone());
                        }
                    },
                );
                // a laptop: the mode for each power source, set when it is plugged in or unplugged (the battery watcher); a
                // mode chosen above holds until the next plug or unplug
                if p.battery.is_some() {
                    let mut ids: Vec<String> = vec!["keep".into()];
                    ids.extend(p.profiles.iter().cloned());
                    let mut words: Vec<String> = vec!["Don't change".into()];
                    words.extend(p.profiles.iter().map(|x| name(x)));
                    let wrefs: Vec<&str> = words.iter().map(String::as_str).collect();
                    for (first, title, sub, cur, mains) in [
                        (false, "When plugged in", "Set when the charger is connected", &p.plugged_in, true),
                        (false, "On battery", "Set when the charger is disconnected", &p.on_battery, false),
                    ] {
                        let sel = ids.iter().position(|x| x == cur).unwrap_or(0);
                        ui::row(ui, pal, first, title, Some(sub), |ui| {
                            if let Some(i) = ui::segmented(ui, pal, &wrefs, sel) {
                                source_mode = Some((mains, ids[i].clone()));
                            }
                        });
                    }
                }
                let Some(l) = &p.limits else { return };
                let mode = p.profile.clone();
                let in_mode = format!("in {} mode", name(&mode));
                let (cpu, gpu) = l.modes.get(&mode).copied().unwrap_or((None, None));
                let mut c = cpu.unwrap_or(100) as f32;
                // the row fills from the right: the slider first, so both sliders line up and the reset button sits to their left
                // the titles open the Processor and Graphics card pages (readout, limits, tuning; and their pop-out windows)
                open_cpu = ui::link_row(
                    ui,
                    pal,
                    false,
                    "Processor",
                    Some(&format!("Maximum speed {in_mode}, as a percentage of its top speed")),
                    |ui| {
                        let r = ui::slider_range(ui, pal, &mut c, 20.0..=100.0, "%");
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            limit = Some((mode.clone(), "cpu", if c as i64 >= 100 { None } else { Some(c as i64) }));
                        }
                        if cpu.is_some() && ui::icon_button(ui, pal, Icon::Restart, "Reset to default", true, false).clicked() {
                            limit = Some((mode.clone(), "cpu", None));
                        }
                    },
                );
                let Some(g) = &l.gpu else { return };
                let top = g.hold.unwrap_or(g.max).max(g.min);
                let mut w = gpu.unwrap_or(g.default).min(top) as f32;
                let sub = match (g.hold, gpu) {
                    (Some(h), Some(mine)) if mine > h => {
                        format!("{}: limited to {h} W while the unlock is being tried. Your {mine} W limit comes back afterward.", g.name)
                    }
                    (Some(h), _) => format!("{}: limited to {h} W while the unlock is being tried", g.name),
                    _ => format!("{}: maximum power {in_mode} ({}-{} W, default {} W)", g.name, g.min, g.max, g.default),
                };
                // the title opens the Graphics card page (readout, power, fans; and its pop-out window)
                open_gpu = ui::link_row(ui, pal, false, "Graphics card", Some(&sub), |ui| {
                    let r = ui::slider_range(ui, pal, &mut w, g.min as f32..=top as f32, " W");
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        limit = Some((mode.clone(), "gpu", if w as i64 == g.default { None } else { Some(w as i64) }));
                    }
                    if gpu.is_some() && ui::icon_button(ui, pal, Icon::Restart, "Reset to default", true, false).clicked() {
                        limit = Some((mode.clone(), "gpu", None));
                    }
                });
                if let Some(u) = p.unlock.as_ref().filter(|u| u.offered()) {
                    let (sub, button) = u.row();
                    ui::row(ui, pal, false, "Tensor-rate unlock", Some(&sub), |ui| {
                        if let Some((label, what)) = button {
                            if ui::quiet(ui, pal, label).clicked() {
                                unlock = Some(what);
                            }
                        }
                    });
                }
                if g.hold.is_some() && !p.unlock.as_ref().is_some_and(|u| u.state == "armed") {
                    ui::row(
                        ui,
                        pal,
                        false,
                        "Temporary power limit",
                        Some(&format!(
                            "Every mode is limited to {} W because the unlock was tried. End this when the measurements are finished.",
                            g.hold.unwrap_or(g.default)
                        )),
                        |ui| {
                            if ui::quiet(ui, pal, "End the limit…").clicked() {
                                unlock = Some("release");
                            }
                        },
                    );
                }
            });
            if p.limits.is_some() {
                ui.label(
                    RichText::new("These settings only set limits and never overclock. You'll need your password to change one.")
                        .size(11.5)
                        .color(pal.dim),
                );
            }
        }
        if fans::installed() {
            let mut open = false;
            ui::group(ui, pal, None, |ui| {
                open = ui::nav_row(
                    ui,
                    pal,
                    true,
                    "Cooling",
                    Some("Controls case fans and pumps based on processor and graphics card temperatures"),
                    |_| {},
                );
            });
            if open {
                self.power_fans = true;
            }
        }
        let choices: [(i64, &str); 10] = [
            (0, "Never"),
            (1, "1 minute"),
            (2, "2 minutes"),
            (5, "5 minutes"),
            (10, "10 minutes"),
            (15, "15 minutes"),
            (30, "30 minutes"),
            (60, "1 hour"),
            (120, "2 hours"),
            (240, "4 hours"),
        ];
        let label = |m: i64| choices.iter().find(|c| c.0 == m).map(|c| c.1.to_string()).unwrap_or(format!("{m} minutes"));
        let idle_was = p.idle.clone();
        let mut idle = idle_was.clone();
        let mut idle_changed = false;
        ui::group(ui, pal, Some("When idle"), |ui| {
            let rows: [(&str, &str, i64, bool); 7] = [
                ("saver", "Screensaver after", p.idle.screensaver, true),
                ("dim", "Dim the screen after", p.idle.dim, true),
                ("black", "Black screen after", p.idle.blank, true),
                ("off", "Turn off the screen after", p.idle.screen_off, true),
                ("lock", "Lock the screen after", p.idle.lock, true),
                ("sleep", "Sleep after", p.idle.sleep, p.idle.can_sleep),
                ("hib", "Hibernate after", p.idle.hibernate, p.idle.can_hibernate),
            ];
            for (n, (key, title, cur, ok)) in rows.into_iter().enumerate() {
                let note =
                    if p.idle.sleep_note.is_empty() { "Not available on your computer".to_string() } else { p.idle.sleep_note.clone() };
                let black = "Shows black without turning the screen off. Good for OLED screens.";
                let sub = if ok { (key == "black").then_some(black) } else { Some(note.as_str()) };
                ui::row(ui, pal, n == 0, title, sub, |ui| {
                    ui.add_enabled_ui(ok, |ui| {
                        egui::ComboBox::from_id_salt(key).selected_text(if ok { label(cur) } else { "Not available".to_string() }).show_ui(
                            ui,
                            |ui| {
                                for (m, l) in choices {
                                    if ui.selectable_label(m == cur, l).clicked() {
                                        match key {
                                            "saver" => idle.screensaver = m,
                                            "dim" => idle.dim = m,
                                            "black" => idle.blank = m,
                                            "off" => idle.screen_off = m,
                                            "lock" => idle.lock = m,
                                            "sleep" => idle.sleep = m,
                                            _ => idle.hibernate = m,
                                        }
                                        idle_changed = true;
                                    }
                                }
                            },
                        );
                    });
                });
            }
            ui::row(
                ui,
                pal,
                false,
                "Brightness while dimmed",
                Some("Move the mouse or press a key to wake the screen. It doesn't dim while a video is playing."),
                |ui| {
                    let mut v = idle.dim_level as f32;
                    let r = ui::slider_range(ui, pal, &mut v, 10.0..=90.0, "%");
                    // saved when the slider is let go (or a click on the track), not on every pixel of a drag
                    if (r.drag_stopped() || (r.changed() && !r.dragged())) && (v as i64) != idle.dim_level {
                        idle.dim_level = v as i64;
                        idle_changed = true;
                    }
                },
            );
        });
        if let Some(scene) = saver::group(ui, pal, p.idle.scene, p.idle.screensaver > 0) {
            idle.scene = scene;
            idle_changed = true;
        }
        // a laptop's lid (yggdrasil-idle's lid.rs): lock, then sleep, then hibernate, counted from closing
        let mut lid_delay: Option<i64> = None;
        if p.battery.is_some() {
            const SLEEP: [(i64, &str); 7] = [
                (1, "Right away"),
                (60, "1 minute"),
                (300, "5 minutes"),
                (600, "10 minutes"),
                (900, "15 minutes"),
                (1800, "30 minutes"),
                (0, "Never (stays awake)"),
            ];
            const HIBERNATE: [(i64, &str); 6] =
                [(0, "Never"), (900, "15 minutes"), (1800, "30 minutes"), (3600, "1 hour"), (7200, "2 hours"), (14400, "4 hours")];
            let name = |list: &[(i64, &str)], v: i64| {
                list.iter().find(|c| c.0 == v).map(|c| c.1.to_string()).unwrap_or_else(|| format!("{} minutes", v / 60))
            };
            let before = idle.clone();
            ui::group(ui, pal, Some("When the lid is closed"), |ui| {
                ui::row(ui, pal, true, "Lock the screen", Some("As soon as the lid closes"), |ui| {
                    if ui::switch(ui, pal, &mut idle.lid_lock).changed() {
                        idle_changed = true;
                    }
                });
                ui::row(ui, pal, false, "Sleep after", Some("Stays awake when an external screen is connected"), |ui| {
                    ui.add_enabled_ui(p.idle.can_sleep, |ui| {
                        egui::ComboBox::from_id_salt("lid-sleep").selected_text(name(&SLEEP, idle.lid_sleep)).show_ui(ui, |ui| {
                            for (v, l) in SLEEP {
                                if ui.selectable_label(idle.lid_sleep == v, l).clicked() {
                                    idle.lid_sleep = v;
                                    idle_changed = true;
                                }
                            }
                        });
                    });
                });
                let can_hib = p.idle.can_hibernate && idle.lid_sleep != 0;
                ui::row(
                    ui,
                    pal,
                    false,
                    "Hibernate after",
                    Some(if p.idle.can_hibernate {
                        "Counted from when you close the lid. Everything is saved to the disk, and the battery is no longer used."
                    } else {
                        "Not available on your computer"
                    }),
                    |ui| {
                        ui.add_enabled_ui(can_hib, |ui| {
                            egui::ComboBox::from_id_salt("lid-hib").selected_text(name(&HIBERNATE, idle.lid_hibernate)).show_ui(ui, |ui| {
                                for (v, l) in HIBERNATE {
                                    if ui.selectable_label(idle.lid_hibernate == v, l).clicked() {
                                        idle.lid_hibernate = v;
                                        idle_changed = true;
                                    }
                                }
                            });
                        });
                    },
                );
            });
            // suspend-then-hibernate wakes the computer after the system's HibernateDelaySec: kept at hibernate - sleep (an
            // administrator's password, through the battery helper, only when it has to change)
            if (idle.lid_sleep, idle.lid_hibernate) != (before.lid_sleep, before.lid_hibernate) {
                lid_delay = sys::lid_delay(&idle).filter(|&d| d != sys::hibernate_delay());
            }
        }
        if idle_changed {
            self.change(ctx, move || sys::write_idle(&idle, &idle_was));
        }
        if let Some(d) = lid_delay {
            let arg = d.to_string();
            self.change(ctx, move || sys::act("pkexec", &["/usr/lib/yggdrasil/battery", "sleep-delay", &arg]));
        }
        if let Some((mode, which, v)) = limit {
            self.change(ctx, move || {
                let arg = format!("{which}={}", v.map(|n| n.to_string()).unwrap_or_else(|| "default".into()));
                sys::act("pkexec", &["/usr/lib/yggdrasil/powerlimit", "set", &mode, &arg])
            });
        }
        if open_gpu {
            self.power_gpu = true;
        }
        if open_cpu {
            self.power_cpu = true;
        }
        match unlock {
            Some("confirm") => {
                self.unlock_confirm = Some(sys::sarina_backup());
                self.unlock_read = false;
            }
            Some(what) => self.change(ctx, move || sys::act("pkexec", &["/usr/lib/yggdrasil/gpuunlock", what])),
            None => {}
        }
        if let Some(backup) = self.unlock_confirm.clone() {
            let hold = p.limits.as_ref().and_then(|l| l.gpu.as_ref()).map(|g| g.default).unwrap_or(0);
            let mut answer = None;
            let escaped = ui::dialog("Add the graphics card unlock to the boot menu?").width(460.0).show(ctx, |ui| {
                ui.label("This adds an entry to the boot menu that works once. If you choose it when you restart, a small module (turing-unlock) changes one setting inside the graphics card before the graphics driver loads. Any other choice in the menu starts your computer normally, and the entry is removed after one try.");
                ui.add_space(6.0);
                for line in [
                    "Experimental: it has run on other RTX 2080 Ti cards, but never on one from MSI.".to_string(),
                    "The boot menu shows for 2 seconds. Press an arrow key to keep it open, then choose the entry.".into(),
                    "Your screen might stay black. If it does, wait a minute, hold the power button, and turn your computer on again. It starts normally, and the unlock turns itself off.".into(),
                    "A restore point (\"before GPU unlock\") is created first.".into(),
                    format!("Every power mode is limited to {hold} W until the measurements are finished."),
                    "Stop Sarina and close any games first. The first try needs an idle graphics card.".into(),
                    match &backup { Some(d) => format!("Last Proton Drive backup of Sarina: {d}."), None => "No Proton Drive backup of Sarina was found.".into() },
                ] {
                    ui.label(format!("•  {line}"));
                }
                ui.add_space(8.0);
                ui::tick(ui, pal, &mut self.unlock_read, "I've read this and I'm at my computer");
                let add = smallwin::main("Add to the boot menu", true).on(self.unlock_read);
                answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), add]);
            });
            if answer.is_some() || escaped {
                self.unlock_confirm = None;
            }
            if answer == Some(true) {
                self.change(ctx, || sys::act("pkexec", &["/usr/lib/yggdrasil/gpuunlock", "arm"]));
            }
        }
        if let Some(name) = profile {
            self.change(ctx, move || sys::set_profile(&name));
        }
        if let Some((mains, mode)) = source_mode {
            let (mut plugged, mut battery) = (p.plugged_in.clone(), p.on_battery.clone());
            if mains {
                plugged = mode.clone();
            } else {
                battery = mode.clone();
            }
            self.change(ctx, move || {
                sys::write_power_conf(&plugged, &battery)?;
                // set at once when it is the power source in use now
                match sys::mode_now(std::path::Path::new("/"), mains, &mode) {
                    Some(m) => sys::set_profile(&m),
                    None => Ok(()),
                }
            });
        }
    }

    /// The security monitor's page: its state, alerts, connections, and what it declares (quarantine, the malware scan, settings).
    fn page_monitor(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(o) = self.data.security.clone() else { return loading(ui) };
        if o.name.is_empty() {
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let day = |a: &&security::Alert| now - a.time < 86400;
        let count = |sev: &str| o.alerts.iter().filter(day).filter(|a| a.severity == sev).count();
        ui::group(ui, pal, Some(&o.name), |ui| {
            let (title, sub) = if o.running {
                (
                    "Watching".to_string(),
                    format!("Last 24 hours: {} critical, {} warnings, {} notes", count("critical"), count("warning"), count("info")),
                )
            } else {
                ("Not running".to_string(), format!("Couldn't reach {} on your computer", o.name))
            };
            ui::row(ui, pal, true, &title, Some(&sub), |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                ui.painter().circle_filled(
                    rect.center(),
                    6.0,
                    if !o.running || count("critical") > 0 {
                        pal.red
                    } else if count("warning") > 0 {
                        pal.amber
                    } else {
                        pal.green
                    },
                );
            });
        });
        let mut release = false;
        if let Some(why) = &o.contained {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("The assistant is contained"), |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "Stopped and locked out",
                    Some(&format!("{why}. It stays stopped, even after a restart, until you release it.")),
                    |ui| {
                        if o.has_release && ui::quiet(ui, pal, "Restore and release…").clicked() {
                            release = true;
                        }
                    },
                );
            });
            ui.label(
                RichText::new(
                    "Releasing it restores the approved versions of its files and then lets it start again. You'll be asked for your \
                     password.",
                )
                .size(11.5)
                .color(pal.dim),
            );
        }
        if release {
            self.change(ctx, security::release);
        }
        let mut held_act: Option<(bool, String)> = None;
        if o.has_held && !o.held.is_empty() {
            ui.add_space(8.0);
            ui::group(ui, pal, Some(&format!("Held by {}", o.name)), |ui| {
                for h in &o.held {
                    let name = h.original.rsplit('/').next().unwrap_or(&h.original).to_string();
                    let before = if h.seen_before { "seen on your computer before" } else { "not seen on your computer before" };
                    ui::row(
                        ui,
                        pal,
                        false,
                        &name,
                        Some(&format!("{} · {} · {} · {}", h.reason, before, yggdrasil_conf::dates::ago(h.held_at, now), h.original)),
                        |ui| {
                            if ui::quiet(ui, pal, "It's malware").clicked() {
                                held_act = Some((true, h.id.clone()));
                            }
                            if ui::quiet(ui, pal, "Release").clicked() {
                                held_act = Some((false, h.id.clone()));
                            }
                        },
                    );
                }
            });
            ui.label(RichText::new("\u{201c}Release\u{201d} puts the file back exactly as it was. \u{201c}It's malware\u{201d} keeps it held and teaches the scans to catch every copy. Both ask for your password. Sarina's daily review includes an opinion on each file.").size(11.5).color(pal.dim));
        }
        if let Some((confirm, id)) = held_act {
            self.change(ctx, move || security::held_act(confirm, &id));
        }
        ui.add_space(8.0);
        ui::group(ui, pal, Some("Recent alerts"), |ui| {
            let levels = ["Everything", "Warnings and worse", "Critical only"];
            ui::row(ui, pal, true, "Show", None, |ui| {
                if let Some(i) = ui::segmented(ui, pal, &levels, self.sec_filter) {
                    self.sec_filter = i;
                }
            });
            let keep = |a: &&security::Alert| match self.sec_filter {
                0 => true,
                1 => a.severity != "info",
                _ => a.severity == "critical",
            };
            let shown: Vec<&security::Alert> = o.alerts.iter().filter(keep).take(25).collect();
            if shown.is_empty() {
                ui::row(ui, pal, false, "Nothing to show", Some("No alerts at this level"), |_| {});
            }
            for a in shown {
                // the word too: the dot's red and amber differ by hue alone in the light style
                let (color, severity) = match a.severity.as_str() {
                    "critical" => (pal.red, "Critical"),
                    "warning" => (pal.amber, "Warning"),
                    _ => (pal.dim, "Note"),
                };
                let text: String = a.summary.chars().take(160).collect();
                let key = (a.time, a.detector.clone());
                let open = self.sec_open.as_ref() == Some(&key);
                let mut toggle = false;
                ui::row(
                    ui,
                    pal,
                    false,
                    &text,
                    Some(&format!("{severity} · {} · {}", a.detector, yggdrasil_conf::dates::ago(a.time, now))),
                    |ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 5.0, color);
                        // the monitor's own explanation, in plain words (no AI needed)
                        if a.explain.is_some() && ui.button(if open { "Hide" } else { "Explain" }).clicked() {
                            toggle = true;
                        }
                    },
                );
                if toggle {
                    self.sec_open = if open { None } else { Some(key) };
                }
                if let (true, Some([what, serious, done, todo])) = (open, a.explain.as_ref()) {
                    egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 14, top: 2, bottom: 10 }).show(ui, |ui| {
                        for (label, body) in
                            [("What happened", what), ("How serious", serious), ("What was done", done), ("What to do", todo)]
                        {
                            ui.label(egui::RichText::new(label).strong().size(12.5).color(pal.text));
                            ui.add(egui::Label::new(egui::RichText::new(body).size(12.5).color(pal.dim)).wrap());
                            ui.add_space(4.0);
                        }
                        // the ATT&CK techniques the check watches for (names from the alert, plain text); MITRE's page only on a click
                        if !a.attack.is_empty() {
                            ui.label(egui::RichText::new("What this check watches for").strong().size(12.5).color(pal.text));
                            for t in &a.attack {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(egui::RichText::new(&t.name).size(12.5).color(pal.dim));
                                    if let Some(url) = security::technique_url(&t.id) {
                                        if ui
                                            .link(egui::RichText::new(&t.id).size(11.0))
                                            .on_hover_text("Open its page on MITRE ATT&CK")
                                            .clicked()
                                        {
                                            sys::spawn("xdg-open", &[&url]);
                                        }
                                    }
                                });
                            }
                            ui.label(
                                egui::RichText::new(
                                    "These are MITRE ATT&CK's names for what the check looks for. They aren't proof that it happened.",
                                )
                                .size(11.0)
                                .color(pal.dim),
                            );
                        }
                    });
                }
            }
        });
        ui.add_space(8.0);
        let conns: Vec<&security::Alert> =
            o.alerts.iter().filter(|a| a.detector == "connection-watch" && !a.process.is_empty()).take(12).collect();
        ui::group(ui, pal, Some("New connections by app"), |ui| {
            if conns.is_empty() {
                ui::row(ui, pal, true, "Nothing new", Some("An app is listed the first time it connects to an address"), |_| {});
            }
            for (i, a) in conns.iter().enumerate() {
                ui::row(ui, pal, i == 0, &a.process, Some(&format!("{} · {}", a.remote, yggdrasil_conf::dates::ago(a.time, now))), |_| {});
            }
        });
        // Heimdall's names beside addresses (dnsnames_ui.rs): only with a Heimdall that has the switch
        if dnsnames_ui::available() {
            ui.add_space(8.0);
            self.dns_names_panel.get_or_insert_with(dnsnames_ui::Panel::new).show(ui, pal, ctx);
        }
        ui.add_space(8.0);
        if !o.controls.is_empty() {
            ui.add_space(8.0);
            self.controls_group(ui, pal, ctx, "Settings", &o.controls);
        }
        let mut scan: Option<String> = None;
        let mut restore_id: Option<String> = None;
        let mut delete_id: Option<String> = None;
        if o.has_quarantine {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Quarantine"), |ui| {
                if o.quarantine.is_empty() {
                    ui::row(ui, pal, true, "Nothing in quarantine", None, |_| {});
                }
                for q in &o.quarantine {
                    let name = q.original.rsplit('/').next().unwrap_or(&q.original).to_string();
                    ui::row(ui, pal, false, &name, Some(&format!("{} · {} · from {}", q.signature, q.when, q.original)), |ui| {
                        if ui::quiet(ui, pal, "Delete").clicked() {
                            delete_id = Some(q.id.clone());
                        }
                        if ui::quiet(ui, pal, "Restore").clicked() {
                            restore_id = Some(q.id.clone());
                        }
                    });
                }
            });
        }
        // the scan is ClamAV's: without it there is no Malware scan at all
        if o.has_scan && o.clamav {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Malware scan"), |ui| {
                let sub = match o.signatures {
                    Some(t) => format!("ClamAV, signatures from {}", yggdrasil_conf::dates::ago(t, now)),
                    None => "ClamAV is installed, but its signatures haven't been downloaded yet (run sudo freshclam)".to_string(),
                };
                ui::row(ui, pal, true, "Scan the Downloads folder", Some(&sub), |ui| {
                    if ui.add_enabled(!self.scan_busy, egui::Button::new(if self.scan_busy { "Scanning…" } else { "Scan now" })).clicked()
                    {
                        scan = Some(format!("{}/Downloads", std::env::var("HOME").unwrap_or_default()));
                    }
                });
                if let Some(r) = &self.scan_report {
                    if !r.error.is_empty() {
                        ui::row(ui, pal, false, "Couldn't run the scan", Some(&r.error), |_| {});
                    } else {
                        let title = if r.infected.is_empty() {
                            "No malware found".to_string()
                        } else {
                            if r.infected.len() == 1 {
                                "1 infected file".to_string()
                            } else {
                                format!("{} infected files", r.infected.len())
                            }
                        };
                        ui::row(ui, pal, false, &title, Some(&r.summary), |_| {});
                        for f in &r.infected {
                            ui::row(ui, pal, false, f, Some("Nothing was moved or deleted. You decide what to do with it."), |_| {});
                        }
                    }
                }
            });
        }
        let mut exclude: Option<(String, bool)> = None;
        if let Some(x) = &o.excludes {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Not scanned"), |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "Skipped by automatic scans",
                    Some("New files are scanned as they arrive, and your home folder once a week, except for these folders, files, and patterns (such as *.iso). \"Scan now\" doesn't skip anything"),
                    |_| {},
                );
                if let Some(e) = &x.error {
                    ui::row(ui, pal, false, "Couldn't read the list", Some(&format!("{e}: {}", x.file.display())), |_| {});
                    return;
                }
                for e in &x.entries {
                    ui::row(ui, pal, false, e, None, |ui| {
                        if ui::quiet(ui, pal, "Remove").clicked() {
                            exclude = Some((e.clone(), false));
                        }
                    });
                }
                ui::row(ui, pal, false, "Add", Some("A folder (~/Videos), a file, or a pattern"), |ui| {
                    let ok = security::check_exclude(&self.scan_exclude_new).is_ok();
                    let add = ui.add_enabled(ok, egui::Button::new("Add")).clicked();
                    let r = ui::field(ui, pal, &mut self.scan_exclude_new, "~/Videos", 220.0, false);
                    if add || (ok && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        exclude = Some((self.scan_exclude_new.trim().to_string(), true));
                    }
                });
            });
        }
        if let (Some((entry, add)), Some(file)) = (exclude, o.excludes.as_ref().map(|x| x.file.clone())) {
            if add {
                self.scan_exclude_new.clear();
            }
            self.change(ctx, move || {
                if add {
                    let e = security::check_exclude(&entry)?;
                    security::change_excludes(&file, |t| security::with_exclude(t, &e))
                } else {
                    security::change_excludes(&file, |t| security::without_exclude(t, &entry))
                }
            });
        }
        if let Some(id) = restore_id {
            self.change(ctx, move || security::quarantine_restore(&id));
        }
        if let Some(id) = delete_id {
            self.change(ctx, move || security::quarantine_delete(&id));
        }
        if let Some(folder) = scan {
            self.scan_busy = true;
            let (tx, ctx2) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Scan(security::scan_folder(&folder)));
                ctx2.request_repaint();
            });
        }
    }

    fn page_security(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        match self.sec_sub {
            SecSub::Monitor => return self.page_monitor(ui, pal, ctx),
            SecSub::Logins => return self.page_log(ui, pal, ctx, false),
            SecSub::Sudo => return self.page_log(ui, pal, ctx, true),
            SecSub::Distress => return self.distress.page(ui, pal, ctx),
            SecSub::Limbo => {
                match self.limbo_panel.as_mut() {
                    Some(p) => p.show(ui, pal, ctx),
                    None => self.limbo_panel = Some(limbo_ui::Panel::new(ctx)),
                }
                return;
            }
            SecSub::Main => {}
        }
        let Some(o) = self.data.security.clone() else { return loading(ui) };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let recent = |sev: &str| o.alerts.iter().filter(|a| now - a.time < 86400 && a.severity == sev).count();
        let mut open: Option<SecSub> = None;
        if !o.name.is_empty() {
            ui::group(ui, pal, None, |ui| {
                let sub = if o.running {
                    format!("Watching · last 24 hours: {} critical, {} warnings", recent("critical"), recent("warning"))
                } else {
                    "Not running".to_string()
                };
                if ui::nav_row(ui, pal, true, &o.name, Some(&sub), |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    ui.painter().circle_filled(
                        rect.center(),
                        6.0,
                        if !o.running || recent("critical") > 0 {
                            pal.red
                        } else if recent("warning") > 0 {
                            pal.amber
                        } else {
                            pal.green
                        },
                    );
                }) {
                    open = Some(SecSub::Monitor);
                }
            });
            ui.add_space(8.0);
        }
        ui::group(ui, pal, Some("Sign-in activity"), |ui| {
            if ui::nav_row(
                ui,
                pal,
                true,
                "Login history",
                Some("Who signed in, and every failed attempt on the lock screen, the login screen, or an administrator prompt"),
                |_| {},
            ) {
                open = Some(SecSub::Logins);
            }
            if ui::nav_row(ui, pal, false, "Sudo history", Some("What sudo was used for, who used it, and failed attempts"), |_| {}) {
                open = Some(SecSub::Sudo);
            }
        });
        ui.add_space(8.0);
        // the distress password: only where the security integration names its helper and the helper is installed
        if distress::helper().is_some() {
            ui::group(ui, pal, Some("Protection"), |ui| {
                if ui::nav_row(
                    ui,
                    pal,
                    true,
                    "Distress password",
                    Some("A second password for when someone forces you to sign in. You choose what it does."),
                    |_| {},
                ) {
                    open = Some(SecSub::Distress);
                }
            });
        }
        if limbo_ui::installed() {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Sandboxes"), |ui| {
                if ui::nav_row(
                    ui,
                    pal,
                    true,
                    "Limbo",
                    Some("Test updates and check suspicious files, kept apart from the rest of your computer"),
                    |_| {},
                ) {
                    open = Some(SecSub::Limbo);
                }
            });
        }
        ui.add_space(8.0);
        self.private_mic_group(ui, pal, ctx, true);
        // Heimdall's holds on an unapproved remote-access tool: the switch, each hold and Release (holds_ui.rs); only with Heimdall
        if holds_ui::heimdall_installed() {
            ui.add_space(8.0);
            self.holds_panel.get_or_insert_with(|| holds_ui::Panel::new(ctx)).show(ui, pal, ctx);
        }
        if let Some(s) = open {
            self.sec_sub = s;
            self.logins = None;
            self.sudo_log = None;
            self.log_busy = false;
        }
    }

    /// The password logs: login history (sign-ins and failures) or sudo history, last 30 days.
    fn page_log(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, sudo: bool) {
        if !self.log_busy && ((sudo && self.sudo_log.is_none()) || (!sudo && self.logins.is_none())) {
            self.log_busy = true;
            let (tx, ctx2) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(if sudo { Msg::SudoLog(security::sudo_history()) } else { Msg::Logins(security::login_history()) });
                ctx2.request_repaint();
            });
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let show = |ui: &mut egui::Ui, title: &str, list: &[security::LogEntry], empty: &str| {
            ui::group(ui, pal, Some(title), |ui| {
                if list.is_empty() {
                    ui::row(ui, pal, true, empty, None, |_| {});
                }
                for (i, e) in list.iter().take(100).enumerate() {
                    let when = if e.time > 0 { format!(" · {}", yggdrasil_conf::dates::ago(e.time, now)) } else { String::new() };
                    let t: String = e.title.chars().take(150).collect();
                    ui::row(ui, pal, i == 0, &t, Some(&format!("{}{}", e.detail, when)), |ui| {
                        if e.failed {
                            let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                            ui.painter().circle_filled(rect.center(), 5.0, pal.red);
                        }
                    });
                }
            });
        };
        if sudo {
            let Some(l) = self.sudo_log.clone() else { return loading(ui) };
            let (failed, ran): (Vec<_>, Vec<_>) = l.into_iter().partition(|e| e.failed);
            show(ui, "Failed attempts (last 30 days)", &failed, "No failed attempts recorded");
            ui::footnote(ui, pal, security::SUDO_LOG_LIMITS);
            ui.add_space(8.0);
            show(ui, "Everything sudo ran (last 30 days)", &ran, "Nothing recorded");
        } else {
            let Some((ok, bad)) = self.logins.clone() else { return loading(ui) };
            show(ui, "Failed attempts (last 30 days)", &bad, "No failed attempts");
            ui.add_space(8.0);
            show(ui, "Sign-ins", &ok, "Nothing recorded");
        }
    }

    fn page_printers(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(st) = self.data.printers.clone() else { return loading(ui) };
        if !st.ready {
            ui::group(ui, pal, None, |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "Printing isn't running",
                    Some("The print system (CUPS) hasn't started. Run sudo systemctl enable --now cups.socket to start it."),
                    |_| {},
                );
            });
            return;
        }
        enum Do {
            Default(String),
            Test(String),
            Remove(String),
            Opt(String, String, String),
            Cancel(String),
            Add(String, String),
        }
        let mut todo: Option<Do> = None;
        if st.printers.is_empty() {
            ui::group(ui, pal, None, |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "No printers yet",
                    Some("Printers on your network appear below. A USB printer appears here or below when it's plugged in and turned on."),
                    |_| {},
                );
            });
        }
        for p in &st.printers {
            ui.add_space(4.0);
            ui::group(ui, pal, Some(&p.name), |ui| {
                let state = match p.state.as_str() {
                    "printing" => "Printing",
                    "stopped" => "Stopped",
                    _ => "Ready",
                };
                let sub: Vec<&str> =
                    [if p.default { "Default printer" } else { "" }, &p.message].into_iter().filter(|s| !s.is_empty()).collect();
                ui::row(ui, pal, true, state, Some(&sub.join(" · ")).filter(|s| !s.is_empty()).map(|s| s.as_str()), |ui| {
                    if ui::quiet(ui, pal, "Remove…").clicked() {
                        todo = Some(Do::Remove(p.name.clone()));
                    }
                    if ui::quiet(ui, pal, "Print test page").clicked() {
                        todo = Some(Do::Test(p.name.clone()));
                    }
                    if !p.default && ui::quiet(ui, pal, "Make default").clicked() {
                        todo = Some(Do::Default(p.name.clone()));
                    }
                });
                for m in &p.markers {
                    let level = m.level.map(|l| format!("{l}%")).unwrap_or_else(|| "Level not reported".into());
                    ui::row(ui, pal, false, &m.name, Some(&level), |ui| {
                        if let Some(l) = m.level {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(140.0, 10.0), Sense::hover());
                            ui.painter().rect_filled(rect, CornerRadius::same(5), pal.hover);
                            let mut fill = rect;
                            fill.set_width(rect.width() * l as f32 / 100.0);
                            let c = u32::from_str_radix(m.color.trim_start_matches('#'), 16)
                                .ok()
                                .filter(|_| m.color.len() == 7)
                                .map(|v| egui::Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
                                .unwrap_or(pal.accent);
                            let c = if c == egui::Color32::BLACK { pal.text } else { c };
                            ui.painter().rect_filled(fill, CornerRadius::same(5), if l <= 10 { pal.red } else { c });
                        }
                    });
                }
                // the everyday settings first; the rest are in CUPS's own pages (localhost:631)
                for o in p.options.iter().filter(|o| {
                    matches!(
                        o.key.as_str(),
                        "PageSize"
                            | "Duplex"
                            | "sides"
                            | "print-quality"
                            | "ColorModel"
                            | "print-color-mode"
                            | "MediaType"
                            | "InputSlot"
                            | "cupsPrintQuality"
                            | "Resolution"
                    )
                }) {
                    ui::row(ui, pal, false, o.label_words(), None, |ui| {
                        egui::ComboBox::from_id_salt(("printer-opt", &p.name, &o.key))
                            .selected_text(o.value_words(&o.current))
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                for v in &o.values {
                                    if ui.selectable_label(*v == o.current, o.value_words(v)).clicked() && *v != o.current {
                                        todo = Some(Do::Opt(p.name.clone(), o.key.clone(), v.clone()));
                                    }
                                }
                            });
                    });
                }
            });
        }
        if !st.jobs.is_empty() {
            ui.add_space(12.0);
            ui::group(ui, pal, Some("Waiting to print"), |ui| {
                for (i, j) in st.jobs.iter().enumerate() {
                    let size = j.size.parse().map_or_else(|_| j.size.clone(), human_size);
                    ui::row(ui, pal, i == 0, &j.id, Some(&format!("{} · {size}, from {}", j.printer, j.owner)), |ui| {
                        if ui::quiet(ui, pal, "Cancel").clicked() {
                            todo = Some(Do::Cancel(j.id.clone()));
                        }
                    });
                }
            });
        }
        ui.add_space(12.0);
        ui::group(ui, pal, Some("Found on your network"), |ui| {
            if st.found.is_empty() {
                ui::row(
                    ui,
                    pal,
                    true,
                    "No new printers found",
                    Some("Printers that are turned on and on the same network appear here within a few seconds. Most don't need a driver."),
                    |_| {},
                );
            }
            for (i, (name, uri)) in st.found.iter().enumerate() {
                ui::row(ui, pal, i == 0, name, Some(uri), |ui| {
                    if ui::action(ui, pal, "Add").clicked() {
                        todo = Some(Do::Add(name.clone(), uri.clone()));
                    }
                });
            }
        });
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "For everything else a printer offers (its driver, sharing, cleaning), go to CUPS's own page: http://localhost:631",
            )
            .size(12.0)
            .color(pal.dim),
        );
        if let Some(d) = todo {
            match d {
                Do::Default(n) => self.change(ctx, move || printers::set_default(&n)),
                Do::Test(n) => self.change(ctx, move || printers::test_page(&n)),
                Do::Remove(n) => self.change(ctx, move || printers::remove(&n)),
                Do::Opt(n, k, v) => self.change(ctx, move || printers::set_option(&n, &k, &v)),
                Do::Cancel(j) => self.change(ctx, move || printers::cancel(&j)),
                Do::Add(n, u) => self.change(ctx, move || printers::add(&n, &u)),
            }
        }
    }

    /// The assistant the operating system provides: Yggdrasil's own part (answers read aloud, the wave), then the controls the
    /// assistant declares in its integration file.
    fn page_assistant(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let name = yggdrasil_conf::integrations::first("assistant")
            .and_then(|i| i.get("name").map(str::to_string))
            .unwrap_or_else(|| "The assistant".into());
        let was = yggdrasil_conf::PanelConf::load();
        let mut conf = was;
        let mut conf_changed = false;
        ui::group(ui, pal, Some("Speaking"), |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Say answers aloud",
                Some(&format!(
                    "When you ask {name} by voice (Win + S), you hear the answer. To stop it, start speaking again or press Esc."
                )),
                |ui| {
                    if ui::switch(ui, pal, &mut conf.assistant_speaks).changed() {
                        conf_changed = true;
                    }
                },
            );
            let waves = ["Copper", "Siri", "Accent"];
            ui::row(
                ui,
                pal,
                false,
                "Wave colors",
                Some("The glowing wave that comes out of the notch while you talk and while you hear the answer"),
                |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &waves, conf.voice_wave.min(2) as usize) {
                        conf.voice_wave = i as u8;
                        conf_changed = true;
                    }
                },
            );
        });
        if conf_changed {
            self.change(ctx, move || conf.save(&was));
        }
        let Some(states) = self.data.assistant.clone() else { return loading(ui) };
        if states.is_empty() {
            return;
        }
        ui.add_space(8.0);
        self.controls_group(ui, pal, ctx, &name, &states);
    }

    /// Games: what the desktop's own key does over one.
    fn full_screen_group(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let was = yggdrasil_conf::PanelConf::load();
        let mut conf = was;
        ui::group(ui, pal, Some("Full screen"), |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Win key opens the start menu",
                Some(
                    "When this is off, the Win key alone does nothing in a full-screen game or movie. Shortcuts such as Win + D still work.",
                ),
                |ui| {
                    ui::switch(ui, pal, &mut conf.start_over_fullscreen);
                },
            );
        });
        if conf != was {
            self.change(ctx, move || conf.save(&was));
        }
    }

    /// The switches, choices and buttons an integration declares, as one group.
    fn controls_group(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, title: &str, states: &[controls::State]) {
        let mut todo: Option<Box<dyn FnOnce() -> Result<(), String> + Send>> = None;
        ui::group(ui, pal, Some(title), |ui| {
            for (i, st) in states.iter().enumerate() {
                let c = st.control.clone();
                let (label, description) = (c.label.clone(), c.description.clone());
                let desc = if description.is_empty() { None } else { Some(description.as_str()) };
                ui::row(ui, pal, i == 0, &label, desc, |ui| match &st.value {
                    controls::Value::Switch(on) => {
                        let mut v = *on;
                        if ui::switch(ui, pal, &mut v).changed() {
                            todo = Some(Box::new(move || controls::set_switch(&c, v)));
                        }
                    }
                    controls::Value::Choice { options, current } => {
                        egui::ComboBox::from_id_salt(("choice", c.id.clone()))
                            .selected_text(current.as_str())
                            .width(220.0_f32.min(ui.available_width()))
                            .show_ui(ui, |ui| {
                                for o in options {
                                    if ui.selectable_label(o == current, o).clicked() {
                                        let (c, o) = (c.clone(), o.clone());
                                        todo = Some(Box::new(move || controls::set_choice(&c, &o)));
                                    }
                                }
                            });
                    }
                    controls::Value::Action => {
                        if ui::quiet(ui, pal, "Run").clicked() {
                            let c = c.clone();
                            todo = Some(Box::new(move || controls::act(&c).map(|_| ())));
                        }
                    }
                });
            }
        });
        if let Some(f) = todo {
            self.change(ctx, f);
        }
    }

    fn page_default_apps(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(rows) = self.data.defaults.clone() else { return loading(ui) };
        let mut pick: Option<(usize, String)> = None;
        ui::group(ui, pal, Some("Open files with"), |ui| {
            for (n, r) in rows.iter().enumerate() {
                let k = &defaults::KINDS[r.kind];
                let shown = r.choices.iter().find(|c| c.id == r.current).map(|c| c.name.clone()).unwrap_or_else(|| {
                    if r.current.is_empty() {
                        "Not set".into()
                    } else {
                        r.current.trim_end_matches(".desktop").to_string()
                    }
                });
                ui::row(ui, pal, n == 0, k.name, k.what, |ui| {
                    egui::ComboBox::from_id_salt(("default-app", r.kind))
                        .selected_text(shown)
                        .width(200.0_f32.min(ui.available_width()))
                        .show_ui(ui, |ui| {
                            if r.choices.is_empty() {
                                ui.label("No installed app can open these");
                            }
                            for c in &r.choices {
                                if ui.selectable_label(c.id == r.current, &c.name).clicked() {
                                    pick = Some((r.kind, c.id.clone()));
                                }
                            }
                        });
                });
            }
        });
        if let Some((kind, id)) = pick {
            self.change(ctx, move || defaults::set(kind, &id));
        }
    }

    fn page_restore(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(restore::View { older, state, once, clock_24h }) = self.data.restore.clone() else { return loading(ui) };
        if let Some(older) = older {
            return ui::group(ui, pal, None, |ui| ui::row(ui, pal, true, yggdrasil_conf::older::TITLE, Some(&older.says()), |_| {}));
        }
        if let Some(n) = once.chosen {
            let list: &[restore::Snap] = if let restore::State::Ready(list) = &state { list } else { &[] };
            let sub = restore::chosen_says(n, list, clock_24h);
            let mut take_back = false;
            ui::group(ui, pal, Some("Next startup"), |ui| {
                ui::row(ui, pal, true, "Starting from a restore point", Some(&sub), |ui| {
                    take_back = ui::quiet(ui, pal, "Cancel").clicked();
                });
            });
            if take_back {
                self.change(ctx, restore::take_back);
            }
        }
        match state {
            restore::State::Unavailable(why) => {
                ui::group(ui, pal, None, |ui| {
                    ui::row(ui, pal, true, "Restore points aren't available", Some(&why), |_| {});
                });
            }
            restore::State::NoPermission => {
                let mut allow = false;
                ui::group(ui, pal, None, |ui| {
                    ui::row(
                        ui,
                        pal,
                        true,
                        "You don't have permission to view restore points",
                        Some("An administrator can give you access to view, create, and delete them"),
                        |ui| {
                            allow = ui::quiet(ui, pal, "Get access…").clicked();
                        },
                    );
                });
                if allow {
                    self.change(ctx, restore::allow_me);
                }
            }
            restore::State::Ready(list) => {
                let mut make = false;
                let mut remove: Option<u64> = None;
                ui::group(ui, pal, Some("Restore points"), |ui| {
                    ui::row(ui, pal, true, "Create a restore point", Some("Saves the current state of your system, so you can go back if something goes wrong. Your personal files aren't included."), |ui| {
                        make = ui::quiet(ui, pal, "Create").clicked();
                    });
                    if let Some(why) = &once.why {
                        ui::row(ui, pal, false, "\u{201c}Restart into\u{201d} isn't available right now", Some(why), |_| {});
                    }
                    for s in list.iter().take(40) {
                        let sub = format!("{}{}", restore::made(s, clock_24h), if s.important { ", kept until you delete it" } else { "" });
                        ui::row(ui, pal, false, &restore::title(s), Some(&sub), |ui| {
                            if s.cleanup.is_empty() && ui.button("Delete").clicked() {
                                remove = Some(s.number);
                            }
                            if once.can(s.number) && ui.button("Restart into…").clicked() {
                                self.once_ask = Some(s.number);
                            }
                        });
                    }
                });
                if restore::some_cannot(&list, &once) {
                    let why = restore::no_start(restore::loader(), restore::recovery());
                    ui.add(egui::Label::new(RichText::new(why).size(12.5).color(pal.dim)).wrap());
                }
                ui.add_space(8.0);
                ui::group(ui, pal, Some("How to restore"), |ui| {
                    let (title, how, commands) = restore::going_back(restore::loader(), restore::recovery());
                    ui::row(ui, pal, true, title, Some(&how), |_| {});
                    for (does, command) in &commands {
                        ui::command_row(ui, pal, does, command);
                    }
                });
                if make {
                    self.change(ctx, || restore::create("Restore point made in Settings"));
                }
                if let Some(n) = remove {
                    self.change(ctx, move || restore::delete(n));
                }
                // (the page is read again while it is open, and then the restore point may be one that cannot be started any more)
                let asked = self.once_ask.and_then(|n| list.iter().find(|s| s.number == n && once.can(n)));
                let Some(s) = asked else {
                    self.once_ask = None;
                    return;
                };
                let mut answer = None;
                let escaped = ui::dialog(format!("Restart into \u{201c}{}\u{201d}?", restore::title(s))).width(420.0).show(ctx, |ui| {
                    for (i, text) in restore::once_question(s, &once, clock_24h, yggdrasil_conf::older::home_is_apart()).iter().enumerate()
                    {
                        if i > 0 {
                            ui.add_space(6.0);
                        }
                        ui.add(egui::Label::new(text).wrap());
                    }
                    answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), smallwin::main("Restart", true)]);
                });
                if answer.is_some() || escaped {
                    self.once_ask = None;
                }
                if answer == Some(true) {
                    let (tx, page, again) = (self.tx.clone(), self.page, ctx.clone());
                    let stays = move || {
                        let _ = tx.send(Msg::Done(page, Ok(())));
                        again.request_repaint();
                    };
                    let n = s.number;
                    self.change(ctx, move || restore::start_once(n, stays));
                }
            }
        }
    }

    /// Runs one change through the account helper (with the administrator question), then reloads the page.
    fn acct_action(&mut self, ctx: &egui::Context, args: Vec<String>, stdin: Option<String>, ok: String) {
        self.acct_busy = true;
        self.acct_msg = None;
        let (tx, ctx2) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let r = users::manage(&a, stdin.as_deref(), &ok);
            let _ = tx.send(Msg::AccountDone(r));
            ctx2.request_repaint();
        });
    }

    /// Every account on this computer, to choose one; then adding one.
    fn accounts_section(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        ctx: &egui::Context,
        me: &str,
        all: &[users::Account],
        selected: &str,
    ) {
        let mut pick: Option<String> = None;
        let mut open_form = false;
        ui::group(ui, pal, Some("Accounts"), |ui| {
            // yours first, then the others in the order the system has them
            let mut order: Vec<&users::Account> = all.iter().filter(|a| a.login == me).collect();
            order.extend(all.iter().filter(|a| a.login != me));
            for (i, a) in order.iter().enumerate() {
                if account_row(ui, pal, i == 0, a, a.login == me, a.login == selected) {
                    pick = Some(a.login.clone());
                }
            }
            ui::row(
                ui,
                pal,
                order.is_empty(),
                "Add an account",
                Some("Administrators can change the system. Standard users can't."),
                |ui| {
                    if ui.button(if self.acct_form.open { "Cancel" } else { "Add account…" }).clicked() {
                        open_form = true;
                    }
                },
            );
            if self.acct_form.open {
                ui.add_space(6.0);
                ui.label(RichText::new("Full name").color(pal.dim));
                let r =
                    ui.add(egui::TextEdit::singleline(&mut self.acct_form.full).desired_width(f32::INFINITY)).accessible_name("Full name");
                if r.changed() && !self.acct_form.login_touched {
                    self.acct_form.login = users::suggest_login(&self.acct_form.full);
                }
                ui.add_space(4.0);
                ui.label(RichText::new("User name (lowercase letters, numbers, -, and _)").color(pal.dim));
                let login = ui.add(egui::TextEdit::singleline(&mut self.acct_form.login).desired_width(f32::INFINITY));
                if login.accessible_name("User name").changed() {
                    self.acct_form.login_touched = true;
                }
                let bad_login = !self.acct_form.login.is_empty() && !users::valid_login(&self.acct_form.login);
                let taken = all.iter().any(|a| a.login == self.acct_form.login);
                if bad_login {
                    ui.label(RichText::new("Use lowercase letters, numbers, -, and _, starting with a letter.").small().color(pal.red));
                } else if taken {
                    ui.label(RichText::new("That user name is already taken.").small().color(pal.red));
                }
                ui.add_space(4.0);
                ui::row(ui, pal, false, "Administrator", Some("Can install software and change the system"), |ui| {
                    ui::switch(ui, pal, &mut self.acct_form.admin);
                });
                ui.label(RichText::new("Password").color(pal.dim));
                yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut self.acct_form.pw).desired_width(f32::INFINITY))
                    .accessible_name("Password");
                let (word, frac) = users::strength(&self.acct_form.pw);
                if !word.is_empty() {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(320.0), 6.0), Sense::hover());
                    ui.painter().rect_filled(rect, 3.0, pal.field);
                    let mut fill = rect;
                    fill.set_width(rect.width() * frac);
                    ui.painter().rect_filled(fill, 3.0, theme::usage_color(pal, 1.0 - frac));
                    ui.label(RichText::new(word).small().color(pal.dim));
                }
                ui.add_space(4.0);
                ui.label(RichText::new("Confirm password").color(pal.dim));
                yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut self.acct_form.pw2).desired_width(f32::INFINITY))
                    .accessible_name("Confirm password");
                if !self.acct_form.pw2.is_empty() && self.acct_form.pw2 != self.acct_form.pw {
                    ui.label(RichText::new("The passwords don't match.").small().color(pal.red));
                }
                ui.label(RichText::new("They can change it after they sign in. It's also their keyring password.").small().color(pal.dim));
                ui.add_space(8.0);
                let f = &self.acct_form;
                let ready = !self.acct_busy && users::valid_login(&f.login) && !taken && f.pw.chars().count() >= 8 && f.pw == f.pw2;
                if ui.add_enabled(ready, egui::Button::new(if self.acct_busy { "Creating…" } else { "Create account" })).clicked() {
                    let (login, full, admin, pw) = (f.login.clone(), f.full.clone(), f.admin, f.pw.clone());
                    self.acct_busy = true;
                    self.acct_msg = None;
                    self.acct_form.pw.clear();
                    self.acct_form.pw2.clear();
                    let (tx, ctx2) = (self.tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let mut args = vec!["add", login.as_str()];
                        if !full.trim().is_empty() {
                            args.push("--full-name");
                            args.push(full.as_str());
                        }
                        if admin {
                            args.push("--admin");
                        }
                        let r = users::manage(&args, Some(&pw), &format!("Account {login} created."));
                        let _ = tx.send(Msg::AccountDone(r));
                        ctx2.request_repaint();
                    });
                }
                ui.add_space(6.0);
            }
        });
        if open_form {
            self.acct_form.open = !self.acct_form.open;
            self.acct_msg = None;
        }
        if let Some(login) = pick {
            self.acct_sel = Some(login);
            self.name_edit = None;
            self.other_pw = (false, String::new(), String::new());
            self.acct_msg = None;
        }
        let _ = ctx;
    }

    fn page_users(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some((me, keyring)) = self.data.account.clone() else { return loading(ui) };
        let all = self.data.accounts.clone().unwrap_or_default();
        let sel_login = self.acct_sel.clone().filter(|l| all.iter().any(|a| &a.login == l)).unwrap_or_else(|| me.login.clone());
        self.accounts_section(ui, pal, ctx, &me.login, &all, &sel_login);
        let sel = all.iter().find(|a| a.login == sel_login).cloned().unwrap_or_else(|| me.clone());
        let mine = sel.login == me.login;
        let title = if sel.full_name.is_empty() { sel.login.clone() } else { sel.full_name.clone() };
        let busy = self.acct_busy;
        let mut actions: Vec<(Vec<String>, Option<String>, String)> = vec![];

        // the account itself
        ui.add_space(8.0);
        let mut edit_name: Option<Option<(String, String)>> = None;
        ui::group(ui, pal, Some(&title), |ui| {
            if let Some((m, ok)) = &self.acct_msg {
                ui.label(RichText::new(m.as_str()).color(if *ok { pal.green } else { pal.red }));
                ui.add_space(4.0);
            }
            if sel.protected {
                ui::row(
                    ui,
                    pal,
                    true,
                    "Managed by the operating system",
                    Some("You can see this account here, but you can't change it"),
                    |_| {},
                );
            }
            let editing = self.name_edit.as_ref().filter(|(l, _)| *l == sel.login).map(|(_, t)| t.clone());
            ui::row(ui, pal, !sel.protected, "Full name", Some(if sel.full_name.is_empty() { "None" } else { &sel.full_name }), |ui| {
                match editing.clone() {
                    Some(mut text) => {
                        if ui.add_enabled(!busy && !text.trim().is_empty(), egui::Button::new("Save")).clicked() {
                            actions.push((
                                vec!["name".into(), sel.login.clone(), text.trim().to_string()],
                                None,
                                format!("{} renamed.", sel.login),
                            ));
                        }
                        if ui.button("Cancel").clicked() {
                            edit_name = Some(None);
                        }
                        if ui.add(egui::TextEdit::singleline(&mut text).desired_width(200.0)).changed() {
                            edit_name = Some(Some((sel.login.clone(), text)));
                        }
                    }
                    None => {
                        if !sel.protected && ui.button("Change…").clicked() {
                            edit_name = Some(Some((sel.login.clone(), sel.full_name.clone())));
                        }
                    }
                }
            });
            ui::row(ui, pal, false, "Account name", Some(&sel.login), |_| {});
            ui::row(ui, pal, false, "Home folder", Some(&sel.home), |_| {});
        });
        if let Some(e) = edit_name {
            self.name_edit = e;
        }

        if mine {
            let mut start = false;
            ui::group(ui, pal, Some("Password"), |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "Login password",
                    Some("Your keyring (saved passwords and keys for your apps) has the same password, so they change together"),
                    |ui| {
                        if ui.button(if self.pw_open { "Cancel" } else { "Change…" }).clicked() {
                            self.pw_open = !self.pw_open;
                            self.pw_msg = None;
                        }
                    },
                );
                if self.pw_open {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Current password").color(pal.dim));
                    yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut self.pw_cur).desired_width(f32::INFINITY))
                        .accessible_name("Current password");
                    ui.add_space(4.0);
                    ui.label(RichText::new("New password").color(pal.dim));
                    yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut self.pw_new).desired_width(f32::INFINITY))
                        .accessible_name("New password");
                    let (word, frac) = users::strength(&self.pw_new);
                    if !word.is_empty() {
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(320.0), 6.0), Sense::hover());
                        ui.painter().rect_filled(rect, 3.0, pal.field);
                        let mut fill = rect;
                        fill.set_width(rect.width() * frac);
                        ui.painter().rect_filled(fill, 3.0, theme::usage_color(pal, 1.0 - frac));
                        ui.label(RichText::new(word).small().color(pal.dim));
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("Confirm new password").color(pal.dim));
                    yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut self.pw_confirm).desired_width(f32::INFINITY))
                        .accessible_name("Confirm new password");
                    ui.add_space(8.0);
                    let mismatch = !self.pw_confirm.is_empty() && self.pw_confirm != self.pw_new;
                    if mismatch {
                        ui.label(RichText::new("The new passwords don't match.").color(pal.red));
                    }
                    let ready = !self.pw_busy
                        && !self.pw_cur.is_empty()
                        && self.pw_new.chars().count() >= 8
                        && self.pw_new == self.pw_confirm
                        && self.pw_new != self.pw_cur;
                    if ui.add_enabled(ready, egui::Button::new(if self.pw_busy { "Changing…" } else { "Change password" })).clicked() {
                        start = true;
                    }
                    if self.pw_new == self.pw_cur && !self.pw_new.is_empty() {
                        ui.label(RichText::new("The new password must be different from the current one.").small().color(pal.dim));
                    }
                    ui.add_space(6.0);
                }
                if let Some((m, ok)) = &self.pw_msg {
                    ui.label(RichText::new(m.as_str()).color(if *ok { pal.green } else { pal.red }));
                    ui.add_space(6.0);
                }
            });
            if start {
                self.pw_busy = true;
                self.pw_msg = None;
                let (cur, new) = (std::mem::take(&mut self.pw_cur), std::mem::take(&mut self.pw_new));
                self.pw_confirm.clear();
                let (tx, ctx2) = (self.tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let r = users::change_password(&cur, &new);
                    let _ = tx.send(Msg::Password(r));
                    ctx2.request_repaint();
                });
            }
            // the keyring's state is yggdrasil-keyring-sync's: without its answer (not installed) there is no Keyring group
            let known = match keyring.as_str() {
                "unlocked" => Some(("Unlocked", "Saved passwords and keys are available to your apps", false)),
                "locked" => Some(("Locked", "It's still locked with a previous password. Choose Fix to update it.", true)),
                "noservice" => Some(("Not running", "The keyring service isn't running", false)),
                "nokeyring" => Some(("None yet", "It's created the next time you sign in", false)),
                _ => None,
            };
            if let Some((state, hint, fixable)) = known {
                ui.add_space(8.0);
                ui::group(ui, pal, Some("Keyring"), |ui| {
                    ui::row(ui, pal, true, state, Some(hint), |ui| {
                        if fixable && ui.button("Fix…").clicked() {
                            sys::spawn("yggdrasil-keyring-sync", &[]);
                        }
                    });
                });
            }
        } else if !sel.protected {
            // someone else's password: set a new one (an administrator may; their keyring keeps the old one)
            let mut set_pw: Option<String> = None;
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Password"), |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "Set a new password",
                    Some(
                        "Use this if they forgot theirs. Their keyring keeps the old password and asks for it once the next time they \
                         sign in.",
                    ),
                    |ui| {
                        if ui.button(if self.other_pw.0 { "Cancel" } else { "Set…" }).clicked() {
                            self.other_pw = (!self.other_pw.0, String::new(), String::new());
                        }
                    },
                );
                if self.other_pw.0 {
                    ui.add_space(6.0);
                    ui.label(RichText::new("New password").color(pal.dim));
                    yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut self.other_pw.1).desired_width(f32::INFINITY))
                        .accessible_name("New password");
                    ui.add_space(4.0);
                    ui.label(RichText::new("Confirm new password").color(pal.dim));
                    yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut self.other_pw.2).desired_width(f32::INFINITY))
                        .accessible_name("Confirm new password");
                    if !self.other_pw.2.is_empty() && self.other_pw.1 != self.other_pw.2 {
                        ui.label(RichText::new("The passwords don't match.").small().color(pal.red));
                    }
                    ui.add_space(6.0);
                    let ready = !busy && self.other_pw.1.chars().count() >= 8 && self.other_pw.1 == self.other_pw.2;
                    if ui.add_enabled(ready, egui::Button::new("Set password")).clicked() {
                        set_pw = Some(self.other_pw.1.clone());
                    }
                    ui.add_space(6.0);
                }
            });
            if let Some(pw) = set_pw {
                self.other_pw = (false, String::new(), String::new());
                actions.push((vec!["password".into(), sel.login.clone()], Some(pw), format!("New password set for {}.", sel.login)));
            }
        }

        // what the account may do
        if !sel.protected {
            ui.add_space(8.0);
            let groups = self.data.opt_groups.clone();
            ui::group(ui, pal, Some("Access"), |ui| {
                let mut admin = sel.admin;
                let sub = if mine && sel.admin {
                    "You can't remove your own administrator rights, but another administrator can"
                } else {
                    "Can install software and change the system (with sudo)"
                };
                ui::row(ui, pal, true, "Administrator", Some(sub), |ui| {
                    ui.add_enabled_ui(!busy && !(mine && sel.admin), |ui| {
                        if ui::switch(ui, pal, &mut admin).changed() {
                            actions.push((
                                vec!["admin".into(), sel.login.clone(), if admin { "on" } else { "off" }.into()],
                                None,
                                format!("{} is now {}.", sel.login, if admin { "an administrator" } else { "a standard user" }),
                            ));
                        }
                    });
                });
                if sel.admin {
                    let mut asks = !sel.sudo_nopassword;
                    let sub = if asks {
                        "Recommended. Nothing run from this account can change the system without the password."
                    } else {
                        "Off. Anything run from this account can change the system without asking. Only use this on a computer nobody \
                         else uses."
                    };
                    ui::row(ui, pal, false, "Sudo asks for the password", Some(sub), |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui::switch(ui, pal, &mut asks).changed() {
                                actions.push((
                                    vec!["sudo".into(), sel.login.clone(), if asks { "password" } else { "nopassword" }.into()],
                                    None,
                                    format!("sudo {} {} for the password.", if asks { "asks" } else { "no longer asks" }, sel.login),
                                ));
                            }
                        });
                    });
                }
                if !mine {
                    let mut can = sel.can_login;
                    ui::row(
                        ui,
                        pal,
                        false,
                        "Can sign in",
                        if can { None } else { Some("Signing in is turned off. The account and its files are kept.") },
                        |ui| {
                            ui.add_enabled_ui(!busy, |ui| {
                                if ui::switch(ui, pal, &mut can).changed() {
                                    actions.push((
                                        vec!["login".into(), sel.login.clone(), if can { "on" } else { "off" }.into()],
                                        None,
                                        format!("{} {}.", sel.login, if can { "can sign in again" } else { "can no longer sign in" }),
                                    ));
                                }
                            });
                        },
                    );
                }
                for (g, what) in &groups {
                    let mut on = sel.groups.contains(g);
                    ui::row(ui, pal, false, what, Some(&format!("Group {g}. Takes effect at the next sign-in.")), |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui::switch(ui, pal, &mut on).changed() {
                                actions.push((
                                    vec!["group".into(), sel.login.clone(), g.clone(), if on { "on" } else { "off" }.into()],
                                    None,
                                    format!("{} {} {g}.", sel.login, if on { "joined" } else { "left" }),
                                ));
                            }
                        });
                    });
                }
            });
        }

        if !mine && !sel.protected {
            ui.add_space(8.0);
            ui::group(ui, pal, None, |ui| {
                ui::row(
                    ui,
                    pal,
                    true,
                    "Remove this account",
                    Some("They won't be able to sign in anymore. You choose whether to delete their files too."),
                    |ui| {
                        if ui.add_enabled(!busy, egui::Button::new("Remove…")).clicked() {
                            self.acct_remove = Some((sel.login.clone(), false));
                        }
                    },
                );
            });
        }
        for (args, stdin, ok) in actions {
            self.acct_action(ctx, args, stdin, ok);
        }
        if let Some((login, delete_home)) = self.acct_remove.clone() {
            let mut answer = None;
            let mut home = delete_home;
            let escaped = ui::dialog(format!("Remove {login}?")).width(380.0).show(ctx, |ui| {
                ui.label("They won't be able to sign in anymore. You can't undo this.");
                ui.add_space(6.0);
                ui::tick(ui, pal, &mut home, "Also delete their files (home folder)");
                ui.label(
                    RichText::new(if home {
                        "Their documents, pictures, and settings will be deleted."
                    } else {
                        "Their files stay on the disk, in /home, until you delete them."
                    })
                    .small()
                    .color(if home { pal.text } else { pal.dim }),
                );
                let yes = smallwin::dangerous(if home { "Remove and delete files" } else { "Remove account" }, true);
                answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), yes]);
            });
            self.acct_remove = (answer.is_none() && !escaped).then(|| (login.clone(), home));
            if answer == Some(true) {
                self.acct_busy = true;
                let (tx, ctx2) = (self.tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let mut args = vec!["remove", login.as_str()];
                    if home {
                        args.push("--delete-home");
                    }
                    let r = users::manage(&args, None, &format!("{login} was removed."));
                    let _ = tx.send(Msg::AccountDone(r));
                    ctx2.request_repaint();
                });
            }
        }
        // your own fingerprints, and fingerprint for sudo (off until you turn it on)
        if mine {
            if let Some(fp) = self.data.fingerprint.clone() {
                ui.add_space(8.0);
                let busy = self.fp_busy.load(std::sync::atomic::Ordering::Relaxed);
                if let Some(a) = laptop_ui::fingerprint_group(ui, pal, &fp, busy) {
                    let flag = self.fp_busy.clone();
                    if a == laptop_ui::Action::Enroll {
                        flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    self.change(ctx, move || {
                        let r = a.run();
                        flag.store(false, std::sync::atomic::Ordering::Relaxed);
                        r
                    });
                }
            }
        }
    }

    /// The private microphone's switch, a card of its own (Security, and Peripherals > Microphone). Read when the page opens;
    /// switching runs `heimdall-private-mic on|off` and reads the page again. On Security (`pack`) the card also has the privacy
    /// pack's switches (privpack.rs), one per part.
    pub(crate) fn private_mic_group(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context, pack: bool) {
        let Some(state) = self.data.private_mic else { return };
        // without Heimdall's program there is no private microphone row; on Peripherals > Microphone that was the whole card
        let mic = privmic::shown(state);
        if !mic && !pack {
            return;
        }
        let mut want: Option<bool> = None;
        let mut want_sarina: Option<bool> = None;
        let mut want_disguise: Option<bool> = None;
        let mut want_preset: Option<privmic::Preset> = None;
        let mut pack_change: Option<PackChange> = None;
        let sarina = privmic::sarina_row(state);
        let disguise = privmic::disguise_row(state);
        ui::group(ui, pal, Some("Privacy"), |ui| {
            if mic {
                ui::row(ui, pal, true, "Private microphone", Some(privmic::ABOUT), |ui| match (privmic::note(state), state) {
                    (None, Some(m)) => {
                        let mut on = m.enforce;
                        if ui::switch(ui, pal, &mut on).changed() {
                            want = Some(on);
                        }
                    }
                    (note, _) => {
                        ui.label(RichText::new(note.unwrap_or_default()).color(pal.dim));
                    }
                });
            }
            // LykanOS only (privmic::sarina_row): never shown on Labyrinth OS, where Sarina records the private one too
            if let (true, Some(m)) = (sarina, state) {
                ui::row(ui, pal, false, privmic::SARINA_TITLE, Some(privmic::SARINA_ABOUT), |ui| {
                    let mut on = m.sarina_raw;
                    if ui::switch(ui, pal, &mut on).changed() {
                        want_sarina = Some(on);
                    }
                });
            }
            // "Disguise my voice" (Heimdall's VOICE_DISGUISE.md): a switch, and the preset while it is on
            if let (true, Some(Some((on_now, preset)))) = (disguise, state.map(|m| m.disguise)) {
                ui::row(ui, pal, false, privmic::DISGUISE_TITLE, Some(privmic::DISGUISE_ABOUT), |ui| {
                    let mut on = on_now;
                    if ui::switch(ui, pal, &mut on).changed() {
                        want_disguise = Some(on);
                    }
                });
                if on_now {
                    ui::row(ui, pal, false, privmic::DISGUISE_PRESET_TITLE, None, |ui| {
                        if let Some(i) = ui::segmented(ui, pal, &privmic::Preset::LABELS, preset.index()) {
                            want_preset = privmic::Preset::ALL.get(i).copied();
                        }
                    });
                }
            }
            if pack {
                pack_change = self.privacy_pack_rows(ui, pal, !mic);
            }
        });
        match pack_change {
            Some(PackChange::Pref(key, on)) => {
                if let Some(p) = self.data.privacy_pack.as_mut() {
                    match key {
                        yggdrasil_ui::privacy_prefs::DOWNLOADS_GUARD => p.guard_on = on,
                        yggdrasil_ui::privacy_prefs::FOLDERS_GUARD => p.folders_on = on,
                        yggdrasil_ui::privacy_prefs::REMOVE_HIDDEN_INFO => p.strip_on = on,
                        _ => p.lookalike_on = on,
                    }
                }
                self.change(ctx, move || privpack::set_pref(key, on));
            }
            Some(PackChange::Viewers(on)) => {
                if let Some(Some(v)) = self.data.privacy_pack.as_mut().map(|p| p.viewers.as_mut()) {
                    v.on = on;
                }
                self.change(ctx, move || privpack::set_viewers(on));
            }
            None => {}
        }
        if let Some(on) = want_sarina {
            if let Some(Some(m)) = self.data.private_mic.as_mut() {
                m.sarina_raw = on;
            }
            self.change(ctx, move || privmic::set_sarina_raw(on));
        }
        if let Some(on) = want_disguise {
            if let Some(Some(privmic::Mic { disguise: Some(d), .. })) = self.data.private_mic.as_mut() {
                d.0 = on;
            }
            self.change(ctx, move || privmic::set_disguise(on));
        }
        if let Some(p) = want_preset {
            if let Some(Some(privmic::Mic { disguise: Some(d), .. })) = self.data.private_mic.as_mut() {
                *d = (true, p);
            }
            self.change(ctx, move || privmic::set_disguise_preset(p));
        }
        if let Some(w) = state.and_then(privmic::warning) {
            ui::footnote(ui, pal, w);
        }
        if let Some(on) = want {
            // shown at once; the page reads the real state again when the change is done
            if let Some(Some(m)) = self.data.private_mic.as_mut() {
                m.enforce = on;
            }
            self.change(ctx, move || privmic::set(on));
        }
    }

    /// The privacy pack's rows inside the Privacy card (privpack.rs), one per part that is installed (`first`: they open the
    /// card); what was switched, if anything.
    fn privacy_pack_rows(&self, ui: &mut egui::Ui, pal: &Palette, first: bool) -> Option<PackChange> {
        use yggdrasil_ui::privacy_prefs as prefs;
        let Some(p) = self.data.privacy_pack else {
            ui::row(ui, pal, first, privpack::GUARD_TITLE, Some(privpack::GUARD_ABOUT), |ui| {
                ui.label(RichText::new("Loading…").color(pal.dim));
            });
            return None;
        };
        let mut out = None;
        // a part whose program is not installed (Heimdall's guard, its clean copies, the apps' network rules) has no row
        let rows: Vec<PackRow> = [
            (p.guard_installed, (privpack::GUARD_TITLE, privpack::GUARD_ABOUT, None, p.guard_on, Some(prefs::DOWNLOADS_GUARD))),
            (
                p.guard_installed,
                (
                    privpack::FOLDERS_TITLE,
                    privpack::FOLDERS_ABOUT,
                    privpack::folders_note(p.guard_on),
                    p.folders_on,
                    Some(prefs::FOLDERS_GUARD),
                ),
            ),
            (p.strip_installed, (privpack::STRIP_TITLE, privpack::STRIP_ABOUT, None, p.strip_on, Some(prefs::REMOVE_HIDDEN_INFO))),
            (p.viewers.is_some(), (privpack::VIEWERS_TITLE, privpack::VIEWERS_ABOUT, None, p.viewers.is_some_and(|v| v.on), None)),
            (true, (privpack::LOOKALIKE_TITLE, privpack::LOOKALIKE_ABOUT, None, p.lookalike_on, Some(prefs::LOOKALIKE_WARNINGS))),
        ]
        .into_iter()
        .filter_map(|(there, row)| there.then_some(row))
        .collect();
        for (i, (title, about, note, state, key)) in rows.into_iter().enumerate() {
            ui::row(ui, pal, first && i == 0, title, Some(about), |ui| match note {
                Some(n) => {
                    ui.label(RichText::new(n).color(pal.dim));
                }
                None => {
                    let mut on = state;
                    if ui::switch(ui, pal, &mut on).changed() {
                        out = Some(match key {
                            Some(k) => PackChange::Pref(k, on),
                            None => PackChange::Viewers(on),
                        });
                    }
                }
            });
        }
        out
    }

    fn page_firewall(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(on) = self.data.firewall else { return loading(ui) };
        let mut v = on;
        let mut toggled = false;
        ui::group(ui, pal, None, |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Firewall",
                Some("Blocks incoming connections. Apps you use can still connect to other computers."),
                |ui| {
                    toggled = ui::switch(ui, pal, &mut v).changed();
                },
            );
        });
        if toggled {
            let arg = if v { "enable" } else { "disable" };
            self.change(ctx, move || sys::act("pkexec", &["ufw", arg]));
        }
    }

    fn page_time(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(t) = self.data.time.clone() else { return loading(ui) };
        let mut ntp = t.ntp;
        let mut ntp_changed = false;
        let was = yggdrasil_conf::PanelConf::load();
        let mut clock = was;
        let mut clock_changed = false;
        let mut zone: Option<String> = None;
        let mut autozone = t.autozone;
        let mut autozone_changed = false;
        let mut weather = false;
        // in Windows' order: the time zone (automatically, or chosen), then the time
        ui::group(ui, pal, None, |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Set time zone automatically",
                Some("Checked every few hours, but not while a VPN is on. Your IP address is sent to beaconDB, and your approximate location to Open-Meteo."),
                |ui| {
                    autozone_changed = ui::switch(ui, pal, &mut autozone).changed();
                },
            );
            let picker = self.zone_picker.get_or_insert_with(|| yggdrasil_tzpicker::Picker::new(t.catalog.clone()));
            let current = picker.catalog().label(&t.timezone);
            let detail = if t.autozone {
                "Set automatically. To choose it on the map, turn that off."
            } else {
                "Click your area on the map or search the list. Daylight saving time is applied automatically."
            };
            ui::row(ui, pal, false, "Time zone", Some(detail), |ui| {
                ui.label(egui::RichText::new(&current).color(pal.dim));
            });
            ui.add_space(6.0);
            let opts = yggdrasil_tzpicker::Options { enabled: !t.autozone, clock_24h: clock.clock_24h, list_height: 300.0 };
            zone = picker.show(ui, pal, &t.timezone, opts);
            ui.add_space(10.0);
            ui::row(ui, pal, false, "Set time automatically", Some("From time servers on the internet"), |ui| {
                ntp_changed = ui::switch(ui, pal, &mut ntp).changed();
            });
            ui::row(ui, pal, false, "24-hour clock", Some("In the top bar and the calendar. Turn this off to show AM and PM."), |ui| {
                clock_changed = ui::switch(ui, pal, &mut clock.clock_24h).changed();
            });
            if let Some(w) = &t.weather {
                let short = w.short();
                weather = ui::nav_row(ui, pal, false, "Weather", Some("Has its own setting for using your computer's location"), |ui| {
                    ui.label(egui::RichText::new(&short).color(pal.dim));
                });
            }
        });
        if weather {
            self.open_page(Page::Weather, ctx);
        }
        if autozone_changed {
            // on: the timer is enabled and the first check runs now; off: nothing is asked any more
            self.change(ctx, move || {
                if autozone {
                    sys::act("systemctl", &["--user", "enable", "--now", "yggdrasil-autozone.timer"])?;
                    sys::act("systemctl", &["--user", "start", "yggdrasil-autozone.service"])
                } else {
                    sys::act("systemctl", &["--user", "disable", "--now", "yggdrasil-autozone.timer"])
                }
            });
        }
        if ntp_changed {
            let arg = if ntp { "true" } else { "false" };
            self.change(ctx, move || sys::act("timedatectl", &["set-ntp", arg]));
        }
        if let Some(z) = zone {
            // shown at once; the page is read again once timedatectl has answered (no password: an administrator at this
            // computer may set the time zone, data/50-yggdrasil-timezone.rules)
            if let Some(t) = self.data.time.as_mut() {
                t.timezone = z.clone();
            }
            self.change(ctx, move || sys::act("timedatectl", &["set-timezone", &z]));
        }
        if clock_changed {
            self.change(ctx, move || clock.save(&was));
        }
    }

    fn page_apps_software(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(apps) = self.data.apps.clone() else { return loading(ui) };
        if apps.is_empty() {
            return;
        }
        let Some(cmd) = yggdrasil_conf::integrations::first("packages").and_then(|i| i.command("component")) else { return };
        let os = yggdrasil_conf::integrations::first("packages")
            .and_then(|i| i.get("name").map(str::to_string))
            .unwrap_or_else(|| "The system".into());
        let run = |op: &str, id: &str| {
            let mut args: Vec<String> = vec!["-e".into()];
            args.extend(cmd.iter().cloned());
            args.extend([op.to_string(), id.to_string()]);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            sys::spawn("ghostty", &args);
        };
        ui::group(ui, pal, Some(&format!("{os}'s optional software")), |ui| {
            for (i, c) in apps.iter().enumerate() {
                let sub: String =
                    c.description.chars().take(110).collect::<String>() + if c.description.chars().count() > 110 { "…" } else { "" };
                ui::row(ui, pal, i == 0, &c.name, Some(&sub), |ui| {
                    // Installing shows its progress (and asks for the password) in a terminal.
                    if c.installed {
                        if ui::quiet(ui, pal, "Remove").clicked() {
                            run("remove", &c.id);
                        }
                    } else if ui::action(ui, pal, "Install").clicked() {
                        run("install", &c.id);
                    }
                });
            }
        });
    }
}

/// One account in the Users list: a round initial, the name, and what kind of account it is. True when clicked.
fn account_row(ui: &mut egui::Ui, pal: &Palette, first: bool, a: &users::Account, me: bool, selected: bool) -> bool {
    if !first {
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.left()..=r.right(), r.top(), egui::Stroke::new(1.0, pal.border));
    }
    let name = if a.full_name.is_empty() { a.login.clone() } else { a.full_name.clone() };
    let mut kind = vec![a.login.clone(), if a.admin { "Administrator".into() } else { "Standard user".into() }];
    if a.protected {
        kind.push("managed by the system".into());
    } else if !a.can_login {
        kind.push("can't sign in".into());
    }
    const LEFT: f32 = 54.0;
    let lay = |text: String, size: f32, color| {
        let room = ui.available_width() - LEFT - 6.0;
        ui.painter().layout(text, egui::FontId::proportional(size), color, room)
    };
    let title = lay(if me { format!("{name}  (you)") } else { name.clone() }, 14.0, pal.text);
    let about = lay(kind.join(" · "), 12.0, pal.dim);
    // the middle of the name to the middle of the line under it: more for more lines, or higher ones
    let apart = ((title.size().y + about.size().y) / 2.0 + 2.0).max(19.0);
    let height = ((title.size().y + about.size().y) / 2.0 + apart + 14.0).max(52.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if selected {
        p.rect_filled(rect.shrink2(vec2(0.0, 3.0)), 8.0, pal.select);
    } else if resp.hovered() {
        p.rect_filled(rect.shrink2(vec2(0.0, 3.0)), 8.0, pal.hover);
    }
    let c = egui::pos2(rect.left() + 26.0, rect.center().y);
    let disc = if a.protected { pal.dim } else { pal.accent };
    p.circle_filled(c, 17.0, disc);
    let initials = yggdrasil_conf::people::initials(&a.full_name, &a.login).unwrap_or_default();
    p.text(c, egui::Align2::CENTER_CENTER, initials, egui::FontId::proportional(15.0), pal.on(disc));
    let middle = rect.center().y + 0.5;
    p.galley(egui::pos2(rect.left() + LEFT, middle - (apart + title.size().y) / 2.0), title, pal.text);
    p.galley(egui::pos2(rect.left() + LEFT, middle + (apart - about.size().y) / 2.0), about, pal.dim);
    // drawn, not laid out: to screen readers a button named after the account (selected while its page shows), what kind of
    // account it is the description
    let who = if a.full_name.is_empty() { a.login.as_str() } else { a.full_name.as_str() };
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, if me { format!("{who} (you)") } else { who.to_string() })
    });
    resp.ctx.accesskit_node_builder(resp.id, |node| node.set_description(kind.join(", ")));
    resp.clicked()
}

/// The other tools that freeze the screen and take something from it: the words in a part of it (packages/lock's shot.rs, which
/// offers Agora's Text recognition while that is not installed) and a size (packages/colorpicker's Screen Ruler).
fn screen_tools(ui: &mut egui::Ui, pal: &Palette) {
    let tools = [
        (
            "Text from the screen",
            "Win + Shift + T. Select an area or click a window to copy the text in it",
            "Copy text",
            "yggdrasil-shot",
            "--text",
        ),
        (
            "Screen ruler",
            "Win + Ctrl + Shift + M. Measures width and height in pixels. Click to copy the size.",
            "Measure",
            "yggdrasil-colorpicker",
            "--ruler",
        ),
    ];
    let mut there = tools.into_iter().filter(|t| tools_ui::installed(t.3)).peekable();
    if there.peek().is_none() {
        return;
    }
    ui::group(ui, pal, Some("Screen tools"), |ui| {
        for (i, (title, what, button, program, way)) in there.enumerate() {
            ui::row(ui, pal, i == 0, title, Some(what), |ui| {
                if ui::quiet(ui, pal, button).clicked() {
                    sys::spawn(program, &[way]);
                }
            });
        }
    });
}

/// Color Picker (packages/colorpicker, Win + Shift + C): the format a pick is copied in, and the last picks, each copied again by a
/// click. The format is `color_format` in ~/.config/yggdrasil/tools.conf; the history ~/.local/state/yggdrasil/colors.txt.
fn color_picker_section(ui: &mut egui::Ui, pal: &Palette) {
    use colorpicker::Format;
    let installed = std::path::Path::new("/usr/bin/yggdrasil-colorpicker").exists();
    let mut format = colorpicker::chosen_format();
    ui::group(ui, pal, Some("Color Picker"), |ui| {
        ui::row(
            ui,
            pal,
            true,
            "Color picker",
            Some("Win + Shift + C. Freezes the screen and shows a magnifier. Click to copy a color."),
            |ui| {
                if installed && ui::quiet(ui, pal, "Choose a color").clicked() {
                    sys::spawn("yggdrasil-colorpicker", &[]);
                }
            },
        );
        ui::row(ui, pal, false, "Copy as", Some(&format.text((0x7c, 0x54, 0xd6))), |ui| {
            egui::ComboBox::from_id_salt("color-format").selected_text(format.label()).show_ui(ui, |ui| {
                for f in Format::ALL {
                    if ui.selectable_value(&mut format, f, f.label()).changed() {
                        let _ = colorpicker::save_format(f);
                    }
                }
            });
        });
        let history = colorpicker::load_history();
        ui::row(ui, pal, false, "Recent colors", Some(if history.is_empty() { "None yet" } else { "Click one to copy it again" }), |_| {});
        if !history.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for c in history {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::click());
                    // a button to screen readers, named by the colour in the format chosen (what a click copies)
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format.text(c)));
                    ui.painter().rect_filled(rect, CornerRadius::same(6), egui::Color32::from_rgb(c.0, c.1, c.2));
                    if resp.hovered() {
                        ui.painter().rect_stroke(rect, CornerRadius::same(6), egui::Stroke::new(2.0, pal.text), egui::StrokeKind::Outside);
                    }
                    let tip = Format::ALL.iter().map(|f| f.text(c)).collect::<Vec<_>>().join("\n");
                    if resp.on_hover_text(tip).clicked() {
                        ui.ctx().copy_text(format.text(c));
                    }
                }
            });
        }
    });
}

impl App {
    /// Peripherals: the way to Mouse and Keyboard, and those two pages.
    fn page_peripherals(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        if let (peripherals::Sub::Main, Some(m)) = (self.peri.sub, self.media) {
            return self.page_media(ui, pal, ctx, m);
        }
        match self.peri.sub {
            peripherals::Sub::Main => {
                self.peri.main_page(ui, pal);
                self.media_rows(ui, pal);
            }
            peripherals::Sub::Mouse => self.peri.mouse_page(ui, pal, ctx),
            peripherals::Sub::Lighting => self.peri.lighting_page(ui, pal, ctx),
            peripherals::Sub::Keyboard => self.page_keyboard(ui, pal, ctx),
        }
    }

    /// Peripherals > Keyboard: typing, the layout and lights (peripherals.rs), then the shortcut list and spelling (their own
    /// pages) and the tool that lives on a key.
    fn page_keyboard(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        if self.key_sub != KeySub::Main {
            // the header above (nav.rs) shows where this is and goes back: Download more languages to Spelling and
            // languages, the others to Keyboard
            match self.key_sub {
                // Yggdrasil's session: as the compositor has them right now
                KeySub::Shortcuts if sys::session() => self.shortcuts.page(ui, pal),
                KeySub::Shortcuts => page_shortcuts(ui, pal),
                KeySub::SpellDownload => self.page_spell_download(ui, pal, ctx),
                _ => self.page_spelling(ui, pal, ctx),
            }
            return;
        }
        self.peri.keyboard_page(ui, pal, ctx);
        ui::group(ui, pal, Some("Keys and languages"), |ui| {
            if ui::nav_row(
                ui,
                pal,
                true,
                "Shortcuts",
                Some("See and change every key combination, or add your own. Press Win + / to see them all."),
                |_| {},
            ) {
                self.key_sub = KeySub::Shortcuts;
            }
            if ui::nav_row(
                ui,
                pal,
                false,
                "Spelling and languages",
                Some("Choose the languages you type in, download more, and edit your own words, shared by every app"),
                |_| {},
            ) {
                self.key_sub = KeySub::Spelling;
                self.spell.reload();
            }
        });
        // the tool that lives on a shortcut key (Find my mouse is on the Mouse page)
        color_picker_section(ui, pal);
        screen_tools(ui, pal);
        self.peri.tool_rows(ui, pal);
    }
}

/// The shortcuts of a session that is not Yggdrasil's.
fn page_shortcuts(ui: &mut egui::Ui, pal: &Palette) {
    let groups: [(&str, &[(&str, &str)]); 3] = [
        (
            "Everywhere",
            &[
                ("Win", "Launcher"),
                ("Win + E", "Minos"),
                ("Win + R", "Run"),
                ("Win + I", "Settings"),
                ("Win + L", "Lock"),
                ("Win + V", "Clipboard history"),
                ("Win + Shift + S", "Screenshot of a region"),
                ("Win + Shift + T", "Copy text from the screen"),
                ("Ctrl + Shift + Esc", "Task manager"),
                ("Win + Ctrl + Shift + W", "Remove the current desktop"),
                ("Win + Return", "Terminal"),
                ("F12", "Drop-down terminal"),
                ("Win + F", "Full screen"),
                ("Win + Shift + Alt + ← / →", "Move window to the other screen"),
                ("Alt + Tab", "Switch windows"),
            ],
        ),
        (
            "Everyday screen",
            &[
                ("Win + ← / →", "Snap left / right"),
                ("Win + ↑ / ↓", "Maximize / restore"),
                ("Win + Shift + ← / →", "Move window to the other screen"),
                ("Win + 1…9", "Open dock app 1–9"),
                ("Win + W", "Overview"),
                ("Win + Space", "Show dock and top bar over a full-screen app"),
                ("Win + − / =", "Zoom out / in"),
            ],
        ),
        (
            "Tiling screen",
            &[
                ("Win + arrows", "Move focus"),
                ("Win + Shift + arrows", "Swap tiles"),
                ("Win + 1…9", "Switch workspace"),
                ("Win + Shift + 1…9", "Send window to workspace"),
                ("Win + W", "Close window"),
                ("Win + Space", "Launcher"),
                ("Win + T", "Float or tile the window"),
                ("Win + − / =", "Shrink / grow the tile"),
            ],
        ),
    ];
    for (title, rows) in groups {
        ui::group(ui, pal, Some(title), |ui| {
            for (i, (keys, what)) in rows.iter().enumerate() {
                ui::row(ui, pal, i == 0, what, None, |ui| {
                    egui::Frame::new().fill(pal.hover).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(8, 3)).show(
                        ui,
                        |ui| {
                            ui.label(RichText::new(*keys).monospace());
                        },
                    );
                });
            }
        });
    }
}

/// "10 devices · 2 new" or why there is no list.
fn lan_summary(l: &devices::List, now: i64) -> String {
    match l.status.as_str() {
        "not_trusted" => return "Only on networks you trust".into(),
        "router_changed" => return "Not listed: the router changed".into(),
        "unavailable" => return format!("Couldn't reach {}", l.monitor),
        "waiting" => return "The first scan starts in a few minutes".into(),
        "not_home" => return "Only on your home network".into(),
        "looking" => return "Listening…".into(),
        "look_failed" => return "Couldn't listen".into(),
        "offline" => return "Not connected".into(),
        "looked" if l.asked.is_empty() => return format!("{} found just now", l.devices.len()),
        "looked" => return format!("{} found just now · {} asked about your computer", l.devices.len(), l.asked.len()),
        _ => {}
    }
    let here = l.devices.iter().filter(|d| security::parse_time(&d.last_seen).is_some_and(|t| l.last_scan - t < 60)).count();
    let fresh = l
        .devices
        .iter()
        .filter(|d| security::parse_time(&d.first_seen).is_some_and(|t| now - t < 86_400 && t - first_scan(l) > 60))
        .count();
    let mut s = format!("{here} connected");
    if fresh > 0 {
        s += &format!(" · {fresh} new today");
    }
    s
}

/// The line under the device list that says why there is no list, or what a look did.
fn lan_note(l: &devices::List) -> Option<String> {
    match l.status.as_str() {
        "not_trusted" => Some("Devices are listed only on networks you trust (your home network). Other networks aren't scanned because they aren't yours.".into()),
        "not_home" => Some(format!(
            "Devices are listed only on your home network, so this network isn't scanned. To list them here, make this your home network: run sudo heimdall-wifi-guard trust --home while you're connected to it, or for a wired network, use \"{}\" on its page.",
            wifitrust::WIRED_HOME_TITLE
        )),
        "router_changed" => Some("This network's router isn't the one it had when you trusted the network, so devices weren't scanned. If you changed the router, trust the network again.".into()),
        "unavailable" => Some(format!("Couldn't get a device list from {}. It isn't running, or it's too old to keep one.", l.monitor)),
        "waiting" => Some(format!("The first scan starts within a few minutes of {} starting.", l.monitor)),
        "looked" => Some(look_note(l)),
        "offline" => Some("You're not connected to this network now, so no devices were found.".into()),
        "look_failed" => Some(format!("Couldn't listen for devices: {}", l.error)),
        _ => None,
    }
}

/// What a look did and did not do, for its page.
fn look_note(l: &devices::List) -> String {
    let heard = match l.mdns.as_str() {
        "listened" => format!("Listened for {} seconds and sent nothing", l.listened),
        "not_member" => "Listened and sent nothing. Your computer isn't receiving device announcements on this network, so only devices it has communicated with are listed (joining in would announce it).".to_string(),
        _ => "Nothing was sent. Another app is using the port for device announcements, so only devices your computer has communicated with are listed.".to_string(),
    };
    format!("{heard}. You won't see devices that don't announce themselves, or any devices on a network that keeps them apart (most public Wi-Fi does). These results aren't kept after you leave this network's page.")
}

/// When the list began: the earliest first sighting (devices found by the first look are not "new").
fn first_scan(l: &devices::List) -> i64 {
    l.devices.iter().filter_map(|d| security::parse_time(&d.first_seen)).min().unwrap_or(0)
}

const SIZES: winsize::Sizes = winsize::Sizes { usual: [1060.0, 720.0], least: [560.0, 400.0] };

fn main() -> eframe::Result {
    // first, before any thread: SIGTERM, SIGINT and SIGHUP close the window (quit.rs)
    let signals = quit::install().map_err(|e| eprintln!("yggdrasil-settings: the end signals: {e}")).ok();
    // Power > Graphics card's pop-out: the same panel in a window (and process) of its own
    if let Some(kind) = readout::Kind::from_args() {
        return readout::window_main(kind, signals);
    }
    // one Settings at a time: an open one takes this page and comes to the front
    if single::hand_over(&std::env::args().nth(1).unwrap_or_default()) {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: SIZES
            .open(egui::ViewportBuilder::default())
            .with_title("Settings")
            .with_app_id("yggdrasil-settings")
            // Draws its own title bar like Minos (yggdrasil-ui chrome).
            .with_decorations(false),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        "Settings",
        options,
        Box::new(|cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            if let Some(s) = signals {
                quit::close_on_signals(&cc.egui_ctx, s, single::stop);
            }
            Ok(Box::new(App::new(&cc.egui_ctx)))
        }),
    )
}

/// A time of day (minutes into it) shown as HH:MM: typed, or dragged in steps of 15 minutes.
fn time_field(ui: &mut egui::Ui, t: &mut u32) {
    let mut v = *t as f64;
    let r = ui.add(
        egui::DragValue::new(&mut v)
            .range(0.0..=1439.0)
            .speed(0.5)
            .custom_formatter(|v, _| nightlight::fmt_time(v as u32))
            .custom_parser(|s| nightlight::parse_time(s.trim()).map(f64::from)),
    );
    if r.changed() {
        *t = if r.dragged() { ((v / 15.0).round() * 15.0).min(1425.0) as u32 } else { v as u32 };
    }
}

/// A bar painted from `from` K to `to` K, as a fade goes.
fn ramp_bar(ui: &mut egui::Ui, pal: &Palette, from: u32, to: u32) {
    let (rect, _) = ui.allocate_exact_size(vec2(200.0, 10.0), Sense::hover());
    let slices = 64;
    let w = rect.width() / slices as f32;
    for k in 0..slices {
        let (r, g, b) = nightlight::kelvin_rgb(nightlight::kelvin_between(from, to, k as f32 / (slices - 1) as f32));
        let x = rect.left() + w * k as f32;
        ui.painter().rect_filled(
            egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(x + w + 0.5, rect.bottom())),
            0.0,
            egui::Color32::from_rgb(r, g, b),
        );
    }
    ui.painter().rect_stroke(rect, CornerRadius::same(2), egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Outside);
}

/// Quiet hours and muted apps (yggdrasil_conf::notifyrules): read and saved here, read by the panel at each notification.
fn notify_rules(ui: &mut egui::Ui, pal: &Palette) {
    use yggdrasil_conf::notifyrules::{parse_time, seen_apps, show_time, NotifyRules};
    let mut rules = NotifyRules::load();
    let before = rules.clone();
    let id = egui::Id::unique("notify-quiet-times");
    let (mut from, mut to) =
        ui.data_mut(|d| d.get_temp::<(String, String)>(id)).unwrap_or_else(|| (show_time(rules.quiet_from), show_time(rules.quiet_to)));
    ui.add_space(8.0);
    ui::group(ui, pal, Some("Quiet hours"), |ui| {
        ui::row(
            ui,
            pal,
            true,
            "Quiet hours",
            Some("Hides pop-ups between these times every day, like Do not disturb. Critical alerts and questions still show, and everything is kept."),
            |ui| {
                ui::switch(ui, pal, &mut rules.quiet);
            },
        );
        if rules.quiet {
            ui::row(ui, pal, false, "From and to", Some("Use 24-hour times, such as 22:00 to 07:00. It can go past midnight."), |ui| {
                let r2 = ui::field(ui, pal, &mut to, "07:00", 60.0, false).accessible_name("To");
                ui.label("to");
                let r1 = ui::field(ui, pal, &mut from, "22:00", 60.0, false).accessible_name("From");
                if r1.lost_focus() || r2.lost_focus() {
                    if let (Some(f), Some(t)) = (parse_time(&from), parse_time(&to)) {
                        (rules.quiet_from, rules.quiet_to) = (f, t);
                    }
                }
            });
        }
    });
    ui.data_mut(|d| d.insert_temp(id, (from, to)));
    let apps = seen_apps();
    ui.add_space(8.0);
    ui::group(ui, pal, Some("Pop-ups by app"), |ui| {
        if apps.is_empty() {
            ui::row(ui, pal, true, "No app has sent a notification yet", Some("Apps appear here after their first one"), |_| {});
        }
        for (n, (key, name)) in apps.iter().enumerate() {
            let mut on = !rules.muted.contains(key);
            ui::row(
                ui,
                pal,
                n == 0,
                name,
                Some(if on { "Shows pop-ups" } else { "Muted. Only kept in the Notification Center, but critical alerts still show." }),
                |ui| {
                    if ui::switch(ui, pal, &mut on).changed() {
                        if on {
                            rules.muted.remove(key);
                        } else {
                            rules.muted.insert(key.clone());
                        }
                    }
                },
            );
        }
    });
    if rules != before {
        let _ = rules.save(&before);
    }
}
