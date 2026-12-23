//! What to do as the user stays away: a pure description of the timeline, so it can be tested without a screen.

/// One step of the away-timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// The falling characters (yggdrasil-splash --screensaver), until the user is back.
    Screensaver,
    Dim,
    /// The screen covered in black (an OLED's pixels are then off), the pointer hidden. Not the monitor's own power-off, which on
    /// some monitors and graphics cards looks like unplugging it (the screen goes, and its windows move to another).
    Blank,
    Lock,
    DisplayOff,
    Suspend,
    Hibernate,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Screensaver => "screensaver",
            Step::Dim => "dim",
            Step::Blank => "black-screen",
            Step::Lock => "lock",
            Step::DisplayOff => "display-off",
            Step::Suspend => "suspend",
            Step::Hibernate => "hibernate",
        }
    }
}

/// The settings: seconds of inactivity at which each step happens (0 = never), and whether the manager may act at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub act: bool,
    pub screensaver: u32,
    pub dim: u32,
    pub blank: u32,
    pub lock: u32,
    pub display_off: u32,
    pub suspend: u32,
    pub hibernate: u32,
    /// How bright the screen is while dimmed, in percent of normal (10 to 90).
    pub dim_level: u32,
    /// Keyboard (and other device) lights go off while the screen is dimmed, off or showing the screensaver.
    pub lights_off: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            act: false,
            screensaver: 0,
            dim: 0,
            blank: 0,
            lock: 0,
            display_off: 0,
            suspend: 0,
            hibernate: 0,
            dim_level: 30,
            lights_off: true,
        }
    }
}

impl Config {
    /// `key = value` lines; `#` starts a comment. Unknown keys and bad values are ignored (the default stays).
    pub fn parse(text: &str) -> Config {
        let mut c = Config::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let secs = v.parse::<u32>().ok();
            match k {
                "mode" => c.act = v == "act",
                "screensaver" => c.screensaver = secs.unwrap_or(c.screensaver),
                "dim" => c.dim = secs.unwrap_or(c.dim),
                "blank" => c.blank = secs.unwrap_or(c.blank),
                "lock" => c.lock = secs.unwrap_or(c.lock),
                "display_off" => c.display_off = secs.unwrap_or(c.display_off),
                "suspend" => c.suspend = secs.unwrap_or(c.suspend),
                "hibernate" => c.hibernate = secs.unwrap_or(c.hibernate),
                "dim_level" => c.dim_level = secs.unwrap_or(c.dim_level).clamp(10, 90),
                "lights_off" => c.lights_off = !matches!(v, "0" | "no" | "false"),
                _ => {}
            }
        }
        c
    }

    /// Every step that has a time, in the order it happens (ties keep the order screensaver, dim, black screen, lock, display-off, suspend).
    pub fn steps(&self) -> Vec<(u32, Step)> {
        let mut v: Vec<(u32, Step)> = [
            (self.screensaver, Step::Screensaver),
            (self.dim, Step::Dim),
            (self.blank, Step::Blank),
            (self.lock, Step::Lock),
            (self.display_off, Step::DisplayOff),
            (self.suspend, Step::Suspend),
            (self.hibernate, Step::Hibernate),
        ]
        .into_iter()
        .filter(|(s, _)| *s > 0)
        .collect();
        v.sort_by_key(|(s, _)| *s);
        v
    }
}

/// Steps that also put the keyboard lights out (the screen is dimmed, off or covered).
pub fn darkens(step: Step) -> bool {
    matches!(step, Step::Screensaver | Step::Dim | Step::Blank | Step::DisplayOff)
}

/// Steps that send the computer to sleep.
pub fn sleeps(step: Step) -> bool {
    matches!(step, Step::Suspend | Step::Hibernate)
}

/// Steps that hide the mouse pointer (it is drawn above everything, so a dimmed or black screen would keep it lit).
pub fn hides_pointer(step: Step) -> bool {
    matches!(step, Step::Dim | Step::Blank)
}

/// The inactivity marks the observer reports on, whatever the settings (seconds).
pub const OBSERVE_MARKS: [u32; 11] = [30, 60, 120, 180, 240, 300, 420, 600, 900, 1800, 3600];

/// All the marks to ask the compositor about: the observer's and the configured steps', sorted, without repeats.
pub fn marks(c: &Config) -> Vec<u32> {
    let mut m: Vec<u32> = OBSERVE_MARKS.to_vec();
    m.extend(c.steps().iter().map(|(s, _)| *s));
    m.sort_unstable();
    m.dedup();
    m
}

/// Steps that fall due at exactly this mark.
pub fn due_at(c: &Config, mark: u32) -> Vec<Step> {
    c.steps().into_iter().filter(|(s, _)| *s == mark).map(|(_, st)| st).collect()
}

/// The reason that yggdrasil-player (packages/player/src/main.rs, `MUSIC`) gives while it plays sound without a picture. The
/// computer must not go to sleep then, but nobody looks at the screen: it goes dark and locks as if nothing played.
const MUSIC: &str = "Music is playing";

/// Something that must stop a step from happening (a video playing, a download, a game): the logind inhibitors that block idle
/// (a video player or browser asks for this while a video plays) or sleep. A held-back dim happens as soon as the inhibitor goes.
/// From logind's list (what, who, why, mode, uid, pid): the locks that block idling or sleeping, as (who, what). Music's lock
/// (`MUSIC`) counts as one on sleep only.
pub fn blocking_inhibitors(list: Vec<(String, String, String, String, u32, u32)>) -> Vec<(String, String)> {
    list.into_iter()
        .filter(|(what, _, _, mode, _, _)| mode == "block" && (what.contains("idle") || what.contains("sleep")))
        .map(|(what, who, why, ..)| (who, if why == MUSIC { "sleep".to_string() } else { what }))
        .collect()
}

pub fn blocked_by_inhibitors(step: Step, what: &[&str]) -> bool {
    match step {
        Step::Screensaver | Step::Dim | Step::Blank | Step::Lock | Step::DisplayOff => what.iter().any(|w| w.contains("idle")),
        Step::Suspend | Step::Hibernate => what.iter().any(|w| w.contains("idle") || w.contains("sleep")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_screen_comes_after_dim() {
        let c = Config::parse("mode = act\ndim = 60\nblank = 300\n");
        assert_eq!(c.steps(), vec![(60, Step::Dim), (300, Step::Blank)]);
        assert!(hides_pointer(Step::Blank) && hides_pointer(Step::Dim) && !hides_pointer(Step::Lock));
        assert!(darkens(Step::Blank));
        assert!(blocked_by_inhibitors(Step::Blank, &["idle"]));
    }

    #[test]
    fn only_blocking_locks_hold_back_sleep() {
        let l = |what: &str, who: &str, mode: &str| (what.to_string(), who.to_string(), String::new(), mode.to_string(), 0, 0);
        let got = blocking_inhibitors(vec![
            l("sleep", "NetworkManager", "delay"),
            l("sleep", "UPower", "delay"),
            l("idle:sleep", "VLC", "block"),
            l("shutdown", "x", "block"),
        ]);
        assert_eq!(got, vec![("VLC".to_string(), "idle:sleep".to_string())]);
    }

    #[test]
    fn music_holds_back_sleep_and_nothing_else() {
        let l = |why: &str| ("idle".to_string(), "VLC".to_string(), why.to_string(), "block".to_string(), 0, 0);
        let held = |step, why: &str| {
            let got = blocking_inhibitors(vec![l(why)]);
            blocked_by_inhibitors(step, &got.iter().map(|(_, what)| what.as_str()).collect::<Vec<_>>())
        };
        for step in [Step::Screensaver, Step::Dim, Step::Blank, Step::Lock, Step::DisplayOff] {
            assert!(!held(step, "Music is playing") && held(step, "A video is playing"), "{step:?}");
        }
        for step in [Step::Suspend, Step::Hibernate] {
            assert!(held(step, "Music is playing") && held(step, "A video is playing"), "{step:?}");
        }
        // only these words: a browser that plays something may show a film
        assert!(held(Step::Lock, "Music is playing in a tab"));
    }

    #[test]
    fn parses_and_ignores_junk() {
        let c = Config::parse("# comment\nmode = act\ndim = 300  # five minutes\nlock = soon\nsuspend=1800\nbogus = 1\n");
        assert_eq!(
            c,
            Config {
                act: true,
                screensaver: 0,
                dim: 300,
                blank: 0,
                lock: 0,
                display_off: 0,
                suspend: 1800,
                hibernate: 0,
                dim_level: 30,
                lights_off: true
            }
        );
        let c = Config::parse("mode = act\nscreensaver = 180\ndim = 300\n");
        assert_eq!(c.steps(), vec![(180, Step::Screensaver), (300, Step::Dim)], "the screensaver first, then the dim over it");
        assert_eq!(Config::parse("dim_level = 5").dim_level, 10);
        assert_eq!(Config::parse("hibernate = 3600").hibernate, 3600);
        assert_eq!(Config::parse(""), Config::default());
        assert!(!Config::parse("mode = observe").act);
        assert!(!Config::parse("lights_off = 0").lights_off);
        assert!(Config::parse("lights_off = 1").lights_off);
    }

    #[test]
    fn steps_are_ordered_and_zero_means_never() {
        let c = Config { act: true, dim: 300, lock: 0, display_off: 600, suspend: 450, ..Config::default() };
        assert_eq!(c.steps(), vec![(300, Step::Dim), (450, Step::Suspend), (600, Step::DisplayOff)]);
        assert!(Config::default().steps().is_empty());
    }

    #[test]
    fn marks_include_the_settings_once() {
        let c = Config { act: false, dim: 300, lock: 301, ..Config::default() };
        let m = marks(&c);
        assert!(m.windows(2).all(|w| w[0] < w[1]), "sorted, no repeats");
        assert!(m.contains(&300) && m.contains(&301) && m.contains(&60));
        assert_eq!(due_at(&c, 300), vec![Step::Dim]);
        assert_eq!(due_at(&c, 301), vec![Step::Lock]);
        assert!(due_at(&c, 60).is_empty());
    }

    #[test]
    fn inhibitors_hold_back_every_step() {
        assert!(blocked_by_inhibitors(Step::Dim, &["idle"]));
        assert!(!blocked_by_inhibitors(Step::Dim, &["sleep"]));
        assert!(blocked_by_inhibitors(Step::Hibernate, &["sleep"]));
        assert!(blocked_by_inhibitors(Step::Lock, &["idle"]));
        assert!(blocked_by_inhibitors(Step::Suspend, &["sleep"]));
        assert!(!blocked_by_inhibitors(Step::Suspend, &["shutdown"]));
        assert!(!blocked_by_inhibitors(Step::Lock, &[]));
    }
}
