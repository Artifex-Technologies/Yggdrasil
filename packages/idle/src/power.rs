//! Turning the displays off and on again through the compositor's output-power protocol (`zwlr_output_power_manager_v1`, which
//! Yggdrasil's compositor offers, as wlroots-style ones do: packages/compositor/src/outputpower.rs).

use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_output;
use wayland_client::{delegate_noop, Proxy, QueueHandle};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_output_power_v1::{Mode, ZwlrOutputPowerV1},
};

use crate::App;

delegate_noop!(App: ignore ZwlrOutputPowerManagerV1);
delegate_noop!(App: ignore ZwlrOutputPowerV1);

/// The screens that are there now (the registry's number and version of each).
pub fn screens(globals: &GlobalList) -> Vec<(u32, u32)> {
    globals.contents().with_list(|l| l.iter().filter(|g| g.interface == "wl_output").map(|g| (g.name, g.version)).collect())
}

pub struct Power {
    manager: ZwlrOutputPowerManagerV1,
    /// The displays were turned off by us (so the first activity turns them on again).
    pub off: bool,
}

impl Power {
    /// None when the compositor has no output-power protocol.
    pub fn new(globals: &GlobalList, qh: &QueueHandle<App>) -> Option<Power> {
        Some(Power { manager: globals.bind(qh, 1..=1, ()).ok()?, off: false })
    }

    /// Every screen that is there now, asked for anew each time: one plugged in since (a dock's, say) goes off and on with the
    /// others. The control and the screen's binding are given back at once; the screen stays as it was told.
    pub fn set(&mut self, globals: &GlobalList, qh: &QueueHandle<App>, on: bool) {
        for (name, version) in screens(globals) {
            let screen = globals.registry().bind::<wl_output::WlOutput, _, _>(name, version.clamp(1, 4), qh, ());
            let control = self.manager.get_output_power(&screen, qh, ());
            control.set_mode(if on { Mode::On } else { Mode::Off });
            control.destroy();
            // wl_output has `release` from version 3
            if screen.version() >= 3 {
                screen.release();
            }
        }
        self.off = !on;
    }
}
