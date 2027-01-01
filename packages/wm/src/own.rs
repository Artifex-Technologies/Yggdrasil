//! Yggdrasil's own compositor (packages/compositor), through its control socket ($XDG_RUNTIME_DIR/yggdrasil-compositor-
//! $WAYLAND_DISPLAY.ctl): one command per connection, answered with lines and then "ok" or "error: ...". The commands are its
//! desktop commands (src/wmctl.rs there); windows are named by the number `clients` gives them.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use crate::{Desktops, LockState, Rect, Screen, Window};

thread_local! {
    /// How long an answer may take (`patience`).
    static TIMEOUT: Cell<Duration> = const { Cell::new(Duration::from_secs(2)) };
}

/// An answer may take this long from now on, asked from this thread: for one that does nothing else, so that nobody waits for it. A
/// compositor that is busy answers when it comes to it.
pub fn patience(time: Duration) {
    TIMEOUT.set(time);
}

/// The answers are a line per window or output: far below this.
const MAX_REPLY: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    pub ctl: PathBuf,
}

/// A window number for a command: digits, or "active".
fn id(w: &str) -> Option<&str> {
    (w == "active" || (!w.is_empty() && w.len() <= 20 && w.chars().all(|c| c.is_ascii_digit()))).then_some(w)
}

/// A name that may go into a request line as it is: letters, digits and `._-+`, not empty, at most 128.
pub fn plain_word(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

impl Own {
    /// One command; its lines, or what went wrong.
    pub fn ask(&self, command: &str) -> Result<Vec<String>, String> {
        let answer = self.request(command).ok_or_else(|| format!("{}: no answer", self.ctl.display()))?;
        let mut lines: Vec<String> = answer.lines().map(str::to_string).collect();
        match lines.pop().as_deref() {
            Some("ok") => Ok(lines),
            Some(e) => Err(e.trim_start_matches("error: ").to_string()),
            None => Err("an empty answer".into()),
        }
    }

    fn request(&self, command: &str) -> Option<String> {
        crate::sock::request_limited(&self.ctl, format!("{command}\n").as_bytes(), TIMEOUT.get(), MAX_REPLY)
    }

    fn act(&self, command: &str) -> bool {
        self.ask(command).is_ok()
    }

    pub fn windows(&self) -> Vec<Window> {
        self.ask("clients").map(|l| l.iter().filter_map(|l| parse_client(l)).collect()).unwrap_or_default()
    }

    /// (With one line that cannot be read, how many windows there are is not known.)
    pub fn try_windows(&self) -> Option<Vec<Window>> {
        self.ask("clients").ok()?.iter().map(|l| parse_client(l)).collect()
    }

    pub fn active_window(&self) -> Option<Window> {
        self.ask("active").ok()?.first().and_then(|l| parse_client(l))
    }

    pub fn screens(&self) -> Vec<Screen> {
        self.screens_from("screens")
    }

    /// Every screen, switched-off ones too, with its refresh rate and the modes it offers (Settings > Displays).
    pub fn screens_all(&self) -> Vec<Screen> {
        let mut all = self.screens_from("screens all");
        // (from a compositor that does not know these: no copies, and no rate that varies)
        let lines = |c: &str| self.ask(c).unwrap_or_default();
        copies_and_rates(&mut all, &lines("copies"), &lines("varies"));
        all
    }

    fn screens_from(&self, command: &str) -> Vec<Screen> {
        let current = self.ask("workspaces").ok().and_then(|l| parse_workspaces(&l).current());
        let mut screens: Vec<Screen> =
            self.ask(command).map(|l| l.iter().enumerate().filter_map(|(i, l)| parse_screen(i, l, current)).collect()).unwrap_or_default();
        // each screen's turn is an answer of its own (`transform`: name, number); a `screens` line has none
        let turns = self.ask("transform").map(|l| parse_turns(&l)).unwrap_or_default();
        for s in &mut screens {
            if let Some((_, t)) = turns.iter().find(|(name, _)| *name == s.name) {
                s.transform = *t;
            }
        }
        screens
    }

    pub fn focused_screen_name(&self) -> Option<String> {
        self.ask("screens").ok()?.iter().filter_map(|l| parse_screen(0, l, None)).find(|s| s.focused).map(|s| s.name)
    }

    pub fn shown_for(&self, screen: &str) -> Option<Duration> {
        let answer = plain_word(screen).then(|| self.request(&format!("shown {screen}")))?;
        shown_time(answer.as_deref())
    }

    pub fn cursor(&self) -> Option<(f64, f64)> {
        let l = self.ask("cursor").ok()?;
        let (x, y) = l.first()?.split_once(' ')?;
        Some((x.parse().ok()?, y.parse().ok()?))
    }

    pub fn desktops(&self) -> Desktops {
        self.ask("workspaces").map(|l| parse_workspaces(&l)).unwrap_or_default()
    }

    pub fn show_desktop(&self, n: &str) {
        if n.parse::<u32>().is_ok() {
            self.act(&format!("workspace {n}"));
        }
    }

    pub fn set_tint(&self, m: Option<[f64; 9]>) -> bool {
        self.act(&tint_command(m))
    }

    pub fn send_to_desktop(&self, window: &str, to: &str) {
        if let (Some(w), Ok(to)) = (id(window), to.parse::<u32>()) {
            self.act(&format!("send {w} {to}"));
        }
    }

    pub fn place(&self, window: &str, (x, y, w, h): Rect) -> Vec<(String, Option<String>)> {
        let Some(win) = id(window) else { return vec![] };
        let c = format!("place {win} {x} {y} {w} {h}");
        let r = self.ask(&c);
        vec![(c, Some(r.map(|_| "ok".to_string()).unwrap_or_else(|e| e)))]
    }

    pub fn move_with_finger(&self, window: &str) -> bool {
        id(window).is_some_and(|w| self.act(&format!("finger-move {w}")))
    }

    pub fn super_held(&self) -> Option<bool> {
        Some(self.ask("modifiers").ok()?.first()?.split(' ').any(|m| m == "super"))
    }

    pub fn pointer_timeout(&self) -> Option<f32> {
        self.ask("pointer-timeout").ok()?.first()?.trim().parse().ok()
    }

    pub fn set_pointer_timeout(&self, secs: f32) {
        self.act(&format!("pointer-timeout {secs}"));
    }

    pub fn zoom(&self) -> Option<f32> {
        self.ask("zoom").ok()?.first()?.trim().parse().ok()
    }

    pub fn set_zoom(&self, z: f32) {
        self.act(&format!("zoom {:.1}", z.clamp(1.0, 8.0)));
    }

    pub fn close_window(&self, window: &str) -> bool {
        id(window).is_some_and(|w| self.act(&format!("close {w}")))
    }

    pub fn focus_window(&self, window: &str) -> bool {
        id(window).is_some_and(|w| self.act(&format!("activate {w}")))
    }

    /// The turn each built-in panel is mounted with in its case (its connector's "panel orientation": a tablet's or a
    /// handheld's panel sits turned), as wl_output numbers; screens not listed are mounted upright. Empty from a compositor
    /// that does not know the command.
    pub fn mounted(&self) -> Vec<(String, u32)> {
        self.ask("mounted").map(|l| parse_turns(&l)).unwrap_or_default()
    }

    /// Each screen's turn, by name (wl_output's numbers: 0 upright, 1 to 3 turned 90° counter-clockwise each step, 4 to 7
    /// mirrored): `transform`.
    pub fn transforms(&self) -> Vec<(String, u32)> {
        self.ask("transform")
            .unwrap_or_default()
            .iter()
            .filter_map(|l| {
                let (name, t) = l.split_once('\t')?;
                Some((name.to_string(), t.parse().ok().filter(|t| *t < 8)?))
            })
            .collect()
    }

    /// Turns a screen (`transform NAME N`): its picture, the layout, and where a touch or the pen lands on it.
    pub fn set_transform(&self, name: &str, transform: u32) -> Result<(), String> {
        if !plain_word(name) || transform > 7 {
            return Err(format!("{name} {transform}: a screen's name and a turn from 0 to 7"));
        }
        self.ask(&format!("transform {name} {transform}")).map(|_| ())
    }

    pub fn exit(&self) -> bool {
        self.act("exit")
    }

    pub fn locker(&self) -> Option<LockState> {
        parse_locker(self.ask("locker").ok()?.first()?)
    }

    pub fn focus_class(&self, class: &str) -> bool {
        plain_word(class) && self.windows().into_iter().find(|w| w.class == class).is_some_and(|w| self.focus_window(&w.id))
    }

    pub fn paste(&self, shift: bool) -> bool {
        self.act(if shift { "paste ctrl+shift" } else { "paste ctrl" })
    }

    pub fn reload(&self) -> Result<(), String> {
        self.ask("reload").map(|_| ())
    }

    /// The mice and keyboards (`devices`: name and kind, tab separated).
    pub fn input_devices(&self) -> Option<Vec<crate::input::InputDevice>> {
        Some(self.ask("devices").ok()?.iter().filter_map(|l| parse_device(l)).collect())
    }

    /// Whether a touchpad is there (the hardware backend's `input`: name, kind, settings).
    pub fn has_touchpad(&self) -> bool {
        self.ask("input").is_ok_and(|l| l.iter().any(|l| l.split('\t').nth(1) == Some("touchpad")))
    }

    pub fn binds(&self) -> Option<Vec<yggdrasil_conf::shortcuts::Bind>> {
        Some(self.ask("binds").ok()?.iter().filter_map(|l| parse_bind(l)).collect())
    }

    pub fn shortcuts(&self) -> Option<Vec<yggdrasil_conf::shortcuts::Line>> {
        Some(self.ask("shortcuts").ok()?.iter().filter_map(|l| yggdrasil_conf::shortcuts::Line::parse(l)).collect())
    }

    pub fn key_names(&self, keys: &[u32]) -> Option<Vec<(u32, String)>> {
        let which: Vec<String> = keys.iter().map(u32::to_string).collect();
        let named = |l: &String| l.split_once('\t').and_then(|(k, n)| Some((k.parse().ok()?, n.to_string())));
        Some(self.ask(&format!("key-names {}", which.join(" "))).ok()?.iter().filter_map(named).collect())
    }

    pub fn set_cursor(&self, theme: &str, size: u32) -> bool {
        plain_word(theme) && self.act(&format!("cursor-theme {theme} {size}"))
    }

    pub fn has_layer(&self, namespace: &str) -> Option<bool> {
        Some(self.ask("layers").ok()?.iter().any(|l| l.split('\t').nth(1) == Some(namespace)))
    }

    pub fn set_keyboard(&self, layout: &str, variant: &str) -> bool {
        let ok = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || "_-,".contains(c)) && s.len() <= 64;
        !layout.is_empty() && ok(layout) && ok(variant) && self.act(format!("keyboard {layout} {variant}").trim_end())
    }

    pub fn maximize_active(&self) -> bool {
        self.act("maximize active toggle")
    }

    pub fn minimize_active(&self) -> bool {
        self.act("minimize active")
    }

    pub fn close_active(&self) -> bool {
        self.act("close active")
    }

    pub fn snap_active(&self, (x, y, w, h): Rect) -> bool {
        self.act(&format!("place active {x} {y} {w} {h}"))
    }
}

fn parse_locker(word: &str) -> Option<LockState> {
    Some(match word {
        "unlocked" => LockState::Unlocked,
        "missing" => LockState::Missing,
        "waiting" => LockState::Waiting,
        "locked" => LockState::Locked,
        _ => return None,
    })
}

fn pair<T: std::str::FromStr>(s: &str, sep: char) -> Option<(T, T)> {
    let (a, b) = s.split_once(sep)?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// A `devices` line: NAME, then "pointer" or "keyboard".
pub fn parse_device(line: &str) -> Option<crate::input::InputDevice> {
    use crate::input::{DeviceKind, InputDevice};
    let (name, kind) = line.split_once('\t')?;
    let kind = match kind {
        "pointer" => DeviceKind::Pointer,
        "keyboard" => DeviceKind::Keyboard,
        _ => return None,
    };
    crate::input::device_name_ok(name).then(|| InputDevice { name: name.to_string(), kind })
}

/// A `binds` line: modifier mask (Shift 1, Ctrl 4, Alt 8, Super 64), key (xkb name), what it does, and its kind (release, repeat,
/// locked; comma separated, - for none; absent from compositors built before 2026-11-13).
pub fn parse_bind(line: &str) -> Option<yggdrasil_conf::shortcuts::Bind> {
    let p: Vec<&str> = line.split('\t').collect();
    let (mask, key, desc, kind) = match p.as_slice() {
        [mask, key, desc] => (mask, key, desc, ""),
        [mask, key, desc, kind] => (mask, key, desc, *kind),
        _ => return None,
    };
    let release = kind.split(',').any(|k| k == "release");
    Some(yggdrasil_conf::shortcuts::Bind { modmask: mask.parse().ok()?, key: key.to_string(), desc: desc.to_string(), release })
}

/// A `clients` line: id, app id, title, place, size, workspace, states, output, process id (0: not known).
pub fn parse_client(line: &str) -> Option<Window> {
    let p: Vec<&str> = line.split('\t').collect();
    let [id, app, title, at, size, ws, states, output, pid] = p.as_slice() else { return None };
    id.parse::<u64>().ok()?;
    let states: Vec<&str> = states.split(',').collect();
    let minimized = states.contains(&"minimized");
    Some(Window {
        id: id.to_string(),
        class: app.to_string(),
        initial_class: app.to_string(),
        title: title.to_string(),
        workspace: ws.parse().ok(),
        minimized,
        special: minimized,
        at: pair::<f64>(at, ','),
        size: pair::<f64>(size, 'x'),
        floating: Some(!states.contains(&"tiled")),
        laid_out: ["maximized", "left", "right"].iter().any(|s| states.contains(s)),
        fullscreen: states.contains(&"fullscreen"),
        mapped: true,
        // minimized here is hidden: not on any desktop's screen
        hidden: minimized,
        monitor: Some(output.to_string()),
        pid: pid.parse::<u32>().ok().filter(|p| *p > 0),
    })
}

/// `workspaces`: number, windows, "shown" or "-". The desktops are those holding a window and the one shown.
pub fn parse_workspaces(lines: &[String]) -> Desktops {
    let mut ids = vec![];
    let mut current = None;
    for l in lines {
        let p: Vec<&str> = l.split('\t').collect();
        let [n, count, shown] = p.as_slice() else { continue };
        let (Ok(n), Ok(count)) = (n.parse::<i64>(), count.parse::<u32>()) else { continue };
        if *shown == "shown" {
            current = Some(n);
        }
        if count > 0 || *shown == "shown" {
            ids.push(n);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let at = current.and_then(|c| ids.iter().position(|&id| id == c)).unwrap_or(0);
    Desktops { ids, at }
}

/// The `shown` answer: how long the screen has shown the desktop. No time when there was no answer or not all of it, for then it may
/// not show it. None: the compositor says that it cannot tell.
fn shown_time(answer: Option<&str>) -> Option<Duration> {
    let mut lines = answer.unwrap_or_default().lines();
    match lines.next_back() {
        Some("ok") => lines.next()?.parse().ok().map(Duration::from_millis),
        Some(e) if e.starts_with("error") => None,
        _ => Some(Duration::ZERO),
    }
}

/// The `transform` answer: each screen's name and its turn (wl_output's numbers, 0 to 7); a line that is not one is skipped.
pub fn parse_turns(lines: &[String]) -> Vec<(String, u32)> {
    lines
        .iter()
        .filter_map(|l| l.split_once('\t'))
        .filter_map(|(n, t)| Some((n.to_string(), t.parse().ok().filter(|t| *t <= 7)?)))
        .collect()
}

/// A `screens` line: name, place, mode size, scale, reserved strips, focused; a `screens all` line then also the refresh rate,
/// the modes (comma separated) and "on" or "off", and from a newer compositor the monitor's maker and model. `index` is its
/// number (the output's order). The turn is not in the line (`parse_turns`): 0 here.
/// `copies` (a screen and the one it shows a copy of, tab separated) and `varies` (a screen on each line) told to `screens`.
pub fn copies_and_rates(screens: &mut [Screen], copies: &[String], varies: &[String]) {
    for s in screens {
        let of = copies.iter().filter_map(|l| l.split_once('\t')).find(|(copy, _)| *copy == s.name);
        s.copy_of = of.map(|(_, of)| of.to_string());
        s.varies = varies.contains(&s.name);
    }
}

pub fn parse_screen(index: usize, line: &str, workspace: Option<i64>) -> Option<Screen> {
    let p: Vec<&str> = line.split('\t').collect();
    let (base, all, (make, model)) = match p.len() {
        6 => (&p[..], None, ("", "")),
        9 => (&p[..6], Some((p[6], p[7], p[8])), ("", "")),
        11 => (&p[..6], Some((p[6], p[7], p[8])), (p[9], p[10])),
        _ => return None,
    };
    let [name, at, size, scale, reserved, focused] = base else { return None };
    let (x, y) = pair::<i32>(at, ',')?;
    let (width, height) = pair::<u32>(size, 'x')?;
    let r: Vec<i32> = reserved.split(',').filter_map(|v| v.parse().ok()).collect();
    let [l, t, rr, b] = r.as_slice() else { return None };
    Some(Screen {
        id: Some(index as i64),
        name: name.to_string(),
        make: make.to_string(),
        model: model.to_string(),
        x,
        y,
        width,
        height,
        scale: scale.parse().ok(),
        transform: 0,
        reserved: [*l, *t, *rr, *b],
        focused: *focused == "focused",
        disabled: all.is_some_and(|(_, _, on)| on == "off"),
        copy_of: None,
        varies: false,
        active_workspace: workspace,
        refresh: all.and_then(|(r, _, _)| r.parse().ok()),
        modes: all.map(|(_, m, _)| m.split(',').filter(|m| !m.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
    })
}

/// `ctm set M0 .. M8` (numbers kept to 4 places, each from 0 to 1) or `ctm clear`.
pub fn tint_command(m: Option<[f64; 9]>) -> String {
    match m {
        Some(m) => format!("ctm set {}", m.iter().map(|v| format!("{:.4}", v.clamp(0.0, 1.0))).collect::<Vec<_>>().join(" ")),
        None => "ctm clear".into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn copies_and_varying_rates_are_told_by_name() {
        let line = |n: &str, on: &str| format!("{n}\t0,0\t1920x1080\t1\t0,0,0,0\t-\t60.00\t\t{on}\t\t");
        let mut s: Vec<_> = ["DP-1", "DP-11"].iter().filter_map(|n| super::parse_screen(0, &line(n, "off"), None)).collect();
        super::copies_and_rates(&mut s, &["DP-11\tDP-2".into()], &["DP-1".into()]);
        assert_eq!((s[0].copy_of.as_deref(), s[0].varies), (None, true));
        assert_eq!((s[1].copy_of.as_deref(), s[1].varies), (Some("DP-2"), false));
    }

    use super::*;

    #[test]
    fn a_screen_that_nobody_answers_for_shows_the_desktop_since_just_now() {
        assert_eq!(shown_time(Some("1500\nok\n")), Some(Duration::from_millis(1500)));
        assert_eq!(shown_time(Some("error: unknown command\n")), None, "one from before that question");
        for cut in [None, Some(""), Some("1500\n"), Some("15")] {
            assert_eq!(shown_time(cut), Some(Duration::ZERO), "{cut:?}");
        }
        let nobody = Own { ctl: std::env::temp_dir().join("ygg-wm-no-such-socket") };
        assert_eq!((nobody.shown_for("DP-1"), nobody.shown_for("DP 1")), (Some(Duration::ZERO), None));
    }

    #[test]
    fn who_holds_the_lock_is_read() {
        use LockState::*;
        for (word, l) in [("unlocked", Unlocked), ("missing", Missing), ("waiting", Waiting), ("locked", Locked)] {
            assert_eq!(parse_locker(word), Some(l));
        }
        assert_eq!(parse_locker("Locked"), None, "a word that is none of them is no answer");
    }

    #[test]
    fn the_turns_are_read() {
        let lines: Vec<String> =
            ["DP-1\t0", "HDMI-A-1\t1", "eDP-1\t7", "odd", "DP-2\t8", "DP-3\tx"].iter().map(|l| l.to_string()).collect();
        assert_eq!(parse_turns(&lines), [("DP-1".to_string(), 0), ("HDMI-A-1".to_string(), 1), ("eDP-1".to_string(), 7)]);
        assert!(parse_turns(&[]).is_empty());
    }

    #[test]
    fn the_control_sockets_lines_are_read() {
        let w = parse_client("7\torg.example.Editor\tnotes - Editor\t40,60\t800x600\t2\tactive,floating\tHEADLESS-1\t4321").unwrap();
        assert_eq!(w.pid, Some(4321));
        assert_eq!((w.id.as_str(), w.class.as_str(), w.title.as_str()), ("7", "org.example.Editor", "notes - Editor"));
        assert_eq!((w.at, w.size, w.workspace, w.floating), (Some((40.0, 60.0)), Some((800.0, 600.0)), Some(2), Some(true)));
        assert!(!w.minimized && !w.fullscreen && !w.laid_out);
        for state in ["left", "right", "maximized"] {
            let line = format!("9\ta\tb\t0,0\t960x976\t1\tactive,floating,{state}\tHEADLESS-1\t1");
            assert!(parse_client(&line).unwrap().laid_out, "{state}");
        }
        assert_eq!(w.monitor.as_deref(), Some("HEADLESS-1"));
        let m = parse_client("8\ta\tb\t0,0\t10x10\t1\ttiled,minimized\tHEADLESS-1\t0").unwrap();
        assert!(m.minimized && m.special && m.hidden && m.floating == Some(false) && m.pid.is_none());
        assert_eq!(parse_client("x\ta\tb\t0,0\t10x10\t1\t\tH\t0"), None, "the id is a number");
        let d = parse_device("yggdrasil-headless-mouse\tpointer").unwrap();
        assert_eq!((d.name.as_str(), d.kind), ("yggdrasil-headless-mouse", crate::input::DeviceKind::Pointer));
        assert_eq!(parse_device("Bad Name\tpointer"), None, "a name that may not go into input.conf");
        assert_eq!(parse_device("kbd\ttablet"), None);
        let b = parse_bind("64\tq\tClose the window").unwrap();
        assert_eq!((b.modmask, b.key.as_str(), b.desc.as_str(), b.release), (64, "q", "Close the window", false));
        let tap = parse_bind("64\tSuper_L\tStart menu\trelease").unwrap();
        assert!(tap.release && tap.key == "Super_L");
        assert!(!parse_bind("0\tXF86AudioRaiseVolume\t\trepeat,locked").unwrap().release);
        assert_eq!(parse_bind("1\t2\t3\t4\t5"), None);
        assert_eq!(parse_client("1\ta\tb"), None);

        let s = parse_screen(1, "HEADLESS-2\t1280,0\t1600x900\t1.5\t0,32,0,64\tfocused", Some(3)).unwrap();
        assert_eq!((s.x, s.y, s.width, s.height, s.scale, s.reserved), (1280, 0, 1600, 900, Some(1.5), [0, 32, 0, 64]));
        assert!(s.focused && s.id == Some(1) && s.active_workspace == Some(3));
        assert_eq!(s.monitor().free_area(), (1280, 32, 1067, 504));
        let all = parse_screen(0, "HEADLESS-3\t0,0\t800x600\t1\t0,0,0,0\t-\t59.95\t800x600@59.95Hz,1024x768@60.00Hz\toff", None).unwrap();
        assert!(all.disabled && all.refresh == Some(59.95));
        assert_eq!(all.modes, ["800x600@59.95Hz", "1024x768@60.00Hz"]);
        assert_eq!((all.make.as_str(), all.model.as_str()), ("", ""), "an older compositor's line: no maker or model");
        let named =
            parse_screen(0, "HEADLESS-1\t0,0\t800x600\t1\t0,0,0,0\t-\t60.00\t800x600@60.00Hz\ton\tExample Display\tUW34", None).unwrap();
        assert_eq!((named.make.as_str(), named.model.as_str(), named.disabled), ("Example Display", "UW34", false));
        assert_eq!(parse_screen(0, "A\t0,0\t8x6\t1\t0,0,0,0\t-\t60", None), None, "a line cut short");

        let lines: Vec<String> = ["1\t2\t-", "2\t0\tshown", "3\t1\t-", "4\t0\t-"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parse_workspaces(&lines), Desktops { ids: vec![1, 2, 3], at: 1 }, "an empty one exists while it is shown");
        assert_eq!(id("12"), Some("12"));
        assert_eq!(id("1; quit"), None);
    }

    #[test]
    fn the_tint_is_one_command() {
        assert_eq!(tint_command(None), "ctm clear");
        assert_eq!(
            tint_command(Some([1.0, 0.0, 0.0, 0.0, 0.75, 0.0, 0.0, 0.0, 1.2])),
            "ctm set 1.0000 0.0000 0.0000 0.0000 0.7500 0.0000 0.0000 0.0000 1.0000"
        );
    }
}
