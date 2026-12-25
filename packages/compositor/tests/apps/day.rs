//! A wallpaper that goes through the day (YGG-612), on the desktop and on the lock screen, at times and in a place of the test's
//! own. The picture's day file is made here: each of its twelve lights is one colour, so what a screen shows says which light it is
//! (packages/daylight/README.md has the table of the lights and of the sun's heights they are for).

use super::*;

/// 24 October 2026 in Athens: the sun at its highest, half a degree under the horizon in the evening, and ten at night.
const NOON: i64 = 1_792_836_540;
const SUNSET: i64 = 1_792_856_040;
const NIGHT: i64 = 1_792_868_400;
const ATHENS: (f64, f64) = (37.98, 23.73);
const PHOENIX: (f64, f64) = (33.45, -112.07);

/// The lights that the sun has then.
const AT_NIGHT: u8 = 0;
const AT_NOON: u8 = 6;
const AT_SUNSET: u8 = 9;

/// The colour of a light.
fn colour(light: u8) -> (u8, u8, u8) {
    (20 + 18 * light, 200 - 14 * light, 60 + 8 * light)
}

/// Which light a colour is of.
fn light(at: (u8, u8, u8)) -> Option<u8> {
    (0..12).find(|l| {
        let c = colour(*l);
        [at.0.abs_diff(c.0), at.1.abs_diff(c.1), at.2.abs_diff(c.2)].iter().all(|d| *d <= 3)
    })
}

/// A picture of 86 x 36 grey points that has a day, chosen as the wallpaper.
fn living(comp: &Compositor) -> PathBuf {
    let picture = comp.dir.join("home/town.png");
    solid_png(&picture, (86, 36), (128, 128, 128));
    std::fs::write(picture.with_extension("txt"), "title = Town\nenlarge = whole\nday = town.day\n").unwrap();
    let head = r#"{"w": 86, "h": 36, "colours": 1, "lamps": 1, "groups": [], "rise": [10, 30], "set": [70, 30], "degree": 1}"#;
    let mut raw = b"DAY1".to_vec();
    raw.extend((head.len() as u32).to_le_bytes());
    raw.extend(head.as_bytes());
    (0..12).map(colour).for_each(|(r, g, b)| raw.extend([r, g, b]));
    // (a lamp's colour that no point has; then for each point its colour in two bytes, its lamps, their colour, and no open sky)
    raw.extend(vec![0; 4 + 86 * 36 * 5]);
    let mut file = flate2::write::GzEncoder::new(std::fs::File::create(picture.with_extension("day")).unwrap(), Default::default());
    file.write_all(&raw).unwrap();
    file.finish().unwrap();
    choose_wallpaper(comp, &picture);
    picture
}

/// The time and the place that the programs under test go by. The panel looks when the place is written again, and by itself once a
/// minute.
fn now(comp: &Compositor, time: i64, (lat, lon): (f64, f64)) {
    let write = |path: PathBuf, text: String| {
        std::fs::write(path.with_extension("tmp"), text).unwrap();
        std::fs::rename(path.with_extension("tmp"), path).unwrap();
    };
    write(comp.dir.join("time"), time.to_string());
    write(
        comp.dir.join("home/.config/yggdrasil/weather.json"),
        format!(r#"{{"lat": {lat}, "lon": {lon}, "name": "x", "mode": "manual"}}"#),
    );
}

fn start(comp: &Compositor, program: &Path, bus: Option<&Bus>) -> App {
    let (time, keys) = (comp.dir.join("time").display().to_string(), comp.dir.join("keys").display().to_string());
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("YGGDRASIL_PANEL_DEBUG", "1"),
        ("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"),
        ("YGGDRASIL_LOCK_TEST_KEYMAP", &keys),
        ("YGGDRASIL_TEST_TIME", &time),
        // (three hours ahead, without a file of the computer's)
        ("TZ", "XXX-3"),
    ];
    App::start(comp, program, bus, &env)
}

/// Long enough for what must not happen to happen.
fn nothing_for_a_while() {
    std::thread::sleep(Duration::from_millis(1500));
}

#[test]
fn the_wallpaper_goes_through_the_day_while_somebody_sees_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "a wallpaper with a day");
    let comp = Compositor::start(&["--output", "1720x720", "--output", "1290x720"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let picture = living(&comp);
    now(&comp, NOON, ATHENS);
    let mut p = start(&comp, &panel, Some(&bus));
    let log = p.log.clone();
    let made = || std::fs::read_to_string(&log).unwrap().matches("wallpaper made: ").count();
    // (left of the middle, between the bar and the dock)
    let on = |screen: &str| light(comp.screenshot(screen).at(300, 300));
    let both = || (on("HEADLESS-1"), on("HEADLESS-2"));
    let becomes = |p: &mut App, one: u8, two: u8, pictures: usize, what: &str| {
        let since = Instant::now();
        wait_for(&comp, p, LONG, what, |_| both() == (Some(one), Some(two)));
        eprintln!("{what}: after {:?}", since.elapsed());
        assert_eq!(made(), pictures, "{what}: {}", p.log());
    };
    let stays = |one: u8, two: u8, pictures: usize, what: &str| {
        nothing_for_a_while();
        assert_eq!((both(), made()), ((Some(one), Some(two)), pictures), "{what}");
    };
    becomes(&mut p, AT_NOON, AT_NOON, 2, "noon");
    now(&comp, SUNSET, ATHENS);
    becomes(&mut p, AT_SUNSET, AT_SUNSET, 4, "sunset");

    // a full screen window on the first screen: the second one goes on alone
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let game = c.window("test.game", "Game");
    c.draw(&game, (200, 100), BLUE);
    game.toplevel.set_fullscreen(Some(&c.wl_outputs[0]));
    c.until("the full screen size", |s| s.wins[game.index].size == (1720, 720));
    let region = c.compositor.create_region(&c.qh, ());
    region.add(0, 0, 1720, 720);
    game.surface.set_opaque_region(Some(&region));
    c.draw(&game, (1720, 720), BLUE);
    wait_for(&comp, &mut p, LONG, "the window over the first screen", |c| c.screenshot("HEADLESS-1").at(300, 5) == RGB_BLUE);
    now(&comp, NIGHT, ATHENS);
    wait_for(&comp, &mut p, LONG, "night on the second screen", |_| on("HEADLESS-2") == Some(AT_NIGHT));
    nothing_for_a_while();
    assert_eq!(made(), 5, "nothing is made for the screen under the window");
    game.toplevel.destroy();
    game.xdg.destroy();
    game.surface.destroy();
    c.roundtrip();
    becomes(&mut p, AT_NIGHT, AT_NIGHT, 6, "the window has gone");

    // dark screens
    let screens = |on: &str| ["HEADLESS-1", "HEADLESS-2"].map(|s| comp.must(&format!("power {s} {on}")));
    screens("off");
    nothing_for_a_while();
    for time in [NOON, SUNSET, NOON] {
        now(&comp, time, ATHENS);
        nothing_for_a_while();
    }
    assert_eq!(made(), 6, "nothing is made for a dark screen");
    screens("on");
    becomes(&mut p, AT_NOON, AT_NOON, 8, "the screens are lit");

    // behind the lock
    let mut l = Locker::ask(&comp);
    l.draw(0, BLUE);
    l.draw(1, BLUE);
    l.until_told();
    nothing_for_a_while();
    now(&comp, SUNSET, ATHENS);
    nothing_for_a_while();
    assert_eq!(made(), 8, "nothing is made behind the lock");
    l.unlock(&comp);
    becomes(&mut p, AT_SUNSET, AT_SUNSET, 10, "the lock is open");

    // another place, where it is the middle of the night at that time
    now(&comp, NOON, PHOENIX);
    becomes(&mut p, AT_NIGHT, AT_NIGHT, 12, "in another place");

    // a game on the first screen, in a window: the wallpaper is in sight, and waits
    let proc = comp.dir.join("proc/4242");
    std::fs::create_dir_all(&proc).unwrap();
    std::fs::write(proc.join("cmdline"), b"gamescope\0-f\0").unwrap();
    let game = c.window("test.game", "Game");
    c.draw(&game, (200, 100), BLUE);
    comp.wait(LONG, "the game's window", |c| c.window("test.game").is_some());
    nothing_for_a_while();
    now(&comp, SUNSET, ATHENS);
    stays(AT_NIGHT, AT_NIGHT, 12, "while a game runs");
    std::fs::remove_dir_all(&proc).unwrap();
    game.toplevel.destroy();
    game.xdg.destroy();
    game.surface.destroy();
    c.roundtrip();
    becomes(&mut p, AT_SUNSET, AT_SUNSET, 14, "the game is over");

    // a light that was chosen for this picture stays, whatever the time
    let conf = comp.dir.join("home/.config/yggdrasil/wallpapers.conf");
    std::fs::write(&conf, format!("light = night {}\nlight = day /another.png\n", picture.display())).unwrap();
    becomes(&mut p, AT_NIGHT, AT_NIGHT, 16, "night was chosen");
    now(&comp, NOON, ATHENS);
    stays(AT_NIGHT, AT_NIGHT, 16, "it stays night");
    std::fs::write(&conf, "").unwrap();
    becomes(&mut p, AT_NOON, AT_NOON, 18, "it follows the day again");
    let held = || (wallpapers_held(p.child.id()).0, at_a_wallpaper(p.child.id()).len());
    comp.wait(LONG, "one finished picture for each screen, and no work", |_| held() == (2, 0));
    let idle = wakeups(&p, 3000);
    assert!(idle <= 6, "with a wallpaper that goes through the day: {idle} wake-ups in 3 s");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// The bar's clock moves the light on by itself, with its next minute: nothing else tells the panel here that time has gone by.
#[test]
fn the_wallpaper_goes_on_with_the_clocks_minute() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "a wallpaper and the clock's minute");
    let comp = Compositor::start(&["--output", "1290x720"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    living(&comp);
    now(&comp, NOON, ATHENS);
    let mut p = start(&comp, &panel, Some(&bus));
    let is = |c: &Compositor| light(c.screenshot("HEADLESS-1").at(300, 300));
    wait_for(&comp, &mut p, LONG, "noon", |c| is(c) == Some(AT_NOON));
    std::fs::write(comp.dir.join("time"), SUNSET.to_string()).unwrap();
    wait_for(&comp, &mut p, 60 + LONG, "sunset, with the next minute", |c| is(c) == Some(AT_SUNSET));
}

/// Settings offers the picture's lights, each as the library draws it; the one that is clicked is on the desktop at once.
#[test]
fn a_light_chosen_in_settings_is_on_the_desktop_at_once() {
    let (Some(panel), Some(settings)) = (program("YGGDRASIL_TEST_PANEL"), program("YGGDRASIL_TEST_SETTINGS")) else { return };
    let _l = limit(300, "the light of a wallpaper in Settings");
    let comp = Compositor::start(&["--size", "1920x1200"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let picture = living(&comp);
    now(&comp, NOON, ATHENS);
    let mut p = start(&comp, &panel, Some(&bus));
    let desktop = || light(comp.screenshot("HEADLESS-1").at(200, 300));
    wait_for(&comp, &mut p, LONG, "noon", |_| desktop() == Some(AT_NOON));
    let time = comp.dir.join("time").display().to_string();
    let env = [&SOFT[..], &[("YGGDRASIL_TEST_TIME", &time), ("TZ", "XXX-3")]].concat();
    let mut s = App::start_with(&comp, &settings, Some(&bus), &env, &["appearance:wallpaper"]);
    // the last of the small pictures, the only one that is night to its right edge
    let night = |c: &Compositor| {
        let (x, y, w, h) = c.window("yggdrasil-settings").map(|w| w.rect()).filter(|r| r.2 > 0)?;
        let screen = c.screenshot("HEADLESS-1");
        let points = (y..y + h).step_by(20).flat_map(|y| (x..x + w).step_by(20).map(move |x| (x, y)));
        points.filter(|&(x, y)| light(screen.at(x as usize, y as usize)) == Some(AT_NIGHT)).max()
    };
    wait_for(&comp, &mut s, 120, "the small pictures", |c| night(c).is_some());
    let (x, y) = night(&comp).unwrap();
    comp.must(&format!("pointer {x} {y}"));
    comp.must("click");
    let since = Instant::now();
    wait_for(&comp, &mut p, LONG, "night on the desktop", |_| desktop() == Some(AT_NIGHT));
    eprintln!("from the click to the desktop: {:?}", since.elapsed());
    let conf = std::fs::read_to_string(comp.dir.join("home/.config/yggdrasil/wallpapers.conf")).unwrap();
    assert!(conf.lines().any(|l| l == format!("light = night {}", picture.display())), "{conf}");
    assert!(s.running(), "{}", s.log());
}

/// Unlocks with the test's password.
fn unlock(comp: &Compositor, l: &mut App) {
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(LONG), Some(0), "it unlocks: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

/// The lock screen has the desktop's picture in the same light, also after hours; it goes on while a screen is lit, and in the
/// dark it does not even open the day file.
#[test]
fn the_lock_screen_has_the_light_of_the_desktop() {
    let (Some(panel), Some(lock)) = (program("YGGDRASIL_TEST_PANEL"), test_lock()) else { return };
    let _l = limit(300, "a wallpaper with a day on the lock screen");
    let comp = Compositor::start(&["--output", "1720x720", "--output", "1290x720@1.5"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let picture = living(&comp);
    now(&comp, NOON, ATHENS);
    let mut p = start(&comp, &panel, Some(&bus));
    // (Split, the design that nobody has to choose, leaves the picture as it is here)
    let both = || ["HEADLESS-1", "HEADLESS-2"].map(|s| light(comp.screenshot(s).at(300, 300)));
    wait_for(&comp, &mut p, LONG, "noon on the desktop", |_| both() == [Some(AT_NOON); 2]);
    let mut l = start(&comp, &lock, None);
    let locked = |c: &Compositor| lock_on(c, &["HEADLESS-1", "HEADLESS-2"]);
    wait_for(&comp, &mut l, LONG, "locked, at noon", |c| locked(c) && both() == [Some(AT_NOON); 2]);
    now(&comp, SUNSET, ATHENS);
    wait_for(&comp, &mut l, LONG, "sunset on the lock screen", |c| locked(c) && both() == [Some(AT_SUNSET); 2]);
    unlock(&comp, &mut l);
    wait_for(&comp, &mut p, LONG, "sunset on the desktop", |_| both() == [Some(AT_SUNSET); 2]);
    drop(p);

    let opened = Watched::of(&picture.with_extension("day"), WatchFlags::OPEN | WatchFlags::CLOSE_NOWRITE);
    let mut l = start(&comp, &lock, None);
    wait_for(&comp, &mut l, LONG, "locked, at sunset", |c| locked(c) && both() == [Some(AT_SUNSET); 2]);
    assert_eq!(opened.times(), 1);
    // (it draws itself each second, and the light is the same)
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(opened.times(), 0, "nothing is read while the light is right");
    let screens = |on: &str| ["HEADLESS-1", "HEADLESS-2"].map(|s| comp.must(&format!("power {s} {on}")));
    screens("off");
    // (a picture that was on its way may still be painted)
    let painted = || std::fs::metadata(comp.dir.join("keys")).and_then(|m| m.modified()).ok();
    comp.wait(LONG, "the lock screen paints no more", |_| {
        let was = painted();
        std::thread::sleep(Duration::from_millis(3000));
        painted() == was
    });
    let last = painted();
    for time in [NOON, NIGHT] {
        now(&comp, time, ATHENS);
        std::thread::sleep(Duration::from_millis(2500));
    }
    assert_eq!(opened.times(), 0, "nothing is made in the dark");
    assert_eq!(painted(), last, "nor is its clock painted");
    screens("on");
    wait_for(&comp, &mut l, LONG, "the clock, once the screens are lit", |_| painted() != last);
    wait_for(&comp, &mut l, LONG, "night, once the screens are lit", |_| both() == [Some(AT_NIGHT); 2]);
    assert_eq!(opened.times(), 1);
    unlock(&comp, &mut l);

    // a light that was chosen for this picture
    std::fs::write(comp.dir.join("home/.config/yggdrasil/wallpapers.conf"), format!("light = day {}\n", picture.display())).unwrap();
    let mut l = start(&comp, &lock, None);
    wait_for(&comp, &mut l, LONG, "locked, in the light of day", |c| locked(c) && both() == [Some(AT_NOON); 2]);
    unlock(&comp, &mut l);
}

/// A pipe in the place of a settings file, before the lock screen starts and while it is on: it comes, and the password opens it.
#[test]
fn a_pipe_among_the_settings_does_not_keep_the_lock_screen() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(300, "the lock screen and pipes");
    let comp = Compositor::start(&["--output", "1720x720"]);
    living(&comp);
    let pipe = |name: &str| {
        let file = comp.dir.join("home/.config/yggdrasil").join(name);
        std::fs::remove_file(&file).unwrap_or_default();
        rustix::fs::mknodat(rustix::fs::CWD, &file, rustix::fs::FileType::Fifo, rustix::fs::Mode::RUSR, 0).unwrap();
    };
    let on = |l: &mut App| wait_for(&comp, l, LONG, "locked", |c| lock_on(c, &["HEADLESS-1"]) && lock_drawn(c, "HEADLESS-1"));
    now(&comp, NOON, ATHENS);
    let mut l = start(&comp, &lock, None);
    on(&mut l);
    ["weather.json", "wallpapers.conf"].into_iter().for_each(pipe);
    std::fs::write(comp.dir.join("time"), SUNSET.to_string()).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    unlock(&comp, &mut l);
    let mut l = start(&comp, &lock, None);
    on(&mut l);
    unlock(&comp, &mut l);
}

/// Whatever is wrong with a day file: the lock screen comes, with the still picture, says it in its log, and unlocks.
#[test]
fn a_day_file_that_is_none_does_not_keep_the_lock_screen() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(300, "the lock screen and bad day files");
    let comp = Compositor::start(&["--output", "1720x720"]);
    let picture = living(&comp);
    let day = picture.with_extension("day");
    let good = std::fs::read(&day).unwrap();
    now(&comp, NOON, ATHENS);
    std::fs::write(comp.dir.join("home/elsewhere"), &good).unwrap();
    let pipe = || rustix::fs::mknodat(rustix::fs::CWD, &day, rustix::fs::FileType::Fifo, rustix::fs::Mode::RUSR, 0).unwrap();
    let spoil: [(&str, &dyn Fn()); 6] = [
        ("No such file", &|| {}),
        ("it ends too early", &|| std::fs::write(&day, &good[..good.len() / 2]).unwrap()),
        ("it is not a day file", &|| std::fs::write(&day, "nothing").unwrap()),
        ("it is a link", &|| std::os::unix::fs::symlink("elsewhere", &day).unwrap()),
        ("it is not a file", &pipe),
        ("it has more than 32 MB", &|| std::fs::File::create(&day).unwrap().set_len(1 << 40).unwrap()),
    ];
    for (why, spoil) in spoil {
        std::fs::remove_file(&day).unwrap_or_default();
        spoil();
        let mut l = start(&comp, &lock, None);
        wait_for(&comp, &mut l, LONG, why, |c| lock_on(c, &["HEADLESS-1"]) && c.screenshot("HEADLESS-1").at(300, 300) == (128, 128, 128));
        let said = l.log();
        assert_eq!(said.matches("town.png does not go through the day: town.day: ").count(), 1, "{why}: {said}");
        assert!(said.contains(why), "{why}: {said}");
        unlock(&comp, &mut l);
    }
}
