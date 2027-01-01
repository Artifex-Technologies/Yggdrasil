//! Match wallpaper (YGG-614): light or dark, and the accent, that go with the desktop's picture, from what changes to what a person
//! sees. The panel runs the ygg-theme built from this repository, through a stand-in of that name that writes down each call; what
//! ygg-theme and the panel start besides are stand-ins that do nothing.

use super::day::{living, now, ATHENS, NIGHT, NOON};
use super::*;

/// The second in which the sun sets in Athens on 24 October 2026.
const SET: i64 = 1_792_856_144;
const STYLE: &str = "style_from = wallpaper\n";
const ACCENT: &str = "accent_from = wallpaper\n";
/// What the living picture's text file says, and it can be an accent as it is.
const STRONG: &str = "accent = 181,72,60\n";

struct Desk {
    comp: Compositor,
    bus: Bus,
    p: Option<App>,
    path: String,
    /// A person's own computer in small: ygg-theme's arguments, a line for each call.
    calls: PathBuf,
}

impl Desk {
    /// The desktop with these lines in appearance.conf, at `time` in Athens, with the living picture. The panel is not there yet.
    fn new(look: &str, time: i64) -> Option<Desk> {
        let theme = program("YGGDRASIL_TEST_THEME")?;
        program("YGGDRASIL_TEST_PANEL")?;
        let comp = Compositor::start_with(&["--size", "1600x900"], |dir| {
            let conf = dir.join("home/.config/yggdrasil");
            std::fs::write(conf.join("panel.conf"), "reduce_motion = yes\nlayout = windows\n").unwrap();
            std::fs::write(conf.join("dock"), NOTHING_PINNED).unwrap();
            std::fs::write(conf.join("appearance.conf"), look).unwrap();
        });
        let bus = Bus::start(&comp.dir);
        let (bin, calls) = (comp.dir.join("bin"), comp.dir.join("calls"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(&calls, "").unwrap();
        let script = |name: &str, text: &str| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(bin.join(name), format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script("ygg-theme", &format!("echo \"$*\" >> '{}'\nexec '{}' \"$@\"", calls.display(), theme.display()));
        ["gsettings", "hyprctl", "xrdb"].iter().for_each(|name| script(name, "exit 0"));
        let icons = comp.dir.join("icons");
        ["liki-minos-icon", "liki-build"].iter().for_each(|name| script(name, &format!("echo {name} >> '{}'", icons.display())));
        std::os::unix::fs::symlink("/usr/bin/fc-match", bin.join("fc-match")).unwrap();
        let path = bin.display().to_string();
        let picture = living(&comp);
        let text = std::fs::read_to_string(picture.with_extension("txt")).unwrap();
        std::fs::write(picture.with_extension("txt"), text + "accent = #ffc6d6\nstrong = #b5483c\n").unwrap();
        now(&comp, time, ATHENS);
        Some(Desk { comp, bus, p: None, path, calls })
    }

    fn start(mut self) -> Desk {
        let fixture = self.comp.dir.join("fixture.json");
        // (no Wi-Fi, no Bluetooth, no battery: quick settings has Accessibility, Night Light and Dark mode)
        std::fs::write(&fixture, r#"{"volume": [64, false]}"#).unwrap();
        let (time, fixture) = (self.comp.dir.join("time").display().to_string(), fixture.display().to_string());
        let env = [
            ("YGGDRASIL_A11Y", "off"),
            ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
            ("YGGDRASIL_TEST_TIME", &time),
            ("YGGDRASIL_PANEL_FIXTURE", &fixture),
            ("YGG_THEME_KDE", "0"),
            ("PATH", &self.path),
            ("TZ", "XXX-3"),
        ];
        let mut p = App::start(&self.comp, &program("YGGDRASIL_TEST_PANEL").unwrap(), Some(&self.bus), &env);
        wait_for(&self.comp, &mut p, 2 * LONG, "the taskbar", |c| taskbar(c).is_some() && self.bus.has("org.yggdrasil.Panel"));
        self.p = Some(p);
        self
    }

    fn conf(&self) -> PathBuf {
        self.comp.dir.join("home/.config/yggdrasil/appearance.conf")
    }

    fn look(&self) -> String {
        std::fs::read_to_string(self.conf()).unwrap()
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(&self.calls).unwrap().lines().map(String::from).collect()
    }

    /// The programs that made the icons anew since this was last asked.
    fn icons(&self) -> Vec<String> {
        let file = self.comp.dir.join("icons");
        let ran = std::fs::read_to_string(&file).unwrap_or_default().lines().map(String::from).collect();
        let _ = std::fs::remove_file(file);
        ran
    }

    fn set(&self, name: &str, text: &str) {
        let file = self.conf().with_file_name(name);
        std::fs::write(file.with_extension("tmp"), text).unwrap();
        std::fs::rename(file.with_extension("tmp"), file).unwrap();
    }

    /// As Settings does it for a choice by hand.
    fn by_hand(&self, args: &[&str]) {
        let done = Command::new(program("YGGDRASIL_TEST_THEME").unwrap())
            .args(args)
            .env_clear()
            .envs([("HOME", self.comp.dir.join("home").as_os_str()), ("PATH", self.path.as_ref()), ("YGG_THEME_KDE", "0".as_ref())])
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
    }

    /// Waits until appearance.conf has each of `lines` and none of `not`; then for as long as something wrong would take, so that the
    /// panel is done; and it took this many calls since the test began.
    fn becomes(&mut self, what: &str, lines: &[&str], not: &[&str], calls: usize) {
        let right = |look: &str| lines.iter().all(|l| look.contains(l)) && !not.iter().any(|l| look.contains(l));
        let end = Instant::now() + Duration::from_secs(2 * LONG);
        while !right(&self.look()) {
            assert!(
                Instant::now() < end && self.p.as_mut().unwrap().running(),
                "{what}: {}\n{:?}\n{}",
                self.look(),
                self.calls(),
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        self.stays(what, calls);
        assert!(right(&self.look()), "{what}, and then: {}", self.look());
    }

    /// Nothing is started any more, for a while.
    fn stays(&self, what: &str, calls: usize) {
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(self.calls().len(), calls, "{what}: {:?}\n{}", self.calls(), self.look());
    }

    fn log(&self) -> String {
        self.p.as_ref().unwrap().log()
    }

    /// How light the taskbar is, 0 to 255: the middle of what is in its first line of points that has no icon.
    fn taskbar_light(&self) -> u32 {
        let bar = taskbar(&self.comp).unwrap();
        let screen = self.comp.screenshot("HEADLESS-1");
        let y = (bar.at.1 + 3) as usize;
        let mut all: Vec<u32> =
            (0..1600).step_by(10).map(|x| screen.at(x, y)).map(|c| (u32::from(c.0) + u32::from(c.1) + u32::from(c.2)) / 3).collect();
        all.sort_unstable();
        all[all.len() / 2]
    }
}

/// Ordinary pictures, without a text file: one that is bright with a clear green, and one that is dark with a clear red.
fn photo(d: &Desk, name: &str, ground: (u8, u8, u8), clear: (u8, u8, u8)) -> PathBuf {
    let file = d.comp.dir.join("home").join(name);
    let mut png = png::Encoder::new(std::fs::File::create(&file).unwrap(), 200, 100);
    png.set_color(png::ColorType::Rgb);
    let points = (0..200 * 100).flat_map(|i| {
        let c = if i % 200 < 20 { clear } else { ground };
        [c.0, c.1, c.2]
    });
    png.write_header().unwrap().write_image_data(&points.collect::<Vec<_>>()).unwrap();
    file
}

/// The accent in force.
fn accent(look: &str) -> [u8; 3] {
    let line = look.lines().find_map(|l| l.strip_prefix("accent = ")).unwrap_or_else(|| panic!("no accent: {look}"));
    let mut all = line.split(',').map(|n| n.parse().unwrap());
    std::array::from_fn(|_| all.next().unwrap())
}

/// Through a day, and through everything a person may choose: each change is applied once, and what was chosen by hand stays.
#[test]
fn the_look_goes_with_the_wallpaper_until_something_is_chosen_by_hand() {
    let _l = limit(600, "a look that goes with the wallpaper");
    let Some(d) = Desk::new(&format!("style = dark\n{STYLE}{ACCENT}# mine\n"), NOON) else { return };
    let mut d = d.start();
    let light = "style = light\n";
    let dark = "style = dark\n";
    d.becomes("noon", &[light, STRONG, STYLE, ACCENT, "# mine\n"], &[], 1);
    assert_eq!(d.icons(), ["liki-minos-icon", "liki-build"], "in the new accent");
    let by_day = d.taskbar_light();
    now(&d.comp, NIGHT, ATHENS);
    d.becomes("night", &[dark, STRONG, STYLE, ACCENT], &[], 2);
    assert_eq!(d.icons(), ["liki-minos-icon"], "the accent is the same");
    let end = Instant::now() + Duration::from_secs(LONG);
    while d.taskbar_light() + 60 > by_day {
        assert!(Instant::now() < end, "the taskbar is as light as by day: {by_day}, {}", d.taskbar_light());
        std::thread::sleep(Duration::from_millis(100));
    }

    // a light that was chosen for the picture counts, not the sun
    let picture = d.comp.dir.join("home/town.png");
    d.set("wallpapers.conf", &format!("light = day {}\n", picture.display()));
    d.becomes("the light of day, at night", &[light, STYLE], &[], 3);
    // with the slideshow it is the sun
    d.set("wallpapers.conf", &format!("light = day {}\nslideshow = on\nevery = 60\n", picture.display()));
    d.becomes("the slideshow, at night", &[dark, STYLE], &[], 4);
    d.set("wallpapers.conf", "");

    // a click on Dark mode in quick settings: light, by hand, and the accent still goes with the wallpaper
    d.stays("night, as before", 4);
    let click = |d: &Desk| {
        d.bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ToggleQuickSettings"]).expect("quick settings");
        // the one tile that is lit: its line and column depend on how many there are (the volume's bar is as red, but thin)
        let tile = || {
            let screen = d.comp.screenshot("HEADLESS-1");
            let lit = |x: usize, y: usize| (0..40).step_by(4).all(|i| [y, y + 8].iter().all(|y| screen.at(x + i, *y) == (181, 72, 60)));
            (0..840).step_by(4).find_map(|y| (1200..1556usize).step_by(4).find(|x| lit(*x, y)).map(|x| (x, y)))
        };
        d.comp.wait(LONG, "the Dark mode tile, in the accent and in its place", |_| {
            let at = tile();
            std::thread::sleep(Duration::from_millis(500));
            at.is_some() && tile() == at
        });
        let (x, y) = tile().unwrap();
        d.comp.must(&format!("pointer {} {}", x + 20, y + 8));
        // (under the pointer it is lighter: the panel has heard of it)
        d.comp.wait(LONG, "the tile under the pointer", |_| tile().is_none());
        d.comp.must("click left");
    };
    click(&d);
    d.becomes("a click on Dark mode", &[light, STRONG, ACCENT], &[STYLE], 5);
    d.comp.must("key Escape");
    now(&d.comp, NOON, ATHENS);
    now(&d.comp, NIGHT, ATHENS);
    d.stays("the sun changes it no more", 5);

    // a scheme has an accent of its own; Match wallpaper chosen after it takes the picture's, and the scheme stays
    d.by_hand(&["apply", "--scheme", "aizome"]);
    d.becomes("a scheme", &["scheme = aizome\n", light], &[ACCENT, STRONG], 5);
    d.set("appearance.conf", &(d.look() + ACCENT));
    d.becomes("the picture's accent with that scheme", &["scheme = aizome\n", STRONG, ACCENT], &[], 6);
    // and so does the style again, at once
    d.set("appearance.conf", &(d.look() + STYLE));
    d.becomes("the style again", &["scheme = aizome\n", dark, STRONG, STYLE, ACCENT], &[], 7);

    // ordinary pictures: by their brightness, at any hour, and the color found in them
    let green = photo(&d, "green.png", (225, 225, 220), (30, 140, 60));
    let red = photo(&d, "red.png", (40, 40, 44), (190, 40, 40));
    choose_wallpaper(&d.comp, &green);
    d.becomes("a bright picture", &[light, STYLE, ACCENT], &[STRONG], 8);
    let [r, g, b] = accent(&d.look());
    assert!(g > r + 40 && g > b + 40, "green: {:?}", (r, g, b));
    // two at once: the last one, and nothing of the first is left
    choose_wallpaper(&d.comp, &picture);
    choose_wallpaper(&d.comp, &red);
    let end = Instant::now() + Duration::from_secs(2 * LONG);
    while !d.look().contains(dark) || accent(&d.look())[0] < 150 || d.look().contains(STRONG) {
        assert!(Instant::now() < end, "a dark picture: {}\n{:?}", d.look(), d.calls());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1500));
    let calls = d.calls();
    assert!((9..=10).contains(&calls.len()), "{calls:?}");
    let [r, g, b] = accent(&d.look());
    assert_eq!(calls.last().unwrap(), &format!("apply --wallpaper --dark --accent {r},{g},{b}"), "{calls:?}");
    assert!(r > g + 60 && r > b + 60, "red: {:?}", (r, g, b));

    // an accent by hand: the style goes on with the wallpaper, the accent does not
    d.by_hand(&["apply", "--accent", "61,132,245"]);
    choose_wallpaper(&d.comp, &green);
    d.becomes("by hand", &[light, "accent = 61,132,245\n", STYLE], &[ACCENT], calls.len() + 1);
    assert!(d.p.as_mut().unwrap().running());
}

/// A start at which all is right already, and one with an appearance.conf from before there was Match wallpaper: not a byte is written,
/// no program is started, and the panel sits still.
#[test]
fn a_start_at_which_nothing_is_to_do_writes_nothing() {
    use std::os::unix::fs::MetadataExt;
    for look in [format!("style = light\n{STRONG}{STYLE}{ACCENT}"), "# mine\nstyle=dark\naccent = 1,2,3".into()] {
        let _l = limit(300, "a start with nothing to do");
        let Some(d) = Desk::new(&look, NOON) else { return };
        let is = |d: &Desk| std::fs::metadata(d.conf()).map(|m| (m.ino(), m.mtime(), m.mtime_nsec())).unwrap();
        let before = is(&d);
        let d = d.start();
        d.comp.wait(LONG, "the wallpaper", |c| super::day::light(c.screenshot("HEADLESS-1").at(300, 300)).is_some());
        d.stays("nothing to do", 0);
        assert_eq!((is(&d), d.look()), (before, look));
        assert!(!d.conf().with_file_name("appearance.conf.tmp").exists());
        let idle = wakeups(d.p.as_ref().unwrap(), 3000);
        assert!(idle <= 6, "{idle} wake-ups in 3 s");
    }
}

/// The panel's own timer: nothing tells it that the sun has set.
#[test]
fn it_is_dark_at_sunset_without_being_told() {
    let _l = limit(300, "sunset");
    let Some(d) = Desk::new(&format!("style = dark\n{STRONG}{STYLE}{ACCENT}"), SET - 20) else { return };
    let mut d = d.start();
    d.becomes("before sunset", &["style = light\n"], &[], 1);
    // (the clock goes on; no one looks at this file)
    std::fs::write(d.comp.dir.join("time"), (SET + 1).to_string()).unwrap();
    d.becomes("after sunset", &["style = dark\n", STYLE], &[], 2);
}

/// During a game the sun's change waits, and comes with the game's end; what a person chooses meanwhile is there at once.
#[test]
fn a_change_waits_until_the_game_is_over() {
    let _l = limit(300, "a look and a game");
    let Some(d) = Desk::new(&format!("style = light\n{STRONG}{STYLE}{ACCENT}"), NOON) else { return };
    let mut d = d.start();
    let proc = d.comp.dir.join("proc/4242");
    std::fs::create_dir_all(&proc).unwrap();
    std::fs::write(proc.join("cmdline"), b"gamescope\0-f\0").unwrap();
    let mut c = d.comp.connect();
    let game = c.window("test.game", "Game");
    c.draw(&game, (200, 100), BLUE);
    d.comp.wait(LONG, "the game's window", |c| c.window("test.game").is_some());
    now(&d.comp, NIGHT, ATHENS);
    d.stays("while the game runs", 0);
    assert!(d.look().starts_with("style = light\n"));
    // a picture that is chosen: at once
    let green = photo(&d, "green.png", (225, 225, 220), (30, 140, 60));
    choose_wallpaper(&d.comp, &green);
    d.becomes("a picture chosen during the game", &["style = light\n"], &[STRONG], 1);
    choose_wallpaper(&d.comp, &d.comp.dir.join("home/town.png"));
    d.becomes("and the living one again", &["style = dark\n", STRONG], &[], 2);
    now(&d.comp, NOON, ATHENS);
    d.stays("day, while the game runs", 2);
    std::fs::remove_dir_all(&proc).unwrap();
    game.toplevel.destroy();
    game.xdg.destroy();
    game.surface.destroy();
    c.roundtrip();
    d.becomes("the game is over", &["style = light\n"], &[], 3);
}

/// Settings: Match wallpaper is clicked beside Light and Dark, and the desktop has the picture's look.
#[test]
fn match_wallpaper_is_clicked_in_settings() {
    let Some(settings) = program("YGGDRASIL_TEST_SETTINGS") else { return };
    let _l = limit(400, "Match wallpaper in Settings");
    let Some(d) = Desk::new("style = dark\naccent = 0,200,0\n", NOON) else { return };
    let mut d = d.start();
    let own = [("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", d.path.as_str()), ("YGG_THEME_KDE", "0")];
    let mut s = App::start_with(&d.comp, &settings, Some(&d.bus), &[&SOFT[..], &own].concat(), &["appearance"]);
    // Dark is the one of the three that is lit: Match wallpaper is beside it, on the right
    let lit = |c: &Compositor| {
        let (x, y, w, h) = c.window("yggdrasil-settings").map(|w| w.rect()).filter(|r| r.2 > 0)?;
        let screen = c.screenshot("HEADLESS-1");
        // (a line of 40 points of the accent: no swatch and no ring is as wide)
        let wide = |x: i32, y: i32| (0..40).step_by(4).all(|i| screen.at((x + i) as usize, y as usize) == (0, 200, 0));
        let mut right = None;
        for y in (y + 60..y + h).step_by(3) {
            for x in (x + w / 2..x + w - 40).step_by(3) {
                if wide(x, y) {
                    right = right.max(Some((x + 40, y)));
                }
            }
            if right.is_some() {
                return right;
            }
        }
        None
    };
    wait_for(&d.comp, &mut s, 120, "Settings, with Dark in use", |c| lit(c).is_some());
    let (x, y) = lit(&d.comp).unwrap();
    d.comp.must(&format!("pointer {} {}", x + 60, y + 6));
    d.comp.must("click left");
    d.becomes("Match wallpaper for the look", &["style = light\n", STYLE, "accent = 0,200,0\n"], &[ACCENT], 1);
    assert!(s.running(), "{}", s.log());
}

/// Settings' own window goes dark at night too, on a page that has nothing to do with the look.
#[test]
fn settings_window_goes_dark_with_the_desktop() {
    let Some(settings) = program("YGGDRASIL_TEST_SETTINGS") else { return };
    let _l = limit(400, "Settings at night");
    let Some(d) = Desk::new(&format!("style = light\n{STRONG}{STYLE}{ACCENT}"), NOON) else { return };
    let mut d = d.start();
    let own = [("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", d.path.as_str()), ("YGG_THEME_KDE", "0")];
    let mut s = App::start_with(&d.comp, &settings, Some(&d.bus), &[&SOFT[..], &own].concat(), &["sound"]);
    // most of the window is its ground
    let light = |c: &Compositor| {
        let (x, y, w, h) = c.window("yggdrasil-settings").map(|w| w.rect()).filter(|r| r.2 > 0)?;
        let screen = c.screenshot("HEADLESS-1");
        let points = (y + 4..y + h - 4).step_by(9).flat_map(|y| (x + 4..x + w - 4).step_by(9).map(move |x| (x as usize, y as usize)));
        let mut all: Vec<u8> = points.map(|(x, y)| screen.at(x, y).1).collect();
        all.sort_unstable();
        Some(all[all.len() / 2])
    };
    wait_for(&d.comp, &mut s, 120, "Settings by day", |c| light(c).is_some_and(|l| l > 200));
    now(&d.comp, NIGHT, ATHENS);
    d.becomes("night", &["style = dark\n"], &[], 1);
    wait_for(&d.comp, &mut s, LONG, "Settings at night", |c| light(c).is_some_and(|l| l < 80));
}

/// Dark and then Match wallpaper again, before the panel has looked at the first: it is day, and the look is light.
#[test]
fn match_wallpaper_right_after_a_choice_by_hand_counts() {
    let _l = limit(300, "two choices at once");
    let Some(d) = Desk::new(&format!("style = light\n{STRONG}{STYLE}{ACCENT}"), NOON) else { return };
    let mut d = d.start();
    d.stays("nothing to do", 0);
    while_stopped(d.p.as_ref().unwrap().child.id(), || {
        d.by_hand(&["apply", "--dark"]);
        d.set("appearance.conf", &(d.look() + STYLE));
    });
    d.becomes("Match wallpaper", &["style = light\n", STYLE], &[], 1);
}
