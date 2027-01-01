//! The main display: the screen the dock lives on, where notifications pop up and where the start menu, the on-screen volume and
//! the other panels open when nothing says otherwise. The top bar and the wallpaper are on every screen either way.
//!
//! The compositor does not choose a main screen, so the screen at the top left of the space is the
//! main one until another is chosen in Settings > Displays ("Make main"). The choice is kept in `~/.config/yggdrasil/display.conf`
//! by the monitor's maker and model, so it follows the monitor to another port; the connector name it was on only decides between
//! two monitors of the same make and model. When the chosen monitor is not connected, the top-left screen is the main one again.
//!
//!   # The main display (Settings > Displays).
//!   main_make = Example Display
//!   main_model = UW34
//!   main_connector = DP-1
//!
//! No file (or an empty choice): the top-left screen. The panel watches the file and the screens and moves the dock at once.
//!
//! One more line, written by hand for now: `tearing = off` keeps full screen games that ask for tearing (asynchronous page flips)
//! at the vblank; without it they may tear (`tearing_allowed`). The compositor reads it again as the file changes. Saving the main
//! display keeps it, and any other line it does not own.

use std::path::PathBuf;

/// The chosen main display, as the monitor tells its maker and model, and the connector it was on when chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MainDisplay {
    pub make: String,
    pub model: String,
    pub connector: String,
}

/// A connected screen as the choice is matched against it: its connector name, maker and model (empty when the compositor did
/// not say), and its top-left corner in the space of all screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen<'a> {
    pub connector: &'a str,
    pub make: &'a str,
    pub model: &'a str,
    pub x: i32,
    pub y: i32,
}

/// The most a scale is moved to cover a screen (`covering_scale`), in 120ths: half a step of those Settings offers, so the moved one
/// is still nearest to the one chosen.
const SCALE_MOVES: i32 = 15;

/// The scale a screen of `size` pixels is drawn at when `asked` is chosen for it. Programs are told a screen's size in whole points
/// and a scale in 120ths: at 1.75 a screen 1280 pixels wide is 731 points, and 731 points are 1279 pixels, so its last column
/// belonged to nobody. Where that is so, the nearest 120th at which the points cover every pixel both ways (212/120 for 1280x720);
/// everywhere else, and where none is near, `asked` itself.
pub fn covering_scale(asked: f64, size: (i32, i32)) -> f64 {
    let covers = |s: f64| [size.0, size.1].iter().all(|&px| ((px as f64 / s).round() * s).round() >= px as f64);
    if !asked.is_finite() || asked <= 0.0 || covers(asked) {
        return asked;
    }
    let near = (asked * 120.0).round() as i32;
    (near - SCALE_MOVES..=near + SCALE_MOVES)
        .map(|n| n as f64 / 120.0)
        .filter(|s| *s > 0.0 && covers(*s))
        .min_by(|a, b| (a - asked).abs().total_cmp(&(b - asked).abs()))
        .unwrap_or(asked)
}

/// The scale chosen for a screen of `size` pixels that is drawn at `scale`: the quarter step that `covering_scale` moved there (1.75
/// for 212/120 at 1280x720), else `scale` itself. Settings names and saves this one.
pub fn chosen_scale(scale: f64, size: (i32, i32)) -> f64 {
    let step = (scale * 4.0).round() / 4.0;
    if (covering_scale(step, size) - scale).abs() < 1e-6 {
        step
    } else {
        scale
    }
}

/// The file's name in the config folder (the panel watches the folder for it).
pub const FILE: &str = "display.conf";

pub fn path() -> PathBuf {
    crate::dirs::config().join(FILE)
}

/// One line of text for the file: no line breaks or other control characters, no surrounding spaces.
fn clean(v: &str) -> String {
    v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

impl MainDisplay {
    /// Nothing to match on: no choice.
    pub fn is_empty(&self) -> bool {
        self.make.is_empty() && self.model.is_empty() && self.connector.is_empty()
    }

    /// The choice for a screen as it is seen now.
    pub fn of(s: &Seen) -> MainDisplay {
        MainDisplay { make: clean(s.make), model: clean(s.model), connector: clean(s.connector) }
    }

    pub fn parse(text: &str) -> Option<MainDisplay> {
        let mut c = MainDisplay::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = clean(v);
            match k.trim() {
                "main_make" => c.make = v,
                "main_model" => c.model = v,
                "main_connector" => c.connector = v,
                _ => {}
            }
        }
        (!c.is_empty()).then_some(c)
    }

    /// The choice as the file has it: its keys and their values.
    fn keys(&self) -> [(&'static str, String); 3] {
        [("main_make", clean(&self.make)), ("main_model", clean(&self.model)), ("main_connector", clean(&self.connector))]
    }
}

/// The saved choice; None when there is none (the top-left screen is the main one).
pub fn load() -> Option<MainDisplay> {
    MainDisplay::parse(&crate::conffile::text(&path()))
}

const HEAD: &str = "# The main display (Settings > Displays): the dock, notifications and the start menu are there.";

/// Keeps the choice; the file's other lines stay as they were.
pub fn save(c: &MainDisplay) -> std::io::Result<()> {
    crate::conffile::change(&path(), |old| with(old, c))
}

fn with(old: &[u8], c: &MainDisplay) -> Vec<u8> {
    crate::conffile::set(old, HEAD, &c.keys(), |k| k)
}

/// Whether full screen games that ask may tear: true unless the file says `tearing = off` (or no, false, 0).
pub fn tearing_allowed(text: &str) -> bool {
    !text
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .any(|(k, v)| k.trim() == "tearing" && matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "no" | "false" | "0"))
}

/// `tearing_allowed` of the file as it is now (no file: allowed).
pub fn load_tearing() -> bool {
    tearing_allowed(&crate::conffile::text(&path()))
}

/// Which of the connected screens is the main one (its place in `screens`): the chosen monitor when it is connected (`chosen`),
/// else a laptop's own screen (`internal`), else the one at the top left of the space (left first, then up). None only when
/// there is no screen.
pub fn pick(choice: Option<&MainDisplay>, screens: &[Seen]) -> Option<usize> {
    choice
        .and_then(|c| chosen(c, screens))
        .or_else(|| top_left(screens, (0..screens.len()).filter(|&i| internal(screens[i].connector))))
        .or_else(|| top_left(screens, 0..screens.len()))
}

/// A laptop's own screen (an embedded DisplayPort, LVDS or DSI panel): with nothing chosen it is display 1, the main one,
/// whatever else is plugged in and wherever that is placed. The compositor and the panel both go by `pick`, so the main
/// screen and the dock agree (after the lid is opened again, too).
pub fn internal(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| connector.starts_with(p))
}

/// The chosen monitor among the connected screens, when it is one of them: by maker and model, and the connector it was on
/// decides between two alike (else the one further left). A choice saved without maker and model (a compositor that did not
/// say) is matched by its connector.
pub fn chosen(c: &MainDisplay, screens: &[Seen]) -> Option<usize> {
    if c.is_empty() {
        return None;
    }
    let by_name = c.make.is_empty() && c.model.is_empty();
    let alike: Vec<usize> = (0..screens.len())
        .filter(|&i| {
            let s = &screens[i];
            if by_name {
                s.connector == c.connector
            } else {
                s.make.trim() == c.make && s.model.trim() == c.model
            }
        })
        .collect();
    alike.iter().copied().find(|&i| screens[i].connector == c.connector).or_else(|| top_left(screens, alike.iter().copied()))
}

fn top_left(screens: &[Seen], among: impl Iterator<Item = usize>) -> Option<usize> {
    among.min_by_key(|&i| (screens[i].x, screens[i].y, i))
}

// ---------------------------------------------------------------- the login screen's copy
//
// The login screen runs as the `greeter` account and cannot read anyone's home folder, so the session hands it the choice:
// at each sign-in, and when the choice changes, the panel runs `pkexec /usr/lib/yggdrasil/greeter-display MAKE MODEL CONNECTOR`
// (polkit action org.yggdrasil.greeter.main-display: yes for whoever is signed in at this computer, no for anyone else), which
// writes this file as root, readable by all. It holds only the three values; the most recent sign-in's choice wins, and a
// sign-in without a choice leaves it as it is. The login screen treats it as untrusted: anything odd and it is not used.

/// Where the login screen's copy is kept (the folder is root's, 0755; the file 0644).
pub const SYSTEM_PATH: &str = "/var/lib/yggdrasil/greeter/display.conf";
/// The most bytes the copy may have: three short lines and a comment.
pub const SYSTEM_MAX: usize = 1024;
/// The most characters a maker's or model's name may have (EDID names are 13; the PNP list's makers are longer).
const NAME_MAX: usize = 64;

/// A maker's or model's name as the copy may hold it: 1 to 64 printable characters (ASCII, or letters and digits of other
/// scripts), no control or invisible formatting characters, no spaces around it.
fn system_name_ok(v: &str) -> bool {
    let n = v.chars().count();
    (1..=NAME_MAX).contains(&n)
        && v.trim() == v
        && v.chars().all(|c| c == ' ' || c.is_ascii_graphic() || (!c.is_ascii() && c.is_alphanumeric()))
}

/// A connector's name as the kernel and the compositors give it: DP-1, HDMI-A-1, eDP-1, HEADLESS-2.
fn system_connector_ok(v: &str) -> bool {
    (1..=32).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A choice the copy can hold: a maker and a model (and a connector, or none), or a connector alone.
fn system_ok(c: &MainDisplay) -> bool {
    let named = !c.make.is_empty() || !c.model.is_empty();
    (!named || (system_name_ok(&c.make) && system_name_ok(&c.model)))
        && (c.connector.is_empty() || system_connector_ok(&c.connector))
        && !c.is_empty()
}

/// Reads the copy strictly: only comment lines, blank lines and `main_make`, `main_model`, `main_connector` (each at most once),
/// with values that pass the checks above. Anything else, and the whole file is ignored (None).
pub fn parse_system(text: &str) -> Option<MainDisplay> {
    if text.len() > SYSTEM_MAX {
        return None;
    }
    let mut c = MainDisplay::default();
    let mut seen = [false; 3];
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim_matches(' ').is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line.split_once('=')?;
        let (k, v) = (k.trim_matches(' '), v.trim_matches(' '));
        let i = ["main_make", "main_model", "main_connector"].iter().position(|x| *x == k)?;
        if std::mem::replace(&mut seen[i], true) {
            return None;
        }
        *[&mut c.make, &mut c.model, &mut c.connector][i] = v.to_string();
    }
    system_ok(&c).then_some(c)
}

/// The copy's text for a choice; None when the choice could not be read back by `parse_system` (it is then not written).
pub fn system_text(c: &MainDisplay) -> Option<String> {
    let t = format!(
        "# The main display at the login screen, from the latest sign-in (written by /usr/lib/yggdrasil/greeter-display)\n\
         main_make = {}\nmain_model = {}\nmain_connector = {}\n",
        c.make, c.model, c.connector
    );
    (parse_system(&t).as_ref() == Some(c)).then_some(t)
}

/// The root helper that writes the copy (packages/lock, through pkexec).
pub const SYSTEM_HELPER: &str = "/usr/lib/yggdrasil/greeter-display";

/// What the session runs so the login screen's copy holds this account's choice (`pkexec` and the helper with the three values),
/// given what the copy holds now. None when there is nothing to do: no choice (another account's stays), the copy holds it
/// already, or it is a choice the copy could not hold.
pub fn share_command(choice: Option<&MainDisplay>, copy: Option<&MainDisplay>) -> Option<Vec<String>> {
    let c = choice.filter(|c| copy != Some(*c) && system_text(c).is_some())?;
    Some(vec!["pkexec".into(), SYSTEM_HELPER.into(), c.make.clone(), c.model.clone(), c.connector.clone()])
}

/// Reads the copy at `path` when it can be trusted: a plain file (never through a link, never a pipe that would block),
/// owned by `owner` (root, for the real one), writable by nobody else, no bigger than SYSTEM_MAX. Else None.
pub fn load_system(path: &std::path::Path, owner: u32) -> Option<MainDisplay> {
    parse_system(&read_trusted(path, owner, SYSTEM_MAX)?)
}

/// A file the login screen may trust: a plain file (never through a link, never a pipe that would block), owned by `owner`,
/// writable by nobody else, at most `max` bytes, UTF-8. Else None. (The login screen's copies: this one and greeter.rs.)
pub(crate) fn read_trusted(path: &std::path::Path, owner: u32, max: usize) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.uid() != owner || m.mode() & 0o022 != 0 || m.len() > max as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity(m.len() as usize);
    f.take(max as u64 + 1).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The screens people have: laptops', monitors', televisions', and turned ones.
    const SIZES: [(i32, i32); 32] = [
        (800, 600),
        (1024, 768),
        (1280, 720),
        (1280, 800),
        (800, 1280),
        (1280, 1024),
        (1366, 768),
        (1440, 900),
        (1600, 900),
        (1600, 1200),
        (1680, 1050),
        (1920, 1080),
        (1080, 1920),
        (1920, 1200),
        (1920, 1280),
        (2160, 1440),
        (2240, 1400),
        (2256, 1504),
        (2560, 1080),
        (2560, 1440),
        (2560, 1600),
        (2560, 2880),
        (2880, 1800),
        (2880, 1920),
        (3000, 2000),
        (3072, 1920),
        (3440, 1440),
        (3840, 1600),
        (3840, 2160),
        (3840, 2400),
        (5120, 1440),
        (5120, 2880),
    ];

    #[test]
    fn whole_points_cover_every_pixel_at_every_scale() {
        // what Settings offers, and the larger ones a small sharp screen starts with
        for step in 4..=12 {
            let chosen = f64::from(step) / 4.0;
            for size in SIZES {
                let drawn = covering_scale(chosen, size);
                for px in [size.0, size.1] {
                    let points = (f64::from(px) / drawn).round();
                    assert!((points * drawn).round() >= f64::from(px), "{chosen} on {size:?}: {points} points at {drawn}");
                }
                // it stays near, is one that programs can be told, and is known again for the one chosen
                assert!(drawn == chosen || (drawn * 120.0 - (drawn * 120.0).round()).abs() < 1e-9, "{chosen} on {size:?}: {drawn}");
                assert!((drawn - chosen).abs() < if chosen > 2.0 { 0.1 } else { 0.02 }, "{chosen} on {size:?}: {drawn}");
                assert_eq!(chosen_scale(drawn, size), chosen, "{size:?}");
                assert_eq!(covering_scale(drawn, size), drawn, "{size:?}: not moved again");
            }
        }
        // the four sizes it was seen on; nothing else of what Settings offers moves there
        let moved = [((1280, 720), 212), ((1280, 800), 211), ((2256, 1504), 208), ((3840, 2400), 209)];
        for (size, n) in moved {
            assert_eq!(covering_scale(1.75, size), f64::from(n) / 120.0);
            assert!([1.0, 1.25, 1.5, 2.0].iter().all(|s| covering_scale(*s, size) == *s));
        }
        assert_eq!(covering_scale(1.75, (1920, 1080)), 1.75);
        // one that a program or a hand-written file asked for keeps its own name, and nonsense stays nonsense
        assert_eq!(chosen_scale(1.1, (1920, 1080)), 1.1);
        assert_eq!(chosen_scale(1.75, (1280, 720)), 1.75, "a compositor that does not move it");
        assert_eq!((covering_scale(0.0, (1280, 720)), covering_scale(-1.0, (1280, 720))), (0.0, -1.0));
        assert!(covering_scale(f64::NAN, (1280, 720)).is_nan());
        assert_eq!(covering_scale(1.75, (0, 0)), 1.75);
    }

    #[test]
    fn tearing_is_allowed_unless_the_file_switches_it_off() {
        assert!(tearing_allowed(""));
        assert!(tearing_allowed("main_make = A\ntearing = on\n"));
        for off in ["tearing = off", "tearing=OFF", "  tearing = no  ", "tearing = false", "tearing = 0"] {
            assert!(!tearing_allowed(&format!("main_make = A\n{off}\n")), "{off}");
        }
        // a comment is not a line of the file
        assert!(tearing_allowed("# tearing = off\n"));
    }

    #[test]
    fn saving_the_main_display_keeps_the_lines_it_does_not_own() {
        let old = "# The main display (Settings > Displays): old\nmain_make = A\nmain_model = B\nmain_connector = DP-1\n\
                   tearing = off\n# my note\n";
        let c = MainDisplay { make: "C".into(), model: "D".into(), connector: "HDMI-A-1".into() };
        let new = String::from_utf8(with(old.as_bytes(), &c)).unwrap();
        assert_eq!(MainDisplay::parse(&new), Some(c));
        assert!(!tearing_allowed(&new));
        assert!(new.contains("# my note\n"));
        assert_eq!(new.matches("main_make").count(), 1);
        assert_eq!(new.matches("# The main display").count(), 1);
    }

    /// The file of a choice that is the first thing saved.
    fn first(c: &MainDisplay) -> String {
        String::from_utf8(with(b"", c)).unwrap()
    }

    // made-up monitors: a wide one and a tall one
    fn wide(connector: &str, x: i32) -> Seen<'_> {
        Seen { connector, make: "Example Display", model: "UW34", x, y: 0 }
    }
    fn tall(connector: &str, x: i32) -> Seen<'_> {
        Seen { connector, make: "Sample Screens", model: "Tall27", x, y: 0 }
    }

    #[test]
    fn with_no_choice_the_top_left_screen_is_main() {
        assert_eq!(pick(None, &[tall("DP-3", 3440), wide("DP-1", 0)]), Some(1));
        let above = Seen { y: -1440, ..wide("DP-2", 0) };
        assert_eq!(pick(None, &[wide("DP-1", 0), above]), Some(1), "the same x: the higher one");
        assert_eq!(pick(None, &[Seen { x: -1920, ..tall("HDMI-A-1", 0) }, wide("DP-1", 0)]), Some(0), "left first");
        assert_eq!(pick(None, &[]), None);
        // a laptop's own screen is main with nothing chosen, even when a monitor sits further left
        assert_eq!(pick(None, &[wide("HDMI-A-1", -2560), wide("eDP-1", 0)]), Some(1), "the laptop's screen first");
        assert_eq!(pick(None, &[wide("HDMI-A-1", 1536), wide("eDP-1", 0)]), Some(1));
        assert_eq!(pick(None, &[wide("DP-1", 0), wide("HDMI-A-1", 1920)]), Some(0), "no laptop screen: the left one");
        assert!(internal("eDP-1") && internal("LVDS-1") && internal("DSI-1") && !internal("DP-1") && !internal("HDMI-A-1"));
        assert_eq!(pick(Some(&MainDisplay::default()), &[tall("DP-3", 3440), wide("DP-1", 0)]), Some(1), "an empty choice is none");
    }

    #[test]
    fn the_choice_is_kept() {
        let screens = [wide("DP-1", 0), tall("DP-3", 3440)];
        let c = MainDisplay::of(&screens[1]);
        assert_eq!(pick(Some(&c), &screens), Some(1));
        let back = MainDisplay::parse(&first(&c)).unwrap();
        assert_eq!(back, c, "saved and read again");
        assert_eq!(pick(Some(&back), &screens), Some(1));
    }

    #[test]
    fn a_missing_screen_falls_back_to_the_top_left() {
        let c = MainDisplay::of(&tall("DP-3", 3440));
        assert_eq!(pick(Some(&c), &[wide("DP-1", 0)]), Some(0), "the chosen monitor is unplugged");
        let other = Seen { make: "Another Maker", ..tall("DP-3", 3440) };
        assert_eq!(pick(Some(&c), &[wide("DP-1", 0), other]), Some(0), "another monitor on its port is not it");
        assert_eq!(pick(Some(&c), &[]), None);
        assert_eq!(chosen(&c, &[wide("DP-1", 0)]), None, "not chosen: the fallback is pick's");
    }

    #[test]
    fn the_choice_moves_with_replugging() {
        let c = MainDisplay::of(&tall("DP-3", 3440));
        assert_eq!(pick(Some(&c), &[wide("DP-1", 0), tall("HDMI-A-1", 3440)]), Some(1), "the same monitor on another port");
        assert_eq!(pick(Some(&c), &[tall("DP-2", -2560), wide("DP-1", 0)]), Some(0), "and on the other side");
        // two alike: the connector it was on decides, else the one further left
        assert_eq!(pick(Some(&c), &[tall("DP-2", 3440), tall("DP-3", 6000), wide("DP-1", 0)]), Some(1));
        assert_eq!(pick(Some(&c), &[tall("DP-4", 6000), tall("DP-2", 3440), wide("DP-1", 0)]), Some(1));
    }

    #[test]
    fn a_choice_without_maker_or_model_goes_by_connector() {
        let c = MainDisplay { connector: "DP-3".into(), ..Default::default() };
        let blank = |connector, x| Seen { connector, make: "", model: "", x, y: 0 };
        assert_eq!(pick(Some(&c), &[blank("DP-1", 0), blank("DP-3", 1920)]), Some(1));
        assert_eq!(pick(Some(&c), &[blank("DP-1", 0)]), Some(0));
    }

    #[test]
    fn the_file_is_one_value_a_line() {
        assert_eq!(MainDisplay::parse(""), None);
        assert_eq!(MainDisplay::parse("# nothing chosen\nmain_make =\n"), None);
        let c = MainDisplay { make: "Odd\nMaker".into(), model: " M=1 ".into(), connector: "DP-1".into() };
        let t = first(&c);
        assert_eq!(t.lines().filter(|l| !l.starts_with('#')).count(), 3, "a line break in a name cannot add a line: {t}");
        let back = MainDisplay::parse(&t).unwrap();
        assert_eq!((back.make.as_str(), back.model.as_str(), back.connector.as_str()), ("Odd Maker", "M=1", "DP-1"));
        assert_eq!(MainDisplay::parse("junk\nmain_model = UW34\nfoo = bar\n").map(|c| c.model), Some("UW34".into()));
    }

    fn choice(make: &str, model: &str, connector: &str) -> MainDisplay {
        MainDisplay { make: make.into(), model: model.into(), connector: connector.into() }
    }

    #[test]
    fn the_system_copy_is_written_and_read_back() {
        for c in [
            choice("Example Display", "UW34", "DP-1"),
            choice("Sample Screens", "Tall27", ""),
            choice("", "", "HEADLESS-2"),
            choice("Écrans d'Exemple", "Modèle 9 (rev. B)", "HDMI-A-1"),
        ] {
            let t = system_text(&c).unwrap_or_else(|| panic!("{c:?}"));
            assert_eq!(parse_system(&t), Some(c.clone()));
            assert_eq!(parse_system(&t.replace('\n', "\r\n")), Some(c), "Windows line ends");
        }
        let ok = "main_make = Example Display\nmain_model = UW34\nmain_connector = DP-1\n";
        assert_eq!(parse_system(&format!("# a comment\n\n{ok}  \n")).map(|c| c.model), Some("UW34".into()));
    }

    #[test]
    fn a_choice_the_copy_cannot_hold_is_not_written() {
        for c in [
            MainDisplay::default(),
            choice("Odd\nMaker", "M", "DP-1"),
            choice(" Padded", "M", "DP-1"),
            choice("Maker", "", "DP-1"),
            choice("Maker", "M", "DP 1"),
            choice("Maker", "M", "../../etc"),
            choice(&"x".repeat(65), "M", "DP-1"),
            choice("Maker", "M", &"D".repeat(33)),
            choice("Maker\u{202e}", "M", "DP-1"),
            choice("Maker", "M\u{200b}", "DP-1"),
        ] {
            assert_eq!(system_text(&c), None, "{c:?}");
        }
        assert!(system_text(&choice(&"x".repeat(64), "M", "DP-1")).is_some(), "64 is the most");
    }

    #[test]
    fn a_hostile_system_copy_is_ignored_whole() {
        let ok = "main_make = Example Display\nmain_model = UW34\nmain_connector = DP-1\n";
        assert!(parse_system(ok).is_some());
        let hostile = [
            String::new(),
            "# only a comment\n".to_string(),
            format!("{ok}main_make = Other\n"),                        // a key twice
            format!("{ok}wallpaper = /etc/shadow\n"),                  // a key the copy does not have
            format!("{ok}junk\n"),                                     // a line that is not key = value
            ok.replace("UW34", "UW\u{1b}[2J34"),                       // a terminal escape
            ok.replace("UW34", "UW\u{0}34"),                           // a NUL
            ok.replace("UW34", "\u{202e}43WU"),                        // right-to-left override
            ok.replace("UW34", "\tUW34"),                              // a tab
            ok.replace("DP-1", "DP-1;rm -rf /"),                       // not a connector name
            ok.replace("DP-1", "/dev/dri/card0"),                      // a path
            ok.replace("UW34", ""),                                    // a maker without a model
            ok.replace("UW34", &"9".repeat(65)),                       // too long
            format!("{ok}#{}\n", "x".repeat(SYSTEM_MAX)),              // too big as a whole
            "main_make = \nmain_model = \nmain_connector = \n".into(), // nothing chosen
            ok.replace("main_model", " main_model\u{a0}"),             // an odd key
            ok.replace('\n', "\r"),                                    // one long line
        ];
        for t in &hostile {
            assert_eq!(parse_system(t), None, "{t:?}");
        }
    }

    #[test]
    fn the_session_hands_its_choice_over_only_when_it_changed() {
        let mine = choice("Example Display", "UW34", "DP-1");
        let theirs = choice("Sample Screens", "Tall27", "DP-3");
        let cmd = share_command(Some(&mine), Some(&theirs)).unwrap();
        assert_eq!(cmd, ["pkexec", SYSTEM_HELPER, "Example Display", "UW34", "DP-1"], "the latest sign-in wins");
        assert!(share_command(Some(&mine), None).is_some(), "no copy yet");
        assert_eq!(share_command(Some(&mine), Some(&mine)), None, "already there: no pkexec at every sign-in");
        assert_eq!(share_command(None, Some(&theirs)), None, "no choice: another account's stays");
        assert_eq!(share_command(Some(&choice("Odd\nMaker", "M", "DP-1")), None), None, "one the copy cannot hold");
    }

    #[test]
    fn the_system_copy_is_read_only_when_it_can_be_trusted() {
        use std::os::unix::fs::PermissionsExt;
        let me = unsafe { libc::geteuid() };
        let d = std::env::temp_dir().join(format!("ygg-display-system-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("display.conf");
        let c = choice("Example Display", "UW34", "DP-1");
        std::fs::write(&f, system_text(&c).unwrap()).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(load_system(&f, me), Some(c.clone()));
        assert_eq!(load_system(&f, me.wrapping_add(1)), None, "owned by someone else");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(load_system(&f, me), None, "writable by others");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link = d.join("link.conf");
        std::os::unix::fs::symlink(&f, &link).unwrap();
        assert_eq!(load_system(&link, me), None, "never through a link");
        let fifo = d.join("fifo.conf");
        let p = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o644) }, 0);
        assert_eq!(load_system(&fifo, me), None, "a pipe is not waited on");
        assert_eq!(load_system(&d, me), None, "a folder");
        assert_eq!(load_system(&d.join("missing"), me), None);
        std::fs::write(&f, format!("{}#{}\n", system_text(&c).unwrap(), "x".repeat(SYSTEM_MAX))).unwrap();
        assert_eq!(load_system(&f, me), None, "too big");
        std::fs::write(&f, [b"main_make = \xff\xfe\n".as_slice()].concat()).unwrap();
        assert_eq!(load_system(&f, me), None, "not UTF-8");
        let _ = std::fs::remove_dir_all(&d);
    }
}
