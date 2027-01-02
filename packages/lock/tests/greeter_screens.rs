//! The login screen in cage with three made-up screens (wlroots' headless outputs, side by side): the sign-in is on the main
//! display only and every other screen is plain black. Without a choice the main display is the top-left screen; with one (a
//! system copy naming HEADLESS-2) it is the middle one; a copy that cannot be trusted is ignored. And the name that it shows.
//!
//! With the test build (`--features test-auth`, its own target folder, as CI builds it) also the power buttons (YGG-34): drawn
//! bottom right on the main display only, Tab reaching them, a press asking once and the second press reaching the stand-in
//! for logind (YGGDRASIL_GREETER_TEST_POWER: a file, never the real power-off), the accent circle with initials for an
//! account without a picture, and the login screen's copy of the accessibility settings (YGGDRASIL_GREETER_ACCESSIBILITY:
//! 150 percent and high contrast drawn; the same copy writable by others ignored), and by touch (YGG-92): two made-up
//! sessions and two made-up accounts, no drop-down before a finger touches the screen, the drop-downs top left after the
//! first touch, and taps that open the lists and pick the other session and the other account before a sign-in that a
//! stand-in for greetd (a socket of the test's own, GREETD_SOCK) records: the account and the session it was asked to start.
//! And what stands in the way of a restart (YGG-558): an update that holds the computer on, the note of one that left something
//! to repair, a logind that does not answer, nothing at all; what is shown for each, and what a second press does.
//!
//! Every greeter here has the test's own runtime folder, home folder and no route to the computer's buses (a system and a
//! session bus address that lead nowhere), so it never reaches logind, the desktop or its accessibility bus. The `busctl` it
//! finds first is the test's own, and so are the note and the progress of an update (YGGDRASIL_HOLD_NOTE and _PROGRESS).
//! Needs cage, grim and a font; it skips without them unless YGGDRASIL_TEST_CAGE_REQUIRED is set (CI's headless job).
//! YGGDRASIL_TEST_SHOTS=DIR keeps the pictures there.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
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

/// The login screen's own `busctl`, first in its PATH: it writes down that it was asked, and by which process, and prints the list
/// of logind's inhibitors that the test wrote (`holds`), or hangs while there is a file `slow`.
const BUSCTL: &str = "#!/bin/sh\necho $$ >> 'DIR/asked'\n[ -e 'DIR/slow' ] && exec sleep 60\nexec cat 'DIR/holds'\n";
const NOTHING_HOLDS: &str = "a(ssssuu) 0\n";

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
        let bin = tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("busctl"), BUSCTL.replace("DIR", tmp.to_str().unwrap())).unwrap();
        std::fs::set_permissions(bin.join("busctl"), std::fs::Permissions::from_mode(0o755)).unwrap();
        if !tmp.join("holds").exists() {
            std::fs::write(tmp.join("holds"), NOTHING_HOLDS).unwrap();
        }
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
            .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
            .env("YGGDRASIL_HOLD_NOTE", tmp.join("note.json"))
            .env("YGGDRASIL_HOLD_PROGRESS", tmp.join("state.json"))
            .env("YGGDRASIL_GREETER_TEST_GATE", tmp.join("gate"))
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
            // drawn: one screen has the sign-in (the clock changes nothing in which screens are lit; in high contrast only letters
            // and outlines are)
            let lit = lit_per_screen(p.0, p.1, &p.2);
            let done = lit.iter().any(|&n| n > p.0 * p.1 / SCREENS / 100) && more(&p);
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
        // asked first: a cage that is killed leaves its X server's lock file in /tmp
        // SAFETY: only sends a signal, to a child that has not been waited for
        unsafe { libc::kill(self.cage.id() as i32, libc::SIGTERM) };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < end && matches!(self.cage.try_wait(), Ok(None)) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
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

/// The programs needed are there: then it is this test's turn, for as long as it keeps what it gets. (Several login screens at the
/// same time slow a small computer down so much that a wait can run out.)
fn tools() -> Option<MutexGuard<'static, ()>> {
    static TURN: Mutex<()> = Mutex::new(());
    if !(have("cage") && have("grim") && have("fc-match")) {
        assert!(std::env::var_os("YGGDRASIL_TEST_CAGE_REQUIRED").is_none(), "cage, grim and fontconfig are required");
        eprintln!("skipped: cage, grim or fontconfig missing");
        return None;
    }
    Some(TURN.lock().unwrap_or_else(PoisonError::into_inner))
}

#[test]
fn the_sign_in_is_on_the_main_display_and_the_others_are_black() {
    let Some(_turn) = tools() else { return };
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

/// The name under the picture is the full one (YGG-862), and the account's where there is none that the font can write.
#[test]
fn the_login_screen_names_the_person() {
    let Some(_turn) = tools() else { return };
    let tmp = std::env::temp_dir().join(format!("ygg-greeter-name-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    // the name's row on the first screen, where the Split design writes it (design.rs)
    let row = |name: &str, users: &str| -> Vec<u8> {
        let g = Greeter::start(&tmp, name, &tmp.join("none"), &[("YGGDRASIL_GREETER_USERS", users)]);
        let (w, h, rgb) = g.wait_for(|_| true);
        let sw = w / SCREENS;
        let left = sw - (sw as f32 * 0.34).clamp(420.0, 560.0) as usize + 50;
        (h / 2 - 34..h / 2 - 2).flat_map(|y| rgb[(y * w + left) * 3..(y * w + sw - 10) * 3].to_vec()).collect()
    };
    let account = row("account", "example");
    assert!(account.iter().any(|v| *v > 200), "the name is there");
    assert!(row("full", "example:Wilhelmina Montgomery") != account, "the full name, not the account's");
    assert!(row("same", "wilhelmina:example") == account, "the full name alone");
    // (a letter that no font has)
    assert!(row("odd", "example:\u{f8ff0}") == account, "the account's name for one that can't be written");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(feature = "test-auth")]
#[test]
fn the_power_buttons_and_the_picture_of_an_account_without_one_are_on_the_main_display() {
    let Some(_turn) = tools() else { return };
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
    let [r, g, b] = yggdrasil_conf::contrast::text_on([40, 160, 120]);
    assert!((cx - 12..cx + 12).any(|x| at(&shown, sw + x, cy) == (r, g, b)), "its initial");

    // Tab, Tab, Tab reaches Shut down; Enter asks (the button turns to the accent with its question) and does nothing yet
    let g = Greeter::start(&tmp, "ask", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s), ("YGGDRASIL_GREETER_TEST_KEYS", "\t\t\t\n")]);
    let green =
        |p: &(usize, usize, Vec<u8>)| corner(p).chunks(3).filter(|c| c[1] > 120 && c[1] as u16 > c[0] as u16 + 60 && c[1] > c[2]).count();
    let asked = g.wait_for(|p| green(p) > 1500);
    assert!(green(&asked) > 1500, "the question is drawn on the button in the accent ({} pixels)", green(&asked));
    std::thread::sleep(Duration::from_secs(2));
    drop(g);
    assert!(!log.exists(), "one press only asks: {:?}", std::fs::read_to_string(&log));

    // the second Enter, once the question is there, answers: the stand-in for logind is asked to power off, once
    let keys = "\t\t\t\n\u{17}\n";
    let g = Greeter::start(&tmp, "answer", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s), ("YGGDRASIL_GREETER_TEST_KEYS", keys)]);
    g.wait_for(|p| green(p) > 1500);
    std::fs::write(tmp.join("gate"), "").unwrap();
    g.wait_for(|_| std::fs::read_to_string(&log).is_ok_and(|s| !s.is_empty()));
    std::thread::sleep(Duration::from_secs(1));
    drop(g);
    assert_eq!(std::fs::read_to_string(&log).unwrap_or_default(), "poweroff\n");
    std::fs::remove_file(&log).unwrap();

    // the on-screen keyboard (YGG-32): a click on its button beside the field (Ctrl+O in the test's keys clicks it where it was
    // drawn) draws the keyboard along the bottom of the main display, and nowhere else; no power button is pressed.
    let bottom = |p: &(usize, usize, Vec<u8>)| -> Vec<u8> {
        let (w, h, rgb) = (p.0, p.1, &p.2);
        let sw = w / SCREENS;
        let mut out = vec![];
        for y in h - 200..h {
            out.extend_from_slice(&rgb[(y * w + sw + sw / 4) * 3..(y * w + sw + 3 * sw / 4) * 3]);
        }
        out
    };
    let g = Greeter::start(&tmp, "osk", &chosen, &[("YGGDRASIL_GREETER_TEST_POWER", log_s), ("YGGDRASIL_GREETER_TEST_KEYS", "\u{f}")]);
    let differ = |p: &(usize, usize, Vec<u8>)| bottom(p).chunks(3).zip(bottom(&bare).chunks(3)).filter(|(a, b)| a != b).count();
    let keyboard = g.wait_for(|p| differ(p) > 20_000);
    drop(g);
    assert!(differ(&keyboard) > 20_000, "the keyboard is drawn along the bottom ({} pixels differ)", differ(&keyboard));
    let lit = lit_per_screen(keyboard.0, keyboard.1, &keyboard.2);
    assert!(lit[0] == 0 && lit[1] > 0 && lit[2] == 0, "on the main display only: lit pixels per screen {lit:?}");
    assert!(!log.exists(), "no power button was pressed");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(feature = "test-auth")]
#[test]
fn the_login_screens_copy_of_the_accessibility_settings_is_read_and_a_finger_picks_the_session_and_the_account() {
    let Some(_turn) = tools() else { return };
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

    // a copy others may change is not read: the usual look. (Here two made-up sessions and accounts as well, for the touch
    // part below: no finger yet, so no drop-down.)
    Command::new("chmod").args(["666"]).arg(&copy).status().unwrap();
    let sessions = tmp.join("wayland-sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("a-first.desktop"), "[Desktop Entry]\nName=First\nExec=start-first\nDesktopNames=First\n").unwrap();
    std::fs::write(sessions.join("b-second.desktop"), "[Desktop Entry]\nName=Second\nExec=start-second %U\nDesktopNames=Second\n").unwrap();
    let two =
        [("YGGDRASIL_GREETER_SESSIONS", sessions.to_str().unwrap()), ("YGGDRASIL_GREETER_USERS", "example:Example User,demo:Second User")];
    let g = Greeter::start(&tmp, "untrusted-copy", &chosen, &[&two[..], &[("YGGDRASIL_GREETER_ACCESSIBILITY", copy_s)]].concat());
    let usual = g.wait_for(|_| true);
    drop(g);
    assert!(usual.0 > 0 && !all_black(&usual), "the copy was not trusted, so not used");

    // by touch (YGG-92): the first touch (Ctrl+T in the test's keys: a finger on the empty top left corner) shows the
    // drop-downs in the main display's top left corner, on that screen only
    let top_left = |p: &(usize, usize, Vec<u8>)| {
        let sw = p.0 / SCREENS;
        (20..90).flat_map(|y| (sw + 20..sw + 520).map(move |x| (x, y))).filter(|&(x, y)| at(p, x, y) != at(&usual, x, y)).count()
    };
    let g = Greeter::start(&tmp, "touched", &chosen, &[&two[..], &[("YGGDRASIL_GREETER_TEST_KEYS", "\u{14}")]].concat());
    let touched = g.wait_for(|p| top_left(p) > 1500);
    drop(g);
    assert!(top_left(&touched) > 1500, "the drop-downs are drawn top left ({} pixels differ)", top_left(&touched));
    let lit = lit_per_screen(touched.0, touched.1, &touched.2);
    assert!(lit[0] == 0 && lit[1] > 0 && lit[2] == 0, "on the main display only: lit pixels per screen {lit:?}");

    // a tap on the session drop-down opens its list, a tap on the other session picks it; the same for the account; then a
    // password and Enter: the stand-in for greetd is asked for the account and the session picked by the taps
    let sock = tmp.join("greetd.sock");
    let greetd = stand_in_greetd(&sock);
    let keys = [("YGGDRASIL_GREETER_TEST_KEYS", "\u{14}\u{10}\u{e}\u{15}\u{e}x\n"), ("GREETD_SOCK", sock.to_str().unwrap())];
    let g = Greeter::start(&tmp, "picked-by-touch", &chosen, &[&two[..], &keys[..]].concat());
    let got = greetd.join().unwrap();
    drop(g);
    assert_eq!(got.len(), 3, "a sign-in and a session started: {got:?}");
    assert_eq!(
        (got[0]["type"].as_str(), got[0]["username"].as_str()),
        (Some("create_session"), Some("demo")),
        "the account tapped, by its own name"
    );
    assert_eq!(got[2]["type"].as_str(), Some("start_session"));
    assert_eq!(got[2]["cmd"], serde_json::json!(["start-second"]), "the session tapped: {got:?}");
    assert!(got[2]["env"].as_array().is_some_and(|e| e.iter().any(|v| v == "XDG_CURRENT_DESKTOP=Second")), "{got:?}");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// logind's list while programs are updated, and what the operating system says of an update that left something to repair
/// (docs/CONTRACTS.md).
#[cfg(feature = "test-auth")]
const HELD: &str = "a(ssssuu) 1 \"shutdown:sleep:handle-lid-switch\" \"Software update\" \"Programs are being installed, updated or removed.\" \"block\" 0 4711\n";
#[cfg(feature = "test-auth")]
const NOTE: &str = r#"{"command":"run0 labyrinth-package-hold repair","packages":["linux-cachyos"],"text":"The kernel linux-cachyos does not have all of the files to start with. Please do not restart, switch off or hibernate before that is repaired.","title":"This computer may not start again"}"#;
#[cfg(feature = "test-auth")]
const MAY_RESTART: &str = r#"{"command":"run0 labyrinth-package-hold repair","may_restart":true,"packages":["linux-cachyos"],"text":"The update could not finish /boot/initramfs-linux-cachyos-fallback.img. This computer starts by itself without that.","title":"Some start-up files are not finished"}"#;

/// Restart on the login screen (YGG-558) while something stands in the way or nothing does: what the first press shows, what the
/// second one does, and what reached the stand-in for logind. All of it in high contrast: without a wallpaper a picture takes the
/// test build a twentieth of the time, and one case is about the moment in which a letter shows.
#[cfg(feature = "test-auth")]
#[test]
fn a_restart_is_asked_after_what_stands_in_its_way() {
    let Some(_turn) = tools() else { return };
    let tmp = std::env::temp_dir().join(format!("ygg-greeter-hold-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let chosen = tmp.join("display.conf");
    std::fs::write(&chosen, "main_connector = HEADLESS-2\n").unwrap();
    std::fs::set_permissions(&chosen, std::fs::Permissions::from_mode(0o644)).unwrap();
    let look = tmp.join("accessibility.conf");
    std::fs::write(&look, "high_contrast = yes\n").unwrap();
    std::fs::set_permissions(&look, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(tmp.join("state.json"), r#"{"done":61,"packages":290,"text":"Updating 61/290"}"#).unwrap();
    let log = tmp.join("power.log");
    let read = |name: &str| std::fs::read_to_string(tmp.join(name)).unwrap_or_default();
    let write = |name: &str, text: Option<&str>| match text {
        Some(t) => std::fs::write(tmp.join(name), t).unwrap(),
        None => drop(std::fs::remove_file(tmp.join(name))),
    };
    // nothing of the case before
    let begin = |holds: Option<&str>, note: Option<&str>| {
        for (name, text) in [("holds", holds.or(Some(NOTHING_HOLDS))), ("slow", holds.is_none().then_some("")), ("note.json", note)] {
            write(name, text);
        }
        for name in ["asked", "gate", "power.log"] {
            write(name, None);
        }
    };
    let start = |name: &str, keys: &str, power: &Path| {
        let power = ("YGGDRASIL_GREETER_TEST_POWER", power.to_str().unwrap());
        // (two accounts: the first touch shows their drop-down, so a tap is known to have come)
        let two = ("YGGDRASIL_GREETER_USERS", "example,demo");
        let look = ("YGGDRASIL_GREETER_ACCESSIBILITY", look.to_str().unwrap());
        Greeter::start(&tmp, name, &chosen, &[power, two, look, ("YGGDRASIL_GREETER_TEST_KEYS", keys)])
    };
    // on the main (middle) screen: how many pixels between two of its columns and below a row are in a colour
    type Shot = (usize, usize, Vec<u8>);
    let count = |p: &Shot, from: usize, to: usize, top: usize, colour: &dyn Fn((u8, u8, u8)) -> bool| {
        let sw = p.0 / SCREENS;
        (top..p.1).flat_map(|y| (sw + from..sw + to).map(move |x| (x, y))).filter(|&(x, y)| colour(at(p, x, y))).count()
    };
    // the box is known by its edge, in the left half: nothing else there has that colour
    let (accent, amber) = ((62, 170, 134), (255, 196, 70));
    let boxed = |p: &Shot| [amber, accent].into_iter().find(|&c| count(p, 0, p.0 / SCREENS / 2, 0, &|at| at == c) > 100);
    // a button at the bottom right asks: it is in the accent then
    let asks = |p: &Shot| count(p, p.0 / SCREENS - 560, p.0 / SCREENS, p.1 - 100, &|at| at == accent) > 1500;
    // the line under the field says that something was refused, in the one red there is
    let red = |(r, g, b): (u8, u8, u8)| r > g.saturating_add(20) && r > b.saturating_add(20);
    let line = |p: &Shot| count(p, p.0 / SCREENS / 2, p.0 / SCREENS, 0, &red) > 100;
    let is = |p: &Shot| (boxed(p), asks(p));

    let sleep_held = HELD.replace("shutdown:sleep:handle-lid-switch", "sleep");
    for (name, holds, note, edged, question) in [
        ("hold", Some(HELD), None, Some(accent), false),
        ("hold-and-note", Some(HELD), Some(NOTE), Some(accent), false),
        ("note", Some(NOTHING_HOLDS), Some(NOTE), Some(amber), true),
        ("note-may-restart", Some(NOTHING_HOLDS), Some(MAY_RESTART), None, true),
        // (what holds only sleep holds back no restart)
        ("sleep-hold", Some(&sleep_held), None, None, true),
        ("silent", None, None, None, true),
        ("silent-and-note", None, Some(NOTE), Some(amber), true),
        ("nothing", Some(NOTHING_HOLDS), None, None, true),
    ] {
        begin(holds, note);
        let g = start(name, "\t\t\n\u{17}\n", &log);
        let first = g.wait_for(|p| is(p) == (edged, question));
        assert_eq!(is(&first), (edged, question), "{name}: the box and the question after one press");
        assert_eq!((read("asked").lines().count(), read("power.log").as_str()), (1, ""), "{name}: one look, and nothing done yet");
        // (past the moment in which a second press does not count)
        std::thread::sleep(Duration::from_secs(1));
        write("gate", Some(""));
        if question {
            g.wait_for(|_| !read("power.log").is_empty());
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!((read("power.log").as_str(), read("asked").lines().count()), ("reboot\n", 1), "{name}: the second press");
        } else {
            let again = g.wait_for(|p| read("asked").lines().count() == 2 && is(p) == (edged, question));
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!((read("asked").lines().count(), read("power.log").as_str()), (2, ""), "{name}: it only looks again");
            assert_eq!(is(&again), (edged, question), "{name}: the box is there again");
        }
    }

    // logind says no after all (a file in a folder that is not there): a box says so and why when that is known, else the line does
    for (name, keys, holds, looks, edged) in [
        // a hold that came after the question
        ("refused", "\t\t\n\u{17}\n", HELD, 2, Some(accent)),
        // (what holds only sleep is no reason for this)
        ("refused-and-no-reason", "\t\t\n\u{17}\n", &sleep_held, 2, None),
        // Suspend does not look before it asks
        ("suspend-refused", "\t\n\u{17}\n", &sleep_held, 1, Some(accent)),
    ] {
        begin(Some(NOTHING_HOLDS), None);
        let g = start(name, keys, &tmp.join("none/power.log"));
        let question = g.wait_for(asks);
        assert_eq!(
            (is(&question), line(&question), read("asked").lines().count()),
            ((None, true), false, looks - 1),
            "{name}: the question"
        );
        write("holds", Some(holds));
        std::thread::sleep(Duration::from_secs(1));
        write("gate", Some(""));
        let refused = g.wait_for(|p| boxed(p).is_some() || line(p));
        let said = (is(&refused), line(&refused), read("asked").lines().count());
        assert_eq!(said, ((edged, false), edged.is_none(), looks), "{name}: the answer");
    }

    // a finger on the box of a note may only follow what somebody reads: nothing changes. Beside it, it takes the question back,
    // also on the black of another screen
    let tapped = |g: &Greeter, before: &Shot, then: (Option<(u8, u8, u8)>, bool)| {
        let sw = before.0 / SCREENS;
        let corner =
            |p: &Shot| (20..90).flat_map(|y| (20..300).map(move |x| (sw + x, y))).filter(|&(x, y)| at(p, x, y) != at(before, x, y)).count();
        write("gate", Some(""));
        let after = g.wait_for(|p| corner(p) > 500 && is(p) == then);
        assert!(corner(&after) > 500, "the finger came");
        assert_eq!(is(&after), then, "the box and the question after a tap");
    };
    begin(Some(NOTHING_HOLDS), Some(NOTE));
    let g = start("note-touched", "\t\t\n\u{17}\u{2}\u{17}\u{18}", &log);
    let before = g.wait_for(|p| is(p) == (Some(amber), true));
    tapped(&g, &before, (Some(amber), true));
    tapped(&g, &before, (None, false));
    drop(g);
    // one on the box of a hold, which asks nothing, sends it away
    begin(Some(HELD), None);
    let g = start("hold-touched", "\t\t\n\u{17}\u{2}", &log);
    let before = g.wait_for(|p| is(p) == (Some(accent), false));
    tapped(&g, &before, (None, false));
    assert_eq!((read("asked").lines().count(), read("power.log").as_str()), (1, ""), "no button was pressed");
    drop(g);

    // without an answer the question goes by itself
    begin(Some(NOTHING_HOLDS), None);
    let g = start("unanswered", "\t\t\n", &log);
    g.wait_for(asks);
    let asked = Instant::now();
    let after = g.wait_for(|p| !asks(p));
    assert!(is(&after) == (None, false) && asked.elapsed() > Duration::from_secs(5), "after {:?}", asked.elapsed());
    assert_eq!(read("power.log"), "", "and nothing was done");
    drop(g);

    // typing goes to the field while the look still lasts, and takes back the question that is on its way. The look is known by its
    // process: the letter was drawn during it when it is still there after the picture. (On a slow computer a picture can take
    // longer than a look may last: then once more.)
    let looks = |pid: &str| !pid.is_empty() && std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "sleep");
    let during = (0..5).any(|_| {
        begin(None, None);
        let g = start("typing", "\t\t\na", &log);
        // the one dot in the middle of Split's field, which with the keyboard's button (48 with the gap) is in the middle of the panel
        let typed = |p: &Shot| {
            let (sw, h) = (p.0 / SCREENS, p.1);
            let panel = (sw as f32 * 0.34).clamp(420.0, 560.0);
            at(p, 2 * sw - (panel / 2.0) as usize - 24, h / 2 + 53) == (255, 255, 255)
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !g.shot().is_some_and(|p| typed(&p)) {
            assert!(Instant::now() < deadline, "the letter typed is in the field");
        }
        let during = looks(read("asked").trim());
        std::thread::sleep(Duration::from_secs(3));
        let after = g.shot().unwrap();
        assert!(typed(&after) && !looks(read("asked").trim()), "the look is over");
        assert_eq!((boxed(&after), asks(&after), read("power.log").as_str()), (None, false, ""), "no question comes afterwards");
        during
    });
    assert!(during, "the letter was drawn while the look lasted");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A stand-in for greetd on the socket `sock` (YGG-92): it takes one sign-in with any password and starts nothing; what the
/// greeter sent, once it is done (or after a minute without one).
#[cfg(feature = "test-auth")]
fn stand_in_greetd(sock: &Path) -> std::thread::JoinHandle<Vec<serde_json::Value>> {
    use std::io::{Read, Write};
    let listener = std::os::unix::net::UnixListener::bind(sock).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut got = vec![];
        let mut s = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
                Err(_) => return got,
            }
        };
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let replies = [
            serde_json::json!({"type": "auth_message", "auth_message_type": "secret", "auth_message": "Password: "}),
            serde_json::json!({"type": "success"}),
            serde_json::json!({"type": "success"}),
        ];
        for reply in replies {
            let mut len = [0u8; 4];
            if s.read_exact(&mut len).is_err() {
                break;
            }
            let mut body = vec![0u8; (u32::from_ne_bytes(len) as usize).min(1 << 16)];
            if s.read_exact(&mut body).is_err() {
                break;
            }
            got.push(serde_json::from_slice(&body).unwrap_or_default());
            let out = reply.to_string();
            if s.write_all(&(out.len() as u32).to_ne_bytes()).and_then(|_| s.write_all(out.as_bytes())).is_err() {
                break;
            }
        }
        got
    })
}
