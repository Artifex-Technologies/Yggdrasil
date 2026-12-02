//! The login screen in cage with three made-up screens (wlroots' headless outputs, side by side): the sign-in is on the main
//! display only and every other screen is plain black. Without a choice the main display is the top-left screen; with one (a
//! system copy naming HEADLESS-2) it is the middle one; a copy that cannot be trusted is ignored.
//!
//! With the test build (`--features test-auth`, its own target folder, as CI builds it) also the power buttons (YGG-34): drawn
//! bottom right on the main display only, Tab reaching them, a press asking once and the second press reaching the stand-in
//! for logind (YGGDRASIL_GREETER_TEST_POWER: a file, never the real power-off), the accent circle with initials for an
//! account without a picture, and the login screen's copy of the accessibility settings (YGGDRASIL_GREETER_ACCESSIBILITY:
//! 150 percent and high contrast drawn; the same copy writable by others ignored).
//!
//! Every greeter here has the test's own runtime folder, home folder and no route to the computer's buses (a system and a
//! session bus address that lead nowhere), so it never reaches logind, the desktop or its accessibility bus.
//! Needs cage, grim and a font; it skips without them unless YGGDRASIL_TEST_CAGE_REQUIRED is set (CI's headless job).
//! YGGDRASIL_TEST_SHOTS=DIR keeps the pictures there.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SCREENS: usize = 3;

fn have(tool: &str) -> bool {
    Command::new("sh").args(["-c", &format!("command -v {tool}")]).stdout(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// A picture from grim as PPM (P6): width, height and RGB bytes.
fn ppm(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut fields = vec![];
    let mut i = 0;
    while fields.len() < 4 {
        while bytes.get(i)?.is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while !bytes.get(i)?.is_ascii_whitespace() {
            i += 1;
        }
        fields.push(std::str::from_utf8(&bytes[start..i]).ok()?.to_string());
    }
    let (w, h): (usize, usize) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
    let data = bytes.get(i + 1..i + 1 + w * h * 3)?.to_vec();
    (fields[0] == "P6").then_some((w, h, data))
}

/// How many pixels of each screen (equal widths, side by side) are not black.
fn lit_per_screen(w: usize, h: usize, rgb: &[u8]) -> Vec<usize> {
    let sw = w / SCREENS;
    (0..SCREENS)
        .map(|s| (0..h).flat_map(|y| (s * sw..(s + 1) * sw).map(move |x| (y * w + x) * 3)).filter(|&p| rgb[p..p + 3] != [0, 0, 0]).count())
        .collect()
}

/// The greeter in cage on three headless screens, with the test's own folders; stopped when dropped.
struct Greeter {
    cage: Child,
    runtime: PathBuf,
    name: String,
}

impl Greeter {
    /// `display` is its system copy of the main display; `env` more variables for it.
    fn start(tmp: &Path, name: &str, display: &Path, env: &[(&str, &str)]) -> Greeter {
        let runtime = tmp.join(format!("run-{name}"));
        let home = tmp.join(format!("home-{name}"));
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::create_dir_all(home.join(".config/yggdrasil")).unwrap();
        Command::new("chmod").args(["700"]).arg(&runtime).status().unwrap();
        // a made-up accent, to find the picture of an account without one
        std::fs::write(home.join(".config/yggdrasil/appearance.conf"), "accent = 40,160,120\n").unwrap();
        let conf = tmp.join("greeter.conf");
        std::fs::write(&conf, "design = split\n").unwrap();
        let nowhere = format!("unix:path={}", tmp.join("no-bus").display());
        let mut cmd = Command::new("cage");
        cmd.args(["--", env!("CARGO_BIN_EXE_yggdrasil-greeter")])
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env_remove("AT_SPI_BUS_ADDRESS")
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("DBUS_SYSTEM_BUS_ADDRESS", &nowhere)
            .env("DBUS_SESSION_BUS_ADDRESS", &nowhere)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_HEADLESS_OUTPUTS", SCREENS.to_string())
            .env("WLR_RENDERER", "pixman")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("GREETER_CONF", &conf)
            .env("YGGDRASIL_GREETER_USERS", "example")
            .env("YGGDRASIL_GREETER_DISPLAY", display)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        Greeter { cage: cmd.spawn().expect("cage"), runtime, name: name.to_string() }
    }

    /// A picture of all the screens (width, height, RGB), once grim can take one.
    fn shot(&self) -> Option<(usize, usize, Vec<u8>)> {
        let out = Command::new("grim")
            .args(["-t", "ppm", "-"])
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("WAYLAND_DISPLAY", "wayland-0")
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let p = ppm(&out.stdout)?;
        assert_eq!(p.0 % SCREENS, 0, "{SCREENS} screens of one width side by side: {}x{}", p.0, p.1);
        Some(p)
    }

    /// Waits (at most 30 s) until the sign-in is drawn and `more` holds for the picture; the last picture.
    fn wait_for(&self, more: impl Fn(&(usize, usize, Vec<u8>)) -> bool) -> (usize, usize, Vec<u8>) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut last = (0, 0, vec![]);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(500));
            let Some(p) = self.shot() else { continue };
            // drawn: one screen has the sign-in (the clock changes nothing in which screens are lit)
            let lit = lit_per_screen(p.0, p.1, &p.2);
            let done = lit.iter().any(|&n| n > p.0 * p.1 / SCREENS / 10) && more(&p);
            last = p;
            if done {
                break;
            }
        }
        if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
            let _ = Command::new("grim")
                .arg(PathBuf::from(dir).join(format!("greeter-{}.png", self.name)))
                .env("XDG_RUNTIME_DIR", &self.runtime)
                .env("WAYLAND_DISPLAY", "wayland-0")
                .status();
        }
        last
    }
}

impl Drop for Greeter {
    fn drop(&mut self) {
        let _ = self.cage.kill();
        let _ = self.cage.wait();
    }
}

/// Runs the greeter in cage with `display` as its system copy until the sign-in is drawn; the screens' lit pixel counts.
fn run(tmp: &Path, name: &str, display: &Path) -> Vec<usize> {
    let g = Greeter::start(tmp, name, display, &[]);
    let (w, h, rgb) = g.wait_for(|_| true);
    if w == 0 {
        return vec![];
    }
    lit_per_screen(w, h, &rgb)
}

fn tools() -> bool {
    if !(have("cage") && have("grim") && have("fc-match")) {
        assert!(std::env::var_os("YGGDRASIL_TEST_CAGE_REQUIRED").is_none(), "cage, grim and fontconfig are required");
        eprintln!("skipped: cage, grim or fontconfig missing");
        return false;
    }
    true
}

#[test]
fn the_sign_in_is_on_the_main_display_and_the_others_are_black() {
    if !tools() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("ygg-greeter-screens-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let only = |lit: &[usize], main: usize| lit.iter().enumerate().all(|(i, &n)| if i == main { n > 0 } else { n == 0 });

    // no choice anywhere: the top-left screen
    let lit = run(&tmp, "no-choice", &tmp.join("missing.conf"));
    assert!(only(&lit, 0), "lit pixels per screen: {lit:?}");

    // the latest sign-in chose the middle screen
    let chosen = tmp.join("display.conf");
    std::fs::write(&chosen, "# made-up\nmain_make = \nmain_model = \nmain_connector = HEADLESS-2\n").unwrap();
    Command::new("chmod").args(["644"]).arg(&chosen).status().unwrap();
    let lit = run(&tmp, "chosen-middle", &chosen);
    assert!(only(&lit, 1), "lit pixels per screen: {lit:?}");

    // a copy anyone may write is not trusted: the top-left screen again
    Command::new("chmod").args(["666"]).arg(&chosen).status().unwrap();
    let lit = run(&tmp, "untrusted", &chosen);
    assert!(only(&lit, 0), "lit pixels per screen: {lit:?}");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The pixel at (x, y) of a picture.
#[cfg(feature = "test-auth")]
fn at((w, _, rgb): &(usize, usize, Vec<u8>), x: usize, y: usize) -> (u8, u8, u8) {
    let p = (y * w + x) * 3;
    (rgb[p], rgb[p + 1], rgb[p + 2])
}

#[cfg(feature = "test-auth")]
#[test]
fn the_power_buttons_and_the_picture_of_an_account_without_one_are_on_the_main_display() {
    if !tools() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("ygg-greeter-power-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    // the middle screen is main
    let chosen = tmp.join("display.conf");
    std::fs::write(&chosen, "main_connector = HEADLESS-2\n").unwrap();
    Command::new("chmod").args(["644"]).arg(&chosen).status().unwrap();
    let log = tmp.join("power.log");
    let log_s = log.to_str().unwrap();
    // where the Split design puts things on a screen `sw` x `h` (design.rs: the panel and the picture)
    let picture = |sw: usize, h: usize| ((sw as f32 - (sw as f32 * 0.34).clamp(420.0, 560.0)).round() as usize + 98, h / 2 - 130);
    // the bottom right corner of the main (middle) screen, 560 x 100
    let corner = |p: &(usize, usize, Vec<u8>)| -> Vec<u8> {
        let (w, h, rgb) = (p.0, p.1, &p.2);
        let sw = w / SCREENS;
        let mut out = vec![];
        for y in h - 100..h {
            out.extend_from_slice(&rgb[(y * w + 2 * sw - 560) * 3..(y * w + 2 * sw) * 3]);
        }
        out
    };

    // the stand-in offers nothing: no buttons (the corner as it is without them)
    let g = Greeter::start(&tmp, "no-power", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s), ("YGGDRASIL_GREETER_TEST_CAN", "")]);
    let bare = g.wait_for(|_| true);
    drop(g);
    assert!(bare.0 > 0, "the login screen was drawn");

    // all three offered: the buttons bottom right on the main display, nothing on the others; the initials in the accent
    let g = Greeter::start(&tmp, "power", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s)]);
    let shown = g.wait_for(|p| corner(p) != corner(&bare));
    drop(g);
    let lit = lit_per_screen(shown.0, shown.1, &shown.2);
    assert!(lit[0] == 0 && lit[1] > 0 && lit[2] == 0, "lit pixels per screen: {lit:?}");
    let differ = corner(&shown).chunks(3).zip(corner(&bare).chunks(3)).filter(|(a, b)| a != b).count();
    assert!(differ > 2000, "the buttons are drawn in the main display's corner ({differ} pixels differ)");
    let sw = shown.0 / SCREENS;
    let (cx, cy) = picture(sw, shown.1);
    assert_eq!(at(&shown, sw + cx - 34, cy), (40, 160, 120), "the accent circle of an account without a picture");
    assert!((cx - 12..cx + 12).any(|x| at(&shown, sw + x, cy) == (255, 255, 255)), "its initial");

    // Tab, Tab, Tab reaches Shut down; Enter asks (the button turns to the accent with its question) and does nothing yet
    let g = Greeter::start(&tmp, "ask", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s), ("YGGDRASIL_GREETER_TEST_KEYS", "\t\t\t\n")]);
    let green =
        |p: &(usize, usize, Vec<u8>)| corner(p).chunks(3).filter(|c| c[1] > 120 && c[1] as u16 > c[0] as u16 + 60 && c[1] > c[2]).count();
    let asked = g.wait_for(|p| green(p) > 1500);
    assert!(green(&asked) > 1500, "the question is drawn on the button in the accent ({} pixels)", green(&asked));
    std::thread::sleep(Duration::from_secs(2));
    drop(g);
    assert!(!log.exists(), "one press only asks: {:?}", std::fs::read_to_string(&log));

    // the second Enter answers: the stand-in for logind is asked to power off, once
    let g =
        Greeter::start(&tmp, "answer", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s), ("YGGDRASIL_GREETER_TEST_KEYS", "\t\t\t\n\n")]);
    g.wait_for(|_| std::fs::read_to_string(&log).is_ok_and(|s| !s.is_empty()));
    std::thread::sleep(Duration::from_secs(1));
    drop(g);
    assert_eq!(std::fs::read_to_string(&log).unwrap_or_default(), "poweroff\n");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The on-screen keyboard (YGG-32): a click on its button beside the field draws the keyboard along the bottom of the main
/// display, and nowhere else.
#[cfg(feature = "test-auth")]
#[test]
fn the_on_screen_keyboard_shows_on_the_main_display() {
    if !tools() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("ygg-greeter-osk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let chosen = tmp.join("display.conf");
    std::fs::write(&chosen, "main_connector = HEADLESS-2\n").unwrap();
    Command::new("chmod").args(["644"]).arg(&chosen).status().unwrap();
    let log = tmp.join("power.log");
    let log_s = log.to_str().unwrap();
    // the bottom 200 rows of the middle (main) screen's middle half, where the keyboard goes
    let bottom = |p: &(usize, usize, Vec<u8>)| -> Vec<u8> {
        let (w, h, rgb) = (p.0, p.1, &p.2);
        let sw = w / SCREENS;
        let mut out = vec![];
        for y in h - 200..h {
            out.extend_from_slice(&rgb[(y * w + sw + sw / 4) * 3..(y * w + sw + 3 * sw / 4) * 3]);
        }
        out
    };
    let g = Greeter::start(&tmp, "osk-hidden", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s)]);
    let bare = g.wait_for(|_| true);
    drop(g);
    assert!(bare.0 > 0, "the login screen was drawn");
    let g = Greeter::start(&tmp, "osk", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s), ("YGGDRASIL_GREETER_TEST_KEYS", "\u{f}")]);
    let differ = |p: &(usize, usize, Vec<u8>)| bottom(p).chunks(3).zip(bottom(&bare).chunks(3)).filter(|(a, b)| a != b).count();
    let shown = g.wait_for(|p| differ(p) > 20_000);
    drop(g);
    assert!(differ(&shown) > 20_000, "the keyboard is drawn along the bottom ({} pixels differ)", differ(&shown));
    let lit = lit_per_screen(shown.0, shown.1, &shown.2);
    assert!(lit[0] == 0 && lit[1] > 0 && lit[2] == 0, "on the main display only: lit pixels per screen {lit:?}");
    assert!(!log.exists(), "no power button was pressed");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(feature = "test-auth")]
#[test]
fn the_login_screens_copy_of_the_accessibility_settings_is_read() {
    if !tools() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("ygg-greeter-access-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let chosen = tmp.join("display.conf");
    std::fs::write(&chosen, "main_connector = HEADLESS-2\n").unwrap();
    Command::new("chmod").args(["644"]).arg(&chosen).status().unwrap();
    // what Settings has the helper write: 150 percent, high contrast (the test build reads it from here, owned by the test)
    let copy = tmp.join("accessibility.conf");
    std::fs::write(&copy, "# made-up\ntext_scale = 150\nhigh_contrast = yes\n").unwrap();
    Command::new("chmod").args(["644"]).arg(&copy).status().unwrap();
    let copy_s = copy.to_str().unwrap();
    // the main (middle) screen's top left corner, 190 x 190
    let all_black = |p: &(usize, usize, Vec<u8>)| {
        let sw = p.0 / SCREENS;
        (10..200).all(|y| (sw + 10..sw + 200).all(|x| at(p, x, y) == (0, 0, 0)))
    };

    let g = Greeter::start(&tmp, "high-contrast", &chosen, &[("YGGDRASIL_GREETER_ACCESSIBILITY", copy_s)]);
    let shown = g.wait_for(|p| all_black(p));
    drop(g);
    let lit = lit_per_screen(shown.0, shown.1, &shown.2);
    assert!(lit[0] == 0 && lit[1] > 0 && lit[2] == 0, "lit pixels per screen: {lit:?}");
    assert!(all_black(&shown), "high contrast: no wallpaper, black");
    // 1.5 times: Split's panel 1.5 times as wide, the picture 1.5 times as big and higher; its circle in the accent made
    // readable on black, the initial in black on it
    let (sw, h) = (shown.0 / SCREENS, shown.1);
    let t = 1.5f32;
    let px = (sw as f32 - (sw as f32 * 0.34 * t).clamp(420.0 * t, 560.0 * t)).round() as usize;
    let (cx, cy, r) = (sw + px + (98.0 * t) as usize, h / 2 - (130.0 * t) as usize, (42.0 * t) as usize);
    let inside = [at(&shown, cx - r * 5 / 6, cy), at(&shown, cx, cy - r * 5 / 6)];
    assert_eq!(inside[0], inside[1], "one colour in the circle: {inside:?}");
    let (red, green, blue) = inside[0];
    assert!(green > 150 && green > red && green > blue, "the made-up green accent, made brighter: {inside:?}");
    assert!((cx - 20..cx + 20).any(|x| at(&shown, x, cy) == (0, 0, 0)), "the initial in black");

    // a copy others may change is not read: the usual look
    Command::new("chmod").args(["666"]).arg(&copy).status().unwrap();
    let g = Greeter::start(&tmp, "untrusted-copy", &chosen, &[("YGGDRASIL_GREETER_ACCESSIBILITY", copy_s)]);
    let usual = g.wait_for(|_| true);
    drop(g);
    assert!(usual.0 > 0 && !all_black(&usual), "the copy was not trusted, so not used");
    let _ = std::fs::remove_dir_all(&tmp);
}
