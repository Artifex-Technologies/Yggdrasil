//! wlr-output-power-management: yggdrasil-idle turns the screens off after the idle time and on again at the first input
//! (`packages/idle/src/power.rs`). Smithay does not ship it, so it is written here.
//!
//! The key, click or turn of the wheel that comes while the screens are off lights them, and no program hears it: nobody saw what it
//! would do. The next one is heard. A single touch lights nothing (touch.rs).
//!
//! One screen can also be turned off and on again in one go (`power NAME again` on the control socket): what yggdrasil-screenwatch's
//! button does for a screen that a driver has left frozen (YGG-863). Only there, and only for a screen nobody streams
//! (`again_refused`).
//!
//! Headless, an output that is off is drawn black and says so in the control socket's `outputs`; the hardware backend switches
//! its CRTC off (udev.rs).

use std::time::{Duration, Instant};

use smithay::output::Output;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New};
use wayland_protocols_wlr::output_power_management::v1::server::{
    zwlr_output_power_manager_v1::{self, ZwlrOutputPowerManagerV1},
    zwlr_output_power_v1::{self, Mode, ZwlrOutputPowerV1},
};

use crate::state::App;

/// How long a screen that is turned off and on again is tried to be switched off while the driver refuses it at once: after that it
/// is lit as it was.
const OFF_TRIES: Duration = Duration::from_secs(10);

/// For this long after a screen was turned off and on again it is not done once more. While the driver is waited for, up to 20 s, no
/// command is read: one sent meanwhile, by someone who saw nothing happen, comes when the first is through, and would turn off a
/// screen that works again.
const DONE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct OutputPower {
    /// the names of the outputs that are off
    pub off: Vec<String>,
    /// the one that comes on again by itself once it is dark, and since when. It counts only while `off` has it: whoever turns the
    /// screen on or off meanwhile (`set_output_power`), and a screen that goes, ends it
    again: Option<(String, Instant)>,
    /// the last one that was, with or without success, and when it was lit
    done: Option<(String, Instant)>,
    /// whether the screens can be turned off and on again: real ones, and headless ones for a test
    pub again_works: bool,
    /// every control a program holds, and its output
    controls: Vec<(ZwlrOutputPowerV1, Output)>,
}

/// Whether a screen that could not be switched off in the time `tried` is lit as it was (`App::not_dark_yet`).
fn given_up(rests: bool, tried: Duration) -> bool {
    rests || tried >= OFF_TRIES
}

impl OutputPower {
    pub fn is_on(&self, o: &Output) -> bool {
        !self.off.contains(&o.name())
    }

    /// The screen that is being turned off and on again, and since when.
    fn coming_back(&self) -> Option<(&str, Instant)> {
        self.again.as_ref().filter(|(n, _)| self.off.contains(n)).map(|(n, at)| (n.as_str(), *at))
    }

    /// Whether that has just been done for this screen (`DONE`).
    fn just_done(&self, name: &str, now: Instant) -> bool {
        self.done.as_ref().is_some_and(|(n, at)| n == name && now.saturating_duration_since(*at) < DONE)
    }

    /// Whether this screen is off only until it is dark. It is tried at once, also while it is left alone after a slow failure
    /// (ladder.rs, `Rest`): nothing would bring it back before that ends.
    pub fn comes_back(&self, name: &str) -> bool {
        self.coming_back().is_some_and(|(n, _)| n == name)
    }
}

pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<App, ZwlrOutputPowerManagerV1, ()>(1, ());
}

impl App {
    /// Whether the screen shows anything: one that is on and has not gone dark. A copy goes dark with the screen it copies.
    pub fn is_lit(&self, o: &Output) -> bool {
        match self.copied_by(o) {
            Some(of) => self.power.is_on(of),
            None => self.power.is_on(o) && self.space.outputs().any(|x| x == o),
        }
    }

    /// Whether every screen is off, as yggdrasil-idle leaves them.
    pub fn screens_dark(&self) -> bool {
        let mut screens = self.space.outputs().peekable();
        screens.peek().is_some() && screens.all(|o| !self.power.is_on(o))
    }

    /// Whether the screen that the pointer is on is off.
    pub fn pointer_in_the_dark(&self) -> bool {
        self.space.output_under(self.pointer_location).next().is_some_and(|o| !self.power.is_on(o))
    }

    /// Turns every screen that is off on again, for input that came in the dark. One that comes back by itself is left to that:
    /// a turn of the wheel over it would light it before it is dark, and nothing would have been done.
    pub fn light_screens(&mut self) {
        let back = self.power.coming_back().map(|(n, _)| n.to_string());
        let off: Vec<Output> = self.space.outputs().filter(|o| !self.power.is_on(o) && back != Some(o.name())).cloned().collect();
        for o in &off {
            self.set_output_power(o, true);
        }
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            eprintln!("input on a dark screen: {} screen(s) on", off.len());
        }
    }

    /// Turn an output on or off and tell every program that holds a control for it.
    pub fn set_output_power(&mut self, o: &Output, on: bool) {
        let name = o.name();
        self.power.again.take_if(|(n, _)| *n == name);
        self.power.off.retain(|n| n != &name);
        if !on {
            self.power.off.push(name);
        }
        let mode = if on { Mode::On } else { Mode::Off };
        for (c, out) in &self.power.controls {
            if out == o {
                c.mode(mode);
            }
        }
        self.wake();
    }

    /// Why the screen `name` is not turned off and on again now, in words; None: it can be. The control socket's `outputs` says
    /// " again" for such a screen, and the command asks once more.
    pub fn again_refused(&self, name: &str) -> Option<String> {
        let Some(head) = self.head(name) else { return Some(format!("no output {name}")) };
        let o = &head.output;
        let why = if !self.power.again_works {
            "is no real screen"
        } else if self.is_virtual(name) {
            "is a virtual screen: a program streams it"
        } else if self.kept_off(name) {
            "is kept off by a virtual screen"
        } else if head.copies().is_some() || self.copies().any(|(_, of)| of == o) {
            "shows the same as another screen"
        } else if !head.enabled {
            "is disabled"
        } else if let Some((other, _)) = self.power.coming_back() {
            return Some(format!("{other} is being turned off and on already"));
        } else if !self.power.is_on(o) {
            "is off"
        } else if self.power.just_done(name, Instant::now()) {
            "was turned off and on just now"
        } else if self.locked {
            "can't be turned off and on while the session is locked"
        } else if self.session_paused {
            "can't be turned off and on while another terminal has the screens"
        } else if self.capture.records(o) || self.screencopy.records(o, Instant::now()) {
            "is being recorded or streamed"
        } else {
            return None;
        };
        Some(format!("{name} {why}"))
    }

    /// `power NAME again`: turns a screen off, and on again once it is dark. Its windows, the pointer and the desktops stay as they
    /// are: for everything but the picture it has never gone.
    pub fn turn_again(&mut self, name: &str) -> Result<(), String> {
        if let Some(why) = self.again_refused(name) {
            return Err(why);
        }
        let o = self.head(name).map(|h| h.output.clone()).ok_or_else(|| format!("no output {name}"))?;
        eprintln!("yggdrasil-compositor: {name}: turned off and on again, as asked");
        self.set_output_power(&o, false);
        self.power.again = Some((name.to_string(), Instant::now()));
        Ok(())
    }

    /// The backend has switched a screen off: one that is turned off and on again comes back.
    pub fn is_dark_now(&mut self, o: &Output) {
        if self.power.comes_back(&o.name()) {
            self.power.done = Some((o.name(), Instant::now()));
            self.set_output_power(o, true);
        }
    }

    /// The backend could not switch a screen off, and tries again: one that is turned off and on again is lit after `OFF_TRIES`, or
    /// at once when the next try is far off (`rests`: the driver let this one wait, ladder.rs `Rest`).
    pub fn not_dark_yet(&mut self, o: &Output, rests: bool) {
        if self.power.coming_back().is_some_and(|(n, since)| n == o.name() && given_up(rests, since.elapsed())) {
            eprintln!("yggdrasil-compositor: {}: couldn't be turned off and on again", o.name());
            self.power.done = Some((o.name(), Instant::now()));
            self.set_output_power(o, true);
        }
    }
}

impl GlobalDispatch<ZwlrOutputPowerManagerV1, ()> for App {
    /// Not for a sandboxed client (YGG-158).
    fn can_view(client: Client, _: &()) -> bool {
        crate::state::privileged(&client)
    }

    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, resource: New<ZwlrOutputPowerManagerV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(resource, ());
    }
}

impl Dispatch<ZwlrOutputPowerManagerV1, ()> for App {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrOutputPowerManagerV1,
        request: zwlr_output_power_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_output_power_manager_v1::Request::GetOutputPower { id, output } = request {
            let control = init.init(id, ());
            match Output::from_resource(&output) {
                Some(o) => {
                    control.mode(if state.power.is_on(&o) { Mode::On } else { Mode::Off });
                    state.power.controls.push((control, o));
                }
                None => control.failed(),
            }
        }
    }
}

impl Dispatch<ZwlrOutputPowerV1, ()> for App {
    fn request(
        state: &mut Self,
        _: &Client,
        control: &ZwlrOutputPowerV1,
        request: zwlr_output_power_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_power_v1::Request::SetMode { mode } => {
                let Some(o) = state.power.controls.iter().find(|(c, _)| c == control).map(|(_, o)| o.clone()) else { return };
                let on = !matches!(mode.into_result(), Ok(Mode::Off));
                state.set_output_power(&o, on);
            }
            zwlr_output_power_v1::Request::Destroy => state.power.controls.retain(|(c, _)| c != control),
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: smithay::reexports::wayland_server::backend::ClientId, control: &ZwlrOutputPowerV1, _: &()) {
        state.power.controls.retain(|(c, _)| c != control);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_comes_back_only_while_it_is_off_for_that() {
        let mut p = OutputPower { off: vec!["DP-1".into(), "DP-2".into()], ..Default::default() };
        assert!(!p.comes_back("DP-1"));
        p.again = Some(("DP-1".into(), Instant::now()));
        assert!(p.comes_back("DP-1") && !p.comes_back("DP-2"));
        // it went: state.rs `output_gone`
        p.off.retain(|n| n != "DP-1");
        assert!(!p.comes_back("DP-1") && p.coming_back().is_none());
    }

    #[test]
    fn a_screen_is_not_turned_off_and_on_twice_in_a_row() {
        let now = Instant::now();
        let p = OutputPower { done: Some(("DP-1".into(), now)), ..Default::default() };
        // (a command that waited for as long as the kernel waits for a lost flip, twice over)
        assert!(p.just_done("DP-1", now) && p.just_done("DP-1", now + Duration::from_secs(20)) && !p.just_done("DP-2", now));
        assert!(!p.just_done("DP-1", now + Duration::from_secs(30)));
    }

    #[test]
    fn a_driver_that_refuses_is_asked_for_a_while_and_one_that_hangs_once() {
        let s = Duration::from_secs;
        assert!(!given_up(false, s(3)) && given_up(false, s(10)));
        assert!(given_up(true, s(3)));
    }
}
