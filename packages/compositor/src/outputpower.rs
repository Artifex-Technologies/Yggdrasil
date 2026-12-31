//! wlr-output-power-management: yggdrasil-idle turns the screens off after the idle time and on again at the first input
//! (`packages/idle/src/power.rs`). Smithay does not ship it, so it is written here.
//!
//! The key, click or turn of the wheel that comes while the screens are off lights them, and no program hears it: nobody saw what it
//! would do. The next one is heard. A single touch lights nothing (touch.rs).
//!
//! Headless, an output that is off is drawn black and says so in the control socket's `outputs`; the hardware backend switches
//! its CRTC off (udev.rs).

use smithay::output::Output;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New};
use wayland_protocols_wlr::output_power_management::v1::server::{
    zwlr_output_power_manager_v1::{self, ZwlrOutputPowerManagerV1},
    zwlr_output_power_v1::{self, Mode, ZwlrOutputPowerV1},
};

use crate::state::App;

#[derive(Default)]
pub struct OutputPower {
    /// the names of the outputs that are off
    pub off: Vec<String>,
    /// every control a program holds, and its output
    controls: Vec<(ZwlrOutputPowerV1, Output)>,
}

impl OutputPower {
    pub fn is_on(&self, o: &Output) -> bool {
        !self.off.contains(&o.name())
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

    /// Turns every screen that is off on again, for input that came in the dark.
    pub fn light_screens(&mut self) {
        let off: Vec<Output> = self.space.outputs().filter(|o| !self.power.is_on(o)).cloned().collect();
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
