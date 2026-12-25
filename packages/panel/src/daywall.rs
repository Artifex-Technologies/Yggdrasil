//! The light of a wallpaper that goes through the day (packages/daylight): when the next picture is made. How it is made and shown
//! is in wallpaper.rs.
//!
//! There is no timer for it. The bar's clock ticks on the minute, by the wall clock, also after a sleep, when the clock was set and
//! when the time zone changed; the weather's place comes with its file. Each time the panel asks whether the picture on the
//! screens would look different by now, which was worked out when it was made (`Day::next`): once a minute at most.
//!
//! Then it is not made yet: each wallpaper asks the compositor for its next frame, with a commit that changes nothing, and the
//! answer comes when a screen shows it (packages/compositor/src/state/frames.rs): at once when it is seen, and otherwise at the
//! moment at which the full screen window leaves, the lock opens or the screen is lit. So nothing is made that nobody sees, and
//! what is made is of the moment at which it is seen. While a game runs beside a wallpaper in sight that one waits too, until
//! the game is over.

use crate::wallpaper::News;
use crate::{slideshow, State, Surf};
use calloop::channel::Sender;
use std::time::{Duration, Instant};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::{Connection, Dispatch, QueueHandle};
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_conf::wallpapers::Light;
use yggdrasil_daylight::{Day, Look, Moment};

/// What the wallpaper is to be: a picture, the light chosen for it, and the moment it is made for (only one that goes through the
/// day looks different at another one).
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub path: String,
    pub light: Light,
    pub moment: Moment,
}

impl Pick {
    /// The same picture in the same choice of light, whatever the moment.
    pub fn same(&self, other: &Pick) -> bool {
        self.path == other.path && self.light == other.light
    }
}

/// What a thread found out while it made a picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct After {
    /// When it will look different; None for a photo, and for a picture that stays at one hour.
    pub again: Option<i64>,
    /// What was wrong with its day file: the still picture is shown.
    pub fault: Option<String>,
}

/// A picture's day in the light it is to have.
pub struct Lit {
    pub day: Day,
    pub look: Look,
    pub facts: Facts,
    pub after: After,
}

impl Lit {
    pub fn new(day: Day, pick: &Pick, facts: Facts) -> Lit {
        let (look, again) = day.lit(pick.light, &pick.moment);
        Lit { day, look, facts, after: After { again, fault: None } }
    }
}

/// A day file that cannot be read is tried again after this long: a package may be just replacing it.
const TRY_AGAIN: i64 = 3600;

/// The still picture has to do.
pub fn faulty(pick: &Pick, name: &str, why: &str) -> After {
    let fault = format!("{} does not go through the day: {name}: {why}", pick.path);
    After { again: (pick.light == Light::Follows).then_some(pick.moment.time + TRY_AGAIN), fault: Some(fault) }
}

/// A wallpaper whose answer comes within this time was in sight all along.
const IN_SIGHT: Duration = Duration::from_secs(5);

/// A wallpaper that waits to be seen.
struct Ask {
    surf: usize,
    output: u32,
    since: Instant,
}

/// The light of the wallpaper on the screens.
pub struct Lights {
    /// What time it is and where; which game runs; whether one that ran still does.
    now: fn() -> Moment,
    game: fn() -> Option<u32>,
    runs: fn(u32) -> bool,
    /// When the picture made last looks different; None: never, or it is not made yet.
    again: Option<i64>,
    /// The picture has gone through the day so far; it had until the one that is made now.
    lives: bool,
    lived: bool,
    /// It looks different by now.
    due: bool,
    asks: Vec<Ask>,
    /// The screens that have been seen since, and get the new light.
    seen: Vec<u32>,
    /// The game for which the next picture waits.
    playing: Option<u32>,
    /// It waits until the next minute, or until a window comes or goes.
    held: bool,
    /// A window has come since a game was last looked for (which goes through all programs), and a thread is at it now.
    new_window: bool,
    looking: bool,
}

impl Lights {
    pub fn new() -> Lights {
        Lights {
            now: Moment::now,
            game: || slideshow::game().map(|g| g.pid),
            runs: |pid| slideshow::proc_root().join(pid.to_string()).exists(),
            again: None,
            lives: false,
            lived: false,
            due: false,
            asks: vec![],
            seen: vec![],
            playing: None,
            held: false,
            new_window: true,
            looking: false,
        }
    }

    /// Another picture or another light was chosen: its moment is now, whether anybody sees it or not.
    pub fn choose(&mut self, pick: &mut Option<Pick>, path: &str, light: Light) {
        if pick.as_ref().is_none_or(|p| p.path != path || p.light != light) {
            *pick = Some(Pick { path: path.into(), light, moment: (self.now)() });
            self.forget();
        }
    }

    pub fn forget(&mut self) {
        self.again = None;
        (self.lives, self.lived, self.due, self.held) = (false, false, false, false);
        self.asks.clear();
        self.seen.clear();
    }

    /// The picture of the moment is made. (When its text file no longer names a day it is looked at once more in a minute: a
    /// package may be just replacing it.)
    pub fn made(&mut self, after: &After, pick: &Pick) {
        let once_more = self.lived && pick.light == Light::Follows;
        self.again = after.again.or(once_more.then_some(pick.moment.time + 60));
        self.lives = after.again.is_some();
    }

    /// The picture of the moment cannot be made, for its file is gone: it is looked for again in a minute.
    pub fn gone(&mut self, pick: &Pick) {
        (self.again, self.lives) = (Some(pick.moment.time + 60), true);
    }

    /// A minute has gone by, or the clock, the time zone or the place is another one. True when the wallpapers are to be asked.
    fn tick(&mut self, pick: Option<&Pick>) -> bool {
        self.held = false;
        if let (Some(again), Some(pick)) = (self.again, pick) {
            if !self.due && pick.moment.is_past(again, &(self.now)()) {
                self.due = true;
                // (also one whose picture could not be made then)
                self.seen.clear();
            }
        }
        self.due
    }

    /// A window has come, or gone: a game may have begun, or be over. True when the light waited for that.
    fn windows(&mut self, come: bool) -> bool {
        self.new_window |= come;
        std::mem::take(&mut self.held)
    }

    /// Whether this surface keeps the earlier light it shows, because nobody has seen it since.
    pub fn keeps(&self, surf: &Surf, shown: &Pick, pick: &Pick) -> bool {
        shown != pick && shown.same(pick) && !self.seen.contains(&surf.output)
    }

    /// Each wallpaper that shows an earlier light says when it is seen. `shown` is what a surface shows.
    pub fn ask(&mut self, pick: &Pick, screens: &[(&Surf, Option<&Pick>)], qh: &QueueHandle<State>) {
        self.asks.retain(|a| screens.iter().any(|(s, _)| s.output == a.output));
        for (surf, shown) in screens {
            let Some(shown) = shown.filter(|p| p.same(pick)) else { continue };
            if !self.due && shown == pick {
                self.asks.retain(|a| a.output != surf.output);
                self.seen.retain(|o| *o != surf.output);
                continue;
            }
            let asked = self.asks.iter_mut().find(|a| a.output == surf.output);
            if self.held || self.seen.contains(&surf.output) || asked.as_ref().is_some_and(|a| a.surf == surf.id) {
                continue;
            }
            surf.wl.frame(qh, Seen(surf.id));
            surf.wl.commit();
            match asked {
                // (made again meanwhile: the screen has waited all the same)
                Some(ask) => ask.surf = surf.id,
                None => self.asks.push(Ask { surf: surf.id, output: surf.output, since: Instant::now() }),
            }
        }
    }

    /// A wallpaper is seen. True when it is to be drawn; `pick` then has the moment.
    fn seen(&mut self, surf: usize, pick: &mut Option<Pick>, tell: &Sender<News>) -> bool {
        let Some(i) = self.asks.iter().position(|a| a.surf == surf) else { return false };
        let ask = self.asks.remove(i);
        self.seen.push(ask.output);
        // (one that was out of sight until now gets its light, game or not: that happens once)
        if !self.due || ask.since.elapsed() >= IN_SIGHT {
            self.renew(pick);
            return true;
        }
        if self.looking {
            return false;
        }
        self.playing = self.playing.filter(|pid| (self.runs)(*pid));
        if self.playing.is_none() && std::mem::take(&mut self.new_window) {
            let (game, tell) = (self.game, tell.clone());
            let look = std::thread::Builder::new().name("wallpaper-game".into());
            self.looking = look.spawn(move || drop(tell.send(News::Game(game())))).is_ok();
            if self.looking {
                return false;
            }
        }
        self.go_on(pick)
    }

    /// A game was looked for.
    pub fn played(&mut self, game: Option<u32>, pick: &mut Option<Pick>) {
        (self.looking, self.playing) = (false, game);
        self.go_on(pick);
    }

    fn go_on(&mut self, pick: &mut Option<Pick>) -> bool {
        if self.due && self.playing.is_some() {
            self.held = true;
            self.seen.clear();
            return false;
        }
        if !self.seen.is_empty() {
            self.renew(pick);
        }
        true
    }

    /// The light of now, if the one there is is out of date.
    fn renew(&mut self, pick: &mut Option<Pick>) {
        if let (true, Some(pick)) = (std::mem::take(&mut self.due), pick) {
            pick.moment = (self.now)();
            self.again = None;
            self.lived = std::mem::take(&mut self.lives);
        }
    }
}

/// The frame that a wallpaper's surface (its number) has waited for.
pub struct Seen(usize);

impl Dispatch<WlCallback, Seen> for State {
    fn event(st: &mut State, _: &WlCallback, _: wl_callback::Event, seen: &Seen, _: &Connection, _: &QueueHandle<State>) {
        let walls = &mut st.walls;
        if walls.lights.seen(seen.0, &mut walls.pick, &walls.tell) {
            st.draw_wallpaper();
        }
    }
}

impl State {
    /// The clock, the time zone or the place may be another one: is it time for another light?
    pub fn light_tick(&mut self) {
        if self.walls.lights.tick(self.walls.pick.as_ref()) {
            self.draw_wallpaper();
        }
    }

    /// A window has come, or one has changed or gone.
    pub fn light_windows(&mut self, come: bool) {
        if self.walls.lights.windows(come) {
            self.draw_wallpaper();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallpaper::tests::{moment, shown, Desk, Dir};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use yggdrasil_daylight::{sky::Place, Phase};

    const SMALL: &[u8] = include_bytes!("../../daylight/tests/daylight/small.day");
    /// 24 October 2026 in Athens, 6:00 in the morning by the clock, and an hour and a half before the sun.
    const EARLY: i64 = 1_792_810_800;

    thread_local! {
        /// What time it is in this test, and where; and whether the game that was found still runs.
        static NOW: Cell<Moment> = Cell::new(athens(EARLY));
        static RUNS: Cell<bool> = const { Cell::new(false) };
    }

    fn athens(time: i64) -> Moment {
        Moment { time, place: Place::new(37.98, 23.73).unwrap(), hours: 3.0 }
    }

    fn at(time: i64) {
        NOW.set(athens(time));
    }

    /// A folder with a picture that has a day, and the panel's side of the wallpaper with a clock of the test's own.
    struct Test {
        desk: Desk,
        dir: Dir,
        picture: String,
        /// How often the picture was read.
        readings: Arc<AtomicUsize>,
    }

    impl Test {
        fn new(name: &str) -> Test {
            let mut desk = Desk::new();
            let readings = desk.real();
            desk.walls.lights.now = || NOW.get();
            desk.walls.lights.game = || None;
            desk.walls.lights.runs = |_| RUNS.get();
            // (at the start a game is looked for, at the first change of light)
            assert!(std::mem::take(&mut desk.walls.lights.new_window));
            let dir = Dir::new(&format!("day-{name}"));
            let mut png = vec![];
            let mut encoder = png::Encoder::new(&mut png, 64, 40);
            encoder.set_color(png::ColorType::Grayscale);
            encoder.write_header().unwrap().write_image_data(&[77; 64 * 40]).unwrap();
            let picture = dir.file("town.png", &png).display().to_string();
            dir.file("town.txt", b"enlarge = whole\nday = town.day\n");
            dir.file("town.day", SMALL);
            Test { desk, dir, picture, readings }
        }

        /// As at any redraw of the panel.
        fn show<const N: usize>(&mut self, screens: [(&mut Surf, (u32, u32)); N]) {
            self.desk.show(&self.picture, screens);
        }

        /// The pictures come that were asked for; what goes to the log.
        fn made(&mut self, how_many: usize) -> Vec<Option<String>> {
            (0..how_many).map(|_| self.desk.hear()).collect()
        }

        /// The clock's tick, as `State::light_tick`; whether the wallpapers are asked.
        fn tick(&mut self) -> bool {
            let walls = &mut self.desk.walls;
            walls.lights.tick(walls.pick.as_ref())
        }

        /// The compositor's answer to a surface; whether the wallpaper is drawn.
        fn seen(&mut self, surf: &Surf) -> bool {
            let walls = &mut self.desk.walls;
            walls.lights.seen(surf.id, &mut walls.pick, &walls.tell)
        }

        /// Whether this surface asked to be told when it is seen, since the last look.
        fn asks(&mut self, surf: &Surf) -> bool {
            let sent = self.desk.wire.sent();
            use wayland_client::Proxy;
            let op = surf.wl.id().interface().requests.iter().position(|m| m.name == "frame").unwrap() as u16;
            sent.contains(&(surf.wl.id().protocol_id(), op))
        }

        /// The first moment is up on this screen.
        fn up(&mut self, surf: &mut Surf) {
            self.show([(surf, (64, 40))]);
            assert_eq!(self.made(1), [None]);
            self.show([(surf, (64, 40))]);
            assert!(!self.asks(surf), "nobody is asked while the light is right");
        }

        fn screen(&self, id: usize) -> Surf {
            let mut surf = self.desk.surface(64, 40);
            (surf.id, surf.output) = (id, id as u32 % 10);
            surf
        }
    }

    #[test]
    fn the_light_changes_when_it_looks_different_and_is_seen() {
        let mut t = Test::new("goes-on");
        let mut s = t.screen(1);
        at(EARLY);
        t.up(&mut s);
        let again = t.desk.walls.lights.again.unwrap();
        assert!((EARLY + 60..=EARLY + 3600).contains(&again), "{again}");
        at(again - 1);
        assert!(!t.tick());
        // it asks whether anybody sees it, and nothing is made for that
        at(again + 5);
        assert!(t.tick());
        t.show([(&mut s, (64, 40))]);
        assert!(t.asks(&s));
        t.show([(&mut s, (64, 40))]);
        assert!(!t.asks(&s), "once");
        assert_eq!(t.desk.made_for(), EARLY);
        assert!(t.seen(&s));
        t.show([(&mut s, (64, 40))]);
        assert_eq!(moment(&s), EARLY, "the old light stays until the new one is there");
        assert_eq!(t.made(1), [None]);
        t.show([(&mut s, (64, 40))]);
        assert_eq!((moment(&s), t.desk.kept()), (again + 5, 1));
        assert!(!t.tick() && !t.asks(&s));
        // the clock is set back: the light of that hour
        at(EARLY - 7200);
        assert!(t.tick());
        t.show([(&mut s, (64, 40))]);
        assert!(t.seen(&s));
        t.show([(&mut s, (64, 40))]);
        t.made(1);
        t.show([(&mut s, (64, 40))]);
        assert_eq!(moment(&s), EARLY - 7200);
        t.desk.nothing_goes_on();
    }

    #[test]
    fn what_nobody_sees_is_made_when_somebody_does() {
        let mut t = Test::new("unseen");
        let (mut one, mut two) = (t.screen(1), t.screen(2));
        at(EARLY);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
        t.made(2);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
        // the second lies under a window for three hours
        for hour in 1..=3 {
            at(EARLY + hour * 3600);
            assert!(t.tick());
            t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
            assert_eq!(t.asks(&two), hour == 1, "asked once, and it waits");
            assert!(t.seen(&one));
            t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
            t.made(1);
            t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
            assert_eq!((moment(&one), moment(&two)), (EARLY + hour * 3600, EARLY));
            assert_eq!(t.desk.kept(), 2, "one for each screen");
        }
        // the window goes a minute later, and with it the surfaces are made again: what was there, and nothing new before it is seen
        at(EARLY + 3 * 3600 + 30);
        let (mut one, mut two) = (t.screen(11), t.screen(12));
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
        assert_eq!((moment(&one), moment(&two)), (EARLY + 3 * 3600, EARLY));
        t.desk.nothing_goes_on();
        assert!(t.asks(&two));
        // then the light that is up on the other screen
        assert!(t.seen(&two));
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
        t.made(1);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
        assert_eq!((moment(&one), moment(&two)), (EARLY + 3 * 3600, EARLY + 3 * 3600));
        t.desk.nothing_goes_on();
    }

    #[test]
    fn a_surface_made_again_has_waited_all_the_same() {
        let mut t = Test::new("again");
        let mut s = t.screen(1);
        at(EARLY);
        t.up(&mut s);
        at(EARLY + 7200);
        t.tick();
        t.show([(&mut s, (64, 40))]);
        // a full screen window came and went: the surfaces are others by now
        let long_ago = Instant::now().checked_sub(IN_SIGHT).unwrap();
        t.desk.walls.lights.asks[0].since = long_ago;
        let mut s = t.screen(11);
        t.show([(&mut s, (64, 40))]);
        assert_eq!(moment(&s), EARLY, "not the empty ground");
        assert!(t.asks(&s));
        assert_eq!(t.desk.walls.lights.asks.len(), 1);
        // the game goes on on another screen, and still this one has its light
        t.desk.walls.lights.playing = Some(7);
        RUNS.set(true);
        assert!(t.seen(&s));
        t.show([(&mut s, (64, 40))]);
        t.made(1);
        t.show([(&mut s, (64, 40))]);
        assert_eq!(moment(&s), EARLY + 7200);
        t.desk.nothing_goes_on();
    }

    #[test]
    fn a_game_beside_it_is_not_disturbed() {
        let mut t = Test::new("game");
        let mut s = t.screen(1);
        at(EARLY);
        t.up(&mut s);
        let walls = &mut t.desk.walls;
        walls.lights.game = || Some(7);
        walls.lights.new_window = true;
        RUNS.set(true);
        for minute in 1..4 {
            at(EARLY + 3600 + minute * 60);
            assert!(t.tick());
            t.show([(&mut s, (64, 40))]);
            assert!(t.asks(&s), "minute {minute}");
            assert!(!t.seen(&s), "minute {minute}");
            // the game is looked for once, on a thread, for no window has come since
            assert_eq!(t.desk.walls.lights.looking, minute == 1);
            if minute == 1 {
                assert_eq!(t.made(1), [None]);
            }
            t.show([(&mut s, (64, 40))]);
            assert!(!t.asks(&s) && moment(&s) == EARLY, "minute {minute}");
        }
        // a window went, and the game with it
        RUNS.set(false);
        assert!(t.desk.walls.lights.windows(false));
        t.show([(&mut s, (64, 40))]);
        assert!(t.asks(&s) && t.seen(&s));
        t.show([(&mut s, (64, 40))]);
        t.made(1);
        t.show([(&mut s, (64, 40))]);
        assert_eq!(moment(&s), EARLY + 3780);
        // a new window: a game is looked for again, and there is none
        t.desk.walls.lights.game = || None;
        t.desk.walls.lights.windows(true);
        at(EARLY + 9000);
        t.tick();
        t.show([(&mut s, (64, 40))]);
        assert!(!t.seen(&s) && t.desk.walls.lights.looking);
        t.made(1);
        t.show([(&mut s, (64, 40))]);
        t.made(1);
        t.show([(&mut s, (64, 40))]);
        assert_eq!(moment(&s), EARLY + 9000);
        t.desk.nothing_goes_on();
    }

    #[test]
    fn a_light_that_was_chosen_stays() {
        let mut t = Test::new("stays");
        let mut s = t.screen(1);
        at(EARLY);
        t.up(&mut s);
        let mut before = None;
        for light in [Light::Sunrise, Light::Day, Light::Sunset, Light::Night] {
            t.desk.light = light;
            t.show([(&mut s, (64, 40))]);
            t.made(1);
            t.show([(&mut s, (64, 40))]);
            // the whole picture, as the library has it
            let day = Day::read(SMALL).unwrap();
            let phase = [Phase::Sunrise, Phase::Day, Phase::Sunset, Phase::Night][light as usize - 1];
            let mut wanted = vec![0; 64 * 40 * 4];
            day.paint(&day.still(phase), &yggdrasil_daylight::View::new(1, 0, 0, 64, 40), &mut wanted).unwrap();
            let up = t.desk.pixels();
            assert!(up == wanted, "{light:?}");
            assert_ne!(before.replace(up), Some(wanted));
            at(EARLY + 40_000);
            assert!(!t.tick(), "{light:?}: nothing runs any more");
        }
        t.desk.nothing_goes_on();
    }

    #[test]
    fn a_day_file_that_is_none_leaves_the_still_picture() {
        let mut t = Test::new("faults");
        let mut s = t.screen(1);
        at(EARLY);
        let day = t.dir.0.join("town.day");
        std::fs::write(t.dir.0.join("elsewhere"), SMALL).unwrap();
        let spoil: [(&str, &dyn Fn()); 5] = [
            ("No such file", &|| {}),
            ("it is a link", &|| std::os::unix::fs::symlink("elsewhere", &day).unwrap()),
            ("it ends too early", &|| std::fs::write(&day, &SMALL[..900]).unwrap()),
            ("it has more than 32 MB", &|| std::fs::File::create(&day).unwrap().set_len(1 << 40).unwrap()),
            ("it is no plain file name", &|| std::fs::write(t.dir.0.join("town.txt"), "enlarge = whole\nday = ../town.day\n").unwrap()),
        ];
        for (n, (why, spoil)) in spoil.into_iter().enumerate() {
            let _ = std::fs::remove_file(&day);
            spoil();
            at(EARLY + n as i64 * TRY_AGAIN);
            if n > 0 {
                assert!(t.desk.walls.lights.tick(t.desk.walls.pick.as_ref()), "{why}: an hour later it is tried again");
                t.desk.show(&t.picture, [(&mut s, (64, 40))]);
                let walls = &mut t.desk.walls;
                assert!(walls.lights.seen(s.id, &mut walls.pick, &walls.tell));
            }
            t.desk.show(&t.picture, [(&mut s, (64, 40))]);
            let said = t.desk.hear().unwrap_or_else(|| panic!("{why}: nothing is said"));
            assert!(said.contains("town.png does not go through the day: ") && said.contains(why), "{said}");
            t.desk.show(&t.picture, [(&mut s, (64, 40))]);
            assert_eq!(shown(&s), Some((t.picture.as_str(), (64, 40))));
            assert!(t.desk.pixels().as_chunks::<4>().0.iter().all(|p| *p == [77, 77, 77, 255]), "{why}: the still picture");
        }
        // the same fault once more is not said again, and a file that is whole is taken up
        for (n, text, said) in [(5, "../town.day", 0), (6, "town.day", 0)] {
            std::fs::write(&day, SMALL).unwrap();
            std::fs::write(t.dir.0.join("town.txt"), format!("enlarge = whole\nday = {text}\n")).unwrap();
            at(EARLY + n * TRY_AGAIN);
            assert!(t.tick());
            t.show([(&mut s, (64, 40))]);
            assert!(t.seen(&s));
            t.show([(&mut s, (64, 40))]);
            assert_eq!(t.made(1).iter().flatten().count(), said);
            t.show([(&mut s, (64, 40))]);
        }
        assert!(t.desk.pixels().as_chunks::<4>().0.iter().any(|p| *p != [77, 77, 77, 255]), "it goes through the day now");
        t.desk.nothing_goes_on();
    }

    #[test]
    fn a_picture_that_was_away_for_a_moment_goes_on_with_the_day() {
        let mut t = Test::new("away");
        let mut s = t.screen(1);
        at(EARLY);
        t.up(&mut s);
        let away = t.dir.0.join("away.png");
        std::fs::rename(&t.picture, &away).unwrap();
        for (n, said) in [(1, 1), (2, 0)] {
            at(EARLY + n * 3600);
            assert!(t.tick(), "{n}");
            t.show([(&mut s, (64, 40))]);
            assert!(t.seen(&s), "{n}");
            t.show([(&mut s, (64, 40))]);
            assert_eq!(t.made(1).iter().flatten().count(), said, "{n}");
            t.show([(&mut s, (64, 40))]);
            assert_eq!(moment(&s), EARLY, "the light that was up stays");
            t.desk.nothing_goes_on();
        }
        std::fs::rename(&away, &t.picture).unwrap();
        at(EARLY + 3 * 3600);
        assert!(t.tick());
        t.show([(&mut s, (64, 40))]);
        assert!(t.seen(&s));
        t.show([(&mut s, (64, 40))]);
        assert_eq!(t.made(1), [None]);
        t.show([(&mut s, (64, 40))]);
        assert_eq!(moment(&s), EARLY + 3 * 3600);
        t.desk.nothing_goes_on();
    }

    /// Only its text file is away for a moment: a minute later it goes on. Without a day for good it is looked at once more, and then
    /// it is a photo for which nothing runs.
    #[test]
    fn a_text_file_that_was_away_for_a_moment_is_read_again() {
        let mut t = Test::new("text-away");
        let (mut one, mut two) = (t.screen(1), t.screen(2));
        at(EARLY);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
        t.made(2);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
        let mut goes_on = |t: &mut Test, time: i64| {
            at(time);
            let asks = t.tick();
            t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
            if asks {
                t.seen(&one);
                t.seen(&two);
                t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
                assert_eq!(t.made(2), [None, None]);
                t.show([(&mut one, (64, 40)), (&mut two, (128, 80))]);
                assert_eq!((moment(&one), moment(&two)), (time, time));
            }
            t.desk.nothing_goes_on();
            asks
        };
        let (text, away) = (t.dir.0.join("town.txt"), t.dir.0.join("away.txt"));
        std::fs::rename(&text, &away).unwrap();
        assert!(goes_on(&mut t, EARLY + 3600));
        assert!(!goes_on(&mut t, EARLY + 3659));
        std::fs::rename(&away, &text).unwrap();
        assert!(goes_on(&mut t, EARLY + 3660));
        assert!(goes_on(&mut t, EARLY + 7200), "it goes through the day again");
        std::fs::rename(&text, &away).unwrap();
        assert!(goes_on(&mut t, EARLY + 10800));
        assert!(goes_on(&mut t, EARLY + 10860));
        assert!(!goes_on(&mut t, EARLY + 14400), "a photo by now");
        assert_eq!(t.desk.walls.lights.again, None);
    }

    #[test]
    fn screens_that_are_told_one_after_the_other_share_one_light() {
        let mut t = Test::new("shared");
        let (mut one, mut two, mut three) = (t.screen(1), t.screen(2), t.screen(3));
        at(EARLY);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        t.made(2);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        at(EARLY + 3600);
        t.tick();
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        assert!(t.seen(&one));
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        at(EARLY + 3601);
        assert!(t.seen(&two) && t.seen(&three));
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        t.made(2);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        assert_eq!([&one, &two, &three].map(moment), [EARLY + 3600; 3]);
        assert_eq!(t.readings.load(Ordering::SeqCst), 2, "one reading for all three, at the start and now");
        // one that lies under a window has the other's at once: nothing is made for it, and its old light is never seen
        at(EARLY + 7200);
        t.tick();
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        assert!(t.seen(&two));
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        t.made(1);
        t.show([(&mut one, (64, 40)), (&mut two, (128, 80)), (&mut three, (128, 80))]);
        assert_eq!([&one, &two, &three].map(moment), [EARLY + 3600, EARLY + 7200, EARLY + 7200]);
        assert_eq!(t.desk.kept(), 2, "two of the same size share one picture");
        t.desk.nothing_goes_on();
    }
}
