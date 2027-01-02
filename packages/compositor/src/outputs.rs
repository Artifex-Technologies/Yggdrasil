//! The screens (outputs) and what they are set to: mode, scale, place, turn (transform) and on or off. Four ways set them, all
//! through `App::configure_outputs`:
//! - **Settings > Displays' file**, `~/.config/yggdrasil/monitors.lua` (Settings writes it and asks the compositor to reload):
//!   `hl.monitor({ output = "DP-1", mode = "2560x1440@143.97", position = "0x0", scale = 1.25 })` and
//!   `hl.monitor({ output = "HDMI-A-1", disabled = true })` lines (Hyprland's Lua form, which the file has always had, so an
//!   older file still works).
//!   Read at start, when it changes (the config files' watch, configs.rs, and `reload`), and for a screen that appears. A
//!   screen it does not name gets its own size at the fastest rate it has for it (`own_mode`: an ultrawide at 3440x1440@180,
//!   not the 60 Hz its EDID names first), its own scale (headless: the command line's) and the next place to the right.
//! - **wlr-output-management** (outputmgmt.rs), the standard protocol (wlr-randr, kanshi): changes for as long as the session
//!   runs.
//! - the headless backend's own commands: `resize` and `scale`, and screens added and removed (`add-output`, `remove-output`).
//! - the control socket's `transform NAME N` on every backend (the tablet watcher turns a 2-in-1's screen with it).
//!
//! A turn is wl_output's numbering, as monitors.lua's and Settings' `transform`: 0 upright, 1 to 3 the picture turned 90°
//! counter-clockwise for each step, 4 to 7 the same mirrored. A screen keeps its turn until something sets another
//! (monitors.lua's `transform`, when it says one; so reading Settings' file again does not undo the tablet watcher's turn).
//!
//! A screen that goes (removed or switched off) takes its panels with it (they are told `closed`) and its lock surface; the windows
//! on it move to the first screen, keeping their place on it as far as it fits, and windows on a screen that moves go with it.
//! A screen may show a copy of another one instead (`mirror = "DP-1"`; copies.rs): it is lit, but no part of the desktop.
//! At least one screen always stays on. A screen whose link goes (unplugged, or a monitor hunting between its inputs, which
//! drops and brings back its link within a second) is kept for `UNPLUG_GRACE` with its windows and panels, and goes only when
//! it has not come back by then. The last one (a monitor that drops its link while it sleeps) is kept for as long as it takes:
//! back, it is the screen it was, and it goes, with its windows moved, as soon as another one is on (`Leaving`). Another monitor
//! on its connector is another screen (`kept_for`) and takes its place in one step, so no two screens ever have one name.
//! When no screen that is on has a link, one that Settings has off stands in for it: a laptop's own, and one plugged in then.
//! The backends tell what their connectors did (`connectors_changed`).
//!
//! A mode asked for (monitors.lua, wlr-output-management) is matched to the screen's own modes within half a hertz
//! (`closest_mode`): Settings writes 60 for a panel's 60.003 Hz.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use smithay::desktop::{layer_map_for_output, LayerSurface};
use smithay::output::{Mode, Output, Scale};
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::utils::{Logical, Point, Rectangle, Size, Transform};
use smithay::wayland::shell::wlr_layer::Layer;

use crate::state::{self, App};
use crate::udev::VrrPolicy;

/// One screen the compositor knows, on or off.
#[derive(Clone)]
pub struct Head {
    pub output: Output,
    pub enabled: bool,
    /// its wl_output while it is on
    global: Option<GlobalId>,
    /// the scale it has when nothing says otherwise (headless: the command line's)
    pub default_scale: f64,
    /// the scale asked for; its output may have one beside it (`Want::drawn_scale`)
    scale: f64,
    /// placed where Settings' file or a program said; None: to the right of the others
    pub fixed_at: Option<Point<i32, Logical>>,
    /// on although Settings' file has it off, since no other screen had a link (`stand_in`)
    stands_in: bool,
    /// since when it shows the session; None: it does not (`note_shown`)
    pub shown_since: Option<Instant>,
    /// the screen it is to show a copy of, by name: also while that one is not there and it is a screen of its own
    copy_of: Option<String>,
    /// the screen it shows a copy of now: it is not `enabled` then, as it is no part of the desktop
    copies: Option<Output>,
    /// when variable refresh is on for it; None: as for every screen (udev.rs)
    pub vrr: Option<VrrPolicy>,
}

/// Kept on the `Output` of a screen that can vary its refresh rate (udev.rs), for Settings.
pub struct VariesRate;

/// What one screen is to be.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub enabled: bool,
    pub mode: Mode,
    pub scale: f64,
    pub at: Option<Point<i32, Logical>>,
    /// None: the turn it has now
    pub transform: Option<Transform>,
    /// the screen to show a copy of, by name
    pub copy_of: Option<String>,
    pub vrr: Option<VrrPolicy>,
}

impl Want {
    /// The scale the screen gets: the one asked for, moved a little where whole points would leave its last column or row of pixels
    /// uncovered (175 % at 1280x720). Turned or not, it is the same.
    fn drawn_scale(&self) -> f64 {
        yggdrasil_conf::display::covering_scale(self.scale, (self.mode.size.w, self.mode.size.h))
    }
}

/// One `hl.monitor({ ... })` of monitors.lua. None: what the screen has by itself (its preferred mode, its default scale, the
/// next place to the right).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    /// empty: every screen no other rule names
    pub output: String,
    pub mode: Option<Mode>,
    /// a word for a mode ("highrr", "highres"): chosen from the screen's own modes
    pub pick: Option<Pick>,
    pub at: Option<Point<i32, Logical>>,
    pub scale: Option<f64>,
    pub transform: Option<Transform>,
    pub disabled: bool,
    /// the screen it shows a copy of (`mirror`), by name
    pub copy_of: Option<String>,
    pub vrr: Option<VrrPolicy>,
}

/// A word in place of a mode, "highrr" or "highres": the fastest (then the largest), or the largest (then the fastest), both of
/// the screen's own shape (`pick_mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    HighRr,
    HighRes,
}

/// Two sizes of the same shape (aspect ratio) within 1 %: 1366x768 and 1920x1080 are, and so are 2560x1080 and 3440x1440 (both
/// sold as 21:9); DCI's 4096x2160 and 3840x2160 are not, nor 800x600 and 2560x2880.
fn same_shape(a: Mode, b: Mode) -> bool {
    let (aw, ah, bw, bh) = (i64::from(a.size.w), i64::from(a.size.h), i64::from(b.size.w), i64::from(b.size.h));
    aw > 0 && ah > 0 && bw > 0 && bh > 0 && (aw * bh - bw * ah).abs() * 100 <= aw * bh
}

/// The mode of `modes` that `pick` asks for, among the modes of the shape of the screen's own (`preferred`) mode: the
/// fastest of all may be 800x600 at 60.32 Hz, on a monitor whose own is 2560x2880 at 59.98, and the largest the cinema 4096x2160
/// that it accepts, stretched to its own shape.
pub fn pick_mode(modes: &[Mode], preferred: Mode, pick: Pick) -> Option<Mode> {
    let area = |m: &Mode| i64::from(m.size.w) * i64::from(m.size.h);
    let shaped = modes.iter().copied().filter(|m| same_shape(*m, preferred));
    match pick {
        Pick::HighRr => shaped.max_by_key(|m| (m.refresh, area(m))),
        Pick::HighRes => shaped.max_by_key(|m| (area(m), m.refresh)),
    }
}

/// The mode of a screen nothing names: its own (`preferred`) size at the fastest rate it has for it, the preferred mode itself
/// when nothing at that size is faster: a monitor's EDID names 60 Hz first even when it runs at 144 or 180.
pub fn own_mode(modes: &[Mode], preferred: Mode) -> Mode {
    modes
        .iter()
        .copied()
        .filter(|m| m.size == preferred.size && m.refresh > preferred.refresh)
        .max_by_key(|m| m.refresh)
        .unwrap_or(preferred)
}

/// A turn by wl_output's number (0 to 7).
pub fn transform_from(n: u32) -> Option<Transform> {
    use Transform::*;
    [Normal, _90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270].get(n as usize).copied()
}

/// The turn a screen's panel is mounted with in its case (its connector's "panel orientation"), kept on its `Output` by the
/// hardware backend (udev.rs) for `mounted`; a screen without one sits upright.
pub struct Mounted(pub Transform);

/// Which monitor a screen is, from its EDID (udev.rs): how one that comes back is told from another on the same connector
/// (`kept_for`). Kept on its `Output` by the backend and told to no program: a serial number tells one computer from another.
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub make: String,
    pub model: String,
    /// the EDID's serial number, and the one it has in words (0 and empty: none)
    pub serial: (u32, String),
}

/// The screen of `kept` (`App::leaving_outputs`) that is on the connector `name`, when the monitor there now is the one it had.
/// One whose EDID could not be read, then or now, counts as the same.
pub fn kept_for<'a>(kept: &'a [Output], name: &str, monitor: Option<&Monitor>) -> Option<&'a Output> {
    let o = kept.iter().find(|o| o.name() == name)?;
    let same = |had: &Monitor| monitor.is_none_or(|m| m == had);
    o.user_data().get::<Monitor>().is_none_or(same).then_some(o)
}

/// A turn's wl_output number.
pub fn transform_number(t: Transform) -> u32 {
    (0..8).find(|&n| transform_from(n) == Some(t)).unwrap_or(0)
}

#[derive(Default)]
pub struct Heads {
    pub list: Vec<Head>,
    /// the rules of monitors.lua as last read, and its stamp then (configs.rs; None inside: no file)
    pub rules: Vec<Rule>,
    rules_stamp: Option<crate::configs::Stamp>,
    /// wlr-output-management's managers (outputmgmt.rs)
    pub mgmt: crate::outputmgmt::Mgmt,
    leaving: Vec<Leaving>,
    /// the virtual screens (`virtual-output`), each with the screens it keeps off while it is there alone
    pub virtuals: Vec<Virtual>,
}

/// A screen that has no link any more, or that the lid took off, and is still in the list.
struct Leaving {
    output: Output,
    /// what removes it when UNPLUG_GRACE is over. None: it is over and no other screen is on, so this one stays until it is back
    /// or another one is on
    timer: Option<RegistrationToken>,
}

/// A screen without a monitor, made while the session runs (`virtual-output add` on the control socket): a program streams it
/// (Sunshine, to a tablet), nothing else shows it. The backend draws copies of it like any other screen's.
pub struct Virtual {
    pub name: String,
    /// the screens switched off for it (`alone`), back on when it goes
    off: Vec<String>,
}

/// More virtual screens than anyone streams at once: a script that never removes its own ends here.
const VIRTUALS_MAX: usize = 4;

/// How long a screen whose link went may stay away and come back as if it had never gone (its windows, panels and wl_output
/// kept): an HDMI monitor hunting between its inputs bounced three times in 26 s on the laptop (2026-11-19).
pub const UNPLUG_GRACE: Duration = Duration::from_secs(2);

/// The mode of `modes` that is `want`: the same size and the closest refresh within half a hertz (monitors.lua's 60 for a
/// panel's 60.003 Hz). None when the screen has no such mode.
pub fn closest_mode(modes: &[Mode], want: Mode) -> Option<Mode> {
    modes
        .iter()
        .filter(|m| m.size == want.size && (m.refresh - want.refresh).abs() <= 500)
        .min_by_key(|m| (m.refresh - want.refresh).abs())
        .copied()
}

/// Settings > Displays' file.
pub fn monitors_path() -> PathBuf {
    yggdrasil_conf::dirs::config().join("monitors.lua")
}

/// A Lua line without its `--` comment (one inside a string stays).
fn code(line: &str) -> &str {
    let mut quote = None;
    let b = line.as_bytes();
    for i in 0..b.len() {
        match (quote, b[i]) {
            (None, b'"' | b'\'') => quote = Some(b[i]),
            (Some(q), c) if c == q => quote = None,
            (None, b'-') if b.get(i + 1) == Some(&b'-') => return &line[..i],
            _ => {}
        }
    }
    line
}

/// The `key = value` pairs of a table's inside, split at the commas outside strings; strings unquoted.
fn pairs(inside: &str) -> Vec<(String, String)> {
    let mut parts = vec![];
    let (mut cur, mut quote) = (String::new(), None);
    for c in inside.chars() {
        match (quote, c) {
            (None, '"' | '\'') => {
                quote = Some(c);
                cur.push(c);
            }
            (Some(q), c) if c == q => {
                quote = None;
                cur.push(c);
            }
            (None, ',') => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts
        .into_iter()
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(v);
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

/// "2560x1440@143.97" (Hz, "Hz" after it allowed) or "2560x1440" (60 Hz); the words (preferred, highrr, highres ...): None.
pub fn parse_mode(s: &str) -> Option<Mode> {
    let s = s.trim().trim_end_matches("Hz");
    let (size, rate) = match s.split_once('@') {
        Some((a, b)) => (a, b.parse::<f64>().ok().filter(|r| r.is_finite() && *r > 0.0 && *r < 1000.0)?),
        None => (s, 60.0),
    };
    let (w, h) = crate::headless::parse_size(size)?;
    Some(Mode { size: (w, h).into(), refresh: (rate * 1000.0).round() as i32 })
}

/// "1920x0", "-1920x0"; "auto" and its kin: None.
fn parse_at(s: &str) -> Option<Point<i32, Logical>> {
    let (x, y) = s.trim().split_once('x')?;
    let (x, y) = (x.parse::<i32>().ok()?, y.parse::<i32>().ok()?);
    (x.abs() <= 65536 && y.abs() <= 65536).then(|| (x, y).into())
}

/// The `hl.monitor({ ... })` calls of monitors.lua, in order (the file Settings > Displays writes, or one written by hand in
/// the same form). Anything else in it is left out.
pub fn parse_rules(text: &str) -> Vec<Rule> {
    let text: String = text.lines().map(|l| code(l).to_string() + "\n").collect();
    let mut rules = vec![];
    let mut rest = text.as_str();
    while let Some(i) = rest.find("hl.monitor(") {
        rest = &rest[i + "hl.monitor(".len()..];
        let (Some(open), Some(close)) = (rest.find('{'), rest.find('}')) else { break };
        if close < open {
            continue;
        }
        let mut r = Rule::default();
        for (k, v) in pairs(&rest[open + 1..close]) {
            match k.as_str() {
                "output" => r.output = v,
                "mode" => {
                    r.mode = parse_mode(&v);
                    r.pick = match v.trim() {
                        "highrr" => Some(Pick::HighRr),
                        "highres" => Some(Pick::HighRes),
                        _ => None,
                    };
                }
                "position" => r.at = parse_at(&v),
                "scale" => r.scale = crate::headless::parse_scale(&v),
                "transform" => r.transform = v.trim().parse().ok().and_then(transform_from),
                "disabled" => r.disabled = v == "true",
                "mirror" => r.copy_of = Some(v).filter(|v| !v.is_empty()),
                "vrr" => r.vrr = VrrPolicy::from_number(&v),
                _ => {}
            }
        }
        rest = &rest[close + 1..];
        rules.push(r);
    }
    rules
}

/// What the rules say a screen is to be: the last rule naming it, else the last for every screen, else what it has by itself
/// (its own size at its fastest rate there, `own_mode`). `modes` are the screen's own (for that and "highrr" and "highres").
/// A rule without a mode keeps the preferred one: the fastest rate is worked out only for a screen no rule names.
pub fn want_from_rules(rules: &[Rule], name: &str, preferred: Mode, modes: &[Mode], default_scale: f64) -> Want {
    let rule = rules.iter().rev().find(|r| r.output == name).or_else(|| rules.iter().rev().find(|r| r.output.is_empty()));
    match rule {
        None => Want {
            enabled: true,
            mode: own_mode(modes, preferred),
            scale: default_scale,
            at: None,
            transform: None,
            copy_of: None,
            vrr: None,
        },
        Some(r) => Want {
            enabled: !r.disabled,
            mode: r.mode.or_else(|| r.pick.and_then(|p| pick_mode(modes, preferred, p))).unwrap_or(preferred),
            scale: r.scale.unwrap_or(default_scale),
            at: r.at,
            transform: r.transform,
            copy_of: r.copy_of.clone(),
            vrr: r.vrr,
        },
    }
}

/// What each of `to_be` (name, on, the screen it is to copy) shows a copy of: the place of its source in the list. None for a
/// screen of its own: one that is to copy none, itself, one that is off or not there, or one that is to be a copy too.
fn sources(to_be: &[(String, bool, Option<String>)]) -> Vec<Option<usize>> {
    let source = |name: &str| to_be.iter().position(|(n, on, copy_of)| n == name && *on && copy_of.is_none());
    to_be.iter().map(|(_, on, copy_of)| copy_of.as_deref().filter(|_| *on).and_then(source)).collect()
}

impl Head {
    fn preferred(&self) -> Mode {
        self.output.preferred_mode().or_else(|| self.output.current_mode()).unwrap_or(Mode { size: (1920, 1080).into(), refresh: 60_000 })
    }

    /// Its size in points at the scale asked for.
    fn size_asked(&self) -> Size<i32, Logical> {
        let size = self.output.current_mode().map(|m| m.size).unwrap_or_default();
        self.output.current_transform().transform_size(size.to_f64().to_logical(self.scale).to_i32_round())
    }

    /// The screen it shows a copy of, while it does.
    pub fn copies(&self) -> Option<&Output> {
        self.copies.as_ref()
    }

    /// Whether it shows anything: a part of the desktop, or a copy.
    pub fn is_used(&self) -> bool {
        self.enabled || self.copies.is_some()
    }

    /// What it is now.
    pub fn now(&self) -> Want {
        Want {
            enabled: self.is_used(),
            mode: self.output.current_mode().unwrap_or_else(|| self.preferred()),
            scale: self.scale,
            at: self.fixed_at,
            transform: Some(self.output.current_transform()),
            copy_of: self.copy_of.clone(),
            vrr: self.vrr,
        }
    }

    /// `w` as this screen can be it: its mode matched to one of its own within half a hertz (`closest_mode`).
    fn fit(&self, mut w: Want) -> Result<Want, String> {
        if let Some(m) = closest_mode(&self.output.modes(), w.mode) {
            w.mode = m;
        }
        check(&w).map_err(|e| format!("{}: {e}", self.output.name()))?;
        Ok(w)
    }
}

/// Where a screen was put, the size that place was counted with, and the size it has, in points.
type Counted = (Option<Point<i32, Logical>>, Size<i32, Logical>, Size<i32, Logical>);

/// Where the screens go when some have another size than their places were counted with (`Want::drawn_scale`): one put against
/// another's right or bottom edge stands against it still. Saved places would otherwise leave a strip between two screens, or lay
/// one over the other. A place counted with the size the other one has is left alone.
fn edges_kept(screens: &[Counted]) -> Vec<Option<Point<i32, Logical>>> {
    let mut to: Vec<Option<[i32; 2]>> = screens.iter().map(|s| s.0.map(|p| [p.x, p.y])).collect();
    let was: Vec<_> = (screens.iter().zip(&to)).filter_map(|(s, p)| Some((*p)?).map(|p| (p, [s.1.w, s.1.h], [s.2.w, s.2.h]))).collect();
    let placed: Vec<usize> = (0..to.len()).filter(|&i| to[i].is_some()).collect();
    for (along, across) in [(0, 1), (1, 0)] {
        // the nearest to the left (the top) first: the one a screen stands against has its new place before it
        let mut order: Vec<usize> = (0..was.len()).collect();
        order.sort_by_key(|&i| was[i].0[along]);
        for &i in &order {
            let (at, size, _) = was[i];
            let against = order.iter().copied().find(|&j| {
                let (a, s, _) = was[j];
                a[along] + s[along] == at[along] && a[across] < at[across] + size[across] && at[across] < a[across] + s[across]
            });
            let edge = against.and_then(|j| Some(to[placed[j]]?[along] + was[j].2[along]));
            if let (Some(edge), Some(p)) = (edge, &mut to[placed[i]]) {
                p[along] = edge;
            }
        }
    }
    to.into_iter().map(|p| p.map(|[x, y]| (x, y).into())).collect()
}

fn check(w: &Want) -> Result<(), String> {
    let (mw, mh) = (w.mode.size.w, w.mode.size.h);
    if !(1..=16384).contains(&mw) || !(1..=16384).contains(&mh) || w.mode.refresh < 0 {
        return Err(format!("{mw}x{mh}: not a mode"));
    }
    if !w.scale.is_finite() || !(0.25..=8.0).contains(&w.scale) {
        return Err(format!("scale {}: 0.25 to 8", w.scale));
    }
    if w.at.is_some_and(|p| p.x.abs() > 65536 || p.y.abs() > 65536) {
        return Err("a place within 65536 of the origin".into());
    }
    Ok(())
}

impl App {
    /// A screen appears (at start, or plugged in): its wl_output, and the mode, scale and place Settings' file gives it. One of
    /// the same name goes: another monitor was on the connector.
    /// A laptop's own screen is listed before the others (Settings > Displays numbers it 1) and, unless placed elsewhere, laid
    /// out first, at the left: also when it comes back after the lid.
    pub fn add_output(&mut self, output: Output, default_scale: f64) {
        let name = output.name();
        let mut new = Head {
            output,
            enabled: false,
            global: None,
            default_scale,
            scale: default_scale,
            fixed_at: None,
            stands_in: false,
            shown_since: None,
            copy_of: None,
            copies: None,
            vrr: None,
        };
        let mut to_be = self.as_they_are();
        let at = match to_be.iter().position(|(h, _)| h.output.name() == name) {
            Some(i) => {
                to_be.remove(i);
                i
            }
            None if crate::laptop::is_internal(&name) => {
                to_be.iter().position(|(h, _)| !crate::laptop::is_internal(&h.output.name())).unwrap_or(to_be.len())
            }
            None => to_be.len(),
        };
        let preferred = new.preferred();
        let mut want = want_from_rules(&self.heads.rules, &name, preferred, &new.output.modes(), default_scale);
        want.enabled &= !self.kept_off(&name);
        want.copy_of = want.copy_of.filter(|_| !self.is_virtual(&name));
        if want.enabled {
            self.stand_ins_off(&mut to_be);
        }
        // the rules may not switch the only screen off
        new.stands_in = !want.enabled && !to_be.iter().any(|(_, w)| w.enabled);
        want.enabled |= new.stands_in;
        let off = (!want.enabled).then(|| new.output.clone());
        let want = new.fit(want).unwrap_or_else(|e| {
            eprintln!("yggdrasil-compositor: {e}; it keeps its own mode and scale");
            Want { enabled: true, mode: preferred, scale: 1.0, at: None, transform: None, copy_of: None, vrr: None }
        });
        to_be.insert(at, (new, want));
        // (never refused: a screen is on)
        let _ = self.set_outputs(to_be, false);
        // the one that is on may be without a link, and gets its time to come back
        if let Some(o) = off.filter(|_| !self.heads.leaving.is_empty()) {
            use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
            let _ = self.loop_handle.insert_source(Timer::from_duration(UNPLUG_GRACE), move |_, _, app| {
                app.stand_in(&o);
                TimeoutAction::Drop
            });
        }
    }

    /// After every pass of the loop: since when each screen shows the session (`shown` on the control socket). It does not while it
    /// is off or another terminal has it, or covered by the lock screen or by a program of ours that covers all of it: the idle watch
    /// (dimmed or black), the splash (after sign-in, or as the screensaver), and the screenshot and the colour picker, which show it
    /// frozen. Nor does it with something drawn over every panel (`scene`): the window switcher, its hint, the question of an empty
    /// desktop, what is being dragged, or where it lies over the Overlay layer (alerts) an X11 menu (some stay for hours) or the sign
    /// of the modifiers that sticky keys hold.
    pub fn note_shown(&mut self) {
        let covers =
            |l: &LayerSurface| matches!(l.namespace(), "yggdrasil-dim" | "yggdrasil-splash" | "yggdrasil-shot" | "yggdrasil-colorpicker");
        let away = self.locked || self.session_paused || self.drag_icons().next().is_some();
        let own = [self.switcher.as_ref().map(|s| &s.output), self.hint.as_ref().map(|h| &h.output), self.chooser.map(|_| &self.output)];
        let signs: Vec<_> = self.heads.list.iter().filter_map(|h| self.held_sign_at(&h.output)).collect();
        let menus: Vec<_> = self.overlays.iter().filter(|x| x.wl_surface().is_some()).map(|x| self.overlay_rect(x)).chain(signs).collect();
        for h in &mut self.heads.list {
            let lit = h.enabled && self.power.is_on(&h.output);
            let (map, at) = (layer_map_for_output(&h.output), h.output.current_location());
            let alerts = || map.layers_on(Layer::Overlay).filter_map(|l| map.layer_geometry(l));
            let under_menu = || alerts().any(|a| menus.iter().any(|m| m.overlaps(Rectangle::new(a.loc + at, a.size))));
            let shows = lit && !away && !own.contains(&Some(&h.output)) && !map.layers().any(covers) && !under_menu();
            h.shown_since = shows.then(|| h.shown_since.unwrap_or_else(Instant::now));
        }
    }

    /// `o`, which Settings' file has off, goes on when no screen that is on has a link: nobody could see anything otherwise, nor
    /// sign in at the lock. It goes off again as soon as one that is to be on is there (`stand_ins_off`).
    fn stand_in(&mut self, o: &Output) {
        let without_link = self.leaving_outputs();
        let mut to_be = self.as_they_are();
        if without_link.contains(o) || to_be.iter().any(|(h, w)| w.enabled && !without_link.contains(&h.output)) {
            return;
        }
        let Some((h, w)) = to_be.iter_mut().find(|(h, _)| h.output == *o) else { return };
        eprintln!("yggdrasil-compositor: {} goes on: no other screen is connected", o.name());
        h.stands_in = true;
        w.enabled = true;
        let _ = self.set_outputs(to_be, false);
    }

    /// (One that Settings switched on meanwhile stays.)
    fn stand_ins_off(&self, to_be: &mut [(Head, Want)]) {
        for (h, w) in to_be.iter_mut().filter(|(h, _)| h.stands_in) {
            w.enabled = self.settings_has_on(h);
        }
    }

    fn settings_has_on(&self, h: &Head) -> bool {
        want_from_rules(&self.heads.rules, &h.output.name(), h.preferred(), &h.output.modes(), h.default_scale).enabled
    }

    /// A screen goes: as switched off, then forgotten. The last one that is on stays.
    pub fn remove_output(&mut self, o: &Output) -> Result<(), String> {
        let mut to_be = self.as_they_are();
        to_be.retain(|(h, _)| h.output != *o);
        self.set_outputs(to_be, false)
    }

    /// The connectors changed, as the backend found them: `came` are the screens whose link is there now, one of
    /// `leaving_outputs` that is back or a new one (with the scale it has when nothing says another), `gone` those that lost
    /// theirs, and `at_once` the names of those that have no time to come back: a laptop's closed lid takes them off, or their
    /// GPU went.
    pub fn connectors_changed(&mut self, came: Vec<(Output, f64)>, gone: &[Output], at_once: &[String]) {
        let kept = self.leaving_outputs();
        let (back, new): (Vec<_>, Vec<_>) = came.into_iter().partition(|(o, _)| kept.contains(o));
        // the ones that are back first: a new one takes the place of the last screen, when that is still gone
        for (o, _) in back {
            self.output_back(&o);
        }
        for (o, scale) in new {
            self.add_output(o, scale);
        }
        for o in gone {
            match at_once.contains(&o.name()) {
                true => self.let_go(o),
                false => self.output_unplugged(o),
            }
        }
    }

    /// A screen's link went: it stays, with its windows and panels, for UNPLUG_GRACE. Nothing changes for programs meanwhile.
    fn output_unplugged(&mut self, o: &Output) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        if self.leaving_outputs().contains(o) {
            return;
        }
        let gone = o.clone();
        let timer = self.loop_handle.insert_source(Timer::from_duration(UNPLUG_GRACE), move |_, _, app| {
            app.let_go(&gone);
            TimeoutAction::Drop
        });
        match timer {
            Ok(t) => {
                self.heads.leaving.push(Leaving { output: o.clone(), timer: Some(t) });
                // nothing is shown on it: a lock does not wait for it
                self.settle_lock();
            }
            Err(_) => self.let_go(o),
        }
    }

    /// A screen without a link has had its time, or gets none: it goes, unless it is the last one (`Leaving`).
    fn let_go(&mut self, o: &Output) {
        self.heads.leaving.retain(|l| l.output != *o);
        let name = o.name();
        match self.remove_output(o) {
            Ok(()) => eprintln!("yggdrasil-compositor: {name} is gone: removed"),
            Err(_) => {
                eprintln!("yggdrasil-compositor: {name} is gone and the only screen: kept until it is back or another one is on");
                self.heads.leaving.push(Leaving { output: o.clone(), timer: None });
                self.settle_lock();
                // a laptop taken from its dock: its own screen, off while a monitor is used
                let own = self.heads.list.iter().find(|h| !h.is_used() && crate::laptop::is_internal(&h.output.name()));
                if let Some(own) = own.map(|h| h.output.clone()) {
                    self.stand_in(&own);
                }
            }
        }
    }

    /// A screen whose link went is back: it is as it was.
    fn output_back(&mut self, o: &Output) {
        self.forget_leaving(|x| x == o);
        eprintln!("yggdrasil-compositor: {} came back: kept as it was", o.name());
        if self.heads.list.iter().any(|h| h.output == *o && h.is_used() && !h.stands_in) && self.heads.list.iter().any(|h| h.stands_in) {
            let mut to_be = self.as_they_are();
            self.stand_ins_off(&mut to_be);
            let _ = self.set_outputs(to_be, false);
        }
        // its mode may be a slightly different one now, which Smithay has told XWayland in the screen's own pixels
        self.follow_scale();
        self.wake();
    }

    fn forget_leaving(&mut self, which: impl Fn(&Output) -> bool) {
        let (forgotten, left) = std::mem::take(&mut self.heads.leaving).into_iter().partition(|l| which(&l.output));
        self.heads.leaving = left;
        let forgotten: Vec<Leaving> = forgotten;
        for t in forgotten.into_iter().filter_map(|l| l.timer) {
            self.loop_handle.remove(t);
        }
    }

    /// The screens without a link that are still kept (the hardware backend gives one its CRTC again when it is back).
    pub fn leaving_outputs(&self) -> Vec<Output> {
        self.heads.leaving.iter().map(|l| l.output.clone()).collect()
    }

    /// Whether the screen on the connector `name` is on, or would be once it is set up, as Settings' file has it.
    pub fn on_once_set_up(&self, name: &str) -> bool {
        match self.head(name) {
            Some(h) => h.is_used(),
            None => want_from_rules(&self.heads.rules, name, Mode { size: (1, 1).into(), refresh: 0 }, &[], 1.0).enabled,
        }
    }

    /// The hardware backend could not set the mode asked for a screen (its GPU refused it, or the screen has no such mode): the
    /// screen is put back at `kept`,
    /// the mode its CRTC still has, as a change like any other (wl_output, Settings through wlr-output-management, X11 programs,
    /// the layout and the windows on it), so nothing goes on showing a mode it does not run.
    pub fn mode_kept(&mut self, name: &str, kept: Mode) {
        let Some(h) = self.head(name) else { return };
        let w = Want { mode: kept, ..h.now() };
        if let Err(e) = self.configure_outputs(vec![(name.to_string(), w)], false) {
            eprintln!("yggdrasil-compositor: {name}: not put back at the mode it has: {e}");
        }
    }

    /// Whether every screen that is on and stays on can have the mode `changes` asks for it (matched as `configure_outputs`
    /// matches it), as its backend says (`mode_check`: the hardware backend's test commit). A program applying or testing a
    /// configuration through wlr-output-management is answered 'failed' when one cannot, and nothing changes; before, it was
    /// told 'succeeded' and the screen put back a frame later (`mode_kept`).
    pub fn modes_taken(&mut self, changes: &[(String, Want)]) -> Result<(), String> {
        for (name, w) in changes {
            let Some(h) = self.heads.list.iter().find(|h| h.output.name() == *name) else { continue };
            if !w.enabled || !h.enabled {
                continue;
            }
            let mode = closest_mode(&h.output.modes(), w.mode).unwrap_or(w.mode);
            if h.output.current_mode() == Some(mode) {
                continue;
            }
            if let Some(check) = self.mode_check.as_mut() {
                check(name, mode)
                    .map_err(|e| format!("{name}: {}x{} at {} Hz: {e}", mode.size.w, mode.size.h, mode.refresh as f64 / 1000.0))?;
            }
        }
        Ok(())
    }

    /// Set screens to what `changes` says (the others stay as they are). With `test_only` nothing changes: only whether it could.
    /// A mode is matched to the screen's own within half a hertz (`closest_mode`).
    pub fn configure_outputs(&mut self, changes: Vec<(String, Want)>, test_only: bool) -> Result<(), String> {
        if let Some((name, _)) = changes.iter().find(|(n, _)| self.head(n).is_none()) {
            return Err(format!("no output {name}"));
        }
        let mut to_be = self.as_they_are();
        for (h, w) in &mut to_be {
            if let Some((_, want)) = changes.iter().rev().find(|(n, _)| *n == h.output.name()) {
                *w = h.fit(want.clone())?;
            }
        }
        self.set_outputs(to_be, test_only)
    }

    /// Every screen, and what it is now: what `set_outputs` is given, with the changes made to it.
    fn as_they_are(&self) -> Vec<(Head, Want)> {
        self.heads.list.iter().map(|h| (h.clone(), h.now())).collect()
    }

    /// The one place the screens change: `to_be` is every screen there is to be, and what it is to be. One that it leaves out
    /// goes, and so does the last screen kept without a link once another one is on. They are told apart by their `Output`: a
    /// new one may have the name of one that goes.
    fn set_outputs(&mut self, mut to_be: Vec<(Head, Want)>, test_only: bool) -> Result<(), String> {
        let without_link = self.leaving_outputs();
        if to_be.iter().any(|(h, w)| w.enabled && !without_link.contains(&h.output)) {
            to_be.retain(|(h, _)| !self.heads.leaving.iter().any(|l| l.timer.is_none() && l.output == h.output));
        }
        if !to_be.iter().any(|(_, w)| w.enabled) {
            return Err("at least one screen stays on".into());
        }
        if test_only {
            return Ok(());
        }
        // the copies: lit, and off as far as the desktop goes. (A source is a screen of its own, so one of those is always on.)
        let asked: Vec<(String, bool, Option<String>)> =
            to_be.iter().map(|(h, w)| (h.output.name(), w.enabled, w.copy_of.clone().filter(|n| *n != h.output.name()))).collect();
        let of: Vec<Option<Output>> = sources(&asked).into_iter().map(|i| i.map(|i| to_be[i].0.output.clone())).collect();
        for (((h, w), of), (_, _, copy_of)) in to_be.iter_mut().zip(of).zip(asked) {
            w.enabled &= of.is_none();
            (h.copies, h.copy_of, h.vrr) = (of, copy_of, w.vrr);
        }
        self.wake();
        // where each screen was, for the windows on it
        let before: Vec<(String, Rectangle<i32, Logical>)> =
            self.heads.list.iter().filter(|h| h.enabled).map(|h| (h.output.name(), state::output_rect(&h.output))).collect();
        // a screen whose scale alone changes: XWayland is told its resolution at the new scale first (xwayland.rs,
        // `tell_x11_mode`), and Smithay's `done` gives it that with the screen's new size. Smithay is given the mode only when
        // it is another: it tells every client the mode it is given, and Xwayland 26.1 would make the X screen that large
        // for a moment
        let x11 = crate::xwayland::x11_scale_now(to_be.iter().filter(|(_, w)| w.enabled).map(|(_, w)| w.drawn_scale()));
        for (h, w) in &to_be {
            if h.output.current_mode() == Some(w.mode) && h.output.current_scale().fractional_scale() != w.drawn_scale() {
                self.tell_x11_mode(&h.output, w.drawn_scale(), x11, true, false);
            }
        }
        let was = std::mem::take(&mut self.heads.list);
        // the screens that go, removed or switched off, with their wl_output, and the ones that come
        let removed = was.into_iter().filter(|h| h.enabled && !to_be.iter().any(|(x, _)| x.output == h.output));
        let mut gone: Vec<(Output, Option<GlobalId>)> = removed.map(|h| (h.output, h.global)).collect();
        let mut came = vec![];
        for (mut h, w) in to_be {
            let new_mode = h.output.current_mode() != Some(w.mode);
            let scale = w.drawn_scale();
            if new_mode || h.output.current_scale().fractional_scale() != scale {
                h.output.change_current_state(new_mode.then_some(w.mode), None, Some(Scale::Fractional(scale)), None);
            }
            h.scale = w.scale;
            if let Some(t) = w.transform.filter(|t| *t != h.output.current_transform()) {
                h.output.change_current_state(None, Some(t), None, None);
            }
            h.fixed_at = w.at;
            if w.enabled && !h.enabled {
                came.push(h.output.clone());
            } else if !w.enabled && h.enabled {
                gone.push((h.output.clone(), h.global.take()));
            }
            h.enabled = w.enabled;
            h.stands_in &= w.enabled;
            self.heads.list.push(h);
        }
        let list: Vec<Output> = self.heads.list.iter().map(|h| h.output.clone()).collect();
        self.forget_leaving(|o| !list.contains(o));
        // programs hear of a new screen before another goes, so none is left without any; one with the name of a screen that
        // goes comes after it, as no two have one name
        let (after, first): (Vec<Output>, Vec<Output>) = came.into_iter().partition(|o| gone.iter().any(|(g, _)| g.name() == o.name()));
        for o in &first {
            self.announce_output(o, true);
        }
        self.layout_outputs();
        for (o, global) in gone {
            if let Some(id) = global {
                self.end_global(id);
            }
            self.output_gone(&o);
        }
        for o in &after {
            self.announce_output(o, true);
        }
        self.windows_follow_outputs(&before);
        self.keep_pointer_on_screens(&before);
        self.output_resized();
        self.keep_clear();
        self.output_list_changed();
        // X11 programs follow the screens' scale (xwayland.rs)
        self.follow_scale();
        // a lock waits for the screens that are on now
        self.settle_lock();
        Ok(())
    }

    /// Tell programs that a screen is there (its wl_output), or that it went.
    pub fn announce_output(&mut self, o: &Output, there: bool) {
        let dh = self.display_handle.clone();
        let Some(h) = self.heads.list.iter_mut().find(|h| h.output == *o) else { return };
        if there {
            h.global.get_or_insert_with(|| h.output.create_global::<App>(&dh));
        } else if let Some(id) = h.global.take() {
            self.end_global(id);
        }
    }

    /// Programs are told that a screen's wl_output went. The global itself goes a little later, so a program binding it just now
    /// does not fail.
    fn end_global(&mut self, id: GlobalId) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        self.display_handle.disable_global::<App>(id.clone());
        let _ = self.loop_handle.insert_source(Timer::from_duration(Duration::from_secs(10)), move |_, _, app| {
            app.display_handle.remove_global::<App>(id.clone());
            TimeoutAction::Drop
        });
    }

    /// The screens that are on, in the space: each where it was put, the others side by side to the right of them all.
    fn layout_outputs(&mut self) {
        let heads: Vec<&Head> = self.heads.list.iter().filter(|h| h.enabled).collect();
        let places = edges_kept(&heads.iter().map(|h| (h.fixed_at, h.size_asked(), state::logical_size(&h.output))).collect::<Vec<_>>());
        let on: Vec<(Output, Option<Point<i32, Logical>>)> = heads.iter().map(|h| h.output.clone()).zip(places).collect();
        let mut right = on.iter().filter_map(|(o, at)| at.map(|p| p.x + state::logical_size(o).w)).max().unwrap_or(0);
        for (o, at) in &on {
            let p = at.unwrap_or_else(|| {
                let p = Point::from((right, 0));
                right += state::logical_size(o).w;
                p
            });
            if o.current_location() != p {
                o.change_current_state(None, None, None, Some(p));
            }
            self.space.map_output(o, p);
        }
        self.choose_main();
    }

    /// The main screen (windows maximize and the switcher shows there; X11 programs are told it is the primary one), as the
    /// panel's dock and Settings have it (yggdrasil_conf::display::pick): the monitor chosen in Settings > Displays when it is
    /// on, else a laptop's own screen (so it is main again when the lid opens), else the one at the top left.
    pub fn choose_main(&mut self) {
        let on: Vec<Output> = self.heads.list.iter().filter(|h| h.enabled).map(|h| h.output.clone()).collect();
        let props: Vec<(String, smithay::output::PhysicalProperties, Point<i32, Logical>)> =
            on.iter().map(|o| (o.name(), o.physical_properties(), o.current_location())).collect();
        let seen: Vec<yggdrasil_conf::display::Seen> = props
            .iter()
            .map(|(name, p, at)| yggdrasil_conf::display::Seen { connector: name, make: &p.make, model: &p.model, x: at.x, y: at.y })
            .collect();
        let main = yggdrasil_conf::display::pick(self.main_choice.as_ref(), &seen).map(|i| on[i].clone());
        let Some(main) = main.filter(|m| *m != self.output) else { return };
        self.output = main;
        if let Some(wm) = self.xwm.as_mut() {
            let _ = wm.set_randr_primary_output(Some(&self.output));
        }
    }

    /// Read monitors.lua again when it changed (or appeared, or went), and set the screens to it: at start, on `reload` and when
    /// the config files' watch saw it change (configs.rs).
    pub fn reload_monitors(&mut self) {
        if self.heads.list.is_empty() {
            return;
        }
        let path = monitors_path();
        let t = crate::configs::stamp(&path);
        if self.heads.rules_stamp == Some(t) {
            return;
        }
        self.heads.rules_stamp = Some(t);
        self.heads.rules = std::fs::read_to_string(&path).map(|s| parse_rules(&s)).unwrap_or_default();
        let changes: Vec<(String, Want)> = self
            .heads
            .list
            .iter()
            .map(|h| {
                let name = h.output.name();
                let mut want = want_from_rules(&self.heads.rules, &name, h.preferred(), &h.output.modes(), h.default_scale);
                want.enabled &= !self.kept_off(&name);
                // one that has the session to itself stays at the corner
                if self.is_virtual(&name) {
                    (want.at, want.copy_of) = (h.fixed_at, None);
                }
                (name, want)
            })
            .collect();
        if let Err(e) = self.configure_outputs(changes, false) {
            eprintln!("yggdrasil-compositor: monitors.lua: {e}; the screens stay as they are");
        }
    }

    pub fn is_virtual(&self, name: &str) -> bool {
        self.heads.virtuals.iter().any(|v| v.name == name)
    }

    /// Whether a virtual screen that has the session to itself keeps the screen `name` off.
    pub fn kept_off(&self, name: &str) -> bool {
        self.heads.virtuals.iter().any(|v| v.off.iter().any(|n| n == name))
    }

    /// `virtual-output add NAME WxH@SCALE@HZ [alone]`: a screen without a monitor, to the right of the others; one of that name
    /// that is there takes the new size. `alone`: every other screen goes off for as long as it is there, so the windows, the
    /// bar and the dock are on it and the monitors are dark (`remove_virtual` puts them back).
    pub fn add_virtual(&mut self, name: &str, spec: &crate::headless::OutputSpec, alone: bool) -> Result<(), String> {
        if !crate::headless::output_name_ok(name) {
            return Err(format!("{name}: letters, digits and dashes, 32 at most"));
        }
        let made = crate::headless::Connector::new(name.to_string(), *spec).output();
        let mode = made.preferred_mode().ok_or("a screen without a mode")?;
        check(&Want { enabled: true, mode, scale: spec.scale, at: None, transform: None, copy_of: None, vrr: None })?;
        if self.is_virtual(name) {
            let h = self.heads.list.iter_mut().find(|h| h.output.name() == name).ok_or_else(|| format!("no output {name}"))?;
            h.default_scale = spec.scale;
            let (o, want) = (h.output.clone(), Want { enabled: true, mode, scale: spec.scale, ..h.now() });
            let olds: Vec<Mode> = [o.current_mode(), o.preferred_mode()].into_iter().flatten().filter(|m| *m != mode).collect();
            o.set_preferred(mode);
            // (its own mode exactly, not one within half a hertz of it that goes in a moment)
            self.configure_outputs(vec![(name.to_string(), want)], false)?;
            if o.current_mode() == Some(mode) {
                olds.into_iter().for_each(|m| o.delete_mode(m));
            }
        } else if self.head(name).is_some() {
            return Err(format!("{name} is a real screen"));
        } else if self.heads.virtuals.len() >= VIRTUALS_MAX {
            return Err(format!("{VIRTUALS_MAX} virtual screens at most"));
        } else {
            self.heads.virtuals.push(Virtual { name: name.to_string(), off: vec![] });
            self.add_output(made, spec.scale);
            eprintln!("yggdrasil-compositor: the virtual screen {name} is there ({}x{})", spec.w, spec.h);
        }
        if alone {
            let others: Vec<(String, Want)> = (self.heads.list.iter())
                .filter(|h| h.is_used() && h.output.name() != name)
                .map(|h| (h.output.name(), Want { enabled: false, ..h.now() }))
                .collect();
            let own = self.head(name).ok_or_else(|| format!("no output {name}"))?.now();
            let names: Vec<String> = others.iter().map(|(n, _)| n.clone()).collect();
            let mut changes = others;
            changes.push((name.to_string(), Want { enabled: true, at: Some((0, 0).into()), ..own }));
            self.configure_outputs(changes, false)?;
            if let Some(v) = self.heads.virtuals.iter_mut().find(|v| v.name == name) {
                v.off.extend(names);
            }
        }
        // whoever asks for it is there: lit, although the screens had gone dark
        if let Some(o) = self.head(name).map(|h| h.output.clone()) {
            self.set_output_power(&o, true);
        }
        Ok(())
    }

    /// Someone is at the computer: a virtual screen that keeps its monitors off goes.
    pub fn end_alone(&mut self) {
        let alone: Vec<String> = self.heads.virtuals.iter().filter(|v| !v.off.is_empty()).map(|v| v.name.clone()).collect();
        for name in alone {
            if let Err(e) = self.remove_virtual(&name) {
                eprintln!("yggdrasil-compositor: {name}: {e}");
            }
        }
    }

    /// `virtual-output remove NAME`: the screens it kept off are back on, where they were, with its windows; then it goes.
    /// Refused while no other screen is there to take them (the monitor was unplugged meanwhile).
    pub fn remove_virtual(&mut self, name: &str) -> Result<(), String> {
        let v = self.heads.virtuals.iter().position(|v| v.name == name).ok_or_else(|| format!("no virtual screen {name}"))?;
        let (o, own) = self.head(name).map(|h| (h.output.clone(), h.now())).ok_or_else(|| format!("no output {name}"))?;
        let back: Vec<(String, Want)> = (self.heads.list.iter())
            .filter(|h| !h.is_used() && self.heads.virtuals[v].off.contains(&h.output.name()))
            .map(|h| (h.output.name(), Want { enabled: true, ..h.now() }))
            .collect();
        if back.is_empty() && !self.heads.list.iter().any(|h| h.enabled && h.output.name() != name) {
            return Err("no other screen is there: it stays".into());
        }
        if !back.is_empty() {
            // first out of the way, to the right of them all, so no two screens lie over each other
            let right = back.iter().map(|(_, w)| w.at.map_or(0, |p| p.x) + (w.mode.size.w as f64 / w.drawn_scale()).ceil() as i32).max();
            let mut changes = back.clone();
            changes.push((name.to_string(), Want { at: Some((right.unwrap_or(0).clamp(0, 65536), 0).into()), ..own }));
            self.configure_outputs(changes, false)?;
        }
        self.remove_output(&o)?;
        self.heads.virtuals.remove(v);
        for (n, _) in &back {
            if let Some(o) = self.head(n).map(|h| h.output.clone()) {
                self.set_output_power(&o, true);
            }
        }
        eprintln!("yggdrasil-compositor: the virtual screen {name} is gone");
        Ok(())
    }

    /// The screens' list or settings changed: wlr-output-management's programs are told.
    fn output_list_changed(&mut self) {
        let heads: Vec<crate::outputmgmt::HeadState> = self.heads.list.iter().map(crate::outputmgmt::HeadState::of).collect();
        let dh = self.display_handle.clone();
        self.heads.mgmt.changed(&dh, &heads);
    }

    /// The screens that show a copy, each with the one it copies.
    pub fn copies(&self) -> impl Iterator<Item = (&Output, &Output)> {
        self.heads.list.iter().filter_map(|h| Some((&h.output, h.copies.as_ref()?)))
    }

    /// The screen that `o` shows a copy of, while it does.
    pub fn copied_by(&self, o: &Output) -> Option<&Output> {
        self.copies().find(|(copy, _)| *copy == o).map(|(_, of)| of)
    }

    /// What monitors.lua says of variable refresh for the screen.
    pub fn vrr_of(&self, o: &Output) -> Option<VrrPolicy> {
        self.heads.list.iter().find(|h| h.output == *o)?.vrr
    }

    /// A screen by name, on or off.
    pub fn head(&self, name: &str) -> Option<&Head> {
        self.heads.list.iter().find(|h| h.output.name() == name)
    }

    /// Turns a screen (`transform NAME N`): its picture, the layout (a turned screen is as wide as it was high), its panels and
    /// windows, and where a touch or the pen lands on it (touch.rs).
    pub fn set_transform(&mut self, name: &str, t: Transform) -> Result<(), String> {
        let mut w = self.head(name).ok_or_else(|| format!("no output {name}"))?.now();
        w.transform = Some(t);
        self.configure_outputs(vec![(name.to_string(), w)], false)
    }

    /// Each screen's name and turn (`transform`).
    pub fn transforms(&self) -> Vec<String> {
        self.heads.list.iter().map(|h| format!("{}\t{}", h.output.name(), transform_number(h.output.current_transform()))).collect()
    }

    /// The screens that can vary their refresh rate (`varies`).
    pub fn varies(&self) -> Vec<String> {
        let can = |h: &&Head| h.output.user_data().get::<VariesRate>().is_some();
        self.heads.list.iter().filter(can).map(|h| h.output.name()).collect()
    }

    /// Each built-in panel mounted turned in its case and that turn (`mounted`; the tablet watcher adds its readings to it).
    pub fn mounted(&self) -> Vec<String> {
        self.heads
            .list
            .iter()
            .filter_map(|h| h.output.user_data().get::<Mounted>().map(|m| format!("{}\t{}", h.output.name(), transform_number(m.0))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a screen was placed (None: nowhere), the size it was counted with then, and its size now.
    type Placed = (Option<(i32, i32)>, (i32, i32), (i32, i32));

    #[test]
    fn screens_beside_one_of_another_size_than_counted_stand_against_it_still() {
        let run = |screens: &[Placed]| -> Vec<Option<(i32, i32)>> {
            let s: Vec<_> = screens.iter().map(|(p, was, is)| (p.map(Into::into), (*was).into(), (*is).into())).collect();
            edges_kept(&s).into_iter().map(|p| p.map(|p| (p.x, p.y))).collect()
        };
        let (moved, now) = ((1289, 859), (1302, 868)); // 2256x1504 at 175 %
        let same = (1920, 1080);
        // one beside it, one beside that one, and one below it
        assert_eq!(
            run(&[
                (Some((3209, 0)), same, same),
                (Some((0, 0)), moved, now),
                (Some((1289, 0)), same, same),
                (Some((0, 859)), same, same),
                (None, same, same)
            ]),
            [Some((3222, 0)), Some((0, 0)), Some((1302, 0)), Some((0, 868)), None]
        );
        // counted with the size it has (Settings wrote the file since): as written
        assert_eq!(run(&[(Some((0, 0)), moved, now), (Some((1302, 0)), same, same)]), [Some((0, 0)), Some((1302, 0))]);
        // to the left of it, or apart from it on purpose: as written
        assert_eq!(run(&[(Some((0, 0)), moved, now), (Some((-1920, 0)), same, same)]), [Some((0, 0)), Some((-1920, 0))]);
        assert_eq!(run(&[(Some((0, 0)), moved, now), (Some((1289, 4000)), same, same)]), [Some((0, 0)), Some((1289, 4000))]);
    }

    fn mode(w: i32, h: i32, mhz: i32) -> Mode {
        Mode { size: (w, h).into(), refresh: mhz }
    }

    #[test]
    fn a_screens_copy_and_its_own_refresh_are_read() {
        let r = parse_rules(
            "hl.monitor({ output = \"HDMI-A-1\", mode = \"1920x1080@60.00\", position = \"auto\", scale = 1, mirror = \"DP-1\", vrr = 0 })\n\
             hl.monitor({ output = \"DP-1\", vrr = 1 })\nhl.monitor({ output = \"DP-2\", mirror = \"\", vrr = 3 })\n",
        );
        assert_eq!((r[0].copy_of.as_deref(), r[0].vrr), (Some("DP-1"), Some(VrrPolicy::Never)));
        assert_eq!((r[1].copy_of.as_deref(), r[1].vrr), (None, Some(VrrPolicy::Always)));
        assert_eq!((r[2].copy_of.as_deref(), r[2].vrr), (None, None));
    }

    #[test]
    fn a_copy_needs_a_screen_of_its_own_to_copy() {
        let list = |l: &[(&str, bool, Option<&str>)]| -> Vec<(String, bool, Option<String>)> {
            l.iter().map(|(n, on, of)| (n.to_string(), *on, of.map(String::from))).collect()
        };
        assert_eq!(sources(&list(&[("A", true, None), ("B", true, Some("A"))])), [None, Some(0)]);
        // its source is off, or not there: a screen of its own
        assert_eq!(sources(&list(&[("A", false, None), ("B", true, Some("A"))])), [None, None]);
        assert_eq!(sources(&list(&[("B", true, Some("A"))])), [None]);
        // off itself; copies of each other; a copy of a copy
        assert_eq!(sources(&list(&[("A", true, None), ("B", false, Some("A"))])), [None, None]);
        assert_eq!(sources(&list(&[("A", true, Some("B")), ("B", true, Some("A"))])), [None, None]);
        assert_eq!(sources(&list(&[("A", true, None), ("B", true, Some("A")), ("C", true, Some("B"))])), [None, Some(0), None]);
    }

    #[test]
    fn settings_monitors_file_is_read() {
        // as packages/settings (monitors_lua) writes it
        let text = "-- Written by Settings > Displays. Loaded by Yggdrasil's compositor.\n\
            hl.monitor({ output = \"DP-1\", mode = \"3440x1440@174.96\", position = \"0x0\", scale = 1 })\n\
            hl.monitor({ output = \"HDMI-A-1\", disabled = true })\n\
            hl.monitor({ output = \"DP-2\", mode = \"1920x1080@60.00\", position = \"-1920x200\", scale = 1.25 })\n";
        let r = parse_rules(text);
        assert_eq!(r.len(), 3);
        assert_eq!(
            r[0],
            Rule {
                output: "DP-1".into(),
                mode: Some(mode(3440, 1440, 174_960)),
                pick: None,
                at: Some((0, 0).into()),
                scale: Some(1.0),
                transform: None,
                disabled: false,
                copy_of: None,
                vrr: None
            }
        );
        assert!(r[1].disabled && r[1].output == "HDMI-A-1" && r[1].mode.is_none());
        assert_eq!((r[2].at, r[2].scale), (Some((-1920, 200).into()), Some(1.25)));
        // a rule for every screen and one written by hand
        let r = parse_rules(
            "hl.monitor({ output = \"\", mode = \"highrr\", position = \"auto\", scale = 1 }) -- every screen\n\
            hl.monitor({output='X-1',mode='800x600'}) -- hl.monitor({ output = \"Y\" })\n",
        );
        assert_eq!(r.len(), 2, "a call in a comment is not one");
        assert_eq!((r[0].output.as_str(), r[0].mode, r[0].at, r[0].scale), ("", None, None, Some(1.0)));
        assert_eq!(r[1].mode, Some(mode(800, 600, 60_000)));
        assert!(parse_rules("print('hl.monitor(')").is_empty());
        // a turn (Settings' `transform`, wl_output's numbers); anything else is no turn
        let r = parse_rules(
            "hl.monitor({ output = \"eDP-1\", mode = \"1920x1200@60\", position = \"0x0\", scale = 1.25, transform = 1 })\n\
            hl.monitor({ output = \"DP-1\", transform = 7 })\nhl.monitor({ output = \"DP-2\", transform = 9 })\n",
        );
        assert_eq!(r.iter().map(|r| r.transform).collect::<Vec<_>>(), [Some(Transform::_90), Some(Transform::Flipped270), None]);
        // "none" said (Settings writes it once chosen): a turn of its own, so a panel's 'panel orientation' does not turn it
        let r = parse_rules("hl.monitor({ output = \"eDP-1\", transform = 0 })\n");
        assert_eq!(r[0].transform, Some(Transform::Normal));
        assert_eq!(want_from_rules(&r, "eDP-1", mode(1920, 1200, 60_000), &[], 1.0).transform, Some(Transform::Normal));
        assert_eq!(
            (0..9).map(|n| transform_from(n).map(transform_number)).collect::<Vec<_>>()[..8],
            (0..8).map(Some).collect::<Vec<_>>()[..]
        );
    }

    #[test]
    fn a_mode_asked_for_is_matched_within_half_a_hertz() {
        // the laptop's panel offers 60.003 Hz; Settings writes 60
        let modes = [mode(1920, 1200, 60_003), mode(1920, 1200, 48_002), mode(1280, 800, 59_910), mode(1280, 800, 60_000)];
        let want = parse_mode("1920x1200@60").unwrap();
        assert_eq!(closest_mode(&modes, want), Some(mode(1920, 1200, 60_003)));
        assert_eq!(closest_mode(&modes, parse_mode("1920x1200@60.00").unwrap()), Some(mode(1920, 1200, 60_003)));
        assert_eq!(closest_mode(&modes, mode(1280, 800, 59_950)), Some(mode(1280, 800, 59_910)), "the closer of two");
        assert_eq!(closest_mode(&modes, mode(1280, 800, 60_000)), Some(mode(1280, 800, 60_000)), "an exact one first");
        assert_eq!(closest_mode(&modes, mode(1920, 1200, 59_400)), None, "more than half a hertz off");
        assert_eq!(closest_mode(&modes, mode(1920, 1080, 60_000)), None, "another size");
    }

    #[test]
    fn the_last_rule_naming_a_screen_wins_and_others_keep_their_own() {
        let rules =
            parse_rules("hl.monitor({ output = \"A\", scale = 2 })\nhl.monitor({ output = \"A\", scale = 1.5, position = \"100x0\" })\n");
        let pref = mode(1600, 900, 60_000);
        assert_eq!(
            want_from_rules(&rules, "A", pref, &[], 1.0),
            Want { enabled: true, mode: pref, scale: 1.5, at: Some((100, 0).into()), transform: None, copy_of: None, vrr: None }
        );
        assert_eq!(
            want_from_rules(&rules, "B", pref, &[], 1.25),
            Want { enabled: true, mode: pref, scale: 1.25, at: None, transform: None, copy_of: None, vrr: None }
        );
        let all = parse_rules("hl.monitor({ output = \"\", disabled = true })\nhl.monitor({ output = \"B\", scale = 2 })\n");
        assert!(!want_from_rules(&all, "A", pref, &[], 1.0).enabled, "the rule for every screen");
        assert!(want_from_rules(&all, "B", pref, &[], 1.0).enabled, "a rule of its own comes first");
        assert_eq!(parse_mode("2560x1440@143.97Hz"), Some(mode(2560, 1440, 143_970)));
        assert_eq!((parse_mode("preferred"), parse_mode("0x10"), parse_mode("10x10@-1")), (None, None, None));
    }

    /// "WxH@Hz" into modes, the first the monitor's own (preferred)
    fn modes(list: &[&str]) -> Vec<Mode> {
        list.iter().map(|s| parse_mode(s).unwrap()).collect()
    }

    /// An ultrawide's modes (an X34's, as listed on 2026-11-13): 60 Hz
    /// first, the fast modes at its own size later; and two added for the test, the cinema (DCI) 4096x2160 a TV-minded EDID
    /// lists and a 2560x1080 of the same shape within 1 %.
    fn ultrawide() -> Vec<Mode> {
        modes(&[
            "3440x1440@60.00",
            "3840x2160@59.94",
            "3840x2160@29.97",
            "2560x1440@59.95",
            "1920x1080@60.00",
            "3440x1440@180.00",
            "3440x1440@143.85",
            "3440x1440@100.00",
            "3440x1440@85.00",
            "3440x1440@75.00",
            "4096x2160@60.00",
            "2560x1080@119.88",
        ])
    }

    /// A 2560x2880 monitor's (an LG DualUp, the same day): its own mode at 59.98 Hz, and an 800x600 at 60.32 Hz.
    fn tall() -> Vec<Mode> {
        modes(&[
            "2560x2880@59.98",
            "1920x1080@60.00",
            "1920x1080@59.94",
            "1920x1080@50.00",
            "1920x1080@29.97",
            "1280x720@59.94",
            "1280x720@50.00",
            "1024x768@60.00",
            "800x600@60.32",
            "720x576@50.00",
            "720x480@59.94",
        ])
    }

    #[test]
    fn a_screen_nothing_names_runs_at_its_own_size_at_its_fastest_rate() {
        // an empty monitors.lua (or none): its own size at its fastest rate, not the 60 Hz the EDID names first
        let (uw, t) = (ultrawide(), tall());
        assert_eq!(want_from_rules(&[], "DP-1", uw[0], &uw, 1.0).mode, mode(3440, 1440, 180_000));
        assert_eq!(want_from_rules(&[], "DP-3", t[0], &t, 1.0).mode, mode(2560, 2880, 59_980), "not 800x600@60.32");
        // a rule for another screen leaves this one to its own too
        let other = parse_rules("hl.monitor({ output = \"HDMI-A-1\", mode = \"1920x1080@60\" })\n");
        assert_eq!(want_from_rules(&other, "DP-1", uw[0], &uw, 1.0).mode, mode(3440, 1440, 180_000));
        // a laptop's panel whose own mode is already its fastest, and one listing a slower rate at its size: its own
        let panel = modes(&["1920x1200@60.003", "1920x1200@48.002", "1280x800@60.00"]);
        assert_eq!(want_from_rules(&[], "eDP-1", panel[0], &panel, 1.25).mode, panel[0]);
        // headless (one mode, or none known): the command line's
        assert_eq!(want_from_rules(&[], "HEADLESS-1", mode(1600, 900, 60_000), &[], 1.0).mode, mode(1600, 900, 60_000));
        // a rule naming the screen without a mode keeps the preferred one
        let named = parse_rules("hl.monitor({ output = \"DP-1\", scale = 1.25 })\n");
        assert_eq!(want_from_rules(&named, "DP-1", uw[0], &uw, 1.0).mode, uw[0]);
        let words = parse_rules("hl.monitor({ output = \"DP-1\", mode = \"preferred\" })\n");
        assert_eq!(want_from_rules(&words, "DP-1", uw[0], &uw, 1.0).mode, uw[0]);
    }

    #[test]
    fn highrr_and_highres_stay_at_the_screens_own_shape() {
        let (uw, t) = (ultrawide(), tall());
        let rules = parse_rules("hl.monitor({ output = \"\", mode = \"highrr\", position = \"auto\", scale = 1 })\n");
        assert_eq!(rules[0].pick, Some(Pick::HighRr));
        assert_eq!(want_from_rules(&rules, "DP-1", uw[0], &uw, 1.0).mode, mode(3440, 1440, 180_000));
        assert_eq!(want_from_rules(&rules, "DP-3", t[0], &t, 1.0).mode, mode(2560, 2880, 59_980), "not 800x600@60.32");
        let res = parse_rules("hl.monitor({ output = \"\", mode = \"highres\" })\n");
        assert_eq!(res[0].pick, Some(Pick::HighRes));
        // the largest of its own shape: not the 3840x2160 it scales down, nor DCI's 4096x2160; the fastest of that size
        assert_eq!(want_from_rules(&res, "DP-1", uw[0], &uw, 1.0).mode, mode(3440, 1440, 180_000));
        assert_eq!(want_from_rules(&res, "DP-3", t[0], &t, 1.0).mode, mode(2560, 2880, 59_980));
        // a 4K TV's own shape takes in 3840x2160 and 1920x1080, never the cinema 4096x2160
        let tv = modes(&["3840x2160@60.00", "4096x2160@60.00", "1920x1080@120.00", "3840x2160@30.00"]);
        assert_eq!(pick_mode(&tv, tv[0], Pick::HighRes), Some(mode(3840, 2160, 60_000)));
        assert_eq!(pick_mode(&tv, tv[0], Pick::HighRr), Some(mode(1920, 1080, 120_000)), "the fastest of the same shape");
        // no modes known (headless): the screen's own
        assert_eq!(want_from_rules(&rules, "DP-1", uw[0], &[], 1.0).mode, uw[0]);
        // the shapes, within 1 %
        let s = |a: &str, b: &str| same_shape(parse_mode(a).unwrap(), parse_mode(b).unwrap());
        assert!(s("1920x1080", "1366x768") && s("3440x1440", "2560x1080") && s("2560x2880", "2560x2880"));
        assert!(!s("3840x2160", "4096x2160") && !s("2560x2880", "800x600") && !s("3440x1440", "5120x1440"));
        assert!(!s("1920x1080", "1920x1200"), "16:9 is not 16:10");
    }
}
