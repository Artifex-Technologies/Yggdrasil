//! Light or dark, and the accent, that go with the wallpaper (`style_from` and `accent_from` in appearance.conf; Match wallpaper in
//! Settings).
//! The file has the values in force, as ever; here they are found, and `ygg-theme apply --wallpaper` puts them there, as Settings has it
//! done for a choice by hand. That program changes only what still goes with the wallpaper then, so a click in between stands.
//!
//! - The accent is the picture's (yggdrasil_conf::wallcolours).
//! - The style goes by the sun with a picture that goes through the day and with the slideshow, by the light that was chosen for such a
//!   picture, and by how light the picture is with any other.
//!
//! It is looked at when a line comes, when the picture, its light or the slideshow is another one, at the start, and by one timer at the
//! next sunrise or sunset (none while nothing goes by the sun). That timer is on the wall clock: it is heard of after a sleep and when the
//! clock is set. Each time a thread finds out what is right and compares it with what is there; when both are the same, nothing is written
//! and nothing started. There is one thread at a time; what comes meanwhile is looked at after it, and it applies nothing that is out of
//! date. As with the wallpaper's own light, a change that comes by itself waits while a game runs; what a person has just chosen does not.

use crate::{slideshow, wallpaper, State};
use calloop::channel::Sender;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yggdrasil_conf::appearance::{self, Appearance};
use yggdrasil_conf::scheme::Rgb;
use yggdrasil_conf::wallcolours::{self, Found};
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_conf::wallpapers::Light;
use yggdrasil_daylight::{Day, Moment};

/// What the look goes by, but for the sun.
#[derive(Clone, Debug, PartialEq)]
struct Ask {
    picture: PathBuf,
    light: Light,
    slideshow: bool,
    style: bool,
    accent: bool,
}

/// What a thread found out.
#[derive(Debug, PartialEq)]
pub struct Done {
    /// The next sunrise or sunset, when the style goes by the sun.
    next: Option<i64>,
    /// The game for which a change waits.
    game: Option<u32>,
    /// The style and the accent that were in force when it ended; None: it broke off.
    is: Option<(bool, Rgb)>,
}

pub struct Follow {
    tell: Sender<Done>,
    /// What it goes by; None: nothing goes with the wallpaper.
    ask: Option<Ask>,
    /// The thread that is at it: set, to tell it that what it finds is out of date, and whether it is for something a person chose.
    busy: Option<(Arc<AtomicBool>, bool)>,
    /// To be looked at once more after that thread, and whether for something a person chose.
    again: Option<bool>,
    timer: Option<(slideshow::Timer, calloop::RegistrationToken)>,
    game: Option<u32>,
    /// What was in force when the last thread ended.
    is: Option<(bool, Rgb)>,
}

impl Follow {
    pub fn new(tell: Sender<Done>) -> Follow {
        Follow { tell, ask: None, busy: None, again: None, timer: None, game: None, is: None }
    }
}

/// What the look is to be; None: that part is left as it is.
#[derive(Debug, Default, PartialEq)]
struct Want {
    dark: Option<bool>,
    /// The inner None: the accent there is when none was chosen.
    accent: Option<Option<Rgb>>,
    next: Option<i64>,
}

impl Ask {
    /// `found`: what the picture's points give, asked for only when it is needed.
    fn want(&self, now: &Moment, found: impl FnOnce() -> Option<Found>) -> Want {
        let facts = Facts::of(&self.picture);
        // (a picture whose day file is of no use stays as it is, day and night)
        let lives = self.style && !facts.day.is_empty() && Day::beside(&self.picture, &facts.day).is_ok();
        let sun = (self.style && (self.slideshow || lives && self.light == Light::Follows)).then(|| now.sun());
        let said = wallcolours::said(&facts);
        let found = if self.style && sun.is_none() && !lives || self.accent && said.is_none() { found() } else { None };
        let dark = match sun {
            Some((up, _)) => Some(!up),
            None if lives => Some(self.light != Light::Day),
            None => found.map(|f| !f.light),
        };
        let accent = said.map(Some).or(found.map(|f| f.accent));
        Want { dark: dark.filter(|_| self.style), accent: accent.filter(|_| self.accent), next: sun.map(|(_, next)| next) }
    }
}

impl Want {
    /// What ygg-theme is to be told; None when the look is right already.
    fn args(&self, was: &Appearance) -> Option<Vec<String>> {
        let dark = self.dark.filter(|_| was.style_follows);
        let accent = self.accent.filter(|_| was.accent_follows);
        let is = Appearance { dark: dark.unwrap_or(was.dark), accent: accent.unwrap_or(was.accent), ..*was };
        if (is.dark, is.accent()) == (was.dark, was.accent()) {
            return None;
        }
        let mut args = vec!["apply".into(), "--wallpaper".into()];
        if let Some(dark) = dark {
            args.push(if dark { "--dark" } else { "--light" }.into());
        }
        if let Some(accent) = accent {
            args.extend(["--accent".into(), accent.map_or("usual".into(), |[r, g, b]| format!("{r},{g},{b}"))]);
        }
        Some(args)
    }
}

/// How long one of the programs may take: ygg-theme waits up to 20 seconds for each of those that it starts.
const LONGEST: Duration = Duration::from_secs(60);

/// Whether the program ends well; one that hangs is ended, or nothing would go with the wallpaper any more.
fn ends_well(child: &mut std::process::Child, longest: Duration) -> bool {
    let until = Instant::now() + longest;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// The thread's work. `old`: what it finds is out of date.
fn work(ask: &Ask, by_hand: bool, old: &AtomicBool) -> Done {
    let now = Moment::now();
    let old = || old.load(Ordering::Acquire);
    let found = || {
        let mut turn = None;
        let points = || wallpaper::decoded(&ask.picture, &old).map(|(points, its)| (points, turn = Some(its)).0);
        wallcolours::found(&ask.picture, points)
    };
    // (a decoder's mistake: a picture that cannot be read. The sun still counts)
    let want = ask.want(&now, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(found)).ok().flatten());
    // (by this computer's own clock, which the timer goes by)
    let next = want.next.map(|next| slideshow::now() + (next - now.time));
    let was = appearance::load();
    let Some(args) = want.args(&was) else { return Done { next, game: None, is: values(&was) } };
    let game = if by_hand { None } else { slideshow::game().map(|g| g.pid) };
    if game.is_some() || old() {
        return Done { next, game, is: values(&was) };
    }
    let run = |program: &str, args: &[&str]| {
        let started = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
        started.is_ok_and(|mut child| ends_well(&mut child, LONGEST))
    };
    if !run("ygg-theme", &args.iter().map(String::as_str).collect::<Vec<_>>()) {
        eprintln!("yggdrasil-panel: the look does not go with the wallpaper: ygg-theme {} failed", args.join(" "));
    }
    // the icons that have the accent or the style in them, as after a choice in Settings
    let is = appearance::load();
    if (is.dark, is.accent()) != (was.dark, was.accent()) {
        run("liki-minos-icon", &[]);
    }
    if is.accent() != was.accent() {
        run("liki-build", &["--rebuild"]);
    }
    Done { next, game: None, is: values(&is) }
}

fn values(look: &Appearance) -> Option<(bool, Rgb)> {
    Some((look.dark, look.accent()))
}

impl State {
    /// The lines in appearance.conf, the picture, its light or the slideshow may be others now. `by_hand`: a person chose it.
    pub fn look_goes_by(&mut self, by_hand: bool) {
        let look = appearance::load();
        let conf = &self.model.fylgja.wall_conf;
        let ours = self.model.conf.own_wallpaper || yggdrasil_conf::own_session();
        let picture = self.model.fylgja.wall_current.clone().filter(|_| ours && (look.style_follows || look.accent_follows));
        let ask = picture.map(|picture| Ask {
            light: conf.light(&picture),
            slideshow: conf.slideshow,
            style: look.style_follows,
            accent: look.accent_follows,
            picture,
        });
        // (the same, and another look: something was chosen by hand and Match wallpaper again before this was looked at)
        let other = self.follow.is.is_some() && self.follow.is != values(&look);
        if ask == self.follow.ask && (self.follow.busy.is_some() || !other) {
            return;
        }
        self.follow.ask = ask;
        self.look_again(by_hand);
    }

    /// The time or the place may be another one: a sunrise or a sunset, a clock that was set.
    pub fn look_at_the_sun(&mut self) {
        if self.follow.ask.as_ref().is_some_and(|a| a.style) {
            self.look_again(false);
        }
    }

    /// A window has come or gone, or a minute has: is the game over for which a change waits?
    pub fn look_after_the_game(&mut self) {
        if self.follow.game.is_some_and(|pid| !slideshow::runs(pid)) {
            self.look_again(false);
        }
    }

    fn look_again(&mut self, by_hand: bool) {
        self.follow.game = None;
        let Some(ask) = self.follow.ask.clone() else {
            self.follow.again = None;
            if let Some((old, _)) = &self.follow.busy {
                old.store(true, Ordering::Release);
            }
            return self.look_timer(None);
        };
        if let Some((old, hand)) = &self.follow.busy {
            old.store(true, Ordering::Release);
            // (what the thread was at may not have been done yet)
            self.follow.again = Some(by_hand || *hand || self.follow.again == Some(true));
            return;
        }
        let (old, tell) = (Arc::new(AtomicBool::new(false)), self.follow.tell.clone());
        let out_of_date = old.clone();
        // (as much stack as the main thread has: resvg goes through an SVG's groups one inside the other)
        let thread = std::thread::Builder::new().name("look".into()).stack_size(8 << 20).spawn(move || {
            let work = std::panic::AssertUnwindSafe(|| work(&ask, by_hand, &out_of_date));
            // (a decoder's mistake: the look stays as it is)
            let done = std::panic::catch_unwind(work).unwrap_or(Done { next: None, game: None, is: None });
            // SAFETY: it only gives freed memory back to the system
            unsafe { libc::malloc_trim(0) };
            let _ = tell.send(done);
        });
        self.follow.busy = thread.is_ok().then_some((old, by_hand));
    }

    /// The thread has ended.
    pub fn look_done(&mut self, done: Done) {
        self.follow.busy = None;
        self.follow.is = done.is;
        if let Some(by_hand) = self.follow.again.take() {
            return self.look_again(by_hand);
        }
        if self.follow.ask.is_some() {
            self.follow.game = done.game;
            self.look_timer(done.next);
            // (what came while the thread was ending)
            if done.is.is_some() && done.is != values(&appearance::load()) {
                self.look_again(true);
            }
        }
    }

    /// Sets the timer; None: there is none.
    fn look_timer(&mut self, at: Option<i64>) {
        match at {
            Some(at) => {
                if self.follow.timer.is_none() {
                    self.follow.timer = self.wall_clock_timer(State::look_at_the_sun);
                }
                if let Some((timer, _)) = &self.follow.timer {
                    timer.arm(at);
                }
            }
            None => {
                if let (Some((_, token)), Some(h)) = (self.follow.timer.take(), &self.handle) {
                    h.remove(token);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallpaper::tests::Dir;
    use yggdrasil_daylight::sky::Place;

    /// 24 October 2026: midnight and noon by universal time, and Athens' sunset between the two.
    const MIDNIGHT: i64 = 1_792_800_000;
    const NOON: i64 = MIDNIGHT + 43_200;

    fn at(time: i64, lat: f64) -> Moment {
        Moment { time, place: Place::new(lat, 23.73).unwrap(), hours: 0.0 }
    }

    fn ask(picture: &std::path::Path) -> Ask {
        Ask { picture: picture.into(), light: Light::Follows, slideshow: false, style: true, accent: true }
    }

    const BRIGHT: Option<Found> = Some(Found { accent: Some([200, 60, 40]), light: true });

    #[test]
    fn a_program_that_hangs_is_ended() {
        let start = |line: &str| Command::new("/bin/sh").args(["-c", line]).spawn().unwrap();
        assert!(ends_well(&mut start("exit 0"), LONGEST));
        assert!(!ends_well(&mut start("exit 1"), LONGEST));
        let mut hangs = start("exec sleep 1000");
        assert!(!ends_well(&mut hangs, Duration::from_millis(50)));
        assert!(hangs.try_wait().unwrap().is_some(), "it is gone");
    }

    #[test]
    fn an_ordinary_picture_goes_by_its_own_brightness() {
        let dir = Dir::new("look-plain");
        let ask = ask(&dir.0.join("photo.png"));
        let want = ask.want(&at(MIDNIGHT, 37.98), || BRIGHT);
        assert_eq!(want, Want { dark: Some(false), accent: Some(Some([200, 60, 40])), next: None }, "light at midnight");
        let grey = Some(Found { accent: None, light: false });
        assert_eq!(ask.want(&at(NOON, 37.98), || grey), Want { dark: Some(true), accent: Some(None), next: None }, "the usual accent");
        // one that cannot be read changes nothing
        assert_eq!(ask.want(&at(NOON, 37.98), || None), Want::default());
        // each part alone
        assert_eq!(Ask { accent: false, ..ask.clone() }.want(&at(NOON, 37.98), || BRIGHT), Want { dark: Some(false), ..Want::default() });
        let accent = Ask { style: false, ..ask }.want(&at(NOON, 37.98), || BRIGHT);
        assert_eq!(accent, Want { accent: Some(Some([200, 60, 40])), ..Want::default() });
    }

    #[test]
    fn a_living_picture_and_the_slideshow_go_by_the_sun() {
        let dir = Dir::new("look-living");
        let picture = dir.0.join("isle.png");
        std::fs::write(dir.0.join("isle.txt"), "accent = #ffc6d6\nstrong = #b5483c\nday = isle.day\n").unwrap();
        std::fs::write(dir.0.join("isle.day"), include_bytes!("../../daylight/tests/daylight/small.day")).unwrap();
        // (as large as the day file says)
        let (w, h) = yggdrasil_daylight::Day::open(&dir.0.join("isle.day")).unwrap().size();
        let mut png = png::Encoder::new(std::fs::File::create(&picture).unwrap(), w as u32, h as u32);
        png.set_color(png::ColorType::Grayscale);
        png.write_header().unwrap().write_image_data(&vec![0; w * h]).unwrap();
        let ask = ask(&picture);
        let not_read = || -> Option<Found> { panic!("the picture is read") };
        let (day, night) = (ask.want(&at(NOON, 37.98), not_read), ask.want(&at(MIDNIGHT, 37.98), not_read));
        assert_eq!((day.dark, night.dark), (Some(false), Some(true)));
        assert_eq!(day.accent, Some(Some([0xb5, 0x48, 0x3c])), "its text file's");
        assert!((NOON + 3 * 3600..NOON + 5 * 3600).contains(&day.next.unwrap()), "sunset");
        assert!((MIDNIGHT + 4 * 3600..MIDNIGHT + 5 * 3600).contains(&night.next.unwrap()), "sunrise");
        // a light that was chosen for it says it, at any hour
        for (light, dark) in [(Light::Day, false), (Light::Sunrise, true), (Light::Sunset, true), (Light::Night, true)] {
            for time in [NOON, MIDNIGHT] {
                let want = Ask { light, ..ask.clone() }.want(&at(time, 37.98), not_read);
                assert_eq!((want.dark, want.next), (Some(dark), None), "{light:?}");
            }
        }
        // with the slideshow it is the sun, whatever the picture and its light
        let show = Ask { light: Light::Day, slideshow: true, ..ask.clone() };
        assert_eq!(show.want(&at(MIDNIGHT, 37.98), not_read).dark, Some(true));
        let plain = Ask { slideshow: true, accent: false, ..super::tests::ask(&dir.0.join("photo.png")) };
        assert_eq!(
            (plain.want(&at(MIDNIGHT, 37.98), not_read).dark, plain.want(&at(NOON, 37.98), not_read).dark),
            (Some(true), Some(false))
        );
        // the accent alone needs no sun
        assert_eq!(Ask { style: false, ..ask.clone() }.want(&at(NOON, 37.98), not_read).next, None);
        // in the far north in June the sun does not set
        let june = MIDNIGHT - 125 * 86_400;
        assert_eq!((0..24).map(|h| ask.want(&at(june + h * 3600, 78.2), not_read).dark).collect::<Vec<_>>(), [Some(false); 24]);
        // a day file that cannot be used: the desktop shows the picture as it is, and its brightness counts
        std::fs::write(dir.0.join("isle.day"), "x").unwrap();
        assert_eq!((ask.want(&at(MIDNIGHT, 37.98), || BRIGHT).dark, ask.want(&at(MIDNIGHT, 37.98), || BRIGHT).next), (Some(false), None));
    }

    #[test]
    fn only_what_goes_with_the_wallpaper_and_is_another_one_is_applied() {
        let both = Appearance { style_follows: true, accent_follows: true, accent: Some([1, 2, 3]), ..Appearance::default() };
        let want = |dark: bool, accent| Want { dark: Some(dark), accent: Some(accent), next: None };
        let args = |want: Want, was: &Appearance| want.args(was).map(|a| a.join(" "));
        assert_eq!(args(want(true, Some([1, 2, 3])), &both), None, "it is right already");
        assert_eq!(args(want(false, Some([1, 2, 3])), &both).as_deref(), Some("apply --wallpaper --light --accent 1,2,3"));
        assert_eq!(args(want(true, None), &both).as_deref(), Some("apply --wallpaper --dark --accent usual"));
        // the usual accent, said as a color, is the same accent
        let usual = Appearance { accent: None, ..both };
        assert_eq!(args(want(true, Some(usual.accent())), &usual), None);
        // a part that was chosen by hand meanwhile is not touched
        let style = Appearance { accent_follows: false, ..both };
        assert_eq!(args(want(true, None), &style), None);
        assert_eq!(args(want(false, None), &style).as_deref(), Some("apply --wallpaper --light"));
        assert_eq!(args(want(false, None), &Appearance { style_follows: false, accent_follows: false, ..both }), None);
        assert_eq!(args(Want::default(), &both), None);
    }
}
